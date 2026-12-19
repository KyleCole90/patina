//! DelayedMessage.summarize consumes the stored, already rendered snippets.
use super::{Env, JobError, R, job_error, service_call};
use canvas_db::notify_store::{self as store, Rendered};
use canvas_web_core::{
    api::outgoing_mail, i18n, notifications as mail, redirect::html_escape, routes::auth::otp_mail,
};
use chrono::{Datelike, NaiveDateTime};
use indexmap::IndexMap;
use sqlx::FromRow;
use std::fmt::Write;

#[derive(Default, FromRow)]
struct Item {
    context_type: String,
    context_id: i64,
    notification_id: i64,
    category: String,
    channel: Option<i64>,
    root: Option<i64>,
    frequency: String,
    send_at: Option<NaiveDateTime>,
    link: String,
    topic: String,
    summary: String,
}

fn order(category: &str) -> u8 {
    match category {
        "Announcement" => 1,
        "Grading" => 3,
        "Late Grading" => 4,
        "Registration" => 5,
        "Invitation" => 6,
        "Grading Policies" => 7,
        "Submission Comment" => 8,
        _ => 9,
    }
}

async fn context(env: &Env<'_>, item: &Item) -> Result<Option<Option<i64>>, JobError> {
    // A removed association has no course. It can't be the summary's
    // message context, but its stored snippet can accompany another item.
    let query = match item.context_type.as_str() {
        "Course" => "SELECT id FROM courses WHERE id=$1",
        "User" => "SELECT NULL::bigint FROM users WHERE id=$1",
        "Account" => "SELECT NULL::bigint FROM accounts WHERE id=$1",
        "AccountNotification" => "SELECT NULL::bigint FROM account_notifications WHERE id=$1",
        "ConversationMessage" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM conversation_messages WHERE id=$1"
        }
        "Conversation" => "SELECT NULL::bigint FROM conversations WHERE id=$1",
        "Submission" => "SELECT course_id FROM submissions WHERE id=$1",
        "SubmissionComment" => {
            "SELECT COALESCE(c.context_id,s.course_id) FROM submission_comments c LEFT JOIN submissions s ON c.submission_id=s.id WHERE c.id=$1"
        }
        "Enrollment" => "SELECT course_id FROM enrollments WHERE id=$1",
        "DiscussionEntry" => {
            "SELECT CASE WHEN t.context_type='Course' THEN t.context_id END FROM discussion_entries e LEFT JOIN discussion_topics t ON t.id=e.discussion_topic_id WHERE e.id=$1"
        }
        "Mention" => {
            "SELECT CASE WHEN t.context_type='Course' THEN t.context_id END FROM mentions m LEFT JOIN discussion_entries e ON m.discussion_entry_id=e.id LEFT JOIN discussion_topics t ON t.id=e.discussion_topic_id WHERE m.id=$1"
        }
        "AssessmentRequest" => {
            "SELECT s.course_id FROM assessment_requests a LEFT JOIN submissions s ON a.asset_type='Submission' AND a.asset_id=s.id WHERE a.id=$1"
        }
        "GroupMembership" => "SELECT NULL::bigint FROM group_memberships WHERE id=$1",
        "AppointmentGroup" => {
            "SELECT (SELECT CASE WHEN context_type='Course' THEN context_id END FROM appointment_group_contexts WHERE appointment_group_id=$1 ORDER BY id LIMIT 1) FROM appointment_groups WHERE id=$1"
        }
        "Group" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM groups WHERE id=$1"
        }
        "Assignment" | "SubAssignment" | "PeerReviewSubAssignment" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM assignments WHERE id=$1"
        }
        "Attachment" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM attachments WHERE id=$1"
        }
        "Announcement" | "DiscussionTopic" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM discussion_topics WHERE id=$1"
        }
        "CalendarEvent" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM calendar_events WHERE id=$1"
        }
        "WikiPage" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM wiki_pages WHERE id=$1"
        }
        "WebConference" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM web_conferences WHERE id=$1"
        }
        "Collaboration" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM collaborations WHERE id=$1"
        }
        "Quizzes::Quiz" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM quizzes WHERE id=$1"
        }
        "AssignmentOverride" => "SELECT NULL::bigint FROM assignment_overrides WHERE id=$1",
        "AccountUser" => "SELECT NULL::bigint FROM account_users WHERE id=$1",
        "AccountReport" => "SELECT NULL::bigint FROM account_reports WHERE id=$1",
        "CommunicationChannel" => "SELECT NULL::bigint FROM communication_channels WHERE id=$1",
        "MasterCourses::MasterMigration" => {
            "SELECT NULL::bigint FROM master_courses_master_migrations WHERE id=$1"
        }
        "Collaborator" => {
            "SELECT CASE WHEN c.context_type='Course' THEN c.context_id END FROM collaborators r LEFT JOIN collaborations c ON r.collaboration_id=c.id WHERE r.id=$1"
        }
        "ContentMigration" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM content_migrations WHERE id=$1"
        }
        "Alert" => {
            "SELECT CASE WHEN context_type='Course' THEN context_id END FROM alerts WHERE id=$1"
        }
        "Quizzes::QuizSubmission" => {
            "SELECT CASE WHEN q.context_type='Course' THEN q.context_id END FROM quiz_submissions s LEFT JOIN quizzes q ON s.quiz_id=q.id WHERE s.id=$1"
        }
        "Quizzes::QuizRegradeRun" => "SELECT NULL::bigint FROM quiz_regrade_runs WHERE id=$1",
        other => return Err(JobError::new(format!("unsupported digest context {other}"))),
    };
    Ok(sqlx::query_scalar(query)
        .bind(item.context_id)
        .fetch_optional(env.pool)
        .await?)
}

