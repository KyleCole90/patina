//! `Enrollment#destroy`, `conclude`, `deactivate`, `reactivate` and
//! `reject!` on an existing enrollment: the row, its `enrollment_states`
//! row, and the save callbacks that write elsewhere (linked observer
//! enrollments, appointments, groups, favorites, conferences, override
//! students, scores and the due date recompute). `delay_if_production`
//! work runs inline, as on the test server.

use canvas_db::enrollments_store::{self as store, CourseRow, EnrollmentRow, SectionRow};
use chrono::NaiveDateTime;
use crate::time_parse::WideTime;

use crate::api::Fallback;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Destroy,
    Conclude,
    Deactivate,
    Reactivate,
    /// `unconclude`: back to active, clearing `completed_at`
    Unconclude,
    Reject,
    Reinvite,
}

impl Event {
    pub fn to_state(self) -> &'static str {
        match self {
            Event::Destroy => "deleted",
            Event::Conclude => "completed",
            Event::Deactivate => "inactive",
            Event::Reactivate | Event::Unconclude => "active",
            Event::Reject => "rejected",
            Event::Reinvite => "invited",
        }
    }
}

pub fn is_student(kind: &str) -> bool {
    matches!(kind, "StudentEnrollment" | "StudentViewEnrollment")
}

/// A linked observer enrollment `update_linked_enrollments` saves.
pub struct Linked {
    /// `None` builds a new observer enrollment.
    pub existing: Option<EnrollmentRow>,
    pub observer_id: i64,
    pub state: (String, Option<WideTime>, Option<WideTime>),
    pub restricted: bool,
    pub role_id: i64,
}

/// What the save writes, read before the transaction so every refusal
/// comes before a write.
pub struct Plan {
    pub linked: Vec<Linked>,
    /// `audit_groups_for_deleted_enrollments`' memberships, as (group, membership).
    pub memberships: Vec<(canvas_db::groups_collab_store::GroupRow, canvas_db::groups_collab_store::GroupMembershipRow)>,
    pub override_students: Vec<i64>,
    /// ADHOC overrides the deletion leaves empty, as (override, assignment).
    pub emptied_overrides: Vec<(i64, i64)>,
    /// `remove_user_as_final_grader_immediately`'s assignments.
    pub final_grader_of: Vec<i64>,
    pub conferences: Vec<i64>,
}

/// The enrollment's own `enrollment_states` row after the event.
pub fn own_state(
    e: &EnrollmentRow,
    to: &str,
    course: &CourseRow,
    sec: &SectionRow,
    term: Option<&store::TermRow>,
    overrides: &[store::TermOverrideRow],
    now: NaiveDateTime,
) -> (String, Option<WideTime>, Option<WideTime>) {
    super::compute_enrollment_state(to, &e.kind, e.start_at, e.end_at, course, sec, term, overrides, now)
}

/// Runs `event` on `e` and its callbacks.
pub async fn transition(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    e: &EnrollmentRow,
    event: Event,
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    transition_with_due_dates(pool, course, e, event, zone, now, true).await
}

/// User#delete_enrollments suspends the per-enrollment due date callback
/// and recomputes once per affected course after all sections are gone.
pub async fn transition_with_due_dates(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    e: &EnrollmentRow,
    event: Event,
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
    due_dates: bool,
) -> Result<(), Fallback> {
    let owner = canvas_db::shards::ActiveShard::for_parent(pool, course.id).await?;
    let (scoped_course, scoped_e) = if owner.id == 0 {
        (course.clone(), e.clone())
    } else {
        let c = store::scoped_course(&owner.pool, owner.stored(course.id)?).await?.ok_or(Fallback::NOT_FOUND)?;
        let r = store::enrollment_in_course(&owner.pool, c.id, owner.stored(e.id)?)
            .await?.ok_or(Fallback::NOT_FOUND)?;
        (c, r)
    };
    transition_on_shard(pool, &owner, &scoped_course, &scoped_e, event, zone, now, due_dates).await
}

