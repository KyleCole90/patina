//! `Submission#resubmit_to_turnitin` for a text entry (or a type with no
//! Turnitin assets): `reset_turnitin_assets`, the `save` with the callbacks a
//! `turnitin_data` change runs, then `submit_to_plagiarism_later`. Turnitin's
//! own API is called later by the `submit_to_turnitin` job.

use canvas_core::yaml::{self, RubyValue as R};
use canvas_db::turnitin_rows as tdb;
use canvas_jobs::queue::Strand;
use canvas_jobs::queue::priority;
use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, Sender, enqueue, shard_id_from_default};

use crate::api::{Call, Fallback};

fn sym(s: &str) -> R {
    R::Symbol(s.to_string())
}

fn hash_get<'a>(h: &'a [(R, R)], key: &R) -> Option<&'a R> {
    h.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// `account.turnitin_settings` up the chain: set where an account has an id and a
/// secret and `enable_turnitin`; an account with both but not enabled stops the walk.
async fn turnitin_settings(pool: &canvas_db::PgPool, mut account_id: i64) -> Result<bool, Fallback> {
    for _ in 0..64 {
        let Some(a) = tdb::account(pool, account_id).await? else { return Ok(false) };
        if a.turnitin_account_id.as_deref().is_some_and(|i| !i.trim().is_empty()) && a.has_secret {
            let settings = canvas_policy::facts::Settings::parse(a.settings.as_deref());
            return Ok(settings.get("enable_turnitin").is_some_and(|v| v.as_bool() != Some(false) && !v.is_null()));
        }
        match a.parent_account_id {
            Some(p) => account_id = p,
            None => return Ok(false),
        }
    }
    Err(Fallback("turnitin_settings account chain"))
}

/// After the action's checks: Rails' writes and jobs.
pub(super) async fn resubmit(
    call: &Call,
    course_id: i64,
    account_id: i64,
    assignment_id: i64,
    turnitin_enabled: bool,
    submission_id: i64,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let sub = tdb::submission(pool, submission_id).await?.ok_or(Fallback("resubmit_to_turnitin submission"))?;
    let submission_type = sub.submission_type.as_deref().unwrap_or("");
    // `turnitin_assets`: an upload's turnitinable attachments aren't modeled here
    if submission_type == "online_upload" {
        return Err(Fallback("submissions#resubmit_to_turnitin upload assets"));
    }
    // `plagiarism_service_to_use`
    if tdb::vericite_enabled(pool).await? {
        return Err(Fallback("submissions#resubmit_to_turnitin VeriCite"));
    }
    let turnitin = turnitin_settings(pool, account_id).await?;
    if tdb::grading_ignores_exist(pool, assignment_id).await? {
        return Err(Fallback("submissions#resubmit_to_turnitin grading ignores"));
    }

    let mut data: Vec<(R, R)> = match sub.turnitin_data.as_deref().filter(|d| !d.trim().is_empty()) {
        None => vec![],
        Some(raw) => match yaml::decode(raw).map(R::from).map_err(|_| Fallback("turnitin_data YAML"))? {
            R::Hash(h) => h,
            R::Nil => vec![],
            _ => return Err(Fallback("turnitin_data shape")),
        },
    };
    // `turnitinable_by_lti?`: the outcome responses go to the tool
    if data.iter().any(|(_, v)| matches!(v, R::Hash(h) if hash_get(h, &sym("outcome_response")).is_some())) {
        return Err(Fallback("submissions#resubmit_to_turnitin LTI outcome response"));
    }
    // `reset_turnitin_assets`
    data.retain(|(k, _)| !matches!(k, R::Symbol(s) if matches!(s.as_str(), "status" | "assignment_error" | "student_error")));
    let mut forced = false;
    if submission_type == "online_text_entry" {
        let key = R::Str(format!("submission_{}", sub.id));
        let mut asset: Vec<(R, R)> = match hash_get(&data, &key) {
            Some(R::Hash(h)) => h.clone(),
            None | Some(R::Nil) => vec![],
            Some(_) => return Err(Fallback("turnitin_data asset shape")),
        };
        match asset.iter_mut().find(|(k, _)| *k == sym("status")) {
            Some(e) => e.1 = R::Str("pending".into()),
            None => asset.push((sym("status"), R::Str("pending".into()))),
        }
        asset.retain(|(k, _)| !matches!(k, R::Symbol(s) if matches!(s.as_str(), "error_code" | "error_message" | "public_error_message")));
        match data.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = R::Hash(asset),
            None => data.push((key, R::Hash(asset))),
        }
        forced = true;
    }
    // `prep_for_submitting_to_plagiarism` (before_save)
    let attempt = sub.attempt.unwrap_or(0) as i64;
    let can_submit = turnitin_enabled && matches!(submission_type, "online_upload" | "online_text_entry");
    let last = match hash_get(&data, &sym("last_processed_attempt")) {
        None | Some(R::Nil) => None,
        Some(R::Int(n)) => Some(*n),
        Some(_) => return Err(Fallback("turnitin_data last_processed_attempt")),
    };
    let save_job = turnitin && can_submit && last.is_none_or(|l| l < attempt) && sub.group_id.is_none();
    if save_job && last != Some(attempt) {
        match data.iter_mut().find(|(k, _)| *k == sym("last_processed_attempt")) {
            Some(e) => e.1 = R::Int(attempt),
            None => data.push((sym("last_processed_attempt"), R::Int(attempt))),
        }
    }
    let encoded = yaml::encode_ruby(&R::Hash(data));
    let changed = forced || sub.turnitin_data.as_deref().map(str::trim_end) != Some(encoded.trim_end());

    let now = call.ctx.clock.now_naive();
    tdb::save(pool, sub.id, changed.then_some(encoded.as_str()), sub.user_id, assignment_id, now).await?;
    // `update_assignment` and `touch_graders`
    super::updates::enqueue_submission_save_jobs(pool, course_id, &[sub.id], now).await?;

    // `submit_to_plagiarism_later`: the save's (when `prep` set it), then the resubmit's own
    if turnitin && can_submit {
        let delay: i64 = canvas_db::settings::get(pool, "turnitin_submission_delay_seconds")
            .await?
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(60);
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let mut conn = pool.acquire().await?;
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record("Submission", sub.id, "submit_to_turnitin").sender(Sender::SelfObject));
        let opts = RubyOptions {
            run_at: Some(now + chrono::TimeDelta::seconds(delay)),
            strand: Strand::N("turnitin".into(), None),
            priority: priority::LOW,
            max_attempts: 2,
            shard_id: shard_id_from_default(default_shard),
            ..RubyOptions::default()
        };
        for _ in 0..(1 + usize::from(save_job)) {
            enqueue(&mut conn, &job, &opts, now).await.map_err(|_| Fallback("enqueue submit_to_turnitin"))?;
        }
    }
    Ok(())
}
