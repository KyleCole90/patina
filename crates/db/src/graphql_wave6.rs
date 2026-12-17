//! Postgres queries for Wave 6 GraphQL operations (`ops_wave6.rs`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// 1. GetRecentGrades (`User#recent_feedback` / `submissions_for_course_ids`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct RecentGradeRow {
    pub submission_id: i64,
    pub assignment_id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub excused: bool,
    pub submitted_at: Option<NaiveDateTime>,
    pub graded_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub last_comment_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub posted_at: Option<NaiveDateTime>,
    pub assignment_name: Option<String>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub submission_types: Option<String>,
    pub has_sub_assignments: bool,
    pub assignment_kind: Option<String>,
    pub parent_assignment_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub quiz_title: Option<String>,
    pub discussion_id: Option<i64>,
    pub discussion_title: Option<String>,
    pub course_name: Option<String>,
    pub course_code: Option<String>,
    pub course_account_id: i64,
}

const RECENT_GRADE_SELECT: &str = "
    SELECT s.id AS submission_id,
           s.assignment_id,
           s.course_id,
           s.user_id,
           s.score,
           s.grade,
           COALESCE(s.excused, FALSE) AS excused,
           s.submitted_at,
           s.graded_at,
           s.created_at,
           s.last_comment_at,
           s.workflow_state,
           s.posted_at,
           a.title AS assignment_name,
           a.points_possible,
           a.grading_type,
           a.submission_types,
           COALESCE(a.has_sub_assignments, FALSE) AS has_sub_assignments,
           a.type AS assignment_kind,
           a.parent_assignment_id,
           q.id AS quiz_id,
           q.title AS quiz_title,
           dt.id AS discussion_id,
           dt.title AS discussion_title,
           c.name AS course_name,
           c.course_code,
           c.account_id AS course_account_id
    FROM public.submissions s
    INNER JOIN public.assignments a ON a.id = s.assignment_id
    INNER JOIN public.courses c ON c.id = s.course_id
    LEFT JOIN LATERAL (
        SELECT qz.id, qz.title
        FROM public.quizzes qz
        WHERE qz.assignment_id = a.id
        ORDER BY qz.id ASC
        LIMIT 1
    ) q ON TRUE
    LEFT JOIN LATERAL (
        SELECT d.id, d.title
        FROM public.discussion_topics d
        WHERE d.assignment_id = a.id AND d.root_topic_id IS NULL
        ORDER BY d.created_at ASC
        LIMIT 1
    ) dt ON TRUE
";

/// First branch of `User#submissions_for_course_ids`: posted submissions with score.
pub async fn recent_graded_submissions(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    start_at: NaiveDateTime,
    limit: i64,
) -> Result<Vec<RecentGradeRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "{RECENT_GRADE_SELECT}
         WHERE s.user_id = $1
           AND s.course_id = ANY($2)
           AND s.workflow_state <> 'deleted'
           AND s.posted_at IS NOT NULL
           AND GREATEST(s.submitted_at, s.created_at) > $3
           AND s.score IS NOT NULL
           AND a.workflow_state = 'published'
         ORDER BY s.created_at DESC
         LIMIT $4"
    );
    sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(start_at)
        .bind(limit)
        .fetch_all(pool)
        .await
}

/// Second branch of `User#submissions_for_course_ids`: active submissions with recent comments.
pub async fn recent_commented_submissions(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    start_at: NaiveDateTime,
    limit: i64,
) -> Result<Vec<RecentGradeRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "{RECENT_GRADE_SELECT}
         INNER JOIN public.post_policies pp ON pp.assignment_id = a.id
         WHERE s.user_id = $1
           AND s.course_id = ANY($2)
           AND s.workflow_state <> 'deleted'
           AND (s.posted_at IS NOT NULL OR pp.post_manually = FALSE)
           AND a.workflow_state = 'published'
           AND s.last_comment_at > $3
         ORDER BY s.last_comment_at ASC
         LIMIT $4"
    );
    sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(start_at)
        .bind(limit)
        .fetch_all(pool)
        .await
}

// ============================================================================
// 2. GetUserGroups (`User#visible_groups`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserVisibleGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
}

