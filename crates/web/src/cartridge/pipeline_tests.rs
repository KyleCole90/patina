//! Unit and Rails-parity integration tests for the content export, conversion,
//! and import job handlers (`ContentExport#export`, `ContentMigration#import_content`,
//! `CourseCopyWorker#perform`, `QtiWorker#perform`, and `CCWorker` converters).
use super::*;
use crate::cartridge::{
    convert::{
        ArchiveContents, ConvertOptions, PackageType, build_exported_data_zip, convert_archive,
        identify_package,
    },
    importer::{perform_cc_worker, perform_qti_worker_enabled},
    links::{DateShiftOptions, ExportLinkContext, ImportLinkResolver},
};
use canvas_core::yaml::{RubyValue as R, encode_ruby};
use canvas_db::files_store as files;
use canvas_web_core::file_store as fs;
use chrono::NaiveDateTime;
use serde_json::{Value as V, json};
use sqlx::{PgPool, Row};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();
        for (name, data) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }
    buf.into_inner()
}

fn read_zip_sizes(bytes: &[u8]) -> BTreeMap<String, usize> {
    let mut za = ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
    let mut out = BTreeMap::new();
    for i in 0..za.len() {
        let mut e = za.by_index(i).unwrap();
        if e.is_dir() {
            continue;
        }
        let mut data = Vec::new();
        e.read_to_end(&mut data).unwrap();
        out.insert(e.name().unwrap().to_string(), data.len());
    }
    out
}

#[test]
fn claimed_pipeline_tags_are_registered() {
    for tag in [
        "ContentExport#export",
        "ContentMigration#import_content",
        "CC::Importer::CCWorker#perform",
        "Canvas::Migration::Worker::CourseCopyWorker#perform",
        "Canvas::Migration::Worker::QtiWorker#perform",
    ] {
        assert!(TAGS.contains(&tag), "expected {tag} in courses::TAGS");
    }
}

