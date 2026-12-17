//! Database queries and mutations for the `courses` route group
//! (`CoursesController`, `TabsController`, `ContextController`,
//! `SyllabusApiController`, `CourseTagConversionController`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool};

use crate::auditors;

// ============================================================================
// Course rows
// ============================================================================

/// Keys of `Course.licenses`, checked when a course is saved.
pub const VALID_LICENSES: &[&str] = &[
    "private",
    "cc_by_nc_nd",
    "cc_by_nc_sa",
    "cc_by_nc",
    "cc_by_nd",
    "cc_by_sa",
    "cc_by",
    "public_domain",
];

/// Full course row for settings, show, update, destroy, tabs, and progress.
#[derive(Clone, Debug, FromRow)]
pub struct CourseFull {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub workflow_state: String,
    pub grading_standard_id: Option<i64>,
    pub grade_passback_setting: Option<String>,
    pub allow_student_forum_attachments: Option<bool>,
    pub allow_student_organized_groups: Option<bool>,
    pub allow_student_wiki_edits: Option<bool>,
    pub allow_wiki_comments: Option<bool>,
    pub show_announcements_on_home_page: Option<bool>,
    pub home_page_announcement_limit: Option<i32>,
    pub homeroom_course: bool,
    pub sync_enrollments_from_homeroom: bool,
    pub homeroom_course_id: Option<i64>,
    pub horizon_course: bool,
    pub career_learning_library_only: bool,
    pub template: bool,
    pub is_public: Option<bool>,
    pub open_enrollment: Option<bool>,
    pub self_enrollment: Option<bool>,
    pub self_enrollment_code: Option<String>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub conclude_at: Option<crate::civil_date::WideTime>,
    pub default_view: Option<String>,
    pub syllabus_body: Option<String>,
    pub public_description: Option<String>,
    pub turnitin_comments: Option<String>,
    pub license: Option<String>,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub storage_quota: Option<i64>,
    pub group_weighting_scheme: Option<String>,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub integration_id: Option<String>,
    pub indexed: Option<bool>,
    pub tab_configuration: Option<String>,
    pub settings: Option<String>,
    pub uuid: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub wiki_id: Option<i64>,
    pub default_wiki_editing_roles: Option<String>,
    pub stuck_sis_fields: Option<String>,
    pub show_public_context_messages: Option<bool>,
}

const COURSE_FULL_COLS: &str = "
    id, name, course_code, account_id, root_account_id, enrollment_term_id,
    workflow_state, grading_standard_id, grade_passback_setting,
    allow_student_forum_attachments, allow_student_organized_groups,
    allow_student_wiki_edits, allow_wiki_comments,
    show_announcements_on_home_page, home_page_announcement_limit,
    homeroom_course, sync_enrollments_from_homeroom, homeroom_course_id,
    horizon_course, template, is_public, open_enrollment, self_enrollment,
    self_enrollment_code,
    restrict_enrollments_to_course_dates, start_at, conclude_at,
    default_view, syllabus_body, public_description, turnitin_comments, license, locale,
    time_zone, storage_quota, group_weighting_scheme, sis_source_id,
    sis_batch_id, integration_id, indexed, tab_configuration, settings,
    uuid, created_at, updated_at, wiki_id, default_wiki_editing_roles,
    stuck_sis_fields, career_learning_library_only, show_public_context_messages
";

