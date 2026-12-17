//! The part of `routes::enrollments::api` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/enrollments/api.rs.

use canvas_db::enrollments_store as store;
use canvas_db::enrollments_store::{CourseRow, NewEnrollment, SectionRow};
use chrono::NaiveDateTime;
use crate::time_parse::WideTime;

use super::random_uuid;
use crate::api::Fallback;

/// Computes `EnrollmentState#recalculate_state` for an enrollment.
pub fn compute_enrollment_state(
    wf_state: &str,
    kind: &str,
    e_start: Option<WideTime>,
    e_end: Option<WideTime>,
    course: &CourseRow,
    sec: &SectionRow,
    term: Option<&store::TermRow>,
    overrides: &[store::TermOverrideRow],
    now: NaiveDateTime,
) -> (String, Option<WideTime>, Option<WideTime>) {
    if !matches!(wf_state, "invited" | "active") {
        return (wf_state.to_string(), None, None);
    }
    if course.workflow_state == "completed" {
        return ("completed".to_string(), None, None);
    }
    let is_admin = matches!(kind, "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment");
    let now = WideTime::from(now);
    let term_range = || -> (Option<WideTime>, Option<WideTime>) {
        let Some(t) = term else { return (None, None) };
        let ov = overrides.iter().find(|o| o.enrollment_type.as_deref() == Some(kind));
        let s = ov.and_then(|o| o.start_at).or(if is_admin { None } else { t.start_at });
        let e = ov.and_then(|o| o.end_at).or(t.end_at);
        (s, e)
    };

    let mut ranges = Vec::new();
    if e_start.is_some() && e_end.is_some() {
        ranges.push((e_start, e_end));
    } else if sec.restrict_enrollments_to_section_dates == Some(true) {
        ranges.push((sec.start_at, sec.end_at));
        if is_admin && term.is_some() {
            ranges.push(term_range());
        }
    } else if course.restrict_enrollments_to_course_dates == Some(true) {
        ranges.push((course.start_at, course.conclude_at));
        if is_admin && term.is_some() {
            ranges.push(term_range());
        }
    } else if term.is_some() {
        ranges.push(term_range());
    } else {
        ranges.push((None, None));
    }

    if let Some(&(s, e)) = ranges.iter().find(|&&(s, e)| s.is_none_or(|s| s <= now) && e.is_none_or(|e| now <= e)) {
        return (wf_state.to_string(), s, e);
    }
    let global_start = ranges
        .iter()
        .filter_map(|&(s, e)| match (s, e) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        })
        .min();

    match global_start {
        None => (wf_state.to_string(), None, None),
        Some(gs) if gs < now => {
            let ended_at = ranges.iter().filter_map(|&(_, e)| e).min();
            ("completed".to_string(), ended_at, None)
        }
        // `fake_student?`: the student view may use the course before it starts
        Some(_) if kind == "StudentViewEnrollment" => (wf_state.to_string(), None, None),
        Some(gs) => {
            let st = if !is_admin {
                if wf_state == "active" { "pending_active" } else { "pending_invited" }
            } else {
                "inactive"
            };
            (st.to_string(), None, Some(gs))
        }
    }
}

/// `Enrollment#accept!` for an invited enrollment (REST accept and GraphQL
/// `AcceptEnrollmentInvitation`): the workflow state, the recalculated
/// `enrollment_states` row and the user's touch. `Ok(false)` when the
/// enrollment's state by date isn't `invited` (no current invitation).
pub async fn accept_invited_enrollment(
    pool: &canvas_db::PgPool,
    course_id: i64,
    enrollment_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let Some(plan) = plan_invitation(pool, course_id, enrollment_id, now).await? else {
        return Ok(false);
    };
    let mut tx = canvas_db::shards::begin_write(pool).await?;
    plan.apply(&mut tx, now).await?;
    tx.commit().await?;
    finish_invitation(pool, &plan, now).await.map_err(Fallback::after_write)?;
    Ok(true)
}

