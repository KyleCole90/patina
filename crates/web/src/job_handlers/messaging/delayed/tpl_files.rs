//! Group 7 notification templates: content exports, broken link errors, files,
//! account reports, web conferences, and summaries (10 templates).

use canvas_jobs::worker::JobError;
use canvas_web_core::redirect::html_escape;

use super::ctx::{PathKind, RenderCtx, RenderedParts, load_context, readable_size};

const NOTIFICATION_MAX_DISPLAY: usize = 25;

pub(super) async fn render(
    c: &RenderCtx<'_>,
    slug: &str,
    path: PathKind,
) -> Result<Option<RenderedParts>, JobError> {
    let out = match slug {
        "content_export_failed" => render_content_export(c, path, false).await?,
        "content_export_finished" => render_content_export(c, path, true).await?,
        "content_link_error" => render_content_link_error(c, path).await?,
        "new_file_added" => render_new_file_added(c, path).await?,
        "new_files_added" => render_new_files_added(c, path).await?,
        "report_generated" => render_report(c, path, true).await?,
        "report_generation_failed" => render_report(c, path, false).await?,
        "web_conference_invitation" => render_web_conference(c, path, false).await?,
        "web_conference_recording_ready" => render_web_conference(c, path, true).await?,
        "summaries" => render_summaries_fallback(c, path),
        _ => return Ok(None),
    };
    Ok(Some(out))
}

async fn render_content_export(
    c: &RenderCtx<'_>,
    path: PathKind,
    finished: bool,
) -> Result<RenderedParts, JobError> {
    let (export_type, ctx_type, ctx_id): (Option<String>, String, i64) = sqlx::query_as(
        "SELECT export_type, context_type, context_id FROM content_exports WHERE id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("ContentExport"))?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = if ctx_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let link = match (c.asset_class, export_type.as_deref()) {
        ("WebZipExport", _) | (_, Some("zip")) => {
            format!("{}/courses/{ctx_id}/offline_web_exports", c.base_url)
        }
        ("EpubExport", _) | (_, Some("epub")) => format!("{}/epub_exports", c.base_url),
        _ => format!("{}/content_exports", c.context_prefix(&ctx_type, ctx_id)),
    };
    if finished {
        let subject = format!("Course Export Finished: {cname}");
        let text = format!(
            "\n\nYour content export for \"{cname}\" has finished.\n\n{link}\n"
        );
        if path != PathKind::Email {
            return Ok(c.wrap_plain(subject, Some(link), text));
        }
        let html = format!(
            "\n<p>Your course export for <em>{}</em> has finished.</p>\n\n<p><a href=\"{}\">Click to view exports</a></p>\n",
            html_escape(&cname),
            html_escape(&link)
        );
        Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
    } else {
        let subject = format!("Course Export Failed: {cname}");
        let ident = format!("{}:{}", c.asset_class, c.asset_id);
        let text = format!(
            "\n\nThere was a problem exporting the course \"{cname}\".\nPlease notify your system administrator, and give them the following export identifier: \"{ident}\".\n\n\n{link}\n"
        );
        if path != PathKind::Email {
            return Ok(c.wrap_plain(subject, Some(link), text));
        }
        let footer = format!(
            "<a href=\"{}\">\n    Click to view exports\n  </a>",
            html_escape(&link)
        );
        let html = format!(
            "\n\n\n<p>\nThere was a problem exporting the course <em>{}</em>.\nPlease notify your system administrator, and give them the following export identifier:\n\n</p>\n\n<p><strong>{}</strong></p>\n",
            html_escape(&cname),
            html_escape(&ident)
        );
        Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
    }
}

