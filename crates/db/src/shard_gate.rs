//! Run only against the disposable two-server fixture in scripts/w28-gaps-shard.
use super::*;
use crate::enrollments_store::{NewEnrollment, insert_on_course};

#[test]
#[ignore = "requires a Switchman fixture on two PostgreSQL servers"]
fn remote_course_enrollment() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(compare())
        .unwrap();
}

async fn compare() -> Result<(), sqlx::Error> {
    let db = Shards::connect(&DbConfig::from_env().unwrap()).await?;
    let pool = db.default_pool();
    let oracle = std::fs::read_to_string(std::env::var("SHARD_ORACLE").unwrap()).unwrap();
    let mut lines = oracle.lines();
    let fields: Vec<i64> = lines
        .next()
        .unwrap()
        .trim_matches(['[', ']'])
        .split(',')
        .map(|value| value.parse().unwrap())
        .collect();
    let [course, section, role, root, student, enrollment, shadow] = fields[..] else {
        panic!("unexpected Rails fixture");
    };
    let remote = GlobalId(course).shard();
    let mut tx = read_on(pool, Some(remote)).await?;
    let name: String = sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
        .bind(GlobalId(course).local())
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(name, "Remote Course");
    assert!(
        sqlx::query("DELETE FROM enrollments WHERE false")
            .execute(&mut *tx)
            .await
            .is_err()
    );
    tx.rollback().await?;

    let scoped = db.including(&[remote]).await?.unwrap();
    let pool = scoped.default_pool();
    let names: (String, String) = sqlx::query_as(
        "SELECT c.name, u.name FROM courses c CROSS JOIN users u WHERE c.id = $1 AND u.id = $2",
    )
    .bind(course)
    .bind(student)
    .fetch_one(pool)
    .await?;
    assert_eq!(names, ("Remote Course".into(), "Student One".into()));
    let now = "2026-12-12T12:00:00".parse().unwrap();
    let (mut tx, id) = insert_on_course(
        pool,
        &NewEnrollment {
            user_id: student,
            course_id: course,
            course_section_id: section,
            root_account_id: root,
            role_id: role,
            kind: "StudentEnrollment",
            workflow_state: "active",
            uuid: "w28-shard",
            associated_user_id: None,
            self_enrolled: None,
            limit_privileges_to_course_section: false,
            start_at: None,
            end_at: None,
            temporary_enrollment_source_user_id: None,
            temporary_enrollment_pairing_id: None,
        },
        now,
    )
    .await?;
    assert_eq!(GlobalId(id).shard(), GlobalId(enrollment).shard());
    let (user, row): (i64, String) = sqlx::query_as(
        "SELECT user_id, (to_jsonb(e) - 'id')::text FROM enrollments e WHERE id = $1",
    )
    .bind(GlobalId(id).local())
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(user, shadow);
    assert_eq!(row, lines.next().unwrap());
    tx.rollback().await?;
    assert!(read_on(pool, Some(-1)).await.is_err());
    Ok(())
}

#[test]
fn switchman_keys_follow_the_active_shard() {
    let a = 23 * IDS_PER_SHARD;
    let b = 41 * IDS_PER_SHARD;
    assert_eq!(relative_to(7, 23, 41).unwrap(), a + 7);
    assert_eq!(relative_to(b + 7, 23, 41).unwrap(), 7);
    assert_eq!(relative_to(-7, 23, 41).unwrap(), -a - 7);
    assert_eq!(relative_to(-b - 7, 23, 41).unwrap(), -7);
    assert_eq!(relative_to(a + 7, 23, 41).unwrap(), a + 7);
    assert_eq!(relative_to(b + 7, 23, 17).unwrap(), b + 7);
    assert_eq!(relative_to(7, 23, 23).unwrap(), 7);
    assert!(relative_to(7, i64::MAX, 41).is_err());
}
