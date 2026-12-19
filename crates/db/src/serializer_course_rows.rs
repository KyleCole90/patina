//! The columns `course_json` and `account_json` (`lib/api/v1/{course,account}.rb`)
//! read beyond `serializer_rows`, loaded by id in one query per table.

use canvas_core::yaml::{self, Value as Yaml};
use chrono::{Duration, NaiveDate, NaiveDateTime};
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct Course {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub created_at: NaiveDateTime,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub conclude_at: Option<crate::civil_date::WideTime>,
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

/// Extra attributes in CourseJson's `only:` list. Keep the requested
/// names as data and limit the projection to the serializer's allowlist.
pub async fn included_attributes(
    pool: &PgPool,
    ids: &[i64],
    keys: &[&str],
) -> Result<Vec<(i64, String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, a.key, a.value::text
         FROM courses c
         CROSS JOIN LATERAL jsonb_each(to_jsonb(c)) a
         WHERE c.id = ANY($1) AND a.key = ANY($2)",
    )
    .bind(ids)
    .bind(keys)
    .fetch_all(pool)
    .await
}

/// Enrollment#inactive? uses the effective enrollment date state.
pub async fn all_inactive(pool: &PgPool, enrollments: &[i64]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (
           SELECT 1 FROM enrollments e LEFT JOIN enrollment_states s ON s.enrollment_id = e.id
           WHERE e.id = ANY($1) AND NOT COALESCE(s.restricted_access, false)
             AND COALESCE(s.state, e.workflow_state) <> 'inactive'
         )",
    )
    .bind(enrollments)
    .fetch_one(pool)
    .await
}

pub async fn courses(pool: &PgPool, ids: &[i64]) -> Result<Vec<Course>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, course_code, created_at, start_at, conclude_at, default_view, enrollment_term_id,
                is_public, uuid, license, grade_passback_setting, sis_batch_id, syllabus_body,
                public_description, group_weighting_scheme, storage_quota, homeroom_course, locale,
                time_zone, template, restrict_enrollments_to_course_dates,
                allow_wiki_comments, open_enrollment, self_enrollment
         FROM courses WHERE id = ANY($1)",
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
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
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
                EXISTS (SELECT 1 FROM enrollment_dates_overrides o WHERE o.enrollment_term_id = t.id)
                  AS has_overrides
         FROM enrollment_terms t WHERE t.id = ANY($1)",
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
                (SELECT count(*) FROM courses c WHERE c.account_id = a.id AND c.workflow_state <> 'deleted')
                  AS course_count,
                (SELECT count(*) FROM accounts s WHERE s.parent_account_id = a.id AND s.workflow_state <> 'deleted')
                  AS sub_account_count
         FROM accounts a WHERE a.id = ANY($1)",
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
         FROM enrollments e JOIN users u ON u.id = e.user_id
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
        "SELECT course_id, count(DISTINCT user_id) FROM enrollments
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
        "SELECT course_template_id, id, name FROM accounts
         WHERE course_template_id = ANY($1) ORDER BY id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// The courses with an active blueprint template (`is_master_course?`).
/// Rails runs `where(course_id:)` on `Shard.current`, the login shard, so a
/// remote course's own template doesn't count.
pub async fn blueprints(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM master_courses_master_templates
         WHERE course_id = ANY($1) AND workflow_state = 'active' AND id < $2",
    )
    .bind(course_ids)
    .bind(canvas_core::id::IDS_PER_SHARD)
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
         FROM master_courses_master_templates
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
    sqlx::query_as("SELECT course_id, id FROM course_sections WHERE course_id = ANY($1) ORDER BY id")
        .bind(course_ids)
        .fetch_all(pool)
        .await
}

/// Courses with a course-level grading period group.
pub async fn courses_with_grading_period_groups(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM grading_period_groups
         WHERE course_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Whether the user has any course nickname (`get_preference(:course_nicknames)`).
pub async fn has_course_nicknames(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_preference_values WHERE user_id = $1 AND key = 'course_nicknames')
             OR EXISTS (SELECT 1 FROM users WHERE id = $1 AND preferences LIKE '%course_nicknames%')",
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
         FROM courses c
         JOIN enrollment_terms t ON t.id = c.enrollment_term_id
         JOIN grading_period_groups g ON g.workflow_state = 'active'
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
        "SELECT id, grading_period_group_id, title, start_date, end_date FROM grading_periods
         WHERE grading_period_group_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct TermGradingPeriod {
    pub id: i64,
    pub grading_period_group_id: i64,
    pub title: Option<String>,
    pub start_date: NaiveDateTime,
    pub end_date: NaiveDateTime,
    pub workflow_state: String,
}

/// All grading periods for `group_ids` (`group.grading_periods`), for `include[]=grading_periods`.
pub async fn all_grading_periods(pool: &PgPool, group_ids: &[i64]) -> Result<Vec<TermGradingPeriod>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, grading_period_group_id, title, start_date, end_date, workflow_state
         FROM grading_periods
         WHERE grading_period_group_id = ANY($1)
         ORDER BY id",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AccessibilityCourseStatistic {
    pub id: i64,
    pub course_id: i64,
    pub active_issue_count: Option<i32>,
    pub resolved_issue_count: Option<i32>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// `course.accessibility_course_statistic` per course.
pub async fn accessibility_course_statistics(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<AccessibilityCourseStatistic>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, course_id, active_issue_count, resolved_issue_count, workflow_state,
                created_at, updated_at
         FROM accessibility_course_statistics
         WHERE course_id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `Attachment.get_quota(course)[:quota_used]` bytes per course.
pub async fn storage_quota_used_bytes(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT context_id,
                SUM(COALESCE(CASE WHEN size < 512 THEN 512 ELSE size END, 0))::bigint
         FROM attachments
         WHERE context_type = 'Course'
           AND context_id = ANY($1)
           AND file_state = 'available'
           AND root_attachment_id IS NULL
         GROUP BY context_id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug)]
pub struct SyllabusVersionRow {
    pub course_id: i64,
    pub number: i32,
    pub syllabus_body: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: Option<NaiveDateTime>,
    pub updated_at_raw: Option<String>,
    pub user_id: Option<i64>,
}

fn yaml_time_to_naive_utc(t: yaml::Time) -> Option<NaiveDateTime> {
    let dt = NaiveDate::from_ymd_opt(t.year, u32::from(t.month), u32::from(t.day))?
        .and_hms_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec))?;
    Some(if t.utc || t.utc_offset == 0 {
        dt
    } else {
        dt - Duration::seconds(i64::from(t.utc_offset))
    })
}