async fn load_link_error_asset(c: &RenderCtx<'_>) -> Result<(String, String, i64, String), JobError> {
    let (title, ctx_type, ctx_id, link) = match c.asset_class {
        "Quizzes::Quiz" => {
            let (t, ct, cid): (String, String, i64) = sqlx::query_as(
                "SELECT COALESCE(title, ''), context_type, context_id FROM quizzes WHERE id = $1",
            )
            .bind(c.asset_id)
            .fetch_optional(c.pool)
            .await?
            .ok_or_else(|| JobError::not_found("Quizzes::Quiz"))?;
            let l = format!("{}/quizzes/{}", c.context_prefix(&ct, cid), c.asset_id);
            (t, ct, cid, l)
        }
        "Assignment" => {
            let (t, ct, cid): (String, String, i64) = sqlx::query_as(
                "SELECT COALESCE(title, ''), context_type, context_id FROM assignments WHERE id = $1",
            )
            .bind(c.asset_id)
            .fetch_optional(c.pool)
            .await?
            .ok_or_else(|| JobError::not_found("Assignment"))?;
            let l = format!("{}/assignments/{}", c.context_prefix(&ct, cid), c.asset_id);
            (t, ct, cid, l)
        }
        "DiscussionTopic" | "Announcement" => {
            let (t, ct, cid): (String, String, i64) = sqlx::query_as(
                "SELECT COALESCE(title, ''), context_type, context_id FROM discussion_topics WHERE id = $1",
            )
            .bind(c.asset_id)
            .fetch_optional(c.pool)
            .await?
            .ok_or_else(|| JobError::not_found(c.asset_class))?;
            let l = format!("{}/discussion_topics/{}", c.context_prefix(&ct, cid), c.asset_id);
            (t, ct, cid, l)
        }
        "WikiPage" => {
            let (t, url, ct, cid): (String, String, String, i64) = sqlx::query_as(
                "SELECT COALESCE(wp.title, ''), COALESCE(wp.url, ''), wp.context_type, wp.context_id
                   FROM wiki_pages wp WHERE wp.id = $1",
            )
            .bind(c.asset_id)
            .fetch_optional(c.pool)
            .await?
            .ok_or_else(|| JobError::not_found("WikiPage"))?;
            let l = format!("{}/pages/{url}", c.context_prefix(&ct, cid));
            (t, ct, cid, l)
        }
        _ => {
            let cid = c.data.i64("course_id").unwrap_or(c.asset_id);
            let l = format!("{}/courses/{cid}", c.base_url);
            (String::new(), "Course".into(), cid, l)
        }
    };
    Ok((title, ctx_type, ctx_id, link))
}

async fn render_content_link_error(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (title, ctx_type, ctx_id, link) = load_link_error_asset(c).await?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = if ctx_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let anchor = c.data.string("anchor").unwrap_or_default();
    let bad_url = c.data.string("url").unwrap_or_default();
    let location = c.data.string("location").unwrap_or_default();
    let err_type = c.data.str("error_type").unwrap_or("");
    let validator_link = format!("{}/courses/{ctx_id}/link_validator", c.base_url);

    let msg_for = |bad_link: &str, asset_link: &str| match err_type {
        "unpublished_item" => {
            format!("Students are attempting to access unpublished content, {bad_link}, in {asset_link}.")
        }
        "deleted" => {
            format!("Students are clicking on {bad_link} to content that has been removed in {asset_link}.")
        }
        "course_mismatch" => {
            format!("In {asset_link}, students are clicking {bad_link} to content in a different course.")
        }
        "inaccessible" => {
            format!("In {asset_link}, students are clicking {bad_link} to content they cannot access.")
        }
        _ => {
            format!("In {asset_link}, students are clicking {bad_link} to a non-existent page in your course.")
        }
    };
    let plain_bad = format!("\"{anchor}\" ({bad_url})");
    let plain_display = msg_for(&plain_bad, &location);
    let html_bad = format!("<a href='{}'>{}</a>", html_escape(&bad_url), html_escape(&anchor));
    let html_asset = format!("<a href='{}'>{}</a>", html_escape(&location), html_escape(&title));
    let html_display = msg_for(&html_bad, &html_asset);

    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("{plain_display}\n\nTo check for other broken links, visit {validator_link}\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            format!("Content Link Error - {title}"),
            Some(validator_link),
            format!("\n\n{html_display}\n\nTo check for other broken links, visit the Course Link Validator\n"),
        )),
        _ => {
            let subject = format!("Content Link Error - {title}, {cname}");
            let text = format!(
                "\n\n{plain_display}\n\nTo check for other broken links, visit {validator_link}\n"
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let vlink_html = format!(
                "<a href=\"{}\">Course Link Validator</a>",
                html_escape(&validator_link)
            );
            let html = format!(
                "\n\n<p>\n  {html_display}\n</p>\n<p>\n  To check for other broken links, visit the {vlink_html}\n</p>\n"
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
        }
    }
}

