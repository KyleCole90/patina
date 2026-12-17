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

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/batch.rb"]
async fn batch_matches_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_BATCH_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let inputs: Vec<(i64, String, String)> = serde_json::from_str(field("INPUT ")).unwrap();
    let courses: Vec<i64> = serde_json::from_str(field("COURSES ")).unwrap();
    let progresses: Vec<i64> = serde_json::from_str(field("PROGRESSES ")).unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let app = test_app(&pool);
    let env = Env {
        pool: &pool,
        flags: &app.flags,
        local: true,
        now: &|| "2026-12-16T18:00:00".parse().unwrap(),
    };
    for (id, tag, handler) in inputs {
        Call::parse(id, None, &tag, &handler)
            .unwrap()
            .perform(&env)
            .await
            .unwrap();
    }
    for (table, key, keys) in [
        ("courses", "id", &courses),
        ("progresses", "id", &progresses),
        ("auditor_course_records", "course_id", &courses),
        ("enrollments", "course_id", &courses),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(t)::text FROM public.{table} t WHERE {key} = ANY($1) ORDER BY 1"
        ))
        .bind(keys)
        .fetch_all(&pool)
        .await
        .unwrap();
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        assert_eq!(rows.len(), expected.len(), "{table}");
        for (row, exp) in rows.into_iter().zip(expected) {
            let actual: serde_json::Value = serde_json::from_str(&row).unwrap();
            let mut expected: serde_json::Value = serde_json::from_str(&exp).unwrap();
            if table == "auditor_course_records" {
                assert_eq!(actual["uuid"].as_str().unwrap().len(), 36);
                expected["uuid"] = actual["uuid"].clone();
                expected["id"] = actual["id"].clone();
            }
            assert_eq!(actual, expected, "{table}");
        }
    }
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/archive.rb or qti.rb"]
async fn archive_matches_rails() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::Value;
    let log = std::fs::read_to_string(std::env::var("CANVAS_ARCHIVE_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let (id, tag, handler): (i64, String, String) = serde_json::from_str(field("INPUT ")).unwrap();
    let course: i64 = field("COURSE ").parse().unwrap();
    let migration: i64 = field("MIGRATION ").parse().unwrap();
    let pool = sqlx::PgPool::connect(&std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let app = test_app(&pool);
    let now: chrono::NaiveDateTime = "2026-04-02T00:00:00".parse().unwrap();
    let store = canvas_web_core::file_store::LocalStore::from_env(true).unwrap();
    let remote = log.lines().find_map(|line| line.strip_prefix("GET "));
    if tag == archive::TAG && remote.is_none() {
        let input: i64 = field("ATTACHMENT ").parse().unwrap();
        let att = canvas_db::files_store::attachment_by_id(&pool, input)
            .await
            .unwrap()
            .unwrap();
        store
            .write_attachment(&att, &STANDARD.decode(field("INPUT_BYTES ")).unwrap(), now)
            .await
            .unwrap();
    }
    let env = Env {
        pool: &pool,
        flags: &app.flags,
        local: true,
        now: &|| "2026-04-02T00:00:00".parse().unwrap(),
    };
    let call = Call::parse(id, None, &tag, &handler).unwrap();
    let result = if let Some(url) = remote {
        archive::perform_with_download(&env, &call, |requested| async move {
            assert_eq!(requested, url);
            Ok(canvas_web_core::canvas_http::HttpResponse {
                status: 200,
                body: STANDARD.decode(field("INPUT_BYTES ")).unwrap(),
            })
        })
        .await
    } else {
        call.perform(&env).await
    };
    assert_eq!(
        result.err().map(|e| e.message),
        log.lines()
            .find_map(|s| s.strip_prefix("FAIL ").map(str::to_owned))
    );
    let mut folders = std::collections::HashMap::new();
    for (table, condition, key) in [
        ("content_migrations", "id=$1", migration),
        (
            "progresses",
            "context_id=$1 AND context_type='ContentMigration'",
            migration,
        ),
        ("folders", "context_id=$1 AND context_type='Course'", course),
        (
            "attachments",
            "context_id=$1 AND context_type='Course'",
            course,
        ),
        ("migration_issues", "content_migration_id=$1", migration),
        ("delayed_jobs", "id>$1", id),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(t)::text FROM public.{table} t WHERE {condition} ORDER BY id"
        ))
        .bind(key)
        .fetch_all(&pool)
        .await
        .unwrap();
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        assert_eq!(rows.len(), expected.len(), "{table}");
        for (row, exp) in rows.into_iter().zip(expected) {
            let actual: Value = serde_json::from_str(&row).unwrap();
            let mut expected: Value = serde_json::from_str(&exp).unwrap();
            if table == "content_migrations" && remote.is_some() {
                let source = actual["attachment_id"].as_i64().unwrap();
                let row: String = sqlx::query_scalar(
                    "SELECT to_jsonb(t)::text FROM public.attachments t WHERE id=$1",
                )
                .bind(source)
                .fetch_one(&pool)
                .await
                .unwrap();
                let attachment: Value = serde_json::from_str(&row).unwrap();
                let mut oracle: Value = serde_json::from_str(field("SOURCE ")).unwrap();
                assert_eq!(oracle["id"], expected["attachment_id"]);
                let source_row = canvas_db::files_store::attachment_by_id(&pool, source)
                    .await
                    .unwrap()
                    .unwrap();
                let key = canvas_web_core::file_store::s3::Bucket::key(&source_row, "attachments");
                let mapped = field("S3_KEY ")
                    .replace(&format!("/{}/", oracle["id"]), &format!("/{source}/"));
                assert_eq!(key, mapped);
                assert_eq!(attachment["uuid"].as_str().unwrap().len(), 40);
                oracle["uuid"] = attachment["uuid"].clone();
                oracle["id"] = actual["attachment_id"].clone();
                assert_eq!(attachment, oracle);
                assert_eq!(
                    store.read_attachment(&pool, &source_row, now).await.unwrap(),
                    STANDARD.decode(field("INPUT_BYTES ")).unwrap()
                );
                expected["attachment_id"] = actual["attachment_id"].clone();
            }
            if table == "folders" {
                folders.insert(expected["id"].as_i64().unwrap(), actual["id"].clone());
                if let Some(parent) = expected["parent_folder_id"].as_i64() {
                    expected["parent_folder_id"] = folders[&parent].clone();
                    expected["id"] = actual["id"].clone();
                }
            }
            if table == "attachments" {
                let att_row = canvas_db::files_store::attachment_by_id(
                    &pool,
                    actual["id"].as_i64().unwrap(),
                )
                .await
                .unwrap()
                .unwrap();
                let bytes = store.read_attachment(&pool, &att_row, now).await.unwrap();
                assert_eq!(
                    bytes,
                    STANDARD
                        .decode(field(&format!(
                            "BYTES {} ",
                            actual["display_name"].as_str().unwrap()
                        )))
                        .unwrap()
                );
                assert_eq!(actual["uuid"].as_str().unwrap().len(), 40);
                expected["uuid"] = actual["uuid"].clone();
                expected["id"] = actual["id"].clone();
                expected["folder_id"] = folders[&expected["folder_id"].as_i64().unwrap()].clone();
            }
            if table == "migration_issues" {
                let report = actual["error_report_id"].as_i64().unwrap();
                let row:String=sqlx::query_scalar("SELECT (to_jsonb(t)-'id'-'data'-'backtrace')::text FROM public.error_reports t WHERE id=$1").bind(report).fetch_one(&pool).await.unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&row).unwrap(),
                    serde_json::from_str::<Value>(field("REPORT ")).unwrap()
                );
                expected["id"] = actual["id"].clone();
                expected["error_report_id"] = actual["error_report_id"].clone();
            }
            assert_eq!(actual, expected, "{table}");
        }
    }
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/horizon.rb"]
async fn horizon_matches_rails() {
    use canvas_jobs::progress::{Event, fire};
    use serde_json::Value;
    let log = std::fs::read_to_string(std::env::var("CANVAS_HORIZON_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let (id, tag, handler): (i64, String, String) = serde_json::from_str(field("INPUT ")).unwrap();
    let [course, assignment, group, topic, pid]: [i64; 5] =
        serde_json::from_str(field("KEYS ")).unwrap();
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
    let call = Call::parse(id, None, &tag, &handler).unwrap();
    fire(
        &mut *pool.acquire().await.unwrap(),
        pid,
        Event::Start,
        env.now(),
    )
    .await
    .unwrap();
    call.perform(&env).await.unwrap();
    fire(
        &mut *pool.acquire().await.unwrap(),
        pid,
        Event::Complete,
        env.now(),
    )
    .await
    .unwrap();
    let row:String=sqlx::query_scalar("SELECT to_jsonb(t)::text FROM public.progresses t WHERE context_type='Course' AND context_id=$1 AND tag='refresh_content_participation_counts' AND id>$2 ORDER BY id DESC LIMIT 1")
        .bind(course).bind(pid).fetch_one(&pool).await.unwrap();
    let actual_refresh: Value = serde_json::from_str(&row).unwrap();
    let mut expected_refresh: Value = serde_json::from_str(field("REFRESH ")).unwrap();
    let old = expected_refresh["id"].as_i64().unwrap();
    let new = actual_refresh["id"].as_i64().unwrap();
    for k in ["id", "delayed_job_id"] {
        expected_refresh[k] = actual_refresh[k].clone();
    }
    assert_eq!(actual_refresh, expected_refresh);
    for (table, key) in [
        ("courses", course),
        ("assignments", assignment),
        ("groups", group),
        ("discussion_topics", topic),
        ("discussion_topic_section_visibilities", topic),
        ("progresses", pid),
        ("delayed_jobs", id),
        ("versions", assignment),
    ] {
        let predicate = match table {
            "discussion_topic_section_visibilities" => "discussion_topic_id=$1",
            "versions" => "versionable_type='Assignment' AND versionable_id=$1 ORDER BY number",
            "delayed_jobs" => "id>$1 ORDER BY id",
            _ => "id=$1",
        };
        let rows: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(t)::text FROM public.{table} t WHERE {predicate}"
        ))
        .bind(key)
        .fetch_all(&pool)
        .await
        .unwrap();
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        assert_eq!(rows.len(), expected.len(), "{table}");
        for (row, exp) in rows.into_iter().zip(expected) {
            let actual: Value = serde_json::from_str(&row).unwrap();
            let mut expected: Value = serde_json::from_str(&exp).unwrap();
            if table == "delayed_jobs" {
                if actual["tag"] == "Course#refresh_content_participation_counts" {
                    assert_eq!(
                        actual_refresh["delayed_job_id"].as_str().unwrap(),
                        actual["id"].to_string()
                    );
                    expected["handler"] = Value::String(
                        expected["handler"]
                            .as_str()
                            .unwrap()
                            .replace(&format!("Progress {old}"), &format!("Progress {new}")),
                    );
                }
                expected["id"] = actual["id"].clone();
            }
            if table == "versions" {
                expected["id"] = actual["id"].clone();
            }
            assert_eq!(actual, expected, "{table}");
        }
    }
}

