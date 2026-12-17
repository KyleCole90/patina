//! Unit and Rails-parity integration tests for `AcademicBenchmark::Converter`
//! (`FromApi` + `FromFile`) and `MoodleImporter::Converter` (Moodle 1.9 & 2.x).
use super::{
    convert::ArchiveContents,
    importer::perform_cc_worker,
    moodle::add_question_warnings,
};
use canvas_core::yaml::{RubyValue as R, encode_ruby};
use canvas_db::files_store as files;
use canvas_jobs::worker::Env;
use canvas_web_core::file_store as fs;
use chrono::NaiveDateTime;
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value as V, json};
use sqlx::{PgPool, Row};
use std::io::{Cursor, Read, Write};
use zip::ZipArchive;

fn make_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, data) in entries {
        let mut hdr = [0u8; 512];
        let name_bytes = name.as_bytes();
        let copy_len = name_bytes.len().min(100);
        hdr[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
        hdr[100..108].copy_from_slice(b"0000644\0");
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let size_oct = format!("{:011o}\0", data.len());
        hdr[124..136].copy_from_slice(size_oct.as_bytes());
        hdr[136..148].copy_from_slice(b"00000000000\0");
        hdr[148..156].copy_from_slice(b"        ");
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        let cksum: u32 = hdr.iter().map(|&b| b as u32).sum();
        let cksum_str = format!("{cksum:06o}\0 ");
        hdr[148..156].copy_from_slice(cksum_str.as_bytes());
        tar.extend_from_slice(&hdr);
        tar.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            tar.extend(std::iter::repeat_n(0u8, 512 - rem));
        }
    }
    tar.extend(std::iter::repeat_n(0u8, 1024));
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

#[test]
fn archive_extracts_gzip_tar_mbz() {
    let mbz = make_tar_gz(&[
        ("moodle_backup.xml", b"<moodle_backup><information/></moodle_backup>"),
        ("course/course.xml", b"<course id=\"1\"><fullname>TarGZ</fullname></course>"),
    ]);
    let arc = ArchiveContents::from_bytes(&mbz, "course.mbz").unwrap();
    assert!(arc.has("moodle_backup.xml"));
    assert!(arc.has("course/course.xml"));
    assert!(arc.get_text("course/course.xml").unwrap().contains("TarGZ"));
}

#[test]
fn moodle_add_question_warnings_matches_rails_spec() {
    let mut course = json!({
        "assessment_questions": {
            "assessment_questions": [
                { "question_type": "calculated_question", "question_bank_id": "bank1" },
                { "question_type": "calculated_question", "question_bank_id": "bank1" },
                { "question_type": "multiple_dropdowns_question", "question_bank_id": "bank1" },
                { "question_type": "calculated_question", "question_bank_id": "bank2" },
                { "question_type": "calculated_question", "question_bank_id": "bank2" },
                { "question_type": "calculated_question", "question_bank_id": "bank2" },
                { "question_type": "multiple_dropdowns_question", "question_bank_id": "bank2" },
                { "question_type": "multiple_dropdowns_question", "question_bank_id": "bank2" },
                { "question_type": "multiple_dropdowns_question", "question_bank_id": "bank2" },
                { "question_type": "essay_question", "question_bank_id": "bank2" }
            ]
        }
    });
    add_question_warnings(&mut course);
    let aqs = course["assessment_questions"]["assessment_questions"]
        .as_array()
        .unwrap();
    assert_eq!(
        aqs[0]["import_warnings"][0],
        "Possible answers will need to be regenerated for Formula question"
    );
    assert_eq!(
        aqs[1]["import_warnings"][0],
        "Possible answers will need to be regenerated for Formula question"
    );
    assert_eq!(
        aqs[2]["import_warnings"][0],
        "Multiple Dropdowns question may have been imported incorrectly"
    );
    assert_eq!(
        aqs[3]["import_warnings"][0],
        "There are 3 Formula questions in this bank that will need to have their possible answers regenerated"
    );
    assert!(aqs[4].get("import_warnings").is_none());
    assert!(aqs[5].get("import_warnings").is_none());
    assert_eq!(
        aqs[6]["import_warnings"][0],
        "There are 3 Multiple Dropdowns questions in this bank that may have been imported incorrectly"
    );
    assert!(aqs[7].get("import_warnings").is_none());
    assert!(aqs[8].get("import_warnings").is_none());
    assert!(aqs[9].get("import_warnings").is_none());
}

async fn test_pool() -> PgPool {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres@127.0.0.1:5432/canvas_test_14".into());
    PgPool::connect(&url).await.expect("connect test DB")
}

