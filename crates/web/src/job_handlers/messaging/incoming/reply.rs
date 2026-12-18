//! `IncomingMail::MessageHandler` reply dispatch and NDR bounce handling
//! across all 6 replyable context models (`Conversation`, `ConversationMessage`,
//! `DiscussionTopic` / `Announcement`, `DiscussionEntry`, `Mention`,
//! `SubmissionComment`).

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use canvas_core::id::GlobalId;
use canvas_db::{graphql_wave7 as entries, inbox_store, users_rows::incoming as db};
use canvas_jobs::ruby::{self, RubyJob, RubyOptions};
use canvas_jobs::worker::{Env, JobError};
use canvas_policy::coursework_facts::{CourseworkScope, DiscussionEntry};
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use canvas_web_core::api::{Call as WebCall, Fallback};
use canvas_web_core::routes::auth::otp_mail;
use canvas_web_core::routes::discussions::{self, DiscPerm, ResolvedContext};
use canvas_web_core::routes::inbox::{conversations, serialize};
use chrono::{NaiveDateTime, TimeDelta};
use sqlx::PgPool;

use super::super::{dispatch, job_error, service_call};
use super::mime::ParsedMail;

const MAX_TEXT_LEN: usize = 65_535;

static PROCESSED_IDS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub(super) struct ParsedTag {
    pub secure_id: String,
    pub original_message_id: String,
    pub timestamp: Option<i64>,
}

pub(super) fn parse_tag(tag: &str) -> Option<ParsedTag> {
    let (secure_id, rest) = tag.split_once('-')?;
    if secure_id.is_empty() || !secure_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (msg_id, ts) = match rest.split_once('-') {
        Some((id, ts_str)) => {
            if ts_str.is_empty() || !ts_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (id, Some(ts_str.parse::<i64>().ok()?))
        }
        None => (rest, None),
    };
    if msg_id.is_empty() || !msg_id.bytes().all(|b| b.is_ascii_digit() || b == b'~') {
        return None;
    }
    Some(ParsedTag {
        secure_id: secure_id.to_owned(),
        original_message_id: msg_id.to_owned(),
        timestamp: ts,
    })
}

pub(super) fn verify_secure_id(original_message_id: &str, secure_id: &str) -> bool {
    let keys = &super::super::super::app().encryption_keys;
    let truncate = secure_id.len() == 16;
    keys.iter().any(|key| {
        let digest = canvas_core::token::hashed(original_message_id, key);
        let expected = if truncate { &digest[..16] } else { &digest };
        expected.eq_ignore_ascii_case(secure_id)
    })
}

#[derive(sqlx::FromRow)]
struct OriginalMessage {
    user_id: Option<i64>,
    context_type: Option<String>,
    context_id: Option<i64>,
    root_account_id: Option<i64>,
    suspended: bool,
}

async fn find_original_message(
    pool: &PgPool,
    raw_id: &str,
    timestamp: Option<i64>,
) -> Result<Option<OriginalMessage>, sqlx::Error> {
    let Some(gid) = GlobalId::parse(raw_id) else {
        return Ok(None);
    };
    let local_id = gid.local();
    if let Some(ts) = timestamp {
        let start = chrono::DateTime::from_timestamp(ts, 0)
            .map(|dt| dt.naive_utc())
            .unwrap_or_default();
        let end = start + TimeDelta::seconds(1);
        sqlx::query_as(
            "SELECT m.user_id, m.context_type, m.context_id, m.root_account_id,
                    COALESCE((SELECT bool_and(workflow_state = 'suspended') FROM pseudonyms
                              WHERE user_id = m.user_id AND workflow_state <> 'deleted'), false) AS suspended
               FROM messages m
              WHERE m.id = $1 AND m.notification_id IS NOT NULL
                AND m.created_at >= $2 AND m.created_at < $3
              LIMIT 1",
        )
        .bind(local_id)
        .bind(start)
        .bind(end)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT m.user_id, m.context_type, m.context_id, m.root_account_id,
                    COALESCE((SELECT bool_and(workflow_state = 'suspended') FROM pseudonyms
                              WHERE user_id = m.user_id AND workflow_state <> 'deleted'), false) AS suspended
               FROM messages m
              WHERE m.id = $1 AND m.notification_id IS NOT NULL
              LIMIT 1",
        )
        .bind(local_id)
        .fetch_optional(pool)
        .await
    }
}

