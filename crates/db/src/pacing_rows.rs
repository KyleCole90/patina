//! Database queries and row structs for the `pacing` route group:
//! `course_paces`, `course_pace_module_items`, `blackout_dates`,
//! `calendar_events` (blackout dates), `content_tags`/`context_modules`,
//! `course_sections`, `enrollments`, `submissions` (missing/late), and
//! `progresses`/`delayed_jobs` for pace publishing.

use chrono::NaiveDateTime;
use crate::civil_date::CivilDate;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

/// `courses` columns the pacing routes read.
#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub time_zone: Option<String>,
    pub locale: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub enrollment_term_id: i64,
    pub group_weighting_scheme: Option<String>,
    pub created_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct TermRow {
    pub id: i64,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub grading_period_group_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AccountRow {
    pub id: i64,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub default_time_zone: Option<String>,
    pub default_locale: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SectionRow {
    pub id: i64,
    pub course_id: i64,
    pub name: String,
    pub workflow_state: String,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
    pub created_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub start_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentEnrollmentWithUser {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub workflow_state: String,
    pub start_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub user_name: Option<String>,
    pub user_sortable_name: Option<String>,
    pub avatar_image_url: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CoursePaceRow {
    pub id: i64,
    pub course_id: i64,
    pub course_section_id: Option<i64>,
    pub user_id: Option<i64>,
    pub workflow_state: String,
    pub end_date: Option<CivilDate>,
    pub exclude_weekends: bool,
    pub hard_end_dates: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub published_at: Option<NaiveDateTime>,
    pub root_account_id: i64,
    pub migration_id: Option<String>,
    pub selected_days_to_skip: Vec<String>,
    pub assignments_weighting: Option<String>,
    pub time_to_complete_calendar_days: Option<i32>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CoursePaceModuleItemRow {
    pub id: i64,
    pub course_pace_id: Option<i64>,
    pub duration: i32,
    pub module_item_id: Option<i64>,
    pub root_account_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct ContentTagRow {
    pub id: i64,
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub tag_type: Option<String>,
    pub context_module_id: Option<i64>,
    pub position: Option<i32>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextModuleRow {
    pub id: i64,
    pub name: Option<String>,
    pub position: Option<i32>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentPointsRow {
    pub id: i64,
    pub points_possible: Option<f64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct QuizPointsRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub points_possible: Option<f64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct LinkedContentRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct BlackoutDateRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub start_date: CivilDate,
    pub end_date: CivilDate,
    pub event_title: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub root_account_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct CalendarEventRow {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub location_name: Option<String>,
    pub location_address: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_id: Option<i64>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<CivilDate>,
    pub deleted_at: Option<NaiveDateTime>,
    pub cloned_item_id: Option<i64>,
    pub context_code: Option<String>,
    pub migration_id: Option<String>,
    pub time_zone_edited: Option<String>,
    pub parent_calendar_event_id: Option<i64>,
    pub effective_context_code: Option<String>,
    pub participants_per_appointment: Option<i32>,
    pub override_participants_per_appointment: Option<bool>,
    pub comments: Option<String>,
    pub timetable_code: Option<String>,
    pub web_conference_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub important_dates: bool,
    pub rrule: Option<String>,
    pub series_uuid: Option<String>,
    pub series_head: Option<bool>,
    pub blackout_date: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct ProgressRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub tag: String,
    pub completion: Option<f64>,
    pub delayed_job_id: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub message: Option<String>,
    pub results: Option<String>,
}

/// Input for creating a `blackout_dates` row in `bulk_update`.
#[derive(Clone, Debug)]
pub struct BlackoutDateInput {
    pub id: Option<i64>,
    pub start_date: CivilDate,
    pub end_date: CivilDate,
    pub event_title: String,
}

/// Input for creating or updating a `course_paces` row.
#[derive(Clone, Debug)]
pub struct PaceWriteInput {
    pub course_id: i64,
    pub course_section_id: Option<i64>,
    pub user_id: Option<i64>,
    pub workflow_state: String,
    pub end_date: Option<CivilDate>,
    /// `None` is nil: the NOT NULL column refuses it, as on Rails' save.
    pub exclude_weekends: Option<bool>,
    pub hard_end_dates: Option<bool>,
    pub root_account_id: i64,
    pub selected_days_to_skip: Vec<String>,
    pub assignments_weighting: Option<String>,
    pub time_to_complete_calendar_days: Option<i32>,
}

/// Input for a `course_pace_module_items` row in create/update.
#[derive(Clone, Debug)]
pub struct PaceModuleItemWriteInput {
    pub id: Option<i64>,
    pub module_item_id: i64,
    pub duration: i32,
    pub root_account_id: i64,
}

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, course_code, account_id, root_account_id, workflow_state, settings,
                time_zone, locale, start_at, conclude_at, restrict_enrollments_to_course_dates,
                enrollment_term_id, group_weighting_scheme, created_at
         FROM public.courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_term(pool: &PgPool, id: i64) -> Result<Option<TermRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, start_at, end_at, grading_period_group_id
         FROM public.enrollment_terms WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Loads the account and its full ancestor chain (child first, root last).
pub async fn account_chain(pool: &PgPool, account_id: i64) -> Result<Vec<AccountRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id, root_account_id, default_time_zone, default_locale, 0 AS depth
           FROM public.accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.parent_account_id, a.root_account_id, a.default_time_zone, a.default_locale, c.depth + 1
           FROM public.accounts a JOIN chain c ON a.id = c.parent_account_id
           WHERE c.depth < 32
         )
         SELECT id, parent_account_id, root_account_id, default_time_zone, default_locale
         FROM chain ORDER BY depth ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn find_section(pool: &PgPool, id: i64) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, name, workflow_state, start_at, end_at,
                restrict_enrollments_to_section_dates, created_at
         FROM public.course_sections WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_sections(pool: &PgPool, ids: &[i64]) -> Result<Vec<SectionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, course_id, name, workflow_state, start_at, end_at,
                restrict_enrollments_to_section_dates, created_at
         FROM public.course_sections WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn active_course_sections(pool: &PgPool, course_id: i64) -> Result<Vec<SectionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, name, workflow_state, start_at, end_at,
                restrict_enrollments_to_section_dates, created_at
         FROM public.course_sections
         WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `CoursePacing::PaceContextsService#contexts_of_type("section", ...)`.
pub async fn pace_context_sections(
    pool: &PgPool,
    course_id: i64,
    search_term: Option<&str>,
    context_ids: Option<&[i64]>,
    sort_name: bool,
    desc: bool,
) -> Result<Vec<SectionRow>, sqlx::Error> {
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT id, course_id, name, workflow_state, start_at, end_at,
                restrict_enrollments_to_section_dates, created_at
         FROM public.course_sections
         WHERE course_id = ",
    );
    q.push_bind(course_id);
    q.push(" AND workflow_state = 'active'");
    if let Some(term) = search_term.filter(|t| !t.is_empty()) {
        q.push(" AND name ILIKE ");
        q.push_bind(format!("%{term}%"));
    }
    if let Some(ids) = context_ids {
        q.push(" AND id = ANY(");
        q.push_bind(ids.to_vec());
        q.push(")");
    }
    if sort_name {
        q.push(if desc { " ORDER BY name DESC" } else { " ORDER BY name" });
    } else if desc {
        q.push(" ORDER BY id DESC");
    }
    q.build_query_as().fetch_all(pool).await
}

/// `course.course_sections.count` (all sections regardless of state).
pub async fn all_sections_count(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM public.course_sections WHERE course_id = $1")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

pub async fn find_enrollment(pool: &PgPool, id: i64) -> Result<Option<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, course_id, course_section_id, type, workflow_state, start_at, created_at
         FROM public.enrollments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `CoursePacing::PaceContextsService#contexts_of_type("student_enrollment", ...)`.
/// Mirrors ActiveRecord's exact `DISTINCT ON(enrollments.user_id)` and `reverse_order` SQL.
pub async fn pace_context_student_enrollments(
    pool: &PgPool,
    course_id: i64,
    search_term: Option<&str>,
    context_ids: Option<&[i64]>,
    sort_name: bool,
    desc: bool,
) -> Result<Vec<StudentEnrollmentWithUser>, sqlx::Error> {
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT DISTINCT ON (enrollments.user_id)
                enrollments.id, enrollments.user_id, enrollments.course_id,
                enrollments.course_section_id, enrollments.workflow_state,
                enrollments.start_at, enrollments.created_at,
                users.name AS user_name, users.sortable_name AS user_sortable_name,
                users.avatar_image_url
         FROM public.enrollments
         INNER JOIN public.users ON users.id = enrollments.user_id
         WHERE enrollments.course_id = ",
    );
    q.push_bind(course_id);
    q.push(
        " AND enrollments.type = 'StudentEnrollment'
          AND enrollments.workflow_state IN ('active', 'creation_pending', 'invited')",
    );
    if let Some(ids) = context_ids {
        q.push(" AND enrollments.id = ANY(");
        q.push_bind(ids.to_vec());
        q.push(")");
    }
    if let Some(term) = search_term.filter(|t| !t.is_empty()) {
        q.push(" AND users.name ILIKE ");
        q.push_bind(format!("%{term}%"));
    }
    match (sort_name, desc) {
        (true, false) => q.push(" ORDER BY enrollments.user_id ASC, enrollments.created_at DESC, users.sortable_name"),
        (true, true) => q.push(" ORDER BY enrollments.user_id DESC, enrollments.created_at ASC, users.sortable_name DESC"),
        (false, false) => q.push(" ORDER BY enrollments.user_id ASC, enrollments.created_at DESC"),
        (false, true) => q.push(" ORDER BY enrollments.user_id DESC, enrollments.created_at ASC"),
    };
    q.build_query_as().fetch_all(pool).await
}

/// `CoursePacesController#enrollments_json`:
/// `course.all_real_student_enrollments.order(:user_id, created_at: :desc).select("DISTINCT ON(enrollments.user_id) enrollments.*")`
pub async fn index_student_enrollments(pool: &PgPool, course_id: i64) -> Result<Vec<StudentEnrollmentWithUser>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (enrollments.user_id)
                enrollments.id, enrollments.user_id, enrollments.course_id,
                enrollments.course_section_id, enrollments.workflow_state,
                enrollments.start_at, enrollments.created_at,
                users.name AS user_name, users.sortable_name AS user_sortable_name,
                users.avatar_image_url
         FROM public.enrollments
         INNER JOIN public.users ON users.id = enrollments.user_id
         WHERE enrollments.course_id = $1
           AND enrollments.type = 'StudentEnrollment'
           AND enrollments.workflow_state <> 'deleted'
         ORDER BY enrollments.user_id ASC, enrollments.created_at DESC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `course.student_enrollments.count`.
pub async fn course_student_enrollments_count(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.enrollments
         WHERE course_id = $1
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `section.student_enrollments.count` for a batch of section ids.
pub async fn section_student_enrollments_counts(pool: &PgPool, section_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT course_section_id, COUNT(*)
         FROM public.enrollments
         WHERE course_section_id = ANY($1)
           AND type = 'StudentEnrollment'
           AND workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')
         GROUP BY course_section_id",
    )
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

/// Latest student enrollment per user in `course.student_enrollments.order(created_at: :desc)`.
pub async fn latest_student_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<EnrollmentRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (user_id)
                id, user_id, course_id, course_section_id, type, workflow_state, start_at, created_at
         FROM public.enrollments
         WHERE course_id = $1
           AND user_id = ANY($2)
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
         ORDER BY user_id ASC, created_at DESC",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Latest active student enrollment for a user in a course (used by `individual_pace_end_date` and `context_for`).
pub async fn latest_active_student_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, course_id, course_section_id, type, workflow_state, start_at, created_at
         FROM public.enrollments
         WHERE course_id = $1
           AND user_id = $2
           AND workflow_state = 'active'
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
         ORDER BY created_at DESC
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Active student enrollments in a course (used to check affected enrollments on pace destroy).
pub async fn active_student_enrollments_in_course(pool: &PgPool, course_id: i64) -> Result<Vec<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, course_id, course_section_id, type, workflow_state, start_at, created_at
         FROM public.enrollments
         WHERE course_id = $1
           AND workflow_state = 'active'
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// User names by id (for `CoursePace#effective_name`).
pub async fn user_names(pool: &PgPool, user_ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM public.users WHERE id = ANY($1)")
        .bind(user_ids)
        .fetch_all(pool)
        .await
}

/// Whether `enrollment_dates` has term date overrides or section date restrictions for this course.
pub async fn has_term_enrollment_overrides(pool: &PgPool, term_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollment_dates_overrides WHERE context_type = 'EnrollmentTerm' AND context_id = $1)",
    )
    .bind(term_id)
    .fetch_one(pool)
    .await
}

/// Term date override (`enrollment_dates_overrides`) for a given term and enrollment type.
pub async fn term_enrollment_override_start_at(
    pool: &PgPool,
    term_id: i64,
    enrollment_type: &str,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    let row: Option<(Option<NaiveDateTime>,)> = sqlx::query_as(
        "SELECT start_at FROM public.enrollment_dates_overrides
         WHERE context_type = 'EnrollmentTerm'
           AND context_id = $1
           AND enrollment_type = $2
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(term_id)
    .bind(enrollment_type)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(s,)| s))
}

/// All non-deleted course paces in a course.
pub async fn course_paces_not_deleted(pool: &PgPool, course_id: i64) -> Result<Vec<CoursePaceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                time_to_complete_calendar_days
         FROM public.course_paces
         WHERE course_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `course.course_paces.not_deleted.find_by(course_section_id:)` or `find_by(user_id:)`.
/// Exact Rails SQL (no `ORDER BY`, `LIMIT 1`).
pub async fn find_pace_in_context(
    pool: &PgPool,
    course_id: i64,
    section_id: Option<i64>,
    user_id: Option<i64>,
) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    if let Some(sid) = section_id {
        sqlx::query_as(
            "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                    exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                    root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                    time_to_complete_calendar_days
             FROM public.course_paces
             WHERE course_id = $1 AND workflow_state <> 'deleted' AND course_section_id = $2
             LIMIT 1",
        )
        .bind(course_id)
        .bind(sid)
        .fetch_optional(pool)
        .await
    } else if let Some(uid) = user_id {
        sqlx::query_as(
            "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                    exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                    root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                    time_to_complete_calendar_days
             FROM public.course_paces
             WHERE course_id = $1 AND workflow_state <> 'deleted' AND user_id = $2
             LIMIT 1",
        )
        .bind(course_id)
        .bind(uid)
        .fetch_optional(pool)
        .await
    } else {
        Ok(None)
    }
}

/// `course.course_paces.primary[.published].take`. Exact Rails SQL (no `ORDER BY`, `LIMIT 1`).
pub async fn find_primary_pace(
    pool: &PgPool,
    course_id: i64,
    published: bool,
) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    let sql = if published {
        "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                time_to_complete_calendar_days
         FROM public.course_paces
         WHERE course_id = $1 AND workflow_state = 'active' AND published_at IS NOT NULL
           AND course_section_id IS NULL AND user_id IS NULL
         LIMIT 1"
    } else {
        "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                time_to_complete_calendar_days
         FROM public.course_paces
         WHERE course_id = $1 AND workflow_state <> 'deleted'
           AND course_section_id IS NULL AND user_id IS NULL
         LIMIT 1"
    };
    sqlx::query_as(sql).bind(course_id).fetch_optional(pool).await
}

/// `section.course_paces.not_deleted.take` or `student_enrollment.course_paces.not_deleted.take`.
/// Exact Rails SQL (no `ORDER BY`, `LIMIT 1`).
pub async fn find_context_pace_not_deleted(
    pool: &PgPool,
    section_id: Option<i64>,
    user_id: Option<i64>,
) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    if let Some(sid) = section_id {
        sqlx::query_as(
            "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                    exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                    root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                    time_to_complete_calendar_days
             FROM public.course_paces
             WHERE course_section_id = $1 AND workflow_state <> 'deleted'
             LIMIT 1",
        )
        .bind(sid)
        .fetch_optional(pool)
        .await
    } else if let Some(uid) = user_id {
        sqlx::query_as(
            "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                    exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                    root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                    time_to_complete_calendar_days
             FROM public.course_paces
             WHERE user_id = $1 AND workflow_state <> 'deleted'
             LIMIT 1",
        )
        .bind(uid)
        .fetch_optional(pool)
        .await
    } else {
        Ok(None)
    }
}

/// `section.course_paces.not_deleted` or the student's `user.course_paces.not_deleted`
/// (every course), in `ctid` order: the order Rails' unordered `take` reads.
pub async fn context_paces_not_deleted(
    pool: &PgPool,
    section_id: Option<i64>,
    user_id: Option<i64>,
) -> Result<Vec<CoursePaceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                time_to_complete_calendar_days
         FROM public.course_paces
         WHERE (course_section_id = $1 OR user_id = $2) AND workflow_state <> 'deleted'
         ORDER BY ctid",
    )
    .bind(section_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// A pace's `course_pace_module_items` in `ctid` order (Rails' unordered `each`).
pub async fn pace_module_items_stored_order(pool: &PgPool, pace_id: i64) -> Result<Vec<CoursePaceModuleItemRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_pace_id, duration, module_item_id, root_account_id, created_at, updated_at
         FROM public.course_pace_module_items
         WHERE course_pace_id = $1
         ORDER BY ctid",
    )
    .bind(pace_id)
    .fetch_all(pool)
    .await
}

