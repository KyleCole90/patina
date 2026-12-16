//! With an unconfigured integration Rails still schedules every tick. Leave
//! configured transports to their own workers until they have native handlers.
use super::Call;
use canvas_jobs::queue::{EnqueueError, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use canvas_jobs::worker::{Env, JobError};

const INCOMING: &[&str] = &[
    "periodic: IncomingMailProcessor::IncomingMessageProcessor#process",
    "periodic: IncomingMailProcessor::Instrumentation#process",
];
const BOUNCE: &[&str] = &[
    "periodic: BounceNotificationProcessor.process",
    "BounceNotificationProcessor#process",
];
const FAILURE: &[&str] = &["periodic: NotificationFailureProcessor.process"];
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
    if absent("bounce_notifications") {
        tags.push(BOUNCE);
    }
    if absent("notification_failures") {
        tags.push(FAILURE);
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
    // BounceNotificationProcessor.process fans out before the instance
    // enabled? check. A missing region contributes an empty suffix.
    if call.tag == BOUNCE[0] {
        let count = canvas_db::settings::get(env.pool, "bounce_processors_for_region_")
            .await?
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let config = R::Hash(vec![
            (
                R::Symbol("bounce_queue_name".into()),
                R::Str("canvas_notifications_bounces".into()),
            ),
            (R::Symbol("idle_timeout".into()), R::Int(10)),
        ]);
        let pm = PerformableMethod::on_object(
            "BounceNotificationProcessor",
            vec![(R::Str("config".into()), config)],
            "process",
        )
        .sender(if env.local {
            Sender::Other
        } else {
            Sender::Bypass
        });
        let opts = RubyOptions {
            priority: priority::LOW,
            shard_id: call.shard_id,
            ..Default::default()
        };
        let job = RubyJob::PerformableMethod(pm);
        for _ in 0..count {
            let mut conn = env.pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, env.now())
                .await
                .map_err(|e| match e {
                    EnqueueError::Db(e) => JobError::from(e),
                    EnqueueError::Invalid(message) => JobError::new(message),
                })?;
        }
    }
    Ok(())
}