#[allow(clippy::too_many_arguments)]
async fn transition_on_shard(
    login_pool: &canvas_db::PgPool,
    owner: &canvas_db::shards::ActiveShard,
    course: &CourseRow,
    e: &EnrollmentRow,
    event: Event,
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
    due_dates: bool,
) -> Result<(), Fallback> {
    let pool = &owner.pool;
    let to = event.to_state();
    let from = e.workflow_state.as_str();
    let changed = from != to;
    let student = is_student(&e.kind);
    let deleted = matches!(to, "deleted" | "rejected");
    let sec = store::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let (es, es_start, es_until) = own_state(e, to, course, &sec, term.as_ref(), &overrides, now);

    let mut plan = Plan {
        linked: Vec::new(),
        memberships: Vec::new(),
        override_students: Vec::new(),
        emptied_overrides: Vec::new(),
        final_grader_of: Vec::new(),
        conferences: Vec::new(),
    };

    // `audit_groups_for_deleted_enrollments` (before_save)
    if changed && deleted && !matches!(from, "deleted" | "rejected") {
        let other = store::other_section_enrollment_exists(pool, course.id, e.user_id, e.id).await?;
        for (mid, gid, non_collaborative, restricted) in store::course_group_memberships_for_user(pool, sec.course_id, e.user_id).await? {
            if non_collaborative {
                if other {
                    continue;
                }
            } else if other {
                if !restricted {
                    continue;
                }
                let (others, common) = store::group_section_commonality(pool, gid, e.user_id, sec.id).await?;
                if !others || !common {
                    continue;
                }
            }
            let group = canvas_db::groups_collab_store::find_group(pool, gid).await?.ok_or(Fallback::NOT_FOUND)?;
            let membership = canvas_db::groups_collab_store::find_group_membership(pool, gid, mid).await?.ok_or(Fallback::NOT_FOUND)?;
            // refuses what the membership port doesn't cover, before any write
            crate::routes::groups_collab::due_date_assignments(pool, &group).await?;
            plan.memberships.push((group, membership));
        }
    }

    // `update_linked_enrollments` (after_save)
    if student && changed {
        plan.linked = plan_linked_on(login_pool, owner, course, e, Some(from), to, &sec, term.as_ref(), &overrides, now).await?;
    }

    // `update_assignment_overrides_if_needed`: deleting the last enrollment
    if changed && to == "deleted" && !store::other_active_enrollment_exists(pool, course.id, e.user_id, e.id).await? {
        let students = store::course_override_students_for_user(pool, course.id, e.user_id).await?;
        for (id, override_id, ws) in students {
            if ws == "deleted" {
                continue;
            }
            if let Some(asg) = store::adhoc_override_left_empty(pool, override_id, e.user_id).await?
                && !plan.emptied_overrides.iter().any(|(o, _)| *o == override_id)
            {
                plan.emptied_overrides.push((override_id, asg));
            }
            plan.override_students.push(id);
        }
    }
    // `Assignment.remove_user_as_final_grader` (Enrollment#destroy)
    if event == Event::Destroy
        && changed
        && matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment")
        && !store::other_enrollment_of_types_exists(pool, course.id, e.user_id, e.id, &["TaEnrollment", "TeacherEnrollment"]).await?
    {
        plan.final_grader_of = store::final_grader_assignment_ids(pool, course.id, e.user_id).await?;
    }
    let to_active = changed && to == "active";
    if to_active && e.kind != "StudentViewEnrollment" {
        plan.conferences = super::api::invite_all_conference_ids(pool, course.id, &e.kind).await?;
    }

    // the memberships go first: `audit_groups_for_deleted_enrollments` is a before_save
    for (group, membership) in &plan.memberships {
        crate::routes::groups_collab::remove_membership(pool, group, membership, now).await?;
    }
    let completed_at = match event {
        Event::Conclude => Some(Some(now)),
        Event::Unconclude if e.completed_at.is_some() => Some(None),
        _ => None,
    };
    let home_user = owner.returned(e.user_id).map_err(Fallback::after_write)?;
    let user_shard = canvas_db::shards::ActiveShard::for_parent(login_pool, home_user).await.map_err(Fallback::after_write)?;
    let fake = crate::auth::is_fake_student(&user_shard.pool, user_shard.stored(home_user).map_err(Fallback::after_write)?)
        .await.map_err(Fallback::after_write)?;
    let mut tx = canvas_db::shards::begin_write(pool).await.map_err(Fallback::after_write)?;
    let mut foreign_obs_touches = Vec::new();
    let w = async {
        if changed || completed_at.is_some() {
            store::update_enrollment_workflow_state(&mut tx, e.id, to, completed_at, now).await?;
        }
        if changed {
            let restricted = restricted_access(course, &es, &e.kind);
            store::upsert_enrollment_state(&mut tx, e.id, e.root_account_id, &es, es_start, es_until, restricted, now).await?;
            after_save_own(&mut tx, course, e.user_id, to, now).await?;
        }
        foreign_obs_touches = write_linked_on(login_pool, owner, &mut tx, e, to, &plan.linked, now).await?;
        for &id in &plan.override_students {
            store::soft_delete_override_student(&mut tx, id, now).await?;
        }
        if event == Event::Destroy && changed {
            store::soft_delete_enrollment_scores(&mut tx, e.id, now).await?;
        }
        if changed && canvas_core::id::GlobalId(e.user_id).shard() == 0 {
            store::touch_user(&mut tx, e.user_id, now).await?;
        }
        Ok::<_, canvas_db::Error>(())
    };
    w.await.map_err(Fallback::after_write)?;
    let mut gained = 0;
    let mut observer_gains: Vec<(i64, usize)> = Vec::new();
    if event == Event::Destroy && changed && owner.id == 0 {
        // `user.update_account_associations` defaults to `all_shards: true`,
        // which reconciles `user.associated_shards` (`[Shard.default]`).
        gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, e.user_id, fake, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    observer_gains.extend(sync_linked_associations_on(login_pool, owner, &mut tx, &plan.linked, now).await?);
    tx.commit().await.map_err(Fallback::after_write)?;

    // Touch foreign users on their home shard after commit.
    if changed && canvas_core::id::GlobalId(e.user_id).shard() != 0 {
        store::touch_home_user(login_pool, home_user, now).await.map_err(Fallback::after_write)?;
    }
    if event == Event::Destroy && changed && owner.id != 0 {
        // Reconcile `user.associated_shards` (`[Shard.default]`) on the login shard.
        let mut def_tx = canvas_db::shards::begin_write(login_pool).await.map_err(Fallback::after_write)?;
        let def_gained = canvas_db::courses_rows::sync_user_account_associations(&mut def_tx, home_user, fake, now)
            .await
            .map_err(Fallback::after_write)?;
        def_tx.commit().await.map_err(Fallback::after_write)?;
        let default_shard = canvas_db::default_shard_id(login_pool).await.map_err(Fallback::after_write)?;
        crate::routes::users::sync_new_roots_on(login_pool, now, home_user, def_gained, default_shard).await?;
    }
    for home_obs in foreign_obs_touches {
        store::touch_home_user(login_pool, home_obs, now).await.map_err(Fallback::after_write)?;
    }

    // after commit
    let after = async {
        // `destroy_override_if_needed` on each emptied ADHOC override, and its
        // after_commit `SubmissionLifecycleManager.recompute(assignment)`
        for &(ov, aid) in &plan.emptied_overrides {
            crate::routes::assignments::overrides::destroy_override_rows(pool, ov, aid, &crate::routes::assignments::overrides::RELOADED_DESTROY_LEAD, zone, now).await?;
            let (active, only_visible, has_subs) = store::override_destroy_recompute_inputs(pool, aid).await?;
            if active && has_subs {
                let run = canvas_db::assignment_slm::SlmRun {
                    course_id: course.id,
                    root_account_id: course.root_account_id,
                    assignment_ids: &[aid],
                    update_grades: only_visible,
                    deprioritize_nonactive: false,
                    checkpoints: false,
                    executing_user: None,
                    late_policy: true,
                };
                crate::routes::assignments::slm::recompute(pool, &run, now).await?;
            }
        }
        let owning_shard = if owner.id != 0 {
            owner.id
        } else {
            canvas_db::default_shard_id(login_pool).await?
        };
        for (uid, g) in std::iter::once((e.user_id, gained)).chain(observer_gains) {
            crate::routes::users::sync_new_roots_on(login_pool, now, uid, g, owning_shard).await?;
        }
        // the observers' saves (`update_linked_enrollments`) favorite first
        linked_favorites_on(login_pool, owner, course, to, &plan.linked, now).await?;
        if to_active {
            store::add_to_favorites(
                login_pool,
                home_user,
                owner.returned(course.id)?,
                owner.returned(course.root_account_id)?,
                now,
            ).await?;
            for &id in &plan.conferences {
                let mut conn = pool.acquire().await?;
                canvas_db::groups_collab_store::upsert_conference_participant(&mut conn, id, e.user_id, "invitee", e.root_account_id, now)
                    .await?;
            }
        }
        if student && changed {
            student_after_save(pool, course, e, false, to, now).await?;
        }
        // `update_cached_due_dates`
        if due_dates && student && changed {
            let ids = canvas_db::courses_rows::course_active_assignment_ids(pool, course.id).await?;
            let update_grades = from == "deleted" && matches!(to, "active" | "inactive");
            if update_grades {
                canvas_db::modules_rows::recompute_slm_for_users_with_grades(pool, course.id, course.root_account_id, &ids, &[e.user_id], now)
                    .await?;
            } else {
                canvas_db::modules_rows::recompute_slm_for_users(pool, course.id, course.root_account_id, &ids, &[e.user_id], now).await?;
            }
        }
        if event == Event::Destroy && changed {
            // `Enrollment.recompute_final_score_in_singleton`
            canvas_db::grade_calculator::recompute_final_score(pool, &[e.user_id], course.id, now, Default::default()).await?;
        }
        // `Assignment.remove_user_as_final_grader` (inline outside production)
        for &aid in &plan.final_grader_of {
            clear_final_grader(pool, aid, zone, now).await?;
        }
        Ok::<_, Fallback>(())
    };
    after.await.map_err(Fallback::after_write)
}

/// The own-row after_save callbacks of a workflow change that write other
/// rows: `cancel_future_appointments` and `delete_student_allocation_rules_if_needed`.
pub async fn after_save_own(
    conn: &mut canvas_db::PgConnection,
    course: &CourseRow,
    user_id: i64,
    to: &str,
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    if matches!(to, "completed" | "deleted") && !store::user_has_current_enrollment(conn, course.id, user_id).await? {
        store::cancel_future_appointments(conn, course.id, user_id, now).await?;
    }
    if matches!(to, "completed" | "inactive" | "deleted") {
        store::delete_student_allocation_rules(conn, user_id, course.id).await?;
    }
    Ok(())
}

/// `User#can_be_enrolled_in_course?`: a login in the course's root account
/// (`SisPseudonym.for(..., type: :implicit)`), or a pending user already
/// enrolled in the course.
pub async fn can_be_enrolled_in_course(pool: &canvas_db::PgPool, user_id: i64, course: &CourseRow) -> Result<bool, Fallback> {
    if store::user_has_pseudonym_in_account(pool, user_id, course.root_account_id).await? {
        return Ok(true);
    }
    let pending = canvas_db::users_rows::find_active_user(pool, user_id).await?.is_some_and(|u| u.workflow_state == "creation_pending");
    Ok(pending && store::user_has_enrollment_in_course(pool, user_id, course.id).await?)
}

async fn can_be_enrolled_in_course_on(
    login_pool: &canvas_db::PgPool,
    owner: &canvas_db::shards::ActiveShard,
    home_user: i64,
    user_on_course: i64,
    course: &CourseRow,
) -> Result<bool, Fallback> {
    if store::user_has_pseudonym_in_account(&owner.pool, user_on_course, course.root_account_id).await? {
        return Ok(true);
    }
    let user_shard = canvas_db::shards::ActiveShard::for_parent(login_pool, home_user).await?;
    let local_user = user_shard.stored(home_user)?;
    let home_root = owner.returned(course.root_account_id)?;
    let root_on_user = user_shard.stored(home_root)?;
    if user_shard.id != owner.id
        && store::user_has_pseudonym_in_account(&user_shard.pool, local_user, root_on_user).await?
    {
        return Ok(true);
    }
    let pending = canvas_db::users_rows::find_active_user(&user_shard.pool, local_user)
        .await?
        .is_some_and(|u| u.workflow_state == "creation_pending");
    Ok(pending && store::user_has_enrollment_in_course(&owner.pool, user_on_course, course.id).await?)
}

pub fn restricted_access(course: &CourseRow, state: &str, kind: &str) -> bool {
    if !matches!(kind, "StudentEnrollment" | "ObserverEnrollment") {
        return false;
    }
    let settings = canvas_policy::facts::Settings::parse(course.settings.as_deref());
    match state {
        "pending_invited" | "pending_active" => settings.truthy("restrict_student_future_view"),
        "completed" => settings.truthy("restrict_student_past_view"),
        _ => false,
    }
}

/// `update_linked_enrollments` (or, for a new enrollment, `create_linked_enrollments`)
/// on a student enrollment whose state went from `from` (`None`: new) to `to`.
#[allow(clippy::too_many_arguments)]
pub async fn plan_linked(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    e: &EnrollmentRow,
    from: Option<&str>,
    to: &str,
    sec: &SectionRow,
    term: Option<&store::TermRow>,
    overrides: &[store::TermOverrideRow],
    now: NaiveDateTime,
) -> Result<Vec<Linked>, Fallback> {
    let owner = canvas_db::shards::ActiveShard::for_parent(pool, course.id).await?;
    plan_linked_on(pool, &owner, course, e, from, to, sec, term, overrides, now).await
}

#[allow(clippy::too_many_arguments)]
async fn plan_linked_on(
    login_pool: &canvas_db::PgPool,
    owner: &canvas_db::shards::ActiveShard,
    course: &CourseRow,
    e: &EnrollmentRow,
    from: Option<&str>,
    to: &str,
    sec: &SectionRow,
    term: Option<&store::TermRow>,
    overrides: &[store::TermOverrideRow],
    now: NaiveDateTime,
) -> Result<Vec<Linked>, Fallback> {
    let home_student = owner.returned(e.user_id)?;
    let home_root = owner.returned(e.root_account_id)?;
    let student_shard = canvas_db::shards::ActiveShard::for_parent(login_pool, home_student).await?;
    let student_local = student_shard.stored(home_student)?;
    let mut student_roots = vec![student_shard.stored(home_root)?];
    if let Some(sa) = canvas_db::accounts::special(login_pool, "site_admin").await?.map(|a| a.id) {
        if sa != home_root {
            student_roots.push(student_shard.stored(sa)?);
        }
    }
    let role = store::built_in_role(&owner.pool, "ObserverEnrollment", e.root_account_id).await?;
    let restorable = from.is_none_or(|f| matches!(f, "inactive" | "deleted" | "completed"));
    let mut out = Vec::new();
    for obs_on_student in store::linked_observer_ids(&student_shard.pool, student_local, &student_roots).await? {
        let home_obs = student_shard.returned(obs_on_student)?;
        let observer_id = owner.stored(home_obs)?;
        let linked = store::linked_observer_enrollment(&owner.pool, observer_id, e.user_id, e.course_section_id).await?;
        // `active_linked_enrollment_for` never undeletes an explicitly deleted one
        let active = match from {
            Some(f) => linked.clone().filter(|l| !(l.workflow_state == "deleted" && f != "deleted")),
            None => None,
        };
        let existing = match active {
            Some(l) => Some(l),
            None if restorable => {
                // `create_linked_enrollment_for`
                if linked.as_ref().is_some_and(|l| !matches!(l.workflow_state.as_str(), "deleted" | "inactive")) {
                    continue;
                }
                if !can_be_enrolled_in_course_on(login_pool, owner, home_obs, observer_id, course).await? {
                    continue;
                }
                linked
            }
            None => continue,
        };
        let workflow = if to == "invited" { "active" } else { to };
        let state = super::compute_enrollment_state(workflow, "ObserverEnrollment", e.start_at, e.end_at, course, sec, term, overrides, now);
        let restricted = restricted_access(course, &state.0, "ObserverEnrollment");
        let role_id = match (&existing, &role) {
            (Some(l), _) => l.role_id,
            (None, Some(r)) => r.id,
            (None, None) => return Err(Fallback::nil_method("id")),
        };
        out.push(Linked { existing, observer_id, state, restricted, role_id });
    }
    Ok(out)
}

/// `Enrollment#update_from(student)` on each planned observer enrollment, or
/// a new one, with the observer's own save callbacks.
pub async fn write_linked(
    tx: &mut canvas_db::PgConnection,
    e: &EnrollmentRow,
    to: &str,
    linked: &[Linked],
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    let workflow = if to == "invited" { "active" } else { to };
    for l in linked {
        let (st, s0, s1) = &l.state;
        match &l.existing {
            Some(x) => {
                store::update_linked_from(
                    tx, x.id, e.course_id, e.course_section_id, e.root_account_id, workflow, e.start_at, e.end_at, e.sis_batch_id, now,
                )
                .await?;
                store::upsert_enrollment_state(tx, x.id, e.root_account_id, st, *s0, *s1, l.restricted, now).await?;
                if x.workflow_state != workflow {
                    if matches!(workflow, "completed" | "deleted") && !store::user_has_current_enrollment(tx, e.course_id, l.observer_id).await? {
                        store::cancel_future_appointments(tx, e.course_id, l.observer_id, now).await?;
                    }
                    if matches!(workflow, "completed" | "inactive" | "deleted") {
                        store::delete_student_allocation_rules(tx, l.observer_id, e.course_id).await?;
                    }
                    if canvas_core::id::GlobalId(l.observer_id).shard() == 0 {
                        store::touch_user(tx, l.observer_id, now).await?;
                    }
                }
            }
            None => {
                let id = store::insert_enrollment(
                    tx,
                    &store::NewEnrollment {
                        user_id: l.observer_id,
                        course_id: e.course_id,
                        kind: "ObserverEnrollment",
                        uuid: &crate::routes::users::profile_api::securish_uuid(),
                        workflow_state: workflow,
                        course_section_id: e.course_section_id,
                        root_account_id: e.root_account_id,
                        role_id: l.role_id,
                        associated_user_id: Some(e.user_id),
                        self_enrolled: None,
                        limit_privileges_to_course_section: false,
                        start_at: e.start_at,
                        end_at: e.end_at,
                        temporary_enrollment_source_user_id: None,
                        temporary_enrollment_pairing_id: None,
                    },
                    now,
                )
                .await?;
                // a new enrollment saves its state in its create callback too
                for _ in 0..2 {
                    store::upsert_enrollment_state(tx, id, e.root_account_id, st, *s0, *s1, l.restricted, now).await?;
                }
                if canvas_core::id::GlobalId(l.observer_id).shard() == 0 {
                    store::touch_user(tx, l.observer_id, now).await?;
                }
            }
        }
    }
    Ok(())
}

async fn write_linked_on(
    login_pool: &canvas_db::PgPool,
    owner: &canvas_db::shards::ActiveShard,
    tx: &mut canvas_db::PgConnection,
    e: &EnrollmentRow,
    to: &str,
    linked: &[Linked],
    now: NaiveDateTime,
) -> Result<Vec<i64>, canvas_db::Error> {
    let workflow = if to == "invited" { "active" } else { to };
    let mut foreign_touches = Vec::new();
    for l in linked {
        if l.existing.is_none() && canvas_core::id::GlobalId(l.observer_id).shard() != 0 {
            let home_obs = owner.returned(l.observer_id)?;
            store::ensure_user_shadow(login_pool, tx, home_obs, l.observer_id, owner.id).await?;
        }
        let touched = match &l.existing {
            Some(x) => x.workflow_state != workflow,
            None => true,
        };
        if touched && canvas_core::id::GlobalId(l.observer_id).shard() != 0 {
            foreign_touches.push(owner.returned(l.observer_id)?);
        }
    }
    write_linked(tx, e, to, linked, now).await?;
    Ok(foreign_touches)
}

/// `update_user_account_associations_if_necessary` for the new observer
/// enrollments: (observer, root associations gained).
pub async fn sync_linked_associations(
    pool: &canvas_db::PgPool,
    tx: &mut canvas_db::PgConnection,
    linked: &[Linked],
    now: NaiveDateTime,
) -> Result<Vec<(i64, usize)>, Fallback> {
    let mut out = Vec::new();
    for l in linked.iter().filter(|l| l.existing.is_none()) {
        let fake = crate::auth::is_fake_student(pool, l.observer_id).await.map_err(Fallback::after_write)?;
        let g = canvas_db::courses_rows::sync_user_account_associations(tx, l.observer_id, fake, now)
            .await
            .map_err(Fallback::after_write)?;
        out.push((l.observer_id, g));
    }
    Ok(out)
}

async fn sync_linked_associations_on(
    login_pool: &canvas_db::PgPool,
    owner: &canvas_db::shards::ActiveShard,
    tx: &mut canvas_db::PgConnection,
    linked: &[Linked],
    now: NaiveDateTime,
) -> Result<Vec<(i64, usize)>, Fallback> {
    let mut out = Vec::new();
    for l in linked.iter().filter(|l| l.existing.is_none()) {
        let home_obs = owner.returned(l.observer_id).map_err(Fallback::after_write)?;
        let obs_shard = canvas_db::shards::ActiveShard::for_parent(login_pool, home_obs)
            .await.map_err(Fallback::after_write)?;
        let fake = crate::auth::is_fake_student(&obs_shard.pool, obs_shard.stored(home_obs).map_err(Fallback::after_write)?)
            .await.map_err(Fallback::after_write)?;
        let g = canvas_db::courses_rows::sync_user_account_associations(tx, l.observer_id, fake, now)
            .await
            .map_err(Fallback::after_write)?;
        out.push((l.observer_id, g));
    }
    Ok(out)
}

/// `add_to_favorites_later` for observer enrollments that became active.
pub async fn linked_favorites(pool: &canvas_db::PgPool, course: &CourseRow, to: &str, linked: &[Linked], now: NaiveDateTime) -> Result<(), Fallback> {
    let workflow = if to == "invited" { "active" } else { to };
    for l in linked {
        let was = l.existing.as_ref().map(|x| x.workflow_state.as_str());
        if workflow == "active" && was != Some("active") {
            store::add_to_favorites(pool, l.observer_id, course.id, course.root_account_id, now).await?;
        }
    }
    Ok(())
}

async fn linked_favorites_on(
    login_pool: &canvas_db::PgPool,
    owner: &canvas_db::shards::ActiveShard,
    course: &CourseRow,
    to: &str,
    linked: &[Linked],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let workflow = if to == "invited" { "active" } else { to };
    let home_course = owner.returned(course.id)?;
    let home_root = owner.returned(course.root_account_id)?;
    for l in linked {
        let was = l.existing.as_ref().map(|x| x.workflow_state.as_str());
        if workflow == "active" && was != Some("active") {
            let home_obs = owner.returned(l.observer_id)?;
            store::add_to_favorites(login_pool, home_obs, home_course, home_root, now).await?;
        }
    }
    Ok(())
}

/// The save callbacks that write elsewhere for an enrollment the caller
/// just created (`was` is `None`) or saved from state `was`, run after the
/// caller's transaction committed: linked observer enrollments, copied
/// scores, favorites, conferences and the due date recompute.
pub async fn after_enrollment_saved(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    enrollment_id: i64,
    was: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    after_enrollment_saved_opts(pool, course, enrollment_id, was, true, now).await
}

/// [`after_enrollment_saved`]; `due_dates` false is
/// `Enrollment.suspend_callbacks(:set_update_cached_due_dates)`.
pub async fn after_enrollment_saved_opts(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    enrollment_id: i64,
    was: Option<&str>,
    due_dates: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let owner = canvas_db::shards::ActiveShard::for_parent(pool, course.id).await.map_err(Fallback::after_write)?;
    let (scoped_course, local_eid) = if owner.id == 0 {
        (course.clone(), enrollment_id)
    } else {
        let c = store::scoped_course(&owner.pool, owner.stored(course.id).map_err(Fallback::after_write)?)
            .await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
        let eid = owner.stored(enrollment_id).map_err(Fallback::after_write)?;
        (c, eid)
    };
    after_enrollment_saved_on(pool, &owner, &scoped_course, local_eid, was, due_dates, now).await
}

/// Shard-aware entry point when the caller already holds `login_pool` and `owner`.
pub async fn after_enrollment_saved_on(
    login_pool: &canvas_db::PgPool,
    owner: &canvas_db::shards::ActiveShard,
    course: &CourseRow,
    enrollment_id: i64,
    was: Option<&str>,
    due_dates: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = &owner.pool;
    let w = async {
        let e = store::enrollment_in_course(pool, course.id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let to = e.workflow_state.as_str();
        let changed = was != Some(to);
        if !changed {
            return Ok(());
        }
        let student = is_student(&e.kind);
        let sec = store::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
        let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
        let linked = if student {
            plan_linked_on(login_pool, owner, course, &e, was, to, &sec, term.as_ref(), &overrides, now).await?
        } else {
            Vec::new()
        };
        let mut tx = canvas_db::shards::begin_write(pool).await?;
        let foreign_obs_touches = write_linked_on(login_pool, owner, &mut tx, &e, to, &linked, now).await?;
        // `copy_scores_from_existing_enrollment`
        if student && was.is_none_or(|w| w == "deleted") {
            store::copy_scores_from_other_enrollment(&mut tx, &e, now).await?;
        }
        let gains = sync_linked_associations_on(login_pool, owner, &mut tx, &linked, now).await?;
        tx.commit().await?;
        for home_obs in foreign_obs_touches {
            store::touch_home_user(login_pool, home_obs, now).await?;
        }
        let owning_shard = if owner.id != 0 {
            owner.id
        } else {
            canvas_db::default_shard_id(login_pool).await?
        };
        for (uid, g) in gains {
            crate::routes::users::sync_new_roots_on(login_pool, now, uid, g, owning_shard).await?;
        }
        linked_favorites_on(login_pool, owner, course, to, &linked, now).await?;
        if to == "active" {
            store::add_to_favorites(
                login_pool,
                owner.returned(e.user_id)?,
                owner.returned(course.id)?,
                owner.returned(course.root_account_id)?,
                now,
            ).await?;
            if e.kind != "StudentViewEnrollment" {
                for id in super::api::invite_all_conference_ids(pool, course.id, &e.kind).await? {
                    let mut conn = pool.acquire().await?;
                    canvas_db::groups_collab_store::upsert_conference_participant(&mut conn, id, e.user_id, "invitee", e.root_account_id, now)
                        .await?;
                }
            }
        }
        if student {
            student_after_save(pool, course, &e, was.is_none(), to, now).await?;
        }
        if student && due_dates {
            let ids = canvas_db::courses_rows::course_active_assignment_ids(pool, course.id).await?;
            let update_grades = was.is_none_or(|w| w == "deleted" && matches!(to, "active" | "inactive"));
            if update_grades {
                canvas_db::modules_rows::recompute_slm_for_users_with_grades(pool, course.id, course.root_account_id, &ids, &[e.user_id], now)
                    .await?;
            } else {
                canvas_db::modules_rows::recompute_slm_for_users(pool, course.id, course.root_account_id, &ids, &[e.user_id], now).await?;
            }
        }
        Ok::<_, Fallback>(())
    };
    w.await.map_err(Fallback::after_write)
}

/// `StudentEnrollment`'s own after_save callbacks on a workflow change (or a
/// new enrollment): `evaluate_modules`, `republish_course_pace_if_needed` and
/// `republish_base_pace_if_needed`.
pub async fn student_after_save(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    e: &EnrollmentRow,
    new: bool,
    to: &str,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if new || (to == "deleted" && store::other_active_enrollment_exists(pool, course.id, e.user_id, e.id).await?) {
        store::mark_course_progressions_outdated(pool, course.id, e.user_id).await?;
    }
    if !canvas_policy::facts::Settings::parse(course.settings.as_deref()).truthy("enable_course_paces") {
        return Ok(());
    }
    let pace = if to == "deleted" {
        store::base_pace_id(pool, course.id, e.user_id).await?
    } else {
        store::student_pace_id(pool, course.id, e.course_section_id, e.user_id).await?
    };
    super::create_publish_progresses_at(pool, now, pace.as_slice()).await
}

/// `remove_user_as_final_grader`'s `update!(final_grader_id: nil)`: the
/// assignment's save callbacks read these before simply_versioned dumps it.
pub const FINAL_GRADER_REMOVAL_LEAD: [&str; 14] = [
    "final_grader_id",
    "workflow_state",
    "group_category_id",
    "turnitin_enabled",
    "vericite_enabled",
    "anonymous_grading",
    "moderated_grading",
    "lti_context_id",
    "grader_count",
    "title",
    "peer_review_count",
    "peer_reviews",
    "context_type",
    "points_possible",
];

/// Save the assignment and its version for inline and queued removals.
pub async fn clear_final_grader(
    pool: &canvas_db::PgPool,
    aid: i64,
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let before = canvas_db::assignment_versions::load_attrs(pool, aid).await.map_err(Fallback::after_write)?;
    store::clear_final_grader(pool, aid, now).await?;
    let mut attrs = canvas_db::assignment_versions::load_attrs(pool, aid).await.map_err(Fallback::after_write)?;
    if !before.same_except_updated_at(&attrs) {
        attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
        canvas_db::assignment_versions::insert_version_now(pool, aid, &attrs.version_yaml(&FINAL_GRADER_REMOVAL_LEAD), now).await?;
    }
    Ok(())
}
