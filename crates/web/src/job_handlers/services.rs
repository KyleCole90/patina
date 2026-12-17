//! Configured integrations for periodic jobs.
mod diagnostics;
mod ha_store;
mod instrumentation;
mod live_events;
mod web_snapshot;
use super::Call;
use canvas_jobs::worker::{Env, JobError};

const INCOMING: &[&str] = &["periodic: IncomingMailProcessor::Instrumentation#process"];

pub(super) fn registered() -> Vec<&'static [&'static str]> {
    diagnostics::register();
    canvas_jobs::periodic::register_ha_store(|env| Box::pin(ha_store::enabled(env)));
    vec![
        &["Assignment.clean_up_importing_assignments", web_snapshot::TAG],
        INCOMING,
        ha_store::TAGS,
        live_events::TAGS,
    ]
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if ha_store::TAGS.contains(&call.tag.as_str()) {
        return ha_store::run(env, call).await;
    }
    if INCOMING.contains(&call.tag.as_str()) {
        return instrumentation::process(env).await;
    }
    if live_events::TAGS.contains(&call.tag.as_str()) {
        return live_events::perform(env, call).await;
    }
    if call.tag == web_snapshot::TAG {
        return web_snapshot::perform(env, call).await;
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