fn compare_archive(actual: &[u8], expected: &[u8]) {
    use std::io::{Cursor, Read};
    let mut actual = zip::ZipArchive::new(Cursor::new(actual)).unwrap();
    let mut expected = zip::ZipArchive::new(Cursor::new(expected)).unwrap();
    assert_eq!(actual.len(), expected.len());
    for i in 0..expected.len() {
        let mut entry = expected.by_index(i).unwrap();
        let mut left = vec![];
        let mut right = vec![];
        actual
            .by_name(&entry.name().unwrap())
            .unwrap()
            .read_to_end(&mut left)
            .unwrap();
        entry.read_to_end(&mut right).unwrap();
        if entry.name().unwrap().ends_with(".docx") {
            compare_archive(&left, &right);
        } else if left != right {
            let i = left
                .iter()
                .zip(&right)
                .position(|(a, b)| a != b)
                .unwrap_or(left.len().min(right.len()));
            panic!(
                "{} differs at {i}: {:?} vs {:?}",
                entry.name().unwrap(),
                String::from_utf8_lossy(&left[i..left.len().min(i + 90)]),
                String::from_utf8_lossy(&right[i..right.len().min(i + 90)])
            );
        }
    }
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/report.rb"]
async fn report_matches_rails() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use canvas_jobs::progress::{Event, fire};
    use serde_json::Value;
    let log = std::fs::read_to_string(std::env::var("CANVAS_REPORT_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| {
        log.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let (id, tag, handler): (i64, String, String) = serde_json::from_str(field("INPUT ")).unwrap();
    let [report, pid]: [i64; 2] = serde_json::from_str(field("KEYS ")).unwrap();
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
    let call = Call::parse(id, None, &tag, &handler).unwrap();
    fire(
        &mut *pool.acquire().await.unwrap(),
        pid,
        Event::Start,
        env.now(),
    )
    .await
    .unwrap();
    call.perform(&env).await.unwrap();
    fire(
        &mut *pool.acquire().await.unwrap(),
        pid,
        Event::Complete,
        env.now(),
    )
    .await
    .unwrap();
    let mut aid = Value::Null;
    for (table, predicate, key) in [
        (
            "attachments",
            "context_type='CourseReport' AND context_id=$1",
            report,
        ),
        ("course_reports", "id=$1", report),
        ("progresses", "id=$1", pid),
        ("delayed_jobs", "id>$1", id),
    ] {
        let rows: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT to_jsonb(t)::text FROM public.{table} t WHERE {predicate} ORDER BY id"
        ))
        .bind(key)
        .fetch_all(&pool)
        .await
        .unwrap();
        let expected: Vec<String> =
            serde_json::from_str(field(&format!("EXPECT {table} "))).unwrap();
        assert_eq!(rows.len(), expected.len(), "{table}");
        for (row, exp) in rows.into_iter().zip(expected) {
            let actual: Value = serde_json::from_str(&row).unwrap();
            let mut expected: Value = serde_json::from_str(&exp).unwrap();
            if table == "attachments" {
                let store = canvas_web_core::file_store::LocalStore::from_env(true).unwrap();
                aid = actual["id"].clone();
                let bytes = store
                    .read(aid.as_i64().unwrap(), actual["filename"].as_str().unwrap())
                    .unwrap();
                assert_eq!(actual["size"], bytes.len());
                assert_eq!(actual["md5"], canvas_web_core::file_store::md5_hex(&bytes));
                compare_archive(&bytes, &STANDARD.decode(field("BYTES ")).unwrap());
                // Ruby's temporary filename, random UUID, and ZIP container
                // timestamps vary. Compare all decompressed parts above.
                for key in ["id", "uuid", "filename", "size", "md5"] {
                    expected[key] = actual[key].clone();
                }
            }
            if table == "course_reports" {
                expected["attachment_id"] = aid.clone();
            }
            assert_eq!(actual, expected, "{table}");
        }
    }
}