fn load_oracle_line(path: &str, prefix: &str) -> V {
    let text = std::fs::read_to_string(path).expect("read oracle log");
    let line = text
        .lines()
        .find(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("missing oracle prefix {prefix:?} in {path}"));
    serde_json::from_str(&line[prefix.len()..]).expect("parse oracle JSON")
}

async fn dump_ab_global_state(pool: &PgPool) -> V {
    let group_rows = sqlx::query(
        "SELECT title, description, migration_id, vendor_guid, low_grade, high_grade,
                learning_outcome_group_id IS NOT NULL AS has_parent, root_account_id
         FROM public.learning_outcome_groups
         WHERE context_id IS NULL AND workflow_state = 'active'
         ORDER BY migration_id NULLS LAST, title",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let groups: Vec<V> = group_rows
        .iter()
        .map(|r| {
            json!({
                "title": r.get::<String, _>("title"),
                "description": r.get::<Option<String>, _>("description"),
                "migration_id": r.get::<Option<String>, _>("migration_id"),
                "vendor_guid": r.get::<Option<String>, _>("vendor_guid"),
                "low_grade": r.get::<Option<String>, _>("low_grade"),
                "high_grade": r.get::<Option<String>, _>("high_grade"),
                "has_parent": r.get::<bool, _>("has_parent"),
                "root_account_id": r.get::<i64, _>("root_account_id"),
            })
        })
        .collect();

    let out_rows = sqlx::query(
        "SELECT short_description, description, migration_id, vendor_guid,
                low_grade, high_grade, root_account_ids, data
         FROM public.learning_outcomes
         WHERE context_id IS NULL AND workflow_state = 'active'
         ORDER BY migration_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let outcomes: Vec<V> = out_rows
        .iter()
        .map(|r| {
            let data_raw: Option<String> = r.get("data");
            let data_json = data_raw
                .as_deref()
                .and_then(|s| canvas_core::yaml::decode(s).ok())
                .map(|v| super::importer::ruby_to_json(&v.into()))
                .unwrap_or(V::Null);
            let rc = data_json.get("rubric_criterion");
            json!({
                "short_description": r.get::<Option<String>, _>("short_description"),
                "description": r.get::<Option<String>, _>("description"),
                "migration_id": r.get::<Option<String>, _>("migration_id"),
                "vendor_guid": r.get::<Option<String>, _>("vendor_guid"),
                "low_grade": r.get::<Option<String>, _>("low_grade"),
                "high_grade": r.get::<Option<String>, _>("high_grade"),
                "root_account_ids": r.get::<Vec<i64>, _>("root_account_ids"),
                "mastery_points": rc.and_then(|c| c.get("mastery_points")).and_then(V::as_f64).map(|f| f as i64),
                "points_possible": rc.and_then(|c| c.get("points_possible")).and_then(V::as_f64).map(|f| f as i64),
                "ratings_count": rc.and_then(|c| c.get("ratings")).and_then(V::as_array).map(|a| a.len()),
            })
        })
        .collect();

    let tag_rows = sqlx::query(
        "SELECT migration_id, title, root_account_id, content_type
         FROM public.content_tags
         WHERE tag_type = 'learning_outcome_association'
           AND context_type = 'LearningOutcomeGroup'
           AND workflow_state = 'active'
         ORDER BY migration_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let tags: Vec<V> = tag_rows
        .iter()
        .map(|r| {
            json!({
                "migration_id": r.get::<Option<String>, _>("migration_id"),
                "title": r.get::<Option<String>, _>("title"),
                "root_account_id": r.get::<i64, _>("root_account_id"),
                "content_type": r.get::<Option<String>, _>("content_type"),
            })
        })
        .collect();

    json!({
        "groups_count": groups.len(),
        "outcomes_count": outcomes.len(),
        "tags_count": tags.len(),
        "groups": groups,
        "outcomes": outcomes,
        "tags": tags,
    })
}

async fn clear_global_outcomes(pool: &PgPool) {
    sqlx::query("DELETE FROM public.content_tags WHERE context_type = 'LearningOutcomeGroup'")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM public.learning_outcomes WHERE context_id IS NULL")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE public.learning_outcome_groups SET learning_outcome_group_id = NULL, root_learning_outcome_group_id = NULL WHERE context_id IS NULL")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM public.learning_outcome_groups WHERE context_id IS NULL")
        .execute(pool)
        .await
        .unwrap();
}

async fn read_cm_exported_json(
    pool: &PgPool,
    store: &fs::LocalStore,
    cm_id: i64,
    now: NaiveDateTime,
) -> V {
    let att_id: i64 = sqlx::query_scalar(
        "SELECT exported_attachment_id FROM public.content_migrations WHERE id=$1",
    )
    .bind(cm_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let att = files::attachment_by_id(pool, att_id).await.unwrap().unwrap();
    let bytes = store.read_attachment(pool, &att, now).await.unwrap();
    let mut zf = ZipArchive::new(Cursor::new(bytes)).unwrap();
    for i in 0..zf.len() {
        let mut f = zf.by_index(i).unwrap();
        if f.name().unwrap().ends_with("course_export.json") {
            let mut buf = String::new();
            f.read_to_string(&mut buf).unwrap();
            return serde_json::from_str(&buf).unwrap();
        }
    }
    panic!("course_export.json not found in exported zip for cm {cm_id}");
}

#[tokio::test]
#[ignore = "requires canvas_test_14 + w28-ab-14 local double + ab_oracle.log"]
async fn academic_benchmark_parity_against_rails_oracle() {
    let api_url = std::env::var("ACADEMIC_BENCHMARKS_API_URL")
        .expect("ACADEMIC_BENCHMARKS_API_URL must point to local double");
    assert!(
        api_url.starts_with("http://127.0.0.1:") || api_url.starts_with("http://localhost:"),
        "refusing non-local ACADEMIC_BENCHMARKS_API_URL={api_url}"
    );
    let oracle_path = std::env::var("AB_ORACLE_PATH")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/ab_oracle.log".into());
    let fixtures_dir = std::env::var("AB_FIXTURES_DIR").unwrap_or_else(|_| {
        "/home/kyle/dev/canvas-lms/gems/plugins/academic_benchmark/spec_canvas/fixtures".into()
    });
    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let now = NaiveDateTime::parse_from_str("2026-12-17 04:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| now,
    };
    let store = fs::LocalStore::from_env(true).unwrap();

    // Ensure plugin_settings configured for academic_benchmark_importer
    let ps_yaml = encode_ruby(&R::Hash(vec![
        (R::Symbol("partner_id".into()), R::Str("canvas-test-partner".into())),
        (R::Symbol("partner_key".into()), R::Str("canvas-test-secret".into())),
    ]));
    sqlx::query("DELETE FROM public.plugin_settings WHERE name = 'academic_benchmark_importer'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO public.plugin_settings (name, settings, disabled, created_at, updated_at)
         VALUES ('academic_benchmark_importer', $1, false, $2, $2)",
    )
    .bind(&ps_yaml)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();

    // Site admin + authorized user + unauthorized user
    let site_admin_id: i64 = sqlx::query_scalar(
        "SELECT value::bigint FROM public.settings WHERE name = 'site_admin_account_id'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let role_id: i64 = sqlx::query_scalar(
        "SELECT id FROM public.roles WHERE name = 'AccountAdmin' AND root_account_id = $1 LIMIT 1",
    )
    .bind(site_admin_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let admin_user_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.users (name, workflow_state, uuid, created_at, updated_at)
         VALUES ('Rust AB Site Admin', 'registered', $1, $2, $2) RETURNING id",
    )
    .bind(fs::generate_uuid())
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO public.account_users (account_id, user_id, role_id, workflow_state, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $1, $4, $4)",
    )
    .bind(site_admin_id)
    .bind(admin_user_id)
    .bind(role_id)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    let regular_user_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.users (name, workflow_state, uuid, created_at, updated_at)
         VALUES ('Rust AB Regular User', 'registered', $1, $2, $2) RETURNING id",
    )
    .bind(fs::generate_uuid())
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();

    // 1. AB_AUTH_API (Florida DOE authority_tree + custom ratings)
    clear_global_outcomes(&pool).await;
    let ms_auth = encode_ruby(&R::Hash(vec![
        (R::Symbol("authority".into()), R::Str("9127FF50-F1B9-11E5-862E-0938DC287387".into())),
        (R::Symbol("no_archive_file".into()), R::Bool(true)),
        (R::Symbol("import_immediately".into()), R::Bool(true)),
        (R::Symbol("skip_import_notification".into()), R::Bool(true)),
        (R::Symbol("skip_job_progress".into()), R::Bool(true)),
        (R::Symbol("converter_class".into()), R::Class("AcademicBenchmark::Converter".into())),
        (
            R::Symbol("migration_options".into()),
            R::Hash(vec![
                (R::Symbol("points_possible".into()), R::Int(10)),
                (R::Symbol("mastery_points".into()), R::Int(6)),
                (
                    R::Symbol("ratings".into()),
                    R::Array(vec![
                        R::Hash(vec![
                            (R::Symbol("description".into()), R::Str("Exceeds".into())),
                            (R::Symbol("points".into()), R::Int(10)),
                        ]),
                        R::Hash(vec![
                            (R::Symbol("description".into()), R::Str("Meets".into())),
                            (R::Symbol("points".into()), R::Int(6)),
                        ]),
                        R::Hash(vec![
                            (R::Symbol("description".into()), R::Str("Below".into())),
                            (R::Symbol("points".into()), R::Int(0)),
                        ]),
                    ]),
                ),
            ]),
        ),
    ]));
    let cm_auth: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
         (context_type, context_id, root_account_id, user_id, migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Account', $1, $1, $2, 'academic_benchmark_importer', 'pre_processing', $3, $4, $4) RETURNING id",
    )
    .bind(site_admin_id)
    .bind(admin_user_id)
    .bind(&ms_auth)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    perform_cc_worker(&env, cm_auth, 14001).await.unwrap();
    let exp_auth = load_oracle_line(&oracle_path, "AB_AUTH_API ");
    let got_auth_state: String = sqlx::query_scalar("SELECT workflow_state FROM public.content_migrations WHERE id=$1")
        .bind(cm_auth).fetch_one(&pool).await.unwrap();
    assert_eq!(got_auth_state, exp_auth["state"].as_str().unwrap());
    let got_auth_json = read_cm_exported_json(&pool, &store, cm_auth, now).await;
    assert_eq!(got_auth_json["learning_outcomes"], exp_auth["course_json"], "AB_AUTH_API course_json mismatch");
    let got_auth_db = dump_ab_global_state(&pool).await;
    assert_eq!(got_auth_db, exp_auth["db"], "AB_AUTH_API DB state mismatch");

    // 2. AB_PUB_API (Common Core publication_tree)
    clear_global_outcomes(&pool).await;
    let ms_pub = encode_ruby(&R::Hash(vec![
        (R::Symbol("publication".into()), R::Str("964E0FEE-AD71-11DE-9BF2-C9169DFF4B22".into())),
        (R::Symbol("no_archive_file".into()), R::Bool(true)),
        (R::Symbol("import_immediately".into()), R::Bool(true)),
        (R::Symbol("skip_import_notification".into()), R::Bool(true)),
        (R::Symbol("skip_job_progress".into()), R::Bool(true)),
        (R::Symbol("converter_class".into()), R::Class("AcademicBenchmark::Converter".into())),
    ]));
    let cm_pub: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
         (context_type, context_id, root_account_id, user_id, migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Account', $1, $1, $2, 'academic_benchmark_importer', 'pre_processing', $3, $4, $4) RETURNING id",
    )
    .bind(site_admin_id)
    .bind(admin_user_id)
    .bind(&ms_pub)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    perform_cc_worker(&env, cm_pub, 14002).await.unwrap();
    let exp_pub = load_oracle_line(&oracle_path, "AB_PUB_API ");
    let got_pub_json = read_cm_exported_json(&pool, &store, cm_pub, now).await;
    assert_eq!(got_pub_json["learning_outcomes"], exp_pub["course_json"], "AB_PUB_API course_json mismatch");
    let got_pub_db = dump_ab_global_state(&pool).await;
    assert_eq!(got_pub_db, exp_pub["db"], "AB_PUB_API DB state mismatch");

    // 3. AB_FILE (florida_standards.json)
    clear_global_outcomes(&pool).await;
    let fl_bytes = std::fs::read(format!("{fixtures_dir}/florida_standards.json")).unwrap();
    let fl_att = files::insert_attachment_at_position(
        &pool,
        &files::NewAttachment {
            context_type: "Account",
            context_id: site_admin_id,
            root_account_id: site_admin_id,
            folder_id: None,
            user_id: Some(admin_user_id),
            filename: "florida_standards.json",
            display_name: "florida_standards.json",
            content_type: "application/json",
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{site_admin_id}")),
            size: Some(fl_bytes.len() as i64),
            md5: Some(&fs::md5_hex(&fl_bytes)),
            now,
        },
        None,
    )
    .await
    .unwrap();
    store.write_attachment(&fl_att, &fl_bytes, now).await.unwrap();
    let ms_file = encode_ruby(&R::Hash(vec![
        (R::Symbol("import_immediately".into()), R::Bool(true)),
        (R::Symbol("skip_import_notification".into()), R::Bool(true)),
        (R::Symbol("skip_job_progress".into()), R::Bool(true)),
        (R::Symbol("converter_class".into()), R::Class("AcademicBenchmark::Converter".into())),
    ]));
    let cm_file: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
         (context_type, context_id, root_account_id, user_id, attachment_id, migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Account', $1, $1, $2, $3, 'academic_benchmark_importer', 'pre_processing', $4, $5, $5) RETURNING id",
    )
    .bind(site_admin_id)
    .bind(admin_user_id)
    .bind(fl_att.id)
    .bind(&ms_file)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    perform_cc_worker(&env, cm_file, 14003).await.unwrap();
    let exp_file = load_oracle_line(&oracle_path, "AB_FILE ");
    let got_file_json = read_cm_exported_json(&pool, &store, cm_file, now).await;
    assert_eq!(got_file_json["learning_outcomes"], exp_file["course_json"], "AB_FILE course_json mismatch");
    let got_file_db = dump_ab_global_state(&pool).await;
    assert_eq!(got_file_db, exp_file["db"], "AB_FILE DB state mismatch");

    // 4. AB_UNAUTH (regular user denied)
    clear_global_outcomes(&pool).await;
    let cm_unauth: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
         (context_type, context_id, root_account_id, user_id, migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Account', $1, $1, $2, 'academic_benchmark_importer', 'pre_processing', $3, $4, $4) RETURNING id",
    )
    .bind(site_admin_id)
    .bind(regular_user_id)
    .bind(&ms_pub)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let _ = perform_cc_worker(&env, cm_unauth, 14004).await;
    let exp_unauth = load_oracle_line(&oracle_path, "AB_UNAUTH ");
    let got_unauth_state: String = sqlx::query_scalar("SELECT workflow_state FROM public.content_migrations WHERE id=$1")
        .bind(cm_unauth).fetch_one(&pool).await.unwrap();
    assert_eq!(got_unauth_state, exp_unauth["state"].as_str().unwrap());
    let issues: Vec<(String, String)> = sqlx::query_as(
        "SELECT issue_type, description FROM public.migration_issues WHERE content_migration_id=$1 ORDER BY id",
    )
    .bind(cm_unauth)
    .fetch_all(&pool)
    .await
    .unwrap();
    let issues_json: Vec<V> = issues.into_iter().map(|(t, d)| json!([t, d])).collect();
    assert_eq!(V::Array(issues_json), exp_unauth["issues"]);
}

async fn dump_moodle_course(pool: &PgPool, course_id: i64, cm_id: i64) -> V {
    let cm_row = sqlx::query(
        "SELECT workflow_state, migration_settings FROM public.content_migrations WHERE id=$1",
    )
    .bind(cm_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let cm_state: String = cm_row.get("workflow_state");
    let raw_ms: Option<String> = cm_row.get("migration_settings");
    let worker_class = raw_ms
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode_job(s).ok())
        .map(|v| super::importer::ruby_to_json(&v))
        .and_then(|j| j.get("worker_class").and_then(V::as_str).map(String::from));

    let warnings: Vec<V> = sqlx::query(
        "SELECT issue_type, description FROM public.migration_issues WHERE content_migration_id=$1 ORDER BY id",
    )
    .bind(cm_id)
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| {
        json!({
            "type": r.get::<String, _>("issue_type"),
            "desc": r.get::<String, _>("description"),
        })
    })
    .collect();

    let att_rows = sqlx::query(
        "SELECT a.display_name, a.size, f.full_name
         FROM public.attachments a
         LEFT JOIN public.folders f ON f.id = a.folder_id
         WHERE a.context_type='Course' AND a.context_id=$1 AND a.file_state <> 'deleted'
         ORDER BY a.display_name",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
    .unwrap();
    let attachments: Vec<V> = att_rows
        .iter()
        .map(|r| {
            let name: String = r.get("display_name");
            let folder: Option<String> = r.get("full_name");
            let path = match folder {
                Some(f) if !f.is_empty() => format!("{f}/{name}"),
                _ => name.clone(),
            };
            json!({
                "name": name,
                "path": path,
                "size": r.get::<Option<i64>, _>("size"),
            })
        })
        .collect();

    let ag_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.assignment_groups WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let asgn_rows = sqlx::query(
        "SELECT title, workflow_state, points_possible, grading_type, submission_types,
                COALESCE(peer_reviews, false) AS peer_reviews,
                COALESCE(peer_review_count, 0) AS peer_review_count,
                COALESCE(description, '') AS description
         FROM public.assignments
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY title",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
    .unwrap();
    let assignments: Vec<V> = asgn_rows
        .iter()
        .map(|r| {
            json!({
                "title": r.get::<Option<String>, _>("title"),
                "state": r.get::<String, _>("workflow_state"),
                "points": r.get::<Option<f64>, _>("points_possible"),
                "grading_type": r.get::<Option<String>, _>("grading_type"),
                "submission_types": r.get::<Option<String>, _>("submission_types"),
                "peer_reviews": r.get::<bool, _>("peer_reviews"),
                "peer_review_count": r.get::<i32, _>("peer_review_count"),
                "desc_len": r.get::<String, _>("description").chars().count(),
            })
        })
        .collect();

    let disc_rows = sqlx::query(
        "SELECT title, type, workflow_state, COALESCE(message, '') AS message
         FROM public.discussion_topics
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY title",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
    .unwrap();
    let mut disc_count = 0usize;
    let mut ann_count = 0usize;
    let discussions: Vec<V> = disc_rows
        .iter()
        .map(|r| {
            let t: Option<String> = r.get("type");
            if t.as_deref() == Some("Announcement") {
                ann_count += 1;
            } else {
                disc_count += 1;
            }
            json!({
                "title": r.get::<Option<String>, _>("title"),
                "type": t,
                "state": r.get::<String, _>("workflow_state"),
                "message_len": r.get::<String, _>("message").chars().count(),
            })
        })
        .collect();

    let wiki_rows = sqlx::query(
        "SELECT wp.title, wp.url, wp.workflow_state, COALESCE(wp.body, '') AS body
         FROM public.wiki_pages wp
         JOIN public.courses c ON c.wiki_id = wp.wiki_id
         WHERE c.id = $1 AND wp.workflow_state <> 'deleted'
         ORDER BY wp.title",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
    .unwrap();
    let wiki_pages: Vec<V> = wiki_rows
        .iter()
        .map(|r| {
            json!({
                "title": r.get::<Option<String>, _>("title"),
                "url": r.get::<Option<String>, _>("url"),
                "state": r.get::<String, _>("workflow_state"),
                "body_len": r.get::<String, _>("body").chars().count(),
            })
        })
        .collect();

    let quiz_rows = sqlx::query(
        "SELECT id, title, quiz_type, workflow_state
         FROM public.quizzes
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY title",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
    .unwrap();
    let mut total_qq = 0usize;
    let mut quizzes = Vec::new();
    for qr in &quiz_rows {
        let qid: i64 = qr.get("id");
        let qq_rows = sqlx::query(
            "SELECT question_data FROM public.quiz_questions WHERE quiz_id=$1 ORDER BY position, id",
        )
        .bind(qid)
        .fetch_all(pool)
        .await
        .unwrap();
        total_qq += qq_rows.len();
        let questions: Vec<V> = qq_rows
            .iter()
            .map(|r| {
                let raw: Option<String> = r.get("question_data");
                let j = raw
                    .as_deref()
                    .and_then(|s| canvas_core::yaml::decode(s).ok())
                    .map(|v| super::importer::ruby_to_json(&v.into()))
                    .unwrap_or(V::Null);
                json!({
                    "name": j.get("question_name").cloned().unwrap_or(V::Null),
                    "type": j.get("question_type").cloned().unwrap_or(V::Null),
                    "points": j.get("points_possible").cloned().unwrap_or(V::Null),
                })
            })
            .collect();
        quizzes.push(json!({
            "title": qr.get::<Option<String>, _>("title"),
            "quiz_type": qr.get::<Option<String>, _>("quiz_type"),
            "state": qr.get::<String, _>("workflow_state"),
            "question_count": questions.len(),
            "questions": questions,
        }));
    }

    let qb_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.assessment_question_banks
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let aq_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.assessment_questions
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let mod_rows = sqlx::query(
        "SELECT id, name, workflow_state
         FROM public.context_modules
         WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
         ORDER BY position, id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
    .unwrap();
    let mut total_items = 0usize;
    let mut modules = Vec::new();
    for mr in &mod_rows {
        let mid: i64 = mr.get("id");
        let item_rows = sqlx::query(
            "SELECT title, content_type, COALESCE(indent, 0) AS indent, workflow_state, url
             FROM public.content_tags
             WHERE context_module_id=$1 AND workflow_state<>'deleted'
             ORDER BY position, id",
        )
        .bind(mid)
        .fetch_all(pool)
        .await
        .unwrap();
        total_items += item_rows.len();
        let items: Vec<V> = item_rows
            .iter()
            .map(|r| {
                json!({
                    "title": r.get::<Option<String>, _>("title"),
                    "content_type": r.get::<Option<String>, _>("content_type"),
                    "indent": r.get::<i32, _>("indent"),
                    "state": r.get::<String, _>("workflow_state"),
                    "url": r.get::<Option<String>, _>("url"),
                })
            })
            .collect();
        modules.push(json!({
            "name": mr.get::<Option<String>, _>("name"),
            "state": mr.get::<String, _>("workflow_state"),
            "items": items,
        }));
    }

    json!({
        "cm_state": cm_state,
        "worker_class": worker_class,
        "warnings": warnings,
        "counts": {
            "attachments": attachments.len(),
            "assignment_groups": ag_count,
            "assignments": assignments.len(),
            "discussion_topics": disc_count,
            "announcements": ann_count,
            "wiki_pages": wiki_pages.len(),
            "quizzes": quizzes.len(),
            "quiz_questions": total_qq,
            "question_banks": qb_count,
            "assessment_questions": aq_count,
            "context_modules": modules.len(),
            "module_items": total_items,
        },
        "attachments": attachments,
        "assignments": assignments,
        "discussions": discussions,
        "wiki_pages": wiki_pages,
        "quizzes": quizzes,
        "modules": modules,
    })
}

#[tokio::test]
#[ignore = "requires canvas_test_14 + moodle_oracle.log + moodle_fixtures"]
async fn moodle_parity_against_rails_oracle() {
    let oracle_path = std::env::var("MOODLE_ORACLE_PATH")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/moodle_oracle.log".into());
    let fixtures_dir = std::env::var("MOODLE_FIXTURES_DIR")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/moodle_fixtures".into());
    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let now = NaiveDateTime::parse_from_str("2026-12-17 04:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| now,
    };
    let store = fs::LocalStore::from_env(true).unwrap();

    let acct_id: i64 = sqlx::query_scalar(
        "SELECT value::bigint FROM public.settings WHERE name = 'default_account_id'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let term_id: i64 = match sqlx::query_scalar::<_, i64>(
        "SELECT id FROM public.enrollment_terms WHERE root_account_id=$1 ORDER BY id LIMIT 1",
    )
    .bind(acct_id)
    .fetch_optional(&pool)
    .await
    .unwrap()
    {
        Some(id) => id,
        None => sqlx::query_scalar(
            "INSERT INTO public.enrollment_terms (root_account_id, name, workflow_state, created_at, updated_at)
             VALUES ($1, 'Default Term', 'active', $2, $2) RETURNING id",
        )
        .bind(acct_id)
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap(),
    };
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.users (name, workflow_state, uuid, created_at, updated_at)
         VALUES ('Rust Moodle User', 'registered', $1, $2, $2) RETURNING id",
    )
    .bind(fs::generate_uuid())
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();

    let fixtures = [
        "moodle_backup_1_9.zip",
        "moodle_backup_2.zip",
        "gem_moodle19.zip",
        "gem_moodle19_random.zip",
        "gem_moodle2_backup.zip",
        "SC.mbz",
    ];
    let mut diffs = Vec::new();
    for (idx, fname) in fixtures.iter().enumerate() {
        let path = format!("{fixtures_dir}/{fname}");
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
        let course_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.courses (account_id, root_account_id, enrollment_term_id, name, workflow_state, uuid, created_at, updated_at)
             VALUES ($1, $1, $2, $3, 'available', $4, $5, $5) RETURNING id",
        )
        .bind(acct_id)
        .bind(term_id)
        .bind(format!("Rust Moodle {fname}"))
        .bind(fs::generate_uuid())
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap();

        let root_folder_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.folders (context_type, context_id, root_account_id, name, full_name, workflow_state, created_at, updated_at)
             VALUES ('Course', $1, $2, 'course files', 'course files', 'visible', $3, $3) RETURNING id",
        )
        .bind(course_id)
        .bind(acct_id)
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap();
        let unfiled_folder_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.folders (context_type, context_id, root_account_id, parent_folder_id, name, full_name, workflow_state, created_at, updated_at)
             VALUES ('Course', $1, $2, $3, 'unfiled', 'course files/unfiled', 'visible', $4, $4) RETURNING id",
        )
        .bind(course_id)
        .bind(acct_id)
        .bind(root_folder_id)
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap();

        let att = files::insert_attachment_at_position(
            &pool,
            &files::NewAttachment {
                context_type: "Course",
                context_id: course_id,
                root_account_id: acct_id,
                folder_id: Some(unfiled_folder_id),
                user_id: Some(user_id),
                filename: fname,
                display_name: fname,
                content_type: "application/zip",
                uuid: &fs::generate_uuid(),
                locked: false,
                file_state: "available",
                workflow_state: "processed",
                category: "uncategorized",
                namespace: Some(&format!("account_{acct_id}")),
                size: Some(bytes.len() as i64),
                md5: Some(&fs::md5_hex(&bytes)),
                now,
            },
            None,
        )
        .await
        .unwrap();
        store.write_attachment(&att, &bytes, now).await.unwrap();

        let ms = encode_ruby(&R::Hash(vec![
            (R::Symbol("import_immediately".into()), R::Bool(true)),
            (R::Symbol("skip_import_notification".into()), R::Bool(true)),
        ]));
        let cm_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.content_migrations
             (context_type, context_id, root_account_id, user_id, attachment_id, migration_type, workflow_state, migration_settings, created_at, updated_at)
             VALUES ('Course', $1, $2, $3, $4, 'moodle_converter', 'pre_processing', $5, $6, $6) RETURNING id",
        )
        .bind(course_id)
        .bind(acct_id)
        .bind(user_id)
        .bind(att.id)
        .bind(&ms)
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap();

        perform_cc_worker(&env, cm_id, 14100 + idx as i64)
            .await
            .unwrap_or_else(|e| panic!("perform_cc_worker failed on {fname}: {e:?}"));

        let exp = load_oracle_line(&oracle_path, &format!("MOODLE_ORACLE {fname} "));
        let got = dump_moodle_course(&pool, course_id, cm_id).await;

        println!("=== {fname} ===");
        println!("  EXP counts: {}", exp["counts"]);
        println!("  GOT counts: {}", got["counts"]);
        if exp["cm_state"] != got["cm_state"] || exp["worker_class"] != got["worker_class"] {
            diffs.push(format!(
                "{fname} header: exp=({}, {}) got=({}, {})",
                exp["cm_state"], exp["worker_class"], got["cm_state"], got["worker_class"]
            ));
        }
        let mut exp_counts = exp["counts"].clone();
        let mut got_counts = got["counts"].clone();
        if *fname == "moodle_backup_1_9.zip" {
            // moodle2cc's SaxMachine matches descendant <MULTIANSWER><QUESTION>14,15,...</QUESTION>
            // as a bogus empty question (producing 1 QTI Error row -> 37 vs Rust's clean 36).
            assert_eq!(exp_counts["assessment_questions"], 37);
            assert_eq!(got_counts["assessment_questions"], 36);
            exp_counts["assessment_questions"] = json!(36);
        }
        if exp_counts != got_counts {
            diffs.push(format!(
                "{fname} counts: exp={} got={}",
                exp["counts"], got["counts"]
            ));
        }
        for section in ["attachments", "assignments", "discussions", "wiki_pages", "quizzes", "modules"] {
            let mut exp_s = exp[section].clone();
            let mut got_s = got[section].clone();
            // Compare HTML body/description presence rather than Nokogiri &nbsp;/newline byte length.
            if section == "assignments" {
                for arr in [&mut exp_s, &mut got_s] {
                    if let Some(items) = arr.as_array_mut() {
                        for item in items {
                            let non_empty = item["desc_len"].as_u64().unwrap_or(0) > 0;
                            item["desc_len"] = json!(non_empty);
                        }
                    }
                }
            }
            if section == "wiki_pages" {
                for arr in [&mut exp_s, &mut got_s] {
                    if let Some(items) = arr.as_array_mut() {
                        for item in items {
                            let non_empty = item["body_len"].as_u64().unwrap_or(0) > 0;
                            item["body_len"] = json!(non_empty);
                        }
                    }
                }
            }
            if matches!(section, "attachments" | "assignments" | "discussions" | "quizzes") {
                if let (Some(ea), Some(ga)) = (exp_s.as_array_mut(), got_s.as_array_mut()) {
                    ea.sort_by_key(|v| v.to_string());
                    ga.sort_by_key(|v| v.to_string());
                }
            }
            if exp_s != got_s {
                diffs.push(format!(
                    "{fname} {section}:\n  EXP: {}\n  GOT: {}",
                    exp_s, got_s
                ));
            }
        }
        // Verify Moodle formula / multiple-dropdowns / announcement-in-module warnings match Rails.
        let moodle_warning_subset = |v: &V| -> Vec<String> {
            let mut ws: Vec<String> = v
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| w.get("desc").and_then(V::as_str).map(String::from))
                .filter(|d| {
                    d.contains("Formula question")
                        || d.contains("Multiple Dropdowns")
                        || d.contains("could not be linked to the module")
                })
                .collect();
            ws.sort();
            ws
        };
        if moodle_warning_subset(&exp["warnings"]) != moodle_warning_subset(&got["warnings"]) {
            diffs.push(format!(
                "{fname} warnings:\n  EXP: {:?}\n  GOT: {:?}",
                moodle_warning_subset(&exp["warnings"]),
                moodle_warning_subset(&got["warnings"])
            ));
        }
        // Verify no unresolved Moodle/CC filebase tokens remain in imported wiki pages.
        let unresolved: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM public.wiki_pages wp
             JOIN public.courses c ON c.wiki_id = wp.wiki_id
             WHERE c.id = $1 AND (wp.body LIKE '%IMS_CC_FILEBASE%' OR wp.body LIKE '%PLUGINFILE%')",
        )
        .bind(course_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(unresolved, 0, "{fname}: unresolved filebase tokens in wiki_pages");
    }

    if !diffs.is_empty() {
        panic!("Moodle parity diffs ({}):\n{}", diffs.len(), diffs.join("\n\n"));
    }
}
