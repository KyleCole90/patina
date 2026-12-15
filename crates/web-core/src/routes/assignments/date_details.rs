//! The part of `routes::assignments::date_details` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/date_details.rs.

use std::collections::HashMap;
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::super::courses::{Outcome, english, english_context, find_course, require_user, unauthorized};
use super::{CwPerm, all_day_interpretation, param_to_bool, parse_id, strip_json};
use crate::api::{ApiError, Call, Fallback, Param};

/// `update_ungraded_discussion`: the date details update for a topic with only
/// `assignment_overrides` in its params.
pub async fn update_discussion_overrides(call: Call, course_id: i64, topic_id: i64) -> Outcome {
    update_discussion_action(call, course_id.to_string(), topic_id.to_string(), None, DiscussionAction::SaveTopic).await
}

/// GraphQL saves the topic and overrides in a single transaction. Check
/// the override batch before any writes to preserve rollback on failure.
pub async fn validate_discussion_overrides(call: Call, course_id: i64, topic_id: i64) -> Outcome {
    update_discussion_action(call, course_id.to_string(), topic_id.to_string(), None, DiscussionAction::ValidateTopic).await
}

/// The checks `update_discussion_overrides` makes on its `assignment_overrides`,
/// for a topic not created yet: nothing is written.
pub async fn check_new_topic_overrides(
    call: &Call,
    course_id: i64,
) -> Result<Option<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let sec_ids = store::active_course_section_ids(pool, course_id).await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course_id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
    let result = super::overrides::try_prepare_sync_object_overrides(
        pool,
        course_id,
        vec![],
        None,
        false,
        false,
        call.params.value("assignment_overrides"),
        &mut perm,
        me,
        &super::overrides::ZoneNow::of(&call.ctx).await?,
    )
    .await?;
    Ok(result.err())
}

/// `quiz[assignment_overrides]` for `Quizzes::QuizzesController#update`: planned
/// before the quiz saves (`prepare_assignment_overrides_for_batch_update`) and
/// applied after it (`perform_batch_update_assignment_overrides`).
pub struct QuizOverrideBatch(pub super::overrides::PreparedOverrideSync);

impl QuizOverrideBatch {
    pub async fn closed_grading_period_error(
        &self,
        pool: &canvas_db::PgPool,
        periods: &[canvas_db::quizzes_store::GradingPeriodRow],
        now: NaiveDateTime,
    ) -> Result<Option<&'static str>, Fallback> {
        self.0.closed_grading_period_error(pool, periods, now).await
    }


    /// `@overrides_affected`
    pub fn affected_count(&self) -> usize {
        self.0.affected_count()
    }

    /// `assignment_overrides_due_date_ok?(prepared_batch)` once a due date is
    /// required: no batch row, and no other override of the assignment that is
    /// not deleted, overrides the due date to blank.
    pub async fn sis_due_dates_ok(&self, pool: &canvas_db::PgPool, assignment_id: i64) -> Result<bool, Fallback> {
        let (ids, rows) = self.0.sis_due_rows();
        if rows.iter().any(|(overridden, due)| *overridden && due.is_none()) {
            return Ok(false);
        }
        Ok(!store::assignment_has_blank_due_override(pool, assignment_id, &ids).await?)
    }
}

pub async fn prepare_quiz_override_batch(
    call: &Call,
    course_id: i64,
    quiz_id: i64,
    group_category_id: Option<i64>,
    raw: Option<&Param>,
) -> Result<Result<QuizOverrideBatch, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let sec_ids = store::active_course_section_ids(pool, course_id).await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course_id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
    let module_ids = store::context_module_ids_for_content(pool, "Quizzes::Quiz", quiz_id).await?;
    let existing = store::active_overrides_for_object_with_modules(pool, "quiz_id", quiz_id, &module_ids).await?;
    let plan = super::overrides::try_prepare_sync_object_overrides(
        pool, course_id, existing, group_category_id, true, false, raw, &mut perm, me,
        &super::overrides::ZoneNow::of(&call.ctx).await?,
    )
    .await?;
    // perform_batch_update_assignment_overrides adds interpretation
    // errors to the quiz. A failed override save leaves quiz.errors empty.
    Ok(plan.map(QuizOverrideBatch).map_err(|validation| {
        let Some(errors) = validation["errors"].as_array() else {
            return json!({ "errors": {} });
        };
        let message = errors.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",");
        json!({ "errors": { "base": [{ "attribute": null, "type": message, "message": message }] } })
    }))
}

