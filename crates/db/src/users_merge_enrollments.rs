//! `UserMerge#into`'s enrollment steps (`populate_past_lti_ids`,
//! `move_enrollments`) for a source user whose enrollments are plain
//! (no observer links) and conflict with the target's in at most one course
//! section. [`plan`] reads before any write; [`write`] runs inside the merge's
//! transaction, issuing Rails' own queries where it reads rows without
//! ORDER BY, so both see the same heap order.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool};

/// The enrollment `state` a conflict's surviving target row gets back from
/// `EnrollmentState.force_recalculation` (the caller computes it).
#[derive(Clone, Debug)]
pub struct Recalc {
    pub enrollment_id: i64,
    pub root_account_id: i64,
    pub state: String,
    pub started_at: Option<NaiveDateTime>,
    pub valid_until: Option<NaiveDateTime>,
}

/// One duplicate enrollment pair (`handle_conflicts(:user_id)`).
#[derive(Clone, Debug)]
pub struct Conflict {
    pub kind: String,
    pub role_id: i64,
    pub section_id: i64,
    /// `enrollment_keeper(scope)`.
    pub keeper: ConflictRow,
    /// The pair's other row.
    pub other: ConflictRow,
    /// When the keeper is the source's: the target row's recalculated state.
    pub recalc: Option<Recalc>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ConflictRow {
    pub id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub course_id: i64,
    pub root_account_id: i64,
}

#[derive(Clone, Debug)]
pub struct Plan {
    /// `populate_past_lti_ids`: the courses of the source's enrollments, in
    /// `distinct_on(:course_id)` order, that neither user has a past id for.
    pub past_lti_courses: Vec<i64>,
    pub from_uuid: Option<String>,
    pub from_lti_id: Option<String>,
    pub from_lti_context_id: Option<String>,
    pub conflict: Option<Conflict>,
}

/// Why the source's enrollments can't merge here, if they can't: observer
/// links, a course in a sub-account (the association rebuild only knows
/// root accounts), more than one conflict, or a conflict that isn't one row
/// per user.
pub async fn blocker(pool: &PgPool, from: i64, target: i64) -> Result<Option<&'static str>, sqlx::Error> {
    let observers: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE associated_user_id IN ($1, $2)
                          OR (user_id = $1 AND (associated_user_id IS NOT NULL OR type = 'ObserverEnrollment')))",
    )
    .bind(from)
    .bind(target)
    .fetch_one(pool)
    .await?;
    if observers {
        return Ok(Some("user merge observer enrollments"));
    }
    // `update_account_associations`: every course sits in a root account
    // one of the merged logins belongs to
    let sub: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e JOIN public.courses c ON c.id = e.course_id
                        WHERE e.user_id IN ($1, $2) AND e.workflow_state <> 'deleted'
                          AND (c.account_id <> c.root_account_id
                               OR NOT EXISTS (SELECT 1 FROM public.pseudonyms p WHERE p.user_id IN ($1, $2)
                                                AND p.workflow_state = 'active' AND p.account_id = c.account_id)))",
    )
    .bind(from)
    .bind(target)
    .fetch_one(pool)
    .await?;
    if sub {
        return Ok(Some("user merge enrollment account associations"));
    }
    // `Enrollment#destroy` beyond its rows, scores and state
    let side: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = $1 AND EXISTS (
                          SELECT 1 FROM public.assignments a WHERE a.context_type = 'Course' AND a.context_id = e.course_id AND a.workflow_state <> 'deleted'
                          UNION ALL SELECT 1 FROM public.web_conferences w WHERE w.context_type = 'Course' AND w.context_id = e.course_id
                          UNION ALL SELECT 1 FROM public.appointment_group_contexts g WHERE g.context_type = 'Course' AND g.context_id = e.course_id
                          UNION ALL SELECT 1 FROM public.allocation_rules r WHERE r.course_id = e.course_id AND r.workflow_state <> 'deleted'))",
    )
    .bind(from)
    .fetch_one(pool)
    .await?;
    if side {
        return Ok(Some("user merge enrollment course side effects"));
    }
    Ok(None)
}

/// `conflict_scope(:user_id).where(user_id: users)`: the duplicate groups.
async fn conflict_groups(pool: &PgPool, from: i64, target: i64) -> Result<Vec<(String, i64, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT type, role_id, course_section_id, COUNT(*) FROM public.enrollments WHERE user_id IN ($1, $2)
         GROUP BY type, role_id, course_section_id, associated_user_id HAVING COUNT(*) > 1",
    )
    .bind(from)
    .bind(target)
    .fetch_all(pool)
    .await
}

