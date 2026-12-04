//! Database queries for `ContextModulesController` HTML views (`index`,
//! `progressions`, `items_html`, `bulk_items_html`, `module_html`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// Returns active/running `context_module_batch_update` progress ID for a course.
pub async fn active_module_batch_progress_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.progresses
         WHERE context_type = 'Course'
           AND context_id = $1
           AND tag = 'context_module_batch_update'
           AND workflow_state IN ('queued', 'running')
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Returns a course's `enrollment_term_id`.
pub async fn course_enrollment_term_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT enrollment_term_id FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|opt| opt.flatten())
}

/// Returns whether a course has an active Quiz LTI (New Quizzes) external tool
/// in the course or its account chain.
pub async fn course_has_quiz_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_chain_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM public.context_external_tools
           WHERE workflow_state <> 'deleted'
             AND tool_id = 'Quizzes 2'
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

/// Returns the user IDs returned by `ObserverEnrollmentsHelper#observed_users(user, session, course_id)`
/// (in exact order: own user first if they have own non-observer or unassociated observer enrollments,
/// followed by distinct observed student user IDs sorted by `sortable_name`).
pub async fn observed_user_ids_for_course(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let has_own: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1
           FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
           WHERE e.user_id = $1
             AND e.course_id = $2
             AND es.restricted_access = false
             AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
             AND (e.type <> 'ObserverEnrollment' OR e.associated_user_id IS NULL)
         )",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let observed: Vec<(i64, String)> = sqlx::query_as(
        "SELECT u.id, COALESCE(u.sortable_name, u.name, '')
         FROM public.users u
         WHERE u.id IN (
           SELECT DISTINCT e.associated_user_id
           FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
           WHERE e.user_id = $1
             AND e.course_id = $2
             AND e.type = 'ObserverEnrollment'
             AND e.associated_user_id IS NOT NULL
             AND es.restricted_access = false
             AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
           LIMIT 1000
         )",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let mut observed = observed;
    observed.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then_with(|| a.0.cmp(&b.0)));

    let mut out = Vec::with_capacity(observed.len() + usize::from(has_own));
    if has_own {
        out.push(user_id);
    }
    for (id, _) in observed {
        out.push(id);
    }
    Ok(out)
}

