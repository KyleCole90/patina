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
    // `return true if submittable_params[:only_visible_to_overrides]` (Ruby truthiness)
    if ap.get("only_visible_to_overrides").is_some_and(|v| !matches!(v, Param::Null | Param::Bool(false))) {
        return Ok(None);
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
/// a blank, non-string, or unparseable value.
fn cast_time(zone: &CalTz, p: Option<&Param>, now: NaiveDateTime) -> Result<Option<NaiveDateTime>, Fallback> {
    let Some(raw) = p.and_then(Param::text) else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    match crate::time_parse::zone_parse(zone, raw, now) {
        Ok(Some(t)) => Ok(Some(t)),
        _ => Ok(None),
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

const CHANGE_DUE_AT_IN_CLOSED: &str = "Cannot change the due date when due in a closed grading period";
const CHANGE_DUE_AT_TO_CLOSED: &str = "Cannot change the due date to a date within a closed grading period";
const CHANGE_ONLY_VISIBLE: &str = "Cannot set only visible to overrides when due in a closed grading period";

/// What `grading_periods_allow_submittable_update?` reads of the saved assignment.
pub(super) struct Was<'a> {
    pub submission_types: Option<&'a str>,
    pub due_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

/// The update params `grading_periods_allow_submittable_update?` reads:
/// `Some` for a key the params carry.
pub(super) struct UpdateParams<'a> {
    pub only_visible_to_overrides: Option<&'a Param>,
    pub due_at: Option<Option<&'a Param>>,
}

/// `grading_periods_allow_submittable_update?(assignment, params)`, the first
/// check `update_api_assignment` makes: `Some(403)` when the change moves a
/// due date into, out of or within a closed grading period.
#[allow(clippy::too_many_arguments)]
pub(super) async fn allow_update(
    call: &Call,
    course_id: i64,
    params: UpdateParams<'_>,
    was: &Was<'_>,
    grading_periods: bool,
    admin: bool,
    zone: &CalTz,
    now: NaiveDateTime,
) -> Result<Option<Response>, Fallback> {
    if matches!(was.submission_types, Some("not_graded" | "wiki_page")) {
        return Ok(None);
    }
    let only_visible = match params.only_visible_to_overrides {
        Some(v) => super::param_to_bool(v),
        None => was.only_visible_to_overrides,
    };
    let due_at = match params.due_at {
        Some(p) => cast_time(zone, p, now)?,
        None => was.due_at,
    };
    let secs = |d: Option<NaiveDateTime>| d.map_or(0, |d| d.and_utc().timestamp());
    let due_changed = secs(was.due_at) != secs(due_at);
    if only_visible == was.only_visible_to_overrides && !due_changed {
        return Ok(None);
    }
    if !grading_periods || admin {
        return Ok(None);
    }
    let periods = qdb::course_grading_periods(call.ctx.app.db.default_pool(), course_id).await?;
    if date_in_closed_grading_period(was.due_at, &periods, now) && !was.only_visible_to_overrides {
        return Ok(Some(if due_changed {
            forbidden(call, "due_at", CHANGE_DUE_AT_IN_CLOSED)
        } else {
            forbidden(call, "only_visible_to_overrides", CHANGE_ONLY_VISIBLE)
        }));
    }
    if only_visible && was.only_visible_to_overrides {
        return Ok(None);
    }
    if !date_in_closed_grading_period(due_at, &periods, now) {
        return Ok(None);
    }
    Ok(Some(forbidden(call, "due_at", CHANGE_DUE_AT_TO_CLOSED)))
}

/// `GradingPeriod.for_date_in_course(date:, course:)`: the period holding
/// `date`, or the last-ending period for a nil date.
fn period_for_date(periods: &[canvas_db::quizzes_store::GradingPeriodRow], date: Option<NaiveDateTime>) -> Option<i64> {
    match date {
        None => periods.iter().max_by_key(|p| p.end_date).map(|p| p.id),
        Some(d) => periods
            .iter()
            .find(|p| crate::routes::quizzes::common::grading_period_in_date_range(p, d))
            .map(|p| p.id),
    }
}

/// `update_grading_period_grades` after an existing assignment's save that
/// changed `due_at` in a course with grading periods: inline in test mode
/// (`delay_if_production`), queued otherwise. `recomputes_anyway` is
/// `needs_to_recompute_grade? || needs_to_update_submissions?`.
pub(super) async fn update_grading_period_grades(
    call: &Call,
    course_id: i64,
    due_was: Option<NaiveDateTime>,
    due_now: Option<NaiveDateTime>,
    recomputes_anyway: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    update_for_app(&call.ctx.app, course_id, due_was, due_now, recomputes_anyway, now).await
}

/// The assignment save callback also runs on AGS requests without a Canvas user.
pub(crate) async fn update_for_app(
    app: &crate::AppState,
    course_id: i64,
    due_was: Option<NaiveDateTime>,
    due_now: Option<NaiveDateTime>,
    recomputes_anyway: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = app.db.default_pool();
    let periods = qdb::course_grading_periods(pool, course_id).await?;
    let was = period_for_date(&periods, due_was);
    let is = period_for_date(&periods, due_now);
    if was == is {
        return Ok(());
    }
    if let Some(gp) = was {
        recompute_period(app, course_id, Some(gp), now).await?;
    }
    if !recomputes_anyway {
        recompute_period(app, course_id, is, now).await?;
    }
    Ok(())
}

/// `context.recompute_student_scores(grading_period_id:, ...)`.
async fn recompute_period(app: &crate::AppState, course_id: i64, grading_period_id: Option<i64>, now: NaiveDateTime) -> Result<(), Fallback> {
    let pool = app.db.default_pool();
    if app.test_mode {
        let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, course_id).await?;
        let opts = canvas_db::grade_calculator::RecomputeOptions { grading_period_id, ..Default::default() };
        canvas_db::grade_calculator::recompute_final_score(pool, &students, course_id, now, opts).await?;
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let course_gid = default_shard * 10_000_000_000_000 + course_id;
    let (job, opts) =
        canvas_jobs::ruby::course_recompute_student_scores(course_id, course_gid, None, grading_period_id, true, shard_id);
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

/// `Api::V1::Assignment::EDITABLE_ATTRS_IN_CLOSED_GRADING_PERIOD`
const EDITABLE_IN_CLOSED: &[&str] = &[
    "description",
    "submission_types",
    "peer_reviews",
    "peer_review_count",
    "anonymous_peer_reviews",
    "peer_reviews_due_at",
    "automatic_peer_reviews",
    "allowed_extensions",
    "due_at",
    "only_visible_to_overrides",
    "post_to_sis",
    "time_zone_edited",
    "graders_anonymous_to_graders",
    "grader_comments_visible_to_graders",
    "grader_names_visible_to_final_grader",
];

/// `assignment_editable_fields_valid?`'s errors for the `changed` columns, as
/// `render_create_or_update_result` renders them; `None` when every change is editable.
pub(super) async fn closed_period_field_errors(
    pool: &canvas_db::PgPool,
    changed: &[&str],
) -> Result<Option<serde_json::Value>, Fallback> {
    let mut bad: Vec<&str> = changed.iter().copied().filter(|c| !EDITABLE_IN_CLOSED.contains(c)).collect();
    if bad.is_empty() {
        return Ok(None);
    }
    // `changes.keys` follows the table's column order
    let order = canvas_db::assignments_store::assignment_column_order(pool).await.map_err(crate::api::raised::db_err)?;
    bad.sort_by_key(|c| order.iter().position(|o| o == c).unwrap_or(usize::MAX));
    // "backend is title, frontend is name"
    if let Some(i) = bad.iter().position(|c| *c == "title") {
        bad.remove(i);
        bad.push("name");
    }
    const MSG: &str = "cannot be changed because this assignment is due in a closed grading period";
    let mut errors = serde_json::Map::new();
    for attr in &bad {
        errors.insert((*attr).to_string(), json!([{ "attribute": attr, "message": MSG, "type": MSG }]));
    }
    if let Some(ws) = errors.remove("workflow_state") {
        errors.insert("published".into(), ws);
    }
    Ok(Some(json!({ "errors": errors })))
}
