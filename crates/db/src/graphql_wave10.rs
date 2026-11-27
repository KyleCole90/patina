//! Postgres rows and write helpers for Wave 10 GraphQL operations
//! (`routes/graphql/ops_wave10.rs`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// Returns true if the course has any active observer enrollment with an
/// associated student (`Announcement#create_observer_alerts_job` check).
pub async fn course_has_active_assigned_observers(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM public.enrollments \
           WHERE course_id = $1 AND workflow_state = 'active' \
             AND type = 'ObserverEnrollment' AND associated_user_id IS NOT NULL \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Returns the subset of `section_ids` that exist in `course_sections`.
pub async fn existing_course_section_ids(
    pool: &PgPool,
    section_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar("SELECT id FROM public.course_sections WHERE id = ANY($1)")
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
        "SELECT id FROM public.course_sections \
         WHERE course_id = $1 AND id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

/// Returns `(course_section_id, limit_privileges_to_course_section, type)` for
/// the user's non-deleted/rejected/inactive enrollments in `course_id`, matching
/// `Course#section_visibilities_for(user)` for permanent enrollments.
pub async fn user_course_enrollment_sections(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, bool, String, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT course_section_id, \
                COALESCE(limit_privileges_to_course_section, false), \
                type, \
                (temporary_enrollment_source_user_id IS NOT NULL) \
         FROM public.enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')",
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
    if candidate_user_ids.is_empty() || section_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         WHERE e.course_id = $1 \
           AND e.user_id = ANY($2) \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending') \
           AND ( \
             e.course_section_id = ANY($3) \
             OR ( \
               e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
               AND COALESCE(e.limit_privileges_to_course_section, false) = FALSE \
             ) \
           ) \
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .bind(candidate_user_ids)
    .bind(section_ids)
    .fetch_all(pool)
    .await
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
    let mut tx = pool.begin().await?;

    let position: Option<i32> = if inp.is_announcement {
        let max_pos: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(position), 0)::integer FROM public.discussion_topics \
             WHERE context_type = $1 AND context_id = $2 AND type = 'Announcement'",
        )
        .bind(inp.context_type)
        .bind(inp.context_id)
        .fetch_one(&mut *tx)
        .await?;
        Some(max_pos + 1)
    } else {
        None
    };

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO public.discussion_topics ( \
           title, message, context_id, context_type, context_code, type, user_id, \
           workflow_state, discussion_type, delayed_post_at, unlock_at, lock_at, \
           todo_date, posted_at, last_reply_at, attachment_id, podcast_enabled, \
           podcast_has_student_posts, require_initial_post, pinned, position, locked, \
           allow_rating, only_graders_can_rate, only_visible_to_overrides, \
           sort_by_rating, sort_order, sort_order_locked, expanded, expanded_locked, \
           anonymous_state, is_anonymous_author, is_section_specific, \
           reply_to_entry_required_count, root_account_id, created_at, updated_at \
         ) VALUES ( \
           $1, $2, $3, $4, $5, $6, $7, \
           $8, $9, $10, $10, $11, \
           $12, $13, NULL, $14, $15, \
           $16, $17, FALSE, $18, $19, \
           $20, $21, $22, \
           FALSE, $23, $24, $25, $26, \
           $27, $28, $29, \
           0, $30, $13, $13 \
         ) RETURNING id",
    )
    .bind(inp.title)
    .bind(inp.message)
    .bind(inp.context_id)
    .bind(inp.context_type)
    .bind(&context_code)
    .bind(kind)
    .bind(inp.user_id)
    .bind(inp.workflow_state)
    .bind(inp.discussion_type)
    .bind(inp.delayed_post_at)
    .bind(inp.lock_at)
    .bind(inp.todo_date)
    .bind(inp.now)
    .bind(inp.attachment_id)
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
    .bind(inp.root_account_id)
    .fetch_one(&mut *tx)
    .await?;

    if inp.is_section_specific {
        for &sid in inp.section_ids {
            sqlx::query(
                "INSERT INTO public.discussion_topic_section_visibilities \
                 (discussion_topic_id, course_section_id, workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, 'active', $3, $3)",
            )
            .bind(id)
            .bind(sid)
            .bind(inp.now)
            .execute(&mut *tx)
            .await?;
        }
    }

    // after_create :create_participant (author)
    sqlx::query(
        "INSERT INTO public.discussion_topic_participants \
         (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
          root_account_id, created_at, updated_at, sort_order, summary_enabled, \
          show_pinned_entries, has_unread_pinned_entry) \
         VALUES ($1, $2, 0, 'read', $3, $4, $5, $5, 'inherit', FALSE, FALSE, FALSE)",
    )
    .bind(id)
    .bind(inp.user_id)
    .bind(inp.author_subscribed)
    .bind(inp.root_account_id)
    .bind(inp.now)
    .execute(&mut *tx)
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
            "INSERT INTO public.discussion_topic_participants \
             (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
              root_account_id, created_at, updated_at, sort_order, summary_enabled, \
              show_pinned_entries, has_unread_pinned_entry) \
             SELECT $1, u.uid, 0, 'unread', FALSE, $2, $3, $3, 'inherit', FALSE, FALSE, FALSE \
             FROM UNNEST($4::bigint[]) AS u(uid) \
             ON CONFLICT (discussion_topic_id, user_id) DO NOTHING",
        )
        .bind(id)
        .bind(inp.root_account_id)
        .bind(inp.now)
        .bind(&others)
        .execute(&mut *tx)
        .await?;
    }

    // after_create :create_materialized_view
    sqlx::query(
        "INSERT INTO public.discussion_topic_materialized_views \
         (discussion_topic_id, json_structure, participants_array, entry_ids_array, \
          generation_started_at, created_at, updated_at) \
         VALUES ($1, '[]', '--- []\n', '--- []\n', $2, $2, $2)",
    )
    .bind(id)
    .bind(inp.now)
    .execute(&mut *tx)
    .await?;

    // after_save :sync_attachment_with_publish_state
    if let Some(att_id) = inp.attachment_id {
        sqlx::query(
            "UPDATE public.attachments SET locked = $1, updated_at = $2 \
             WHERE id = $3 AND file_state <> 'hidden'",
        )
        .bind(inp.sync_attachment_locked)
        .bind(inp.now)
        .bind(att_id)
        .execute(&mut *tx)
        .await?;
    }

    // after_save :touch_context
    if inp.context_type == "Course" {
        sqlx::query("UPDATE public.courses SET updated_at = $1 WHERE id = $2")
            .bind(inp.now)
            .bind(inp.context_id)
            .execute(&mut *tx)
            .await?;
    } else if inp.context_type == "Group" {
        sqlx::query("UPDATE public.groups SET updated_at = $1 WHERE id = $2")
            .bind(inp.now)
            .bind(inp.context_id)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(id)
}
