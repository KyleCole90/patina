//! Configured integrations for periodic jobs.
mod diagnostics;
mod ha_store;
mod instrumentation;
use super::Call;
use canvas_jobs::worker::{Env, JobError};

const INCOMING: &[&str] = &["periodic: IncomingMailProcessor::Instrumentation#process"];
const LIVE: &[&str] = &[
    "DataFixup::ResendPlagiarismEvents.trigger_plagiarism_resubmit_by_time",
    "Canvas::LiveEvents.assignments_bulk_updated",
    "Canvas::LiveEvents.submissions_bulk_updated",
    "Canvas::LiveEvents.users_bulk_updated",
    "Canvas::LiveEvents.attachments_bulk_deleted",
];
const SNAPSHOT: &[&str] = &["Submission#get_web_snapshot"];

pub(super) fn registered() -> Vec<&'static [&'static str]> {
    diagnostics::register();
    canvas_jobs::periodic::register_ha_store(|env| Box::pin(ha_store::enabled(env)));
    let root =
        std::path::PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()))
            .join("config");
    let absent = |name: &str| matches!(root.join(format!("{name}.yml")).try_exists(), Ok(false));
    let mut tags: Vec<&'static [&'static str]> = vec![&["Assignment.clean_up_importing_assignments"], INCOMING, ha_store::TAGS];
    // LiveEvents can also be configured privately in Consul or DynamicSettings.
    if absent("live_events")
        && absent("dynamic_settings")
        && !crate::dynamic_settings::use_consul(super::app().test_mode)
    {
        tags.push(LIVE);
    }
    // CutyCapt.enabled? requires a path or screencap_service credentials.
    // Defer to the configured worker whenever a private source could supply one.
    if absent("cutycapt")
        && absent("dynamic_settings")
        && !crate::dynamic_settings::use_consul(super::app().test_mode)
        && matches!(root.join("credentials.yml.enc").try_exists(), Ok(false))
        && matches!(root.join("credentials").try_exists(), Ok(false))
    {
        tags.push(SNAPSHOT);
    }
    tags
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if ha_store::TAGS.contains(&call.tag.as_str()) {
        return ha_store::run(env, call).await;
    }
    if INCOMING.contains(&call.tag.as_str()) {
        return instrumentation::process(env).await;
    }
    // When LiveEvents is disabled the resend still releases the next
    // strand member. No event payload is delivered by the disabled plugin.
    if call.tag == "DataFixup::ResendPlagiarismEvents.trigger_plagiarism_resubmit_by_time" {
        let login = env.login_pool();
        let mut tx = canvas_db::shards::job_transaction(&login).await?;
        sqlx::query(
            "UPDATE delayed_jobs SET run_at=$1, updated_at=$2
             WHERE id=(SELECT id FROM delayed_jobs WHERE strand='plagiarism_event_resend'
                       AND locked_at IS NULL ORDER BY id LIMIT 1)"
        )
        .bind(env.now() + chrono::TimeDelta::minutes(3))
        .bind(env.now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let [start, end] = call.args.as_slice() else {
            return Err(JobError::new("Expected a plagiarism resend interval"));
        };
        if super::grading::scheduled::timestamp(start) >= super::grading::scheduled::timestamp(end) {
            return Err(JobError::new("start_time must be less than end_time"));
        }
        return Ok(());
    }
    if call.tag == "Assignment.clean_up_importing_assignments" {
        let config = crate::dynamic_settings::find(None)
            .tree("private")
            .get_failsafe(Some(env.pool), super::app().test_mode, "new_quizzes.yml")
            .await;
        let minutes = config
            .and_then(|text| canvas_core::yaml::decode(&text).ok())
            .and_then(|doc| {
                let value = doc.get("new_quizzes_importing_timeout_in_minutes")?;
                value.as_i64().or_else(|| value.as_str()?.trim().parse().ok())
            })
            .unwrap_or(30);
        return canvas_jobs::registry::expire_imports(env, minutes).await;
    }
    Ok(())
}
