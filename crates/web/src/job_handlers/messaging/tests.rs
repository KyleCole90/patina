use super::*;
use canvas_flags::{Environment, Registry};
use canvas_jobs::ruby::{PerformableMethod, RubyJob};
use sqlx::{TransactionManager, postgres::PgTransactionManager};

// Run the real queued YAML through the parser, including string and integer
// conversation IDs. Keep the public-table fixtures on one connection and
// roll them back together, even though each job normally commits separately.
#[tokio::test]
async fn mixed_participation_reports_errors_and_updates_each_successful_conversation() {
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let flags = Registry::load(&[], Environment::Ci).unwrap();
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
    // Register the outer transaction with SQLx so inner pool.begin()
    // calls use savepoints and cannot commit the fixture.
    let mut conn = pool.acquire().await.unwrap();
    PgTransactionManager::begin(&mut conn, None).await.unwrap();
    drop(conn);
    sqlx::raw_sql("
        INSERT INTO users (id,workflow_state,created_at,updated_at,unread_conversations_count)
             VALUES (281601,'registered','2026-01-01','2026-01-01',9),(281602,'registered','2026-01-01','2026-01-01',9);
        INSERT INTO conversations (id) VALUES (281601);
        INSERT INTO conversation_participants (conversation_id,user_id,workflow_state,last_message_at)
            VALUES (281601,281601,'unread','2026-01-01'),(281601,281602,'read','2026-01-01');
        INSERT INTO conversation_messages (id,conversation_id,author_id,body,generated,created_at,updated_at)
            VALUES (281601,281601,281601,'hello',false,'2026-01-01','2026-01-01');
        INSERT INTO conversation_message_participants (conversation_message_id,user_id,workflow_state)
            VALUES (281601,281601,'active');")
        .execute(&pool).await.unwrap();
    for (event, state, label, unread) in [
        ("mark_as_read", "read", None, 8),
        ("mark_as_unread", "unread", None, 9),
        ("star", "unread", Some("starred"), 9),
        ("unstar", "unread", None, 9),
        ("archive", "archived", None, 8),
        ("destroy", "archived", None, 8),
    ] {
        let mut conn = pool.acquire().await.unwrap();
        let progress = progress::create(
            &mut conn,
            "conversation_batch_update",
            "User",
            281601,
            Some(281601),
            now(),
        )
        .await
        .unwrap();
        drop(conn);
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("ConversationParticipant", "do_batch_update")
                .arg(R::ActiveRecord {
                    class: "Progress".into(),
                    id: progress.id,
                })
                .arg(R::ActiveRecord {
                    class: "User".into(),
                    id: 281601,
                })
                .arg(R::Array(vec![
                    R::Str("281601".into()),
                    R::Int(281604),
                    R::Int(281605),
                ]))
                .arg(R::HashWithIndifferentAccess(vec![(
                    R::Str("event".into()),
                    R::Str(event.into()),
                )])),
        );
        let call = Call::parse(1, None, &job.tag(), &job.handler()).unwrap();
        perform(&env, &call).await.unwrap();
        let cp = store::find_participant(&pool, 281601, 281601, true)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cp.workflow_state, state);
        assert_eq!(cp.label.as_deref(), label);
        let count: i32 = sqlx::query_scalar(
            "SELECT unread_conversations_count::integer FROM users WHERE id=281601",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, unread);
        let mut conn = pool.acquire().await.unwrap();
        let result = progress::find(&mut conn, progress.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.workflow_state, "completed");
        assert_eq!(result.completion, Some(100.0));
        assert_eq!(
            result.message.as_deref(),
            Some(
                "1 conversation processed\nThe user is not participating in this conversation: 281604, 281605"
            )
        );
    }
    let data = store::conversation_stream_item_data(&pool, 281601)
        .await
        .unwrap()
        .unwrap();
    assert!(data.contains("message: hello"));
    assert!(data.contains("participating_user_ids: []"));
    let state:String=sqlx::query_scalar("SELECT workflow_state FROM conversation_message_participants WHERE conversation_message_id=281601 AND user_id=281601")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(state, "deleted");
    let mut conn = pool.acquire().await.unwrap();
    PgTransactionManager::rollback(&mut conn).await.unwrap();
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM users WHERE id IN (281601,281602)")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn deleting_a_stream_asset_removes_only_its_own_instances() {
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TEMP TABLE stream_items (LIKE public.stream_items INCLUDING DEFAULTS);
         CREATE TEMP TABLE stream_item_instances (LIKE public.stream_item_instances INCLUDING DEFAULTS);
         INSERT INTO stream_items (id,asset_type,asset_id,data,created_at,updated_at)
           VALUES (1,'AssessmentRequest',5,'--- {}',now(),now()),(2,'Message',5,'--- {}',now(),now());
         INSERT INTO stream_item_instances(id,stream_item_id,user_id)
           VALUES (1,1,8),(2,1,9),(3,2,8);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let flags = Registry::load(&[], Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| chrono::NaiveDateTime::default(),
    };
    let asset = R::Array(vec![R::Str("AssessmentRequest".into()), R::Int(5)]);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("StreamItem", "delete_all_for")
            .args(vec![asset.clone(), asset]),
    );
    let call = Call::parse(1, None, &job.tag(), &job.handler()).unwrap();
    for _ in 0..2 {
        perform(&env, &call).await.unwrap();
    }
    let remaining: Vec<(Option<String>,Option<i64>)> = sqlx::query_as(
        "SELECT asset_type,user_id FROM stream_items s FULL JOIN stream_item_instances i ON i.stream_item_id=s.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, [(Some("Message".into()), Some(8))]);
}
#[tokio::test]
async fn conversation_media_only_queues_codec_discovery_on_create() {
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    PgTransactionManager::begin(&mut conn, None).await.unwrap();
    drop(conn);
    let now = chrono::NaiveDate::from_ymd_opt(2026, 7, 2)
        .unwrap()
        .and_hms_opt(3, 4, 5)
        .unwrap();
    sqlx::query("INSERT INTO users (id,workflow_state,created_at,updated_at) VALUES(281608,'registered',$1,$1)")
        .bind(now).execute(&pool).await.unwrap();
    let mut id = None;
    for _ in 0..2 {
        let media = conversations::resolve_message_media_and_attachments(
            &pool,
            281608,
            0,
            &[],
            Some("w28_conversation_audio"),
            Some("audio"),
            false,
            false,
            now,
        )
        .await
        .unwrap();
        let current = media.media_object_id.unwrap();
        assert_eq!(*id.get_or_insert(current), current);
    }
    let expected = RubyJob::PerformableMethod(
        PerformableMethod::on_record("MediaObject", id.unwrap(), "retrieve_details_ensure_codecs")
            .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delayed_jobs WHERE tag=$1 AND handler=$2 AND run_at=$3 AND singleton IS NULL",
    ).bind(expected.tag()).bind(expected.handler()).bind(now).fetch_one(&pool).await.unwrap();
    assert_eq!(count, 1);
    let mut conn = pool.acquire().await.unwrap();
    PgTransactionManager::rollback(&mut conn).await.unwrap();
}
