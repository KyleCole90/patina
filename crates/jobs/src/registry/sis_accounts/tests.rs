use super::*;
use crate::ruby::RubyValue;

#[tokio::test]
async fn missing_report_returns_record_not_found() {
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| chrono::Utc::now().naive_utc(),
    };
    let call = Call {
        tag: "AccountReport#delete_account_report_rows".into(),
        method: "delete_account_report_rows".into(),
        receiver: RubyValue::ActiveRecord {
            class: "AccountReport".into(),
            id: -1,
        },
        payload: RubyValue::Nil,
        args: vec![],
        shard_id: None,
        job_id: 1,
    };
    assert!(call.perform(&env).await.unwrap_err().record_not_found);
}

// Run oracle.rb in a private test slot first. It leaves the same jobs
// and initial data in place after rolling back the Rails execution.
#[tokio::test]
#[ignore = "requires SIS_JOBS_ORACLE from rust/scripts/w28-jobs-sis-accounts/oracle.rb"]
async fn rails_job_rows_match_after_replay() {
    let output = std::fs::read_to_string(std::env::var("SIS_JOBS_ORACLE").unwrap()).unwrap();
    let jobs: Vec<(i64, String)> =
        serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("JOBS=")).unwrap()).unwrap();
    let tables: std::collections::BTreeMap<String, String> =
        serde_json::from_str(output.lines().find_map(|s| s.strip_prefix("RESULT=")).unwrap()).unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        database
            .strip_prefix("canvas_test_")
            .is_some_and(|s| s.parse::<u32>().is_ok())
    );
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| "2026-06-01T00:00:00".parse().unwrap(),
    };
    let submission: i64 = output
        .lines()
        .find_map(|s| s.strip_prefix("SUBMISSION="))
        .unwrap()
        .parse()
        .unwrap();
    let started: chrono::NaiveDateTime = sqlx::query_scalar("SELECT clock_timestamp() AT TIME ZONE 'UTC'")
        .fetch_one(&pool)
        .await
        .unwrap();
    for (id, tag) in jobs {
        let row: crate::queue::JobRow = sqlx::query_as("SELECT * FROM delayed_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(row.tag.as_ref(), Some(&tag));
        let call = Call::parse(id, row.shard_id, &tag, row.handler.as_deref().unwrap()).unwrap();
        call.perform(&env).await.unwrap();
        crate::queue::destroy(&pool, id).await.unwrap();
    }
    for (table, expected) in tables {
        assert!(table.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        let fields = if table == "favorites" {
            "to_jsonb(t) - 'id'"
        } else {
            "t"
        };
        let query = format!("SELECT COALESCE(jsonb_agg({fields} ORDER BY id),'[]')::text FROM public.{table} t");
        let actual: String = sqlx::query_scalar(&query).fetch_one(&pool).await.unwrap();
        if table == "submissions" {
            // Both SLM implementations call PostgreSQL now() for this one
            // update. Timecop cannot freeze the database clock.
            let fresh: bool = sqlx::query_scalar(
                "SELECT updated_at BETWEEN $2 AND clock_timestamp() AT TIME ZONE 'UTC' FROM submissions WHERE id = $1",
            )
            .bind(submission)
            .bind(started)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(fresh);
            let normalize = |s: &str| {
                let mut rows: Vec<serde_json::Value> = serde_json::from_str(s).unwrap();
                let changed = rows.iter_mut().find(|row| row["id"] == submission).unwrap();
                changed.as_object_mut().unwrap().remove("updated_at");
                rows
            };
            assert_eq!(normalize(&actual), normalize(&expected));
        } else {
            assert_eq!(actual, expected, "{table}");
        }
    }
}