/// `enrollment_conflicts(e, :user_id, users)` as a relation: no ORDER BY.
const SCOPE: &str = "SELECT id, user_id, workflow_state, course_id, root_account_id FROM public.enrollments
     WHERE type = $1 AND role_id = $2 AND course_section_id = $3 AND user_id IN ($4, $5) AND associated_user_id IS NULL";

/// `enrollment_keeper(scope)`: Rails' ORDER BY, ties left to Postgres.
const KEEPER: &str = " ORDER BY CASE WHEN workflow_state='active' THEN 1
                          WHEN workflow_state='invited' THEN 2
                          WHEN workflow_state='creation_pending' THEN 3
                          WHEN workflow_state='completed' THEN 4
                          WHEN workflow_state='rejected' THEN 5
                          WHEN workflow_state='inactive' THEN 6
                          WHEN workflow_state='deleted' THEN 7
                          ELSE 8
                          END, updated_at DESC LIMIT 1";

/// The plan, or `Err(reason)`. `recalc` gets the target row of a conflict the
/// source's row wins, and returns its recalculated state (or a reason).
pub async fn plan(
    pool: &PgPool,
    from: &crate::users_rows::MergeUserRow,
    target: i64,
) -> Result<Result<(Plan, Option<ConflictRow>), &'static str>, sqlx::Error> {
    if let Some(why) = blocker(pool, from.id, target).await? {
        return Ok(Err(why));
    }
    let existing_past: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.user_past_lti_ids WHERE user_id = $1)")
        .bind(target)
        .fetch_one(pool)
        .await?;
    if existing_past {
        return Ok(Err("user merge target past LTI ids"));
    }
    if from.uuid.is_none() || from.lti_id.is_none() {
        return Ok(Err("user merge source without LTI ids"));
    }
    // `Enrollment.where(user_id: from).distinct_on("course_id")`
    let past_lti_courses: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT ON (course_id) course_id FROM public.enrollments WHERE user_id = $1 ORDER BY course_id",
    )
    .bind(from.id)
    .fetch_all(pool)
    .await?;
    let groups = conflict_groups(pool, from.id, target).await?;
    let conflict = match groups.as_slice() {
        [] => None,
        [(kind, role_id, section_id, 2)] => {
            let rows: Vec<ConflictRow> = sqlx::query_as(SCOPE)
                .bind(kind)
                .bind(role_id)
                .bind(section_id)
                .bind(from.id)
                .bind(target)
                .fetch_all(pool)
                .await?;
            if rows.len() != 2 || rows[0].user_id == rows[1].user_id {
                return Ok(Err("user merge enrollment conflict shape"));
            }
            let keeper: ConflictRow = sqlx::query_as(&format!("{SCOPE}{KEEPER}"))
                .bind(kind)
                .bind(role_id)
                .bind(section_id)
                .bind(from.id)
                .bind(target)
                .fetch_one(pool)
                .await?;
            let other = rows.iter().find(|r| r.id != keeper.id).cloned().expect("two rows");
            Some(Conflict { kind: kind.clone(), role_id: *role_id, section_id: *section_id, keeper, other, recalc: None })
        }
        _ => return Ok(Err("user merge several enrollment conflicts")),
    };
    // the target row the source's keeper promotes, for the caller to recalculate
    let needs_recalc = conflict.as_ref().filter(|c| c.keeper.user_id == from.id).map(|c| c.other.clone());
    if let Some(t) = &needs_recalc {
        let k = &conflict.as_ref().expect("conflict").keeper;
        if t.workflow_state != k.workflow_state {
            return Ok(Err("user merge enrollment conflict promotes the target's state"));
        }
    }
    Ok(Ok((
        Plan {
            past_lti_courses,
            from_uuid: from.uuid.clone(),
            from_lti_id: from.lti_id.clone(),
            from_lti_context_id: from.lti_context_id.clone(),
            conflict,
        },
        needs_recalc,
    )))
}

