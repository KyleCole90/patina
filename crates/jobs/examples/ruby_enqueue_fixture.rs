//! Gate 1 & 2 helper binary: connects to `DATABASE_URL`, reads a seeded-world
//! JSON file (`--fixture <path>`) and enqueues one named Ruby job shape
//! (`--case <name>`) using `canvas_jobs::ruby`. Prints the enqueued job id(s)
//! as JSON on stdout.

use canvas_jobs::progress;
use canvas_jobs::queue::{OnConflict, Strand, priority};
use canvas_jobs::ruby::{
    self, BatchItem, PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender, Target,
};
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use serde::Deserialize;
use sqlx::PgPool;

#[derive(Deserialize)]
struct Fixture {
    account_id: i64,
    term_id: i64,
    course_id: i64,
    legacy_course_id: i64,
    user_id: i64,
    student_id: i64,
    admin_id: i64,
    assignment_id: i64,
    legacy_assignment_id: i64,
    auditable_assignment_id: i64,
    group_id: i64,
    progress_id: i64,
    attachment_id: i64,
    error_report_id: i64,
    message_id: i64,
    migration_id: i64,
    group_category_id: i64,
    future_run_at: String,
    future_expires_at: String,
    batch_priority: i32,
}

fn parse_dt(s: &str) -> NaiveDateTime {
    DateTime::parse_from_rfc3339(s).expect("valid rfc3339").naive_utc()
}

