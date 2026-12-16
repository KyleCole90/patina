//! With an unconfigured integration Rails still schedules every tick. Leave
//! configured transports to their own workers until they have native handlers.
use super::Call;
use canvas_jobs::worker::{Env, JobError};

const INCOMING: &[&str] = &["periodic: IncomingMailProcessor::Instrumentation#process"];
const LIVE: &[&str] = &["periodic: Canvas::LiveEvents#heartbeat"];

pub(super) fn registered() -> Vec<&'static [&'static str]> {
    let root =
        std::path::PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()))
            .join("config");
    let absent = |name: &str| matches!(root.join(format!("{name}.yml")).try_exists(), Ok(false));
    let mut tags: Vec<&'static [&'static str]> =
        vec![&["Assignment.clean_up_importing_assignments"]];
    if absent("incoming_mail") {
        tags.push(INCOMING);
    }
    // LiveEvents can also be configured privately in Consul or DynamicSettings.
    if absent("live_events")
        && absent("dynamic_settings")
        && !crate::dynamic_settings::use_consul(super::app().test_mode)
    {
        tags.push(LIVE);
    }
    tags
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.tag == "Assignment.clean_up_importing_assignments" {
        let config = crate::dynamic_settings::find(None)
            .tree("private")
            .get_failsafe(Some(env.pool), super::app().test_mode, "new_quizzes.yml")
            .await;
        let minutes = config
            .and_then(|text| canvas_core::yaml::decode(&text).ok())
            .and_then(|doc| {
                let value = doc.get("new_quizzes_importing_timeout_in_minutes")?;
                value
                    .as_i64()
                    .or_else(|| value.as_str()?.trim().parse().ok())
            })
            .unwrap_or(30);
        return canvas_jobs::registry::expire_imports(env, minutes).await;
    }
    Ok(())
}
