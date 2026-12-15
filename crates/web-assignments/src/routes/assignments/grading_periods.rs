//! `SubmittablesGradingPeriodProtection` for an `Assignment`
//! (`lib/submittables_grading_period_protection.rb`).

pub use canvas_web_core::routes::assignments::grading_periods::*;

use chrono::NaiveDateTime;

use crate::api::Fallback;

/// `!account_membership_allows(user) && any_assignment_in_closed_grading_period?`
/// for an assignment group: what refuses `can_update_assignment_group?` and
/// the group's `:delete` (`EffectiveDueDates` over its published assignments).
pub(super) async fn group_locked_for(
    pool: &canvas_db::PgPool,
    course: (i64, i64, Option<i64>),
    group_id: i64,
    me: Option<i64>,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    closed_for_non_member(pool, course, me, now, |ids| async move {
        let published = canvas_db::serializer_assignment_rows::course_active_assignments(pool, ids)
            .await?
            .into_iter()
            .filter(|a| a.assignment_group_id == Some(group_id) && a.workflow_state == "published")
            .map(|a| a.id)
            .collect();
        Ok(published)
    })
    .await
}

/// `can_reorder_assignments?`'s refusal: a non-member moving an assignment
/// that's in a closed grading period for any student into another group.
pub(super) async fn moves_locked_for(
    pool: &canvas_db::PgPool,
    course: (i64, i64, Option<i64>),
    moved: Vec<i64>,
    me: Option<i64>,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    closed_for_non_member(pool, course, me, now, |_| async move { Ok(moved) }).await
}

/// `grading_periods? && !account_membership_allows(user)` and one of the
/// assignments `ids(course_id)` gives is in a closed grading period.
/// `course` is (id, account_id, enrollment_term_id).
async fn closed_for_non_member<F, Fut>(
    pool: &canvas_db::PgPool,
    (course_id, account_id, enrollment_term_id): (i64, i64, Option<i64>),
    me: Option<i64>,
    now: NaiveDateTime,
    ids: F,
) -> Result<bool, Fallback>
where
    F: FnOnce(i64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<i64>, canvas_db::Error>>,
{
    if !canvas_db::assignments_store::course_has_grading_periods(pool, course_id, enrollment_term_id).await? {
        return Ok(false);
    }
    if let Some(uid) = me {
        let chain = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
        let mut chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
        // `account_users_for`: the root chain includes Site Admin
        if let Some(sa) = canvas_db::accounts::special(pool, "site_admin").await? {
            chain_ids.push(sa.id);
        }
        if canvas_db::assignments_store::user_has_account_membership(pool, uid, &chain_ids).await? {
            return Ok(false);
        }
    }
    let ids = ids(course_id).await?;
    let closed = canvas_db::serializer_assignment_rows::assignment_group_in_closed_grading_period_ids(
        pool,
        course_id,
        enrollment_term_id.unwrap_or(0),
        &ids,
        now,
    )
    .await?;
    Ok(!closed.is_empty())
}
