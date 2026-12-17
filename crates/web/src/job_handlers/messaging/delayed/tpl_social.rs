//! Group 5 notification templates: conversations, collaborations, and group
//! memberships (9 templates).

use canvas_db::inbox_store;
use canvas_jobs::worker::JobError;
use canvas_web_core::notifications as mail;
use canvas_web_core::redirect::html_escape;
use canvas_web_core::routes::inbox::serialize;
use sqlx::FromRow;

use super::ctx::{PathKind, RenderCtx, RenderedParts, load_context, load_user_name, readable_size};

pub(super) async fn render(
    c: &RenderCtx<'_>,
    slug: &str,
    path: PathKind,
) -> Result<Option<RenderedParts>, JobError> {
    let out = match slug {
        "added_to_conversation" => render_added_to_conversation(c, path).await?,
        "collaboration_invitation" => render_collaboration_invitation(c, path).await?,
        "conversation_created" => render_conversation_msg(c, path, true).await?,
        "conversation_message" => render_conversation_msg(c, path, false).await?,
        "group_membership_accepted" => render_group_membership(c, path, GroupKind::Accepted).await?,
        "group_membership_rejected" => render_group_membership(c, path, GroupKind::Rejected).await?,
        "new_context_group_membership" => render_group_membership(c, path, GroupKind::Added).await?,
        "new_context_group_membership_invitation" => {
            render_group_membership(c, path, GroupKind::Invited).await?
        }
        "new_student_organized_group" => {
            render_group_membership(c, path, GroupKind::StudentOrganized).await?
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

#[derive(FromRow)]
struct ConvMsgRow {
    id: i64,
    conversation_id: i64,
    author_id: Option<i64>,
    body: Option<String>,
    has_attachments: bool,
    has_media_objects: bool,
    attachment_ids: Option<String>,
    subject: Option<String>,
    context_type: Option<String>,
    context_id: Option<i64>,
    tags: Option<String>,
}

async fn load_conv_msg(c: &RenderCtx<'_>) -> Result<ConvMsgRow, JobError> {
    sqlx::query_as::<_, ConvMsgRow>(
        "SELECT cm.id, cm.conversation_id, cm.author_id, cm.body,
                COALESCE(cm.has_attachments, false) AS has_attachments,
                COALESCE(cm.has_media_objects, false) AS has_media_objects,
                cm.attachment_ids, c.subject, c.context_type, c.context_id, c.tags
           FROM conversation_messages cm
           JOIN conversations c ON c.id = cm.conversation_id
          WHERE cm.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("ConversationMessage"))
}

async fn author_short_name_with_shared_contexts(
    c: &RenderCtx<'_>,
    m: &ConvMsgRow,
) -> Result<(String, String, Option<String>, Option<String>), JobError> {
    let Some(author) = m.author_id else {
        return Ok(("Unknown User".into(), "Unknown User".into(), None, None));
    };
    let (_, short, avatar, email) = load_user_name(c.pool, author).await?;
    let short = if short.is_empty() {
        "Unknown User".to_owned()
    } else {
        short
    };
    let tags = serialize::parse_context_tags(m.tags.as_deref());
    let shared: Vec<String> = if let (Some(kind), Some(id)) = (&m.context_type, m.context_id) {
        vec![format!("{}_{id}", kind.to_lowercase())]
    } else {
        let codes = serialize::user_conversation_context_codes(c.pool, &[author, c.user.id], false)
            .await
            .unwrap_or_default();
        codes
            .get(&author)
            .into_iter()
            .flatten()
            .filter(|tag| {
                (tags.is_empty() || tags.contains(tag))
                    && codes.get(&c.user.id).is_some_and(|u| u.contains(tag))
            })
            .take(2)
            .cloned()
            .collect()
    };
    let mut names = Vec::new();
    for tag in shared {
        if let Some((kind, id_s)) = tag.split_once('_') {
            if let Ok(id) = id_s.parse::<i64>() {
                let rows = match kind {
                    "course" => inbox_store::course_names(c.pool, &[id]).await?,
                    "group" => inbox_store::group_names(c.pool, &[id]).await?,
                    _ => Vec::new(),
                };
                names.extend(rows.into_iter().map(|(_, n)| n));
            }
        }
    }
    let label = if names.is_empty() {
        short.clone()
    } else {
        format!("{short} ({})", names.join(" and "))
    };
    let avatar_url = avatar.map(|u| {
        if u.starts_with("http://") || u.starts_with("https://") {
            u
        } else {
            format!("{}/{}", c.base_url, u.trim_start_matches('/'))
        }
    });
    let email_out = if c.author_email_in_notifications {
        email
    } else {
        None
    };
    Ok((label, short, avatar_url, email_out))
}

async fn render_added_to_conversation(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let m = load_conv_msg(c).await?;
    let (user_name, _, _, _) = author_short_name_with_shared_contexts(c, &m).await?;
    let link = format!("{}/conversations/{}", c.base_url, m.conversation_id);
    let subject = format!("{user_name} just added you to a conversation in Canvas.");
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!(
                "{user_name} just added you to a conversation in Canvas.\n\nMore info at {}\n",
                c.host
            ),
        )),
        PathKind::Summary => Ok(c.wrap_plain(subject.clone(), Some(link), format!("\n{subject}\n"))),
        _ => {
            let text = format!(
                "{user_name} just added you to a conversation in Canvas. To view the conversation, click this link: {link}.\n"
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    View Conversation\n  </a>",
                html_escape(&link)
            );
            let html = format!("\n\n\n\n<p>{}</p>\n", html_escape(&subject));
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_conversation_msg(
    c: &RenderCtx<'_>,
    path: PathKind,
    created: bool,
) -> Result<RenderedParts, JobError> {
    let m = load_conv_msg(c).await?;
    let (user_name, author_short, avatar_url, author_email) =
        author_short_name_with_shared_contexts(c, &m).await?;
    let link = format!("{}/conversations/{}", c.base_url, m.conversation_id);
    let body_raw = m.body.as_deref().unwrap_or("");
    let conv_subj = m.subject.as_deref().filter(|s| !s.trim().is_empty());
    let subject = if created {
        if c.reply_to_enabled {
            format!("{user_name}, you just sent a message in Canvas.")
        } else {
            format!("{user_name}, you just sent a message in Canvas - Do not reply")
        }
    } else if c.reply_to_enabled {
        format!("{user_name} just sent you a message in Canvas.")
    } else {
        format!("{user_name} just sent you a message in Canvas - Do not reply")
    };
    let text_subject = if !created && !c.reply_to_enabled {
        format!("{user_name}, you just sent a message in Canvas - Do not reply")
    } else {
        subject.clone()
    };

    match path {
        PathKind::Sms | PathKind::Slack => {
            if created {
                Ok(c.wrap_plain(
                    "Canvas Alert".into(),
                    None,
                    format!(
                        "You just sent a message in Canvas\n\n{}\n\nMore info at {}\n",
                        c.strip_and_truncate(body_raw, 50),
                        c.host
                    ),
                ))
            } else {
                Ok(c.wrap_plain(
                    "Canvas Alert".into(),
                    None,
                    format!("New Canvas message from {user_name}\n"),
                ))
            }
        }
        PathKind::Summary => {
            let sum_subj = if created {
                format!("{user_name}, you just sent a message in Canvas.")
            } else {
                format!("{user_name} just sent you a message in Canvas.")
            };
            let lead = if created {
                format!("{user_name}, you just sent a message in Canvas:")
            } else {
                format!("{user_name} just sent you a message in Canvas:")
            };
            let combined = match conv_subj {
                Some(s) => format!("Subject: {s}\n\n{body_raw}\n"),
                None => body_raw.to_owned(),
            };
            Ok(c.wrap_plain(
                sum_subj,
                Some(link),
                format!("\n{lead}\n\n{}\n", mail::truncate_text(&combined, 200)),
            ))
        }
        _ => {
            let att_ids: Vec<i64> = m
                .attachment_ids
                .as_deref()
                .unwrap_or("")
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            let attachments: Vec<(i64, String, Option<i64>, Option<String>)> = if att_ids.is_empty() {
                Vec::new()
            } else {
                sqlx::query_as(
                    "SELECT id, COALESCE(display_name, ''), size, uuid FROM attachments WHERE id = ANY($1) ORDER BY id",
                )
                .bind(&att_ids)
                .fetch_all(c.pool)
                .await?
            };
            let mut text = String::from("\n\n\n\n");
            if let Some(s) = conv_subj {
                text.push_str(&format!("  Subject: {s}\n"));
            }
            text.push_str(&format!("\n{body_raw}\n\n"));
            if m.has_media_objects {
                text.push_str(&format!(
                    "  This message includes media comments. To listen or reply, click this link: {link}.\n"
                ));
            } else if c.reply_to_enabled {
                text.push_str(&format!(
                    "  You can reply to this message in Canvas by replying directly to this email, or by clicking this link: {link}.  If you need to include an attachment, please log in to Canvas and reply through the Inbox.\n"
                ));
            } else {
                text.push_str(&format!(
                    "  Please do not reply to this email, it will not be delivered.\n  You can <a href=\"{link}\">reply to this message in Canvas.</a>\n"
                ));
            }
            if !attachments.is_empty() {
                text.push_str("\n  Attached Files:\n");
                for (aid, dname, sz, uuid) in &attachments {
                    let dl = match uuid.as_deref() {
                        Some(v) => format!("{}/files/{aid}/download?verifier={v}", c.base_url),
                        None => format!("{}/files/{aid}/download", c.base_url),
                    };
                    text.push_str(&format!("    {dname} - {}\n    {dl}\n", readable_size(*sz)));
                }
            }
            if path != PathKind::Email {
                return Ok(c.wrap_plain(text_subject, Some(link), text));
            }
            let footer_text = if c.reply_to_enabled {
                "View this message in Conversations"
            } else {
                "Reply to this message in Canvas"
            };
            let footer = format!(
                "<a href=\"{}\">\n      {footer_text}\n  </a>",
                html_escape(&link)
            );
            let mut html = String::from("\n\n\n\n");
            if let Some(s) = conv_subj {
                html.push_str(&format!("<h4>\n  {}\n</h4>\n", c.format_message(s)));
            }
            html.push_str(&format!("\n<p>\n  {}\n</p>\n\n", c.format_message(body_raw)));
            let card = c.author_card_html(
                &author_short,
                avatar_url.as_deref(),
                author_email.as_deref(),
                true,
                if created { Some(link.as_str()) } else { None },
                !c.reply_to_enabled,
            );
            html.push_str(&card);
            html.push('\n');
            if m.has_media_objects {
                html.push_str("\n<p>This message includes media comments. To listen or reply, click the link below:</p>\n");
            } else if c.reply_to_enabled {
                let extra_space = if created { "  " } else { " " };
                html.push_str(&format!(
                    "\n<p>You can reply to this message in Canvas by replying directly to this email.{extra_space}If you need to include an attachment, please log in to Canvas and reply through the Inbox.</p>\n"
                ));
            } else {
                html.push_str(&format!(
                    "\n<p>You can <a href=\"{}\">reply to this message in Canvas.</a></p>\n",
                    html_escape(&link)
                ));
            }
            if !attachments.is_empty() {
                html.push_str("\n<div style=\"margin-top: 20px; padding: 10px; background-color: #f3f3f3;\">\n  <p style=\"margin: 0px;\">Attached Files:</p>\n  <ul style=\"padding-left: 20px;\">\n");
                for (aid, dname, sz, uuid) in &attachments {
                    let dl = match uuid.as_deref() {
                        Some(v) => format!("{}/files/{aid}/download?verifier={v}", c.base_url),
                        None => format!("{}/files/{aid}/download", c.base_url),
                    };
                    html.push_str(&format!(
                        "    <li>{} - {} <a href=\"{}\">[download]</a></li>\n",
                        html_escape(dname),
                        html_escape(&readable_size(*sz)),
                        html_escape(&dl)
                    ));
                }
                html.push_str("  </ul>\n</div>\n");
            }
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

#[derive(FromRow)]
struct CollabRow {
    collaboration_id: i64,
    title: String,
    sti_type: Option<String>,
    collab_type: Option<String>,
    context_type: String,
    context_id: i64,
    creator_id: Option<i64>,
    user_id: Option<i64>,
}

async fn render_collaboration_invitation(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let row = sqlx::query_as::<_, CollabRow>(
        "SELECT cr.collaboration_id, COALESCE(co.title, '') AS title,
                co.type AS sti_type, co.collaboration_type AS collab_type,
                co.context_type, co.context_id,
                co.user_id AS creator_id, cr.user_id
           FROM collaborators cr JOIN collaborations co ON co.id = cr.collaboration_id
          WHERE cr.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Collaborator"))?;
    let ctx = load_context(c.pool, &row.context_type, row.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&row.context_type))?;
    let cname = if row.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let service = match row.sti_type.as_deref() {
        Some("GoogleDocsCollaboration") => "Google Docs",
        Some("EtherpadCollaboration") => "EtherPad",
        Some("ExternalToolCollaboration") => row
            .collab_type
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Collaboration"),
        _ => "Collaboration",
    };
    let creator_short = match row.creator_id {
        Some(uid) => Some(load_user_name(c.pool, uid).await?.1),
        None => None,
    };
    let gmail: String = match row.user_id {
        Some(uid) => sqlx::query_scalar::<_, Option<String>>(
            "SELECT path FROM communication_channels WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1",
        )
        .bind(uid)
        .fetch_optional(c.pool)
        .await?
        .flatten()
        .unwrap_or_default(),
        None => String::new(),
    };
    let link = format!(
        "{}/collaborations/{}",
        c.context_prefix(&row.context_type, row.context_id),
        row.collaboration_id
    );
    let subject = format!("Collaboration Invitation: {cname}");
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(ctx.root_account_id)).await;
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!(
                    "You were invited to collaborate on a document, {} for {cname}.\n\nMore info at {host}\n\n",
                    row.title
                ),
            ))
        }
        PathKind::Summary => {
            let body = match &creator_short {
                Some(u) => format!(
                    "\n\n\nYou've been invited to collaborate on a document, {} for\n{cname}.  The document was created by {u}\nin {service} and you were invited using your email address, {gmail}.\n\n",
                    row.title
                ),
                None => format!(
                    "\n\nYou've been invited to collaborate on a document, {} for\n{cname}.  The document was created in {service}\nand you were invited using your email address, {gmail}.\n\n\n",
                    row.title
                ),
            };
            Ok(c.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let text = match &creator_short {
                Some(u) => format!(
                    "\n\n\nYou've been invited to collaborate on a document, {} for\n{cname}.  The document was created by {u}\nin {service} and you were invited using your email address, {gmail}.\n\nIf that's the wrong email address for this type of collaboration, you'll need to \nchange your profile settings or register with {service}.\n\nYou can see the details here:\n{link}\n\n",
                    row.title
                ),
                None => format!(
                    "\n\nYou've been invited to collaborate on a document, {} for\n{cname}.  The document was created in {service}\nand you were invited using your email address, {gmail}.\n\nIf that's the wrong email address for this type of collaboration, you'll need to\nchange your profile settings or register with {service}.\n\nYou can see the details here:\n{link}\n\n\n",
                    row.title
                ),
            };
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    You can see the details here\n  </a>",
                html_escape(&link)
            );
            let para = match &creator_short {
                Some(u) => format!(
                    "You've been invited to collaborate on a document, {} for {cname}.  The document was created by {u} in {service} and you were invited using your email address, {gmail}.",
                    row.title
                ),
                None => format!(
                    "You've been invited to collaborate on a document, {} for {cname}.  The document was created in {service} and you were invited using your email address, {gmail}.",
                    row.title
                ),
            };
            let html = format!(
                "\n\n\n<p>\n  {}\n</p>\n\n<p>If that&#39;s the wrong email address for this type of collaboration, you&#39;ll need to change your profile settings or register with {}.</p>\n",
                html_escape(&para),
                html_escape(service)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

enum GroupKind {
    Accepted,
    Rejected,
    Added,
    Invited,
    StudentOrganized,
}

#[derive(FromRow)]
struct GroupMembershipRow {
    group_id: i64,
    group_name: String,
    context_type: String,
    context_id: i64,
    user_name: String,
}

async fn render_group_membership(
    c: &RenderCtx<'_>,
    path: PathKind,
    kind: GroupKind,
) -> Result<RenderedParts, JobError> {
    let row = sqlx::query_as::<_, GroupMembershipRow>(
        "SELECT gm.group_id, COALESCE(g.name, '') AS group_name,
                g.context_type, g.context_id, COALESCE(u.name, '') AS user_name
           FROM group_memberships gm
           JOIN groups g ON g.id = gm.group_id
           JOIN users u ON u.id = gm.user_id
          WHERE gm.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("GroupMembership"))?;
    let ctx = load_context(c.pool, &row.context_type, row.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&row.context_type))?;
    let cname = if row.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let gname = &row.group_name;
    let is_acct = row.context_type == "Account";
    let link = match kind {
        GroupKind::Rejected => format!("{}/groups", c.context_prefix(&row.context_type, row.context_id)),
        _ => format!("{}/groups/{}", c.context_prefix(&row.context_type, row.context_id), row.group_id),
    };
    let host = c.context_host(Some(ctx.root_account_id)).await;
    let noun = if is_acct { "account" } else { "course" };

    let (subject, summary_subject, title, sentence, sms_sentence, tail, footer_label) = match kind {
        GroupKind::Accepted => (
            format!("Group Membership Accepted: {gname}"),
            format!("Group Membership Accepted: {gname}"),
            format!("Group Request Accepted: {gname}"),
            format!("Your request to join the group {gname} for the {noun} {cname} has been accepted."),
            format!("Your request to join the group {gname} for the {noun} {cname} has been accepted."),
            format!("You can check out the group by clicking this link: {link}."),
            "Click to check out the group",
        ),
        GroupKind::Rejected => (
            format!("Group Membership Rejected: {gname}"),
            format!("Group Membership Rejected for {gname}"),
            format!("Group Request Rejected: {gname}"),
            format!("Your request to join the group {gname} for the {noun} {cname} has been rejected."),
            format!("Your request to join the group {gname} for the {noun} {cname} has been rejected."),
            format!("You can check out other groups by clicking this link: {link}"),
            "Click to view other groups",
        ),
        GroupKind::Added => (
            format!("New Group Membership for {cname}"),
            format!("New Group Membership for {cname}"),
            format!("New Group Membership: {gname}"),
            format!("You've been added to a new group for the {noun} {cname}.  The name of the group is {gname}."),
            format!("You've been added to a new group for the {noun} {cname}.  The name of the group is {gname}."),
            format!("You can check out the group by clicking this link: {link}"),
            "You can check out the group by clicking here",
        ),
        GroupKind::Invited => (
            format!("New Group Membership for {cname}"),
            format!("New Group Membership for {cname}"),
            format!("New Group Membership: {gname}"),
            format!("You've been invited to join the group {gname} for the {noun} {cname}."),
            format!("You've been invited to join the group {gname} for the {noun} {cname}."),
            format!("You can check out the group by clicking this link: {link}."),
            "You can check out the group by clicking here",
        ),
        GroupKind::StudentOrganized => (
            format!("New Student Group for {cname}"),
            format!("New Student Group for {cname}"),
            format!("New Student Group: {gname}"),
            format!("A new student organized group named \"{gname}\" was created for the {noun} {cname}. The first member is {}.", row.user_name),
            format!("A new group named \"{gname}\" was created for the {noun} {cname}. The first member is {}.", row.user_name),
            format!("You can see details for this group by clicking this link: {link}."),
            "Click here to see details for this group",
        ),
    };

    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("{sms_sentence}\n\nMore info at {host}"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(summary_subject, Some(link), format!("\n{sentence}\n"))),
        _ => {
            let text = format!("\n{title}\n\n{sentence}\n\n{tail}\n");
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!("<a href=\"{}\">\n    {footer_label}\n  </a>", html_escape(&link));
            let html = format!(
                "\n\n\n<p>{}</p>\n\n<p>\n{}\n</p>\n",
                html_escape(&title),
                html_escape(&sentence)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}
