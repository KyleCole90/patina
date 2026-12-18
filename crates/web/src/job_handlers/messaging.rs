use super::Call;
use canvas_core::yaml::{self, Value as Y};
use canvas_db::inbox_store as store;
use canvas_jobs::periodic::region;
use canvas_jobs::progress::{self, Event};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::api;
use canvas_web_core::ctx::{Clock, Ctx};
use canvas_web_core::routes::calendar::tz::CalTz;
use canvas_web_core::routes::inbox::{conversations, stream_items};
use indexmap::IndexMap;

mod announcement;
mod assets;
mod bulk;
mod captions;
mod channels;
mod delayed;
mod delivery;
mod digest;
mod dispatch;
mod failures;
mod incoming;
pub(super) use incoming::{gauge, instrumentation};
mod instructors;
mod mailqueue;
mod media;
mod streams;
mod topics;

pub(super) const TAGS: &[&str] = &[
    "DelayedNotification.process",
    "DelayedNotification#process",
    "DelayedMessage.summarize",
    "MessageDispatcher.deliver_batch",
    "MessageDispatcher::DeliverWorker#perform",
    "Services::SubmitHomeworkService::EmailWorker#perform",
    "Message#create_stream_items",
    "SubmissionComment#create_stream_items",
    "DiscussionEntry#broadcast_report_notification",
    "IncomingMailProcessor::IncomingMessageProcessor.queue_processors",
    "IncomingMailProcessor::IncomingMessageProcessor#process",
    "IncomingMailProcessor::Instrumentation.process",
    "AssessmentRequest#create_stream_items",
    "AssessmentRequest#generate_stream_items",
    "Submission#generate_stream_items",
    "WebConference#create_stream_items",
    "Collaboration#create_stream_items",
    "Mention#create_stream_items",
    "StreamItem.delete_all_for",
    "DiscussionTopic#create_stream_items",
    "DiscussionTopic#generate_stream_items",
    "DiscussionTopic#partially_clear_stream_items",
    "DiscussionTopic#clear_invalid_stream_items",
    "Announcement#create_stream_items",
    "Announcement#generate_stream_items",
    "Announcement#partially_clear_stream_items",
    "Announcement#clear_invalid_stream_items",
    "DiscussionEntry#create_stream_items",
    "periodic: IncomingMailProcessor::IncomingMessageProcessor#process",
    "periodic: BounceNotificationProcessor.process",
    "periodic: NotificationFailureProcessor.process",
    "AccountNotification#broadcast_messages",
    "NotificationFailureProcessor.process",
    "BounceNotificationProcessor.process",
    "BounceNotificationProcessor#process",
    "CommunicationChannel#send_otp_via_sms_gateway!",
    "ConversationMessage#create_stream_items",
    "StreamItem.destroy_stream_items_using_setting",
    "StreamItemCache.invalidate_all_recent_stream_items",
    "AccountNotification#create_alert",
    "CommunicationChannel::BulkActions::ResetBounceCounts#reset_bounce_counts!",
    "MediaObject.create_if_id_exists",
    "MediaObject.refresh_media_files",
    "MediaObject#request_captions",
    "VideoCaptionService#poll_if_we_can_request_captions_yet",
    "VideoCaptionService#request_to_start_caption_generation",
    "VideoCaptionService#check_if_captions_are_ready",
    "MediaObject#updated_viewed_at_and_retrieve_details",
    "MediaObject#retrieve_details",
    "MediaObject#retrieve_details_ensure_codecs",
    "MediaTrack#sync_asr_subtitles",
    "MediaObject#update_title_on_kaltura",
    "ConversationMessage#trigger_out_of_office_auto_responses",
    "ConversationBatch#deliver",
    "ConversationParticipant.do_batch_update",
    "ConversationParticipant#process_new_message",
    "StreamItem.generate_or_update",
];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match (call.tag.as_str(), call.args.as_slice()) {
        ("DelayedNotification.process", args) => {
            delayed::process_class(env, call.shard_id, args, &[]).await
        }
        ("DelayedNotification#process", []) => {
            delayed::process_instance(env, call.shard_id, record(&call.receiver, "DelayedNotification")?)
                .await
        }
        ("DelayedMessage.summarize", [R::Array(ids)]) => {
            digest::summarize(env, call.shard_id, ids).await
        }
        ("MessageDispatcher.deliver_batch", [R::Array(items)]) => {
            dispatch::batch(env, call.shard_id, items).await
        }
        ("MessageDispatcher::DeliverWorker#perform", []) => dispatch::single(env, call).await,
        ("Services::SubmitHomeworkService::EmailWorker#perform", []) => {
            channels::upload_failed(env, call).await
        }
        ("Message#create_stream_items", []) => {
            assets::message(env, record(&call.receiver, "Message")?).await
        }
        ("SubmissionComment#create_stream_items", []) => {
            instructors::comment(env, record(&call.receiver, "SubmissionComment")?).await
        }
        ("DiscussionEntry#broadcast_report_notification", [reason]) => {
            instructors::report(env, call, reason).await
        }
        // DatabaseServer.send_in_each_region(run_current_region_asynchronously:)
        // invokes the class here only without configured regions.
        ("periodic: IncomingMailProcessor::IncomingMessageProcessor#process", []) => {
            let class = "IncomingMailProcessor::IncomingMessageProcessor";
            let job = PerformableMethod::on_class(class, "queue_processors");
            if region::send_async(env, job, Some(&format!("{class}.queue_processors"))).await? {
                mailqueue::queue(env, call).await?;
            }
            Ok(())
        }
        (
            "periodic: BounceNotificationProcessor.process"
            | "periodic: NotificationFailureProcessor.process",
            [],
        ) => {
            let class = call.tag.trim_start_matches("periodic: ").trim_end_matches(".process");
            let singleton = (class == "NotificationFailureProcessor").then_some("NotificationFailureProcessor.process");
            if region::send_async(env, PerformableMethod::on_class(class, "process"), singleton).await? {
                failures::poll(env, call).await?;
            }
            Ok(())
        }
        // write-safety-reset: a separate match arm; jobs never fall back to Rails.
        (tag, _)
            if tag.starts_with("DiscussionTopic#")
                || tag.starts_with("Announcement#")
                || tag == "DiscussionEntry#create_stream_items" =>
        {
            topics::perform(env, call).await
        }
        ("AssessmentRequest#create_stream_items", [])
        | ("AssessmentRequest#generate_stream_items", [_]) => assets::assessment(env, call).await,
        ("Collaboration#create_stream_items" | "WebConference#create_stream_items", []) => {
            assets::shared(env, call).await
        }
        ("Submission#generate_stream_items", [_]) => assets::submission(env, call).await,
        ("Mention#create_stream_items", []) => {
            assets::mention(env, record(&call.receiver, "Mention")?).await
        }
        ("StreamItem.delete_all_for", [R::Array(root), R::Array(asset)]) => {
            assets::delete(env, call, root, asset).await
        }
        ("IncomingMailProcessor::IncomingMessageProcessor.queue_processors", []) => {
            mailqueue::queue(env, call).await
        }
        ("IncomingMailProcessor::IncomingMessageProcessor#process", [] | [_]) => {
            incoming::process(env, call).await
        }
        ("IncomingMailProcessor::Instrumentation.process", []) => {
            incoming::instrumentation(env).await
        }
        ("AccountNotification#broadcast_messages", []) => announcement::broadcast(env, call).await,
        (
            "NotificationFailureProcessor.process"
            | "BounceNotificationProcessor.process"
            | "BounceNotificationProcessor#process",
            [],
        ) => failures::poll(env, call).await,
        ("CommunicationChannel#send_otp_via_sms_gateway!", [R::Str(message)]) => {
            channels::sms(
                env,
                record(&call.receiver, "CommunicationChannel")?,
                message,
            )
            .await
        }
        ("ConversationMessage#create_stream_items", []) => {
            streams::create(env, record(&call.receiver, "ConversationMessage")?).await
        }
        ("StreamItem.destroy_stream_items_using_setting", []) => streams::expire(env).await,
        ("StreamItemCache.invalidate_all_recent_stream_items", [R::Array(users), kind, id]) => {
            let users = users
                .iter()
                .map(|v| {
                    string_id(v)
                        .parse()
                        .map_err(|_| JobError::new("invalid user ID"))
                })
                .collect::<Result<Vec<i64>, _>>()?;
            streams::invalidate(
                env.local,
                users,
                text(kind).map(str::to_owned),
                string_id(id).parse().ok(),
            )
            .await
        }
        ("AccountNotification#create_alert", []) => channels::alert(env, call).await,
        ("CommunicationChannel::BulkActions::ResetBounceCounts#reset_bounce_counts!", []) => {
            channels::reset(env, call).await
        }
        ("MediaObject.create_if_id_exists", [R::Str(id)]) => bulk::create(env, call, id).await,
        ("MediaObject.refresh_media_files", [upload, R::Array(ids), root, attempt @ ..]) => {
            bulk::refresh(env, call, upload, ids, root, attempt).await
        }
        ("MediaObject#request_captions", []) => captions::request(env, call).await,
        (tag, [] | [R::Int(_)]) if tag.starts_with("VideoCaptionService#") => {
            captions::perform(env, call).await
        }
        ("MediaObject#updated_viewed_at_and_retrieve_details", [_] | [_, _]) => {
            media::details(env, call, None).await
        }
        ("MediaObject#retrieve_details", []) => media::details(env, call, None).await,
        ("MediaObject#retrieve_details_ensure_codecs", []) => {
            media::details(env, call, Some(0)).await
        }
        ("MediaObject#retrieve_details_ensure_codecs", [R::Int(attempt)]) => {
            media::details(env, call, Some(*attempt)).await
        }
        ("MediaTrack#sync_asr_subtitles", []) => media::sync(env, call).await,
        ("MediaObject#update_title_on_kaltura", []) => {
            media::update_title(env, record(&call.receiver, "MediaObject")?).await
        }
        (
            "ConversationMessage#trigger_out_of_office_auto_responses",
            [
                R::Array(ids),
                time,
                author,
                R::Int(ctx),
                R::Str(kind),
                R::Int(root),
            ],
        ) => {
            let id = record(&call.receiver, "ConversationMessage")?;
            let msg = store::find_messages_by_ids(env.pool, &[id])
                .await?
                .pop()
                .ok_or_else(|| JobError::not_found("ConversationMessage"))?;
            let participants = ids
                .iter()
                .map(|v| {
                    string_id(v)
                        .parse::<i64>()
                        .map_err(|_| JobError::new("invalid participant id"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let sender = record(author, "User")?;
            let sent_at =
                instant(&api::raised::yaml(&yaml::encode_ruby(time)).map_err(job_error)?)?;
            let service = service_call(env, *root).await?;
            let account = store::find_account(env.pool, *root)
                .await?
                .ok_or_else(|| JobError::not_found("Account"))?;
            let signature = canvas_policy::facts::Settings::parse(account.settings.as_deref())
                .truthy("enable_inbox_signature_block");
            conversations::auto_responses(
                &service,
                &participants,
                sender,
                *root,
                msg.root_account_ids.as_deref().unwrap_or_default(),
                signature,
                sent_at,
                (kind, *ctx),
                env.now(),
            )
            .await
            .map_err(job_error)
        }
        ("ConversationBatch#deliver", []) => {
            delivery::deliver(
                env,
                record(&call.receiver, "ConversationBatch")?,
                !matches!(call.keyword("update_progress"), Some(R::Bool(false))),
            )
            .await
        }
        ("ConversationParticipant.do_batch_update", [progress, user, R::Array(ids), params]) => {
            let event = text(field(params, "event")).unwrap_or_default();
            batch_update(
                env,
                call.shard_id,
                record(progress, "Progress")?,
                record(user, "User")?,
                ids,
                event,
            )
            .await
        }
        (
            "ConversationParticipant#process_new_message",
            [R::Array(message), users, included, tags],
        ) => {
            reply(
                env,
                record(&call.receiver, "ConversationParticipant")?,
                message,
                users,
                included,
                tags,
            )
            .await
        }
        ("StreamItem.generate_or_update", [conversation]) => {
            regenerate(env, record(conversation, "Conversation")?).await
        }
        _ => Err(JobError::new(format!("Invalid arguments for {}", call.tag))),
    }
}

pub(super) async fn on_permanent_failure(
    env: &Env<'_>,
    call: &Call,
    error: &JobError,
) -> Result<(), sqlx::Error> {
    // EmailWorker#on_permanent_failure: Canvas::Errors.capture_exception(self.class.name, error)
    if call.tag == "Services::SubmitHomeworkService::EmailWorker#perform" {
        let class = "Services::SubmitHomeworkService::EmailWorker";
        let fields = vec![
            (Y::Str("inst.team".into()), Y::Str("unknown".into())),
            (Y::Str("type".into()), Y::Str(class.into())),
        ];
        let _ = super::grading::capture::capture(env, class, &error.message, fields).await;
    }
    Ok(())
}

fn record(value: &R, expected: &str) -> Result<i64, JobError> {
    match value {
        R::ActiveRecord { class, id } if class == expected => Ok(*id),
        _ => Err(JobError::new(format!("expected a {expected} record"))),
    }
}

fn text(value: &R) -> Option<&str> {
    match value {
        R::Str(s) | R::Symbol(s) => Some(s),
        _ => None,
    }
}

fn field<'a>(value: &'a R, name: &str) -> &'a R {
    if let R::Hash(fields)
    | R::HashWithIndifferentAccess(fields)
    | R::Object { ivars: fields, .. } = value
    {
        if let Some((_, value)) = fields.iter().rev().find(|(k, _)| text(k) == Some(name)) {
            return value;
        }
    }
    &R::Nil
}

fn string_id(value: &R) -> String {
    match value {
        R::Int(i) => i.to_string(),
        R::UInt(i) => i.to_string(),
        R::ActiveRecord { id, .. } => id.to_string(),
        _ => text(value).unwrap_or_default().to_owned(),
    }
}

fn strings(value: &R) -> Vec<String> {
    match value {
        R::Array(values) => values.iter().map(string_id).collect(),
        R::Nil => vec![],
        _ => vec![string_id(value)],
    }
}

fn job_error(error: api::Fallback) -> JobError {
    JobError::new(error.0)
}

async fn regenerate(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let zone = stream_items::Zone {
        name: "Etc/UTC".into(),
        tz: CalTz::utc(),
    };
    stream_items::regenerate(env.pool, id, &zone, env.now())
        .await
        .map_err(|e| {
            if e.0 == api::Fallback::NOT_FOUND.0 {
                JobError::not_found("Conversation")
            } else {
                job_error(e)
            }
        })
}

// ProgressRunner records per-item failures without aborting later updates.
async fn batch_update(
    env: &Env<'_>,
    shard: Option<i64>,
    progress_id: i64,
    user: i64,
    ids: &[R],
    event: &str,
) -> Result<(), JobError> {
    let mut conn = env.pool.acquire().await?;
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM users WHERE id=$1)")
        .bind(user)
        .fetch_one(&mut *conn)
        .await?
    {
        return Err(JobError::not_found("User"));
    }
    if !progress::fire(&mut conn, progress_id, Event::Start, env.now()).await? {
        return Err(JobError::not_found("queued Progress"));
    }
    drop(conn);
    if let Err(err) = run_batch_update(env, shard, progress_id, user, ids, event).await {
        let mut tx = env.pool.begin().await?;
        progress::set_message(&mut tx, progress_id, &err.message, env.now()).await?;
        progress::fire(&mut tx, progress_id, Event::Fail, env.now()).await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn run_batch_update(
    env: &Env<'_>,
    shard: Option<i64>,
    progress_id: i64,
    user: i64,
    ids: &[R],
    event: &str,
) -> Result<(), JobError> {
    let mut errors = IndexMap::<String, Vec<String>>::new();
    let mut completed = 0;
    let mut processed = 0;
    for batch in ids.chunks((ids.len() / 20).max(4)) {
        for id in batch {
            let raw = string_id(id);
            match update_one(env, shard, user, raw.parse().ok(), event).await {
                Ok(()) => completed += 1,
                Err(e) => errors.entry(e.message).or_default().push(raw),
            }
            processed += 1;
        }
        sqlx::query("UPDATE progresses SET completion=$2,updated_at=$3 WHERE id=$1")
            .bind(progress_id)
            .bind(100.0 * processed as f64 / ids.len() as f64)
            .bind(env.now())
            .execute(env.pool)
            .await?;
    }
    let mut message = if completed == 1 {
        "1 conversation processed".to_owned()
    } else {
        format!("{completed} conversations processed")
    };
    for (error, failed) in errors {
        message.push_str(&format!("\n{error}: {}", failed.join(", ")));
    }
    let mut tx = env.pool.begin().await?;
    sqlx::query("UPDATE progresses SET completion=100, message=$2 WHERE id=$1")
        .bind(progress_id)
        .bind(message)
        .execute(&mut *tx)
        .await?;
    let finish = if completed > 0 {
        if let Some(msg) = canvas_jobs::worker::test_fail_progress_complete() {
            return Err(JobError::new(msg));
        }
        Event::Complete
    } else {
        Event::Fail
    };
    progress::fire(&mut tx, progress_id, finish, env.now()).await?;
    tx.commit().await?;
    Ok(())
}

async fn update_one(
    env: &Env<'_>,
    shard: Option<i64>,
    user: i64,
    id: Option<i64>,
    event: &str,
) -> Result<(), JobError> {
    let missing = || JobError::new("The user is not participating in this conversation");
    let id = id.ok_or_else(missing)?;
    let mut cp = store::find_participant(env.pool, user, id, true)
        .await?
        .ok_or_else(missing)?;
    if event == "destroy" {
        conversations::remove_all_messages(env.pool, cp, env.now())
            .await
            .map_err(job_error)?;
        if env.local {
            return regenerate(env, id).await;
        }
        let method =
            PerformableMethod::on_class("StreamItem", "generate_or_update").arg(R::ActiveRecord {
                class: "Conversation".into(),
                id,
            });
        let opts = RubyOptions {
            priority: 25,
            shard_id: shard,
            ..Default::default()
        };
        let mut conn = env.pool.acquire().await?;
        ruby::enqueue(
            &mut conn,
            &RubyJob::PerformableMethod(method),
            &opts,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(format!("stream update: {e:?}")))?;
        return Ok(());
    }
    let old = cp.workflow_state.clone();
    let old_label = cp.label.clone();
    if old == "archived" && matches!(event, "mark_as_read" | "mark_as_unread") {
        canvas_jobs::worker::record_statsd(
            "distributed_increment",
            "inbox.conversation.unarchived.legacy",
        );
    }
    let state = match event {
        "mark_as_read" => Some("read"),
        "mark_as_unread" => Some("unread"),
        "archive" => Some("archived"),
        _ => None,
    };
    let star = match event {
        "star" => Some(true),
        "unstar" => Some(false),
        _ => None,
    };
    conversations::apply_participant_update(env.pool, &mut cp, false, None, state, star)
        .await
        .map_err(job_error)?;
    if old != cp.workflow_state || old_label != cp.label {
        let delta = i32::from(cp.workflow_state == "unread") - i32::from(old == "unread");
        store::save_participant(env.pool, &cp, env.now()).await?;
        if delta != 0 {
            store::bump_unread_count(env.pool, user, delta, env.now()).await?;
        }
    }
    Ok(())
}

async fn service_call(env: &Env<'_>, root_id: i64) -> Result<api::Call, JobError> {
    let root = canvas_db::accounts::find(env.pool, root_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    Ok(api::Call {
        ctx: Ctx::for_service(super::app(), Clock::Frozen(env.now().and_utc()), root),
        params: Default::default(),
        enc: api::Encoding { string_ids: false },
        origin: String::new(),
    })
}

async fn reply(
    env: &Env<'_>,
    participant: i64,
    message: &[R],
    users: &R,
    included: &R,
    tags: &R,
) -> Result<(), JobError> {
    let [author, R::Str(body), options] = message else {
        return Err(JobError::new(
            "invalid Conversation.build_message arguments",
        ));
    };
    let author = record(author, "User")?;
    let root_id = string_id(field(options, "root_account_id"))
        .parse::<i64>()
        .map_err(|_| JobError::new("missing conversation root account"))?;
    let pool = env.pool;
    let call = service_call(env, root_id).await?;
    let cp = store::find_participants_by_ids(pool, &[participant])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| JobError::not_found("ConversationParticipant"))?;
    let conv = store::conversation_by_id(pool, cp.conversation_id)
        .await?
        .ok_or_else(|| JobError::not_found("Conversation"))?;
    let recipients = match users {
        R::Nil => None,
        R::Array(values) => Some(
            values
                .iter()
                .map(|value| match value {
                    R::ActiveRecord { class, id }
                        if class == "User" || class == "MessageableUser" =>
                    {
                        Ok(*id)
                    }
                    _ => Err(JobError::new("invalid message recipient")),
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        _ => return Err(JobError::new("invalid message recipients")),
    };
    let now = env.now();
    if let Some(ids) = &recipients {
        if conv.private_hash.is_none() {
            let existing = store::conversation_participant_user_ids(pool, conv.id).await?;
            let new: Vec<_> = ids
                .iter()
                .copied()
                .filter(|id| !existing.contains(id))
                .collect();
            store::add_group_participants(
                pool,
                conv.id,
                cp.user_id,
                &new,
                true,
                conv.has_attachments,
                conv.has_media_objects,
                conv.root_account_ids.as_deref().unwrap_or_default(),
                now,
            )
            .await?;
        }
    }
    let ids: Vec<i64> = strings(included)
        .iter()
        .filter_map(|id| id.parse().ok())
        .collect();
    for msg in store::find_messages_by_ids(pool, &ids).await? {
        conversations::share_existing_message(pool, &conv, msg.id, author, recipients.as_deref())
            .await
            .map_err(job_error)?;
    }
    let (forwarded, has_attachments, has_media) = conversations::validate_forwarded_messages(
        pool,
        author,
        &strings(field(options, "forwarded_message_ids")),
    )
    .await
    .map_err(job_error)?;
    let mut extras = conversations::resolve_message_media_and_attachments(
        pool,
        author,
        root_id,
        &strings(field(options, "attachment_ids")),
        None,
        None,
        has_attachments,
        has_media,
        now,
    )
    .await
    .map_err(job_error)?;
    // The controller already associated the media object with its author.
    if let R::ActiveRecord { class, id } = field(options, "media_comment") {
        if class != "MediaObject" {
            return Err(JobError::new("invalid media comment"));
        }
        let media = canvas_db::media_objects_rows::find_media_object_by_id(pool, *id)
            .await?
            .ok_or_else(|| JobError::not_found("MediaObject"))?;
        extras.media_object_id = Some(*id);
        extras.media_comment_id = Some(media.media_id);
        extras.media_comment_type = media.media_type;
        extras.has_media_objects = true;
    }
    conversations::add_message_to_conversation(
        &call,
        pool,
        &conv,
        author,
        body,
        matches!(field(options, "generated"), R::Bool(true)),
        matches!(field(options, "automated"), R::Bool(true)),
        root_id,
        forwarded.as_deref(),
        &extras,
        &strings(tags),
        false,
        recipients.as_deref(),
        now,
    )
    .await
    .map_err(job_error)?;
    Ok(())
}

#[cfg(test)]
mod tests;
fn instant(value: &Y) -> Result<chrono::NaiveDateTime, JobError> {
    let time = match value {
        Y::Time(t) | Y::DateTime(t) => Some(*t),
        Y::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            ivars.iter().find_map(|(k, v)| match (k, v) {
                (Y::Str(key), Y::Time(t)) if key == "utc" => Some(*t),
                _ => None,
            })
        }
        _ => None,
    };
    time.and_then(canvas_web_core::routes::auth::login::yaml_time_to_naive_utc)
        .ok_or_else(|| JobError::new("invalid job timestamp"))
}
