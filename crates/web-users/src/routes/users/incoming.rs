//! IncomingMail::MessageHandler for the admin plain-text message form.
use crate::api::{Call, Fallback};
use crate::routes::discussions::{self, DiscPerm, ResolvedContext};
use axum::http::request::Parts;
use canvas_db::{graphql_wave7 as entries, inbox_store, users_rows::incoming as db};
use canvas_policy::coursework_facts::{CourseworkScope, DiscussionEntry};
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;

type Reply = Result<Option<&'static str>, Fallback>;

pub(super) async fn handle(call: &Call, parts: &Parts, id: i64) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(original) = db::original(pool, id).await? else {
        return Ok(());
    };
    let from = call.params.get("from").unwrap_or_default();
    let address = from
        .split_once('<')
        .and_then(|(_, s)| s.split_once('>'))
        .map(|(s, _)| s)
        .unwrap_or_else(|| from.split(',').next().unwrap_or_default())
        .trim();
    let text = call.params.get("message").unwrap_or_default();
    let kind = original.context_type.as_deref().unwrap_or_default();
    let mut channel = None;
    let error = match (original.user_id, original.context_id) {
        (Some(user), Some(context))
            if matches!(
                kind,
                "Conversation" | "ConversationMessage" | "DiscussionEntry" | "DiscussionTopic" | "Mention" | "SubmissionComment"
            ) =>
        {
            if original.suspended {
                Some("UserSuspended")
            } else {
                channel = db::channel(pool, Some(user), address).await?;
                if channel.is_none() {
                    Some("UnknownSender")
                } else if text.chars().count() > 65535 {
                    Some("MessageTooLong")
                } else if text.trim().is_empty() {
                    Some("BlankMessage")
                } else {
                    match kind {
                        "Conversation" | "ConversationMessage" => conversation(call, kind, context, user, text.trim()).await?,
                        "SubmissionComment" => submission(call, context, user, text.trim()).await?,
                        _ => discussion(call, kind, context, user, text).await?,
                    }
                }
            }
        }
        _ => Some("UnknownAddress"),
    };
    if let Some(error) = error.filter(|_| !address.is_empty()) {
        if channel.is_none() {
            channel = db::channel(pool, None, address).await?;
        }
        bounce(call, parts, address, channel, error).await?;
    }
    Ok(())
}