pub(super) async fn handle(
    env: &Env<'_>,
    outgoing_from_address: &str,
    body: &str,
    mut html_body: Option<String>,
    mail: &ParsedMail,
    tag: &str,
) -> Result<(), JobError> {
    let Some(parsed) = parse_tag(tag) else {
        return Ok(());
    };
    let Some(gid) = GlobalId::parse(&parsed.original_message_id) else {
        return Ok(());
    };
    if !verify_secure_id(&parsed.original_message_id, &parsed.secure_id) {
        return Ok(());
    }
    let target_shard = (gid.shard() != 0).then_some(gid.shard());
    let shard_pool_opt = match target_shard {
        Some(sid) => {
            let login = env.login_pool();
            canvas_db::shards::shard_pool(&login, sid).await?
        }
        None => None,
    };
    let target_env_storage;
    let env = if let Some(ref sp) = shard_pool_opt {
        target_env_storage = Env {
            pool: sp,
            flags: env.flags,
            local: env.local,
            now: env.now,
        };
        &target_env_storage
    } else {
        env
    };
    let Some(original) =
        find_original_message(env.pool, &parsed.original_message_id, parsed.timestamp).await?
    else {
        return Ok(());
    };

    let root = match original.root_account_id.filter(|id| *id > 0) {
        Some(id) => id,
        None => canvas_web_core::site_admin::default_at(super::super::super::app(), env.now())
            .await
            .map_err(job_error)?
            .id,
    };
    let call = service_call(env, root).await?;

    let kind = original.context_type.as_deref().unwrap_or_default();
    let mut from_channel: Option<(i64, i64, String)> = None;
    let error: Option<&'static str> = match (original.user_id, original.context_id) {
        (Some(user), Some(context_id))
            if matches!(
                kind,
                "Conversation"
                    | "ConversationMessage"
                    | "DiscussionTopic"
                    | "Announcement"
                    | "DiscussionEntry"
                    | "Mention"
                    | "SubmissionComment"
            ) =>
        {
            if original.suspended {
                Some("UserSuspended")
            } else {
                from_channel = sent_from_channel(env.pool, user, mail).await?;
                if from_channel.is_none() {
                    Some("UnknownSender")
                } else if body.chars().count() > MAX_TEXT_LEN {
                    Some("MessageTooLong")
                } else if body.trim().is_empty() {
                    Some("BlankMessage")
                } else {
                    if html_body
                        .as_ref()
                        .is_some_and(|h| h.chars().count() > MAX_TEXT_LEN)
                    {
                        html_body = None;
                    }
                    let dedupe = mail
                        .message_id
                        .as_deref()
                        .map(|mid| format!("incoming_mail_reply_from:{kind}:{context_id}:{mid}"));
                    if let Some(key) = &dedupe {
                        let mut seen = PROCESSED_IDS.lock().unwrap();
                        if seen.contains(key) {
                            return Ok(());
                        }
                        if seen.len() > 10_000 {
                            seen.clear();
                        }
                        seen.insert(key.clone());
                    }
                    let res = match kind {
                        "Conversation" | "ConversationMessage" => {
                            reply_conversation(&call, env.pool, kind, context_id, user, body.trim())
                                .await
                        }
                        "SubmissionComment" => {
                            reply_submission(&call, env.pool, context_id, user, body.trim()).await
                        }
                        _ => {
                            reply_discussion(
                                &call,
                                env.pool,
                                kind,
                                context_id,
                                user,
                                body,
                                html_body.as_deref(),
                            )
                            .await
                        }
                    };
                    match res {
                        Ok(err) => err,
                        Err(e) => {
                            tracing::error!(error = %e.0, "IncomingMailProcessor reply error");
                            return Ok(());
                        }
                    }
                }
            }
        }
        _ => Some("UnknownAddress"),
    };

    if let Some(err) = error {
        bounce_message(
            env,
            target_shard,
            &call,
            mail,
            err,
            outgoing_from_address,
            from_channel,
        )
        .await?;
    }
    Ok(())
}

