//! Group 4 notification templates: announcements, discussion topics,
//! discussion entries, mentions, and reported replies (7 templates).

use canvas_jobs::worker::JobError;
use canvas_web_core::notifications as mail;
use canvas_web_core::redirect::html_escape;
use sqlx::FromRow;

use super::ctx::{PathKind, RenderCtx, RenderedParts, load_context, load_user_name, readable_size};

pub(super) async fn render(
    c: &RenderCtx<'_>,
    slug: &str,
    path: PathKind,
) -> Result<Option<RenderedParts>, JobError> {
    let out = match slug {
        "announcement_created_by_you" => render_announcement(c, path, true).await?,
        "new_announcement" => render_announcement(c, path, false).await?,
        "announcement_reply" => render_announcement_reply(c, path).await?,
        "discussion_mention" => render_discussion_mention(c, path).await?,
        "new_discussion_entry" => render_new_discussion_entry(c, path).await?,
        "new_discussion_topic" => render_new_discussion_topic(c, path).await?,
        "reported_reply" => render_reported_reply(c, path).await?,
        _ => return Ok(None),
    };
    Ok(Some(out))
}

#[derive(FromRow)]
struct TopicRow {
    id: i64,
    title: Option<String>,
    message: Option<String>,
    context_type: String,
    context_id: i64,
    attachment_id: Option<i64>,
    attachment_name: Option<String>,
    attachment_size: Option<i64>,
    topic_type: Option<String>,
    locked: bool,
    workflow_state: String,
}

async fn load_topic(c: &RenderCtx<'_>, id: i64) -> Result<TopicRow, JobError> {
    sqlx::query_as::<_, TopicRow>(
        "SELECT t.id, t.title, t.message, t.context_type, t.context_id, t.attachment_id,
                a.display_name AS attachment_name, a.size AS attachment_size,
                t.type AS topic_type, COALESCE(t.locked, false) AS locked, t.workflow_state
           FROM discussion_topics t
           LEFT JOIN attachments a ON a.id = t.attachment_id
          WHERE t.id = $1",
    )
    .bind(id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("DiscussionTopic"))
}

