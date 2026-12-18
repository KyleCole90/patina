//! Database queries and mutations for the `enrollments` route group:
//! `course_sections`, `enrollment_terms`, `enrollment_dates_overrides`,
//! `enrollments`, `enrollment_states`, `temporary_enrollment_pairings`,
//! and read-only lookups on `courses`, `accounts`, `roles`, `users`, and
//! `pseudonyms`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool};

// ---------------------------------------------------------------------------
// Courses & accounts lookups
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub workflow_state: String,
    pub grading_standard_id: Option<i64>,
    pub settings: Option<String>,
    pub locale: Option<String>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub conclude_at: Option<crate::civil_date::WideTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub enrollment_term_id: i64,
    pub template: Option<bool>,
    pub time_zone: Option<String>,
    pub self_enrollment: Option<bool>,
    pub self_enrollment_code: Option<String>,
    pub self_enrollment_limit: Option<i32>,
}

const COURSE_COLS: &str = "id, account_id, root_account_id, name, course_code, sis_source_id,
    integration_id, workflow_state, grading_standard_id, settings, locale, start_at, conclude_at,
    restrict_enrollments_to_course_dates, enrollment_term_id, template, time_zone,
    self_enrollment, self_enrollment_code, self_enrollment_limit";

pub async fn course_by_id(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {COURSE_COLS} FROM courses WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Read the course through the selected shard views for actions whose
/// writes also activate the course shard.
pub async fn scoped_course(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {COURSE_COLS} FROM courses WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn course_by_sis(pool: &PgPool, root_account_id: i64, sis: &str) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COURSE_COLS} FROM courses
         WHERE root_account_id = $1 AND sis_source_id = $2
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis)
    .fetch_optional(pool)
    .await
}

pub async fn course_by_integration(
    pool: &PgPool,
    root_account_id: i64,
    integration_id: &str,
) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COURSE_COLS} FROM courses
         WHERE root_account_id = $1 AND integration_id = $2
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(integration_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_in_root_by_id(
    pool: &PgPool,
    root_account_id: i64,
    id: i64,
) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COURSE_COLS} FROM courses
         WHERE root_account_id = $1 AND id = $2 AND workflow_state <> 'deleted'"
    ))
    .bind(root_account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn course_in_root_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis: &str,
) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COURSE_COLS} FROM courses
         WHERE root_account_id = $1 AND sis_source_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis)
    .fetch_optional(pool)
    .await
}

pub async fn course_in_root_by_integration(
    pool: &PgPool,
    root_account_id: i64,
    integration_id: &str,
) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COURSE_COLS} FROM courses
         WHERE root_account_id = $1 AND integration_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(integration_id)
    .fetch_optional(pool)
    .await
}

pub async fn is_master_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM master_courses_master_templates
           WHERE course_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_row_json(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(c)::text FROM courses c WHERE c.id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

pub async fn account_row_json(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(a)::text FROM accounts a WHERE a.id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
}

pub async fn course_has_assignments(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM assignments
           WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `section.course_paces.published.find_each`: the section's paces that
/// `CourseSection#republish_course_pace_if_needed` republishes.
pub async fn section_published_pace_ids(pool: &PgPool, section_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM course_paces
         WHERE course_section_id = $1 AND workflow_state = 'active' AND published_at IS NOT NULL
         ORDER BY id",
    )
    .bind(section_id)
    .fetch_all(pool)
    .await
}

/// terms#update after a date change: `term.courses.where("restrict_enrollments_to_course_dates
/// IS NOT TRUE AND settings LIKE ?", "%enable_course_paces: true%")`, then each
/// course's `course_paces.find_each` in any state.
pub async fn term_paced_course_pace_ids(pool: &PgPool, term_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT p.id FROM courses c JOIN course_paces p ON p.course_id = c.id
         WHERE c.enrollment_term_id = $1 AND c.restrict_enrollments_to_course_dates IS NOT TRUE
           AND c.settings LIKE '%enable_course_paces: true%'
         ORDER BY c.id, p.id",
    )
    .bind(term_id)
    .fetch_all(pool)
    .await
}

pub async fn touch_course(conn: &mut PgConnection, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
        .bind(course_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn claim_course(conn: &mut PgConnection, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET workflow_state = 'claimed', updated_at = $2 WHERE id = $1 AND workflow_state = 'created'")
        .bind(course_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

#[derive(Clone, Debug, FromRow)]
pub struct AccountRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub default_locale: Option<String>,
    pub default_time_zone: Option<String>,
}

const ACCOUNT_COLS: &str = "id, name, parent_account_id, root_account_id, sis_source_id,
    workflow_state, settings, default_locale, default_time_zone";

pub async fn account_by_id(pool: &PgPool, id: i64) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {ACCOUNT_COLS} FROM accounts WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn account_by_sis(pool: &PgPool, root_account_id: i64, sis: &str) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ACCOUNT_COLS} FROM accounts
         WHERE (id = $1 OR root_account_id = $1) AND sis_source_id = $2
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis)
    .fetch_optional(pool)
    .await
}

/// Account chain ids from `account_id` up to its root (inclusive).
pub async fn account_chain_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id, 0 AS depth FROM accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.parent_account_id, c.depth + 1
           FROM accounts a JOIN chain c ON a.id = c.parent_account_id
           WHERE c.depth < 32
         )
         SELECT id FROM chain ORDER BY depth",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn subaccount_in_root(pool: &PgPool, root_account_id: i64, subaccount_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM accounts
         WHERE id = $2 AND (id = $1 OR root_account_id = $1)",
    )
    .bind(root_account_id)
    .bind(subaccount_id)
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct SectionRow {
    pub id: i64,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub course_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: Option<i64>,
    pub name: String,
    pub default_section: Option<bool>,
    pub accepting_enrollments: Option<bool>,
    pub can_manually_enroll: Option<bool>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub workflow_state: String,
    pub restrict_enrollments_to_section_dates: Option<bool>,
    pub nonxlist_course_id: Option<i64>,
    pub stuck_sis_fields: Option<String>,
    pub integration_id: Option<String>,
}

const SECTION_COLS: &str = "id, sis_source_id, sis_batch_id, course_id, root_account_id,
    enrollment_term_id, name, default_section, accepting_enrollments, can_manually_enroll,
    start_at, end_at, created_at, updated_at, workflow_state,
    restrict_enrollments_to_section_dates, nonxlist_course_id, stuck_sis_fields, integration_id";

pub async fn section_by_id(pool: &PgPool, id: i64) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {SECTION_COLS} FROM course_sections WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn section_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis: &str,
) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE root_account_id = $1 AND sis_source_id = $2
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis)
    .fetch_optional(pool)
    .await
}

pub async fn section_by_integration(
    pool: &PgPool,
    root_account_id: i64,
    integration_id: &str,
) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE root_account_id = $1 AND integration_id = $2
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(integration_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_section_by_id(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE course_id = $1 AND id = $2 AND workflow_state <> 'deleted'"
    ))
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn course_section_by_sis(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    sis: &str,
) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE course_id = $1 AND root_account_id = $2 AND sis_source_id = $3 AND workflow_state <> 'deleted'
         ORDER BY id LIMIT 1"
    ))
    .bind(course_id)
    .bind(root_account_id)
    .bind(sis)
    .fetch_optional(pool)
    .await
}

pub async fn course_section_by_integration(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    integration_id: &str,
) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE course_id = $1 AND root_account_id = $2 AND integration_id = $3 AND workflow_state <> 'deleted'
         ORDER BY id LIMIT 1"
    ))
    .bind(course_id)
    .bind(root_account_id)
    .bind(integration_id)
    .fetch_optional(pool)
    .await
}

pub async fn default_section(pool: &PgPool, course_id: i64) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted' AND default_section = TRUE
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn active_section_ids_matching(
    pool: &PgPool,
    course_id: i64,
    search_term: Option<&str>,
) -> Result<Vec<i64>, sqlx::Error> {
    match search_term {
        Some(term) => {
            let escaped = escape_like(term);
            let pattern = format!("%{escaped}%");
            sqlx::query_scalar(
                "SELECT id FROM course_sections
                 WHERE course_id = $1 AND workflow_state = 'active'
                   AND name ILIKE $2 ESCAPE '\\'
                 ORDER BY (name COLLATE public.\"und-u-kn-true\"), id",
            )
            .bind(course_id)
            .bind(pattern)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT id FROM course_sections
                 WHERE course_id = $1 AND workflow_state = 'active'
                 ORDER BY (name COLLATE public.\"und-u-kn-true\"), id",
            )
            .bind(course_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `SectionsController#user_count`: active sections ordered by collation,
/// limit 100, with optional ILIKE search and excluded section ids, plus
/// active non-fake non-rejected enrollment counts.
pub async fn sections_with_user_count(
    pool: &PgPool,
    course_id: i64,
    search: Option<&str>,
    exclude_ids: &[i64],
) -> Result<Vec<(i64, String, i64)>, sqlx::Error> {
    let pattern = search.map(|s| format!("%{s}%"));
    sqlx::query_as(
        "WITH secs AS (
           SELECT id, name
           FROM course_sections
           WHERE course_id = $1 AND workflow_state <> 'deleted'
             AND ($2::text IS NULL OR name ILIKE $2)
             AND (cardinality($3::int8[]) = 0 OR id <> ALL($3))
           ORDER BY (name COLLATE public.\"und-u-kn-true\")
           LIMIT 100
         ),
         counts AS (
           SELECT e.course_section_id, COUNT(*) AS cnt
           FROM enrollments e
           WHERE e.course_section_id IN (SELECT id FROM secs)
             AND e.type <> 'StudentViewEnrollment'
             AND e.workflow_state = 'active'
           GROUP BY e.course_section_id
         )
         SELECT s.id, s.name, COALESCE(c.cnt, 0)
         FROM secs s
         LEFT JOIN counts c ON c.course_section_id = s.id
         ORDER BY (s.name COLLATE public.\"und-u-kn-true\")",
    )
    .bind(course_id)
    .bind(pattern)
    .bind(exclude_ids)
    .fetch_all(pool)
    .await
}

/// `section.enrollments.where(type: 'StudentEnrollment').limit(1000)` in `id` order
/// (`find_each` orders by `id ASC`). Returns `(enrollment_id, user_id)`.
pub async fn section_student_enrollments(
    pool: &PgPool,
    section_ids: &[i64],
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_section_id, id, user_id
         FROM (
           SELECT course_section_id, id, user_id,
                  ROW_NUMBER() OVER (PARTITION BY course_section_id ORDER BY id ASC) AS rn
           FROM enrollments
           WHERE course_section_id = ANY($1)
             AND workflow_state <> 'deleted'
             AND type = 'StudentEnrollment'
         ) t
         WHERE rn <= 1000
         ORDER BY course_section_id, id ASC",
    )
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

pub async fn section_sis_taken(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM course_sections
           WHERE root_account_id = $1 AND sis_source_id = $2
             AND ($3::int8 IS NULL OR id <> $3)
         )",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub async fn section_integration_taken(
    pool: &PgPool,
    root_account_id: i64,
    integration_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM course_sections
           WHERE root_account_id = $1 AND integration_id = $2
             AND ($3::int8 IS NULL OR id <> $3)
         )",
    )
    .bind(root_account_id)
    .bind(integration_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub async fn find_deleted_section_by_sis(
    pool: &PgPool,
    course_id: i64,
    sis_source_id: &str,
) -> Result<Option<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE course_id = $1 AND sis_source_id = $2 AND workflow_state = 'deleted'
         ORDER BY id LIMIT 1"
    ))
    .bind(course_id)
    .bind(sis_source_id)
    .fetch_optional(pool)
    .await
}

pub struct NewSection<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub name: &'a str,
    pub sis_source_id: Option<&'a str>,
    pub integration_id: Option<&'a str>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
    pub default_section: Option<bool>,
}

pub async fn insert_section(
    conn: &mut PgConnection,
    s: &NewSection<'_>,
    now: NaiveDateTime,
) -> Result<SectionRow, sqlx::Error> {
    let mut stuck = vec!["course_id"];
    if s.end_at.is_some() {
        stuck.push("end_at");
    }
    stuck.push("name");
    if s.restrict_enrollments_to_section_dates.is_some() {
        stuck.push("restrict_enrollments_to_section_dates");
    }
    if s.start_at.is_some() {
        stuck.push("start_at");
    }
    let stuck_csv = stuck.join(",");
    sqlx::query_as(&format!(
        "INSERT INTO course_sections
           (course_id, root_account_id, name, sis_source_id, integration_id,
            start_at, end_at, restrict_enrollments_to_section_dates, default_section,
            stuck_sis_fields, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'active', $11, $11)
         RETURNING {SECTION_COLS}"
    ))
    .bind(s.course_id)
    .bind(s.root_account_id)
    .bind(s.name)
    .bind(s.sis_source_id)
    .bind(s.integration_id)
    .bind(s.start_at)
    .bind(s.end_at)
    .bind(s.restrict_enrollments_to_section_dates)
    .bind(s.default_section)
    .bind(&stuck_csv)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn reactivate_section(
    conn: &mut PgConnection,
    id: i64,
    sis_source_id: Option<&str>,
    integration_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<SectionRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE course_sections
         SET workflow_state = 'active', sis_source_id = $2, integration_id = $3, updated_at = $4
         WHERE id = $1
         RETURNING {SECTION_COLS}"
    ))
    .bind(id)
    .bind(sis_source_id)
    .bind(integration_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub struct UpdateSection<'a> {
    pub name: &'a str,
    pub sis_source_id: Option<&'a str>,
    pub integration_id: Option<&'a str>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
    /// `set_sis_stickiness`'s sorted list, when it changed.
    pub stuck_sis_fields: Option<&'a str>,
}

pub async fn update_section(
    conn: &mut PgConnection,
    id: i64,
    s: &UpdateSection<'_>,
    now: NaiveDateTime,
) -> Result<SectionRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE course_sections
         SET name = $2, sis_source_id = $3, integration_id = $4,
             start_at = $5, end_at = $6, restrict_enrollments_to_section_dates = $7,
             updated_at = $8, stuck_sis_fields = COALESCE($9, stuck_sis_fields)
         WHERE id = $1
         RETURNING {SECTION_COLS}"
    ))
    .bind(id)
    .bind(s.name)
    .bind(s.sis_source_id)
    .bind(s.integration_id)
    .bind(s.start_at)
    .bind(s.end_at)
    .bind(s.restrict_enrollments_to_section_dates)
    .bind(now)
    .bind(s.stuck_sis_fields)
    .fetch_one(conn)
    .await
}

