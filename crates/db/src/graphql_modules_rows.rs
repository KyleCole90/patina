//! Database row structs and batch queries owned by `graphql-modules`
//! (`ops_modules.rs`: `GetModuleItemsQuery`, `GetCourseModulesForPeerReviews`,
//! and related module GraphQL operations).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// GetModuleItemsQuery rows & batch loaders
// ============================================================================

/// Only needed when GraphQL reports a tag as an unresolved interface
/// value. Rails includes every model attribute, in column order.
pub async fn module_tag_attributes(pool: &PgPool, tag_id: i64) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(t)::text FROM content_tags t WHERE id = $1")
        .bind(tag_id)
        .fetch_one(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleItemFileRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub content_type: Option<String>,
    pub size: Option<i64>,
    pub uuid: Option<String>,
    pub file_state: Option<String>,
    pub locked: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub visibility_level: String,
    pub migration_id: Option<String>,
    pub instfs_uuid: Option<String>,
    /// `attachment.media_object&.media_id` (`has_one`, no order).
    pub media_id: Option<String>,
    pub thumb_id: Option<i64>,
    pub thumb_uuid: Option<String>,
}

pub async fn module_item_files(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ModuleItemFileRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.display_name, a.content_type, a.size, a.uuid,
                a.file_state, COALESCE(a.locked, false) AS locked,
                a.lock_at, a.unlock_at, a.visibility_level, a.migration_id,
                a.instfs_uuid, th.id AS thumb_id, th.uuid AS thumb_uuid,
                (SELECT mo.media_id FROM media_objects mo WHERE mo.attachment_id = a.id LIMIT 1) AS media_id
         FROM attachments a
         LEFT JOIN LATERAL (
           SELECT id, uuid FROM thumbnails WHERE parent_id = a.id AND thumbnail = 'thumb' ORDER BY id LIMIT 1
         ) th ON true
         WHERE a.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn existing_external_tool_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM context_external_tools WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RichModuleItemAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub submission_types: Option<String>,
    pub quiz_lti: bool,
    pub workflow_state: String,
    pub migration_id: Option<String>,
    pub only_visible_to_overrides: bool,
    pub has_sub_assignments: bool,
    pub has_external_tool_tag: bool,
    pub has_submitted_submissions: bool,
    pub has_sub_assignment_submitted_submissions: bool,
    pub has_peer_review_sub_assignment: bool,
}

pub async fn rich_module_item_assignments(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<RichModuleItemAssignmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.title, a.points_possible, a.grading_type, a.due_at, a.lock_at, a.unlock_at,
                a.submission_types,
                (COALESCE(a.submission_types = 'external_tool', false) AND EXISTS (
                  SELECT 1 FROM content_tags ct_ext
                  INNER JOIN context_external_tools cet ON cet.id = ct_ext.content_id
                  WHERE ct_ext.context_type = 'Assignment'
                    AND ct_ext.context_id = a.id
                    AND ct_ext.content_type = 'ContextExternalTool'
                    AND cet.tool_id = 'Quizzes 2'
                )) AS quiz_lti,
                a.workflow_state,
                a.migration_id,
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides,
                COALESCE(a.has_sub_assignments, false) AS has_sub_assignments,
                EXISTS (
                  SELECT 1 FROM content_tags ct
                  WHERE ct.context_type = 'Assignment'
                    AND ct.context_id = a.id
                    AND ct.tag_type = 'external_tool'
                    AND ct.workflow_state <> 'deleted'
                ) AS has_external_tool_tag,
                EXISTS (
                  SELECT 1 FROM submissions s
                  WHERE s.assignment_id = a.id
                    AND s.workflow_state <> 'deleted'
                    AND s.submission_type IS NOT NULL
                ) AS has_submitted_submissions,
                EXISTS (
                  SELECT 1 FROM assignments sa
                  INNER JOIN submissions s ON s.assignment_id = sa.id
                  WHERE sa.parent_assignment_id = a.id
                    AND sa.workflow_state <> 'deleted'
                    AND s.workflow_state <> 'deleted'
                    AND s.submission_type IS NOT NULL
                ) AS has_sub_assignment_submitted_submissions,
                EXISTS (
                  SELECT 1 FROM assignments sa
                  WHERE sa.parent_assignment_id = a.id
                    AND sa.type = 'PeerReviewSubAssignment'
                    AND sa.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'importing')
                ) AS has_peer_review_sub_assignment
         FROM assignments a
         WHERE a.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RichModuleItemPageRow {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub migration_id: Option<String>,
    pub front_page: bool,
    pub only_visible_to_overrides: bool,
}