#[test]
fn converters_identify_and_convert_all_package_types() {
    // 1. Standard CC 1.3 zip
    let std_manifest = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest identifier="m1" xmlns="http://www.imsglobal.org/xsd/imsccv1p3/imscp_v1p1">
  <metadata>
    <schema>IMS Common Cartridge</schema>
    <schemaversion>1.3.0</schemaversion>
    <lomimscc:lom xmlns:lomimscc="http://ltsc.ieee.org/xsd/imsccv1p3/LOM/manifest">
      <lomimscc:general><lomimscc:title><lomimscc:string>Std CC 1.3</lomimscc:string></lomimscc:title></lomimscc:general>
    </lomimscc:lom>
  </metadata>
  <organizations>
    <organization identifier="org1" structure="rooted-hierarchy">
      <item identifier="root">
        <item identifier="mod1">
          <title>Module One</title>
          <item identifier="it1" identifierref="r_page"><title>Intro Page</title></item>
        </item>
      </item>
    </organization>
  </organizations>
  <resources>
    <resource identifier="r_page" type="webcontent" href="intro.html">
      <file href="intro.html"/>
    </resource>
  </resources>
</manifest>"#;
    let std_zip = make_zip(&[
        ("imsmanifest.xml", std_manifest.as_bytes()),
        ("intro.html", b"<html><body><p>Hello CC 1.3</p></body></html>"),
    ]);
    let arc = ArchiveContents::from_bytes(&std_zip, "std13.imscc").unwrap();
    let pkg = identify_package(&arc).unwrap();
    assert_eq!(pkg, PackageType::CommonCartridge13);
    let conv = convert_archive(&arc, &pkg, &ConvertOptions::default()).unwrap();
    assert_eq!(conv.worker_class, "CC::Importer::Standard::Converter");
    assert!(!conv.course_json["modules"].as_array().unwrap().is_empty());

    // 2. Flat XML CC 1.3
    let flat_arc = ArchiveContents::from_bytes(std_manifest.as_bytes(), "manifest.xml").unwrap();
    assert_eq!(identify_package(&flat_arc).unwrap(), PackageType::CommonCartridge13);

    // 3. Moodle 2 backup
    let m2_zip = make_zip(&[
        (
            "moodle_backup.xml",
            br#"<moodle_backup><information><original_course_fullname>Moodle 2 Course</original_course_fullname><contents><activities><activity><moduleid>1</moduleid><modulename>assign</modulename><title>M2 HW</title><directory>activities/assign_1</directory></activity></activities></contents></information></moodle_backup>"#,
        ),
        (
            "activities/assign_1/assign.xml",
            br#"<activity><assign><name>M2 HW</name><intro>Do it</intro><grade>15</grade></assign></activity>"#,
        ),
        ("activities/assign_1/module.xml", br#"<module><visible>1</visible></module>"#),
    ]);
    let m2_arc = ArchiveContents::from_bytes(&m2_zip, "backup.mbz").unwrap();
    let m2_pkg = identify_package(&m2_arc).unwrap();
    assert_eq!(m2_pkg, PackageType::Moodle2);
    let m2_conv = convert_archive(&m2_arc, &m2_pkg, &ConvertOptions::default()).unwrap();
    assert_eq!(m2_conv.worker_class, "MoodleImporter::Converter");
    assert_eq!(m2_conv.course_json["assignments"][0]["title"], "M2 HW");

    // 4. Academic Benchmark XML
    let ab_xml = br#"<STANDARDS><ITM GUID="s1"><DESCR>Count to ten</DESCR></ITM></STANDARDS>"#;
    let ab_arc = ArchiveContents::from_bytes(ab_xml, "ab.xml").unwrap();
    let ab_conv = convert_archive(&ab_arc, &PackageType::AcademicBenchmark, &ConvertOptions::default()).unwrap();
    assert_eq!(ab_conv.worker_class, "AcademicBenchmark::Converter");
    assert!(!ab_conv.course_json["learning_outcomes"].as_array().unwrap().is_empty());

    // 5. Unsupported archive
    let bad_zip = make_zip(&[("readme.txt", b"not a cartridge")]);
    let bad_arc = ArchiveContents::from_bytes(&bad_zip, "bad.zip").unwrap();
    let bad_pkg = identify_package(&bad_arc).unwrap();
    assert!(matches!(bad_pkg, PackageType::Unsupported(_)));
    assert!(convert_archive(&bad_arc, &bad_pkg, &ConvertOptions::default()).is_err());

    // 6. Exported data zip roundtrip
    let edz = build_exported_data_zip(&conv).unwrap();
    let names = read_zip_sizes(&edz);
    assert!(names.contains_key("course_export.json"));
}

#[test]
fn link_rewriting_and_date_shifting_work() {
    let mut ctx = ExportLinkContext {
        course_id: 42,
        ..Default::default()
    };
    ctx.assignment_mig_ids.insert(10, "g_asgn_10".into());
    ctx.attachment_mig_ids.insert(20, "g_att_20".into());
    ctx.attachment_paths.insert(20, "readings/guide.txt".into());

    let html = r#"<p><a href="/courses/42/assignments/10">HW</a> <a href="/courses/42/files/20">File</a> <a href="/courses/42/pages/home-page">Home</a></p>"#;
    let rewritten = ctx.rewrite_html(html);
    assert!(rewritten.contains("$CANVAS_OBJECT_REFERENCE$/assignments/g_asgn_10"));
    assert!(rewritten.contains("$IMS-CC-FILEBASE$/readings/guide.txt"));
    assert!(rewritten.contains("$WIKI_REFERENCE$/pages/home-page"));
    assert!(ctx.referenced_file_ids.contains(&20));

    let mut resolver = ImportLinkResolver {
        course_id: 99,
        ..Default::default()
    };
    resolver.assignments.insert("g_asgn_10".into(), 777);
    resolver.attachments_by_mig.insert("g_att_20".into(), 888);
    resolver.attachments_by_path.insert("readings/guide.txt".into(), 888);
    resolver.wiki_pages_by_url.insert("home-page".into(), "home-page".into());

    let (resolved, changed) = resolver.resolve_html(&rewritten, "WikiPage", 1, "body");
    assert!(changed);
    assert!(resolved.contains("/courses/99/assignments/777"));
    assert!(resolved.contains("/courses/99/files/888"));
    assert!(!resolved.contains("verifier="));
    assert!(resolved.contains("/courses/99/pages/home-page"));

    ctx.for_course_copy = true;
    let file = r#"<a href="/courses/42/files/20/download">read</a>"#;
    let inaccessible = r#"<a href="/courses/42/files/21/download">hidden</a>"#;
    ctx.attachment_mig_ids.insert(21, "g_att_21".into());
    assert_eq!(ctx.rewrite_html(inaccessible), inaccessible);
    assert!(!ctx.referenced_file_ids.contains(&21));
    let portable = ctx.rewrite_html(file);
    assert!(portable.contains("$CANVAS_COURSE_REFERENCE$/file_ref/g_att_20/download"));
    assert_eq!(
        crate::cartridge::links::placeholder_html(&portable),
        r#"<a href="LINK.PLACEHOLDER_c23323bebbe6ad3251243a582af04b0e">read</a>"#,
    );
    let (copied, _) = resolver.resolve_html(&portable, "Assignment", 7, "description");
    assert_eq!(copied, r#"<a href="/courses/99/files/888/download">read</a>"#);
    assert_eq!(resolver.linked_attachments.last(), Some(&("Assignment".into(), 7, 888)));

    let opts = DateShiftOptions::from_settings(
        &json!({
            "shift_dates": true,
            "old_start_date": "2026-01-01T00:00:00Z",
            "new_start_date": "2026-01-15T00:00:00Z"
        }),
        None,
        None,
    )
    .unwrap();
    let d: NaiveDateTime = "2026-01-10T12:00:00".parse().unwrap();
    let shifted = opts.shift(Some(d)).unwrap();
    assert_eq!(shifted.format("%Y-%m-%dT%H:%M:%S").to_string(), "2026-01-24T12:00:00");

    let remove_opts = DateShiftOptions::from_settings(&json!({ "remove_dates": true }), None, None).unwrap();
    assert!(remove_opts.shift(Some(d)).is_none());
}

fn load_oracle_json(log: &str, prefix: &str) -> V {
    let line = log
        .lines()
        .find_map(|l| l.strip_prefix(prefix))
        .unwrap_or_else(|| panic!("missing prefix `{prefix}` in oracle log"));
    serde_json::from_str(line).unwrap()
}

fn oracle_path() -> String {
    std::env::var("CANVAS_PIPELINE_ORACLE")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-3/pipeline_oracle.log".to_string())
}

async fn test_pool() -> PgPool {
    let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").expect("CANVAS_RUST_TEST_DATABASE_URL");
    PgPool::connect(&url).await.expect("connect test DB")
}

fn make_ar_call(job_id: i64, tag: &str, class: &str, id: i64, method: &str) -> Call {
    let handler = format!(
        "--- !ruby/object:Delayed::PerformableMethod\nobject: !ruby/ActiveRecord:{class} {id}\nmethod: :{method}\nargs: []\n"
    );
    Call::parse(job_id, None, tag, &handler).expect("parse AR call")
}

fn make_worker_call(job_id: i64, tag: &str, class: &str, migration_id: i64) -> Call {
    let handler = format!(
        "--- !ruby/object:{class}\nmigration_id: {migration_id}\n"
    );
    Call::parse(job_id, None, tag, &handler).expect("parse worker call")
}

async fn create_dest_course(pool: &PgPool, account_id: i64, name: &str, now: NaiveDateTime) -> i64 {
    let term_id: i64 = sqlx::query_scalar(
        "SELECT id FROM public.enrollment_terms WHERE root_account_id=$1 ORDER BY id LIMIT 1",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query_scalar(
        "INSERT INTO public.courses (account_id, root_account_id, enrollment_term_id, name, course_code, workflow_state, created_at, updated_at)
         VALUES ($1, $1, $2, $3, $4, 'unpublished', $5, $5) RETURNING id",
    )
    .bind(account_id)
    .bind(term_id)
    .bind(name)
    .bind(name)
    .bind(now)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn course_counts(pool: &PgPool, course_id: i64) -> V {
    let ag: i64 = sqlx::query_scalar("SELECT count(*) FROM public.assignment_groups WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let asgn: i64 = sqlx::query_scalar("SELECT count(*) FROM public.assignments WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let pages: i64 = sqlx::query_scalar("SELECT count(*) FROM public.wiki_pages WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let front_page: Option<String> = sqlx::query_scalar("SELECT w.front_page_url FROM public.courses c JOIN public.wikis w ON w.id=c.wiki_id WHERE c.id=$1").bind(course_id).fetch_optional(pool).await.unwrap().flatten();
    let dts: i64 = sqlx::query_scalar("SELECT count(*) FROM public.discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND type IS NULL").bind(course_id).fetch_one(pool).await.unwrap();
    let anns: i64 = sqlx::query_scalar("SELECT count(*) FROM public.discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND type='Announcement'").bind(course_id).fetch_one(pool).await.unwrap();
    let evs: i64 = sqlx::query_scalar("SELECT count(*) FROM public.calendar_events WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let mods: i64 = sqlx::query_scalar("SELECT count(*) FROM public.context_modules WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let tags: i64 = sqlx::query_scalar("SELECT count(*) FROM public.content_tags WHERE context_type='Course' AND context_id=$1 AND tag_type='context_module' AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let atts: i64 = sqlx::query_scalar("SELECT count(*) FROM public.attachments WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let feeds: i64 = sqlx::query_scalar("SELECT count(*) FROM public.external_feeds WHERE context_type='Course' AND context_id=$1").bind(course_id).fetch_one(pool).await.unwrap();
    let tools: i64 = sqlx::query_scalar("SELECT count(*) FROM public.context_external_tools WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let gs: i64 = sqlx::query_scalar("SELECT count(*) FROM public.grading_standards WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let rubrics: i64 = sqlx::query_scalar("SELECT count(*) FROM public.rubrics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    let quizzes: i64 = sqlx::query_scalar("SELECT count(*) FROM public.quizzes WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'").bind(course_id).fetch_one(pool).await.unwrap();
    json!({
        "assignment_groups": ag,
        "assignments": asgn,
        "wiki_pages": pages,
        "front_page_url": front_page,
        "discussion_topics": dts,
        "announcements": anns,
        "calendar_events": evs,
        "context_modules": mods,
        "content_tags": tags,
        "attachments": atts,
        "external_feeds": feeds,
        "external_tools": tools,
        "grading_standards": gs,
        "rubrics": rubrics,
        "quizzes": quizzes,
    })
}

#[tokio::test]
#[ignore = "requires canvas_test_14 seeded by capture_pipeline_oracle.rb"]
async fn content_export_matches_rails_oracle() {
    let log = std::fs::read_to_string(oracle_path()).unwrap();
    let fx = load_oracle_json(&log, "FIXTURE ");
    let rails_cc = load_oracle_json(&log, "EXPORT_CC ");
    let rails_qti = load_oracle_json(&log, "EXPORT_QTI ");
    let rails_zip = load_oracle_json(&log, "EXPORT_ZIP ");
    let rails_ud = load_oracle_json(&log, "EXPORT_USER_DATA ");

    let now: NaiveDateTime = fx["now"].as_str().unwrap().parse().unwrap();
    let src_id = fx["source_course_id"].as_i64().unwrap();
    let user_id = fx["user_id"].as_i64().unwrap();

    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env { pool: &pool, flags: &flags, local: true, now: &|| now };
    let store = fs::LocalStore::from_env(true).unwrap();

    async fn run_export_case(
        env: &Env<'_>,
        store: &fs::LocalStore,
        now: NaiveDateTime,
        user_id: i64,
        ctx_type: &str,
        ctx_id: i64,
        etype: &str,
        job_id: i64,
    ) -> (i64, String, Option<f64>, Vec<u8>) {
        let ce_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.content_exports (context_type, context_id, user_id, export_type, workflow_state, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 'created', $5, $5) RETURNING id",
        )
        .bind(ctx_type)
        .bind(ctx_id)
        .bind(user_id)
        .bind(etype)
        .bind(now)
        .fetch_one(env.pool)
        .await
        .unwrap();
        let call = make_ar_call(job_id, "ContentExport#export", "ContentExport", ce_id, "export");
        perform(env, &call).await.unwrap();
        let row = sqlx::query("SELECT workflow_state, progress, attachment_id FROM public.content_exports WHERE id=$1")
            .bind(ce_id)
            .fetch_one(env.pool)
            .await
            .unwrap();
        let state: String = row.get("workflow_state");
        let prog: Option<f64> = row.get("progress");
        let att_id: Option<i64> = row.get("attachment_id");
        let bytes = if let Some(aid) = att_id {
            let att = files::attachment_by_id(env.pool, aid).await.unwrap().unwrap();
            store.read_attachment(env.pool, &att, now).await.unwrap()
        } else {
            Vec::new()
        };
        (ce_id, state, prog, bytes)
    }

    // 1. common_cartridge
    let (_, st, prog, cc_bytes) = run_export_case(&env, &store, now, user_id, "Course", src_id, "common_cartridge", 9001).await;
    assert_eq!(st, rails_cc["state"].as_str().unwrap());
    assert_eq!(prog, Some(rails_cc["progress"].as_f64().unwrap()));
    let cc_entries = read_zip_sizes(&cc_bytes);
    for required in [
        "imsmanifest.xml",
        "course_settings/canvas_export.txt",
        "course_settings/course_settings.xml",
        "course_settings/assignment_groups.xml",
        "course_settings/events.xml",
        "course_settings/external_feeds.xml",
        "course_settings/files_meta.xml",
        "course_settings/grading_standards.xml",
        "course_settings/late_policy.xml",
        "course_settings/module_meta.xml",
        "course_settings/rubrics.xml",
        "course_settings/syllabus.html",
        "web_resources/readings/guide.txt",
        "wiki_content/home-page.html",
        "wiki_content/lesson-1.html",
    ] {
        assert!(
            cc_entries.contains_key(required),
            "CC export missing `{required}`; got keys: {:?}",
            cc_entries.keys().collect::<Vec<_>>()
        );
    }
    assert_eq!(
        cc_entries["web_resources/readings/guide.txt"],
        rails_cc["entries"]["web_resources/readings/guide.txt"].as_u64().unwrap() as usize
    );

    // 2. qti
    let (_, st, prog, qti_bytes) = run_export_case(&env, &store, now, user_id, "Course", src_id, "qti", 9002).await;
    assert_eq!(st, rails_qti["state"].as_str().unwrap());
    assert_eq!(prog, Some(rails_qti["progress"].as_f64().unwrap()));
    let qti_entries = read_zip_sizes(&qti_bytes);
    assert!(qti_entries.contains_key("imsmanifest.xml"));
    assert!(qti_entries.keys().any(|k| k.ends_with("/assessment_meta.xml")));
    assert_eq!(qti_entries.len(), rails_qti["entries"].as_object().unwrap().len());

    // 3. zip (exact file set + byte size parity)
    let (_, st, prog, zip_bytes) = run_export_case(&env, &store, now, user_id, "Course", src_id, "zip", 9003).await;
    assert_eq!(st, rails_zip["state"].as_str().unwrap());
    assert_eq!(prog, Some(rails_zip["progress"].as_f64().unwrap()));
    let zip_entries = read_zip_sizes(&zip_bytes);
    assert_eq!(zip_entries.len(), 1);
    assert_eq!(
        zip_entries["readings/guide.txt"],
        rails_zip["entries"]["readings/guide.txt"].as_u64().unwrap() as usize
    );

    // 4. user_data
    let (_, st, prog, _ud_bytes) = run_export_case(&env, &store, now, user_id, "User", user_id, "user_data", 9004).await;
    assert_eq!(st, rails_ud["state"].as_str().unwrap());
    assert_eq!(prog, Some(rails_ud["progress"].as_f64().unwrap()));

    // 5. course_copy & course_template_copy
    let (_, st_cc, prog_cc, _) = run_export_case(&env, &store, now, user_id, "Course", src_id, "course_copy", 9005).await;
    assert_eq!(st_cc, "exported_for_course_copy");
    assert_eq!(prog_cc, Some(100.0));
    let (_, st_tpl, prog_tpl, tpl_bytes) = run_export_case(&env, &store, now, user_id, "Course", src_id, "course_template_copy", 9006).await;
    assert_eq!(st_tpl, "exported_for_course_copy");
    assert_eq!(prog_tpl, Some(100.0));
    let tpl_json: V = serde_json::from_slice(&tpl_bytes).expect("course_template_copy outputs JSON");
    assert!(tpl_json["assignments"].as_array().is_some());

    // 6. waiting_for_external_tool guard + permanent failure lifecycle
    let ce_wait: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_exports (context_type, context_id, user_id, export_type, workflow_state, created_at, updated_at)
         VALUES ('Course', $1, $2, 'common_cartridge', 'waiting_for_external_tool', $3, $3) RETURNING id",
    )
    .bind(src_id)
    .bind(user_id)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let wait_call = make_ar_call(9007, "ContentExport#export", "ContentExport", ce_wait, "export");
    let err = perform(&env, &wait_call).await.unwrap_err();
    assert!(err.message.contains("ExternalExportNotCompletedError"));
    on_permanent_failure(&env, &wait_call, &err).await.unwrap();
    let failed_state: String = sqlx::query_scalar("SELECT workflow_state FROM public.content_exports WHERE id=$1")
        .bind(ce_wait)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(failed_state, "failed");
}

#[tokio::test]
#[ignore = "requires canvas_test_14 seeded by capture_pipeline_oracle.rb"]
async fn course_copy_worker_matches_rails_oracle() {
    let log = std::fs::read_to_string(oracle_path()).unwrap();
    let fx = load_oracle_json(&log, "FIXTURE ");
    let rails_copy = load_oracle_json(&log, "RAILS_COPY ");

    let now: NaiveDateTime = fx["now"].as_str().unwrap().parse().unwrap();
    let acct_id = fx["account_id"].as_i64().unwrap();
    let src_id = fx["source_course_id"].as_i64().unwrap();
    let user_id = fx["user_id"].as_i64().unwrap();

    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env { pool: &pool, flags: &flags, local: true, now: &|| now };
    let store = fs::LocalStore::from_env(true).unwrap();

    // 1. Fresh destination course copy via courses::perform("Canvas::Migration::Worker::CourseCopyWorker#perform")
    let dest_id = create_dest_course(&pool, acct_id, "Rust Copy Dest", now).await;
    let ms = encode_ruby(&R::Hash(vec![(R::Symbol("source_course_id".into()), R::Int(src_id))]));
    let cm_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, source_course_id,
            migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, 'course_copy_importer', 'pre_processing', $5, $6, $6)
         RETURNING id",
    )
    .bind(dest_id)
    .bind(acct_id)
    .bind(user_id)
    .bind(src_id)
    .bind(&ms)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();

    let call = make_worker_call(9101, "Canvas::Migration::Worker::CourseCopyWorker#perform", "Canvas::Migration::Worker::CourseCopyWorker", cm_id);
    perform(&env, &call).await.unwrap();

    let (cm_state, cm_prog): (String, Option<f64>) = sqlx::query_as(
        "SELECT workflow_state, progress FROM public.content_migrations WHERE id=$1",
    )
    .bind(cm_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cm_state, rails_copy["cm_state"].as_str().unwrap());
    assert_eq!(cm_prog, Some(rails_copy["cm_progress"].as_f64().unwrap()));

    let counts = course_counts(&pool, dest_id).await;
    let rcounts = &rails_copy["counts"];
    for key in [
        "assignment_groups",
        "assignments",
        "wiki_pages",
        "front_page_url",
        "discussion_topics",
        "announcements",
        "calendar_events",
        "context_modules",
        "attachments",
        "external_feeds",
        "external_tools",
        "grading_standards",
        "rubrics",
    ] {
        assert_eq!(
            counts[key], rcounts[key],
            "CourseCopyWorker count mismatch on `{key}`: rust={} rails={}",
            counts[key], rcounts[key]
        );
    }
    // Rust also imports quizzes natively (Rails skipped quiz without QTIMigrationTool on PATH)
    assert!(counts["quizzes"].as_i64().unwrap() >= 1, "expected copied quiz");
    assert!(counts["content_tags"].as_i64().unwrap() >= rcounts["content_tags"].as_i64().unwrap());

    let syllabus: Option<String> = sqlx::query_scalar("SELECT syllabus_body FROM public.courses WHERE id=$1")
        .bind(dest_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(syllabus.as_deref(), rails_copy["syllabus_body"].as_str());

    // Verify link resolution rewritten to dest_id & new destination IDs
    let new_asgn_id: i64 = sqlx::query_scalar("SELECT id FROM public.assignments WHERE context_id=$1 AND title='Essay 1' LIMIT 1")
        .bind(dest_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let new_file_id: i64 = sqlx::query_scalar("SELECT id FROM public.attachments WHERE context_id=$1 AND display_name='guide.txt' LIMIT 1")
        .bind(dest_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let p1_body: String = sqlx::query_scalar("SELECT body FROM public.wiki_pages WHERE context_id=$1 AND title='Home Page' LIMIT 1")
        .bind(dest_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let asgn_desc: String = sqlx::query_scalar("SELECT description FROM public.assignments WHERE id=$1")
        .bind(new_asgn_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        p1_body.contains(&format!("/courses/{dest_id}/assignments/{new_asgn_id}")),
        "p1_body link not resolved to dest assignment: {p1_body}"
    );
    assert!(
        asgn_desc.contains(&format!("/courses/{dest_id}/files/{new_file_id}")),
        "asgn_desc link not resolved to dest file: {asgn_desc}"
    );
    let copied_att = files::attachment_by_id(&pool, new_file_id).await.unwrap().unwrap();
    let copied_bytes = store.read_attachment(&pool, &copied_att, now).await.unwrap();
    assert_eq!(copied_bytes, b"Course reading guide content");

    // 2. Idempotent re-copy (update by migration_id) produces zero duplicates
    let cm2_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, source_course_id,
            migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, 'course_copy_importer', 'pre_processing', $5, $6, $6)
         RETURNING id",
    )
    .bind(dest_id)
    .bind(acct_id)
    .bind(user_id)
    .bind(src_id)
    .bind(&ms)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let call2 = make_worker_call(9102, "Canvas::Migration::Worker::CourseCopyWorker#perform", "Canvas::Migration::Worker::CourseCopyWorker", cm2_id);
    perform(&env, &call2).await.unwrap();
    let counts_after_update = course_counts(&pool, dest_id).await;
    assert_eq!(counts_after_update, counts, "re-copy should update by migration_id without duplicates");

    // 3. Course template copy via CourseCopyWorker#perform
    let tpl_dest = create_dest_course(&pool, acct_id, "Rust Template Dest", now).await;
    let tpl_ms = encode_ruby(&R::Hash(vec![
        (R::Symbol("source_course_id".into()), R::Int(src_id)),
        (R::Symbol("for_course_template".into()), R::Bool(true)),
    ]));
    let cm_tpl: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, source_course_id,
            migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, 'course_template_copy', 'pre_processing', $5, $6, $6)
         RETURNING id",
    )
    .bind(tpl_dest)
    .bind(acct_id)
    .bind(user_id)
    .bind(src_id)
    .bind(&tpl_ms)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let call_tpl = make_worker_call(9103, "Canvas::Migration::Worker::CourseCopyWorker#perform", "Canvas::Migration::Worker::CourseCopyWorker", cm_tpl);
    perform(&env, &call_tpl).await.unwrap();
    let tpl_counts = course_counts(&pool, tpl_dest).await;
    assert_eq!(tpl_counts["assignments"], 1);
    assert_eq!(tpl_counts["wiki_pages"], 2);
}

#[tokio::test]
#[ignore = "requires canvas_test_14 seeded by capture_pipeline_oracle.rb"]
async fn import_content_selective_dateshift_blueprint_quizzes_next_and_account() {
    let log = std::fs::read_to_string(oracle_path()).unwrap();
    let fx = load_oracle_json(&log, "FIXTURE ");
    let now: NaiveDateTime = fx["now"].as_str().unwrap().parse().unwrap();
    let acct_id = fx["account_id"].as_i64().unwrap();
    let user_id = fx["user_id"].as_i64().unwrap();

    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env { pool: &pool, flags: &flags, local: true, now: &|| now };
    let store = fs::LocalStore::from_env(true).unwrap();

    async fn store_json_att(
        pool: &PgPool,
        store: &fs::LocalStore,
        acct_id: i64,
        user_id: i64,
        now: NaiveDateTime,
        ctx_type: &str,
        ctx_id: i64,
        payload: &V,
    ) -> i64 {
        let bytes = serde_json::to_vec(payload).unwrap();
        let row = files::insert_attachment_at_position(
            pool,
            &files::NewAttachment {
                context_type: ctx_type,
                context_id: ctx_id,
                root_account_id: acct_id,
                folder_id: None,
                user_id: Some(user_id),
                filename: "course_export.json",
                display_name: "course_export.json",
                content_type: "application/json",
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
        store.write_attachment(&row, &bytes, now).await.unwrap();
        row.id
    }

    // 1. Selective import + Date Shift + QuizzesNext LTI conversion via ContentMigration#import_content
    let dest_id = create_dest_course(&pool, acct_id, "Rust Import Content Dest", now).await;
    let payload = json!({
        "assignment_groups": [{ "migration_id": "ag_sel", "title": "Selected Group", "position": 1 }],
        "assignments": [
            {
                "migration_id": "a_keep",
                "title": "Kept Assignment",
                "description": "<p>Keep me</p>",
                "points_possible": 10.0,
                "grading_type": "points",
                "due_at": "2026-01-10T12:00:00Z",
                "assignment_group_migration_id": "ag_sel",
                "workflow_state": "published"
            },
            {
                "migration_id": "a_skip",
                "title": "Skipped Assignment",
                "points_possible": 5.0,
                "grading_type": "points",
                "workflow_state": "published"
            }
        ],
        "assessments": {
            "assessments": [{
                "migration_id": "q_lti",
                "title": "New Quiz Target",
                "quiz_type": "assignment",
                "points_possible": 10.0,
                "workflow_state": "available",
                "questions": []
            }]
        }
    });
    let exp_att_id = store_json_att(&pool, &store, acct_id, user_id, now, "Course", dest_id, &payload).await;
    let ms = encode_ruby(&R::Hash(vec![
        (R::Symbol("for_course_template".into()), R::Bool(true)),
        (R::Symbol("import_quizzes_next".into()), R::Bool(true)),
        (
            R::Symbol("migration_ids_to_import".into()),
            R::Hash(vec![(
                R::Symbol("copy".into()),
                R::Hash(vec![
                    (
                        R::Symbol("assignment_groups".into()),
                        R::Hash(vec![(R::Str("ag_sel".into()), R::Bool(true))]),
                    ),
                    (
                        R::Symbol("assignments".into()),
                        R::Hash(vec![(R::Str("a_keep".into()), R::Bool(true))]),
                    ),
                    (
                        R::Symbol("quizzes".into()),
                        R::Hash(vec![(R::Str("q_lti".into()), R::Bool(true))]),
                    ),
                ]),
            )]),
        ),
        (
            R::Symbol("date_shift_options".into()),
            R::Hash(vec![
                (R::Symbol("shift_dates".into()), R::Bool(true)),
                (R::Symbol("old_start_date".into()), R::Str("2026-01-01T00:00:00Z".into())),
                (R::Symbol("new_start_date".into()), R::Str("2026-01-08T00:00:00Z".into())),
            ]),
        ),
    ]));
    let cm_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, exported_attachment_id,
            migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, 'common_cartridge_importer', 'exported', $5, $6, $6)
         RETURNING id",
    )
    .bind(dest_id)
    .bind(acct_id)
    .bind(user_id)
    .bind(exp_att_id)
    .bind(&ms)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();

    let call = make_ar_call(9201, "ContentMigration#import_content", "ContentMigration", cm_id, "import_content");
    perform(&env, &call).await.unwrap();

    // Only a_keep imported (a_skip excluded), due_at shifted +7 days
    let kept_due: Option<NaiveDateTime> = sqlx::query_scalar(
        "SELECT due_at FROM public.assignments WHERE context_id=$1 AND title='Kept Assignment'",
    )
    .bind(dest_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept_due.unwrap().format("%Y-%m-%d").to_string(), "2026-01-17");
    let skipped_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.assignments WHERE context_id=$1 AND title='Skipped Assignment'",
    )
    .bind(dest_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(skipped_cnt, 0);

    // QuizzesNext LTI conversion: classic quiz soft-deleted, LTI assignment created with workflow_state='importing'
    let lti_asgn: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.assignments WHERE context_id=$1 AND title='New Quiz Target' AND workflow_state='importing' AND submission_types='external_tool'",
    )
    .bind(dest_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(lti_asgn, 1);
    let active_quiz: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.quizzes WHERE context_id=$1 AND title='New Quiz Target' AND workflow_state<>'deleted'",
    )
    .bind(dest_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(active_quiz, 0);

    // 2. Account context import via ContentMigration#import_content (LearningOutcomes)
    let lo_mig = format!("acct_lo_{}", dest_id);
    let acct_payload = json!({
        "learning_outcomes": [{
            "migration_id": lo_mig,
            "title": "Account Outcome 1",
            "short_description": "Account Outcome 1",
            "description": "<p>Mastery</p>",
            "type": "learning_outcome",
            "points_possible": 4.0,
            "mastery_points": 3.0
        }]
    });
    let acct_att_id = store_json_att(&pool, &store, acct_id, user_id, now, "Account", acct_id, &acct_payload).await;
    let cm_acct: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, exported_attachment_id,
            migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Account', $1, $1, $2, $3, 'common_cartridge_importer', 'exported', $4, $5, $5)
         RETURNING id",
    )
    .bind(acct_id)
    .bind(user_id)
    .bind(acct_att_id)
    .bind(encode_ruby(&R::Hash(vec![(R::Symbol("for_course_template".into()), R::Bool(true))])))
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let call_acct = make_ar_call(9202, "ContentMigration#import_content", "ContentMigration", cm_acct, "import_content");
    perform(&env, &call_acct).await.unwrap();
    let acct_lo_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.learning_outcomes WHERE context_type='Account' AND context_id=$1 AND migration_id=$2",
    )
    .bind(acct_id)
    .bind(&lo_mig)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(acct_lo_cnt, 1);

    // 3. Blueprint/master course deletions & master_migration completion via ContentMigration#import_content
    let bp_src = create_dest_course(&pool, acct_id, "Rust Blueprint Source", now).await;
    let tpl_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.master_courses_master_templates (course_id, full_course, workflow_state, root_account_id, created_at, updated_at)
         VALUES ($1, true, 'active', $2, $3, $3) RETURNING id",
    )
    .bind(bp_src)
    .bind(acct_id)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let sub_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.master_courses_child_subscriptions (master_template_id, child_course_id, workflow_state, root_account_id, created_at, updated_at)
         VALUES ($1, $2, 'active', $3, $4, $4) RETURNING id",
    )
    .bind(tpl_id)
    .bind(dest_id)
    .bind(acct_id)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mm_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.master_courses_master_migrations (master_template_id, user_id, workflow_state, root_account_id, created_at, updated_at)
         VALUES ($1, $2, 'running', $3, $4, $4) RETURNING id",
    )
    .bind(tpl_id)
    .bind(user_id)
    .bind(acct_id)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();

    let bp_del_payload = json!({
        "deletions": {
            "Assignment": ["a_keep"],
            "AssignmentGroup": ["ag_sel"]
        }
    });
    let bp_att_id = store_json_att(&pool, &store, acct_id, user_id, now, "Course", dest_id, &bp_del_payload).await;
    let cm_bp: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, exported_attachment_id,
            child_subscription_id, migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, $5, 'master_course_import', 'exported', $6, $7, $7)
         RETURNING id",
    )
    .bind(dest_id)
    .bind(acct_id)
    .bind(user_id)
    .bind(bp_att_id)
    .bind(sub_id)
    .bind(encode_ruby(&R::Hash(vec![(R::Symbol("master_migration_id".into()), R::Int(mm_id))])))
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    let call_bp = make_ar_call(9203, "ContentMigration#import_content", "ContentMigration", cm_bp, "import_content");
    perform(&env, &call_bp).await.unwrap();
    let active_after_del: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.assignments WHERE context_id=$1 AND migration_id='a_keep' AND workflow_state<>'deleted'",
    )
    .bind(dest_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let active_ag_after_del: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.assignment_groups WHERE context_id=$1 AND migration_id='ag_sel' AND workflow_state<>'deleted'",
    )
    .bind(dest_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mm_state: String = sqlx::query_scalar(
        "SELECT workflow_state FROM public.master_courses_master_migrations WHERE id=$1",
    )
    .bind(mm_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(active_after_del, 0, "master course deletion soft-deletes assignment");
    assert_eq!(active_ag_after_del, 0, "deferred master course deletion soft-deletes assignment group");
    assert_eq!(mm_state, "completed", "master_migration marked completed");
}

#[tokio::test]
#[ignore = "requires canvas_test_14 seeded by capture_pipeline_oracle.rb"]
async fn qti_worker_enabled_imports_plain_qti_zip() {
    let log = std::fs::read_to_string(oracle_path()).unwrap();
    let fx = load_oracle_json(&log, "FIXTURE ");
    let now: NaiveDateTime = fx["now"].as_str().unwrap().parse().unwrap();
    let acct_id = fx["account_id"].as_i64().unwrap();
    let user_id = fx["user_id"].as_i64().unwrap();

    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let env = Env { pool: &pool, flags: &flags, local: true, now: &|| now };
    let store = fs::LocalStore::from_env(true).unwrap();

    let dest_id = create_dest_course(&pool, acct_id, "Rust QTI Import Dest", now).await;
    let qti_bytes = std::fs::read(
        "/home/kyle/dev/canvas-lms/gems/plugins/qti_exporter/spec_canvas/fixtures/qti/plain_qti.zip",
    )
    .unwrap();
    let att_row = files::insert_attachment_at_position(
        &pool,
        &files::NewAttachment {
            context_type: "Course",
            context_id: dest_id,
            root_account_id: acct_id,
            folder_id: None,
            user_id: Some(user_id),
            filename: "plain_qti.zip",
            display_name: "plain_qti.zip",
            content_type: "application/zip",
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{acct_id}")),
            size: Some(qti_bytes.len() as i64),
            md5: Some(&fs::md5_hex(&qti_bytes)),
            now,
        },
        None,
    )
    .await
    .unwrap();
    store.write_attachment(&att_row, &qti_bytes, now).await.unwrap();

    let ms = encode_ruby(&R::Hash(vec![(R::Symbol("import_immediately".into()), R::Bool(true))]));
    let cm_id: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, attachment_id,
            migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, 'qti_converter', 'pre_processing', $5, $6, $6)
         RETURNING id",
    )
    .bind(dest_id)
    .bind(acct_id)
    .bind(user_id)
    .bind(att_row.id)
    .bind(&ms)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();

    perform_qti_worker_enabled(&env, cm_id, 9301).await.unwrap();

    let cm_state: String = sqlx::query_scalar("SELECT workflow_state FROM public.content_migrations WHERE id=$1")
        .bind(cm_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(cm_state, "imported");
    let quiz_cnt: i64 = sqlx::query_scalar("SELECT count(*) FROM public.quizzes WHERE context_id=$1 AND workflow_state<>'deleted'")
        .bind(dest_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let q_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.quiz_questions qq JOIN public.quizzes q ON q.id=qq.quiz_id WHERE q.context_id=$1",
    )
    .bind(dest_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(quiz_cnt, 1, "plain_qti.zip imports 1 quiz");
    assert_eq!(q_cnt, 10, "plain_qti.zip imports 10 questions");

    // Also verify CCWorker directly on an unsupported zip fails with warning
    let bad_zip = make_zip(&[("junk.txt", b"hello")]);
    let bad_att = files::insert_attachment_at_position(
        &pool,
        &files::NewAttachment {
            context_type: "Course",
            context_id: dest_id,
            root_account_id: acct_id,
            folder_id: None,
            user_id: Some(user_id),
            filename: "junk.zip",
            display_name: "junk.zip",
            content_type: "application/zip",
            uuid: &fs::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{acct_id}")),
            size: Some(bad_zip.len() as i64),
            md5: Some(&fs::md5_hex(&bad_zip)),
            now,
        },
        None,
    )
    .await
    .unwrap();
    store.write_attachment(&bad_att, &bad_zip, now).await.unwrap();
    let cm_bad: i64 = sqlx::query_scalar(
        "INSERT INTO public.content_migrations
           (context_type, context_id, root_account_id, user_id, attachment_id,
            migration_type, workflow_state, migration_settings, created_at, updated_at)
         VALUES ('Course', $1, $2, $3, $4, 'common_cartridge_importer', 'pre_processing', $5, $6, $6)
         RETURNING id",
    )
    .bind(dest_id)
    .bind(acct_id)
    .bind(user_id)
    .bind(bad_att.id)
    .bind(&ms)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(perform_cc_worker(&env, cm_bad, 9302).await.is_err());
    let bad_state: String = sqlx::query_scalar("SELECT workflow_state FROM public.content_migrations WHERE id=$1")
        .bind(cm_bad)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(bad_state, "failed");
    let issue_type: String = sqlx::query_scalar("SELECT issue_type FROM public.migration_issues WHERE content_migration_id=$1 LIMIT 1")
        .bind(cm_bad)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(issue_type, "warning");
}

#[tokio::test]
#[ignore = "requires canvas_test_14_rust cloned from ccworker_gate.rb + w28-ab-14"]
async fn cc_worker_delayed_jobs_parity_on_same_db_copy() {
    let api_url = std::env::var("ACADEMIC_BENCHMARKS_API_URL")
        .expect("ACADEMIC_BENCHMARKS_API_URL must point to local double");
    assert!(
        api_url.starts_with("http://127.0.0.1:") || api_url.starts_with("http://localhost:"),
        "refusing non-local ACADEMIC_BENCHMARKS_API_URL={api_url}"
    );
    let meta_path = std::env::var("GATE_META_PATH")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/ccworker_gate_meta.json".into());
    let rails_path = std::env::var("GATE_RAILS_OUT")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/ccworker_gate_rails.json".into());
    let meta: V = serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    let rails: V = serde_json::from_str(&std::fs::read_to_string(&rails_path).unwrap()).unwrap();

    // Register courses job handlers with canvas_jobs::registry just like canvas-web boot
    static HANDLERS: std::sync::OnceLock<Vec<canvas_jobs::registry::WebHandlers>> =
        std::sync::OnceLock::new();
    canvas_jobs::registry::register_web(HANDLERS.get_or_init(|| {
        vec![canvas_jobs::registry::WebHandlers {
            tags: TAGS,
            perform: |env, call| Box::pin(perform(env, call)),
            on_permanent_failure: |env, call, err| Box::pin(on_permanent_failure(env, call, err)),
        }]
    }));

    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let now = chrono::Utc::now().naive_utc();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| now,
    };

    let drained = canvas_jobs::worker::drain(&env, "rust-ccworker-gate")
        .await
        .expect("drain delayed_jobs");
    assert_eq!(drained, 7, "expected all 7 CC::Importer::CCWorker#perform jobs to drain");

    let remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.delayed_jobs WHERE tag = 'CC::Importer::CCWorker#perform'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let failed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM public.failed_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0, "expected 0 remaining CCWorker jobs");
    assert_eq!(failed, 0, "expected 0 failed_jobs rows");

    let mut diffs = Vec::new();
    for (label, info) in meta["migrations"].as_object().unwrap() {
        let cm_id = info["cm_id"].as_i64().unwrap();
        let exp = &rails["migrations"][label];
        let row = sqlx::query(
            "SELECT workflow_state, migration_settings FROM public.content_migrations WHERE id=$1",
        )
        .bind(cm_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state: String = row.get("workflow_state");
        let raw_ms: Option<String> = row.get("migration_settings");
        let worker_class = raw_ms
            .as_deref()
            .and_then(|s| canvas_core::yaml::decode_job(s).ok())
            .map(|v| crate::cartridge::importer::ruby_to_json(&v))
            .and_then(|j| j.get("worker_class").and_then(V::as_str).map(String::from));
        let issues: Vec<(String, String)> = sqlx::query_as(
            "SELECT issue_type, description FROM public.migration_issues WHERE content_migration_id=$1 ORDER BY id",
        )
        .bind(cm_id)
        .fetch_all(&pool)
        .await
        .unwrap();

        if state != exp["state"].as_str().unwrap() {
            diffs.push(format!("{label} state: exp={} got={}", exp["state"], state));
        }
        let exp_wc = exp["worker_class"].as_str();
        if worker_class.as_deref() != exp_wc {
            diffs.push(format!("{label} worker_class: exp={exp_wc:?} got={worker_class:?}"));
        }
        if state == "failed" {
            let exp_types: Vec<&str> = exp["issues"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x[0].as_str())
                .collect();
            let got_types: Vec<&str> = issues.iter().map(|(t, _)| t.as_str()).collect();
            if exp_types != got_types {
                diffs.push(format!("{label} issue_types: exp={exp_types:?} got={got_types:?}"));
            }
        }
        if let Some(cid) = info["course_id"].as_i64() {
            let exp_c = &exp["course"];
            let att_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.attachments WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let ag_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.assignment_groups WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let asgn_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.assignments WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let disc_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND type IS NULL",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let ann_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND type='Announcement'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let wp_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.wiki_pages wp JOIN public.courses c ON c.wiki_id=wp.wiki_id WHERE c.id=$1 AND wp.workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let q_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.quizzes WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let qq_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.quiz_questions qq JOIN public.quizzes q ON q.id=qq.quiz_id WHERE q.context_type='Course' AND q.context_id=$1 AND q.workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let qb_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.assessment_question_banks WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let aq_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.assessment_questions WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let cm_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.context_modules WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();
            let mi_cnt: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.content_tags WHERE context_type='Course' AND context_id=$1 AND tag_type='context_module' AND workflow_state<>'deleted'",
            )
            .bind(cid).fetch_one(&pool).await.unwrap();

            let got_counts = json!({
                "attachments": att_cnt,
                "assignment_groups": ag_cnt,
                "assignments": asgn_cnt,
                "discussion_topics": disc_cnt,
                "announcements": ann_cnt,
                "wiki_pages": wp_cnt,
                "quizzes": q_cnt,
                "quiz_questions": qq_cnt,
                "question_banks": qb_cnt,
                "assessment_questions": aq_cnt,
                "context_modules": cm_cnt,
                "module_items": mi_cnt,
            });
            println!("GATE {label}: state={state} wc={worker_class:?} counts={got_counts}");
            if got_counts != exp_c["counts"] {
                diffs.push(format!("{label} counts:\n  EXP: {}\n  GOT: {}", exp_c["counts"], got_counts));
            }
        } else {
            println!("GATE {label}: state={state} wc={worker_class:?} issues={issues:?}");
        }
    }

    // Compare global outcomes created by AB FromApi job
    let g_groups: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.learning_outcome_groups WHERE context_id IS NULL AND workflow_state='active'",
    )
    .fetch_one(&pool).await.unwrap();
    let g_outcomes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.learning_outcomes WHERE context_id IS NULL AND workflow_state='active'",
    )
    .fetch_one(&pool).await.unwrap();
    let g_tags: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.content_tags WHERE tag_type='learning_outcome_association' AND context_type='LearningOutcomeGroup' AND workflow_state='active'",
    )
    .fetch_one(&pool).await.unwrap();
    let g_titles: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT short_description FROM public.learning_outcomes WHERE context_id IS NULL AND workflow_state='active' ORDER BY migration_id",
    )
    .fetch_all(&pool).await.unwrap();
    let got_global = json!({
        "groups_count": g_groups,
        "outcomes_count": g_outcomes,
        "tags_count": g_tags,
        "outcome_titles": g_titles,
    });
    if got_global != rails["global_outcomes"] {
        diffs.push(format!("global_outcomes:\n  EXP: {}\n  GOT: {}", rails["global_outcomes"], got_global));
    }

    if !diffs.is_empty() {
        panic!("CCWorker same-DB gate diffs ({}):\n{}", diffs.len(), diffs.join("\n"));
    }
}