/// Returns observer module info for `ObserverModuleInfo#observer_module_info`:
/// `(is_observer, Vec<(student_id, student_name)>)`.
pub async fn observer_module_students(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<(bool, Vec<(i64, String)>), sqlx::Error> {
    let obs_rows: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, associated_user_id
         FROM public.enrollments
         WHERE course_id = $1
           AND user_id = $2
           AND type = 'ObserverEnrollment'
           AND workflow_state IN ('active', 'invited', 'creation_pending')
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    if obs_rows.is_empty() {
        return Ok((false, vec![]));
    }
    let assoc_ids: Vec<i64> = obs_rows.iter().filter_map(|(_, aid)| *aid).collect();
    if assoc_ids.is_empty() {
        return Ok((true, vec![]));
    }
    let valid_students: Vec<(i64, String)> = sqlx::query_as(
        "SELECT u.id, COALESCE(u.name, '')
         FROM public.users u
         WHERE u.id = ANY($1)
           AND EXISTS (
             SELECT 1 FROM public.enrollments e
             WHERE e.course_id = $2
               AND e.user_id = u.id
               AND e.workflow_state IN ('active', 'completed')
           )",
    )
    .bind(&assoc_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let valid_map: std::collections::HashMap<i64, String> = valid_students.into_iter().collect();
    let mut out = Vec::new();
    for (_, aid) in obs_rows {
        if let Some(uid) = aid {
            if let Some(name) = valid_map.get(&uid) {
                out.push((uid, name.clone()));
            }
        }
    }
    Ok((true, out))
}

/// Returns student user IDs visible to a non-grader on `context_modules#progressions` HTML:
/// observed students + self if student in course, filtered to active/invited/completed students.
pub async fn progressions_visible_student_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut candidate_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT associated_user_id
         FROM public.enrollments
         WHERE course_id = $1
           AND user_id = $2
           AND type = 'ObserverEnrollment'
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    // `user_is_student?` leaves out the test student (no `include_fake_student`)
    let is_student: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM public.enrollments
           WHERE course_id = $1
             AND user_id = $2
             AND type = 'StudentEnrollment'
             AND workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    if is_student {
        candidate_ids.push(user_id);
    }
    if candidate_ids.is_empty() {
        return Ok(vec![]);
    }

    sqlx::query_scalar(
        "SELECT DISTINCT u.id
         FROM public.users u
         JOIN public.enrollments e ON e.user_id = u.id
         WHERE e.course_id = $1
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state IN ('active', 'invited', 'completed')
           AND u.workflow_state <> 'deleted'
           AND u.id = ANY($2)
         ORDER BY u.id ASC",
    )
    .bind(course_id)
    .bind(&candidate_ids)
    .fetch_all(pool)
    .await
}

/// Returns whether a user has been a teacher in the course (`Course#user_has_been_teacher?`).
pub async fn user_has_been_teacher(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM public.enrollments
           WHERE course_id = $1
             AND user_id = $2
             AND type = 'TeacherEnrollment'
             AND workflow_state IN ('active', 'completed', 'inactive')
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Returns whether a course has any `web_zip` epub exports visible to the user,
/// or the latest `created_at` of one.
pub async fn last_web_zip_export_created_at(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT created_at FROM public.epub_exports
         WHERE course_id = $1
           AND user_id = $2
           AND type = 'web_zip'
           AND workflow_state <> 'deleted'
         ORDER BY created_at DESC, id DESC
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Returns `(id, title)` of non-deleted wiki pages for `select_content_dialog`.
pub async fn dialog_wiki_pages(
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

/// Returns `(id, name, parent_folder_id)` of active folders for `select_content_dialog`.
pub async fn dialog_folders(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, ''), parent_folder_id
         FROM public.folders
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY name, id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Returns `(id, title, kind)` of classic quizzes + LTI quiz assignments for `combined_active_quizzes`.
pub async fn dialog_combined_active_quizzes(
    pool: &PgPool,
    course_id: i64,
) -> Result<(Vec<(i64, String, &'static str)>, bool), sqlx::Error> {
    let classic: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, COALESCE(title, '')
         FROM public.quizzes
         WHERE context_type = 'Course'
           AND context_id = $1
           AND workflow_state <> 'deleted'
         ORDER BY LOWER(COALESCE(title, '')), id
         LIMIT 400",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let lti: Vec<(i64, String)> = sqlx::query_as(
        "SELECT a.id, COALESCE(a.title, '')
         FROM public.assignments a
         WHERE a.context_type = 'Course'
           AND a.context_id = $1
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'duplicating', 'failed_to_duplicate', 'migrating', 'failed_to_migrate')
           AND a.submission_types = 'external_tool'
           AND EXISTS (
             SELECT 1 FROM public.content_tags ct
             JOIN public.context_external_tools cet ON cet.id = ct.content_id
             WHERE ct.context_type = 'Assignment'
               AND ct.context_id = a.id
               AND ct.content_type = 'ContextExternalTool'
               AND ct.workflow_state <> 'deleted'
               AND cet.tool_id = 'Quizzes 2'
           )
         ORDER BY LOWER(COALESCE(a.title, '')), a.id
         LIMIT 400",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let has_both = !classic.is_empty() && !lti.is_empty();
    let mut combined: Vec<(i64, String, &'static str)> = Vec::with_capacity(classic.len() + lti.len());
    for (id, title) in classic {
        combined.push((id, title, "quiz"));
    }
    for (id, title) in lti {
        combined.push((id, title, "assignment"));
    }
    combined.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then_with(|| a.0.cmp(&b.0)));
    combined.truncate(400);
    Ok((combined, has_both))
}

/// Returns `(id, name)` of active assignment groups ordered by name.
pub async fn dialog_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '')
         FROM public.assignment_groups
         WHERE context_type = 'Course'
           AND context_id = $1
           AND workflow_state = 'available'
         ORDER BY LOWER(COALESCE(name, '')), id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Returns `(id, title, assignment_group_id)` of active non-submittable non-quiz-lti assignments.
pub async fn dialog_assignments(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, COALESCE(a.title, ''), a.assignment_group_id
         FROM public.assignments a
         WHERE a.context_type = 'Course'
           AND a.context_id = $1
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'duplicating', 'failed_to_duplicate', 'migrating', 'failed_to_migrate')
           AND a.assignment_group_id IS NOT NULL
           AND a.parent_assignment_id IS NULL
           AND COALESCE(a.submission_types, '') NOT IN ('online_quiz', 'discussion_topic')
           AND NOT (
             a.submission_types = 'external_tool'
             AND EXISTS (
               SELECT 1 FROM public.content_tags ct
               JOIN public.context_external_tools cet ON cet.id = ct.content_id
               WHERE ct.context_type = 'Assignment'
                 AND ct.context_id = a.id
                 AND ct.content_type = 'ContextExternalTool'
                 AND ct.workflow_state <> 'deleted'
                 AND cet.tool_id = 'Quizzes 2'
             )
           )
         ORDER BY LOWER(COALESCE(a.title, '')), a.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Returns `(id, title)` of active non-announcement discussion topics.
pub async fn dialog_discussions(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(title, '')
         FROM public.discussion_topics
         WHERE context_type = 'Course'
           AND context_id = $1
           AND workflow_state <> 'deleted'
           AND type IS NULL
         ORDER BY LOWER(COALESCE(title, '')), id
         LIMIT 200",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Returns `(assignment_id, has_external_tool_tag)` for checking `Assignment#can_duplicate?`.
pub async fn assignment_ids_with_external_tool_tag(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT context_id
         FROM public.content_tags
         WHERE context_type = 'Assignment'
           AND context_id = ANY($1)
           AND workflow_state <> 'deleted'",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Sub-assignment row for discussion checkpoints and peer review sub-assignments.
#[derive(Clone, Debug, FromRow)]
pub struct SubAssignmentRow {
    pub id: i64,
    pub parent_assignment_id: i64,
    pub kind: Option<String>,
    pub sub_assignment_tag: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub workflow_state: String,
}

pub async fn sub_assignments_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<SubAssignmentRow>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, parent_assignment_id, \"type\" AS kind, sub_assignment_tag, due_at,
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides,
                workflow_state
         FROM public.assignments
         WHERE parent_assignment_id = ANY($1)
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// Returns `(assignment_id, workflow_state, submission_type)` for a student's submissions on sub-assignments.
pub async fn student_submissions_for_assignments(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, String, Option<String>)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_id, workflow_state, submission_type
         FROM public.submissions
         WHERE user_id = $1
           AND assignment_id = ANY($2)",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Returns whether a course has any active assignment overrides for the given assignment IDs.
pub async fn assignment_ids_with_active_overrides(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_id
         FROM public.assignment_overrides
         WHERE assignment_id = ANY($1)
           AND workflow_state = 'active'",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Returns `(attachment_id, folder_locked, folder_hidden)` for checking attachment folder lock state.
#[derive(Clone, Debug, FromRow)]
pub struct FolderStateRow {
    pub id: i64,
    pub locked: Option<bool>,
    pub hidden: Option<bool>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

pub async fn folders_by_ids(
    pool: &PgPool,
    folder_ids: &[i64],
) -> Result<Vec<FolderStateRow>, sqlx::Error> {
    if folder_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "WITH RECURSIVE tree AS (
           SELECT id AS leaf_id, id, parent_folder_id, locked, workflow_state, unlock_at, lock_at
           FROM public.folders
           WHERE id = ANY($1)
           UNION ALL
           SELECT t.leaf_id, f.id, f.parent_folder_id, f.locked, f.workflow_state, f.unlock_at, f.lock_at
           FROM tree t
           JOIN public.folders f ON f.id = t.parent_folder_id
         )
         SELECT
           leaf_id AS id,
           bool_or(COALESCE(locked, false)) AS locked,
           bool_or(workflow_state = 'hidden') AS hidden,
           MIN(unlock_at) FILTER (WHERE id = leaf_id) AS unlock_at,
           MIN(lock_at) FILTER (WHERE id = leaf_id) AS lock_at
         FROM tree
         GROUP BY leaf_id",
    )
    .bind(folder_ids)
    .fetch_all(pool)
    .await
}

/// Returns whether a user has the boolean preference set in `users.preferences`.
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

/// Returns whether a course has any `context_module_id`-based or item-based conditional release
/// assignment set actions for a student.
pub async fn student_assignment_set_action_set_ids(
    pool: &PgPool,
    user_id: i64,
    set_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if set_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_set_id
         FROM public.conditional_release_assignment_set_actions
         WHERE student_id = $1
           AND assignment_set_id = ANY($2)",
    )
    .bind(user_id)
    .bind(set_ids)
    .fetch_all(pool)
    .await
}