/// User's active (`accepted`) group memberships where the group is `available`.
pub async fn user_current_groups(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<UserVisibleGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.name, g.context_type, g.context_id
         FROM public.groups g
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE gm.user_id = $1
           AND gm.workflow_state = 'accepted'
           AND g.workflow_state = 'available'
           AND COALESCE(g.non_collaborative, FALSE) = FALSE
         ORDER BY g.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Course IDs where user has a non-deleted, non-inactive, non-completed enrollment
/// and either admin enrollment or available course (matches `User#filter_visible_groups_for_user`).
pub async fn user_visible_group_course_ids(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.course_id = ANY($2)
           AND e.workflow_state IN ('active', 'invited', 'creation_pending')
           AND c.workflow_state <> 'deleted'
           AND (
             c.workflow_state = 'available'
             OR e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
           )",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 3. ExternalTools (`ExternalToolsConnectionInterface`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ExternalToolRow {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub settings: Option<String>,
}

/// Context external tools for a course and its account chain matching a placement.
pub async fn context_external_tools_for_course_and_accounts(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
    placement: &str,
) -> Result<Vec<ExternalToolRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.name, t.description, t.settings
         FROM public.context_external_tools t
         WHERE t.workflow_state NOT IN ('deleted', 'disabled')
           AND (
             (t.context_type = 'Course' AND t.context_id = $1)
             OR (t.context_type = 'Account' AND t.context_id = ANY($2))
           )
           AND EXISTS (
             SELECT 1
             FROM public.context_external_tool_placements p
             WHERE p.context_external_tool_id = t.id
               AND p.placement_type = $3
           )
         ORDER BY LOWER(t.name) ASC, t.id ASC",
    )
    .bind(course_id)
    .bind(account_ids)
    .bind(placement)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 4. GetUserEnrollments (`UserCourseEnrollmentLoader`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserEnrollmentCourseRow {
    pub enrollment_id: i64,
    pub enrollment_type: String,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub term_id: Option<i64>,
    pub term_name: Option<String>,
}

/// `Enrollment.joins(:course).current.active_by_date.excluding_pending.order("courses.name", "courses.id")`
pub async fn user_current_enrollments_ordered(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<UserEnrollmentCourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id,
                e.type AS enrollment_type,
                c.id AS course_id,
                c.name AS course_name,
                et.id AS term_id,
                et.name AS term_name
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id
         LEFT JOIN public.enrollment_terms et ON et.id = c.enrollment_term_id
         WHERE e.user_id = $1
           AND e.workflow_state = 'active'
           AND c.workflow_state = 'available'
           AND COALESCE(es.state, 'active') = 'active'
           AND COALESCE(es.restricted_access, FALSE) = FALSE
         ORDER BY c.name ASC NULLS LAST, c.id ASC, e.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 5. Custom Grade Statuses (`UpsertCustomGradeStatus` / `DeleteCustomGradeStatus`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CustomGradeStatusRow {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub icon: Option<String>,
    pub root_account_id: i64,
    pub workflow_state: String,
}

pub async fn active_custom_grade_statuses_for_root(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<CustomGradeStatusRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, color, icon, root_account_id, workflow_state
         FROM public.custom_grade_statuses
         WHERE root_account_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

pub async fn find_active_custom_grade_status(
    pool: &PgPool,
    id: i64,
) -> Result<Option<CustomGradeStatusRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, color, icon, root_account_id, workflow_state
         FROM public.custom_grade_statuses
         WHERE id = $1 AND workflow_state = 'active'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_custom_grade_status_opt(
    pool: &PgPool,
    root_account_id: i64,
    created_by_id: i64,
    name: &str,
    color: &str,
    icon: Option<&str>,
    now: NaiveDateTime,
) -> Result<CustomGradeStatusRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let mut __res: CustomGradeStatusRow = {
    sqlx::query_as(
        "INSERT INTO custom_grade_statuses
            (root_account_id, created_by_id, name, color, icon, workflow_state,
             applies_to_submissions, applies_to_final_grade, allow_final_grade_value,
             created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, 'active', TRUE, TRUE, TRUE, $6, $6)
         RETURNING id, name, color, icon, root_account_id, workflow_state",
    )
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(created_by_id)?)
    .bind(name)
    .bind(color)
    .bind(icon)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_custom_grade_status(
    pool: &PgPool,
    root_account_id: i64,
    created_by_id: i64,
    name: &str,
    color: &str,
    icon: &str,
    now: NaiveDateTime,
) -> Result<CustomGradeStatusRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let mut __res: CustomGradeStatusRow = {
    sqlx::query_as(
        "INSERT INTO custom_grade_statuses
            (root_account_id, created_by_id, name, color, icon, workflow_state,
             applies_to_submissions, applies_to_final_grade, allow_final_grade_value,
             created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, 'active', TRUE, TRUE, TRUE, $6, $6)
         RETURNING id, name, color, icon, root_account_id, workflow_state",
    )
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(created_by_id)?)
    .bind(name)
    .bind(color)
    .bind(icon)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_custom_grade_status(
    pool: &PgPool,
    id: i64,
    name: &str,
    color: &str,
    now: NaiveDateTime,
) -> Result<CustomGradeStatusRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: CustomGradeStatusRow = {
    sqlx::query_as(
        "UPDATE custom_grade_statuses
         SET name = $2, color = $3, updated_at = $4
         WHERE id = $1
         RETURNING id, name, color, icon, root_account_id, workflow_state",
    )
    .bind(scope.stored(id)?)
    .bind(name)
    .bind(color)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_custom_grade_status(
    pool: &PgPool,
    id: i64,
    deleted_by_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE submissions SET custom_grade_status_id = NULL WHERE custom_grade_status_id = $1",
    )
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE scores SET custom_grade_status_id = NULL WHERE custom_grade_status_id = $1",
    )
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE custom_grade_statuses
         SET workflow_state = 'deleted', deleted_by_id = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(scope.stored(deleted_by_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

// ============================================================================
// 6. Comment Bank Items (`Create/Update/DeleteCommentBankItem`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CommentBankItemRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub comment: String,
    pub workflow_state: String,
}

pub async fn insert_comment_bank_item(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    user_id: i64,
    comment: &str,
    now: NaiveDateTime,
) -> Result<CommentBankItemRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let mut __res: CommentBankItemRow = {
    sqlx::query_as(
        "INSERT INTO comment_bank_items
            (course_id, root_account_id, user_id, comment, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'active', $5, $5)
         RETURNING id, course_id, user_id, comment, workflow_state",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(user_id)?)
    .bind(comment)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_active_comment_bank_item(
    pool: &PgPool,
    id: i64,
) -> Result<Option<CommentBankItemRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, user_id, comment, workflow_state
         FROM public.comment_bank_items
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn update_comment_bank_item(
    pool: &PgPool,
    id: i64,
    comment: &str,
    now: NaiveDateTime,
) -> Result<CommentBankItemRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: CommentBankItemRow = {
    sqlx::query_as(
        "UPDATE comment_bank_items
         SET comment = $2, updated_at = $3
         WHERE id = $1
         RETURNING id, course_id, user_id, comment, workflow_state",
    )
    .bind(scope.stored(id)?)
    .bind(comment)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_comment_bank_item(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE comment_bank_items
         SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// 7. SetAssignmentPostPolicy
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentPostPolicyRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub root_account_id: i64,
    pub anonymous_grading: bool,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub workflow_state: String,
}

pub async fn find_assignment_for_post_policy(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<AssignmentPostPolicyRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.context_id, a.context_type,
                COALESCE(a.root_account_id, c.root_account_id) AS root_account_id,
                COALESCE(a.anonymous_grading, FALSE) AS anonymous_grading,
                COALESCE(a.moderated_grading, FALSE) AS moderated_grading,
                a.grades_published_at,
                a.workflow_state
         FROM public.assignments a
         INNER JOIN public.courses c ON c.id = a.context_id AND a.context_type = 'Course'
         WHERE a.id = $1
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'failed_to_migrate')",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn upsert_assignment_post_policy(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    root_account_id: i64,
    post_manually: bool,
    now: NaiveDateTime,
) -> Result<(i64, bool), sqlx::Error> {
    let (id, pm, touched): (i64, bool, bool) = { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query_as(
        "INSERT INTO post_policies
            (course_id, assignment_id, root_account_id, post_manually, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         ON CONFLICT (course_id, assignment_id)
         DO UPDATE SET post_manually = EXCLUDED.post_manually,
            -- `update(post_manually:)` doesn't save an unchanged record
            updated_at = CASE WHEN post_policies.post_manually IS DISTINCT FROM EXCLUDED.post_manually
                              THEN EXCLUDED.updated_at ELSE post_policies.updated_at END
         RETURNING id, post_manually, (xmax = 0 OR updated_at = $5) AS touched",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(post_manually)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    if touched {
        // `PostPolicy`: `belongs_to :assignment, touch: true`
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = $1")
            .bind(scope.stored(assignment_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    Ok((id, pm))
}

pub async fn post_policy_has_scheduled_post(
    pool: &PgPool,
    post_policy_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.scheduled_posts WHERE post_policy_id = $1 LIMIT 1",
    )
    .bind(post_policy_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

/// `post_manually` of the assignment's post policy before the mutation, so
/// the caller can run `PostPolicy#remove_scheduled_post` (after_update when
/// `post_manually` changes to false).
pub async fn assignment_post_policy_manual(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT post_manually FROM public.post_policies
         WHERE course_id = $1 AND assignment_id = $2",
    )
    .bind(course_id)
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ScheduledPostRow {
    pub id: i64,
    pub post_comments_at: NaiveDateTime,
    pub post_grades_at: NaiveDateTime,
}

pub async fn scheduled_post_for_policy(
    pool: &PgPool,
    post_policy_id: i64,
) -> Result<Option<ScheduledPostRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, post_comments_at, post_grades_at
         FROM public.scheduled_posts WHERE post_policy_id = $1",
    )
    .bind(post_policy_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_scheduled_post(
    pool: &PgPool,
    assignment_id: i64,
    post_policy_id: i64,
    root_account_id: i64,
    post_comments_at: NaiveDateTime,
    post_grades_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    sqlx::query(
        "INSERT INTO scheduled_posts
            (post_comments_at, post_grades_at, root_account_id, post_policy_id,
             assignment_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $6)",
    )
    .bind(post_comments_at)
    .bind(post_grades_at)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(post_policy_id)?)
    .bind(scope.stored(assignment_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `ScheduledPost#save!` on a changed record: `reset_ran_at_timestamps`
/// clears the ran_at of each changed time.
pub async fn update_scheduled_post(
    pool: &PgPool,
    id: i64,
    post_comments_at: NaiveDateTime,
    post_grades_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE scheduled_posts SET
            post_comments_ran_at = CASE WHEN post_comments_at IS DISTINCT FROM $2
                                        THEN NULL ELSE post_comments_ran_at END,
            post_grades_ran_at = CASE WHEN post_grades_at IS DISTINCT FROM $3
                                      THEN NULL ELSE post_grades_ran_at END,
            post_comments_at = $2, post_grades_at = $3, updated_at = $4
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(post_comments_at)
    .bind(post_grades_at)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn delete_scheduled_post(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("DELETE FROM scheduled_posts WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// 8. UpdateRubricArchivedState
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct RubricArchiveRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
}

pub async fn find_rubric_for_archive(
    pool: &PgPool,
    rubric_id: i64,
) -> Result<Option<RubricArchiveRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, workflow_state
         FROM public.rubrics
         WHERE id = $1",
    )
    .bind(rubric_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_rubric_workflow_state(
    pool: &PgPool,
    rubric_id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<RubricArchiveRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, rubric_id).await?;
    let mut __res: RubricArchiveRow = {
    sqlx::query_as(
        "UPDATE rubrics
         SET workflow_state = $2, updated_at = $3
         WHERE id = $1
         RETURNING id, context_type, context_id, workflow_state",
    )
    .bind(scope.stored(rubric_id)?)
    .bind(workflow_state)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// 9. ObserversForStudents (`Course#enrollments` observer lookup)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ObserverEnrollmentRow {
    pub enrollment_id: i64,
    pub enrollment_type: String,
    pub associated_user_id: i64,
    pub observer_user_id: i64,
    pub observer_name: Option<String>,
    pub observer_sortable_name: Option<String>,
}

/// `course.apply_enrollment_visibility(course.all_enrollments, viewer).active`
/// (not deleted), `ObserverEnrollment`s, `associated_user_ids` when given
/// (a present list), only `sections` when the viewer's visibility is
/// limited to them.
pub async fn active_observers_for_students(
    pool: &PgPool,
    course_id: i64,
    student_ids: Option<&[i64]>,
    sections: Option<&[i64]>,
) -> Result<Vec<ObserverEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id,
                e.type AS enrollment_type,
                e.associated_user_id,
                u.id AS observer_user_id,
                u.name AS observer_name,
                u.sortable_name AS observer_sortable_name
         FROM public.enrollments e
         INNER JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1
           AND e.type = 'ObserverEnrollment'
           AND e.workflow_state <> 'deleted'
           AND ($2::bigint[] IS NULL OR e.associated_user_id = ANY($2))
           AND ($3::bigint[] IS NULL OR e.course_section_id = ANY($3))
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .bind(student_ids)
    .bind(sections)
    .fetch_all(pool)
    .await
}

// ============================================================================
// 10. AcceptEnrollmentInvitation / RejectEnrollmentInvitation
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentInviteRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub enrollment_type: String,
    pub workflow_state: String,
}

pub async fn find_enrollment_by_uuid(
    pool: &PgPool,
    uuid: &str,
) -> Result<Option<EnrollmentInviteRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_id, c.name AS course_name,
                e.type AS enrollment_type, e.workflow_state
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         WHERE e.uuid = $1
         ORDER BY e.id ASC
         LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

pub async fn update_enrollment_workflow_state(
    pool: &PgPool,
    enrollment_id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, enrollment_id).await?;
    sqlx::query(
        "UPDATE enrollments
         SET workflow_state = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(scope.stored(enrollment_id)?)
    .bind(workflow_state)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// 11. SetOverrideScore / SetOverrideStatusMutation
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct OverrideEnrollmentRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub enrollment_type: String,
    pub workflow_state: String,
}

pub async fn find_active_enrollment_for_override(
    pool: &PgPool,
    enrollment_id: i64,
) -> Result<Option<OverrideEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, user_id, type AS enrollment_type, workflow_state
         FROM public.enrollments
         WHERE id = $1 AND workflow_state = 'active'",
    )
    .bind(enrollment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_enrollment_any_for_override(
    pool: &PgPool,
    enrollment_id: i64,
) -> Result<Option<OverrideEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, user_id, type AS enrollment_type, workflow_state
         FROM public.enrollments
         WHERE id = $1",
    )
    .bind(enrollment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_student_enrollments_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id
         FROM public.enrollments
         WHERE course_id = $1
           AND user_id = $2
           AND type = 'StudentEnrollment'
           AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoreOverrideRow {
    pub id: i64,
    pub enrollment_id: i64,
    pub override_score: Option<f64>,
    pub custom_grade_status_id: Option<i64>,
}

pub async fn find_score_for_override(
    pool: &PgPool,
    enrollment_id: i64,
    grading_period_id: Option<i64>,
    root_account_id: Option<i64>,
) -> Result<Option<ScoreOverrideRow>, sqlx::Error> {
    if let Some(gp_id) = grading_period_id {
        if let Some(ra_id) = root_account_id {
            sqlx::query_as(
                "SELECT id, enrollment_id, override_score::float8, custom_grade_status_id
                 FROM public.scores
                 WHERE enrollment_id = $1
                   AND assignment_group_id IS NULL
                   AND course_score = FALSE
                   AND grading_period_id = $2
                   AND root_account_id = $3
                   AND workflow_state <> 'deleted'
                 LIMIT 1",
            )
            .bind(enrollment_id)
            .bind(gp_id)
            .bind(ra_id)
            .fetch_optional(pool)
            .await
        } else {
            sqlx::query_as(
                "SELECT id, enrollment_id, override_score::float8, custom_grade_status_id
                 FROM public.scores
                 WHERE enrollment_id = $1
                   AND assignment_group_id IS NULL
                   AND course_score = FALSE
                   AND grading_period_id = $2
                   AND workflow_state <> 'deleted'
                 LIMIT 1",
            )
            .bind(enrollment_id)
            .bind(gp_id)
            .fetch_optional(pool)
            .await
        }
    } else if let Some(ra_id) = root_account_id {
        sqlx::query_as(
            "SELECT id, enrollment_id, override_score::float8, custom_grade_status_id
             FROM public.scores
             WHERE enrollment_id = $1
               AND assignment_group_id IS NULL
               AND course_score = TRUE
               AND grading_period_id IS NULL
               AND root_account_id = $2
               AND workflow_state <> 'deleted'
             LIMIT 1",
        )
        .bind(enrollment_id)
        .bind(ra_id)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, enrollment_id, override_score::float8, custom_grade_status_id
             FROM public.scores
             WHERE enrollment_id = $1
               AND assignment_group_id IS NULL
               AND course_score = TRUE
               AND grading_period_id IS NULL
               AND workflow_state <> 'deleted'
             LIMIT 1",
        )
        .bind(enrollment_id)
        .fetch_optional(pool)
        .await
    }
}

pub async fn update_score_override_score(
    pool: &PgPool,
    score_id: i64,
    override_score: Option<f64>,
    now: NaiveDateTime,
) -> Result<ScoreOverrideRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, score_id).await?;
    let mut __res: ScoreOverrideRow = {
    sqlx::query_as(
        "UPDATE scores
         SET override_score = $2, updated_at = $3
         WHERE id = $1
         RETURNING id, enrollment_id, override_score::float8, custom_grade_status_id",
    )
    .bind(scope.stored(score_id)?)
    .bind(override_score)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.enrollment_id = scope.returned(__res.enrollment_id)?;
    __res.custom_grade_status_id = scope.returned_opt(__res.custom_grade_status_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_score_custom_grade_status(
    pool: &PgPool,
    score_id: i64,
    custom_grade_status_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<ScoreOverrideRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, score_id).await?;
    let mut __res: ScoreOverrideRow = {
    sqlx::query_as(
        "UPDATE scores
         SET custom_grade_status_id = $2, updated_at = $3
         WHERE id = $1
         RETURNING id, enrollment_id, override_score::float8, custom_grade_status_id",
    )
    .bind(scope.stored(score_id)?)
    .bind(scope.stored_opt(custom_grade_status_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.enrollment_id = scope.returned(__res.enrollment_id)?;
    __res.custom_grade_status_id = scope.returned_opt(__res.custom_grade_status_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_active_custom_grade_status_in_root(
    pool: &PgPool,
    id: i64,
    root_account_id: i64,
) -> Result<Option<CustomGradeStatusRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, color, icon, root_account_id, workflow_state
         FROM public.custom_grade_statuses
         WHERE id = $1 AND root_account_id = $2 AND workflow_state = 'active'",
    )
    .bind(id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// 12. UpdateAnnouncementReadState helpers
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionTopicReadStateRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub assignment_id: Option<i64>,
    pub root_account_id: Option<i64>,
}

pub async fn find_discussion_topic_for_read_state(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Option<DiscussionTopicReadStateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, assignment_id, root_account_id
         FROM public.discussion_topics
         WHERE id = $1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// 13. CreateStudentSubmissionComment helpers
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionForCreateCommentRow {
    pub submission_id: i64,
    pub assignment_id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub root_account_id: i64,
    pub attempt: Option<i32>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub assignment_workflow_state: String,
    pub group_category_id: Option<i64>,
    pub moderated_grading: bool,
    pub anonymous_grading: bool,
    pub anonymous_peer_reviews: bool,
    pub grade_group_students_individually: bool,
    pub submission_workflow_state: String,
    pub score: Option<f64>,
    pub excused: bool,
    pub grade_matches_current_submission: Option<bool>,
    pub submission_type: Option<String>,
}

pub async fn find_submission_for_create_comment(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<SubmissionForCreateCommentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id AS submission_id,
                s.assignment_id,
                s.course_id,
                s.user_id,
                COALESCE(a.root_account_id, c.root_account_id) AS root_account_id,
                s.attempt,
                s.posted_at,
                s.posted_comments_at,
                a.workflow_state AS assignment_workflow_state,
                a.group_category_id,
                COALESCE(a.moderated_grading, FALSE) AS moderated_grading,
                COALESCE(a.anonymous_grading, FALSE) AS anonymous_grading,
                COALESCE(a.anonymous_peer_reviews, FALSE) AS anonymous_peer_reviews,
                COALESCE(a.grade_group_students_individually, FALSE) AS grade_group_students_individually,
                s.workflow_state AS submission_workflow_state,
                s.score,
                COALESCE(s.excused, FALSE) AS excused,
                s.grade_matches_current_submission,
                s.submission_type
         FROM public.submissions s
         INNER JOIN public.assignments a ON a.id = s.assignment_id
         INNER JOIN public.courses c ON c.id = s.course_id
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CommentAttachmentRow {
    pub id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub uuid: Option<String>,
}

pub async fn find_attachments_for_comment(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<CommentAttachmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, context_type, user_id, display_name, filename, content_type, uuid
         FROM public.attachments
         WHERE id = ANY($1) AND file_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn media_object_exists_by_media_id(
    pool: &PgPool,
    media_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.media_objects WHERE media_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(media_id)
    .fetch_one(pool)
    .await
}

pub async fn is_course_instructor(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
           AND workflow_state IN ('active', 'invited', 'creation_pending'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn group_member_submissions_for_comment(
    pool: &PgPool,
    assignment_id: i64,
    group_category_id: i64,
    student_id: i64,
) -> Result<Option<(i64, Vec<(i64, i64)>)>, sqlx::Error> {
    let group_id: Option<i64> = sqlx::query_scalar(
        "SELECT g.id FROM public.groups g
         JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE g.group_category_id = $1 AND g.workflow_state <> 'deleted'
           AND gm.user_id = $2 AND gm.workflow_state = 'accepted'
         ORDER BY g.id LIMIT 1",
    )
    .bind(group_category_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await?;
    let Some(gid) = group_id else {
        return Ok(None);
    };
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT s.id, s.user_id FROM public.submissions s
         JOIN public.group_memberships gm ON gm.user_id = s.user_id
         WHERE s.assignment_id = $1 AND s.workflow_state <> 'deleted'
           AND gm.group_id = $2 AND gm.workflow_state = 'accepted'
         ORDER BY s.id",
    )
    .bind(assignment_id)
    .bind(gid)
    .fetch_all(pool)
    .await?;
    Ok(Some((gid, rows)))
}

pub async fn post_submission_for_comment(
    pool: &PgPool,
    submission_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query("UPDATE submissions SET posted_at = $2, updated_at = $2 WHERE id = $1 AND posted_at IS NULL")
        .bind(scope.stored(submission_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE submission_comments SET hidden = FALSE, updated_at = $2 WHERE submission_id = $1 AND hidden = TRUE")
        .bind(scope.stored(submission_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn find_rubric_data_by_id(
    pool: &PgPool,
    rubric_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT data FROM public.rubrics WHERE id = $1")
            .bind(rubric_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(d,)| d))
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_student_submission_comment_ext(
    pool: &PgPool,
    submission_id: i64,
    course_id: i64,
    root_account_id: i64,
    author_id: i64,
    author_name: Option<&str>,
    comment: &str,
    attempt: Option<i32>,
    hidden: bool,
    anonymous: bool,
    assessment_request_id: Option<i64>,
    attachment_ids: &[i64],
    media_comment_id: Option<&str>,
    media_comment_type: Option<&str>,
    group_comment_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<(i64, NaiveDateTime), sqlx::Error> {
    let att_ids_str = attachment_ids
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let cached_att = if attachment_ids.is_empty() {
        "--- []\n".to_string()
    } else {
        crate::submission_comment_files::attributes_yaml(pool, attachment_ids)
            .await?
            .unwrap_or_else(|| "--- []\n".to_string())
    };
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let local_sub = scope.stored(submission_id)?;
    let local_author = scope.stored(author_id)?;
    let (id, updated_at): (i64, NaiveDateTime) = sqlx::query_as(
        "INSERT INTO submission_comments
            (submission_id, context_id, context_type, root_account_id,
             author_id, author_name, comment, attempt, hidden, draft,
             anonymous, assessment_request_id, attachment_ids, cached_attachments,
             media_comment_id, media_comment_type, group_comment_id,
             workflow_state, created_at, updated_at)
         VALUES ($1, $2, 'Course', $3, $4, $5, $6, $7, $8, FALSE,
                 $9, $10, $11, $12, $13, $14, $15, 'active', $16, $16)
         RETURNING id, updated_at",
    )
    .bind(local_sub)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(local_author)
    .bind(author_name)
    .bind(comment)
    .bind(attempt)
    .bind(hidden)
    .bind(anonymous)
    .bind(scope.stored_opt(assessment_request_id)?)
    .bind(&att_ids_str)
    .bind(&cached_att)
    .bind(media_comment_id)
    .bind(media_comment_type)
    .bind(group_comment_id)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    if hidden {
        sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
            .bind(local_sub)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    } else {
        sqlx::query(
            "UPDATE submissions
             SET updated_at = $2,
                 submission_comments_count = (
                     SELECT COUNT(*)::int
                     FROM submission_comments
                     WHERE submission_id = $1
                       AND draft = FALSE
                       AND hidden = FALSE
                       AND provisional_grade_id IS NULL
                 )
             WHERE id = $1",
        )
        .bind(local_sub)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }

    sqlx::query(
        "INSERT INTO viewed_submission_comments
            (user_id, submission_comment_id, viewed_at)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id, submission_comment_id) DO NOTHING",
    )
    .bind(local_author)
    .bind(id)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    let id = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok((id, updated_at))
}

/// `Submission#touch` (called in `Submission#add_comment` before `submission_comments.create!`).
pub async fn touch_submission(
    pool: &PgPool,
    submission_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(submission_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Candidate instructor user ids for `Course#instructors_in_charge_of(user_id)`
/// (filtered by active instructor enrollment and section visibility; caller
/// filters by `view_all_grades || manage_grades` via policy).
pub async fn instructor_candidates_for_student(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut section_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.course_section_id
         FROM public.enrollments e
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2
           AND e.course_section_id IS NOT NULL
           AND es.state = 'active'",
    )
    .bind(course_id)
    .bind(student_id)
    .fetch_all(pool)
    .await?;
    if section_ids.is_empty() {
        section_ids = sqlx::query_scalar(
            "SELECT DISTINCT e.course_section_id
             FROM public.enrollments e
             WHERE e.course_id = $1 AND e.user_id = $2
               AND e.course_section_id IS NOT NULL
               AND e.workflow_state IN ('completed', 'inactive')",
        )
        .bind(course_id)
        .bind(student_id)
        .fetch_all(pool)
        .await?;
    }
    if section_ids.is_empty() {
        sqlx::query_scalar(
            "SELECT DISTINCT e.user_id
             FROM public.enrollments e
             INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
             WHERE e.course_id = $1
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment')
               AND es.state = 'active'
             ORDER BY e.user_id ASC",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT e.user_id
             FROM public.enrollments e
             INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
             WHERE e.course_id = $1
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment')
               AND es.state = 'active'
               AND (e.limit_privileges_to_course_section IS NULL
                    OR e.limit_privileges_to_course_section <> TRUE
                    OR e.course_section_id = ANY($2))
             ORDER BY e.user_id ASC",
        )
        .bind(course_id)
        .bind(&section_ids)
        .fetch_all(pool)
        .await
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct CommentAuthorBriefRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

pub async fn find_comment_author_brief(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<CommentAuthorBriefRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, avatar_image_url, avatar_image_source, avatar_state
         FROM public.users
         WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewAssessmentRequestRow {
    pub id: i64,
    pub assessor_id: Option<i64>,
    pub workflow_state: String,
    pub peer_review_sub_assignment_id: Option<i64>,
    pub has_active_rubric_association: bool,
}

pub async fn submission_exists(pool: &PgPool, submission_id: i64) -> Result<bool, sqlx::Error> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM public.submissions WHERE id = $1 LIMIT 1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn find_peer_review_assessment_request(
    pool: &PgPool,
    reviewer_submission_id: i64,
    submission_id: i64,
) -> Result<Option<PeerReviewAssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id,
                ar.assessor_id,
                ar.workflow_state,
                ar.peer_review_sub_assignment_id,
                COALESCE(ra.workflow_state = 'active', FALSE) AS has_active_rubric_association
         FROM public.assessment_requests ar
         LEFT JOIN public.rubric_associations ra ON ra.id = ar.rubric_association_id
         WHERE ar.assessor_asset_type = 'Submission'
           AND ar.assessor_asset_id = $1
           AND ar.asset_type = 'Submission'
           AND ar.asset_id = $2
         ORDER BY ar.id ASC
         LIMIT 1",
    )
    .bind(reviewer_submission_id)
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

pub async fn complete_assessment_request(
    pool: &PgPool,
    ar_id: i64,
    assessor_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, ar_id).await?;
    let updated = sqlx::query(
        "UPDATE assessment_requests
         SET workflow_state = 'completed', updated_at = $2
         WHERE id = $1 AND workflow_state = 'assigned'",
    )
    .bind(scope.stored(ar_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?
    .rows_affected();

    if updated > 0 {
        if let Some(uid) = assessor_id {
            sqlx::query(
                "DELETE FROM ignores
                 WHERE asset_type = 'AssessmentRequest'
                   AND asset_id = $1
                   AND user_id = $2",
            )
            .bind(scope.stored(ar_id)?)
            .bind(uid)
            .execute(&mut *scope.tx)
            .await?;

            sqlx::query(
                "UPDATE planner_overrides
                 SET marked_complete = TRUE, updated_at = $3
                 WHERE plannable_type = 'AssessmentRequest'
                   AND plannable_id = $1
                   AND user_id = $2",
            )
            .bind(scope.stored(ar_id)?)
            .bind(uid)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }

    scope.tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_student_submission_comment(
    pool: &PgPool,
    submission_id: i64,
    course_id: i64,
    root_account_id: i64,
    author_id: i64,
    author_name: Option<&str>,
    comment: &str,
    attempt: Option<i32>,
    hidden: bool,
    anonymous: bool,
    assessment_request_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(i64, NaiveDateTime), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let local_sub = scope.stored(submission_id)?;
    let local_author = scope.stored(author_id)?;
    let (id, updated_at): (i64, NaiveDateTime) = sqlx::query_as(
        "INSERT INTO submission_comments
            (submission_id, context_id, context_type, root_account_id,
             author_id, author_name, comment, attempt, hidden, draft,
             anonymous, assessment_request_id, attachment_ids, cached_attachments, workflow_state,
             created_at, updated_at)
         VALUES ($1, $2, 'Course', $3, $4, $5, $6, $7, $8, FALSE,
                 $9, $10, '', E'--- []\n', 'active', $11, $11)
         RETURNING id, updated_at",
    )
    .bind(local_sub)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(local_author)
    .bind(author_name)
    .bind(comment)
    .bind(attempt)
    .bind(hidden)
    .bind(anonymous)
    .bind(scope.stored_opt(assessment_request_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    if hidden {
        sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
            .bind(local_sub)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    } else {
        // Matches `Submission#add_comment` (`touch`) + `SubmissionComment#update_submission`
        // (`after_commit`: count published, visible, non-provisional comments).
        sqlx::query(
            "UPDATE submissions
             SET updated_at = $2,
                 submission_comments_count = (
                     SELECT COUNT(*)::int
                     FROM submission_comments
                     WHERE submission_id = $1
                       AND draft = FALSE
                       AND hidden = FALSE
                       AND provisional_grade_id IS NULL
                 )
             WHERE id = $1",
        )
        .bind(local_sub)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }

    sqlx::query(
        "INSERT INTO viewed_submission_comments (user_id, submission_comment_id, viewed_at)
         VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(local_author)
    .bind(id)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    let id = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok((id, updated_at))
}

// ============================================================================
// 14. StudentContextCard helpers
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ContextCardSubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub excused: bool,
    pub posted_at: Option<NaiveDateTime>,
    pub assignment_id: i64,
    pub assignment_name: Option<String>,
    pub points_possible: Option<f64>,
}

pub async fn course_has_grading_standard(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let gs_id: Option<Option<i64>> = sqlx::query_scalar(
        "SELECT grading_standard_id FROM public.courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(gs_id.flatten().is_some())
}

pub async fn student_context_card_submissions(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
    limit: i64,
) -> Result<Vec<ContextCardSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.user_id, s.score::float8, s.grade,
                COALESCE(s.excused, FALSE) AS excused,
                s.posted_at,
                a.id AS assignment_id,
                a.title AS assignment_name,
                a.points_possible::float8
         FROM public.submissions s
         INNER JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.user_id = $2
           AND s.workflow_state IN ('submitted', 'pending_review', 'graded')
           AND a.context_type = 'Course'
           AND a.context_id = $1
           AND a.workflow_state = 'published'
           AND (a.type IS NULL OR a.type = 'Assignment')
         ORDER BY s.graded_at DESC NULLS LAST, s.id ASC
         LIMIT $3",
    )
    .bind(course_id)
    .bind(student_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextCardUserRow {
    pub id: i64,
    pub pronouns: Option<String>,
    pub short_name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

pub async fn find_context_card_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<ContextCardUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, pronouns, short_name, avatar_image_url, avatar_image_source, avatar_state
         FROM public.users
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextCardEnrollmentRow {
    pub id: i64,
    pub last_activity_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub section_name: Option<String>,
    pub current_score: Option<f64>,
    pub override_score: Option<f64>,
}

/// `Loaders::UserCourseEnrollmentLoader` with `course_ids: [course_id]` and
/// no other option: enrollments that aren't deleted, in courses that
/// aren't deleted, excluding pending (`enrollment_states`), with no
/// `ORDER BY`, as Rails issues it.
pub async fn student_context_card_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<ContextCardEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id,
                e.last_activity_at,
                e.workflow_state,
                cs.name AS section_name,
                sc.current_score::float8,
                sc.override_score::float8
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
         LEFT JOIN public.course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN public.scores sc
           ON sc.enrollment_id = e.id
          AND sc.course_score = TRUE
          AND sc.workflow_state <> 'deleted'
         WHERE e.workflow_state <> 'deleted'
           AND c.workflow_state <> 'deleted'
           AND e.course_id = $1
           AND es.state NOT IN ('pending_active', 'pending_invited', 'creation_pending')
           AND e.user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DifferentiationTagRow {
    pub group_id: i64,
    pub group_name: Option<String>,
    pub category_id: i64,
    pub category_name: Option<String>,
    pub category_group_count: i64,
    pub category_first_group_name: Option<String>,
}

pub async fn student_differentiation_tags(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<DifferentiationTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id AS group_id,
                g.name AS group_name,
                gc.id AS category_id,
                gc.name AS category_name,
                (SELECT COUNT(*) FROM public.groups g2 WHERE g2.group_category_id = gc.id) AS category_group_count,
                (SELECT g3.name FROM public.groups g3 WHERE g3.group_category_id = gc.id ORDER BY g3.id LIMIT 1) AS category_first_group_name
         FROM public.group_memberships gm
         INNER JOIN public.groups g ON g.id = gm.group_id
         INNER JOIN public.group_categories gc ON gc.id = g.group_category_id
         WHERE gm.user_id = $2
           AND gm.workflow_state <> 'deleted'
           AND g.workflow_state <> 'deleted'
           AND g.context_type = 'Course'
           AND g.context_id = $1
           AND g.non_collaborative = TRUE
         ORDER BY gm.id ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}
