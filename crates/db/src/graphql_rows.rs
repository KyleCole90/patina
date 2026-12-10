//! Database row structs and batch queries owned by the `graphql` route group.
//!
//! Reads tables owned by other groups exclusively through this module so the
//! `graphql` group never edits another group's `db` files.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub settings: Option<String>,
    pub time_zone: Option<String>,
    pub wiki_id: Option<i64>,
}

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, account_id, root_account_id, settings, time_zone, wiki_id
         FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn user_time_zone(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT time_zone FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(tz,)| tz))
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentSubmissionStatRow {
    pub workflow_state: String,
    pub cached_due_date: Option<NaiveDateTime>,
    pub excused: Option<bool>,
    pub late_policy_status: Option<String>,
    pub grading_period_id: Option<i64>,
    pub submitted_at: Option<NaiveDateTime>,
    pub graded_at: Option<NaiveDateTime>,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub custom_grade_status_id: Option<i64>,
    pub grader_id: Option<i64>,
    pub assignment_submission_types: Option<String>,
    pub assignment_quiz_lti: bool,
}

/// Matches `Loaders::CourseSubmissionDataLoader`:
/// `current_user.submissions.joins(:assignment).merge(AbstractAssignment.published)
///  .where(assignments: { context: course, has_sub_assignments: false })`
pub async fn student_course_submissions_for_stats(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<StudentSubmissionStatRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.workflow_state, s.cached_due_date, s.excused,
                s.late_policy_status, s.grading_period_id, s.submitted_at,
                s.graded_at, s.grade, s.score,
                s.custom_grade_status_id, s.grader_id,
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
         WHERE s.user_id = $1
           AND a.context_type = 'Course' AND a.context_id = $2
           AND a.workflow_state = 'published'
           AND COALESCE(a.has_sub_assignments, false) = false",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SectionRow {
    pub id: i64,
    pub name: String,
}

pub async fn active_course_sections(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SectionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name
         FROM course_sections
         WHERE course_id = $1 AND workflow_state = 'active'
         ORDER BY LOWER(name) ASC, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradebookAssignmentGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub group_weight: Option<f64>,
    pub rules: Option<String>,
    pub sis_source_id: Option<String>,
    pub workflow_state: String,
    pub position: Option<i32>,
}

pub async fn gradebook_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<GradebookAssignmentGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, group_weight, rules, sis_source_id, workflow_state, position
         FROM assignment_groups
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'available'
         ORDER BY position ASC NULLS LAST, LOWER(COALESCE(name, '')) ASC, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentEnrollmentUserRow {
    pub enrollment_id: i64,
    pub user_id: i64,
    pub user_name: Option<String>,
}

pub async fn course_student_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<StudentEnrollmentUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id, u.id AS user_id, u.name AS user_name
         FROM enrollments e
         INNER JOIN users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.type = 'StudentEnrollment'
           AND e.workflow_state IN ('invited', 'active')
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// One row of `Course#section_visibilities_for(user)` (`include_concluded`):
/// the viewer's enrollments that aren't deleted, rejected or inactive,
/// temporary ones only while active.
#[derive(Clone, Debug, FromRow)]
pub struct SectionVisibilityRow {
    pub course_section_id: i64,
    pub limit_privileges_to_course_section: bool,
    #[sqlx(rename = "type")]
    pub enrollment_type: String,
    pub associated_user_id: Option<i64>,
}

pub async fn section_visibilities(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<SectionVisibilityRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.course_section_id, COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section,
                e.type, e.associated_user_id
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

/// `course.all_student_enrollments`: user, section and type.
pub async fn course_all_student_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, course_section_id, type FROM public.enrollments
          WHERE course_id = $1 AND workflow_state <> 'deleted'
            AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
          ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `GraphQLNodeLoader`'s shared courses: every course both users have an
/// enrollment in (any state).
pub async fn shared_enrollment_course_ids(pool: &PgPool, user_id: i64, viewer_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id FROM public.enrollments e
           JOIN public.enrollments e2 ON e2.course_id = e.course_id
          WHERE e.user_id = $1 AND e2.user_id = $2
          ORDER BY e.course_id",
    )
    .bind(user_id)
    .bind(viewer_id)
    .fetch_all(pool)
    .await
}

/// A user's enrollments in `course.enrollments` (not deleted): section and type.
pub async fn user_course_enrollment_sections(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_section_id, type FROM public.enrollments
          WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_has_section_limit_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND COALESCE(limit_privileges_to_course_section, false) = true
           AND workflow_state NOT IN ('deleted', 'rejected')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

pub async fn users_sis_ids(
    pool: &PgPool,
    root_account_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (user_id) user_id, sis_user_id
         FROM pseudonyms
         WHERE user_id = ANY($1)
           AND account_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY user_id ASC, position ASC NULLS LAST, id ASC",
    )
    .bind(user_ids)
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub workflow_state: String,
}

