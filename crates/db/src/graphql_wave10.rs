//! Postgres rows and write helpers for Wave 10 GraphQL operations
//! (`routes/graphql/ops_wave10.rs`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// Returns the subset of `section_ids` that exist in `course_sections`.
pub async fn existing_course_section_ids(
    pool: &PgPool,
    section_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar("SELECT id FROM course_sections WHERE id = ANY($1)")
        .bind(section_ids)
        .fetch_all(pool)
        .await
}

/// Returns active (non-deleted) `course_sections` IDs belonging to `course_id`
/// from `section_ids` (`course.active_course_sections.where(id: section_ids)`).
pub async fn active_course_section_ids_in(
    pool: &PgPool,
    course_id: i64,
    section_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT id FROM course_sections \
         WHERE course_id = $1 AND id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

/// Returns `(course_section_id, limit_privileges_to_course_section, type)` for
/// the user's non-deleted/rejected/inactive enrollments in `course_id`, matching
/// `Course#section_visibilities_for(user)` including active temporary enrollments.
pub async fn user_course_enrollment_sections(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, bool, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_section_id, COALESCE(limit_privileges_to_course_section, false), type
         FROM enrollments e
         WHERE course_id = $1 AND user_id = $2
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')
           AND (temporary_enrollment_source_user_id IS NULL OR EXISTS (
               SELECT 1 FROM enrollment_states es WHERE es.enrollment_id = e.id AND es.state = 'active'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Filters `candidate_user_ids` by `DiscussionTopic#users_with_section_visibility`
/// for a section-specific course topic/announcement.
pub async fn filter_users_with_section_visibility(
    pool: &PgPool,
    course_id: i64,
    section_ids: &[i64],
    candidate_user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if candidate_user_ids.is_empty() {
        return Ok(Vec::new());
    }
    // `context.enrollments.active_or_pending` in the sections, plus
    // `.instructor` (teachers and TAs of a live course) whose
    // `limit_privileges_to_course_section` is false (not NULL)
    let permitted: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e JOIN courses c ON c.id = e.course_id \
         WHERE e.course_id = $1 \
           AND e.user_id = ANY($2) \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND ( \
             e.course_section_id = ANY($3) \
             OR ( \
               e.type IN ('TeacherEnrollment', 'TaEnrollment') \
               AND e.limit_privileges_to_course_section = FALSE \
               AND (c.workflow_state IN ('created', 'claimed') \
                    OR (e.workflow_state = 'active' AND c.workflow_state = 'available')) \
             ) \
           ) \
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .bind(candidate_user_ids)
    .bind(section_ids)
    .fetch_all(pool)
    .await?;
    Ok(permitted)
}

pub struct CreateGqlTopicInput<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub user_id: i64,
    pub is_announcement: bool,
    pub title: &'a str,
    pub message: Option<&'a str>,
    pub workflow_state: &'a str,
    pub discussion_type: &'a str,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub todo_date: Option<NaiveDateTime>,
    pub attachment_id: Option<i64>,
    pub sync_attachment_locked: bool,
    pub podcast_enabled: bool,
    pub podcast_has_student_posts: bool,
    pub require_initial_post: bool,
    pub locked: bool,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub only_visible_to_overrides: bool,
    pub sort_order: &'a str,
    pub sort_order_locked: bool,
    pub expanded: bool,
    pub expanded_locked: bool,
    pub anonymous_state: Option<&'a str>,
    pub is_anonymous_author: bool,
    pub is_section_specific: bool,
    pub section_ids: &'a [i64],
    pub author_subscribed: bool,
    pub announcement_participant_ids: &'a [i64],
    /// a graded topic's new assignment (Rails sets `old_assignment_id` with it)
    pub assignment_id: Option<i64>,
    /// a group discussion's category (its sub-topics share it)
    pub group_category_id: Option<i64>,
    /// a group sub-topic's root topic
    pub root_topic_id: Option<i64>,
    /// `subtopics_refreshed_at ||= Jan 1 2000` when the topic has a group category
    pub subtopics_refreshed: bool,
    pub now: NaiveDateTime,
}

pub async fn insert_gql_discussion_topic(
    pool: &PgPool,
    inp: &CreateGqlTopicInput<'_>,
) -> Result<i64, sqlx::Error> {
    let context_code = format!(
        "{}_{}",
        if inp.context_type == "Course" {
            "course"
        } else {
            "group"
        },
        inp.context_id
    );
    let kind: Option<&str> = inp.is_announcement.then_some("Announcement");
    let mut scope = crate::shards::WriteScope::for_parent(pool, inp.context_id).await?;

    let position: Option<i32> = if inp.is_announcement {
        let max_pos: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position), 0)::integer FROM discussion_topics \
             WHERE context_type = $1 AND context_id = $2 AND type = 'Announcement'",
        )
        .bind(inp.context_type)
        .bind(scope.stored(inp.context_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
        Some(max_pos + 1)
    } else {
        None
    };

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO discussion_topics ( \
           title, message, context_id, context_type, context_code, type, user_id, \
           workflow_state, discussion_type, delayed_post_at, unlock_at, lock_at, \
           todo_date, posted_at, last_reply_at, attachment_id, podcast_enabled, \
           podcast_has_student_posts, require_initial_post, pinned, position, locked, \
           allow_rating, only_graders_can_rate, only_visible_to_overrides, \
           sort_by_rating, sort_order, sort_order_locked, expanded, expanded_locked, \
           anonymous_state, is_anonymous_author, is_section_specific, \
           reply_to_entry_required_count, root_account_id, created_at, updated_at, \
           assignment_id, old_assignment_id, group_category_id, root_topic_id, subtopics_refreshed_at \
         ) VALUES ( \
           $1, $2, $3, $4, $5, $6, $7, \
           $8, $9, $10, $10, $11, \
           $12, $13, NULL, $14, $15, \
           $16, $17, FALSE, $18, $19, \
           $20, $21, $22, \
           FALSE, $23, $24, $25, $26, \
           $27, $28, $29, \
           0, $30, $13, $13, \
           $31, $31, $32, $33, CASE WHEN $34 THEN TIMESTAMP '2000-01-01 00:00:00' END \
         ) RETURNING id",
    )
    .bind(inp.title)
    .bind(inp.message)
    .bind(scope.stored(inp.context_id)?)
    .bind(inp.context_type)
    .bind(&context_code)
    .bind(kind)
    .bind(scope.stored(inp.user_id)?)
    .bind(inp.workflow_state)
    .bind(inp.discussion_type)
    .bind(inp.delayed_post_at)
    .bind(inp.lock_at)
    .bind(inp.todo_date)
    .bind(inp.now)
    .bind(scope.stored_opt(inp.attachment_id)?)
    .bind(inp.podcast_enabled)
    .bind(inp.podcast_has_student_posts)
    .bind(inp.require_initial_post)
    .bind(position)
    .bind(inp.locked)
    .bind(inp.allow_rating)
    .bind(inp.only_graders_can_rate)
    .bind(inp.only_visible_to_overrides)
    .bind(inp.sort_order)
    .bind(inp.sort_order_locked)
    .bind(inp.expanded)
    .bind(inp.expanded_locked)
    .bind(inp.anonymous_state)
    .bind(inp.is_anonymous_author)
    .bind(inp.is_section_specific)
    .bind(scope.stored(inp.root_account_id)?)
    .bind(scope.stored_opt(inp.assignment_id)?)
    .bind(scope.stored_opt(inp.group_category_id)?)
    .bind(scope.stored_opt(inp.root_topic_id)?)
    .bind(inp.subtopics_refreshed)
    .fetch_one(&mut *scope.tx)
    .await?;

    if inp.is_section_specific {
        for &sid in inp.section_ids {
            sqlx::query(
                "INSERT INTO discussion_topic_section_visibilities \
                 (discussion_topic_id, course_section_id, workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, 'active', $3, $3)",
            )
            .bind(id)
            .bind(sid)
            .bind(inp.now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }

    // after_create :create_participant (author)
    sqlx::query(
        "INSERT INTO discussion_topic_participants \
         (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
          root_account_id, created_at, updated_at, sort_order, summary_enabled, \
          show_pinned_entries, has_unread_pinned_entry) \
         VALUES ($1, $2, 0, 'read', $3, $4, $5, $5, 'inherit', FALSE, TRUE, FALSE)",
    )
    .bind(id)
    .bind(scope.stored(inp.user_id)?)
    .bind(inp.author_subscribed)
    .bind(scope.stored(inp.root_account_id)?)
    .bind(inp.now)
    .execute(&mut *scope.tx)
    .await?;

    // Announcement#create_participants_for_course (bulk unread participants for other visible users)
    let others: Vec<i64> = inp
        .announcement_participant_ids
        .iter()
        .copied()
        .filter(|&uid| uid != inp.user_id)
        .collect();
    if !others.is_empty() {
        sqlx::query(
            "INSERT INTO discussion_topic_participants \
             (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
              root_account_id, created_at, updated_at, sort_order, summary_enabled, \
              show_pinned_entries, has_unread_pinned_entry) \
             SELECT $1, u.uid, 0, 'unread', FALSE, $2, $3, $3, 'inherit', FALSE, TRUE, FALSE \
             FROM UNNEST($4::bigint[]) AS u(uid) \
             ON CONFLICT (discussion_topic_id, user_id) DO NOTHING",
        )
        .bind(id)
        .bind(scope.stored(inp.root_account_id)?)
        .bind(inp.now)
        .bind(&others)
        .execute(&mut *scope.tx)
        .await?;
    }

    // after_create :create_materialized_view; the empty arrays read back as
    // the nil columns' `[]`, so the update leaves them NULL
    sqlx::query(
        "INSERT INTO discussion_topic_materialized_views \
         (discussion_topic_id, json_structure, generation_started_at, created_at, updated_at) \
         VALUES ($1, '[]', $2, $2, $2)",
    )
    .bind(id)
    .bind(inp.now)
    .execute(&mut *scope.tx)
    .await?;

    // after_save :sync_attachment_with_publish_state
    if let Some(att_id) = inp.attachment_id {
        sqlx::query(
            "UPDATE attachments SET locked = $1, updated_at = $2 \
             WHERE id = $3 AND file_state <> 'hidden'",
        )
        .bind(inp.sync_attachment_locked)
        .bind(inp.now)
        .bind(att_id)
        .execute(&mut *scope.tx)
        .await?;
    }

    // after_save :touch_context
    if inp.context_type == "Course" {
        sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
            .bind(inp.now)
            .bind(scope.stored(inp.context_id)?)
            .execute(&mut *scope.tx)
            .await?;
    } else if inp.context_type == "Group" {
        sqlx::query("UPDATE groups SET updated_at = $1 WHERE id = $2")
            .bind(inp.now)
            .bind(scope.stored(inp.context_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }

    let __res = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// Wave 11: GetEducatorCourses & Update/Delete/RestoreDiscussionEntry helpers
// ============================================================================

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct EducatorCourseRow {
    pub id: i64,
    pub name: String,
    pub course_code: Option<String>,
    pub sis_source_id: Option<String>,
    pub term_name: Option<String>,
}

/// Courses matching `User#cached_currentish_enrollments` (`current_and_invited`),
/// deduplicated by `course_id`.
pub async fn currentish_courses_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<EducatorCourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (c.id)
                c.id,
                COALESCE(c.name, '') AS name,
                c.course_code,
                c.sis_source_id,
                et.name AS term_name
         FROM enrollments e
         INNER JOIN courses c ON c.id = e.course_id
         LEFT JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         WHERE e.user_id = $1
           AND e.workflow_state IN ('active', 'invited')
           AND (
             (e.workflow_state = 'active' AND (
                 c.workflow_state = 'available'
                 OR (c.workflow_state IN ('created', 'claimed')
                     AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'StudentViewEnrollment'))
             ))
             OR
             (e.workflow_state = 'invited' AND (
                 c.workflow_state = 'available'
                 OR (c.workflow_state <> 'deleted'
                     AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'StudentViewEnrollment'))
             ))
           )
         ORDER BY c.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn count_pinned_entries_in_topic(
    pool: &PgPool,
    topic_id: i64,
) -> Result<i64, sqlx::Error> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND pin_type IS NOT NULL",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await?;
    Ok(n)
}

pub struct UpdateEntryInput<'a> {
    pub entry_id: i64,
    pub topic_id: i64,
    pub root_topic_id: Option<i64>,
    pub root_account_id: i64,
    pub editor_id: i64,
    pub old_message: Option<&'a str>,
    pub old_updated_at: NaiveDateTime,
    pub new_message: Option<&'a str>,
    pub message_changed: bool,
    pub new_attachment_id: Option<i64>,
    pub new_quoted_entry_id: Option<i64>,
    pub new_pin_type: Option<&'a str>,
    pub new_pinned_by_id: Option<i64>,
    pub touch_topic: bool,
    pub now: NaiveDateTime,
}

