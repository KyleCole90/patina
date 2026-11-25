//! What `ApplicationController#load_blueprint_courses_ui` reads: whether a
//! course is a blueprint master or child, the master of a child, and the
//! sub-accounts and terms a master's sync UI lists.

use sqlx::PgPool;

/// `course.slice(:id, :name, :enrollment_term_id)`.
#[derive(Debug, sqlx::FromRow)]
pub struct CourseSlice {
    pub id: i64,
    pub name: Option<String>,
    pub enrollment_term_id: Option<i64>,
}

/// `MasterTemplate.is_master_course?` and `ChildSubscription.is_child_course?`.
pub async fn master_and_child(pool: &PgPool, course_id: i64) -> Result<(bool, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM public.master_courses_master_templates WHERE course_id = $1 AND workflow_state = 'active'),
           EXISTS (SELECT 1 FROM public.master_courses_child_subscriptions WHERE child_course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_slice(pool: &PgPool, course_id: i64) -> Result<Option<CourseSlice>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, enrollment_term_id FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// `MasterTemplate.master_course_for_child_course` (`.first`, so by course id).
pub async fn master_course_for_child(pool: &PgPool, course_id: i64) -> Result<Option<CourseSlice>, sqlx::Error> {
    sqlx::query_as(
        "SELECT courses.id, courses.name, courses.enrollment_term_id FROM public.courses
         INNER JOIN public.master_courses_master_templates mt ON mt.course_id = courses.id AND mt.workflow_state = 'active'
         INNER JOIN public.master_courses_child_subscriptions cs ON cs.master_template_id = mt.id AND cs.workflow_state = 'active'
         WHERE cs.child_course_id = $1
         ORDER BY courses.id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `account.sub_accounts.pluck(:id, :name)`; no ORDER BY, as in Rails.
pub async fn sub_accounts(pool: &PgPool, account_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name FROM public.accounts WHERE parent_account_id = $1 AND workflow_state <> 'deleted'")
        .bind(account_id)
        .fetch_all(pool)
        .await
}

/// `root_account.enrollment_terms.active`; no ORDER BY, as in Rails.
pub async fn active_terms(pool: &PgPool, root_account_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name FROM public.enrollment_terms WHERE root_account_id = $1 AND enrollment_terms.workflow_state <> 'deleted'",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}
