//! The columns `course_json` and `account_json` (`lib/api/v1/{course,account}.rb`)
//! read beyond `serializer_rows`, loaded by id in one query per table.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct Course {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub created_at: NaiveDateTime,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub default_view: Option<String>,
    pub enrollment_term_id: i64,
    pub is_public: Option<bool>,
    pub uuid: Option<String>,
    pub license: Option<String>,
    pub grade_passback_setting: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub syllabus_body: Option<String>,
    pub public_description: Option<String>,
    pub group_weighting_scheme: Option<String>,
    pub storage_quota: Option<i64>,
    pub homeroom_course: bool,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub template: bool,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub allow_wiki_comments: Option<bool>,
    pub open_enrollment: Option<bool>,
    pub self_enrollment: Option<bool>,
}

pub async fn courses(pool: &PgPool, ids: &[i64]) -> Result<Vec<Course>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, course_code, created_at, start_at, conclude_at, default_view, enrollment_term_id,
                is_public, uuid, license, grade_passback_setting, sis_batch_id, syllabus_body,
                public_description, group_weighting_scheme, storage_quota, homeroom_course, locale,
                time_zone, template, restrict_enrollments_to_course_dates,
                allow_wiki_comments, open_enrollment, self_enrollment
         FROM public.courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Term {
    pub id: i64,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub grading_period_group_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    /// Whether any `enrollment_dates_overrides` row names the term.
    pub has_overrides: bool,
}

pub async fn terms(pool: &PgPool, ids: &[i64]) -> Result<Vec<Term>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.root_account_id, t.name, t.start_at, t.end_at, t.workflow_state,
                t.grading_period_group_id, t.created_at, t.sis_source_id, t.sis_batch_id,
                EXISTS (SELECT 1 FROM public.enrollment_dates_overrides o WHERE o.enrollment_term_id = t.id)
                  AS has_overrides
         FROM public.enrollment_terms t WHERE t.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Account {
    pub id: i64,
    pub name: Option<String>,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub uuid: Option<String>,
    pub default_time_zone: Option<String>,
    pub default_storage_quota: Option<i64>,
    pub default_user_storage_quota: Option<i64>,
    pub default_group_storage_quota: Option<i64>,
    pub sis_batch_id: Option<i64>,
    pub integration_id: Option<String>,
    pub lti_guid: Option<String>,
    pub course_template_id: Option<i64>,
    /// `courses.active.size`
    pub course_count: i64,
    /// `sub_accounts.active.size`
    pub sub_account_count: i64,
}

pub async fn accounts(pool: &PgPool, ids: &[i64]) -> Result<Vec<Account>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.name, a.root_account_id, a.workflow_state, a.uuid, a.default_time_zone,
                a.default_storage_quota, a.default_user_storage_quota, a.default_group_storage_quota,
                a.sis_batch_id, a.integration_id, a.lti_guid, a.course_template_id,
                (SELECT count(*) FROM public.courses c WHERE c.account_id = a.id AND c.workflow_state <> 'deleted')
                  AS course_count,
                (SELECT count(*) FROM public.accounts s WHERE s.parent_account_id = a.id AND s.workflow_state <> 'deleted')
                  AS sub_account_count
         FROM public.accounts a WHERE a.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `(course_id, user_id, active)` for every teacher enrollment that is not
/// rejected or deleted, in `order(:sortable_name)` order. `active` marks the
/// `active_teachers` subset (not completed or inactive either).
pub async fn teachers(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<(i64, i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.course_id, e.user_id, e.workflow_state NOT IN ('completed', 'inactive')
         FROM public.enrollments e JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = ANY($1) AND e.type = 'TeacherEnrollment'
           AND e.workflow_state NOT IN ('rejected', 'deleted')
         ORDER BY u.sortable_name, u.id, e.id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `course.student_enrollments.not_fake.distinct.count(:user_id)` per course.
pub async fn student_counts(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_id, count(DISTINCT user_id) FROM public.enrollments
         WHERE course_id = ANY($1) AND type = 'StudentEnrollment'
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         GROUP BY course_id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `(course_template_id, account id, name)`: `course.templated_accounts`.
pub async fn templated_accounts(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_template_id, id, name FROM public.accounts
         WHERE course_template_id = ANY($1) ORDER BY id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// The courses with an active blueprint template (`is_master_course?`).
pub async fn blueprints(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM public.master_courses_master_templates
         WHERE course_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `(course_id, use_default_restrictions_by_type, default_restrictions,
/// default_restrictions_by_type)` of each course's
/// `MasterTemplate.full_template_for(course)` (`active.for_full_course.first`).
pub async fn full_master_templates(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, bool, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (course_id) course_id, use_default_restrictions_by_type,
                default_restrictions, default_restrictions_by_type
         FROM public.master_courses_master_templates
         WHERE course_id = ANY($1) AND workflow_state = 'active' AND full_course = TRUE
         ORDER BY course_id, id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `(course_id, section_id)` for every section, deleted ones included
/// (`course.course_sections`).
pub async fn course_sections(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT course_id, id FROM public.course_sections WHERE course_id = ANY($1) ORDER BY id")
        .bind(course_ids)
        .fetch_all(pool)
        .await
}

/// Courses with a course-level grading period group.
pub async fn courses_with_grading_period_groups(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM public.grading_period_groups
         WHERE course_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Whether the user has any course nickname (`get_preference(:course_nicknames)`).
pub async fn has_course_nicknames(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.user_preference_values WHERE user_id = $1 AND key = 'course_nicknames')
             OR EXISTS (SELECT 1 FROM public.users WHERE id = $1 AND preferences LIKE '%course_nicknames%')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// An active grading period group a course or its term uses.
#[derive(Clone, Debug, FromRow)]
pub struct CoursePeriodGroup {
    pub course_id: i64,
    pub id: i64,
    pub course_group: bool,
    pub weighted: bool,
    pub display_totals_for_all_grading_periods: bool,
}

/// The courses' active course-level grading period groups and their terms'
/// active groups (`Course#relevant_grading_period_group` candidates).
pub async fn course_period_groups(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<CoursePeriodGroup>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id AS course_id, g.id, g.course_id IS NOT NULL AS course_group,
                COALESCE(g.weighted, false) AS weighted, g.display_totals_for_all_grading_periods
         FROM public.courses c
         JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         JOIN public.grading_period_groups g ON g.workflow_state = 'active'
           AND (g.course_id = c.id OR g.id = t.grading_period_group_id)
         WHERE c.id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradingPeriod {
    pub id: i64,
    pub grading_period_group_id: i64,
    pub title: Option<String>,
    pub start_date: NaiveDateTime,
    pub end_date: NaiveDateTime,
}

/// The groups' active grading periods (`group.grading_periods.active`).
pub async fn active_grading_periods(pool: &PgPool, group_ids: &[i64]) -> Result<Vec<GradingPeriod>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, grading_period_group_id, title, start_date, end_date FROM public.grading_periods
         WHERE grading_period_group_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}
