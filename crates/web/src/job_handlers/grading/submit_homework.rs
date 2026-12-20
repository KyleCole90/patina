//! `Services::SubmitHomeworkService::CopyWorker#perform` and
//! `Services::SubmitHomeworkService::SubmitWorker#perform` (URL file upload
//! download, quota check, storage, duplicate handling, optional assignment
//! submission, progress tracking, `AttachmentUploadStatus`, and failure email).
use super::{ActionEnv, Call, Clock, Env, JobError, R, capture, module_action, zipper};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{assignments_store, files_store as files, submissions_grading as grades};
use canvas_jobs::{
    progress::{self, Event},
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender},
};
use canvas_web_core::{
    canvas_http::{self, HttpError},
    file_store::{self, LocalStore},
    i18n,
    routes::{auth::redis_client::RedisClient, files::thumbnail::dimensions_of, respondus},
    ruby_uri,
};
use chrono::NaiveDateTime;
use std::path::Path;

pub(super) const COPY_WORKER_TAG: &str = "Services::SubmitHomeworkService::CopyWorker#perform";
pub(super) const SUBMIT_WORKER_TAG: &str = "Services::SubmitHomeworkService::SubmitWorker#perform";

const FAILURE_FROM_NAME: &str = "notifications@instructure.com";
const ATTACHMENT_UPLOAD_STATUS_TTL_SECS: i64 = 86_400;

pub(in crate::job_handlers) struct CloneUrlExecutor {
    pub url: String,
    pub duplicate_handling: String,
    pub check_quota: bool,
    pub opts_progress_id: Option<i64>,
    pub quota_context: Option<(String, i64)>,
}

struct CopyWorkerPayload {
    attachment_id: i64,
    progress_id: i64,
    executor: CloneUrlExecutor,
}

struct SubmitWorkerPayload {
    attachment_id: i64,
    progress_id: i64,
    eula_agreement_timestamp: Option<String>,
    comment: Option<String>,
    executor: CloneUrlExecutor,
}

pub(in crate::job_handlers) struct CloneUrlOutcome {
    pub attachment: files::AttachmentRow,
    errored: bool,
    error_message: Option<String>,
}

enum CloneErr {
    TooManyRedirects,
    InvalidResponseCode { code: u16, body_head: Option<String> },
    RelativeUri,
    InvalidUrl,
    Timeout,
    OverQuota { size: i64 },
    /// `body`: `CanvasHttp::Error#body`, the message it was raised with.
    Unexpected { detail: String, body: Option<String> },
}

fn field<'a>(value: &'a R, key: &str) -> Option<&'a R> {
    let entries = match value {
        R::Struct { fields, .. }
        | R::Object { ivars: fields, .. }
        | R::Hash(fields)
        | R::HashWithIndifferentAccess(fields) => fields,
        _ => return None,
    };
    entries
        .iter()
        .rev()
        .find_map(|(k, v)| matches!(k, R::Str(s) | R::Symbol(s) if s == key).then_some(v))
}

fn ruby_int(value: Option<&R>) -> Option<i64> {
    match value {
        Some(R::Int(n)) => Some(*n),
        Some(R::Str(s)) => s.parse().ok(),
        _ => None,
    }
}

fn ruby_opt_string(value: Option<&R>) -> Option<String> {
    match value {
        Some(R::Str(s)) => Some(s.clone()),
        Some(R::Symbol(s)) => Some(s.clone()),
        Some(R::Int(n)) => Some(n.to_string()),
        Some(R::Float(f)) => Some(f.to_string()),
        _ => None,
    }
}

fn parse_executor(value: &R) -> Result<CloneUrlExecutor, JobError> {
    let url = match field(value, "url") {
        Some(R::Str(s)) => s.clone(),
        Some(R::Nil) | None => String::new(),
        Some(other) => {
            return Err(JobError::new(format!(
                "Invalid CloneUrlExecutor url: {other:?}"
            )));
        }
    };
    let duplicate_handling = match field(value, "duplicate_handling") {
        Some(R::Str(s) | R::Symbol(s)) if !s.is_empty() => s.clone(),
        _ => "overwrite".to_string(),
    };
    let check_quota = !matches!(
        field(value, "check_quota"),
        None | Some(R::Nil | R::Bool(false))
    );
    let opts = field(value, "opts");
    let opts_progress_id = opts.and_then(|o| match field(o, "progress") {
        Some(R::ActiveRecord { class, id }) if class == "Progress" => Some(*id),
        Some(R::Int(id)) => Some(*id),
        _ => None,
    });
    let quota_context = opts.and_then(|o| match field(o, "quota_context") {
        Some(R::ActiveRecord { class, id }) => Some((class.clone(), *id)),
        _ => None,
    });
    Ok(CloneUrlExecutor {
        url,
        duplicate_handling,
        check_quota,
        opts_progress_id,
        quota_context,
    })
}

fn parse_copy_worker(call: &Call) -> Result<CopyWorkerPayload, JobError> {
    let attachment_id = ruby_int(call.field("attachment_id"))
        .ok_or_else(|| JobError::new("Missing attachment_id for CopyWorker"))?;
    let progress_id = ruby_int(call.field("progress_id"))
        .ok_or_else(|| JobError::new("Missing progress_id for CopyWorker"))?;
    let exec = call
        .field("clone_url_executor")
        .ok_or_else(|| JobError::new("Missing clone_url_executor for CopyWorker"))?;
    Ok(CopyWorkerPayload {
        attachment_id,
        progress_id,
        executor: parse_executor(exec)?,
    })
}

fn parse_submit_worker(call: &Call) -> Result<SubmitWorkerPayload, JobError> {
    let attachment_id = ruby_int(call.field("attachment_id"))
        .ok_or_else(|| JobError::new("Missing attachment_id for SubmitWorker"))?;
    let progress_id = ruby_int(call.field("progress_id"))
        .ok_or_else(|| JobError::new("Missing progress_id for SubmitWorker"))?;
    let exec = call
        .field("clone_url_executor")
        .ok_or_else(|| JobError::new("Missing clone_url_executor for SubmitWorker"))?;
    Ok(SubmitWorkerPayload {
        attachment_id,
        progress_id,
        eula_agreement_timestamp: ruby_opt_string(call.field("eula_agreement_timestamp")),
        comment: ruby_opt_string(call.field("comment")),
        executor: parse_executor(exec)?,
    })
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        COPY_WORKER_TAG => perform_copy_worker(env, call).await,
        SUBMIT_WORKER_TAG => perform_submit_worker(env, call).await,
        other => Err(JobError::new(format!(
            "Unhandled SubmitHomeworkService job: {other}"
        ))),
    }
}

