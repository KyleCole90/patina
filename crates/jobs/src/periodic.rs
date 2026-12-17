//! Delayed::Periodic audit and the per-database fan-out callbacks in
//! config/initializers/periodic_jobs.rb. Times are UTC on the default DB.
mod cron;
use chrono::{Datelike, NaiveDateTime, TimeDelta};
use sqlx::PgConnection;

use crate::queue::{EnqueueError, Strand};
use crate::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use crate::worker::{Env, JobError};

struct Schedule {
    tag: &'static str,
    handler: &'static str,
    cron: &'static str,
    priority: i32,
    target: &'static str,
    jitter: i32,
    local_offset: bool,
}

macro_rules! schedule {
    (local, $($fields:tt)*) => {
        Schedule { local_offset: true, ..schedule!($($fields)*) }
    };
    ($name:literal, $cron:literal, $priority:literal, $target:literal, $jitter:literal) => {
        Schedule {
            tag: concat!("periodic: ", $name),
            handler: concat!("--- !ruby/Delayed::Periodic ", $name, "\n"),
            cron: $cron,
            priority: $priority,
            target: $target,
            jitter: $jitter,
            local_offset: false,
        }
    };
}

type HaEnabled=for<'a> fn(&'a Env<'_>)->std::pin::Pin<Box<dyn Future<Output=bool>+Send+'a>>;
static HA_ENABLED:std::sync::OnceLock<HaEnabled>=std::sync::OnceLock::new();
pub fn register_ha_store(probe:HaEnabled){
    HA_ENABLED.get_or_init(||probe);
}