/// `update_quiz_and_assignment_versions` then the batch: the overrides carry
/// the saved quiz's and assignment's version numbers.
pub async fn apply_quiz_override_batch(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    quiz_id: i64,
    batch: &QuizOverrideBatch,
    now: NaiveDateTime,
) -> Result<usize, Fallback> {
    // Both callers have already saved this quiz. A concurrent deletion
    // cannot safely restart the action.
    let quiz = store::find_course_quiz(pool, course_id, quiz_id).await?.ok_or(Fallback::AFTER_WRITE)?;
    let asg = match quiz.assignment_id {
        Some(aid) => store::find_active_assignment_meta(pool, course_id, aid).await?,
        None => None,
    };
    let target = store::OverrideObjectTarget::Quiz {
        id: quiz.id,
        version: quiz.version_number.unwrap_or(0),
        assignment_id: quiz.assignment_id,
        assignment_version: asg.as_ref().map(|a| a.version_number.unwrap_or(0)),
    };
    let (applied, saves) = super::overrides::apply_sync_object_overrides(pool, Some(root_account_id), target, &batch.0, now).await?;
    // `default_values` restamps both versions on every save, updates and
    // destroys included
    let saved: Vec<i64> = batch.0.to_update.iter().map(|(id, _, _)| *id).chain(batch.0.to_delete.iter().copied()).collect();
    store::stamp_override_versions(
        pool,
        &saved,
        quiz.version_number.unwrap_or(0),
        asg.as_ref().map(|a| a.version_number.unwrap_or(0)),
    )
    .await?;
    super::overrides::write_override_versions(pool, &saves, now).await?;
    if let Some(asg) = asg.filter(|_| !saves.is_empty()) {
        let overrides = canvas_db::quizzes_store::active_overrides_for_quizzes(pool, &[quiz_id], &[asg.id]).await?;
        for save in saves {
            let due = overrides.iter().find(|ov| ov.id == save.id).and_then(|ov| ov.due_at);
            if let Some(d) = due.filter(|d| *d > now && asg.workflow_state == "published") {
                canvas_db::checkpoint_writes::upsert_override_smart_alert(pool, save.id, d, root_account_id, now).await?;
            } else {
                canvas_db::checkpoint_writes::delete_override_smart_alert(pool, save.id).await?;
            }
        }
    }
    Ok(applied)
}

pub fn no_content_response() -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    res
}

/// `LearningObjectDatesController#update` blueprint date lock check.
/// Returns `true` if the request updates a blueprint-locked date field on child content
/// and Rails would respond with `render_unauthorized_action`.
pub async fn lod_blueprint_date_lock_blocks(
    call: &Call,
    pool: &canvas_db::PgPool,
    model: canvas_db::master_courses::RestrictedModel,
    content_type: &str,
    content_id: i64,
) -> Result<bool, Fallback> {
    let mid = canvas_db::master_courses::content_migration_id(pool, content_type, content_id).await?;
    if !canvas_db::master_courses::is_child_content(mid.as_deref()) {
        return Ok(false);
    }
    let mut updating_due_dates = call.params.has("due_at")
        || call.params.has("reply_to_topic_due_at")
        || call.params.has("required_replies_due_at");
    let mut updating_availability_dates =
        call.params.has("unlock_at") || call.params.has("lock_at");
    if let Some(Param::List(list)) = call.params.value("assignment_overrides") {
        for item in list {
            if let Param::Hash(h) = item {
                if h.contains_key("due_at")
                    || h.contains_key("reply_to_topic_due_at")
                    || h.contains_key("required_replies_due_at")
                {
                    updating_due_dates = true;
                }
                if h.contains_key("unlock_at") || h.contains_key("lock_at") {
                    updating_availability_dates = true;
                }
            }
        }
    }
    if updating_due_dates
        && crate::master_courses::is_editing_restricted(
            pool,
            mid.as_deref(),
            model,
            canvas_db::master_courses::EditType::Only(canvas_db::master_courses::LockType::DueDates),
        )
        .await?
    {
        return Ok(true);
    }
    if updating_availability_dates
        && crate::master_courses::is_editing_restricted(
            pool,
            mid.as_deref(),
            model,
            canvas_db::master_courses::EditType::Only(
                canvas_db::master_courses::LockType::AvailabilityDates,
            ),
        )
        .await?
    {
        return Ok(true);
    }
    Ok(false)
}

