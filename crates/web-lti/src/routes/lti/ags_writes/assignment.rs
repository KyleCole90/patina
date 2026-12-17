//! LineItemsController#update_assignment! runs after the primary line item's
//! own transaction and writes the assignment's version in parameter order.
use super::{Advantage, FieldError, LiParams, LineItemAttrs, ServiceCall, assignment_validation_errors, av, rows, store};
use crate::api::Fallback;
use crate::notifications::{self, AssignmentBroadcast, AssignmentNote};
use crate::routes::{assignments, calendar::tz::CalTz};
use assignments::submittable;
use canvas_db::{assignment_slm, checkpoint_writes as children};

pub(super) struct Change {
    pub(super) errors: Vec<FieldError>,
    old: store::AssignmentWriteMeta,
    attrs: LineItemAttrs,
    points: Option<f64>,
    leading: Vec<&'static str>,
    broadcasts: Vec<AssignmentBroadcast>,
    has_periods: bool,
    active: bool,
    has_students: bool,
    has_subs: bool,
    deprioritize: bool,
    checkpoints: bool,
    linked: Option<(crate::api::Call, submittable::Plan)>,
    wiki: Option<canvas_db::pages_store::WikiPageRow>,
    child_updates: Vec<(i64, children::CheckpointChanges)>,
    changed: bool,
}

pub(super) async fn deprioritize(call: &ServiceCall, adv: &Advantage) -> Result<bool, Fallback> {
    let Some(sa) = adv.site_admin else { return Ok(false) };
    let flags = canvas_flags::Env {
        pool: &call.pool,
        registry: &call.app.flags,
        site_admin_id: adv.site_admin,
        domain_root_account_id: Some(call.domain_root_account_id.unwrap_or(adv.course.root_account_id)),
        local: call.app.test_mode,
    };
    let t = canvas_flags::Target::account(&flags, sa).await?;
    Ok(flags.feature_enabled(&t, "deprioritize_section_overrides_for_nonactive_enrollments").await?)
}

pub(super) async fn recompute(
    call: &ServiceCall, adv: &Advantage, id: i64, deprioritize_nonactive: bool, checkpoints: bool, update_grades: bool,
) -> Result<(), Fallback> {
    let run = assignment_slm::SlmRun {
        course_id: adv.course.id,
        root_account_id: adv.course.root_account_id,
        assignment_ids: &[id],
        update_grades,
        deprioritize_nonactive,
        checkpoints,
        executing_user: None,
        late_policy: true,
    };
    assignment_slm::recompute(&call.pool, &run, call.now_naive()).await.map_err(Fallback::after_write)
}

