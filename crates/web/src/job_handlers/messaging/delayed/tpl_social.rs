//! Group 5 notification templates: conversations, collaborations, and group
//! memberships (9 templates).

use canvas_jobs::worker::JobError;
use canvas_web_core::redirect::html_escape;
use canvas_web_core::routes::inbox::broadcast::{self, Template};
use sqlx::FromRow;

use super::super::job_error;
use super::ctx::{PathKind, RenderCtx, RenderedParts, load_context, load_user_name};

pub(super) async fn render(
    c: &RenderCtx<'_>,
    slug: &str,
    path: PathKind,
) -> Result<Option<RenderedParts>, JobError> {
    let out = match slug {
        "added_to_conversation" => render_conversation(c, path, Template::Added).await?,
        "collaboration_invitation" => render_collaboration_invitation(c, path).await?,
        "conversation_created" => render_conversation(c, path, Template::Created).await?,
        "conversation_message" => render_conversation(c, path, Template::Message).await?,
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

async fn render_conversation(
    c: &RenderCtx<'_>,
    path: PathKind,
    template: Template,
) -> Result<RenderedParts, JobError> {
    let m = broadcast::load(c.pool, c.asset_id)
        .await?
        .ok_or_else(|| JobError::not_found("ConversationMessage"))?;
    let env = broadcast::MailEnv {
        base_url: &c.base_url,
        host: &c.host,
        reply_to_enabled: c.reply_to_enabled,
        avatars_enabled: c.avatars_enabled,
        author_email_in_notifications: c.author_email_in_notifications,
    };
    let kind = match path {
        PathKind::Email => broadcast::Path::Email,
        PathKind::Summary => broadcast::Path::Summary,
        PathKind::Sms | PathKind::Slack => broadcast::Path::Sms,
        PathKind::Push => broadcast::Path::Other,
    };
    let p = broadcast::render(c.pool, &env, &m, c.user.id, template, kind)
        .await
        .map_err(job_error)?;
    Ok(match p.html {
        Some(html) => c.wrap_email(p.subject, p.url, &p.text, Some(html.as_str()), p.footer.as_deref(), false),
        None => c.wrap_plain(p.subject, p.url, p.text),
    })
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
