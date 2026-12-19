//! The part of `routes::submissions::updates` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions/updates.rs.

use canvas_db::submissions_grading as sg;
use canvas_db::submissions_grading::GradeError;
use serde_json::{Value, json};
use crate::api::Fallback;

/// Mirror `Submission` `after_save` delayed jobs (`app/models/submission.rb`):
/// - `touch_graders` -> `Course#clear_todo_list_cache_later(:admins)` (15s future singleton)
/// - `update_assignment` -> `Submission#context_module_action` (immediate singleton)
pub async fn enqueue_submission_save_jobs(
    pool: &canvas_db::PgPool,
    course_id: i64,
    sub_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    enqueue_save_jobs(pool, course_id, sub_ids, true, now).await
}

/// The save jobs of a second `Submission` save in the same request: Rails
/// upserts the singletons again, which uses up job ids.
pub async fn enqueue_repeat_submission_save_jobs(
    pool: &canvas_db::PgPool,
    course_id: i64,
    sub_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    enqueue_save_jobs(pool, course_id, sub_ids, false, now).await
}

async fn enqueue_save_jobs(
    pool: &canvas_db::PgPool,
    course_id: i64,
    sub_ids: &[i64],
    dedupe: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::queue::OnConflict;
    use canvas_jobs::ruby::{
        PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender, enqueue, shard_id_from_default,
    };

    if sub_ids.is_empty() {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let cgid = canvas_core::id::GlobalId(course_id);
    let (local_course, job_shard) = if cgid.shard() == 0 {
        (course_id, default_shard)
    } else {
        (cgid.local(), cgid.shard())
    };
    let shard_id = shard_id_from_default(job_shard);
    let to_gid = |id: i64| canvas_db::shards::global_id(default_shard, id);
    let mut tx = canvas_db::shards::job_transaction(pool).await?;

    let clear_job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Course", local_course, "clear_todo_list_cache")
            .arg(RubyValue::Symbol("admins".into()))
            .sender(Sender::SelfObject),
    );
    let clear_opts = RubyOptions {
        run_at: Some(now + chrono::TimeDelta::seconds(15)),
        singleton: Some(format!("course_clear_cache_{}_admins", to_gid(course_id))),
        on_conflict: Some(OnConflict::Patient),
        shard_id,
        ..RubyOptions::default()
    };
    let clear_singleton = format!("course_clear_cache_{}_admins", to_gid(course_id));
    if !(dedupe && canvas_db::submission_callbacks::enqueued_in_request(&clear_singleton)) {
        enqueue(&mut tx, &clear_job, &clear_opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    let mut seen = std::collections::HashSet::with_capacity(sub_ids.len());
    for &sub_id in sub_ids {
        if !seen.insert(sub_id) {
            continue;
        }
        let sgid = canvas_core::id::GlobalId(sub_id);
        let local_sub = if sgid.shard() == 0 { sub_id } else { sgid.local() };
        let mod_job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("Submission", local_sub, "context_module_action")
                .sender(Sender::SelfObject),
        );
        let mod_singleton = format!("submission_context_module_action_{}", to_gid(sub_id));
        if dedupe && canvas_db::submission_callbacks::enqueued_in_request(&mod_singleton) {
            continue;
        }
        let mod_opts = RubyOptions {
            singleton: Some(mod_singleton),
            on_conflict: Some(OnConflict::Patient),
            shard_id,
            ..RubyOptions::default()
        };
        enqueue(&mut tx, &mod_job, &mod_opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(())
}

/// Mirror `Submission#find_or_create_provisional_grade!` & `ModeratedGrading::ProvisionalGrade` callbacks.
#[allow(clippy::too_many_arguments)]
pub async fn ensure_provisional_grade(
    pool: &canvas_db::PgPool,
    sga: &canvas_db::speedgrader_rows::SgAssignment,
    course_id: i64,
    sub_id: i64,
    scorer_id: i64,
    is_final: bool,
    grade_input: Option<(&str, bool)>,
    now: chrono::NaiveDateTime,
) -> Result<canvas_db::speedgrader_rows::ProvisionalGradeRow, GradeError> {
    use crate::routes::speedgrader::common as sgc;
    use canvas_db::speedgrader_rows as sgdb;

    let pgs = sgdb::provisional_grades_for_submission(pool, sub_id).await?;
    let existing = if is_final {
        pgs.iter().find(|p| p.r#final).cloned()
    } else {
        pgs.iter()
            .find(|p| !p.r#final && p.scorer_id == scorer_id)
            .cloned()
    };

    if existing.is_none() {
        if is_final && !pgs.iter().any(|p| !p.r#final) {
            return Err(GradeError::BadRequest(
                "Cannot give a final mark for a student with no other provisional grades".into(),
            ));
        }
        if !is_final {
            let graders = sgdb::moderation_graders_for_assignment(pool, sga.id).await?;
            // `ensure_grader_can_adjudicate`: taking a slot raises
            // `MaxGradersReachedError` once `provisional_moderation_graders`
            // (slot holders but the final grader) reach `grader_count`; the final
            // grader is exempt. After that the per-submission check passes.
            let is_final_grader = sga.final_grader_id == Some(scorer_id);
            let holds_slot = graders.iter().any(|g| g.user_id == scorer_id && g.slot_taken);
            let provisional = graders
                .iter()
                .filter(|g| g.slot_taken && Some(g.user_id) != sga.final_grader_id)
                .count() as i32;
            if !is_final_grader && !holds_slot && provisional >= sga.grader_count {
                return Err(GradeError::Forbidden(
                    "The maximum number of graders has been reached for this assignment.".into(),
                ));
            }
            if let Some(g) = graders.iter().find(|g| g.user_id == scorer_id) {
                if !g.slot_taken {
                    // write-safety: Rails' rerun finds the slot taken
                    sgdb::update_moderation_grader_slot(pool, g.id, true, now).await?;
                }
            } else {
                let existing_ids: Vec<String> =
                    graders.iter().map(|g| g.anonymous_id.clone()).collect();
                let anon = sgc::generate_anonymous_id(&existing_ids);
                // write-safety: Rails' rerun finds the grader
                sgdb::create_moderation_grader(pool, sga.id, scorer_id, &anon, true, now).await?;
            }
        }
    }

    let mut before: Option<sgdb::ProvisionalGradeRow> = None;
    let (pg, created) = if let Some((grade_str, prefer_points_over_scheme)) = grade_input {
        let ga = sg::load_grading_assignment(pool, sga.id)
            .await?
            .ok_or(GradeError::NotFound)?;
        let gc = sg::load_grading_course(pool, course_id)
            .await?
            .ok_or(GradeError::NotFound)?;
        let gs = sg::resolve_grading_standard_or_default(pool, &ga, &gc, now).await?;
        let (computed_grade, computed_score) = sg::compute_grade_and_score(
            Some(grade_str),
            None,
            ga.points_possible,
            ga.grading_type.as_deref().unwrap_or("points"),
            &gs,
            prefer_points_over_scheme,
        );
        if let Some(ex) = existing {
            before = Some(ex.clone());
            let updated = sgdb::update_provisional_grade_score(
                pool,
                ex.id,
                computed_score,
                computed_grade.as_deref(),
                Some(now),
                now,
            )
            .await?;
            (updated, false)
        } else {
            let inserted = sgdb::insert_provisional_grade(
                pool,
                sub_id,
                scorer_id,
                is_final,
                computed_score,
                computed_grade.as_deref(),
                Some(now),
                Some(sga.anonymous_grading),
                now,
            )
            .await?;
            (inserted, true)
        }
    } else if let Some(ex) = existing {
        return Ok(ex);
    } else {
        let inserted = sgdb::insert_provisional_grade(
            pool,
            sub_id,
            scorer_id,
            is_final,
            None,
            None,
            None,
            Some(sga.anonymous_grading),
            now,
        )
        .await?;
        (inserted, true)
    };

    sgdb::touch_submissions_on_shard(pool, &[sub_id], now).await?;
    sgdb::delete_non_permanent_moderation_ignores(pool, sga.id).await?;
    if sga.moderated_grading || sga.anonymous_grading {
        // `create_provisional_grade_created_event` / `..._updated_event`:
        // the auditable attributes, or their saved changes, plus the id
        let t = |v: Option<chrono::NaiveDateTime>| v.map(|d| d.and_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string());
        let (ev, payload) = match &before {
            None => ("provisional_grade_created", json!({
                "id": pg.id,
                "score": pg.score,
                "grade": pg.grade,
                "graded_at": t(pg.graded_at),
                "final": pg.r#final,
                "source_provisional_grade_id": pg.source_provisional_grade_id,
                "graded_anonymously": pg.graded_anonymously,
                "scorer_id": pg.scorer_id,
            })),
            Some(ex) => {
                let mut m = serde_json::Map::new();
                if ex.score != pg.score {
                    m.insert("score".into(), json!([ex.score, pg.score]));
                }
                if ex.grade != pg.grade {
                    m.insert("grade".into(), json!([ex.grade, pg.grade]));
                }
                if ex.graded_at != pg.graded_at {
                    m.insert("graded_at".into(), json!([t(ex.graded_at), t(pg.graded_at)]));
                }
                m.insert("id".into(), json!(pg.id));
                ("provisional_grade_updated", Value::Object(m))
            }
        };
        if created || before.as_ref().is_some_and(|ex| ex.score != pg.score || ex.grade != pg.grade || ex.graded_at != pg.graded_at) {
            sgdb::create_moderation_event_on(pool, sga.id, Some(sub_id), scorer_id, ev, &payload.to_string(), now).await?;
        }
    }
    Ok(pg)
}

/// SubmissionComment#on_create_send_to_streams sends a student's comment
/// to Course#instructors_in_charge_of, and anyone else's to the student.
pub async fn comment_instructors(call: &crate::api::Call, course: i64, student: i64) -> Result<Vec<i64>, Fallback> {
    use super::SubPerm;
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{CourseId, UserId};
    let ids =
        canvas_db::graphql_wave6::instructor_candidates_for_student(call.ctx.app.db.default_pool(), course, student)
            .await?;
    if ids.is_empty() {
        return Ok(ids);
    }
    let scope = GroupScope {
        users: ids.iter().copied().map(UserId).collect(),
        courses: vec![CourseId(course)],
        ..Default::default()
    };
    let mut perm = SubPerm::load(call, &scope, &Default::default(), None).await?;
    perm.ask(|p| {
        let course = &p.facts.courses[&CourseId(course)];
        ids.iter()
            .copied()
            .filter(|id| {
                let user = Some(UserId(*id));
                p.grants(course, user, "view_all_grades") || p.grants(course, user, "manage_grades")
            })
            .collect()
    })
    .await
}

/// Port of `Attachment.copy_attachments_to_submissions_folder(course, attachments)`.
pub async fn copy_attachments_to_submissions_folder(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_name: &str,
    fallback_root_account_id: i64,
    attachments: &[sg::SubmitAttachmentRow],
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, canvas_db::Error> {
    let mut out = Vec::with_capacity(attachments.len());
    for att in attachments {
        let in_subs_folder = att
            .folder_submission_context_code
            .as_deref()
            .is_some_and(|s| !s.is_empty());
        if in_subs_folder && !sg::attachment_used_in_submission_history(pool, course_id, att).await? {
            out.push(att.id);
            continue;
        }
        let Some(ctx_type) = att.context_type.as_deref() else {
            out.push(att.id);
            continue;
        };
        let Some(ctx_id) = att.context_id else {
            out.push(att.id);
            continue;
        };
        if ctx_type != "User" && ctx_type != "Group" {
            out.push(att.id);
            continue;
        }
        let target_folder_id = sg::get_or_create_submissions_folder(
            pool,
            ctx_type,
            ctx_id,
            att.root_account_id.unwrap_or(fallback_root_account_id),
            course_id,
            course_name,
            now,
        )
        .await?;
        let key = crate::routes::migrations::cc_create_key(&format!("attachment_{}", att.id), "", false);
        let new_id = canvas_db::assignments_store::copy_attachment_to_folder(
            pool, att.id, ctx_type, ctx_id, target_folder_id, att.root_account_id.unwrap_or(fallback_root_account_id),
            false, &key, &crate::file_store::generate_uuid(), now,
        )
        .await?;
        let copy = canvas_db::files_store::attachment_by_id(pool, new_id)
            .await?
            .ok_or(canvas_db::Error::RowNotFound)?;
        crate::file_store::handle_duplicates(pool, &copy, "rename", None, now).await?;
        canvas_db::files_store::touch_context(pool, ctx_type, ctx_id, now).await?;
        out.push(new_id);
    }
    Ok(out)
}