/// `@pace.user.enrollments.find_by(course_id: @pace.course)` (no `ORDER BY`, `LIMIT 1`).
pub async fn find_user_enrollment_in_course(pool: &PgPool, user_id: i64, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.enrollments WHERE user_id = $1 AND course_id = $2 LIMIT 1")
        .bind(user_id)
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// The ids of `user.enrollments.where(course_id:)` (every state and type).
pub async fn user_enrollment_ids_in_course(pool: &PgPool, user_id: i64, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.enrollments WHERE user_id = $1 AND course_id = $2 ORDER BY id")
        .bind(user_id)
        .bind(course_id)
        .fetch_all(pool)
        .await
}

/// `section.student_enrollments` counted by type: (`StudentEnrollment`, `StudentViewEnrollment`).
pub async fn section_student_counts_by_type(pool: &PgPool, section_id: i64) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE type = 'StudentEnrollment'),
                COUNT(*) FILTER (WHERE type = 'StudentViewEnrollment')
         FROM public.enrollments
         WHERE course_section_id = $1
           AND workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')",
    )
    .bind(section_id)
    .fetch_one(pool)
    .await
}

pub async fn find_course_pace(pool: &PgPool, course_id: i64, id: i64) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                time_to_complete_calendar_days
         FROM public.course_paces
         WHERE course_id = $1 AND id = $2",
    )
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `section.course_paces.find(id)`
pub async fn find_section_pace(pool: &PgPool, section_id: i64, id: i64) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                time_to_complete_calendar_days
         FROM public.course_paces
         WHERE course_section_id = $1 AND id = $2",
    )
    .bind(section_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `StudentEnrollment#course_paces` (through the student).
pub async fn find_user_pace(pool: &PgPool, user_id: i64, id: i64) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, course_section_id, user_id, workflow_state, end_date,
                exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                time_to_complete_calendar_days
         FROM public.course_paces
         WHERE user_id = $1 AND id = $2",
    )
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn pace_duration_sums(pool: &PgPool, pace_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if pace_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT course_pace_id, COALESCE(SUM(duration), 0)::bigint
         FROM public.course_pace_module_items
         WHERE course_pace_id = ANY($1)
         GROUP BY course_pace_id",
    )
    .bind(pace_ids)
    .fetch_all(pool)
    .await
}