#[tokio::test]
#[ignore = "requires canvas_test_14_rust cloned from w4_smart_search_gate.rb + w28-bedrock-14"]
async fn smart_search_copy_embeddings_parity_on_same_db_copy() {
    let bedrock_url = std::env::var("AWS_ENDPOINT_URL_BEDROCK_RUNTIME")
        .expect("AWS_ENDPOINT_URL_BEDROCK_RUNTIME must point to local double");
    assert!(
        bedrock_url.starts_with("http://127.0.0.1:") || bedrock_url.starts_with("http://localhost:"),
        "refusing non-local AWS_ENDPOINT_URL_BEDROCK_RUNTIME={bedrock_url}"
    );
    let meta_path = std::env::var("SS_GATE_META")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/ss_gate_meta.json".into());
    let rails_path = std::env::var("SS_GATE_RAILS")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/ss_gate_rails.json".into());
    let meta: V = serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    let rails: V = serde_json::from_str(&std::fs::read_to_string(&rails_path).unwrap()).unwrap();

    static SS_HANDLERS: std::sync::OnceLock<Vec<canvas_jobs::registry::WebHandlers>> =
        std::sync::OnceLock::new();
    canvas_jobs::registry::register_web(SS_HANDLERS.get_or_init(|| {
        vec![
            canvas_jobs::registry::WebHandlers {
                tags: TAGS,
                perform: |env, call| Box::pin(perform(env, call)),
                on_permanent_failure: |env, call, err| Box::pin(on_permanent_failure(env, call, err)),
            },
            canvas_jobs::registry::WebHandlers {
                tags: crate::job_handlers::misc::TAGS,
                perform: |env, call| Box::pin(crate::job_handlers::misc::perform(env, call)),
                on_permanent_failure: |env, call, err| {
                    Box::pin(crate::job_handlers::misc::on_permanent_failure(env, call, err))
                },
            },
        ]
    }));

    let pool = test_pool().await;
    let canvas_root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let ff_dir = std::path::PathBuf::from(&canvas_root).join("config/feature_flags");
    let flags = canvas_flags::Registry::load(&[ff_dir.as_path()], canvas_flags::Environment::Test)
        .expect("load feature_flags registry");
    let now = chrono::Utc::now().naive_utc();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| now,
    };

    // Reset local Bedrock double counters before draining phase 1 (copy_embeddings only)
    let _ = canvas_web_core::canvas_http::post_with_headers(
        &format!("{}/_reset", bedrock_url.trim_end_matches('/')),
        &[],
        &[],
    )
    .await;

    let drained = canvas_jobs::worker::drain(&env, "rust-smart-search-gate")
        .await
        .expect("drain delayed_jobs");
    let expected_drained = meta["expected_initial_jobs"].as_u64().unwrap() as usize;
    assert!(
        drained >= expected_drained,
        "expected >= {expected_drained} drained jobs, got {drained}"
    );
    let failed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM public.failed_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(failed, 0, "expected 0 failed_jobs rows");

    let stats_resp = canvas_web_core::canvas_http::get_with_headers(
        &format!("{}/_stats", bedrock_url.trim_end_matches('/')),
        &[],
    )
    .await
    .expect("fetch bedrock stats");
    let stats_json: V = serde_json::from_slice(&stats_resp.body).unwrap();
    let bedrock_calls = stats_json["count"].as_i64().unwrap_or(-1);
    let exp_bedrock_calls = rails["bedrock_calls"].as_i64().unwrap_or(-2);
    println!("SMART_SEARCH bedrock_calls: rust={bedrock_calls} rails={exp_bedrock_calls}");

    let mut diffs = Vec::new();
    if bedrock_calls != exp_bedrock_calls {
        diffs.push(format!(
            "bedrock_calls: exp={exp_bedrock_calls} got={bedrock_calls}"
        ));
    }

    for (label, info) in meta["courses"].as_object().unwrap() {
        let cid = info["course_id"].as_i64().unwrap();
        let exp = &rails["courses"][label];

        let asgn_embs: Vec<(String, i32, i64, String)> = sqlx::query_as(
            "SELECT a.title, e.version, e.root_account_id, e.embedding::text
             FROM assignment_embeddings e
             JOIN assignments a ON a.id = e.assignment_id
             WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
             ORDER BY a.title, e.version, e.embedding::text",
        )
        .bind(cid)
        .fetch_all(&pool)
        .await
        .unwrap();

        let disc_embs: Vec<(String, Option<String>, i32, i64, String)> = sqlx::query_as(
            "SELECT d.title, d.type, e.version, e.root_account_id, e.embedding::text
             FROM discussion_topic_embeddings e
             JOIN discussion_topics d ON d.id = e.discussion_topic_id
             WHERE d.context_type = 'Course' AND d.context_id = $1 AND d.workflow_state <> 'deleted'
             ORDER BY d.type NULLS FIRST, d.title, e.version, e.embedding::text",
        )
        .bind(cid)
        .fetch_all(&pool)
        .await
        .unwrap();

        let wiki_embs: Vec<(String, i32, i64, String)> = sqlx::query_as(
            "SELECT w.title, e.version, e.root_account_id, e.embedding::text
             FROM wiki_page_embeddings e
             JOIN wiki_pages w ON w.id = e.wiki_page_id
             WHERE w.context_type = 'Course' AND w.context_id = $1 AND w.workflow_state <> 'deleted'
             ORDER BY w.title, e.version, e.embedding::text",
        )
        .bind(cid)
        .fetch_all(&pool)
        .await
        .unwrap();

        let got = json!({
            "assignment_embeddings": asgn_embs,
            "discussion_topic_embeddings": disc_embs,
            "wiki_page_embeddings": wiki_embs,
        });
        println!(
            "SMART_SEARCH {label}: asgn={} disc={} wiki={}",
            asgn_embs.len(),
            disc_embs.len(),
            wiki_embs.len()
        );
        if got != *exp {
            diffs.push(format!("{label}:\n  EXP: {exp}\n  GOT: {got}"));
        }
    }

    if !diffs.is_empty() {
        panic!("SmartSearch parity gate diffs ({}):\n{}", diffs.len(), diffs.join("\n"));
    }
}