pub async fn find_group(pool: &PgPool, group_id: i64) -> Result<Option<GroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_type, context_id, workflow_state
         FROM groups WHERE id = $1",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_is_master_or_child(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let m: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM master_courses_master_templates
         WHERE course_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    if m.is_some() {
        return Ok(true);
    }
    let c: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM master_courses_child_subscriptions
         WHERE child_course_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(c.is_some())
}

pub async fn course_has_conditional_release_rules(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM conditional_release_rules
         WHERE course_id = $1 AND deleted_at IS NULL LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleItemAssignmentRow {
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
    pub only_visible_to_overrides: bool,
    pub has_sub_assignments: bool,
    pub is_external_tool_tag: bool,
    pub has_submissions: bool,
    pub has_overrides: bool,
}

pub async fn module_item_assignments(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ModuleItemAssignmentRow>, sqlx::Error> {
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
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides,
                COALESCE(a.has_sub_assignments, false) AS has_sub_assignments,
                EXISTS (
                  SELECT 1 FROM content_tags ct
                  WHERE ct.context_type = 'Assignment'
                    AND ct.context_id = a.id
                    AND ct.workflow_state <> 'deleted'
                ) AS is_external_tool_tag,
                EXISTS (
                  SELECT 1 FROM submissions s
                  WHERE s.assignment_id = a.id AND s.workflow_state <> 'deleted'
                ) AS has_submissions,
                EXISTS (
                  SELECT 1 FROM assignment_overrides ao
                  WHERE ao.assignment_id = a.id AND ao.workflow_state = 'active'
                ) AS has_overrides
         FROM assignments a
         WHERE a.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleItemPageRow {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub front_page: bool,
    pub only_visible_to_overrides: bool,
}

pub async fn module_item_pages(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ModuleItemPageRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT wp.id, wp.title, wp.workflow_state,
                EXISTS (
                  SELECT 1 FROM wikis w
                  WHERE w.id = wp.wiki_id AND w.front_page_url = wp.url
                ) AS front_page,
                COALESCE(wp.only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM wiki_pages wp WHERE wp.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleItemDiscussionRow {
    pub id: i64,
    pub title: Option<String>,
    pub lock_at: Option<NaiveDateTime>,
    pub todo_date: Option<NaiveDateTime>,
    pub discussion_type: Option<String>,
    pub assignment_id: Option<i64>,
    pub reply_to_entry_required_count: Option<i32>,
    pub group_category_id: Option<i64>,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
    pub has_entries: bool,
    pub has_overrides: bool,
}

pub async fn module_item_discussions(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ModuleItemDiscussionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT dt.id, dt.title, dt.lock_at, dt.todo_date, dt.discussion_type,
                dt.assignment_id, dt.reply_to_entry_required_count, dt.group_category_id,
                dt.workflow_state,
                COALESCE(dt.only_visible_to_overrides, false) AS only_visible_to_overrides,
                EXISTS (
                  SELECT 1 FROM discussion_entries de
                  WHERE de.discussion_topic_id = dt.id AND de.workflow_state <> 'deleted'
                ) AS has_entries,
                EXISTS (
                  SELECT 1 FROM assignment_overrides ao
                  WHERE ao.discussion_topic_id = dt.id AND ao.workflow_state = 'active'
                ) AS has_overrides
         FROM discussion_topics dt
         WHERE dt.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleItemQuizRow {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub quiz_type: Option<String>,
    pub assignment_id: Option<i64>,
    pub workflow_state: String,
    pub due_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub has_quiz_submissions: bool,
    pub has_overrides: bool,
}

pub async fn module_item_quizzes(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<ModuleItemQuizRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT q.id, q.title, q.points_possible, q.quiz_type, q.assignment_id,
                q.workflow_state, q.due_at, q.lock_at, q.unlock_at,
                COALESCE(q.only_visible_to_overrides, false) AS only_visible_to_overrides,
                EXISTS (
                  SELECT 1 FROM quiz_submissions qs
                  WHERE qs.quiz_id = q.id AND qs.workflow_state <> 'deleted'
                ) AS has_quiz_submissions,
                EXISTS (
                  SELECT 1 FROM assignment_overrides ao
                  WHERE (ao.quiz_id = q.id OR (q.assignment_id IS NOT NULL AND ao.assignment_id = q.assignment_id))
                    AND ao.workflow_state = 'active'
                ) AS has_overrides
         FROM quizzes q
         WHERE q.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionParticipantRow {
    pub id: i64,
    pub preferred_language: Option<String>,
}

pub async fn find_discussion_topic_for_node(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Option<(i64, String, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, workflow_state
         FROM discussion_topics WHERE id = $1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_discussion_participant(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<Option<DiscussionParticipantRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, preferred_language
         FROM discussion_topic_participants
         WHERE discussion_topic_id = $1 AND user_id = $2
         LIMIT 1",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct FolderRow {
    pub id: i64,
    pub name: String,
    pub full_name: String,
    pub workflow_state: String,
}

pub async fn active_course_folders(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<FolderRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, full_name, workflow_state
         FROM folders
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY name ASC, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub position: Option<i32>,
}

pub async fn available_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<AssignmentGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, position
         FROM assignment_groups
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'available'
         ORDER BY position ASC NULLS LAST, LOWER(COALESCE(name, '')) ASC, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PageRow {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
}

pub async fn course_wiki_pages(
    pool: &PgPool,
    wiki_id: i64,
    include_unpublished: bool,
    search_like: Option<&str>,
) -> Result<Vec<PageRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT id, title, workflow_state, COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM wiki_pages
         WHERE wiki_id = $1 AND workflow_state <> 'deleted'",
    );
    if !include_unpublished {
        sql.push_str(" AND workflow_state = 'active'");
    }
    if search_like.is_some() {
        sql.push_str(" AND LOWER(COALESCE(title, '')) LIKE LOWER($2) ESCAPE '\\'");
    }
    sql.push_str(" ORDER BY id ASC");

    let mut q = sqlx::query_as::<_, PageRow>(&sql).bind(wiki_id);
    if let Some(pat) = search_like {
        q = q.bind(pat);
    }
    q.fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionRow {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub topic_type: Option<String>,
    pub only_visible_to_overrides: bool,
    pub assignment_id: Option<i64>,
    pub is_section_specific: bool,
}

pub async fn course_discussions(
    pool: &PgPool,
    course_id: i64,
    include_unpublished: bool,
    search_like: Option<&str>,
) -> Result<Vec<DiscussionRow>, sqlx::Error> {
    // Matches `course.discussion_topics.active`: non-deleted, non-announcement topics
    // (`type IS NULL OR type = 'DiscussionTopic'`).
    let mut sql = String::from(
        "SELECT id, title, workflow_state, type AS topic_type,
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides,
                assignment_id,
                COALESCE(is_section_specific, false) AS is_section_specific
         FROM discussion_topics
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state <> 'deleted'
           AND (type IS NULL OR type = 'DiscussionTopic')",
    );
    if !include_unpublished {
        sql.push_str(" AND workflow_state <> 'unpublished'");
    }
    if search_like.is_some() {
        sql.push_str(" AND LOWER(COALESCE(title, '')) LIKE LOWER($2) ESCAPE '\\'");
    }
    sql.push_str(" ORDER BY id ASC");

    let mut q = sqlx::query_as::<_, DiscussionRow>(&sql).bind(course_id);
    if let Some(pat) = search_like {
        q = q.bind(pat);
    }
    q.fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct FileRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub content_type: Option<String>,
    pub size: Option<i64>,
    pub locked: bool,
    pub file_state: Option<String>,
    pub workflow_state: String,
    pub folder_id: Option<i64>,
    pub folder_name: Option<String>,
    pub folder_full_name: Option<String>,
    pub visibility: Option<String>,
    pub user_id: Option<i64>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
}

pub async fn course_files(
    pool: &PgPool,
    course_id: i64,
    search_like: Option<&str>,
) -> Result<Vec<FileRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT a.id, a.display_name, a.content_type, a.size,
                COALESCE(a.locked, false) AS locked,
                a.file_state, a.workflow_state, a.folder_id,
                f.name AS folder_name, f.full_name AS folder_full_name,
                a.visibility_level AS visibility, a.user_id, a.lock_at, a.unlock_at
         FROM attachments a
         LEFT JOIN folders f ON f.id = a.folder_id
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND a.workflow_state <> 'deleted'",
    );
    if search_like.is_some() {
        sql.push_str(" AND LOWER(COALESCE(a.display_name, '')) LIKE LOWER($2) ESCAPE '\\'");
    }
    sql.push_str(" ORDER BY a.id ASC");

    let mut q = sqlx::query_as::<_, FileRow>(&sql).bind(course_id);
    if let Some(pat) = search_like {
        q = q.bind(pat);
    }
    q.fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct QuizRow {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
    pub assignment_id: Option<i64>,
}

pub async fn course_quizzes(
    pool: &PgPool,
    course_id: i64,
    search_like: Option<&str>,
) -> Result<Vec<QuizRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT id, title, points_possible, workflow_state,
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides,
                assignment_id
         FROM quizzes
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state <> 'deleted'",
    );
    if search_like.is_some() {
        sql.push_str(" AND LOWER(COALESCE(title, '')) LIKE LOWER($2) ESCAPE '\\'");
    }
    sql.push_str(" ORDER BY id ASC");

    let mut q = sqlx::query_as::<_, QuizRow>(&sql).bind(course_id);
    if let Some(pat) = search_like {
        q = q.bind(pat);
    }
    q.fetch_all(pool).await
}

pub async fn course_has_lti_quizzes(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM assignments a
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'importing')
           AND EXISTS (
             SELECT 1 FROM content_tags ct
             INNER JOIN context_external_tools cet ON cet.id = ct.content_id
             WHERE ct.context_type = 'Assignment'
               AND ct.context_id = a.id
               AND ct.content_type = 'ContextExternalTool'
               AND cet.tool_id = 'Quizzes 2'
           )
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentListRow {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub submission_types: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub assignment_group_id: Option<i64>,
    pub assignment_group_name: Option<String>,
    pub only_visible_to_overrides: bool,
    pub hide_in_gradebook: bool,
}

pub async fn course_assignments(
    pool: &PgPool,
    course_id: i64,
    include_unpublished: bool,
    exclude_hidden_in_gradebook: bool,
    search_like: Option<&str>,
) -> Result<Vec<AssignmentListRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT a.id, a.title, a.points_possible, a.submission_types, a.due_at,
                a.workflow_state, a.assignment_group_id, ag.name AS assignment_group_name,
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides,
                COALESCE(a.hide_in_gradebook, false) AS hide_in_gradebook
         FROM assignments a
         INNER JOIN assignment_groups ag ON ag.id = a.assignment_group_id
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND (a.type IS NULL OR a.type = 'Assignment')
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'importing')",
    );
    if !include_unpublished {
        sql.push_str(" AND a.workflow_state = 'published'");
    }
    if exclude_hidden_in_gradebook {
        sql.push_str(" AND COALESCE(a.hide_in_gradebook, false) = false");
    }
    if search_like.is_some() {
        sql.push_str(" AND LOWER(COALESCE(a.title, '')) LIKE LOWER($2) ESCAPE '\\'");
    }
    sql.push_str(" ORDER BY ag.position ASC NULLS LAST, a.position ASC NULLS LAST, a.id ASC");

    let mut q = sqlx::query_as::<_, AssignmentListRow>(&sql).bind(course_id);
    if let Some(pat) = search_like {
        q = q.bind(pat);
    }
    q.fetch_all(pool).await
}

pub async fn course_has_grading_periods(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM grading_periods gp
         INNER JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
         WHERE gp.workflow_state <> 'deleted' AND gpg.workflow_state <> 'deleted'
           AND (
             gpg.course_id = $1
             OR (gpg.account_id = $2 AND EXISTS (
               SELECT 1 FROM enrollment_terms et
               INNER JOIN courses c ON c.enrollment_term_id = et.id
               WHERE c.id = $1 AND et.grading_period_group_id = gpg.id
             ))
           )
         LIMIT 1",
    )
    .bind(course_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

pub async fn assignment_ids_in_grading_period(
    pool: &PgPool,
    assignment_ids: &[i64],
    grading_period_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_id
         FROM public.submissions
         WHERE assignment_id = ANY($1)
           AND grading_period_id = $2",
    )
    .bind(assignment_ids)
    .bind(grading_period_id)
    .fetch_all(pool)
    .await
}

pub async fn assignments_have_active_overrides(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(false);
    }
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM assignment_overrides
         WHERE assignment_id = ANY($1) AND workflow_state = 'active'
         LIMIT 1",
    )
    .bind(assignment_ids)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub name: Option<String>,
    pub position: Option<i32>,
    pub workflow_state: String,
    pub unlock_at: Option<NaiveDateTime>,
    pub requirement_count: Option<i32>,
    pub require_sequential_progress: Option<bool>,
    pub prerequisites: Option<String>,
    pub completion_requirements: Option<String>,
}