/// `course_pace.course_pace_module_items.joins(:module_item).order("content_tags.position ASC")`.
pub async fn pace_module_items(pool: &PgPool, pace_id: i64) -> Result<Vec<CoursePaceModuleItemRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT i.id, i.course_pace_id, i.duration, i.module_item_id, i.root_account_id,
                i.created_at, i.updated_at
         FROM public.course_pace_module_items i
         INNER JOIN public.content_tags t ON t.id = i.module_item_id
         WHERE i.course_pace_id = $1
         ORDER BY t.position ASC",
    )
    .bind(pace_id)
    .fetch_all(pool)
    .await
}

/// `course.context_module_tags.can_have_assignment.not_deleted` (or all not_deleted context_module_tags).
pub async fn course_context_module_tags(pool: &PgPool, course_id: i64) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_id, content_type, context_id, context_type, title, tag_type,
                context_module_id, position, workflow_state
         FROM public.content_tags
         WHERE context_id = $1
           AND context_type = 'Course'
           AND tag_type = 'context_module'
           AND content_type IN ('Assignment', 'DiscussionTopic', 'Quizzes::Quiz', 'WikiPage')
           AND workflow_state <> 'deleted'
         ORDER BY position ASC, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn content_tags_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<ContentTagRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, content_id, content_type, context_id, context_type, title, tag_type,
                context_module_id, position, workflow_state
         FROM public.content_tags
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn context_modules_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<ContextModuleRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, position, workflow_state
         FROM public.context_modules
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn assignments_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<AssignmentPointsRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, points_possible FROM public.assignments WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn quizzes_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<QuizPointsRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, assignment_id, points_possible FROM public.quizzes WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn wiki_pages_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<LinkedContentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, assignment_id FROM public.wiki_pages WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn discussion_topics_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<LinkedContentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, assignment_id FROM public.discussion_topics WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `CoursePacing::CoursePaceService.off_pace_counts_by_user`.
pub async fn off_pace_counts_by_user(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT submissions.user_id, COUNT(*)
         FROM public.submissions
         INNER JOIN public.assignments ON assignments.id = submissions.assignment_id
         WHERE submissions.course_id = $1
           AND submissions.user_id = ANY($2)
           AND submissions.workflow_state <> 'deleted'
           AND submissions.excused IS NOT TRUE
           AND submissions.custom_grade_status_id IS NULL
           AND (submissions.late_policy_status IS DISTINCT FROM 'extended')
           AND NOT (
             submissions.late_policy_status IS DISTINCT FROM 'missing' AND NOT (
               submissions.cached_due_date IS NOT NULL
               AND CURRENT_TIMESTAMP >= submissions.cached_due_date +
                 CASE assignments.submission_types WHEN 'online_quiz' THEN interval '1 minute' ELSE interval '0 minutes' END
               AND submissions.submission_type IS NULL
               AND NOT (
                 submissions.cached_quiz_lti IS NOT TRUE AND
                 assignments.submission_types IN ('', 'none', 'not_graded', 'on_paper', 'wiki_page', 'external_tool', 'ams')
               )
               AND assignments.submission_types IS NOT NULL
               AND NOT (
                 submissions.late_policy_status IS NULL
                 AND submissions.grader_id IS NOT NULL
               )
             )
           )
         GROUP BY submissions.user_id",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Missing assignment IDs for one user in a course (`submissions.missing`).
pub async fn missing_submission_assignment_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT submissions.assignment_id
         FROM public.submissions
         INNER JOIN public.assignments ON assignments.id = submissions.assignment_id
         WHERE submissions.course_id = $1
           AND submissions.user_id = $2
           AND submissions.workflow_state <> 'deleted'
           AND submissions.excused IS NOT TRUE
           AND submissions.custom_grade_status_id IS NULL
           AND (submissions.late_policy_status IS DISTINCT FROM 'extended')
           AND NOT (
             submissions.late_policy_status IS DISTINCT FROM 'missing' AND NOT (
               submissions.cached_due_date IS NOT NULL
               AND CURRENT_TIMESTAMP >= submissions.cached_due_date +
                 CASE assignments.submission_types WHEN 'online_quiz' THEN interval '1 minute' ELSE interval '0 minutes' END
               AND submissions.submission_type IS NULL
               AND NOT (
                 submissions.cached_quiz_lti IS NOT TRUE AND
                 assignments.submission_types IN ('', 'none', 'not_graded', 'on_paper', 'wiki_page', 'external_tool', 'ams')
               )
               AND assignments.submission_types IS NOT NULL
               AND NOT (
                 submissions.late_policy_status IS NULL
                 AND submissions.grader_id IS NOT NULL
               )
             )
           )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Late assignment IDs for one user in a course (`submissions.late`).
pub async fn late_submission_assignment_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT submissions.assignment_id
         FROM public.submissions
         LEFT OUTER JOIN public.quiz_submissions ON quiz_submissions.id = submissions.quiz_submission_id
         WHERE submissions.course_id = $1
           AND submissions.user_id = $2
           AND submissions.workflow_state <> 'deleted'
           AND submissions.excused IS NOT TRUE
           AND submissions.custom_grade_status_id IS NULL
           AND (
             submissions.late_policy_status = 'late' OR
             (submissions.late_policy_status IS NULL
              AND submissions.submitted_at >= submissions.cached_due_date +
                CASE submissions.submission_type WHEN 'online_quiz' THEN interval '1 minute' ELSE interval '0 minutes' END
              AND (submissions.quiz_submission_id IS NULL OR quiz_submissions.workflow_state = 'complete'))
           )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn course_blackout_dates(pool: &PgPool, course_id: i64) -> Result<Vec<BlackoutDateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, start_date, end_date, event_title,
                created_at, updated_at, root_account_id
         FROM public.blackout_dates
         WHERE context_type = 'Course' AND context_id = $1
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `CalendarEvent.with_blackout_date.active.valid_ranges.for_context_codes(context_codes)`.
pub async fn calendar_event_blackout_dates(
    pool: &PgPool,
    context_codes: &[String],
) -> Result<Vec<CalendarEventRow>, sqlx::Error> {
    if context_codes.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, title, description, location_name, location_address, start_at, end_at,
                context_id, context_type, workflow_state, created_at, updated_at, user_id,
                all_day, all_day_date, deleted_at, cloned_item_id, context_code, migration_id,
                time_zone_edited, parent_calendar_event_id, effective_context_code,
                participants_per_appointment, override_participants_per_appointment, comments,
                timetable_code, web_conference_id, root_account_id, important_dates, rrule,
                series_uuid::text AS series_uuid, series_head, blackout_date
         FROM public.calendar_events
         WHERE blackout_date = true
           AND workflow_state <> 'deleted'
           AND start_at IS NOT NULL
           AND end_at IS NOT NULL
           AND context_code = ANY($1)
         ORDER BY id ASC",
    )
    .bind(context_codes)
    .fetch_all(pool)
    .await
}