pub async fn rich_module_item_pages(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<RichModuleItemPageRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT wp.id, wp.title, wp.workflow_state, wp.migration_id,
                EXISTS (
                  SELECT 1 FROM wikis w
                  WHERE w.id = wp.wiki_id
                    AND NOT COALESCE(w.has_no_front_page, false)
                    AND COALESCE(w.front_page_url, 'front-page') = wp.url
                ) AS front_page,
                COALESCE(wp.only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM wiki_pages wp
         WHERE wp.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RichModuleItemDiscussionRow {
    pub id: i64,
    pub title: Option<String>,
    pub lock_at: Option<NaiveDateTime>,
    pub todo_date: Option<NaiveDateTime>,
    pub discussion_type: Option<String>,
    pub assignment_id: Option<i64>,
    pub reply_to_entry_required_count: Option<i32>,
    pub group_category_id: Option<i64>,
    pub workflow_state: String,
    pub migration_id: Option<String>,
    pub only_visible_to_overrides: bool,
    pub has_student_entries: bool,
}

pub async fn rich_module_item_discussions(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<RichModuleItemDiscussionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT dt.id, dt.title, dt.lock_at, dt.todo_date, dt.discussion_type,
                dt.assignment_id, dt.reply_to_entry_required_count, dt.group_category_id,
                dt.workflow_state, dt.migration_id,
                COALESCE(dt.only_visible_to_overrides, false) AS only_visible_to_overrides,
                EXISTS (
                  SELECT 1 FROM discussion_entries de
                  INNER JOIN enrollments e
                    ON e.user_id = de.user_id
                   AND e.course_id = dt.context_id
                   AND e.type = 'StudentEnrollment'
                   AND e.workflow_state <> 'deleted'
                  WHERE de.discussion_topic_id = dt.id
                    AND de.workflow_state <> 'deleted'
                ) AS has_student_entries
         FROM discussion_topics dt
         WHERE dt.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RichModuleItemQuizRow {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub quiz_type: Option<String>,
    pub assignment_id: Option<i64>,
    pub workflow_state: String,
    pub due_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
    pub only_visible_to_overrides: bool,
    pub has_quiz_submissions: bool,
    pub has_assignment_submitted_submissions: bool,
}

pub async fn rich_module_item_quizzes(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<RichModuleItemQuizRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT q.id, q.title, q.points_possible, q.quiz_type, q.assignment_id,
                q.workflow_state, q.due_at, q.lock_at, q.unlock_at, q.migration_id,
                COALESCE(q.only_visible_to_overrides, false) AS only_visible_to_overrides,
                EXISTS (
                  SELECT 1 FROM quiz_submissions qs
                  WHERE qs.quiz_id = q.id
                    AND qs.workflow_state <> 'settings_only'
                    AND qs.user_id IS NOT NULL
                ) AS has_quiz_submissions,
                (q.assignment_id IS NOT NULL AND EXISTS (
                  SELECT 1 FROM submissions s
                  WHERE s.assignment_id = q.assignment_id
                    AND s.workflow_state <> 'deleted'
                    AND s.submission_type IS NOT NULL
                )) AS has_assignment_submitted_submissions
         FROM quizzes q
         WHERE q.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Returns `(content_type, content_id, context_module_id)` for non-deleted module
/// tags in a course, used to collect every module containing a learning object
/// when merging module overrides into `assignedToDates` / `assignmentOverrides`.
pub async fn course_content_module_links(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(String, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.content_type, ct.content_id, ct.context_module_id
         FROM content_tags ct
         INNER JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course'
           AND ct.context_id = $1
           AND ct.tag_type = 'context_module'
           AND ct.workflow_state <> 'deleted'
           AND cm.workflow_state <> 'deleted'
           AND ct.content_type IS NOT NULL
           AND ct.content_id IS NOT NULL
           AND ct.context_module_id IS NOT NULL",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ActiveOverrideRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub title: String,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub unassign_item: bool,
}

pub async fn active_overrides_for_targets(
    pool: &PgPool,
    assignment_ids: &[i64],
    quiz_ids: &[i64],
    discussion_ids: &[i64],
    module_ids: &[i64],
) -> Result<Vec<ActiveOverrideRow>, sqlx::Error> {
    if assignment_ids.is_empty()
        && quiz_ids.is_empty()
        && discussion_ids.is_empty()
        && module_ids.is_empty()
    {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_id, discussion_topic_id, context_module_id,
                set_type, set_id, title, due_at, unlock_at, lock_at,
                COALESCE(unassign_item, false) AS unassign_item
         FROM assignment_overrides
         WHERE workflow_state = 'active'
           AND (
             assignment_id = ANY($1)
             OR quiz_id = ANY($2)
             OR discussion_topic_id = ANY($3)
             OR context_module_id = ANY($4)
           )
         ORDER BY id ASC",
    )
    .bind(assignment_ids)
    .bind(quiz_ids)
    .bind(discussion_ids)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

/// Returns `(assignment_override_id, user_id)` for active ADHOC override students
/// who have a current enrollment in `course_id` (matching `course.enrollments_visible_to`
/// for non-section-limited admins).
pub async fn visible_adhoc_override_students(
    pool: &PgPool,
    course_id: i64,
    override_ids: &[i64],
    section_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(secs) = section_ids {
        if secs.is_empty() {
            return Ok(vec![]);
        }
        return sqlx::query_as(
            "SELECT DISTINCT aos.assignment_override_id, aos.user_id
             FROM assignment_override_students aos
             INNER JOIN enrollments e
               ON e.user_id = aos.user_id
              AND e.course_id = $1
              AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
              AND e.course_section_id = ANY($3)
             WHERE aos.assignment_override_id = ANY($2)
               AND aos.workflow_state = 'active'
             ORDER BY aos.assignment_override_id ASC, aos.user_id ASC",
        )
        .bind(course_id)
        .bind(override_ids)
        .bind(secs)
        .fetch_all(pool)
        .await;
    }
    sqlx::query_as(
        "SELECT DISTINCT aos.assignment_override_id, aos.user_id
         FROM assignment_override_students aos
         INNER JOIN enrollments e
           ON e.user_id = aos.user_id
          AND e.course_id = $1
          AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         WHERE aos.assignment_override_id = ANY($2)
           AND aos.workflow_state = 'active'
         ORDER BY aos.assignment_override_id ASC, aos.user_id ASC",
    )
    .bind(course_id)
    .bind(override_ids)
    .fetch_all(pool)
    .await
}

/// Returns all active ADHOC override students `(assignment_override_id, user_id)`
/// (unfiltered, used for `AdhocStudents.students` in `assignmentOverrides`).
pub async fn all_adhoc_override_students(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_override_id, user_id
         FROM assignment_override_students
         WHERE assignment_override_id = ANY($1)
           AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await
}

pub async fn active_course_sections_count(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM course_sections WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Returns submissions visible to a full-visibility teacher/admin for `assignment_ids`,
/// matching `SubmissionSearch` with `{ includeUnsubmitted: true }`.
#[derive(Clone, Debug, FromRow)]
pub struct TeacherModuleSubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub cached_due_date: Option<NaiveDateTime>,
    pub excused: Option<bool>,
    pub custom_grade_status_id: Option<i64>,
    pub grader_id: Option<i64>,
    pub late_policy_status: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub assignment_submission_types: Option<String>,
    pub assignment_quiz_lti: bool,
}

pub async fn teacher_submissions_for_assignments(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    section_ids: Option<&[i64]>,
    only_user_ids: Option<&[i64]>,
) -> Result<Vec<TeacherModuleSubmissionRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(users) = only_user_ids {
        return sqlx::query_as(
            "SELECT s.id, s.assignment_id, s.cached_due_date, s.excused,
                    s.custom_grade_status_id, s.grader_id, s.late_policy_status,
                    s.submitted_at,
                    a.submission_types AS assignment_submission_types,
                    (COALESCE(a.submission_types = 'external_tool', false) AND EXISTS (
                      SELECT 1 FROM content_tags ct_ext
                      INNER JOIN context_external_tools cet ON cet.id = ct_ext.content_id
                      WHERE ct_ext.context_type = 'Assignment'
                        AND ct_ext.context_id = a.id
                        AND ct_ext.content_type = 'ContextExternalTool'
                        AND cet.tool_id = 'Quizzes 2'
                    )) AS assignment_quiz_lti
             FROM submissions s
             INNER JOIN assignments a ON a.id = s.assignment_id
             WHERE s.assignment_id = ANY($1)
               AND s.user_id = ANY($2)
               AND s.workflow_state IN ('submitted', 'pending_review', 'graded', 'unsubmitted')
             ORDER BY s.user_id ASC, s.id ASC",
        )
        .bind(assignment_ids)
        .bind(users)
        .fetch_all(pool)
        .await;
    }
    if let Some(secs) = section_ids {
        if secs.is_empty() {
            return Ok(vec![]);
        }
        return sqlx::query_as(
            "SELECT s.id, s.assignment_id, s.cached_due_date, s.excused,
                    s.custom_grade_status_id, s.grader_id, s.late_policy_status,
                    s.submitted_at,
                    a.submission_types AS assignment_submission_types,
                    (COALESCE(a.submission_types = 'external_tool', false) AND EXISTS (
                      SELECT 1 FROM content_tags ct_ext
                      INNER JOIN context_external_tools cet ON cet.id = ct_ext.content_id
                      WHERE ct_ext.context_type = 'Assignment'
                        AND ct_ext.context_id = a.id
                        AND ct_ext.content_type = 'ContextExternalTool'
                        AND cet.tool_id = 'Quizzes 2'
                    )) AS assignment_quiz_lti
             FROM submissions s
             INNER JOIN assignments a ON a.id = s.assignment_id
             WHERE s.assignment_id = ANY($1)
               AND s.workflow_state IN ('submitted', 'pending_review', 'graded', 'unsubmitted')
               AND s.user_id IN (
                 SELECT DISTINCT e.user_id
                 FROM enrollments e
                 WHERE e.course_id = $2
                   AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
                   AND e.course_section_id = ANY($3)
               )
             ORDER BY s.user_id ASC, s.id ASC",
        )
        .bind(assignment_ids)
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await;
    }
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.cached_due_date, s.excused,
                s.custom_grade_status_id, s.grader_id, s.late_policy_status,
                s.submitted_at,
                a.submission_types AS assignment_submission_types,
                (COALESCE(a.submission_types = 'external_tool', false) AND EXISTS (
                  SELECT 1 FROM content_tags ct_ext
                  INNER JOIN context_external_tools cet ON cet.id = ct_ext.content_id
                  WHERE ct_ext.context_type = 'Assignment'
                    AND ct_ext.context_id = a.id
                    AND ct_ext.content_type = 'ContextExternalTool'
                    AND cet.tool_id = 'Quizzes 2'
                )) AS assignment_quiz_lti
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.assignment_id = ANY($1)
           AND s.workflow_state IN ('submitted', 'pending_review', 'graded', 'unsubmitted')
           AND s.user_id IN (
             SELECT DISTINCT e.user_id
             FROM enrollments e
             WHERE e.course_id = $2
               AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           )
         ORDER BY s.user_id ASC, s.id ASC",
    )
    .bind(assignment_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Master / Child Blueprint course restrictions
// ============================================================================

#[derive(Clone, Debug)]
pub struct CourseBlueprintState {
    pub is_master_course: bool,
    pub full_master_template_id: Option<i64>,
    pub is_child_course: bool,
    pub child_master_template_id: Option<i64>,
}

pub async fn course_blueprint_state(
    pool: &PgPool,
    course_id: i64,
) -> Result<CourseBlueprintState, sqlx::Error> {
    let master_rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT id, COALESCE(full_course, false)
         FROM master_courses_master_templates
         WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let is_master_course = !master_rows.is_empty();
    let full_master_template_id = master_rows
        .iter()
        .find(|(_, full)| *full)
        .map(|(id, _)| *id);

    let child_master_template_id: Option<i64> = sqlx::query_scalar(
        "SELECT master_template_id
         FROM master_courses_child_subscriptions
         WHERE child_course_id = $1 AND workflow_state = 'active'
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let is_child_course = child_master_template_id.is_some();

    Ok(CourseBlueprintState {
        is_master_course,
        full_master_template_id,
        is_child_course,
        child_master_template_id,
    })
}

/// Matches `MasterCourses::MasterContentTag.fetch_module_item_restrictions_for_master(tag_ids)`.
pub async fn master_module_item_restrictions(
    pool: &PgPool,
    tag_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if tag_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ct.id, mct.restrictions
         FROM master_courses_master_content_tags mct
         INNER JOIN content_tags ct
           ON mct.content_type = ct.content_type
          AND mct.content_id = ct.content_id
         WHERE ct.id = ANY($1)",
    )
    .bind(tag_ids)
    .fetch_all(pool)
    .await
}

/// Matches `MasterCourses::MasterContentTag.fetch_module_item_restrictions_for_child(tag_ids)`.
pub async fn child_module_item_restrictions(
    pool: &PgPool,
    tag_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if tag_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ct.id, mct.restrictions
         FROM master_courses_master_content_tags mct
         INNER JOIN master_courses_child_content_tags cct
           ON mct.migration_id = cct.migration_id
         INNER JOIN content_tags ct
           ON cct.content_type = ct.content_type
          AND cct.content_id = ct.content_id
         WHERE ct.id = ANY($1)",
    )
    .bind(tag_ids)
    .fetch_all(pool)
    .await
}

/// For `isLockedByMasterCourse` on a master course: lookup `(content_type, content_id, restrictions)`
/// for `master_template_id`.
pub async fn master_content_tag_restrictions_by_template(
    pool: &PgPool,
    master_template_id: i64,
) -> Result<Vec<(String, i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT content_type, content_id, restrictions
         FROM master_courses_master_content_tags
         WHERE master_template_id = $1",
    )
    .bind(master_template_id)
    .fetch_all(pool)
    .await
}

/// For `isLockedByMasterCourse` on a child course: lookup `(migration_id, restrictions)`
/// in the subscribed `master_template_id`.
pub async fn master_content_tag_restrictions_by_migration(
    pool: &PgPool,
    master_template_id: i64,
    migration_ids: &[String],
) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    if migration_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT migration_id, restrictions
         FROM master_courses_master_content_tags
         WHERE master_template_id = $1
           AND migration_id = ANY($2)",
    )
    .bind(master_template_id)
    .bind(migration_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// GetCourseModulesForPeerReviews rows & batch loaders
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub peer_reviews: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
    pub peer_review_count: Option<i32>,
    pub peer_review_submission_required: Option<bool>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
}

pub async fn peer_review_assignments(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<PeerReviewAssignmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, title, peer_reviews, anonymous_peer_reviews, peer_review_count,
                peer_review_submission_required, submission_types, workflow_state,
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM assignments
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewSubAssignmentRow {
    pub id: i64,
    pub parent_assignment_id: i64,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub has_overrides: bool,
}

pub async fn peer_review_sub_assignments(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<PeerReviewSubAssignmentRow>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.parent_assignment_id, a.points_possible, a.due_at,
                EXISTS (
                  SELECT 1 FROM assignment_overrides ao
                  WHERE ao.assignment_id = a.id AND ao.workflow_state = 'active'
                ) AS has_overrides
         FROM assignments a
         WHERE a.parent_assignment_id = ANY($1)
           AND a.type = 'PeerReviewSubAssignment'
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'importing')
         ORDER BY a.id ASC",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessmentRequestRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub asset_anonymous_id: Option<String>,
    pub asset_submission_type: Option<String>,
    pub assessor_asset_exists: bool,
    pub assessor_asset_submission_type: Option<String>,
}

/// Matches `Loaders::AssessmentRequestLoader.for(current_user:, order_by_id: true).load(assignment)`.
pub async fn assessment_requests_for_assessor(
    pool: &PgPool,
    course_id: i64,
    assessor_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<AssessmentRequestRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ar.id,
                s.assignment_id,
                ar.user_id,
                u.name AS user_name,
                ar.workflow_state,
                ar.created_at,
                s.anonymous_id AS asset_anonymous_id,
                s.submission_type AS asset_submission_type,
                (asub.id IS NOT NULL) AS assessor_asset_exists,
                asub.submission_type AS assessor_asset_submission_type
         FROM assessment_requests ar
         INNER JOIN submissions s ON s.id = ar.asset_id
         LEFT JOIN submissions asub ON asub.id = ar.assessor_asset_id AND ar.assessor_asset_type = 'Submission'
         INNER JOIN users u ON u.id = ar.user_id
         WHERE ar.assessor_id = $2
           AND s.assignment_id = ANY($3)
           AND ar.user_id IN (
             SELECT e.user_id
             FROM enrollments e
             WHERE e.course_id = $1
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
           )
         ORDER BY ar.id ASC",
    )
    .bind(course_id)
    .bind(assessor_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Check if any non-Assignment module item in `tags` has `only_visible_to_overrides = true`
/// (or is unpublished for student DA filtering).
pub async fn module_tags_have_da_overrides(
    pool: &PgPool,
    assignment_ids: &[i64],
    page_ids: &[i64],
    discussion_ids: &[i64],
    quiz_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if !assignment_ids.is_empty() {
        let hit: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM assignments WHERE id = ANY($1) AND COALESCE(only_visible_to_overrides, false) = true LIMIT 1",
        )
        .bind(assignment_ids)
        .fetch_optional(pool)
        .await?;
        if hit.is_some() {
            return Ok(true);
        }
    }
    if !page_ids.is_empty() {
        let hit: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM wiki_pages WHERE id = ANY($1) AND COALESCE(only_visible_to_overrides, false) = true LIMIT 1",
        )
        .bind(page_ids)
        .fetch_optional(pool)
        .await?;
        if hit.is_some() {
            return Ok(true);
        }
    }
    if !discussion_ids.is_empty() {
        let hit: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM discussion_topics WHERE id = ANY($1) AND COALESCE(only_visible_to_overrides, false) = true LIMIT 1",
        )
        .bind(discussion_ids)
        .fetch_optional(pool)
        .await?;
        if hit.is_some() {
            return Ok(true);
        }
    }
    if !quiz_ids.is_empty() {
        let hit: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM quizzes WHERE id = ANY($1) AND COALESCE(only_visible_to_overrides, false) = true LIMIT 1",
        )
        .bind(quiz_ids)
        .fetch_optional(pool)
        .await?;
        if hit.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Debug, FromRow)]
