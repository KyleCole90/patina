//! BasicOutcomes downloads the tool response before creating homework.
//! A retry is a separate high priority job on the host's failed strand.
use super::{ActionEnv, Call, Clock, Env, JobError, R, dates::field, module_action};
use canvas_db::{assignments_store, files_store as files, submissions_grading as grades};
use canvas_jobs::{
    queue::Strand,
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, Sender},
};
use canvas_web_core::{
    canvas_http::{self, HttpError},
    file_store,
};
use chrono::{NaiveDate, NaiveDateTime, TimeDelta};
use std::path::Path;

fn error(e: impl std::fmt::Debug) -> JobError {
    JobError::new(format!("{e:?}"))
}

pub(super) fn submitted_at(value: &R) -> Option<NaiveDateTime> {
    let t = match value {
        R::Time(t) | R::DateTime(t) => t,
        R::Object { class, .. } if class == "ActiveSupport::TimeWithZone" => {
            return submitted_at(field(value, "utc")?);
        }
        _ => return None,
    };
    NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())?
        .and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec)?
        .checked_sub_signed(TimeDelta::seconds(t.utc_offset.into()))
}

async fn download(
    env: &Env<'_>,
    job: i64,
    url: &str,
    att: &files::AttachmentRow,
) -> Result<bool, JobError> {
    let pool = env.pool;
    let now = env.now();
    let address = if !url.contains("://") && !url.starts_with('/') {
        format!("http://{url}")
    } else {
        url.into()
    };
    let result = canvas_http::get_full(&address, 3, env.local).await;
    let (retry, message) = match result {
        Ok(resp) if resp.status == 200 => {
            let name = att
                .filename
                .as_deref()
                .filter(|s| Path::new(s).file_name().and_then(|n| n.to_str()) == Some(*s))
                .ok_or_else(|| JobError::new("Invalid upload filename"))?;
            let tmp = super::zipper::stored_name(name, now)?;
            let name = tmp.as_str();
            let mime = resp
                .header("content-type")
                .and_then(|s| s.split(';').next())
                .unwrap_or_else(|| file_store::mimetype(name));
            let store =
                file_store::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
            store.write(att.id, name, &resp.body).map_err(error)?;
            let digest = file_store::md5_hex(&resp.body);
            let size = resp.body.len() as i64;
            files::update_uploaded_attachment(
                pool,
                att.id,
                name,
                att.display_name.as_deref().unwrap_or(name),
                mime,
                size,
                &digest,
                now,
            )
            .await?;
            sqlx::query("UPDATE attachments SET modified_at=$2,root_account_id=COALESCE(root_account_id,$3) WHERE id=$1")
                .bind(att.id)
                .bind(att.modified_at)
                .bind(canvas_jobs::worker::job_root_account(env.pool).await?)
                .execute(pool)
                .await?;
            let (quota, used) = files::get_quota(
                pool,
                att.context_type.as_deref().unwrap_or("User"),
                att.context_id
                    .ok_or_else(|| JobError::not_found("Attachment context"))?,
                None,
            )
            .await?;
            if quota > 0 && used + size > quota {
                (
                    false,
                    format!("file size exceeds quota limits: {size} bytes"),
                )
            } else {
                if mime.starts_with("text/") {
                    let shard = canvas_db::default_shard_id(pool).await?;
                    let mut tx = pool.begin().await?;
                    file_store::enqueue_infer_encoding(&mut tx, att.id, shard, now)
                        .await
                        .map_err(|e| JobError::new(e.0))?;
                    tx.commit().await?;
                }
                let available = files::mark_attachment_available(pool, att.id, now).await?;
                file_store::handle_duplicates(pool, &available, "rename", None, now).await?;
                return Ok(false);
            }
        }
        Ok(resp) => (
            true,
            format!(
                "Invalid response code, expected 200 got {} for {url}",
                resp.status
            ),
        ),
        Err(HttpError::TooManyRedirects) => (true, format!("Too many redirects for {url}")),
        Err(HttpError::ReadTimeout | HttpError::OpenTimeout) => {
            (true, format!("The request timed out: {url}"))
        }
        Err(HttpError::Url) if !url.contains("://") => {
            (false, format!("No host provided for the URL: {url}"))
        }
        Err(HttpError::Url) => (false, format!("Could not parse the URL: {url}")),
        Err(e) => {
            use canvas_core::yaml::Value as Y;
            let (_, reason) = canvas_http::ruby_error(&e, &address);
            let worker = format!(
                "{}:{}",
                canvas_web_core::api::error_report::hostname(),
                std::process::id()
            );
            let report = super::capture::capture(
                env,
                "attachment_clone_url",
                &reason,
                vec![
                    (Y::Str("inst.team".into()), Y::Str("unknown".into())),
                    (Y::Str("type".into()), Y::Str("attachment_clone_url".into())),
                    (Y::Str("request_id".into()), Y::Str(job.to_string())),
                    (Y::Str("session_id".into()), Y::Str(worker)),
                    (Y::Str("body".into()), Y::Str(reason.clone())),
                ],
            )
            .await?;
            sqlx::query("UPDATE error_reports SET url=$2 WHERE id=$1")
                .bind(report)
                .bind(url)
                .execute(pool)
                .await?;
            (
                true,
                format!("An unknown error occurred downloading from {url}"),
            )
        }
    };
    sqlx::query("UPDATE attachments SET file_state='errored',workflow_state='errored',upload_error_message=$2,updated_at=$3,root_account_id=COALESCE(root_account_id,$4) WHERE id=$1")
        .bind(att.id).bind(message).bind(now).bind(canvas_jobs::worker::job_root_account(env.pool).await?).execute(pool).await?;
    if att.context_type.as_deref() == Some("User") {
        sqlx::query("UPDATE users SET updated_at=$2 WHERE id=$1")
            .bind(att.context_id)
            .bind(now)
            .execute(pool)
            .await?;
    }
    Ok(retry)
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid BasicOutcomes upload");
    let [
        R::Str(url),
        R::ActiveRecord {
            class: ac,
            id: file,
        },
        options,
        R::ActiveRecord {
            class: assignment,
            id: aid,
        },
        R::ActiveRecord {
            class: user,
            id: uid,
        },
        rest @ ..,
    ] = call.args.as_slice()
    else {
        return Err(invalid());
    };
    if ac != "Attachment" || assignment != "Assignment" || user != "User" {
        return Err(invalid());
    }
    let attempt = match rest {
        [] => 1,
        [R::Int(n)] if *n >= 0 => n.saturating_add(1),
        _ => return Err(invalid()),
    };
    let pool = env.pool;
    let now = env.now();
    let att = files::attachment_by_id(pool, *file)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    if download(env, call.job_id, url, &att).await? && attempt < 10 {
        let host = file_store::clone_url_strand_suffix(url).ok_or_else(invalid)?;
        let mut args = call.args[..5].to_vec();
        args.push(R::Int(attempt));
        let R::Class(name) = &call.receiver else {
            return Err(invalid());
        };
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class(name, &call.method)
                .args(args)
                .sender(if env.local {
                    Sender::SelfObject
                } else {
                    Sender::Bypass
                }),
        );
        let opts = RubyOptions {
            priority: 0,
            shard_id: call.shard_id,
            strand: Strand::N(format!("file_download/{host}/failed"), None),
            run_at: Some(now + TimeDelta::seconds(attempt.pow(4) + 5)),
            ..Default::default()
        };
        let mut conn = pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(error)?;
        return Ok(());
    }
    submit(env, call, aid, uid, file, options).await?;
    Ok(())
}