/// `BlackoutDatesController#bulk_update` transaction.
/// Returns `Ok(None)` if an update id does not belong to `course_id` (RecordNotFound).
pub async fn bulk_update_blackout_dates(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    delete_ids: &[i64],
    updates: &[BlackoutDateInput],
    creates: &[BlackoutDateInput],
    now: NaiveDateTime,
) -> Result<Option<Vec<BlackoutDateRow>>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let local_course = scope.stored(course_id)?;
    let local_root = scope.stored(root_account_id)?;
    if !delete_ids.is_empty() {
        sqlx::query(
            "DELETE FROM blackout_dates
             WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
        )
        .bind(local_course)
        .bind(scope.stored_slice(delete_ids)?)
        .execute(&mut *scope.tx)
        .await?;
    }
    for u in updates {
        let Some(id) = u.id else { continue };
        let res = sqlx::query(
            "UPDATE blackout_dates
             SET start_date = $3, end_date = $4, event_title = $5, updated_at = $6
             WHERE context_type = 'Course' AND context_id = $1 AND id = $2",
        )
        .bind(local_course)
        .bind(scope.stored(id)?)
        .bind(u.start_date)
        .bind(u.end_date)
        .bind(&u.event_title)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        if res.rows_affected() != 1 {
            scope.tx.rollback().await?;
            return Ok(None);
        }
    }
    for c in creates {
        sqlx::query(
            "INSERT INTO blackout_dates
               (context_type, context_id, start_date, end_date, event_title, root_account_id, created_at, updated_at)
             VALUES ('Course', $1, $2, $3, $4, $5, $6, $6)",
        )
        .bind(local_course)
        .bind(c.start_date)
        .bind(c.end_date)
        .bind(&c.event_title)
        .bind(local_root)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    // `@blackout_dates.reload` has no ORDER BY: rows come back in heap
    // order, so an updated row moves after the untouched ones.
    let mut rows: Vec<BlackoutDateRow> = sqlx::query_as(
        "SELECT id, context_type, context_id, start_date, end_date, event_title,
                created_at, updated_at, root_account_id
         FROM blackout_dates
         WHERE context_type = 'Course' AND context_id = $1",
    )
    .bind(local_course)
    .fetch_all(&mut *scope.tx)
    .await?;
    for r in &mut rows {
        r.id = scope.returned(r.id)?;
        r.context_id = scope.returned(r.context_id)?;
        r.root_account_id = scope.returned(r.root_account_id)?;
    }
    scope.tx.commit().await?;
    Ok(Some(rows))
}