async fn load_attachment(c: &RenderCtx<'_>) -> Result<(String, Option<i64>, String, i64), JobError> {
    sqlx::query_as(
        "SELECT COALESCE(display_name, ''), size, context_type, context_id FROM attachments WHERE id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Attachment"))
}

async fn render_new_file_added(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (title, size, ctx_type, ctx_id) = load_attachment(c).await?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = if ctx_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let link = format!("{}/files/{}", c.context_prefix(&ctx_type, ctx_id), c.asset_id);
    let rsize = readable_size(size);
    let subject = format!("New File Added: {title}, {cname}");
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            Some(link.clone()),
            format!("New file added for {cname}\n{title} ({rsize})\n\nMore info at {link}\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(subject, Some(link), format!("\n\n{title}\n{rsize}\n"))),
        _ => {
            let text = format!(
                "A new file has been added for the course, {cname}:\n\n{title} ({rsize})\n\nYou can view it here\n{link}\n"
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!("<a href=\"{}\">\n    Click to view\n  </a>", html_escape(&link));
            let html = format!(
                "\n\n\n<p>A new file has been added for the course, {}:</p>\n\n<p>{} <span style=\"font-size: 11px; color: #777;\">({})</span></p>\n",
                html_escape(&cname),
                html_escape(&title),
                html_escape(&rsize),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_new_files_added(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (_, _, ctx_type, ctx_id) = load_attachment(c).await?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = if ctx_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let link = format!("{}/files", c.context_prefix(&ctx_type, ctx_id));
    let names = c.data.strings("display_names");
    let count = c.data.i64("count").unwrap_or(names.len() as i64) as usize;
    let shown: Vec<&str> = names
        .iter()
        .take(NOTIFICATION_MAX_DISPLAY)
        .map(String::as_str)
        .collect();
    let subject = format!("{count} new files added for the course, {cname}");
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            Some(link.clone()),
            format!("{count} new files added for {cname}.\nMore info at {link}"),
        )),
        PathKind::Summary => {
            let mut body = format!(
                "{count} new files added for {cname}:\n\n{}.\n",
                shown.join(", ")
            );
            if count > NOTIFICATION_MAX_DISPLAY {
                body.push_str(&format!("\n  The first {NOTIFICATION_MAX_DISPLAY} files are listed.\n"));
            }
            body.push_str(&format!("\nYou can view them here\n{link}"));
            Ok(c.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let mut text = format!("\n{count} new files have been added for the course, {cname}:\n\n");
            let mut html = format!(
                "\n\n\n<p>{count} new files have been added for the course, {}:</p>\n\n<ul>\n",
                html_escape(&cname)
            );
            for title in &shown {
                text.push_str(&format!("  {title}\n"));
                html.push_str(&format!("    <li>{}</li>\n", html_escape(title)));
            }
            html.push_str("</ul>\n");
            if count > NOTIFICATION_MAX_DISPLAY {
                text.push_str(&format!(
                    "\n  The first {NOTIFICATION_MAX_DISPLAY} files are listed above. Click below to view all files.\n"
                ));
                html.push_str(&format!(
                    "<p>The first {NOTIFICATION_MAX_DISPLAY} files are listed above. Click below to view all files.</p>\n"
                ));
            }
            text.push_str(&format!("\nYou can view them here\n{link}\n\n"));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    You can view them here\n  </a>",
                html_escape(&link)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_report(
    c: &RenderCtx<'_>,
    path: PathKind,
    succeeded: bool,
) -> Result<RenderedParts, JobError> {
    let (account_id, attachment_id, message): (i64, Option<i64>, Option<String>) = sqlx::query_as(
        "SELECT account_id, attachment_id, message FROM account_reports WHERE id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("AccountReport"))?;
    let msg = message.as_deref().unwrap_or("");
    if succeeded {
        let aid = attachment_id.unwrap_or(0);
        let link = format!("{}/accounts/{account_id}/files/{aid}/download", c.base_url);
        let subject = "Report Generated".to_owned();
        let text = format!(
            "\n  \n\n{msg}\n\n\nClick here to download the report:\n{link}\n"
        );
        if path != PathKind::Email {
            return Ok(c.wrap_plain(subject, Some(link), text));
        }
        let footer = format!(
            "<a href=\"{}\">\n    Click here to download the report\n  </a>",
            html_escape(&link)
        );
        let html = format!(
            "\n  \n\n\n<p><strong>Report Generated</strong></p>\n\n<p>{}</p>\n",
            html_escape(msg)
        );
        Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
    } else {
        let link = format!("{}/accounts/{account_id}", c.base_url);
        let subject = "Report Generation Failed".to_owned();
        let text = format!("\n\n{msg}\n");
        if path != PathKind::Email {
            return Ok(c.wrap_plain(subject, Some(link), text));
        }
        let html = format!(
            "\n\n<p><strong>Report Generation Failed</strong></p>\n\n<p>{}</p>\n",
            html_escape(msg)
        );
        Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
    }
}

async fn render_web_conference(
    c: &RenderCtx<'_>,
    path: PathKind,
    recording_ready: bool,
) -> Result<RenderedParts, JobError> {
    let (title, ctx_type, ctx_id): (String, String, i64) = sqlx::query_as(
        "SELECT COALESCE(title, ''), context_type, context_id FROM web_conferences WHERE id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("WebConference"))?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = if ctx_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let link = format!("{}/conferences", c.context_prefix(&ctx_type, ctx_id));
    let host = c.context_host(Some(ctx.root_account_id)).await;
    let (subject, sentence, sms_sentence) = if recording_ready {
        (
            format!("Web Conference Recording Ready: {cname}"),
            format!("Your recording of {title} for {cname} is ready."),
            format!("Your recording of {title} for {cname} is ready."),
        )
    } else {
        (
            format!("Web Conference Invitation: {cname}"),
            format!("You've been invited to participate in a web conference, {title} for {cname}."),
            format!("You were invited to join a web conference, {title} for {cname}."),
        )
    };
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("{sms_sentence}\n\nMore info at {host}\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(subject, Some(link), format!("\n\n{sentence}\n"))),
        _ => {
            let text = format!("\n\n{sentence}\n\nYou can see the details here: {link}\n");
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to see the details\n  </a>",
                html_escape(&link)
            );
            let html = format!("\n\n\n<p>{}</p>\n", html_escape(&sentence));
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

fn render_summaries_fallback(c: &RenderCtx<'_>, path: PathKind) -> RenderedParts {
    let link = c.dashboard_url();
    let profile = format!("{}/profile/communication", c.base_url);
    let subject = "Recent Canvas Notifications".to_owned();
    if matches!(path, PathKind::Sms | PathKind::Slack) {
        return c.wrap_plain(
            "Canvas Alert".into(),
            Some(profile.clone()),
            format!("0 new notifications at {profile}\n"),
        );
    }
    let intro = "You're signed up to receive a daily report of some notifications from your Canvas account.  Below is the report for today:";
    let text = format!(
        "  {intro}\n\n\n\nYou can change your notification settings by visiting the following page:\n{profile}\n"
    );
    if path != PathKind::Email {
        return c.wrap_plain(subject, Some(link), text);
    }
    let html = format!("\n\n\n  <p>{intro}</p>\n\n");
    c.wrap_email(subject, Some(link), &text, Some(&html), None, false)
}
