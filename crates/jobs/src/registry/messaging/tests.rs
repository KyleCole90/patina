use super::*;
use crate::ruby::RubyValue;

#[tokio::test]
async fn inbox_counts_retention_and_due_summary_batches() {
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    // Keep every write, including follow-up jobs, private to this connection.
    for table in [
        "users",
        "conversations",
        "conversation_messages",
        "conversation_participants",
        "conversation_batches",
        "delayed_messages",
        "delayed_jobs",
    ] {
        sqlx::query(&format!(
            "CREATE TEMP TABLE {table} (LIKE public.{table} INCLUDING DEFAULTS INCLUDING INDEXES)"
        ))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::raw_sql(include_str!("seed.sql"))
        .execute(&pool)
        .await
        .unwrap();
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let now = || {
        chrono::NaiveDate::from_ymd_opt(2026, 7, 2)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
    };
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &now,
    };
    for tag in [
        "Conversation#reset_unread_counts",
        "DelayedMessageScrubber.scrub",
        "ConversationBatchScrubber.scrub",
        "SummaryMessageConsolidator.process",
        "SummaryMessageConsolidator.process",
    ] {
        let (class, method) = tag.split_once(['#', '.']).unwrap();
        let receiver = if tag.contains('#') {
            RubyValue::ActiveRecord {
                class: class.into(),
                id: 281601,
            }
        } else {
            RubyValue::Class(class.into())
        };
        Call {
            tag: tag.into(),
            receiver,
            method: method.into(),
            args: vec![],
            payload: RubyValue::Nil,
            shard_id: None,
            job_id: 1,
        }
        .perform(&env)
        .await
        .unwrap();
    }
    let counts: Vec<i64> =
        sqlx::query_scalar("SELECT unread_conversations_count::bigint FROM users ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(counts, [2, 0, 9]);
    let batches: Vec<i64> = sqlx::query_scalar("SELECT id FROM conversation_batches ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(batches, [281602, 281603]);
    let messages: Vec<(i64, bool)> =
        sqlx::query_as("SELECT id, batched_at IS NOT NULL FROM delayed_messages ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        messages,
        [
            (281602, true),
            (281603, true),
            (281604, false),
            (281605, true),
            (281606, true)
        ]
    );
    let jobs: Vec<(String, i32, String)> =
        sqlx::query_as("SELECT tag,priority,handler FROM delayed_jobs")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(jobs.len(), 1);
    let (tag, priority, handler) = &jobs[0];
    assert_eq!(tag, "Delayed::Batch.serial");
    assert_eq!(*priority, 50);
    assert_eq!(handler.matches("method: :summarize").count(), 2);
    assert!(handler.contains("object: &2 !ruby/class 'DelayedMessage'"));
    assert!(handler.contains("object: *2"));
    for id in [281602, 281603, 281605, 281606] {
        assert_eq!(handler.matches(&id.to_string()).count(), 1);
    }
}