pub async fn update_discussion_entry(
    pool: &PgPool,
    inp: &UpdateEntryInput<'_>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, inp.root_account_id).await?;
    sqlx::query(
        "UPDATE discussion_entries
         SET message = $2,
             edited_at = CASE WHEN $3 THEN $9 ELSE edited_at END,
             attachment_id = $4,
             quoted_entry_id = $5,
             pin_type = $6,
             pinned_by_id = $7,
             editor_id = $8,
             updated_at = $9
         WHERE id = $1",
    )
    .bind(scope.stored(inp.entry_id)?)
    .bind(inp.new_message)
    .bind(inp.message_changed)
    .bind(scope.stored_opt(inp.new_attachment_id)?)
    .bind(scope.stored_opt(inp.new_quoted_entry_id)?)
    .bind(inp.new_pin_type)
    .bind(scope.stored_opt(inp.new_pinned_by_id)?)
    .bind(scope.stored(inp.editor_id)?)
    .bind(inp.now)
    .execute(&mut *scope.tx)
    .await?;

    if inp.message_changed {
        let max_ver: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(version) FROM discussion_entry_versions WHERE discussion_entry_id = $1",
        )
        .bind(scope.stored(inp.entry_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;

        let mut next_ver: i64 = max_ver.unwrap_or(0);
        if max_ver.is_none() {
            if let Some(old_m) = inp.old_message {
                next_ver = 1;
                sqlx::query(
                    "INSERT INTO discussion_entry_versions
                        (discussion_entry_id, user_id, root_account_id, version, message, created_at, updated_at)
                     VALUES ($1, $2, $3, 1, $4, $5, $5)",
                )
                .bind(scope.stored(inp.entry_id)?)
                .bind(scope.stored(inp.editor_id)?)
                .bind(scope.stored(inp.root_account_id)?)
                .bind(old_m)
                .bind(inp.old_updated_at)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
        next_ver += 1;
        sqlx::query(
            "INSERT INTO discussion_entry_versions
                (discussion_entry_id, user_id, root_account_id, version, message, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $6)",
        )
        .bind(scope.stored(inp.entry_id)?)
        .bind(scope.stored(inp.editor_id)?)
        .bind(scope.stored(inp.root_account_id)?)
        .bind(next_ver)
        .bind(inp.new_message)
        .bind(inp.now)
        .execute(&mut *scope.tx)
        .await?;
    }

    if inp.touch_topic {
        sqlx::query("UPDATE discussion_topics SET updated_at = $2 WHERE id = $1")
            .bind(scope.stored(inp.topic_id)?)
            .bind(inp.now)
            .execute(&mut *scope.tx)
            .await?;
        if let Some(rtid) = inp.root_topic_id {
            sqlx::query("UPDATE discussion_topics SET updated_at = $2 WHERE id = $1")
                .bind(rtid)
                .bind(inp.now)
                .execute(&mut *scope.tx)
                .await?;
        }
    }

    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_discussion_entry(
    pool: &PgPool,
    entry_id: i64,
    topic_id: i64,
    root_topic_id: Option<i64>,
    editor_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    sqlx::query(
        "UPDATE discussion_entries
         SET workflow_state = 'deleted', deleted_at = $2, editor_id = $3, updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(entry_id)?)
    .bind(now)
    .bind(scope.stored(editor_id)?)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE discussion_topic_participants dtp
         SET unread_entry_count = unread_entry_count - 1
         WHERE dtp.discussion_topic_id = $1
           AND NOT EXISTS (
               SELECT 1 FROM discussion_entry_participants dep
               WHERE dep.discussion_entry_id = $2
                 AND dep.user_id = dtp.user_id
                 AND dep.workflow_state = 'read'
           )",
    )
    .bind(scope.stored(topic_id)?)
    .bind(scope.stored(entry_id)?)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE discussion_topics SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(topic_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    if let Some(rtid) = root_topic_id {
        sqlx::query("UPDATE discussion_topics SET updated_at = $2 WHERE id = $1")
            .bind(rtid)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }

    scope.tx.commit().await?;
    Ok(())
}

pub async fn restore_deleted_discussion_entry(
    pool: &PgPool,
    entry_id: i64,
    topic_id: i64,
    root_topic_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    sqlx::query(
        "UPDATE discussion_entries
         SET workflow_state = 'active', deleted_at = NULL, updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(entry_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE discussion_topic_participants dtp
         SET unread_entry_count = unread_entry_count + 1
         WHERE dtp.discussion_topic_id = $1
           AND NOT EXISTS (
               SELECT 1 FROM discussion_entry_participants dep
               WHERE dep.discussion_entry_id = $2
                 AND dep.user_id = dtp.user_id
                 AND dep.workflow_state = 'read'
           )",
    )
    .bind(scope.stored(topic_id)?)
    .bind(scope.stored(entry_id)?)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE discussion_topics SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(topic_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    if let Some(rtid) = root_topic_id {
        sqlx::query("UPDATE discussion_topics SET updated_at = $2 WHERE id = $1")
            .bind(rtid)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }

    scope.tx.commit().await?;
    Ok(())
}

/// Active checkpoint sub-assignments `(id, sub_assignment_tag)` for a parent assignment.
pub async fn checkpoint_sub_assignments(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sub_assignment_tag FROM assignments \
         WHERE parent_assignment_id = $1 \
           AND workflow_state <> 'deleted' \
           AND sub_assignment_tag IS NOT NULL \
         ORDER BY id",
    )
    .bind(parent_assignment_id)
    .fetch_all(pool)
    .await
}

/// Active submission `(id, workflow_state, attachment_ids)` for `(assignment_id, user_id)`.
pub async fn find_submission_basic(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<(i64, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, attachment_ids FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 \
           AND workflow_state <> 'deleted' \
         ORDER BY id LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Remaining active entries `(created_at, has_parent)` for `(topic_id, user_id)` ordered by `created_at ASC`.
pub async fn active_user_entries_summary(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<Vec<(NaiveDateTime, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT created_at, (parent_id IS NOT NULL) FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND user_id = $2 AND workflow_state = 'active' \
         ORDER BY created_at ASC",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `DiscussionEntry#update_topic_submission`: marks a submission unsubmitted.
pub async fn mark_submission_unsubmitted(
    pool: &PgPool,
    sub_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE submissions \
         SET workflow_state = 'unsubmitted', submission_type = NULL, submitted_at = NULL, updated_at = $2 \
         WHERE id = $1",
    )
    .bind(scope.stored(sub_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `DiscussionEntry#update_topic_submission`: advances `submitted_at` to the next active entry.
pub async fn update_submission_submitted_at(
    pool: &PgPool,
    sub_id: i64,
    submitted_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, sub_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE submissions SET submitted_at = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(sub_id)?)
    .bind(submitted_at)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `DiscussionTopic#unsubscribe(user)`: sets `subscribed = false` if currently subscribed.
pub async fn unsubscribe_topic_participant(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topic_participants \
         SET subscribed = false, updated_at = $3 \
         WHERE discussion_topic_id = $1 AND user_id = $2 AND subscribed = true",
    )
    .bind(scope.stored(topic_id)?)
    .bind(scope.stored(user_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Returns true if a `DiscussionTopic` stream item exists for `topic_id`.
pub async fn topic_has_stream_item(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM stream_items \
         WHERE asset_type = 'DiscussionTopic' AND asset_id = $1)",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

/// `StreamItem#regenerate!` on a `DiscussionTopic` stream item.
pub async fn update_topic_stream_item_data(
    pool: &PgPool,
    topic_id: i64,
    data: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    // Rails serializes the topic as its shard holds it.
    let data = scope.localize_yaml_ids(data);
    let __res = {
    sqlx::query(
        "UPDATE stream_items SET data = $2, updated_at = $3 \
         WHERE asset_type = 'DiscussionTopic' AND asset_id = $1",
    )
    .bind(scope.stored(topic_id)?)
    .bind(&data)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}