fn latest(items: Vec<Item>) -> Vec<Item> {
    let mut unique = IndexMap::new();
    for item in items {
        unique.insert(
            (
                item.context_type.clone(),
                item.context_id,
                item.notification_id,
            ),
            item,
        );
    }
    let mut items: Vec<_> = unique.into_values().collect();
    items.sort_by(|a, b| (order(&a.category), &a.category).cmp(&(order(&b.category), &b.category)));
    items
}

pub(super) async fn summarize(
    env: &Env<'_>,
    shard_id: Option<i64>,
    args: &[R],
) -> Result<(), JobError> {
    let ids = args
        .iter()
        .map(|v| {
            super::string_id(v)
                .parse()
                .map_err(|_| JobError::new("invalid delayed message id"))
        })
        .collect::<Result<Vec<i64>, _>>()?;
    let mut items = sqlx::query_as::<_, Item>(
        "SELECT d.context_type,d.context_id,d.notification_id,''::text AS category,
           CASE WHEN c.workflow_state='active' AND COALESCE(c.bounce_count,0)<1 THEN c.id END AS channel,
           d.root_account_id AS root,COALESCE(d.frequency,'') AS frequency,d.send_at,
           COALESCE(d.link,'') AS link,COALESCE(d.name_of_topic,'') AS topic,COALESCE(d.summary,'') AS summary
           FROM delayed_messages d
           LEFT JOIN communication_channels c ON d.communication_channel_id=c.id
           WHERE d.id=ANY($1) ORDER BY d.id",
    )
    .bind(ids)
    .fetch_all(env.pool)
    .await?;
    let nids: Vec<i64> = items.iter().map(|i| i.notification_id).collect();
    if !nids.is_empty() {
        let login = env.login_pool();
        let cats: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, category FROM public.notifications WHERE id = ANY($1)",
        )
        .bind(&nids)
        .fetch_all(&login)
        .await?;
        let cat_map: std::collections::HashMap<i64, String> = cats
            .into_iter()
            .map(|(id, c)| (id, c.unwrap_or_default()))
            .collect();
        items.retain(|i| cat_map.contains_key(&i.notification_id));
        for item in &mut items {
            if let Some(c) = cat_map.get(&item.notification_id) {
                item.category = c.clone();
            }
        }
    }
    let items = latest(items);
    let Some(channel) = items.iter().find_map(|i| i.channel) else {
        return Ok(());
    };
    let (user,to,path,locale):(i64,String,String,Option<String>)=sqlx::query_as(
        "SELECT c.user_id,c.path,c.path_type,u.locale FROM communication_channels c JOIN users u ON c.user_id=u.id WHERE c.id=$1")
        .bind(channel).fetch_one(env.pool).await?;
    let mut first = None;
    let mut courses = Vec::new();
    for item in &items {
        let ctx = context(env, item).await?;
        if ctx.is_some() && first.is_none() {
            first = Some((item.context_type.clone(), item.context_id));
        }
        courses.push(ctx.flatten());
    }
    let Some((kind, id)) = first else {
        return Ok(());
    };
    let course_ids: Vec<_> = courses.iter().flatten().copied().collect();
    let active:Vec<i64>=sqlx::query_scalar(
        "SELECT course_id FROM (SELECT DISTINCT ON(course_id) course_id,workflow_state FROM enrollments
           WHERE user_id=$1 AND course_id=ANY($2) ORDER BY course_id,id DESC) latest WHERE workflow_state='active'")
        .bind(user).bind(course_ids).fetch_all(env.pool).await?;
    let selected: Vec<_> = items
        .into_iter()
        .zip(courses)
        .filter_map(|(item, cid)| cid.is_none_or(|c| active.contains(&c)).then_some(item))
        .collect();
    let Some(first) = selected.first() else {
        return Ok(());
    };
    let root = first.root;
    let account = match root {
        Some(a) => a,
        None => {
            canvas_web_core::site_admin::default_at(super::super::app(), env.now())
                .await
                .map_err(job_error)?
                .id
        }
    };
    let service = service_call(env, account).await?;
    let base = mail::base_url(&service.ctx);
    let locale = match locale {
        Some(l) => l,
        None => sqlx::query_scalar::<_, Option<String>>(
            "SELECT default_locale FROM accounts WHERE id=$1",
        )
        .bind(root)
        .fetch_optional(env.pool)
        .await?
        .flatten()
        .unwrap_or_else(|| "en".into()),
    };
    let login = env.login_pool();
    let mut notification = store::notification_by_name(&login, "Summaries")
        .await?
        .ok_or_else(|| JobError::not_found("Summaries"))?;
    notification.delay_for = Some(0);
    let now = env.now();
    let mut rendered = render(&selected, &base, &locale, now, &path)?;
    // `Message#infer_from_name` for the Summaries category
    rendered.from_name = Some(
        mail::outgoing_email_default_name(env.pool, root.unwrap_or(0))
            .await
            .map_err(job_error)?,
    );
    let iso = now.date().iso_week();
    let table = format!("messages_{}_{:02}", iso.year(), iso.week());
    let to_email = matches!(path.as_str(), "email" | "sms");
    let body_text = if path == "email" {
        rendered.body.as_str()
    } else {
        rendered
            .body
            .rsplit_once("\n\n\n\n\n\n________________________________________\n\n")
            .map_or(rendered.body.as_str(), |(b, _)| b)
    };
    let msg_id: i64 = sqlx::query_scalar(&format!(
        "INSERT INTO {table} (id, \"to\", \"from\", subject, delay_for, dispatch_at, workflow_state, notification_id,
            communication_channel_id, context_id, context_type, user_id, created_at, updated_at, notification_name,
            url, path_type, from_name, to_email, root_account_id, body, html_body, reply_to_name)
         VALUES (nextval('messages_id_seq'), $1, $2, $3, 0, $4, 'staged', $5, $6, $7, $8, $9, $4, $4, $10,
            $11, $12, $13, $14, $15, $16, $17, $18) RETURNING id"
    ))
    .bind(&to)
    .bind(otp_mail::from_address(outgoing_mail::config()))
    .bind(&rendered.subject)
    .bind(now)
    .bind(notification.id)
    .bind(channel)
    .bind(id)
    .bind(&kind)
    .bind(user)
    .bind(&notification.name)
    .bind(&rendered.url)
    .bind(&path)
    .bind(&rendered.from_name)
    .bind(to_email.then_some(true))
    .bind(root)
    .bind(body_text)
    .bind((path == "email").then_some(&rendered.html_body))
    .bind(&rendered.reply_to_name)
    .fetch_one(env.pool)
    .await?;
    super::delayed::enqueue_dispatch_for_shard(env, shard_id, &[msg_id], now, now).await?;
    Ok(())
}