async fn sent_from_channel(
    pool: &PgPool,
    user: i64,
    mail: &ParsedMail,
) -> Result<Option<(i64, i64, String)>, sqlx::Error> {
    let mut addrs: Vec<&str> = Vec::new();
    for a in mail.from.iter().chain(mail.reply_to.iter()) {
        if !addrs.iter().any(|existing| existing.eq_ignore_ascii_case(a)) {
            addrs.push(a);
        }
    }
    for addr in addrs {
        if let Some(cc) = db::channel(pool, Some(user), addr).await? {
            return Ok(Some(cc));
        }
    }
    Ok(None)
}

type Reply = Result<Option<&'static str>, Fallback>;

async fn reply_conversation(
    call: &WebCall,
    pool: &PgPool,
    kind: &str,
    id: i64,
    user: i64,
    text: &str,
) -> Reply {
    let now = call.ctx.clock.now_naive();
    let mut root = call.ctx.domain_root_account.id;
    let mut tags = Vec::new();
    let mut recipients = None;
    let conversation = if kind == "ConversationMessage" {
        let Some(m) = inbox_store::find_messages_by_ids(pool, &[id]).await?.pop() else {
            return Ok(Some("UnknownAddress"));
        };
        let (Some(cid), Some(author)) = (m.conversation_id, m.author_id) else {
            return Ok(Some("UnknownAddress"));
        };
        if let Some(account) = m
            .root_account_ids
            .as_deref()
            .and_then(|v| v.split(',').next()?.parse().ok())
        {
            root = account;
        }
        if canvas_db::accounts::find(pool, root)
            .await?
            .is_some_and(|a| a.workflow_state == "deleted")
        {
            return Ok(Some("UnknownAddress"));
        }
        if let Some(cp) = inbox_store::find_participant(pool, author, cid, true).await? {
            tags = serialize::parse_context_tags(cp.tags.as_deref());
        }
        recipients = Some([author]);
        cid
    } else {
        id
    };
    let Some(conv) = inbox_store::find_conversation(pool, conversation).await? else {
        return Ok(Some("UnknownAddress"));
    };
    let Some(mut cp) = inbox_store::find_participant(pool, user, conversation, true).await? else {
        return Ok(Some("InvalidParticipant"));
    };
    let users = inbox_store::conversation_participant_user_ids(pool, conversation).await?;
    if serialize::replies_locked_for(call, pool, &conv, user, &users, &users).await? {
        return Ok(Some("InvalidParticipant"));
    }
    if cp.workflow_state == "unread" {
        cp.workflow_state = "read".into();
        inbox_store::save_participant(pool, &cp, now).await?;
        inbox_store::bump_unread_count(pool, user, -1, now).await?;
    }
    let truncated;
    let body = if text.chars().count() >= MAX_TEXT_LEN {
        truncated =
            text.chars().take(MAX_TEXT_LEN - 98).collect::<String>() + "... This message was truncated.";
        &truncated
    } else {
        text
    };
    let message = Box::pin(conversations::add_message_to_conversation(
        call,
        pool,
        &conv,
        user,
        body,
        false,
        false,
        root,
        None,
        &Default::default(),
        &tags,
        false,
        recipients.as_ref().map(|v| v.as_slice()),
        now,
    ))
    .await?;
    notify_conversation(call, pool, &conv, message.id, user, root, body)
        .await
        .map_err(Fallback::after_write)?;
    Ok(None)
}

