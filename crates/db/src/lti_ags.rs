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
    pub start_date_time: Option<NaiveDateTime>,
    pub end_date_time: Option<NaiveDateTime>,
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
    resource_link_uuid: Option<&str>,
    tag: Option<&str>,
    resource_id: Option<&str>,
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
               AND ($3::text IS NULL OR rl2.resource_link_uuid::text = $3))
           AND ($4::text IS NULL OR li.tag = $4)
           AND ($5::text IS NULL OR li.resource_id = $5)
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
    pub start_date_time: Option<NaiveDateTime>,
    pub end_date_time: Option<NaiveDateTime>,
}

/// `line_item.update!(attrs)` with something changed.
pub async fn update_line_item(pool: &PgPool, id: i64, a: &LineItemAttrs, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.lti_line_items SET score_maximum = $2, label = $3, tag = $4, resource_id = $5,
           start_date_time = $6, end_date_time = $7, updated_at = $8 WHERE id = $1",
    )
    .bind(id)
    .bind(a.score_maximum)
    .bind(&a.label)
    .bind(&a.tag)
    .bind(&a.resource_id)
    .bind(a.start_date_time)
    .bind(a.end_date_time)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
}

/// `Lti::LineItem.create_line_item!`'s new uncoupled line item.
pub async fn insert_line_item(
    pool: &PgPool,
    assignment_id: i64,
    root_account_id: i64,
    client_id: i64,
    a: &LineItemAttrs,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_line_items (score_maximum, label, tag, resource_id, start_date_time, end_date_time,
           assignment_id, root_account_id, client_id, coupled, extensions, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, false, '{}', 'active', $10, $10) RETURNING id",
    )
    .bind(a.score_maximum)
    .bind(&a.label)
    .bind(&a.tag)
    .bind(&a.resource_id)
    .bind(a.start_date_time)
    .bind(a.end_date_time)
    .bind(assignment_id)
    .bind(root_account_id)
    .bind(client_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// `line_item.destroy!` (`Canvas::SoftDeletable`): its results first
/// (`dependent: :destroy`, each soft deleted), then the line item.
pub async fn soft_delete_line_item(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    // `Lti::Result.record_timestamps = false`: only the state changes
    sqlx::query("UPDATE public.lti_results SET workflow_state = 'deleted' WHERE lti_line_item_id = $1 AND workflow_state <> 'deleted'")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE public.lti_line_items SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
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
}

/// `Lti::Result.where(line_item:, user:)` (any state), lowest id first.
pub async fn results_for_user(pool: &PgPool, line_item_id: i64, user_id: i64) -> Result<Vec<ScoreResult>, sqlx::Error> {
    sqlx::query_as("SELECT id, workflow_state, updated_at FROM public.lti_results WHERE lti_line_item_id = $1 AND user_id = $2 ORDER BY id")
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
    pool: &PgPool,
    line_item_id: i64,
    user_id: i64,
    submission_id: Option<i64>,
    root_account_id: i64,
    a: &ResultAttrs<'_>,
    at: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_results (lti_line_item_id, user_id, submission_id, root_account_id, activity_progress,
           grading_progress, comment, extensions, result_score, result_maximum, created_at, updated_at, workflow_state)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::jsonb, $9, $10, $11, $11, 'active') RETURNING id",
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
pub async fn update_result(pool: &PgPool, id: i64, a: &ResultAttrs<'_>, keep_comment: bool, at: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.lti_results SET activity_progress = $2, grading_progress = $3,
           comment = CASE WHEN $8 THEN comment ELSE $4 END, extensions = $5::jsonb,
           result_score = $6, result_maximum = $7, updated_at = $9 WHERE id = $1",
    )
    .bind(id)
    .bind(a.activity_progress)
    .bind(a.grading_progress)
    .bind(a.comment)
    .bind(a.extensions)
    .bind(a.result_score)
    .bind(a.result_maximum)
    .bind(keep_comment)
    .bind(at)
    .execute(pool)
    .await
    .map(drop)
}

/// What the scores service reads off the submission and assignment.
#[derive(Clone, Debug, FromRow)]
pub struct ScoreSubmission {
    pub id: i64,
    pub score: Option<f64>,
    pub root_account_id: Option<i64>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub grader_id: Option<i64>,
}

pub async fn submission_for(pool: &PgPool, assignment_id: i64, user_id: i64) -> Result<Option<ScoreSubmission>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, score, root_account_id, cached_due_date, grader_id FROM public.submissions WHERE assignment_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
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
    sqlx::query_scalar(
        "INSERT INTO public.error_reports (category, message, backtrace, email, data, created_at, updated_at)
         VALUES ($1, $2, '', $3, $4, $5, $5) RETURNING id",
    )
    .bind(category)
    .bind(message)
    .bind(email)
    .bind(data)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// `touch_context`: the course's `updated_at`.
pub async fn touch_course(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.courses SET updated_at = $2 WHERE id = $1").bind(course_id).bind(now).execute(pool).await.map(drop)
}