pub async fn section_is_deletable(pool: &PgPool, section_id: i64) -> Result<bool, sqlx::Error> {
    let has_blocking: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM enrollments
           WHERE course_section_id = $1
             AND workflow_state NOT IN ('deleted', 'rejected')
             AND type <> 'StudentViewEnrollment'
         )",
    )
    .bind(section_id)
    .fetch_one(pool)
    .await?;
    Ok(!has_blocking)
}

pub async fn section_overrides(pool: &PgPool, section_id: i64) -> Result<Vec<(i64, Option<i64>, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, assignment_id, workflow_state FROM assignment_overrides
                 WHERE set_type = 'CourseSection' AND set_id = $1")
        .bind(section_id)
        .fetch_all(pool)
        .await
}

pub async fn section_gradebook_settings(pool: &PgPool, course_gid: &str) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT user_id, value FROM user_preference_values
                    WHERE key = 'gradebook_settings' AND sub_key = $1 AND value IS NOT NULL ORDER BY id")
        .bind(course_gid)
        .fetch_all(pool)
        .await
}

pub async fn soft_delete_section(
    conn: &mut PgConnection,
    id: i64,
    now: NaiveDateTime,
) -> Result<SectionRow, sqlx::Error> {
    sqlx::query("UPDATE discussion_topic_section_visibilities SET workflow_state = 'deleted', updated_at = $2
                 WHERE course_section_id = $1 AND workflow_state <> 'deleted'")
        .bind(id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    sqlx::query_as(&format!(
        "UPDATE course_sections SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1 RETURNING {SECTION_COLS}"
    ))
    .bind(id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn section_html_counts(pool: &PgPool, section_id: i64) -> Result<(i64, i64, i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT
           COUNT(*) FILTER (WHERE workflow_state = 'active'),
           COUNT(*) FILTER (WHERE workflow_state = 'completed'),
           COUNT(*) FILTER (WHERE workflow_state IN ('invited', 'pending')),
           COUNT(*) FILTER (WHERE type = 'StudentEnrollment')
         FROM enrollments
         WHERE course_section_id = $1
           AND workflow_state <> 'deleted'
           AND type <> 'StudentViewEnrollment'",
    )
    .bind(section_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Enrollment Terms & Date Overrides
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct TermRow {
    pub id: i64,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub term_code: Option<String>,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub accepting_enrollments: Option<bool>,
    pub can_manually_enroll: Option<bool>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub workflow_state: String,
    pub stuck_sis_fields: Option<String>,
    pub integration_id: Option<String>,
    pub grading_period_group_id: Option<i64>,
}

const TERM_COLS: &str = "id, root_account_id, name, term_code, sis_source_id, sis_batch_id,
    start_at, end_at, accepting_enrollments, can_manually_enroll, created_at, updated_at,
    workflow_state, stuck_sis_fields, integration_id, grading_period_group_id";

#[derive(Clone, Debug, FromRow)]
pub struct TermOverrideRow {
    pub id: i64,
    pub enrollment_term_id: Option<i64>,
    pub enrollment_type: Option<String>,
    pub context_id: i64,
    pub context_type: Option<String>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub root_account_id: Option<i64>,
    pub stuck_sis_fields: Option<String>,
}

const OVERRIDE_COLS: &str = "id, enrollment_term_id, enrollment_type, context_id, context_type,
    start_at, end_at, created_at, updated_at, root_account_id, stuck_sis_fields";

pub async fn list_terms(
    pool: &PgPool,
    root_account_id: i64,
    states: Option<&[String]>,
    term_name: Option<&str>,
) -> Result<Vec<TermRow>, sqlx::Error> {
    let pattern = term_name.map(|s| format!("%{s}%"));
    sqlx::query_as(&format!(
        "SELECT {TERM_COLS} FROM enrollment_terms
         WHERE root_account_id = $1
           AND ($2::text[] IS NULL OR workflow_state = ANY($2))
           AND ($3::text IS NULL OR name ILIKE $3)
         ORDER BY start_at DESC, end_at DESC, id ASC"
    ))
    .bind(root_account_id)
    .bind(states)
    .bind(pattern)
    .fetch_all(pool)
    .await
}

pub async fn term_by_id(pool: &PgPool, root_account_id: i64, id: i64) -> Result<Option<TermRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TERM_COLS} FROM enrollment_terms
         WHERE root_account_id = $1 AND id = $2"
    ))
    .bind(root_account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn term_by_sis(pool: &PgPool, root_account_id: i64, sis: &str) -> Result<Option<TermRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TERM_COLS} FROM enrollment_terms
         WHERE root_account_id = $1 AND sis_source_id = $2
         ORDER BY id LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis)
    .fetch_optional(pool)
    .await
}

pub async fn default_term_id(pool: &PgPool, root_account_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM enrollment_terms
         WHERE root_account_id = $1 AND workflow_state <> 'deleted' AND name = 'Default Term'
         ORDER BY id LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

pub async fn term_overrides(pool: &PgPool, term_ids: &[i64]) -> Result<Vec<TermOverrideRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {OVERRIDE_COLS} FROM enrollment_dates_overrides
         WHERE enrollment_term_id = ANY($1)
         ORDER BY id ASC"
    ))
    .bind(term_ids)
    .fetch_all(pool)
    .await
}

pub async fn term_course_counts(pool: &PgPool, term_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollment_term_id, COUNT(*)
         FROM courses
         WHERE workflow_state <> 'deleted' AND enrollment_term_id = ANY($1)
         GROUP BY enrollment_term_id",
    )
    .bind(term_ids)
    .fetch_all(pool)
    .await
}

pub async fn term_ids_used_in_subaccount(
    pool: &PgPool,
    term_ids: &[i64],
    root_account_id: i64,
    subaccount_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if subaccount_id == root_account_id {
        sqlx::query_scalar(
            "SELECT t.id FROM enrollment_terms t
             WHERE t.id = ANY($1)
               AND EXISTS (
                 SELECT 1 FROM courses c
                 WHERE c.root_account_id = $2 AND c.enrollment_term_id = t.id
               )",
        )
        .bind(term_ids)
        .bind(root_account_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT t.id FROM enrollment_terms t
             WHERE t.id = ANY($1)
               AND EXISTS (
                 SELECT 1 FROM courses c
                 WHERE c.enrollment_term_id = t.id
                   AND EXISTS (
                     SELECT 1 FROM course_account_associations caa
                     WHERE caa.account_id = $2 AND caa.course_section_id IS NULL AND caa.course_id = c.id
                   )
               )",
        )
        .bind(term_ids)
        .bind(subaccount_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn term_sis_taken(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM enrollment_terms
           WHERE root_account_id = $1 AND sis_source_id = $2
             AND ($3::int8 IS NULL OR id <> $3)
         )",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub async fn term_has_active_courses(pool: &PgPool, term_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM courses
           WHERE enrollment_term_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(term_id)
    .fetch_one(pool)
    .await
}

pub async fn term_has_any_courses(pool: &PgPool, term_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM courses WHERE enrollment_term_id = $1)")
        .bind(term_id)
        .fetch_one(pool)
        .await
}

pub async fn insert_term(
    conn: &mut PgConnection,
    root_account_id: i64,
    name: Option<&str>,
    sis_source_id: Option<&str>,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
    now: NaiveDateTime,
) -> Result<TermRow, sqlx::Error> {
    // `StickySisFields` (`are_sis_sticky :name, :start_at, :end_at`): a
    // sticky column set on create is stuck, in sorted order
    sqlx::query_as(&format!(
        "INSERT INTO enrollment_terms
           (root_account_id, name, sis_source_id, start_at, end_at, workflow_state, created_at, updated_at,
            stuck_sis_fields)
         VALUES ($1, $2, $3, $4, $5, 'active', $6, $6,
                 NULLIF(concat_ws(',', CASE WHEN $5::timestamp IS NOT NULL THEN 'end_at' END,
                                       CASE WHEN $2::text IS NOT NULL THEN 'name' END,
                                       CASE WHEN $4::timestamp IS NOT NULL THEN 'start_at' END), ''))
         RETURNING {TERM_COLS}"
    ))
    .bind(root_account_id)
    .bind(name)
    .bind(sis_source_id)
    .bind(start_at)
    .bind(end_at)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// `term.update`, with `StickySisFields` (`are_sis_sticky :name, :start_at,
/// :end_at`): a changed sticky column joins the sorted stuck set.
pub async fn update_term(
    conn: &mut PgConnection,
    id: i64,
    name: Option<&str>,
    sis_source_id: Option<&str>,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
    now: NaiveDateTime,
) -> Result<TermRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE enrollment_terms
         SET name = $2, sis_source_id = $3, start_at = $4, end_at = $5, updated_at = $6,
             stuck_sis_fields = COALESCE((
                 SELECT string_agg(f, ',' ORDER BY f COLLATE \"C\")
                 FROM (SELECT DISTINCT f FROM unnest(
                     string_to_array(COALESCE(stuck_sis_fields, ''), ',') || ARRAY[
                         CASE WHEN name IS DISTINCT FROM $2 THEN 'name' END,
                         CASE WHEN start_at IS DISTINCT FROM $4 THEN 'start_at' END,
                         CASE WHEN end_at IS DISTINCT FROM $5 THEN 'end_at' END
                     ]) f WHERE f <> '') s
             ), stuck_sis_fields)
         WHERE id = $1
         RETURNING {TERM_COLS}"
    ))
    .bind(id)
    .bind(name)
    .bind(sis_source_id)
    .bind(start_at)
    .bind(end_at)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn upsert_term_override(
    conn: &mut PgConnection,
    term_id: i64,
    root_account_id: i64,
    context_id: i64,
    enrollment_type: &str,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
    now: NaiveDateTime,
) -> Result<TermOverrideRow, sqlx::Error> {
    let existing: Option<(i64, Option<crate::civil_date::WideTime>, Option<crate::civil_date::WideTime>, Option<String>)> = sqlx::query_as(
        "SELECT id, start_at, end_at, stuck_sis_fields FROM enrollment_dates_overrides
         WHERE enrollment_term_id = $1 AND enrollment_type = $2
         ORDER BY id LIMIT 1",
    )
    .bind(term_id)
    .bind(enrollment_type)
    .fetch_optional(&mut *conn)
    .await?;
    // StickySisFields: a non-SIS save sticks each changed date field;
    // the column is written sorted.
    let (old_start, old_end, old_stuck) = existing.as_ref().map_or((None, None, None), |e| (e.1, e.2, e.3.clone()));
    let mut stuck: Vec<String> =
        old_stuck.unwrap_or_default().split(',').filter(|f| !f.is_empty()).map(str::to_string).collect();
    for (field, changed) in [("start_at", start_at != old_start), ("end_at", end_at != old_end)] {
        if changed && !stuck.iter().any(|f| f == field) {
            stuck.push(field.to_string());
        }
    }
    stuck.sort();
    let stuck = (!stuck.is_empty()).then(|| stuck.join(","));

    if let Some((oid, ..)) = existing {
        sqlx::query_as(&format!(
            "UPDATE enrollment_dates_overrides
             SET start_at = $2, end_at = $3, context_id = $4, context_type = 'Account',
                 root_account_id = $5, updated_at = $6, stuck_sis_fields = $7
             WHERE id = $1
             RETURNING {OVERRIDE_COLS}"
        ))
        .bind(oid)
        .bind(start_at)
        .bind(end_at)
        .bind(context_id)
        .bind(root_account_id)
        .bind(now)
        .bind(stuck)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(&format!(
            "INSERT INTO enrollment_dates_overrides
               (enrollment_term_id, enrollment_type, context_id, context_type,
                root_account_id, start_at, end_at, created_at, updated_at, stuck_sis_fields)
             VALUES ($1, $2, $3, 'Account', $4, $5, $6, $7, $7, $8)
             RETURNING {OVERRIDE_COLS}"
        ))
        .bind(term_id)
        .bind(enrollment_type)
        .bind(context_id)
        .bind(root_account_id)
        .bind(start_at)
        .bind(end_at)
        .bind(now)
        .bind(stuck)
        .fetch_one(conn)
        .await
    }
}

pub async fn soft_delete_term(
    conn: &mut PgConnection,
    id: i64,
    now: NaiveDateTime,
) -> Result<TermRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "UPDATE enrollment_terms SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1 RETURNING {TERM_COLS}"
    ))
    .bind(id)
    .bind(now)
    .fetch_one(conn)
    .await
}