async fn notify_conversation(
    call: &WebCall,
    pool: &PgPool,
    conv: &inbox_store::ConversationRow,
    message: i64,
    author: i64,
    root: i64,
    text: &str,
) -> Result<(), Fallback> {
    use canvas_db::notify_store::Rendered;
    use canvas_web_core::notifications as n;
    use std::collections::HashMap;
    let users = db::reply_recipients(pool, conv.id, message, author).await?;
    let tags = serialize::parse_context_tags(conv.tags.as_deref());
    let courses: Vec<i64> = tags
        .iter()
        .filter_map(|t| t.strip_prefix("course_")?.parse().ok())
        .collect();
    let Some((notification, plan)) =
        n::plan_context(pool, "Conversation Message", &users, root, &courses).await?
    else {
        return Ok(());
    };
    let mut ids = users;
    ids.push(author);
    let codes = serialize::user_conversation_context_codes(pool, &ids, false).await?;
    let name = canvas_db::users_rows::user_basics(pool, author)
        .await?
        .and_then(|u| u.short_name.or(u.name))
        .unwrap_or_else(|| "Unknown User".into());
    let mut labels = HashMap::new();
    for user in n::recipients(&plan) {
        let shared = if let (Some(kind), Some(id)) = (&conv.context_type, conv.context_id) {
            vec![format!("{}_{id}", kind.to_lowercase())]
        } else {
            codes
                .get(&author)
                .into_iter()
                .flatten()
                .filter(|tag| {
                    (tags.is_empty() || tags.contains(tag))
                        && codes.get(&user).is_some_and(|c| c.contains(tag))
                })
                .take(2)
                .cloned()
                .collect()
        };
        let mut names = Vec::new();
        for tag in shared {
            let Some((kind, id)) = tag.split_once('_') else {
                continue;
            };
            let Ok(id) = id.parse::<i64>() else {
                continue;
            };
            let rows = match kind {
                "course" => inbox_store::course_names(pool, &[id]).await?,
                "group" => inbox_store::group_names(pool, &[id]).await?,
                _ => continue,
            };
            names.extend(rows.into_iter().map(|(_, name)| name));
        }
        let label = if names.is_empty() {
            name.clone()
        } else {
            format!("{name} ({})", names.join(" and "))
        };
        labels.insert(user, label);
    }
    let base = n::base_url(&call.ctx);
    let link = format!("{base}/conversations/{}", conv.id);
    let body = match conv.subject.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(subject) => format!("Subject: {subject}\n\n{text}\n"),
        None => text.to_owned(),
    };
    let html_heading = match conv.subject.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(subj) => format!("<h4> {} </h4>\n", canvas_web_core::redirect::html_escape(subj)),
        None => String::new(),
    };
    let html_inner = format!(
        "{html_heading}<p> {} </p>\n<p height=\"30px\"></p>\n<p>\n  <b>{}</b>\n  <br/>\n  <a href=\"mailto:\">\n  </a>\n</p>\n<p>You can reply to this message in Canvas by replying directly to this email. If you need to include an attachment, please log in to Canvas and reply through the Inbox.</p>",
        canvas_web_core::redirect::html_escape(text),
        canvas_web_core::redirect::html_escape(&name),
    );
    let html_footer = format!(
        "<a href=\"{}\">\n    View this message in Conversations\n  </a>",
        canvas_web_core::redirect::html_escape(&link)
    );
    let subject = |uid: i64| format!("{} just sent you a message in Canvas.", labels[&uid]);
    let rendered = plan
        .deliveries
        .iter()
        .map(|d| Rendered {
            subject: subject(d.user_id),
            body: n::with_footer(
                &base,
                &format!(
                    "{body}\n\nYou can reply to this message in Canvas by replying directly to this email, or by clicking this link: {link}.  If you need to include an attachment, please log in to Canvas and reply through the Inbox."
                ),
            ),
            html_body: n::layout(&base, &html_inner, Some(&html_footer)),
            url: Some(link.clone()),
            from_name: Some(name.clone()),
            reply_to_name: Some(format!("{name} via Canvas Notifications")),
        })
        .collect::<Vec<_>>();
    n::write_notice(
        pool,
        &notification,
        &plan,
        ("ConversationMessage", message),
        Some(root),
        &rendered,
        call.ctx.clock.now_naive(),
        |uid| {
            (
                subject(uid),
                Some(link.clone()),
                format!(
                    "\n{} just sent you a message in Canvas:\n\n{}",
                    labels[&uid],
                    n::truncate_text(&body, 200)
                ),
            )
        },
    )
    .await
}

