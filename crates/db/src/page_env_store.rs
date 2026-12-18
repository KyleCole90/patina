//! Read-only Postgres queries shared by `canvas-web`'s page JavaScript ENV
//! helpers (`rce_js_env`, `wiki_pages_js_env`, `set_js_wiki_data`,
//! `conditional_release_js_env`, `external_tools_display_hashes`,
//! `editor_buttons`, `set_tutorial_js_env`, `MarkDonePresenter`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// Course + enrollment-term columns read by `CourseDateRange`,
/// `ConditionalRelease::Service`, `set_js_wiki_data`, and `wiki_pages_js_env`.
#[derive(Clone, Debug, FromRow)]
pub struct CourseEnvRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub wiki_id: Option<i64>,
    pub is_public: Option<bool>,
    pub default_wiki_editing_roles: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub settings: Option<String>,
    pub term_start_at: Option<NaiveDateTime>,
    pub term_end_at: Option<NaiveDateTime>,
}

pub async fn course_env(pool: &PgPool, course_id: i64) -> Result<Option<CourseEnvRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.account_id, c.root_account_id, c.name, c.workflow_state, c.wiki_id,
                c.is_public, c.default_wiki_editing_roles, c.start_at, c.conclude_at,
                c.restrict_enrollments_to_course_dates, c.settings,
                t.start_at AS term_start_at, t.end_at AS term_end_at
         FROM courses c
         LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Account row for walking `Account#calculate_inherited_setting`.
#[derive(Clone, Debug, FromRow)]
pub struct AccountSettingRow {
    pub id: i64,
    pub parent_account_id: Option<i64>,
    pub root_account_id: i64,
    pub settings: Option<String>,
}