pub async fn plan_invitation(
    pool: &canvas_db::PgPool,
    course_id: i64,
    enrollment_id: i64,
    now: NaiveDateTime,
) -> Result<Option<store::InvitationAcceptance>, Fallback> {
    let course = store::scoped_course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let e = store::enrollment_in_course(pool, course_id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let sec = store::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let (cur_es, _, _) = compute_enrollment_state(
        "invited",
        &e.kind,
        e.start_at,
        e.end_at,
        &course,
        &sec,
        term.as_ref(),
        &overrides,
        now,
    );
    if cur_es != "invited" {
        return Ok(None);
    }
    let (es_state, es_start, es_until) = compute_enrollment_state(
        "active",
        &e.kind,
        e.start_at,
        e.end_at,
        &course,
        &sec,
        term.as_ref(),
        &overrides,
        now,
    );

    let conferences = if es_state == "active" && e.kind != "StudentViewEnrollment" {
        invite_all_conference_ids(pool, course.id, &e.kind).await?
    } else {
        Vec::new()
    };
    Ok(Some(store::InvitationAcceptance {
        enrollment: e, state: es_state, started_at: es_start, valid_until: es_until, conferences,
    }))
}

/// `sync_to_invite_all_conferences`: the course's active conferences with
/// `invite_all` that take an enrollment of `kind`.
pub async fn invite_all_conference_ids(pool: &canvas_db::PgPool, course_id: i64, kind: &str) -> Result<Vec<i64>, Fallback> {
    use canvas_db::groups_collab_store as groups;
    // `web_conferences.active`: every web_conferencing plugin's type, enabled or not
    let types = ["BigBlueButton".to_owned(), "Wimba".to_owned()];
    let mut out = Vec::new();
    for conf in groups::list_context_conferences(pool, "Course", course_id, &types, None).await? {
        let settings = canvas_policy::facts::Settings::parse(conf.settings.as_deref());
        if settings.truthy("invite_all") && !(settings.truthy("remove_observers") && kind == "ObserverEnrollment") {
            out.push(conf.id);
        }
    }
    Ok(out)
}

pub async fn finish_invitation(
    pool: &canvas_db::PgPool,
    plan: &store::InvitationAcceptance,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let e = &plan.enrollment;
    // `update_cached_due_dates` (after_commit); `accept`'s final score
    // recompute is the caller's
    if e.kind == "StudentEnrollment" || e.kind == "StudentViewEnrollment" {
        let ids = canvas_db::courses_rows::course_active_assignment_ids(pool, e.course_id).await?;
        canvas_db::modules_rows::recompute_slm_for_users(pool, e.course_id, e.root_account_id, &ids, &[e.user_id], now)
            .await?;
    }

    Ok(())
}

/// `Enrollment#reject!` for an invited enrollment (REST reject and GraphQL
/// `RejectEnrollmentInvitation`); `Ok(false)` when it isn't invited by date.
pub async fn reject_invited_enrollment(
    pool: &canvas_db::PgPool,
    course_id: i64,
    enrollment_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let owner = canvas_db::shards::ActiveShard::for_parent(pool, course_id).await?;
    let local_course = owner.stored(course_id)?;
    let local_enrollment = owner.stored(enrollment_id)?;
    let mut course = store::scoped_course(&owner.pool, local_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let mut e = store::enrollment_in_course(&owner.pool, local_course, local_enrollment).await?.ok_or(Fallback::NOT_FOUND)?;
    let sec = store::section_by_id(&owner.pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let term = store::term_by_id(&owner.pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = store::term_overrides(&owner.pool, &[course.enrollment_term_id]).await?;
    let (cur_es, _, _) = compute_enrollment_state(
        "invited",
        &e.kind,
        e.start_at,
        e.end_at,
        &course,
        &sec,
        term.as_ref(),
        &overrides,
        now,
    );
    if cur_es != "invited" {
        return Ok(false);
    }
    course.id = course_id;
    e.id = enrollment_id;
    // an invitation isn't restorable, so no observer link is created and
    // no root association is gained
    super::callbacks::transition(pool, &course, &e, super::callbacks::Event::Reject, &crate::routes::calendar::tz::CalTz::utc(), now).await?;
    Ok(true)
}

/// `self_enroll_student`'s broadcasts, planned before its writes: its first
/// save is self-enrolled (no invitation), and `accept` moves an enrollment
/// the save left invited or creation_pending to active, which broadcasts
/// `enrollment_accepted` to the section's admins.
pub async fn plan_self_enrollment(
    ctx: &crate::ctx::Ctx,
    course: &CourseRow,
    section: Option<&SectionRow>,
    me: i64,
) -> Result<crate::notifications_enrollment::EnrollmentBroadcast, Fallback> {
    let pool = ctx.app.db.default_pool();
    let section_id = match section {
        Some(s) => s.id,
        None => store::default_section(pool, course.id).await?.map_or(0, |s| s.id),
    };
    let existing = match store::built_in_role(pool, "StudentEnrollment", course.root_account_id).await? {
        Some(role) if me > 0 => {
            let mut conn = pool.acquire().await?;
            store::find_existing_enrollment(&mut conn, course.id, section_id, me, "StudentEnrollment", role.id, None).await?
        }
        _ => None,
    };
    let before_accept = match existing.as_ref().map(|e| e.workflow_state.as_str()) {
        Some("active") => "active",
        _ if course.workflow_state == "available" => "invited",
        _ => "creation_pending",
    };
    let save = crate::notifications_enrollment::EnrollmentSave {
        user_id: me,
        user_registered: true,
        kind: "StudentEnrollment",
        self_enrolled: true,
        course_id: course.id,
        course_created: course.workflow_state == "created",
        root_account_id: course.root_account_id,
        section_id,
        new_record: false,
        was: Some(before_accept),
        state: "active",
        effective: "active",
        re_send: false,
    };
    let mut broadcast = crate::notifications_enrollment::EnrollmentBroadcast::default();
    broadcast.plan(ctx, &save).await?;
    Ok(broadcast)
}

/// `Course#self_enroll_student` without the login copy (the caller checks):
/// an active, self-enrolled StudentEnrollment in `section` or the default
/// section, its enrollment state, the user's account associations, the save
/// callbacks, and `accept`'s final score recompute.
pub async fn self_enroll_student(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    section: Option<SectionRow>,
    me: i64,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let sec = match section {
        Some(s) => s,
        None => match store::default_section(pool, course.id).await? {
            Some(s) => s,
            None => store::create_default_section(pool, course, now).await?,
        },
    };
    let Some(role) = store::built_in_role(pool, "StudentEnrollment", course.root_account_id).await?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };
    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let term_overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let chain = store::account_chain_ids(pool, course.account_id).await?;

    let mut tx = canvas_db::shards::begin_write(pool).await?;
    let existing = store::find_existing_enrollment(
        &mut *tx,
        course.id,
        sec.id,
        me,
        "StudentEnrollment",
        role.id,
        None,
    )
    .await?;
    let was = existing.as_ref().map(|ex| ex.workflow_state.clone());
    let enrollment_id = if let Some(ex) = existing {
        store::update_enrollment_reused(
            &mut *tx,
            ex.id,
            course.id,
            sec.id,
            "active",
            ex.limit_privileges_to_course_section,
            Some(true),
            ex.start_at,
            ex.end_at,
            ex.temporary_enrollment_source_user_id,
            ex.temporary_enrollment_pairing_id,
            false,
            now,
        )
        .await?;
        ex.id
    } else {
        let uuid = random_uuid();
        store::insert_enrollment(
            &mut *tx,
            &NewEnrollment {
                user_id: me,
                course_id: course.id,
                kind: "StudentEnrollment",
                uuid: &uuid,
                workflow_state: "active",
                course_section_id: sec.id,
                root_account_id: course.root_account_id,
                role_id: role.id,
                associated_user_id: None,
                self_enrolled: Some(true),
                limit_privileges_to_course_section: false,
                start_at: None,
                end_at: None,
                temporary_enrollment_source_user_id: None,
                temporary_enrollment_pairing_id: None,
            },
            now,
        )
        .await?
    };

    let (es_state, es_start, es_until) = compute_enrollment_state(
        "active",
        "StudentEnrollment",
        None,
        None,
        course,
        &sec,
        term.as_ref(),
        &term_overrides,
        now,
    );
    // a new enrollment's create callback saves a blank state row first, then
    // the save and `accept` each recalculate it
    for _ in 0..if was.is_none() { 3 } else { 1 } {
        store::upsert_enrollment_state(&mut *tx, enrollment_id, course.root_account_id, &es_state, es_start, es_until, false, now)
            .await?;
    }
    store::ensure_user_account_associations(&mut *tx, me, &chain, course.root_account_id, now)
        .await?;
    store::touch_user(&mut *tx, me, now).await?;
    tx.commit().await?;
    // write-safety: after_enrollment_saved returns only AFTER_WRITE errors
    super::callbacks::after_enrollment_saved(pool, course, enrollment_id, was.as_deref(), now).await?;
    // `accept(force: true)`: `Enrollment.recompute_final_score_in_singleton`
    canvas_db::grade_calculator::recompute_final_score(pool, &[me], course.id, now, Default::default())
        .await
        .map_err(Fallback::after_write)?;
    Ok(enrollment_id)
}
