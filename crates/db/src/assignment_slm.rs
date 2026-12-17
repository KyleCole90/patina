//! `SubmissionLifecycleManager#recompute` with the parts the plain
//! `modules_rows::recompute_slm_*` helpers leave out, run inline the way
//! test mode runs `delay_if_production`:
//! - `create_moderation_selections_for_assignment` for moderated assignments;
//! - `record_due_date_changes_for_auditable_assignments!` (anonymous or
//!   moderated assignments, when there is an executing user);
//! - `LatePolicyApplicator.for_assignment` after a single-assignment recompute.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// One `SubmissionLifecycleManager.recompute(_course)` call.
pub struct SlmRun<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub assignment_ids: &'a [i64],
    pub update_grades: bool,
    pub deprioritize_nonactive: bool,
    /// `create_sub_assignment_submissions` and `context.discussion_checkpoints_enabled?`
    pub checkpoints: bool,
    /// `executing_user`, or `with_executing_user`'s
    pub executing_user: Option<i64>,
    /// `!skip_late_policy_applicator`
    pub late_policy: bool,
}

#[derive(Debug)]
pub enum SlmError {
    Db(#[allow(dead_code)] sqlx::Error),
    Grade(#[allow(dead_code)] String),
}

impl From<sqlx::Error> for SlmError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

pub async fn recompute(pool: &PgPool, run: &SlmRun<'_>, now: NaiveDateTime) -> Result<(), SlmError> {
    recompute_for_students(pool, run, &[], now).await
}

/// A delayed lifecycle job can target specific students. An empty list
/// means the entire course, including moderation and due-date audits.
pub async fn recompute_for_students(
    pool: &PgPool,
    run: &SlmRun<'_>,
    users: &[i64],
    now: NaiveDateTime,
) -> Result<(), SlmError> {
    let only_users = (!users.is_empty()).then_some(users);
    let ids = run.assignment_ids;
    if ids.is_empty() {
        return Ok(());
    }
    // `AbstractAssignment.auditable` and `moderated_grading` among the ids
    let flags: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT id, COALESCE(anonymous_grading, FALSE), COALESCE(moderated_grading, FALSE) \
         FROM assignments WHERE id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let auditable: HashSet<i64> = if run.executing_user.is_some() {
        flags.iter().filter(|f| f.1 || f.2).map(|f| f.0).collect()
    } else {
        HashSet::new()
    };
    let moderated: HashSet<i64> = flags.iter().filter(|f| f.2).map(|f| f.0).collect();

    // `effective_due_dates.to_hash`: (assignment, students in row order)
    let mut edd_students: Vec<(i64, Vec<i64>)> = Vec::new();
    if !auditable.is_empty() || !moderated.is_empty() {
        let students: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM enrollments \
             WHERE course_id = $1 AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
             AND ($2::bigint[] IS NULL OR user_id = ANY($2)) \
             GROUP BY user_id \
             HAVING COUNT(NULLIF(workflow_state NOT IN ('rejected', 'deleted'), FALSE)) > 0",
        )
        .bind(run.course_id)
        .bind(only_users)
        .fetch_all(pool)
        .await?;
        if !students.is_empty() {
            let rows = crate::modules_rows::effective_due_date_rows(
                pool,
                run.course_id,
                ids,
                &students,
                run.deprioritize_nonactive,
            )
            .await?;
            let mut idx: HashMap<i64, usize> = HashMap::new();
            for r in rows {
                let i = *idx.entry(r.assignment_id).or_insert_with(|| {
                    edd_students.push((r.assignment_id, Vec::new()));
                    edd_students.len() - 1
                });
                if !edd_students[i].1.contains(&r.student_id) {
                    edd_students[i].1.push(r.student_id);
                }
            }
        }
    }

    // `current_cached_due_dates(auditable_entries)`
    let audit_pairs: Vec<(i64, i64)> = edd_students
        .iter()
        .filter(|(a, _)| auditable.contains(a))
        .flat_map(|(a, ss)| ss.iter().map(move |s| (*a, *s)))
        .collect();
    let (pair_asgs, pair_users): (Vec<i64>, Vec<i64>) = audit_pairs.iter().copied().unzip();
    let previous: HashMap<i64, crate::civil_date::WideTime> = if audit_pairs.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as::<_, (i64, crate::civil_date::WideTime)>(
            "SELECT s.id, s.cached_due_date FROM submissions s \
             JOIN UNNEST($1::int8[], $2::int8[]) AS v(a, u) ON s.assignment_id = v.a AND s.user_id = v.u \
             WHERE s.cached_due_date IS NOT NULL",
        )
        .bind(&pair_asgs)
        .bind(&pair_users)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect()
    };

    // `create_moderation_selections_for_assignment(assignment, student_due_dates.keys, @user_ids)`
    for (aid, students) in &edd_students {
        if !moderated.contains(aid) {
            continue;
        }
        let existing: Vec<i64> = sqlx::query_scalar(
            "SELECT student_id FROM moderated_grading_selections WHERE assignment_id = $1",
        )
        .bind(aid)
        .fetch_all(pool)
        .await?;
        for sid in students.iter().filter(|s| !existing.contains(s)) {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, *aid).await?; let __r = sqlx::query(
                "INSERT INTO moderated_grading_selections (assignment_id, student_id, created_at, updated_at) \
                 VALUES ($1, $2, $3, $3)",
            )
            .bind(scope.stored(*aid)?)
            .bind(scope.stored(*sid)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
        let extra: Vec<i64> = existing
            .into_iter()
            .filter(|s| !students.contains(s) && only_users.is_none_or(|ids| ids.contains(s)))
            .collect();
        if !extra.is_empty() {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, *aid).await?; let __r = sqlx::query("DELETE FROM moderated_grading_selections WHERE assignment_id = $1 AND student_id = ANY($2)")
                .bind(scope.stored(*aid)?)
                .bind(scope.stored_slice(&extra)?)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
        }
    }