#[rustfmt::skip]
static SCHEDULES: &[Schedule] = &[
    schedule!("HaStore.validate_consul_event", "5 * * * *", 20, "", 0),
    schedule!("AuthenticationProvider::SAML::UKFederation.refresh_providers", "45 0 * * *", 20, "", 0),
    schedule!("IncomingMailProcessor::IncomingMessageProcessor#process", "*/1 * * * *", 20, "", 0),
    schedule!("IncomingMailProcessor::Instrumentation#process", "*/5 * * * *", 20, "", 0),
    schedule!("BounceNotificationProcessor.process", "*/5 * * * *", 20, "", 0),
    schedule!("NotificationFailureProcessor.process", "*/5 * * * *", 20, "", 0),
    schedule!("Canvas::LiveEvents#heartbeat", "*/1 * * * *", 20, "", 0),
    schedule!("Lti::KeyStorage.rotate_keys", "0 0 1 * *", 20, "", 0),
    schedule!("Canvas::OAuth::KeyStorage.rotate_keys", "0 0 1 * *", 20, "", 0),
    schedule!("CanvasSecurity::ServicesJwt::KeyStorage.rotate_keys", "0 0 1 * *", 20, "", 0),
    schedule!(local, "SessionPersistenceToken.delete_all", "35 11 * * *", 20, "SessionPersistenceToken.delete_expired", 0),
    schedule!("ExternalFeedAggregator.process", "*/30 * * * *", 20, "ExternalFeedAggregator.process", 0),
    schedule!("SummaryMessageConsolidator.process", "*/15 * * * *", 20, "SummaryMessageConsolidator.process", 0),
    schedule!("Reporting::CountsReport.process", "0 11 * * 0", 20, "Reporting::CountsReport.process_shard", 0),
    schedule!("Account.update_all_update_account_associations", "0 10 * * 0", 20, "Account.update_all_update_account_associations", 0),
    schedule!("StreamItem.destroy_stream_items", "45 */6 * * *", 20, "StreamItem.destroy_stream_items_using_setting", 0),
    schedule!("ErrorReport.destroy_error_reports", "2-59/15 * * * *", 20, "ErrorReport.destroy_error_reports", 0),
    schedule!("Delayed::Job::Failed.cleanup_old_jobs", "0 * * * *", 20, "Delayed::Backend::ActiveRecord::Job::Failed.cleanup_old_jobs", 0),
    schedule!(local, "Alerts::DelayedAlertSender.process", "30 5 * * *", 20, "Alerts::DelayedAlertSender.process", 0),
    schedule!("Attachment.do_notifications", "*/10 * * * *", 20, "Attachment.do_notifications", 0),
    schedule!(local, "AccessToken.send_expiration_reminders", "0 6 * * *", 20, "AccessToken.send_expiration_reminders", 0),
    schedule!(local, "Attachments::GarbageCollector::ContentExportAndMigrationContextType.delete_content", "37 1 * * *", 20, "Attachments::GarbageCollector::ContentExportAndMigrationContextType.delete_content", 1800),
    schedule!(local, "Attachments::GarbageCollector::ContentExportContextType.delete_content", "37 3 * * *", 20, "Attachments::GarbageCollector::ContentExportContextType.delete_content", 1800),
    schedule!(local, "Ignore.cleanup", "45 23 * * *", 20, "Ignore.cleanup", 0),
    schedule!(local, "DelayedMessageScrubber.scrub_all", "0 1 * * *", 20, "DelayedMessageScrubber.scrub", 0),
    schedule!(local, "ConversationBatchScrubber.scrub_all", "0 2 * * *", 20, "ConversationBatchScrubber.scrub", 0),
    schedule!("YoutubeMigrationService.process_stuck_scans", "*/30 * * * *", 20, "YoutubeMigrationService.process_stuck_scans", 0),
    schedule!(local, "Auditors::ActiveRecord::Partitioner.process", "0 0 * * *", 20, "Auditors::ActiveRecord::Partitioner.process", 1800),
    schedule!(local, "Auditors::ActiveRecord::Partitioner.prune", "0 0 * * 6", 20, "Auditors::ActiveRecord::Partitioner.prune", 1800),
    schedule!(local, "Quizzes::QuizSubmissionEventPartitioner.process", "0 0 * * *", 20, "Quizzes::QuizSubmissionEventPartitioner.process", 1800),
    schedule!(local, "Quizzes::QuizSubmissionEventPartitioner.prune", "0 0 * * 6", 20, "Quizzes::QuizSubmissionEventPartitioner.prune", 1800),
    schedule!(local, "Messages::Partitioner.process", "0 0 * * *", 20, "Messages::Partitioner.process", 1800),
    schedule!(local, "Messages::Partitioner.prune", "0 0 * * 6", 20, "Messages::Partitioner.prune", 1800),
    schedule!(local, "SimplyVersioned::Partitioner.process", "0 0 * * *", 20, "SimplyVersioned::Partitioner.process", 1800),
    schedule!(local, "AuthenticationProvider::SAML::MetadataRefresher.refresh_providers", "15 0 * * *", 20, "AuthenticationProvider::SAML::MetadataRefresher.refresh_providers", 0),
    schedule!(local, "AuthenticationProvider::OpenIDConnect::DiscoveryRefresher.refresh_providers", "15 1 * * *", 20, "AuthenticationProvider::OpenIDConnect::DiscoveryRefresher.refresh_providers", 0),
    schedule!(local, "AuthenticationProvider::OpenIDConnect::JwksRefresher.refresh_providers", "25 1,13 * * *", 20, "AuthenticationProvider::OpenIDConnect::JwksRefresher.refresh_providers", 0),
    schedule!(local, "AuthenticationProvider::LDAP.ensure_tls_cert_validity", "30 0 * * *", 20, "AuthenticationProvider::LDAP.ensure_tls_cert_validity", 0),
    schedule!("SisBatchError.cleanup_old_errors", "*/15 * * * *", 20, "SisBatchError.cleanup_old_errors", 0),
    schedule!("AccountReport.delete_old_rows_and_runners", "*/15 * * * *", 20, "AccountReport.delete_old_rows_and_runners", 0),
    schedule!("SisBatchRollBackData.cleanup_expired_data", "*/15 * * * *", 20, "SisBatchRollBackData.cleanup_expired_data", 0),
    schedule!("EnrollmentState.recalculate_expired_states", "*/5 * * * *", 20, "EnrollmentState.recalculate_expired_states", 0),
    schedule!("MissingPolicyApplicator.apply_missing_deductions", "*/5 * * * *", 20, "MissingPolicyApplicator.apply_missing_deductions", 0),
    schedule!("ConcludedGradingStandardSetter.preserve_grading_standard_inheritance", "*/5 * * * *", 20, "ConcludedGradingStandardSetter.preserve_grading_standard_inheritance", 0),
    schedule!("Assignment.clean_up_duplicating_assignments", "*/15 * * * *", 20, "Assignment.clean_up_duplicating_assignments", 0),
    schedule!("Assignment.clean_up_cloning_alignments", "*/15 * * * *", 20, "Assignment.clean_up_cloning_alignments", 0),
    schedule!("Assignment.clean_up_importing_assignments", "*/15 * * * *", 20, "Assignment.clean_up_importing_assignments", 0),
    schedule!("Assignment.clean_up_migrating_assignments", "*/15 * * * *", 20, "Assignment.clean_up_migrating_assignments", 0),
    schedule!("ObserverAlert.clean_up_old_alerts", "0 * * * *", 20, "ObserverAlert.clean_up_old_alerts", 0),
    schedule!("ObserverAlert.create_assignment_missing_alerts", "*/15 * * * *", 20, "ObserverAlert.create_assignment_missing_alerts", 0),
    schedule!(local, "Purgatory.expire_old_purgatories", "0 0 * * *", 50, "Purgatory.expire_old_purgatories", 0),
    schedule!("Feature.remove_obsolete_flags", "0 8 * * 0", 50, "Feature.remove_obsolete_flags", 0),
    schedule!(local, "BrandConfigReconciler.process", "0 3 * * 6", 50, "BrandConfigReconciler.process", 0),
    schedule!("Assignment.disable_post_to_sis_if_grading_period_closed", "*/5 * * * *", 50, "Assignment.disable_post_to_sis_if_grading_period_closed", 0),
    schedule!("ScheduledSmartAlert.queue_current_jobs", "5 * * * *", 20, "ScheduledSmartAlert.queue_current_jobs", 0),
    schedule!("Course.sync_with_homeroom", "5 0 * * *", 20, "Course.sync_with_homeroom", 0),
    schedule!("AssetUserAccessLog.compact", "42 * * * *", 20, "AssetUserAccessLog.compact", 900),
    schedule!("ScheduledPost#process_scheduled_posts", "*/30 * * * *", 20, "ScheduledPost.process_scheduled_posts", 0),
];