#[tokio::test]
#[ignore = "requires a private slot seeded by scripts/jobs-courses/invitations.rb"]
async fn invitation_and_resend_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_INVITATION_ORACLE").unwrap()).unwrap();
    let field = |prefix: &str| log.lines().find_map(|l| l.strip_prefix(prefix)).unwrap();
    let inputs: Vec<(i64, String, String)> = serde_json::from_str(field("INPUT ")).unwrap();
    let channels: Vec<i64> = serde_json::from_str(field("CHANNELS ")).unwrap();
    assert_eq!(channels.len(), 3);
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
    for (id, tag, handler) in inputs {
        Call::parse(id, None, &tag, &handler)
            .unwrap()
            .perform(&env)
            .await
            .unwrap();
        for table in ["messages", "delayed_messages"] {
            let rows:Vec<String>=sqlx::query_scalar(&format!("SELECT to_jsonb(t)::text FROM public.{table} t WHERE communication_channel_id=ANY($1) ORDER BY communication_channel_id, id"))
                .bind(&channels).fetch_all(&pool).await.unwrap();
            let expected: Vec<String> =
                serde_json::from_str(field(&format!("AFTER {id} {table} "))).unwrap();
            let normalize = |rows: Vec<String>| {
                rows.into_iter()
                    .map(|r| {
                        let mut v: serde_json::Value = serde_json::from_str(&r).unwrap();
                        v.as_object_mut().unwrap().remove("id");
                        v
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(normalize(rows), normalize(expected), "{tag} {table}");
        }
    }
}
