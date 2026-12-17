//! The status jobs revisit *all* attempts in the submission's serialized
//! report, including files no longer present on its current attempt.
use super::{Call, Clock, Env, JobError, R};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::turnitin_rows as db;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, Sender};
use canvas_web_submissions::routes::submissions::plagiarism_jobs;
use chrono::TimeDelta;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, class } = &call.receiver else {
        return Err(JobError::new("Expected submission"));
    };
    let id = *id;
    let pool = env.pool;
    let now = env.now();
    let sub = db::submission(pool, id)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    let (aid,course,account,root,enabled):(i64,i64,i64,i64,bool)=sqlx::query_as(
 "SELECT a.id,c.id,c.account_id,c.root_account_id,COALESCE(a.turnitin_enabled,false)
 FROM public.submissions s JOIN public.assignments a ON a.id=s.assignment_id JOIN public.courses c ON c.id=a.context_id WHERE s.id=$1"
 ).bind(id).fetch_one(pool).await?;
    let check = call.method.starts_with("check_");
    let veri = call.method.contains("vericite");
    let attempt = match call.args.as_slice() {
        [] => i64::from(check),
        [R::Int(v)] => *v,
        _ => return Err(JobError::new("Invalid report attempt")),
    };
    if !check {
        if !matches!(
            sub.submission_type.as_deref(),
            Some("online_upload" | "online_text_entry")
        ) {
            return Ok(());
        }
        if veri {
            if !db::assignment_vericite_enabled(pool, aid).await?
                || !db::vericite_enabled(pool).await?
            {
                return Ok(());
            }
        } else if !enabled || !db::turnitin_settings(pool, account).await? {
            return Ok(());
        }
    }
    let clock = Clock::Frozen(now.and_utc());
    let root = canvas_db::accounts::find(pool, root)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let service = canvas_web_core::api::Call {
        ctx: canvas_web_core::ctx::Ctx::for_service(super::super::app(), clock, root),
        params: Default::default(),
        enc: Default::default(),
        origin: String::new(),
    };
    let mut data = match sub.turnitin_data.as_deref() {
        None | Some("") => Y::Hash(Vec::new()),
        Some(raw) => canvas_web_core::api::raised::yaml(raw).map_err(|e| JobError::new(e.0))?,
    };
    let (save, submit_again) = if check {
        let (save, retry) = plagiarism_jobs::check(&service, aid, veri, attempt, &mut data).await?;
        if retry && (!veri || attempt > 0) {
            let mins = 2_i64.pow(attempt.clamp(0, 16) as u32);
            let delay = TimeDelta::minutes(if veri { mins.min(240) } else { mins });
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Submission", id, &call.method)
                    .arg(R::Int(attempt + 1))
                    .sender(Sender::SelfObject),
            );
            let opts = RubyOptions {
                run_at: Some(now + delay),
                shard_id: call.shard_id,
                ..Default::default()
            };
            let mut conn = pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
        (save, false)
    } else {
        plagiarism_jobs::submit(&service, aid, &sub, veri, attempt, &mut data).await?
    };
    if !save {
        return Ok(());
    }
    // Submission#submitted_at backfills the previous modification time.
    sqlx::query("UPDATE public.submissions SET submitted_at=COALESCE(submitted_at,updated_at),attempt=GREATEST(1,COALESCE(attempt,0)+CASE WHEN submitted_at IS NULL THEN 1 ELSE 0 END) WHERE id=$1 AND submission_type IS NOT NULL AND (submitted_at IS NULL OR COALESCE(attempt,0)<1)")
 .bind(id).execute(pool).await?;
    let provider = db::service(pool, account).await?;
    let can_submit = match provider {
        Some(db::Service::VeriCite) => db::assignment_vericite_enabled(pool, aid).await?,
        Some(db::Service::Turnitin) => enabled,
        None => false,
    };
    let prepare = if can_submit
        && sub.group_id.is_none()
        && matches!(
            sub.submission_type.as_deref(),
            Some("online_upload" | "online_text_entry")
        ) {
        let actual: i32 = sqlx::query_scalar("SELECT attempt FROM public.submissions WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?;
        plagiarism_jobs::prepare(&mut data, actual.into())
    } else {
        false
    };
    let encoded = match &data {
        Y::Hash(p) if p.is_empty() => None,
        _ => Some(yaml::encode(&data)),
    };
    if encoded.is_none() && (sub.turnitin_data.is_some() || (check && !veri)) {
        sqlx::query("UPDATE submissions SET turnitin_data=NULL,updated_at=$2 WHERE id=$1")
            .bind(id)
            .bind(now)
            .execute(pool)
            .await?;
    }
    db::save(
        pool,
        id,
        encoded.as_deref(),
        sub.user_id,
        aid,
        sub.submission_type.is_some() || sub.excused.unwrap_or(false),
        now,
    )
    .await?;
    canvas_web_core::routes::submissions::enqueue_submission_save_jobs(pool, course, &[id], now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    canvas_db::submissions_grading::refresh_plagiarism_version(
        pool,
        id,
        &["workflow_state", "grade", "id"],
    )
    .await?;
    if prepare && let Some(provider) = provider {
        canvas_web_core::routes::submissions::turnitin_resubmit::enqueue_plagiarism_job(
            pool,
            provider,
            id,
            call.shard_id,
            now,
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
    }
    if submit_again {
        plagiarism_jobs::enqueue(
            &service,
            id,
            if veri { "vericite" } else { "turnitin" },
            Some(attempt + 1),
        )
        .await?;
    }
    Ok(())
}