pub struct LtiQuizRow {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
}

/// Matches `course.active_assignments.type_quiz_lti` with optional title search.
pub async fn course_lti_quizzes(
    pool: &PgPool,
    course_id: i64,
    search_like: Option<&str>,
) -> Result<Vec<LtiQuizRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT a.id, a.title, a.points_possible, a.workflow_state,
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM assignments a
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'importing')
           AND EXISTS (
             SELECT 1 FROM content_tags ct
             INNER JOIN context_external_tools cet ON cet.id = ct.content_id
             WHERE ct.context_type = 'Assignment'
               AND ct.context_id = a.id
               AND ct.content_type = 'ContextExternalTool'
               AND cet.tool_id = 'Quizzes 2'
           )",
    );
    if search_like.is_some() {
        sql.push_str(" AND LOWER(COALESCE(a.title, '')) LIKE LOWER($2) ESCAPE '\\'");
    }
    sql.push_str(" ORDER BY a.id ASC");

    let mut q = sqlx::query_as::<_, LtiQuizRow>(&sql).bind(course_id);
    if let Some(pat) = search_like {
        q = q.bind(pat);
    }
    q.fetch_all(pool).await
}

#[derive(FromRow)]
pub struct PageNode {
    pub title: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub todo_date: Option<crate::civil_date::WideTime>,
    pub front_page: bool,
}

