use super::*;
#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/retry.rb"]
async fn migration_retries_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_MIGRATION_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let inputs: Vec<(i64, String, String)> = serde_json::from_str(field("INPUT ")).unwrap();
    let ids: Vec<i64> = serde_json::from_str(field("MIGRATIONS ")).unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| "2026-04-02T00:00:00".parse().unwrap(),
    };
    let last: i64 = sqlx::query_scalar("SELECT MAX(id) FROM delayed_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    // Rails commits the unblocked conversion first to run after_commit.
    for (id, tag, handler) in inputs.iter().rev() {
        let call = Call::parse(*id, None, tag, handler).unwrap();
        perform(&env, &call).await.unwrap();
        queue::destroy(&pool, *id).await.unwrap();
    }
    for (table, query) in [
        (
            "migrations",
            "SELECT to_jsonb(t)::text FROM public.content_migrations t WHERE id = ANY($1) ORDER BY id",
        ),
        (
            "issues",
            "SELECT (to_jsonb(t) - 'id')::text FROM public.migration_issues t WHERE content_migration_id = ANY($1) ORDER BY id",
        ),
        (
            "progress",
            "SELECT (to_jsonb(t) - 'delayed_job_id')::text FROM public.progresses t WHERE context_type = 'ContentMigration' AND context_id = ANY($1) ORDER BY id",
        ),
        (
            "jobs",
            "SELECT (to_jsonb(t) - 'id')::text FROM public.delayed_jobs t WHERE id > $1 ORDER BY id",
        ),
    ] {
        let actual: Vec<String> = if table == "jobs" {
            sqlx::query_scalar(query)
                .bind(last)
                .fetch_all(&pool)
                .await
                .unwrap()
        } else {
            sqlx::query_scalar(query)
                .bind(&ids)
                .fetch_all(&pool)
                .await
                .unwrap()
        };
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        assert_eq!(actual, expected, "{table}");
    }
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM progresses p JOIN delayed_jobs j ON j.id::text = p.delayed_job_id
          WHERE p.context_type = 'ContentMigration' AND p.context_id = $1 AND j.id > $2
            AND j.tag = 'ContentMigration#queue_migration')"
    ).bind(ids[0]).bind(last).fetch_one(&pool).await.unwrap();
    assert!(linked);
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/delivery.rb"]
async fn delivery_jobs_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_DELIVERY_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let inputs: Vec<(i64, String, String)> = serde_json::from_str(field("INPUT ")).unwrap();
    let course: i64 = field("COURSE ").parse().unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let state = test_app(&pool);
    let teacher: i64 = sqlx::query_scalar(
        "SELECT user_id FROM enrollments WHERE course_id = $1 AND type = 'TeacherEnrollment'",
    )
    .bind(course)
    .fetch_one(&pool)
    .await
    .unwrap();
    let todo = format!("{{cache_register/users/{teacher}}}/todo_list");
    let env = Env {
        pool: &pool,
        flags: &state.flags,
        local: true,
        now: &|| "2026-04-02T00:00:00".parse().unwrap(),
    };
    for (id, tag, handler) in inputs {
        let call = Call::parse(id, None, &tag, &handler).unwrap();
        let clears = matches!(
            tag.as_str(),
            "Course#clear_todo_list_cache" | "Course#touch_admins"
        );
        if clears {
            seed(&todo).await;
        }
        let result = call.perform(&env).await;
        if clears {
            cleared(&todo).await;
        }
        if let Some(message) = field("PINE ").strip_prefix(&format!("{id} ")) {
            assert_eq!(result.unwrap_err().message, message);
        } else if tag == "Course#send_final_grades_to_endpoint" {
            assert_eq!(result.unwrap_err().message, field("FAILURE "));
        } else {
            result.unwrap();
        }
    }
    for (table, column) in [
        ("enrollments", "id"),
        ("enrollment_states", "enrollment_id"),
        ("scores", "enrollment_id"),
        ("messages", "id"),
    ] {
        let actual: Vec<String> = if table == "messages" {
            sqlx::query_scalar("SELECT to_jsonb(t)::text FROM public.messages t ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap()
        } else {
            sqlx::query_scalar(&format!("SELECT to_jsonb(t)::text FROM public.{table} t WHERE {column} IN (SELECT id FROM public.enrollments WHERE course_id = $1) ORDER BY {column}, 1"))
                .bind(course).fetch_all(&pool).await.unwrap()
        };
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        if table == "scores" {
            // The Rails transaction rolls back, but its sequence has advanced.
            let without_ids = |rows: Vec<String>| {
                rows.into_iter()
                    .map(|row| {
                        let mut score: serde_json::Value = serde_json::from_str(&row).unwrap();
                        score.as_object_mut().unwrap().remove("id");
                        score
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(without_ids(actual), without_ids(expected));
        } else {
            assert_eq!(actual, expected, "{table}");
        }
    }
}

fn test_app(pool: &sqlx::PgPool) -> crate::AppState {
    use canvas_web_core::{App, EncryptionKeys, proxy::Upstream};
    let state = std::sync::Arc::new(App {
        db: canvas_db::Shards::from_default_pool(pool.clone()),
        cookie_key: canvas_core::cookie::CookieKey::new(&"a".repeat(64)).unwrap(),
        encryption_keys: EncryptionKeys::new("b".repeat(32), vec![]),
        upstream: Upstream::new("http://127.0.0.1:9").unwrap(),
        flags: canvas_flags::Registry::load(
            &[std::path::Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../config/feature_flags"
            ))],
            canvas_flags::Environment::Ci,
        )
        .unwrap(),
        test_mode: true,
    });
    super::super::register(state.clone());
    state
}

async fn seed(key: &str) {
    let response = canvas_web_core::throttle::redis(
        super::super::app(),
        &["SET", key, "sentinel", "EX", "60"],
    )
    .await
    .unwrap();
    assert_eq!(response, ["OK"]);
}

async fn cleared(key: &str) {
    let response = canvas_web_core::throttle::redis(super::super::app(), &["EXISTS", key])
        .await
        .unwrap();
    assert_eq!(response, ["0"], "{key}");
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/maintenance.rb"]
async fn maintenance_matches_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_MAINTENANCE_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let inputs: Vec<(i64, String, String)> = serde_json::from_str(field("INPUT ")).unwrap();
    let courses: Vec<i64> = serde_json::from_str(field("COURSES ")).unwrap();
    let paced = field("PACED ");
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let state = test_app(&pool);
    let env = Env {
        pool: &pool,
        flags: &state.flags,
        local: true,
        now: &|| "2026-04-02T00:00:00".parse().unwrap(),
    };
    let keys = [
        format!(
            "{{cache_register/courses/{}}}/account_associations",
            courses[0]
        ),
        format!(
            "{{cache_register/courses/{}}}/account_associations",
            courses[1]
        ),
        format!("{{cache_register/assignments/{paced}}}/availability"),
    ];
    for key in &keys {
        seed(key).await;
    }
    for (id, tag, handler) in inputs {
        let call = Call::parse(id, None, &tag, &handler).unwrap();
        call.perform(&env).await.unwrap();
        queue::destroy(&pool, id).await.unwrap();
    }
    for key in &keys {
        cleared(key).await;
    }
    for table in [
        "course_account_associations",
        "user_account_associations",
        "assignments",
        "assignment_overrides",
        "assignment_groups",
        "versions",
        "submissions",
        "users",
        "enrollments",
        "enrollment_states",
        "scores",
        "groups",
        "group_memberships",
        "calendar_events",
        "delayed_jobs",
    ] {
        let row = match table {
            "course_account_associations" | "versions" => "(to_jsonb(t) - 'id')",
            _ => "to_jsonb(t)",
        };
        let actual: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT {row}::text FROM public.{table} t ORDER BY 1"
        ))
        .fetch_all(&pool)
        .await
        .unwrap();
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        assert_eq!(actual, expected, "{table}");
    }
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/pace.rb"]
async fn paces_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_PACE_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let (id, tag, handler): (i64, String, String) = serde_json::from_str(field("INPUT ")).unwrap();
    let course: i64 = field("COURSE ").parse().unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let state = test_app(&pool);
    let env = Env {
        pool: &pool,
        flags: &state.flags,
        local: true,
        now: &|| "2026-04-02T00:00:00".parse().unwrap(),
    };
    let call = Call::parse(id, None, &tag, &handler).unwrap();
    call.perform(&env).await.unwrap();
    let rows: Vec<(i64, i64, i64, String, String, String)> = sqlx::query_as(
        "SELECT c.id, p.id, j.id, to_jsonb(c)::text, to_jsonb(p)::text, to_jsonb(j)::text
         FROM public.course_paces c JOIN public.progresses p ON p.context_type='CoursePace'
         AND p.context_id=c.id JOIN public.delayed_jobs j ON p.delayed_job_id=j.id::text
         WHERE c.course_id=$1 ORDER BY c.id",
    )
    .bind(course)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    let mut lines = log
        .lines()
        .filter(|line| line.starts_with("PACE ") || line.starts_with("ROW "));
    for (pace, progress, job, c, p, j) in rows {
        let [old_c, old_p, old_j]: [i64; 3] =
            serde_json::from_str(lines.next().unwrap().strip_prefix("PACE ").unwrap()).unwrap();
        let mut next = || {
            serde_json::from_str::<serde_json::Value>(
                lines.next().unwrap().strip_prefix("ROW ").unwrap(),
            )
            .unwrap()
        };
        let mut expected = [next(), next(), next()];
        // Sequence values advanced during the Rails run. Remap each
        // reference, including both YAML references to the progress.
        expected[0]["id"] = pace.into();
        expected[1]["id"] = progress.into();
        expected[1]["context_id"] = pace.into();
        assert_eq!(expected[1]["delayed_job_id"], old_j.to_string());
        expected[1]["delayed_job_id"] = job.to_string().into();
        expected[2]["id"] = job.into();
        expected[2]["handler"] = expected[2]["handler"]
            .as_str()
            .unwrap()
            .replace(
                &format!("CoursePace {old_c}"),
                &format!("CoursePace {pace}"),
            )
            .replace(
                &format!("Progress {old_p}"),
                &format!("Progress {progress}"),
            )
            .into();
        expected[2]["singleton"] = expected[2]["singleton"]
            .as_str()
            .unwrap()
            .replace(&format!(":{old_c}"), &format!(":{pace}"))
            .into();
        assert_eq!(
            [c, p, j].map(|s| serde_json::from_str::<serde_json::Value>(&s).unwrap()),
            expected
        );
    }
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/homeroom.rb"]
async fn homeroom_matches_rails() {
    use canvas_jobs::progress::{self, Event};
    let log = std::fs::read_to_string(std::env::var("CANVAS_HOMEROOM_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let (id, tag, handler): (i64, String, String) = serde_json::from_str(field("INPUT ")).unwrap();
    let course: i64 = field("COURSE ").parse().unwrap();
    let [student, teacher]: [i64; 2] = serde_json::from_str(field("USERS ")).unwrap();
    let pid: i64 = field("PROGRESS ").parse().unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let app = test_app(&pool);
    let env = Env {
        pool: &pool,
        flags: &app.flags,
        local: true,
        now: &|| "2026-04-02T00:00:00".parse().unwrap(),
    };
    let mut conn = pool.acquire().await.unwrap();
    progress::fire(&mut conn, pid, Event::Start, env.now())
        .await
        .unwrap();
    let call = Call::parse(id, None, &tag, &handler).unwrap();
    call.perform(&env).await.unwrap();
    let enrollment =
        format!("enrollment_id IN (SELECT id FROM public.enrollments WHERE course_id = {course})");
    let mut new_id = None;
    for (table, condition) in [
        ("enrollments", format!("course_id = {course}")),
        ("enrollment_states", enrollment.clone()),
        ("users", format!("id IN ({student}, {teacher})")),
        (
            "user_account_associations",
            format!("user_id IN ({student}, {teacher})"),
        ),
        (
            "favorites",
            format!("context_type = 'Course' AND context_id = {course}"),
        ),
        ("progresses", format!("id = {pid}")),
        ("scores", enrollment),
        ("messages", "true".to_string()),
        ("delayed_jobs", format!("id > {id}")),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(t)::text FROM public.{table} t WHERE {condition} ORDER BY 1"
        ))
        .fetch_all(&pool)
        .await
        .unwrap();
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        assert_eq!(rows.len(), expected.len(), "{table}");
        for (row, exp) in rows.into_iter().zip(expected) {
            let actual: serde_json::Value = serde_json::from_str(&row).unwrap();
            let mut expected: serde_json::Value = serde_json::from_str(&exp).unwrap();
            if table == "enrollments" && actual["user_id"] == student {
                assert_eq!(
                    actual["uuid"].as_str().unwrap().len(),
                    expected["uuid"].as_str().unwrap().len()
                );
                new_id = Some((expected["id"].clone(), actual["id"].clone()));
                expected["id"] = actual["id"].clone();
                expected["uuid"] = actual["uuid"].clone();
            } else if let Some((old, new)) = &new_id
                && &expected["enrollment_id"] == old
            {
                expected["enrollment_id"] = new.clone();
            }
            assert_eq!(actual, expected, "{table}");
        }
    }
    assert!(new_id.is_some());
}