pub(crate) fn tags() -> impl Iterator<Item = &'static str> {
    SCHEDULES.iter().filter(|s| !s.target.is_empty()).map(|s| s.tag)
}

// ActiveSupport::TimeZone#utc_offset uses the zone's base offset,
// excluding daylight saving. Canvas stores its default clock in UTC.
fn local_delay(zone: &str, now: NaiveDateTime) -> TimeDelta {
    use canvas_core::timezone::{load_tz_cached, tzinfo_name};
    let Some(data) = load_tz_cached(tzinfo_name(zone)) else {
        return TimeDelta::zero();
    };
    let seconds = now.and_utc().timestamp();
    let offset = data
        .transitions
        .iter()
        .rev()
        .find(|(start, _, dst)| *start <= seconds && !dst)
        .map(|(_, offset, _)| *offset)
        .or_else(|| data.posix_footer.as_ref().map(|tz| tz.std_offset))
        .unwrap_or(data.initial_offset);
    TimeDelta::seconds((-i64::from(offset)).rem_euclid(86_400))
}

// Read only the selected scalar, so an unrelated password or arbitrary
// Ruby expression in database.yml is never evaluated by the worker.
fn timezone_value(value: &str, lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    fn quoted(input: &str) -> Option<&str> {
        let input = input.trim();
        let quote = input.chars().next()?;
        if !matches!(quote, '\'' | '"') {
            return None;
        }
        input.strip_prefix(quote)?.strip_suffix(quote)
    }
    let Some(expr) = value.trim().strip_prefix("<%=") else {
        return Some(value.to_owned());
    };
    let expr = expr.strip_suffix("%>")?.trim();
    if let Some(args) = expr.strip_prefix("ENV.fetch(").and_then(|v| v.strip_suffix(')')) {
        let (key, default) = args.split_once(',').map_or((args, None), |(k, d)| (k, quoted(d)));
        lookup(quoted(key)?).or_else(|| default.map(str::to_owned))
    } else {
        let (key, default) = expr
            .split_once("||")
            .map_or((expr, None), |(k, d)| (k.trim(), quoted(d)));
        lookup(quoted(key.strip_prefix("ENV[")?.strip_suffix(']')?)?).or_else(|| default.map(str::to_owned))
    }
}

fn database_zone(database: &str) -> Option<String> {
    if let Ok(name) = std::env::var("CANVAS_DATABASE_TIMEZONE") {
        return Some(name);
    }
    let root = std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into());
    let config = std::fs::read_to_string(std::path::PathBuf::from(root).join("config/database.yml")).ok()?;
    let doc = canvas_core::yaml::decode(&config).ok()?;
    timezone_value(doc.get(database)?.get("timezone")?.as_str()?, |key| {
        std::env::var(key).ok()
    })
}