/// Returns the account chain ordered from root account down to `account_id`,
/// matching `account_chain.reverse_each` in `Account::Settings`.
pub async fn account_chain_settings(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<AccountSettingRow>, sqlx::Error> {
    let mut chain = Vec::new();
    let mut cur = Some(account_id);
    let mut depth = 0;
    while let Some(id) = cur {
        if depth > 32 {
            break;
        }
        depth += 1;
        let row: Option<AccountSettingRow> = sqlx::query_as(
            "SELECT id, parent_account_id, root_account_id, settings
             FROM accounts WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        let Some(row) = row else { break };
        cur = row.parent_account_id.filter(|&p| p != row.id);
        chain.push(row);
    }
    chain.reverse();
    Ok(chain)
}

/// Active `course_sections` row for `SECTION_LIST`.
#[derive(Clone, Debug, FromRow)]
pub struct SectionRow {
    pub id: i64,
    pub name: String,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
}

pub async fn active_course_sections(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SectionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, start_at, end_at, restrict_enrollments_to_section_dates
         FROM course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active `context_external_tools` row with a specific placement for
/// `external_tools_display_hashes` and `ContextExternalTool.editor_button_json`.
#[derive(Clone, Debug, FromRow)]
pub struct ExternalToolRow {
    pub id: i64,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub name: String,
    pub url: Option<String>,
    pub description: Option<String>,
    pub settings: Option<String>,
    pub workflow_state: String,
    pub tool_id: Option<String>,
    pub developer_key_id: Option<i64>,
    pub is_rce_favorite: bool,
    pub lti_version: String,
}

/// Loads active tools matching `placement` for a context (`Course` or `Account`)
/// plus any ancestor accounts in `account_ids`, ordered by `id`.
pub async fn active_tools_with_placement(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    account_ids: &[i64],
    placement: &str,
) -> Result<Vec<ExternalToolRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT t.id, t.context_type, t.context_id, t.name, t.url, t.description,
                t.settings, t.workflow_state, t.tool_id, t.developer_key_id,
                t.is_rce_favorite, t.lti_version
         FROM context_external_tools t
         JOIN context_external_tool_placements p
           ON p.context_external_tool_id = t.id
         WHERE t.workflow_state NOT IN ('deleted', 'disabled')
           AND p.placement_type::text = $1
           AND (
             (t.context_type = $2 AND t.context_id = $3)
             OR (t.context_type = 'Account' AND t.context_id = ANY($4))
           )
         ORDER BY t.id",
    )
    .bind(placement)
    .bind(context_type)
    .bind(context_id)
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

/// `versions.maximum(:number)` for a `WikiPage`.
pub async fn wiki_page_max_version(
    pool: &PgPool,
    page_id: i64,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MAX(number) FROM versions
         WHERE versionable_type = 'WikiPage' AND versionable_id = $1",
    )
    .bind(page_id)
    .fetch_one(pool)
    .await
}

/// `users.created_at` for `User#show_new_user_tutorial?`.
pub async fn user_created_at(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar("SELECT created_at FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// Whether the user has any submissions in the course. When `false`,
/// `ContentParticipationCount.unread_submission_count_for` is guaranteed to be `0`.
pub async fn student_has_course_submissions(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1
           FROM submissions s
           JOIN assignments a ON a.id = s.assignment_id
           WHERE s.user_id = $1
             AND a.context_type = 'Course'
             AND a.context_id = $2
         )",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Master/child blueprint status of a course.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlueprintStatus {
    None,
    Master,
    Child,
}

pub async fn course_blueprint_status(
    pool: &PgPool,
    course_id: i64,
) -> Result<BlueprintStatus, sqlx::Error> {
    let is_master: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM master_courses_master_templates
           WHERE course_id = $1 AND full_course = true
             AND (workflow_state IS NULL OR workflow_state <> 'deleted')
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if is_master {
        return Ok(BlueprintStatus::Master);
    }
    let is_child: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM master_courses_child_subscriptions
           WHERE child_course_id = $1 AND workflow_state = 'active'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if is_child {
        return Ok(BlueprintStatus::Child);
    }
    Ok(BlueprintStatus::None)
}

/// Active `conditional_release_rules` row.
#[derive(Clone, Debug, FromRow)]
pub struct CrRuleRow {
    pub id: i64,
    pub course_id: Option<i64>,
    pub trigger_assignment_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct CrScoringRangeRow {
    pub id: i64,
    pub rule_id: i64,
    pub lower_bound: Option<f64>,
    pub upper_bound: Option<f64>,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct CrAssignmentSetRow {
    pub id: i64,
    pub scoring_range_id: i64,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct CrAssignmentSetAssocRow {
    pub id: i64,
    pub assignment_set_id: Option<i64>,
    pub assignment_id: Option<i64>,
    pub position: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct CrTriggerAssignmentRow {
    pub id: i64,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub grading_standard_id: Option<i64>,
}

/// `course.conditional_release_rules.active.with_assignments`
pub async fn active_cr_rules(pool: &PgPool, course_id: i64) -> Result<Vec<CrRuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.id, r.course_id, r.trigger_assignment_id, r.created_at, r.updated_at
         FROM conditional_release_rules r
         WHERE r.course_id = $1 AND r.deleted_at IS NULL
           AND EXISTS (
             SELECT 1
             FROM conditional_release_scoring_ranges sr
             JOIN conditional_release_assignment_sets s
               ON s.scoring_range_id = sr.id AND s.deleted_at IS NULL
             JOIN conditional_release_assignment_set_associations a
               ON a.assignment_set_id = s.id AND a.deleted_at IS NULL
             WHERE sr.rule_id = r.id AND sr.deleted_at IS NULL
           )
         ORDER BY r.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn active_cr_scoring_ranges(
    pool: &PgPool,
    rule_ids: &[i64],
) -> Result<Vec<CrScoringRangeRow>, sqlx::Error> {
    if rule_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, rule_id, lower_bound::double precision AS lower_bound,
                upper_bound::double precision AS upper_bound, position, created_at, updated_at
         FROM conditional_release_scoring_ranges
         WHERE rule_id = ANY($1) AND deleted_at IS NULL
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(rule_ids)
    .fetch_all(pool)
    .await
}

pub async fn active_cr_assignment_sets(
    pool: &PgPool,
    range_ids: &[i64],
) -> Result<Vec<CrAssignmentSetRow>, sqlx::Error> {
    if range_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, scoring_range_id, position, created_at, updated_at
         FROM conditional_release_assignment_sets
         WHERE scoring_range_id = ANY($1) AND deleted_at IS NULL
         ORDER BY id ASC",
    )
    .bind(range_ids)
    .fetch_all(pool)
    .await
}

pub async fn active_cr_assocs(
    pool: &PgPool,
    set_ids: &[i64],
) -> Result<Vec<CrAssignmentSetAssocRow>, sqlx::Error> {
    if set_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_set_id, assignment_id, position, created_at, updated_at
         FROM conditional_release_assignment_set_associations
         WHERE assignment_set_id = ANY($1) AND deleted_at IS NULL
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(set_ids)
    .fetch_all(pool)
    .await
}

pub async fn cr_trigger_assignments(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<CrTriggerAssignmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, points_possible, grading_type, grading_standard_id
         FROM assignments
         WHERE context_type = 'Course' AND context_id = $1 AND id = ANY($2)",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Module item + module completion requirements for `MarkDonePresenter`.
#[derive(Clone, Debug, FromRow)]
pub struct MarkDoneModuleItem {
    pub content_tag_id: i64,
    pub context_module_id: i64,
    pub completion_requirements: Option<String>,
}

/// Finds a specific `content_tag` by id (when `module_item_id` is passed).
pub async fn find_mark_done_item_by_id(
    pool: &PgPool,
    tag_id: i64,
) -> Result<Option<MarkDoneModuleItem>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.id AS content_tag_id, cm.id AS context_module_id, cm.completion_requirements
         FROM content_tags ct
         JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.id = $1",
    )
    .bind(tag_id)
    .fetch_optional(pool)
    .await
}

/// Counts visible module items for `(course_id, content_type, content_id)`.
/// Returns the matching rows (without differentiated-assignment overrides).
pub async fn find_mark_done_items_for_asset(
    pool: &PgPool,
    course_id: i64,
    content_type: &str,
    content_id: i64,
    view_unpublished: bool,
) -> Result<Vec<MarkDoneModuleItem>, sqlx::Error> {
    let sql = if view_unpublished {
        "SELECT ct.id AS content_tag_id, cm.id AS context_module_id, cm.completion_requirements
         FROM content_tags ct
         JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.tag_type = 'context_module'
           AND ct.content_type = $2 AND ct.content_id = $3
           AND ct.workflow_state <> 'deleted'
           AND cm.workflow_state <> 'deleted'"
    } else {
        "SELECT ct.id AS content_tag_id, cm.id AS context_module_id, cm.completion_requirements
         FROM content_tags ct
         JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.tag_type = 'context_module'
           AND ct.content_type = $2 AND ct.content_id = $3
           AND ct.workflow_state = 'active'
           AND cm.workflow_state = 'active'"
    };
    sqlx::query_as(sql)
        .bind(course_id)
        .bind(content_type)
        .bind(content_id)
        .fetch_all(pool)
        .await
}

/// `context_module_progressions.requirements_met` for `(module_id, user_id)`.
pub async fn module_progression_requirements_met(
    pool: &PgPool,
    module_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT requirements_met
         FROM context_module_progressions
         WHERE context_module_id = $1 AND user_id = $2
         ORDER BY id LIMIT 1",
    )
    .bind(module_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// Whether a `dynamic_settings:` override exists in `settings` for a given prefix.
pub async fn has_dynamic_settings_override(
    pool: &PgPool,
    prefix: &str,
) -> Result<bool, sqlx::Error> {
    let pattern = format!("dynamic_settings:{prefix}%");
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.settings WHERE name LIKE $1)")
        .bind(pattern)
        .fetch_one(pool)
        .await
}

/// `(context_type, context_id, wiki_id)` of a group, for the RCS JWT workflow state.
pub async fn group_context_wiki(
    pool: &PgPool,
    group_id: i64,
) -> Result<Option<(Option<String>, Option<i64>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id, wiki_id FROM groups WHERE id = $1")
        .bind(group_id)
        .fetch_optional(pool)
        .await
}

/// `Course.manageable_by_user(user_id, false).not_deleted.where(root_account_id:).exists?`.
pub async fn has_manageable_course(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM courses
           INNER JOIN (
             SELECT caa.course_id FROM course_account_associations AS caa
             INNER JOIN accounts AS a ON a.id = caa.account_id AND a.workflow_state = 'active'
             INNER JOIN account_users AS au ON au.account_id = a.id AND au.user_id = $1 AND au.workflow_state = 'active'
             INNER JOIN courses AS courses ON courses.id = caa.course_id
             INNER JOIN enrollment_terms AS et ON et.id = courses.enrollment_term_id
             WHERE courses.workflow_state <> 'completed' AND
               ((et.end_at IS NULL OR et.end_at >= $3) OR
               (courses.restrict_enrollments_to_course_dates = true AND courses.conclude_at >= $3))
             UNION SELECT courses.id AS course_id FROM courses
             INNER JOIN enrollments AS e ON e.course_id = courses.id AND e.user_id = $1
               AND e.workflow_state IN ('active') AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
             INNER JOIN enrollment_states AS es ON es.enrollment_id = e.id AND es.state IN ('active')
             INNER JOIN enrollment_terms AS et ON et.id = courses.enrollment_term_id
             WHERE courses.workflow_state <> 'completed' AND
               ((et.end_at IS NULL OR et.end_at >= $3) OR
               (courses.restrict_enrollments_to_course_dates = true AND courses.conclude_at >= $3))
           ) AS course_users ON course_users.course_id = courses.id
           WHERE courses.workflow_state <> 'deleted' AND courses.root_account_id = $2
         )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// `EnrollmentTerm#name` for `load_all_contexts`' `term_for_course`.
pub async fn enrollment_term_name(pool: &PgPool, term_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM enrollment_terms WHERE id = $1")
        .bind(term_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}