#[derive(PartialEq)]
pub enum DateTarget { Assignment, Linked, ReloadedPage }

pub async fn update_assignment_inner(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    asg_id: i64,
    target: DateTarget,
) -> Result<(Response, Option<NaiveDateTime>, Option<NaiveDateTime>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok((call.error(ApiError::NotFound), None, None));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;
    if target == DateTarget::Assignment {
        let allowed = perm
            .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "manage_assign_to"))
            .await?;
        if !allowed {
            return Ok((unauthorized(call), None, None));
        }
    }

    let has_non_null_param = |k: &str| {
        call.params
            .value(k)
            .is_some_and(|v| !matches!(v, Param::Null) && v.text() != Some(""))
    };
    let cmeta = store::course_write_meta(pool, course.id).await?;
    // Only a DiscussionTopic asset invokes the checkpoint updater. A
    // direct Assignment update ignores the two reply-specific due dates.
    let peer_review_flag =
        super::api_crud::course_feature_enabled(call, course.id, "peer_review_allocation_and_grading").await?;
    let allow_peer_review_param =
        existing.peer_reviews && peer_review_flag && has_non_null_param("peer_review");
    let grading_periods = store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await?;
    if lod_blueprint_date_lock_blocks(
        call,
        pool,
        canvas_db::master_courses::RestrictedModel::Assignment,
        "Assignment",
        asg_id,
    )
    .await?
    {
        return Ok((unauthorized(call), None, None));
    }
    let notifications_exist = store::any_notifications_exist(pool).await?;
    // `update_api_assignment`: `fancy_midnight`, `infer_all_day` and
    // `time_zone_edited` read `Time.zone`
    let (zone, zone_name) = super::assignment_zone(call).await?;
    // `update_api_assignment`'s first check: `grading_periods_allow_submittable_update?`
    let mut gp_constrained = false;
    if grading_periods {
        let admin = perm
            .ask(|p| {
                p.facts.courses.get(&CourseId(course.id)).is_some_and(|c| {
                    me.is_some_and(|u| {
                        crate::routes::speedgrader::common::course_account_membership_allows(p, c, UserId(u), None)
                    })
                })
            })
            .await?;
        let was = super::grading_periods::Was {
            submission_types: existing.submission_types.as_deref(),
            due_at: existing.due_at,
            only_visible_to_overrides: existing.only_visible_to_overrides,
        };
        let params = super::grading_periods::UpdateParams {
            only_visible_to_overrides: call.params.value("only_visible_to_overrides"),
            due_at: call.params.has("due_at").then(|| call.params.value("due_at")),
        };
        if let Some(res) = super::grading_periods::allow_update(call, course.id, params, &was, true, admin, &zone, now).await? {
            return Ok((res, None, None));
        }
        gp_constrained = !admin;
    }
    // `update_parameters_valid?`'s `assignment_dates_valid?` (the keys
    // `object_update_params` permits); `render json: assignment.errors`
    if let Some(errors) = super::invalid_assignment_dates(|k| call.params.value(k), &["due_at", "lock_at", "unlock_at"])
    {
        return Ok((call.enc.render(StatusCode::BAD_REQUEST, errors), None, None));
    }
    let parse_dt = |key: &str, cur: Option<NaiveDateTime>| -> Result<Option<NaiveDateTime>, Fallback> {
        if !call.params.has(key) {
            return Ok(cur);
        }
        match call.params.value(key) {
            None | Some(Param::Null) => Ok(None),
            Some(p) => match p.text() {
                None | Some("") => Ok(None),
                Some(s) => Ok(super::parse_api_time(&zone, s, now)),
            },
        }
    };
    // a changed value at midnight in `Time.zone` becomes `fancy_midnight`;
    // the columns keep microseconds
    let assigned = |mem: Option<NaiveDateTime>, cur: Option<NaiveDateTime>, fancy: bool| {
        if mem.map(super::micros) == cur {
            cur
        } else if fancy {
            mem.map(|d| zone.local_to_utc(super::fancy_midnight_mem(zone.utc_to_local(d))))
        } else {
            mem
        }
    };
    let due_mem = assigned(parse_dt("due_at", existing.due_at)?, existing.due_at, true);
    let unlock_mem = assigned(parse_dt("unlock_at", existing.unlock_at)?, existing.unlock_at, false);
    let lock_mem = assigned(parse_dt("lock_at", existing.lock_at)?, existing.lock_at, true);
    let (new_due, new_unlock, new_lock) = (due_mem.map(super::micros), unlock_mem.map(super::micros), lock_mem.map(super::micros));
    // `assignment_editable_fields_valid?`: of the permitted dates, a constrained
    // user can't move the availability of an assignment due in a closed grading period
    let gradeable = !matches!(existing.submission_types.as_deref().unwrap_or("none"), "not_graded" | "wiki_page");
    if gp_constrained
        && gradeable
        && !canvas_db::serializer_assignment_rows::assignments_in_closed_grading_period(pool, course.id, &[asg_id], now)
            .await?
            .is_empty()
    {
        let changed: Vec<&str> = [("unlock_at", new_unlock != existing.unlock_at), ("lock_at", new_lock != existing.lock_at)]
            .into_iter()
            .filter(|c| c.1)
            .map(|c| c.0)
            .collect();
        if let Some(body) = super::grading_periods::closed_period_field_errors(pool, &changed).await? {
            return Ok((call.enc.render(StatusCode::BAD_REQUEST, body), None, None));
        }
    }
    // `due_date_ok?` runs BEFORE `perform_batch_update_assignment_overrides` and is
    // skipped only when the assignment already has active overrides in DB.
    if super::api_crud::due_outside_availability(new_due, new_unlock, new_lock)
        && !store::any_override_row(pool, asg_id).await?
    {
        return Ok((call.enc.render(StatusCode::BAD_REQUEST, super::api_crud::due_at_range_errors(true)), None, None));
    }
    let mut new_ov = call
        .params
        .value("only_visible_to_overrides")
        .map(param_to_bool)
        .unwrap_or(existing.only_visible_to_overrides);
    if call
        .params
        .value("due_at")
        .and_then(Param::text)
        .is_some_and(|s| !s.is_empty())
        && existing.only_visible_to_overrides
    {
        let dates_unchanged = new_due == existing.due_at;
        let param_ov = call
            .params
            .value("only_visible_to_overrides")
            .is_some_and(param_to_bool);
        let vis_unchanged = param_ov == existing.only_visible_to_overrides;
        if !vis_unchanged || (!dates_unchanged && !param_ov) {
            new_ov = false;
        }
    }
    let vis_changed = new_ov != existing.only_visible_to_overrides;

    // Validate & plan `assignment_overrides` BEFORE mutating anything.
    let ov_plan = if call.params.has("assignment_overrides") {
        let uid = me.expect("require_user");
        match super::overrides::try_prepare_sync_assignment_overrides(
            pool,
            course.id,
            &existing,
            existing.group_category_id,
            peer_review_flag,
            call.params.value("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => {
                let body = super::overrides::invalid_record_errors_from_override_json(&err_json);
                return Ok((call.enc.render(StatusCode::BAD_REQUEST, body), None, None));
            }
        }
    } else {
        None
    };
    let overrides_affected = ov_plan.as_ref().map_or(0, |p| p.affected_count());
    // `update_api_assignment_with_overrides`: `grading_periods_allow_assignment_overrides_batch_update?`
    if gp_constrained {
        if let Some(plan) = &ov_plan {
            let periods = canvas_db::quizzes_store::course_grading_periods(pool, course.id).await?;
            if let Some(msg) = plan.closed_grading_period_error(pool, &periods, now).await? {
                return Ok((super::grading_periods::forbidden(call, "due_at", msg), None, None));
            }
        }
    }

    let existing_pr_sub = if allow_peer_review_param {
        store::find_peer_review_sub_full(pool, asg_id).await?
    } else {
        None
    };
    let pr_plan = if allow_peer_review_param {
        let parsed_pr = match super::peer_review_crud::parse_peer_review_params(call.params.value("peer_review")) {
            Ok(p) => p,
            Err(super::peer_review_crud::PrPlanError::Invalid(msg)) => {
                let m = format!("Peer Review: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "base": [{ "attribute": Value::Null, "message": m, "type": m }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::ModelInvalid(msg)) => {
                let inv = format!("Validation failed: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "invalid_record": [{ "attribute": "invalid_record", "message": inv, "type": inv }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::NotFound) => return Err(Fallback::NOT_FOUND),
            Err(super::peer_review_crud::PrPlanError::Raised(k, m)) => return Err(Fallback::raised(k, m)),
            Err(super::peer_review_crud::PrPlanError::Db(f)) => return Err(f),
        };
        let parent_ovs_after = if let Some(ref p) = ov_plan {
            p.planned_parent_overrides(pool).await?
        } else {
            let cur_ovs = store::all_active_overrides_for_assignment(pool, asg_id).await?;
            let adhoc_ids: Vec<i64> = cur_ovs
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("ADHOC"))
                .map(|o| o.id)
                .collect();
            let mut sids_map: HashMap<i64, Vec<i64>> = HashMap::new();
            if !adhoc_ids.is_empty() {
                for row in adb::override_students(pool, &adhoc_ids).await? {
                    sids_map.entry(row.assignment_override_id).or_default().push(row.user_id);
                }
                for list in sids_map.values_mut() {
                    list.sort();
                    list.dedup();
                }
            }
            cur_ovs
                .into_iter()
                .map(|o| super::overrides::PlannedParentOverride {
                    set_type: o.set_type.clone().unwrap_or_default(),
                    set_id: o.set_id,
                    student_ids: sids_map.remove(&o.id).unwrap_or_default(),
                    due_at: if o.due_at_overridden { o.due_at } else { None },
                    unlock_at: if o.unlock_at_overridden { o.unlock_at } else { None },
                    lock_at: if o.lock_at_overridden { o.lock_at } else { None },
                })
                .collect()
        };
        match super::peer_review_crud::plan_peer_review_sync(
            pool,
            &super::peer_review_crud::ParentSnapshotForPr {
                course_id: course.id,
                account_id: course.account_id,
                submission_types: existing.submission_types.as_deref().unwrap_or(""),
                group_category_id: existing.group_category_id,
                due_at: new_due,
                unlock_at: new_unlock,
                lock_at: new_lock,
            },
            existing_pr_sub.clone(),
            &parsed_pr,
            &parent_ovs_after,
        )
        .await
        {
            Ok(plan) => Some(plan),
            Err(super::peer_review_crud::PrPlanError::Invalid(msg)) => {
                let m = format!("Peer Review: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "base": [{ "attribute": Value::Null, "message": m, "type": m }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::ModelInvalid(msg)) => {
                let inv = format!("Validation failed: {msg}");
                return Ok((
                    call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": { "invalid_record": [{ "attribute": "invalid_record", "message": inv, "type": inv }] } })),
                    None,
                    None,
                ));
            }
            Err(super::peer_review_crud::PrPlanError::NotFound) => return Err(Fallback::NOT_FOUND),
            Err(super::peer_review_crud::PrPlanError::Raised(k, m)) => return Err(Fallback::raised(k, m)),
            Err(super::peer_review_crud::PrPlanError::Db(f)) => return Err(f),
        }
    } else {
        None
    };

    // `Assignment`'s broadcast policy on the save. Only dates change here, so
    // only `Assignment Due Date Changed` can fire; overrides broadcast their own.
    let note = crate::notifications::AssignmentNote::DueDateChanged;
    let broadcast = notifications_exist && cmeta.workflow_state == "available"
        && existing.workflow_state == "published"
        && existing.due_at.map(|d| d.and_utc().timestamp().div_euclid(60))
            != new_due.map(|d| d.and_utc().timestamp().div_euclid(60))
        && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
        && super::api_crud::preflight_note(pool, course, note, now).await?;

    // `update_api_assignment` records `Time.zone.name` with an ISO 8601 `due_at`
    let due_given = call.params.value("due_at").and_then(Param::text).is_some_and(|s| !s.trim().is_empty());
    // `infer_all_day` in the zone of `time_zone_edited` after the update, else `Time.zone`
    let edited_zone = if due_given {
        zone.clone()
    } else {
        match store::assignment_time_zone_edited(pool, asg_id).await? {
            Some(name) if !name.is_empty() => crate::routes::calendar::tz::CalTz::resolve(Some(&name))?,
            _ => zone.clone(),
        }
    };
    // `SubmissionLifecycleManager.recompute` runs inline in test mode
    // (`delay_if_production`), as the API update's does
    let needs_slm = store::course_has_student_enrollments(pool, course.id).await?
        || store::assignment_has_any_submissions(pool, asg_id).await?;
    // `@overrides_affected > 0 || cached_due_dates_changed`
    let rails_slm = vis_changed || overrides_affected > 0 || new_due != existing.due_at;
    let inline_slm = needs_slm && call.ctx.app.test_mode && rails_slm;
    let checkpoints = inline_slm && super::slm::checkpoints(call, course.id, &[asg_id]).await?;
    let deprioritize_nonactive = if inline_slm {
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    // `update_api_assignment` versions the assignment and the overrides it saves
    let pre_attrs = canvas_db::assignment_versions::load_attrs(pool, asg_id)
        .await?;
    let pre_override_stamps = canvas_db::assignment_versions::override_stamps(pool, asg_id).await?;
    let (all_day, all_day_date) = all_day_interpretation(
        new_due.map(|d| edited_zone.utc_to_local(d)),
        existing.due_at.map(|d| edited_zone.utc_to_local(d)),
        existing.all_day,
        existing.all_day_date,
    );
    // `updating_user` is set: an auditable assignment's `create_assignment_updated_audit_event!`
    let audited_before = if (existing.anonymous_grading || existing.moderated_grading) && me.is_some() {
        Some(super::moderation::audited(pool, asg_id).await?)
    } else {
        None
    };
    store::update_assignment_dates_only(
        pool,
        asg_id,
        new_due,
        new_unlock,
        new_lock,
        all_day,
        all_day_date,
        new_ov,
        now,
    )
    .await?;
    if due_given {
        store::set_assignment_time_zone_edited(pool, asg_id, &zone_name).await?;
    }
    if let Some(before) = &audited_before {
        super::moderation::audit(pool, asg_id, me, Some(before), now).await.map_err(Fallback::after_write)?;
    }
    // `update_grading_period_grades`
    if grading_periods && new_due != existing.due_at {
        super::grading_periods::update_grading_period_grades(call, course.id, existing.due_at, new_due, vis_changed, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    // `mark_module_progressions_outdated` when `update_cached_due_dates?`
    if new_due != existing.due_at || new_ov != existing.only_visible_to_overrides {
        store::mark_course_progressions_outdated(pool, course.id).await?;
    }

    if let Some(ref plan) = ov_plan {
        super::overrides::apply_sync_assignment_overrides(
            pool,
            course.root_account_id,
            asg_id,
            existing.version_number.unwrap_or(0),
            existing.root_account_id,
            plan,
            now,
        )
        .await?;
    }
    if let Some(ref plan) = pr_plan {
        let pr_parent = super::peer_review_crud::ParentRowForPrSync {
            id: asg_id,
            course_id: course.id,
            root_account_id: existing.root_account_id.unwrap_or(course.root_account_id),
            assignment_group_id: existing.assignment_group_id,
            title: existing.title.as_deref().unwrap_or(""),
            description: existing.description.as_deref(),
            workflow_state: &existing.workflow_state,
            omit_from_final_grade: existing.omit_from_final_grade,
            peer_reviews: existing.peer_reviews,
            automatic_peer_reviews: existing.automatic_peer_reviews,
            peer_review_count: existing.peer_review_count,
            peer_reviews_due_at: existing.peer_reviews_due_at,
            peer_reviews_assigned: existing.peer_reviews_assigned,
            intra_group_peer_reviews: existing.intra_group_peer_reviews,
            anonymous_peer_reviews: existing.anonymous_peer_reviews,
            peer_review_submission_required: existing.peer_review_submission_required,
            peer_review_across_sections: existing.peer_review_across_sections,
            group_category_id: existing.group_category_id,
        };
        super::peer_review_crud::apply_peer_review_sync(pool, &pr_parent, plan, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    // the version holds the times as Ruby assigned them, in `Time.zone`
    let precise = super::api_crud::precise_times(&[("due_at", due_mem), ("unlock_at", unlock_mem), ("lock_at", lock_mem)]);
    super::api_crud::write_update_versions_in(
        pool,
        super::api_crud::UpdateCaller::Rest,
        asg_id,
        &pre_attrs,
        &pre_override_stamps,
        (!zone.is_utc()).then_some(&zone),
        &precise,
        if target == DateTarget::ReloadedPage {
            super::api_crud::RestLead::ReloadedPage
        } else if call.params.has("due_at") {
            super::api_crud::RestLead::DatesDueAssigned
        } else {
            super::api_crud::RestLead::Plain { due_at: !call.params.has("assignment_overrides") }
        },
        &[],
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    if existing.has_sub_assignments {
        super::checkpoints::sync_from_parent(
            pool,
            &existing,
            &existing.workflow_state,
            existing.grading_type.as_deref().unwrap_or("points"),
            new_unlock,
            new_lock,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_due != existing.due_at {
        mc_changed.push("due_at");
    }
    if new_unlock != existing.unlock_at {
        mc_changed.push("unlock_at");
    }
    if new_lock != existing.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let asg_mid =
            canvas_db::master_courses::content_migration_id(pool, "Assignment", asg_id).await?;
        if canvas_db::master_courses::is_child_content(asg_mid.as_deref()) {
            let (target_type, target_id) =
                canvas_db::master_courses::find_assignment_submittable(
                    pool,
                    asg_id,
                    existing.submission_types.as_deref(),
                )
                .await?
                .unwrap_or(("Assignment", asg_id));
            canvas_db::master_courses::mark_downstream_changes(
                pool,
                target_type,
                target_id,
                canvas_db::master_courses::RestrictedModel::Assignment,
                &mc_changed,
                false,
                now,
            )
            .await?;
        }
    }

    // `update_due_date_smart_alerts` when `update_cached_due_dates?`
    if (new_due != existing.due_at || new_ov != existing.only_visible_to_overrides)
        && existing.workflow_state == "published"
        && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
    {
        canvas_db::quizzes_store::sync_due_date_smart_alert(pool, asg_id, new_due, now).await?;
    }
    // `broadcast_notifications` after the save commits, before `SubmissionLifecycleManager.recompute`
    if broadcast {
        let msg = crate::notifications::AssignmentMsg {
            course_id: course.id,
            assignment_id: asg_id,
            title: existing.title.clone().unwrap_or_default(),
            due_at: new_due,
        };
        super::api_crud::send_note(call, course.root_account_id, note, &msg, deprioritize_nonactive)
            .await.map_err(Fallback::after_write)?;
    }

    if inline_slm {
        // `SubmissionLifecycleManager.recompute(assignment, update_grades: true, executing_user: user)`
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_ids: &[asg_id],
                update_grades: true,
                deprioritize_nonactive,
                checkpoints,
                executing_user: me,
                late_policy: true,
            },
            now,
        )
        .await?;
    } else if needs_slm && !call.ctx.app.test_mode {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![asg_id],
            vis_changed || overrides_affected > 0,
            me,
            "rust:learning_object_dates#update_assignment",
            now,
        )
        .await?;
    }

    Ok((no_content_response(), new_unlock, new_lock))
}

#[derive(Clone, Copy, PartialEq)]
pub enum DiscussionAction {
    Rest,
    SaveTopic,
    ValidateTopic,
}

pub async fn update_discussion_action(
    call: Call,
    raw_course: String,
    raw_topic: String,
    lang: Option<String>,
    action: DiscussionAction,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let topic_id = parse_id(strip_json(&raw_topic), "discussion_topic_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(topic) = store::find_course_discussion_topic(pool, course.id, topic_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let sec_ids = store::active_course_section_ids(pool, course.id).await?;
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        course_sections: sec_ids,
        ..Default::default()
    };
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &cw).await?;
    // DiscussionBase#update_ungraded_discussion runs under the topic
    // mutation's existing create/update permission. The standalone date
    // endpoint additionally checks manage_assign_to.
    let allowed = action != DiscussionAction::Rest || perm
        .ask(|p| {
            p.facts
                .coursework
                .discussion_topics
                .get(&topic.id)
                .is_some_and(|dt| p.grants(dt, me.map(UserId), "manage_assign_to"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if let Some(asg_id) = topic.assignment_id {
        if !canvas_db::checkpoint_writes::active_checkpoints(pool, asg_id).await?.is_empty() {
            // write-safety: returns: no later code runs
            return super::checkpoint_dates::update_checkpointed_topic(&call, &course, topic.id, asg_id).await;
        }
        let (res, new_unlock, new_lock) = update_assignment_inner(&call, &course, asg_id, DateTarget::Linked).await?;
        if res.status() == StatusCode::NO_CONTENT {
            store::prefer_assignment_availability_dates_on_discussion(
                pool,
                topic.id,
                new_unlock.is_some(),
                new_lock.is_some(),
                now,
            )
            .await?;
        }
        return Ok(res);
    }

    let (zone, _) = super::assignment_zone(&call).await?;
    if lod_blueprint_date_lock_blocks(
        &call,
        pool,
        canvas_db::master_courses::RestrictedModel::DiscussionTopic,
        "DiscussionTopic",
        topic.id,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    let parse_dt = |key: &str, cur: Option<NaiveDateTime>| -> Option<NaiveDateTime> {
        if !call.params.has(key) {
            return cur;
        }
        match call.params.value(key) {
            None | Some(Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(s) => crate::time_parse::ar_cast(&zone, s, now),
            },
        }
    };
    let prev_unlock = topic.unlock_at.or(topic.delayed_post_at);
    let new_unlock = parse_dt("unlock_at", prev_unlock);
    let new_lock = parse_dt("lock_at", topic.lock_at);

    let all_group_overrides = topic.group_category_id.is_some()
        && match call.params.value("assignment_overrides") {
            Some(Param::List(list)) => list.iter().all(|item| {
                matches!(item, Param::Hash(h) if h.get("group_id").and_then(Param::text).is_some_and(|s| !s.is_empty()))
            }),
            _ => false,
        };
    let new_ov = if all_group_overrides {
        topic.only_visible_to_overrides
    } else {
        call.params
            .value("only_visible_to_overrides")
            .map(param_to_bool)
            .unwrap_or(topic.only_visible_to_overrides)
    };

    let ov_plan = if call.params.has("assignment_overrides") {
        let uid = me.expect("require_user");
        let module_ids = store::context_module_ids_for_content(pool, "DiscussionTopic", topic.id).await?;
        let existing = store::active_overrides_for_object_with_modules(
            pool,
            "discussion_topic_id",
            topic.id,
            &module_ids,
        )
        .await?;
        match super::overrides::try_prepare_sync_object_overrides(
            pool,
            course.id,
            existing,
            topic.group_category_id,
            false,
            false,
            call.params.value("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, err_json)),
        }
    } else {
        None
    };

    if action == DiscussionAction::ValidateTopic {
        return Ok(call.json(serde_json::Value::Null));
    }
    store::update_discussion_topic_dates(pool, topic.id, new_unlock, new_lock, new_ov, now).await?;
    // `DiscussionTopic#schedule_delayed_post`: enqueue `update_based_on_date` when delayed_post_at changes to non-nil
    if new_unlock != prev_unlock {
        if let Some(run_at) = new_unlock {
            let default_shard_id = canvas_db::default_shard_id(pool).await?;
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record(
                    "DiscussionTopic",
                    topic.id,
                    "update_based_on_date",
                )
                .kwargs(vec![(
                    "for_blueprint".into(),
                    canvas_jobs::ruby::RubyValue::Nil,
                )])
                .sender(canvas_jobs::ruby::Sender::SelfObject),
            );
            let opts = canvas_jobs::ruby::RubyOptions {
                run_at: Some(run_at),
                shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            let mut conn = pool.acquire().await?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    }
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_unlock != topic.unlock_at.or(topic.delayed_post_at) {
        mc_changed.push("delayed_post_at");
    }
    if new_lock != topic.lock_at {
        mc_changed.push("lock_at");
    }
    if !mc_changed.is_empty() {
        let mid = canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", topic.id).await?;
        crate::master_courses::mark_downstream_if_child(
            pool,
            "DiscussionTopic",
            topic.id,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::DiscussionTopic,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }
    if let Some(ref plan) = ov_plan {
        let (_, saves) = super::overrides::apply_sync_object_overrides(
            pool,
            Some(course.root_account_id),
            store::OverrideObjectTarget::DiscussionTopic { id: topic.id },
            plan,
            now,
        )
        .await?;
        super::overrides::write_override_versions(pool, &saves, now).await?;
    }
    if topic.is_section_specific {
        store::clear_discussion_section_visibilities(pool, topic.id, now).await?;
    }
    Ok(no_content_response())
}