#[tokio::test]
#[ignore = "requires canvas_test_14_rust cloned from w4_instfs_gate.rb + w28-instfs-14"]
async fn instfs_attachment_storage_parity_on_same_db_copy() {
    let instfs_url = std::env::var("INSTFS_LOCAL_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:19214".into());
    assert!(
        instfs_url.starts_with("http://127.0.0.1:") || instfs_url.starts_with("http://localhost:"),
        "refusing non-local INSTFS_LOCAL_URL={instfs_url}"
    );
    let meta_path = std::env::var("INSTFS_GATE_META")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/instfs_gate_meta.json".into());
    let rails_path = std::env::var("INSTFS_GATE_RAILS")
        .unwrap_or_else(|_| "/scratch/wave28/jobs-courses-4/instfs_gate_rails.json".into());
    let meta: V = serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    let rails: V = serde_json::from_str(&std::fs::read_to_string(&rails_path).unwrap()).unwrap();

    static INSTFS_HANDLERS: std::sync::OnceLock<Vec<canvas_jobs::registry::WebHandlers>> =
        std::sync::OnceLock::new();
    canvas_jobs::registry::register_web(INSTFS_HANDLERS.get_or_init(|| {
        vec![canvas_jobs::registry::WebHandlers {
            tags: TAGS,
            perform: |env, call| Box::pin(perform(env, call)),
            on_permanent_failure: |env, call, err| Box::pin(on_permanent_failure(env, call, err)),
        }]
    }));

    let pool = test_pool().await;
    let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
    let now = chrono::Utc::now().naive_utc();
    let env = Env {
        pool: &pool,
        flags: &flags,
        local: true,
        now: &|| now,
    };

    // Verify instfs_enabled is active
    let (host, secret) = fs::instfs_enabled(&pool, true)
        .await
        .expect("instfs_enabled query")
        .expect("expected instfs_enabled=Some in InstFS gate");
    assert!(
        host.starts_with("http://127.0.0.1:") || host.starts_with("http://localhost:"),
        "refusing non-local instfs app_host={host}"
    );

    let drained = canvas_jobs::worker::drain(&env, "rust-instfs-gate")
        .await
        .expect("drain InstFS delayed_jobs");
    let expected_jobs = meta["expected_jobs"].as_u64().unwrap() as usize;
    assert_eq!(drained, expected_jobs, "expected {expected_jobs} drained jobs");
    let failed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM public.failed_jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(failed, 0, "expected 0 failed_jobs rows");

    let store = fs::LocalStore::from_env(true).unwrap();
    let mut diffs = Vec::new();

    // 1. Exported ContentExport attachment stored in InstFS
    let export_id = meta["export_id"].as_i64().unwrap();
    let (exp_state, exp_att_id): (String, Option<i64>) = sqlx::query_as(
        "SELECT workflow_state, attachment_id FROM content_exports WHERE id=$1",
    )
    .bind(export_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    if exp_state != "exported" {
        diffs.push(format!("export state: exp=exported got={exp_state}"));
    }
    let exp_att = files::attachment_by_id(&pool, exp_att_id.expect("export attachment_id"))
        .await
        .unwrap()
        .expect("export attachment row");
    assert!(
        exp_att.instfs_uuid.as_deref().is_some_and(|u| !u.is_empty()),
        "export attachment must have instfs_uuid"
    );
    let exp_bytes = store.read_attachment(&pool, &exp_att, now).await.expect("read export from InstFS");
    assert_eq!(exp_att.md5.as_deref(), Some(fs::sha512_hex(&exp_bytes).as_str()), "export md5 must be SHA-512");
    assert_eq!(exp_att.workflow_state.as_deref(), Some("processed"));
    {
        let mut za = ZipArchive::new(Cursor::new(&exp_bytes)).expect("valid export imscc zip");
        assert!(za.by_name("imsmanifest.xml").is_ok(), "export imscc must contain imsmanifest.xml");
    }

    // 2. CCWorker import reading InstFS-hosted .imscc and storing course files in InstFS
    let cc_cm_id = meta["cc_cm_id"].as_i64().unwrap();
    let cc_course_id = meta["cc_course_id"].as_i64().unwrap();
    let cc_state: String = sqlx::query_scalar("SELECT workflow_state FROM content_migrations WHERE id=$1")
        .bind(cc_cm_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    if cc_state != rails["cc_state"].as_str().unwrap() {
        diffs.push(format!("cc_state: exp={} got={cc_state}", rails["cc_state"]));
    }
    let cc_atts = sqlx::query_as::<_, files::AttachmentRow>(
        "SELECT * FROM attachments WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted' ORDER BY display_name",
    )
    .bind(cc_course_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut cc_summary = Vec::new();
    for att in &cc_atts {
        assert!(
            att.instfs_uuid.as_deref().is_some_and(|u| !u.is_empty()),
            "imported course attachment {} missing instfs_uuid",
            att.id
        );
        let b = store.read_attachment(&pool, att, now).await.expect("read imported att from InstFS");
        assert_eq!(att.md5.as_deref(), Some(fs::sha512_hex(&b).as_str()), "imported att md5 must be SHA-512");
        cc_summary.push(json!({
            "display_name": att.display_name,
            "size": b.len(),
            "sha512": fs::sha512_hex(&b),
            "has_instfs_uuid": att.instfs_uuid.is_some(),
        }));
    }
    if json!(cc_summary) != rails["cc_attachments"] {
        diffs.push(format!(
            "cc_attachments:\n  EXP: {}\n  GOT: {}",
            rails["cc_attachments"],
            json!(cc_summary)
        ));
    }

    // 3. CourseCopyWorker copying InstFS-hosted attachments preserves instfs_uuid + readability
    let copy_cm_id = meta["copy_cm_id"].as_i64().unwrap();
    let copy_course_id = meta["copy_course_id"].as_i64().unwrap();
    let copy_state: String = sqlx::query_scalar("SELECT workflow_state FROM content_migrations WHERE id=$1")
        .bind(copy_cm_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    if copy_state != rails["copy_state"].as_str().unwrap() {
        diffs.push(format!("copy_state: exp={} got={copy_state}", rails["copy_state"]));
    }
    let copy_atts = sqlx::query_as::<_, files::AttachmentRow>(
        "SELECT * FROM attachments WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted' ORDER BY display_name",
    )
    .bind(copy_course_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut copy_summary = Vec::new();
    for att in &copy_atts {
        assert!(
            att.instfs_uuid.as_deref().is_some_and(|u| !u.is_empty()),
            "copied course attachment {} missing instfs_uuid",
            att.id
        );
        let b = store.read_attachment(&pool, att, now).await.expect("read copied att from InstFS");
        copy_summary.push(json!({
            "display_name": att.display_name,
            "size": b.len(),
            "sha512": fs::sha512_hex(&b),
            "has_instfs_uuid": att.instfs_uuid.is_some(),
            "instfs_uuid_matches_source": att.instfs_uuid.as_deref() == meta["source_instfs_uuid"].as_str(),
        }));
    }
    if json!(copy_summary) != rails["copy_attachments"] {
        diffs.push(format!(
            "copy_attachments:\n  EXP: {}\n  GOT: {}",
            rails["copy_attachments"],
            json!(copy_summary)
        ));
    }

    // 4. Verify instfs_duplicate_file against local double produces a distinct UUID with identical bytes
    let src_uuid = exp_att.instfs_uuid.as_deref().unwrap();
    let dup_uuid = fs::instfs_duplicate_file(&host, &secret, src_uuid, now)
        .await
        .expect("instfs_duplicate_file");
    assert_ne!(dup_uuid, src_uuid);
    let mut dup_att = exp_att.clone();
    dup_att.instfs_uuid = Some(dup_uuid);
    let dup_bytes = fs::instfs_read_attachment(&dup_att, true, now)
        .await
        .expect("read duplicated InstFS file");
    assert_eq!(dup_bytes, exp_bytes);

    let stats_resp = canvas_web_core::canvas_http::get_with_headers(
        &format!("{}/_stats", instfs_url.trim_end_matches('/')),
        &[],
    )
    .await
    .expect("fetch instfs stats");
    println!("INSTFS stats: {}", String::from_utf8_lossy(&stats_resp.body));
    let stats_json: V = serde_json::from_slice(&stats_resp.body).unwrap();
    assert_eq!(stats_json["auth_failures"].as_i64(), Some(0), "expected 0 JWT auth failures");

    if !diffs.is_empty() {
        panic!("InstFS parity gate diffs ({}):\n{}", diffs.len(), diffs.join("\n"));
    }
}