async fn reply_discussion(
    call: &WebCall,
    pool: &PgPool,
    kind: &str,
    id: i64,
    user: i64,
    text: &str,
    html: Option<&str>,
) -> Reply {
    let now = call.ctx.clock.now_naive();
    let (topic_id, parent) = if kind == "DiscussionTopic" || kind == "Announcement" {
        (id, None)
    } else {
        let Some((topic, entry, state)) = db::entry(pool, id, kind == "Mention").await? else {
            return Ok(Some("UnknownAddress"));
        };
        if kind == "Mention" && state == "deleted" {
            return Ok(Some("UnknownAddress"));
        }
        (topic, entries::find_entry_for_parent(pool, topic, entry).await?)
    };
    let Some(t) = canvas_db::graphql_discussions::find_topic(pool, topic_id).await? else {
        return Ok(Some("UnknownAddress"));
    };
    if t.workflow_state == "deleted" {
        return Ok(Some("ReplyToDeletedDiscussion"));
    }
    if canvas_db::accounts::find(pool, t.root_account_id)
        .await?
        .is_some_and(|a| a.workflow_state == "deleted")
    {
        return Ok(Some("UnknownAddress"));
    }
    if !db::context_member(pool, &t.context_type, t.context_id, user).await? {
        return Ok(Some("InvalidParticipant"));
    }
    let context = match t.context_type.as_str() {
        "Course" => canvas_db::serializer_rows::courses(pool, &[t.context_id])
            .await?
            .pop()
            .map(ResolvedContext::Course),
        "Group" => canvas_db::discussions_store::groups_by_ids(pool, &[t.context_id])
            .await?
            .pop()
            .map(ResolvedContext::Group),
        _ => None,
    };
    let Some(context) = context else {
        return Ok(Some("UnknownAddress"));
    };
    let scope = discussions::context_base_scope(&context, Some(user));
    let cw = CourseworkScope {
        discussion_topics: std::iter::once(t.id).chain(t.root_topic_id).collect(),
        assignments: t.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = DiscPerm::load(call, &scope, &cw, &FilesScope::default()).await?;
    let (read, create) = perm
        .ask(|p| {
            let draft = DiscussionEntry {
                id: 0,
                discussion_topic_id: t.id,
                user_id: Some(UserId(user)),
                workflow_state: "active".into(),
            };
            let read = p
                .facts
                .coursework
                .discussion_topics
                .get(&t.id)
                .is_some_and(|topic| p.grants(topic, Some(UserId(user)), "read"));
            (read, p.grants(&draft, Some(UserId(user)), "create"))
        })
        .await?;
    if parent.is_none() && !read {
        return Ok(None);
    }
    let locked_announcement = t.kind.as_deref() == Some("Announcement") && t.locked;
    let comments_disabled = if t.context_type == "Course"
        && t.kind.as_deref() == Some("Announcement")
    {
        canvas_db::notify_store::course_locks_announcements(pool, t.context_id).await?
    } else {
        false
    };
    if !create || (parent.is_none() && (comments_disabled || locked_announcement)) {
        return Ok(Some("ReplyToLockedTopic"));
    }
    let message = match html {
        Some(h) => h.trim().to_owned(),
        None => canvas_web_core::html_text::format_message(text.trim()),
    };
    let entry = entries::insert_discussion_entry(
        pool,
        &entries::CreateEntryInput {
            topic_id,
            root_topic_id: t.root_topic_id,
            user_id: user,
            root_account_id: t.root_account_id,
            message: Some(message.trim()),
            parent_id: parent.map(|p| p.0),
            root_entry_id: parent.map(|p| p.1.unwrap_or(p.0)),
            depth: parent.map_or(1, |p| p.2.unwrap_or(1) + 1),
            attachment_id: None,
            quoted_entry_id: None,
            is_anonymous_author: false,
            update_last_reply_at: t.last_reply_at.is_none_or(|at| at < now),
            now,
        },
    )
    .await?;
    entries::create_entry_participants(
        pool,
        topic_id,
        entry,
        user,
        t.root_account_id,
        t.group_category_id,
        t.summary_enabled,
        true,
        now,
    )
    .await?;
    discussions::entry_create::enqueue_create_materialized_view(pool, topic_id, now).await?;
    if parent.is_some() {
        return Ok(None);
    }
    let recipients = discussions::topic_stream::entry_recipients(pool, &context, &t, user, now).await?;
    discussions::topic_stream::upsert_topic_stream_item_as(
        pool,
        &context,
        topic_id,
        &recipients,
        now,
        canvas_web_core::routes::graphql::StreamTimes::Plain,
        None,
    )
    .await?;
    entries::touch_topic_participant_users(pool, topic_id, now).await?;
    Ok(None)
}

async fn reply_submission(
    call: &WebCall,
    pool: &PgPool,
    id: i64,
    user: i64,
    text: &str,
) -> Reply {
    use canvas_db::{speedgrader_rows as grades, submissions_grading as grading, submissions_rows as store};
    let Some((sid, provisional)) = db::submission(pool, id).await? else {
        return Ok(Some("UnknownAddress"));
    };
    let Some(s) = canvas_db::graphql_wave6::find_submission_for_create_comment(pool, sid).await?
    else {
        return Ok(Some("UnknownAddress"));
    };
    if canvas_db::accounts::find(pool, s.root_account_id)
        .await?
        .is_some_and(|a| a.workflow_state == "deleted")
    {
        return Ok(Some("UnknownAddress"));
    }
    let course = canvas_db::serializer_rows::courses(pool, &[s.course_id])
        .await?
        .pop()
        .ok_or(Fallback::NOT_FOUND)?;
    let mut scope = discussions::context_base_scope(&ResolvedContext::Course(course), Some(user));
    scope.users.push(UserId(s.user_id));
    let cw = CourseworkScope {
        assignments: vec![s.assignment_id],
        submissions: vec![sid],
        ..Default::default()
    };
    let mut perm = DiscPerm::load(call, &scope, &cw, &FilesScope::default()).await?;
    if !perm
        .ask(|p| {
            p.facts
                .coursework
                .submissions
                .get(&sid)
                .is_some_and(|sub| p.grants(sub, Some(UserId(user)), "comment"))
        })
        .await?
    {
        return Ok(Some("InvalidParticipant"));
    }
    let now = call.ctx.clock.now_naive();
    let grade = if provisional.is_some() {
        let assignment = grades::assignment_by_id(pool, s.assignment_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let grade = canvas_web_core::routes::submissions::ensure_provisional_grade(
            pool,
            &assignment,
            s.course_id,
            sid,
            user,
            false,
            None,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        Some(grade.id)
    } else {
        if s.posted_at.is_none()
            && !grades::assignment_post_manually(pool, s.course_id, s.assignment_id).await?
            && grading::is_course_instructor(pool, s.course_id, user).await?
        {
            canvas_db::graphql_wave6::post_submission_for_comment(pool, sid, now).await?;
        }
        None
    };
    let author = canvas_db::users_rows::user_basics(pool, user)
        .await?
        .and_then(|u| u.name);
    let comment = store::insert_submission_comment(
        pool,
        sid,
        s.course_id,
        s.root_account_id,
        user,
        author.as_deref(),
        text,
        provisional.is_some(),
        s.anonymous_peer_reviews,
        now,
    )
    .await?;
    if s.submission_workflow_state != "unsubmitted" {
        store::set_submission_comment_attempt(pool, comment, s.attempt).await?;
    }
    if grade.is_some() {
        grading::update_submission_comment_extras(pool, comment, None, None, None, grade).await?;
    } else {
        let recipients = if user == s.user_id {
            canvas_web_core::routes::submissions::updates::comment_instructors(
                call, s.course_id, user,
            )
            .await?
        } else {
            vec![s.user_id]
        };
        canvas_db::submission_callbacks::send_mail_comment_to_stream(pool, sid, &recipients, now)
            .await?;
    }
    store::refresh_submission_comments_count(pool, sid).await?;
    Ok(None)
}

async fn bounce_message(
    env: &Env<'_>,
    shard_id: Option<i64>,
    call: &WebCall,
    mail: &ParsedMail,
    error: &str,
    outgoing_from_address: &str,
    from_channel: Option<(i64, i64, String)>,
) -> Result<(), JobError> {
    let incoming_from = from_channel
        .as_ref()
        .map(|c| c.2.as_str())
        .or_else(|| mail.from.first().map(String::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let Some(incoming_from) = incoming_from else {
        return Ok(());
    };
    let incoming_from = incoming_from.as_str();
    let now = env.now();
    let title = &mail.subject;
    let locale = "en";
    let subject = canvas_web_core::i18n::t(locale, "undelivered_message", "Undelivered message", &[]);
    let reference = canvas_web_core::page::uuid_v4();
    let link = canvas_web_core::i18n::t(
        locale,
        "community.guides_home",
        "https://community.instructure.com/en/all-guides",
        &[],
    );
    let body = match error {
        "ReplyToDeletedDiscussion" => format!(
            "The message titled \"{title}\" could not be delivered because the discussion topic has been deleted. If you are trying to contact someone through Canvas you can try logging in to your account and sending them a message using the Inbox tool.\n\nThank you,\nCanvas Support"
        ),
        "ReplyToLockedTopic" => format!(
            "The message titled \"{title}\" could not be delivered because the discussion topic is locked. If you are trying to contact someone through Canvas you can try logging in to your account and sending them a message using the Inbox tool.\n\nThank you,\nCanvas Support"
        ),
        "UnknownSender" => format!(
            "The message you sent with the subject line \"{title}\" was not delivered. To reply to Canvas messages from this email, it must first be a confirmed communication channel in your Canvas profile. Please visit your profile and resend the confirmation email for this email address. You may also contact this person via the Canvas Inbox. For help, please see the Inbox chapter for your user role in the Canvas Guides. [See {link}].\n\nThank you,\nCanvas Support"
        ),
        "UserSuspended" => format!(
            "The message you sent with the subject line \"{title}\" was not delivered because your account has been suspended.\n\nThank you,\nCanvas Support"
        ),
        "InvalidParticipant" => format!(
            "The message you sent with the subject line \"{title}\" was not delivered because you are not a valid participant in the conversation.\n\nThank you,\nCanvas Support"
        ),
        _ => {
            log_error_report(
                env.pool,
                "message_processing_error_catch_all",
                &format!("IncomingMail::Errors::{error}"),
                "",
                Some(incoming_from),
                &format!("---\n:ref: {reference}\n"),
                now,
            )
            .await?;
            format!(
                "The message titled \"{title}\" could not be delivered.  The message was sent to an unknown mailbox address.  If you are trying to contact someone through Canvas you can try logging in to your account and sending them a message using the Inbox tool.\n\nThank you,\nCanvas Support\n\nReference: {reference}"
            )
        }
    };

    let channel = match from_channel {
        Some(cc) => Some(cc),
        None => db::channel(env.pool, None, incoming_from).await?,
    };
    if let Some(cc) = channel {
        let from_name = dispatch::outgoing_config_default_name()
            .unwrap_or_else(|| "Instructure Canvas".into());
        let mut tx = env.pool.begin().await?;
        let message_id = db::stage_bounce(
            &mut tx,
            &cc,
            outgoing_from_address,
            &from_name,
            &subject,
            &body,
            now,
        )
        .await?;
        // stage -> MessageDispatcher.dispatch(self)
        let opts = RubyOptions {
            priority: 25,
            max_attempts: 15,
            shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(env.pool).await?),
            ..Default::default()
        };
        ruby::enqueue(&mut tx, &RubyJob::MessageDeliverWorker { message_id }, &opts, now)
            .await
            .map_err(|e| JobError::new(format!("queue bounce delivery: {e:?}")))?;
        tx.commit().await?;
        // `outgoing_message.deliver` raises out of the ReplyFrom rescue, so
        // the processor reports it caused by the original error.
        dispatch::deliver_stored(env, shard_id, message_id, now)
            .await
            .map_err(|e| JobError::new(format!("{} caused by IncomingMail::Errors::{error}", e.message)))?;
    } else {
        let mail = otp_mail::Mail {
            to: incoming_from.to_owned(),
            subject,
            text: body,
            html: None,
            auto_generated: false,
        };
        let _ = otp_mail::deliver_from(&call.ctx, mail, Some("Instructure")).await;
    }
    Ok(())
}

pub(super) async fn log_error_report(
    pool: &PgPool,
    category: &str,
    message: &str,
    backtrace: &str,
    email: Option<&str>,
    data: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO error_reports (category, message, backtrace, email, data, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $6)",
    )
    .bind(category)
    .bind(message)
    .bind(backtrace)
    .bind(email)
    .bind(data)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_invalid_reply_tags() {
        let t = parse_tag("abcdef0123456789-42-1700000000").unwrap();
        assert_eq!(t.secure_id, "abcdef0123456789");
        assert_eq!(t.original_message_id, "42");
        assert_eq!(t.timestamp, Some(1_700_000_000));

        let sharded = parse_tag("deadbeef-7~99").unwrap();
        assert_eq!(sharded.original_message_id, "7~99");
        assert_eq!(sharded.timestamp, None);

        assert!(parse_tag("not-hex-42").is_none());
        assert!(parse_tag("deadbeef-abc").is_none());
    }
}