// ---------------------------------------------------------------------------
// Temporary Enrollment Pairings
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct PairingRow {
    pub id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub created_by_id: Option<i64>,
    pub deleted_by_id: Option<i64>,
    pub ending_enrollment_state: Option<String>,
}

const PAIRING_COLS: &str = "id, root_account_id, workflow_state, created_at, updated_at,
    created_by_id, deleted_by_id, ending_enrollment_state";

pub async fn find_pairing(pool: &PgPool, root_account_id: i64, id: i64) -> Result<Option<PairingRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {PAIRING_COLS} FROM temporary_enrollment_pairings
         WHERE root_account_id = $1 AND id = $2"
    ))
    .bind(root_account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `workflow_state = "deleted"`, `deleted_by = user`, then `save`: a
/// no-op save writes nothing.
pub async fn soft_delete_pairing(pool: &PgPool, id: i64, deleted_by_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE temporary_enrollment_pairings SET workflow_state = 'deleted', deleted_by_id = $2, updated_at = $3
         WHERE id = $1 AND (workflow_state <> 'deleted' OR deleted_by_id IS DISTINCT FROM $2)",
    )
    .bind(scope.stored(id)?)
    .bind(scope.stored(deleted_by_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

pub async fn insert_pairing(
    conn: &mut PgConnection,
    root_account_id: i64,
    workflow_state: &str,
    created_by_id: i64,
    ending_enrollment_state: &str,
    now: NaiveDateTime,
) -> Result<PairingRow, sqlx::Error> {
    sqlx::query_as(&format!(
        "INSERT INTO temporary_enrollment_pairings
           (root_account_id, workflow_state, created_by_id, ending_enrollment_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         RETURNING {PAIRING_COLS}"
    ))
    .bind(root_account_id)
    .bind(workflow_state)
    .bind(created_by_id)
    .bind(ending_enrollment_state)
    .bind(now)
    .fetch_one(conn)
    .await
}

// ---------------------------------------------------------------------------
// Roles, Users & Enrollments
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct RoleRow {
    pub id: i64,
    pub name: String,
    pub base_role_type: String,
    pub account_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: String,
}

const ROLE_COLS: &str = "id, name, base_role_type, account_id, root_account_id, workflow_state";

pub async fn role_by_id(pool: &PgPool, id: i64) -> Result<Option<RoleRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {ROLE_COLS} FROM roles WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn built_in_role(
    pool: &PgPool,
    name: &str,
    root_account_id: i64,
) -> Result<Option<RoleRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ROLE_COLS} FROM roles
         WHERE workflow_state = 'built_in' AND name = $1 AND root_account_id = $2
         ORDER BY id ASC
         LIMIT 1"
    ))
    .bind(name)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

pub async fn custom_roles_by_name(
    pool: &PgPool,
    name: &str,
    account_ids: &[i64],
) -> Result<Vec<RoleRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ROLE_COLS} FROM roles
         WHERE workflow_state <> 'deleted' AND name = $1 AND account_id = ANY($2)"
    ))
    .bind(name)
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct UserRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub preferences: Option<String>,
}

pub async fn user_by_id(pool: &PgPool, id: i64) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, sortable_name, workflow_state, preferences FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn user_by_sis(pool: &PgPool, root_account_id: i64, sis: &str) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.sortable_name, u.workflow_state, u.preferences
         FROM users u
         JOIN pseudonyms p ON p.user_id = u.id
         WHERE p.account_id = $1 AND p.sis_user_id = $2 AND p.workflow_state <> 'deleted'
         ORDER BY p.id LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis)
    .fetch_optional(pool)
    .await
}

pub async fn user_by_login(pool: &PgPool, root_account_id: i64, login: &str) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.sortable_name, u.workflow_state, u.preferences
         FROM users u
         JOIN pseudonyms p ON p.user_id = u.id
         WHERE p.account_id = $1 AND LOWER(p.unique_id) = LOWER($2) AND p.workflow_state <> 'deleted'
         ORDER BY p.id LIMIT 1",
    )
    .bind(root_account_id)
    .bind(login)
    .fetch_optional(pool)
    .await
}

pub async fn user_by_integration(
    pool: &PgPool,
    root_account_id: i64,
    integration_id: &str,
) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.sortable_name, u.workflow_state, u.preferences
         FROM users u
         JOIN pseudonyms p ON p.user_id = u.id
         WHERE p.account_id = $1 AND p.integration_id = $2 AND p.workflow_state <> 'deleted'
         ORDER BY p.id LIMIT 1",
    )
    .bind(root_account_id)
    .bind(integration_id)
    .fetch_optional(pool)
    .await
}

pub async fn users_existing(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn user_associated_root_account_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT a.id
         FROM user_account_associations uaa
         JOIN accounts a ON a.id = uaa.account_id
         WHERE uaa.user_id = $1 AND a.parent_account_id IS NULL AND a.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// SisPseudonym.for(type: :implicit) also checks the user's home shard.
/// Pseudonym#works_for_account? accepts active logins in open-source Canvas.
pub async fn has_home_login(pool: &PgPool, user: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pseudonyms WHERE user_id = $1 AND workflow_state = 'active')")
        .bind(user).fetch_one(pool).await
}

/// Checks `User#can_be_enrolled_in_course?(course)` on single shard without trust links.
pub async fn user_has_pseudonym_in_account(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM pseudonyms
           WHERE user_id = $1 AND account_id = $2 AND workflow_state <> 'deleted'
         )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

pub async fn user_has_enrollment_in_course(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM enrollments
           WHERE user_id = $1 AND course_id = $2 AND workflow_state <> 'deleted'
         )",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub course_section_id: i64,
    pub root_account_id: i64,
    pub role_id: i64,
    pub associated_user_id: Option<i64>,
    pub self_enrolled: Option<bool>,
    pub limit_privileges_to_course_section: bool,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub completed_at: Option<NaiveDateTime>,
    pub sis_batch_id: Option<i64>,
    pub sis_pseudonym_id: Option<i64>,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub temporary_enrollment_pairing_id: Option<i64>,
}

const ENROLLMENT_COLS: &str = "id, user_id, course_id, type, workflow_state, course_section_id,
    root_account_id, role_id, associated_user_id, self_enrolled, limit_privileges_to_course_section,
    start_at, end_at, completed_at, sis_batch_id, sis_pseudonym_id,
    temporary_enrollment_source_user_id, temporary_enrollment_pairing_id";

/// An enrollment identified by a merge record may already be deleted.
pub async fn enrollment_for_restore(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLS} FROM enrollments WHERE course_id = $1 AND id = $2"
    ))
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn enrollment_in_course(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLS} FROM enrollments
         WHERE course_id = $1 AND id = $2 AND workflow_state <> 'deleted'"
    ))
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn enrollment_in_root_account(
    pool: &PgPool,
    root_account_id: i64,
    id: i64,
) -> Result<Option<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLS} FROM enrollments
         WHERE root_account_id = $1 AND id = $2"
    ))
    .bind(root_account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// One row from an enrollments index query, with its bookmark key `(type, sortable_name, id)`.
#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentKey {
    pub id: i64,
    pub user_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub sortable_name: Option<String>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
}

/// Temporary enrollment status sets for `user_ids`, optionally scoped to `account_id`.
/// Returns `(provider_ids, recipient_ids, can_provide_ids)`.
pub async fn temporary_enrollment_status_sets(
    pool: &PgPool,
    user_ids: &[i64],
    account_id: Option<i64>,
) -> Result<(Vec<i64>, Vec<i64>, Vec<i64>), sqlx::Error> {
    let provider_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.temporary_enrollment_source_user_id
         FROM enrollments e
         JOIN courses c ON c.id = e.course_id
         WHERE e.temporary_enrollment_source_user_id = ANY($1)
           AND e.workflow_state = 'active'
           AND c.workflow_state IN ('available', 'claimed', 'created')
           AND ($2::int8 IS NULL OR c.account_id = $2)",
    )
    .bind(user_ids)
    .bind(account_id)
    .fetch_all(pool)
    .await?;

    let recipient_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id
         FROM enrollments e
         JOIN courses c ON c.id = e.course_id
         WHERE e.user_id = ANY($1)
           AND e.temporary_enrollment_source_user_id IS NOT NULL
           AND e.workflow_state = 'active'
           AND c.workflow_state IN ('available', 'claimed', 'created')
           AND ($2::int8 IS NULL OR c.account_id = $2)",
    )
    .bind(user_ids)
    .bind(account_id)
    .fetch_all(pool)
    .await?;

    let can_provide_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id
         FROM enrollments e
         JOIN enrollment_states st ON st.enrollment_id = e.id
         JOIN courses c ON c.id = e.course_id
         WHERE e.user_id = ANY($1)
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted')
           AND st.state = 'active'
           AND ($2::int8 IS NULL OR c.account_id = $2)",
    )
    .bind(user_ids)
    .bind(account_id)
    .fetch_all(pool)
    .await?;

    Ok((provider_ids, recipient_ids, can_provide_ids))
}

/// Checks if user has ever been an observer in `course_id` (`Course#user_has_been_observer?`).
pub async fn user_has_been_observer(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM enrollments
           WHERE course_id = $1 AND user_id = $2
             AND type = 'ObserverEnrollment'
             AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Active or invited observed student ids for an observer in `course_id`.
pub async fn observed_student_ids(pool: &PgPool, course_id: i64, observer_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT associated_user_id
         FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type = 'ObserverEnrollment'
           AND workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(observer_id)
    .fetch_all(pool)
    .await
}

/// Resolve SIS filter lists to IDs in `domain_root_id`.
pub async fn section_ids_by_sis(pool: &PgPool, root_account_id: i64, sis_ids: &[String]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM course_sections WHERE root_account_id = $1 AND sis_source_id = ANY($2)",
    )
    .bind(root_account_id)
    .bind(sis_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_ids_by_sis_account(
    pool: &PgPool,
    root_account_id: i64,
    sis_account_ids: &[String],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT c.id FROM courses c
         JOIN accounts a ON a.id = c.account_id
         WHERE c.root_account_id = $1
           AND (a.id = $1 OR a.root_account_id = $1)
           AND a.sis_source_id = ANY($2)",
    )
    .bind(root_account_id)
    .bind(sis_account_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_ids_by_sis_course(
    pool: &PgPool,
    root_account_id: i64,
    sis_course_ids: &[String],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM courses WHERE root_account_id = $1 AND sis_source_id = ANY($2)",
    )
    .bind(root_account_id)
    .bind(sis_course_ids)
    .fetch_all(pool)
    .await
}

pub async fn pseudonym_ids_by_sis_user(
    pool: &PgPool,
    root_account_id: i64,
    sis_user_ids: &[String],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM pseudonyms WHERE account_id = $1 AND sis_user_id = ANY($2)",
    )
    .bind(root_account_id)
    .bind(sis_user_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_ids_by_sis_user(
    pool: &PgPool,
    root_account_id: i64,
    sis_user_ids: &[String],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM pseudonyms WHERE account_id = $1 AND sis_user_id = ANY($2)",
    )
    .bind(root_account_id)
    .bind(sis_user_ids)
    .fetch_all(pool)
    .await
}

pub async fn find_existing_enrollment(
    conn: &mut PgConnection,
    course_id: i64,
    section_id: i64,
    user_id: i64,
    kind: &str,
    role_id: i64,
    associated_user_id: Option<i64>,
) -> Result<Option<EnrollmentRow>, sqlx::Error> {
    let in_course_sec: Option<EnrollmentRow> = sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLS} FROM enrollments
         WHERE course_id = $1 AND course_section_id = $2 AND user_id = $3
           AND type = $4 AND role_id = $5
           AND associated_user_id IS NOT DISTINCT FROM $6
         ORDER BY id LIMIT 1"
    ))
    .bind(course_id)
    .bind(section_id)
    .bind(user_id)
    .bind(kind)
    .bind(role_id)
    .bind(associated_user_id)
    .fetch_optional(&mut *conn)
    .await?;
    if in_course_sec.is_some() {
        return Ok(in_course_sec);
    }
    sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLS} FROM enrollments
         WHERE course_section_id = $1 AND course_id <> $2 AND user_id = $3
           AND type = $4 AND role_id = $5
           AND associated_user_id IS NOT DISTINCT FROM $6
         ORDER BY id LIMIT 1"
    ))
    .bind(section_id)
    .bind(course_id)
    .bind(user_id)
    .bind(kind)
    .bind(role_id)
    .bind(associated_user_id)
    .fetch_optional(conn)
    .await
}

