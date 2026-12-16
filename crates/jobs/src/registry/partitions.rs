//! CanvasPartman maintenance runs under the same migrator lock as Rails.
use super::Call;
use crate::worker::{Env, JobError};
use chrono::{Datelike, Months, NaiveDate, TimeDelta};
use sqlx::PgConnection;

pub(super) const TAGS: &[&str] = &[
    "Messages::Partitioner.process",
    "Messages::Partitioner.prune",
    "Auditors::ActiveRecord::Partitioner.process",
    "Auditors::ActiveRecord::Partitioner.prune",
    "Quizzes::QuizSubmissionEventPartitioner.process",
    "Quizzes::QuizSubmissionEventPartitioner.prune",
    "SimplyVersioned::Partitioner.process",
];

const AUDITORS: &[&str] = &[
    "auditor_account_user_records",
    "auditor_authentication_records",
    "auditor_course_records",
    "auditor_grade_change_records",
    "auditor_feature_flag_records",
    "auditor_pseudonym_records",
];

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if !call.args.is_empty() {
        return Err(JobError::new(format!(
            "wrong number of arguments (given {}, expected 0)",
            call.args.len()
        )));
    }
    let retention = if call.tag == "Auditors::ActiveRecord::Partitioner.prune" {
        canvas_db::settings::get(env.pool, "auditor_partitions_keep_months")
            .await?
            .unwrap_or_else(|| "14".into())
            .trim()
            .parse::<u32>()
            .map_err(|_| JobError::new("Invalid auditor partition retention"))?
    } else {
        6
    };
    let timeout = canvas_db::settings::get(env.pool, "partman_timeout_seconds")
        .await?
        .unwrap_or_else(|| "30".into())
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    let mut tx = env.pool.begin().await?;
    maintain(&mut tx, env.now().date(), &call.tag, retention, timeout).await?;
    tx.commit().await?;
    Ok(())
}

async fn maintain(
    conn: &mut PgConnection,
    today: NaiveDate,
    tag: &str,
    retention: u32,
    timeout: u32,
) -> Result<(), JobError> {
    // Use the same lock ID as ActiveRecord::Migrator. A transaction lock also
    // releases on cancellation, before the connection returns to the pool.
    let acquired: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(value::bigint) FROM ar_internal_metadata \
         WHERE key='migrator_advisory_lock_id'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if !acquired {
        return Ok(());
    }
    sqlx::query("SELECT set_config('statement_timeout',$1,true)")
        .bind(format!("{timeout}s"))
        .execute(&mut *conn)
        .await?;
    let guarded: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM ar_internal_metadata WHERE key='guard_dangerous_changes_installed' AND value IS NOT NULL)"
    ).fetch_one(&mut *conn).await?;
    let prune = tag.ends_with(".prune");
    if tag == "SimplyVersioned::Partitioner.process" {
        return versions(conn, guarded).await;
    }
    if !tag.starts_with("Messages::") {
        let tables = if tag.starts_with("Auditors::") {
            AUDITORS
        } else {
            &["quiz_submission_events"]
        };
        let month = today.with_day(1).unwrap();
        for table in tables {
            for i in 0..=2 {
                let start = month + Months::new(i);
                let end = start + Months::new(1);
                let name = format!("{table}_{}_{}", start.year(), start.month());
                create(conn, table, &name, &date_check(start, end), guarded).await?;
            }
            if prune {
                let cutoff = month
                    .checked_sub_months(Months::new(retention))
                    .ok_or_else(|| JobError::new("Invalid partition cutoff"))?;
                let names: Vec<String> = sqlx::query_scalar(
                    "SELECT tablename::text FROM pg_tables WHERE schemaname=current_schema()
                     AND tablename ~ $1 ORDER BY 1",
                )
                .bind(format!("^{table}_[0-9]{{4,}}_[0-9]{{1,2}}$"))
                .fetch_all(&mut *conn)
                .await?;
                for name in names {
                    let date = NaiveDate::parse_from_str(&format!("{}_1", &name[table.len() + 1..]), "%Y_%m_%d")
                        .map_err(|_| JobError::new(format!("Invalid partition date: {name}")))?;
                    if date < cutoff {
                        sqlx::query(&format!("DROP TABLE {name}")).execute(&mut *conn).await?;
                    }
                }
            }
        }
        return Ok(());
    }
    let monday = today.week(chrono::Weekday::Mon).first_day();
    for advance in 0..=2 {
        let start = monday + TimeDelta::weeks(advance);
        let end = start + TimeDelta::weeks(1);
        let name = start.format("messages_%G_%V").to_string();
        create(conn, "messages", &name, &date_check(start, end), guarded).await?;
    }
    if prune {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT c.relname::text FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid \
             JOIN pg_namespace n ON n.oid=c.relnamespace WHERE i.inhparent='messages'::regclass \
             AND n.nspname=current_schema() AND c.relname ~ '^messages_[0-9]{4}_[0-9]{2}$' ORDER BY 1",
        )
        .fetch_all(&mut *conn)
        .await?;
        for name in names {
            // CanvasPartman counts from the Monday containing January 1
            // when pruning, even in years where ISO week 1 starts later.
            let year = name[9..13].parse().unwrap();
            let week: i64 = name[14..].parse().unwrap();
            let jan = NaiveDate::from_ymd_opt(year, 1, 1).unwrap();
            let start = jan.week(chrono::Weekday::Mon).first_day() + TimeDelta::weeks(week - 1);
            if start < monday - TimeDelta::weeks(52) {
                sqlx::query(&format!("DROP TABLE {name}")).execute(&mut *conn).await?;
            }
        }
    }
    Ok(())
}