pub(super) async fn on_permanent_failure(
    env: &Env<'_>,
    call: &Call,
    error: &JobError,
) -> Result<(), sqlx::Error> {
    match call.tag.as_str() {
        COPY_WORKER_TAG => {
            if let Some(progress_id) = ruby_int(call.field("progress_id")) {
                let _ = copy_worker_mark_as_failure(env, call, progress_id, &error.message).await;
            }
        }
        SUBMIT_WORKER_TAG => {
            if let (Some(att_id), Some(progress_id)) = (
                ruby_int(call.field("attachment_id")),
                ruby_int(call.field("progress_id")),
            ) {
                let att = files::attachment_by_id(env.pool, att_id).await?;
                let mut conn = env.pool.acquire().await?;
                let prog = progress::find(&mut conn, progress_id).await?;
                if let Some(prog) = prog {
                    let _ = submit_homework_failed(
                        env,
                        call,
                        &prog,
                        att.as_ref(),
                        &error.message,
                    )
                    .await;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

async fn perform_copy_worker(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let payload = parse_copy_worker(call)?;
    let pool = env.pool;
    let now = env.now();

    let mut conn = pool.acquire().await?;
    let prog = progress::find(&mut conn, payload.progress_id)
        .await?
        .ok_or_else(|| JobError::not_found("Progress"))?;
    if prog.workflow_state != "running" {
        progress::fire(&mut conn, prog.id, Event::Start, now).await?;
    }
    drop(conn);

    let att = match files::attachment_by_id(pool, payload.attachment_id).await? {
        Some(a) => a,
        None => {
            let msg = format!("Couldn't find Attachment with 'id'={}", payload.attachment_id);
            copy_worker_mark_as_failure(env, call, payload.progress_id, &msg).await?;
            return Ok(());
        }
    };

    let outcome = match clone_url(env, call.job_id, &att, &payload.executor).await {
        Ok(outcome) => outcome,
        Err(err) => {
            copy_worker_mark_as_failure(env, call, payload.progress_id, &err.message).await?;
            return Ok(());
        }
    };

    if outcome.errored {
        let msg = outcome.error_message.unwrap_or_default();
        copy_worker_mark_as_failure(env, call, payload.progress_id, &msg).await?;
        return Ok(());
    }

    let mut conn = pool.acquire().await?;
    let latest = progress::find(&mut conn, payload.progress_id)
        .await?
        .ok_or_else(|| JobError::not_found("Progress"))?;
    if latest.workflow_state != "failed" {
        progress::fire(&mut conn, latest.id, Event::Complete, now).await?;
    }
    Ok(())
}

async fn perform_submit_worker(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let payload = parse_submit_worker(call)?;
    let pool = env.pool;
    let now = env.now();

    let att = files::attachment_by_id(pool, payload.attachment_id)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;

    let mut conn = pool.acquire().await?;
    let prog = progress::find(&mut conn, payload.progress_id)
        .await?
        .ok_or_else(|| JobError::not_found("Progress"))?;
    if prog.workflow_state != "running" {
        progress::fire(&mut conn, prog.id, Event::Start, now).await?;
    }
    drop(conn);

    attachment_upload_status_pending(pool, att.id, env.local).await;

    let outcome = match clone_url(env, call.job_id, &att, &payload.executor).await {
        Ok(outcome) => outcome,
        Err(err) => {
            submit_homework_failed(env, call, &prog, Some(&att), &err.message).await?;
            return Ok(());
        }
    };

    if outcome.errored {
        let msg = outcome.error_message.unwrap_or_default();
        submit_homework_failed(env, call, &prog, Some(&outcome.attachment), &msg).await?;
        return Ok(());
    }

    if let Err(err) = submit_assignment_homework(
        env,
        call,
        &prog,
        &outcome.attachment,
        payload.eula_agreement_timestamp.as_deref(),
        payload.comment.as_deref(),
    )
    .await
    {
        submit_homework_failed(env, call, &prog, Some(&outcome.attachment), &err.message).await?;
        return Ok(());
    }

    // `homework_service.success!`
    let results_yaml = yaml::encode(&Y::Hash(vec![(
        Y::Str("id".into()),
        Y::Int(outcome.attachment.id),
    )]));
    let mut conn = pool.acquire().await?;
    progress::set_results(&mut conn, prog.id, &results_yaml, now).await?;
    progress::fire(&mut conn, prog.id, Event::Complete, now).await?;
    drop(conn);
    attachment_upload_status_clear(pool, outcome.attachment.id, env.local).await;

    Ok(())
}

async fn copy_worker_mark_as_failure(
    env: &Env<'_>,
    call: &Call,
    progress_id: i64,
    message: &str,
) -> Result<(), JobError> {
    let now = env.now();
    let worker = format!(
        "{}:{}",
        canvas_web_core::api::error_report::hostname(),
        std::process::id()
    );
    let _ = capture::capture(
        env,
        "Services::SubmitHomeworkService::CopyWorker",
        message,
        vec![
            (Y::Str("inst.team".into()), Y::Str("unknown".into())),
            (
                Y::Str("type".into()),
                Y::Str("Services::SubmitHomeworkService::CopyWorker".into()),
            ),
            (Y::Str("request_id".into()), Y::Str(call.job_id.to_string())),
            (Y::Str("session_id".into()), Y::Str(worker)),
        ],
    )
    .await;

    let mut conn = env.pool.acquire().await?;
    progress::set_message(&mut conn, progress_id, message, now).await?;
    progress::fire(&mut conn, progress_id, Event::Fail, now).await?;
    Ok(())
}

async fn submit_homework_failed(
    env: &Env<'_>,
    call: &Call,
    prog: &progress::Progress,
    att: Option<&files::AttachmentRow>,
    message: &str,
) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();

    let mut conn = pool.acquire().await?;
    progress::set_message(&mut conn, prog.id, message, now).await?;
    progress::fire(&mut conn, prog.id, Event::Fail, now).await?;
    drop(conn);

    if let Some(att) = att {
        sqlx::query(
            "INSERT INTO attachment_upload_statuses (attachment_id, error, created_at) \
             VALUES ($1, $2, $3)",
        )
        .bind(att.id)
        .bind(message)
        .bind(now)
        .execute(pool)
        .await?;
        attachment_upload_status_clear(pool, att.id, env.local).await;

        enqueue_failure_email(env, call, prog, att).await?;
    }
    Ok(())
}

async fn enqueue_failure_email(
    env: &Env<'_>,
    call: &Call,
    prog: &progress::Progress,
    att: &files::AttachmentRow,
) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();

    let assignment_name: String = if prog.context_type == "Assignment" {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT title FROM assignments WHERE id = $1",
        )
        .bind(prog.context_id)
        .fetch_optional(pool)
        .await?
        .flatten()
        .unwrap_or_default()
    } else {
        String::new()
    };

    let user_email: Option<String> = if let Some(uid) = prog.user_id {
        sqlx::query_scalar(
            "SELECT path FROM communication_channels \
             WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired' \
             ORDER BY position ASC, id ASC LIMIT 1",
        )
        .bind(uid)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };

    let display_name = att
        .display_name
        .as_deref()
        .or(att.filename.as_deref())
        .unwrap_or_default();

    let body = format!(
        "Your file, {display_name}, failed to upload to your Canvas assignment, {assignment_name}. \
         Please re-submit to the assignment or contact your instructor if you are no longer able to do so."
    );
    let subject = format!("Submission upload failed: {assignment_name}");

    let open_struct = RubyValue::Object {
        class: "OpenStruct".into(),
        ivars: vec![
            (
                RubyValue::Str("from_name".into()),
                RubyValue::Str(FAILURE_FROM_NAME.into()),
            ),
            (RubyValue::Str("subject".into()), RubyValue::Str(subject)),
            (
                RubyValue::Str("to".into()),
                user_email.map_or(RubyValue::Nil, RubyValue::Str),
            ),
            (RubyValue::Str("body".into()), RubyValue::Str(body)),
        ],
    };

    let job = RubyJob::Struct {
        class: "Services::SubmitHomeworkService::EmailWorker".into(),
        fields: vec![("message".into(), open_struct)],
        tag: None,
    };
    let opts = RubyOptions {
        shard_id: call.shard_id,
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

async fn submit_assignment_homework(
    env: &Env<'_>,
    call: &Call,
    prog: &progress::Progress,
    att: &files::AttachmentRow,
    eula_agreement_timestamp: Option<&str>,
    comment: Option<&str>,
) -> Result<(), JobError> {
    if prog.context_type != "Assignment" {
        return Err(JobError::new(format!(
            "Progress context {} does not support submit_homework",
            prog.context_type
        )));
    }
    let user_id = prog
        .user_id
        .ok_or_else(|| JobError::not_found("Progress user"))?;
    let assignment_id = prog.context_id;
    let pool = env.pool;
    let now = env.now();

    let a = grades::load_grading_assignment(pool, assignment_id)
        .await?
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let app = super::super::app();
    let clock = Clock::Frozen(now.and_utc());
    let ctx = ActionEnv {
        app,
        clock: &clock,
        domain_root_account_id: a.root_account_id,
    };
    let post_manually =
        assignments_store::assignment_post_manually(pool, a.context_id, assignment_id).await?;
    let flags = canvas_flags::Env {
        pool,
        registry: env.flags,
        local: env.local,
        domain_root_account_id: Some(a.root_account_id),
        site_admin_id: None,
    };
    let target = canvas_flags::Target::account(&flags, a.root_account_id).await?;
    let discussion_checkpoints_enabled = flags
        .feature_enabled(&target, "discussion_checkpoints")
        .await?;
    let existing = grades::load_submission_any_state(pool, assignment_id, user_id).await?;
    let request_id = call.job_id.to_string();
    let opts = grades::SubmitHomeworkOpts {
        submission_type: Some("online_upload"),
        body: None,
        url: None,
        attachment_ids: Some(vec![att.id]),
        media_comment_id: None,
        media_comment_type: None,
        submitted_at: Some(prog.created_at),
        comment,
        group_comment: false,
        eula_agreement_timestamp,
        resource_link_lookup_uuid: None,
        annotatable_attachment_id: None,
        effective_due_date: existing.and_then(|s| s.cached_due_date),
        post_manually,
        discussion_checkpoints_enabled,
        encryption_key: app.encryption_keys.current(),
        request_id: &request_id,
    };
    module_action::with_module_actions_env(
        ctx,
        grades::submit_homework(pool, assignment_id, user_id, &opts, now),
    )
    .await
    .map_err(|e| JobError::new(e.0))?
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

/// Port of `Attachment#clone_url(url, duplicate_handling, check_quota, opts = {})`
/// (`app/models/attachment.rb:2408-2461`) and `Attachment.clone_url_as_attachment`
/// (`app/models/attachment.rb:2542-2588`).
pub(in crate::job_handlers) async fn clone_url(
    env: &Env<'_>,
    job_id: i64,
    att: &files::AttachmentRow,
    exec: &CloneUrlExecutor,
) -> Result<CloneUrlOutcome, JobError> {
    let pool = env.pool;
    let now = env.now();

    // Attachment#clone_url saves on both success and failure. Before validation
    // set_root_account supplies the job account for a legacy attachment.
    let root = match att.root_account_id {
        Some(id) => Some(id),
        None => canvas_jobs::worker::job_root_account(env.pool).await?,
    };
    match clone_url_inner(env, att, exec, root).await {
        Ok(final_att) => Ok(CloneUrlOutcome {
            attachment: final_att,
            errored: false,
            error_message: None,
        }),
        Err(err) => {
            let url = &exec.url;
            let upload_error_message = match &err {
                CloneErr::TooManyRedirects => format!("Too many redirects for {url}"),
                CloneErr::InvalidResponseCode { code, body_head } => {
                    capture_clone_error(
                        env,
                        job_id,
                        url,
                        Some(*code),
                        body_head.as_deref(),
                        // `InvalidResponseCodeError.new(code, body_head).message`
                        body_head.as_deref().unwrap_or("CanvasHttp::InvalidResponseCodeError"),
                    )
                    .await;
                    format!("Invalid response code, expected 200 got {code} for {url}")
                }
                CloneErr::RelativeUri => format!("No host provided for the URL: {url}"),
                CloneErr::InvalidUrl => format!("Could not parse the URL: {url}"),
                CloneErr::Timeout => format!("The request timed out: {url}"),
                CloneErr::OverQuota { size } => {
                    let bytes = i18n::delimited("en", *size);
                    format!("file size exceeds quota limits: {bytes} bytes")
                }
                CloneErr::Unexpected { detail, body } => {
                    capture_clone_error(env, job_id, url, None, body.as_deref(), detail)
                        .await;
                    format!("An unknown error occurred downloading from {url}")
                }
            };

            if let Some(pid) = exec.opts_progress_id {
                let mut conn = pool.acquire().await?;
                progress::set_message(&mut conn, pid, &upload_error_message, now).await?;
                progress::fire(&mut conn, pid, Event::Fail, now).await?;
            }

            let updated: files::AttachmentRow = sqlx::query_as(&format!(
                "UPDATE attachments \
                 SET file_state = 'errored', workflow_state = 'errored', \
                     upload_error_message = $2, updated_at = $3, root_account_id = COALESCE(root_account_id, $4) \
                 WHERE id = $1 \
                 RETURNING {ATTACHMENT_RETURNING}"
            ))
            .bind(att.id)
            .bind(&upload_error_message)
            .bind(now)
            .bind(root)
            .fetch_one(pool)
            .await?;

            if let (Some(kind), Some(cid)) = (updated.context_type.as_deref(), updated.context_id) {
                if kind != "ConversationMessage" {
                    let _ = files::touch_context(pool, kind, cid, now).await;
                }
            }

            Ok(CloneUrlOutcome {
                attachment: updated,
                errored: true,
                error_message: Some(upload_error_message),
            })
        }
    }
}

const ATTACHMENT_RETURNING: &str = "id, context_id, context_type, size, folder_id, content_type, \
     filename, uuid, display_name, created_at, updated_at, workflow_state, user_id, locked, \
     file_state, deleted_at, position, lock_at, unlock_at, could_be_locked, root_attachment_id, \
     cloned_item_id, migration_id, namespace, media_entry_id, md5, encoding, need_notify, \
     upload_error_message, replacement_attachment_id, usage_rights_id, modified_at, viewed_at, \
     instfs_uuid, root_account_id, category, visibility_level, only_visible_to_overrides";

async fn clone_url_inner(
    env: &Env<'_>,
    att: &files::AttachmentRow,
    exec: &CloneUrlExecutor,
    root: Option<i64>,
) -> Result<files::AttachmentRow, CloneErr> {
    let pool = env.pool;
    let now = env.now();

    // Step 1: `CanvasHttp.validate_url(url, check_host: true)` (syntax + scheme + host)
    let normalized_url = match ruby_uri::http_url(&exec.url) {
        Ok(u) => u,
        Err(("CanvasHttp::RelativeUriError", _)) => return Err(CloneErr::RelativeUri),
        Err(_) => return Err(CloneErr::InvalidUrl),
    };

    // Step 2: `CanvasHttp.get(url)` (redirect_limit: 3, SSRF check_host: true, circuit breaker)
    let resp = match canvas_http::get_full(&normalized_url, 3, env.local).await {
        Ok(r) => r,
        Err(HttpError::TooManyRedirects) => return Err(CloneErr::TooManyRedirects),
        Err(HttpError::OpenTimeout | HttpError::ReadTimeout) => return Err(CloneErr::Timeout),
        Err(HttpError::Url) => return Err(CloneErr::InvalidUrl),
        Err(other) => {
            let (class, detail) = canvas_http::ruby_error(&other, &normalized_url);
            // Only a `CanvasHttp::Error` raised with a message has a body.
            let body = (class.starts_with("CanvasHttp::") && detail != class).then(|| detail.clone());
            return Err(CloneErr::Unexpected { detail, body });
        }
    };

    if resp.status != 200 {
        let body_head = if resp.body.is_empty() {
            None
        } else {
            let slice = &resp.body[..resp.body.len().min(4096)];
            Some(format!("{}...", String::from_utf8_lossy(slice)))
        };
        return Err(CloneErr::InvalidResponseCode {
            code: resp.status,
            body_head,
        });
    }

    let uri_basename = uri_path_basename(&normalized_url);
    let size = resp.body.len() as i64;
    let content_type = resolve_content_type(
        att.content_type.as_deref(),
        &resp.body,
        resp.header("content-type"),
    )
    .await;

    let store = LocalStore::from_env(env.local).map_err(|e| CloneErr::Unexpected {
        body: None,
        detail: e.0.to_string(),
    })?;

    let instfs_cfg = file_store::instfs_enabled(pool, env.local)
        .await
        .map_err(|e| CloneErr::Unexpected {
            body: None,
            detail: e.to_string(),
        })?;

    let mut saved_att = if instfs_cfg.is_some() {
        let fname = att
            .filename
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&uri_basename);
        let display = att
            .display_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(fname);
        let mut temp = att.clone();
        temp.filename = Some(fname.to_string());
        temp.display_name = Some(display.to_string());
        temp.content_type = Some(content_type.clone());
        store
            .store_attachment(pool, &temp, &resp.body, now)
            .await
            .map_err(|e| CloneErr::Unexpected {
                body: None,
                detail: e.to_string(),
            })?;
        sqlx::query_as::<_, files::AttachmentRow>(&format!(
            "UPDATE attachments \
             SET filename = $2, display_name = $3, content_type = $4, size = $5, \
                 workflow_state = 'processed', updated_at = $6, root_account_id = COALESCE(root_account_id, $7) \
             WHERE id = $1 \
             RETURNING {ATTACHMENT_RETURNING}"
        ))
        .bind(att.id)
        .bind(fname)
        .bind(display)
        .bind(&content_type)
        .bind(size)
        .bind(now)
        .bind(root)
        .fetch_one(pool)
        .await
        .map_err(|e| CloneErr::Unexpected {
            body: None,
            detail: e.to_string(),
        })?
    } else {
        // Local or S3 storage (`attachment.uploaded_data = tmpfile`)
        let orig_name = att
            .filename
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&uri_basename);
        let orig_name = strip_timestamp_prefix(orig_name);
        let mut stored_filename = zipper::stored_name(orig_name, now)
            .map_err(|e| CloneErr::Unexpected { body: None, detail: e.message })?;
        if !stored_filename.contains('.') {
            if let Some(ext) = file_store::extension_for_mime(&content_type) {
                stored_filename.push('.');
                stored_filename.push_str(ext);
            }
        }
        let display_name = att
            .display_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| file_store::truncate_filename(orig_name, 255));

        let md5: Option<String> = if resp.body.is_empty() {
            None
        } else {
            Some(file_store::md5_hex(&resp.body))
        };

        // `AttachmentFu#find_existing_attachment_for_md5` deduplication
        let existing_root = if let (Some(digest), Some(ns)) = (md5.as_deref(), att.namespace.as_deref()) {
            find_existing_md5_root(pool, &store, att, digest, ns, &content_type).await
        } else {
            None
        };

        let (final_filename, root_att_id) = if let Some(root_id) = existing_root {
            (None, Some(root_id))
        } else {
            let mut to_write = att.clone();
            to_write.filename = Some(stored_filename.clone());
            to_write.content_type = Some(content_type.clone());
            store
                .write_attachment(&to_write, &resp.body, now)
                .await
                .map_err(|e| CloneErr::Unexpected {
                    body: None,
                    detail: e.to_string(),
                })?;
            (Some(stored_filename), None)
        };

        let modified_at = att.modified_at.unwrap_or(now);
        sqlx::query_as::<_, files::AttachmentRow>(&format!(
            "UPDATE attachments \
             SET filename = $2, display_name = $3, content_type = $4, size = $5, \
                 md5 = $6, root_attachment_id = $7, workflow_state = 'processed', \
                 modified_at = $8, updated_at = $9, root_account_id = COALESCE(root_account_id, $10) \
             WHERE id = $1 \
             RETURNING {ATTACHMENT_RETURNING}"
        ))
        .bind(att.id)
        .bind(final_filename.as_deref())
        .bind(&display_name)
        .bind(&content_type)
        .bind(size)
        .bind(md5.as_deref())
        .bind(root_att_id)
        .bind(modified_at)
        .bind(now)
        .bind(root)
        .fetch_one(pool)
        .await
        .map_err(|e| CloneErr::Unexpected {
            body: None,
            detail: e.to_string(),
        })?
    };

    // `run_after_attachment_saved` fires on the first `save!` (which runs before `over_quota?`
    // when `check_quota` is true, or as the availability `save!` otherwise).
    run_after_attachment_saved(env, &saved_att, &store, &resp.body, now).await;

    // Step 3: `if check_quota` -> `Attachment.over_quota?(opts[:quota_context] || context, size)`
    if exec.check_quota {
        let quota_ctx = exec.quota_context.as_ref().map(|(ct, id)| (ct.as_str(), *id)).or_else(|| {
            saved_att
                .context_type
                .as_deref()
                .zip(saved_att.context_id)
        });
        if let Some((qct, qid)) = quota_ctx {
            let site_admin = canvas_db::accounts::special(pool, "site_admin")
                .await
                .map_err(|e| CloneErr::Unexpected {
                    body: None,
                    detail: e.to_string(),
                })?
                .map(|a| a.id);
            let (quota, used) = files::get_quota(pool, qct, qid, site_admin)
                .await
                .map_err(|e| CloneErr::Unexpected {
                    body: None,
                    detail: e.to_string(),
                })?;
            if quota < used.saturating_add(size) {
                return Err(CloneErr::OverQuota { size });
            }
        }
    }

    // Step 4: `self.file_state = "available"; save!` (+ `before_save :set_need_notify`)
    saved_att = files::mark_attachment_available(pool, saved_att.id, now)
        .await
        .map_err(|e| CloneErr::Unexpected {
            body: None,
            detail: e.to_string(),
        })?;
    maybe_set_need_notify(pool, &saved_att).await;

    if let (Some(kind), Some(cid)) = (saved_att.context_type.as_deref(), saved_att.context_id) {
        if kind != "ConversationMessage" {
            let _ = files::touch_context(pool, kind, cid, now).await;
        }
    }

    // Step 5: `opts[:progress]&.set_results({ id: })`
    if let Some(pid) = exec.opts_progress_id {
        let results_yaml = yaml::encode(&Y::Hash(vec![(
            Y::Symbol("id".into()),
            Y::Int(saved_att.id),
        )]));
        let mut conn = pool.acquire().await.map_err(|e| CloneErr::Unexpected {
            body: None,
            detail: e.to_string(),
        })?;
        progress::set_results(&mut conn, pid, &results_yaml, now)
            .await
            .map_err(|e| CloneErr::Unexpected {
                body: None,
                detail: e.to_string(),
            })?;
    }

    // Step 6: `handle_duplicates(duplicate_handling || "overwrite")`
    let prev_could_be_locked = saved_att.could_be_locked;
    let dup_had_could_be_locked = if exec.duplicate_handling == "overwrite" {
        if let Some(fid) = saved_att.folder_id {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM attachments \
                 WHERE folder_id = $1 AND display_name = $2 \
                   AND file_state <> 'deleted' AND id <> $3 AND could_be_locked = true)",
            )
            .bind(fid)
            .bind(saved_att.display_name.as_deref().unwrap_or(""))
            .bind(saved_att.id)
            .fetch_one(pool)
            .await
            .unwrap_or(false)
        } else {
            false
        }
    } else {
        false
    };
    let mut final_att =
        file_store::handle_duplicates(pool, &saved_att, &exec.duplicate_handling, None, now)
            .await
            .map_err(|e| CloneErr::Unexpected {
                body: None,
                detail: e.to_string(),
            })?;
    if exec.duplicate_handling == "overwrite" {
        // Match Rails `Attachment#destroy` setting `modified_at` on overwritten rows and
        // `copy_access_attributes!` preserving `NULL` `could_be_locked` when unset.
        let _ = sqlx::query(
            "UPDATE attachments SET modified_at = $2 \
             WHERE replacement_attachment_id = $1 AND file_state = 'deleted' AND deleted_at = $2",
        )
        .bind(final_att.id)
        .bind(now)
        .execute(pool)
        .await;
        if prev_could_be_locked.is_none()
            && !dup_had_could_be_locked
            && final_att.could_be_locked == Some(false)
        {
            let _ = sqlx::query(
                "UPDATE attachments SET could_be_locked = NULL WHERE id = $1",
            )
            .bind(final_att.id)
            .execute(pool)
            .await;
            final_att.could_be_locked = None;
        }
    }

    Ok(final_att)
}