async fn conversation(call: &Call, kind: &str, id: i64, user: i64, text: &str) -> Reply {
    use canvas_web_core::routes::inbox::{conversations, serialize};
    let pool = call.ctx.app.db.default_pool();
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
        if let Some(account) = m.root_account_ids.as_deref().and_then(|v| v.split(',').next()?.parse().ok()) {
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
    let body = if text.chars().count() >= 65535 {
        truncated = text.chars().take(65437).collect::<String>() + "... This message was truncated.";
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
    notify_conversation(call, &conv, message.id, user, root, body)
        .await
        .map_err(Fallback::after_write)?;
    Ok(None)
}

/// ConversationMessage#after_participants_created_broadcast. Use the same
/// recipients as the stream callback, including its temporary enrollment filter.
async fn notify_conversation(
    call: &Call,
    conv: &inbox_store::ConversationRow,
    message: i64,
    author: i64,
    root: i64,
    text: &str,
) -> Result<(), Fallback> {
    use crate::notifications as n;
    use canvas_db::notify_store::Rendered;
    use canvas_web_core::routes::inbox::serialize;
    use std::collections::HashMap;
    let pool = call.ctx.app.db.default_pool();
    let users = db::reply_recipients(pool, conv.id, message, author).await?;
    let tags = serialize::parse_context_tags(conv.tags.as_deref());
    let courses: Vec<i64> = tags.iter().filter_map(|t| t.strip_prefix("course_")?.parse().ok()).collect();
    let Some((notification, plan)) = n::plan_context(pool, "Conversation Message", &users, root, &courses).await? else {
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
                .filter(|tag| (tags.is_empty() || tags.contains(tag)) && codes.get(&user).is_some_and(|c| c.contains(tag)))
                .take(2)
                .cloned()
                .collect()
        };
        let mut names = Vec::new();
        for tag in shared {
            let Some((kind, id)) = tag.split_once('_') else { continue };
            let Ok(id) = id.parse::<i64>() else { continue };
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
    let subject = |uid: i64| format!("{} just sent you a message in Canvas.", labels[&uid]);
    let rendered = plan.deliveries.iter().map(|d| Rendered {
        subject:subject(d.user_id),
        body:n::with_footer(&base,&format!("{body}\n\nYou can reply to this message in Canvas by replying directly to this email, or by clicking this link: {link}.  If you need to include an attachment, please log in to Canvas and reply through the Inbox.")),
        html_body:n::layout(&base,&format!("<p>{}</p>",crate::redirect::html_escape(&body)),Some(&link)),
        url:Some(link.clone()),from_name:Some(name.clone()),reply_to_name:Some(name.clone())
    }).collect::<Vec<_>>();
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

async fn discussion(call: &Call, kind: &str, id: i64, user: i64, text: &str) -> Reply {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (topic_id, parent) = if kind == "DiscussionTopic" {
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
    if !create {
        return Ok(Some("ReplyToLockedTopic"));
    }
    let message = crate::html_text::format_message(text);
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
        crate::routes::graphql::StreamTimes::Plain,
        None,
    )
    .await?;
    entries::touch_topic_participant_users(pool, topic_id, now).await?;
    Ok(None)
}

async fn submission(call: &Call, id: i64, user: i64, text: &str) -> Reply {
    use canvas_db::submissions_rows as store;
    let pool = call.ctx.app.db.default_pool();
    let Some((sid, provisional)) = db::submission(pool, id).await? else {
        return Ok(Some("UnknownAddress"));
    };
    let Some(s) = canvas_db::graphql_wave6::find_submission_for_create_comment(pool, sid).await? else {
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
    use canvas_db::{speedgrader_rows as grades, submissions_grading as grading};
    let now = call.ctx.clock.now_naive();
    let grade = if provisional.is_some() {
        let assignment = grades::assignment_by_id(pool, s.assignment_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let grade = crate::routes::submissions::ensure_provisional_grade(pool, &assignment, s.course_id, sid, user, false, None, now)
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
    let author = canvas_db::users_rows::user_basics(pool, user).await?.and_then(|u| u.name);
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
        call.ctx.clock.now_naive(),
    )
    .await?;
    if s.submission_workflow_state != "unsubmitted" {
        store::set_submission_comment_attempt(pool, comment, s.attempt).await?;
    }
    if grade.is_some() {
        grading::update_submission_comment_extras(pool, comment, None, None, None, grade).await?;
    } else {
        let recipients = if user == s.user_id {
            crate::routes::submissions::updates::comment_instructors(call, s.course_id, user).await?
        } else {
            vec![s.user_id]
        };
        canvas_db::submission_callbacks::send_mail_comment_to_stream(pool, sid, &recipients, now).await?;
    }
    store::refresh_submission_comments_count(pool, sid).await?;
    Ok(None)
}

async fn bounce(call: &Call, parts: &Parts, address: &str, channel: Option<(i64, i64, String)>, error: &str) -> Result<(), Fallback> {
    use crate::routes::auth::otp_mail;
    use canvas_core::yaml::Value as Y;
    use canvas_jobs::ruby::{self, RubyJob, RubyOptions};
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let title = call.params.get("subject").unwrap_or_default();
    let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await?;
    let subject = crate::i18n::t(&locale, "undelivered_message", "Undelivered message", &[]);
    let reference = crate::page::uuid_v4();
    let class = format!("IncomingMail::Errors::{error}");
    let (key, template) = match error {
        "UnknownSender" => (
            "unknown_sender",
            "The message you sent with the subject line \"%{subject}\" was not delivered. To reply to Canvas messages from this email, it must first be a confirmed communication channel in your Canvas profile. Please visit your profile and resend the confirmation email for this email address. You may also contact this person via the Canvas Inbox. For help, please see the Inbox chapter for your user role in the Canvas Guides. [See %{link}].",
        ),
        "UserSuspended" => (
            "user_suspended",
            "The message you sent with the subject line \"%{subject}\" was not delivered because your account has been suspended.",
        ),
        "InvalidParticipant" => (
            "invalid_participant",
            "The message you sent with the subject line \"%{subject}\" was not delivered because you are not a valid participant in the conversation.",
        ),
        "ReplyToDeletedDiscussion" => (
            "deleted_topic",
            "The message titled \"%{subject}\" could not be delivered because the discussion topic has been deleted. If you are trying to contact someone through Canvas you can try logging in to your account and sending them a message using the Inbox tool.",
        ),
        "ReplyToLockedTopic" => (
            "locked_topic",
            "The message titled \"%{subject}\" could not be delivered because the discussion topic is locked. If you are trying to contact someone through Canvas you can try logging in to your account and sending them a message using the Inbox tool.",
        ),
        _ => {
            crate::api::error_report::capture(
                &call.ctx,
                parts,
                "message_processing_error_catch_all",
                &class,
                vec![(Y::Str("ref".into()), Y::Str(reference.clone()))],
                None,
            )
            .await?;
            (
                "failure_message",
                "The message titled \"%{subject}\" could not be delivered.  The message was sent to an unknown mailbox address.  If you are trying to contact someone through Canvas you can try logging in to your account and sending them a message using the Inbox tool.",
            )
        }
    };
    let link = crate::i18n::t(
        &locale,
        "community.guides_home",
        "https://community.instructure.com/en/all-guides",
        &[],
    );
    let mut fallback = format!("{template}\n\nThank you,\nCanvas Support\n");
    if key == "failure_message" {
        fallback.push_str("\nReference: %{ref}\n");
    }
    let text = crate::i18n::t(
        &locale,
        &format!("lib.incoming_message_processor.{key}.body"),
        &fallback,
        &[("subject", title), ("link", &link), ("ref", &reference)],
    );
    let text = if key == "failure_message" {
        text
    } else {
        text.trim_end().to_owned()
    };
    let mut staged = None;
    let mut to = address.to_owned();
    if let Some(cc) = &channel {
        to.clone_from(&cc.2);
        let from = otp_mail::from_address(crate::api::outgoing_mail::config());
        let name = crate::notifications::outgoing_email_default_name(pool, 0).await?;
        let opts = RubyOptions {
            priority: 25,
            max_attempts: 15,
            shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
            ..Default::default()
        };
        let mut tx = pool.begin().await?;
        let message_id = db::stage_bounce(&mut tx, cc, &from, &name, &subject, &text, now).await?;
        ruby::enqueue(&mut tx, &RubyJob::MessageDeliverWorker { message_id }, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        tx.commit().await?;
        staged = Some(message_id);
    }
    let mail = otp_mail::Mail {
        to,
        subject,
        text,
        html: None,
        auto_generated: false,
    };
    if let Err(e) = otp_mail::deliver(&call.ctx, mail).await {
        // The one-off delivery without a registered channel is best effort.
        if channel.is_some() {
            let category = crate::after_write::page_raise(parts)
                .map(|raise| raise.class)
                .unwrap_or_else(|| "MessageDeliveryError".into());
            crate::api::error_report::capture(&call.ctx, parts, &category, "Message delivery failed", vec![], None).await?;
            crate::after_write::note_cause(&class);
            crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
                before_format: true,
                ..Default::default()
            });
            return Err(e);
        }
    } else if let Some(id) = staged {
        db::complete_bounce(pool, id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}