pub async fn observer_observing_self_loop(
    pool: &PgPool,
    course_id: i64,
    observer_id: i64,
    observed_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM enrollments
           WHERE course_id = $1 AND workflow_state <> 'deleted'
             AND type = 'ObserverEnrollment'
             AND user_id = $2 AND associated_user_id = $3
         )",
    )
    .bind(course_id)
    .bind(observed_id)
    .bind(observer_id)
    .fetch_one(pool)
    .await
}

pub async fn has_enrollment_write_side_effects(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT
           EXISTS (SELECT 1 FROM assignments WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted')
           OR EXISTS (SELECT 1 FROM user_observers WHERE user_id = $2 AND workflow_state <> 'deleted')
           OR EXISTS (SELECT 1 FROM web_conferences WHERE context_id = $1 AND context_type = 'Course')
           OR EXISTS (SELECT 1 FROM favorites WHERE user_id = $2 AND context_type = 'Course')
           OR EXISTS (SELECT 1 FROM appointment_group_contexts WHERE context_id = $1 AND context_type = 'Course')
           OR EXISTS (SELECT 1 FROM scores s JOIN enrollments e ON e.id = s.enrollment_id WHERE e.course_id = $1 AND e.user_id = $2)",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// The date and policy lookups precede the transaction. Registration
/// and user merge can then accept the invitation in their own transaction.
pub struct InvitationAcceptance {
    pub enrollment: EnrollmentRow,
    pub state: String,
    pub started_at: Option<crate::civil_date::WideTime>,
    pub valid_until: Option<crate::civil_date::WideTime>,
    pub conferences: Vec<i64>,
}

impl InvitationAcceptance {
    pub async fn apply(&self, conn: &mut PgConnection, now: NaiveDateTime) -> Result<(), sqlx::Error> {
        let e = &self.enrollment;
        update_enrollment_workflow_state(conn, e.id, "active", None, now).await?;
        upsert_enrollment_state(conn, e.id, e.root_account_id, &self.state, self.started_at, self.valid_until, false, now).await?;
        if canvas_core::id::GlobalId(e.user_id).shard() == 0 {
            touch_user(conn, e.user_id, now).await?;
        }
        if e.kind == "StudentEnrollment" {
            // Observer enrollments for invitations are normally already
            // active. Never restore an explicitly deleted link.
            let changed: Vec<(i64, i64)> = sqlx::query_as(
                "UPDATE enrollments o SET workflow_state = 'active', start_at = $4, end_at = $5, updated_at = $6
                 FROM user_observers u
                 WHERE u.user_id = $1 AND u.workflow_state = 'active' AND u.root_account_id = $2
                   AND o.associated_user_id = u.user_id AND o.user_id = u.observer_id
                   AND o.course_section_id = $3 AND o.type = 'ObserverEnrollment' AND o.workflow_state <> 'deleted'
                   AND (o.workflow_state <> 'active' OR o.start_at IS DISTINCT FROM $4 OR o.end_at IS DISTINCT FROM $5)
                 RETURNING o.id, o.user_id",
            )
            .bind(e.user_id).bind(e.root_account_id).bind(e.course_section_id)
            .bind(e.start_at).bind(e.end_at).bind(now)
            .fetch_all(&mut *conn).await?;
            for (id, user) in changed {
                upsert_enrollment_state(conn, id, e.root_account_id, &self.state, self.started_at, self.valid_until, false, now).await?;
                touch_user(conn, user, now).await?;
            }
        }
        // Passing the same course carries no favorite over from another
        // course. Only an accessible favorite can opt the user in.
        carry_over_and_auto_add_favorites(conn, &[e.user_id], e.course_id, e.course_id, e.root_account_id, now).await?;
        for &id in &self.conferences {
            crate::groups_collab_store::upsert_conference_participant(
                conn, id, e.user_id, "invitee", e.root_account_id, now,
            ).await?;
        }
        Ok(())
    }
}

pub struct NewEnrollment<'a> {
    pub user_id: i64,
    pub course_id: i64,
    pub kind: &'a str,
    pub uuid: &'a str,
    pub workflow_state: &'a str,
    pub course_section_id: i64,
    pub root_account_id: i64,
    pub role_id: i64,
    pub associated_user_id: Option<i64>,
    pub self_enrolled: Option<bool>,
    pub limit_privileges_to_course_section: bool,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub temporary_enrollment_pairing_id: Option<i64>,
}

/// A new enrollment; `StickySisFields` sticks the `are_sis_sticky :start_at,
/// :end_at` columns the insert sets (sorted).
pub async fn insert_enrollment(
    conn: &mut PgConnection,
    e: &NewEnrollment<'_>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    insert_row(conn, e, now).await
}

/// Switchman's save_shadow_record copies attributes with sharded keys
/// relative to the destination. Never refresh an existing shadow on enroll.
pub async fn ensure_user_shadow(
    pool: &PgPool,
    conn: &mut PgConnection,
    user: i64,
    stored: i64,
    target: i64,
) -> Result<(), sqlx::Error> {
    use canvas_core::id::GlobalId;
    if GlobalId(stored).shard() == 0 {
        return Ok(());
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1)")
        .bind(stored).fetch_one(&mut *conn).await?;
    if exists {
        return Ok(());
    }
    let source = crate::shards::ActiveShard::for_parent(pool, user).await?;
    let (attrs, otp, merged): (String, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT to_jsonb(u)::text, otp_communication_channel_id, merged_into_user_id
           FROM users u WHERE id = $1",
    ).bind(GlobalId(user).local()).fetch_one(&source.pool).await?;
    let target = if target == 0 { crate::default_shard_id(pool).await? } else { target };
    let key = |id| crate::shards::relative_to(id, GlobalId(stored).shard(), target);
    sqlx::query(
        "INSERT INTO users SELECT * FROM jsonb_populate_record(NULL::users,
             $1::jsonb || jsonb_build_object('id', $2::bigint, 'otp_communication_channel_id', $3::bigint,
                                            'merged_into_user_id', $4::bigint))
         ON CONFLICT (id) DO NOTHING",
    ).bind(attrs).bind(stored).bind(otp.map(key).transpose()?).bind(merged.map(key).transpose()?)
        .execute(conn).await?;
    Ok(())
}

pub async fn touch_home_user(pool: &PgPool, user: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user).await?;
    let local = scope.stored(user)?;
    touch_user(&mut scope.tx, local, now).await?;
    scope.tx.commit().await
}

/// Insert a course-owned row using IDs relative to the login shard.
/// The caller can write the state and associations in the same transaction.
/// Foreign users are copied before inserting the referencing row.
pub async fn insert_on_course(
    pool: &PgPool,
    e: &NewEnrollment<'_>,
    now: NaiveDateTime,
) -> Result<(sqlx::Transaction<'static, sqlx::Postgres>, i64), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, e.course_id).await?;
    let key = |id| scope.stored(id);
    let local = NewEnrollment {
        user_id: key(e.user_id)?,
        course_id: key(e.course_id)?,
        course_section_id: key(e.course_section_id)?,
        root_account_id: key(e.root_account_id)?,
        role_id: key(e.role_id)?,
        associated_user_id: e.associated_user_id.map(key).transpose()?,
        temporary_enrollment_source_user_id: e.temporary_enrollment_source_user_id.map(key).transpose()?,
        temporary_enrollment_pairing_id: e.temporary_enrollment_pairing_id.map(key).transpose()?,
        ..*e
    };
    ensure_user_shadow(pool, &mut scope.tx, e.user_id, local.user_id, canvas_core::id::GlobalId(e.course_id).shard()).await?;
    let id = insert_row(&mut scope.tx, &local, now).await?;
    let returned = scope.returned(id)?;
    Ok((scope.tx, returned))
}

async fn insert_row(
    conn: &mut PgConnection,
    e: &NewEnrollment<'_>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO enrollments
           (user_id, course_id, type, uuid, workflow_state, course_section_id, root_account_id,
            role_id, associated_user_id, self_enrolled, limit_privileges_to_course_section,
            start_at, end_at, temporary_enrollment_source_user_id, temporary_enrollment_pairing_id,
            created_at, updated_at, stuck_sis_fields)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $16,
                 NULLIF(concat_ws(',', CASE WHEN $13::timestamp IS NOT NULL THEN 'end_at' END,
                                       CASE WHEN $12::timestamp IS NOT NULL THEN 'start_at' END), ''))
         RETURNING id",
    )
    .bind(e.user_id)
    .bind(e.course_id)
    .bind(e.kind)
    .bind(e.uuid)
    .bind(e.workflow_state)
    .bind(e.course_section_id)
    .bind(e.root_account_id)
    .bind(e.role_id)
    .bind(e.associated_user_id)
    .bind(e.self_enrolled)
    .bind(e.limit_privileges_to_course_section)
    .bind(e.start_at)
    .bind(e.end_at)
    .bind(e.temporary_enrollment_source_user_id)
    .bind(e.temporary_enrollment_pairing_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_enrollment_reused(
    conn: &mut PgConnection,
    id: i64,
    course_id: i64,
    course_section_id: i64,
    workflow_state: &str,
    limit_privileges: bool,
    self_enrolled: Option<bool>,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
    temp_source: Option<i64>,
    temp_pairing: Option<i64>,
    clear_sis_batch: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE enrollments
         SET course_id = $2, course_section_id = $3, workflow_state = $4,
             limit_privileges_to_course_section = $5, self_enrolled = $6,
             start_at = $7, end_at = $8,
             temporary_enrollment_source_user_id = $9, temporary_enrollment_pairing_id = $10,
             sis_batch_id = CASE WHEN $11 THEN NULL ELSE sis_batch_id END,
             stuck_sis_fields = CASE WHEN start_at IS DISTINCT FROM $7 OR end_at IS DISTINCT FROM $8 THEN
                 array_to_string(ARRAY(
                     SELECT DISTINCT f COLLATE \"C\" FROM unnest(string_to_array(COALESCE(stuck_sis_fields, ''), ',') || ARRAY[
                         CASE WHEN end_at IS DISTINCT FROM $8 THEN 'end_at' END,
                         CASE WHEN start_at IS DISTINCT FROM $7 THEN 'start_at' END
                     ]) f WHERE f <> '' ORDER BY 1
                 ), ',') ELSE stuck_sis_fields END,
             updated_at = $12
         WHERE id = $1",
    )
    .bind(id)
    .bind(course_id)
    .bind(course_section_id)
    .bind(workflow_state)
    .bind(limit_privileges)
    .bind(self_enrolled)
    .bind(start_at)
    .bind(end_at)
    .bind(temp_source)
    .bind(temp_pairing)
    .bind(clear_sis_batch)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn update_enrollment_workflow_state(
    conn: &mut PgConnection,
    id: i64,
    workflow_state: &str,
    completed_at: Option<Option<NaiveDateTime>>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    match completed_at {
        Some(ca) => {
            sqlx::query(
                "UPDATE enrollments SET workflow_state = $2, completed_at = $3, updated_at = $4 WHERE id = $1",
            )
            .bind(id)
            .bind(workflow_state)
            .bind(ca)
            .bind(now)
            .execute(conn)
            .await
            .map(drop)
        }
        None => {
            sqlx::query("UPDATE enrollments SET workflow_state = $2, updated_at = $3 WHERE id = $1")
                .bind(id)
                .bind(workflow_state)
                .bind(now)
                .execute(conn)
                .await
                .map(drop)
        }
    }
}

