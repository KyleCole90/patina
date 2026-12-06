//! `SubmittablesGradingPeriodProtection` for an `Assignment`
//! (`lib/submittables_grading_period_protection.rb`).

use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::quizzes_store as qdb;
use chrono::NaiveDateTime;
use serde_json::json;

use crate::api::{Call, Fallback, Param};
use crate::routes::calendar::tz::CalTz;
use crate::routes::quizzes::common::date_in_closed_grading_period;

pub(super) const SET_DUE_AT_IN_CLOSED: &str = "Cannot set the due date to a date within a closed grading period";

/// `grading_periods_allow_submittable_create?(assignment, params)`:
/// `Some(403)` when the new due date falls in a closed grading period.
/// `grading_periods` is the course's `grading_periods?`, `admin` the
/// user's `account_membership_allows`.
pub(super) async fn allow_create(
    call: &Call,
    course_id: i64,
    ap: &indexmap::IndexMap<String, Param>,
    grading_periods: bool,
    admin: bool,
    zone: &CalTz,
    now: NaiveDateTime,
) -> Result<Option<Response>, Fallback> {
    // `submission_types = params[:submission_types]` on a string column: an
    // array casts to its `to_s`, so only a bare "not_graded"/"wiki_page"
    // makes `graded?` false
    let ungraded = ap
        .get("submission_types")
        .and_then(Param::text)
        .is_some_and(|s| s == "not_graded" || s == "wiki_page");
    if ungraded || !grading_periods || admin {
        return Ok(None);
    }
    // `return true if submittable_params[:only_visible_to_overrides]` (Ruby
    // truthiness); the save then writes grading period scores Rust's
    // create path doesn't
    if ap.get("only_visible_to_overrides").is_some_and(|v| !matches!(v, Param::Null | Param::Bool(false))) {
        return Err(Fallback("assignment create only_visible_to_overrides with grading periods"));
    }
    let due_at = cast_time(zone, ap.get("due_at"), now)?;
    let periods = qdb::course_grading_periods(call.ctx.app.db.default_pool(), course_id).await?;
    if !date_in_closed_grading_period(due_at, &periods, now) {
        return Ok(None);
    }
    Ok(Some(forbidden(call, "due_at", SET_DUE_AT_IN_CLOSED)))
}

/// `render_create_or_update_result(:forbidden)` with one model error.
pub(super) fn forbidden(call: &Call, attribute: &str, message: &str) -> Response {
    call.enc.render(
        StatusCode::FORBIDDEN,
        json!({ "errors": { attribute: [{ "attribute": attribute, "type": message, "message": message }] } }),
    )
}

/// A time-zone-aware attribute's cast of a param: `Time.zone.parse`, nil for
/// a blank one. Anything the cast's other paths would decide goes to Rails.
fn cast_time(zone: &CalTz, p: Option<&Param>, now: NaiveDateTime) -> Result<Option<NaiveDateTime>, Fallback> {
    let raw = match p {
        None | Some(Param::Null) => return Ok(None),
        Some(p) => p.text().ok_or(Fallback("grading period check non-string due_at"))?,
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    match crate::time_parse::zone_parse(zone, raw, now) {
        Ok(Some(t)) => Ok(Some(t)),
        _ => Err(Fallback("grading period check unparseable due_at")),
    }
}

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