pub(super) async fn plan(
    call: &ServiceCall, adv: &Advantage, id: i64, params: &LiParams, item: &LineItemAttrs, zone: &CalTz,
) -> Result<Option<Change>, Fallback> {
    let pool = &call.pool;
    let course = &adv.course;
    let now = call.now_naive();
    let old = store::find_active_assignment_meta(pool, course.id, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let mut leading = Vec::new();
    for (assigned, attr) in [
        (params.label.is_some(), "title"),
        (params.score_maximum.is_some(), "points_possible"),
        (params.start_date_time.is_some(), "unlock_at"),
        (params.end_date_time.is_some(), "due_at"),
    ] {
        if assigned { leading.push(attr); }
    }
    // ActiveRecord serializes the assigned columns first, followed by
    // the fields the validation callbacks read before saving.
    for field in [
        "workflow_state", "final_grader_id", "grader_count", "grader_names_visible_to_final_grader",
        "grader_comments_visible_to_graders", "graders_anonymous_to_graders", "group_category_id",
        "turnitin_enabled", "vericite_enabled", "anonymous_grading", "moderated_grading",
        "lti_context_id", "title", "peer_review_count", "peer_reviews", "context_type", "points_possible",
    ] {
        if !leading.contains(&field) { leading.push(field); }
    }
    let mut attrs = item.clone();
    if params.label.is_none() { attrs.label.clone_from(&old.title); }
    if params.start_date_time.is_none() { attrs.start_date_time = old.unlock_at; }
    if params.end_date_time.is_none() { attrs.end_date_time = old.due_at; }
    let kind = old.submission_types.as_deref().unwrap_or_default();
    if matches!(kind, "not_graded" | "wiki_page") && params.score_maximum.is_none() {
        // infer_grading_type clears points immediately after reading state.
        leading.retain(|k| *k != "points_possible");
        if let Some(i) = leading.iter().position(|k| *k == "workflow_state") {
            leading.insert(i + 1, "points_possible");
        }
    }
    let link = submittable::Linked::find(pool, id, kind).await?;
    let points = if let Some(points) = link.as_ref().and_then(submittable::Linked::quiz_points) {
        points
    } else if matches!(old.submission_types.as_deref(), Some("not_graded" | "wiki_page")) {
        None
    } else if params.score_maximum.is_none() {
        old.points_possible
    } else {
        Some(item.score_maximum)
    };
    let due = attrs.end_date_time;
    let changed = old.title != attrs.label || old.points_possible != points || old.unlock_at != attrs.start_date_time || old.due_at != due;
    let wiki = if kind == "wiki_page" { super::wiki::plan(call, adv, id).await? } else { None };
    if !changed && wiki.is_none() && link.is_none() {
        return Ok(None);
    }
    let title = attrs.label.as_deref().unwrap_or_default();
    let linked = if let Some(link) = link {
        let inner = super::callback_call(call, adv).await?;
        let saved = submittable::Saved {
            course_id: course.id,
            title,
            description: old.description.as_deref(),
            due_at: due,
            unlock_at: attrs.start_date_time,
            lock_at: old.lock_at,
            points_possible: points,
            assignment_group_id: old.assignment_group_id,
            published: old.workflow_state == "published",
            dates_changed: old.due_at != due || old.unlock_at != attrs.start_date_time,
        };
        let plan = submittable::plan(&inner, &link, &saved, now, zone).await?;
        Some((inner, plan))
    } else { None };
    // Only the title and unlock date among AGS's mapped fields are
    // synchronized to peer-review and checkpoint children respectively.
    let mut child_updates = Vec::new();
    if old.has_sub_assignments && old.unlock_at != attrs.start_date_time {
        for (child, _) in children::active_checkpoints(pool, id).await? {
            let changes = children::CheckpointChanges { unlock_at: Some(attrs.start_date_time), ..Default::default() };
            child_updates.push((child, changes));
        }
    }
    if old.title != attrs.label && old.peer_reviews
        && let Some(peer) = store::find_peer_review_sub_full(pool, id).await?
        && assignments::api_crud::course_feature_enabled(&super::callback_call(call, adv).await?, course.id, "peer_review_allocation_and_grading").await?
    {
        let expected = assignments::generate_peer_review_title(title, old.peer_review_count);
        if peer.title.as_deref() != Some(&expected) {
            let changes = children::CheckpointChanges { title: Some(Some(expected)), ..Default::default() };
            child_updates.push((peer.id, changes));
        }
    }
    let mut errors = assignment_validation_errors(&attrs, points.unwrap_or_default(), false);
    if let (Some(due), Some(lock)) = (due, old.lock_at)
        && due > lock && !errors.iter().any(|(field, _)| *field == "due_at")
    {
        errors.insert(0, ("due_at", ("must be between availability dates", "must be between availability dates")));
    }
    let meta = store::course_write_meta(pool, course.id).await?;
    let active = canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?;
    let has_periods = old.due_at != due && store::course_has_grading_periods(pool, course.id, meta.enrollment_term_id).await?;
    let has_students = store::course_has_student_enrollments(pool, course.id).await?;
    let has_subs = store::assignment_has_any_submissions(pool, id).await?;
    let deprioritize = call.app.test_mode && deprioritize(call, adv).await?;
    let checkpoints = call.app.test_mode && super::advantage::root_flag(call, course.account_id, "discussion_checkpoints").await?;
    let mut broadcasts = Vec::new();
    if meta.workflow_state == "available" && old.workflow_state == "published" {
        let minute = |d: crate::time_parse::WideTime| d.unix_seconds().div_euclid(60);
        if active && old.due_at.map(minute) != due.map(minute) {
            let excluded = assignment_slm::participants_with_overridden_due_at(pool, course.id, id).await?;
            broadcasts.extend(notifications::plan_assignment_excluding(
                pool, AssignmentNote::DueDateChanged, course.id, course.root_account_id, &excluded, now,
            ).await?);
        }
        if !old.muted && points != old.points_possible {
            broadcasts.extend(notifications::plan_assignment(pool, AssignmentNote::Changed, course.id, course.root_account_id, now).await?);
        }
    }
    Ok(Some(Change { errors, old, attrs, points, leading, broadcasts, active, has_periods, has_students, has_subs, deprioritize, checkpoints, linked, wiki, child_updates, changed }))
}

impl Change {
    pub(super) async fn save(self, call: &ServiceCall, adv: &Advantage, zone: &CalTz, item_id: i64, item: &LineItemAttrs) -> Result<(), Fallback> {
        let pool = &call.pool;
        let course = &adv.course;
        let now = call.now_naive();
        let id = self.old.id;
        let points_changed = self.old.points_possible != self.points;
        let due = self.attrs.end_date_time;
        let dates_changed = self.old.due_at != due || self.old.unlock_at != self.attrs.start_date_time;
        let title = self.attrs.label.as_deref().unwrap_or_default();
        let (all_day, date) = assignments::wide_all_day(
            due.map(|t| t.with_clock(zone.utc_to_local(t.representative))), self.old.due_at.map(|t| t.with_clock(zone.utc_to_local(t.representative))),
            self.old.all_day, self.old.all_day_date,
        );
        if let Some((_, plan)) = &self.linked {
            submittable::apply_quiz_dates(pool, plan, now).await?;
        }
        if self.changed {
            rows::update_mapped_assignment(pool, id, &self.attrs, self.points, all_day, date, now).await?;
        }
        if points_changed && let Some(points) = self.points && points != item.score_maximum {
            let mut adjusted = item.clone();
            adjusted.score_maximum = points;
            rows::update_line_item(pool, item_id, &adjusted, now).await?;
        }
        store::touch_assignment_group_of(pool, id, now).await?;
        if self.old.title != self.attrs.label || points_changed {
            let state = if self.old.workflow_state == "published" { "active" } else { "unpublished" };
            store::sync_assignment_content_tags(pool, id, title, state, now).await?;
        }
        if self.old.due_at != due {
            store::mark_course_progressions_outdated(pool, course.id).await?;
            if self.active {
                canvas_db::quizzes_store::sync_due_date_smart_alert(pool, id, due, now).await?;
            }
        }
        if self.changed {
            let mut attrs = av::load_attrs(pool, id).await.map_err(Fallback::after_write)?;
            attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
            av::insert_version_now(pool, id, &attrs.version_yaml(&self.leading), now).await?;
        }
        if let Some((inner, plan)) = &self.linked {
            submittable::apply(inner, plan, now).await.map_err(Fallback::after_write)?;
        }
        if let Some(page) = self.wiki {
            super::wiki::save(call, &page, title, self.old.workflow_state == "published", zone).await.map_err(Fallback::after_write)?;
        }
        for (child, changes) in self.child_updates {
            children::update_checkpoint(pool, child, &changes, now).await?;
            let mut attrs = av::load_attrs(pool, child).await.map_err(Fallback::after_write)?;
            attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
            let field = if changes.title.is_some() { "title" } else { "unlock_at" };
            av::insert_version_now(pool, child, &attrs.version_yaml(&[field]), now).await?;
            if changes.unlock_at.is_some() {
                recompute(call, adv, child, self.deprioritize, true, true).await.map_err(Fallback::after_write)?;
            }
        }
        for broadcast in self.broadcasts {
            let msg = notifications::AssignmentMsg { course_id: course.id, assignment_id: id, title: title.into(), due_at: due };
            let base = if call.app.test_mode { "http://localhost" } else { &call.origin };
            broadcast.send(pool, base, &msg, now).await.map_err(Fallback::after_write)?;
        }
        if self.has_periods {
            assignments::grading_periods::update_for_app(&call.app, course.id, self.old.due_at, due, points_changed, now)
                .await.map_err(Fallback::after_write)?;
        }
        if (points_changed || dates_changed) && (self.has_students || self.has_subs) {
            if call.app.test_mode {
                recompute(call, adv, id, self.deprioritize, false, true).await.map_err(Fallback::after_write)?;
            } else {
                assignments::enqueue_slm_recompute(pool, course.id, vec![id], points_changed, None, "rust:lti/ims/line_items#update", now)
                    .await.map_err(Fallback::after_write)?;
            }
            if points_changed && self.has_students {
                assignments::recompute_student_scores(call.app.test_mode, pool, course.id, assignments::RecomputeFrom::AfterSave, now)
                    .await.map_err(Fallback::after_write)?;
            }
        }
        // A date save on the quiz runs its lifecycle manager first.
        // Its cached dates are already current when the assignment saves.
        let quiz_dates = matches!(self.linked, Some((_, submittable::Plan::Quiz { dates_changed: true, .. })));
        if points_changed && self.has_subs {
            if call.app.test_mode {
                let manual = store::assignment_post_manually(pool, course.id, id).await?;
                for sid in store::assignment_submission_ids(pool, id).await? {
                    if quiz_dates
                        && let Some(sub) = canvas_db::submissions_grading::load_submission_by_id(pool, sid).await?
                        && sub.workflow_state == "unsubmitted" && sub.score.is_none()
                    {
                        // An unchanged save touches the student, preserving
                        // the submission timestamp from the date recompute.
                        canvas_db::submission_callbacks::touch_user(pool, sub.user_id, now).await?;
                        continue;
                    }
                    canvas_db::submissions_grading::resave_submission(pool, sid, manual, self.checkpoints, "MISSING", now)
                        .await.map_err(Fallback::after_write)?;
                }
            } else {
                assignments::api_crud::enqueue_update_submissions(pool, "Assignment", id, now).await.map_err(Fallback::after_write)?;
            }
        }
        rows::touch_course(pool, course.id, now).await?;
        Ok(())
    }
}