fn date_check(start: NaiveDate, end: NaiveDate) -> String {
    format!("created_at >= TIMESTAMP '{start}' AND created_at < TIMESTAMP '{end}'")
}

// Version partitions follow the largest versionable ID across all
// polymorphic targets, not the sequence of the versions table.
async fn versions(conn: &mut PgConnection, guarded: bool) -> Result<(), JobError> {
    let last: i64 = sqlx::query_scalar(
        "SELECT coalesce(max(substring(tablename from 10)::bigint), -1) FROM pg_tables
         WHERE schemaname=current_schema() AND tablename ~ '^versions_[0-9]+$'",
    )
    .fetch_one(&mut *conn)
    .await?;
    let max_id: Option<i64> = sqlx::query_scalar(
        "SELECT greatest((SELECT max(id) FROM assessment_questions),
          (SELECT max(id) FROM assignments), (SELECT max(id) FROM assignment_overrides),
          (SELECT max(id) FROM learning_outcome_question_results), (SELECT max(id) FROM learning_outcome_results),
          (SELECT max(id) FROM rubrics), (SELECT max(id) FROM rubric_assessments),
          (SELECT max(id) FROM submissions), (SELECT max(id) FROM wiki_pages),
          (SELECT max(id) FROM quizzes), (SELECT max(id) FROM quiz_submissions))",
    )
    .fetch_one(&mut *conn)
    .await?;
    const SIZE: i64 = 5_000_000;
    let needed = max_id.map_or(-1, |id| id / SIZE);
    for index in last + 1..=needed + 2 {
        let mut check = format!("versionable_id < {}", (index + 1) * SIZE);
        if index > 0 {
            check = format!("versionable_id >= {} AND {check}", index * SIZE);
        }
        create(conn, "versions", &format!("versions_{index}"), &check, guarded).await?;
    }
    Ok(())
}

