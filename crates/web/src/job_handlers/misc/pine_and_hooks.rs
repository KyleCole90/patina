//! PineClient (OSS-disabled) and Account#all_courses (feature flag hook) jobs.
use crate::job_handlers::Call;
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "Attachment#ingest_to_pine" => attachment_ingest_to_pine(env, call).await,
        "Attachment#delete_from_pine_job" => attachment_delete_from_pine_job(env, call).await,
        "WikiPage#ingest_to_pine" => wiki_page_ingest_to_pine(env, call).await,
        "WikiPage#delete_from_pine_job" => wiki_page_delete_from_pine_job(env, call).await,
        "Account#all_courses" => account_all_courses(env, call).await,
        _ => Err(JobError::new(format!("Unhandled pine/hook job: {}", call.tag))),
    }
}

fn receiver_id(call: &Call, expected: &str) -> Result<i64, JobError> {
    match &call.receiver {
        R::ActiveRecord { id, .. } => Ok(*id),
        _ => Err(JobError::new(format!("Expected {expected} receiver"))),
    }
}

fn check_arity(call: &Call, expected: usize) -> Result<(), JobError> {
    if call.args.len() != expected {
        return Err(JobError::new(format!(
            "wrong number of arguments (given {}, expected {expected})",
            call.args.len()
        )));
    }
    Ok(())
}

async fn course_has_root_account(env: &Env<'_>, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1
             FROM public.courses c
             JOIN public.accounts a ON a.id = c.root_account_id
             WHERE c.id = $1
         )",
    )
    .bind(course_id)
    .fetch_one(env.pool)
    .await
}

async fn context_has_root_account(
    env: &Env<'_>,
    context_type: Option<&str>,
    context_id: Option<i64>,
) -> Result<Result<(), String>, sqlx::Error> {
    let (Some(ctype), Some(cid)) = (context_type, context_id) else {
        return Ok(Err("undefined method 'id' for nil".to_string()));
    };
    match ctype {
        "Course" => {
            let row: Option<(Option<i64>,)> = sqlx::query_as(
                "SELECT a.id
                 FROM public.courses c
                 LEFT JOIN public.accounts a ON a.id = c.root_account_id
                 WHERE c.id = $1",
            )
            .bind(cid)
            .fetch_optional(env.pool)
            .await?;
            match row {
                None => Ok(Err("undefined method 'id' for nil".to_string())),
                Some((None,)) => Ok(Err("undefined method 'uuid' for nil".to_string())),
                Some((Some(_),)) => Ok(Ok(())),
            }
        }
        "Account" => {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.accounts WHERE id = $1)")
                    .bind(cid)
                    .fetch_one(env.pool)
                    .await?;
            if exists {
                Ok(Ok(()))
            } else {
                Ok(Err("undefined method 'id' for nil".to_string()))
            }
        }
        "Group" => {
            let row: Option<(Option<i64>,)> = sqlx::query_as(
                "SELECT a.id
                 FROM public.groups g
                 LEFT JOIN public.accounts a ON a.id = g.root_account_id
                 WHERE g.id = $1",
            )
            .bind(cid)
            .fetch_optional(env.pool)
            .await?;
            match row {
                None => Ok(Err("undefined method 'id' for nil".to_string())),
                Some((None,)) => Ok(Err("undefined method 'uuid' for nil".to_string())),
                Some((Some(_),)) => Ok(Ok(())),
            }
        }
        other => Ok(Err(format!(
            "undefined method 'root_account' for an instance of {other}"
        ))),
    }
}