/// Latest `course_pace_publish` progress for a pace (`Progress.order(created_at: :desc).find_by(...)`).
pub async fn latest_publish_progress(pool: &PgPool, pace_id: i64) -> Result<Option<ProgressRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, user_id, tag, completion, delayed_job_id,
                workflow_state, created_at, updated_at, message, results
         FROM public.progresses
         WHERE context_type = 'CoursePace' AND context_id = $1 AND tag = 'course_pace_publish'
         ORDER BY created_at DESC
         LIMIT 1",
    )
    .bind(pace_id)
    .fetch_optional(pool)
    .await
}

/// Pending `course_pace_publish` progresses for a course's paces (`DISTINCT ON (context_id)`).
pub async fn pending_publish_progresses(pool: &PgPool, pace_ids: &[i64]) -> Result<Vec<ProgressRow>, sqlx::Error> {
    if pace_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (context_id)
                id, context_id, context_type, user_id, tag, completion, delayed_job_id,
                workflow_state, created_at, updated_at, message, results
         FROM public.progresses
         WHERE tag = 'course_pace_publish'
           AND context_type = 'CoursePace'
           AND context_id = ANY($1)
           AND workflow_state IN ('queued', 'running', 'waiting_for_external_tool')",
    )
    .bind(pace_ids)
    .fetch_all(pool)
    .await
}