impl Schedule {
    async fn schedule(
        &self,
        conn: &mut PgConnection,
        now: NaiveDateTime,
        shard_id: Option<i64>,
        overrides: &std::collections::HashMap<String, cron::Cron>,
    ) -> Result<(), sqlx::Error> {
        let name = self.tag.trim_start_matches("periodic: ");
        let default;
        let schedule = if let Some(schedule) = overrides.get(name) {
            schedule
        } else {
            default = cron::Cron::parse(self.cron).expect("built-in Canvas schedule");
            &default
        };
        let next = schedule
            .next(now)
            .ok_or_else(|| sqlx::Error::Configuration(format!("No next run for {name}").into()))?;
        sqlx::query("INSERT INTO delayed_jobs (priority, handler, queue, run_at, created_at, updated_at, tag, max_attempts, shard_id, singleton)
            VALUES ($1, $2, $3, $4, $5, $5, $6, 1, $7, $6)
            ON CONFLICT (singleton) WHERE singleton IS NOT NULL AND locked_by IS NULL DO NOTHING")
            .bind(self.priority).bind(self.handler).bind(ruby::CANVAS_QUEUE).bind(next)
            .bind(now).bind(self.tag).bind(shard_id).execute(conn).await?;
        Ok(())
    }

    async fn fan_out(&self, env: &Env<'_>, shard_id: Option<i64>, database: &str) -> Result<(), JobError> {
        let now = env.now();
        let (class, method) = self.target.rsplit_once('.').unwrap();
        if method == "prune" && now.day() < 3 {
            return Ok(());
        }
        let strand = format!("{}:{database}", self.target);
        let mut tx = env.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(half_md5_as_bigint($1))")
            .bind(&strand)
            .execute(&mut *tx)
            .await?;
        let pending: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM delayed_jobs WHERE strand=$1 AND shard_id IS NOT DISTINCT FROM $2 AND locked_by IS NULL)")
            .bind(&strand).bind(shard_id).fetch_one(&mut *tx).await?;
        if pending {
            return Ok(());
        }
        let mut call = PerformableMethod::on_class(class, method);
        if env.local {
            call = call.sender(Sender::SameClass);
        }
        match method {
            "destroy_error_reports" | "cleanup_old_jobs" => {
                call = call.arg(ruby::naive_utc_to_time_with_zone(
                    now - TimeDelta::seconds(3 * 2_629_746),
                ));
            }
            "delete_expired" => {
                call = call.arg(R::Object {
                    class: "ActiveSupport::Duration".into(),
                    ivars: vec![
                        (R::Str("value".into()), R::Int(2_629_746)),
                        (
                            R::Str("parts".into()),
                            R::Hash(vec![(R::Symbol("months".into()), R::Int(1))]),
                        ),
                    ],
                });
            }
            _ => {}
        }
        let base = if self.local_offset {
            now + database_zone(database).map_or(TimeDelta::zero(), |zone| local_delay(&zone, now))
        } else {
            now
        };
        let run_at = if self.jitter > 0 {
            let micros: i64 = sqlx::query_scalar("SELECT ((10 + random() * ($1::int - 10)) * 1000000)::bigint")
                .bind(self.jitter)
                .fetch_one(&mut *tx)
                .await?;
            base + TimeDelta::microseconds(micros)
        } else {
            base
        };
        let opts = RubyOptions {
            priority: 40,
            strand: Strand::One(strand),
            run_at: Some(run_at),
            shard_id,
            ..Default::default()
        };
        ruby::enqueue(&mut tx, &RubyJob::PerformableMethod(call), &opts, now)
            .await
            .map_err(|e| match e {
                EnqueueError::Db(e) => JobError::from(e),
                EnqueueError::Invalid(message) => JobError::new(message),
            })?;
        tx.commit().await?;
        Ok(())
    }
}

