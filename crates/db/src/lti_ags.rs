//! LTI Advantage Assignment and Grade Services rows: line items and the
//! course facts the AGS controllers check.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct LineItem {
    pub id: i64,
    pub score_maximum: f64,
    pub label: Option<String>,
    pub resource_id: Option<String>,
    pub tag: Option<String>,
    pub start_date_time: Option<crate::civil_date::WideTime>,
    pub end_date_time: Option<crate::civil_date::WideTime>,
    pub assignment_id: i64,
    pub client_id: Option<i64>,
    /// jsonb as text, keys in Postgres order
    pub extensions: Option<String>,
    pub resource_link_uuid: Option<String>,
    pub assignment_context_id: i64,
    pub assignment_workflow_state: String,
    pub coupled: bool,
    pub lti_resource_link_id: Option<i64>,
}

const COLUMNS: &str = "li.id, li.score_maximum, li.label, li.resource_id, li.tag,
    li.start_date_time, li.end_date_time, li.assignment_id, li.client_id, li.extensions::text AS extensions,
    rl.resource_link_uuid::text AS resource_link_uuid, a.context_id AS assignment_context_id, a.workflow_state AS assignment_workflow_state,
    li.coupled, li.lti_resource_link_id
    FROM public.lti_line_items li
    LEFT JOIN public.lti_resource_links rl ON rl.id = li.lti_resource_link_id
    JOIN public.assignments a ON a.id = li.assignment_id";

/// `LineItemsController#index`'s scope: active line items of the course's
/// active assignments that have one of the key's line items, optionally by
/// resource link, tag and resource id, `ORDER BY id` (`Api.paginate`).
pub async fn index(
    pool: &PgPool,
    course_id: i64,
    client_id: i64,
    resource_link_uuid: Option<&[String]>,
    tag: Option<&[String]>,
    resource_id: Option<&[String]>,
) -> Result<Vec<LineItem>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS}
         WHERE li.workflow_state = 'active'
           AND li.assignment_id IN (
             SELECT a2.id FROM public.assignments a2
             JOIN public.lti_line_items li2 ON li2.assignment_id = a2.id
             LEFT JOIN public.lti_resource_links rl2 ON rl2.id = li2.lti_resource_link_id
             WHERE a2.type = 'Assignment' AND a2.workflow_state <> 'deleted'
               AND a2.context_type = 'Course' AND a2.context_id = $1 AND li2.client_id = $2
               AND ($3::text[] IS NULL OR rl2.resource_link_uuid::text = ANY($3)))
           AND ($4::text[] IS NULL OR li.tag = ANY($4))
           AND ($5::text[] IS NULL OR li.resource_id = ANY($5))
         ORDER BY li.id ASC"
    ))
    .bind(course_id)
    .bind(client_id)
    .bind(resource_link_uuid)
    .bind(tag)
    .bind(resource_id)
    .fetch_all(pool)
    .await
}

/// `Lti::LineItem.active.where(id:).take!`
pub async fn active(pool: &PgPool, id: i64) -> Result<Option<LineItem>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {COLUMNS} WHERE li.id = $1 AND li.workflow_state = 'active'"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `assignment.external_tool_tag&.url` (`has_one`, no conditions or order)
pub async fn assignment_tool_tag_url(pool: &PgPool, assignment_id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT url FROM public.content_tags WHERE context_type = 'Assignment' AND context_id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// What `course.completed? || course.soft_concluded_for_all?(types)` reads.
#[derive(Clone, Debug, FromRow)]
pub struct Conclusion {
    pub workflow_state: String,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub term_end_at: Option<NaiveDateTime>,
    pub override_end_at: Option<NaiveDateTime>,
}

pub async fn conclusion(pool: &PgPool, course_id: i64, types: &[&str]) -> Result<Option<Conclusion>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.workflow_state, c.conclude_at, c.restrict_enrollments_to_course_dates, t.end_at AS term_end_at,
           (SELECT max(o.end_at) FROM public.enrollment_dates_overrides o
             WHERE o.enrollment_term_id = c.enrollment_term_id AND o.enrollment_type = ANY($2)) AS override_end_at
         FROM public.courses c LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id WHERE c.id = $1",
    )
    .bind(course_id)
    .bind(types)
    .fetch_optional(pool)
    .await
}

/// `Shard.default.database_server_id`, the LTI Advantage throttle bucket's
/// cluster: `nil` for Switchman's `DefaultShard` (no default row).
pub async fn default_database_server_id(pool: &PgPool) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>(r#"SELECT database_server_id FROM public.switchman_shards WHERE "default" LIMIT 1"#)
        .fetch_optional(pool)
        .await?
        .flatten())
}

#[derive(Clone, Debug, FromRow)]
pub struct ResultRow {
    pub id: i64,
    pub lti_line_item_id: i64,
    pub user_lti_id: Option<String>,
    pub result_score: Option<f64>,
    pub result_maximum: Option<f64>,
    pub comment: Option<String>,
    /// jsonb as text
    pub extensions: Option<String>,
    pub user_id: i64,
    /// for `Lti::Result#result_score`'s rescale
    pub submission_grader_id: Option<i64>,
    pub points_possible: Option<f64>,
}

const RESULT_COLUMNS: &str = "r.id, r.lti_line_item_id, u.lti_id AS user_lti_id, r.result_score, r.result_maximum, r.comment,
    r.extensions::text AS extensions, r.user_id, s.grader_id AS submission_grader_id, sa.points_possible
    FROM public.lti_results r LEFT JOIN public.users u ON u.id = r.user_id
    LEFT JOIN public.submissions s ON s.id = r.submission_id LEFT JOIN public.assignments sa ON sa.id = s.assignment_id";

/// `Lti::Result.active.where(line_item:)`, `ORDER BY id` (`Api.paginate`).
pub async fn results(pool: &PgPool, line_item_id: i64) -> Result<Vec<ResultRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {RESULT_COLUMNS} WHERE r.lti_line_item_id = $1 AND r.workflow_state = 'active' ORDER BY r.id ASC"
    ))
    .bind(line_item_id)
    .fetch_all(pool)
    .await
}

/// `Lti::Result.active.find(id)`
pub async fn active_result(pool: &PgPool, id: i64) -> Result<Option<ResultRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {RESULT_COLUMNS} WHERE r.id = $1 AND r.workflow_state = 'active'"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `line_item.assignment_line_item?`: the assignment's first line item by
/// `created_at` (any state).
pub async fn first_line_item_id(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.lti_line_items WHERE assignment_id = $1 ORDER BY created_at ASC LIMIT 1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
}

/// The columns an AGS line item write sets.
#[derive(Clone, Debug, PartialEq)]
pub struct LineItemAttrs {
    pub score_maximum: f64,
    pub label: Option<String>,
    pub tag: Option<String>,
    pub resource_id: Option<String>,
    pub start_date_time: Option<crate::civil_date::WideTime>,
    pub end_date_time: Option<crate::civil_date::WideTime>,
}