async fn create(conn: &mut PgConnection, parent: &str, name: &str, check: &str, guarded: bool) -> Result<(), JobError> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_tables WHERE schemaname=current_schema() AND tablename=$1)")
            .bind(name)
            .fetch_one(&mut *conn)
            .await?;
    if exists {
        return Ok(());
    }
    sqlx::query(&format!(
        "CREATE TABLE {name} (LIKE {parent} INCLUDING ALL, CHECK ({check})) INHERITS ({parent})"
    ))
    .execute(&mut *conn)
    .await?;
    // LIKE INCLUDING ALL omits foreign keys. Rails generates the name
    // from the child table and the referencing column.
    let keys: Vec<(String, String)> = sqlx::query_as(
        "SELECT a.attname::text, pg_get_constraintdef(c.oid)
         FROM pg_constraint c JOIN pg_attribute a ON a.attrelid=c.conrelid AND a.attnum=c.conkey[1]
         WHERE c.conrelid=$1::regclass AND c.contype='f'",
    )
    .bind(parent)
    .fetch_all(&mut *conn)
    .await?;
    for (column, definition) in keys {
        let suffix: String = sqlx::query_scalar("SELECT left(encode(sha256(convert_to($1, 'UTF8')), 'hex'),10)")
            .bind(format!("{name}_{column}_fk"))
            .fetch_one(&mut *conn)
            .await?;
        sqlx::query(&format!(
            "ALTER TABLE {name} ADD CONSTRAINT fk_rails_{suffix} {definition}"
        ))
        .execute(&mut *conn)
        .await?;
    }
    if guarded {
        for event in ["update", "delete"] {
            sqlx::query(&format!(
                "CREATE TRIGGER guard_excessive_{event}s AFTER {event} ON {name} \
                     REFERENCING OLD TABLE AS oldtbl FOR EACH STATEMENT EXECUTE FUNCTION guard_excessive_updates()"
            ))
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn precreates_three_weeks_and_prunes_only_expired_partitions() {
        let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        // A transaction-private schema keeps the test away from real message history.
        let schema: String = sqlx::query_scalar("SELECT 'msg_test_' || txid_current()::text")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::raw_sql(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path={schema}, public;
            CREATE TABLE messages (LIKE public.messages INCLUDING ALL);
            CREATE TABLE ar_internal_metadata(key text, value text);
            INSERT INTO ar_internal_metadata VALUES ('migrator_advisory_lock_id', txid_current()::text),
             ('guard_dangerous_changes_installed','true');
            CREATE TABLE messages_2025_52 () INHERITS (messages);
            CREATE TABLE messages_2026_02 () INHERITS (messages);
            CREATE TABLE messages_2024_01 (id bigint);"
        ))
        .execute(&mut *tx)
        .await
        .unwrap();
        let today = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        maintain(&mut tx, today, "Messages::Partitioner.process", 6, 30)
            .await
            .unwrap();
        let old: bool = sqlx::query_scalar("SELECT to_regclass('messages_2025_52') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert!(old);
        maintain(&mut tx, today, "Messages::Partitioner.prune", 6, 30)
            .await
            .unwrap();
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables WHERE schemaname=current_schema() AND tablename LIKE 'messages_%' ORDER BY 1")
            .fetch_all(&mut *tx).await.unwrap();
        assert_eq!(
            tables,
            [
                "messages_2024_01",
                "messages_2026_02",
                "messages_2027_01",
                "messages_2027_02",
                "messages_2027_03"
            ]
        );
        let triggers: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_trigger WHERE tgrelid='messages_2027_01'::regclass AND NOT tgisinternal",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(triggers, 2);
        tx.rollback().await.unwrap();
    }
    #[tokio::test]
    async fn monthly_pruning_keeps_boundary_and_copies_foreign_keys() {
        let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        let schema: String = sqlx::query_scalar("SELECT 'quiz_part_test_' || txid_current()::text")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::raw_sql(&format!("CREATE SCHEMA {schema}; SET LOCAL search_path={schema}, public;
            CREATE TABLE ar_internal_metadata(key text, value text);
            INSERT INTO ar_internal_metadata VALUES ('migrator_advisory_lock_id', txid_current()::text);
            CREATE TABLE quizzes(id bigint PRIMARY KEY);
            CREATE TABLE quiz_submission_events(id bigint PRIMARY KEY, created_at timestamp, quiz_id bigint REFERENCES quizzes);
            CREATE TABLE quiz_submission_events_2026_6 () INHERITS (quiz_submission_events);
            CREATE TABLE quiz_submission_events_2026_7 () INHERITS (quiz_submission_events);"))
            .execute(&mut *tx).await.unwrap();
        let today = NaiveDate::from_ymd_opt(2027, 1, 31).unwrap();
        for _ in 0..2 {
            maintain(&mut tx, today, "Quizzes::QuizSubmissionEventPartitioner.prune", 6, 30)
                .await
                .unwrap();
        }
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables WHERE schemaname=current_schema()
                AND tablename LIKE 'quiz_submission_events_%' ORDER BY 1",
        )
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(
            tables,
            [
                "quiz_submission_events_2026_7",
                "quiz_submission_events_2027_1",
                "quiz_submission_events_2027_2",
                "quiz_submission_events_2027_3"
            ]
        );
        let foreign_keys:i64=sqlx::query_scalar(
            "SELECT count(*) FROM pg_constraint WHERE conrelid='quiz_submission_events_2027_1'::regclass AND contype='f'"
        ).fetch_one(&mut *tx).await.unwrap();
        assert_eq!(foreign_keys, 1);
        tx.rollback().await.unwrap();
    }
}