pub async fn course_by_id(pool: &PgPool, id: i64) -> Result<Option<CourseFull>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COURSE_FULL_COLS} FROM courses WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn course_in_account(
    pool: &PgPool,
    account_id: i64,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM course_account_associations
            WHERE account_id = $1 AND course_id = $2
        )",
    )
    .bind(account_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Account chain & grading standards
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AccountChainRow {
    pub id: i64,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub name: Option<String>,
    pub workflow_state: String,
    pub settings: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub default_storage_quota: Option<i64>,
    pub default_time_zone: Option<String>,
    pub default_locale: Option<String>,
    pub allow_sis_import: bool,
    pub course_template_id: Option<i64>,
}

/// Account chain starting at `account_id`, walking `parent_account_id` up to root.
pub async fn account_chain(pool: &PgPool, account_id: i64) -> Result<Vec<AccountChainRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain AS (
            SELECT id, parent_account_id, root_account_id, name, workflow_state,
                   settings, grading_standard_id, default_storage_quota,
                   default_time_zone, default_locale, allow_sis_import, course_template_id, 0 AS depth
            FROM accounts WHERE id = $1
            UNION ALL
            SELECT a.id, a.parent_account_id, a.root_account_id, a.name, a.workflow_state,
                   a.settings, a.grading_standard_id, a.default_storage_quota,
                   a.default_time_zone, a.default_locale, a.allow_sis_import, a.course_template_id, c.depth + 1
            FROM accounts a
            JOIN chain c ON a.id = c.parent_account_id
            WHERE c.depth < 32
        )
        SELECT id, parent_account_id, root_account_id, name, workflow_state,
               settings, grading_standard_id, default_storage_quota,
               default_time_zone, default_locale, allow_sis_import, course_template_id
        FROM chain
        ORDER BY depth ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn grading_standard_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM grading_standards WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn grading_standard_for_course_exists(
    pool: &PgPool,
    id: i64,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM grading_standards
            WHERE id = $1 AND workflow_state = 'active'
              AND (
                (context_type = 'Course' AND context_id = $2)
                OR (context_type = 'Account' AND context_id = ANY($3))
              )
        )",
    )
    .bind(id)
    .bind(course_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

pub async fn default_enrollment_term_id(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM enrollment_terms
         WHERE root_account_id = $1 AND sis_source_id IS NULL
         ORDER BY id ASC LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

pub async fn enrollment_term_in_root(
    pool: &PgPool,
    root_account_id: i64,
    term_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollment_terms
            WHERE id = $1 AND root_account_id = $2 AND workflow_state <> 'deleted'
        )",
    )
    .bind(term_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Courses for user (`courses#index`, `courses#user_index`, `courses#show`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserCourseEnrollment {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub root_account_id: i64,
    pub course_section_id: i64,
    pub role_id: i64,
    pub role_name: String,
    pub kind: String,
    pub workflow_state: String,
    pub associated_user_id: Option<i64>,
    pub state_based_on_date: Option<String>,
    pub restricted_access: Option<bool>,
    pub course_workflow_state: String,
    pub course_account_id: i64,
    pub course_name: Option<String>,
    pub course_homeroom: bool,
    pub course_settings: Option<String>,
}

/// `Course#current_enrollments.where(user_id:)` for `courses#show`.
/// `(type, enrollment_states.state, restricted_access)` per enrollment, for
/// `participating_instructor?`.
pub async fn enrollment_participation(
    pool: &PgPool,
    enrollment_ids: &[i64],
) -> Result<Vec<(String, Option<String>, Option<bool>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.type, es.state, es.restricted_access FROM enrollments e
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.id = ANY($1) ORDER BY e.id",
    )
    .bind(enrollment_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_current_enrollments_for_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.type, e.associated_user_id
         FROM enrollments e
         JOIN courses c ON c.id = e.course_id
         WHERE e.course_id = $1 AND e.user_id = $2
           AND (
             (e.workflow_state = 'active' AND (c.workflow_state = 'available' OR (c.workflow_state IN ('created', 'claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))))
             OR (e.workflow_state = 'invited' AND (c.workflow_state = 'available' OR (c.workflow_state <> 'deleted' AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))))
           )
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// First enrollment row's `type` for `courses#show` `log_asset_access`.
pub async fn first_course_enrollment_type(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT type FROM enrollments
         WHERE course_id = $1 AND user_id = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `ObserverEnrollment.observed_enrollments_for_courses(course, user)`.
pub async fn observed_enrollments_in_course(
    pool: &PgPool,
    course_id: i64,
    associated_user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if associated_user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT e.id FROM enrollments e
         WHERE e.course_id = $1
           AND e.user_id = ANY($2)
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state IN ('active', 'invited', 'completed')
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .bind(associated_user_ids)
    .fetch_all(pool)
    .await
}

/// All non-deleted enrollments for a user, with course, role, and `enrollment_states`.
pub async fn user_all_course_enrollments(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<UserCourseEnrollment>, sqlx::Error> {
    user_course_enrollments(pool, user_id, false).await
}

/// User#cached_currentish_enrollments appends invited enrollments for
/// temporary users on the viewer's verified email channels.
pub async fn user_course_enrollments(
    pool: &PgPool,
    user_id: i64,
    temporary: bool,
) -> Result<Vec<UserCourseEnrollment>, sqlx::Error> {
    let predicate = if temporary {
        format!("e.id IN (SELECT id FROM ({}) invitations)", crate::dashboard_rows::TEMPORARY_INVITATIONS)
    } else {
        "e.user_id = $1".to_owned()
    };
    sqlx::query_as(&format!(
        "SELECT e.id, e.course_id, e.user_id, e.root_account_id, e.course_section_id,
                e.role_id, r.name AS role_name, e.type AS kind, e.workflow_state,
                e.associated_user_id,
                es.state AS state_based_on_date, es.restricted_access,
                c.workflow_state AS course_workflow_state, c.account_id AS course_account_id,
                c.name AS course_name, c.homeroom_course AS course_homeroom,
                c.settings AS course_settings
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         JOIN public.roles r ON r.id = e.role_id
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE {predicate}
         ORDER BY e.id ASC"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Check if user has temporary invitations (rare; fallback if true).
pub async fn user_has_temporary_invitations(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.communication_channels cc
            JOIN public.communication_channels cc2 ON cc2.path = cc.path AND cc2.path_type = 'email' AND cc2.user_id <> cc.user_id
            JOIN public.users u ON u.id = cc2.user_id AND u.workflow_state = 'creation_pending'
            JOIN public.enrollments e ON e.user_id = u.id AND e.workflow_state = 'invited'
            WHERE cc.user_id = $1 AND cc.path_type = 'email' AND cc.workflow_state = 'active'
        )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn master_course_ids(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM master_courses_master_templates
         WHERE course_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_course_nicknames(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT sub_key, value FROM public.user_preference_values
         WHERE user_id = $1 AND key = 'course_nicknames'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    // `value` is serialized YAML (`--- nickname`)
    Ok(rows
        .into_iter()
        .map(|(k, v)| {
            let decoded = canvas_core::yaml::decode(&v).ok().and_then(|y| y.as_str().map(str::to_string));
            (k, decoded.unwrap_or(v))
        })
        .collect())
}

/// Check if user has an active observer link for another user (`User#grants_right?(:read)` / observer check).
pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.users WHERE id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `User#check_accounts_any_right?`: accounts associated with the user via pseudonyms,
/// enrollments, or account_users.
pub async fn user_associated_account_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT id FROM (
            SELECT account_id AS id FROM public.pseudonyms WHERE user_id = $1 AND workflow_state = 'active'
            UNION
            SELECT c.account_id AS id FROM public.enrollments e
              JOIN public.courses c ON c.id = e.course_id
              WHERE e.user_id = $1 AND e.workflow_state <> 'deleted' AND c.workflow_state <> 'deleted'
            UNION
            SELECT account_id AS id FROM public.account_users WHERE user_id = $1 AND workflow_state = 'active'
        ) t",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Tabs API (`tabs#index`, `tabs#update`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct GroupBasic {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub non_collaborative: bool,
}

pub async fn group_by_id(pool: &PgPool, group_id: i64) -> Result<Option<GroupBasic>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_id, context_type, workflow_state, account_id, root_account_id, non_collaborative
         FROM public.groups
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug)]
pub struct UserTabsDbFacts {
    pub exists: bool,
    pub fake_student: bool,
    pub has_non_student_enrollment: bool,
    pub has_account_membership: bool,
    pub associated_root_account_ids: Vec<i64>,
    pub has_active_observees: bool,
    pub has_user_nav_tools: bool,
    pub has_nav_menu_links: bool,
    pub has_qr_plugin: bool,
}

pub async fn load_user_tabs_facts(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<UserTabsDbFacts, sqlx::Error> {
    let prefs: Option<Option<String>> = sqlx::query_scalar(
        "SELECT preferences FROM public.users WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    let Some(prefs) = prefs else {
        return Ok(UserTabsDbFacts {
            exists: false,
            fake_student: false,
            has_non_student_enrollment: false,
            has_account_membership: false,
            associated_root_account_ids: vec![],
            has_active_observees: false,
            has_user_nav_tools: false,
            has_nav_menu_links: false,
            has_qr_plugin: false,
        });
    };

    let fake_student = prefs
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode(s).ok())
        .and_then(|v| v.get("fake_student").and_then(|x| x.as_bool()))
        .unwrap_or(false);

    let has_non_student_enrollment: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments e
            JOIN public.courses c ON c.id = e.course_id
            WHERE e.user_id = $1
              AND e.workflow_state IN ('active', 'invited')
              AND e.type NOT IN ('StudentEnrollment', 'StudentViewEnrollment', 'ObserverEnrollment')
              AND c.workflow_state <> 'deleted'
        )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;

    let has_account_membership: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.account_users au
            JOIN public.accounts a ON a.id = au.account_id
            WHERE au.user_id = $1 AND au.workflow_state = 'active' AND a.workflow_state = 'active'
        )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;

    let associated_root_account_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT id FROM (
            SELECT account_id AS id FROM public.pseudonyms WHERE user_id = $1 AND workflow_state = 'active'
            UNION
            SELECT root_account_id AS id FROM public.enrollments WHERE user_id = $1 AND workflow_state IN ('active', 'invited', 'completed')
            UNION
            SELECT COALESCE(NULLIF(a.root_account_id, 0), a.id) AS id
              FROM public.account_users au JOIN public.accounts a ON a.id = au.account_id
              WHERE au.user_id = $1 AND au.workflow_state = 'active' AND a.workflow_state = 'active'
        ) t",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let has_active_observees: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.user_observing_links
            WHERE observer_id = $1 AND workflow_state = 'active'
        )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap_or(false);

    let has_user_nav_tools = false;

    let has_nav_menu_links: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.nav_menu_links
            WHERE root_account_id = $1 AND user_nav = true AND workflow_state = 'active'
        )",
    )
    .bind(root_account_id)
    .fetch_one(pool)
    .await
    .unwrap_or(false);

    // `InstructureMiscPlugin` is not present in this repository, so
    // `UserProfile#insert_qr_mobile_login_tab` never adds the QR tab.
    let has_qr_plugin = false;

    Ok(UserTabsDbFacts {
        exists: true,
        fake_student,
        has_non_student_enrollment,
        has_account_membership,
        associated_root_account_ids,
        has_active_observees,
        has_user_nav_tools,
        has_nav_menu_links,
        has_qr_plugin,
    })
}

pub async fn has_nav_menu_links_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<bool, sqlx::Error> {
    let sql = match context_type {
        "Course" => {
            "SELECT EXISTS(
                SELECT 1 FROM public.nav_menu_links
                WHERE (course_id = $1 OR (course_nav AND account_id IS NOT NULL))
                  AND workflow_state = 'active'
            )"
        }
        "Account" => {
            "SELECT EXISTS(
                SELECT 1 FROM public.nav_menu_links
                WHERE account_id = $1 AND workflow_state = 'active'
            )"
        }
        _ => return Ok(false),
    };
    sqlx::query_scalar(sql)
        .bind(context_id)
        .fetch_one(pool)
        .await
}

pub async fn update_course_tab_configuration(
    pool: &PgPool,
    course_id: i64,
    tab_configuration: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE courses
         SET tab_configuration = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(scope.stored(course_id)?)
    .bind(tab_configuration)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// Settings & Course writes + Auditors
// ============================================================================

pub struct CourseSettingsUpdate {
    pub allow_student_forum_attachments: Option<bool>,
    pub allow_student_organized_groups: Option<bool>,
    pub show_announcements_on_home_page: Option<bool>,
    pub home_page_announcement_limit: Option<i32>,
    pub homeroom_course: bool,
    pub sync_enrollments_from_homeroom: bool,
    pub homeroom_course_id: Option<i64>,
    pub horizon_course: Option<bool>,
    pub settings_yaml: String,
    pub updated_at: NaiveDateTime,
}

pub async fn save_course_settings(
    conn: &mut PgConnection,
    course_id: i64,
    u: &CourseSettingsUpdate,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses
         SET allow_student_forum_attachments = $2,
             allow_student_organized_groups = $3,
             show_announcements_on_home_page = $4,
             home_page_announcement_limit = $5,
             homeroom_course = $6,
             sync_enrollments_from_homeroom = $7,
             homeroom_course_id = $8,
             horizon_course = $9,
             settings = $10,
             updated_at = $11
         WHERE id = $1",
    )
    .bind(course_id)
    .bind(u.allow_student_forum_attachments)
    .bind(u.allow_student_organized_groups)
    .bind(u.show_announcements_on_home_page)
    .bind(u.home_page_announcement_limit)
    .bind(u.homeroom_course)
    .bind(u.sync_enrollments_from_homeroom)
    .bind(u.homeroom_course_id)
    .bind(u.horizon_course)
    .bind(&u.settings_yaml)
    .bind(u.updated_at)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn save_course_settings_yaml_only(
    conn: &mut PgConnection,
    course_id: i64,
    settings_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(course_id)
        .bind(settings_yaml)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub const AUDITOR_COURSE_TABLE: &str = "auditor_course_records";

pub struct CourseAuditRecord<'a> {
    pub uuid: &'a str,
    pub account_id: i64,
    pub course_id: i64,
    pub data_json: &'a str,
    pub event_source: &'a str,
    pub event_type: &'a str,
    pub request_id: &'a str,
    pub user_id: Option<i64>,
    pub created_at: NaiveDateTime,
}

/// Inserts an `Auditors::Course::Record` into the current month's partition,
/// creating the monthly partition table first if missing (`canvas_partman`).
pub async fn insert_course_audit_record(
    conn: &mut PgConnection,
    r: &CourseAuditRecord<'_>,
) -> Result<bool, sqlx::Error> {
    let table = auditors::ensure_course_audit_partition(conn, r.created_at).await?;
    sqlx::query(&format!(
        "INSERT INTO {table}
            (uuid, account_id, course_id, data, event_source, event_type, request_id, user_id, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"
    ))
    .bind(r.uuid)
    .bind(r.account_id)
    .bind(r.course_id)
    .bind(r.data_json)
    .bind(r.event_source)
    .bind(r.event_type)
    .bind(r.request_id)
    .bind(r.user_id)
    .bind(r.created_at)
    .execute(conn)
    .await?;
    Ok(true)
}

// write-safety: `user.touch`; Rails' rerun touches it again
pub async fn touch_user(
    conn: &mut PgConnection,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(user_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn course_has_student_submissions(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.submissions s
            JOIN public.assignments a ON a.id = s.assignment_id
            WHERE a.context_id = $1 AND a.context_type = 'Course'
              AND s.workflow_state <> 'deleted'
              AND (s.submitted_at IS NOT NULL OR s.score IS NOT NULL OR s.grade IS NOT NULL)
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_enrollments(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1 AND workflow_state <> 'deleted'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_active_paces(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.course_paces
            WHERE course_id = $1 AND workflow_state <> 'deleted'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_attachment_exists(
    pool: &PgPool,
    course_id: i64,
    attachment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.attachments
            WHERE id = $1 AND context_type = 'Course' AND context_id = $2
              AND file_state <> 'deleted'
        )",
    )
    .bind(attachment_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn update_course_workflow_state(
    conn: &mut PgConnection,
    course_id: i64,
    state: &str,
    deleted_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses
         SET workflow_state = $2, deleted_at = $3, updated_at = $4
         WHERE id = $1",
    )
    .bind(course_id)
    .bind(state)
    .bind(deleted_at)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn upsert_course_post_policy(
    conn: &mut PgConnection,
    course_id: i64,
    post_manually: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM post_policies
         WHERE course_id = $1 AND assignment_id IS NULL
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(&mut *conn)
    .await?;

    if let Some(id) = existing {
        sqlx::query(
            "UPDATE post_policies SET post_manually = $2, updated_at = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(post_manually)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
    } else {
        sqlx::query(
            "INSERT INTO post_policies (course_id, assignment_id, post_manually, created_at, updated_at)
             VALUES ($1, NULL, $2, $3, $3)",
        )
        .bind(course_id)
        .bind(post_manually)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
    }
}

#[derive(Clone, PartialEq)]
pub struct CourseUpdateFields {
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub workflow_state: String,
    pub grading_standard_id: Option<i64>,
    pub grade_passback_setting: Option<String>,
    pub allow_student_forum_attachments: Option<bool>,
    pub allow_student_organized_groups: Option<bool>,
    pub allow_student_wiki_edits: Option<bool>,
    pub allow_wiki_comments: Option<bool>,
    pub show_announcements_on_home_page: Option<bool>,
    pub home_page_announcement_limit: Option<i32>,
    pub homeroom_course: bool,
    pub sync_enrollments_from_homeroom: bool,
    pub homeroom_course_id: Option<i64>,
    pub horizon_course: bool,
    pub career_learning_library_only: bool,
    pub template: bool,
    pub is_public: Option<bool>,
    pub open_enrollment: Option<bool>,
    pub self_enrollment: Option<bool>,
    pub self_enrollment_code: Option<String>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub conclude_at: Option<crate::civil_date::WideTime>,
    pub default_view: Option<String>,
    pub syllabus_body: Option<String>,
    pub public_description: Option<String>,
    pub turnitin_comments: Option<String>,
    pub license: Option<String>,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub storage_quota: Option<i64>,
    pub group_weighting_scheme: Option<String>,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub indexed: Option<bool>,
    pub default_wiki_editing_roles: Option<String>,
    pub show_public_context_messages: Option<bool>,
    pub settings_yaml: String,
    pub updated_at: NaiveDateTime,
}

/// The API/web course update, with `StickySisFields#set_sis_stickiness`:
/// every `are_sis_sticky` column the save changes joins the sorted stuck set.
pub async fn update_course_full(
    conn: &mut PgConnection,
    course_id: i64,
    f: &CourseUpdateFields,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses
         SET name = $2, course_code = $3, account_id = $4, root_account_id = $5,
             enrollment_term_id = $6, workflow_state = $7, grading_standard_id = $8,
             grade_passback_setting = $9, allow_student_forum_attachments = $10,
             allow_student_organized_groups = $11, allow_student_wiki_edits = $12,
             allow_wiki_comments = $13, show_announcements_on_home_page = $14,
             home_page_announcement_limit = $15, homeroom_course = $16,
             sync_enrollments_from_homeroom = $17, homeroom_course_id = $18,
             horizon_course = $19, template = $20, is_public = $21,
             open_enrollment = $22, self_enrollment = $23,
             restrict_enrollments_to_course_dates = $24, start_at = $25,
             conclude_at = $26, default_view = $27, syllabus_body = $28,
             public_description = $29, license = $30, locale = $31,
             time_zone = $32, storage_quota = $33, group_weighting_scheme = $34,
             sis_source_id = $35, integration_id = $36, indexed = $37,
             default_wiki_editing_roles = $38, show_public_context_messages = $39,
             settings = NULLIF($40, ''), updated_at = $41,
             self_enrollment_code = $42,
             career_learning_library_only = $43,
             turnitin_comments = $44,
             -- `set_sis_stickiness` rewrites the column (sorted) only when
             -- the set of stuck fields changes
             stuck_sis_fields = CASE WHEN (SELECT bool_and(f = ANY(string_to_array(COALESCE(stuck_sis_fields, ''), ',')))
                 FROM unnest(ARRAY[
                         CASE WHEN name IS DISTINCT FROM $2 THEN 'name' END,
                         CASE WHEN course_code IS DISTINCT FROM $3 THEN 'course_code' END,
                         CASE WHEN account_id IS DISTINCT FROM $4 THEN 'account_id' END,
                         CASE WHEN enrollment_term_id IS DISTINCT FROM $6 THEN 'enrollment_term_id' END,
                         CASE WHEN workflow_state IS DISTINCT FROM $7 THEN 'workflow_state' END,
                         CASE WHEN grade_passback_setting IS DISTINCT FROM $9 THEN 'grade_passback_setting' END,
                         CASE WHEN restrict_enrollments_to_course_dates IS DISTINCT FROM $24
                             THEN 'restrict_enrollments_to_course_dates' END,
                         CASE WHEN start_at IS DISTINCT FROM $25 THEN 'start_at' END,
                         CASE WHEN conclude_at IS DISTINCT FROM $26 THEN 'conclude_at' END
                     ]) f WHERE f IS NOT NULL) IS NOT FALSE THEN stuck_sis_fields ELSE COALESCE((
                 SELECT string_agg(f, ',' ORDER BY f COLLATE \"C\")
                 FROM (SELECT DISTINCT f FROM unnest(
                     string_to_array(COALESCE(stuck_sis_fields, ''), ',') || ARRAY[
                         CASE WHEN name IS DISTINCT FROM $2 THEN 'name' END,
                         CASE WHEN course_code IS DISTINCT FROM $3 THEN 'course_code' END,
                         CASE WHEN account_id IS DISTINCT FROM $4 THEN 'account_id' END,
                         CASE WHEN enrollment_term_id IS DISTINCT FROM $6 THEN 'enrollment_term_id' END,
                         CASE WHEN workflow_state IS DISTINCT FROM $7 THEN 'workflow_state' END,
                         CASE WHEN grade_passback_setting IS DISTINCT FROM $9 THEN 'grade_passback_setting' END,
                         CASE WHEN restrict_enrollments_to_course_dates IS DISTINCT FROM $24
                             THEN 'restrict_enrollments_to_course_dates' END,
                         CASE WHEN start_at IS DISTINCT FROM $25 THEN 'start_at' END,
                         CASE WHEN conclude_at IS DISTINCT FROM $26 THEN 'conclude_at' END
                     ]) f WHERE f <> '') s
             ), stuck_sis_fields) END
         WHERE id = $1",
    )
    .bind(course_id)
    .bind(&f.name)
    .bind(&f.course_code)
    .bind(f.account_id)
    .bind(f.root_account_id)
    .bind(f.enrollment_term_id)
    .bind(&f.workflow_state)
    .bind(f.grading_standard_id)
    .bind(&f.grade_passback_setting)
    .bind(f.allow_student_forum_attachments)
    .bind(f.allow_student_organized_groups)
    .bind(f.allow_student_wiki_edits)
    .bind(f.allow_wiki_comments)
    .bind(f.show_announcements_on_home_page)
    .bind(f.home_page_announcement_limit)
    .bind(f.homeroom_course)
    .bind(f.sync_enrollments_from_homeroom)
    .bind(f.homeroom_course_id)
    .bind(f.horizon_course)
    .bind(f.template)
    .bind(f.is_public)
    .bind(f.open_enrollment)
    .bind(f.self_enrollment)
    .bind(f.restrict_enrollments_to_course_dates)
    .bind(f.start_at)
    .bind(f.conclude_at)
    .bind(&f.default_view)
    .bind(&f.syllabus_body)
    .bind(&f.public_description)
    .bind(&f.license)
    .bind(&f.locale)
    .bind(&f.time_zone)
    .bind(f.storage_quota)
    .bind(&f.group_weighting_scheme)
    .bind(&f.sis_source_id)
    .bind(&f.integration_id)
    .bind(f.indexed)
    .bind(&f.default_wiki_editing_roles)
    .bind(f.show_public_context_messages)
    .bind(&f.settings_yaml)
    .bind(f.updated_at)
    .bind(&f.self_enrollment_code)
    .bind(f.career_learning_library_only)
    .bind(&f.turnitin_comments)
    .execute(conn)
    .await
    .map(drop)
}

/// `Course#touch_content_if_public_visibility_changed`: touches updated_at on
/// the course's content associations when `is_public` or `is_public_to_auth_users` changes.
pub async fn touch_course_public_content(
    conn: &mut PgConnection,
    course_id: i64,
    wiki_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for table in [
        "assignments",
        "attachments",
        "calendar_events",
        "context_modules",
        "discussion_topics",
        "quizzes",
    ] {
        sqlx::query(&format!(
            "UPDATE {table} SET updated_at = $2 WHERE context_type = 'Course' AND context_id = $1"
        ))
        .bind(course_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    if let Some(wid) = wiki_id {
        sqlx::query("UPDATE wikis SET updated_at = $2 WHERE id = $1")
            .bind(wid)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        sqlx::query("UPDATE wiki_pages SET updated_at = $2 WHERE wiki_id = $1")
            .bind(wid)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

// ============================================================================
// Progress (`link_validation`, `convert_tag_overrides/status`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ProgressRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub tag: String,
    pub completion: Option<f64>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub message: Option<String>,
    pub results: Option<String>,
}

/// `Progress.where(tag:, context_type: 'Course', context_id:).order(:id).last`.
pub async fn latest_course_progress(
    pool: &PgPool,
    course_id: i64,
    tag: &str,
) -> Result<Option<ProgressRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, user_id, tag, completion,
                workflow_state, created_at, updated_at, message, results
         FROM public.progresses
         WHERE context_type = 'Course' AND context_id = $1 AND tag = $2
         ORDER BY id DESC LIMIT 1",
    )
    .bind(course_id)
    .bind(tag)
    .fetch_optional(pool)
    .await
}

/// `Progress.where(tag:, context_type: 'Course', context_id:).order(:created_at).last`.
pub async fn latest_course_progress_by_created_at(
    pool: &PgPool,
    course_id: i64,
    tag: &str,
) -> Result<Option<ProgressRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, user_id, tag, completion,
                workflow_state, created_at, updated_at, message, results
         FROM public.progresses
         WHERE context_type = 'Course' AND context_id = $1 AND tag = $2
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(course_id)
    .bind(tag)
    .fetch_optional(pool)
    .await
}

pub async fn has_active_course_progress(
    pool: &PgPool,
    course_id: i64,
    tag: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.progresses
            WHERE context_type = 'Course' AND context_id = $1 AND tag = $2
              AND workflow_state IN ('queued', 'running')
        )",
    )
    .bind(course_id)
    .bind(tag)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Single user, Students, Recent Students, Test Student, Content Share Users
// ============================================================================

/// `Course#student_view_student` lookup (only returns existing test student).
pub async fn existing_test_student_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT e.user_id FROM public.enrollments e
         WHERE e.course_id = $1 AND e.type = 'StudentViewEnrollment'
           AND e.workflow_state <> 'deleted'
         ORDER BY e.id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `User.for_course_with_last_login(course, root_account_id, 'StudentEnrollment')`.
pub async fn recent_students_page(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<(i64, Option<NaiveDateTime>)>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT u.id)
         FROM public.users u
         JOIN public.enrollments e ON e.user_id = u.id
         WHERE e.course_id = $1
           AND e.type = 'StudentEnrollment'
           AND e.workflow_state = 'active'
           AND u.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let rows: Vec<(i64, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT u.id, MAX(p.current_login_at) AS last_login
         FROM public.users u
         JOIN public.enrollments e ON e.user_id = u.id
         LEFT JOIN public.pseudonyms p
           ON p.user_id = u.id AND p.account_id = $2 AND p.workflow_state = 'active'
         WHERE e.course_id = $1
           AND e.type = 'StudentEnrollment'
           AND e.workflow_state = 'active'
           AND u.workflow_state <> 'deleted'
         GROUP BY u.id
         ORDER BY last_login DESC NULLS LAST, u.id ASC
         LIMIT $3 OFFSET $4",
    )
    .bind(course_id)
    .bind(root_account_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok((rows, total))
}

/// `Course#not_ended_enrollments` for `courses#user`.
pub async fn user_not_ended_course_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2
           AND workflow_state IN ('active', 'invited', 'creation_pending', 'inactive')
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `CoursesController#content_share_users`.
pub async fn content_share_users_page(
    pool: &PgPool,
    root_account_id: i64,
    pattern: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<i64>, i64), sqlx::Error> {
    let base_cte = "
        WITH matched AS (
            SELECT u.id, u.name
            FROM public.users u
            JOIN public.enrollments e ON e.user_id = u.id
            JOIN public.courses c ON c.id = e.course_id
            WHERE u.workflow_state IN ('registered', 'pre_registered')
              AND e.workflow_state = 'active'
              AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
              AND c.workflow_state <> 'deleted'
              AND c.root_account_id = $1
              AND LOWER(u.name) LIKE LOWER($2)
            UNION
            SELECT u.id, u.name
            FROM public.users u
            JOIN public.enrollments e ON e.user_id = u.id
            JOIN public.courses c ON c.id = e.course_id
            JOIN public.communication_channels cc ON cc.user_id = u.id
            WHERE u.workflow_state IN ('registered', 'pre_registered')
              AND e.workflow_state = 'active'
              AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
              AND c.workflow_state <> 'deleted'
              AND c.root_account_id = $1
              AND cc.workflow_state IN ('active', 'unconfirmed') AND cc.path_type = 'email'
              AND LOWER(cc.path) LIKE LOWER($2)
            UNION
            SELECT u.id, u.name
            FROM public.users u
            JOIN public.account_users au ON au.user_id = u.id
            JOIN public.accounts a ON a.id = au.account_id
            JOIN public.roles r ON r.id = au.role_id
            WHERE u.workflow_state IN ('registered', 'pre_registered')
              AND au.workflow_state = 'active' AND a.workflow_state = 'active'
              AND (a.id = $1 OR a.root_account_id = $1)
              AND (
                (r.workflow_state = 'built_in' AND r.base_role_type = 'AccountMembership')
                OR EXISTS (
                  SELECT 1 FROM public.role_overrides ro
                  WHERE ro.role_id = r.id AND ro.permission = 'manage_course_content_add'
                    AND ro.enabled = true AND ro.context_type = 'Account'
                )
              )
              AND LOWER(u.name) LIKE LOWER($2)
            UNION
            SELECT u.id, u.name
            FROM public.users u
            JOIN public.account_users au ON au.user_id = u.id
            JOIN public.accounts a ON a.id = au.account_id
            JOIN public.roles r ON r.id = au.role_id
            JOIN public.communication_channels cc ON cc.user_id = u.id
            WHERE u.workflow_state IN ('registered', 'pre_registered')
              AND au.workflow_state = 'active' AND a.workflow_state = 'active'
              AND (a.id = $1 OR a.root_account_id = $1)
              AND (
                (r.workflow_state = 'built_in' AND r.base_role_type = 'AccountMembership')
                OR EXISTS (
                  SELECT 1 FROM public.role_overrides ro
                  WHERE ro.role_id = r.id AND ro.permission = 'manage_course_content_add'
                    AND ro.enabled = true AND ro.context_type = 'Account'
                )
              )
              AND cc.workflow_state IN ('active', 'unconfirmed') AND cc.path_type = 'email'
              AND LOWER(cc.path) LIKE LOWER($2)
        )
    ";
    let total: i64 = sqlx::query_scalar(&format!("{base_cte} SELECT COUNT(*) FROM matched"))
        .bind(root_account_id)
        .bind(pattern)
        .fetch_one(pool)
        .await?;

    let ids: Vec<i64> = sqlx::query_scalar(&format!(
        "{base_cte} SELECT id FROM matched ORDER BY name ASC NULLS LAST, id ASC LIMIT $3 OFFSET $4"
    ))
    .bind(root_account_id)
    .bind(pattern)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok((ids, total))
}

// ============================================================================
// Course versions (`restore_version`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct VersionRow {
    pub id: i64,
    pub number: Option<i32>,
    pub yaml: Option<String>,
    pub created_at: Option<NaiveDateTime>,
}

pub async fn course_version_by_number(
    pool: &PgPool,
    course_id: i64,
    number: i32,
) -> Result<Option<VersionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, number, yaml, created_at
         FROM public.versions
         WHERE versionable_type = 'Course' AND versionable_id = $1 AND number = $2
         ORDER BY id DESC LIMIT 1",
    )
    .bind(course_id)
    .bind(number)
    .fetch_optional(pool)
    .await
}

pub async fn update_course_syllabus_body(
    conn: &mut PgConnection,
    course_id: i64,
    syllabus_body: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses SET syllabus_body = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(course_id)
    .bind(syllabus_body)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

// ============================================================================
// Course Progress (`user_progress`, `bulk_user_progress`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseModuleRow {
    pub id: i64,
    pub position: Option<i32>,
    pub workflow_state: String,
    pub require_sequential_progress: Option<bool>,
    pub completion_requirements: Option<String>,
}

pub async fn course_active_modules(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<CourseModuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, position, workflow_state, require_sequential_progress, completion_requirements
         FROM public.context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active'
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_has_module_overrides(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.assignment_overrides ao
            JOIN public.context_modules cm ON cm.id = ao.context_module_id
            WHERE cm.context_type = 'Course' AND cm.context_id = $1
              AND ao.workflow_state = 'active'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Activity stream / Todo / Effective Due Dates fast checks
// ============================================================================

pub async fn course_has_stream_items(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.stream_item_instances
            WHERE user_id = $1 AND context_type = 'Course' AND context_id = $2
              AND hidden = false
        )",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_active_assignments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.assignments
            WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state = 'published'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_grading_periods(pool: &PgPool, course_id: i64, term_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.grading_period_groups gpg
            WHERE gpg.course_id = $1 AND gpg.workflow_state = 'active'
        ) OR EXISTS(
            SELECT 1 FROM public.enrollment_terms et
            JOIN public.grading_period_groups gpg ON gpg.id = et.grading_period_group_id
            WHERE et.id = $2 AND gpg.workflow_state = 'active'
        )",
    )
    .bind(course_id)
    .bind(term_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_assignment_overrides(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.assignment_overrides ao
            JOIN public.assignments a ON a.id = ao.assignment_id
            WHERE a.context_type = 'Course' AND a.context_id = $1
              AND ao.workflow_state = 'active'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SimpleAssignmentDueRow {
    pub id: i64,
    pub due_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub submission_types: Option<String>,
}

pub async fn course_published_assignments_due(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: Option<&[i64]>,
) -> Result<Vec<SimpleAssignmentDueRow>, sqlx::Error> {
    match assignment_ids {
        Some(ids) => {
            sqlx::query_as(
                "SELECT id, due_at, only_visible_to_overrides, submission_types
                 FROM public.assignments
                 WHERE context_type = 'Course' AND context_id = $1
                   AND workflow_state = 'published'
                   AND id = ANY($2)
                 ORDER BY id ASC",
            )
            .bind(course_id)
            .bind(ids)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT id, due_at, only_visible_to_overrides, submission_types
                 FROM public.assignments
                 WHERE context_type = 'Course' AND context_id = $1
                   AND workflow_state = 'published'
                 ORDER BY id ASC",
            )
            .bind(course_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn course_active_student_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments
         WHERE course_id = $1
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state IN ('active', 'invited', 'completed')
         ORDER BY user_id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Syllabus Accessibility Scan (`syllabus_api`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SyllabusA11yScanRow {
    pub id: i64,
    pub course_id: i64,
    pub workflow_state: String,
    pub resource_name: Option<String>,
    pub resource_workflow_state: String,
    pub resource_updated_at: Option<NaiveDateTime>,
    pub issue_count: i32,
    pub error_message: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SyllabusA11yIssueRow {
    pub id: i64,
    pub rule_type: String,
    pub node_path: String,
    pub metadata: String,
}

pub async fn upsert_syllabus_a11y_scan(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    published: bool,
    resource_updated_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<SyllabusA11yScanRow, sqlx::Error> {
    let wf_state = if published { "published" } else { "unpublished" };
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans
         WHERE course_id = $1 AND is_syllabus = true
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(&mut *conn)
    .await?;

    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE accessibility_resource_scans
             SET workflow_state = 'in_progress',
                 resource_name = 'Course Syllabus',
                 resource_workflow_state = $2,
                 resource_updated_at = $3,
                 error_message = NULL,
                 updated_at = $4
             WHERE id = $1
             RETURNING id, course_id, workflow_state, resource_name,
                       resource_workflow_state, resource_updated_at, issue_count, error_message",
        )
        .bind(id)
        .bind(wf_state)
        .bind(resource_updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO accessibility_resource_scans
                (root_account_id, course_id, is_syllabus, workflow_state, resource_name,
                 resource_workflow_state, resource_updated_at, issue_count, created_at, updated_at)
             VALUES ($1, $2, true, 'in_progress', 'Course Syllabus', $3, $4, 0, $5, $5)
             RETURNING id, course_id, workflow_state, resource_name,
                       resource_workflow_state, resource_updated_at, issue_count, error_message",
        )
        .bind(root_account_id)
        .bind(course_id)
        .bind(wf_state)
        .bind(resource_updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

pub async fn finish_syllabus_a11y_scan(
    conn: &mut PgConnection,
    scan_id: i64,
    workflow_state: &str,
    issue_count: i32,
    error_message: Option<&str>,
    now: NaiveDateTime,
) -> Result<SyllabusA11yScanRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE accessibility_resource_scans
         SET workflow_state = $2, issue_count = $3, error_message = $4, updated_at = $5
         WHERE id = $1
         RETURNING id, course_id, workflow_state, resource_name,
                   resource_workflow_state, resource_updated_at, issue_count, error_message",
    )
    .bind(scan_id)
    .bind(workflow_state)
    .bind(issue_count)
    .bind(error_message)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn delete_syllabus_rescannable_issues(
    conn: &mut PgConnection,
    scan_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM accessibility_issues
         WHERE accessibility_resource_scan_id = $1
           AND workflow_state IN ('active', 'remediated')",
    )
    .bind(scan_id)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn count_active_course_a11y_issues(
    conn: &mut PgConnection,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.accessibility_issues
         WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_one(conn)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_syllabus_a11y_issue(
    conn: &mut PgConnection,
    scan_id: i64,
    course_id: i64,
    root_account_id: i64,
    rule_type: &str,
    node_path: &str,
    metadata: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO accessibility_issues
            (accessibility_resource_scan_id, course_id, root_account_id,
             rule_type, node_path, metadata, workflow_state, created_at, updated_at, is_syllabus)
         VALUES ($1, $2, $3, $4, $5, $6::jsonb, 'active', $7, $7, TRUE)",
    )
    .bind(scan_id)
    .bind(course_id)
    .bind(root_account_id)
    .bind(rule_type)
    .bind(node_path)
    .bind(metadata)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn list_active_syllabus_issues(
    conn: &mut PgConnection,
    scan_id: i64,
) -> Result<Vec<SyllabusA11yIssueRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, rule_type, node_path, COALESCE(metadata::text, '{}') AS metadata
         FROM public.accessibility_issues
         WHERE accessibility_resource_scan_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(scan_id)
    .fetch_all(conn)
    .await
}

// ============================================================================
// Asset User Access (`log_asset_access` on course show & roster)
// ============================================================================

/// `log_asset_access(["<kind>", @context], "<kind>", group)` on a page under
/// `/courses/:course_id`: the membership is `get_context`'s
/// `@context_enrollment` class (nil when the user has none).
pub async fn log_course_context_access(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    kind: &str,
    asset_group_code: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let membership = crate::assignments_store::context_enrollment_type(pool, course_id, user_id).await?;
    log_course_asset_access(
        pool,
        user_id,
        course_id,
        root_account_id,
        &format!("{kind}:course_{course_id}"),
        kind,
        asset_group_code,
        membership.as_deref(),
        None,
        now,
    )
    .await
}

/// `AssetUserAccess.log` for a plain course view (e.g. `home:course_123`).
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_course_asset_access(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    membership_type: Option<&str>,
    display_name: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = asset_group_code.to_owned();
    let membership_type = membership_type.map(str::to_owned);
    let display_name = display_name.map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let membership_type = membership_type.as_deref();
        let display_name = display_name.as_deref();
        let existing: Option<(i64, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score FROM public.asset_user_accesses
             WHERE user_id = $1 AND context_id = $2 AND context_type = 'Course' AND asset_code = $3
             ORDER BY id ASC LIMIT 1",
        )
        .bind(user_id)
        .bind(course_id)
        .bind(asset_code)
        .fetch_optional(pool)
        .await?;

        if let Some((id, view_score)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses
                 SET view_score = $2, last_access = $3, updated_at = $3,
                     membership_type = COALESCE(membership_type, $4)
                 WHERE id = $1",
            )
            .bind(id)
            .bind(view_score.unwrap_or(0.0) + 1.0)
            .bind(now)
            .bind(membership_type)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|_| crate::asset_access::record(id, false))
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses
                    (asset_code, asset_group_code, user_id, context_id, context_type,
                     last_access, created_at, updated_at, asset_category, view_score,
                     action_level, display_name, membership_type, root_account_id)
                 VALUES ($1, $2, $3, $4, 'Course', $5, $5, $5, $6, 1.0, 'view', $7, $8, $9) RETURNING id",
            )
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(course_id)?)
            .bind(now)
            .bind(asset_category)
            .bind(crate::asset_access::display_name(asset_code, display_name))
            .bind(membership_type)
            .bind(scope.stored(root_account_id)?)
            .fetch_one(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|id| crate::asset_access::record(id, false))
        }
    })
    .await
}

// ============================================================================
// HTML helpers (`context#roster`, `courses#show`, `courses#index`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseSectionBasic {
    pub id: i64,
    pub name: String,
    pub end_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
}

pub async fn course_active_sections(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<CourseSectionBasic>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, end_at, restrict_enrollments_to_section_dates
         FROM public.course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_invited_enrollment_count(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.enrollments
         WHERE course_id = $1 AND workflow_state = 'invited'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_student_enrollment_count(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.enrollments
         WHERE course_id = $1
           AND type = 'StudentEnrollment'
           AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseRoleRow {
    pub id: i64,
    pub name: String,
    pub base_role_type: String,
    pub workflow_state: String,
}

pub async fn course_roles_for_account(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<CourseRoleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, base_role_type, workflow_state
         FROM public.roles
         WHERE root_account_id = $1
           AND base_role_type IN (
             'StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment',
             'DesignerEnrollment', 'ObserverEnrollment'
           )
           AND workflow_state IN ('active', 'built_in')
         ORDER BY id ASC",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

pub async fn course_wiki_front_page_title(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT wp.title
         FROM public.courses c
         INNER JOIN public.wikis w ON w.id = c.wiki_id
         INNER JOIN public.wiki_pages wp ON wp.wiki_id = w.id AND wp.url = w.front_page_url
         WHERE c.id = $1 AND w.front_page_url IS NOT NULL AND wp.workflow_state <> 'deleted'
         ORDER BY wp.id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_has_web_conferences(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.web_conferences
            WHERE context_type = 'Course' AND context_id = $1
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_tag_overrides(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.assignment_overrides ao
            JOIN public.groups g ON g.id = ao.set_id AND ao.set_type = 'Group'
            WHERE g.context_type = 'Course' AND g.context_id = $1
              AND g.non_collaborative = true AND ao.workflow_state = 'active'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_upcoming_events(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.assignments
            WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state = 'published' AND due_at IS NOT NULL
        ) OR EXISTS(
            SELECT 1 FROM public.calendar_events
            WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state = 'active' AND start_at IS NOT NULL
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Root ICU collation sort order (`Canvas::ICU.collation_key`), returning input indices in sorted order.
pub async fn icu_sort_order(pool: &PgPool, keys: &[String]) -> Result<Vec<usize>, sqlx::Error> {
    if keys.len() <= 1 {
        return Ok((0..keys.len()).collect());
    }
    let idxs: Vec<i32> = (0..keys.len() as i32).collect();
    let ordered: Vec<i32> = sqlx::query_scalar(
        "SELECT i FROM unnest($1::int4[], $2::text[]) AS t(i, k)
         ORDER BY k COLLATE \"und-x-icu\", i",
    )
    .bind(&idxs)
    .bind(keys)
    .fetch_all(pool)
    .await?;
    Ok(ordered.into_iter().map(|i| i as usize).collect())
}

pub async fn user_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1 AND user_id = $2
              AND workflow_state IN ('active', 'invited', 'completed', 'inactive', 'creation_pending')
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn user_is_student_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1 AND user_id = $2
              AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND workflow_state <> 'deleted'
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub type ExternalToolTabRow = (i64, String, Option<String>, Option<String>, Option<i64>);

pub async fn context_external_tools_for_tabs(
    pool: &PgPool,
    context_type: &str,
    context_ids: &[i64],
) -> Result<Vec<ExternalToolTabRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, settings, tool_id, developer_key_id
         FROM public.context_external_tools
         WHERE context_type = $1 AND context_id = ANY($2) AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(context_type)
    .bind(context_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_has_active_groups(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.groups
            WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state <> 'deleted'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_section_restricted_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1 AND user_id = $2
              AND workflow_state <> 'deleted'
              AND limit_privileges_to_course_section = true
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn course_builtin_role_counts(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    vis: &Visibility,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT e.type, COUNT(DISTINCT e.user_id)
         FROM public.enrollments e
         JOIN public.roles r ON r.id = e.role_id
         JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.workflow_state IN ('active', 'invited', 'creation_pending')
           AND r.workflow_state = 'built_in'
           AND r.root_account_id = $2
           AND u.workflow_state <> 'deleted'
           AND NOT EXISTS (
             SELECT 1 FROM public.enrollments e2
             WHERE e2.id = e.id AND e2.type = 'StudentViewEnrollment'
           )
           AND {}
         GROUP BY e.type",
        vis.clause(3)
    )
    )
    .bind(course_id)
    .bind(root_account_id)
    .bind(vis.ids())
    .fetch_all(pool)
    .await
}

pub async fn course_user_is_instructor(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1 AND user_id = $2
              AND workflow_state = 'active'
              AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn course_default_section_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.course_sections
         WHERE course_id = $1 AND default_section = true AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_invited_distinct_user_count(
    pool: &PgPool,
    course_id: i64,
    vis: &Visibility,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(&format!(
        "SELECT COUNT(DISTINCT e.user_id)
         FROM public.enrollments e
         JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.workflow_state IN ('invited', 'creation_pending')
           AND e.type <> 'StudentViewEnrollment'
           AND u.workflow_state <> 'deleted' AND {}",
        vis.clause(2)
    ))
    .bind(course_id)
    .bind(vis.ids())
    .fetch_one(pool)
    .await
}

pub async fn course_user_active_enrollment_types(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT type FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Ruby-job-backed course actions (batch_update, link_validation, tag conversion,
// syllabus a11y queue_scan, conditional_release)
// ============================================================================

pub async fn find_queued_or_in_progress_syllabus_a11y_scan(
    conn: &mut PgConnection,
    course_id: i64,
) -> Result<Option<SyllabusA11yScanRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, workflow_state, resource_name,
                resource_workflow_state, resource_updated_at, issue_count, error_message
         FROM public.accessibility_resource_scans
         WHERE course_id = $1 AND is_syllabus = true
           AND workflow_state IN ('queued', 'in_progress')
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(conn)
    .await
}

pub async fn upsert_queued_syllabus_a11y_scan(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    published: bool,
    resource_updated_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<SyllabusA11yScanRow, sqlx::Error> {
    let wf_state = if published { "published" } else { "unpublished" };
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans
         WHERE course_id = $1 AND is_syllabus = true
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(&mut *conn)
    .await?;

    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE accessibility_resource_scans
             SET workflow_state = 'queued',
                 resource_name = 'Course Syllabus',
                 resource_workflow_state = $2,
                 resource_updated_at = $3,
                 issue_count = 0,
                 error_message = NULL,
                 updated_at = $4
             WHERE id = $1
             RETURNING id, course_id, workflow_state, resource_name,
                       resource_workflow_state, resource_updated_at, issue_count, error_message",
        )
        .bind(id)
        .bind(wf_state)
        .bind(resource_updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO accessibility_resource_scans
                (root_account_id, course_id, is_syllabus, workflow_state, resource_name,
                 resource_workflow_state, resource_updated_at, issue_count, created_at, updated_at)
             VALUES ($1, $2, true, 'queued', 'Course Syllabus', $3, $4, 0, $5, $5)
             RETURNING id, course_id, workflow_state, resource_name,
                       resource_workflow_state, resource_updated_at, issue_count, error_message",
        )
        .bind(root_account_id)
        .bind(course_id)
        .bind(wf_state)
        .bind(resource_updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

pub async fn reset_progress_queued(
    conn: &mut PgConnection,
    progress_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE progresses
         SET results = NULL, workflow_state = 'queued', completion = 0.0, updated_at = $2
         WHERE id = $1",
    )
    .bind(progress_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn set_progress_completion(
    conn: &mut PgConnection,
    progress_id: i64,
    completion: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET completion = $2 WHERE id = $1")
        .bind(progress_id)
        .bind(completion)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn set_progress_user_and_job(
    conn: &mut PgConnection,
    progress_id: i64,
    user_id: i64,
    delayed_job_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE progresses
         SET user_id = $2, delayed_job_id = $3, updated_at = $4
         WHERE id = $1",
    )
    .bind(progress_id)
    .bind(user_id)
    .bind(delayed_job_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// SortsAssignments#assignments(:upcoming) orders by the earliest
/// cached due date among the students visible to the viewer.
pub async fn upcoming_course_assignments(
    pool: &PgPool,
    course_id: i64,
    students: &[i64],
    now: NaiveDateTime,
    end_at: NaiveDateTime,
    unpublished: bool,
    checkpoints: bool,
) -> Result<Vec<(i64, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, MIN(s.cached_due_date)
           FROM public.assignments a
           JOIN public.submissions s ON s.assignment_id = a.id
           JOIN public.assignments parent ON parent.id = COALESCE(a.parent_assignment_id, a.id)
           JOIN public.assignment_groups g ON g.id = parent.assignment_group_id
          WHERE parent.context_type = 'Course' AND parent.context_id = $1
            AND parent.workflow_state <> 'deleted' AND g.workflow_state <> 'deleted'
            AND (parent.workflow_state = 'published' OR $5)
            AND a.workflow_state <> 'deleted'
            AND (a.type IS NULL OR a.type = 'Assignment' OR ($6 AND a.type = 'SubAssignment'))
            AND s.user_id = ANY($2) AND s.cached_due_date BETWEEN $3 AND $4
          GROUP BY a.id ORDER BY MIN(s.cached_due_date)",
    )
    .bind(course_id)
    .bind(students)
    .bind(now)
    .bind(end_at)
    .bind(unpublished)
    .bind(checkpoints)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Course Home (`GET /courses/:id`) & All Courses (`GET /courses`) HTML
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseHomeEnrollmentRow {
    pub id: i64,
    pub r#type: String,
    pub workflow_state: String,
    pub uuid: String,
}

pub async fn first_course_enrollment_for_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<CourseHomeEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, type, workflow_state, uuid
         FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_user_groups(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, COALESCE(g.name, '') AS name
         FROM public.groups g
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE g.context_type = 'Course' AND g.context_id = $1
           AND g.workflow_state <> 'deleted'
           AND COALESCE(g.non_collaborative, false) = false
           AND gm.user_id = $2 AND gm.workflow_state = 'accepted'
         ORDER BY g.id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseHomeChecklistRow {
    pub has_attachments: bool,
    pub has_assignments: bool,
    pub has_students: bool,
    pub has_calendar_events: bool,
    pub has_tas: bool,
    pub has_stream_items: bool,
    pub has_unpublish_blocker: bool,
    pub has_user_active_enrollment: bool,
    pub has_user_future_enrollment: bool,
    pub has_sub_nav_tools: bool,
    pub has_course_groups_any: bool,
    pub has_recent_feedback: bool,
    pub has_upcoming_events: bool,
    pub has_todo_items: bool,
}

pub async fn course_home_facts(
    pool: &PgPool,
    course_id: i64,
    account_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<CourseHomeChecklistRow, sqlx::Error> {
    let one_week = now + chrono::Duration::days(7);
    let four_weeks_ago = now - chrono::Duration::days(28);
    sqlx::query_as(
        "SELECT
            EXISTS(SELECT 1 FROM public.attachments WHERE context_type = 'Course' AND context_id = $1 AND file_state <> 'deleted') AS has_attachments,
            EXISTS(SELECT 1 FROM public.assignments WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted') AS has_assignments,
            EXISTS(SELECT 1 FROM public.enrollments WHERE course_id = $1 AND type IN ('StudentEnrollment', 'StudentViewEnrollment') AND workflow_state IN ('active', 'invited', 'creation_pending')) AS has_students,
            EXISTS(SELECT 1 FROM public.calendar_events WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted') AS has_calendar_events,
            EXISTS(SELECT 1 FROM public.enrollments WHERE course_id = $1 AND type = 'TaEnrollment' AND workflow_state IN ('active', 'invited', 'creation_pending')) AS has_tas,
            EXISTS(
                SELECT 1 FROM public.stream_item_instances sii
                INNER JOIN public.stream_items si ON si.id = sii.stream_item_id
                WHERE sii.user_id = $3 AND sii.hidden = false
                  AND si.context_type = 'Course' AND si.context_id = $1
            ) AS has_stream_items,
            EXISTS(
                SELECT 1 FROM public.submissions s
                INNER JOIN public.assignments a ON a.id = s.assignment_id
                WHERE a.context_type = 'Course' AND a.context_id = $1
                  AND a.workflow_state <> 'deleted'
                  AND s.workflow_state = 'graded'
                  AND s.grade IS NOT NULL
            ) AS has_unpublish_blocker,
            EXISTS(
                SELECT 1 FROM public.enrollments e
                INNER JOIN public.courses c ON c.id = e.course_id
                WHERE e.user_id = $3 AND e.workflow_state = 'active'
                  AND c.workflow_state IN ('available', 'claimed', 'created')
            ) AS has_user_active_enrollment,
            EXISTS(
                SELECT 1 FROM public.enrollments e
                INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
                WHERE e.user_id = $3 AND es.restricted_access = false
                  AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
            ) AS has_user_future_enrollment,
            EXISTS(
                SELECT 1 FROM public.context_external_tools cet
                WHERE cet.workflow_state <> 'deleted'
                  AND ((cet.context_type = 'Course' AND cet.context_id = $1)
                       OR (cet.context_type = 'Account' AND cet.context_id = $2))
                  AND cet.settings LIKE '%course_home_sub_navigation%'
            ) AS has_sub_nav_tools,
            EXISTS(
                SELECT 1 FROM public.groups g
                WHERE g.context_type = 'Course' AND g.context_id = $1
                  AND g.workflow_state <> 'deleted' AND COALESCE(g.non_collaborative, false) = false
            ) AS has_course_groups_any,
            EXISTS(
                SELECT 1 FROM public.submissions s
                INNER JOIN public.assignments a ON a.id = s.assignment_id
                WHERE a.context_type = 'Course' AND a.context_id = $1
                  AND s.user_id = $3 AND s.graded_at >= $6
                  AND s.workflow_state = 'graded'
            ) AS has_recent_feedback,
            (EXISTS(
                SELECT 1 FROM public.assignments a
                WHERE a.context_type = 'Course' AND a.context_id = $1
                  AND a.workflow_state = 'published'
                  AND a.due_at >= $4 AND a.due_at <= $5
            ) OR EXISTS(
                -- `upcoming_events` reads overridden due dates too
                SELECT 1 FROM public.assignment_overrides ao
                INNER JOIN public.assignments a ON a.id = ao.assignment_id
                WHERE a.context_type = 'Course' AND a.context_id = $1
                  AND a.workflow_state = 'published' AND ao.workflow_state = 'active'
                  AND ao.due_at_overridden AND ao.due_at >= $4 AND ao.due_at <= $5
            ) OR EXISTS(
                SELECT 1 FROM public.calendar_events ce
                WHERE ce.context_type = 'Course' AND ce.context_id = $1
                  AND ce.workflow_state = 'active'
                  AND ce.start_at >= $4 AND ce.start_at <= $5
            )) AS has_upcoming_events,
            EXISTS(
                SELECT 1 FROM public.submissions s
                INNER JOIN public.assignments a ON a.id = s.assignment_id
                WHERE a.context_type = 'Course' AND a.context_id = $1
                  AND a.workflow_state = 'published'
                  AND ((s.workflow_state = 'submitted' AND s.grade IS NULL)
                       OR (s.submission_type IS NOT NULL
                           AND (s.workflow_state = 'pending_review'
                                OR (s.workflow_state IN ('submitted', 'graded')
                                    AND (s.score IS NULL OR s.grade_matches_current_submission = false)))))
            ) AS has_todo_items",
    )
    .bind(course_id)
    .bind(account_id)
    .bind(user_id)
    .bind(now)
    .bind(one_week)
    .bind(four_weeks_ago)
    .fetch_one(pool)
    .await
}

pub async fn user_primary_email(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT path FROM public.communication_channels
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired'
         ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_sortable_name(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT sortable_name FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn pseudonym_login_count(pool: &PgPool, pseudonym_id: i64) -> Result<i32, sqlx::Error> {
    let c: Option<i32> = sqlx::query_scalar("SELECT login_count FROM public.pseudonyms WHERE id = $1")
        .bind(pseudonym_id)
        .fetch_optional(pool)
        .await?
        .flatten();
    Ok(c.unwrap_or(0))
}

pub async fn course_notifications_enabled_for_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS(
             SELECT 1 FROM public.notification_policy_overrides npo
             INNER JOIN public.communication_channels cc ON cc.id = npo.communication_channel_id
             WHERE npo.context_type = 'Course' AND npo.context_id = $1
               AND cc.user_id = $2
               AND npo.notification_id IS NULL
               AND npo.workflow_state = 'disabled'
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn course_nickname_for_user(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let val: Option<String> = sqlx::query_scalar(
        "SELECT value FROM public.user_preference_values
         WHERE user_id = $1 AND key = 'course_nicknames' AND sub_key = $2
         LIMIT 1",
    )
    .bind(user_id)
    .bind(course_id.to_string())
    .fetch_optional(pool)
    .await?;
    // `value` is serialized YAML (`--- nickname`)
    let val = val.map(|v| canvas_core::yaml::decode(&v).ok().and_then(|y| y.as_str().map(str::to_string)).unwrap_or(v));
    Ok(val.filter(|s| !s.is_empty()))
}

pub async fn course_observed_users_for_observer(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<String>, Option<String>, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT u.id, u.name, u.short_name, u.sortable_name, u.created_at
         FROM public.enrollments e
         INNER JOIN public.users u ON u.id = e.associated_user_id
         WHERE e.course_id = $1 AND e.user_id = $2
           AND e.type = 'ObserverEnrollment'
           AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
         ORDER BY u.id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn course_uuid(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT uuid FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

// ============================================================================
// Courses Index (`GET /courses`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CourseIndexEnrollmentRow {
    pub id: i64,
    pub course_id: i64,
    pub r#type: String,
    pub workflow_state: String,
    pub uuid: String,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub role_name: Option<String>,
    pub role_base_type: Option<String>,
    pub course_name: Option<String>,
    pub course_workflow_state: String,
    pub course_start_at: Option<NaiveDateTime>,
    pub course_conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub homeroom_course: bool,
    pub horizon_course: bool,
    pub term_name: Option<String>,
    pub term_start_at: Option<NaiveDateTime>,
    pub term_end_at: Option<NaiveDateTime>,
    pub is_default_term: bool,
}

pub async fn user_enrollments_for_courses_index(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<CourseIndexEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.course_id, e.type, e.workflow_state, e.uuid, e.start_at, e.end_at,
                r.name AS role_name, r.base_role_type AS role_base_type,
                c.name AS course_name, c.workflow_state AS course_workflow_state,
                c.start_at AS course_start_at, c.conclude_at AS course_conclude_at,
                c.restrict_enrollments_to_course_dates,
                COALESCE(c.homeroom_course, false) AS homeroom_course,
                COALESCE(c.horizon_course, false) AS horizon_course,
                et.name AS term_name, et.start_at AS term_start_at, et.end_at AS term_end_at,
                (et.sis_source_id IS NULL AND et.name = 'Default Term') AS is_default_term
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         LEFT JOIN public.roles r ON r.id = e.role_id
         LEFT JOIN public.enrollment_terms et ON et.id = c.enrollment_term_id
         WHERE e.user_id = $1
           AND e.workflow_state <> 'deleted'
           AND c.workflow_state <> 'deleted'
         ORDER BY e.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_favorite_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT context_id FROM public.favorites
         WHERE user_id = $1 AND context_type = 'Course'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_has_visible_groups(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.group_memberships gm
            INNER JOIN public.groups g ON g.id = gm.group_id
            WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted'
              AND g.workflow_state <> 'deleted'
              AND COALESCE(g.non_collaborative, false) = false
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn user_feed_uuid(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT uuid FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn course_prior_users_count(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(DISTINCT user_id) FROM public.enrollments
         WHERE course_id = $1 AND workflow_state = 'completed'
           AND type <> 'StudentViewEnrollment'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

#[derive(FromRow)]
pub struct RosterService {
    pub user_id: i64,
    pub name: String,
    #[sqlx(flatten)]
    pub service: crate::users_rows::UserServiceRow,
}

/// ContextController#roster_user_services orders opted-in users by sortable name.
pub async fn roster_services(pool: &PgPool, course_id: i64) -> Result<Vec<RosterService>, sqlx::Error> {
    visible_roster_services(pool, course_id, false).await
}

pub async fn group_roster_services(pool: &PgPool, group_id: i64) -> Result<Vec<RosterService>, sqlx::Error> {
    visible_roster_services(pool, group_id, true).await
}

async fn visible_roster_services(pool: &PgPool, id: i64, group: bool) -> Result<Vec<RosterService>, sqlx::Error> {
    let membership = if group {
        "u.workflow_state <> 'deleted' AND EXISTS (
             SELECT 1 FROM public.group_memberships m WHERE m.user_id = u.id
               AND m.group_id = $1 AND m.workflow_state <> 'deleted'
         )"
    } else {
        "EXISTS (
             SELECT 1 FROM public.enrollments e WHERE e.user_id = u.id
               AND e.course_id = $1 AND e.workflow_state <> 'deleted'
         )"
    };
    sqlx::query_as(&format!(
        r#"SELECT u.id AS user_id, COALESCE(u.name, '') AS name,
                  s.id, s.service, s.type, s.service_user_id, s.service_user_url, s.service_user_name, s.visible
           FROM public.users u JOIN public.user_services s ON s.user_id = u.id
           WHERE u.show_user_services AND {membership}
           ORDER BY u.sortable_name COLLATE "public"."und-u-kn-true", u.id, s.id"#,
    ))
    .bind(id)
    .fetch_all(pool)
    .await
}

pub async fn course_has_user_services(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.user_services us
            WHERE us.user_id = $2
         ) OR EXISTS(
            SELECT 1 FROM public.enrollments e
            INNER JOIN public.users u ON u.id = e.user_id
            INNER JOIN public.user_services us ON us.user_id = u.id
            WHERE e.course_id = $1 AND e.workflow_state <> 'deleted'
              AND u.show_user_services = true
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_graded_student_submissions(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.submissions s
            INNER JOIN public.assignments a ON a.id = s.assignment_id
            WHERE a.context_type = 'Course' AND a.context_id = $1
              AND a.workflow_state <> 'deleted'
              AND s.workflow_state = 'graded'
              AND s.grade IS NOT NULL
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_active_or_invited_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1
              AND workflow_state IN ('invited', 'creation_pending')
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn set_course_workflow_state(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    course_id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses
         SET workflow_state = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(course_id)
    .bind(workflow_state)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map(drop)
}

#[derive(Clone, Debug, Default)]
pub struct CourseStatisticsCounts {
    pub file_count: i64,
    pub files_size: i64,
    pub media_file_count: i64,
    pub media_files_size: i64,
    /// `@context.quizzes.active.count`
    pub quiz_count: i64,
    /// each active quiz's `quiz_data` column, still YAML
    pub quiz_data: Vec<Option<String>>,
    /// `Quizzes::QuizSubmission.where(quiz_id: @context.quizzes.active).count`
    pub quiz_submission_count: i64,
    pub total_topics: i64,
    pub total_entries: i64,
    pub assignments_total: i64,
    pub submittable_assignments: i64,
    pub assignment_groups: i64,
    pub course_rubrics: i64,
    pub all_rubrics: i64,
    pub active_students: i64,
    pub inactive_students: i64,
    pub has_quizzes: bool,
    pub total_submissions: i64,
    pub a_upload: i64,
    pub s_upload: i64,
    pub a_text: i64,
    pub s_text: i64,
    pub a_url: i64,
    pub s_url: i64,
    pub a_quiz: i64,
    pub s_quiz: i64,
    pub a_disc: i64,
    pub s_disc: i64,
    pub a_annot: i64,
    pub s_annot: i64,
}

pub async fn course_statistics_counts(
    pool: &PgPool,
    course_id: i64,
) -> Result<CourseStatisticsCounts, sqlx::Error> {
    let (file_count, files_size): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(id), COALESCE(SUM(size), 0)::bigint FROM public.attachments
         WHERE context_id = $1 AND context_type = 'Course'
           AND root_attachment_id IS NULL AND file_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let (media_file_count, media_files_size): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(id), COALESCE(SUM(max_size), 0)::bigint FROM public.media_objects
         WHERE context_id = $1 AND context_type = 'Course'
           AND attachment_id IS NULL AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let quiz_data: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT quiz_data FROM public.quizzes
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let has_quizzes = !quiz_data.is_empty();
    let quiz_count = quiz_data.len() as i64;
    let quiz_submission_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.quiz_submissions
         WHERE quiz_id IN (SELECT id FROM public.quizzes
                           WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let total_topics: i64 = sqlx::query_scalar(
        "SELECT COUNT(id) FROM public.discussion_topics
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let total_entries: i64 = sqlx::query_scalar(
        "SELECT COUNT(de.id) FROM public.discussion_entries de
         INNER JOIN public.discussion_topics dt ON dt.id = de.discussion_topic_id
         WHERE dt.context_id = $1 AND dt.context_type = 'Course'
           AND dt.workflow_state <> 'deleted' AND de.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let assignment_groups: i64 = sqlx::query_scalar(
        "SELECT COUNT(id) FROM public.assignment_groups
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let course_rubrics: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT rubric_id) FROM public.rubric_associations
         WHERE context_id = $1 AND context_type = 'Course'
           AND workflow_state <> 'deleted' AND bookmarked = TRUE",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let all_rubrics: i64 = sqlx::query_scalar(
        "SELECT COUNT(id) FROM public.rubrics
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let active_students: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT user_id) FROM public.enrollments
         WHERE course_id = $1 AND type = 'StudentEnrollment' AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let inactive_students: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT user_id) FROM public.enrollments
         WHERE course_id = $1 AND type = 'StudentEnrollment'
           AND workflow_state IN ('invited', 'creation_pending')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let assign_types: Vec<(Option<String>, i64)> = sqlx::query_as(
        "SELECT submission_types, COUNT(id) FROM public.assignments
         WHERE context_id = $1 AND context_type = 'Course'
           AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'importing')
         GROUP BY submission_types",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let mut st = CourseStatisticsCounts {
        file_count,
        files_size,
        media_file_count,
        media_files_size,
        quiz_count,
        quiz_data,
        quiz_submission_count,
        total_topics,
        total_entries,
        assignment_groups,
        course_rubrics,
        all_rubrics,
        active_students,
        inactive_students,
        has_quizzes,
        ..Default::default()
    };

    for (types_opt, cnt) in assign_types {
        st.assignments_total += cnt;
        let types_str = types_opt.as_deref().unwrap_or("");
        let expects = types_str.split(',').any(|t| {
            !matches!(t, "" | "none" | "not_graded" | "on_paper" | "wiki_page")
        });
        if expects {
            st.submittable_assignments += cnt;
        }
        for t in types_str.split(',') {
            match t {
                "online_upload" => st.a_upload += cnt,
                "online_text_entry" => st.a_text += cnt,
                "online_url" => st.a_url += cnt,
                "online_quiz" => st.a_quiz += cnt,
                "discussion_topic" => st.a_disc += cnt,
                "student_annotation" => st.a_annot += cnt,
                _ => {}
            }
        }
    }

    let sub_types: Vec<(Option<String>, i64)> = sqlx::query_as(
        "SELECT s.submission_type, COUNT(s.id) FROM public.submissions s
         INNER JOIN public.assignments a ON a.id = s.assignment_id
         WHERE a.context_id = $1 AND a.context_type = 'Course'
           AND s.submission_type IS NOT NULL AND s.workflow_state <> 'deleted'
         GROUP BY s.submission_type",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    for (t_opt, cnt) in sub_types {
        st.total_submissions += cnt;
        match t_opt.as_deref() {
            Some("online_upload") => st.s_upload += cnt,
            Some("online_text_entry") => st.s_text += cnt,
            Some("online_url") => st.s_url += cnt,
            Some("online_quiz") => st.s_quiz += cnt,
            Some("discussion_topic") => st.s_disc += cnt,
            Some("student_annotation") => st.s_annot += cnt,
            _ => {}
        }
    }

    Ok(st)
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseEnrollmentBasic {
    pub id: i64,
    pub user_id: i64,
    pub r#type: String,
    pub workflow_state: String,
    pub sis_batch_id: Option<i64>,
}

pub async fn course_enrollment_by_id(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<CourseEnrollmentBasic>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, type, workflow_state, sis_batch_id
         FROM public.enrollments
         WHERE course_id = $1 AND id = $2",
    )
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn user_has_active_email(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.communication_channels
            WHERE user_id = $1 AND path_type = 'email' AND workflow_state = 'active'
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseRosterGroupRow {
    pub id: i64,
    pub name: String,
    pub workflow_state: String,
    pub non_collaborative: bool,
    pub category_name: Option<String>,
}

pub async fn course_active_groups_for_roster(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<CourseRosterGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, COALESCE(g.name, '') AS name, g.workflow_state,
                COALESCE(g.non_collaborative, FALSE) AS non_collaborative,
                gc.name AS category_name
         FROM public.groups g
         LEFT JOIN public.group_categories gc ON gc.id = g.group_category_id
         WHERE g.context_type = 'Course'
           AND g.context_id = $1
           AND g.workflow_state <> 'deleted'
         ORDER BY g.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CustomCourseRoleRow {
    pub id: i64,
    pub account_id: i64,
    pub name: String,
    pub base_role_type: String,
    pub workflow_state: String,
}

pub async fn account_chain_custom_course_roles(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<Vec<CustomCourseRoleRow>, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, account_id, COALESCE(name, '') AS name, base_role_type, workflow_state
         FROM public.roles
         WHERE account_id = ANY($1)
           AND workflow_state = 'active'
           AND base_role_type IN (
             'StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment',
             'DesignerEnrollment', 'ObserverEnrollment'
           )
         ORDER BY array_position($1, account_id), id",
    )
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_custom_role_counts(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    vis: &Visibility,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT e.role_id, COUNT(DISTINCT e.user_id)
         FROM public.enrollments e
         JOIN public.roles r ON r.id = e.role_id
         JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.workflow_state IN ('active', 'invited', 'creation_pending')
           AND NOT (r.workflow_state = 'built_in' AND r.root_account_id = $2)
           AND u.workflow_state <> 'deleted'
           AND e.type <> 'StudentViewEnrollment'
           AND {}
         GROUP BY e.role_id",
        vis.clause(3)
    )
    )
    .bind(course_id)
    .bind(root_account_id)
    .bind(vis.ids())
    .fetch_all(pool)
    .await
}

pub async fn course_active_module_batch_progress_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.progresses
         WHERE context_type = 'Course'
           AND context_id = $1
           AND tag = 'context_module_batch_update'
           AND workflow_state IN ('queued', 'running')
         ORDER BY id
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_pref_bool(
    pool: &PgPool,
    user_id: i64,
    key: &str,
) -> Result<bool, sqlx::Error> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT preferences FROM public.users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some(Some(prefs)) = raw else {
        return Ok(false);
    };
    let Ok(val) = canvas_core::yaml::decode(&prefs) else {
        return Ok(false);
    };
    let Some(entry) = val.get(key) else {
        return Ok(false);
    };
    // `get_preference` reads the `user_preference_values` row for `:external`
    if matches!(entry, canvas_core::yaml::Value::Symbol(s) if s == "external") {
        let row: Option<Option<String>> = sqlx::query_scalar(
            "SELECT value FROM public.user_preference_values \
             WHERE user_id = $1 AND key = $2 AND sub_key IS NULL LIMIT 1",
        )
        .bind(user_id)
        .bind(key)
        .fetch_optional(pool)
        .await?;
        let Some(v) = row.flatten().and_then(|r| canvas_core::yaml::decode(&r).ok()) else {
            return Ok(false);
        };
        return Ok(matches!(v, canvas_core::yaml::Value::Bool(true)));
    }
    Ok(matches!(entry, canvas_core::yaml::Value::Bool(true))
        || entry.as_str().is_some_and(|s| s == "true" || s == "1"))
}

pub async fn course_dialog_wiki_pages(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT wp.id, COALESCE(wp.title, '')
         FROM public.wiki_pages wp
         JOIN public.courses c ON c.wiki_id = wp.wiki_id
         WHERE c.id = $1 AND wp.workflow_state <> 'deleted'
         ORDER BY LOWER(COALESCE(wp.title, '')), wp.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_dialog_folders(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, ''), parent_folder_id
         FROM public.folders
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY LOWER(COALESCE(name, '')), id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_dialog_quizzes(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(title, ''), 'quiz'::text
         FROM public.quizzes
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY LOWER(COALESCE(title, '')), id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_dialog_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '')
         FROM public.assignment_groups
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position NULLS LAST, LOWER(COALESCE(name, '')), id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_dialog_assignments(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(title, ''), assignment_group_id
         FROM public.assignments
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state <> 'deleted'
           AND assignment_group_id IS NOT NULL
         ORDER BY position NULLS LAST, LOWER(COALESCE(title, '')), id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_dialog_discussions(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(title, '')
         FROM public.discussion_topics
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state <> 'deleted'
           AND type IS NULL
         ORDER BY LOWER(COALESCE(title, '')), id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Tabs plugin filter & UserSearch for `courses#users`
// ============================================================================

/// Like `nav_tabs::unported_tab_sources`, but ignores `grade_export` and
/// `canvadocs` plugin settings which do not add or modify course/account/group
/// navigation tabs.
pub async fn unported_tab_sources_for_courses_tabs(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.lti_message_handlers)
             OR EXISTS (SELECT 1 FROM public.plugin_settings
                        WHERE disabled IS NOT TRUE
                          AND name NOT IN ('grade_export', 'canvadocs'))",
    )
    .fetch_one(pool)
    .await
}

/// Whether any live external tool anywhere has the Studio domain. With none,
/// `Course#has_studio_integration?` is false for every course.
pub async fn any_studio_tool(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.context_external_tools
                        WHERE domain = 'arc.instructure.com' AND workflow_state <> 'deleted')",
    )
    .fetch_one(pool)
    .await
}

/// Validate the same association used by YoutubeMigrationService. Entries
/// and questions are looked up directly, not through course associations.
pub async fn youtube_resource_exists(
    pool: &PgPool, course_id: i64, kind: &str, id: i64,
) -> Result<bool, sqlx::Error> {
    let (table, scope) = match kind {
        "WikiPage" => ("wiki_pages", ""),
        "Quizzes::Quiz" => ("quizzes", ""),
        "Assignment" => ("assignments", " AND type = 'Assignment'"),
        "CalendarEvent" => ("calendar_events", " AND workflow_state <> 'cancelled'"),
        "DiscussionTopic" | "Announcement" => ("discussion_topics", " AND workflow_state <> 'deleted'"),
        "DiscussionEntry" => ("discussion_entries", ""),
        "Quizzes::QuizQuestion" => ("quiz_questions", ""),
        "AssessmentQuestion" => ("assessment_questions", ""),
        _ => return Ok(false),
    };
    let global = matches!(kind, "DiscussionEntry" | "Quizzes::QuizQuestion" | "AssessmentQuestion");
    let context = if global { "" } else { " AND context_type = 'Course' AND context_id = $2" };
    let sql = format!("SELECT EXISTS(SELECT 1 FROM public.{table} WHERE id = $1{context}{scope})");
    let mut query = sqlx::query_scalar(&sql).bind(id);
    if !global {
        query = query.bind(course_id);
    }
    query.fetch_one(pool).await
}

/// Prefer the requested course scan, then the first waiting scan to reset.
/// Serialize concurrent callbacks so the second merge sees the first one.
pub async fn youtube_scan_for_update(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    scan_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.progresses
          WHERE tag = 'youtube_embed_scan' AND context_type = 'Course' AND context_id = $1
            AND (id = $2 OR workflow_state = 'waiting_for_external_tool')
          ORDER BY (id = $2) DESC, id LIMIT 1 FOR UPDATE",
    )
    .bind(course_id)
    .bind(scan_id)
    .fetch_optional(conn)
    .await
}

/// `course.assignments.active.where(id:)` (`ORDER BY created_at`):
/// `(id, created_at)`.
pub async fn course_active_assignments_by_created(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<(i64, chrono::NaiveDateTime)>, sqlx::Error> {
    // the SQL Rails issues (whole rows, no tie-breaker), so created_at ties
    // come back in the order Postgres hands Rails
    #[derive(sqlx::FromRow)]
    struct Row {
        id: i64,
        created_at: chrono::NaiveDateTime,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT assignments.* FROM public.assignments
         WHERE assignments.type = 'Assignment' AND assignments.context_id = $1
           AND assignments.context_type = 'Course' AND assignments.workflow_state <> 'deleted'
           AND assignments.id = ANY($2)
         ORDER BY assignments.created_at",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.created_at)).collect())
}

/// `Account#get_course_role_by_name(name)` -> role id if it is a course role.
pub async fn course_role_id_by_name(
    pool: &PgPool,
    root_account_id: i64,
    account_chain_ids: &[i64],
    name: &str,
) -> Result<Option<i64>, sqlx::Error> {
    const COURSE_BASE: &str =
        "('StudentEnrollment','TeacherEnrollment','TaEnrollment','DesignerEnrollment','ObserverEnrollment')";
    if let Some((id, base)) = sqlx::query_as::<_, (i64, String)>(
        "SELECT id, base_role_type FROM public.roles
         WHERE workflow_state = 'built_in' AND root_account_id = $1 AND name = $2
         ORDER BY id LIMIT 1",
    )
    .bind(root_account_id)
    .bind(name)
    .fetch_optional(pool)
    .await?
    {
        let is_course = matches!(
            base.as_str(),
            "StudentEnrollment"
                | "TeacherEnrollment"
                | "TaEnrollment"
                | "DesignerEnrollment"
                | "ObserverEnrollment"
        );
        return Ok(is_course.then_some(id));
    }
    sqlx::query_scalar(&format!(
        "SELECT id FROM public.roles
         WHERE workflow_state IN ('active', 'inactive')
           AND account_id = ANY($1)
           AND name = $2
           AND base_role_type IN {COURSE_BASE}
         ORDER BY CASE WHEN workflow_state = 'active' THEN 0 ELSE 1 END, id
         LIMIT 1"
    ))
    .bind(account_chain_ids)
    .bind(name)
    .fetch_optional(pool)
    .await
}

/// `Role.get_role_by_id(id)` for a list of numeric ids.
pub async fn existing_role_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM public.roles WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub struct RosterSearchQuery<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub roster: crate::serializer_rows::Roster,
    pub visibility: &'a crate::serializer_rows::Visibility,
    pub states: Option<&'a [String]>,
    pub types: Option<&'a [String]>,
    pub role_ids: Option<&'a [i64]>,
    pub section_ids: Option<&'a [i64]>,
    pub diff_tag_ids: Option<&'a [i64]>,
    pub user_ids: Option<&'a [i64]>,
    pub user_uuids: Option<&'a [String]>,
    pub search_pattern: Option<&'a str>,
    pub search_id: Option<i64>,
    pub search_login: bool,
    pub search_sis: bool,
    pub search_email: bool,
    pub sort: &'a str,
    pub desc: bool,
    pub limit: i64,
    pub offset: i64,
    /// `best_unicode_collation_key`'s collation for the request's locale
    /// (`und-u-kn-true` in English); a fixed name, never request text.
    pub collation: &'static str,
}

fn roster_search_where(q: &RosterSearchQuery<'_>) -> (String, Vec<i64>) {
    use crate::serializer_rows::{Roster, Visibility};
    let roster = match q.roster {
        Roster::All => "TRUE",
        Roster::AllCurrent => "e.workflow_state NOT IN ('rejected', 'completed', 'deleted')",
        Roster::Current => "e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    };
    const LIMITED: &str =
        "e.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment')";
    let (vis, vis_ids): (String, Vec<i64>) = match q.visibility {
        Visibility::Full => ("TRUE".into(), vec![]),
        Visibility::Sections(s) => ("e.course_section_id = ANY($6)".into(), s.clone()),
        Visibility::SectionsLimited(s) => (format!("e.course_section_id = ANY($6) AND {LIMITED}"), s.clone()),
        Visibility::Limited => (LIMITED.into(), vec![]),
        Visibility::Restricted(u) => ("e.user_id = ANY($6)".into(), u.clone()),
    };
    let sql = format!(
        "u.id IN (
           SELECT e.user_id FROM public.enrollments e
           WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' AND {roster}
             AND ($2::text[] IS NULL OR e.workflow_state = ANY($2))
             AND ($3::text[] IS NULL OR e.type = ANY($3))
             AND ($4::int8[] IS NULL OR e.role_id = ANY($4))
             AND ($5::int8[] IS NULL OR e.course_section_id = ANY($5))
             AND ($6::int8[] IS NOT NULL) AND {vis}
         )
         AND ($7::int8[] IS NULL OR u.id IN (
           SELECT gm.user_id FROM public.group_memberships gm
           JOIN public.groups g ON g.id = gm.group_id
           WHERE gm.workflow_state = 'accepted'
             AND g.workflow_state <> 'deleted'
             AND g.non_collaborative
             AND g.context_type = 'Course' AND g.context_id = $1
             AND g.id = ANY($7)
         ))
         AND ($8::int8[] IS NULL OR u.id = ANY($8))
         AND ($9::text[] IS NULL OR u.uuid = ANY($9))
         AND ($10::text IS NULL OR (
           (COALESCE(LOWER(u.name), '') || ' ' || COALESCE(LOWER(u.short_name), '')) LIKE $10
           OR ($11::int8 IS NOT NULL AND u.id = $11)
           OR ($12 AND EXISTS (
             SELECT 1 FROM public.pseudonyms p
             WHERE p.user_id = u.id AND p.account_id = $15 AND p.workflow_state = 'active'
               AND LOWER(p.unique_id) LIKE $10
           ))
           OR ($13 AND EXISTS (
             SELECT 1 FROM public.pseudonyms p
             WHERE p.user_id = u.id AND p.account_id = $15 AND p.workflow_state IN ('active', 'suspended')
               AND (LOWER(p.sis_user_id) LIKE $10 OR LOWER(p.integration_id) LIKE $10)
           ))
           OR ($14 AND EXISTS (
             SELECT 1 FROM public.communication_channels cc
             WHERE cc.user_id = u.id AND cc.workflow_state IN ('active', 'unconfirmed')
               AND cc.path_type = 'email' AND LOWER(cc.path) LIKE $10
           ))
         ))"
    );
    (sql, vis_ids)
}

/// Full `UserSearch.scope_for` / `UserSearch.for_user_in_context` for courses.
pub async fn roster_search_page(
    pool: &PgPool,
    q: &RosterSearchQuery<'_>,
) -> Result<Vec<i64>, sqlx::Error> {
    let (where_sql, vis_ids) = roster_search_where(q);
    let coll = q.collation;
    let order_tail = if q.desc { " DESC NULLS LAST, u.id DESC" } else { " ASC, u.id ASC" };
    let dir = if q.desc { "DESC" } else { "ASC" };
    let order_sql = match q.sort {
        "name" => format!(
            "ORDER BY (u.name COLLATE public.\"{coll}\") {dir}, u.id {dir}"
        ),
        "id" => format!("ORDER BY u.id {dir}"),
        "email" => format!(
            "ORDER BY (SELECT path FROM public.communication_channels cc
                       WHERE cc.user_id = u.id AND cc.path_type = 'email'
                         AND cc.workflow_state <> 'retired'
                       ORDER BY cc.position ASC LIMIT 1){order_tail}"
        ),
        "sis_id" | "integration_id" => {
            let col = if q.sort == "sis_id" { "sis_user_id" } else { "integration_id" };
            format!(
                "ORDER BY (SELECT p.{col} FROM public.pseudonyms p
                           WHERE p.user_id = u.id AND p.account_id = $15
                           ORDER BY p.workflow_state,
                                    CASE WHEN p.sis_user_id IS NOT NULL THEN 0 ELSE 1 END,
                                    (p.unique_id COLLATE public.\"{coll}\"),
                                    p.position
                           LIMIT 1){order_tail}"
            )
        }
        "login_id" => format!(
            "ORDER BY (SELECT p.unique_id FROM public.pseudonyms p
                       WHERE p.user_id = u.id AND p.workflow_state <> 'deleted' AND p.account_id = $15
                       ORDER BY p.workflow_state,
                                CASE WHEN p.sis_user_id IS NOT NULL THEN 0 ELSE 1 END,
                                (p.unique_id COLLATE public.\"{coll}\"),
                                p.position
                       LIMIT 1){order_tail}"
        ),
        "total_activity_time" => format!(
            "ORDER BY (SELECT MAX(e2.total_activity_time) FROM public.enrollments e2
                       WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted' AND e2.course_id = $1){order_tail}"
        ),
        "last_activity_at" => {
            let rev = if q.desc {
                " ASC NULLS LAST, u.id DESC"
            } else {
                " DESC NULLS LAST, u.id ASC"
            };
            let inner_dir = if q.desc { "ASC" } else { "DESC" };
            format!(
                "ORDER BY (SELECT e2.last_activity_at FROM public.enrollments e2
                           WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted'
                             AND e2.type <> 'ObserverEnrollment' AND e2.course_id = $1
                           ORDER BY e2.last_activity_at {inner_dir} NULLS LAST LIMIT 1){rev}"
            )
        }
        "section_name" => format!(
            "ORDER BY (SELECT cs.name FROM public.enrollments e2
                       LEFT JOIN public.course_sections cs ON e2.course_section_id = cs.id
                       WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted'
                         AND e2.type <> 'ObserverEnrollment' AND e2.course_id = $1
                       ORDER BY cs.name {dir} NULLS LAST LIMIT 1){order_tail}"
        ),
        "role" => format!(
            "ORDER BY (SELECT CASE
                         WHEN e2.type = 'TeacherEnrollment' THEN 0
                         WHEN e2.type = 'TaEnrollment' THEN 1
                         WHEN e2.type = 'StudentEnrollment' THEN 2
                         WHEN e2.type = 'ObserverEnrollment' THEN 3
                         WHEN e2.type = 'DesignerEnrollment' THEN 4
                         ELSE NULL END AS r
                       FROM public.enrollments e2
                       WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted' AND e2.course_id = $1
                       ORDER BY r {dir} NULLS LAST LIMIT 1){order_tail}"
        ),
        "last_login" => format!(
            "ORDER BY (SELECT MAX(p.current_login_at) FROM public.pseudonyms p
                       WHERE p.user_id = u.id AND p.account_id = $15 AND p.workflow_state = 'active'){order_tail}"
        ),
        _ => format!(
            "ORDER BY (u.sortable_name COLLATE public.\"{coll}\") {dir}, u.id {dir}"
        ),
    };
    let sql = format!(
        "SELECT u.id FROM public.users u
         WHERE {where_sql}
         {order_sql}
         LIMIT $16 OFFSET $17"
    );
    sqlx::query_scalar(&sql)
        .bind(q.course_id)
        .bind(q.states)
        .bind(q.types)
        .bind(q.role_ids)
        .bind(q.section_ids)
        .bind(&vis_ids)
        .bind(q.diff_tag_ids)
        .bind(q.user_ids)
        .bind(q.user_uuids)
        .bind(q.search_pattern)
        .bind(q.search_id)
        .bind(q.search_login)
        .bind(q.search_sis)
        .bind(q.search_email)
        .bind(q.root_account_id)
        .bind(q.limit)
        .bind(q.offset)
        .fetch_all(pool)
        .await
}

/// Position (1-based count) of `target_user_id` by `sortable_name` in the roster query
/// (`CoursesController#users` `params[:user_id]` page calculation).
pub async fn roster_user_position(
    pool: &PgPool,
    q: &RosterSearchQuery<'_>,
    target_user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let (where_sql, vis_ids) = roster_search_where(q);
    let coll = q.collation;
    let sortable: Option<String> = sqlx::query_scalar(&format!(
        "SELECT u.sortable_name FROM public.users u WHERE u.id = $16 AND {where_sql} LIMIT 1"
    ))
    .bind(q.course_id)
    .bind(q.states)
    .bind(q.types)
    .bind(q.role_ids)
    .bind(q.section_ids)
    .bind(&vis_ids)
    .bind(q.diff_tag_ids)
    .bind(q.user_ids)
    .bind(q.user_uuids)
    .bind(q.search_pattern)
    .bind(q.search_id)
    .bind(q.search_login)
    .bind(q.search_sis)
    .bind(q.search_email)
    .bind(q.root_account_id)
    .bind(target_user_id)
    .fetch_optional(pool)
    .await?;
    let Some(target_sortable) = sortable else {
        return Ok(None);
    };
    let pos: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(DISTINCT u.id) FROM public.users u
         WHERE {where_sql}
           AND (u.sortable_name COLLATE public.\"{coll}\")
               <= ($16::text COLLATE public.\"{coll}\")"
    ))
    .bind(q.course_id)
    .bind(q.states)
    .bind(q.types)
    .bind(q.role_ids)
    .bind(q.section_ids)
    .bind(&vis_ids)
    .bind(q.diff_tag_ids)
    .bind(q.user_ids)
    .bind(q.user_uuids)
    .bind(q.search_pattern)
    .bind(q.search_id)
    .bind(q.search_login)
    .bind(q.search_sis)
    .bind(q.search_email)
    .bind(q.root_account_id)
    .bind(&target_sortable)
    .fetch_one(pool)
    .await?;
    Ok(Some(pos))
}

/// `ObserverEnrollment.observed_enrollments_for_enrollments`: active student enrollments
/// for `(course_id, associated_user_id)` pairs.
pub async fn observed_student_course_enrollments(
    pool: &PgPool,
    course_ids: &[i64],
    student_user_ids: &[i64],
    active_by_date: bool,
) -> Result<Vec<UserCourseEnrollment>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let date_clause = if active_by_date {
        "AND st.state = 'active' AND (st.restricted_access IS NULL OR NOT st.restricted_access)"
    } else {
        ""
    };
    sqlx::query_as(&format!(
        "SELECT e.id, e.course_id, e.user_id, e.root_account_id, e.course_section_id,
                e.role_id, COALESCE(r.name, e.type) AS role_name, e.type AS kind,
                e.workflow_state, e.associated_user_id,
                st.state AS state_based_on_date, st.restricted_access,
                c.workflow_state AS course_workflow_state,
                c.account_id AS course_account_id, c.name AS course_name,
                c.homeroom_course AS course_homeroom, c.settings AS course_settings
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         LEFT JOIN public.roles r ON r.id = e.role_id
         LEFT JOIN public.enrollment_states st ON st.enrollment_id = e.id
         WHERE e.type = 'StudentEnrollment'
           AND e.workflow_state = 'active'
           AND (e.course_id, e.user_id) IN (SELECT * FROM UNNEST($1::int8[], $2::int8[]))
           {date_clause}
         ORDER BY e.id ASC"
    ))
    .bind(course_ids)
    .bind(student_user_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Course update & copy helpers
// ============================================================================

pub async fn enrollment_term_exists_in_root(
    pool: &PgPool,
    root_account_id: i64,
    term_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.enrollment_terms
           WHERE root_account_id = $1 AND id = $2 AND workflow_state <> 'deleted'
         )",
    )
    .bind(root_account_id)
    .bind(term_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_any_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $1)",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_active_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.enrollments
           WHERE course_id = $1 AND workflow_state = 'active'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_student_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.enrollments
           WHERE course_id = $1
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_is_templated_in_any_account(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.accounts
           WHERE course_template_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_course_paces(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.course_paces
           WHERE course_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn sis_course_id_taken(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.courses
           WHERE root_account_id = $1
             AND sis_source_id = $2
             AND id <> $3
             AND workflow_state <> 'deleted'
         )",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_course_id)
    .fetch_one(pool)
    .await
}

pub async fn lock_course_announcements(
    conn: &mut PgConnection,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE discussion_topics
         SET locked = true, updated_at = $2
         WHERE context_type = 'Course' AND context_id = $1
           AND type = 'Announcement' AND workflow_state <> 'deleted'
           AND (locked IS NULL OR NOT locked)",
    )
    .bind(course_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `Course#export_warnings`: inactive grading scheme on course or active assignments.
pub async fn course_export_warnings(
    pool: &PgPool,
    course_id: i64,
    grading_standard_id: Option<i64>,
) -> Result<Vec<String>, sqlx::Error> {
    let mut warnings = Vec::new();
    if let Some(gs_id) = grading_standard_id {
        let active: Option<bool> = sqlx::query_scalar(
            "SELECT workflow_state = 'active' FROM public.grading_standards WHERE id = $1",
        )
        .bind(gs_id)
        .fetch_optional(pool)
        .await?;
        if active == Some(false) {
            warnings.push(
                "The course is associated with an archived or deleted grading scheme and the grading scheme may not be exported.".into(),
            );
        }
    }
    let inactive_asg_gs: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.assignments a
           JOIN public.grading_standards gs ON gs.id = a.grading_standard_id
           WHERE a.context_type = 'Course' AND a.context_id = $1
             AND a.workflow_state <> 'deleted'
             AND gs.workflow_state <> 'active'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if inactive_asg_gs {
        warnings.push(
            "Some assignments are associated with an archived or deleted grading scheme and the grading scheme may not be exported.".into(),
        );
    }
    Ok(warnings)
}

pub async fn course_has_quiz_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_chain_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.context_external_tools
           WHERE tool_id = 'Quizzes 2'
             AND workflow_state NOT IN ('deleted', 'disabled')
             AND (
               (context_type = 'Course' AND context_id = $1)
               OR (context_type = 'Account' AND context_id = ANY($2))
             )
         )",
    )
    .bind(course_id)
    .bind(account_chain_ids)
    .fetch_one(pool)
    .await
}

pub async fn root_account_active_terms(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<(i64, String, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, ''), start_at
         FROM public.enrollment_terms
         WHERE root_account_id = $1 AND workflow_state = 'active'
         ORDER BY start_at ASC NULLS FIRST, id ASC",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

pub async fn find_mcc_subaccount_by_id_or_name(
    pool: &PgPool,
    root_account_id: i64,
    settings_id: Option<i64>,
) -> Result<Option<i64>, sqlx::Error> {
    if let Some(aid) = settings_id {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM public.accounts
             WHERE id = $1 AND root_account_id = $2 AND workflow_state <> 'deleted' LIMIT 1",
        )
        .bind(aid)
        .bind(root_account_id)
        .fetch_optional(pool)
        .await?;
        if found.is_some() {
            return Ok(found);
        }
    }
    sqlx::query_scalar(
        "SELECT id FROM public.accounts
         WHERE parent_account_id = $1 AND root_account_id = $1
           AND name = 'Manually-Created Courses' AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// Course destroy / conclude & CourseProgress helpers
// ============================================================================

/// `Course#destroy` (`destroy`: gradebook filters go and `deleted_at` is
/// set), or a bare `process_event(:delete)` from courses#update.
pub async fn delete_course_in_tx(
    conn: &mut PgConnection,
    course_id: i64,
    destroy: bool,
    clear_sis: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if destroy {
        sqlx::query("DELETE FROM gradebook_filters WHERE course_id = $1")
            .bind(course_id)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query(
        "UPDATE lti_context_controls
         SET workflow_state = 'deleted_with_context', updated_at = $2
         WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE courses
         SET workflow_state = 'deleted', sis_source_id = CASE WHEN $4 THEN NULL ELSE sis_source_id END,
             deleted_at = CASE WHEN $3 THEN $2 ELSE deleted_at END, updated_at = $2
         WHERE id = $1",
    )
    .bind(course_id)
    .bind(now)
    .bind(destroy)
    .bind(clear_sis)
    .execute(&mut *conn)
    .await
    .map(drop)
}

pub async fn conclude_course_in_tx(
    conn: &mut PgConnection,
    course_id: i64,
    grading_standard_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if let Some(gs_id) = grading_standard_id {
        sqlx::query(
            "UPDATE courses
             SET stuck_sis_fields = CASE WHEN conclude_at IS NULL THEN array_to_string(ARRAY(SELECT DISTINCT f COLLATE \"C\" FROM unnest(string_to_array(COALESCE(stuck_sis_fields, ''), ',') || ARRAY['conclude_at']) f WHERE f <> '' ORDER BY 1), ',') ELSE stuck_sis_fields END,
                 conclude_at = COALESCE(conclude_at, $3), workflow_state = 'completed', grading_standard_id = $2, updated_at = $3
             WHERE id = $1",
        )
        .bind(course_id)
        .bind(gs_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
    } else {
        sqlx::query(
            "UPDATE courses
             SET stuck_sis_fields = CASE WHEN conclude_at IS NULL THEN array_to_string(ARRAY(SELECT DISTINCT f COLLATE \"C\" FROM unnest(string_to_array(COALESCE(stuck_sis_fields, ''), ',') || ARRAY['conclude_at']) f WHERE f <> '' ORDER BY 1), ',') ELSE stuck_sis_fields END,
                 conclude_at = COALESCE(conclude_at, $2), workflow_state = 'completed', updated_at = $2
             WHERE id = $1",
        )
        .bind(course_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleProgressRow {
    pub user_id: i64,
    pub context_module_id: i64,
    pub workflow_state: Option<String>,
    pub requirements_met: Option<String>,
    pub current_position: Option<i32>,
    pub completed_at: Option<NaiveDateTime>,
}

pub async fn course_module_progressions_for_users(
    pool: &PgPool,
    module_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<ModuleProgressRow>, sqlx::Error> {
    if module_ids.is_empty() || user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT user_id, context_module_id, workflow_state, requirements_met,
                current_position, completed_at
         FROM public.context_module_progressions
         WHERE context_module_id = ANY($1) AND user_id = ANY($2)
         ORDER BY id ASC",
    )
    .bind(module_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active content tags `(id, context_module_id, position)` for a course's active modules.
pub async fn course_active_module_tags_positions(
    pool: &PgPool,
    course_id: i64,
    module_ids: &[i64],
) -> Result<Vec<(i64, i64, Option<i32>)>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_module_id, position
         FROM public.content_tags
         WHERE context_type = 'Course' AND context_id = $1
           AND tag_type = 'context_module'
           AND workflow_state = 'active'
           AND context_module_id = ANY($2)
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_module_requirement_counts(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<Vec<(i64, Option<i32>)>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, requirement_count FROM public.context_modules WHERE id = ANY($1)",
    )
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn roster_search_count(
    pool: &PgPool,
    q: &RosterSearchQuery<'_>,
) -> Result<i64, sqlx::Error> {
    let (where_sql, vis_ids) = roster_search_where(q);
    sqlx::query_scalar(&format!(
        "SELECT COUNT(DISTINCT u.id) FROM public.users u WHERE {where_sql}"
    ))
    .bind(q.course_id)
    .bind(q.states)
    .bind(q.types)
    .bind(q.role_ids)
    .bind(q.section_ids)
    .bind(&vis_ids)
    .bind(q.diff_tag_ids)
    .bind(q.user_ids)
    .bind(q.user_uuids)
    .bind(q.search_pattern)
    .bind(q.search_id)
    .bind(q.search_login)
    .bind(q.search_sis)
    .bind(q.search_email)
    .bind(q.root_account_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Course creation (`courses#create`)
// ============================================================================

pub struct NewCourseRow {
    pub name: String,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub workflow_state: String,
    pub uuid: String,
    pub grading_standard_id: Option<i64>,
    pub grade_passback_setting: Option<String>,
    pub allow_student_forum_attachments: Option<bool>,
    pub allow_student_organized_groups: Option<bool>,
    pub allow_student_wiki_edits: Option<bool>,
    pub allow_wiki_comments: Option<bool>,
    pub show_announcements_on_home_page: Option<bool>,
    pub home_page_announcement_limit: Option<i32>,
    pub homeroom_course: bool,
    pub sync_enrollments_from_homeroom: bool,
    pub homeroom_course_id: Option<i64>,
    pub horizon_course: bool,
    pub career_learning_library_only: bool,
    pub template: bool,
    pub is_public: Option<bool>,
    pub open_enrollment: Option<bool>,
    pub self_enrollment: Option<bool>,
    pub self_enrollment_code: Option<String>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub conclude_at: Option<crate::civil_date::WideTime>,
    pub default_view: Option<String>,
    pub syllabus_body: Option<String>,
    pub public_description: Option<String>,
    pub turnitin_comments: Option<String>,
    pub license: Option<String>,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub storage_quota: Option<i64>,
    pub group_weighting_scheme: Option<String>,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub indexed: Option<bool>,
    pub default_wiki_editing_roles: Option<String>,
    pub show_public_context_messages: Option<bool>,
    pub settings_yaml: Option<String>,
    pub now: NaiveDateTime,
}

pub async fn insert_course(
    conn: &mut PgConnection,
    c: &NewCourseRow,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO courses (
            name, course_code, account_id, root_account_id, enrollment_term_id,
            workflow_state, uuid, grading_standard_id, grade_passback_setting,
            allow_student_forum_attachments, allow_student_organized_groups,
            allow_student_wiki_edits, allow_wiki_comments,
            show_announcements_on_home_page, home_page_announcement_limit,
            homeroom_course, sync_enrollments_from_homeroom, homeroom_course_id,
            horizon_course, career_learning_library_only, template, is_public,
            open_enrollment, self_enrollment, self_enrollment_code,
            restrict_enrollments_to_course_dates, start_at, conclude_at,
            default_view, syllabus_body, public_description, license, locale,
            time_zone, storage_quota, group_weighting_scheme, sis_source_id,
            integration_id, indexed, default_wiki_editing_roles,
            show_public_context_messages, settings, created_at, updated_at, turnitin_comments
        ) VALUES (
            $1, $2, $3, $4, $5,
            $6, $7, $8, $9,
            $10, $11,
            $12, $13,
            $14, $15,
            $16, $17, $18,
            $19, $20, $21, $22,
            $23, $24, $25,
            $26, $27::text::timestamp, $28::text::timestamp,
            $29, $30, $31, $32, $33,
            $34, $35, $36, $37,
            $38, $39, $40,
            $41, $42, $43, $43, $44
        ) RETURNING id",
    )
    .bind(&c.name)
    .bind(&c.course_code)
    .bind(c.account_id)
    .bind(c.root_account_id)
    .bind(c.enrollment_term_id)
    .bind(&c.workflow_state)
    .bind(&c.uuid)
    .bind(c.grading_standard_id)
    .bind(&c.grade_passback_setting)
    .bind(c.allow_student_forum_attachments)
    .bind(c.allow_student_organized_groups)
    .bind(c.allow_student_wiki_edits)
    .bind(c.allow_wiki_comments)
    .bind(c.show_announcements_on_home_page)
    .bind(c.home_page_announcement_limit)
    .bind(c.homeroom_course)
    .bind(c.sync_enrollments_from_homeroom)
    .bind(c.homeroom_course_id)
    .bind(c.horizon_course)
    .bind(c.career_learning_library_only)
    .bind(c.template)
    .bind(c.is_public)
    .bind(c.open_enrollment)
    .bind(c.self_enrollment)
    .bind(&c.self_enrollment_code)
    .bind(c.restrict_enrollments_to_course_dates)
    .bind(c.start_at.map(|t| t.pg_literal()))
    .bind(c.conclude_at.map(|t| t.pg_literal()))
    .bind(&c.default_view)
    .bind(&c.syllabus_body)
    .bind(&c.public_description)
    .bind(&c.license)
    .bind(&c.locale)
    .bind(&c.time_zone)
    .bind(c.storage_quota)
    .bind(&c.group_weighting_scheme)
    .bind(&c.sis_source_id)
    .bind(&c.integration_id)
    .bind(c.indexed)
    .bind(&c.default_wiki_editing_roles)
    .bind(c.show_public_context_messages)
    .bind(&c.settings_yaml)
    .bind(c.now)
    .bind(&c.turnitin_comments)
    .fetch_one(conn)
    .await
}

pub async fn find_deleted_course_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
) -> Result<Option<CourseFull>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COURSE_FULL_COLS} FROM public.courses
         WHERE root_account_id = $1 AND sis_source_id = $2 AND workflow_state = 'deleted'
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis_source_id)
    .fetch_optional(pool)
    .await
}

pub async fn sis_course_id_exists_any_state(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.courses
           WHERE root_account_id = $1 AND sis_source_id = $2 AND id <> $3
         )",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_course_id)
    .fetch_one(pool)
    .await
}

pub async fn integration_id_exists_any_state(
    pool: &PgPool,
    root_account_id: i64,
    integration_id: &str,
    exclude_course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.courses
           WHERE root_account_id = $1 AND integration_id = $2 AND id <> $3
         )",
    )
    .bind(root_account_id)
    .bind(integration_id)
    .bind(exclude_course_id)
    .fetch_one(pool)
    .await
}

pub async fn self_enrollment_code_exists(pool: &PgPool, code: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.courses WHERE self_enrollment_code = $1)",
    )
    .bind(code)
    .fetch_one(pool)
    .await
}

pub async fn find_or_create_default_enrollment_term(
    conn: &mut PgConnection,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM enrollment_terms
         WHERE root_account_id = $1 AND workflow_state = 'active' AND name = 'Default Term'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(&mut *conn)
    .await?
    {
        return Ok(id);
    }
    sqlx::query_scalar(
        "INSERT INTO enrollment_terms
           (root_account_id, name, workflow_state, created_at, updated_at)
         VALUES ($1, 'Default Term', 'active', $2, $2)
         RETURNING id",
    )
    .bind(root_account_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// Inserts `course_account_associations` for `chain_ids` (ordered `[account, ..., root]`).
pub async fn insert_course_account_associations(
    conn: &mut PgConnection,
    course_id: i64,
    course_section_id: Option<i64>,
    root_account_id: i64,
    chain_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if course_section_id.is_none() {
        sqlx::query(
            "DELETE FROM course_account_associations
             WHERE course_id = $1 AND course_section_id IS NULL",
        )
        .bind(course_id)
        .execute(&mut *conn)
        .await?;
    }
    for (idx, &account_id) in chain_ids.iter().enumerate() {
        let depth = idx as i32;
        sqlx::query(
            "INSERT INTO course_account_associations
               (course_id, account_id, depth, course_section_id, root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $6)
             ON CONFLICT (course_id, course_section_id, account_id) DO UPDATE
               SET depth = EXCLUDED.depth, updated_at = EXCLUDED.updated_at",
        )
        .bind(course_id)
        .bind(account_id)
        .bind(depth)
        .bind(course_section_id)
        .bind(root_account_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_default_assignment_group(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM assignment_groups
            WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'available'
        )",
    )
    .bind(course_id)
    .fetch_one(&mut *conn)
    .await?;
    if !exists {
        sqlx::query(
            "INSERT INTO assignment_groups
               (name, default_assignment_name, group_weight, context_code, context_id, context_type, workflow_state, position, root_account_id, created_at, updated_at)
             VALUES ('Assignments', 'Assignment', 0, 'course_' || $1, $1, 'Course', 'available', 1, $2, $3, $3)",
        )
        .bind(course_id)
        .bind(root_account_id)
        .bind(now)
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub async fn upsert_course_post_policy_with_root(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    post_manually: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM post_policies
         WHERE course_id = $1 AND assignment_id IS NULL
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query("UPDATE post_policies SET post_manually = $2, updated_at = $3 WHERE id = $1")
            .bind(id)
            .bind(post_manually)
            .bind(now)
            .execute(conn)
            .await
            .map(drop)
    } else {
        sqlx::query(
            "INSERT INTO post_policies (course_id, assignment_id, post_manually, root_account_id, created_at, updated_at)
             VALUES ($1, NULL, $2, $3, $4, $4)",
        )
        .bind(course_id)
        .bind(post_manually)
        .bind(root_account_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
    }
}

pub async fn find_or_create_default_section(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    name: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM course_sections
         WHERE course_id = $1 AND default_section = TRUE AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(&mut *conn)
    .await?
    {
        return Ok(id);
    }
    sqlx::query_scalar(
        "INSERT INTO course_sections
           (course_id, root_account_id, name, default_section, workflow_state, stuck_sis_fields, created_at, updated_at)
         VALUES ($1, $2, $3, TRUE, 'active', 'course_id,name', $4, $4)
         RETURNING id",
    )
    .bind(course_id)
    .bind(root_account_id)
    .bind(name)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn built_in_role_id(
    pool: &PgPool,
    base_role_type: &str,
    root_account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.roles
         WHERE base_role_type = $1 AND name = $1
           AND workflow_state = 'built_in'
           AND (root_account_id = $2 OR root_account_id = 0)
         ORDER BY CASE WHEN root_account_id = $2 THEN 0 ELSE 1 END, id ASC
         LIMIT 1",
    )
    .bind(base_role_type)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

/// `courses.stuck_sis_fields`, written as `set_sis_stickiness` stores it.
pub async fn set_course_stuck_sis_fields(conn: &mut PgConnection, course_id: i64, stuck: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET stuck_sis_fields = $2 WHERE id = $1")
        .bind(course_id)
        .bind(stuck)
        .execute(conn)
        .await
        .map(|_| ())
}

/// One more `EnrollmentState#save` on an enrollment's state row.
pub async fn bump_enrollment_state_lock_version(conn: &mut PgConnection, enrollment_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE enrollment_states SET lock_version = COALESCE(lock_version, 0) + 1 WHERE enrollment_id = $1")
        .bind(enrollment_id)
        .execute(conn)
        .await
        .map(|_| ())
}

pub async fn enroll_teacher_in_new_course(
    conn: &mut PgConnection,
    user_id: i64,
    course_id: i64,
    section_id: i64,
    root_account_id: i64,
    role_id: i64,
    uuid: &str,
    chain_ids: &[i64],
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let eid: i64 = sqlx::query_scalar(
        "INSERT INTO enrollments
           (user_id, course_id, type, uuid, workflow_state, course_section_id, root_account_id,
            role_id, limit_privileges_to_course_section, created_at, updated_at)
         VALUES ($1, $2, 'TeacherEnrollment', $3, 'active', $4, $5, $6, FALSE, $7, $7)
         RETURNING id",
    )
    .bind(user_id)
    .bind(course_id)
    .bind(uuid)
    .bind(section_id)
    .bind(root_account_id)
    .bind(role_id)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;

    sqlx::query(
        "INSERT INTO enrollment_states
           (enrollment_id, state, state_is_current, state_started_at, state_valid_until,
            restricted_access, access_is_current, lock_version, updated_at, root_account_id)
         VALUES ($1, 'active', TRUE, NULL, NULL, FALSE, TRUE, 0, $2, $3)
         ON CONFLICT (enrollment_id) DO UPDATE
           SET state = 'active', state_is_current = TRUE, restricted_access = FALSE,
               access_is_current = TRUE, lock_version = enrollment_states.lock_version + 1,
               updated_at = EXCLUDED.updated_at",
    )
    .bind(eid)
    .bind(now)
    .bind(root_account_id)
    .execute(&mut *conn)
    .await?;

    for (idx, &account_id) in chain_ids.iter().enumerate() {
        let depth = idx as i32;
        sqlx::query(
            "INSERT INTO user_account_associations
               (user_id, account_id, depth, root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $5)
             ON CONFLICT (user_id, account_id) DO UPDATE
               SET depth = LEAST(user_account_associations.depth, EXCLUDED.depth),
                   updated_at = EXCLUDED.updated_at",
        )
        .bind(user_id)
        .bind(account_id)
        .bind(depth)
        .bind(root_account_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(eid)
}

pub async fn update_course_homeroom_sync_dates(
    conn: &mut PgConnection,
    course_id: i64,
    restrict: bool,
    start_at: Option<crate::civil_date::WideTime>,
    conclude_at: Option<crate::civil_date::WideTime>,
    enrollment_term_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses
         SET restrict_enrollments_to_course_dates = $2,
             start_at = $3,
             conclude_at = $4,
             enrollment_term_id = $5,
             updated_at = $6
         WHERE id = $1",
    )
    .bind(course_id)
    .bind(restrict)
    .bind(start_at)
    .bind(conclude_at)
    .bind(enrollment_term_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `EnrollmentState.invalidate_states(course.enrollments)`: bump the lock and
/// mark invalidateable states stale. Returns the number of rows touched.
pub async fn invalidate_course_enrollment_states(conn: &mut PgConnection, course_id: i64) -> Result<u64, sqlx::Error> {
    invalidate_course_enrollment_states_of(conn, course_id, None).await
}

/// [`invalidate_course_enrollment_states`] for one enrollment type, or all.
pub async fn invalidate_course_enrollment_states_of(
    conn: &mut PgConnection,
    course_id: i64,
    kind: Option<&str>,
) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "UPDATE enrollment_states
         SET lock_version = COALESCE(lock_version, 0) + 1, state_is_current = FALSE
         WHERE enrollment_id IN (SELECT id FROM enrollments
                                 WHERE course_id = $1 AND workflow_state <> 'deleted' AND ($2::text IS NULL OR type = $2))
           AND state IN ('pending_invited', 'pending_active', 'invited', 'active', 'completed', 'inactive')",
    )
    .bind(course_id)
    .bind(kind)
    .execute(conn)
    .await
    .map(|r| r.rows_affected())
}

/// `EnrollmentState.invalidate_access` on a course's student and observer
/// enrollments in `states`.
pub async fn invalidate_course_enrollment_access(
    conn: &mut PgConnection,
    course_id: i64,
    states: &[&str],
) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "UPDATE enrollment_states
         SET lock_version = COALESCE(lock_version, 0) + 1, access_is_current = FALSE
         WHERE enrollment_id IN (SELECT id FROM enrollments
                                 WHERE course_id = $1 AND workflow_state <> 'deleted'
                                   AND type IN ('StudentEnrollment', 'ObserverEnrollment'))
           AND state = ANY($2)",
    )
    .bind(course_id)
    .bind(states)
    .execute(conn)
    .await
    .map(|r| r.rows_affected())
}

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentNeedingStateCalc {
    pub id: i64,
    pub user_id: i64,
    pub course_section_id: i64,
    pub workflow_state: String,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub temporary_enrollment_pairing_id: Option<i64>,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub state: Option<String>,
    pub state_started_at: Option<crate::civil_date::WideTime>,
    pub state_valid_until: Option<crate::civil_date::WideTime>,
    pub state_is_current: bool,
    pub access_is_current: bool,
    pub restricted_access: bool,
}

/// `EnrollmentState.enrollments_needing_calculation(course.enrollments)`.
pub async fn course_enrollments_needing_state_calc(
    conn: &mut PgConnection,
    course_id: i64,
) -> Result<Vec<EnrollmentNeedingStateCalc>, sqlx::Error> {
    course_enrollments_needing_state_calc_of(conn, course_id, None).await
}

/// [`course_enrollments_needing_state_calc`] for one enrollment type, or all.
pub async fn course_enrollments_needing_state_calc_of(
    conn: &mut PgConnection,
    course_id: i64,
    kind: Option<&str>,
) -> Result<Vec<EnrollmentNeedingStateCalc>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_section_id, e.workflow_state, e.type, e.start_at, e.end_at,
                e.temporary_enrollment_pairing_id, e.temporary_enrollment_source_user_id,
                es.state, es.state_started_at, es.state_valid_until,
                COALESCE(es.state_is_current, FALSE) AS state_is_current,
                COALESCE(es.access_is_current, FALSE) AS access_is_current,
                COALESCE(es.restricted_access, FALSE) AS restricted_access
         FROM public.enrollments e
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' AND ($2::text IS NULL OR e.type = $2)
           AND (es.state_is_current = FALSE OR es.access_is_current = FALSE)
         ORDER BY e.id",
    )
    .bind(course_id)
    .bind(kind)
    .fetch_all(conn)
    .await
}

/// `EnrollmentState#save!` after `recalculate_state`/`recalculate_access`.
#[allow(clippy::too_many_arguments)]
pub async fn save_recalculated_enrollment_state(
    conn: &mut PgConnection,
    enrollment_id: i64,
    state: &str,
    state_started_at: Option<crate::civil_date::WideTime>,
    state_valid_until: Option<crate::civil_date::WideTime>,
    restricted_access: bool,
    access_is_current: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE enrollment_states
         SET state = $2, state_is_current = TRUE, state_started_at = $3, state_valid_until = $4,
             restricted_access = $5, access_is_current = $6,
             lock_version = COALESCE(lock_version, 0) + 1, updated_at = $7
         WHERE enrollment_id = $1",
    )
    .bind(enrollment_id)
    .bind(state)
    .bind(state_started_at)
    .bind(state_valid_until)
    .bind(restricted_access)
    .bind(access_is_current)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn touch_users(conn: &mut PgConnection, user_ids: &[i64], now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = ANY($1)")
        .bind(user_ids)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// True when the course has a (not deleted) temporary enrollment: its state
/// recalculation past the end date concludes, deactivates or destroys it.
pub async fn course_enrollment_state_precheck(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e
                        WHERE e.course_id = $1 AND e.workflow_state <> 'deleted'
                          AND e.temporary_enrollment_pairing_id IS NOT NULL)",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `Enrollment.where(course_id:).touch_all` plus
/// `User.touch_and_clear_cache_keys(user_ids, :enrollments)`.
pub async fn touch_course_enrollments_and_users(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    sqlx::query("UPDATE enrollments SET updated_at = $2 WHERE course_id = $1")
        .bind(scope.stored(course_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query(
        "UPDATE users SET updated_at = $2
         WHERE id IN (SELECT DISTINCT user_id FROM enrollments WHERE course_id = $1)",
    )
    .bind(scope.stored(course_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ---------------------------------------------------------------------------
// `context#roster_user`
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct RosterUserEnrollment {
    pub id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub course_section_id: i64,
    pub section_name: Option<String>,
    pub role_name: String,
    pub role_workflow_state: String,
    pub role_base_type: String,
    pub created_at: NaiveDateTime,
    pub completed_at: Option<NaiveDateTime>,
    pub associated_user_id: Option<i64>,
    pub limit_privileges_to_course_section: bool,
    pub last_attended_at: Option<crate::civil_date::WideTime>,
    pub sis_batch_id: Option<i64>,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub associated_short_name: Option<String>,
    pub associated_pronouns: Option<String>,
}

/// `course.enrollments_visible_to(viewer, include_concluded:)` for one user
/// at `:full` (or `:limited`) visibility; `active_or_pending` narrows to
/// `active_or_pending` like the non-admin branch.
pub async fn roster_user_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    include_concluded: bool,
    active_or_pending: bool,
    limited: bool,
) -> Result<Vec<RosterUserEnrollment>, sqlx::Error> {
    roster_user_enrollments_in_sections(pool, course_id, user_id, include_concluded, active_or_pending, limited, None).await
}

/// Like [`roster_user_enrollments`], optionally restricting to a section-limited viewer's sections.
pub async fn roster_user_enrollments_in_sections(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    include_concluded: bool,
    active_or_pending: bool,
    limited: bool,
    section_ids: Option<&[i64]>,
) -> Result<Vec<RosterUserEnrollment>, sqlx::Error> {
    let mut states = vec!["deleted"];
    if !include_concluded || active_or_pending {
        states.extend(["rejected", "completed", "inactive"]);
    }
    sqlx::query_as(
        "SELECT e.id, e.type, e.workflow_state, e.course_section_id, cs.name AS section_name,
                r.name AS role_name, r.workflow_state AS role_workflow_state, r.base_role_type AS role_base_type,
                e.created_at, e.completed_at, e.associated_user_id,
                COALESCE(e.limit_privileges_to_course_section, FALSE) AS limit_privileges_to_course_section,
                e.last_attended_at, e.sis_batch_id, e.temporary_enrollment_source_user_id,
                COALESCE(au.short_name, au.name) AS associated_short_name, au.pronouns AS associated_pronouns
         FROM public.enrollments e
         JOIN public.roles r ON r.id = e.role_id
         LEFT JOIN public.course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN public.users au ON au.id = e.associated_user_id
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> ALL($3)
           AND (NOT $4 OR e.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment'))
           AND ($5::int8[] IS NULL OR e.course_section_id = ANY($5))
         ORDER BY e.id",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(&states)
    .bind(limited)
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

/// Section IDs for a viewer's non-deleted/non-rejected/non-inactive enrollments in a course.
pub async fn roster_user_viewer_section_ids(
    pool: &PgPool,
    course_id: i64,
    viewer_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_section_id FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')",
    )
    .bind(course_id)
    .bind(viewer_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RosterUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub pronouns: Option<String>,
    pub time_zone: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_state: Option<String>,
    pub preferences: Option<String>,
    pub avatar_image_source: Option<String>,
}

/// courses#show's `@context_enrollment` (`enrollments.where(user_id:).first`)
/// with its enrollment state: `(state, state_valid_until)`.
pub async fn first_context_enrollment_state(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<(Option<String>, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT es.state, es.state_valid_until FROM public.enrollments e
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> 'deleted'
         ORDER BY e.id LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn roster_user_row(pool: &PgPool, user_id: i64) -> Result<Option<RosterUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, pronouns, time_zone, avatar_image_url, avatar_state, preferences,
                avatar_image_source
         FROM public.users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Facts the roster_user page reads about the viewer and target, one query.
#[derive(Clone, Debug, FromRow)]
pub struct RosterUserFacts {
    /// viewer has an AccountUser anywhere (admin pages stay in Rails)
    pub viewer_is_account_user: bool,
    /// viewer enrollments in the course that `section_visibilities_for` keeps
    pub viewer_enrollment_count: i64,
    pub viewer_section_limited_count: i64,
    pub viewer_temporary: bool,
    pub viewer_observes_target: bool,
    pub viewer_is_instructor: bool,
    pub target_is_instructor: bool,
    pub target_has_been_student: bool,
    pub target_has_student_enrollment: bool,
    pub target_has_entries: bool,
    pub any_user_services: bool,
    pub course_has_outcomes: bool,
    pub active_section_count: i64,
    pub viewer_active_enrollment_count: i64,
    pub viewer_active_student_count: i64,
    pub course_settings: Option<String>,
    /// `@domain_root_account.self_registration?`
    pub root_self_registration: bool,
}

pub async fn roster_user_facts(
    pool: &PgPool,
    course_id: i64,
    viewer: i64,
    target: i64,
    root_account_id: i64,
) -> Result<RosterUserFacts, sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM public.account_users WHERE user_id = $2 AND workflow_state <> 'deleted') AS viewer_is_account_user,
           (SELECT COUNT(*) FROM public.enrollments WHERE course_id = $1 AND user_id = $2
              AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')) AS viewer_enrollment_count,
           (SELECT COUNT(*) FROM public.enrollments WHERE course_id = $1 AND user_id = $2
              AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')
              AND limit_privileges_to_course_section) AS viewer_section_limited_count,
           EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $1 AND user_id = $2
              AND temporary_enrollment_source_user_id IS NOT NULL) AS viewer_temporary,
           EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $1 AND user_id = $2 AND type = 'ObserverEnrollment'
              AND associated_user_id = $3 AND workflow_state <> 'deleted') AS viewer_observes_target,
           EXISTS (SELECT 1 FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id
              WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> 'deleted'
                AND es.state = 'active' AND e.type IN ('TeacherEnrollment', 'TaEnrollment')) AS viewer_is_instructor,
           EXISTS (SELECT 1 FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id
              WHERE e.course_id = $1 AND e.user_id = $3 AND e.workflow_state <> 'deleted'
                AND es.state = 'active' AND e.type IN ('TeacherEnrollment', 'TaEnrollment')) AS target_is_instructor,
           EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $1 AND user_id = $3 AND workflow_state <> 'deleted'
              AND type IN ('StudentEnrollment', 'StudentViewEnrollment')) AS target_has_been_student,
           EXISTS (SELECT 1 FROM public.enrollments WHERE user_id = $3 AND workflow_state <> 'deleted'
              AND type IN ('StudentEnrollment', 'StudentViewEnrollment')) AS target_has_student_enrollment,
           EXISTS (SELECT 1 FROM public.discussion_entries de JOIN public.discussion_topics dt ON dt.id = de.discussion_topic_id
              WHERE dt.context_type = 'Course' AND dt.context_id = $1 AND de.user_id = $3) AS target_has_entries,
           EXISTS (SELECT 1 FROM public.user_services WHERE user_id IN ($2, $3)) AS any_user_services,
           EXISTS (SELECT 1 FROM public.content_tags WHERE context_type = 'Course' AND context_id = $1
              AND tag_type = 'learning_outcome_association' AND workflow_state <> 'deleted') AS course_has_outcomes,
           (SELECT COUNT(*) FROM public.course_sections WHERE course_id = $1 AND workflow_state <> 'deleted') AS active_section_count,
           (SELECT COUNT(*) FROM public.enrollments
              WHERE course_id = $1 AND user_id = $2 AND workflow_state = 'active') AS viewer_active_enrollment_count,
           (SELECT COUNT(*) FROM public.enrollments
              WHERE course_id = $1 AND user_id = $2 AND workflow_state = 'active'
                AND type IN ('StudentEnrollment', 'StudentViewEnrollment')) AS viewer_active_student_count,
           (SELECT settings FROM public.courses WHERE id = $1) AS course_settings,
           COALESCE((SELECT jit_provisioning FROM public.authentication_providers
              WHERE account_id = $4 AND auth_type = 'canvas' AND workflow_state = 'active'
              ORDER BY id LIMIT 1), FALSE) AS root_self_registration",
    )
    .bind(course_id)
    .bind(viewer)
    .bind(target)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

pub async fn enrollment_user_id(pool: &PgPool, enrollment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT user_id FROM public.enrollments WHERE id = $1")
        .bind(enrollment_id)
        .fetch_optional(pool)
        .await
}

/// A user's active pseudonyms with the columns `Pseudonym#to_json` keeps
/// for `users/_logins` (`except:` the secret columns; `sis_ssha` is ignored).
#[derive(Clone, Debug, FromRow)]
pub struct LoginPseudonymRow {
    pub id: i64,
    pub user_id: i64,
    pub account_id: i64,
    pub workflow_state: String,
    pub unique_id: String,
    pub login_count: Option<i32>,
    pub failed_login_count: Option<i32>,
    pub last_request_at: Option<NaiveDateTime>,
    pub last_login_at: Option<NaiveDateTime>,
    pub current_login_at: Option<NaiveDateTime>,
    pub last_login_ip: Option<String>,
    pub current_login_ip: Option<String>,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub password_auto_generated: Option<bool>,
    pub deleted_at: Option<NaiveDateTime>,
    pub sis_batch_id: Option<i64>,
    pub sis_user_id: Option<String>,
    pub communication_channel_id: Option<i64>,
    pub sis_communication_channel_id: Option<i64>,
    pub stuck_sis_fields: Option<String>,
    pub integration_id: Option<String>,
    pub authentication_provider_id: Option<i64>,
    pub declared_user_type: Option<String>,
    pub unique_ids: Option<String>,
    pub unique_id_normalized: Option<String>,
    pub account_name: Option<String>,
}

pub async fn login_pseudonyms(pool: &PgPool, user_id: i64) -> Result<Vec<LoginPseudonymRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.id, p.user_id, p.account_id, p.workflow_state, p.unique_id, p.login_count, p.failed_login_count,
                p.last_request_at, p.last_login_at, p.current_login_at, p.last_login_ip, p.current_login_ip,
                p.position, p.created_at, p.updated_at, p.password_auto_generated, p.deleted_at, p.sis_batch_id,
                p.sis_user_id, p.communication_channel_id, p.sis_communication_channel_id, p.stuck_sis_fields,
                p.integration_id, p.authentication_provider_id, p.declared_user_type, p.unique_ids::text AS unique_ids,
                p.unique_id_normalized, a.name AS account_name
         FROM public.pseudonyms p JOIN public.accounts a ON a.id = p.account_id
         WHERE p.user_id = $1 AND p.workflow_state = 'active'
         ORDER BY p.position, p.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_has_otp_secret(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT otp_secret_key_enc IS NOT NULL FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

// ---------------------------------------------------------------------------
// courses#update `blueprint` / `blueprint_restrictions*`
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct BlueprintTemplateRow {
    pub id: i64,
    pub workflow_state: String,
    pub default_restrictions: Option<String>,
    pub use_default_restrictions_by_type: bool,
    pub default_restrictions_by_type: Option<String>,
}

/// `course.master_course_templates.for_full_course.first` (any state).
pub async fn full_blueprint_template(pool: &PgPool, course_id: i64) -> Result<Option<BlueprintTemplateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, default_restrictions,
                COALESCE(use_default_restrictions_by_type, FALSE) AS use_default_restrictions_by_type,
                default_restrictions_by_type
         FROM public.master_courses_master_templates
         WHERE course_id = $1 AND full_course
         ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Facts `why_cant_i_enable_master_course` and the template callbacks read.
#[derive(Clone, Debug, FromRow)]
pub struct BlueprintFacts {
    pub is_child_course: bool,
    pub has_real_students: bool,
    pub has_observers: bool,
    pub has_active_child_subscriptions: bool,
    pub has_default_restriction_tags: bool,
}

pub async fn blueprint_facts(pool: &PgPool, course_id: i64) -> Result<BlueprintFacts, sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM public.master_courses_child_subscriptions
              WHERE child_course_id = $1 AND workflow_state <> 'deleted') AS is_child_course,
           EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $1 AND type = 'StudentEnrollment'
              AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')) AS has_real_students,
           EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $1 AND type = 'ObserverEnrollment'
              AND workflow_state NOT IN ('rejected', 'deleted')) AS has_observers,
           EXISTS (SELECT 1 FROM public.master_courses_child_subscriptions cs
              JOIN public.master_courses_master_templates mt ON mt.id = cs.master_template_id
              WHERE mt.course_id = $1 AND cs.workflow_state <> 'deleted') AS has_active_child_subscriptions,
           EXISTS (SELECT 1 FROM public.master_courses_master_content_tags ct
              JOIN public.master_courses_master_templates mt ON mt.id = ct.master_template_id
              WHERE mt.course_id = $1 AND ct.use_default_restrictions) AS has_default_restriction_tags",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `set_as_master_course` (create) with the template's final restrictions.
pub async fn insert_blueprint_template(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    default_restrictions: &str,
    use_by_type: bool,
    by_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO master_courses_master_templates
           (course_id, full_course, workflow_state, created_at, updated_at, default_restrictions,
            use_default_restrictions_by_type, default_restrictions_by_type, root_account_id)
         VALUES ($1, TRUE, 'active', $6, $6, $2, $3, $4, $5)",
    )
    .bind(course_id)
    .bind(default_restrictions)
    .bind(use_by_type)
    .bind(by_type)
    .bind(root_account_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// Save an existing template: state (`undestroy` / `destroy`) and restrictions.
pub async fn update_blueprint_template(
    conn: &mut PgConnection,
    id: i64,
    workflow_state: &str,
    default_restrictions: Option<&str>,
    use_by_type: bool,
    by_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE master_courses_master_templates
         SET workflow_state = $2, default_restrictions = $3, use_default_restrictions_by_type = $4,
             default_restrictions_by_type = $5, updated_at = $6
         WHERE id = $1",
    )
    .bind(id)
    .bind(workflow_state)
    .bind(default_restrictions)
    .bind(use_by_type)
    .bind(by_type)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// The `Course` attributes simply_versioned keeps (`attributes.except(
/// *SIMPLY_VERSIONED_EXCLUDE_FIELDS)`), in column order.
#[derive(Clone, Debug, FromRow)]
pub struct CourseVersionRow {
    pub name: Option<String>,
    pub group_weighting_scheme: Option<String>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub conclude_at: Option<crate::civil_date::WideTime>,
    pub is_public: Option<bool>,
    pub allow_student_wiki_edits: Option<bool>,
    pub show_public_context_messages: Option<bool>,
    pub syllabus_body: Option<String>,
    pub allow_student_forum_attachments: Option<bool>,
    pub default_wiki_editing_roles: Option<String>,
    pub allow_student_organized_groups: Option<bool>,
    pub course_code: Option<String>,
    pub default_view: Option<String>,
    pub open_enrollment: Option<bool>,
    pub tab_configuration: Option<String>,
    pub allow_wiki_comments: Option<bool>,
    pub turnitin_comments: Option<String>,
    pub self_enrollment: Option<bool>,
    pub license: Option<String>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub locale: Option<String>,
    pub settings: Option<String>,
    pub public_description: Option<String>,
    pub self_enrollment_code: Option<String>,
    pub self_enrollment_limit: Option<i32>,
    pub time_zone: Option<String>,
    pub show_announcements_on_home_page: Option<bool>,
    pub home_page_announcement_limit: Option<i32>,
    pub grade_passback_setting: Option<String>,
    pub template: Option<bool>,
    pub homeroom_course: Option<bool>,
    pub sync_enrollments_from_homeroom: Option<bool>,
    pub horizon_course: Option<bool>,
    pub content_library: Option<bool>,
    pub has_versions: bool,
    pub has_attachment_associations: bool,
}

pub async fn course_version_row(conn: &mut PgConnection, course_id: i64) -> Result<CourseVersionRow, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, group_weighting_scheme, start_at, conclude_at, is_public, allow_student_wiki_edits,
                show_public_context_messages, syllabus_body, allow_student_forum_attachments,
                default_wiki_editing_roles, allow_student_organized_groups, course_code, default_view,
                open_enrollment, tab_configuration, allow_wiki_comments, turnitin_comments, self_enrollment,
                license, restrict_enrollments_to_course_dates, locale, settings, public_description,
                self_enrollment_code, self_enrollment_limit, time_zone, show_announcements_on_home_page,
                home_page_announcement_limit, grade_passback_setting, template, homeroom_course,
                sync_enrollments_from_homeroom, horizon_course, content_library,
                EXISTS (SELECT 1 FROM public.versions WHERE versionable_type = 'Course' AND versionable_id = c.id) AS has_versions,
                EXISTS (SELECT 1 FROM public.attachment_associations WHERE context_type = 'Course' AND context_id = c.id) AS has_attachment_associations
         FROM public.courses c WHERE id = $1",
    )
    .bind(course_id)
    .fetch_one(conn)
    .await
}

/// `versions.create(yaml:)` for a course, then `clean_old_versions(keep)`.
pub async fn insert_course_version(conn: &mut PgConnection, course_id: i64, yaml: &str, keep: i32, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(number) FROM versions WHERE versionable_type = 'Course' AND versionable_id = $1",
    )
    .bind(course_id)
    .fetch_one(&mut *conn)
    .await?;
    let next = max.unwrap_or(0) + 1;
    sqlx::query(
        &format!(
        "INSERT INTO {table} (versionable_id, versionable_type, number, yaml, created_at)
         VALUES ($1, 'Course', $2, $3, $4)",
        table = crate::assignment_versions::versions_table(course_id),
    ),
    )
    .bind(course_id)
    .bind(next)
    .bind(yaml)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM versions WHERE versionable_type = 'Course' AND versionable_id = $1 AND number <= $2")
        .bind(course_id)
        .bind(next - keep)
        .execute(conn)
        .await
        .map(drop)
}

/// Every `courses` column `Course#as_json` reads (minus `uuid`), in column
/// order, plus `account_name` and `term_name`.
#[derive(Clone, Debug, FromRow)]
pub struct CourseAsJsonRow {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub group_weighting_scheme: Option<String>,
    pub workflow_state: String,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub conclude_at: Option<crate::civil_date::WideTime>,
    pub grading_standard_id: Option<i64>,
    pub is_public: Option<bool>,
    pub allow_student_wiki_edits: Option<bool>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub show_public_context_messages: Option<bool>,
    pub syllabus_body: Option<String>,
    pub allow_student_forum_attachments: Option<bool>,
    pub default_wiki_editing_roles: Option<String>,
    pub wiki_id: Option<i64>,
    pub allow_student_organized_groups: Option<bool>,
    pub course_code: Option<String>,
    pub default_view: Option<String>,
    pub abstract_course_id: Option<i64>,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub open_enrollment: Option<bool>,
    pub storage_quota: Option<i64>,
    pub tab_configuration: Option<String>,
    pub allow_wiki_comments: Option<bool>,
    pub turnitin_comments: Option<String>,
    pub self_enrollment: Option<bool>,
    pub license: Option<String>,
    pub indexed: Option<bool>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub template_course_id: Option<i64>,
    pub locale: Option<String>,
    pub settings: Option<String>,
    pub replacement_course_id: Option<i64>,
    pub stuck_sis_fields: Option<String>,
    pub public_description: Option<String>,
    pub self_enrollment_code: Option<String>,
    pub self_enrollment_limit: Option<i32>,
    pub integration_id: Option<String>,
    pub time_zone: Option<String>,
    pub lti_context_id: Option<String>,
    pub turnitin_id: Option<i64>,
    pub show_announcements_on_home_page: Option<bool>,
    pub home_page_announcement_limit: Option<i32>,
    pub latest_outcome_import_id: Option<i64>,
    pub grade_passback_setting: Option<String>,
    pub template: Option<bool>,
    pub homeroom_course: Option<bool>,
    pub sync_enrollments_from_homeroom: Option<bool>,
    pub homeroom_course_id: Option<i64>,
    pub deleted_at: Option<NaiveDateTime>,
    pub archived_at: Option<NaiveDateTime>,
    pub horizon_course: Option<bool>,
    pub content_library: Option<bool>,
    pub career_learning_library_only: Option<bool>,
    pub account_name: Option<String>,
    pub term_name: Option<String>,
}

pub async fn course_as_json_row(pool: &PgPool, course_id: i64) -> Result<Option<CourseAsJsonRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.name, c.account_id, c.group_weighting_scheme, c.workflow_state, c.start_at, c.conclude_at,
                c.grading_standard_id, c.is_public, c.allow_student_wiki_edits, c.created_at, c.updated_at,
                c.show_public_context_messages, c.syllabus_body, c.allow_student_forum_attachments,
                c.default_wiki_editing_roles, c.wiki_id, c.allow_student_organized_groups, c.course_code,
                c.default_view, c.abstract_course_id, c.root_account_id, c.enrollment_term_id, c.sis_source_id,
                c.sis_batch_id, c.open_enrollment, c.storage_quota, c.tab_configuration, c.allow_wiki_comments,
                c.turnitin_comments, c.self_enrollment, c.license, c.indexed, c.restrict_enrollments_to_course_dates,
                c.template_course_id, c.locale, c.settings, c.replacement_course_id, c.stuck_sis_fields,
                c.public_description, c.self_enrollment_code, c.self_enrollment_limit, c.integration_id,
                c.time_zone, c.lti_context_id, c.turnitin_id, c.show_announcements_on_home_page,
                c.home_page_announcement_limit, c.latest_outcome_import_id, c.grade_passback_setting, c.template,
                c.homeroom_course, c.sync_enrollments_from_homeroom, c.homeroom_course_id, c.deleted_at,
                c.archived_at, c.horizon_course, c.content_library, c.career_learning_library_only,
                a.name AS account_name, t.name AS term_name
         FROM public.courses c
         JOIN public.accounts a ON a.id = c.account_id
         LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `update_enrolled_users` on `complete`: active/invited enrollments become
/// completed (the matching state update finds none after this, so none runs).
pub async fn complete_course_enrollments(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE enrollments SET workflow_state = 'completed', completed_at = $2
         WHERE course_id = $1 AND workflow_state IN ('active', 'invited')",
    )
    .bind(scope.stored(course_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `update_enrolled_users` on `complete`:
/// `appointment_participants.active.current.update_all(workflow_state: "deleted")`.
pub async fn delete_current_appointment_participants(
    conn: &mut PgConnection,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE calendar_events SET workflow_state = 'deleted'
         WHERE effective_context_code = 'course_' || $1::text AND workflow_state = 'locked'
           AND parent_calendar_event_id IS NOT NULL AND end_at >= $2",
    )
    .bind(course_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn update_course_syllabus_and_settings(
    conn: &mut PgConnection,
    course_id: i64,
    syllabus_body: Option<&str>,
    settings: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET syllabus_body = $2, settings = $3, updated_at = $4 WHERE id = $1")
        .bind(course_id)
        .bind(syllabus_body)
        .bind(settings)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// Candidates for CoursesController#fetch_enrollment. The session can name
/// someone else's pending enrollment. Only a matching address can contribute
/// a temporary invitation, and only within the current course.
#[derive(Debug, FromRow)]
pub struct InvitationEnrollmentRow {
    pub r#type: String,
    pub last_activity_at: Option<NaiveDateTime>,
    pub id: i64,
    pub user_id: i64,
    pub uuid: String,
    pub workflow_state: String,
    pub self_enrolled: Option<bool>,
    pub state: Option<String>,
    pub restricted_access: Option<bool>,
    pub registered: bool,
    pub confirmation_code: Option<String>,
    pub temporary: bool,
}

pub async fn invitation_candidates(
    pool: &PgPool,
    course_id: i64,
    user: Option<i64>,
    link: Option<&str>,
    session: Option<&str>,
) -> Result<Vec<InvitationEnrollmentRow>, sqlx::Error> {
    let temporary = crate::dashboard_rows::TEMPORARY_INVITATIONS;
    sqlx::query_as(&format!(
        "WITH temporary AS (SELECT DISTINCT id FROM ({temporary} AND e.course_id = $2) matching)
         SELECT e.id, e.user_id, e.type, e.last_activity_at, e.uuid, e.workflow_state, e.self_enrolled, es.state, es.restricted_access,
                u.workflow_state = 'registered' AS registered, temporary.id IS NOT NULL AS temporary,
                (SELECT cc.confirmation_code FROM public.communication_channels cc
                 WHERE cc.user_id = e.user_id AND cc.path_type IN ('email', 'personal_email')
                   AND cc.workflow_state <> 'retired' ORDER BY cc.position LIMIT 1) AS confirmation_code
         FROM public.enrollments e
         JOIN public.users u ON u.id = e.user_id
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
         LEFT JOIN temporary ON temporary.id = e.id
         WHERE e.course_id = $2 AND (e.user_id = $1 OR temporary.id IS NOT NULL OR e.uuid IN ($3, $4))
         ORDER BY e.id"
    ))
    .bind(user)
    .bind(course_id)
    .bind(link)
    .bind(session)
    .fetch_all(pool)
    .await
}

/// A user `enroll_users` adds, with what its JSON shows: `User#token`'s
/// uuid, `communication_channel` (first unretired), `email_channel` (first
/// unretired email) and `pseudonym` (first not deleted), each by position.
#[derive(Debug, FromRow)]
pub struct EnrollUsersUserRow {
    pub id: i64,
    pub uuid: Option<String>,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub short_name: Option<String>,
    pub workflow_state: String,
    pub preferences: Option<String>,
    pub cc_id: Option<i64>,
    pub email: Option<String>,
    pub pseudonym_id: Option<i64>,
}

pub async fn enroll_users_users(pool: &PgPool, ids: &[i64]) -> Result<Vec<EnrollUsersUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.uuid, u.name, u.sortable_name, u.short_name, u.workflow_state, u.preferences,
           (SELECT cc.id FROM public.communication_channels cc
             WHERE cc.user_id = u.id AND cc.workflow_state <> 'retired' ORDER BY cc.position LIMIT 1) AS cc_id,
           (SELECT cc.path FROM public.communication_channels cc
             WHERE cc.user_id = u.id AND cc.workflow_state <> 'retired' AND cc.path_type IN ('email', 'personal_email')
             ORDER BY cc.position LIMIT 1) AS email,
           (SELECT p.id FROM public.pseudonyms p
             WHERE p.user_id = u.id AND p.workflow_state <> 'deleted' ORDER BY p.position LIMIT 1) AS pseudonym_id
         FROM public.users u WHERE u.id = ANY($1) ORDER BY u.id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `e.sis_pseudonym_id = nil` on a reused enrollment.
pub async fn clear_enrollment_sis_pseudonym(conn: &mut PgConnection, enrollment_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE enrollments SET sis_pseudonym_id = NULL WHERE id = $1")
        .bind(enrollment_id)
        .execute(conn)
        .await
        .map(drop)
}

/// `User.where(id: UserObservationLink.where(user_id:).select(:observer_id)).touch_all`.
pub async fn touch_observers_of(conn: &mut PgConnection, user_ids: &[i64], now: NaiveDateTime) -> Result<(), sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE users SET updated_at = $2
         WHERE id IN (SELECT observer_id FROM user_observers WHERE user_id = ANY($1))",
    )
    .bind(user_ids)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// Whether the user has an active login in the account.
pub async fn user_has_active_pseudonym_in(pool: &PgPool, user_id: i64, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.pseudonyms WHERE user_id = $1 AND account_id = $2 AND workflow_state = 'active')",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

/// `user.initial_enrollment_type = ...` on a user `UserList#users` created.
pub async fn set_initial_enrollment_type(pool: &PgPool, user_id: i64, kind: &str) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET initial_enrollment_type = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(kind)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The enrollment `Course#enroll_user` reuses with
/// `allow_multiple_enrollments`: same type and role (no associated user) in
/// the section, in this course or through another course (cross-listing).
#[derive(Debug, FromRow)]
pub struct ReusableEnrollmentRow {
    pub id: i64,
    pub course_id: i64,
    pub workflow_state: String,
    pub limit_privileges_to_course_section: bool,
    /// any of the columns `enroll_user` resets to nil is set
    pub has_reset_fields: bool,
    pub course_section_id: i64,
    pub has_sis_pseudonym: bool,
}

pub async fn enroll_user_reusable(
    pool: &PgPool,
    course_id: i64,
    section_id: i64,
    user_id: i64,
    kind: &str,
    role_id: i64,
) -> Result<Option<ReusableEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, workflow_state, limit_privileges_to_course_section,
                (self_enrolled IS NOT NULL OR start_at IS NOT NULL OR end_at IS NOT NULL
                 OR sis_pseudonym_id IS NOT NULL OR temporary_enrollment_source_user_id IS NOT NULL
                 OR temporary_enrollment_pairing_id IS NOT NULL) AS has_reset_fields,
                course_section_id, sis_pseudonym_id IS NOT NULL AS has_sis_pseudonym
         FROM public.enrollments
         WHERE user_id = $3 AND type = $4 AND role_id = $5 AND associated_user_id IS NULL
           AND course_section_id = $2
         ORDER BY (course_id = $1) DESC, id LIMIT 1",
    )
    .bind(course_id)
    .bind(section_id)
    .bind(user_id)
    .bind(kind)
    .bind(role_id)
    .fetch_optional(pool)
    .await
}

/// `has_enrollment_write_side_effects` without the assignments clause, for
/// callers that run the SubmissionLifecycleManager recompute themselves.
pub async fn enrollment_side_effects_besides_assignments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT
           EXISTS (SELECT 1 FROM public.user_observers WHERE user_id = $2 AND workflow_state <> 'deleted')
           OR EXISTS (SELECT 1 FROM public.web_conferences WHERE context_id = $1 AND context_type = 'Course')
           OR EXISTS (SELECT 1 FROM public.favorites WHERE user_id = $2 AND context_type = 'Course')
           OR EXISTS (SELECT 1 FROM public.appointment_group_contexts WHERE context_id = $1 AND context_type = 'Course')
           OR EXISTS (SELECT 1 FROM public.scores s JOIN public.enrollments e ON e.id = s.enrollment_id WHERE e.course_id = $1 AND e.user_id = $2)",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `AbstractAssignment.active.where(context: course).pluck(:id)`
pub async fn course_active_assignment_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Accepted invitation left in the session.
pub async fn course_accepted_invitation(
    pool: &PgPool,
    course_id: i64,
    uuid: &str,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, workflow_state FROM public.enrollments WHERE course_id = $1 AND uuid = $2 ORDER BY id LIMIT 1")
        .bind(course_id)
        .bind(uuid)
        .fetch_optional(pool)
        .await
}

/// `User.update_account_associations(user_ids)` (non-incremental), in the
/// caller's transaction. `Ok(false)`: the port leaves it to Rails, before any
/// write (a new association, whose `after_commit` syncs the user's
/// `root_account_ids`, or a student view user).
pub async fn update_account_associations(conn: &mut PgConnection, user_ids: &[i64]) -> Result<bool, sqlx::Error> {
    Ok(reconcile_associations(conn, user_ids, None, false).await?.is_some())
}

/// Recalculate associations from the current enrollment, pseudonym and
/// account-user rows. Pass a timestamp to insert missing rows and return
/// the users who gained rows. Without one, a required insert returns None
/// before any write. A student view user always returns None.
pub async fn rebuild_account_associations(
    conn: &mut PgConnection,
    user_ids: &[i64],
    create_at: Option<NaiveDateTime>,
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    let fake: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.users WHERE id = ANY($1) AND preferences LIKE '%fake_student%')",
    )
    .bind(user_ids)
    .fetch_one(&mut *conn)
    .await?;
    if fake {
        return Ok(None);
    }
    let insert = create_at.map(|now| (now, false));
    Ok(reconcile_associations(conn, user_ids, insert, false).await?.map(|(_, users)| users))
}

/// User#update_account_associations. Return the number of root rows
/// created for the caller's after-commit update_root_account_ids jobs.
pub async fn sync_user_account_associations(
    conn: &mut PgConnection,
    user_id: i64,
    fake_student: bool,
    now: NaiveDateTime,
) -> Result<usize, sqlx::Error> {
    reconcile_associations(conn, &[user_id], Some((now, fake_student)), false).await?.map(|(gained, _)| gained).ok_or(sqlx::Error::RowNotFound)
}

/// perform_sis_reactivation runs update_account_associations with the
/// registered state set in memory, before saving the user.
pub(crate) async fn sync_reactivated_associations(
    conn: &mut PgConnection,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<usize, sqlx::Error> {
    reconcile_associations(conn, &[user_id], Some((now, false)), true).await?.map(|(gained, _)| gained).ok_or(sqlx::Error::RowNotFound)
}

async fn reconcile_associations(
    conn: &mut PgConnection,
    user_ids: &[i64],
    insert: Option<(NaiveDateTime, bool)>,
    reactivating: bool,
) -> Result<Option<(usize, Vec<i64>)>, sqlx::Error> {
    use std::collections::{BTreeMap, HashMap};
    let mut ids = user_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let users: Vec<(i64, String, Option<String>)> =
        sqlx::query_as("SELECT id, workflow_state, preferences FROM users WHERE id = ANY($1)")
            .bind(&ids)
            .fetch_all(&mut *conn)
            .await?;
    if insert.is_none() && users.iter().any(|(_, _, p)| p.as_deref().is_some_and(|p| p.contains("fake_student"))) {
        return Ok(None);
    }
    // enrollments (through the section's course and its non-xlisted
    // course), active pseudonyms, active account users
    let mappings: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT e.user_id, c.account_id FROM courses c
           JOIN course_sections cs ON cs.course_id = c.id
           JOIN enrollments e ON e.course_section_id = cs.id
          WHERE e.user_id = ANY($1) AND e.workflow_state NOT IN ('deleted', 'rejected') AND e.type <> 'StudentViewEnrollment'
         UNION
         SELECT e.user_id, c.account_id FROM courses c
           JOIN course_sections cs ON cs.nonxlist_course_id = c.id
           JOIN enrollments e ON e.course_section_id = cs.id
          WHERE e.user_id = ANY($1) AND e.workflow_state NOT IN ('deleted', 'rejected') AND e.type <> 'StudentViewEnrollment'
         UNION
         SELECT user_id, account_id FROM pseudonyms WHERE user_id = ANY($1) AND workflow_state <> 'deleted'
         UNION
         SELECT user_id, account_id FROM account_users WHERE user_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let current: Vec<(i64, i64, i64, i32)> =
        sqlx::query_as("SELECT id, user_id, account_id, depth FROM user_account_associations WHERE user_id = ANY($1)")
            .bind(&ids)
            .fetch_all(&mut *conn)
            .await?;

    let mut chains: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut desired: HashMap<i64, BTreeMap<i64, i32>> = HashMap::new();
    for (uid, state, _) in &users {
        let entry = desired.entry(*uid).or_default();
        if (!reactivating && matches!(state.as_str(), "creation_pending" | "deleted")) || insert.is_some_and(|(_, fake)| fake) {
            continue;
        }
        for &(_, aid) in mappings.iter().filter(|(u, _)| u == uid) {
            if !chains.contains_key(&aid) {
                let mut chain = vec![aid];
                let mut cur = aid;
                while let Some(parent) = sqlx::query_scalar::<_, Option<i64>>(
                    "SELECT parent_account_id FROM accounts WHERE id = $1 AND root_account_id <> 0",
                )
                .bind(cur)
                .fetch_optional(&mut *conn)
                .await?
                .flatten()
                {
                    if chain.contains(&parent) || chain.len() > 32 {
                        break;
                    }
                    chain.push(parent);
                    cur = parent;
                }
                chains.insert(aid, chain);
            }
            for (depth, &a) in chains[&aid].iter().enumerate() {
                let d = depth as i32;
                entry.entry(a).and_modify(|x| *x = (*x).min(d)).or_insert(d);
            }
        }
    }
    let mut depth_updates = Vec::new();
    let mut to_delete = Vec::new();
    for (id, uid, aid, depth) in &current {
        match desired.get(uid).and_then(|m| m.get(aid)) {
            Some(d) if d != depth => depth_updates.push((*id, *d)),
            Some(_) => {}
            None => to_delete.push(*id),
        }
    }
    let mut gained_roots = 0;
    let mut inserted = Vec::new();
    for &uid in &ids {
        let Some(accounts) = desired.get(&uid) else { continue };
        for (&aid, &depth) in accounts {
            if current.iter().any(|(_, u, a, _)| *u == uid && *a == aid) {
                continue;
            }
            let Some((now, _)) = insert else { return Ok(None) };
            let root = sqlx::query_scalar::<_, i64>(
                "INSERT INTO user_account_associations (user_id, account_id, root_account_id, depth, created_at, updated_at)
                 SELECT $1, id, COALESCE(NULLIF(root_account_id, 0), id), $3, $4, $4 FROM accounts WHERE id = $2
                 ON CONFLICT (user_id, account_id) DO NOTHING RETURNING root_account_id",
            )
            .bind(uid)
            .bind(aid)
            .bind(depth)
            .bind(now)
            .fetch_optional(&mut *conn)
            .await?;
            if root.is_some() && inserted.last() != Some(&uid) {
                inserted.push(uid);
            }
            if root == Some(aid) {
                gained_roots += 1;
            } else if root.is_none() {
                sqlx::query("UPDATE user_account_associations SET depth = $3 WHERE user_id = $1 AND account_id = $2 AND depth > $3")
                    .bind(uid).bind(aid).bind(depth).execute(&mut *conn).await?;
            }
        }
    }
    for (id, d) in depth_updates {
        sqlx::query("UPDATE user_account_associations SET depth = $2 WHERE id = $1")
            .bind(id)
            .bind(d)
            .execute(&mut *conn)
            .await?;
    }
    if !to_delete.is_empty() {
        sqlx::query("DELETE FROM user_account_associations WHERE id = ANY($1)")
            .bind(&to_delete)
            .execute(&mut *conn)
            .await?;
    }
    Ok(Some((gained_roots, inserted)))
}

/// `Course#update_enrolled_users` for a deleted course: the course's
/// not-deleted enrollments become deleted (`update_all`, no timestamps).
/// Its enrollment-state update re-reads that scope after the flip and
/// matches nothing, as in Rails. Returns the enrollments' user ids.
pub async fn delete_course_enrollments(conn: &mut PgConnection, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let user_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments WHERE course_id = $1 AND workflow_state <> 'deleted' ORDER BY user_id",
    )
    .bind(course_id)
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query("UPDATE enrollments SET workflow_state = 'deleted', archived_at = NULL WHERE course_id = $1 AND workflow_state <> 'deleted'")
        .bind(course_id)
        .execute(&mut *conn)
        .await?;
    Ok(user_ids)
}

/// `observed_users`' `has_own_enrollments`: an `active_or_pending_by_date`
/// enrollment in the course that isn't an observer's with an associated user.
pub async fn course_user_has_own_current_enrollment(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
          WHERE e.course_id = $1 AND e.user_id = $2 AND es.restricted_access = FALSE
            AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
            AND (e.type <> 'ObserverEnrollment' OR e.associated_user_id IS NULL))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `Api.sis_relation` for `sis_user_id:`: the users of the root account's
/// active pseudonyms with that SIS id.
pub async fn user_ids_by_sis_user_id(pool: &PgPool, root_account_id: i64, sis_user_id: &str) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.pseudonyms
          WHERE account_id = $1 AND sis_user_id = $2 AND workflow_state <> 'deleted' ORDER BY user_id",
    )
    .bind(root_account_id)
    .bind(sis_user_id)
    .fetch_all(pool)
    .await
}

/// `Course#user_is_student?(user)`: an `active_by_date` StudentEnrollment
/// (the caller checks `available?`).
pub async fn course_user_is_active_student(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id
          WHERE e.course_id = $1 AND e.user_id = $2 AND e.type = 'StudentEnrollment' AND es.state = 'active')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// The course's student enrollments' users in any state (EffectiveDueDates
/// applies its own enrollment filters).
pub async fn course_any_student_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments
          WHERE course_id = $1 AND type IN ('StudentEnrollment', 'StudentViewEnrollment') ORDER BY user_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `User#visible_groups`: `current_groups` (accepted memberships in
/// collaborative, not-deleted groups; no ORDER BY in Rails, membership order
/// here) kept by `filter_visible_groups_for_user`. Each row: group id, name,
/// context name, and the course's non-default term name.
pub async fn user_visible_groups(pool: &PgPool, user_id: i64) -> Result<Vec<(i64, Option<String>, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.name,
                CASE WHEN g.context_type = 'Course' THEN c.name ELSE a.name END,
                CASE WHEN g.context_type = 'Course' AND t.id IS NOT NULL
                          AND t.name IS DISTINCT FROM 'Default Term' THEN t.name END
           FROM public.group_memberships gm
           JOIN public.groups g ON g.id = gm.group_id
           LEFT JOIN public.courses c ON g.context_type = 'Course' AND c.id = g.context_id
           LEFT JOIN public.accounts a ON g.context_type = 'Account' AND a.id = g.context_id
           LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id
          WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted'
            AND g.workflow_state <> 'deleted' AND COALESCE(g.non_collaborative, false) = false
            AND (g.context_type <> 'Course' OR EXISTS(
                  SELECT 1 FROM public.enrollments e JOIN public.courses ec ON ec.id = e.course_id
                   WHERE e.user_id = $1 AND e.course_id = g.context_id
                     AND e.workflow_state IN ('active', 'invited') AND ec.workflow_state <> 'deleted'
                     AND (e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') OR ec.workflow_state = 'available')))
          ORDER BY gm.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `User#has_student_enrollment?` (as `dashboard_html_facts` reads it).
pub async fn user_has_student_enrollment(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments e
          WHERE e.user_id = $1 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
            AND e.workflow_state NOT IN ('rejected', 'inactive', 'deleted'))",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}


/// The course's `creation_pending` enrollments (`invite_uninvited_students`).
pub async fn course_creation_pending_enrollment_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.enrollments WHERE course_id = $1 AND workflow_state = 'creation_pending' ORDER BY id")
        .bind(course_id)
        .fetch_all(pool)
        .await
}


/// `Course#enrollment_visibility_level_for` as `users_visible_to` applies it
/// (`apply_enrollment_visibilities_internal`). The ids are the viewer's
/// sections, or the viewer and the users they observe.
#[derive(Debug, Clone)]
pub enum Visibility {
    Full,
    Limited,
    Sections(Vec<i64>),
    SectionsLimited(Vec<i64>),
    Restricted(Vec<i64>),
}

impl Visibility {
    /// The predicate on `e` (enrollments), with the ids bound as `$n`.
    fn clause(&self, n: usize) -> String {
        const LIMITED_TYPES: &str = "e.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment')";
        match self {
            // the ids are bound either way; Postgres refuses an unused parameter
            Visibility::Full => format!("(${n}::int8[] IS NULL OR TRUE)"),
            Visibility::Limited => format!("(${n}::int8[] IS NULL OR TRUE) AND {LIMITED_TYPES}"),
            Visibility::Sections(_) => format!("e.course_section_id = ANY(${n})"),
            Visibility::SectionsLimited(_) => format!("e.course_section_id = ANY(${n}) AND {LIMITED_TYPES}"),
            Visibility::Restricted(_) => format!("e.user_id = ANY(${n})"),
        }
    }

    fn ids(&self) -> Vec<i64> {
        match self {
            Visibility::Full | Visibility::Limited => vec![],
            Visibility::Sections(v) | Visibility::SectionsLimited(v) | Visibility::Restricted(v) => v.clone(),
        }
    }
}

/// `section_visibilities_for(user)`: the viewer's enrollments in the course
/// that aren't deleted, rejected or inactive (temporary ones only while active):
/// section, `limit_privileges_to_course_section`, associated user.
pub async fn course_section_visibilities(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, bool, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.course_section_id, e.limit_privileges_to_course_section, e.associated_user_id
           FROM public.enrollments e LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
          WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
            AND (e.temporary_enrollment_source_user_id IS NULL OR es.state = 'active')
          ORDER BY e.id",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// `Course#reset_content`
// ---------------------------------------------------------------------------

/// What `reset_content` reads off the old course before it changes it.
#[derive(Debug, FromRow)]
pub struct ResetSource {
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub self_enrollment: Option<bool>,
    pub has_self_enrollment_code: bool,
    pub group_weighting_scheme: Option<String>,
    pub settings: Option<String>,
    pub stuck_sis_fields: Option<String>,
    pub default_wiki_editing_roles: Option<String>,
    /// an admin (TA, teacher, designer) enrollment that isn't deleted
    pub has_admins: bool,
    /// `account.effective_course_template`: the first `course_template_id`
    /// up the account chain, unless it is 0
    pub course_template: bool,
}

pub async fn reset_source(pool: &PgPool, course_id: i64, chain_ids: &[i64]) -> Result<Option<ResetSource>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.name, c.course_code, c.self_enrollment, c.self_enrollment_code IS NOT NULL AS has_self_enrollment_code,
                c.group_weighting_scheme, c.settings, c.stuck_sis_fields, c.default_wiki_editing_roles,
                EXISTS (SELECT 1 FROM public.enrollments e WHERE e.course_id = c.id
                          AND e.workflow_state <> 'deleted'
                          AND e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment')) AS has_admins,
                COALESCE((SELECT a.course_template_id <> 0 FROM unnest($2::bigint[]) WITH ORDINALITY ch(id, n)
                          JOIN public.accounts a ON a.id = ch.id
                          WHERE a.course_template_id IS NOT NULL ORDER BY ch.n LIMIT 1), false) AS course_template
         FROM public.courses c WHERE c.id = $1",
    )
    .bind(course_id)
    .bind(chain_ids)
    .fetch_optional(pool)
    .await
}

/// Course defaults prepared before any writes. An absent settings
/// override keeps the serialized settings on the source row.
pub struct ResetDefaults {
    pub name: String,
    pub course_code: String,
    pub old_settings: Option<String>,
    pub new_settings: Option<String>,
    pub horizon: bool,
    pub career_only: bool,
    pub generated_code: Option<String>,
}

/// The column work of `Course#reset_content` inside its transaction: the
/// old course saved without its unique ids, a new course from every other
/// column (`keys_to_copy`), sections, enrollments and favorites moved, and
/// the old course deleted. `reset_uuid` is `reset_uuid_on_course_reset`:
/// with it the new course gets `fresh_uuid`; without it the new course keeps
/// the old uuid and the old course gets `fresh_uuid` (`assign_uuid`).
/// Returns the new course id and the moved enrollments' user ids.
#[allow(clippy::too_many_arguments)]
pub async fn reset_course_content(
    conn: &mut PgConnection,
    old_id: i64,
    root_account_id: i64,
    chain_ids: &[i64],
    workflow_state: &str,
    reset_uuid: bool,
    fresh_uuid: &str,
    defaults: ResetDefaults,
    now: NaiveDateTime,
) -> Result<(i64, Vec<i64>), sqlx::Error> {
    const EXEMPT: &[&str] = &[
        "id", "created_at", "updated_at", "syllabus_body", "wiki_id", "default_view",
        "tab_configuration", "lti_context_id", "workflow_state", "latest_outcome_import_id",
        "grading_standard_id", "uuid", "allow_student_wiki_edits",
        "settings", "horizon_course", "career_learning_library_only",
        // read before the old course's first save clears them
        "sis_source_id", "sis_batch_id", "integration_id", "self_enrollment_code", "self_enrollment",
    ];
    let cols: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = 'courses' ORDER BY ordinal_position",
    )
    .fetch_all(&mut *conn)
    .await?;
    let copied: Vec<String> = cols
        .into_iter()
        .filter(|c| !EXEMPT.contains(&c.as_str()))
        .map(|c| format!("\"{c}\""))
        .collect();
    let (sis, batch, integ, code, self_enr, old_uuid): (
        Option<String>, Option<i64>, Option<String>, Option<String>, Option<bool>, Option<String>,
    ) = sqlx::query_as(
        "SELECT sis_source_id, sis_batch_id, integration_id, self_enrollment_code, self_enrollment, uuid
         FROM courses WHERE id = $1 FOR UPDATE",
    )
    .bind(old_id)
    .fetch_one(&mut *conn)
    .await?;
    // first `save!`: frees the unique columns for the new course
    sqlx::query(
        "UPDATE courses SET self_enrollment_code = NULL, self_enrollment = false,
           sis_source_id = NULL, sis_batch_id = NULL, integration_id = NULL,
           uuid = CASE WHEN $2 THEN uuid ELSE $3 END, updated_at = $4,
           name = $5, course_code = $6, settings = COALESCE($7, settings),
           license = CASE WHEN license <> ALL($8::text[]) THEN 'private' ELSE license END
         WHERE id = $1",
    )
    .bind(old_id)
    .bind(reset_uuid)
    .bind(fresh_uuid)
    .bind(now)
    .bind(defaults.name)
    .bind(defaults.course_code)
    .bind(defaults.old_settings)
    .bind(VALID_LICENSES)
    .execute(&mut *conn)
    .await?;
    let new_uuid = if reset_uuid { Some(fresh_uuid.to_string()) } else { old_uuid };
    let list = copied.join(", ");
    let new_id: i64 = sqlx::query_scalar(&format!(
        "INSERT INTO courses ({list}, sis_source_id, sis_batch_id, integration_id,
            self_enrollment_code, self_enrollment, uuid, workflow_state, default_view,
            allow_student_wiki_edits, created_at, updated_at, settings, horizon_course, career_learning_library_only)
         SELECT {list}, $2, $3, $4, $5, $6, $7, $8, 'modules',
            COALESCE('students' = ANY(string_to_array(default_wiki_editing_roles, ',')), false), $9, $9, COALESCE($10, settings), $11, $12
         FROM courses WHERE id = $1
         RETURNING id"
    ))
    .bind(old_id)
    .bind(sis)
    .bind(batch)
    .bind(integ)
    .bind(code.or(defaults.generated_code))
    .bind(self_enr)
    .bind(new_uuid)
    .bind(workflow_state)
    .bind(now)
    .bind(defaults.new_settings)
    .bind(defaults.horizon)
    .bind(defaults.career_only)
    .fetch_one(&mut *conn)
    .await?;
    // after_create `set_default_post_policy`, then `update_account_associations`
    upsert_course_post_policy_with_root(conn, new_id, root_account_id, false, now).await?;
    insert_course_account_associations(conn, new_id, None, root_account_id, chain_ids, now).await?;
    sqlx::query("UPDATE course_sections SET course_id = $2 WHERE course_id = $1")
        .bind(old_id)
        .bind(new_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE enrollments SET course_id = $2, updated_at = $3 WHERE course_id = $1")
        .bind(old_id)
        .bind(new_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    let user_ids: Vec<i64> = sqlx::query_scalar("SELECT DISTINCT user_id FROM enrollments WHERE course_id = $1 ORDER BY user_id")
        .bind(new_id)
        .fetch_all(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE favorites SET context_id = $2, updated_at = $3
         WHERE context_type = 'Course' AND context_id = $1 AND user_id = ANY($4)",
    )
    .bind(old_id)
    .bind(new_id)
    .bind(now)
    .bind(&user_ids)
    .execute(&mut *conn)
    .await?;
    // the last `save!` runs outside `process_as_sis`: `set_sis_stickiness`
    // sticks the changed `workflow_state`, rewriting the list sorted
    sqlx::query(
        "UPDATE courses SET replacement_course_id = $2, workflow_state = 'deleted', updated_at = $3,
           stuck_sis_fields = CASE
             WHEN 'workflow_state' = ANY(string_to_array(COALESCE(stuck_sis_fields, ''), ',')) THEN stuck_sis_fields
             ELSE (SELECT string_agg(f, ',' ORDER BY f COLLATE \"C\")
                   FROM (SELECT DISTINCT f FROM unnest(string_to_array(COALESCE(stuck_sis_fields, ''), ',')
                         || ARRAY['workflow_state']) f WHERE f <> '') s)
           END
         WHERE id = $1",
    )
        .bind(old_id)
        .bind(new_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE profiles SET context_id = $2 WHERE context_type = 'Course' AND context_id = $1")
        .bind(old_id)
        .bind(new_id)
        .execute(&mut *conn)
        .await?;
    Ok((new_id, user_ids))
}


/// One row of `context#prior_users`: `@context.prior_users.by_top_enrollment`
/// (rank `:student`, then sortable name), with the top prior enrollment per
/// user (`top_enrollment_by(:user_id, :student)`) and its course score.
#[derive(Debug, sqlx::FromRow)]
pub struct PriorUserRow {
    pub id: i64,
    pub sortable_name: Option<String>,
    pub enrollment_type: String,
    pub final_score: Option<f64>,
}

const STUDENT_TYPE_RANK: &str = "CASE e.type WHEN 'StudentEnrollment' THEN 0 WHEN 'TeacherEnrollment' THEN 1 \
     WHEN 'TaEnrollment' THEN 2 WHEN 'DesignerEnrollment' THEN 3 WHEN 'StudentViewEnrollment' THEN 4 \
     WHEN 'ObserverEnrollment' THEN 5 ELSE 6 END";

pub async fn course_prior_users(pool: &PgPool, course_id: i64, limit: i64, offset: i64) -> Result<Vec<PriorUserRow>, sqlx::Error> {
    let sql = format!(
        "WITH top AS (
           SELECT DISTINCT ON (e.user_id) e.user_id, e.id, e.type, {STUDENT_TYPE_RANK} AS rank
           FROM public.enrollments e
           WHERE e.course_id = $1 AND e.workflow_state = 'completed' AND e.type <> 'StudentViewEnrollment'
           ORDER BY e.user_id, {STUDENT_TYPE_RANK}
         )
         SELECT u.id, u.sortable_name, top.type AS enrollment_type,
                (SELECT s.final_score FROM public.scores s
                  WHERE s.enrollment_id = top.id AND s.course_score AND s.workflow_state <> 'deleted' LIMIT 1) AS final_score
         FROM top JOIN public.users u ON u.id = top.user_id
         ORDER BY top.rank, u.sortable_name COLLATE \"public\".\"und-u-kn-true\", u.id
         LIMIT $2 OFFSET $3"
    );
    sqlx::query_as(&sql).bind(course_id).bind(limit).bind(offset).fetch_all(pool).await
}

/// `Course#set_concluded_assignments_grading_standard`: letter grade and GPA
/// assignments without a scheme keep the default one (`update_all`, every
/// workflow state).
pub async fn set_concluded_assignments_grading_standard(
    conn: &mut PgConnection,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assignments SET grading_standard_id = 0, updated_at = $2
         WHERE context_id = $1 AND context_type = 'Course'
           AND grading_type IN ('letter_grade', 'gpa_scale') AND grading_standard_id IS NULL",
    )
    .bind(course_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// CoursesController#reset_test_student removes the fake student's
/// submission history, including versions and grade audit records.
pub async fn reset_test_student_destroy(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<Vec<i64>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let submissions: Vec<i64> = sqlx::query_scalar("SELECT id FROM submissions WHERE user_id = $1")
        .bind(scope.stored(user_id)?).fetch_all(&mut *scope.tx).await?;
    sqlx::query("DELETE FROM assessment_requests WHERE user_id = $1")
        .bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    sqlx::query("DELETE FROM moderated_grading_selections WHERE student_id = $1")
        .bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    if !submissions.is_empty() {
        sqlx::query("DELETE FROM submission_comments WHERE provisional_grade_id IN
                     (SELECT id FROM moderated_grading_provisional_grades WHERE submission_id = ANY($1))")
            .bind(&submissions).execute(&mut *scope.tx).await?;
        for table in [
            "auto_grade_results", "moderated_grading_provisional_grades", "originality_reports",
            "anonymous_or_moderation_events", "submission_comments", "submission_drafts",
            "lti_results", "auditor_grade_change_records",
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE submission_id = ANY($1)"))
                .bind(&submissions).execute(&mut *scope.tx).await?;
        }
        sqlx::query("WITH removed AS (
                         DELETE FROM stream_items WHERE asset_type = 'Submission' AND asset_id = ANY($1) RETURNING id
                     ) DELETE FROM stream_item_instances WHERE stream_item_id IN (SELECT id FROM removed)")
            .bind(&submissions).execute(&mut *scope.tx).await?;
        sqlx::query("DELETE FROM versions WHERE versionable_type = 'Submission' AND versionable_id = ANY($1)")
            .bind(&submissions).execute(&mut *scope.tx).await?;
    }
    sqlx::query("DELETE FROM quiz_submission_events WHERE quiz_submission_id IN
                 (SELECT id FROM quiz_submissions WHERE user_id = $1)")
        .bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    sqlx::query("DELETE FROM quiz_submissions WHERE user_id = $1").bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    sqlx::query("DELETE FROM learning_outcome_results WHERE user_id = $1").bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    // Enrollment#destroy recomputes scores for sections still enrolled.
    let enrollments: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, course_id FROM enrollments WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    ).bind(scope.stored(user_id)?).fetch_all(&mut *scope.tx).await?;
    for (i, &(id, course)) in enrollments.iter().enumerate() {
        crate::enrollments_store::soft_delete_enrollment_scores(&mut scope.tx, id, now).await?;
        let remaining: Vec<_> = enrollments[i+1..].iter()
            .filter_map(|&(other, cid)| (cid == course).then_some(other)).collect();
        if !remaining.is_empty() {
            crate::grade_calculator::recompute_remaining(pool, &mut scope.tx, user_id, course, &remaining, now).await?;
        }
    }
    crate::users_destroy_rows::delete_all_user_associations(&mut scope.tx, user_id).await?;
    crate::users_destroy_rows::delete_gradebook_filters(&mut scope.tx, user_id).await?;
    sqlx::query("UPDATE enrollments SET workflow_state = 'deleted', updated_at = $2 WHERE user_id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query(
        "UPDATE enrollment_states SET state = 'deleted', state_is_current = true, state_started_at = NULL,
           state_valid_until = NULL, lock_version = lock_version + 1, updated_at = $2
         WHERE enrollment_id IN (SELECT id FROM enrollments WHERE user_id = $1)",
    )
    .bind(scope.stored(user_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM submissions WHERE user_id = $1").bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    let pseudonym_ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE pseudonyms SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 WHERE user_id = $1 AND workflow_state <> 'deleted' RETURNING id",
    )
    .bind(scope.stored(user_id)?)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?;
    sqlx::query("UPDATE users SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    let __res = scope.returned_slice(pseudonym_ids)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `course.quiz_migration_alert_for_user(user_id)&.destroy` (`courses#dismiss_migration_limitation_msg`).
pub async fn delete_quiz_migration_alert(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.quiz_migration_alerts WHERE course_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some(id) = id else {
        return Ok(false);
    };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query("DELETE FROM quiz_migration_alerts WHERE id = $1")
        .bind(id)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    Ok(true)
}

/// `(self_enrollment_code, md5(uuid || '_for_' || id))` for `courses#self_enrollment`.
pub async fn course_self_enrollment_codes(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<(Option<String>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT self_enrollment_code, md5(COALESCE(uuid, '') || '_for_' || id::text) \
         FROM public.courses WHERE id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextEnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub uuid: Option<String>,
    pub self_enrolled: Option<bool>,
    pub temporary_enrollment_source_user_id: Option<i64>,
}

/// `@context.enrollments.where(user_id:).joins(:enrollment_state).order(state_by_date_rank_sql, type_rank_sql).first`.
pub async fn context_enrollment_for_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<ContextEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.root_account_id, e.workflow_state, e.uuid, e.self_enrolled, \
                e.temporary_enrollment_source_user_id \
         FROM public.enrollments e \
         JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 \
         ORDER BY \
           CASE es.state \
             WHEN 'active' THEN 0 \
             WHEN 'invited' THEN 1 \
             WHEN 'creation_pending' THEN 2 \
             WHEN 'completed' THEN 3 \
             WHEN 'inactive' THEN 4 \
             WHEN 'rejected' THEN 5 \
             WHEN 'deleted' THEN 6 \
             ELSE 7 END ASC, \
           CASE e.type \
             WHEN 'TeacherEnrollment' THEN 0 \
             WHEN 'TaEnrollment' THEN 1 \
             WHEN 'DesignerEnrollment' THEN 2 \
             WHEN 'StudentEnrollment' THEN 3 \
             WHEN 'StudentViewEnrollment' THEN 4 \
             WHEN 'ObserverEnrollment' THEN 5 \
             ELSE 6 END ASC, \
           e.id ASC \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

// --- Wave 16 Batch 2 (courses_rows.rs) ---
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GradePublishingStudentRow {
    pub user_id: i64,
    pub user_name: Option<String>,
    pub user_sortable_name: Option<String>,
    pub grade_publishing_status: Option<String>,
    pub grade_publishing_message: Option<String>,
}

/// Course#student_enrollments.not_fake, the same scope used to collect
/// publication statuses. update_all leaves enrollment timestamps alone.
pub async fn begin_grade_publication(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
    student: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    sqlx::query_scalar(
        "UPDATE enrollments SET grade_publishing_status = 'pending',
                grade_publishing_message = NULL, last_publish_attempt_at = $2
         WHERE course_id = $1 AND type = 'StudentEnrollment' AND ($3::bigint IS NULL OR user_id = $3)
           AND workflow_state NOT IN ('rejected','completed','deleted','inactive')
         RETURNING id"
    ).bind(scope.stored(course_id)?).bind(now).bind(scope.stored_opt(student)?).fetch_all(&mut *scope.tx).await

    }?;
    let __res = scope.returned_slice(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn set_grade_publication_status(
    pool: &PgPool,
    ids: &[i64],
    status: &str,
    message: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_any(pool, ids).await?;
    sqlx::query(
        "UPDATE enrollments SET grade_publishing_status = $2, grade_publishing_message = $3
         WHERE id = ANY($1)"
    ).bind(scope.stored_slice(ids)?).bind(status).bind(message).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

#[derive(FromRow)]
pub struct GradeExportRow {
    pub id: i64,
    pub user_id: i64,
    pub section_id: i64,
    pub section_sis: Option<String>,
    pub status: String,
    pub student_sis: Option<String>,
    pub publisher_sis: Option<String>,
    pub score: Option<f64>,
    pub custom_status: Option<String>,
}

/// The Instructure CSV includes each SIS pseudonym in this root, or a
/// single empty SIS field when the student has none.
pub async fn grade_export_rows(
    pool: &PgPool,
    ids: &[i64],
    publisher: i64,
    overrides: bool,
) -> Result<Vec<GradeExportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_section_id AS section_id, cs.sis_source_id AS section_sis,
                e.workflow_state AS status, p.sis_user_id AS student_sis,
                (SELECT pub.sis_user_id FROM public.pseudonyms pub
                 WHERE pub.user_id = $2 AND pub.account_id = e.root_account_id
                   AND pub.workflow_state = 'active' AND pub.sis_user_id IS NOT NULL
                 ORDER BY pub.unique_id, pub.position LIMIT 1) AS publisher_sis,
                COALESCE(CASE WHEN $3 THEN s.override_score END, s.final_score)::float8 AS score,
                gs.name AS custom_status
         FROM public.enrollments e
         JOIN public.users u ON u.id = e.user_id
         JOIN public.course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN public.pseudonyms p ON p.user_id = e.user_id AND p.account_id = e.root_account_id
             AND p.workflow_state = 'active' AND p.sis_user_id IS NOT NULL
         LEFT JOIN public.scores s ON s.enrollment_id = e.id AND s.course_score AND s.workflow_state <> 'deleted'
         LEFT JOIN public.custom_grade_statuses gs ON gs.id = s.custom_grade_status_id
             AND gs.root_account_id = e.root_account_id AND gs.workflow_state = 'active'
         WHERE e.id = ANY($1)
         ORDER BY u.sortable_name, e.id, p.unique_id, p.position"
    ).bind(ids).bind(publisher).bind(overrides).fetch_all(pool).await
}

pub async fn course_student_grade_publishing_rows(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<GradePublishingStudentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id AS user_id, u.name AS user_name, u.sortable_name AS user_sortable_name,
                e.grade_publishing_status, e.grade_publishing_message
         FROM public.enrollments e
         JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1 AND e.type = 'StudentEnrollment'
           AND e.workflow_state NOT IN ('rejected','completed','deleted','inactive')
         ORDER BY e.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_has_user_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1 AND user_id = $2
              AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn set_user_enrollments_section_limit(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    limited: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "UPDATE enrollments
         SET limit_privileges_to_course_section = $1, updated_at = $2
         WHERE course_id = $3 AND user_id = $4
           AND limit_privileges_to_course_section IS DISTINCT FROM $1",
    )
    .bind(limited)
    .bind(now)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// Note: account_offline_web_export_enabled belongs in canvas-web (uses canvas_policy::facts::Settings).

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct YoutubeProgressRow {
    pub id: i64,
    pub workflow_state: String,
    pub results: Option<String>,
}

pub async fn last_youtube_migration_scan_progress(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<YoutubeProgressRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, results FROM public.progresses
         WHERE context_type = 'Course' AND context_id = $1 AND tag = 'youtube_embed_scan'
         ORDER BY id DESC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn pending_youtube_convert_progresses(
    pool: &PgPool,
    course_id: i64,
    resource_key: &str,
) -> Result<Vec<YoutubeProgressRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, results FROM public.progresses
         WHERE context_type = 'Course' AND context_id = $1
           AND tag = 'youtube_embed_convert'
           AND workflow_state IN ('queued', 'running')
           AND message = $2
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(resource_key)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PairingStudentRow {
    pub user_id: i64,
    pub sortable_name: Option<String>,
    pub sis_user_id: Option<String>,
}

pub async fn account_has_self_registration(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    let jit: Option<bool> = sqlx::query_scalar(
        "SELECT jit_provisioning FROM public.authentication_providers
         WHERE account_id = $1 AND auth_type = 'canvas' AND workflow_state = 'active'
         ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await?;
    Ok(jit.unwrap_or(false))
}

pub async fn course_active_students_for_pairing(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<PairingStudentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT u.id AS user_id, u.sortable_name,
                (SELECT p.sis_user_id FROM public.pseudonyms p
                 WHERE p.user_id = u.id AND p.workflow_state = 'active'
                 ORDER BY p.position ASC, p.id ASC LIMIT 1) AS sis_user_id
         FROM public.enrollments e
         JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1 AND e.type = 'StudentEnrollment' AND e.workflow_state = 'active'
         ORDER BY u.sortable_name ASC, u.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn insert_observer_pairing_code(
    pool: &PgPool,
    user_id: i64,
    code: &str,
    expires_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "INSERT INTO observer_pairing_codes
           (user_id, code, expires_at, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $4)",
    )
    .bind(scope.stored(user_id)?)
    .bind(code)
    .bind(expires_at)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn unconclude_course_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE courses
         SET workflow_state = 'available', updated_at = $1
         WHERE id = $2",
    )
    .bind(now)
    .bind(course_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}


pub async fn course_has_observer_enrollment(pool: &PgPool, course_id: i64, eid: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments WHERE id = $1 AND course_id = $2 AND type = 'ObserverEnrollment' AND workflow_state NOT IN ('rejected', 'deleted'))",
    )
    .bind(eid).bind(course_id).fetch_one(pool).await
}

pub async fn course_has_student(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments WHERE course_id = $1 AND user_id = $2 AND type IN ('StudentEnrollment', 'StudentViewEnrollment') AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))",
    )
    .bind(course_id).bind(user_id).fetch_one(pool).await
}

pub async fn set_enrollment_associated_user(pool: &PgPool, eid: i64, student_id: Option<i64>, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, eid).await?;
    sqlx::query("UPDATE enrollments SET associated_user_id = $1, updated_at = $2 WHERE id = $3")
        .bind(scope.stored_opt(student_id)?).bind(now).bind(scope.stored(eid)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MoveEnrollmentBasic {
    pub id: i64,
    pub user_id: i64,
    pub r#type: String,
    pub associated_user_id: Option<i64>,
    pub sis_batch_id: Option<i64>,
}

pub async fn find_course_enrollment_basic(pool: &PgPool, course_id: i64, eid: i64) -> Result<Option<MoveEnrollmentBasic>, sqlx::Error> {
    sqlx::query_as("SELECT id, user_id, type, associated_user_id, sis_batch_id FROM public.enrollments WHERE id = $1 AND course_id = $2 AND workflow_state <> 'deleted'")
        .bind(eid).bind(course_id).fetch_optional(pool).await
}

pub async fn has_duplicate_section_enrollment(
    pool: &PgPool, course_id: i64, eid: i64, user_id: i64, section_id: i64, enr_type: &str, assoc_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments WHERE course_id = $1 AND id <> $2 AND user_id = $3 AND course_section_id = $4 AND type = $5 AND (associated_user_id IS NULL OR associated_user_id = $6))",
    )
    .bind(course_id).bind(eid).bind(user_id).bind(section_id).bind(enr_type).bind(assoc_id)
    .fetch_one(pool).await
}

pub async fn course_has_section(pool: &PgPool, course_id: i64, section_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.course_sections WHERE id = $1 AND course_id = $2)")
        .bind(section_id).bind(course_id).fetch_one(pool).await
}

pub async fn update_enrollment_section(pool: &PgPool, eid: i64, section_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, eid).await?;
    sqlx::query("UPDATE enrollments SET course_section_id = $1, updated_at = $2 WHERE id = $3")
        .bind(scope.stored(section_id)?).bind(now).bind(scope.stored(eid)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn enrollment_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(t)::text FROM public.enrollments t WHERE id = $1").bind(id).fetch_optional(pool).await
}


/// A course group for `load_all_contexts`' CONTEXTS map.
#[derive(Clone, Debug, FromRow)]
pub struct ContextsGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub category: Option<String>,
}

/// `course.groups.active` (collaborative, not deleted), Rails' query with no
/// ORDER BY (the map keeps load order), and each group's category name.
pub async fn course_groups_for_contexts(pool: &PgPool, course_id: i64) -> Result<Vec<ContextsGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.name, g.workflow_state,
                (SELECT gc.name FROM public.group_categories gc WHERE gc.id = g.group_category_id) AS category
         FROM public.groups g
         WHERE g.context_id = $1 AND g.context_type = 'Course' AND g.non_collaborative = false
           AND g.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// WebZipExport (`courses#start_offline_web_export`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct RunningWebZipExportRow {
    pub id: i64,
    pub workflow_state: String,
    pub updated_at: NaiveDateTime,
    pub progress_id: Option<i64>,
    pub progress_state: Option<String>,
    pub progress_updated_at: Option<NaiveDateTime>,
}

/// `course.web_zip_exports.visible_to(user).running.first` with its `job_progress`.
pub async fn running_web_zip_export(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<RunningWebZipExportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.workflow_state, e.updated_at,
                p.id AS progress_id, p.workflow_state AS progress_state, p.updated_at AS progress_updated_at
         FROM public.epub_exports e
         LEFT JOIN LATERAL (
           SELECT id, workflow_state, updated_at FROM public.progresses
           WHERE context_type = 'EpubExport' AND context_id = e.id
           ORDER BY id DESC LIMIT 1
         ) p ON TRUE
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.type = 'WebZipExport'
           AND e.workflow_state IN ('created', 'exporting', 'generating')
         ORDER BY e.id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn fail_stuck_web_zip_export(
    conn: &mut PgConnection,
    export_id: i64,
    progress_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE epub_exports SET workflow_state = 'failed', updated_at = $2 WHERE id = $1")
        .bind(export_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    if let Some(pid) = progress_id {
        sqlx::query("UPDATE progresses SET workflow_state = 'failed', updated_at = $2 WHERE id = $1")
            .bind(pid)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Inserts a `WebZipExport` (`epub_exports`) row and its initial `Progress` row (`tag = 'web_zip_export'`).
pub async fn create_web_zip_export(
    conn: &mut PgConnection,
    course_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(i64, i64), sqlx::Error> {
    let export_id: i64 = sqlx::query_scalar(
        "INSERT INTO epub_exports (course_id, user_id, workflow_state, type, created_at, updated_at)
         VALUES ($1, $2, 'created', 'WebZipExport', $3, $3)
         RETURNING id",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    let progress_id: i64 = sqlx::query_scalar(
        "INSERT INTO progresses (context_id, context_type, tag, workflow_state, completion, created_at, updated_at)
         VALUES ($1, 'EpubExport', 'web_zip_export', 'queued', 0.0, $2, $2)
         RETURNING id",
    )
    .bind(export_id)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    Ok((export_id, progress_id))
}

// ============================================================================
// Horizon (`horizon#convert_course`, `horizon#revert_course`, `HorizonValidators`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct HorizonAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub group_category_id: Option<i64>,
    pub submission_types: Option<String>,
    pub peer_reviews: Option<bool>,
    pub peer_reviews_assigned: Option<bool>,
    pub workflow_state: String,
    pub has_active_rubric: bool,
    pub has_published_module: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct HorizonNamedRow {
    pub id: i64,
    pub name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct HorizonQuizRow {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
}

#[derive(Clone, Debug)]
pub struct HorizonValidationData {
    pub assignments: Vec<HorizonAssignmentRow>,
    pub groups: Vec<HorizonNamedRow>,
    pub discussions: Vec<HorizonNamedRow>,
    pub quizzes: Vec<HorizonQuizRow>,
    pub collaborations: Vec<HorizonNamedRow>,
    pub outcomes: Vec<HorizonNamedRow>,
}

pub async fn horizon_validation_data(
    pool: &PgPool,
    course_id: i64,
) -> Result<HorizonValidationData, sqlx::Error> {
    let assignments = sqlx::query_as(
        "SELECT a.id, a.title, a.group_category_id, a.submission_types,
                a.peer_reviews, a.peer_reviews_assigned, a.workflow_state,
                EXISTS(SELECT 1 FROM public.rubric_associations ra
                       WHERE ra.association_type = 'Assignment' AND ra.association_id = a.id
                         AND ra.workflow_state = 'active') AS has_active_rubric,
                EXISTS(SELECT 1 FROM public.content_tags ct
                       JOIN public.context_modules cm ON cm.id = ct.context_module_id
                       WHERE ct.content_type = 'Assignment' AND ct.content_id = a.id
                         AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
                         AND cm.workflow_state = 'active') AS has_published_module
         FROM public.assignments a
         WHERE a.type = 'Assignment' AND a.context_id = $1 AND a.context_type = 'Course'
           AND a.workflow_state <> 'deleted'
         ORDER BY a.created_at",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let groups = sqlx::query_as(
        "SELECT id, name FROM public.groups
         WHERE context_id = $1 AND context_type = 'Course'
           AND non_collaborative = FALSE AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let discussions = sqlx::query_as(
        "SELECT id, title AS name FROM public.discussion_topics
         WHERE context_id = $1 AND context_type = 'Course'
           AND workflow_state <> 'deleted' AND COALESCE(type, '') <> 'Announcement'
         ORDER BY position DESC, created_at DESC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let quizzes = sqlx::query_as(
        "SELECT id, title, workflow_state FROM public.quizzes
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'
         ORDER BY lock_at ASC, title ASC, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let collaborations = sqlx::query_as(
        "SELECT id, title AS name FROM public.collaborations
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'
         ORDER BY title, created_at",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let outcomes = sqlx::query_as(
        "SELECT id, short_description AS name FROM public.learning_outcomes
         WHERE context_id = $1 AND context_type = 'Course'
           AND workflow_state NOT IN ('deleted', 'archived')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(HorizonValidationData { assignments, groups, discussions, quizzes, collaborations, outcomes })
}

pub async fn set_course_horizon(
    conn: &mut PgConnection,
    course_id: i64,
    horizon_course: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET horizon_course = $2, updated_at = $3 WHERE id = $1")
        .bind(course_id)
        .bind(horizon_course)
        .bind(now)
        .execute(&mut *conn)
        .await
        .map(drop)
}

// ============================================================================
// SectionsController#users (`GET /api/v1/sections/:id/users`)
// ============================================================================

/// `UserPastLtiId.manual_preload_past_lti_ids` with CourseSection as
/// the context. The user UUID remains the current one after a merge.
#[derive(sqlx::FromRow)]
pub struct SectionUserIds {
    pub id: i64,
    pub lti_id: Option<String>,
    pub past_uuid: Option<String>,
}

pub async fn section_user_ids(
    pool: &PgPool,
    section_id: i64,
    user_ids: &[i64],
) -> Result<Vec<SectionUserIds>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, COALESCE(p.user_lti_context_id, u.lti_context_id) AS lti_id,
                NULLIF(p.user_uuid, u.uuid) AS past_uuid
           FROM public.users u
           LEFT JOIN LATERAL (
               SELECT user_lti_context_id, user_uuid FROM public.user_past_lti_ids
                WHERE user_id = u.id AND context_type = 'CourseSection' AND context_id = $1 LIMIT 1
           ) p ON TRUE
          WHERE u.id = ANY($2)",
    )
    .bind(section_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub struct SectionUsersQuery<'a> {
    pub section_id: i64,
    pub root_account_id: i64,
    pub include_inactive: bool,
    pub types: Option<&'a [String]>,
    pub search_pattern: Option<&'a str>,
    pub search_id: Option<i64>,
    pub search_login: bool,
    pub search_sis: bool,
    pub search_email: bool,
    pub collation: &'a str,
    pub limit: i64,
    pub offset: i64,
}

/// `UserSearch.scope_for` / `UserSearch.for_user_in_context` for a `CourseSection`:
/// one page of user ids and the total count `Api.paginate` reads.
pub async fn section_users_page(
    pool: &PgPool,
    q: &SectionUsersQuery<'_>,
) -> Result<(Vec<i64>, i64), sqlx::Error> {
    let inactive_clause = if q.include_inactive {
        ""
    } else {
        "AND EXISTS (
           SELECT 1 FROM public.enrollment_states es
           WHERE es.enrollment_id = e.id
             AND es.restricted_access = FALSE
             AND es.state IN ('active', 'invited', 'completed', 'pending_invited', 'pending_active')
         )"
    };
    let coll = q.collation;
    let sql = format!(
        "WITH m AS (SELECT u.id, u.sortable_name FROM public.users u
         WHERE EXISTS (
           SELECT 1 FROM public.enrollments e
           WHERE e.user_id = u.id
             AND e.course_section_id = $1
             AND e.workflow_state <> 'deleted'
             AND ($2::text[] IS NULL OR e.type = ANY($2))
             {inactive_clause}
         )
         AND ($3::text IS NULL OR (
           (COALESCE(LOWER(u.name), '') || ' ' || COALESCE(LOWER(u.short_name), '')) LIKE $3
           OR ($4::int8 IS NOT NULL AND u.id = $4)
           OR ($5 AND EXISTS (
             SELECT 1 FROM public.pseudonyms p
             WHERE p.user_id = u.id AND p.account_id = $8 AND p.workflow_state = 'active'
               AND LOWER(p.unique_id) LIKE $3
           ))
           OR ($6 AND EXISTS (
             SELECT 1 FROM public.pseudonyms p
             WHERE p.user_id = u.id AND p.account_id = $8 AND p.workflow_state IN ('active', 'suspended')
               AND (LOWER(p.sis_user_id) LIKE $3 OR LOWER(p.integration_id) LIKE $3)
           ))
           OR ($7 AND EXISTS (
             SELECT 1 FROM public.communication_channels cc
             WHERE cc.user_id = u.id AND cc.workflow_state IN ('active', 'unconfirmed')
               AND cc.path_type = 'email' AND LOWER(cc.path) LIKE $3
           ))
         )))
         SELECT (SELECT COUNT(*) FROM m),
                ARRAY(SELECT id FROM m ORDER BY (sortable_name COLLATE public.\"{coll}\") ASC, id ASC
                      LIMIT $9 OFFSET $10)"
    );
    let (total, ids): (i64, Vec<i64>) = sqlx::query_as(&sql)
        .bind(q.section_id)
        .bind(q.types)
        .bind(q.search_pattern)
        .bind(q.search_id)
        .bind(q.search_login)
        .bind(q.search_sis)
        .bind(q.search_email)
        .bind(q.root_account_id)
        .bind(q.limit)
        .bind(q.offset)
        .fetch_one(pool)
        .await?;
    Ok((ids, total))
}

/// CoursesController#should_return_mcc_specific_error? checks the exact
/// account and Enrollment.active (all non-deleted rows).
pub async fn teaches_in_account(
    pool: &PgPool,
    user: i64,
    root: i64,
    account: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments e JOIN courses c ON c.id = e.course_id
            WHERE e.user_id = $1 AND c.root_account_id = $2 AND c.account_id = $3
              AND e.workflow_state <> 'deleted' AND e.type IN ('TeacherEnrollment','DesignerEnrollment'))",
    )
    .bind(user)
    .bind(root)
    .bind(account)
    .fetch_one(pool)
    .await
}

/// `@course.attachments.active.where(id:).exists?`.
pub async fn course_active_attachment_exists(pool: &PgPool, course_id: i64, attachment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.attachments
                        WHERE context_id = $1 AND context_type = 'Course'
                          AND file_state = 'available' AND id = $2)",
    )
    .bind(course_id)
    .bind(attachment_id)
    .fetch_one(pool)
    .await
}


/// Whether `CoursePacing::RemoveOverridesService.call` would destroy any
/// override: an active or deleted ADHOC "Course Pacing" override on one of
/// the course's assignments.
pub async fn course_has_pacing_overrides(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.assignment_overrides o
                        JOIN public.assignments a ON a.id = o.assignment_id
                        WHERE a.context_type = 'Course' AND a.context_id = $1
                          AND o.title = 'Course Pacing' AND o.set_type = 'ADHOC')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `CoursePacing::RemoveOverridesService`'s overrides, in `find_each` order:
/// (override, assignment, workflow_state).
pub async fn course_pacing_overrides(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.id, o.assignment_id, o.workflow_state FROM public.assignment_overrides o
         JOIN public.assignments a ON a.id = o.assignment_id
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND o.title = 'Course Pacing' AND o.set_type = 'ADHOC'
         ORDER BY o.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `Folder#touch` (`touch_root_folder_if_necessary`).
pub async fn touch_folder(pool: &PgPool, folder_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, folder_id).await?;
    let __res = {
    sqlx::query("UPDATE folders SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(folder_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Course#wiki` inside the update's transaction: the course's wiki, or a
/// new one (`Wiki.wiki_for_context`) linked to it.
pub async fn ensure_course_wiki_in_tx(
    conn: &mut PgConnection,
    course_id: i64,
    course_name: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(wid) = sqlx::query_scalar::<_, Option<i64>>("SELECT wiki_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(&mut *conn)
        .await?
    {
        return Ok(wid);
    }
    // CanvasTextHelper.truncate_text(context.name, max_length: 200, ellipsis: "")
    let title = format!("{} Wiki", course_name.chars().take(200).collect::<String>());
    let wid: i64 = sqlx::query_scalar(
        "INSERT INTO wikis (title, has_no_front_page, root_account_id, created_at, updated_at)
         VALUES ($1, true, $2, $3, $3) RETURNING id",
    )
    .bind(&title)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query("UPDATE courses SET wiki_id = $2, updated_at = $3 WHERE id = $1")
        .bind(course_id)
        .bind(wid)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    Ok(wid)
}

/// `course.course_paces.find_each`: every pace (the association has no
/// scope, so deleted ones too), by id.
pub async fn course_pace_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.course_paces WHERE course_id = $1 ORDER BY id")
        .bind(course_id)
        .fetch_all(pool)
        .await
}

/// `NavMenuLink.active.where(context: course)` ids, and those of the
/// account chain's `course_nav` links.
pub async fn course_nav_link_ids(
    pool: &PgPool,
    course_id: i64,
    chain: &[i64],
) -> Result<(Vec<i64>, Vec<i64>), sqlx::Error> {
    let course: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM public.nav_menu_links WHERE course_id = $1 AND workflow_state = 'active' ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let account: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM public.nav_menu_links
          WHERE account_id = ANY($1) AND course_nav AND workflow_state = 'active' ORDER BY id",
    )
    .bind(chain)
    .fetch_all(pool)
    .await?;
    Ok((course, account))
}

/// `NavMenuLink.create!(context: course, course_nav: true, url:, label:)`.
pub async fn insert_course_nav_link(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    label: &str,
    url: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO nav_menu_links
            (course_id, root_account_id, label, url, course_nav, account_nav, user_nav, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, TRUE, FALSE, FALSE, 'active', $5, $5) RETURNING id",
    )
    .bind(course_id)
    .bind(root_account_id)
    .bind(label)
    .bind(url)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// `NavMenuLink.where(id:).destroy_all` (soft delete).
pub async fn delete_nav_links(conn: &mut PgConnection, ids: &[i64], now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE nav_menu_links SET workflow_state = 'deleted', updated_at = $2 WHERE id = ANY($1)")
        .bind(ids)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// A page `update_default_wiki_page_roles` re-saves.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WikiRolePage {
    pub id: i64,
    pub workflow_state: String,
    pub url: Option<String>,
    pub migration_id: Option<String>,
    pub assignment_id: Option<i64>,
    pub revised_at_nil: bool,
    /// another not-deleted page of the context has its title
    pub title_taken: bool,
}

/// `wiki.wiki_pages` whose `editing_roles == roles` (deleted ones too).
pub async fn wiki_pages_with_roles(pool: &PgPool, wiki_id: i64, roles: &str) -> Result<Vec<WikiRolePage>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.id, p.workflow_state, p.url, p.migration_id, p.assignment_id, p.revised_at IS NULL AS revised_at_nil, \
           EXISTS (SELECT 1 FROM public.wiki_pages o WHERE o.context_type = p.context_type AND o.context_id = p.context_id \
             AND o.workflow_state <> 'deleted' AND o.title = p.title AND o.id <> p.id) AS title_taken \
         FROM public.wiki_pages p WHERE p.wiki_id = $1 AND p.editing_roles = $2 ORDER BY p.id",
    )
    .bind(wiki_id)
    .bind(roles)
    .fetch_all(pool)
    .await
}

/// The editing-roles-only save of each page: `updated_at`, the `revised_at
/// ||=` default, and the `touch: true` wiki.
pub async fn resave_wiki_page_roles(
    conn: &mut PgConnection,
    wiki_id: i64,
    page_ids: &[i64],
    roles: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if page_ids.is_empty() {
        return Ok(());
    }
    sqlx::query("UPDATE wiki_pages SET editing_roles = $2, revised_at = COALESCE(revised_at, $3), updated_at = $3 WHERE id = ANY($1)")
        .bind(page_ids)
        .bind(roles)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE wikis SET updated_at = $2 WHERE id = $1")
        .bind(wiki_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// `wiki.wiki_pages.any? { |p| p.editing_roles == roles }` (every page,
/// deleted ones included).
pub async fn wiki_has_pages_with_roles(pool: &PgPool, wiki_id: i64, roles: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.wiki_pages WHERE wiki_id = $1 AND editing_roles = $2)")
        .bind(wiki_id)
        .bind(roles)
        .fetch_one(pool)
        .await
}

/// Course#build_role_map matches by name, base type and built-in status,
/// including inactive custom roles inherited from the destination's parents.
pub async fn course_move_roles(
    pool: &PgPool, course: i64, chain: &[i64],
) -> Result<Vec<(i64, String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.id, r.name, (
           SELECT d.id FROM public.roles d WHERE (d.account_id = ANY($2) OR (d.workflow_state = 'built_in' AND d.root_account_id = $2[array_length($2, 1)]))
             AND d.workflow_state IN ('active','inactive','built_in')
             AND (d.workflow_state = 'built_in') = (r.workflow_state = 'built_in')
             AND d.name = r.name AND d.base_role_type = r.base_role_type
           ORDER BY (d.id = r.id) DESC, array_position($2, d.account_id), d.id LIMIT 1)
         FROM public.roles r WHERE r.id IN
           (SELECT role_id FROM public.enrollments WHERE course_id = $1 AND workflow_state <> 'deleted')",
    ).bind(course).bind(chain).fetch_all(pool).await
}

/// Update existing depths in place. The nil section is the course's own
/// association and comes last, after the active sections in scan order.
pub async fn move_course_accounts(
    conn: &mut PgConnection, course: i64, root: i64, old_chain: &[i64], chain: &[i64],
    roles: &[(i64, i64)], now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let path = |ids: &[i64]| {
        let mut prefix: String = ids.iter().rev().map(|id| format!("a{id}.")).collect();
        prefix.push_str(&format!("c{course}."));
        prefix
    };
    sqlx::query("UPDATE lti_context_controls SET path = replace(path, $1, $2) WHERE strpos(path, $1) > 0")
        .bind(path(old_chain)).bind(path(chain)).execute(&mut *conn).await?;
    sqlx::query("UPDATE course_sections SET root_account_id = $2 WHERE course_id = $1 AND root_account_id <> $2")
        .bind(course).bind(root).execute(&mut *conn).await?;
    sqlx::query("UPDATE enrollments SET root_account_id = $2 WHERE course_id = $1 AND root_account_id <> $2")
        .bind(course).bind(root).execute(&mut *conn).await?;
    for &(old, new) in roles {
        sqlx::query("UPDATE enrollments SET role_id = $3, updated_at = $4
                     WHERE course_id = $1 AND role_id = $2 AND workflow_state <> 'deleted'")
            .bind(course).bind(old).bind(new).bind(now).execute(&mut *conn).await?;
    }
    let sections: Vec<(Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT s.id, c.account_id FROM course_sections s
         LEFT JOIN courses c ON c.id = s.nonxlist_course_id
         WHERE s.course_id = $1 AND s.workflow_state = 'active' UNION ALL SELECT NULL, NULL",
    ).bind(course).fetch_all(&mut *conn).await?;
    let mut keep = Vec::new();
    for (section, original) in sections {
        let mut depths: Vec<_> = chain.iter().copied().enumerate().map(|(i,id)| (id,i as i32)).collect();
        if let Some(account) = original {
            let ancestors: Vec<(i64,i32)> = sqlx::query_as(
                "WITH RECURSIVE a AS (
                    SELECT id, parent_account_id, 0 AS depth FROM accounts WHERE id = $1
                    UNION ALL SELECT p.id, p.parent_account_id, a.depth + 1 FROM accounts p
                    JOIN a ON a.parent_account_id = p.id WHERE a.depth < 32
                 ) SELECT id, depth FROM a",
            ).bind(account).fetch_all(&mut *conn).await?;
            for (id, depth) in ancestors {
                if let Some((_, d)) = depths.iter_mut().find(|(a,_)| *a == id) {
                    *d = (*d).min(depth);
                } else {
                    depths.push((id, depth));
                }
            }
        }
        for (account, depth) in depths {
            let id: i64 = sqlx::query_scalar(
                "WITH changed AS (
                    UPDATE course_account_associations SET depth = $4
                    WHERE course_id = $1 AND course_section_id IS NOT DISTINCT FROM $2 AND account_id = $3 RETURNING id
                 ), added AS (
                    INSERT INTO course_account_associations
                      (course_id, course_section_id, account_id, depth, root_account_id, created_at, updated_at)
                    SELECT $1, $2, $3, $4, $5, $6, $6 WHERE NOT EXISTS (SELECT FROM changed) RETURNING id
                 ) SELECT id FROM changed UNION ALL SELECT id FROM added",
            ).bind(course).bind(section).bind(account).bind(depth).bind(root).bind(now).fetch_one(&mut *conn).await?;
            keep.push(id);
        }
    }
    sqlx::query("DELETE FROM course_account_associations WHERE course_id = $1 AND NOT (id = ANY($2))")
        .bind(course).bind(&keep).execute(&mut *conn).await?;
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments WHERE course_id = $1
         AND workflow_state <> 'deleted' AND type <> 'StudentViewEnrollment' ORDER BY user_id",
    ).bind(course).fetch_all(conn).await
}

/// ConditionalRelease::Service.release_mastery_paths_content_in_course.
/// Wiki pages use their page assignment even without a Noop override.
pub async fn release_mastery_paths(
    pool: &PgPool, course: i64, now: NaiveDateTime,
) -> Result<(Vec<i64>, Vec<i64>), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course).await?;
    let local_course = scope.stored(course)?;
    let assignments: Vec<i64> = sqlx::query_scalar(
        "UPDATE assignments a SET only_visible_to_overrides = false, updated_at = $2
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
           AND only_visible_to_overrides AND (
             (submission_types <> 'wiki_page' AND EXISTS (
               SELECT FROM assignment_overrides o WHERE o.assignment_id = a.id
                 AND o.set_type = 'Noop' AND o.set_id = 1 AND o.workflow_state = 'active'))
             OR (submission_types = 'wiki_page' AND EXISTS (
               SELECT FROM wiki_pages p WHERE p.assignment_id = a.id AND p.context_id = $1
                 AND p.context_type = 'Course' AND p.workflow_state <> 'deleted')))
         RETURNING a.id",
    ).bind(local_course).bind(now).fetch_all(&mut *scope.tx).await?;
    let quizzes: Vec<i64> = sqlx::query_scalar(
        "UPDATE quizzes q SET only_visible_to_overrides = false, updated_at = $2
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
           AND only_visible_to_overrides AND EXISTS (
             SELECT FROM assignment_overrides o WHERE o.quiz_id = q.id AND o.assignment_id IS NULL
               AND o.set_type = 'Noop' AND o.set_id = 1 AND o.workflow_state = 'active')
         RETURNING q.id",
    ).bind(local_course).bind(now).fetch_all(&mut *scope.tx).await?;
    let mut assignments = scope.returned_slice(assignments)?;
    let mut quizzes = scope.returned_slice(quizzes)?;
    scope.tx.commit().await?;
    assignments.sort_unstable();
    quizzes.sort_unstable();
    Ok((assignments, quizzes))
}