fn extract_yaml_field<'a>(pairs: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    pairs.iter().find_map(|(k, v)| match k {
        Yaml::Str(s) | Yaml::Symbol(s) if s == key => Some(v),
        _ => None,
    })
}

/// Latest 5 `course.versions` per course (`syllabus_versions_json`).
pub async fn syllabus_versions(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<SyllabusVersionRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let raw: Vec<(i64, i32, Option<String>, NaiveDateTime)> = sqlx::query_as(
        "SELECT versionable_id, number, yaml, created_at
         FROM (
           SELECT versionable_id, number, yaml, created_at,
                  ROW_NUMBER() OVER (PARTITION BY versionable_id ORDER BY number DESC) AS rn
           FROM versions
           WHERE versionable_type = 'Course' AND versionable_id = ANY($1)
         ) t
         WHERE rn <= 5
         ORDER BY versionable_id, number DESC",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(raw.len());
    for (course_id, number, yaml_str, created_at) in raw {
        let mut syllabus_body = None;
        let mut updated_at = None;
        let mut updated_at_raw = None;
        let mut user_id = None;
        if let Some(y) = yaml_str.as_deref() {
            if let Ok(val) = yaml::decode(y) {
                let pairs = match &val {
                    Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => Some(p.as_slice()),
                    _ => None,
                };
                if let Some(pairs) = pairs {
                    if let Some(Yaml::Str(s)) = extract_yaml_field(pairs, "syllabus_body") {
                        syllabus_body = Some(s.clone());
                    }
                    if let Some(Yaml::Int(uid)) = extract_yaml_field(pairs, "user_id") {
                        user_id = Some(*uid);
                    }
                    if let Some(u) = extract_yaml_field(pairs, "updated_at") {
                        match u {
                            Yaml::Time(t) | Yaml::DateTime(t) => {
                                updated_at = yaml_time_to_naive_utc(*t);
                            }
                            Yaml::Object { class, ivars }
                                if class == "ActiveSupport::TimeWithZone" =>
                            {
                                if let Some(Yaml::Time(t) | Yaml::DateTime(t)) =
                                    extract_yaml_field(ivars, "utc")
                                {
                                    updated_at = yaml_time_to_naive_utc(*t);
                                }
                            }
                            Yaml::Str(s) => {
                                updated_at_raw = Some(s.clone());
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        out.push(SyllabusVersionRow {
            course_id,
            number,
            syllabus_body,
            created_at,
            updated_at,
            updated_at_raw,
            user_id,
        });
    }
    Ok(out)
}

/// `(id, name)` for `syllabus_versions_json`'s `edited_by`.
pub async fn user_names(pool: &PgPool, user_ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM users WHERE id = ANY($1)")
        .bind(user_ids)
        .fetch_all(pool)
        .await
}

/// `user.course_nickname(course)` for each of `course_ids`, from
/// `user_preference_values` (`sub_key` is JSON, so a course id is its digits).
/// `None` when the user's preferences hold an inline (legacy) nickname hash.
pub async fn course_nicknames(pool: &PgPool, user_id: i64, course_ids: &[i64]) -> Result<Option<Vec<(i64, String)>>, sqlx::Error> {
    let prefs: Option<String> = sqlx::query_scalar("SELECT preferences FROM users WHERE id = $1").bind(user_id).fetch_optional(pool).await?.flatten();
    if prefs.as_deref().is_some_and(|p| p.contains("course_nicknames") && !p.contains(":course_nicknames: :external")) {
        return Ok(None);
    }
    let keys: Vec<String> = course_ids.iter().map(i64::to_string).collect();
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT sub_key, value FROM user_preference_values
         WHERE user_id = $1 AND key = 'course_nicknames' AND sub_key = ANY($2)",
    )
    .bind(user_id)
    .bind(&keys)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for (k, v) in rows {
        let Ok(id) = k.parse::<i64>() else { continue };
        // `value` is YAML (`--- nickname`)
        let Some(v) = v else { continue };
        let name = canvas_core::yaml::decode(&v).ok().and_then(|y| y.as_str().map(str::to_string)).unwrap_or(v);
        if !name.is_empty() {
            out.push((id, name));
        }
    }
    Ok(Some(out))
}

/// `EnrollmentTerm#enrollment_dates_overrides` of `term_ids`:
/// `(term, enrollment_type, start_at, end_at)` in id order.
pub async fn term_date_overrides(
    pool: &PgPool,
    term_ids: &[i64],
) -> Result<Vec<(i64, String, Option<crate::civil_date::WideTime>, Option<crate::civil_date::WideTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollment_term_id, enrollment_type, start_at, end_at FROM enrollment_dates_overrides
         WHERE enrollment_term_id = ANY($1) ORDER BY id",
    )
    .bind(term_ids)
    .fetch_all(pool)
    .await
}