pub async fn upsert_enrollment_state(
    conn: &mut PgConnection,
    enrollment_id: i64,
    root_account_id: i64,
    state: &str,
    state_started_at: Option<crate::civil_date::WideTime>,
    state_valid_until: Option<crate::civil_date::WideTime>,
    restricted_access: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO enrollment_states
           (enrollment_id, state, state_is_current, state_started_at, state_valid_until,
            restricted_access, access_is_current, lock_version, updated_at, root_account_id)
         VALUES ($1, $2, TRUE, $3, $4, $5, TRUE, 0, $6, $7)
         ON CONFLICT (enrollment_id) DO UPDATE
           SET state = EXCLUDED.state,
               state_is_current = TRUE,
               state_started_at = EXCLUDED.state_started_at,
               state_valid_until = EXCLUDED.state_valid_until,
               restricted_access = EXCLUDED.restricted_access,
               access_is_current = TRUE,
               lock_version = enrollment_states.lock_version + 1,
               updated_at = EXCLUDED.updated_at",
    )
    .bind(enrollment_id)
    .bind(state)
    .bind(state_started_at)
    .bind(state_valid_until)
    .bind(restricted_access)
    .bind(now)
    .bind(root_account_id)
    .execute(conn)
    .await
    .map(drop)
}

// write-safety: `user.touch`; Rails' rerun touches it again
/// `Enrollment.where(course_id:, user_id:).update_all(last_attended_at:)`.
pub async fn set_last_attended(pool: &PgPool, course_id: i64, user_id: i64, at: crate::civil_date::WideTime) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    sqlx::query("UPDATE enrollments SET last_attended_at = $3::text::timestamp WHERE course_id = $1 AND user_id = $2")
        .bind(course_id)
        .bind(user_id)
        .bind(at.pg_literal())
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