    crate::modules_rows::recompute_slm(
        pool,
        run.course_id,
        run.root_account_id,
        ids,
        only_users,
        run.update_grades,
        run.deprioritize_nonactive,
        run.checkpoints,
        now,
    )
    .await?;

    // `record_due_date_changes_for_auditable_assignments!`
    if let (Some(user), false) = (run.executing_user, audit_pairs.is_empty()) {
        let updated: Vec<(i64, i64, Option<crate::civil_date::WideTime>)> = sqlx::query_as(
            "SELECT s.id, s.assignment_id, s.cached_due_date FROM submissions s \
             JOIN UNNEST($1::int8[], $2::int8[]) AS v(a, u) ON s.assignment_id = v.a AND s.user_id = v.u",
        )
        .bind(&pair_asgs)
        .bind(&pair_users)
        .fetch_all(pool)
        .await?;
        for (sub_id, aid, new_due) in updated {
            let old_due = previous.get(&sub_id).copied();
            if new_due == old_due {
                continue;
            }
            let quoted = |t: Option<crate::civil_date::WideTime>| t.map_or("null".to_string(), |t| format!("\"{}\"", t.utc_iso()));
            let payload = format!("{{\"due_at\":[{},{}]}}", quoted(old_due), quoted(new_due));
            { let mut scope = crate::shards::WriteScope::for_parent(pool, aid).await?; let __r = sqlx::query(
                "INSERT INTO anonymous_or_moderation_events \
                 (assignment_id, submission_id, user_id, event_type, payload, created_at, updated_at) \
                 VALUES ($1, $2, $3, 'submission_updated', $4::jsonb, $5, $5)",
            )
            .bind(scope.stored(aid)?)
            .bind(scope.stored(sub_id)?)
            .bind(scope.stored(user)?)
            .bind(payload)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
    }

    if run.late_policy && ids.len() == 1 {
        crate::submissions_grading::late_policy_applicator_for_assignment(pool, run.course_id, ids[0], now)
            .await
            .map_err(|e| match e {
                crate::submissions_grading::GradeError::Db(e) => SlmError::Db(e),
                other => SlmError::Grade(format!("{other:?}")),
            })?;
    }
    Ok(())
}

/// The account of `course_id` when a checkpointed parent is among `ids`.
pub async fn checkpointed_parent_account(pool: &PgPool, course_id: i64, ids: &[i64]) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT c.account_id FROM courses c WHERE c.id = $1 AND EXISTS ( \
           SELECT 1 FROM assignments a WHERE a.id = ANY($2) \
             AND COALESCE(a.has_sub_assignments, FALSE) AND a.workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_optional(pool)
    .await
}

/// An override's `due_at`.
pub async fn override_due_at(pool: &PgPool, id: i64) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar("SELECT due_at FROM assignment_overrides WHERE id = $1").bind(id).fetch_one(pool).await
}

/// `participating_students` of a course, or of one section in it: users with
/// an active student enrollment.
pub async fn participating_student_ids(pool: &PgPool, course_id: i64, section_id: Option<i64>) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e WHERE e.course_id = $1 AND e.workflow_state = 'active' \
         AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND ($2::int8 IS NULL OR e.course_section_id = $2) \
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .bind(section_id)
    .fetch_all(pool)
    .await
}

/// `CourseSection#participating_admins`: the course's active teachers, TAs and
/// designers in the section or not limited to their own.
pub async fn section_participating_admin_ids(pool: &PgPool, course_id: i64, section_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e WHERE e.course_id = $1 AND e.workflow_state = 'active' \
         AND e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment') \
         AND (e.course_section_id = $2 OR NOT COALESCE(e.limit_privileges_to_course_section, false)) ORDER BY e.user_id",
    )
    .bind(course_id)
    .bind(section_id)
    .fetch_all(pool)
    .await
}

/// An override's ADHOC students.
pub async fn override_student_ids(pool: &PgPool, override_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM assignment_override_students WHERE assignment_override_id = $1 \
         AND workflow_state = 'active' ORDER BY id",
    )
    .bind(override_id)
    .fetch_all(pool)
    .await
}

/// The course has a late policy with a deduction enabled.
pub async fn late_policy_enabled(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM late_policies WHERE course_id = $1 \
         AND (missing_submission_deduction_enabled OR late_submission_deduction_enabled))",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `Assignment#participants_with_overridden_due_at`: the students each active
/// override of the assignment that overrides `due_at` `applies_to_students`.
pub async fn participants_with_overridden_due_at(pool: &PgPool, course_id: i64, assignment_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT u.user_id FROM assignment_overrides o CROSS JOIN LATERAL ( \
           SELECT s.user_id FROM assignment_override_students s \
             WHERE o.set_type = 'ADHOC' AND s.assignment_override_id = o.id AND s.workflow_state = 'active' \
           UNION SELECT e.user_id FROM enrollments e \
             WHERE o.set_type IN ('CourseSection', 'Course') AND e.course_id = $1 AND e.workflow_state = 'active' \
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
               AND (o.set_type = 'Course' OR e.course_section_id = o.set_id) \
           UNION SELECT m.user_id FROM group_memberships m \
             WHERE o.set_type = 'Group' AND m.group_id = o.set_id AND m.workflow_state = 'accepted' \
         ) u WHERE o.assignment_id = $2 AND o.workflow_state = 'active' AND o.due_at_overridden ORDER BY u.user_id",
    )
    .bind(course_id)
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}