fn now_utc() -> NaiveDateTime {
    let t = Utc::now().naive_utc();
    t - TimeDelta::nanoseconds(i64::from(t.and_utc().timestamp_subsec_nanos() % 1000))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let mut fixture_path = None;
    let mut case_name = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--fixture" => {
                i += 1;
                fixture_path = args.get(i).cloned();
            }
            "--case" => {
                i += 1;
                case_name = args.get(i).cloned();
            }
            other => return Err(format!("unknown arg: {other}").into()),
        }
        i += 1;
    }
    let fixture: Fixture = serde_json::from_str(&std::fs::read_to_string(
        fixture_path.ok_or("missing --fixture")?,
    )?)?;
    let case = case_name.ok_or("missing --case")?;
    let url = std::env::var("DATABASE_URL")?;
    let pool = PgPool::connect(&url).await?;
    let shard = canvas_db::default_shard_id(&pool).await?;
    let shard_id = ruby::shard_id_from_default(shard);
    let gid = |id: i64| shard * 10_000_000_000_000 + id;
    let now = now_utc();
    let mut conn = pool.acquire().await?;

    let mut ids: Vec<Option<i64>> = Vec::new();
    match case.as_str() {
        "performable_method_ar" => {
            let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "User",
                fixture.user_id,
                "update_root_account_ids",
            ));
            let opts = RubyOptions { shard_id, ..RubyOptions::default() };
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "performable_method_class_priority" => {
            let (job, opts) = ruby::content_zipper_process_attachment(fixture.attachment_id, shard_id);
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "performable_method_module" => {
            let job = RubyJob::PerformableMethod(PerformableMethod::on_module("Api", "jsonapi_paginate"));
            let opts = RubyOptions { shard_id, ..RubyOptions::default() };
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "course_recompute_student_scores" => {
            let (job, opts) = ruby::course_recompute_student_scores(
                fixture.course_id,
                gid(fixture.course_id),
                None,
                None,
                true,
                shard_id,
            );
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "enrollment_term_recompute_n_strand" => {
            let (job, opts) = ruby::enrollment_term_recompute_scores_for_batch(
                fixture.term_id,
                fixture.course_id,
                fixture.course_id,
                true,
                &format!("GradingPeriodGroup:{}", gid(fixture.group_id)),
                shard_id,
            );
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "n_strand_with_setting" => {
            let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "User",
                fixture.user_id,
                "update_root_account_ids",
            ));
            let opts = RubyOptions {
                strand: Strand::N("test_nstrand".into(), Some(gid(fixture.account_id).to_string())),
                shard_id,
                ..RubyOptions::default()
            };
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "grading_period_group_cleanup_strand" => {
            let (job, opts) = ruby::grading_period_group_cleanup_and_recompute(
                fixture.group_id,
                gid(fixture.account_id),
                None,
                shard_id,
            );
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "submission_lifecycle_manager_object" => {
            let (job, opts) = ruby::submission_lifecycle_manager_recompute_course(
                fixture.legacy_course_id,
                gid(fixture.legacy_course_id),
                vec![fixture.legacy_assignment_id, fixture.auditable_assignment_id],
                vec![fixture.auditable_assignment_id],
                false,
                Some(fixture.admin_id),
                "diff_test",
                true,
                shard_id,
            );
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "singleton_use_earliest" => {
            let t1 = parse_dt(&fixture.future_run_at);
            let t2 = t1 - TimeDelta::seconds(60);
            let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "User",
                fixture.user_id,
                "update_root_account_ids",
            ));
            let opts1 = RubyOptions {
                singleton: Some("diff_singleton_earliest".into()),
                run_at: Some(t1),
                shard_id,
                ..RubyOptions::default()
            };
            let opts2 = RubyOptions {
                singleton: Some("diff_singleton_earliest".into()),
                run_at: Some(t2),
                on_conflict: Some(OnConflict::UseEarliest),
                shard_id,
                ..RubyOptions::default()
            };
            ids.push(ruby::enqueue(&mut conn, &job, &opts1, now).await.unwrap().id());
            ids.push(ruby::enqueue(&mut conn, &job, &opts2, now).await.unwrap().id());
        }
        "singleton_patient" => {
            let t1 = parse_dt(&fixture.future_run_at);
            let t2 = t1 - TimeDelta::seconds(60);
            let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "User",
                fixture.user_id,
                "update_root_account_ids",
            ));
            let opts1 = RubyOptions {
                singleton: Some("diff_singleton_patient".into()),
                run_at: Some(t1),
                shard_id,
                ..RubyOptions::default()
            };
            let opts2 = RubyOptions {
                singleton: Some("diff_singleton_patient".into()),
                run_at: Some(t2),
                on_conflict: Some(OnConflict::Patient),
                shard_id,
                ..RubyOptions::default()
            };
            ids.push(ruby::enqueue(&mut conn, &job, &opts1, now).await.unwrap().id());
            ids.push(ruby::enqueue(&mut conn, &job, &opts2, now).await.unwrap().id());
        }
        "singleton_overwrite" => {
            let t1 = parse_dt(&fixture.future_run_at);
            let t2 = t1 + TimeDelta::seconds(60);
            let job1 = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "User",
                fixture.user_id,
                "update_root_account_ids",
            ));
            let job2 = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "User",
                fixture.student_id,
                "update_root_account_ids",
            ));
            let opts1 = RubyOptions {
                singleton: Some("diff_singleton_overwrite".into()),
                run_at: Some(t1),
                shard_id,
                ..RubyOptions::default()
            };
            let opts2 = RubyOptions {
                singleton: Some("diff_singleton_overwrite".into()),
                run_at: Some(t2),
                on_conflict: Some(OnConflict::Overwrite),
                shard_id,
                ..RubyOptions::default()
            };
            ids.push(ruby::enqueue(&mut conn, &job1, &opts1, now).await.unwrap().id());
            ids.push(ruby::enqueue(&mut conn, &job2, &opts2, now).await.unwrap().id());
        }
        "future_run_at_and_expires_at" => {
            let (job, mut opts) = ruby::error_report_send_to_external(fixture.error_report_id, shard_id);
            opts.run_at = Some(parse_dt(&fixture.future_run_at));
            opts.expires_at = Some(parse_dt(&fixture.future_expires_at));
            opts.max_attempts = 5;
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "progress_work_bulk_update" => {
            let prog = progress::find(&mut conn, fixture.progress_id).await?.ok_or("progress not found")?;
            let target = Target::Object {
                class: "Enrollment::BulkUpdate".into(),
                ivars: vec![
                    (
                        RubyValue::Str("context".into()),
                        RubyValue::ActiveRecord { class: "Account".into(), id: fixture.account_id },
                    ),
                    (
                        RubyValue::Str("current_user".into()),
                        RubyValue::ActiveRecord { class: "User".into(), id: fixture.admin_id },
                    ),
                ],
            };
            let opts = RubyOptions {
                priority: priority::NORMAL,
                max_attempts: 1,
                shard_id,
                ..RubyOptions::default()
            };
            let res = ruby::progress_process_job(
                &mut conn,
                &prog,
                target,
                "bulk_enrollment",
                vec![],
                vec![
                    ("user_ids".into(), RubyValue::Array(vec![RubyValue::Int(fixture.user_id)])),
                    ("course_ids".into(), RubyValue::Array(vec![RubyValue::Int(fixture.course_id)])),
                ],
                opts,
                false,
                now,
            )
            .await
            .unwrap();
            ids.push(res.id());
        }
        "sis_batch_work" => {
            let (job, opts) = ruby::sis_batch_queue_job_for_account(
                fixture.account_id,
                gid(fixture.account_id),
                None,
                shard_id,
            );
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "message_deliver_worker" => {
            let job = RubyJob::MessageDeliverWorker { message_id: fixture.message_id };
            let opts = RubyOptions {
                priority: 25,
                max_attempts: 15,
                run_at: Some(parse_dt(&fixture.future_run_at)),
                shard_id,
                ..RubyOptions::default()
            };
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "message_dispatcher_batch" => {
            let job = RubyJob::MessageDispatcher(
                PerformableMethod::on_class("MessageDispatcher", "deliver_batch").arg(
                    RubyValue::Array(vec![
                        RubyValue::ActiveRecord { class: "Message".into(), id: fixture.message_id },
                    ]),
                ),
            );
            let opts = RubyOptions {
                priority: 25,
                max_attempts: 15,
                run_at: Some(parse_dt(&fixture.future_run_at)),
                shard_id,
                ..RubyOptions::default()
            };
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "migration_worker" => {
            let job = RubyJob::MigrationWorker {
                class: "Canvas::Migration::Worker::CourseCopyWorker".into(),
                migration_id: fixture.migration_id,
            };
            let opts = RubyOptions {
                priority: priority::LOW,
                strand: Strand::One(format!("cm_{}", fixture.migration_id)),
                shard_id,
                ..RubyOptions::default()
            };
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "group_category_assign" => {
            let (job, opts) = ruby::group_category_assign_unassigned_members(
                fixture.group_category_id,
                false,
                Some(fixture.admin_id),
                shard_id,
            );
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        "delayed_batch_serial" => {
            let items = vec![
                BatchItem {
                    job: RubyJob::PerformableMethod(
                        PerformableMethod::on_record("User", fixture.user_id, "update_root_account_ids")
                            .sender(Sender::Other),
                    ),
                    opts: RubyOptions { shard_id, ..RubyOptions::default() },
                },
                BatchItem {
                    job: RubyJob::PerformableMethod(
                        PerformableMethod::on_record(
                            "Course",
                            fixture.course_id,
                            "recompute_student_scores_without_send_later",
                        )
                        .arg(RubyValue::Nil)
                        .kwarg("grading_period_id", RubyValue::Nil)
                        .kwarg("update_all_grading_period_scores", RubyValue::Bool(true))
                        .sender(Sender::Other),
                    ),
                    opts: RubyOptions { shard_id, ..RubyOptions::default() },
                },
            ];
            let res = ruby::enqueue_serial_batch(
                &mut conn,
                items,
                Some(fixture.batch_priority),
                now,
                shard_id,
            )
            .await
            .unwrap();
            ids.extend(res.into_iter().map(|e| e.id()));
        }
        "negative_control_bad_tag" => {
            // Deliberately emit a bogus method name & wrong ActiveRecord class to verify
            // both Gate 1 diff catches it and Gate 2 Delayed::Worker rejects it.
            let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
                "User",
                fixture.user_id,
                "no_such_method_for_negative_control",
            ));
            let opts = RubyOptions { shard_id, ..RubyOptions::default() };
            ids.push(ruby::enqueue(&mut conn, &job, &opts, now).await.unwrap().id());
        }
        other => return Err(format!("unknown case: {other}").into()),
    }

    let _ = fixture.assignment_id;
    println!("{}", serde_json::json!({ "ids": ids }));
    Ok(())
}