pub async fn audit(env: &Env<'_>) -> Result<(), sqlx::Error> {
    let overrides = cron::overrides(env.local)?;
    let ha=match HA_ENABLED.get(){Some(enabled)=>enabled(env).await,None=>false};
    let shard_id = ruby::shard_id_from_default(canvas_db::default_shard_id(env.pool).await?);
    let mut tx = env.pool.begin().await?;
    let acquired: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(half_md5_as_bigint('Delayed::Periodic#audit_queue'))")
            .fetch_one(&mut *tx)
            .await?;
    if acquired {
        for job in SCHEDULES {
            if job.target.is_empty() && !crate::registry::tags().any(|tag| tag == job.tag) {
                continue;
            }
            if job.tag=="periodic: HaStore.validate_consul_event" && !ha{continue}
            if job.tag=="periodic: AuthenticationProvider::SAML::UKFederation.refresh_providers" &&
              !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM authentication_providers WHERE auth_type='saml' AND workflow_state<>'deleted' AND metadata_uri='http://ukfederation.org.uk')").fetch_one(&mut *tx).await?{continue}
            job.schedule(&mut tx, env.now(), shard_id, &overrides).await?;
        }
    }
    tx.commit().await
}

pub(crate) async fn perform(
    env: &Env<'_>,
    job_id: i64,
    tag: &str,
    handler: &str,
    shard_id: Option<i64>,
) -> Result<(), JobError> {
    let job = SCHEDULES
        .iter()
        .find(|s| s.tag == tag && s.handler.trim_end() == handler.trim_end())
        .ok_or_else(|| JobError::new("Invalid periodic job"))?;
    let database = std::env::var("CANVAS_DATABASE_SERVER_ID")
        .unwrap_or_else(|_| if env.local { "test".into() } else { "production".into() });
    let result = if job.target.is_empty() {
        let name = R::Str(tag.trim_start_matches("periodic: ").into());
        crate::registry::Call {
            job_id,
            tag: tag.into(),
            receiver: name.clone(),
            method: "perform".into(),
            args: vec![],
            payload: name,
            shard_id,
        }
        .perform(env)
        .await
    } else {
        job.fan_out(env, shard_id, &database).await
    };
    // Delayed::Periodic#perform reschedules in ensure, including on failure.
    let mut conn = env.pool.acquire().await?;
    job.schedule(&mut conn, env.now(), shard_id, &cron::overrides(env.local)?)
        .await?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_database_timezone_from_env_and_literal_defaults() {
        let lookup = |k: &str| (k == "TZ").then(|| "America/Phoenix".to_string());
        for (expr, expected) in [
            ("<%= ENV.fetch('TZ', 'UTC') %>", Some("America/Phoenix")),
            (
                "<%= ENV.fetch('MISSING', 'America/New_York') %>",
                Some("America/New_York"),
            ),
            (r#"<%= ENV["MISSING"] || "UTC" %>"#, Some("UTC")),
            ("<%= ENV['TZ'] %>", Some("America/Phoenix")),
            ("<%= other_config() %>", None),
            ("Europe/Paris", Some("Europe/Paris")),
        ] {
            assert_eq!(timezone_value(expr, lookup).as_deref(), expected);
        }
    }

    #[test]
    fn local_night_rolls_eastern_zones_forward_to_tomorrow() {
        let now = "2026-07-04T13:25:00".parse().unwrap();
        assert_eq!(local_delay("America/Phoenix", now), TimeDelta::hours(7));
        assert_eq!(local_delay("Africa/Nairobi", now), TimeDelta::hours(21));
        assert_eq!(local_delay("Eastern Time (US & Canada)", now), TimeDelta::hours(5));
        assert_eq!(local_delay("Etc/UTC", now), TimeDelta::zero());
    }

    #[test]
    fn schedules_skip_the_current_minute_and_cross_day_boundaries() {
        let now = "2026-07-04T13:25:00".parse().unwrap();
        for (name, next) in [
            ("ErrorReport.destroy_error_reports", "2026-07-04T13:32:00"),
            (
                "AuthenticationProvider::OpenIDConnect::JwksRefresher.refresh_providers",
                "2026-07-05T01:25:00",
            ),
            ("Messages::Partitioner.prune", "2026-07-11T00:00:00"),
            ("StreamItem.destroy_stream_items", "2026-07-04T18:45:00"),
        ] {
            let job = SCHEDULES.iter().find(|s| s.tag == format!("periodic: {name}")).unwrap();
            assert_eq!(
                cron::Cron::parse(job.cron).unwrap().next(now).unwrap(),
                next.parse::<NaiveDateTime>().unwrap()
            );
        }
    }
}
