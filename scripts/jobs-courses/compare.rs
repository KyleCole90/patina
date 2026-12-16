use super::{Call, Env, TAGS};
use chrono::NaiveDate;

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses"]
async fn course_jobs_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_COURSE_JOB_ORACLE").unwrap()).unwrap();
    let inputs: Vec<(i64, String, String)> = serde_json::from_str(
        log.lines()
            .find_map(|line| line.strip_prefix("INPUT "))
            .unwrap(),
    )
    .unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| {
            NaiveDate::from_ymd_opt(2026, 4, 2)
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
        },
    };
    for (id, tag, handler) in inputs {
        let row: super::queue::JobRow = sqlx::query_as("SELECT * FROM delayed_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(row.handler.as_deref(), Some(handler.as_str()));
        assert!(TAGS.contains(&tag.as_str()));
        let call = Call::parse(id, row.shard_id, &tag, &handler).unwrap();
        super::perform(&env, &call).await.unwrap();
        super::queue::destroy(&pool, id).await.unwrap();
    }
    let mut compared = 0;
    for expected in log.lines().filter_map(|line| line.strip_prefix("EXPECT ")) {
        let (table, data) = expected.split_once(' ').unwrap();
        assert!(table.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
        let query = if table == "favorites" {
            // The sequence advances even when the oracle rolls back.
            "SELECT (to_jsonb(t) - 'id')::text FROM public.favorites t ORDER BY user_id, context_type, context_id".to_string()
        } else {
            let key = if table == "enrollment_states" {
                "enrollment_id"
            } else {
                "id"
            };
            format!("SELECT row_to_json(t)::text FROM public.{table} t ORDER BY {key}")
        };
        let actual: Vec<String> = sqlx::query_scalar(&query).fetch_all(&pool).await.unwrap();
        let expected: Vec<String> = serde_json::from_str(data).unwrap();
        assert_eq!(actual, expected, "{table}");
        compared += 1;
    }
    assert_eq!(compared, super::EXPECTED_TABLES);
}
