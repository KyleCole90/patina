//! Periodic assignment timeouts and stale feature flag cleanup.
use super::Call;
use crate::worker::{Env, JobError};
use chrono::TimeDelta;
use std::collections::BTreeMap;

type Reporter =
    for<'a> fn(&'a Env<'_>, BTreeMap<String, usize>) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
static REPORTER: std::sync::OnceLock<Reporter> = std::sync::OnceLock::new();

pub fn register_duplicate_reporter(reporter: Reporter) {
    REPORTER.get_or_init(|| reporter);
}

pub(super) const TAGS: &[&str] = &[
    "Assignment.clean_up_duplicating_assignments",
    "Assignment.clean_up_migrating_assignments",
    "Assignment.clean_up_cloning_alignments",
    "Feature.remove_obsolete_flags",
];

async fn expire(env: &Env<'_>, state: &str, failed: &str, minutes: i64) -> Result<(), JobError> {
    let now = env.now();
    let cutoff = TimeDelta::try_minutes(minutes)
        .and_then(|delay| now.checked_sub_signed(delay))
        .ok_or_else(|| JobError::new("Invalid assignment timeout"))?;
    let column = if state == "importing" {
        "importing_started_at"
    } else {
        "duplication_started_at"
    };
    // Assignment is an STI subclass. SubAssignment shares this table.
    let sql = format!(
        "UPDATE assignments SET workflow_state=$1, {column}=NULL, updated_at=$2
         WHERE id IN (SELECT id FROM assignments WHERE type='Assignment'
             AND workflow_state=$3 AND {column} < $4 ORDER BY id LIMIT 10000 FOR UPDATE)"
    );
    if state == "duplicating"
        && let Some(report) = REPORTER.get()
    {
        let returning = format!("{sql} RETURNING root_account_id");
        loop {
            let ids: Vec<Option<i64>> = sqlx::query_scalar(&returning)
                .bind(failed)
                .bind(now)
                .bind(state)
                .bind(cutoff)
                .fetch_all(env.pool)
                .await?;
            if ids.is_empty() {
                break;
            }
            let more = ids.len() == 10_000;
            let mut counts = BTreeMap::new();
            for root in ids {
                *counts
                    .entry(root.map_or_else(String::new, |id| id.to_string()))
                    .or_default() += 1;
            }
            report(env, counts).await;
            if !more {
                break;
            }
        }
        return Ok(());
    }
    while sqlx::query(&sql)
        .bind(failed)
        .bind(now)
        .bind(state)
        .bind(cutoff)
        .execute(env.pool)
        .await?
        .rows_affected()
        == 10_000
    {}
    Ok(())
}

// The web callback reads the private New Quizzes DynamicSettings document.
pub async fn expire_imports(env: &Env<'_>, minutes: i64) -> Result<(), JobError> {
    expire(env, "importing", "fail_to_import", minutes).await
}

async fn remove_obsolete_flags(env: &Env<'_>) -> Result<(), JobError> {
    if env.flags.all().is_empty() {
        return Err(JobError::new("No feature definitions loaded"));
    }
    let cutoff = env.now() - TimeDelta::days(60);
    let mut names = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT feature FROM feature_flags WHERE updated_at < $1 AND feature IS NOT NULL",
    )
    .bind(cutoff)
    .fetch_all(env.pool)
    .await?;
    // Disabled definitions are still valid. Registry::all omits those.
    names.retain(|name| !env.flags.exists(name));
    if !names.is_empty() {
        while sqlx::query(
            "DELETE FROM feature_flags WHERE id IN (SELECT id FROM feature_flags
             WHERE updated_at < $1 AND feature = ANY($2) ORDER BY id LIMIT 1000)",
        )
        .bind(cutoff)
        .bind(&names)
        .execute(env.pool)
        .await?
        .rows_affected()
            == 1000
        {}
    }
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "Assignment.clean_up_duplicating_assignments" => expire(env, "duplicating", "failed_to_duplicate", 15).await,
        "Assignment.clean_up_migrating_assignments" => expire(env, "migrating", "failed_to_migrate", 15).await,
        "Assignment.clean_up_cloning_alignments" => {
            let minutes = canvas_db::settings::get(env.pool, "quizzes_next_timeout_minutes")
                .await?
                .map_or(15, |s| s.trim().parse::<i64>().unwrap_or(0));
            expire(
                env,
                "outcome_alignment_cloning",
                "failed_to_clone_outcome_alignment",
                minutes.saturating_mul(2),
            )
            .await
        }
        "Feature.remove_obsolete_flags" => remove_obsolete_flags(env).await,
        _ => unreachable!("unregistered cleanup job"),
    }
}

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}

#[tokio::test]
async fn cleanup_observes_type_and_strict_timeouts() {
    use crate::ruby::{PerformableMethod, RubyJob};
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("cleanup.sql")).execute(&pool).await.unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../config/feature_flags");
    let flags = canvas_flags::Registry::load(&[&root], canvas_flags::Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| "2026-07-01T00:00:00".parse().unwrap(),
    };
    for tag in TAGS {
        let (class, method) = tag.rsplit_once('.').unwrap();
        let yaml = RubyJob::PerformableMethod(PerformableMethod::on_class(class, method)).handler();
        Call::parse(1, None, tag, &yaml).unwrap().perform(&env).await.unwrap();
    }
    expire_imports(&env, 30).await.unwrap();
    let rows: Vec<i64> = sqlx::query_scalar("SELECT id FROM feature_flags ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(rows, [2, 3]);
    let actual: serde_json::Value = sqlx::query_scalar(
        "SELECT json_agg(json_build_array(id,workflow_state,duplication_started_at IS NULL,
           importing_started_at IS NULL,updated_at::date) ORDER BY id) FROM assignments",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut expected = Vec::new();
    for (i, state) in ["duplicating", "importing", "migrating", "outcome_alignment_cloning"]
        .iter()
        .enumerate()
    {
        for j in 1..=12 {
            let id = i * 12 + j;
            let result = match id {
                2..=4 => "failed_to_duplicate",
                16 => "fail_to_import",
                26..=28 => "failed_to_migrate",
                40 => "failed_to_clone_outcome_alignment",
                _ => *state,
            };
            let changed = result != *state;
            let date = if changed { "2026-07-01" } else { "2026-01-01" };
            expected.push(serde_json::json!([id, result, changed && id != 16, id == 16, date]));
        }
    }
    assert_eq!(actual, serde_json::Value::Array(expected));
}