fn render(
    items: &[Item],
    base: &str,
    locale: &str,
    now: NaiveDateTime,
    path: &str,
) -> Result<Rendered, JobError> {
    let dashboard = format!("{base}/");
    let profile = format!("{base}/profile/communication");
    let mut message = Rendered {
        subject: i18n::t(
            locale,
            "messages.summaries.email.subject",
            "Recent Canvas Notifications",
            &[],
        ),
        body: String::new(),
        html_body: String::new(),
        url: Some(dashboard.clone()),
        from_name: None,
        reply_to_name: None,
    };
    if path == "sms" {
        message.body = i18n::t(
            locale,
            "messages.summaries.sms.notifications_sms",
            "%{notifications_count} new notifications at %{url}",
            &[
                ("notifications_count", &items.len().to_string()),
                ("url", &profile),
            ],
        );
        message.url = Some(profile);
        return Ok(message);
    }
    let item = items
        .iter()
        .find(|i| i.frequency == "weekly")
        .unwrap_or(&items[0]);
    let date = item.send_at.map_or_else(
        || i18n::t(locale, "date.days.today_lower", "today", &[]),
        |d| i18n::date_string(locale, d, now),
    );
    let (key, default) = if item.frequency == "weekly" {
        (
            "weekly_body",
            "You're signed up to receive a weekly report of some notifications from your Canvas account.  Below is the report for the week ending %{date}:",
        )
    } else {
        (
            "daily_body",
            "You're signed up to receive a daily report of some notifications from your Canvas account.  Below is the report for %{date}:",
        )
    };
    let intro = i18n::t(
        locale,
        &format!("messages.summaries.email.{key}"),
        default,
        &[("date", &date)],
    );
    let html_intro = i18n::t(
        locale,
        &format!("messages.summaries.email.html.{key}"),
        default,
        &[("date", &date)],
    );
    let view = i18n::t(
        locale,
        "messages.summaries.email.html.view",
        "Click to view",
        &[],
    );
    let mut body = format!("  {intro}\n\n");
    let mut html = format!("\n  <p>{}</p>\n\n", html_escape(&html_intro));
    let plain = |s: &str| {
        canvas_a11y::html_text::message_text(s, &dashboard)
            .map_err(|e| JobError::new(format!("digest text: {e:?}")))
    };
    for item in items {
        let text = plain(&item.summary)?.replace('\n', "\n    ");
        let _ = writeln!(
            body,
            "--------------------------------\n\n{}\n\n    {text}\n\n    {}",
            item.topic, item.link
        );
        let content = canvas_a11y::sanitize::html_to_simple_html(&item.summary, false, &dashboard)
            .map_err(|e| JobError::new(format!("digest HTML: {e:?}")))?;
        let _ = writeln!(
            html,
            "  <p><strong>{}</strong></p>\n  <p>{content}</p>\n  <p><a href=\"{}\">{}</a></p>",
            html_escape(&plain(&item.topic)?),
            html_escape(&item.link),
            html_escape(&view)
        );
    }
    let settings = i18n::t(
        locale,
        "messages.summaries.email.notifications_link",
        "You can change your notification settings by visiting the following page:",
        &[],
    );
    let _ = writeln!(body, "\n\n{settings}\n{profile}");
    message.body = mail::with_footer_loc(base, locale, &body);
    message.html_body = mail::layout_loc(base, locale, &html, None);
    Ok(message)
}

#[test]
fn digest_replaces_duplicates_and_sorts_announcements_before_grades() {
    let item = |id, category: &str, topic: &str| Item {
        context_type: "User".into(),
        context_id: 1,
        notification_id: id,
        category: category.into(),
        topic: topic.into(),
        summary: format!("<p>{topic}</p>"),
        link: format!("http://localhost/view/{id}"),
        frequency: "daily".into(),
        ..Default::default()
    };
    let items = latest(vec![
        item(1, "Grading", "old"),
        item(1, "Grading", "new"),
        item(2, "Announcement", "first"),
    ]);
    assert_eq!(items.len(), 2);
    let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 12)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let daily = render(&items, "http://localhost", "en", now, "email").unwrap();
    assert!(daily.body.contains("daily report"));
    assert!(daily.body.find("first").unwrap() < daily.body.find("new").unwrap());
    assert!(!daily.html_body.contains("<strong>old</strong>"));
    let mut weekly_items = items;
    weekly_items[1].frequency = "weekly".into();
    let weekly = render(&weekly_items, "http://localhost", "en", now, "email").unwrap();
    assert!(weekly.body.contains("weekly report"));
    assert!(weekly.html_body.contains("<strong>new</strong>"));
}