/// `Attachment#ingest_to_pine`: early-returns unless context is a Course with
/// a root_account; otherwise calls `PineClient.ingest_url` which is undefined
/// in OSS (`lib/pine_client.rb` defines only `PineClient.enabled? => false`).
async fn attachment_ingest_to_pine(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = receiver_id(call, "Attachment")?;
    let row: Option<(Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT context_type, context_id FROM public.attachments WHERE id = $1")
            .bind(id)
            .fetch_optional(env.pool)
            .await?;
    let Some((context_type, context_id)) = row else {
        return Err(JobError::not_found("Attachment"));
    };
    check_arity(call, 0)?;
    if context_type.as_deref() != Some("Course") {
        return Ok(());
    }
    let Some(course_id) = context_id else {
        return Ok(());
    };
    if !course_has_root_account(env, course_id).await? {
        return Ok(());
    }
    Err(JobError::new(
        "undefined method 'ingest_url' for class PineClient",
    ))
}

/// `Attachment#delete_from_pine_job(null_user)`: resolves `context.root_account.uuid`
/// and invokes `PineClient.delete_document` (undefined in OSS).
async fn attachment_delete_from_pine_job(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = receiver_id(call, "Attachment")?;
    let row: Option<(Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT context_type, context_id FROM public.attachments WHERE id = $1")
            .bind(id)
            .fetch_optional(env.pool)
            .await?;
    let Some((context_type, context_id)) = row else {
        return Err(JobError::not_found("Attachment"));
    };
    check_arity(call, 1)?;
    if let Err(msg) = context_has_root_account(env, context_type.as_deref(), context_id).await? {
        return Err(JobError::new(msg));
    }
    Err(JobError::new(
        "undefined method 'delete_document' for class PineClient",
    ))
}

/// `WikiPage#ingest_to_pine`: early-returns unless active with non-blank body
/// on a Course with a root_account; otherwise calls `PineClient.ingest_html`.
async fn wiki_page_ingest_to_pine(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = receiver_id(call, "WikiPage")?;
    let row: Option<(Option<String>, Option<String>, Option<String>, Option<i64>)> =
        sqlx::query_as(
            "SELECT workflow_state, body, context_type, context_id
             FROM public.wiki_pages
             WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(env.pool)
        .await?;
    let Some((workflow_state, body, context_type, context_id)) = row else {
        return Err(JobError::not_found("WikiPage"));
    };
    check_arity(call, 0)?;
    if workflow_state.as_deref() != Some("active") {
        return Ok(());
    }
    if body.as_deref().is_none_or(|b| b.trim().is_empty()) {
        return Ok(());
    }
    if context_type.as_deref() != Some("Course") {
        return Ok(());
    }
    let Some(course_id) = context_id else {
        return Ok(());
    };
    if !course_has_root_account(env, course_id).await? {
        return Ok(());
    }
    Err(JobError::new(
        "undefined method 'ingest_html' for class PineClient",
    ))
}

/// `WikiPage#delete_from_pine_job(null_user)`: resolves `context.root_account.uuid`
/// and invokes `PineClient.delete_document` (undefined in OSS).
async fn wiki_page_delete_from_pine_job(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = receiver_id(call, "WikiPage")?;
    let row: Option<(Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT context_type, context_id FROM public.wiki_pages WHERE id = $1")
            .bind(id)
            .fetch_optional(env.pool)
            .await?;
    let Some((context_type, context_id)) = row else {
        return Err(JobError::not_found("WikiPage"));
    };
    check_arity(call, 1)?;
    if let Err(msg) = context_has_root_account(env, context_type.as_deref(), context_id).await? {
        return Err(JobError::new(msg));
    }
    Err(JobError::new(
        "undefined method 'delete_document' for class PineClient",
    ))
}

/// `Account#all_courses` (enqueued by `lib/feature_flags/hooks.rb:183`).
/// `Account#all_courses` is a `has_many :all_courses` association reader taking
/// zero arguments: when the Account exists it returns a lazy CollectionProxy
/// (no DB writes); missing Account raises RecordNotFound (dropped); extra args
/// raise ArgumentError (retried / moved to failed_jobs).
async fn account_all_courses(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = receiver_id(call, "Account")?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.accounts WHERE id = $1)")
            .bind(id)
            .fetch_one(env.pool)
            .await?;
    if !exists {
        return Err(JobError::not_found("Account"));
    }
    check_arity(call, 0)?;
    Ok(())
}