/// `line_item.update!(attrs)` with something changed.
pub async fn update_line_item(pool: &PgPool, id: i64, a: &LineItemAttrs, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE lti_line_items SET score_maximum = $2, label = $3, tag = $4, resource_id = $5,
           start_date_time = $6, end_date_time = $7, updated_at = $8 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(a.score_maximum)
    .bind(&a.label)
    .bind(&a.tag)
    .bind(&a.resource_id)
    .bind(a.start_date_time)
    .bind(a.end_date_time)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The assignment attached to this tool's resource link. The controller
/// checks both the first line item (including deleted) and any active item.
pub async fn linked_assignment(pool: &PgPool, tool: i64, uuid: &str) -> Result<Option<(i64, Option<i64>, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT rl.id,
                (SELECT assignment_id FROM public.lti_line_items WHERE lti_resource_link_id = rl.id ORDER BY id LIMIT 1),
                EXISTS (SELECT 1 FROM public.lti_line_items WHERE lti_resource_link_id = rl.id AND workflow_state = 'active')
         FROM public.lti_resource_links rl WHERE rl.context_external_tool_id = $1 AND rl.resource_link_uuid::text = $2 LIMIT 1"
    )
    .bind(tool)
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

/// `Lti::LineItem.create_line_item!`'s new uncoupled line item.
pub async fn insert_line_item(
    pool: &PgPool,
    assignment_id: i64,
    root_account_id: i64,
    client_id: i64,
    a: &LineItemAttrs,
    resource_link_id: Option<i64>,
    extensions: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO lti_line_items (score_maximum, label, tag, resource_id, start_date_time, end_date_time,
           assignment_id, root_account_id, client_id, coupled, extensions, lti_resource_link_id, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, false, $11::jsonb, $12, 'active', $10, $10) RETURNING id",
    )
    .bind(a.score_maximum)
    .bind(&a.label)
    .bind(&a.tag)
    .bind(&a.resource_id)
    .bind(a.start_date_time)
    .bind(a.end_date_time)
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(client_id)
    .bind(now)
    .bind(extensions)
    .bind(scope.stored_opt(resource_link_id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `line_item.destroy!` (`Canvas::SoftDeletable`): its results first
/// (`dependent: :destroy`, each soft deleted), then the line item.
pub async fn soft_delete_line_item(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    // `Lti::Result.record_timestamps = false`: only the state changes
    sqlx::query("UPDATE lti_results SET workflow_state = 'deleted' WHERE lti_line_item_id = $1 AND workflow_state <> 'deleted'")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE lti_line_items SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `GradebookServices#user`: an active user with that `lti_id`, or the user
/// with that numeric id (`take`, no order); `None` sends the caller to
/// `user_past_lti_ids`.
pub async fn find_user(pool: &PgPool, lti_id: Option<&str>, id: Option<i64>) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT users.id FROM public.users
         WHERE (users.workflow_state <> 'deleted' AND users.lti_id = $1 AND users.lti_id IS NOT NULL) OR users.id = $2 LIMIT 1",
    )
    .bind(lti_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `context.user_past_lti_ids.find_by(user_lti_id:)&.user`
pub async fn past_lti_id_user(pool: &PgPool, course_id: i64, lti_id: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM public.user_past_lti_ids WHERE context_type = 'Course' AND context_id = $1 AND user_lti_id = $2 LIMIT 1",
    )
    .bind(course_id)
    .bind(lti_id)
    .fetch_optional(pool)
    .await
}

/// Whether the user has a student enrollment in the course whose
/// `enrollment_states.state` is one of `states` (`restricted_access` false
/// when `unrestricted`); `fake` adds `StudentViewEnrollment`.
pub async fn student_enrollment_in_states(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    fake: bool,
    states: &[&str],
    unrestricted: bool,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id
           WHERE e.course_id = $1 AND e.user_id = $2
             AND (e.type = 'StudentEnrollment' OR ($3 AND e.type = 'StudentViewEnrollment'))
             AND es.state = ANY($4) AND (NOT $5 OR es.restricted_access = false))",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(fake)
    .bind(states)
    .bind(unrestricted)
    .fetch_one(pool)
    .await
}

/// A result row as the scores service reads and writes it.
#[derive(Clone, Debug, FromRow)]
pub struct ScoreResult {
    pub id: i64,
    pub workflow_state: String,
    pub updated_at: NaiveDateTime,
    pub updated_year: i32,
}

/// `Lti::Result.where(line_item:, user:)` (any state), lowest id first.
pub async fn results_for_user(pool: &PgPool, line_item_id: i64, user_id: i64) -> Result<Vec<ScoreResult>, sqlx::Error> {
    sqlx::query_as("SELECT id, workflow_state, extract(year from updated_at)::int AS updated_year,
        CASE WHEN updated_at >= TIMESTAMP '262143-01-01' THEN updated_at -
             make_interval(years => (extract(year from updated_at)::int / 400 - 5) * 400)
             ELSE updated_at END AS updated_at FROM public.lti_results WHERE lti_line_item_id = $1 AND user_id = $2 ORDER BY id")
        .bind(line_item_id)
        .bind(user_id)
        .fetch_all(pool)
        .await
}

/// The columns `scores_params` sets on a result.
pub struct ResultAttrs<'a> {
    pub activity_progress: Option<&'a str>,
    pub grading_progress: Option<&'a str>,
    pub comment: Option<&'a str>,
    /// jsonb text
    pub extensions: &'a str,
    pub result_score: Option<f64>,
    pub result_maximum: Option<f64>,
}

/// `line_item.results.create!(scores_params.merge(created_at:, updated_at:, user:, submission:))`
pub async fn insert_result(
    pool: impl sqlx::PgExecutor<'_>,
    line_item_id: i64,
    user_id: i64,
    submission_id: Option<i64>,
    root_account_id: i64,
    a: &ResultAttrs<'_>,
    at: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO lti_results (lti_line_item_id, user_id, submission_id, root_account_id, activity_progress,
           grading_progress, comment, extensions, result_score, result_maximum, created_at, updated_at, workflow_state)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::jsonb, $9, $10, $11::text::timestamp, $11::text::timestamp, 'active') RETURNING id",
    )
    .bind(line_item_id)
    .bind(user_id)
    .bind(submission_id)
    .bind(root_account_id)
    .bind(a.activity_progress)
    .bind(a.grading_progress)
    .bind(a.comment)
    .bind(a.extensions)
    .bind(a.result_score)
    .bind(a.result_maximum)
    .bind(at)
    .fetch_one(pool)
    .await
}