pub(super) async fn submit(
    env: &Env<'_>,
    call: &Call,
    aid: &i64,
    uid: &i64,
    file: &i64,
    options: &R,
) -> Result<Option<i64>, JobError> {
    let invalid = || JobError::new("Invalid submission options");
    let pool = env.pool;
    let now = env.now();
    let mut submitted = None;
    let a = grades::load_grading_assignment(pool, *aid)
        .await?
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let app = super::super::app();
    let clock = Clock::Frozen(now.and_utc());
    let ctx = || ActionEnv {
        app,
        clock: &clock,
        domain_root_account_id: a.root_account_id,
    };
    let post_manually =
        assignments_store::assignment_post_manually(pool, a.context_id, *aid).await?;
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
    let sub_type = match field(options, "submission_type") {
        Some(R::Str(s)) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    };
    let request = call.job_id.to_string();
    if let Some(kind) = sub_type {
        let existing = grades::load_submission_any_state(pool, *aid, *uid).await?;
        let opts = grades::SubmitHomeworkOpts {
            submission_type: Some(kind),
            body: None,
            url: None,
            attachment_ids: Some(vec![*file]),
            media_comment_id: None,
            media_comment_type: None,
            submitted_at: field(options, "submitted_at").and_then(submitted_at),
            comment: None,
            group_comment: false,
            eula_agreement_timestamp: None,
            resource_link_lookup_uuid: None,
            annotatable_attachment_id: None,
            effective_due_date: existing.and_then(|s| s.cached_due_date),
            post_manually,
            discussion_checkpoints_enabled,
            encryption_key: app.encryption_keys.current(),
            request_id: &request,
        };
        let result = module_action::with_module_actions_env(
            ctx(),
            grades::submit_homework(pool, *aid, *uid, &opts, now),
        )
        .await
        .map_err(|e| JobError::new(e.0))?
        .map_err(error)?;
        submitted = Some(result.primary_sub_id);
    }
    if let Some(grade) = field(options, "grade").filter(|g| !matches!(g, R::Nil)) {
        let Some(R::Int(grader_id)) = field(options, "grader_id") else {
            return Err(invalid());
        };
        let (grade, score) = match grade {
            R::Str(s) => (Some(s.as_str()), None),
            R::Float(f) => (None, Some(*f)),
            R::Int(i) => (None, Some(*i as f64)),
            _ => return Err(invalid()),
        };
        let opts = grades::GradeStudentOpts {
            grader_id: *grader_id,
            grade,
            score,
            excuse: None,
            prefer_points_over_scheme: false,
            sub_assignment_tag: None,
            submission_type: sub_type,
            url: None,
            body: None,
            post_manually,
            discussion_checkpoints_enabled,
            grader_is_account_admin: false,
            request_id: &request,
        };
        module_action::with_module_actions_env(
            ctx(),
            grades::grade_student(pool, *aid, *uid, &opts, now),
        )
        .await
        .map_err(|e| JobError::new(e.0))?
        .map_err(error)?;
    }
    Ok(submitted)
}