pub async fn find_module(pool: &PgPool, id: i64) -> Result<Option<ModuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, name, position, workflow_state,
                unlock_at, requirement_count, require_sequential_progress,
                prerequisites, completion_requirements
         FROM context_modules WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn course_modules(
    pool: &PgPool,
    course_id: i64,
    include_unpublished: bool,
) -> Result<Vec<ModuleRow>, sqlx::Error> {
    // Matches `Course#context_modules` (`ordered` = `position, id`) plus `.order(:name)`.
    let sql = if include_unpublished {
        "SELECT id, context_id, context_type, name, position, workflow_state,
                unlock_at, requirement_count, require_sequential_progress,
                prerequisites, completion_requirements
         FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC, name ASC"
    } else {
        "SELECT id, context_id, context_type, name, position, workflow_state,
                unlock_at, requirement_count, require_sequential_progress,
                prerequisites, completion_requirements
         FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active'
         ORDER BY position ASC NULLS LAST, id ASC, name ASC"
    };
    sqlx::query_as(sql).bind(course_id).fetch_all(pool).await
}


pub async fn modules_with_active_overrides(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT context_module_id
         FROM assignment_overrides
         WHERE context_module_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleProgressionRow {
    pub id: i64,
    pub context_module_id: i64,
    pub collapsed: Option<bool>,
    pub workflow_state: String,
    pub completed_at: Option<NaiveDateTime>,
    pub current_position: Option<i32>,
    pub requirements_met: Option<String>,
    pub incomplete_requirements: Option<String>,
}

pub async fn module_progressions_for_user(
    pool: &PgPool,
    module_ids: &[i64],
    user_id: i64,
) -> Result<Vec<ModuleProgressionRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_module_id, collapsed, workflow_state, completed_at,
                current_position, requirements_met, incomplete_requirements
         FROM context_module_progressions
         WHERE context_module_id = ANY($1) AND user_id = $2",
    )
    .bind(module_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleTagRow {
    pub id: i64,
    pub context_module_id: Option<i64>,
    pub content_type: Option<String>,
    pub content_id: Option<i64>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub position: Option<i32>,
    pub indent: Option<i32>,
    pub new_tab: Option<bool>,
    pub workflow_state: String,
}

pub async fn module_content_tags(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<Vec<ModuleTagRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_module_id, content_type, content_id, title, url,
                position, indent, new_tab, workflow_state
         FROM content_tags
         WHERE context_module_id = ANY($1)
           AND tag_type = 'context_module'
           AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentNewQuizRow {
    pub id: i64,
    pub submission_types: Option<String>,
    pub quiz_lti: bool,
}

pub async fn assignment_new_quiz_flags(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<AssignmentNewQuizRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.submission_types,
                (COALESCE(a.submission_types = 'external_tool', false) AND EXISTS (
                  SELECT 1 FROM content_tags ct_ext
                  INNER JOIN context_external_tools cet ON cet.id = ct_ext.content_id
                  WHERE ct_ext.context_type = 'Assignment'
                    AND ct_ext.context_id = a.id
                    AND ct_ext.content_type = 'ContextExternalTool'
                    AND cet.tool_id = 'Quizzes 2'
                )) AS quiz_lti
         FROM assignments a
         WHERE a.id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn has_observer_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type = 'ObserverEnrollment'
           AND workflow_state IN ('active', 'invited', 'creation_pending')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

// ============================================================================
// ReorderModuleItems mutation queries
// ============================================================================

pub async fn tags_by_ids_in_course(
    conn: &mut PgConnection,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<ModuleTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_module_id, content_type, content_id, title, url,
                position, indent, new_tab, workflow_state
         FROM content_tags
         WHERE id = ANY($1) AND context_type = 'Course' AND context_id = $2",
    )
    .bind(ids)
    .bind(course_id)
    .fetch_all(conn)
    .await
}

pub async fn bump_module_tag_positions(
    conn: &mut PgConnection,
    module_id: i64,
    from_pos: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE content_tags
         SET position = position + 1
         WHERE context_module_id = $1 AND workflow_state <> 'deleted' AND position >= $2",
    )
    .bind(module_id)
    .bind(from_pos)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn max_active_module_tag_position(
    conn: &mut PgConnection,
    module_id: i64,
) -> Result<i32, sqlx::Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM content_tags
         WHERE context_module_id = $1 AND workflow_state = 'active'",
    )
    .bind(module_id)
    .fetch_one(conn)
    .await?;
    Ok(max.unwrap_or(0))
}