/// `result.update!(scores_params.merge(updated_at: timestamp))`; a key
/// `scores_params` doesn't have keeps its value.
pub async fn update_result(pool: &PgPool, id: i64, a: &ResultAttrs<'_>, keep_comment: bool, at: &str) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE lti_results SET activity_progress = $2, grading_progress = $3,
           comment = CASE WHEN $8 THEN comment ELSE $4 END, extensions = $5::jsonb,
           result_score = $6, result_maximum = $7, updated_at = $9::text::timestamp WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(a.activity_progress)
    .bind(a.grading_progress)
    .bind(a.comment)
    .bind(a.extensions)
    .bind(a.result_score)
    .bind(a.result_maximum)
    .bind(keep_comment)
    .bind(at)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Check out-of-range dates before committing a grade. Rails rolls back
/// the grade with a failed Lti::Result insert.
pub async fn validate_score_time(pool: &PgPool, at: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT $1::text::timestamp").bind(at).execute(pool).await.map(drop)
}

/// What the scores service reads off the submission and assignment.
#[derive(Clone, Debug, FromRow)]
pub struct ScoreSubmission {
    pub submission_type: Option<String>,
    pub id: i64,
    pub score: Option<f64>,
    pub root_account_id: Option<i64>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub grader_id: Option<i64>,
    pub attempt: Option<i32>,
    pub extra_attempts: Option<i32>,
    pub submitted_at: Option<NaiveDateTime>,
}

pub async fn submission_for(pool: &PgPool, assignment_id: i64, user_id: i64) -> Result<Option<ScoreSubmission>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, score, root_account_id, cached_due_date, grader_id, attempt, extra_attempts, submitted_at, submission_type
         FROM public.submissions WHERE assignment_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `Progress.find(id).update!(created_at: submitted_at)` in `ScoresController`.
pub async fn set_progress_created_at(pool: &PgPool, id: i64, created_at: NaiveDateTime, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE progresses SET created_at = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(created_at)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoreAssignment {
    pub id: i64,
    pub workflow_state: String,
    pub grading_type: Option<String>,
    pub allowed_attempts: Option<i32>,
    pub assignment_group_id: Option<i64>,
    pub post_manually: Option<bool>,
    pub title: Option<String>,
}

pub async fn score_assignment(pool: &PgPool, id: i64) -> Result<Option<ScoreAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.workflow_state, a.grading_type, a.allowed_attempts, a.assignment_group_id, a.title,
           (SELECT pp.post_manually FROM public.post_policies pp WHERE pp.assignment_id = a.id LIMIT 1) AS post_manually
         FROM public.assignments a WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `ErrorReport.log_exception(nil, e)` with no request info: what
/// `Reporter#log_error` assigns.
pub async fn insert_error_report(
    pool: &PgPool,
    category: &str,
    message: &str,
    email: &str,
    data: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO error_reports (category, message, backtrace, email, data, created_at, updated_at)
         VALUES ($1, $2, '', $3, $4, $5, $5) RETURNING id",
    )
    .bind(category)
    .bind(message)
    .bind(email)
    .bind(data)
    .bind(now)
    .fetch_one(&mut *tx)
    .await

    }?;
    tx.commit().await?;
    Ok(__res)
}

/// `touch_context`: the course's `updated_at`.
pub async fn touch_course(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1").bind(scope.stored(course_id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// `course.active_users.order(:id).select(:id)`: users with an active
/// enrollment in the course.
pub async fn nrps_user_ids(
    pool: &PgPool,
    course_id: i64,
    types: Option<&[&str]>,
    assignment_id: Option<i64>,
    student_types: &[&str],
) -> Result<Vec<i64>, sqlx::Error> {
    // An assignment link narrows only learners. A user with an instructor
    // enrollment still belongs in the unfiltered or instructor-only list.
    sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM public.users u JOIN public.enrollments e ON e.user_id = u.id
         WHERE e.course_id = $1 AND e.workflow_state = 'active'
           AND ($2::text[] IS NULL OR e.type = ANY($2))
           AND ($3::bigint IS NULL OR NOT e.type = ANY($4) OR EXISTS (
             SELECT 1 FROM public.submissions s
             WHERE s.user_id = u.id AND s.assignment_id = $3 AND s.workflow_state <> 'deleted'
           )) ORDER BY u.id",
    )
    .bind(course_id)
    .bind(types)
    .bind(assignment_id)
    .bind(student_types)
    .fetch_all(pool)
    .await
}

/// `course.participating_enrollments.where(user_id:).order(:user_id)`:
/// (user id, enrollment type).
pub async fn nrps_enrollments(pool: &PgPool, course_id: i64, user_ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, type FROM public.enrollments
         WHERE course_id = $1 AND workflow_state = 'active' AND user_id = ANY($2) ORDER BY user_id, id",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// A member's `users` columns for NRPS.
#[derive(Clone, Debug, FromRow)]
pub struct NrpsUser {
    pub locale: Option<String>,
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub lti_id: Option<String>,
    pub lti_context_id: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
}

pub async fn nrps_users(pool: &PgPool, ids: &[i64]) -> Result<Vec<NrpsUser>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, locale, name, sortable_name, lti_id, lti_context_id, avatar_image_url, avatar_image_source
         FROM public.users WHERE id = ANY($1) ORDER BY id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `Course.not_completed.exists?(id)`: not completed, not past its own
/// conclude date, nor (without one) its term's end.
pub async fn course_not_completed(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.courses c JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.id = $1 AND c.workflow_state <> 'completed'
           AND (c.conclude_at IS NULL OR c.conclude_at >= $2)
           AND (c.conclude_at IS NOT NULL OR t.end_at IS NULL OR t.end_at >= $2))",
    )
    .bind(course_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// An active `lti_notice_handlers` row: (notice type, url, max batch size).
pub async fn notice_handlers(pool: &PgPool, tool_id: i64) -> Result<Vec<(String, String, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT notice_type, url, max_batch_size FROM public.lti_notice_handlers
         WHERE context_external_tool_id = $1 AND workflow_state = 'active' ORDER BY id",
    )
    .bind(tool_id)
    .fetch_all(pool)
    .await
}

/// `tool.lti_notice_handlers.active.where(notice_type:).destroy_all`
/// (soft delete, one row at a time in id order).
pub async fn delete_notice_handlers(pool: &PgPool, tool_id: i64, notice_type: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, tool_id).await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM lti_notice_handlers
         WHERE context_external_tool_id = $1 AND workflow_state = 'active' AND notice_type = $2 ORDER BY id",
    )
    .bind(scope.stored(tool_id)?)
    .bind(notice_type)
    .fetch_all(&mut *scope.tx)
    .await?;
    for id in ids {
        sqlx::query("UPDATE lti_notice_handlers SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn insert_notice_handler(
    pool: &PgPool,
    tool_id: i64,
    account_id: i64,
    root_account_id: i64,
    notice_type: &str,
    url: &str,
    max_batch_size: Option<i32>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO lti_notice_handlers
           (account_id, notice_type, url, workflow_state, root_account_id, context_external_tool_id, created_at, updated_at, max_batch_size)
         VALUES ($1, $2, $3, 'active', $4, $5, $6, $6, $7) RETURNING id",
    )
    .bind(scope.stored(account_id)?)
    .bind(notice_type)
    .bind(url)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(tool_id)?)
    .bind(now)
    .bind(max_batch_size)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `User.active.find_by(lti_id:)`: (id, root_account_ids).
pub async fn active_user_by_lti_id(pool: &PgPool, lti_id: &[String]) -> Result<Option<(i64, Vec<i64>, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, root_account_ids, lti_id FROM public.users WHERE lti_id = ANY($1) AND workflow_state <> 'deleted' LIMIT 1")
        .bind(lti_id)
        .fetch_optional(pool)
        .await
}

