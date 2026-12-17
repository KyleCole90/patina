//! The part of `routes::assignments::duplicate` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/duplicate.rs.

use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};
use canvas_db::assignment_versions as av;

/// `assignment.duplicate(copy_title:, duplicate_wiki_page: false)` for `src_id` in
/// `course_id`; returns its id and any first version to write after the wiki page's.
pub async fn duplicate_assignment(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    src_id: i64,
    copy_title: &str,
    now: NaiveDateTime,
) -> Result<(i64, Option<String>), Fallback> {
    copy_assignment(call, course_id, root_account_id, src_id, copy_title, None, true, None, now).await
}

/// [`duplicate_assignment`] for a caller that knows `context.horizon_course?`:
/// a horizon course's copy gets the original's estimated duration; elsewhere
/// it has none. With `None`, load the feature here.
pub async fn duplicate_assignment_in(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    src_id: i64,
    copy_title: &str,
    horizon: Option<bool>,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let (id, _) = copy_assignment(
        call,
        course_id,
        root_account_id,
        src_id,
        copy_title,
        horizon,
        false,
        None,
        now,
    )
    .await?;
    Ok(id)
}

pub async fn copy_assignment(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    src_id: i64,
    copy_title: &str,
    horizon: Option<bool>,
    wiki_page: bool,
    insert: Option<(i32, Option<i64>)>,
    now: NaiveDateTime,
) -> Result<(i64, Option<String>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let horizon = match horizon {
        Some(h) => h,
        None => super::api_crud::course_feature_enabled(call, course_id, "horizon_course").await?,
    };
    // `should_duplicate_peer_review_sub`: the copy gets its own
    // `PeerReviewSubAssignment` when the course has the feature; without it the
    // copy has none (and `peer_review_count` 0)
    // Only DiscussionTopic#duplicate supplies discussion_topic_for_checkpoints.
    // A page or direct module assignment copies just the peer review child's
    // points, grading type and everyone dates, never its overrides.
    let pr_sub = if super::api_crud::course_feature_enabled(call, course_id, "peer_review_allocation_and_grading").await? {
        canvas_db::assignments_store::find_peer_review_sub_full(pool, src_id).await?
    } else {
        None
    };
    let processors = canvas_db::assignments_store::assignment_has_active_asset_processors(pool, src_id).await?
        && super::api_crud::context_feature_enabled(call, canvas_db::feature_flags::ContextRef::Account(root_account_id), "lti_asset_processor").await?;
    let quiz_tool = canvas_db::assignments_store::assignment_quiz_tool(pool, src_id).await?;
    let saved_early = pr_sub.is_some() || processors;
    let has_students = canvas_db::assignments_store::course_has_student_enrollments(pool, course_id).await?;
    let deprioritize = if has_students && call.ctx.app.test_mode {
        let gscope = canvas_policy::enrollment_facts::GroupScope {
            courses: vec![canvas_policy::ids::CourseId(course_id)],
            ..Default::default()
        };
        let mut perm = super::CwPerm::load(call, &gscope, &canvas_policy::coursework_facts::CourseworkScope::default()).await?;
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments")).await?
    } else {
        false
    };

    // the copy's first save runs `update_attachment_associations` for the
    // description, as `saving_user` (the duplicating user)
    let description = match av::load_attrs(pool, src_id).await?.get("description") {
        Some(canvas_core::yaml::Value::Str(d)) => Some(d.clone()),
        _ => None,
    };
    let associations =
        super::api_crud::plan_description_associations(call, description.as_deref(), None, course_id, root_account_id).await?;

    let new_id = canvas_db::assignments_store::insert_duplicate_assignment(pool, src_id, copy_title, now).await?;
    if let Some((tool, ref version)) = quiz_tool {
        let context = canvas_db::assignments_store::duplicate_quiz_tag(pool, src_id, new_id, now).await?;
        if version.as_deref() == Some("1.3") {
            super::api_crud::create_primary_link(pool, new_id, root_account_id, tool, &context, None, now)
                .await.map_err(Fallback::after_write)?;
        }
        if has_students {
            sync_quiz_tag(call, course_id, root_account_id, new_id, deprioritize, now).await?;
        }
    }
    canvas_db::outcomes_rubrics_writes::duplicate_assignment_rubric(pool, src_id, new_id, now).await?;
    // `Assignment#touch_assignment_group` after the copy's save
    canvas_db::assignments_store::touch_assignment_group_of(pool, new_id, now).await?;
    associations
        .apply(&crate::user_content::Req::from(call), new_id)
        .await
        .map_err(|_| crate::api::Fallback::AFTER_WRITE)?;
    if horizon {
        canvas_db::modules_rows::copy_estimated_duration(pool, "assignment_id", src_id, new_id, root_account_id, now).await?;
    }
    if pr_sub.is_some() {
        let count = canvas_db::modules_rows::pr_parent_fields(pool, src_id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?
            .peer_review_count;
        canvas_db::modules_rows::set_assignment_peer_review_count(pool, new_id, count).await?;
    }
    canvas_db::assignments_store::create_default_post_policy(pool, course_id, new_id, root_account_id, now).await?;
    // version 1: a new record's yaml (`created_at` and `updated_at` one `Time`).
    // With a peer review sub, `duplicate` saves the copy before it sets the
    // unpublished state, `duplicate_of` and `post_to_sis`; the caller's save
    // writes version 2.
    let mut attrs = av::load_attrs(pool, new_id).await.map_err(crate::api::Fallback::after_write)?;
    let first = if saved_early {
        let src = av::load_attrs(pool, src_id).await.map_err(crate::api::Fallback::after_write)?;
        let mut early = attrs.clone();
        for col in ["workflow_state", "post_to_sis"] {
            early.set(col, src.get(col).cloned().ok_or(crate::api::Fallback::AFTER_WRITE)?);
        }
        early.set("duplicate_of_id", canvas_core::yaml::Value::Nil);
        early
    } else {
        attrs.clone()
    };
    // WikiPage#duplicate saves both records together. Its version precedes
    // the assignment's unless the peer review service saved the parent early.
    let deferred = if wiki_page && !saved_early {
        Some(first.new_record_version_yaml())
    } else {
        av::insert_version_now(pool, new_id, &first.new_record_version_yaml(), now).await?;
        None
    };
    if let Some((pos, group)) = insert {
        canvas_db::assignments_submittable::position_assignment_copy(pool, new_id, pos, course_id, group).await?;
        attrs = av::load_attrs(pool, new_id).await.map_err(Fallback::after_write)?;
    }
    // `PeerReview::PeerReviewCreatorService.call(parent_assignment: result, ...)`
    // with the original's points, grading type and dates, then `duplicate_of`
    let mut recompute = vec![new_id];
    if let Some(sub) = &pr_sub {
        let p = canvas_db::modules_rows::pr_parent_fields(pool, new_id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let src_workflow = canvas_db::modules_rows::pr_parent_fields(pool, src_id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?
            .workflow_state;
        let plan = super::peer_review_crud::PlannedPeerReviewSync {
            mode: super::peer_review_crud::PeerReviewSyncMode::Create,
            points_possible: sub.points_possible,
            grading_type: sub.grading_type.clone().unwrap_or_else(|| "points".into()),
            due_at: sub.due_at,
            unlock_at: sub.unlock_at,
            lock_at: sub.lock_at,
            overrides: None,
        };
        let applied = super::peer_review_crud::apply_peer_review_sync(
            pool,
            &super::peer_review_crud::ParentRowForPrSync {
                id: new_id,
                course_id,
                root_account_id,
                assignment_group_id: p.assignment_group_id,
                title: p.title.as_deref().unwrap_or(""),
                description: p.description.as_deref(),
                workflow_state: &src_workflow,
                omit_from_final_grade: p.omit_from_final_grade,
                peer_reviews: p.peer_reviews,
                automatic_peer_reviews: p.automatic_peer_reviews,
                peer_review_count: p.peer_review_count,
                peer_reviews_due_at: p.peer_reviews_due_at.map(Into::into),
                peer_reviews_assigned: p.peer_reviews_assigned,
                intra_group_peer_reviews: p.intra_group_peer_reviews,
                anonymous_peer_reviews: p.anonymous_peer_reviews,
                peer_review_submission_required: p.peer_review_submission_required,
                peer_review_across_sections: p.peer_review_across_sections,
                group_category_id: p.group_category_id,
            },
            &plan,
            now,
        )
        .await?;
        let sub_id = applied.pr_sub_id;
        canvas_db::assignments_store::create_default_post_policy(pool, course_id, sub_id, root_account_id, now).await?;
        let sub_attrs = av::load_attrs(pool, sub_id).await.map_err(crate::api::Fallback::after_write)?;
        canvas_db::modules_rows::set_assignment_duplicate_of(pool, sub_id, sub.id, now).await?;
        let sub_final = av::load_attrs(pool, sub_id).await.map_err(crate::api::Fallback::after_write)?;
        let mut tx = pool.begin().await?;
        av::insert_version(&mut tx, sub_id, &sub_attrs.new_record_version_yaml(), now).await?;
        av::insert_version(&mut tx, sub_id, &sub_final.version_yaml(&[]), now).await?;
        // the caller's `save!` of the unpublished copy
        av::insert_version(&mut tx, new_id, &attrs.version_yaml(&[]), now).await?;
        tx.commit().await?;
        if sub.due_at.is_some() && canvas_db::quizzes_store::course_active_now(pool, course_id, now).await? {
            canvas_db::assignments_store::sync_due_date_smart_alert_for_type(
                pool, "PeerReviewSubAssignment", sub_id, root_account_id, sub.due_at, now,
            ).await?;
        }
        recompute.push(sub_id);
    }
    canvas_db::assignments_store::copy_assignment_integrations(pool, src_id, new_id, processors, now).await?;
    if processors && pr_sub.is_none() {
        av::insert_version_now(pool, new_id, &attrs.version_yaml(&[]), now).await?;
    }
    // `update_cached_due_dates` on a new record
    if has_students && call.ctx.app.test_mode {
        for aid in &recompute {
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id,
                    root_account_id,
                    assignment_ids: std::slice::from_ref(aid),
                    update_grades: true,
                    deprioritize_nonactive: deprioritize,
                    checkpoints: false,
                    executing_user: None,
                    late_policy: true,
                },
                now,
            )
            .await?;
        }
    } else if has_students {
        super::enqueue_slm_recompute(pool, course_id, recompute, false, call.ctx.login.as_ref().map(|l| l.user.id), "rust:assignment#duplicate", now).await?;
    }
    // the copy is unpublished: `workflow_change_refresh_content_partication_counts`
    if quiz_tool.is_none() {
        super::refresh_participation_counts(pool, course_id, 1, now).await?;
    }
    Ok((new_id, deferred))
}

/// Saving the quiz tag recomputes dues and resaves the submissions
/// created for a pointed assignment.
pub async fn sync_quiz_tag(
    call: &Call, course_id: i64, root_account_id: i64, new_id: i64, deprioritize: bool, now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    super::api_crud::quiz_tag_recompute(call, course_id, root_account_id, new_id, deprioritize, now).await?;
    if call.ctx.app.test_mode && !matches!(av::load_attrs(pool, new_id).await?.get("points_possible"), None | Some(canvas_core::yaml::Value::Nil)) {
        let manual = canvas_db::assignments_store::assignment_post_manually(pool, course_id, new_id).await?;
        for sid in canvas_db::assignments_store::assignment_submission_ids(pool, new_id).await? {
            canvas_db::submissions_grading::resave_submission(pool, sid, manual, false, "MISSING", now)
                .await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}
