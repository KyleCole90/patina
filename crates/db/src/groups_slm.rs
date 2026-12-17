//! `SubmissionLifecycleManager.recompute_users_for_course(users, course,
//! assignments)` for group memberships, run inline the way test mode runs
//! `delay_if_production`, with the parts `modules_rows::recompute_slm_for_users`
//! leaves out:
//! - `create_moderation_selections_for_assignment` for moderated assignments;
//! - `record_due_date_changes_for_auditable_assignments!` (anonymous or
//!   moderated assignments, under `with_executing_user`);
//! - `LatePolicyApplicator.for_assignment` after a single-assignment recompute.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::PgPool;

use crate::submissions_grading::GradeError;

/// One membership recompute.
pub struct MembershipSlm<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub assignment_ids: &'a [i64],
    pub user_ids: &'a [i64],
    /// `GroupMembership#process_cache_for_assignments` (one user) first
    /// deletes the user's submissions and touches the assignments.
    pub process_cache: bool,
    /// `SubmissionLifecycleManager.current_executing_user`
    pub executing_user: Option<i64>,
}

/// `cached_due_date.iso8601` in the request's `Time.zone`.
pub type Iso8601<'a> = &'a (dyn Fn(NaiveDateTime) -> String + Sync);

pub async fn recompute(pool: &PgPool, run: &MembershipSlm<'_>, iso8601: Iso8601<'_>, now: NaiveDateTime) -> Result<(), GradeError> {
    let ids = run.assignment_ids;
    if ids.is_empty() {
        return Ok(());
    }
    // `AbstractAssignment.auditable` (any workflow state) and `moderated_grading`
    let flags: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT id, COALESCE(anonymous_grading, FALSE), COALESCE(moderated_grading, FALSE) \
         FROM public.assignments WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let auditable: HashSet<i64> =
        if run.executing_user.is_some() { flags.iter().filter(|f| f.1 || f.2).map(|f| f.0).collect() } else { HashSet::new() };
    let moderated: HashSet<i64> =
        flags.iter().filter(|f| f.2).map(|f| f.0).collect();

    // `effective_due_dates.filter_students_to(users).to_hash`: (assignment, its students)
    let mut edd: Vec<(i64, Vec<i64>)> = Vec::new();
    if !auditable.is_empty() || !moderated.is_empty() {
        for r in crate::modules_rows::effective_due_date_rows(pool, run.course_id, ids, run.user_ids, false).await? {
            if !run.user_ids.contains(&r.student_id) {
                continue;
            }
            match edd.iter_mut().find(|(a, _)| *a == r.assignment_id) {
                Some((_, students)) if !students.contains(&r.student_id) => students.push(r.student_id),
                Some(_) => {}
                None => edd.push((r.assignment_id, vec![r.student_id])),
            }
        }
    }

    // `current_cached_due_dates(auditable_entries)`
    let pairs: Vec<(i64, i64)> =
        edd.iter().filter(|(a, _)| auditable.contains(a)).flat_map(|(a, ss)| ss.iter().map(move |s| (*a, *s))).collect();
    let (pair_asgs, pair_users): (Vec<i64>, Vec<i64>) = pairs.iter().copied().unzip();
    let previous: HashMap<i64, NaiveDateTime> = if pairs.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as::<_, (i64, NaiveDateTime)>(
            "SELECT s.id, s.cached_due_date FROM public.submissions s \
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

    // `create_moderation_selections_for_assignment(assignment, students, users)`
    for (aid, students) in edd.iter().filter(|(a, _)| moderated.contains(a)) {
        let existing: Vec<i64> =
            sqlx::query_scalar("SELECT student_id FROM public.moderated_grading_selections WHERE assignment_id = $1")
                .bind(aid)
                .fetch_all(pool)
                .await?;
        for sid in students.iter().filter(|s| !existing.contains(s)) {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, run.course_id).await?; let __r = sqlx::query(
                "INSERT INTO moderated_grading_selections (assignment_id, student_id, created_at, updated_at) \
                 VALUES ($1, $2, $3, $3)",
            )
            .bind(aid)
            .bind(sid)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
        // `extra_moderated_ids &= student_context`
        let extra: Vec<i64> =
            existing.into_iter().filter(|s| !students.contains(s) && run.user_ids.contains(s)).collect();
        if !extra.is_empty() {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, run.course_id).await?; let __r = sqlx::query("DELETE FROM moderated_grading_selections WHERE assignment_id = $1 AND student_id = ANY($2)")
                .bind(aid)
                .bind(&extra)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
        }
    }

    if run.process_cache {
        for &user in run.user_ids {
            crate::gradebook_rows::membership_recompute_due_dates(pool, run.course_id, run.root_account_id, ids, user, now).await?;
        }
    } else {
        crate::modules_rows::recompute_slm_for_users(pool, run.course_id, run.root_account_id, ids, run.user_ids, now).await?;
    }

    // `record_due_date_changes_for_auditable_assignments!`
    if let (Some(user), false) = (run.executing_user, pairs.is_empty()) {
        let updated: Vec<(i64, i64, Option<NaiveDateTime>)> = sqlx::query_as(
            "SELECT s.id, s.assignment_id, s.cached_due_date FROM public.submissions s \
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
            // ISO 8601 strings need no JSON escaping
            let js = |t: Option<NaiveDateTime>| t.map_or_else(|| "null".to_string(), |t| format!("\"{}\"", iso8601(t)));
            let payload = format!("{{\"due_at\":[{},{}]}}", js(old_due), js(new_due));
            { let mut scope = crate::shards::WriteScope::for_parent(pool, run.course_id).await?; let __r = sqlx::query(
                "INSERT INTO anonymous_or_moderation_events \
                 (assignment_id, submission_id, user_id, event_type, payload, created_at, updated_at) \
                 VALUES ($1, $2, $3, 'submission_updated', $4::jsonb, $5, $5)",
            )
            .bind(aid)
            .bind(sub_id)
            .bind(user)
            .bind(payload)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
    }

    if ids.len() == 1 {
        crate::submissions_grading::late_policy_applicator_for_assignment(pool, run.course_id, ids[0], now).await?;
    }
    Ok(())
}