pub async fn update_tag_module_and_position(
    conn: &mut PgConnection,
    tag_id: i64,
    module_id: i64,
    position: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE content_tags
         SET context_module_id = $2, position = $3, updated_at = $4
         WHERE id = $1",
    )
    .bind(tag_id)
    .bind(module_id)
    .bind(position)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn reindex_module_tags(
    conn: &mut PgConnection,
    module_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let rows: Vec<(i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, position FROM content_tags
         WHERE context_module_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(module_id)
    .fetch_all(&mut *conn)
    .await?;
    for (idx, (id, pos)) in rows.into_iter().enumerate() {
        let desired = (idx + 1) as i32;
        if pos != Some(desired) {
            sqlx::query("UPDATE content_tags SET position = $2, updated_at = $3 WHERE id = $1")
                .bind(id)
                .bind(desired)
                .bind(now)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

pub async fn touch_context_modules(
    conn: &mut PgConnection,
    module_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE context_modules SET updated_at = $2 WHERE id = ANY($1)")
        .bind(module_ids)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn touch_course(
    conn: &mut PgConnection,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
        .bind(course_id)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn module_tags_with_could_be_locked(
    conn: &mut PgConnection,
    tag_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    // Check if any moved tag references an assignment/quiz/page/discussion/attachment
    // whose `could_be_locked` might need recomputation (if the target module has prereqs or unlock_at).
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM content_tags ct
         INNER JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.id = ANY($1)
           AND (cm.unlock_at IS NOT NULL OR cm.prerequisites IS NOT NULL AND cm.prerequisites <> '' AND cm.prerequisites <> '--- []\n')
         LIMIT 1",
    )
    .bind(tag_ids)
    .fetch_optional(conn)
    .await?;
    Ok(exists.is_some())
}

/// Escapes `%`, `_`, `\` for a SQL `LIKE ... ESCAPE '\'` substring match.
pub fn wildcard_like(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 2);
    out.push('%');
    for c in term.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

// ============================================================================
// Batch 2 GraphQL queries (GetCourseQuery, GetStudentEntriesDiscussionQuery,
// GetModuleItemsStudentQuery, GradebookEnrollmentsQuery,
// GetDiscussionTopicEntryCount, GetCourseUserQuery)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct GroupCategoryRow {
    pub id: i64,
    pub name: Option<String>,
}

pub async fn course_collaborative_group_categories(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<GroupCategoryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name
         FROM group_categories
         WHERE context_type = 'Course' AND context_id = $1
           AND role IS NULL
           AND deleted_at IS NULL
           AND COALESCE(non_collaborative, false) = false
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CategoryGroupRow {
    pub id: i64,
    pub group_category_id: i64,
    pub name: Option<String>,
}

pub async fn active_groups_for_categories(
    pool: &PgPool,
    category_ids: &[i64],
) -> Result<Vec<CategoryGroupRow>, sqlx::Error> {
    if category_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, group_category_id, name
         FROM groups
         WHERE group_category_id = ANY($1)
           AND workflow_state <> 'deleted'
         ORDER BY LOWER(COALESCE(name, '')) ASC, id ASC",
    )
    .bind(category_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SimpleUserRow {
    pub id: i64,
    pub name: Option<String>,
}

pub async fn course_active_students_ordered(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SimpleUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name
         FROM users u
         WHERE u.id IN (
           SELECT DISTINCT e.user_id
           FROM enrollments e
           WHERE e.course_id = $1
             AND e.type = 'StudentEnrollment'
             AND e.workflow_state = 'active'
         )
         ORDER BY LOWER(COALESCE(u.sortable_name, u.name, '')) ASC, u.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// A user's enrollment in `all_current_enrollments` (not rejected, completed
/// or deleted), in [`course_current_users_ordered`]'s user order.
#[derive(Clone, Debug, FromRow)]
pub struct CourseUserEnrollmentRow {
    pub id: i64,
    pub name: Option<String>,
    #[sqlx(rename = "type")]
    pub enrollment_type: String,
    pub course_section_id: i64,
    pub workflow_state: String,
}

pub async fn course_current_user_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<CourseUserEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, e.type, e.course_section_id, e.workflow_state
         FROM enrollments e
         JOIN users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted')
         ORDER BY LOWER(COALESCE(u.sortable_name, u.name, '')) ASC, u.id ASC, e.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_current_users_ordered(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SimpleUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name
         FROM users u
         WHERE u.id IN (
           SELECT DISTINCT e.user_id
           FROM enrollments e
           WHERE e.course_id = $1
             AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'inactive')
         )
         ORDER BY LOWER(COALESCE(u.sortable_name, u.name, '')) ASC, u.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionTopicEntriesRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
    pub require_initial_post: bool,
    pub locked: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub is_section_specific: bool,
    pub could_be_locked: bool,
    pub sort_order: Option<String>,
    pub sort_order_locked: bool,
}

pub async fn find_discussion_topic_for_entries(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Option<DiscussionTopicEntriesRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, workflow_state,
                COALESCE(require_initial_post, false) AS require_initial_post,
                COALESCE(locked, false) AS locked,
                lock_at, delayed_post_at,
                COALESCE(is_section_specific, false) AS is_section_specific,
                COALESCE(could_be_locked, false) AS could_be_locked,
                sort_order,
                COALESCE(sort_order_locked, false) AS sort_order_locked
         FROM discussion_topics
         WHERE id = $1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_discussion_participant_sort(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT sort_order
         FROM discussion_topic_participants
         WHERE discussion_topic_id = $1 AND user_id = $2
         LIMIT 1",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(s,)| s))
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionEntryPosRow {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub root_entry_id: Option<i64>,
    pub user_id: Option<i64>,
}

pub async fn discussion_entries_for_topic(
    pool: &PgPool,
    topic_id: i64,
    sort_asc: bool,
) -> Result<Vec<DiscussionEntryPosRow>, sqlx::Error> {
    let sql = if sort_asc {
        "SELECT id, parent_id, root_entry_id, user_id
         FROM discussion_entries
         WHERE discussion_topic_id = $1
         ORDER BY created_at ASC, id ASC"
    } else {
        "SELECT id, parent_id, root_entry_id, user_id
         FROM discussion_entries
         WHERE discussion_topic_id = $1
         ORDER BY created_at DESC, id DESC"
    };
    sqlx::query_as(sql).bind(topic_id).fetch_all(pool).await
}

pub async fn discussion_topic_replies_count(
    pool: &PgPool,
    topic_id: i64,
) -> Result<i64, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM discussion_entries
         WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

#[derive(Clone, Debug, FromRow)]
pub struct StudentModuleSubmissionRow {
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

pub async fn student_submissions_for_assignments(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<StudentModuleSubmissionRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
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
         WHERE s.user_id = $1
           AND s.assignment_id = ANY($2)
           AND s.workflow_state IN ('submitted', 'pending_review', 'graded', 'unsubmitted')
         ORDER BY s.id ASC",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradebookEnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub sortable_name: Option<String>,
    pub course_section_id: Option<i64>,
    pub workflow_state: String,
}

pub async fn gradebook_enrollments(
    pool: &PgPool,
    course_id: i64,
    include_student_view: bool,
) -> Result<Vec<GradebookEnrollmentRow>, sqlx::Error> {
    let sql = if include_student_view {
        "SELECT e.id, u.id AS user_id, u.name AS user_name, u.sortable_name,
                e.course_section_id, e.workflow_state
         FROM enrollments e
         INNER JOIN users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state IN ('active', 'invited', 'completed')
         ORDER BY e.id ASC"
    } else {
        "SELECT e.id, u.id AS user_id, u.name AS user_name, u.sortable_name,
                e.course_section_id, e.workflow_state
         FROM enrollments e
         INNER JOIN users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.type = 'StudentEnrollment'
           AND e.workflow_state IN ('active', 'invited', 'completed')
         ORDER BY e.id ASC"
    };
    sqlx::query_as(sql).bind(course_id).fetch_all(pool).await
}

// ============================================================================
// Batch 3 GraphQL queries (SpeedGraderLegacy_CommentBankItemsCount,
// SpeedGrader_LtiAssetProcessorsQuery, SpeedGrader_LtiAssetReportsQuery,
// GetModulesStudentQuery)
// ============================================================================

pub async fn user_comment_bank_items_count(
    pool: &PgPool,
    user_id: i64,
) -> Result<i64, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM comment_bank_items
         WHERE user_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentLtiRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub anonymous_grading: bool,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub anonymous_peer_reviews: bool,
    pub settings: Option<String>,
}

pub async fn find_assignment_for_lti(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<AssignmentLtiRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, root_account_id, workflow_state,
                COALESCE(anonymous_grading, false) AS anonymous_grading,
                COALESCE(moderated_grading, false) AS moderated_grading,
                grades_published_at,
                COALESCE(anonymous_peer_reviews, false) AS anonymous_peer_reviews,
                settings::text AS settings
         FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn assignment_has_lti_asset_processors(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM lti_asset_processors
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionLtiRow {
    pub id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
}

pub async fn find_submission_for_lti(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<SubmissionLtiRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type
         FROM submissions
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_submission_for_lti_by_anon(
    pool: &PgPool,
    assignment_id: i64,
    anonymous_id: &str,
) -> Result<Option<SubmissionLtiRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type
         FROM submissions
         WHERE assignment_id = $1 AND anonymous_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(anonymous_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleWithUpdatedRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub name: Option<String>,
    pub position: Option<i32>,
    pub workflow_state: String,
    pub unlock_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub requirement_count: Option<i32>,
    pub require_sequential_progress: Option<bool>,
    pub prerequisites: Option<String>,
    pub completion_requirements: Option<String>,
}

pub async fn course_modules_with_updated_at(
    pool: &PgPool,
    course_id: i64,
    include_unpublished: bool,
) -> Result<Vec<ModuleWithUpdatedRow>, sqlx::Error> {
    let sql = if include_unpublished {
        "SELECT id, context_id, context_type, name, position, workflow_state,
                unlock_at, updated_at, requirement_count, require_sequential_progress,
                prerequisites, completion_requirements
         FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC, name ASC"
    } else {
        "SELECT id, context_id, context_type, name, position, workflow_state,
                unlock_at, updated_at, requirement_count, require_sequential_progress,
                prerequisites, completion_requirements
         FROM context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active'
         ORDER BY position ASC NULLS LAST, id ASC, name ASC"
    };
    sqlx::query_as(sql).bind(course_id).fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleProgressionFullRow {
    pub id: i64,
    pub context_module_id: i64,
    pub collapsed: Option<bool>,
    pub workflow_state: String,
    pub completed_at: Option<NaiveDateTime>,
    pub current_position: Option<i32>,
    pub current: Option<bool>,
    pub evaluated_at: Option<NaiveDateTime>,
    pub requirements_met: Option<String>,
    pub incomplete_requirements: Option<String>,
}

pub async fn module_progressions_full_for_user(
    pool: &PgPool,
    module_ids: &[i64],
    user_id: i64,
) -> Result<Vec<ModuleProgressionFullRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_module_id, collapsed, workflow_state, completed_at,
                current_position, current, evaluated_at,
                requirements_met, incomplete_requirements
         FROM context_module_progressions
         WHERE context_module_id = ANY($1) AND user_id = $2",
    )
    .bind(module_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModuleSubmissionStatRow {
    pub context_module_id: i64,
    pub cached_due_date: Option<NaiveDateTime>,
    pub excused: Option<bool>,
    pub custom_grade_status_id: Option<i64>,
    pub grader_id: Option<i64>,
    pub late_policy_status: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub assignment_submission_types: Option<String>,
    pub assignment_quiz_lti: bool,
    pub has_sub_assignments: bool,
    pub only_visible_to_overrides: bool,
}

pub async fn student_module_submission_stats(
    pool: &PgPool,
    user_id: i64,
    module_ids: &[i64],
) -> Result<Vec<ModuleSubmissionStatRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ct.context_module_id,
                s.cached_due_date, s.excused, s.custom_grade_status_id,
                s.grader_id, s.late_policy_status, s.submitted_at,
                a.submission_types AS assignment_submission_types,
                (COALESCE(a.submission_types = 'external_tool', false) AND EXISTS (
                  SELECT 1 FROM content_tags ct_ext
                  INNER JOIN context_external_tools cet ON cet.id = ct_ext.content_id
                  WHERE ct_ext.context_type = 'Assignment'
                    AND ct_ext.context_id = a.id
                    AND ct_ext.content_type = 'ContextExternalTool'
                    AND cet.tool_id = 'Quizzes 2'
                )) AS assignment_quiz_lti,
                COALESCE(a.has_sub_assignments, false) AS has_sub_assignments,
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides
         FROM content_tags ct
         LEFT JOIN discussion_topics dt ON ct.content_type = 'DiscussionTopic' AND dt.id = ct.content_id
         LEFT JOIN quizzes q ON ct.content_type = 'Quizzes::Quiz' AND q.id = ct.content_id
         INNER JOIN assignments a ON a.id = CASE
           WHEN ct.content_type = 'Assignment' THEN ct.content_id
           WHEN ct.content_type = 'DiscussionTopic' THEN dt.assignment_id
           WHEN ct.content_type = 'Quizzes::Quiz' THEN q.assignment_id
           ELSE NULL
         END
         INNER JOIN submissions s ON s.assignment_id = a.id AND s.user_id = $1
         WHERE ct.context_module_id = ANY($2)
           AND ct.tag_type = 'context_module'
           AND ct.workflow_state <> 'deleted'
           AND a.workflow_state = 'published'",
    )
    .bind(user_id)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn module_tags_have_hidden_content(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(false);
    }
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1
         FROM content_tags ct
         LEFT JOIN assignments a ON ct.content_type = 'Assignment' AND a.id = ct.content_id
         LEFT JOIN wiki_pages wp ON ct.content_type = 'WikiPage' AND wp.id = ct.content_id
         LEFT JOIN discussion_topics dt ON ct.content_type = 'DiscussionTopic' AND dt.id = ct.content_id
         LEFT JOIN quizzes q ON ct.content_type = 'Quizzes::Quiz' AND q.id = ct.content_id
         LEFT JOIN attachments att ON ct.content_type = 'Attachment' AND att.id = ct.content_id
         WHERE ct.context_module_id = ANY($1)
           AND ct.tag_type = 'context_module'
           AND ct.workflow_state = 'active'
           AND (
             (ct.content_type = 'Assignment' AND (a.id IS NULL OR a.workflow_state <> 'published' OR COALESCE(a.only_visible_to_overrides, false)))
             OR (ct.content_type = 'WikiPage' AND (wp.id IS NULL OR wp.workflow_state <> 'active' OR COALESCE(wp.only_visible_to_overrides, false)))
             OR (ct.content_type = 'DiscussionTopic' AND (dt.id IS NULL OR dt.workflow_state <> 'active' OR COALESCE(dt.only_visible_to_overrides, false)))
             OR (ct.content_type = 'Quizzes::Quiz' AND (q.id IS NULL OR q.workflow_state <> 'available' OR COALESCE(q.only_visible_to_overrides, false)))
             OR (ct.content_type = 'Attachment' AND (att.id IS NULL OR att.workflow_state = 'deleted' OR COALESCE(att.locked, false) OR COALESCE(att.only_visible_to_overrides, false)))
           )
         LIMIT 1",
    )
    .bind(module_ids)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}