async fn maybe_set_need_notify(pool: &canvas_db::PgPool, att: &files::AttachmentRow) {
    let (Some(kind), Some(cid), Some(fid)) = (
        att.context_type.as_deref(),
        att.context_id,
        att.folder_id,
    ) else {
        return;
    };
    let ctx_available = match kind {
        "Course" => sqlx::query_scalar::<_, bool>(
            "SELECT workflow_state = 'available' FROM courses WHERE id = $1",
        )
        .bind(cid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or(false),
        "Group" => sqlx::query_scalar::<_, bool>(
            "SELECT workflow_state = 'available' FROM groups WHERE id = $1",
        )
        .bind(cid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or(false),
        _ => false,
    };
    if !ctx_available {
        return;
    }
    let folder_visible = sqlx::query_scalar::<_, bool>(
        "SELECT workflow_state = 'visible' FROM folders WHERE id = $1",
    )
    .bind(fid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(false);
    if !folder_visible {
        return;
    }
    let _ = sqlx::query("UPDATE attachments SET need_notify = true WHERE id = $1")
        .bind(att.id)
        .execute(pool)
        .await;
}

fn thumbnail_formats(mime: &str) -> Option<(&'static str, &'static str)> {
    match mime {
        "image/png" | "image/x-png" | "application/png" | "application/x-png" => {
            Some(("png", "png"))
        }
        "image/gif" | "image/gi_" => Some(("gif", "png")),
        "image/webp" => Some(("webp", "webp")),
        "image/jpeg"
        | "image/pjpeg"
        | "image/jpg"
        | "image/jp_"
        | "application/jpg"
        | "application/x-jpg"
        | "image/pipeg"
        | "image/vnd.swiftview-jpeg"
        | "image/x-citrix-pjpeg" => Some(("jpeg", "jpeg")),
        "image/x-ms-bmp"
        | "image/bmp"
        | "image/x-bmp"
        | "image/x-bitmap"
        | "image/x-xbitmap"
        | "image/x-win-bitmap"
        | "image/x-windows-bmp"
        | "image/ms-bmp"
        | "application/bmp"
        | "application/x-bmp"
        | "application/x-win-bitmap"
        | "application/preview" => Some(("bmp", "bmp")),
        _ => None,
    }
}

/// Port of `Attachment#run_after_attachment_saved` (`app/models/attachment.rb:268-295`):
/// enqueues `delay.infer_encoding` for text files and creates/enqueues the `:thumb`
/// thumbnail for image attachments when not InstFS-hosted.
pub(in crate::job_handlers) async fn run_after_attachment_saved(
    env: &Env<'_>,
    att: &files::AttachmentRow,
    store: &LocalStore,
    orig_bytes: &[u8],
    now: NaiveDateTime,
) {
    let pool = env.pool;
    if att.context_type.as_deref() != Some("SisBatch")
        && att.encoding.is_none()
        && att
            .content_type
            .as_deref()
            .is_some_and(|c| c.contains("text"))
    {
        if let Ok(shard) = canvas_db::default_shard_id(pool).await {
            if let Ok(mut conn) = pool.acquire().await {
                let _ = file_store::enqueue_infer_encoding(&mut conn, att.id, shard, now).await;
            }
        }
    }

    if att.instfs_uuid.is_some() {
        return;
    }
    let Some(mime) = att.content_type.as_deref() else {
        return;
    };
    let Some((input_fmt, output_fmt)) = thumbnail_formats(mime) else {
        return;
    };

    if !env.local {
        // Production: `delay_if_production(singleton: "attachment_thumbnail_#{global_id}_thumb").create_thumbnail_size(:thumb)`
        if let Ok(shard) = canvas_db::default_shard_id(pool).await {
            let gid = canvas_db::shards::global_id(shard, att.id);
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Attachment", att.id, "create_thumbnail_size")
                    .arg(RubyValue::Symbol("thumb".into()))
                    .sender(Sender::Bypass),
            );
            let opts = RubyOptions {
                shard_id: ruby::shard_id_from_default(shard),
                singleton: Some(format!("attachment_thumbnail_{gid}_thumb")),
                ..RubyOptions::default()
            };
            if let Ok(mut conn) = pool.acquire().await {
                let _ = ruby::enqueue(&mut conn, &job, &opts, now).await;
            }
        }
        return;
    }

    // Test mode (`!production`): `delay_if_production` runs `create_thumbnail_size(:thumb)` inline.
    let source_id = att.root_attachment_id.unwrap_or(att.id);
    let source_filename = if let Some(root_id) = att.root_attachment_id {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT filename FROM attachments WHERE id = $1",
        )
        .bind(root_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten()
    } else {
        att.filename.clone()
    };
    let Some(filename) = source_filename else {
        return;
    };
    let (stem, suffix) = filename
        .rsplit_once('.')
        .filter(|(_, ext)| {
            !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .map_or((filename.as_str(), ""), |(base, _)| {
            (base, &filename[base.len()..])
        });
    let thumb_name = file_store::truncate_filename(&format!("{stem}_thumb{suffix}"), 255);

    let path = store.full_filename(source_id, &filename);
    let limit = canvas_db::settings::get(pool, "thumbnail_max_image_size_pixels")
        .await
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000_000i64);

    let resized = if path.exists() {
        let p = path.clone();
        tokio::task::spawn_blocking(move || {
            use std::process::{Command, Stdio};
            let source = format!("{input_fmt}:{}[0]", p.display());
            let dims = Command::new("identify")
                .args(["-ping", "-format", "%w %h", &source])
                .stdin(Stdio::null())
                .output()
                .ok()?;
            let (w, h) = dimensions_of(&dims.stdout)?;
            if i64::from(w) * i64::from(h) > limit {
                return None;
            }
            let out = Command::new("convert")
                .args([
                    "-limit",
                    "area",
                    "100MB",
                    "-limit",
                    "disk",
                    "1000MB",
                    &source,
                    "-resize",
                    "128x128",
                    "-write",
                    &format!("{output_fmt}:-"),
                    "-format",
                    r"\n%w %h",
                    "info:",
                ])
                .stdin(Stdio::null())
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let mut bytes = out.stdout;
            let n = bytes.iter().rposition(|b| *b == b'\n')?;
            let (rw, rh) = dimensions_of(&bytes[n + 1..])?;
            bytes.truncate(n);
            Some((rw, rh, bytes))
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };

    // Note: in `MiniMagickProcessor#process_attachment`, `MiniMagick::Error` is rescued
    // and logged, and `thumb.save!` still persists the thumbnail row with the unresized
    // bytes and `width = NULL, height = NULL`.
    let (width, height, thumb_bytes): (Option<i32>, Option<i32>, &[u8]) = match &resized {
        Some((w, h, b)) => (Some(*w), Some(*h), b.as_slice()),
        None => (None, None, orig_bytes),
    };

    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM thumbnails WHERE parent_id = $1 AND thumbnail = 'thumb' ORDER BY id ASC LIMIT 1",
    )
    .bind(att.id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    if let Some(tid) = existing {
        let _ = store.write(att.id, &thumb_name, thumb_bytes);
        let _ = sqlx::query(
            "UPDATE thumbnails \
             SET content_type = $2, filename = $3, size = $4, width = $5, height = $6, updated_at = $7 \
             WHERE id = $1",
        )
        .bind(tid)
        .bind(mime)
        .bind(&thumb_name)
        .bind(thumb_bytes.len() as i64)
        .bind(width)
        .bind(height)
        .bind(now)
        .execute(pool)
        .await;
    } else if let Ok(_tid) = sqlx::query_scalar::<_, i64>(
        "INSERT INTO thumbnails \
         (parent_id, content_type, filename, thumbnail, size, width, height, created_at, updated_at, uuid, namespace) \
         VALUES ($1, $2, $3, 'thumb', $4, $5, $6, $7, $7, $8, $9) \
         RETURNING id",
    )
    .bind(att.id)
    .bind(mime)
    .bind(&thumb_name)
    .bind(thumb_bytes.len() as i64)
    .bind(width)
    .bind(height)
    .bind(now)
    .bind(file_store::generate_uuid())
    .bind(att.namespace.as_deref())
    .fetch_one(pool)
    .await
    {
        let _ = store.write(att.id, &thumb_name, thumb_bytes);
    }
}

pub(in crate::job_handlers) async fn find_existing_md5_root(
    pool: &canvas_db::PgPool,
    store: &LocalStore,
    att: &files::AttachmentRow,
    md5: &str,
    namespace: &str,
    content_type: &str,
) -> Option<i64> {
    if store.s3_object(att).is_some() {
        // S3 deduplication requires remote HEAD; skip here and store cleanly.
        return None;
    }
    let candidates: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, filename FROM attachments \
         WHERE md5 = $1 AND namespace = $2 AND root_attachment_id IS NULL \
           AND content_type = $3 AND instfs_uuid IS NULL \
           AND filename IS NOT NULL AND (workflow_state IS NULL OR workflow_state <> 'pending_upload') \
           AND id <> $4 \
         ORDER BY id ASC",
    )
    .bind(md5)
    .bind(namespace)
    .bind(content_type)
    .bind(att.id)
    .fetch_all(pool)
    .await
    .ok()?;
    candidates
        .into_iter()
        .find(|(cid, fname)| store.exists(*cid, fname))
        .map(|(cid, _)| cid)
}

async fn capture_clone_error(
    env: &Env<'_>,
    job_id: i64,
    url: &str,
    http_status_code: Option<u16>,
    body: Option<&str>,
    message: &str,
) {
    let worker = format!(
        "{}:{}",
        canvas_web_core::api::error_report::hostname(),
        std::process::id()
    );
    let mut fields = vec![
        (Y::Str("inst.team".into()), Y::Str("unknown".into())),
        (
            Y::Str("type".into()),
            Y::Str("attachment_clone_url".into()),
        ),
        (Y::Str("request_id".into()), Y::Str(job_id.to_string())),
        (Y::Str("session_id".into()), Y::Str(worker)),
    ];
    if let Some(code) = http_status_code {
        fields.push((Y::Str("http_status_code".into()), Y::Int(code.into())));
    }
    if let Some(b) = body {
        fields.push((Y::Str("body".into()), Y::Str(b.into())));
    }
    if let Ok(report_id) = capture::capture(env, "attachment_clone_url", message, fields).await {
        let _ = sqlx::query("UPDATE error_reports SET url = $2 WHERE id = $1")
            .bind(report_id)
            .bind(url)
            .execute(env.pool)
            .await;
    }
}

fn uri_path_basename(normalized_url: &str) -> String {
    let without_frag = normalized_url.split('#').next().unwrap_or(normalized_url);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let path = match without_query.split_once("://") {
        Some((_, rest)) => match rest.find('/') {
            Some(idx) => &rest[idx..],
            None => "",
        },
        None => without_query,
    };
    let trimmed = path.trim_end_matches('/');
    let base = Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if base.is_empty() {
        "File".to_string()
    } else {
        base.to_string()
    }
}

fn strip_timestamp_prefix(name: &str) -> &str {
    // Matches Ruby `orig_filename.sub(/\A\d+_\d+__/, "")`
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i >= bytes.len() || bytes[i] != b'_' {
        return name;
    }
    i += 1;
    let start2 = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start2 || i + 1 >= bytes.len() || bytes[i] != b'_' || bytes[i + 1] != b'_' {
        return name;
    }
    &name[i + 2..]
}

/// `uploaded_data=` keeps a known preflight type, else sniffs the tempfile
/// (`detect_mimetype` -> `File.mime_type`). `clone_url_as_attachment` then
/// falls back to the preflight type and the HTTP `Content-Type`.
async fn resolve_content_type(
    preflight_ct: Option<&str>,
    body: &[u8],
    http_content_type: Option<&str>,
) -> String {
    let preflight = preflight_ct.map(str::trim).filter(|s| !s.is_empty());
    let known = respondus::known_mimetype_fu_mimes();
    let detected = match preflight.filter(|c| known.contains(c)) {
        Some(ct) => ct.to_string(),
        None => respondus::sniff_mime(body).await,
    };
    if detected != "unknown/unknown" {
        return detected;
    }
    if let Some(ct) = preflight.filter(|c| *c != "unknown/unknown") {
        return ct.to_string();
    }
    http_content_type
        .and_then(|s| s.split(';').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown/unknown")
        .to_string()
}

async fn attachment_upload_status_cache_key(pool: &canvas_db::PgPool, att_id: i64) -> Option<String> {
    let shard_id = canvas_db::default_shard_id(pool).await.ok()?;
    let global_id = canvas_db::shards::global_id(shard_id, att_id);
    Some(format!("attachment_upload:{global_id}:status"))
}

async fn attachment_upload_status_pending(pool: &canvas_db::PgPool, att_id: i64, local: bool) {
    let Some(key) = attachment_upload_status_cache_key(pool, att_id).await else {
        return;
    };
    if let Ok(mut r) = RedisClient::connect(local) {
        let _ = r.setex(&key, ATTACHMENT_UPLOAD_STATUS_TTL_SECS, "pending");
    }
}

async fn attachment_upload_status_clear(pool: &canvas_db::PgPool, att_id: i64, local: bool) {
    let Some(key) = attachment_upload_status_cache_key(pool, att_id).await else {
        return;
    };
    if let Ok(mut r) = RedisClient::connect(local) {
        let _ = r.del(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_timestamp_prefix_matches_ruby() {
        assert_eq!(strip_timestamp_prefix("1700000000_42__foo.txt"), "foo.txt");
        assert_eq!(strip_timestamp_prefix("123_0__a_b.png"), "a_b.png");
        assert_eq!(strip_timestamp_prefix("foo.txt"), "foo.txt");
        assert_eq!(strip_timestamp_prefix("123_foo.txt"), "123_foo.txt");
        assert_eq!(strip_timestamp_prefix("_42__foo.txt"), "_42__foo.txt");
    }

    #[test]
    fn uri_path_basename_extracts_filename() {
        assert_eq!(
            uri_path_basename("http://www.example.com/images/delete.png?v=1#top"),
            "delete.png"
        );
        assert_eq!(uri_path_basename("http://www.example.com/test"), "test");
        assert_eq!(uri_path_basename("http://www.example.com/"), "File");
        assert_eq!(uri_path_basename("http://www.example.com"), "File");
    }

    #[tokio::test]
    async fn resolve_content_type_precedence() {
        let pdf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n";
        assert_eq!(resolve_content_type(Some("image/png"), pdf, Some("text/plain")).await, "image/png");
        assert_eq!(resolve_content_type(Some("video/*"), pdf, None).await, "application/pdf");
        assert_eq!(resolve_content_type(Some("video/*"), b"", None).await, "video/*");
        assert_eq!(
            resolve_content_type(None, b"", Some("text/csv; charset=utf-8")).await,
            "text/csv"
        );
        assert_eq!(resolve_content_type(None, b"", None).await, "unknown/unknown");
    }

    #[test]
    fn parses_copy_worker_and_submit_worker_structs() {
        let copy_yaml = r#"--- !ruby/struct:Services::SubmitHomeworkService::CopyWorker
attachment_id: 101
progress_id: 202
clone_url_executor: !ruby/struct:Services::SubmitHomeworkService::CloneUrlExecutor
  url: http://www.example.com/images/delete.png
  duplicate_handling: rename
  check_quota: true
  opts:
    :progress: !ruby/ActiveRecord:Progress 202
"#;
        let call = Call::parse(1, None, COPY_WORKER_TAG, copy_yaml).unwrap();
        let parsed = parse_copy_worker(&call).unwrap();
        assert_eq!(parsed.attachment_id, 101);
        assert_eq!(parsed.progress_id, 202);
        assert_eq!(parsed.executor.url, "http://www.example.com/images/delete.png");
        assert_eq!(parsed.executor.duplicate_handling, "rename");
        assert!(parsed.executor.check_quota);
        assert_eq!(parsed.executor.opts_progress_id, Some(202));

        let submit_yaml = r#"--- !ruby/struct:Services::SubmitHomeworkService::SubmitWorker
attachment_id: 303
progress_id: 404
eula_agreement_timestamp: '1522419910'
comment: hello world
clone_url_executor: !ruby/struct:Services::SubmitHomeworkService::CloneUrlExecutor
  url: http://www.example.com/essay.pdf
  duplicate_handling: false
  check_quota: false
  opts: {}
"#;
        let call2 = Call::parse(2, None, SUBMIT_WORKER_TAG, submit_yaml).unwrap();
        let parsed2 = parse_submit_worker(&call2).unwrap();
        assert_eq!(parsed2.attachment_id, 303);
        assert_eq!(parsed2.progress_id, 404);
        assert_eq!(
            parsed2.eula_agreement_timestamp.as_deref(),
            Some("1522419910")
        );
        assert_eq!(parsed2.comment.as_deref(), Some("hello world"));
        assert_eq!(parsed2.executor.duplicate_handling, "overwrite");
        assert!(!parsed2.executor.check_quota);
    }
}