pub async fn delayed_job_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.delayed_jobs WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn touch_delayed_job_run_at(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::job_transaction(pool).await?;
    sqlx::query("UPDATE delayed_jobs SET run_at = $2, updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

pub async fn delete_progress(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("DELETE FROM progresses WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Create a `course_paces` row and its `course_pace_module_items` in one transaction.
pub async fn create_course_pace(
    pool: &PgPool,
    pace: &PaceWriteInput,
    items: &[PaceModuleItemWriteInput],
    now: NaiveDateTime,
) -> Result<CoursePaceRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pace.course_id).await?;
    let row: CoursePaceRow = sqlx::query_as(
        "INSERT INTO course_paces
           (course_id, course_section_id, user_id, workflow_state, end_date,
            exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
            root_account_id, selected_days_to_skip, assignments_weighting,
            time_to_complete_calendar_days)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8, NULL, $9, $10, $11, $12)
         RETURNING id, course_id, course_section_id, user_id, workflow_state, end_date,
                   exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                   root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                   time_to_complete_calendar_days",
    )
    .bind(scope.stored(pace.course_id)?)
    .bind(scope.stored_opt(pace.course_section_id)?)
    .bind(scope.stored_opt(pace.user_id)?)
    .bind(&pace.workflow_state)
    .bind(pace.end_date)
    .bind(pace.exclude_weekends)
    .bind(pace.hard_end_dates)
    .bind(now)
    .bind(scope.stored(pace.root_account_id)?)
    .bind(&pace.selected_days_to_skip)
    .bind(&pace.assignments_weighting)
    .bind(pace.time_to_complete_calendar_days)
    .fetch_one(&mut *scope.tx)
    .await?;

    for item in items {
        sqlx::query(
            "INSERT INTO course_pace_module_items
               (course_pace_id, duration, module_item_id, root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $5)",
        )
        .bind(row.id)
        .bind(item.duration)
        .bind(item.module_item_id)
        .bind(item.root_account_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    let mut __res = row;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.course_section_id = scope.returned_opt(__res.course_section_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Insert a `course_paces` row with `root_account_id = NULL` so Postgres raises
/// its exact `NotNullViolation` (including `DETAIL: Failing row contains ...`).
pub async fn create_course_pace_null_root(
    pool: &PgPool,
    pace: &PaceWriteInput,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pace.course_id).await?;
    sqlx::query(
        "INSERT INTO course_paces
           (course_id, course_section_id, user_id, workflow_state, end_date,
            exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
            root_account_id, selected_days_to_skip, assignments_weighting,
            time_to_complete_calendar_days)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8, NULL, NULL, $9, $10, $11)",
    )
    .bind(scope.stored(pace.course_id)?)
    .bind(scope.stored_opt(pace.course_section_id)?)
    .bind(scope.stored_opt(pace.user_id)?)
    .bind(&pace.workflow_state)
    .bind(pace.end_date)
    .bind(pace.exclude_weekends)
    .bind(pace.hard_end_dates)
    .bind(now)
    .bind(&pace.selected_days_to_skip)
    .bind(&pace.assignments_weighting)
    .bind(pace.time_to_complete_calendar_days)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Update a `course_paces` row and its `course_pace_module_items` in one transaction.
pub async fn update_course_pace(
    pool: &PgPool,
    pace_id: i64,
    pace: &PaceWriteInput,
    items: Option<&[PaceModuleItemWriteInput]>,
    now: NaiveDateTime,
) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pace_id).await?;
    let local_pace = scope.stored(pace_id)?;
    let row: Option<CoursePaceRow> = sqlx::query_as(
        "UPDATE course_paces
         SET course_section_id = $2,
             user_id = $3,
             workflow_state = $4,
             end_date = $5,
             exclude_weekends = $6,
             hard_end_dates = $7,
             selected_days_to_skip = $8,
             assignments_weighting = $9,
             time_to_complete_calendar_days = $10,
             updated_at = $11
         WHERE id = $1
         RETURNING id, course_id, course_section_id, user_id, workflow_state, end_date,
                   exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                   root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                   time_to_complete_calendar_days",
    )
    .bind(local_pace)
    .bind(scope.stored_opt(pace.course_section_id)?)
    .bind(scope.stored_opt(pace.user_id)?)
    .bind(&pace.workflow_state)
    .bind(pace.end_date)
    .bind(pace.exclude_weekends)
    .bind(pace.hard_end_dates)
    .bind(&pace.selected_days_to_skip)
    .bind(&pace.assignments_weighting)
    .bind(pace.time_to_complete_calendar_days)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let Some(mut row) = row else {
        scope.tx.rollback().await?;
        return Ok(None);
    };

    if let Some(items) = items {
        for item in items {
            if let Some(id) = item.id {
                let res = sqlx::query(
                    // nested attributes save only a changed item
                    "UPDATE course_pace_module_items
                     SET duration = $3, module_item_id = $4, root_account_id = $5,
                         updated_at = CASE WHEN (duration, module_item_id, root_account_id) IS DISTINCT FROM ($3, $4, $5)
                                           THEN $6 ELSE updated_at END
                     WHERE id = $1 AND course_pace_id = $2",
                )
                .bind(scope.stored(id)?)
                .bind(local_pace)
                .bind(item.duration)
                .bind(scope.stored(item.module_item_id)?)
                .bind(scope.stored(item.root_account_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
                if res.rows_affected() != 1 {
                    scope.tx.rollback().await?;
                    return Ok(None);
                }
            } else {
                sqlx::query(
                    "INSERT INTO course_pace_module_items
                       (course_pace_id, duration, module_item_id, root_account_id, created_at, updated_at)
                     VALUES ($1, $2, $3, $4, $5, $5)",
                )
                .bind(local_pace)
                .bind(item.duration)
                .bind(scope.stored(item.module_item_id)?)
                .bind(scope.stored(item.root_account_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }
    row.id = scope.returned(row.id)?;
    row.course_id = scope.returned(row.course_id)?;
    row.course_section_id = scope.returned_opt(row.course_section_id)?;
    row.user_id = scope.returned_opt(row.user_id)?;
    row.root_account_id = scope.returned(row.root_account_id)?;
    scope.tx.commit().await?;
    Ok(Some(row))
}

/// Soft-delete a `course_paces` row and destroy its `course_pace_module_items`.
pub async fn soft_delete_course_pace(
    pool: &PgPool,
    pace_id: i64,
    now: NaiveDateTime,
) -> Result<Option<CoursePaceRow>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pace_id).await?;
    sqlx::query("DELETE FROM course_pace_module_items WHERE course_pace_id = $1")
        .bind(scope.stored(pace_id)?)
        .execute(&mut *scope.tx)
        .await?;
    let row: Option<CoursePaceRow> = sqlx::query_as(
        "UPDATE course_paces
         SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1
         RETURNING id, course_id, course_section_id, user_id, workflow_state, end_date,
                   exclude_weekends, hard_end_dates, created_at, updated_at, published_at,
                   root_account_id, migration_id, selected_days_to_skip, assignments_weighting,
                   time_to_complete_calendar_days",
    )
    .bind(scope.stored(pace_id)?)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let mut __res = row;
    if let Some(ref mut __r) = __res {
        __r.id = scope.returned(__r.id)?;
        __r.course_id = scope.returned(__r.course_id)?;
        __r.course_section_id = scope.returned_opt(__r.course_section_id)?;
        __r.user_id = scope.returned_opt(__r.user_id)?;
        __r.root_account_id = scope.returned(__r.root_account_id)?;
    }
    scope.tx.commit().await?;
    Ok(__res)
}

/// Checks if a course is a master blueprint course or a child subscription course.
pub async fn is_blueprint_or_child_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT
           EXISTS (SELECT 1 FROM public.master_courses_master_templates WHERE course_id = $1 AND workflow_state = 'active')
           OR EXISTS (SELECT 1 FROM public.master_courses_child_subscriptions WHERE child_course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `(MasterTemplate.is_master_course?, ChildSubscription.is_child_course?)`.
pub async fn blueprint_status(pool: &PgPool, course_id: i64) -> Result<(bool, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM public.master_courses_master_templates WHERE course_id = $1 AND workflow_state = 'active'),
           EXISTS (SELECT 1 FROM public.master_courses_child_subscriptions WHERE child_course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `course.assignments.order("assignments.created_at").pluck(:id)`.
pub async fn course_assignment_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.assignments
         WHERE context_type = 'Course' AND context_id = $1
         ORDER BY created_at ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Whether `course.grading_periods?` is true (active course-level group or term group).
pub async fn course_has_grading_periods(
    pool: &PgPool,
    course_id: i64,
    term_group_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    if let Some(gid) = term_group_id {
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.grading_period_groups WHERE id = $1 AND workflow_state <> 'deleted')",
        )
        .bind(gid)
        .fetch_one(pool)
        .await?;
        if active {
            return Ok(true);
        }
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.grading_period_groups WHERE course_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `course.user_has_been_observer?(user)` and `ObserverEnrollment.observed_student_ids(course, user)`.
pub async fn observer_info(pool: &PgPool, course_id: i64, user_id: i64) -> Result<(bool, Vec<i64>), sqlx::Error> {
    let has_been: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.enrollments
           WHERE course_id = $1 AND user_id = $2
             AND type = 'ObserverEnrollment' AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    let observed: Vec<i64> = sqlx::query_scalar(
        "SELECT associated_user_id FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type = 'ObserverEnrollment'
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok((has_been, observed))
}

/// Whether any active LTI tool has placements affecting `set_js_assignment_data`.
pub async fn has_assignment_menu_or_post_grades_tools(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.context_external_tools t
           JOIN public.context_external_tool_placements p ON p.context_external_tool_id = t.id
           WHERE t.workflow_state NOT IN ('deleted', 'disabled')
             AND ((t.context_type = 'Course' AND t.context_id = $1)
                  OR (t.context_type = 'Account' AND t.context_id = ANY($2)))
             AND p.placement_type::text IN (
               'assignment_menu', 'assignment_index_menu', 'assignment_group_menu',
               'discussion_topic_menu', 'quiz_menu', 'post_grades'
             )
         )",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

/// `course.course_paces.published.find_each`: (id, root_account_id).
pub async fn published_pace_ids(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_account_id FROM public.course_paces
         WHERE course_id = $1 AND workflow_state = 'active' AND published_at IS NOT NULL
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `course_pace.course_pace_module_items.find_by(module_item_id:)`.
pub async fn pace_module_item_id(pool: &PgPool, pace_id: i64, tag_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.course_pace_module_items
         WHERE course_pace_id = $1 AND module_item_id = $2 LIMIT 1",
    )
    .bind(pace_id)
    .bind(tag_id)
    .fetch_optional(pool)
    .await
}

/// `CoursePaceModuleItem#assignable_module_item`: the tag is a module item
/// and `ContentTag#assignment` finds a row.
pub async fn tag_has_assignment(pool: &PgPool, tag_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.content_tags t
           JOIN public.assignments a ON a.id = CASE t.content_type
               WHEN 'Assignment' THEN t.content_id
               WHEN 'DiscussionTopic' THEN (SELECT assignment_id FROM public.discussion_topics WHERE id = t.content_id)
               WHEN 'Quizzes::Quiz' THEN (SELECT assignment_id FROM public.quizzes WHERE id = t.content_id)
               WHEN 'WikiPage' THEN (SELECT assignment_id FROM public.wiki_pages WHERE id = t.content_id)
             END
           WHERE t.id = $1 AND t.tag_type = 'context_module')",
    )
    .bind(tag_id)
    .fetch_one(pool)
    .await
}

pub async fn insert_pace_module_item(
    pool: &PgPool,
    pace_id: i64,
    tag_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    sqlx::query(
        "INSERT INTO course_pace_module_items
           (course_pace_id, duration, module_item_id, root_account_id, created_at, updated_at)
         VALUES ($1, 0, $2, $3, $4, $4)",
    )
    .bind(scope.stored(pace_id)?)
    .bind(scope.stored(tag_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn delete_pace_module_item(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("DELETE FROM course_pace_module_items WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `BulkStudentEnrollmentPacesApiController#fetch_filtered_enrolled_students`
/// and the narrowing `student_bulk_pace_edit_view` adds, as one relation.
#[derive(Clone, Debug, Default)]
pub struct BulkStudentsQuery {
    pub course_id: i64,
    /// `where(course_section_id:)`: the ids the cast kept (an empty list
    /// matches nothing).
    pub sections: Option<Vec<i64>>,
    /// `joins(:user).where("users.name ILIKE ?", "%term%")`
    pub search: Option<String>,
    /// `where.not(user_id: individual_paced_user_ids)`
    pub not_users: Vec<i64>,
    /// `where(user_id: filtered_student_ids)`
    pub users: Option<Vec<i64>>,
    /// one more `where(user_id:)`, per student
    pub user: Option<i64>,
    /// `joins(:user).order("users.name ASC|DESC")`
    pub sort_desc: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct BulkStudentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_section_id: i64,
    pub created_at: NaiveDateTime,
}

impl BulkStudentsQuery {
    fn build<'a>(&'a self, select: &str) -> QueryBuilder<'a, Postgres> {
        let mut qb = QueryBuilder::new(format!("SELECT {select} FROM public.enrollments"));
        if self.search.is_some() || self.sort_desc.is_some() {
            qb.push(" INNER JOIN public.users ON users.id = enrollments.user_id");
        }
        qb.push(" WHERE enrollments.type = 'StudentEnrollment' AND (enrollments.workflow_state<>'deleted') AND enrollments.course_id = ");
        qb.push_bind(self.course_id);
        if let Some(ids) = &self.sections {
            qb.push(" AND enrollments.course_section_id = ANY(").push_bind(ids.clone()).push(")");
        }
        if let Some(term) = &self.search {
            qb.push(" AND (users.name ILIKE ").push_bind(format!("%{term}%")).push(")");
        }
        if !self.not_users.is_empty() {
            qb.push(" AND enrollments.user_id <> ALL(").push_bind(self.not_users.clone()).push(")");
        }
        if let Some(ids) = &self.users {
            qb.push(" AND enrollments.user_id = ANY(").push_bind(ids.clone()).push(")");
        }
        if let Some(id) = self.user {
            qb.push(" AND enrollments.user_id = ").push_bind(id);
        }
        qb
    }

    fn order(&self, qb: &mut QueryBuilder<'_, Postgres>) {
        if let Some(desc) = self.sort_desc {
            qb.push(if desc { " ORDER BY users.name DESC" } else { " ORDER BY users.name ASC" });
        }
    }

    /// The rows, in the relation's order; `limit`/`offset` when paginated.
    pub async fn rows(&self, pool: &PgPool, page: Option<(i64, i64)>) -> Result<Vec<BulkStudentRow>, sqlx::Error> {
        let mut qb = self.build(
            "enrollments.id, enrollments.user_id, enrollments.course_section_id, enrollments.created_at",
        );
        self.order(&mut qb);
        if let Some((limit, offset)) = page {
            qb.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
        }
        qb.build_query_as().fetch_all(pool).await
    }

    /// `relation.count`
    pub async fn count(&self, pool: &PgPool) -> Result<i64, sqlx::Error> {
        self.build("COUNT(*)").build_query_scalar().fetch_one(pool).await
    }
}

/// `CoursePace.where(course_id:, workflow_state: "active").where.not(user_id: nil).pluck(:user_id)`
pub async fn active_individual_pace_user_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT course_paces.user_id FROM public.course_paces
         WHERE course_paces.course_id = $1 AND course_paces.workflow_state = 'active'
           AND course_paces.user_id IS NOT NULL",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `CourseSection.where(course_id:, workflow_state: "active")`
pub async fn active_sections_unordered(pool: &PgPool, course_id: i64) -> Result<Vec<SectionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, name, workflow_state, start_at, end_at,
                restrict_enrollments_to_section_dates, created_at
         FROM public.course_sections
         WHERE course_sections.course_id = $1 AND course_sections.workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// CoursePacePresenter asks each module item's underlying content whether
/// it is published. A tag's own workflow state cannot answer that.
pub async fn published_pace_tags(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT t.id FROM public.content_tags t WHERE t.id = ANY($1) AND CASE t.content_type
           WHEN 'Assignment' THEN EXISTS (SELECT FROM public.assignments a WHERE a.id=t.content_id AND a.workflow_state='published')
           WHEN 'Quizzes::Quiz' THEN EXISTS (SELECT FROM public.quizzes q WHERE q.id=t.content_id AND q.workflow_state='available')
           WHEN 'WikiPage' THEN EXISTS (SELECT FROM public.wiki_pages w WHERE w.id=t.content_id AND w.workflow_state='active')
           WHEN 'DiscussionTopic' THEN EXISTS (SELECT FROM public.discussion_topics d WHERE d.id=t.content_id AND d.workflow_state='active')
           ELSE false END",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}