pub async fn touch_user(conn: &mut PgConnection, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(user_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn ensure_user_account_associations(
    conn: &mut PgConnection,
    user_id: i64,
    account_chain: &[i64],
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // `calculate_account_associations_from_accounts`: depth counts up from the leaf
    for (idx, &account_id) in account_chain.iter().enumerate() {
        let depth = idx as i32;
        sqlx::query(
            "INSERT INTO user_account_associations
               (user_id, account_id, depth, root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $5)
             ON CONFLICT (user_id, account_id) DO NOTHING",
        )
        .bind(user_id)
        .bind(account_id)
        .bind(depth)
        .bind(root_account_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub async fn delete_student_allocation_rules(
    conn: &mut PgConnection,
    user_id: i64,
    course_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE allocation_rules SET workflow_state = 'deleted'
         WHERE (assessor_id = $1 OR assessee_id = $1) AND course_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(course_id)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn soft_delete_enrollment_scores(
    conn: &mut PgConnection,
    enrollment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE scores SET workflow_state = 'deleted', updated_at = $2
         WHERE enrollment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(enrollment_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn touch_section_enrollments_and_users(
    conn: &mut PgConnection,
    section_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE enrollments SET updated_at = $2
         WHERE course_section_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(section_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE users SET updated_at = $2
         WHERE id IN (SELECT user_id FROM enrollments WHERE course_section_id = $1)",
    )
    .bind(section_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// Checks if crosslisting/uncrosslisting `section_id` between `old_course_id` and `new_course_id`
/// can run cleanly without heavy background jobs (overrides, visibilities, assignments, favorites,
/// cross-account associations, or enrollments needing SubmissionLifecycleManager).
pub async fn crosslist_has_side_effects(
    pool: &PgPool,
    section_id: i64,
    old_course_id: i64,
    new_course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT
           EXISTS (SELECT 1 FROM enrollments WHERE course_section_id = $1)
           OR EXISTS (SELECT 1 FROM assignment_overrides WHERE set_type = 'CourseSection' AND set_id = $1 AND workflow_state <> 'deleted')
           OR EXISTS (SELECT 1 FROM discussion_topic_section_visibilities WHERE course_section_id = $1 AND workflow_state <> 'deleted')
           OR EXISTS (SELECT 1 FROM assignments WHERE context_type = 'Course' AND context_id IN ($2, $3) AND workflow_state <> 'deleted')
           OR EXISTS (SELECT 1 FROM course_account_associations WHERE course_section_id = $1)
           OR (SELECT account_id FROM courses WHERE id = $2) <> (SELECT account_id FROM courses WHERE id = $3)",
    )
    .bind(section_id)
    .bind(old_course_id)
    .bind(new_course_id)
    .fetch_one(pool)
    .await
}

pub async fn move_section_to_course(
    conn: &mut PgConnection,
    section_id: i64,
    new_course_id: i64,
    new_root_account_id: i64,
    nonxlist_course_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<SectionRow, sqlx::Error> {
    let has_active: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM course_sections WHERE course_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(new_course_id)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query_as(&format!(
        "UPDATE course_sections
         SET course_id = $2, root_account_id = $3, nonxlist_course_id = $4,
             default_section = $5, updated_at = $6
         WHERE id = $1
         RETURNING {SECTION_COLS}"
    ))
    .bind(section_id)
    .bind(new_course_id)
    .bind(new_root_account_id)
    .bind(nonxlist_course_id)
    .bind(!has_active)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn restore_deleted_course_claimed(
    conn: &mut PgConnection,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses SET workflow_state = 'claimed', updated_at = $2
         WHERE id = $1 AND workflow_state = 'deleted'",
    )
    .bind(course_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// Filters for `enrollments_api#index` queries.
pub struct EnrollmentIndexFilter<'a> {
    pub role_ids: Option<&'a [i64]>,
    pub types: Option<&'a [String]>,
    pub workflow_states: Option<&'a [String]>,
    pub section_id: Option<i64>,
    pub sis_pseudonym_ids: Option<&'a [i64]>,
    pub sis_user_ids_resolved: Option<&'a [i64]>,
    pub sis_section_ids: Option<&'a [i64]>,
    pub sis_account_course_ids: Option<&'a [i64]>,
    pub sis_course_ids: Option<&'a [i64]>,
    pub enrollment_term_id: Option<i64>,
}

/// Optional bookmark cursor `(type, sortable_name, id)` for standard enrollment pagination.
pub struct EnrollmentBookmark<'a> {
    pub kind: &'a str,
    pub sortable_name: &'a str,
    pub id: i64,
}

/// Visibility mode for `Course#apply_enrollment_visibility`.
pub enum CourseEnrollmentVisibility<'a> {
    /// Full or limited visibility; `can_see_student_view` controls StudentViewEnrollment.
    All { can_see_student_view: bool },
    /// Section-restricted visibility (`:sections` or `:sections_limited`).
    Sections { section_ids: &'a [i64], can_see_student_view: bool },
    /// Restricted to specific user ids (`:restricted`).
    Restricted { user_ids: &'a [i64], can_see_student_view: bool },
    /// Observer branch: own enrollments in course UNION observed students' student_enrollments.
    Observer { observer_id: i64, observed_student_ids: &'a [i64] },
}

/// Default state filter when `params[:state]` is omitted on course/section index.
pub enum DefaultCourseState {
    /// `params[:state]` was given explicitly (handled by `filter.workflow_states`).
    Explicit,
    /// `all_active_or_pending` (admin): `workflow_state NOT IN ('rejected', 'completed', 'deleted')`
    AllActiveOrPending,
    /// `active_or_pending` (non-admin): `workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')`
    ActiveOrPending,
}

/// Query a page (`limit + 1` rows to detect `has_more`) of enrollments in a course/section.
pub async fn query_course_enrollments(
    pool: &PgPool,
    course_id: i64,
    vis: &CourseEnrollmentVisibility<'_>,
    default_state: DefaultCourseState,
    filter: &EnrollmentIndexFilter<'_>,
    bookmark: Option<&EnrollmentBookmark<'_>>,
    limit_plus_one: i64,
) -> Result<Vec<EnrollmentKey>, sqlx::Error> {
    let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
        "SELECT e.id, e.user_id, e.type, u.sortable_name, e.start_at, e.end_at
         FROM enrollments e
         JOIN users u ON u.id = e.user_id
         WHERE e.course_id = ",
    );
    qb.push_bind(course_id);

    match vis {
        CourseEnrollmentVisibility::All { can_see_student_view } => {
            if !can_see_student_view {
                qb.push(" AND e.type <> 'StudentViewEnrollment'");
            }
        }
        CourseEnrollmentVisibility::Sections { section_ids, can_see_student_view } => {
            if !can_see_student_view {
                qb.push(" AND e.type <> 'StudentViewEnrollment'");
            }
            qb.push(
                " AND (e.course_section_id = ANY(",
            );
            qb.push_bind(*section_ids);
            qb.push(
                ") OR (e.limit_privileges_to_course_section = FALSE AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')))",
            );
        }
        CourseEnrollmentVisibility::Restricted { user_ids, can_see_student_view } => {
            if !can_see_student_view {
                qb.push(" AND e.type <> 'StudentViewEnrollment'");
            }
            qb.push(" AND e.user_id = ANY(");
            qb.push_bind(*user_ids);
            qb.push(")");
        }
        CourseEnrollmentVisibility::Observer { observer_id, observed_student_ids } => {
            // Matches `@context.enrollments.where(user: @current_user)` UNION
            // `@context.student_enrollments.where(user_id: observed_student_ids)`
            qb.push(" AND ((e.workflow_state <> 'deleted' AND e.user_id = ");
            qb.push_bind(*observer_id);
            qb.push(
                ") OR (e.type = 'StudentEnrollment' AND e.workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive') AND e.user_id = ANY(",
            );
            qb.push_bind(*observed_student_ids);
            qb.push(")))");
        }
    }

    match default_state {
        DefaultCourseState::Explicit => {}
        DefaultCourseState::AllActiveOrPending => {
            qb.push(" AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted')");
        }
        DefaultCourseState::ActiveOrPending => {
            qb.push(" AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')");
        }
    }

    push_common_filters(&mut qb, filter, false);
    push_standard_bookmark(&mut qb, bookmark);

    qb.push(
        " ORDER BY e.type, (u.sortable_name COLLATE public.\"und-u-kn-true\"), e.id LIMIT ",
    );
    qb.push_bind(limit_plus_one);

    qb.build_query_as().fetch_all(pool).await
}

/// Mode for user enrollments index (`user_index_enrollments`).
pub enum UserEnrollmentMode<'a> {
    /// Self without `state` param: `current_and_invited` + `enrollment_states.state <> 'completed'`.
    SelfDefault,
    /// Self with explicit `state` param: `QueryBuilder` SQL + `enrollment_states.state = ANY(expanded)`.
    SelfWithStates { qb_sql: String, expanded_states: &'a [String] },
    /// Other user in a specific course.
    OtherInCourse { course_id: i64, default_active_or_invited: bool },
    /// Other user across approved root accounts.
    OtherAcrossAccounts { approved_root_accounts: &'a [i64], default_active_or_invited: bool },
}

pub async fn query_user_enrollments(
    pool: &PgPool,
    user_id: i64,
    course_id: Option<i64>,
    mode: &UserEnrollmentMode<'_>,
    filter: &EnrollmentIndexFilter<'_>,
    bookmark: Option<&EnrollmentBookmark<'_>>,
    limit_plus_one: i64,
) -> Result<Vec<EnrollmentKey>, sqlx::Error> {
    let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
        "SELECT e.id, e.user_id, e.type, u.sortable_name, e.start_at, e.end_at
         FROM enrollments e
         JOIN users u ON u.id = e.user_id
         JOIN courses c ON c.id = e.course_id",
    );

    let needs_es = matches!(mode, UserEnrollmentMode::SelfDefault | UserEnrollmentMode::SelfWithStates { .. });
    if needs_es {
        qb.push(" JOIN enrollment_states es ON es.enrollment_id = e.id");
    }

    qb.push(" WHERE e.user_id = ");
    qb.push_bind(user_id);
    // `user.enrollments` association always excludes deleted enrollments.
    // OSS `User#associated_shards` is `[Shard.default]`.
    qb.push(" AND e.workflow_state <> 'deleted' AND e.id < 10000000000000");

    if let Some(cid) = course_id {
        qb.push(" AND e.course_id = ");
        qb.push_bind(cid);
    }

    match mode {
        UserEnrollmentMode::SelfDefault => {
            // `current_and_invited` QueryBuilder SQL + `enrollment_states.state <> 'completed'`
            qb.push(
                " AND ((e.workflow_state = 'active' AND (c.workflow_state = 'available' \
                 OR c.workflow_state IN ('created', 'claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))) \
                 OR (e.workflow_state = 'invited' AND (c.workflow_state = 'available' \
                 OR c.workflow_state <> 'deleted' AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))) \
                 AND es.state <> 'completed'",
            );
            push_common_filters(&mut qb, filter, true);
        }
        UserEnrollmentMode::SelfWithStates { qb_sql, expanded_states } => {
            if !qb_sql.is_empty() {
                qb.push(" AND (");
                qb.push(qb_sql);
                qb.push(")");
            }
            qb.push(" AND es.state = ANY(");
            qb.push_bind(*expanded_states);
            qb.push(")");
            push_common_filters(&mut qb, filter, true);
        }
        UserEnrollmentMode::OtherInCourse { course_id: cid, default_active_or_invited } => {
            qb.push(" AND e.course_id = ");
            qb.push_bind(*cid);
            if *default_active_or_invited {
                qb.push(" AND e.workflow_state IN ('active', 'invited')");
            }
            push_common_filters(&mut qb, filter, false);
        }
        UserEnrollmentMode::OtherAcrossAccounts { approved_root_accounts, default_active_or_invited } => {
            qb.push(" AND e.root_account_id = ANY(");
            qb.push_bind(*approved_root_accounts);
            qb.push(")");
            if *default_active_or_invited {
                qb.push(" AND e.workflow_state IN ('active', 'invited')");
            }
            push_common_filters(&mut qb, filter, false);
        }
    }

    if let Some(term_id) = filter.enrollment_term_id {
        qb.push(" AND c.enrollment_term_id = ");
        qb.push_bind(term_id);
    }

    push_standard_bookmark(&mut qb, bookmark);

    qb.push(
        " ORDER BY e.type, (u.sortable_name COLLATE public.\"und-u-kn-true\"), e.id LIMIT ",
    );
    qb.push_bind(limit_plus_one);

    qb.build_query_as().fetch_all(pool).await
}

fn push_common_filters<'a>(
    qb: &mut sqlx::QueryBuilder<'a, sqlx::Postgres>,
    f: &EnrollmentIndexFilter<'a>,
    skip_workflow_state: bool,
) {
    if let Some(role_ids) = f.role_ids {
        qb.push(" AND e.role_id = ANY(");
        qb.push_bind(role_ids);
        qb.push(")");
    } else if let Some(types) = f.types {
        qb.push(" AND e.type = ANY(");
        qb.push_bind(types);
        qb.push(")");
    }
    if !skip_workflow_state {
        if let Some(states) = f.workflow_states {
            qb.push(" AND e.workflow_state = ANY(");
            qb.push_bind(states);
            qb.push(")");
        }
    }
    if let Some(sec_id) = f.section_id {
        qb.push(" AND e.course_section_id = ");
        qb.push_bind(sec_id);
    }
    if let Some(pids) = f.sis_pseudonym_ids {
        qb.push(" AND e.sis_pseudonym_id = ANY(");
        qb.push_bind(pids);
        qb.push(")");
    }
    if let Some(uids) = f.sis_user_ids_resolved {
        qb.push(" AND e.user_id = ANY(");
        qb.push_bind(uids);
        qb.push(")");
    }
    if let Some(sids) = f.sis_section_ids {
        qb.push(" AND e.course_section_id = ANY(");
        qb.push_bind(sids);
        qb.push(")");
    }
    if let Some(cids) = f.sis_account_course_ids {
        qb.push(" AND e.course_id = ANY(");
        qb.push_bind(cids);
        qb.push(")");
    }
    if let Some(cids) = f.sis_course_ids {
        qb.push(" AND e.course_id = ANY(");
        qb.push_bind(cids);
        qb.push(")");
    }
}

fn push_standard_bookmark<'a>(
    qb: &mut sqlx::QueryBuilder<'a, sqlx::Postgres>,
    bookmark: Option<&EnrollmentBookmark<'a>>,
) {
    if let Some(bm) = bookmark {
        qb.push(" AND (e.type > ");
        qb.push_bind(bm.kind);
        qb.push(" OR (e.type = ");
        qb.push_bind(bm.kind);
        qb.push(" AND (u.sortable_name COLLATE public.\"und-u-kn-true\") > (");
        qb.push_bind(bm.sortable_name);
        qb.push(" COLLATE public.\"und-u-kn-true\")) OR (e.type = ");
        qb.push_bind(bm.kind);
        qb.push(" AND u.sortable_name = ");
        qb.push_bind(bm.sortable_name);
        qb.push(" AND e.id > ");
        qb.push_bind(bm.id);
        qb.push("))");
    }
}

/// Creates a course's default section (`Course#default_section`) when none exists.
pub async fn create_default_section(
    pool: &PgPool,
    course: &CourseRow,
    now: NaiveDateTime,
) -> Result<SectionRow, sqlx::Error> {
    let name = course.name.as_deref().unwrap_or("");
    let mut tx = pool.begin().await?;
    // a save outside SIS sticks `course_id` and `name`
    let inserted: Option<SectionRow> = sqlx::query_as(&format!(
        "INSERT INTO course_sections
            (course_id, root_account_id, name, default_section, workflow_state, stuck_sis_fields, created_at, updated_at)
         VALUES ($1, $2, $3, TRUE, 'active', 'course_id,name', $4, $4)
         ON CONFLICT DO NOTHING
         RETURNING {SECTION_COLS}"
    ))
    .bind(course.id)
    .bind(course.root_account_id)
    .bind(name)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(sec) = inserted {
        // `update_account_associations_if_changed`: the section joins the course's account chain
        let chain = account_chain_ids(pool, course.account_id).await?;
        let depths: Vec<(i64, i32)> = chain.iter().enumerate().map(|(i, &a)| (a, i as i32)).collect();
        sync_section_account_associations(&mut tx, sec.id, course.id, course.root_account_id, &depths, now).await?;
        tx.commit().await?;
        return Ok(sec);
    }
    tx.commit().await?;
    default_section(pool, course.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

/// Active sections for a course ordered by id (for self-enrollment open section fallback).
pub async fn active_sections_for_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SectionRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLS} FROM course_sections
         WHERE course_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC"
    ))
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Checks `GradingPeriod.for(course).find_by(id: gp_id)` exists.
pub async fn grading_period_valid_for_course(
    pool: &PgPool,
    course_id: i64,
    term_id: i64,
    gp_id: i64,
) -> Result<bool, sqlx::Error> {
    let has_course_gp: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM grading_periods gp
           JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
           WHERE gpg.course_id = $1 AND gp.workflow_state <> 'deleted' AND gpg.workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if has_course_gp {
        sqlx::query_scalar(
            "SELECT EXISTS(
               SELECT 1 FROM grading_periods gp
               JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
               WHERE gpg.course_id = $1 AND gp.id = $2
                 AND gp.workflow_state <> 'deleted' AND gpg.workflow_state <> 'deleted'
             )",
        )
        .bind(course_id)
        .bind(gp_id)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS(
               SELECT 1 FROM grading_periods gp
               JOIN enrollment_terms et ON et.grading_period_group_id = gp.grading_period_group_id
               WHERE et.id = $1 AND gp.id = $2 AND gp.workflow_state <> 'deleted'
             )",
        )
        .bind(term_id)
        .bind(gp_id)
        .fetch_one(pool)
        .await
    }
}

/// Checks `GradingPeriod.for(course).find_by(id: gp_id)` for any active course of `user_id`.
pub async fn grading_period_valid_for_user(
    pool: &PgPool,
    user_id: i64,
    gp_id: i64,
) -> Result<bool, sqlx::Error> {
    let courses: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT DISTINCT c.id, c.enrollment_term_id
         FROM courses c
         JOIN enrollments e ON e.course_id = c.id
         WHERE e.user_id = $1 AND e.workflow_state <> 'deleted' AND c.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    for (cid, tid) in courses {
        if grading_period_valid_for_course(pool, cid, tid, gp_id).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Scores for `enrollment_ids` in a specific `grading_period_id`.
pub async fn grading_period_scores(
    pool: &PgPool,
    enrollment_ids: &[i64],
    grading_period_id: i64,
) -> Result<Vec<crate::serializer_rows::Score>, sqlx::Error> {
    if enrollment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT enrollment_id, current_score::float8, final_score::float8,
                unposted_current_score::float8, unposted_final_score::float8,
                override_score::float8, current_points::float8, unposted_current_points::float8
         FROM scores
         WHERE enrollment_id = ANY($1) AND grading_period_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(enrollment_ids)
    .bind(grading_period_id)
    .fetch_all(pool)
    .await
}

/// `enrollment_states` rows (`enrollment_id`, `state`, `state_valid_until`) for
/// `Enrollment#temporary_enrollment_display_state`.
pub async fn enrollment_states_for_display(
    pool: &PgPool,
    enrollment_ids: &[i64],
) -> Result<Vec<(i64, String, Option<crate::civil_date::WideTime>)>, sqlx::Error> {
    if enrollment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT enrollment_id, state, state_valid_until
         FROM enrollment_states
         WHERE enrollment_id = ANY($1)",
    )
    .bind(enrollment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct TempEnrollmentCandidate {
    pub id: i64,
    pub user_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub sortable_name: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub course_account_id: i64,
}

/// Queries temporary enrollments for a recipient (`as_recipient = true`) or provider
/// (`as_recipient = false`), optionally filtered by `enrollment_states.state` and common filters,
/// ordered by `(e.type, e.start_at, e.end_at, e.id)`.
pub async fn query_temporary_enrollments(
    pool: &PgPool,
    target_user_id: i64,
    as_recipient: bool,
    expanded_states: Option<&[String]>,
    filter: &EnrollmentIndexFilter<'_>,
    numeric: bool,
) -> Result<Vec<TempEnrollmentCandidate>, sqlx::Error> {
    let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
        "SELECT e.id, e.user_id, e.type, u.sortable_name, e.start_at, e.end_at,
                c.account_id AS course_account_id
         FROM enrollments e
         JOIN users u ON u.id = e.user_id
         JOIN courses c ON c.id = e.course_id",
    );
    if expanded_states.is_some() {
        qb.push(" JOIN enrollment_states es ON es.enrollment_id = e.id");
    }
    qb.push(" WHERE e.workflow_state = 'active' AND c.workflow_state IN ('available', 'claimed', 'created')");
    if as_recipient {
        qb.push(" AND e.user_id = ");
        qb.push_bind(target_user_id);
        qb.push(" AND e.temporary_enrollment_source_user_id IS NOT NULL");
    } else {
        qb.push(" AND e.temporary_enrollment_source_user_id = ");
        qb.push_bind(target_user_id);
    }
    if let Some(st) = expanded_states {
        qb.push(" AND es.state = ANY(");
        qb.push_bind(st);
        qb.push(")");
    }
    push_common_filters(&mut qb, filter, true);
    if let Some(term_id) = filter.enrollment_term_id {
        qb.push(" AND c.enrollment_term_id = ");
        qb.push_bind(term_id);
    }
    if numeric {
        qb.push(" ORDER BY e.type, (u.sortable_name COLLATE public.\"und-u-kn-true\"), e.id");
    } else {
        qb.push(" ORDER BY e.type ASC, e.start_at ASC, e.end_at ASC, e.id ASC");
    }
    qb.build_query_as().fetch_all(pool).await
}

/// `Account#self_enrollment_course_for(code)`.
pub async fn self_enrollment_course_by_code(
    pool: &PgPool,
    root_account_id: i64,
    code: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM courses
         WHERE root_account_id = $1 AND self_enrollment_code = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(root_account_id)
    .bind(code)
    .fetch_optional(pool)
    .await
}

/// Settings YAML from `account_id` up through its parent accounts (child first).
pub async fn account_settings_chain(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id, settings, 0 AS depth
           FROM accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.parent_account_id, a.settings, c.depth + 1
           FROM accounts a JOIN chain c ON a.id = c.parent_account_id
         )
         SELECT settings FROM chain ORDER BY depth ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// `Course#self_enrolled_students.size`.
pub async fn count_self_enrolled_students(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM enrollments
         WHERE course_id = $1
           AND type = 'StudentEnrollment'
           AND workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')
           AND self_enrolled = TRUE",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `Course#user_is_student?(user, include_future: true)`.
pub async fn user_is_student_in_course_including_future(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM enrollments
           WHERE course_id = $1 AND user_id = $2
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND workflow_state IN ('active', 'invited', 'creation_pending')
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Counts for `SectionsController#show` HTML view:
/// `(active, completed, pending, student)` among non-deleted, non-fake enrollments.
pub async fn section_show_enrollment_counts(
    pool: &PgPool,
    section_id: i64,
) -> Result<(i64, i64, i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT
           COUNT(*) FILTER (WHERE workflow_state = 'active') AS active_cnt,
           COUNT(*) FILTER (WHERE workflow_state = 'completed') AS completed_cnt,
           COUNT(*) FILTER (WHERE workflow_state IN ('invited', 'pending')) AS pending_cnt,
           COUNT(*) FILTER (WHERE type = 'StudentEnrollment') AS student_cnt
         FROM enrollments
         WHERE course_section_id = $1
           AND workflow_state <> 'deleted'
           AND type <> 'StudentViewEnrollment'",
    )
    .bind(section_id)
    .fetch_one(pool)
    .await
}

/// Accepted group memberships for `user_ids` in active groups of `course_id`,
/// ordered by `groups.id ASC`.
pub async fn course_user_group_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT gm.user_id, gm.group_id
         FROM group_memberships gm
         INNER JOIN groups g ON g.id = gm.group_id
         WHERE g.context_type = 'Course' AND g.context_id = $1
           AND g.workflow_state <> 'deleted'
           AND gm.workflow_state = 'accepted'
           AND gm.user_id = ANY($2)
         ORDER BY g.id ASC",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active enrollment terms for `TermsApiController#index` HTML view,
/// ordered by `COALESCE(start_at, created_at) DESC, id ASC`.
pub async fn list_active_terms_for_html(
    pool: &PgPool,
    root_account_id: i64,
    term_name: Option<&str>,
) -> Result<Vec<TermRow>, sqlx::Error> {
    if let Some(name) = term_name {
        let pat = format!("%{name}%");
        sqlx::query_as(&format!(
            "SELECT {TERM_COLS} FROM enrollment_terms
             WHERE root_account_id = $1 AND workflow_state = 'active' AND name ILIKE $2
             ORDER BY COALESCE(start_at, created_at) DESC, id ASC"
        ))
        .bind(root_account_id)
        .bind(pat)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(&format!(
            "SELECT {TERM_COLS} FROM enrollment_terms
             WHERE root_account_id = $1 AND workflow_state = 'active'
             ORDER BY COALESCE(start_at, created_at) DESC, id ASC"
        ))
        .bind(root_account_id)
        .fetch_all(pool)
        .await
    }
}

/// Active `grading_period_groups` `(id, title)` for displaying on `terms_api#index` HTML.
pub async fn active_grading_period_group_titles(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, title FROM grading_period_groups
         WHERE id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Non-ended student enrollment IDs `(course_id, user_id, enrollment_id)` for observed users
/// (`Course#student_enrollments.not_ended` used by `observed_users` include).
pub async fn observed_student_enrollment_ids(
    pool: &PgPool,
    course_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() || user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT course_id, user_id, id
         FROM enrollments
         WHERE course_id = ANY($1)
           AND user_id = ANY($2)
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state NOT IN ('deleted', 'rejected', 'completed')
         ORDER BY id ASC",
    )
    .bind(course_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SectionEnrollmentForRecalc {
    pub id: i64,
    pub user_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub temporary_enrollment_pairing_id: Option<i64>,
    pub current_state: Option<String>,
}

pub async fn section_enrollments_for_recalc(
    conn: &mut PgConnection,
    section_id: i64,
) -> Result<Vec<SectionEnrollmentForRecalc>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.root_account_id, e.workflow_state, e.type,
                e.start_at, e.end_at, e.temporary_enrollment_pairing_id,
                es.state AS current_state
         FROM enrollments e
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_section_id = $1
         ORDER BY e.id ASC",
    )
    .bind(section_id)
    .fetch_all(conn)
    .await
}

pub async fn delete_section_overrides_and_visibilities(
    conn: &mut PgConnection,
    section_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assignment_overrides
         SET workflow_state = 'deleted', updated_at = $2
         WHERE set_type = 'CourseSection' AND set_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(section_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE discussion_topic_section_visibilities
         SET workflow_state = 'deleted', updated_at = $2
         WHERE course_section_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(section_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn move_section_enrollments(
    conn: &mut PgConnection,
    section_id: i64,
    new_course_id: i64,
    new_root_account_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE enrollments
         SET course_id = $2, root_account_id = $3
         WHERE course_section_id = $1",
    )
    .bind(section_id)
    .bind(new_course_id)
    .bind(new_root_account_id)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn carry_over_and_auto_add_favorites(
    conn: &mut PgConnection,
    user_ids: &[i64],
    old_course_id: i64,
    new_course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO favorites (user_id, context_id, context_type, root_account_id, created_at, updated_at)
         SELECT DISTINCT f.user_id, $3, 'Course', $4, $5, $5
         FROM favorites f
         WHERE f.user_id = ANY($1)
           AND f.context_type = 'Course'
           AND (
             f.context_id = $2
             OR EXISTS (
               SELECT 1 FROM enrollments e
               JOIN enrollment_states es ON es.enrollment_id = e.id
               WHERE e.user_id = f.user_id
                 AND e.course_id = f.context_id
                 AND e.workflow_state IN ('active', 'invited')
                 AND es.state IN ('active', 'invited', 'pending_active', 'pending_invited')
             )
           )
         ON CONFLICT (user_id, context_id, context_type) DO NOTHING",
    )
    .bind(user_ids)
    .bind(old_course_id)
    .bind(new_course_id)
    .bind(root_account_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn touch_course_assignments(
    conn: &mut PgConnection,
    old_course_id: i64,
    new_course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assignments
         SET updated_at = $3
         WHERE context_type = 'Course' AND context_id IN ($1, $2)",
    )
    .bind(old_course_id)
    .bind(new_course_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn sync_section_account_associations(
    conn: &mut PgConnection,
    section_id: i64,
    target_course_id: i64,
    target_root_account_id: i64,
    account_depths: &[(i64, i32)],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM course_account_associations
         WHERE course_section_id = $1",
    )
    .bind(section_id)
    .execute(&mut *conn)
    .await?;
    for &(account_id, depth) in account_depths {
        sqlx::query(
            "INSERT INTO course_account_associations
               (course_id, account_id, depth, course_section_id, root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $6)
             ON CONFLICT (course_id, course_section_id, account_id) DO UPDATE
               SET depth = EXCLUDED.depth, updated_at = EXCLUDED.updated_at",
        )
        .bind(target_course_id)
        .bind(account_id)
        .bind(depth)
        .bind(section_id)
        .bind(target_root_account_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}


/// Whether any notification an enrollment's broadcast policy dispatches exists
/// (`BroadcastPolicy` skips a dispatch whose `Notification` is missing).
pub async fn enrollment_notifications_exist(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM notifications WHERE name IN
           ('Enrollment Invitation', 'Enrollment Registration', 'Enrollment Notification', 'Enrollment Accepted'))",
    )
    .fetch_one(pool)
    .await
}

/// `term.courses` (any state): id, settings and
/// `restrict_enrollments_to_course_dates`.
pub async fn term_courses(
    pool: &PgPool,
    term_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, settings, restrict_enrollments_to_course_dates FROM courses
         WHERE enrollment_term_id = $1 ORDER BY id",
    )
    .bind(term_id)
    .fetch_all(pool)
    .await
}

/// `term.courses.touch_all`.
pub async fn touch_term_courses(pool: &PgPool, term_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, term_id).await?;
    sqlx::query("UPDATE courses SET updated_at = $2 WHERE enrollment_term_id = $1")
        .bind(scope.stored(term_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

#[derive(Clone, Debug, FromRow)]
pub struct PassbackStatusRow {
    pub id: i64,
    pub course_id: i64,
    pub course_section_id: Option<i64>,
    pub status: String,
    pub message: String,
    pub grades_posted_at: Option<NaiveDateTime>,
}

/// `section.sis_post_grades_statuses.last`.
pub async fn section_passback_status(
    pool: &PgPool,
    section_id: i64,
) -> Result<Option<PassbackStatusRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, course_section_id, status, message, grades_posted_at
         FROM sis_post_grades_statuses
         WHERE course_section_id = $1
         ORDER BY id DESC LIMIT 1",
    )
    .bind(section_id)
    .fetch_optional(pool)
    .await
}

/// `Account#default_enrollment_term`: finds or creates the active "Default Term".
// write-safety: lazy find-or-create; Rails' rerun finds the created Default Term
pub async fn ensure_default_term_id(
    pool: &PgPool,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = default_term_id(pool, root_account_id).await? {
        return Ok(id);
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO enrollment_terms (root_account_id, name, workflow_state, created_at, updated_at)
         VALUES ($1, 'Default Term', 'active', $2, $2)
         RETURNING id",
    )
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    let id = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(id)
}

// ---------------------------------------------------------------------------
// Enrollment save callbacks (`routes/enrollments/callbacks.rs`)
// ---------------------------------------------------------------------------

/// `enrollment.observers`: `user.linked_observers.active.linked_through_root_account(root_account)`
/// (`trusted_account_ids` is site admin's id for any other root account).
pub async fn linked_observer_ids(
    pool: &PgPool,
    student_id: i64,
    root_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM user_observers l JOIN users u ON u.id = l.observer_id
         WHERE l.user_id = $1 AND l.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted'
           AND (l.root_account_id IS NULL OR l.root_account_id = ANY($2))
         ORDER BY u.id",
    )
    .bind(student_id)
    .bind(root_ids)
    .fetch_all(pool)
    .await
}

/// `linked_enrollment_for(observer)`: the observer's enrollment for the
/// student in the section, any state, by id.
pub async fn linked_observer_enrollment(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    section_id: i64,
) -> Result<Option<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLS} FROM enrollments
         WHERE user_id = $1 AND type = 'ObserverEnrollment' AND associated_user_id = $2 AND course_section_id = $3
         ORDER BY id LIMIT 1"
    ))
    .bind(observer_id)
    .bind(student_id)
    .bind(section_id)
    .fetch_optional(pool)
    .await
}

/// `Enrollment#update_from(other)` on a linked observer enrollment: the
/// student's course, section, root account, dates and state; the batch only
/// when the row had one. A changed date sticks (`are_sis_sticky`).
#[allow(clippy::too_many_arguments)]
pub async fn update_linked_from(
    conn: &mut PgConnection,
    id: i64,
    course_id: i64,
    section_id: i64,
    root_account_id: i64,
    workflow_state: &str,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
    sis_batch_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE enrollments
         SET course_id = $2, course_section_id = $3, root_account_id = $4, workflow_state = $5,
             start_at = $6, end_at = $7, sis_batch_id = CASE WHEN sis_batch_id IS NOT NULL THEN $8 END,
             stuck_sis_fields = CASE WHEN start_at IS DISTINCT FROM $6 OR end_at IS DISTINCT FROM $7 THEN
                 array_to_string(ARRAY(
                     SELECT DISTINCT f COLLATE \"C\" FROM unnest(string_to_array(COALESCE(stuck_sis_fields, ''), ',') || ARRAY[
                         CASE WHEN end_at IS DISTINCT FROM $7 THEN 'end_at' END,
                         CASE WHEN start_at IS DISTINCT FROM $6 THEN 'start_at' END
                     ]) f WHERE f <> '' ORDER BY 1
                 ), ',') ELSE stuck_sis_fields END,
             updated_at = $9
         WHERE id = $1",
    )
    .bind(id)
    .bind(course_id)
    .bind(section_id)
    .bind(root_account_id)
    .bind(workflow_state)
    .bind(start_at)
    .bind(end_at)
    .bind(sis_batch_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `course.current_enrollments.where(user_id:).exists?`
pub async fn user_has_current_enrollment(conn: &mut PgConnection, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(conn)
    .await
}

/// `Enrollment#cancel_future_appointments`' update:
/// `course.appointment_participants.active.current.for_context_codes(user.asset_string)`
/// (`update_all`, no timestamps).
pub async fn cancel_future_appointments(
    conn: &mut PgConnection,
    course_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calendar_events SET workflow_state = 'deleted'
         WHERE effective_context_code = $1 AND workflow_state = 'locked' AND parent_calendar_event_id IS NOT NULL
           AND workflow_state <> 'deleted' AND end_at >= $3 AND context_code = $2",
    )
    .bind(format!("course_{course_id}"))
    .bind(format!("user_{user_id}"))
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `Enrollment#add_to_favorites`: the course becomes a favorite only while
/// the user has a current or invited enrollment in some favorite course.
pub async fn add_to_favorites(pool: &PgPool, user_id: i64, course_id: i64, root_account_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "WITH added AS (INSERT INTO favorites (user_id, context_id, context_type, root_account_id, created_at, updated_at)
         SELECT $1, $2, 'Course', $3, $4, $4
         WHERE EXISTS (
           SELECT 1 FROM enrollments JOIN courses ON courses.id = enrollments.course_id
           WHERE enrollments.user_id = $1
             AND enrollments.course_id IN (SELECT context_id FROM favorites WHERE user_id = $1 AND context_type = 'Course')
             AND ((enrollments.workflow_state = 'active' AND (courses.workflow_state = 'available' OR courses.workflow_state IN ('created', 'claimed') AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))
               OR (enrollments.workflow_state = 'invited' AND (courses.workflow_state = 'available' OR courses.workflow_state <> 'deleted' AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))))
         )
         ON CONFLICT (user_id, context_id, context_type) DO NOTHING RETURNING user_id)
         UPDATE users SET updated_at = $4 WHERE id IN (SELECT user_id FROM added)",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// `Enrollment.active.where(user_id:, course_id:).exists?` (`active` is
/// every state but deleted).
pub async fn other_active_enrollment_exists(pool: &PgPool, course_id: i64, user_id: i64, except: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments
                         WHERE course_id = $1 AND user_id = $2 AND id <> $3 AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(except)
    .fetch_one(pool)
    .await
}

/// `update_assignment_overrides_if_needed` on delete: the user's override
/// students for the course's assignments (any state), by id.
pub async fn course_override_students_for_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_override_id, s.workflow_state FROM assignment_override_students s
         WHERE s.user_id = $2 AND s.assignment_id IN
           (SELECT id FROM assignments WHERE context_type = 'Course' AND context_id = $1)
         ORDER BY s.id",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `remove_user_as_final_grader?` and its assignments.
pub async fn final_grader_assignment_ids(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments WHERE context_type = 'Course' AND context_id = $1 AND final_grader_id = $2 ORDER BY id",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `other_enrollments_of_type(types).exists?`: the user's other enrollments
/// of the types in the course, any state but deleted.
pub async fn other_enrollment_of_types_exists(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    enrollment_id: i64,
    types: &[&str],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2 AND id <> $3
           AND type = ANY($4) AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(enrollment_id)
    .bind(types)
    .fetch_one(pool)
    .await
}

/// `audit_groups_for_deleted_enrollments`: the user's memberships (not
/// deleted) in the course's groups, by group id, with the group kind and
/// whether its category restricts self signup.
pub async fn course_group_memberships_for_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, i64, bool, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT m.id, g.id, COALESCE(g.non_collaborative, FALSE), COALESCE(c.self_signup = 'restricted', FALSE)
         FROM group_memberships m JOIN groups g ON g.id = m.group_id
         LEFT JOIN group_categories c ON c.id = g.group_category_id
         WHERE m.user_id = $2 AND m.workflow_state <> 'deleted' AND g.context_type = 'Course' AND g.context_id = $1
         ORDER BY g.id, m.id",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `other_section_enrollment_exists?`: another of the user's
/// `course.student_enrollments` (not rejected, completed, deleted or inactive).
pub async fn other_section_enrollment_exists(pool: &PgPool, course_id: i64, user_id: i64, enrollment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2 AND id <> $3
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(enrollment_id)
    .fetch_one(pool)
    .await
}

/// The group's members besides the user (`group.users.where.not(id:)`), and
/// whether every member has an active student enrollment in the section
/// (`section.common_to_users?(group.users)`).
pub async fn group_section_commonality(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
    section_id: i64,
) -> Result<(bool, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM group_memberships m JOIN users u ON u.id = m.user_id
                   WHERE m.group_id = $1 AND m.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted' AND m.user_id <> $2),
           NOT EXISTS (SELECT 1 FROM group_memberships m JOIN users u ON u.id = m.user_id
                   WHERE m.group_id = $1 AND m.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted'
                     AND NOT EXISTS (SELECT 1 FROM enrollments e WHERE e.course_section_id = $3 AND e.user_id = m.user_id
                                     AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                                     AND e.workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')))",
    )
    .bind(group_id)
    .bind(user_id)
    .bind(section_id)
    .fetch_one(pool)
    .await
}

/// `AssignmentOverride#destroy_if_empty_set` after the user's override
/// student goes: an ADHOC override with no other active student, as its
/// assignment id.
pub async fn adhoc_override_left_empty(pool: &PgPool, override_id: i64, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT o.assignment_id FROM assignment_overrides o
         WHERE o.id = $1 AND o.set_type = 'ADHOC' AND o.workflow_state = 'active' AND o.assignment_id IS NOT NULL
           AND NOT EXISTS (
             SELECT 1 FROM assignment_override_students s
             WHERE s.assignment_override_id = o.id AND s.workflow_state <> 'deleted' AND s.user_id <> $2)",
    )
    .bind(override_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// `SubmissionLifecycleManager.recompute(assignment)`'s inputs: whether the
/// assignment is active, its `only_visible_to_overrides`, and whether it has
/// any submission.
pub async fn override_destroy_recompute_inputs(pool: &PgPool, assignment_id: i64) -> Result<(bool, bool, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT a.workflow_state <> 'deleted', COALESCE(a.only_visible_to_overrides, FALSE),
                EXISTS (SELECT 1 FROM submissions s WHERE s.assignment_id = a.id AND s.workflow_state <> 'deleted')
         FROM assignments a WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
    .map(|r| r.unwrap_or((false, false, false)))
}

/// `remove_user_as_final_grader_immediately`'s `update!(final_grader_id: nil)`
/// on one assignment, with the after_save touches of its group and course.
pub async fn clear_final_grader(pool: &PgPool, assignment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row: Option<(Option<i64>, i64)> = sqlx::query_as(
        "UPDATE assignments SET final_grader_id = NULL, updated_at = $2 WHERE id = $1
         RETURNING assignment_group_id, context_id",
    )
    .bind(assignment_id)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((group, course)) = row {
        if let Some(g) = group {
            sqlx::query("UPDATE assignment_groups SET updated_at = $2 WHERE id = $1").bind(g).bind(now).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1").bind(course).bind(now).execute(&mut *tx).await?;
    }
    tx.commit().await
}

/// `copy_scores_from_existing_enrollment` when `need_to_copy_scores?`: the
/// active scores of the first other enrollment of the same type (not
/// deleted) that has any, duplicated onto `e` (`dup` resets timestamps).
pub async fn copy_scores_from_other_enrollment(conn: &mut PgConnection, e: &EnrollmentRow, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let source: Option<i64> = sqlx::query_scalar(
        "SELECT e.id FROM enrollments e
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.type = $3 AND e.id <> $4 AND e.workflow_state <> 'deleted'
           AND EXISTS (SELECT 1 FROM scores s WHERE s.enrollment_id = e.id AND s.workflow_state = 'active')
         ORDER BY e.id LIMIT 1",
    )
    .bind(e.course_id)
    .bind(e.user_id)
    .bind(&e.kind)
    .bind(e.id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(source) = source else { return Ok(()) };
    sqlx::query("DELETE FROM scores WHERE enrollment_id = $1").bind(e.id).execute(&mut *conn).await?;
    sqlx::query(
        "INSERT INTO scores (enrollment_id, grading_period_id, workflow_state, current_score, final_score,
           created_at, updated_at, assignment_group_id, course_score, unposted_current_score, unposted_final_score,
           current_points, unposted_current_points, final_points, unposted_final_points, override_score,
           root_account_id, custom_grade_status_id)
         SELECT $2, grading_period_id, workflow_state, current_score, final_score, $3, $3, assignment_group_id,
           course_score, unposted_current_score, unposted_final_score, current_points, unposted_current_points,
           final_points, unposted_final_points, override_score, $4, custom_grade_status_id
         FROM scores WHERE enrollment_id = $1 AND workflow_state = 'active' ORDER BY id",
    )
    .bind(source)
    .bind(e.id)
    .bind(now)
    .bind(e.root_account_id)
    .execute(&mut *conn)
    .await
    .map(drop)
}

/// Soft deletes one `assignment_override_students` row.
pub async fn soft_delete_override_student(conn: &mut PgConnection, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// Marks one enrollment's state stale (`EnrollmentState#state_invalidated!`).
pub async fn invalidate_enrollment_state(conn: &mut PgConnection, enrollment_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE enrollment_states SET lock_version = COALESCE(lock_version, 0) + 1, state_is_current = FALSE
         WHERE enrollment_id = $1",
    )
    .bind(enrollment_id)
    .execute(conn)
    .await
    .map(drop)
}

/// `StudentEnrollment#republish_course_pace_if_needed`'s pace: the section's
/// last published pace, else the student's, else the course's primary one.
pub async fn student_pace_id(pool: &PgPool, course_id: i64, section_id: i64, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM course_paces
          WHERE course_id = $1 AND workflow_state = 'active' AND published_at IS NOT NULL
            AND (course_section_id = $2 OR user_id = $3 OR (course_section_id IS NULL AND user_id IS NULL))
          ORDER BY CASE WHEN course_section_id = $2 THEN 0 WHEN user_id = $3 THEN 1 ELSE 2 END,
                   CASE WHEN course_section_id = $2 THEN -id ELSE id END
          LIMIT 1",
    )
    .bind(course_id)
    .bind(section_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `StudentEnrollment#republish_base_pace_if_needed`'s pace: the last
/// published pace of a section the student still has an enrollment in,
/// else the course's primary one.
pub async fn base_pace_id(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM course_paces
          WHERE course_id = $1 AND workflow_state = 'active' AND published_at IS NOT NULL
            AND (course_section_id IN (SELECT course_section_id FROM enrollments
                                        WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted')
                 OR (course_section_id IS NULL AND user_id IS NULL))
          ORDER BY (course_section_id IS NULL), CASE WHEN course_section_id IS NULL THEN id ELSE -id END
          LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `StudentEnrollment#evaluate_modules`: `mark_as_outdated!` on the user's
/// progressions in the course's modules (`update_all`, which bumps the lock).
pub async fn mark_course_progressions_outdated(pool: &PgPool, course_id: i64, user_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "UPDATE context_module_progressions
            SET current = FALSE, lock_version = COALESCE(lock_version, 0) + 1
          WHERE user_id = $2
            AND context_module_id IN (SELECT id FROM context_modules WHERE context_type = 'Course' AND context_id = $1)",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// Whether the term's courses hold a live temporary enrollment, whose
/// recalculated state can end it (`calculate_state_based_on_dates`).
pub async fn term_has_temporary_enrollments(pool: &PgPool, term_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments e JOIN courses c ON c.id = e.course_id
                         WHERE c.enrollment_term_id = $1 AND e.temporary_enrollment_pairing_id IS NOT NULL
                           AND e.workflow_state NOT IN ('deleted', 'completed', 'inactive', 'rejected'))",
    )
    .bind(term_id)
    .fetch_one(pool)
    .await
}

/// `@current_user.save` of a user whose serialized `preferences` was never
/// written: the save writes the empty hash.
pub async fn save_user_default_preferences(pool: &PgPool, user_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET preferences = E'--- {}\\n' WHERE id = $1 AND preferences IS NULL")
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `StudentEnrollment#restore_submissions_and_scores_now`: a deleted
/// student enrollment restored as completed gets back its deleted
/// submissions (state inferred as `SubmissionLifecycleManager` does) and its
/// deleted course, assignment group and grading period scores. Both are
/// `update_all`s: no `updated_at`.
pub async fn restore_submissions_and_scores(
    conn: &mut PgConnection,
    course_id: i64,
    user_id: i64,
    enrollment_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE submissions s SET workflow_state = CASE
           WHEN s.submission_type = 'online_quiz' AND s.quiz_submission_id IS NOT NULL AND EXISTS (
             SELECT 1 FROM quiz_submissions qs WHERE qs.id = s.quiz_submission_id AND qs.workflow_state = 'pending_review'
           ) THEN 'pending_review'
           WHEN s.grade IS NOT NULL OR s.excused IS TRUE THEN 'graded'
           WHEN s.submission_type = 'online_quiz' AND s.quiz_submission_id IS NOT NULL THEN 'pending_review'
           WHEN s.submission_type IS NOT NULL AND s.submitted_at IS NOT NULL THEN 'submitted'
           ELSE 'unsubmitted' END
         FROM assignments a
         WHERE a.id = s.assignment_id AND a.context_id = $1 AND a.workflow_state <> 'deleted'
           AND s.user_id = $2 AND s.workflow_state = 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    // `GradingPeriod.for(course)`: the course's own active periods, else its term's
    sqlx::query(
        "WITH own AS (
           SELECT gp.id FROM grading_periods gp
           JOIN grading_period_groups g ON g.id = gp.grading_period_group_id
           WHERE g.course_id = $1 AND gp.workflow_state = 'active'
         ), periods AS (
           SELECT id FROM own
           UNION ALL
           SELECT gp.id FROM grading_periods gp
           JOIN enrollment_terms t ON t.grading_period_group_id = gp.grading_period_group_id
           JOIN courses c ON c.enrollment_term_id = t.id
           WHERE c.id = $1 AND gp.workflow_state = 'active' AND NOT EXISTS (SELECT 1 FROM own)
         )
         UPDATE scores SET workflow_state = 'active'
         WHERE enrollment_id = $2 AND workflow_state = 'deleted'
           AND (course_score
             OR assignment_group_id IN (
               SELECT id FROM assignment_groups
               WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted')
             OR grading_period_id IN (SELECT id FROM periods))",
    )
    .bind(course_id)
    .bind(enrollment_id)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn enrollment_state_matches(
    tx: &mut PgConnection,
    enrollment_id: i64,
    es_state: &str,
    es_start: Option<crate::civil_date::WideTime>,
    es_until: Option<crate::civil_date::WideTime>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollment_states WHERE enrollment_id=$1
             AND state=$2 AND state_started_at IS NOT DISTINCT FROM $3
             AND state_valid_until IS NOT DISTINCT FROM $4 AND state_is_current
             AND access_is_current AND NOT restricted_access)",
    )
    .bind(enrollment_id)
    .bind(es_state)
    .bind(es_start)
    .bind(es_until)
    .fetch_one(&mut *tx)
    .await
}