pub async fn page_node(pool: &PgPool, id: i64) -> Result<Option<PageNode>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.title, p.workflow_state, p.created_at, p.updated_at, p.todo_date,
                EXISTS (SELECT 1 FROM wikis w WHERE w.id = p.wiki_id
                        AND NOT COALESCE(w.has_no_front_page, false)
                        AND COALESCE(w.front_page_url, 'front-page') = p.url) AS front_page
         FROM wiki_pages p WHERE p.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn file_metadata(pool: &PgPool, id: i64) -> Result<(Option<i32>, Option<NaiveDateTime>), sqlx::Error> {
    sqlx::query_as("SELECT word_count, viewed_at FROM attachments WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn topic_position(pool: &PgPool, id: i64) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar("SELECT position FROM discussion_topics WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn content_module_ids(pool: &PgPool, kind: &str, id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT context_module_id FROM content_tags
         WHERE content_type = $1 AND content_id = $2 AND tag_type = 'context_module'
           AND workflow_state <> 'deleted' AND context_module_id IS NOT NULL ORDER BY id",
    )
    .bind(kind)
    .bind(id)
    .fetch_all(pool)
    .await
}

/// FolderType uses the two active associations after read_contents.
pub async fn folder_children(pool: &PgPool, id: i64, files: bool) -> Result<Vec<i64>, sqlx::Error> {
    let sql = if files {
        "SELECT id FROM attachments WHERE folder_id = $1 AND file_state <> 'deleted'"
    } else {
        "SELECT id FROM folders WHERE parent_folder_id = $1 AND workflow_state <> 'deleted'"
    };
    sqlx::query_scalar(sql).bind(id).fetch_all(pool).await
}

/// The course and migration key used by ModuleItemInterface's blueprint check.
pub async fn blueprint_item(pool: &PgPool, kind: &str, id: i64) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    let table = match kind {
        "WikiPage" => "wiki_pages",
        "DiscussionTopic" => "discussion_topics",
        "Attachment" => "attachments",
        _ => return Ok(None),
    };
    sqlx::query_as(&format!("SELECT context_id, migration_id FROM {table} WHERE id = $1 AND context_type = 'Course'"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// A Relay node identifies a saved progression directly, independent of the viewer.
pub async fn module_progression(
    pool: &PgPool,
    id: i64,
) -> Result<Option<crate::modules_rows::ProgressionRow>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM context_module_progressions WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}
