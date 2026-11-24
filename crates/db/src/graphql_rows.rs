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
                a.visibility, a.user_id, a.lock_at, a.unlock_at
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
        "SELECT 1 FROM assignments
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'importing')
           AND submission_types = 'external_tool'
           AND (settings->>'quiz_lti')::boolean IS TRUE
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
        "SELECT id, submission_types,
                COALESCE((settings->>'quiz_lti')::boolean, false) AS quiz_lti
         FROM assignments
         WHERE id = ANY($1)",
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