/// `user_eulas_scope.where(timestamp: from..).exists?`
pub async fn eula_acceptance_since(pool: &PgPool, user_id: i64, tool_id: i64, from: NaiveDateTime) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.lti_asset_processor_eula_acceptances
         WHERE user_id = $1 AND context_external_tool_id = $2 AND workflow_state = 'active' AND timestamp >= $3)",
    )
    .bind(user_id)
    .bind(tool_id)
    .bind(from)
    .fetch_one(pool)
    .await
}

/// `destroy_all` on a tool's acceptances (all of them, or one user's
/// active ones): soft deletes, one row at a time in id order.
pub async fn delete_eula_acceptances(pool: &PgPool, tool_id: i64, user_id: Option<i64>, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id.unwrap_or(0)).await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM lti_asset_processor_eula_acceptances
         WHERE context_external_tool_id = $1 AND workflow_state = 'active' AND ($2::bigint IS NULL OR user_id = $2) ORDER BY id",
    )
    .bind(scope.stored(tool_id)?)
    .bind(scope.stored_opt(user_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;
    for id in ids {
        sqlx::query("UPDATE lti_asset_processor_eula_acceptances SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn insert_eula_acceptance(
    pool: &PgPool,
    user_id: i64,
    tool_id: i64,
    root_account_id: i64,
    accepted: bool,
    timestamp: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    sqlx::query(
        "INSERT INTO lti_asset_processor_eula_acceptances
           (user_id, accepted, timestamp, context_external_tool_id, workflow_state, created_at, updated_at, root_account_id)
         VALUES ($1, $2, $3, $4, 'active', $5, $5, $6)",
    )
    .bind(scope.stored(user_id)?)
    .bind(accepted)
    .bind(timestamp)
    .bind(scope.stored(tool_id)?)
    .bind(now)
    .bind(scope.stored(root_account_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The columns `account_json(read_only: true)` reads.
#[derive(Clone, Debug, FromRow)]
pub struct LookupAccount {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub uuid: Option<String>,
    pub default_time_zone: Option<String>,
}

pub async fn lookup_account(pool: &PgPool, id: i64) -> Result<Option<LookupAccount>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, uuid, default_time_zone
         FROM public.accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `context_type.find_by(lti_context_id:)`: the id of the course or
/// account with this opaque id.
pub async fn context_by_lti_context_id(pool: &PgPool, table: &str, lti_context_id: &str) -> Result<Option<i64>, sqlx::Error> {
    let sql = match table {
        "courses" => "SELECT id FROM public.courses WHERE lti_context_id = $1 LIMIT 1",
        _ => "SELECT id FROM public.accounts WHERE lti_context_id = $1 LIMIT 1",
    };
    sqlx::query_scalar(sql).bind(lti_context_id).fetch_optional(pool).await
}

/// A `feature_flags` row as `as_json` renders it (columns in table order).
#[derive(Clone, Debug, FromRow)]
pub struct FeatureFlagJson {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub feature: String,
    pub state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub root_account_ids: Vec<i64>,
}

pub async fn feature_flag_json(pool: &PgPool, id: i64) -> Result<Option<FeatureFlagJson>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, feature, state, created_at, updated_at, root_account_ids
         FROM public.feature_flags WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// An active `lti_asset_processors` row with its assignment's course.
#[derive(Clone, Debug, FromRow)]
pub struct AssetProcessor {
    pub id: i64,
    pub assignment_id: i64,
    pub context_external_tool_id: i64,
    pub root_account_id: i64,
    pub course_id: i64,
}

pub async fn active_asset_processor(pool: &PgPool, id: i64) -> Result<Option<AssetProcessor>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.id, p.assignment_id, p.context_external_tool_id, p.root_account_id, a.context_id AS course_id
         FROM public.lti_asset_processors p JOIN public.assignments a ON a.id = p.assignment_id
         WHERE p.id = $1 AND p.workflow_state = 'active' AND a.context_type = 'Course'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// An `lti_assets` row by uuid, with its submission's assignment, attempt and body.
#[derive(Clone, Debug, FromRow)]
pub struct Asset {
    pub uuid: String,
    pub id: i64,
    pub submission_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub discussion_entry_version_id: Option<i64>,
    pub submission_attempt: Option<i32>,
    pub assignment_id: Option<i64>,
    pub attempt: Option<i32>,
    pub body: Option<String>,
}

pub async fn asset_by_uuid(pool: &PgPool, uuid: &[String]) -> Result<Option<Asset>, sqlx::Error> {
    sqlx::query_as(
        "SELECT x.uuid::text AS uuid, x.id, x.submission_id, x.attachment_id, x.discussion_entry_version_id, x.submission_attempt,
                s.assignment_id, s.attempt, s.body
         FROM public.lti_assets x LEFT JOIN public.submissions s ON s.id = x.submission_id
         WHERE x.uuid::text = ANY($1) LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

/// `reports_scope.where("timestamp > ?", ts).exists?` (any state).
pub async fn newer_asset_report(pool: &PgPool, processor_id: i64, asset_id: i64, report_type: &str, ts: NaiveDateTime) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.lti_asset_reports
         WHERE lti_asset_processor_id = $1 AND lti_asset_id = $2 AND report_type = $3 AND timestamp > $4)",
    )
    .bind(processor_id)
    .bind(asset_id)
    .bind(report_type)
    .bind(ts)
    .fetch_one(pool)
    .await
}

/// `reports_scope.where(timestamp: ..ts).destroy_all`: soft deletes, one row
/// at a time in id order (rows already deleted don't change).
async fn delete_asset_reports_upto(conn: &mut sqlx::PgConnection, processor_id: i64, asset_id: i64, report_type: &str, ts: NaiveDateTime, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM lti_asset_reports
         WHERE lti_asset_processor_id = $1 AND lti_asset_id = $2 AND report_type = $3 AND timestamp <= $4
           AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(processor_id)
    .bind(asset_id)
    .bind(report_type)
    .bind(ts)
    .fetch_all(&mut *conn)
    .await?;
    for id in ids {
        sqlx::query("UPDATE lti_asset_reports SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// The columns `create_report` sets.
pub struct NewAssetReport<'a> {
    pub report_type: &'a str,
    pub timestamp: NaiveDateTime,
    pub title: Option<&'a str>,
    pub comment: Option<&'a str>,
    pub indication_color: Option<&'a str>,
    pub indication_alt: Option<&'a str>,
    pub processing_progress: &'a str,
    pub error_code: Option<&'a str>,
    pub priority: i32,
    pub extensions: &'a str,
    pub asset_id: i64,
    pub processor_id: i64,
    pub root_account_id: i64,
    pub result: Option<&'a str>,
    pub visible_to_owner: bool,
}

pub async fn insert_asset_report(pool: &PgPool, r: &NewAssetReport<'_>, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, r.root_account_id).await?;
    delete_asset_reports_upto(&mut scope.tx, r.processor_id, r.asset_id, r.report_type, r.timestamp, now).await?;
    let id = sqlx::query_scalar(
        "INSERT INTO lti_asset_reports
           (report_type, timestamp, title, comment, indication_color, indication_alt, processing_progress, error_code,
            priority, extensions, lti_asset_id, lti_asset_processor_id, workflow_state, created_at, updated_at,
            root_account_id, result, visible_to_owner)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::jsonb, $11, $12, 'active', $13, $13, $14, $15, $16) RETURNING id",
    )
    .bind(r.report_type)
    .bind(r.timestamp)
    .bind(r.title)
    .bind(r.comment)
    .bind(r.indication_color)
    .bind(r.indication_alt)
    .bind(r.processing_progress)
    .bind(r.error_code)
    .bind(r.priority)
    .bind(r.extensions)
    .bind(scope.stored(r.asset_id)?)
    .bind(scope.stored(r.processor_id)?)
    .bind(now)
    .bind(scope.stored(r.root_account_id)?)
    .bind(r.result)
    .bind(r.visible_to_owner)
    .fetch_one(&mut *scope.tx)
    .await?;
    let __res = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `developer_key.update!(public_jwk:)`: the jsonb column and `set_require_scopes`.
pub async fn update_public_jwk(
    pool: &PgPool,
    id: i64,
    jwk: Option<Option<&str>>,
    jwk_url: Option<Option<&str>>,
    oidc_initiation_url: Option<&str>,
    old: &crate::dev_keys_store::Fields,
    fields: &crate::dev_keys_store::Fields,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut query = sqlx::QueryBuilder::<sqlx::Postgres>::new("UPDATE developer_keys SET updated_at = ");
    query.push_bind(now);
    if let Some(value) = jwk {
        query.push(", public_jwk = ").push_bind(value).push("::jsonb");
    }
    if let Some(url) = jwk_url {
        query.push(", public_jwk_url = ").push_bind(url);
    }
    if let Some(url) = oidc_initiation_url {
        query.push(", oidc_initiation_url = ").push_bind(url);
    }
    if old.require_scopes != fields.require_scopes {
        query.push(", require_scopes = ").push_bind(fields.require_scopes);
    }
    if old.scopes != fields.scopes {
        query.push(", scopes = ").push_bind(fields.scopes.as_deref());
    }
    if old.icon_url != fields.icon_url {
        query.push(", icon_url = ").push_bind(fields.icon_url.as_deref());
    }
    query.push(" WHERE id = ").push_bind(scope.stored(id)?).build().execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `tool.update!(asset_processor_eula_required:)`.
pub async fn update_tool_eula_required(
    conn: &mut sqlx::PgConnection,
    id: i64,
    required: bool,
    identity: Option<&str>,
    settings: Option<&str>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let changed: Option<i64> = sqlx::query_scalar(
        "UPDATE context_external_tools
         SET asset_processor_eula_required = $2, updated_at = $3,
             url = CASE WHEN btrim(url) = '' THEN NULL ELSE url END,
             domain = CASE WHEN btrim(domain) = '' THEN NULL ELSE domain END,
             identity_hash = COALESCE($4, identity_hash), settings = COALESCE($5, settings)
         WHERE id = $1 AND (asset_processor_eula_required IS DISTINCT FROM $2 OR $4 IS NOT NULL)
         RETURNING id",
    )
    .bind(id)
    .bind(required)
    .bind(now)
    .bind(identity)
    .bind(settings)
    .fetch_optional(conn)
    .await?;
    Ok(changed.is_some())
}

/// `group.participating_group_memberships.order(:user_id)` user ids.
pub async fn nrps_group_user_ids(pool: &PgPool, group_id: i64, assignment_id: Option<i64>) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT gm.user_id FROM public.group_memberships gm
         JOIN public.users u ON u.id = gm.user_id
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted'
           AND ($2::bigint IS NULL OR EXISTS (
             SELECT 1 FROM public.submissions s
             WHERE s.user_id = gm.user_id AND s.assignment_id = $2 AND s.workflow_state <> 'deleted'
           ))
         ORDER BY gm.user_id ASC",
    )
    .bind(group_id)
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// A `groups` row as NRPS `group_index` reads it.
#[derive(Clone, Debug, FromRow)]
pub struct NrpsGroup {
    pub id: i64,
    pub name: String,
    pub context_type: String,
    pub context_id: i64,
    pub root_account_id: i64,
    pub leader_id: Option<i64>,
    pub lti_context_id: Option<String>,
    pub workflow_state: String,
}

pub async fn find_nrps_group(pool: &PgPool, id: i64) -> Result<Option<NrpsGroup>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_type, context_id, root_account_id, leader_id, lti_context_id, workflow_state
         FROM public.groups WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn set_group_lti_context_id(pool: &PgPool, id: i64, lti_context_id: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE groups SET lti_context_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(lti_context_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

// --- SupportHelpers::AssetProcessorController ---

#[derive(Clone, Debug, FromRow)]
pub struct SupportAssignment {
    pub id: i64,
    pub title: Option<String>,
    pub submission_types: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SupportSubmission {
    pub id: i64,
    pub attempt: Option<i32>,
    pub workflow_state: String,
    pub submitted_at: Option<NaiveDateTime>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SupportProcessor {
    pub id: i64,
    pub title: Option<String>,
    pub url: Option<String>,
    pub context_external_tool_id: i64,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct SupportTool {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub url: Option<String>,
    pub domain: Option<String>,
    pub workflow_state: String,
    pub lti_version: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct SupportNoticeHandler {
    pub id: i64,
    pub context_external_tool_id: i64,
    pub notice_type: String,
    pub url: String,
    pub max_batch_size: Option<i32>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct SupportAsset {
    pub id: i64,
    pub attachment_id: Option<i64>,
    pub submission_attempt: Option<i32>,
    pub uuid: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub attachment_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SupportAssetReport {
    pub id: i64,
    pub lti_asset_id: i64,
    pub lti_asset_processor_id: i64,
    pub processing_progress: String,
    pub report_type: String,
    pub title: Option<String>,
    pub result: Option<String>,
    pub comment: Option<String>,
    pub indication_color: Option<String>,
    pub indication_alt: Option<String>,
    pub error_code: Option<String>,
    pub priority: i32,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub extensions: String,
    pub timestamp: NaiveDateTime,
    pub workflow_state: String,
    pub visible_to_owner: bool,
}

pub async fn find_support_assignment(pool: &PgPool, id: i64) -> Result<Option<SupportAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, submission_types, created_at, updated_at FROM public.assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_support_submission(pool: &PgPool, assignment_id: i64, user_id: i64) -> Result<Option<SupportSubmission>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, attempt, workflow_state, submitted_at, created_at, updated_at
         FROM public.submissions WHERE assignment_id = $1 AND user_id = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn list_support_processors(pool: &PgPool, assignment_id: i64) -> Result<Vec<SupportProcessor>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, url, context_external_tool_id, workflow_state, created_at, updated_at
         FROM public.lti_asset_processors WHERE assignment_id = $1 ORDER BY id DESC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn list_support_tools(pool: &PgPool, tool_ids: &[i64]) -> Result<Vec<SupportTool>, sqlx::Error> {
    if tool_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, name, description, url, domain, workflow_state, lti_version, created_at, updated_at
         FROM public.context_external_tools WHERE id = ANY($1)",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

pub async fn list_support_notice_handlers(pool: &PgPool, tool_ids: &[i64]) -> Result<Vec<SupportNoticeHandler>, sqlx::Error> {
    if tool_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, context_external_tool_id, notice_type, url, max_batch_size, workflow_state, created_at, updated_at
         FROM public.lti_notice_handlers WHERE context_external_tool_id = ANY($1) ORDER BY id DESC",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

pub async fn list_support_assets(pool: &PgPool, submission_id: i64) -> Result<Vec<SupportAsset>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.attachment_id, a.submission_attempt, a.uuid::text AS uuid,
                a.created_at, a.updated_at, att.display_name AS attachment_name
         FROM public.lti_assets a
         LEFT JOIN public.attachments att ON att.id = a.attachment_id
         WHERE a.submission_id = $1 ORDER BY a.id DESC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn list_support_asset_reports(pool: &PgPool, asset_ids: &[i64]) -> Result<Vec<SupportAssetReport>, sqlx::Error> {
    if asset_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, lti_asset_id, lti_asset_processor_id, processing_progress, report_type,
                title, result, comment, indication_color, indication_alt, error_code, priority,
                created_at, updated_at, extensions::text AS extensions, timestamp, workflow_state,
                visible_to_owner
         FROM public.lti_asset_reports WHERE lti_asset_id = ANY($1) ORDER BY id DESC",
    )
    .bind(asset_ids)
    .fetch_all(pool)
    .await
}

pub async fn support_course_exists(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.courses WHERE id = $1)")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

pub async fn support_discussion_assignment_id(pool: &PgPool, topic_id: i64) -> Result<Option<Option<i64>>, sqlx::Error> {
    let row: Option<(Option<i64>,)> = sqlx::query_as(
        "SELECT assignment_id FROM public.discussion_topics WHERE id = $1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(a,)| a))
}

pub async fn support_ap_bulk_has_candidates(
    pool: &PgPool,
    assignment_id: Option<i64>,
    course_id: Option<i64>,
    tool_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM public.submissions s
           JOIN public.assignments a ON a.id = s.assignment_id
           JOIN public.lti_asset_processors ap ON ap.assignment_id = a.id
           WHERE s.workflow_state <> 'deleted'
             AND (s.group_id IS NULL OR s.user_id = s.real_submitter_id)
             AND ($1::bigint IS NULL OR a.id = $1)
             AND ($2::bigint IS NULL OR (a.context_type = 'Course' AND a.context_id = $2))
             AND ($3::bigint IS NULL OR ap.context_external_tool_id = $3)
         )",
    )
    .bind(assignment_id)
    .bind(course_id)
    .bind(tool_id)
    .fetch_one(pool)
    .await
}

pub async fn support_ap_discussion_bulk_has_candidates(
    pool: &PgPool,
    topic_id: Option<i64>,
    course_id: Option<i64>,
    tool_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM public.discussion_topics dt
           JOIN public.lti_asset_processors ap ON ap.assignment_id = dt.assignment_id AND ap.workflow_state <> 'deleted'
           JOIN public.discussion_entries de ON de.discussion_topic_id = dt.id AND de.workflow_state <> 'deleted'
           JOIN public.discussion_entry_versions dev ON dev.discussion_entry_id = de.id
           WHERE dt.assignment_id IS NOT NULL
             AND ($1::bigint IS NULL OR dt.id = $1)
             AND ($2::bigint IS NULL OR (dt.context_type = 'Course' AND dt.context_id = $2))
             AND ($3::bigint IS NULL OR ap.context_external_tool_id = $3)
         )",
    )
    .bind(topic_id)
    .bind(course_id)
    .bind(tool_id)
    .fetch_one(pool)
    .await
}

// --- Lti::AssetProcessorController (resubmit_notice / resubmit_discussion_notices_all) ---

#[derive(Clone, Debug, FromRow)]
pub struct ApAssignmentCtx {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub root_account_id: i64,
    pub submission_types: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ApSubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub attempt: Option<i32>,
    pub submission_type: Option<String>,
    pub group_id: Option<i64>,
    pub real_submitter_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub body: Option<String>,
}

pub async fn find_ap_assignment_by_processor(pool: &PgPool, processor_id: i64) -> Result<Option<(i64, Option<ApAssignmentCtx>)>, sqlx::Error> {
    let ap_asg: Option<i64> = sqlx::query_scalar(
        "SELECT assignment_id FROM public.lti_asset_processors WHERE id = $1",
    )
    .bind(processor_id)
    .fetch_optional(pool)
    .await?;
    let Some(asg_id) = ap_asg else {
        return Ok(None);
    };
    let asg = find_ap_assignment(pool, asg_id).await?;
    Ok(Some((asg_id, asg)))
}

pub async fn find_ap_assignment(pool: &PgPool, assignment_id: i64) -> Result<Option<ApAssignmentCtx>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, root_account_id, submission_types
         FROM public.assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_ap_student_by_anonymous_id(pool: &PgPool, assignment_id: i64, anon_id: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM public.submissions WHERE assignment_id = $1 AND anonymous_id = $2 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(assignment_id)
    .bind(anon_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

pub async fn find_ap_active_submission(pool: &PgPool, assignment_id: i64, user_id: i64) -> Result<Option<ApSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, attempt, submission_type, group_id, real_submitter_id, attachment_id, attachment_ids, body
         FROM public.submissions
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_ap_submission(pool: &PgPool, submission_id: i64) -> Result<Option<ApSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, attempt, submission_type, group_id, real_submitter_id, attachment_id, attachment_ids, body
         FROM public.submissions WHERE id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// `discussion_entry.discussion_entry_versions.first` (ordered by version
/// desc): its id and message, with the entry's attachment_id.
pub async fn latest_entry_version(pool: &PgPool, entry_id: i64) -> Result<Option<(i64, String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT dev.id, COALESCE(dev.message, ''), de.attachment_id
         FROM public.discussion_entry_versions dev JOIN public.discussion_entries de ON de.id = dev.discussion_entry_id
         WHERE dev.discussion_entry_id = $1 ORDER BY dev.version DESC LIMIT 1",
    )
    .bind(entry_id)
    .fetch_optional(pool)
    .await
}

/// `@context.submissions.active.unscope(:order).find_each` for an
/// assignment or a course: (assignment_id, submission), by id.
pub async fn resubmit_submissions(
    pool: &PgPool, assignment: Option<i64>, course: Option<i64>,
) -> Result<Vec<(i64, ApSubmissionRow)>, sqlx::Error> {
    #[derive(FromRow)]
    struct Row {
        assignment_id: i64,
        #[sqlx(flatten)]
        sub: ApSubmissionRow,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT assignment_id, id, user_id, attempt, submission_type, group_id, real_submitter_id, attachment_id, attachment_ids, body
         FROM public.submissions
         WHERE ($1::bigint IS NULL OR assignment_id = $1) AND ($2::bigint IS NULL OR course_id = $2)
           AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(assignment)
    .bind(course)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.assignment_id, r.sub)).collect())
}

/// (topic, assignment_id) for the graded topics given.
pub async fn topic_assignments(pool: &PgPool, topics: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id FROM public.discussion_topics WHERE id = ANY($1) AND assignment_id IS NOT NULL ORDER BY id",
    )
    .bind(topics)
    .fetch_all(pool)
    .await
}

/// `DiscussionTopic.where(assignment_id:).find_each` for the course's
/// graded topics whose assignments have an active asset processor.
pub async fn course_processor_topics(pool: &PgPool, course: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id FROM public.discussion_topics
         WHERE assignment_id IN (
           SELECT p.assignment_id FROM public.lti_asset_processors p
           WHERE p.workflow_state = 'active' AND p.assignment_id IN (
             SELECT assignment_id FROM public.discussion_topics
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND assignment_id IS NOT NULL))
         ORDER BY id",
    )
    .bind(course)
    .fetch_all(pool)
    .await
}

/// The latest version of each active entry in a topic whose version user
/// exists, by version id: ((version, message, entry attachment), user).
pub async fn topic_latest_versions(pool: &PgPool, topic: i64) -> Result<Vec<((i64, String, Option<i64>), i64)>, sqlx::Error> {
    let rows: Vec<(i64, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT v.id, COALESCE(v.message, ''), de.attachment_id, v.user_id
         FROM (SELECT DISTINCT ON (discussion_entry_id) id FROM public.discussion_entry_versions
               WHERE discussion_entry_id IN (SELECT id FROM public.discussion_entries
                                             WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted')
               ORDER BY discussion_entry_id, version DESC) latest
         JOIN public.discussion_entry_versions v ON v.id = latest.id
         JOIN public.discussion_entries de ON de.id = v.discussion_entry_id
         JOIN public.users u ON u.id = v.user_id
         ORDER BY v.id",
    )
    .bind(topic)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(v, m, a, u)| ((v, m, a), u)).collect())
}

pub async fn find_discussion_topic_for_assignment(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// The most recent version of each active entry, with the current file.
pub async fn discussion_notice_versions(
    pool: &PgPool, topic_id: i64, user_id: i64,
) -> Result<Vec<(i64, String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (de.id) dev.id, dev.message, de.attachment_id
         FROM public.discussion_entries de
         JOIN public.discussion_entry_versions dev ON dev.discussion_entry_id = de.id
         WHERE de.discussion_topic_id = $1 AND de.user_id = $2 AND de.workflow_state <> 'deleted'
         ORDER BY de.id, dev.version DESC",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Before real_submitter_id, a group upload was identified by the
/// attachment (or text attempt) on the first groupmate with an asset.
pub async fn group_asset_owner(
    pool: &PgPool, assignment: i64, group: i64, attempt: Option<i32>, attachment: Option<i64>,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT s.user_id FROM public.lti_assets a JOIN public.submissions s ON s.id = a.submission_id
         WHERE s.assignment_id = $1 AND s.group_id = $2 AND s.workflow_state <> 'deleted'
           AND (a.submission_attempt = $3 OR a.attachment_id = $4) ORDER BY a.id LIMIT 1",
    )
    .bind(assignment)
    .bind(group)
    .bind(attempt)
    .bind(attachment)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Copy, Debug)]
pub enum AssetLocator {
    Text(i32),
    File(i64),
    Entry(i64),
}

impl AssetLocator {
    fn columns(self) -> (Option<i32>, Option<i64>, Option<i64>) {
        match self {
            Self::Text(attempt) => (Some(attempt), None, None),
            Self::File(id) => (None, Some(id), None),
            Self::Entry(id) => (None, None, Some(id)),
        }
    }
}

pub async fn asset_has_checksum(pool: &PgPool, submission: i64, locator: AssetLocator) -> Result<bool, sqlx::Error> {
    let (attempt, file, entry) = locator.columns();
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.lti_assets WHERE submission_id = $1 AND sha256_checksum IS NOT NULL
         AND (submission_attempt = $2 OR attachment_id = $3 OR discussion_entry_version_id = $4))",
    )
    .bind(submission).bind(attempt).bind(file).bind(entry)
    .fetch_one(pool).await
}

/// Asset.find_or_create_by! and calculate_sha256_checksum! keep the
/// original UUID and checksum when the same asset is submitted again.
pub async fn save_notice_asset(
    pool: &PgPool, submission: i64, root: i64, locator: AssetLocator, checksum: &str, uuid: &str, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let (attempt, file, entry) = locator.columns();
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission).await?;
    sqlx::query(
        "INSERT INTO lti_assets
         (submission_id, submission_attempt, attachment_id, discussion_entry_version_id,
          root_account_id, uuid, workflow_state, sha256_checksum, created_at, updated_at)
         SELECT $1, $2, $3, $4, $5, $6::uuid, 'active', $7, $8, $8
         WHERE NOT EXISTS (SELECT 1 FROM lti_assets WHERE submission_id = $1
            AND (submission_attempt = $2 OR attachment_id = $3 OR discussion_entry_version_id = $4))
         ON CONFLICT DO NOTHING",
    )
    .bind(scope.stored(submission)?).bind(attempt).bind(file).bind(entry)
    .bind(scope.stored(root)?).bind(uuid).bind(checksum).bind(now).execute(&mut *scope.tx).await?;
    sqlx::query(
        "UPDATE lti_assets SET sha256_checksum = $5, updated_at = $6
         WHERE submission_id = $1 AND sha256_checksum IS NULL
           AND (submission_attempt = $2 OR attachment_id = $3 OR discussion_entry_version_id = $4)",
    )
    .bind(scope.stored(submission)?).bind(attempt).bind(file).bind(entry)
    .bind(checksum).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// Submission version YAMLs ordered newest-first (`versions.sort_by(&:created_at).reverse_each`).
pub async fn submission_version_yamls(pool: &PgPool, submission_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT yaml FROM public.versions
         WHERE versionable_type = 'Submission' AND versionable_id = $1 AND yaml IS NOT NULL
         ORDER BY created_at DESC, id DESC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

/// `DiscussionEntryVersion#message`.
pub async fn discussion_entry_version_message(
    pool: &PgPool,
    entry_version_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT message FROM public.discussion_entry_versions WHERE id = $1",
    )
    .bind(entry_version_id)
    .fetch_optional(pool)
    .await?
    .flatten())
}

#[derive(Debug, sqlx::FromRow)]
pub struct NrpsResourceLinkRow {
    pub id: i64,
    pub context_external_tool_id: i64,
    pub launch_url: Option<String>,
    pub assignment_id: Option<i64>,
    pub submission_types: Option<String>,
    pub tag_id: Option<i64>,
    pub tag_type: Option<String>,
    pub tag_tool: Option<i64>,
    pub tag_url: Option<String>,
    pub custom: Option<String>,
}

/// NRPS `rlid` lookup for `Lti::IMS::Providers::MembershipsProvider#validate_tool!`.
pub async fn nrps_resource_link(
    pool: &PgPool,
    course_id: i64,
    rlid_uuid: &str,
) -> Result<Option<NrpsResourceLinkRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT rl.id, rl.context_external_tool_id,
                COALESCE(t.url, t.domain) AS launch_url, a.id AS assignment_id, a.submission_types,
                ct.id AS tag_id, ct.content_type AS tag_type, ct.content_id AS tag_tool, ct.url AS tag_url,
                rl.custom::text AS custom
         FROM public.lti_resource_links rl
         LEFT JOIN public.context_external_tools t ON t.id = rl.context_external_tool_id
         LEFT JOIN LATERAL (
           SELECT a.id, a.submission_types FROM public.lti_line_items li
           JOIN public.assignments a ON a.id = li.assignment_id
           WHERE li.lti_resource_link_id = rl.id AND a.context_id = $1
             AND a.context_type = 'Course' AND a.workflow_state <> 'deleted'
           LIMIT 1
         ) a ON TRUE
         LEFT JOIN LATERAL (
           SELECT ct.* FROM public.content_tags ct
           WHERE (ct.context_type = 'Assignment' AND ct.context_id = a.id)
              OR (ct.associated_asset_type = 'Lti::ResourceLink' AND ct.associated_asset_id = rl.id)
           ORDER BY (ct.context_type = 'Assignment') DESC, ct.id LIMIT 1
         ) ct ON TRUE
         WHERE rl.resource_link_uuid = $2::uuid
         LIMIT 1",
    )
    .bind(course_id)
    .bind(rlid_uuid)
    .fetch_optional(pool)
    .await
}


/// OAuth-authenticated membership services use Course#current_users.
pub async fn membership_course_ids(pool: &PgPool, course: i64, limit: i64, offset: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments WHERE course_id = $1
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         ORDER BY user_id LIMIT $2 OFFSET $3",
    )
    .bind(course)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// The legacy collator includes invited and pending enrollments too.
pub async fn membership_enrollments(pool: &PgPool, course: i64, users: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, type FROM public.enrollments WHERE course_id = $1 AND user_id = ANY($2)
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') ORDER BY id",
    )
    .bind(course)
    .bind(users)
    .fetch_all(pool)
    .await
}

pub async fn membership_groups(pool: &PgPool, course: i64, limit: i64, offset: i64) -> Result<Vec<NrpsGroup>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_type, context_id, root_account_id, leader_id, lti_context_id, workflow_state
         FROM public.groups WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id LIMIT $2 OFFSET $3",
    )
    .bind(course)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// Persist only the assignment attributes mapped by an AGS line item.
/// Other columns may have changed since the line item was loaded.
pub async fn update_mapped_assignment(
    pool: &PgPool,
    id: i64,
    attrs: &LineItemAttrs,
    points: Option<f64>,
    all_day: bool,
    all_day_date: Option<crate::civil_date::CivilDate>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assignments SET title = $2, points_possible = $3, unlock_at = $4, due_at = $5,
           all_day = $6, all_day_date = $7, updated_at = $8 WHERE id = $1",
    )
    .bind(id)
    .bind(&attrs.label)
    .bind(points)
    .bind(attrs.start_date_time)
    .bind(attrs.end_date_time)
    .bind(all_day)
    .bind(all_day_date)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Metadata needed after a platform notice has persisted its assets.
#[derive(FromRow)]
pub struct NoticeAsset {
    pub uuid: String,
    pub digest: String,
    pub title: Option<String>,
    pub size: Option<i64>,
    pub content_type: Option<String>,
    pub timestamp: Option<NaiveDateTime>,
}

pub async fn notice_asset(pool: &PgPool, submission: i64, locator: AssetLocator) -> Result<Option<NoticeAsset>, sqlx::Error> {
    let (attempt, file, entry) = locator.columns();
    sqlx::query_as(
        "SELECT a.uuid::text, a.sha256_checksum AS digest, f.display_name AS title,
                COALESCE(f.size, octet_length(v.message), octet_length(s.body))::bigint AS size,
                COALESCE(f.content_type, 'text/html') AS content_type,
                COALESCE(f.modified_at, v.created_at, s.submitted_at) AS timestamp
         FROM public.lti_assets a JOIN public.submissions s ON s.id=a.submission_id
         LEFT JOIN public.attachments f ON f.id=a.attachment_id
         LEFT JOIN public.discussion_entry_versions v ON v.id=a.discussion_entry_version_id
         WHERE a.submission_id=$1 AND (a.submission_attempt=$2 OR a.attachment_id=$3 OR a.discussion_entry_version_id=$4)"
    ).bind(submission).bind(attempt).bind(file).bind(entry).fetch_optional(pool).await
}

#[derive(FromRow)]
pub struct NoticeContribution {
    pub lti_id: Option<String>,
    pub parent: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub attachment_id: Option<i64>,
    pub user_id: i64,
}

pub async fn notice_contribution(pool: &PgPool, version: i64) -> Result<NoticeContribution, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, version).await?;
    let local_version = scope.stored(version)?;
    sqlx::query(
        "UPDATE discussion_entries SET lti_id = gen_random_uuid()::text WHERE lti_id IS NULL
         AND id IN (SELECT unnest(ARRAY[e.id, e.parent_id]) FROM discussion_entries e
                    JOIN discussion_entry_versions v ON v.discussion_entry_id=e.id WHERE v.id=$1)"
    ).bind(local_version).execute(&mut *scope.tx).await?;
    let mut row: NoticeContribution = sqlx::query_as(
        "SELECT e.lti_id, p.lti_id AS parent, e.created_at, e.updated_at, e.attachment_id, v.user_id
         FROM discussion_entry_versions v JOIN discussion_entries e ON e.id=v.discussion_entry_id
         LEFT JOIN discussion_entries p ON p.id=e.parent_id WHERE v.id=$1"
    ).bind(local_version).fetch_one(&mut *scope.tx).await?;
    row.attachment_id = scope.returned_opt(row.attachment_id)?;
    row.user_id = scope.returned(row.user_id)?;
    scope.tx.commit().await?;
    Ok(row)
}

pub async fn notice_activity(pool: &PgPool, processor: i64) -> Result<(String, String, Option<String>), sqlx::Error> {
    sqlx::query_as(
        "SELECT a.lti_context_id, a.title, ap.custom::text FROM public.lti_asset_processors ap
         JOIN public.assignments a ON a.id=ap.assignment_id WHERE ap.id=$1"
    ).bind(processor).fetch_one(pool).await
}

/// Basic Outcomes first rejects future times, then applies PostgreSQL's
/// lower timestamp bound when saving a submission.
pub async fn submission_time(pool: &PgPool, at: crate::civil_date::WideTime) -> Result<NaiveDateTime, sqlx::Error> {
    sqlx::query_scalar("SELECT $1::text::timestamp").bind(at.pg_literal()).fetch_one(pool).await
}