/// `populate_past_lti_ids`: `UserPastLtiId.bulk_insert_objects`.
pub async fn write_past_lti_ids(conn: &mut PgConnection, plan: &Plan, target: i64) -> Result<(), sqlx::Error> {
    for course in &plan.past_lti_courses {
        sqlx::query(
            "INSERT INTO public.user_past_lti_ids (user_id, context_id, context_type, user_uuid, user_lti_id, user_lti_context_id)
             VALUES ($1, $2, 'Course', $3, $4, $5)",
        )
        .bind(target)
        .bind(course)
        .bind(&plan.from_uuid)
        .bind(&plan.from_lti_id)
        .bind(&plan.from_lti_context_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// `build_more_data(objects)`: one record each, all with the first object's
/// user as `previous_user_id` (`user ||= o.user_id`).
async fn records(conn: &mut PgConnection, md: i64, rows: &[(i64, i64, String)]) -> Result<(), sqlx::Error> {
    let Some(first_user) = rows.first().map(|r| r.1) else {
        return Ok(());
    };
    for (id, _, ws) in rows {
        sqlx::query(
            "INSERT INTO public.user_merge_data_records (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
             VALUES ($1, $2, $3, 'Enrollment', $4)",
        )
        .bind(md)
        .bind(id)
        .bind(first_user)
        .bind(ws)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// `Enrollment#destroy`: deleted, its state and scores with it.
async fn destroy_enrollment(conn: &mut PgConnection, e: &ConflictRow, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    use crate::enrollments_store as es;
    es::update_enrollment_workflow_state(&mut *conn, e.id, "deleted", None, now).await?;
    es::upsert_enrollment_state(&mut *conn, e.id, e.root_account_id, "deleted", None, None, false, now).await?;
    es::delete_student_allocation_rules(&mut *conn, e.user_id, e.course_id).await?;
    es::soft_delete_enrollment_scores(&mut *conn, e.id, now).await?;
    es::touch_user(&mut *conn, e.user_id, now).await?;
    Ok(())
}

/// `move_enrollments` (the `:user_id` pass; the `:associated_user_id` pass
/// has nothing to do for these users).
pub async fn write_move(conn: &mut PgConnection, md: i64, plan: &Plan, from: i64, target: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    if let Some(c) = &plan.conflict {
        let scope: Vec<(i64, i64, String)> = sqlx::query_as(
            "SELECT id, user_id, workflow_state FROM public.enrollments
             WHERE type = $1 AND role_id = $2 AND course_section_id = $3 AND user_id IN ($4, $5) AND associated_user_id IS NULL",
        )
        .bind(&c.kind)
        .bind(c.role_id)
        .bind(c.section_id)
        .bind(from)
        .bind(target)
        .fetch_all(&mut *conn)
        .await?;
        if c.keeper.user_id == from {
            // the target's row takes the keeper's state, which is recalculated,
            // and the source's keeper goes
            records(&mut *conn, md, &scope).await?;
            sqlx::query("UPDATE public.enrollments SET workflow_state = $2 WHERE id = $1")
                .bind(c.other.id)
                .bind(&c.keeper.workflow_state)
                .execute(&mut *conn)
                .await?;
            sqlx::query(
                "UPDATE public.enrollment_states SET lock_version = COALESCE(lock_version, 0) + 1, state_is_current = false WHERE enrollment_id = $1",
            )
            .bind(c.other.id)
            .execute(&mut *conn)
            .await?;
            if let Some(r) = &c.recalc {
                crate::enrollments_store::upsert_enrollment_state(
                    &mut *conn, r.enrollment_id, r.root_account_id, &r.state, r.started_at, r.valid_until, false, now,
                )
                .await?;
            }
            destroy_enrollment(&mut *conn, &c.keeper, now).await?;
        } else if c.other.workflow_state != "deleted" {
            // `scope.active.where.not(id: keeper).where(user_id: from).destroy_all`
            records(&mut *conn, md, &[(c.other.id, c.other.user_id, c.other.workflow_state.clone())]).await?;
            destroy_enrollment(&mut *conn, &c.other, now).await?;
        }
    }
    // `Enrollment.active.where(user_id: from)`
    let to_move: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, user_id, workflow_state FROM public.enrollments WHERE (enrollments.workflow_state<>'deleted') AND user_id = $1",
    )
    .bind(from)
    .fetch_all(&mut *conn)
    .await?;
    records(&mut *conn, md, &to_move).await?;
    let ids: Vec<i64> = to_move.iter().map(|r| r.0).collect();
    sqlx::query("UPDATE public.enrollments SET user_id = $2, updated_at = $3 WHERE id = ANY($1)")
        .bind(&ids)
        .bind(target)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// An enrollment's current `enrollment_states.state`.
pub async fn current_state(pool: &PgPool, enrollment_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT state FROM public.enrollment_states WHERE enrollment_id = $1")
        .bind(enrollment_id)
        .fetch_optional(pool)
        .await
}