async fn render_announcement(
    c: &RenderCtx<'_>,
    path: PathKind,
    by_you: bool,
) -> Result<RenderedParts, JobError> {
    let t = load_topic(c, c.asset_id).await?;
    let ctx = load_context(c.pool, &t.context_type, t.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&t.context_type))?;
    let cname = if t.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let title = t.title.as_deref().unwrap_or("");
    let msg = t.message.as_deref().unwrap_or("");
    let link = format!(
        "{}/announcements/{}",
        c.context_prefix(&t.context_type, t.context_id),
        t.id
    );
    let subject = format!("{title}: {cname}");
    match path {
        PathKind::Sms | PathKind::Slack => {
            if by_you {
                let host = c.context_host(Some(ctx.root_account_id)).await;
                Ok(c.wrap_plain(
                    "Canvas Alert".into(),
                    None,
                    format!(
                        "You created an announcement in {cname}\n{title}\n\n{}\n\nMore info at {host}\n",
                        c.strip_and_truncate(msg, 50)
                    ),
                ))
            } else {
                Ok(c.wrap_plain(
                    "Canvas Alert".into(),
                    None,
                    format!("New announcement in {cname}: {title}\n\nMore info at {link}\n"),
                ))
            }
        }
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link),
            format!("\n{}\n", mail::truncate_text(&c.html_to_text(msg), 500)),
        )),
        _ => {
            let plain = c.html_to_text(msg);
            let mut text = if by_you {
                format!("\nYou created this Announcement:\n\n{plain}\n\n")
            } else {
                format!("{plain}\n\n")
            };
            if let Some(aid) = t.attachment_id {
                let dl = format!(
                    "{}/files/{aid}/download",
                    c.context_prefix(&t.context_type, t.context_id)
                );
                let aname = t.attachment_name.as_deref().unwrap_or("");
                let asize = readable_size(t.attachment_size);
                text.push_str(&format!("File Included: {aname} - {asize}\n  {dl}\n\n"));
            }
            text.push_str(&format!("{link}\n"));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer_label = if by_you {
                "View Announcement"
            } else {
                "View announcement"
            };
            let footer = format!(
                "<a href=\"{}\">\n    {footer_label}\n  </a>",
                html_escape(&link)
            );
            let mut html = if by_you {
                format!("\n\nYou created this Announcement:\n\n\n{}\n", c.html_to_simple_html(msg))
            } else {
                format!("\n\n\n{}\n", c.html_to_simple_html(msg))
            };
            if let Some(aid) = t.attachment_id {
                let dl = format!(
                    "{}/files/{aid}/download",
                    c.context_prefix(&t.context_type, t.context_id)
                );
                let aname = t.attachment_name.as_deref().unwrap_or("");
                let asize = readable_size(t.attachment_size);
                if by_you {
                    html.push_str(&format!(
                        "\n<div style=\"margin-top: 20px; padding: 10px; border: 1px solid #f1f1f1; background-color: #f3f3f3;\">\n  <p style=\"margin: 0px;\">Attached File</p>\n  <ul style=\"padding-left: 20px;\">\n    <li>{} - {}\n        <a href=\"{}\">[download]</a></li>\n  </ul>\n</div>\n",
                        html_escape(aname),
                        html_escape(&asize),
                        html_escape(&dl),
                    ));
                } else {
                    html.push_str(&format!(
                        "\n<div style=\"margin-top: 20px; padding: 10px; border: 1px solid #f1f1f1; background-color: #f3f3f3;\">\n  <p style=\"margin: 0px;\">Attached File</p>\n  <ul style=\"padding-left: 20px;\">\n    <li>{} - {}\n      {}\n  </ul>\n</div>\n",
                        html_escape(aname),
                        html_escape(&asize),
                        html_escape(&dl),
                    ));
                }
            }
            if !by_you && !t.locked {
                let can_reply = if t.context_type == "Course" {
                    let enrolled: bool = sqlx::query_scalar(
                        "SELECT EXISTS(SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2 AND workflow_state = 'active')",
                    )
                    .bind(t.context_id)
                    .bind(c.user.id)
                    .fetch_one(c.pool)
                    .await
                    .unwrap_or(false);
                    let comments_disabled =
                        canvas_db::notify_store::course_locks_announcements(c.pool, t.context_id)
                            .await
                            .unwrap_or(false);
                    enrolled && !comments_disabled
                } else {
                    true
                };
                if can_reply {
                    let info = if t.context_type == "Course" {
                        "Replies to this email will be posted as a reply to the announcement, which will be seen by everyone in the course."
                    } else {
                        "Replies to this email will be posted as a reply to the announcement, which will be seen by everyone in the group."
                    };
                    html.push_str(&format!("\n<p>\n    {info}\n</p>\n"));
                }
            }
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

#[derive(FromRow)]
struct EntryRow {
    id: i64,
    discussion_topic_id: i64,
    user_id: Option<i64>,
    message: Option<String>,
    topic_title: Option<String>,
    context_type: String,
    context_id: i64,
    anonymous_state: Option<String>,
}

async fn load_entry(c: &RenderCtx<'_>, id: i64) -> Result<EntryRow, JobError> {
    sqlx::query_as::<_, EntryRow>(
        "SELECT e.id, e.discussion_topic_id, e.user_id, e.message,
                t.title AS topic_title, t.context_type, t.context_id, t.anonymous_state
           FROM discussion_entries e
           JOIN discussion_topics t ON t.id = e.discussion_topic_id
          WHERE e.id = $1",
    )
    .bind(id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("DiscussionEntry"))
}

async fn entry_author_details(
    c: &RenderCtx<'_>,
    e: &EntryRow,
) -> Result<(String, Option<String>, Option<String>), JobError> {
    let anon = matches!(
        e.anonymous_state.as_deref(),
        Some("partial_anonymity" | "full_anonymity")
    );
    if anon {
        return Ok((
            "Anonymous User".into(),
            Some("https://canvas.instructure.com/images/messages/avatar-50.png".into()),
            None,
        ));
    }
    let Some(uid) = e.user_id else {
        return Ok((String::new(), None, None));
    };
    let (_, short, avatar, email) = load_user_name(c.pool, uid).await?;
    let email_out = if c.author_email_in_notifications {
        email
    } else {
        None
    };
    let avatar_url = avatar.map(|u| {
        if u.starts_with("http://") || u.starts_with("https://") {
            u
        } else {
            format!("{}/{}", c.base_url, u.trim_start_matches('/'))
        }
    });
    Ok((short, avatar_url, email_out))
}

async fn render_announcement_reply(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let e = load_entry(c, c.asset_id).await?;
    let ctx = load_context(c.pool, &e.context_type, e.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&e.context_type))?;
    let cname = if e.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let title = e.topic_title.as_deref().unwrap_or("");
    let msg = e.message.as_deref().unwrap_or("");
    let link = format!(
        "{}/discussion_topics/{}?entry_id={}#entry-{}",
        c.context_prefix(&e.context_type, e.context_id),
        e.discussion_topic_id,
        e.id,
        e.id
    );
    let (author_short, avatar_url, author_email) = entry_author_details(c, &e).await?;
    let subject = format!("New Comment on Announcement {title}: {cname}");
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(ctx.root_account_id)).await;
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!(
                    "New Comment on Announcement {title}, {cname}\n\n{}\n\nMore info at {host}\n",
                    c.strip_and_truncate(msg, 50)
                ),
            ))
        }
        PathKind::Summary => Ok(c.wrap_plain(
            format!("New Comment on Announcement: {title}: {cname}"),
            Some(link),
            format!("\n\n{}\n", mail::truncate_text(&c.html_to_text(msg), 200)),
        )),
        _ => {
            let intro =
                format!("{author_short} posted a new comment on the announcement: {title} for {cname}:");
            let reply_tail = if c.reply_to_enabled {
                format!(
                    "  Comment by replying to this message, or join the conversation using this link: {link}.When allowed, if you need to include an attachment, please log in to Canvas and reply to the announcement."
                )
            } else {
                format!("  Join the conversation using this link: {link}.")
            };
            let text = format!("\n\n{intro}\n\n{}\n\n{reply_tail}\n", c.html_to_text(msg));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the announcement\n  </a>",
                html_escape(&link)
            );
            let card = c.author_card_html(
                &author_short,
                avatar_url.as_deref(),
                author_email.as_deref(),
                true,
                None,
                false,
            );
            let html_reply = if c.reply_to_enabled {
                "<p>Join the conversation using the link below, or comment by replying to this message.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the announcement.</p>"
            } else {
                "<p>Join the conversation using the link below.</p>"
            };
            let html = format!(
                "\n\n\n<p>{}</p>\n\n<p>\n  {}\n</p>\n\n{card}\n\n{html_reply}\n",
                html_escape(&intro),
                c.html_to_simple_html(msg),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_discussion_mention(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (entry_id, mentioned_uid): (i64, Option<i64>) =
        sqlx::query_as("SELECT discussion_entry_id, user_id FROM mentions WHERE id = $1")
            .bind(c.asset_id)
            .fetch_optional(c.pool)
            .await?
            .ok_or_else(|| JobError::not_found("Mention"))?;
    let e = load_entry(c, entry_id).await?;
    let ctx = load_context(c.pool, &e.context_type, e.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&e.context_type))?;
    let cname = if e.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let title = e.topic_title.as_deref().unwrap_or("");
    let msg = e.message.as_deref().unwrap_or("");
    let link = format!(
        "{}/discussion_topics/{}?entry_id={}#entry-{}",
        c.context_prefix(&e.context_type, e.context_id),
        e.discussion_topic_id,
        e.id,
        e.id
    );
    let (author_full, author_short_raw, _, _) = match e.user_id {
        Some(uid) => load_user_name(c.pool, uid).await?,
        None => (String::new(), String::new(), None, None),
    };
    let (_, avatar_url, author_email) = entry_author_details(c, &e).await?;
    // Rails `Message#author_short_name` reads `context.user.short_name`, which on Mention is the mentioned user.
    let card_short = match mentioned_uid {
        Some(uid) => load_user_name(c.pool, uid).await?.1,
        None => author_short_raw.clone(),
    };
    let subject = format!("{author_short_raw} mentioned you in {title}, {cname}");
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("You've been mentioned: {title} by {author_full}\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            format!("You have been mentioned in {title}: {cname}"),
            Some(link),
            format!("\n\n{}\n", mail::truncate_text(&c.html_to_text(msg), 200)),
        )),
        _ => {
            let intro = format!("{author_short_raw} mentioned you in {title}, {cname}:");
            let reply_tail = if c.reply_to_enabled {
                format!(
                    "  Comment by replying to this message, or join the conversation using this link: {link}. When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion."
                )
            } else {
                format!("  Join the conversation using this link: {link}.")
            };
            let text = format!("\n\n{intro}\n\n{}\n\n{reply_tail}\n", c.html_to_text(msg));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to join the conversation\n  </a>",
                html_escape(&link)
            );
            let card = c.author_card_html(
                &card_short,
                avatar_url.as_deref(),
                author_email.as_deref(),
                true,
                None,
                false,
            );
            let html_reply = if c.reply_to_enabled {
                "  <p>\n    Comment by replying to this message, or join the conversation using the link below. When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.\n  </p>"
            } else {
                "    <p>Join the conversation using the link below.</p>"
            };
            let html = format!(
                "\n\n\n{card}\n\n{}\n\n<p>\n{}\n</p>\n\n{html_reply}\n\n",
                html_escape(&intro),
                c.html_to_simple_html(msg),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_new_discussion_entry(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let e = load_entry(c, c.asset_id).await?;
    let ctx = load_context(c.pool, &e.context_type, e.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&e.context_type))?;
    let cname = if e.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let title = e.topic_title.as_deref().unwrap_or("");
    let msg = e.message.as_deref().unwrap_or("");
    let link = format!(
        "{}/discussion_topics/{}?entry_id={}#entry-{}",
        c.context_prefix(&e.context_type, e.context_id),
        e.discussion_topic_id,
        e.id,
        e.id
    );
    let (author_name, avatar_url, author_email) = entry_author_details(c, &e).await?;
    let subject = format!("{author_name} replied to {title}, {cname}");
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("New comment: {title} by {author_name}\n\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            format!("New Comment for {title}: {cname}"),
            Some(link),
            format!("\n\n{}\n", mail::truncate_text(&c.html_to_text(msg), 200)),
        )),
        _ => {
            let intro = format!("{author_name} replied to {title}, {cname}:");
            let reply_tail = if c.reply_to_enabled {
                format!(
                    "  Comment by replying to this message, or join the conversation using this link: {link}. When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion."
                )
            } else {
                format!("  Join the conversation using this link: {link}.")
            };
            let text = format!("\n\n{intro}\n\n{}\n\n{reply_tail}\n\n", c.html_to_text(msg));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to join the conversation\n  </a>",
                html_escape(&link)
            );
            let card = c.author_card_html(
                &author_name,
                avatar_url.as_deref(),
                author_email.as_deref(),
                true,
                None,
                false,
            );
            let html_reply = if c.reply_to_enabled {
                "  <p>Join the conversation using the link below, or comment by replying to this message.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.</p>"
            } else {
                "    <p>Join the conversation using the link below.</p>"
            };
            let html = format!(
                "\n\n\n{card}\n\n<p>{}</p>\n\n<p>\n{}\n</p>\n{html_reply}\n\n",
                html_escape(&intro),
                c.html_to_simple_html(msg),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_new_discussion_topic(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let t = load_topic(c, c.asset_id).await?;
    let ctx = load_context(c.pool, &t.context_type, t.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&t.context_type))?;
    let cname = if t.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let title = t.title.as_deref().unwrap_or("");
    let msg = t.message.as_deref().unwrap_or("");
    let link = format!(
        "{}/discussion_topics/{}",
        c.context_prefix(&t.context_type, t.context_id),
        t.id
    );
    let subject = format!("New Discussion - {title}: {cname}");
    let available = t.workflow_state == "active" && !t.locked;
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(ctx.root_account_id)).await;
            let body_snippet = if available {
                c.strip_and_truncate(msg, 50)
            } else {
                "Content not available".into()
            };
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!("New Topic for {cname}\n{title}\n\n    {body_snippet}\n\nMore info at {host}\n"),
            ))
        }
        PathKind::Summary => {
            let body = if available {
                mail::truncate_text(&c.html_to_text(msg), 200)
            } else {
                "Discussion content is locked or not yet available".into()
            };
            Ok(c.wrap_plain(subject, Some(link), format!("\n\n  {body}\n")))
        }
        _ => {
            let text_content = if available {
                c.html_to_text(msg)
            } else {
                "Discussion content is locked or not yet available".into()
            };
            let mut text = format!(
                "\n\nA new discussion has been started that may be interesting to you:\n\n{title}\n\n  {text_content}\n\n"
            );
            if let Some(aid) = t.attachment_id {
                let dl = format!(
                    "{}/files/{aid}/download",
                    c.context_prefix(&t.context_type, t.context_id)
                );
                let aname = t.attachment_name.as_deref().unwrap_or("");
                let asize = readable_size(t.attachment_size);
                text.push_str(&format!("File Included: {aname} - {asize}\n  {dl}\n\n"));
            }
            text.push_str(&format!("Join the conversation here:\n{link}\n"));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to join the conversation\n  </a>",
                html_escape(&link)
            );
            let html_content = if available {
                c.html_to_simple_html(msg)
            } else {
                "Discussion content is locked or not yet available".into()
            };
            let mut html = format!(
                "\n\n\n<p>A new discussion has been started that may be interesting to you:</p>\n\n<p><strong>{}</strong></p>\n\n  {html_content}\n",
                html_escape(title)
            );
            if let Some(aid) = t.attachment_id {
                let dl = format!(
                    "{}/files/{aid}/download",
                    c.context_prefix(&t.context_type, t.context_id)
                );
                let aname = t.attachment_name.as_deref().unwrap_or("");
                let asize = readable_size(t.attachment_size);
                html.push_str(&format!(
                    "\n  <div style=\"margin-top: 20px; padding: 10px; border: 1px solid #f1f1f1; background-color: #f3f3f3;\">\n      <p style=\"margin: 0px;\">Attached File</p>\n      <ul style=\"padding-left: 20px;\">\n          <li>{} - {}\n              <a href=\"  {}\">[download]</a></li>\n      </ul>\n  </div>\n",
                    html_escape(aname),
                    html_escape(&asize),
                    html_escape(&dl),
                ));
            }
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_reported_reply(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let e = load_entry(c, c.asset_id).await?;
    let ctx = load_context(c.pool, &e.context_type, e.context_id)
        .await?
        .ok_or_else(|| JobError::not_found(&e.context_type))?;
    let cname = if e.context_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let title = e.topic_title.as_deref().unwrap_or("");
    let msg = e.message.as_deref().unwrap_or("");
    let report_type = c.data.string("report_type").unwrap_or_default();
    let link = format!(
        "{}/discussion_topics/{}?entry_id={}#entry-{}",
        c.context_prefix(&e.context_type, e.context_id),
        e.discussion_topic_id,
        e.id,
        e.id
    );
    let (author_name, avatar_url, _) = entry_author_details(c, &e).await?;
    let subject = format!("Reported reply in {title}, {cname}");
    match path {
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link),
            format!("\n\n{}\n", mail::truncate_text(&c.html_to_text(msg), 200)),
        )),
        _ => {
            let intro = format!("Reported as {report_type}: {author_name}, {cname}");
            let text = format!(
                "\n\n{intro}\n\n{}\n\nView the discussion: {link}.\n",
                c.html_to_text(msg)
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click to view the discussion\n  </a>",
                html_escape(&link)
            );
            let card = c.author_card_html(
                &author_name,
                avatar_url.as_deref(),
                None,
                false,
                None,
                false,
            );
            let html = format!(
                "\n\n\n{card}\n\n{}\n\n<p>\n{}\n</p>\n\nView the reply in the discussion using the link below.\n\n",
                html_escape(&intro),
                c.html_to_simple_html(msg),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}
