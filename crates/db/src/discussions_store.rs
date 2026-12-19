//! Postgres rows and queries for the `discussions` route group and
//! `canvas_serializers::discussion`: `discussion_topics`, `discussion_entries`,
//! `discussion_topic_participants`, `discussion_entry_participants`,
//! `discussion_topic_section_visibilities`, `discussion_topic_materialized_views`,
//! `external_feeds`, `external_feed_entries`, `discussion_topic_insights`, and
//! `discussion_topic_insight_entries`.

use std::collections::HashMap;

use chrono::{NaiveDate, NaiveDateTime};
use sqlx::{FromRow, PgPool};

pub const TOPIC_COLS: &str = "\
    id, title, message, context_id, context_type, type, user_id, workflow_state, \
    last_reply_at, created_at, updated_at, delayed_post_at, posted_at, assignment_id, \
    attachment_id, deleted_at, root_topic_id, could_be_locked, cloned_item_id, context_code, \
    position, external_feed_id, editor_id, podcast_enabled, podcast_has_student_posts, \
    require_initial_post, discussion_type, lock_at, pinned, locked, group_category_id, \
    allow_rating, only_graders_can_rate, sort_by_rating, todo_date, is_section_specific, \
    root_account_id, anonymous_state, is_anonymous_author, reply_to_entry_required_count, \
    unlock_at, only_visible_to_overrides, summary_enabled, edited_at, sort_order, \
    sort_order_locked, expanded, expanded_locked";

pub const ENTRY_COLS: &str = "\
    id, message, discussion_topic_id, user_id, parent_id, created_at, updated_at, \
    attachment_id, workflow_state, deleted_at, editor_id, root_entry_id, depth, \
    rating_count, rating_sum, root_account_id, is_anonymous_author, edited_at";

#[derive(Clone, Debug, FromRow)]
pub struct TopicRow {
    pub id: i64,
    pub title: Option<String>,
    pub message: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    #[sqlx(rename = "type")]
    pub kind: Option<String>,
    pub user_id: Option<i64>,
    pub workflow_state: String,
    pub last_reply_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub delayed_post_at: Option<crate::civil_date::WideTime>,
    pub posted_at: Option<NaiveDateTime>,
    pub assignment_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub deleted_at: Option<NaiveDateTime>,
    pub root_topic_id: Option<i64>,
    pub could_be_locked: bool,
    pub cloned_item_id: Option<i64>,
    pub context_code: Option<String>,
    pub position: Option<i32>,
    pub external_feed_id: Option<i64>,
    pub editor_id: Option<i64>,
    pub podcast_enabled: bool,
    pub podcast_has_student_posts: bool,
    pub require_initial_post: bool,
    pub discussion_type: Option<String>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub pinned: bool,
    pub locked: bool,
    pub group_category_id: Option<i64>,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub sort_by_rating: bool,
    pub todo_date: Option<crate::civil_date::WideTime>,
    pub is_section_specific: bool,
    pub root_account_id: i64,
    pub anonymous_state: Option<String>,
    pub is_anonymous_author: bool,
    pub reply_to_entry_required_count: i32,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub only_visible_to_overrides: bool,
    pub summary_enabled: bool,
    pub edited_at: Option<NaiveDateTime>,
    pub sort_order: String,
    pub sort_order_locked: bool,
    pub expanded: bool,
    pub expanded_locked: bool,
}

impl TopicRow {
    pub fn is_announcement(&self) -> bool {
        self.kind.as_deref() == Some("Announcement")
    }

    /// `DiscussionTopic#delayed_post_at` / `#unlock_at`
    pub fn effective_delayed_post_at(&self) -> Option<crate::civil_date::WideTime> {
        self.unlock_at.or(self.delayed_post_at)
    }

    /// `DiscussionTopic#published?` / `Announcement#published?`
    pub fn published(&self) -> bool {
        if self.is_announcement() {
            return true;
        }
        self.workflow_state != "unpublished"
    }

    pub fn root_topic(&self) -> bool {
        self.root_topic_id.is_none() && self.group_category_id.is_some()
    }

    pub fn anonymous(&self) -> bool {
        self.anonymous_state.is_some()
    }

    pub fn effective_discussion_type(&self) -> &str {
        self.discussion_type.as_deref().unwrap_or("not_threaded")
    }

    pub fn asset_string(&self) -> String {
        format!("discussion_topic_{}", self.id)
    }

    pub fn effective_context_code(&self) -> String {
        let prefix = match self.context_type.as_str() {
            "Course" => "course",
            "Group" => "group",
            other => other,
        };
        format!("{prefix}_{}", self.context_id)
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct EntryRow {
    pub id: i64,
    pub message: Option<String>,
    pub discussion_topic_id: Option<i64>,
    pub user_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub attachment_id: Option<i64>,
    pub workflow_state: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub editor_id: Option<i64>,
    pub root_entry_id: Option<i64>,
    pub depth: Option<i32>,
    pub rating_count: Option<i32>,
    pub rating_sum: Option<i32>,
    pub root_account_id: i64,
    pub is_anonymous_author: bool,
    pub edited_at: Option<NaiveDateTime>,
}

impl EntryRow {
    pub fn deleted(&self) -> bool {
        self.workflow_state.as_deref() == Some("deleted")
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct TopicParticipantRow {
    pub id: i64,
    pub discussion_topic_id: i64,
    pub user_id: i64,
    pub unread_entry_count: i32,
    pub workflow_state: String,
    pub subscribed: Option<bool>,
    pub root_account_id: i64,
    pub sort_order: String,
    pub expanded: Option<bool>,
    pub summary_enabled: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct EntryParticipantRow {
    pub id: i64,
    pub discussion_entry_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub forced_read_state: Option<bool>,
    pub rating: Option<i32>,
    pub root_account_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct MaterializedViewRow {
    pub discussion_topic_id: i64,
    pub json_structure: Option<String>,
    pub participants_array: Option<String>,
    pub entry_ids_array: Option<String>,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct ExternalFeedRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub url: String,
    pub header_match: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub verbosity: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub context_id: i64,
    pub context_type: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub uuid: String,
    pub group_category_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseExtraRow {
    pub id: i64,
    pub name: Option<String>,
    pub uuid: Option<String>,
    pub workflow_state: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub time_zone: Option<String>,
    pub settings: Option<String>,
    pub locale: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SubAssignmentCheckpointRow {
    pub id: i64,
    pub parent_assignment_id: i64,
    pub sub_assignment_tag: Option<String>,
    pub due_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct InsightRow {
    pub id: i64,
    pub discussion_topic_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct InsightEntryRow {
    pub id: i64,
    pub discussion_topic_insight_id: i64,
    pub discussion_entry_id: i64,
    pub entry_workflow_state: Option<String>,
    pub entry_user_id: Option<i64>,
    pub version_message: Option<String>,
    pub version_updated_at: NaiveDateTime,
    pub user_short_name: Option<String>,
    pub user_name: Option<String>,
    pub ai_evaluation_text: String,
    pub ai_evaluation_human_reviewer_id: Option<i64>,
    pub ai_evaluation_human_feedback_liked: bool,
    pub ai_evaluation_human_feedback_disliked: bool,
    pub ai_evaluation_human_feedback_notes: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct RootTopicFieldsRow {
    pub id: i64,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

// ---------------------------------------------------------------------------
// Batch lookups for serializers
// ---------------------------------------------------------------------------

pub async fn topics_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<TopicRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {TOPIC_COLS} FROM discussion_topics WHERE id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn entries_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<EntryRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!("SELECT {ENTRY_COLS} FROM discussion_entries WHERE id = ANY($1)");
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

pub async fn root_topic_fields(pool: &PgPool, ids: &[i64]) -> Result<Vec<RootTopicFieldsRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, COALESCE(unlock_at, delayed_post_at) AS delayed_post_at, lock_at \
         FROM discussion_topics WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn topic_participants_for_user(
    pool: &PgPool,
    topic_ids: &[i64],
    user_id: i64,
) -> Result<Vec<TopicParticipantRow>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, discussion_topic_id, user_id, unread_entry_count, workflow_state, \
                subscribed, root_account_id, sort_order, expanded, summary_enabled \
         FROM discussion_topic_participants \
         WHERE discussion_topic_id = ANY($1) AND user_id = $2",
    )
    .bind(topic_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn entry_participants_for_user(
    pool: &PgPool,
    entry_ids: &[i64],
    user_id: i64,
) -> Result<Vec<EntryParticipantRow>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, discussion_entry_id, user_id, workflow_state, forced_read_state, \
                rating, root_account_id \
         FROM discussion_entry_participants \
         WHERE discussion_entry_id = ANY($1) AND user_id = $2",
    )
    .bind(entry_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn child_topics_for_roots(
    pool: &PgPool,
    root_ids: &[i64],
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    if root_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT root_topic_id, id, context_id \
         FROM discussion_topics \
         WHERE root_topic_id = ANY($1) AND workflow_state <> 'deleted' \
         ORDER BY id ASC",
    )
    .bind(root_ids)
    .fetch_all(pool)
    .await
}

/// `User.where(id: ids)` with no order: the ids in table order, each
/// shard's rows after the login shard's.
pub async fn user_ids_in_table_order(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1)").bind(ids).fetch_all(pool).await
}

pub async fn subentry_counts_by_topic(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT discussion_topic_id, COUNT(*)::bigint \
         FROM discussion_entries \
         WHERE discussion_topic_id = ANY($1) AND workflow_state <> 'deleted' \
         GROUP BY discussion_topic_id",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

pub async fn section_visibilities_for_topics(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT dtsv.discussion_topic_id, dtsv.course_section_id \
         FROM discussion_topic_section_visibilities dtsv \
         JOIN course_sections cs ON cs.id = dtsv.course_section_id \
         WHERE dtsv.discussion_topic_id = ANY($1) \
           AND dtsv.workflow_state <> 'deleted' \
         ORDER BY dtsv.id ASC",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

/// Active-or-pending non-fake enrollment counts per section (matches
/// `Enrollment.where(course_section_id:).not_fake.active_or_pending_by_date_ignoring_access.group(:course_section_id).count`).
pub async fn section_user_counts(
    pool: &PgPool,
    section_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT e.course_section_id, COUNT(*)::bigint \
         FROM enrollments e \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_section_id = ANY($1) \
           AND e.type <> 'StudentViewEnrollment' \
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active') \
         GROUP BY e.course_section_id",
    )
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

/// `context.enrollments.not_fake.active_or_pending_by_date_ignoring_access.distinct.count(:user_id)`
/// (when `distinct = true`, used by `discussion_topics_api_json`) or `.count` (when `distinct = false`,
/// used by single-topic `discussion_topic_api_json`).
pub async fn course_user_count(
    pool: &PgPool,
    course_id: i64,
    distinct_users: bool,
) -> Result<i64, sqlx::Error> {
    let sql = if distinct_users {
        "SELECT COUNT(DISTINCT e.user_id)::bigint \
         FROM enrollments e \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 \
           AND e.type <> 'StudentViewEnrollment' \
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')"
    } else {
        "SELECT COUNT(*)::bigint \
         FROM enrollments e \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 \
           AND e.type <> 'StudentViewEnrollment' \
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')"
    };
    sqlx::query_scalar(sql).bind(course_id).fetch_one(pool).await
}

/// Assignment IDs whose own or sub-assignment submissions have a `submission_type`
/// (`Assignment.assignment_ids_with_submissions` + `assignment_ids_with_sub_assignment_submissions`).
pub async fn assignment_ids_with_submissions(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    // `Submission.active.having_submission`: any user, a `submission_type`
    sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id \
         FROM submissions s \
         WHERE s.assignment_id = ANY($1) \
           AND s.workflow_state <> 'deleted' \
           AND s.submission_type IS NOT NULL \
         UNION \
         SELECT DISTINCT sub_a.parent_assignment_id \
         FROM assignments sub_a \
         JOIN submissions s ON s.assignment_id = sub_a.id \
         WHERE sub_a.parent_assignment_id = ANY($1) \
           AND sub_a.type = 'SubAssignment' \
           AND s.workflow_state <> 'deleted' \
           AND s.submission_type IS NOT NULL",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Topic IDs that have active entries by any real student enrolled in the topic's course
/// (or group members). When `include_children` is true (single-topic `can_unpublish?`),
/// entries on child topics count for their root topic; when false (`preload_can_unpublish`),
/// only entries directly on `topic_ids` count, matching `DiscussionTopic.preload_can_unpublish`.
pub async fn topic_ids_with_student_entries(
    pool: &PgPool,
    topic_ids: &[i64],
    include_children: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    let join_cond = if include_children {
        "de.discussion_topic_id = dt.id \
         OR de.discussion_topic_id IN ( \
             SELECT ct.id FROM discussion_topics ct \
             WHERE ct.root_topic_id = dt.id AND ct.workflow_state <> 'deleted' \
         )"
    } else {
        "de.discussion_topic_id = dt.id"
    };
    let sql = format!(
        "SELECT DISTINCT dt.id \
         FROM discussion_topics dt \
         JOIN discussion_entries de ON ({join_cond}) \
         WHERE dt.id = ANY($1) \
           AND de.workflow_state <> 'deleted' \
           AND ( \
               (dt.context_type = 'Course' AND EXISTS ( \
                   SELECT 1 FROM enrollments e \
                   WHERE e.course_id = dt.context_id \
                     AND e.user_id = de.user_id \
                     AND e.type = 'StudentEnrollment' \
                     AND e.workflow_state <> 'deleted' \
               )) \
               OR (dt.context_type = 'Group' AND EXISTS ( \
                   SELECT 1 FROM group_memberships gm \
                   WHERE gm.group_id = dt.context_id \
                     AND gm.user_id = de.user_id \
                     AND gm.workflow_state <> 'deleted' \
               )) \
           )"
    );
    sqlx::query_scalar(&sql)
        .bind(topic_ids)
        .fetch_all(pool)
        .await
}

pub async fn topic_poster_ids(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT discussion_topic_id, user_id \
         FROM discussion_entries \
         WHERE discussion_topic_id = ANY($1) \
           AND workflow_state <> 'deleted' \
           AND user_id IS NOT NULL",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

/// The final user relation built by MessageableUser::Calculator for
/// discussion topics has no ORDER BY clause. Read the user rows as Rails
/// does. Selecting only id can switch the plan to an index-only scan and
/// change which users the first page contains.
pub async fn messageable_user_ids(pool: &PgPool, ids: &[i64], limit: i64) -> Result<Vec<i64>, sqlx::Error> {
    use sqlx::Row;
    sqlx::query("SELECT users.* FROM users WHERE id = ANY($1) LIMIT $2")
        .bind(ids)
        .bind(limit)
        .try_map(|r| r.try_get("id"))
        .fetch_all(pool)
        .await
}

pub async fn topic_all_entry_user_ids(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT discussion_topic_id, user_id \
         FROM discussion_entries \
         WHERE discussion_topic_id = ANY($1) AND user_id IS NOT NULL",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_admin_user_ids(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT course_id, user_id \
         FROM enrollments \
         WHERE course_id = ANY($1) \
           AND workflow_state = 'active' \
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_active_group_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT gm.group_id \
         FROM group_memberships gm \
         JOIN groups g ON g.id = gm.group_id \
         WHERE gm.user_id = $1 \
           AND gm.workflow_state = 'accepted' \
           AND g.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_observer_associated_ids(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT course_id, associated_user_id \
         FROM enrollments \
         WHERE user_id = $1 \
           AND course_id = ANY($2) \
           AND type = 'ObserverEnrollment' \
           AND workflow_state = 'active' \
           AND associated_user_id IS NOT NULL",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn sub_assignments_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<SubAssignmentCheckpointRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, parent_assignment_id, sub_assignment_tag, due_at \
         FROM assignments \
         WHERE parent_assignment_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn groups_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<GroupRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, workflow_state, context_id, context_type, account_id, \
                root_account_id, uuid, group_category_id \
         FROM groups WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn courses_extra_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<CourseExtraRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, uuid, workflow_state, account_id, root_account_id, \
                time_zone, settings, locale \
         FROM courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// First active/non-deleted enrollment UUID for `@context_enrollment.feed_code` (`enrollment_<uuid>`).
pub async fn context_enrollment_uuid(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT uuid FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state IN ('active', 'invited', 'completed', 'creation_pending') \
           AND uuid IS NOT NULL \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(|o| o.flatten())
}

/// Recent active replies for each root entry (up to 11 per root entry, newest first).
pub async fn recent_replies_for_root_entries(
    pool: &PgPool,
    root_entry_ids: &[i64],
) -> Result<Vec<EntryRow>, sqlx::Error> {
    if root_entry_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM ( \
            SELECT {ENTRY_COLS}, \
                   ROW_NUMBER() OVER (PARTITION BY root_entry_id ORDER BY created_at DESC, id DESC) AS rn \
            FROM discussion_entries \
            WHERE root_entry_id = ANY($1) AND workflow_state <> 'deleted' \
         ) sub WHERE rn <= 11 \
         ORDER BY root_entry_id ASC, created_at DESC, id DESC"
    );
    sqlx::query_as(&sql).bind(root_entry_ids).fetch_all(pool).await
}

pub async fn topics_with_ungraded_overrides(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT discussion_topic_id \
         FROM assignment_overrides \
         WHERE discussion_topic_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

pub async fn topics_with_module_tags(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT content_id \
         FROM content_tags \
         WHERE content_type = 'DiscussionTopic' \
           AND tag_type = 'context_module' \
           AND workflow_state <> 'deleted' \
           AND content_id = ANY($1)",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_is_blueprint_child(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM master_courses_child_subscriptions \
            WHERE child_course_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn has_brand_overrides(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM brand_configs \
            WHERE mobile_css_overrides IS NOT NULL OR mobile_js_overrides IS NOT NULL \
         )",
    )
    .fetch_one(pool)
    .await
}

/// Points a topic at its new assignment (`submittable.assignment = @assignment`).
pub async fn link_topic_assignment(pool: &PgPool, topic_id: i64, assignment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    // `old_assignment_id` follows `assignment_id` on save
    sqlx::query("UPDATE discussion_topics SET assignment_id = $2, old_assignment_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(topic_id)?)
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `publish!` after a REST create with `assignment` params (`publish_later`):
/// the saved-unpublished topic is published, which stamps `last_reply_at`.
pub async fn stamp_topic_publish_later(pool: &PgPool, topic_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    sqlx::query("UPDATE discussion_topics SET last_reply_at = $2 WHERE id = $1")
        .bind(scope.stored(topic_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Removes an assignment a topic's bare create just wrote, and unlinks the topic,
/// when the follow-up `update_api_assignment` can't be served: Rails then redoes
/// the whole request without a half-built assignment in its way.
pub async fn undo_topic_assignment_create(pool: &PgPool, topic_id: i64, assignment_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE discussion_topics SET assignment_id = NULL, old_assignment_id = NULL WHERE id = $1 AND assignment_id = $2")
        .bind(scope.stored(topic_id)?)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    for q in [
        "DELETE FROM versions WHERE versionable_type = 'Assignment' AND versionable_id = $1",
        "DELETE FROM post_policies WHERE assignment_id = $1",
        "DELETE FROM submissions WHERE assignment_id = $1",
        "DELETE FROM assignments WHERE id = $1",
    ] {
        sqlx::query(q).bind(scope.stored(assignment_id)?).execute(&mut *scope.tx).await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Submittable#restore_old_assignment only revives a deleted assignment.
pub async fn restore_topic_assignment(
    pool: &PgPool,
    topic_id: i64,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query_scalar(
        "UPDATE assignments a SET workflow_state = 'published', updated_at = $2
         FROM discussion_topics t WHERE t.id = $1 AND a.id = t.old_assignment_id
         AND a.workflow_state = 'deleted' RETURNING a.id",
    )
    .bind(scope.stored(topic_id)?)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned_opt(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Assignment#has_submitted_submissions?`
pub async fn assignment_has_submitted_submissions(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM submissions WHERE assignment_id = $1 \
         AND workflow_state <> 'deleted' AND submission_type IS NOT NULL)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `Context.get_account(context)`: the account a course, section or group
/// belongs to (a group through its own context). `None` for any other
/// context, where `api_user_content` uses the domain root account.
pub async fn brand_account_for_context(pool: &PgPool, ctx_type: &str, ctx_id: i64) -> Result<Option<i64>, sqlx::Error> {
    let sql = match ctx_type {
        "Account" => return Ok(Some(ctx_id)),
        "Course" => "SELECT account_id FROM courses WHERE id = $1",
        "CourseSection" => "SELECT c.account_id FROM course_sections s JOIN courses c ON c.id = s.course_id WHERE s.id = $1",
        "Group" => {
            "SELECT CASE g.context_type WHEN 'Course' THEN c.account_id WHEN 'Account' THEN g.context_id END \
             FROM groups g LEFT JOIN courses c ON g.context_type = 'Course' AND c.id = g.context_id \
             WHERE g.id = $1"
        }
        _ => return Ok(None),
    };
    Ok(sqlx::query_scalar::<_, Option<i64>>(sql).bind(ctx_id).fetch_optional(pool).await?.flatten())
}

/// `account.effective_brand_config&.css_and_js_overrides` for mobile: `None` without a
/// brand config, else its chain's `(mobile_css_overrides, mobile_js_overrides)`, ancestors
/// first. `Err` names a case not ported (a branded sub-account, or a federated root).
pub async fn mobile_brand_overrides(
    pool: &PgPool,
    account_id: i64,
    site_admin_id: i64,
) -> Result<Result<Option<(Vec<String>, Vec<String>)>, &'static str>, sqlx::Error> {
    // `brand_config_chain(include_self: true)`: the account chain, then site admin
    let chain: Vec<(i64, Option<i64>, Option<String>, Option<String>)> = sqlx::query_as(
        "WITH RECURSIVE ch(id, parent_account_id, brand_config_md5, settings, depth) AS ( \
           SELECT id, parent_account_id, brand_config_md5, settings, 0 FROM accounts WHERE id = $1 \
           UNION ALL \
           SELECT a.id, a.parent_account_id, a.brand_config_md5, a.settings, ch.depth + 1 \
           FROM accounts a JOIN ch ON a.id = ch.parent_account_id \
         ) SELECT id, parent_account_id, brand_config_md5, settings FROM ch ORDER BY depth",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    if chain.last().and_then(|r| r.3.as_deref()).is_some_and(|s| s.contains("consortium")) {
        return Ok(Err("brand config federated chain"));
    }
    let mut md5 = None;
    for (_, parent, m, _) in &chain {
        if let Some(m) = m {
            if parent.is_some() {
                // `branding_allowed?` reads the root's `sub_account_includes`
                return Ok(Err("brand config on a sub-account"));
            }
            md5 = Some(m.clone());
            break;
        }
    }
    if md5.is_none() && !chain.iter().any(|r| r.0 == site_admin_id) {
        md5 = sqlx::query_scalar("SELECT brand_config_md5 FROM accounts WHERE id = $1")
            .bind(site_admin_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    }
    let Some(md5) = md5 else { return Ok(Ok(None)) };
    // `chain_of_ancestor_configs`, self first; `unshift` puts ancestors first
    let configs: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
        "WITH RECURSIVE bc(md5, parent_md5, css, js, depth) AS ( \
           SELECT md5, parent_md5, mobile_css_overrides, mobile_js_overrides, 0 FROM brand_configs WHERE md5 = $1 \
           UNION ALL \
           SELECT b.md5, b.parent_md5, b.mobile_css_overrides, b.mobile_js_overrides, bc.depth + 1 \
           FROM brand_configs b JOIN bc ON b.md5 = bc.parent_md5 WHERE bc.depth < 20 \
         ) SELECT css, js FROM bc ORDER BY depth DESC",
    )
    .bind(&md5)
    .fetch_all(pool)
    .await?;
    if configs.is_empty() {
        return Ok(Ok(None));
    }
    let present = |v: &Option<String>| v.as_deref().filter(|s| !s.trim().is_empty()).map(str::to_string);
    let css = configs.iter().filter_map(|c| present(&c.0)).collect();
    let js = configs.iter().filter_map(|c| present(&c.1)).collect();
    Ok(Ok(Some((css, js))))
}

// ---------------------------------------------------------------------------
// Announcements API & Discussion Topics Index queries
// ---------------------------------------------------------------------------

pub struct AnnouncementsQuery<'a> {
    pub course_ids: &'a [i64],
    pub include_unpublished: bool,
    pub active_only: bool,
    pub latest_only: bool,
    pub start_date: crate::civil_date::WideTime,
    pub end_date: crate::civil_date::WideTime,
    /// `available_after(params[:available_after])`: the raw param, which
    /// Postgres parses as it does Rails' quoted `?`.
    pub available_after: Option<&'a str>,
    pub now: NaiveDateTime,
    pub skip_section_filtering: bool,
    pub viewer_id: i64,
    pub visible_ungraded_topic_ids: &'a [i64],
    pub full_course_observer_course_ids: &'a [i64],
    pub user_and_observed_ids: &'a [i64],
    pub limit: i64,
    pub offset: i64,
}

/// `AnnouncementsApiController#index`: returns `(rows, total_count)` or page rows.
/// We fetch `limit + 1` to check `has_more` if needed, plus total count for pagination `Link` headers.
pub async fn list_announcements(
    pool: &PgPool,
    q: &AnnouncementsQuery<'_>,
) -> Result<(Vec<TopicRow>, i64), sqlx::Error> {
    if q.course_ids.is_empty() {
        return Ok((vec![], 0));
    }

    let state_cond = if q.include_unpublished && !q.active_only {
        "dt.workflow_state <> 'deleted'"
    } else {
        "dt.workflow_state = 'active' \
         AND ((dt.unlock_at IS NULL AND dt.delayed_post_at IS NULL) \
              OR (dt.unlock_at < $4 OR dt.delayed_post_at < $4))"
    };

    let avail_cond = if q.available_after.is_some() {
        "AND (dt.lock_at IS NULL OR dt.lock_at > $5::text::timestamp)"
    } else {
        ""
    };

    let vis_cond = if q.skip_section_filtering {
        ""
    } else {
        "AND ( \
            dt.context_id = ANY($6) \
            OR (dt.is_section_specific = FALSE AND dt.id = ANY($7)) \
            OR (dt.is_section_specific = TRUE AND EXISTS ( \
                SELECT 1 FROM discussion_topic_section_visibilities dtsv \
                WHERE dtsv.discussion_topic_id = dt.id \
                  AND dtsv.workflow_state <> 'deleted' \
                  AND EXISTS ( \
                      SELECT 1 FROM enrollments e \
                      WHERE e.user_id = ANY($8) \
                        AND e.workflow_state IN ('active', 'invited', 'creation_pending') \
                        AND e.course_section_id = dtsv.course_section_id \
                  ) \
            )) \
         )"
    };

    let where_sql = format!(
        "dt.type = 'Announcement' \
         AND dt.context_type = 'Course' \
         AND dt.context_id = ANY($1) \
         AND {state_cond} \
         AND COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) BETWEEN $2::text::timestamp AND $3::text::timestamp \
         {avail_cond} \
         {vis_cond}"
    );

    let (count_sql, select_sql) = if q.latest_only {
        (
            format!(
                "SELECT COUNT(*)::bigint FROM ( \
                    SELECT DISTINCT ON (dt.context_id) dt.id \
                    FROM discussion_topics dt \
                    WHERE {where_sql} \
                    ORDER BY dt.context_id, COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) DESC \
                 ) sub"
            ),
            format!(
                "SELECT DISTINCT ON (dt.context_id) {TOPIC_COLS} \
                 FROM discussion_topics dt \
                 WHERE {where_sql} \
                 ORDER BY dt.context_id, COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) DESC \
                 LIMIT $9 OFFSET $10"
            ),
        )
    } else {
        (
            format!("SELECT COUNT(*)::bigint FROM discussion_topics dt WHERE {where_sql}"),
            format!(
                "SELECT {TOPIC_COLS} \
                 FROM discussion_topics dt \
                 WHERE {where_sql} \
                 ORDER BY COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) DESC \
                 LIMIT $9 OFFSET $10"
            ),
        )
    };

    let total: i64 = sqlx::query_scalar(&count_sql)
        .bind(q.course_ids)
        .bind(q.start_date.pg_literal())
        .bind(q.end_date.pg_literal())
        .bind(q.now)
        .bind(q.available_after)
        .bind(q.full_course_observer_course_ids)
        .bind(q.visible_ungraded_topic_ids)
        .bind(q.user_and_observed_ids)
        .fetch_one(pool)
        .await?;

    let rows: Vec<TopicRow> = sqlx::query_as(&select_sql)
        .bind(q.course_ids)
        .bind(q.start_date.pg_literal())
        .bind(q.end_date.pg_literal())
        .bind(q.now)
        .bind(q.available_after)
        .bind(q.full_course_observer_course_ids)
        .bind(q.visible_ungraded_topic_ids)
        .bind(q.user_and_observed_ids)
        .bind(q.limit)
        .bind(q.offset)
        .fetch_all(pool)
        .await?;

    Ok((rows, total))
}

/// `User.observing_full_course(course).where(id: user).exists?`:
/// An active/invited observer enrollment in `course_id` with NO active/invited observer
/// enrollment linked to a specific student (`associated_user_id IS NOT NULL`).
pub async fn user_is_observing_full_course(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id FROM enrollments e \
         WHERE e.user_id = $1 AND e.course_id = ANY($2) \
           AND e.type = 'ObserverEnrollment' \
           AND e.workflow_state IN ('active', 'invited') \
           AND NOT EXISTS ( \
               SELECT 1 FROM enrollments e2 \
               WHERE e2.user_id = e.user_id AND e2.course_id = e.course_id \
                 AND e2.type = 'ObserverEnrollment' \
                 AND e2.workflow_state IN ('active', 'invited') \
                 AND e2.associated_user_id IS NOT NULL \
           )",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `UngradedDiscussionVisibleToStudentRepository.visibility_query` for `(user_ids, course_ids)`.
pub async fn ungraded_discussion_topics_visible(
    pool: &PgPool,
    user_ids: &[i64],
    course_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() || course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "( \
            SELECT DISTINCT o.id \
            FROM discussion_topics o \
            JOIN enrollments e ON e.course_id = o.context_id AND o.context_type = 'Course' \
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
              AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
            LEFT JOIN content_tags t ON t.content_id = o.id AND t.content_type = 'DiscussionTopic' \
              AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted' \
            LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted' \
            LEFT JOIN assignment_overrides ao ON m.id = ao.context_module_id AND ao.workflow_state = 'active' \
            WHERE e.user_id = ANY($1) AND e.course_id = ANY($2) \
              AND o.workflow_state NOT IN ('deleted', 'unpublished') \
              AND o.only_visible_to_overrides = FALSE \
              AND (m.id IS NULL OR (ao.context_module_id IS NULL AND m.workflow_state <> 'deleted')) \
         ) \
         UNION \
         ( \
            SELECT DISTINCT o.id \
            FROM discussion_topics o \
            JOIN enrollments e ON e.course_id = o.context_id AND o.context_type = 'Course' \
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
              AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
            LEFT JOIN content_tags t ON t.content_id = o.id AND t.content_type = 'DiscussionTopic' \
              AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted' \
            LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted' \
            INNER JOIN assignment_overrides ao ON e.course_section_id = ao.set_id \
              AND ao.set_type = 'CourseSection' \
              AND (ao.discussion_topic_id = o.id OR m.id = ao.context_module_id) \
              AND ao.workflow_state = 'active' \
            WHERE e.user_id = ANY($1) AND e.course_id = ANY($2) \
              AND o.workflow_state NOT IN ('deleted', 'unpublished') \
              AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE) \
              AND ao.unassign_item = FALSE \
         ) \
         EXCEPT \
         ( \
            SELECT DISTINCT o.id \
            FROM discussion_topics o \
            JOIN enrollments e ON e.course_id = o.context_id AND o.context_type = 'Course' \
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
              AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
            INNER JOIN assignment_overrides ao ON e.course_section_id = ao.set_id \
              AND ao.set_type = 'CourseSection' AND ao.discussion_topic_id = o.id \
              AND ao.workflow_state = 'active' \
            WHERE e.user_id = ANY($1) AND e.course_id = ANY($2) \
              AND o.workflow_state NOT IN ('deleted', 'unpublished') \
              AND ao.unassign_item = TRUE \
         ) \
         UNION \
         ( \
            SELECT DISTINCT o.id \
            FROM discussion_topics o \
            JOIN enrollments e ON e.course_id = o.context_id AND o.context_type = 'Course' \
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
              AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
            LEFT JOIN content_tags t ON t.content_id = o.id AND t.content_type = 'DiscussionTopic' \
              AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted' \
            LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted' \
            INNER JOIN assignment_overrides ao ON (ao.discussion_topic_id = o.id OR m.id = ao.context_module_id) \
              AND ao.set_type = 'ADHOC' AND ao.workflow_state = 'active' \
            INNER JOIN assignment_override_students aos ON ao.id = aos.assignment_override_id \
              AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted' \
            WHERE e.user_id = ANY($1) AND e.course_id = ANY($2) \
              AND o.workflow_state NOT IN ('deleted', 'unpublished') \
              AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE) \
              AND ao.unassign_item = FALSE \
         ) \
         EXCEPT \
         ( \
            SELECT DISTINCT o.id \
            FROM discussion_topics o \
            JOIN enrollments e ON e.course_id = o.context_id AND o.context_type = 'Course' \
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
              AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
            INNER JOIN assignment_overrides ao ON o.id = ao.discussion_topic_id \
              AND ao.set_type = 'ADHOC' AND ao.workflow_state = 'active' \
            INNER JOIN assignment_override_students aos ON ao.id = aos.assignment_override_id \
              AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted' \
            WHERE e.user_id = ANY($1) AND e.course_id = ANY($2) \
              AND o.workflow_state NOT IN ('deleted', 'unpublished') \
              AND ao.unassign_item = TRUE \
         ) \
         UNION \
         ( \
            SELECT DISTINCT o.id \
            FROM discussion_topics o \
            JOIN enrollments e ON e.course_id = o.context_id AND o.context_type = 'Course' \
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
              AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
            INNER JOIN assignment_overrides ao ON e.course_id = ao.set_id \
              AND ao.set_type = 'Course' AND o.id = ao.discussion_topic_id \
              AND ao.workflow_state = 'active' \
            WHERE e.user_id = ANY($1) AND e.course_id = ANY($2) \
              AND o.workflow_state NOT IN ('deleted', 'unpublished') \
         )",
    )
    .bind(user_ids)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Graded discussion topics visible to students via `assignment_overrides` / `assignments`.
pub async fn graded_discussion_topics_visible(
    pool: &PgPool,
    user_ids: &[i64],
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT dt.id FROM discussion_topics dt \
         JOIN assignments o ON o.id = dt.assignment_id \
         WHERE dt.context_type = 'Course' AND dt.context_id = $2 \
           AND dt.workflow_state <> 'deleted' \
           AND o.id IN ( \
               SELECT DISTINCT o2.id FROM assignments o2 \
               JOIN enrollments e ON e.course_id = o2.context_id \
                 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                 AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
               LEFT JOIN content_tags t ON t.content_id = o2.id AND t.content_type = 'Assignment' \
                 AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted' \
               LEFT JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted' \
               LEFT JOIN assignment_overrides ao ON m.id = ao.context_module_id AND ao.workflow_state = 'active' \
               WHERE e.user_id = ANY($1) AND e.course_id = $2 \
                 AND o2.workflow_state NOT IN ('deleted', 'unpublished') \
                 AND o2.only_visible_to_overrides = FALSE \
                 AND (m.id IS NULL OR (ao.context_module_id IS NULL AND m.workflow_state <> 'deleted')) \
               UNION \
               SELECT DISTINCT o2.id FROM assignments o2 \
               JOIN enrollments e ON e.course_id = o2.context_id \
                 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                 AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
               INNER JOIN assignment_overrides ao ON e.course_section_id = ao.set_id \
                 AND ao.set_type = 'CourseSection' AND ao.assignment_id = o2.id \
                 AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE \
               WHERE e.user_id = ANY($1) AND e.course_id = $2 \
                 AND o2.workflow_state NOT IN ('deleted', 'unpublished') \
               UNION \
               SELECT DISTINCT o2.id FROM assignments o2 \
               JOIN enrollments e ON e.course_id = o2.context_id \
                 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                 AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
               INNER JOIN assignment_overrides ao ON ao.assignment_id = o2.id \
                 AND ao.set_type = 'ADHOC' AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE \
               INNER JOIN assignment_override_students aos ON ao.id = aos.assignment_override_id \
                 AND aos.user_id = e.user_id AND aos.workflow_state <> 'deleted' \
               WHERE e.user_id = ANY($1) AND e.course_id = $2 \
                 AND o2.workflow_state NOT IN ('deleted', 'unpublished') \
               UNION \
               SELECT DISTINCT o2.id FROM assignments o2 \
               JOIN enrollments e ON e.course_id = o2.context_id \
                 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                 AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive') \
               INNER JOIN assignment_overrides ao ON ao.assignment_id = o2.id \
                 AND ao.set_type = 'Group' AND ao.workflow_state = 'active' AND ao.unassign_item = FALSE \
               INNER JOIN group_memberships gm ON gm.group_id = ao.set_id \
                 AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted' \
               WHERE e.user_id = ANY($1) AND e.course_id = $2 \
                 AND o2.workflow_state NOT IN ('deleted', 'unpublished') \
           )",
    )
    .bind(user_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopicOrderBy {
    Position,
    RecentActivity,
    Title,
    PostedAt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinnedFilter {
    Any,
    Pinned,
    Unpinned,
}

pub struct TopicsIndexQuery<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub only_announcements: bool,
    pub order_by: TopicOrderBy,
    pub pinned: PinnedFilter,
    pub filter_unread_for: Option<i64>,
    pub restrict_announcement_dates_now: Option<NaiveDateTime>,
    pub restrict_to_ids: Option<&'a [i64]>,
    pub restrict_sections_for_user: Option<i64>,
    pub group_course_visible_root_ids: Option<&'a [i64]>,
    pub search_pattern: Option<&'a str>,
    pub limit: i64,
    pub offset: i64,
}

pub async fn list_context_topics(
    pool: &PgPool,
    q: &TopicsIndexQuery<'_>,
) -> Result<(Vec<TopicRow>, i64), sqlx::Error> {
    let type_cond = if q.only_announcements {
        "dt.type = 'Announcement'"
    } else {
        "dt.type IS NULL"
    };
    let pinned_cond = match q.pinned {
        PinnedFilter::Any => "",
        PinnedFilter::Pinned => "AND dt.pinned = TRUE",
        PinnedFilter::Unpinned => "AND dt.pinned IS NOT TRUE",
    };
    let unread_join = if q.filter_unread_for.is_some() {
        "LEFT OUTER JOIN discussion_topic_participants dtp \
           ON dtp.discussion_topic_id = dt.id AND dtp.user_id = $3"
    } else {
        ""
    };
    let unread_cond = if q.filter_unread_for.is_some() {
        "AND (dtp.id IS NULL OR dtp.workflow_state <> 'read' OR dtp.unread_entry_count > 0)"
    } else {
        ""
    };
    let ann_date_cond = if q.restrict_announcement_dates_now.is_some() {
        "AND ((dt.unlock_at IS NULL AND dt.delayed_post_at IS NULL) OR (dt.unlock_at < $4 OR dt.delayed_post_at < $4)) \
         AND (dt.lock_at IS NULL OR dt.lock_at > $4)"
    } else {
        ""
    };
    let ids_cond = if q.restrict_to_ids.is_some() {
        "AND dt.id = ANY($5)"
    } else {
        ""
    };
    let sec_cond = if q.restrict_sections_for_user.is_some() {
        "AND (dt.context_type <> 'Course' OR dt.is_section_specific = FALSE OR EXISTS ( \
            SELECT 1 FROM discussion_topic_section_visibilities dtsv \
            WHERE dtsv.discussion_topic_id = dt.id \
              AND dtsv.workflow_state <> 'deleted' \
              AND EXISTS ( \
                  SELECT 1 FROM enrollments e \
                  WHERE e.user_id = $6 \
                    AND e.workflow_state IN ('active', 'invited', 'creation_pending') \
                    AND e.course_section_id = dtsv.course_section_id \
              ) \
         ))"
    } else {
        ""
    };
    let group_root_cond = if q.group_course_visible_root_ids.is_some() {
        "AND (dt.root_topic_id IS NULL OR dt.root_topic_id = ANY($7) OR dt.id = ANY($7))"
    } else {
        ""
    };
    let search_cond = if q.search_pattern.is_some() {
        "AND dt.title ILIKE $8 ESCAPE '\\'"
    } else {
        ""
    };
    let order_sql = match q.order_by {
        TopicOrderBy::Position => {
            "dt.position DESC, dt.created_at DESC, dt.id DESC"
        }
        TopicOrderBy::RecentActivity => {
            "dt.last_reply_at DESC, dt.created_at DESC, dt.id DESC"
        }
        TopicOrderBy::Title => {
            "LOWER(COALESCE(dt.title, '')) ASC, dt.position ASC NULLS LAST, dt.id ASC"
        }
        TopicOrderBy::PostedAt => {
            "COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) DESC, dt.created_at DESC, dt.id DESC"
        }
    };

    let from_where = format!(
        "FROM discussion_topics dt {unread_join} \
         WHERE dt.context_type = $1 AND dt.context_id = $2 \
           AND dt.workflow_state <> 'deleted' \
           AND {type_cond} \
           {pinned_cond} {unread_cond} {ann_date_cond} {ids_cond} {sec_cond} {group_root_cond} {search_cond}"
    );

    let count_sql = format!("SELECT COUNT(*)::bigint {from_where}");
    let select_sql = format!(
        "SELECT dt.id, dt.title, dt.message, dt.context_id, dt.context_type, dt.type, dt.user_id, \
                dt.workflow_state, dt.last_reply_at, dt.created_at, dt.updated_at, dt.delayed_post_at, \
                dt.posted_at, dt.assignment_id, dt.attachment_id, dt.deleted_at, dt.root_topic_id, \
                dt.could_be_locked, dt.cloned_item_id, dt.context_code, dt.position, dt.external_feed_id, \
                dt.editor_id, dt.podcast_enabled, dt.podcast_has_student_posts, dt.require_initial_post, \
                dt.discussion_type, dt.lock_at, dt.pinned, dt.locked, dt.group_category_id, \
                dt.allow_rating, dt.only_graders_can_rate, dt.sort_by_rating, dt.todo_date, \
                dt.is_section_specific, dt.root_account_id, dt.anonymous_state, dt.is_anonymous_author, \
                dt.reply_to_entry_required_count, dt.unlock_at, dt.only_visible_to_overrides, \
                dt.summary_enabled, dt.edited_at, dt.sort_order, dt.sort_order_locked, \
                dt.expanded, dt.expanded_locked \
         {from_where} \
         ORDER BY {order_sql} \
         LIMIT $9 OFFSET $10"
    );

    let empty: &[i64] = &[];
    let total: i64 = sqlx::query_scalar(&count_sql)
        .bind(q.context_type)
        .bind(q.context_id)
        .bind(q.filter_unread_for.unwrap_or(0))
        .bind(q.restrict_announcement_dates_now)
        .bind(q.restrict_to_ids.unwrap_or(empty))
        .bind(q.restrict_sections_for_user.unwrap_or(0))
        .bind(q.group_course_visible_root_ids.unwrap_or(empty))
        .bind(q.search_pattern.unwrap_or(""))
        .fetch_one(pool)
        .await?;

    let rows: Vec<TopicRow> = sqlx::query_as(&select_sql)
        .bind(q.context_type)
        .bind(q.context_id)
        .bind(q.filter_unread_for.unwrap_or(0))
        .bind(q.restrict_announcement_dates_now)
        .bind(q.restrict_to_ids.unwrap_or(empty))
        .bind(q.restrict_sections_for_user.unwrap_or(0))
        .bind(q.group_course_visible_root_ids.unwrap_or(empty))
        .bind(q.search_pattern.unwrap_or(""))
        .bind(q.limit)
        .bind(q.offset)
        .fetch_all(pool)
        .await?;

    Ok((rows, total))
}

// ---------------------------------------------------------------------------
// Single topic & entries lookups
// ---------------------------------------------------------------------------

pub async fn find_topic(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    topic_id: i64,
    active_only: bool,
) -> Result<Option<TopicRow>, sqlx::Error> {
    let active_cond = if active_only {
        "AND workflow_state <> 'deleted'"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {TOPIC_COLS} FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 AND id = $3 {active_cond} LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(topic_id)
        .fetch_optional(pool)
        .await
}

pub async fn list_root_entries(
    pool: &PgPool,
    topic_ids: &[i64],
    limit: i64,
    offset: i64,
) -> Result<(Vec<EntryRow>, i64), sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok((vec![], 0));
    }
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM discussion_entries \
         WHERE discussion_topic_id = ANY($1) AND root_entry_id IS NULL AND workflow_state <> 'deleted'",
    )
    .bind(topic_ids)
    .fetch_one(pool)
    .await?;

    let sql = format!(
        "SELECT {ENTRY_COLS} FROM discussion_entries \
         WHERE discussion_topic_id = ANY($1) AND root_entry_id IS NULL AND workflow_state <> 'deleted' \
         ORDER BY created_at DESC, id DESC \
         LIMIT $2 OFFSET $3"
    );
    let rows = sqlx::query_as(&sql)
        .bind(topic_ids)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    Ok((rows, total))
}

pub async fn find_root_entry_in_topics(
    pool: &PgPool,
    topic_ids: &[i64],
    entry_id: i64,
) -> Result<Option<EntryRow>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(None);
    }
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM discussion_entries \
         WHERE discussion_topic_id = ANY($1) AND root_entry_id IS NULL \
           AND workflow_state <> 'deleted' AND id = $2 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(topic_ids)
        .bind(entry_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_active_entry_in_topics(
    pool: &PgPool,
    topic_ids: &[i64],
    entry_id: i64,
) -> Result<Option<EntryRow>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(None);
    }
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM discussion_entries \
         WHERE discussion_topic_id = ANY($1) AND workflow_state <> 'deleted' AND id = $2 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(topic_ids)
        .bind(entry_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_entry_in_topic(
    pool: &PgPool,
    topic_id: i64,
    entry_id: i64,
) -> Result<Option<EntryRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND id = $2 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(topic_id)
        .bind(entry_id)
        .fetch_optional(pool)
        .await
}

pub async fn list_reply_entries(
    pool: &PgPool,
    root_entry_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<EntryRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM discussion_entries \
         WHERE root_entry_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(root_entry_id)
    .fetch_one(pool)
    .await?;

    let sql = format!(
        "SELECT {ENTRY_COLS} FROM discussion_entries \
         WHERE root_entry_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY created_at DESC, id DESC \
         LIMIT $2 OFFSET $3"
    );
    let rows = sqlx::query_as(&sql)
        .bind(root_entry_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    Ok((rows, total))
}

pub async fn list_topic_entries_by_ids(
    pool: &PgPool,
    topic_id: i64,
    ids: &[i64],
) -> Result<Vec<EntryRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND id = ANY($2) \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(topic_id)
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn find_materialized_view(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Option<MaterializedViewRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT discussion_topic_id, json_structure, participants_array, entry_ids_array, updated_at \
         FROM discussion_topic_materialized_views \
         WHERE discussion_topic_id = $1 LIMIT 1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

/// `MaterializedView.for`'s `create!(discussion_topic:)` for a topic with no view row.
pub async fn create_materialized_view_row(
    pool: &PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<MaterializedViewRow, sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?; let __r = sqlx::query(
        "INSERT INTO discussion_topic_materialized_views \
         (discussion_topic_id, created_at, updated_at) VALUES ($1, $2, $2) \
         ON CONFLICT DO NOTHING",
    )
    .bind(scope.stored(topic_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    find_materialized_view(pool, topic_id).await?.ok_or(sqlx::Error::RowNotFound)
}

pub async fn all_topic_entries_ordered(
    pool: &PgPool,
    topic_id: i64,
    sort_by_rating: bool,
) -> Result<Vec<EntryRow>, sqlx::Error> {
    let order = if sort_by_rating {
        "COALESCE(parent_id, 0) ASC, COALESCE(rating_sum, 0) DESC, created_at ASC"
    } else {
        // `has_many :discussion_entries, -> { order(:created_at) }`: ties keep heap order
        "created_at ASC"
    };
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM discussion_entries \
         WHERE discussion_topic_id = $1 ORDER BY {order}"
    );
    sqlx::query_as(&sql).bind(topic_id).fetch_all(pool).await
}

pub async fn read_entry_ids(
    pool: &PgPool,
    entry_ids: &[i64],
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT discussion_entry_id FROM discussion_entry_participants \
         WHERE user_id = $1 AND discussion_entry_id = ANY($2) AND workflow_state = 'read'",
    )
    .bind(user_id)
    .bind(entry_ids)
    .fetch_all(pool)
    .await
}

pub async fn forced_read_state_entry_ids(
    pool: &PgPool,
    entry_ids: &[i64],
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT discussion_entry_id FROM discussion_entry_participants \
         WHERE user_id = $1 AND discussion_entry_id = ANY($2) AND forced_read_state = TRUE",
    )
    .bind(user_id)
    .bind(entry_ids)
    .fetch_all(pool)
    .await
}

pub async fn entry_ratings(
    pool: &PgPool,
    entry_ids: &[i64],
    user_id: i64,
) -> Result<Vec<(i64, i32)>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT discussion_entry_id, rating FROM discussion_entry_participants \
         WHERE user_id = $1 AND discussion_entry_id = ANY($2) AND rating IS NOT NULL",
    )
    .bind(user_id)
    .bind(entry_ids)
    .fetch_all(pool)
    .await
}

pub async fn enrollment_states_for_users_in_course(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, String, String, Option<String>)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT e.user_id, e.type, e.workflow_state, es.state \
         FROM enrollments e \
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = ANY($2)",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Read state / subscription / rating writes
// ---------------------------------------------------------------------------

pub async fn update_stream_item_read_state(
    pool: &PgPool,
    asset_type: &str,
    asset_id: i64,
    user_id: i64,
    new_state: &str,
) -> Result<(), sqlx::Error> {
    // `StreamItem.update_read_state_for_asset`: the asset's stream item,
    // then its instance on the user's shard.
    let item: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM stream_items WHERE asset_type = $1 AND asset_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(asset_type)
    .bind(asset_id)
    .fetch_optional(pool)
    .await?;
    let Some(item) = item else { return Ok(()) };
    let mut tx = crate::shards::begin_translated(pool, user_id).await?;
    sqlx::query(
        "UPDATE stream_item_instances SET workflow_state = $1 \
         WHERE id = (SELECT id FROM stream_item_instances \
                     WHERE user_id = $2 AND stream_item_id = $3 ORDER BY id LIMIT 1)",
    )
    .bind(new_state)
    .bind(user_id)
    .bind(item)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub async fn has_context_module_tag(
    pool: &PgPool,
    topic_id: i64,
    assignment_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM content_tags \
            WHERE tag_type = 'context_module' AND workflow_state <> 'deleted' \
              AND ((content_type = 'DiscussionTopic' AND content_id = $1) \
                   OR ($2::bigint IS NOT NULL AND content_type = 'Assignment' AND content_id = $2)) \
         )",
    )
    .bind(topic_id)
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub struct TopicParticipantUpsert<'a> {
    pub topic_id: i64,
    pub user_id: i64,
    pub root_account_id: i64,
    pub default_unread_count: i32,
    pub default_subscribed: bool,
    pub summary_enabled: bool,
    pub new_state: Option<&'a str>,
    pub offset: i32,
    pub new_count: Option<i32>,
    pub subscribed: Option<bool>,
    pub now: NaiveDateTime,
}

pub async fn upsert_topic_participant(
    pool: &PgPool,
    u: &TopicParticipantUpsert<'_>,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, u.topic_id).await?;
    save_topic_participant(&mut tx, u, false).await?;
    tx.commit().await
}

/// DiscussionTopic.unique_constraint_retry: each try runs in a savepoint. When a
/// concurrent request inserts the same (topic, user) row first, the first try
/// fails on the unique index and the second finds that row and updates it.
async fn save_topic_participant(
    conn: &mut sqlx::PgConnection,
    u: &TopicParticipantUpsert<'_>,
    skip_unchanged_count: bool,
) -> Result<(), sqlx::Error> {
    let mut sp = sqlx::Connection::begin(&mut *conn).await?;
    match save_topic_participant_once(&mut sp, u, skip_unchanged_count).await {
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => sp.rollback().await?,
        r => {
            r?;
            return sp.commit().await;
        }
    }
    let mut sp = sqlx::Connection::begin(&mut *conn).await?;
    save_topic_participant_once(&mut sp, u, skip_unchanged_count).await?;
    sp.commit().await
}

async fn save_topic_participant_once(
    conn: &mut sqlx::PgConnection,
    u: &TopicParticipantUpsert<'_>,
    skip_unchanged_count: bool,
) -> Result<(), sqlx::Error> {
    let existing: Option<(i64, i32, String, Option<bool>)> = sqlx::query_as(
        "SELECT id, unread_entry_count, workflow_state, subscribed \
         FROM discussion_topic_participants \
         WHERE discussion_topic_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(u.topic_id)
    .bind(u.user_id)
    .fetch_optional(&mut *conn)
    .await?;

    if let Some((id, mut count, mut state, mut sub)) = existing {
        if skip_unchanged_count && u.new_count == Some(count) {
            return Ok(());
        }
        if let Some(ns) = u.new_state {
            state = ns.to_string();
        }
        if u.offset != 0 {
            count += u.offset;
        }
        if let Some(nc) = u.new_count {
            count = nc;
        }
        if count < 0 {
            count = 0;
        }
        if let Some(s) = u.subscribed {
            sub = Some(s);
        }
        sqlx::query(
            "UPDATE discussion_topic_participants \
             SET workflow_state = $1, unread_entry_count = $2, subscribed = $3, updated_at = $4 \
             WHERE id = $5",
        )
        .bind(&state)
        .bind(count)
        .bind(sub)
        .bind(u.now)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    } else {
        let state = u.new_state.unwrap_or("unread");
        let mut count = u.new_count.unwrap_or(u.default_unread_count + u.offset);
        if count < 0 {
            count = 0;
        }
        let sub = u.subscribed.unwrap_or(u.default_subscribed);
        sqlx::query(
            "INSERT INTO discussion_topic_participants \
             (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
              root_account_id, created_at, updated_at, sort_order, summary_enabled, \
              show_pinned_entries, has_unread_pinned_entry) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $7, 'inherit', $8, TRUE, FALSE)",
        )
        .bind(u.topic_id)
        .bind(u.user_id)
        .bind(count)
        .bind(state)
        .bind(sub)
        .bind(u.root_account_id)
        .bind(u.now)
        .bind(u.summary_enabled)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// DiscussionEntryParticipant.upsert_for_root_entry_and_descendants and
/// DiscussionTopic.update_or_create_participant share the mutation transaction.
/// Count all read participants, including entries deleted since they were read.
pub async fn mark_thread(
    pool: &PgPool,
    root_entry_id: i64,
    read: bool,
    mut u: TopicParticipantUpsert<'_>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_entry_id).await?;
    let stored_root = scope.stored(root_entry_id)?;
    let stored_user = scope.stored(u.user_id)?;
    let stored_ra = scope.stored(u.root_account_id)?;
    let stored_topic = scope.stored(u.topic_id)?;
    sqlx::query(
        "INSERT INTO discussion_entry_participants
             (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, forced_read_state)
         SELECT id, $2, $3, $4, $5, TRUE FROM discussion_entries
         WHERE (id = $1 OR root_entry_id = $1) AND workflow_state <> 'deleted'
         ORDER BY id
         ON CONFLICT (discussion_entry_id, user_id) DO UPDATE
         SET forced_read_state = TRUE, workflow_state = EXCLUDED.workflow_state, read_at = EXCLUDED.read_at
         WHERE (discussion_entry_participants.forced_read_state, discussion_entry_participants.workflow_state,
                discussion_entry_participants.read_at) IS DISTINCT FROM (TRUE, EXCLUDED.workflow_state, EXCLUDED.read_at)",
    )
    .bind(stored_root)
    .bind(stored_user)
    .bind(stored_ra)
    .bind(if read { "read" } else { "unread" })
    .bind(read.then_some(u.now))
    .execute(&mut *scope.tx)
    .await?;
    let count: i32 = sqlx::query_scalar(
        "SELECT (COUNT(*) FILTER (WHERE e.workflow_state <> 'deleted') - COUNT(p.id))::integer
         FROM discussion_entries e
         LEFT JOIN discussion_entry_participants p
           ON p.discussion_entry_id = e.id AND p.user_id = $2 AND p.workflow_state = 'read'
         WHERE e.discussion_topic_id = $1",
    )
    .bind(stored_topic)
    .bind(stored_user)
    .fetch_one(&mut *scope.tx)
    .await?;
    u.topic_id = stored_topic;
    u.user_id = stored_user;
    u.root_account_id = stored_ra;
    u.new_count = Some(count);
    save_topic_participant(&mut scope.tx, &u, true).await?;
    scope.tx.commit().await
}

/// Upserts one `discussion_entry_participants` row for `mark_entry_read` / `mark_entry_unread`.
/// Returns `true` if the row was inserted or updated.
pub async fn upsert_entry_read_state(
    pool: &PgPool,
    entry_id: i64,
    user_id: i64,
    root_account_id: i64,
    new_state: &str,
    forced: Option<bool>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, entry_id).await?;
    let stored_entry = scope.stored(entry_id)?;
    let stored_user = scope.stored(user_id)?;
    let stored_ra = scope.stored(root_account_id)?;
    let read_at = (new_state == "read").then_some(now);
    let res = if let Some(f) = forced {
        sqlx::query(
            "INSERT INTO discussion_entry_participants \
             (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, forced_read_state, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $7) \
             ON CONFLICT (discussion_entry_id, user_id) \
             DO UPDATE SET workflow_state = EXCLUDED.workflow_state, \
                           read_at = EXCLUDED.read_at, \
                           forced_read_state = EXCLUDED.forced_read_state, \
                           updated_at = EXCLUDED.updated_at \
             WHERE (discussion_entry_participants.workflow_state, discussion_entry_participants.forced_read_state) \
                   IS DISTINCT FROM (EXCLUDED.workflow_state, EXCLUDED.forced_read_state)",
        )
        .bind(stored_entry)
        .bind(stored_user)
        .bind(stored_ra)
        .bind(new_state)
        .bind(read_at)
        .bind(f)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?
    } else {
        sqlx::query(
            "INSERT INTO discussion_entry_participants \
             (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $6) \
             ON CONFLICT (discussion_entry_id, user_id) \
             DO UPDATE SET workflow_state = EXCLUDED.workflow_state, \
                           read_at = EXCLUDED.read_at, \
                           updated_at = EXCLUDED.updated_at \
             WHERE discussion_entry_participants.workflow_state IS DISTINCT FROM EXCLUDED.workflow_state",
        )
        .bind(stored_entry)
        .bind(stored_user)
        .bind(stored_ra)
        .bind(new_state)
        .bind(read_at)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?
    };
    scope.tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

/// `DiscussionTopic#update_participants_read_state` for the entries:
/// `update_all` for a plain "unread", else
/// `DiscussionEntryParticipant.upsert_for_topic`, whose insert leaves the
/// timestamps to the column defaults and whose update sets only the given
/// columns, where they change.
pub async fn bulk_mark_topic_entries_read_state(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    root_account_id: i64,
    new_state: &str,
    forced: Option<bool>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let stored_topic = scope.stored(topic_id)?;
    let stored_user = scope.stored(user_id)?;
    let stored_ra = scope.stored(root_account_id)?;
    if new_state == "unread" && forced.is_none() {
        sqlx::query(
            "UPDATE discussion_entry_participants \
             SET workflow_state = 'unread' \
             WHERE user_id = $1 \
               AND discussion_entry_id IN (SELECT id FROM discussion_entries WHERE discussion_topic_id = $2) \
               AND workflow_state <> 'unread'",
        )
        .bind(stored_user)
        .bind(stored_topic)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
        return Ok(());
    }
    let read_at = (new_state == "read").then_some(now);
    if let Some(f) = forced {
        sqlx::query(
            "INSERT INTO discussion_entry_participants \
             (discussion_entry_id, user_id, root_account_id, workflow_state, read_at, forced_read_state) \
             SELECT id, $2, $3, $4, $5, $6 \
             FROM discussion_entries \
             WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted' \
             ORDER BY id \
             ON CONFLICT (discussion_entry_id, user_id) \
             DO UPDATE SET forced_read_state = $6, workflow_state = $4, read_at = $5 \
             WHERE (discussion_entry_participants.forced_read_state, discussion_entry_participants.workflow_state, \
                    discussion_entry_participants.read_at) \
                   IS DISTINCT FROM ($6, $4::varchar, $5::timestamp)",
        )
        .bind(stored_topic)
        .bind(stored_user)
        .bind(stored_ra)
        .bind(new_state)
        .bind(read_at)
        .bind(f)
        .execute(&mut *scope.tx)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO discussion_entry_participants \
             (discussion_entry_id, user_id, root_account_id, workflow_state, read_at) \
             SELECT id, $2, $3, $4, $5 \
             FROM discussion_entries \
             WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted' \
             ORDER BY id \
             ON CONFLICT (discussion_entry_id, user_id) \
             DO UPDATE SET workflow_state = $4, read_at = $5 \
             WHERE (discussion_entry_participants.workflow_state, discussion_entry_participants.read_at) \
                   IS DISTINCT FROM ($4::varchar, $5::timestamp)",
        )
        .bind(stored_topic)
        .bind(stored_user)
        .bind(stored_ra)
        .bind(new_state)
        .bind(read_at)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// `DiscussionEntry#change_rating`. Updates `discussion_entry_participants` and
/// `discussion_entries.rating_count` / `rating_sum`. Returns `true` if rating changed.
pub async fn change_entry_rating(
    pool: &PgPool,
    entry_id: i64,
    user_id: i64,
    root_account_id: i64,
    new_rating: i32,
    _now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, entry_id).await?;
    // Lock entry row like `lock!` in Ruby
    let _locked: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM discussion_entries WHERE id = $1 FOR UPDATE")
            .bind(entry_id)
            .fetch_optional(&mut *tx)
            .await?;

    let old_rating: Option<i32> = sqlx::query_scalar(
        "SELECT rating FROM discussion_entry_participants \
         WHERE discussion_entry_id = $1 AND user_id = $2",
    )
    .bind(entry_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();

    if old_rating == Some(new_rating) {
        tx.rollback().await?;
        return Ok(false);
    }

    // (no ON CONFLICT: a translated tx writes through views; the entry row
    // lock above serializes raters)
    // `upsert_for_entries`: raw SQL, so the timestamps are the database
    // clock and an update leaves `updated_at` alone
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM discussion_entry_participants WHERE discussion_entry_id = $1 AND user_id = $2",
    )
    .bind(entry_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = existing {
        sqlx::query("UPDATE discussion_entry_participants SET rating = $2 WHERE id = $1 AND rating IS DISTINCT FROM $2")
            .bind(id)
            .bind(new_rating)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query(
            "INSERT INTO discussion_entry_participants \
             (discussion_entry_id, user_id, root_account_id, workflow_state, rating, created_at, updated_at) \
             VALUES ($1, $2, $3, 'unread', $4, now(), now())",
        )
        .bind(entry_id)
        .bind(user_id)
        .bind(root_account_id)
        .bind(new_rating)
        .execute(&mut *tx)
        .await?;
    }

    let count_delta: i32 = 1 - if old_rating.is_some() { 1 } else { 0 };
    let sum_delta: i32 = new_rating - old_rating.unwrap_or(0);
    sqlx::query(
        "UPDATE discussion_entries \
         SET rating_count = COALESCE(rating_count, 0) + $1, \
             rating_sum = COALESCE(rating_sum, 0) + $2 \
         WHERE id = $3",
    )
    .bind(count_delta)
    .bind(sum_delta)
    .bind(entry_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// External feeds
// ---------------------------------------------------------------------------

pub async fn list_external_feeds(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ExternalFeedRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM external_feeds WHERE context_type = $1 AND context_id = $2",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await?;

    let rows: Vec<ExternalFeedRow> = sqlx::query_as(
        "SELECT id, user_id, context_id, context_type, title, url, header_match, \
                created_at, updated_at, verbosity \
         FROM external_feeds \
         WHERE context_type = $1 AND context_id = $2 \
         ORDER BY id ASC LIMIT $3 OFFSET $4",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

pub async fn external_feed_entries_counts(
    pool: &PgPool,
    feed_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if feed_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT external_feed_id, COUNT(*)::bigint \
         FROM external_feed_entries \
         WHERE external_feed_id = ANY($1) \
         GROUP BY external_feed_id",
    )
    .bind(feed_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn find_external_feed(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    feed_id: i64,
) -> Result<Option<ExternalFeedRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, context_id, context_type, title, url, header_match, \
                created_at, updated_at, verbosity \
         FROM external_feeds \
         WHERE context_type = $1 AND context_id = $2 AND id = $3 LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(feed_id)
    .fetch_optional(pool)
    .await
}

pub async fn external_feed_duplicate_exists(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    url: &str,
    verbosity: &str,
    header_match: Option<&str>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM external_feeds \
            WHERE context_type = $1 AND context_id = $2 \
              AND url = $3 AND verbosity = $4 \
              AND header_match IS NOT DISTINCT FROM $5 \
         )",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(url)
    .bind(verbosity)
    .bind(header_match)
    .fetch_one(pool)
    .await
}

pub async fn create_external_feed(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
    url: &str,
    header_match: Option<&str>,
    verbosity: &str,
    now: NaiveDateTime,
) -> Result<ExternalFeedRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO external_feeds \
         (user_id, context_id, context_type, consecutive_failures, refresh_at, url, \
          header_match, verbosity, created_at, updated_at) \
         VALUES ($1, $2, $3, 0, $7, $4, $5, $6, $7, $7) \
         RETURNING id, user_id, context_id, context_type, title, url, header_match, \
                   created_at, updated_at, verbosity",
    )
    .bind(user_id)
    .bind(context_id)
    .bind(context_type)
    .bind(url)
    .bind(header_match)
    .bind(verbosity)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn destroy_external_feed(
    pool: &PgPool,
    feed_id: i64,
) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let entries_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM external_feed_entries WHERE external_feed_id = $1",
    )
    .bind(feed_id)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM external_feed_entries WHERE external_feed_id = $1")
        .bind(feed_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE discussion_topics SET external_feed_id = NULL WHERE external_feed_id = $1")
        .bind(feed_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM external_feeds WHERE id = $1")
        .bind(feed_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(entries_count)
}

// ---------------------------------------------------------------------------
// Insights
// ---------------------------------------------------------------------------

pub async fn latest_insight(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Option<InsightRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, discussion_topic_id, user_id, workflow_state, created_at \
         FROM discussion_topic_insights \
         WHERE discussion_topic_id = $1 \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await
}

pub async fn processed_insight_entries(
    pool: &PgPool,
    topic_id: i64,
    insight_id: i64,
    locale: &str,
) -> Result<Vec<InsightEntryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (ie.discussion_entry_id) \
                ie.id, ie.discussion_topic_insight_id, ie.discussion_entry_id, \
                de.workflow_state AS entry_workflow_state, \
                de.user_id AS entry_user_id, \
                dev.message AS version_message, \
                dev.updated_at AS version_updated_at, \
                u.short_name AS user_short_name, \
                u.name AS user_name, \
                ie.ai_evaluation::text AS ai_evaluation_text, \
                ie.ai_evaluation_human_reviewer_id, \
                ie.ai_evaluation_human_feedback_liked, \
                ie.ai_evaluation_human_feedback_disliked, \
                ie.ai_evaluation_human_feedback_notes \
         FROM discussion_topic_insight_entries ie \
         JOIN discussion_entries de ON de.id = ie.discussion_entry_id \
         JOIN discussion_entry_versions dev ON dev.id = ie.discussion_entry_version_id \
         LEFT JOIN users u ON u.id = de.user_id \
         WHERE ie.discussion_topic_id = $1 \
           AND ie.locale = $2 \
           AND (de.workflow_state <> 'deleted' OR ie.discussion_topic_insight_id = $3) \
         ORDER BY ie.discussion_entry_id ASC, ie.created_at DESC",
    )
    .bind(topic_id)
    .bind(locale)
    .bind(insight_id)
    .fetch_all(pool)
    .await
}

pub async fn topic_student_root_entries_count(
    pool: &PgPool,
    topic_id: i64,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*)::bigint \
         FROM discussion_entries de \
         WHERE de.discussion_topic_id = $1 \
           AND de.parent_id IS NULL \
           AND de.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM enrollments e \
               WHERE e.course_id = $2 AND e.user_id = de.user_id \
                 AND e.workflow_state = 'active' AND e.type = 'StudentEnrollment' \
           )",
    )
    .bind(topic_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Writes for entries, topics, reorder, destroy
// ---------------------------------------------------------------------------

pub async fn update_entry_message(
    pool: &PgPool,
    entry_id: i64,
    topic_id: i64,
    editor_id: i64,
    root_account_id: i64,
    old_message: Option<&str>,
    old_updated_at: NaiveDateTime,
    new_message: Option<&str>,
    remove_attachment: bool,
    now: NaiveDateTime,
) -> Result<EntryRow, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, entry_id).await?;
    // `message` is only assigned when the param came in
    let message_changed = new_message.is_some_and(|m| old_message != Some(m));

    let sql = format!(
        "UPDATE discussion_entries \
         SET message = COALESCE($1, message), \
             editor_id = $2, \
             attachment_id = CASE WHEN $3 THEN NULL ELSE attachment_id END, \
             edited_at = CASE WHEN $4 THEN $5 ELSE edited_at END, \
             updated_at = $5 \
         WHERE id = $6 \
         RETURNING {ENTRY_COLS}"
    );
    let updated: EntryRow = sqlx::query_as(&sql)
        .bind(new_message)
        .bind(editor_id)
        .bind(remove_attachment)
        .bind(message_changed)
        .bind(now)
        .bind(entry_id)
        .fetch_one(&mut *tx)
        .await?;

    if message_changed {
        let max_ver: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(version) FROM discussion_entry_versions WHERE discussion_entry_id = $1",
        )
        .bind(entry_id)
        .fetch_one(&mut *tx)
        .await?;

        let mut next_ver = max_ver.unwrap_or(0);
        if max_ver.is_none() && old_message.is_some() {
            next_ver = 1;
            sqlx::query(
                "INSERT INTO discussion_entry_versions \
                 (discussion_entry_id, root_account_id, user_id, version, message, created_at, updated_at) \
                 VALUES ($1, $2, $3, 1, $4, $5, $5)",
            )
            .bind(entry_id)
            .bind(root_account_id)
            .bind(editor_id)
            .bind(old_message)
            .bind(old_updated_at)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "INSERT INTO discussion_entry_versions \
             (discussion_entry_id, root_account_id, user_id, version, message, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $6)",
        )
        .bind(entry_id)
        .bind(root_account_id)
        .bind(editor_id)
        .bind(next_ver + 1)
        .bind(updated.message.as_deref())
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }

    // `update_discussion`: touch the topic and its root topic
    sqlx::query(
        "UPDATE discussion_topics SET updated_at = $1 \
         WHERE id = $2 OR id = (SELECT root_topic_id FROM discussion_topics WHERE id = $2)",
    )
        .bind(now)
        .bind(topic_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(updated)
}

pub async fn soft_delete_entry(
    pool: &PgPool,
    entry_id: i64,
    topic_id: i64,
    editor_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, entry_id).await?;
    sqlx::query(
        "UPDATE discussion_entries \
         SET workflow_state = 'deleted', deleted_at = $1, editor_id = $2, updated_at = $1 \
         WHERE id = $3",
    )
    .bind(now)
    .bind(editor_id)
    .bind(entry_id)
    .execute(&mut *tx)
    .await?;

    // `decrement_unread_counts_for_this_entry`: an `update_all` for participants
    // who hadn't read this entry, so no `updated_at`
    sqlx::query(
        "UPDATE discussion_topic_participants \
         SET unread_entry_count = unread_entry_count - 1 \
         WHERE discussion_topic_id = $1 \
           AND user_id NOT IN ( \
               SELECT user_id FROM discussion_entry_participants \
               WHERE discussion_entry_id = $2 AND workflow_state = 'read' \
           )",
    )
    .bind(topic_id)
    .bind(entry_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE discussion_topics SET updated_at = $1
         WHERE id = $2 OR id = (SELECT root_topic_id FROM discussion_topics WHERE id = $2)",
    )
        .bind(now)
        .bind(topic_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

/// `DiscussionEntry#update_topic_subscription` after a delete: an author with no
/// active entry left and no admin enrollment in `course_id` who is explicitly
/// subscribed gets `subscribed = false` (`subscribed?` is already false otherwise).
pub async fn unsubscribe_author_without_posts(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    course_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, topic_id).await?;
    sqlx::query(
        "UPDATE discussion_topic_participants SET subscribed = FALSE, updated_at = $4 \
         WHERE discussion_topic_id = $1 AND user_id = $2 AND subscribed \
           AND NOT EXISTS (SELECT 1 FROM discussion_entries \
                           WHERE discussion_topic_id = $1 AND user_id = $2 AND workflow_state = 'active') \
           AND NOT EXISTS (SELECT 1 FROM enrollments \
                           WHERE course_id = $3 AND user_id = $2 AND workflow_state <> 'deleted' \
                             AND type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment'))",
    )
    .bind(topic_id)
    .bind(user_id)
    .bind(course_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
    .map(drop)
}

/// `ContentTag.delete_for` searches both polymorphic associations.
pub async fn topic_content_tag_ids(
    pool: &PgPool,
    topic_id: i64,
    class_name: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM content_tags
         WHERE (content_type = $2 AND content_id = $1)
            OR (context_type = $2 AND context_id = $1)
         ORDER BY id",
    )
    .bind(topic_id)
    .bind(class_name)
    .fetch_all(pool)
    .await
}

/// What `Course#lock_all_announcements?` reads: the course's settings, its
/// account, and `homeroom_course`.
pub async fn course_announcement_lock_facts(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<(Option<String>, i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT settings, account_id, COALESCE(homeroom_course, FALSE) FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `respect_context_lock_rules` on an announcement's save: `locked = true`.
pub async fn lock_topic(pool: &PgPool, topic_id: i64) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, topic_id).await?;
    sqlx::query("UPDATE discussion_topics SET locked = TRUE WHERE id = $1")
        .bind(topic_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// `default_values` on a topic's save: a group-set topic's
/// `subtopics_refreshed_at ||= Time.zone.parse("Jan 1 2000")`. Answers the saved value.
pub async fn default_subtopics_refreshed_at(
    pool: &PgPool,
    topic_id: i64,
    at: NaiveDateTime,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, topic_id).await?;
    let at: Option<Option<NaiveDateTime>> = sqlx::query_scalar(
        "UPDATE discussion_topics SET subtopics_refreshed_at = CASE WHEN group_category_id IS NULL \
           THEN subtopics_refreshed_at ELSE COALESCE(subtopics_refreshed_at, $2) END \
         WHERE id = $1 RETURNING subtopics_refreshed_at",
    )
    .bind(topic_id)
    .bind(at)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(at.flatten())
}

/// Soft-deletes a non-graded, non-child-having, non-tagged topic (`DiscussionTopic#destroy`).
///
/// Mirrors `DiscussionTopic#destroy` + its `after_save` callbacks:
/// - `discussion_topic_section_visibilities.update_all(workflow_state: "deleted")`
/// - `discussion_topics.workflow_state = 'deleted'`, `deleted_at = now`, `updated_at = now`
/// - `PlannerOverride.update_for(self)` (`workflow_state = 'deleted'`)
/// - `SmartSearchable#delete_embeddings` (`discussion_topic_embeddings`)
/// - `SendToStream#clear_stream_items_on_destroy` (`stream_item_instances` + `stream_items`,
///   inline when `delete_stream_items_inline` is true — matching `delay_if_production` in test/dev)
/// - `after_save :touch_context` (`courses.updated_at` / `groups.updated_at`)
pub async fn soft_delete_topic(
    pool: &PgPool,
    topic_id: i64,
    context_type: &str,
    context_id: i64,
    class_name: &str,
    delete_stream_items_inline: bool,
    now: NaiveDateTime,
) -> Result<TopicRow, sqlx::Error> {
    soft_delete_topic_after_stream_update(
        pool, topic_id, context_type, context_id, class_name, delete_stream_items_inline, &[], now,
    ).await
}

/// When an Announcement receives a default title on its final save,
/// its update callback regenerates instances for the existing stream item.
/// The destroy callback clears the older instances, not the regenerated set.
pub async fn soft_delete_topic_after_stream_update(
    pool: &PgPool,
    topic_id: i64,
    context_type: &str,
    context_id: i64,
    class_name: &str,
    delete_stream_items_inline: bool,
    regenerated: &[i64],
    now: NaiveDateTime,
) -> Result<TopicRow, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, topic_id).await?;

    sqlx::query(
        "UPDATE discussion_topic_section_visibilities \
         SET workflow_state = 'deleted' \
         WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .execute(&mut *tx)
    .await?;

    let sql = format!(
        "UPDATE discussion_topics \
         SET workflow_state = 'deleted', deleted_at = $1, updated_at = $1, context_code = $3, \
             old_assignment_id = COALESCE(assignment_id, old_assignment_id), \
             edited_at = CASE WHEN type = 'Announcement' AND title IS NULL THEN $1 ELSE edited_at END, \
             title = CASE WHEN type = 'Announcement' THEN COALESCE(title, 'No Title') ELSE title END \
         WHERE id = $2 RETURNING {TOPIC_COLS}"
    );
    let row: TopicRow = sqlx::query_as(&sql)
        .bind(now)
        .bind(topic_id)
        .bind(format!("{}_{}", context_type.to_ascii_lowercase(), context_id))
        .fetch_one(&mut *tx)
        .await?;

    sqlx::query(
        "UPDATE planner_overrides \
         SET workflow_state = 'deleted' \
         WHERE plannable_id = $1 AND plannable_type = $2",
    )
    .bind(topic_id)
    .bind(class_name)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM discussion_topic_embeddings WHERE discussion_topic_id = $1")
        .bind(topic_id)
        .execute(&mut *tx)
        .await?;

    if delete_stream_items_inline {
        // `destroy_stream_item_instances` deletes on the request (login)
        // shard: a remote topic's instances on its own shard stay behind.
        if canvas_core::id::GlobalId(topic_id).shard() == 0 {
            sqlx::query(
                "DELETE FROM stream_item_instances \
                 WHERE NOT (user_id = ANY($2)) AND stream_item_id IN ( \
                     SELECT id FROM stream_items \
                     WHERE asset_type = 'DiscussionTopic' AND asset_id = $1 \
                 )",
            )
            .bind(topic_id)
            .bind(regenerated)
            .execute(&mut *tx)
            .await?;
        } else {
            let item_ids: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $1",
            )
            .bind(topic_id)
            .fetch_all(&mut *tx)
            .await?;
            let mut login = crate::shards::begin_write(pool).await?;
            sqlx::query("DELETE FROM stream_item_instances WHERE NOT (user_id = ANY($2)) AND stream_item_id = ANY($1)")
                .bind(&item_ids)
                .bind(regenerated)
                .execute(&mut *login)
                .await?;
            login.commit().await?;
        }

        sqlx::query(
            "DELETE FROM stream_items \
             WHERE asset_type = 'DiscussionTopic' AND asset_id = $1",
        )
        .bind(topic_id)
        .execute(&mut *tx)
        .await?;
    }

    match context_type {
        "Course" => {
            sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(context_id)
                .execute(&mut *tx)
                .await?;
        }
        "Group" => {
            sqlx::query("UPDATE groups SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(context_id)
                .execute(&mut *tx)
                .await?;
        }
        _ => {}
    }

    tx.commit().await?;
    Ok(row)
}

pub async fn reorder_pinned_topics(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    order_ids: &[i64],
    _now: NaiveDateTime,
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    let existing: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 \
           AND workflow_state <> 'deleted' AND type IS NULL AND pinned = TRUE \
           AND id = ANY($3)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(order_ids)
    .fetch_all(pool)
    .await?;

    if existing.len() != order_ids.len() {
        return Ok(None);
    }

    // acts_as_list `update_order`: one UPDATE over the list scope (context +
    // pinned, any type or state) whose CASE matches the raw request ids
    // against the ids stored on the context's shard, then shifts every row at
    // or above each moved row's old position. On a remote shard the global
    // request ids never match, so only the shifts apply, as in Rails.
    let mut done: Vec<i64> = Vec::new();
    for id in order_ids {
        if *id > 0 && !done.contains(id) {
            done.push(*id);
        }
    }
    let list: Vec<(i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, position FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 AND pinned = TRUE",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await?;
    let shard = canvas_core::id::GlobalId(context_id).shard();
    let stored_id = |id: i64| {
        if canvas_core::id::GlobalId(id).shard() == shard { canvas_core::id::GlobalId(id).local() } else { id }
    };
    let moving: Vec<i32> = list
        .iter()
        .filter(|(id, _)| done.contains(id))
        .filter_map(|(_, p)| *p)
        .collect();
    let mut tx = crate::shards::begin_translated(pool, context_id).await?;
    for (id, position) in &list {
        let by_id = done.iter().position(|r| *r == stored_id(*id)).map(|i| (i + 1) as i32);
        let by_shift = position.and_then(|p| {
            moving.iter().enumerate().find(|(_, m)| p <= **m).map(|(k, _)| p + (moving.len() - k) as i32)
        });
        let Some(new_pos) = by_id.or(by_shift) else { continue };
        sqlx::query("UPDATE discussion_topics SET position = $1 WHERE id = $2")
            .bind(new_pos)
            .bind(*id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    let new_order: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 \
           AND workflow_state <> 'deleted' AND type IS NULL AND pinned = TRUE \
         ORDER BY position ASC, created_at DESC, id DESC",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(new_order))
}

pub async fn any_active_notifications(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM notifications)")
        .fetch_one(pool)
        .await
}

/// Checks if a topic has any child topics or stream items or smart search triggers
/// that need Ruby callbacks on delete.
/// `child_topics`: every topic under `root_id`, deleted ones included.
pub async fn all_child_topics(pool: &PgPool, root_id: i64) -> Result<Vec<TopicRow>, sqlx::Error> {
    let sql = format!("SELECT {TOPIC_COLS} FROM discussion_topics WHERE root_topic_id = $1 ORDER BY id");
    sqlx::query_as(&sql).bind(root_id).fetch_all(pool).await
}

pub async fn topic_has_child_topics(pool: &PgPool, topic_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM discussion_topics WHERE root_topic_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_active_observers(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM enrollments \
            WHERE course_id = $1 AND workflow_state = 'active' \
              AND type = 'ObserverEnrollment' AND associated_user_id IS NOT NULL \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn user_name_by_id(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

/// Check if an account/course has any active external tools or LTI asset processors on discussions.
pub async fn max_pinned_position(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    is_announcement: bool,
) -> Result<i32, sqlx::Error> {
    let pos: Option<i32> = if is_announcement {
        sqlx::query_scalar(
            "SELECT MAX(position) FROM discussion_topics \
             WHERE context_type = $1 AND context_id = $2 AND type = 'Announcement'",
        )
        .bind(context_type)
        .bind(context_id)
        .fetch_one(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT MAX(position) FROM discussion_topics \
             WHERE context_type = $1 AND context_id = $2 AND pinned = TRUE",
        )
        .bind(context_type)
        .bind(context_id)
        .fetch_one(pool)
        .await?
    };
    Ok(pos.unwrap_or(0))
}

pub async fn authored_topic_ids(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 \
           AND user_id = $3 AND workflow_state <> 'deleted'",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct A11yScanRow {
    pub id: i64,
    pub course_id: i64,
    pub announcement_id: Option<i64>,
    pub resource_name: Option<String>,
    pub resource_workflow_state: String,
    pub resource_updated_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub error_message: Option<String>,
    pub issue_count: i32,
}

#[derive(Clone, Debug, FromRow)]
pub struct A11yIssueRow {
    pub id: i64,
    pub rule_type: String,
    pub node_path: Option<String>,
    pub workflow_state: String,
    pub metadata: String,
}

pub async fn find_pending_announcement_a11y_scan(
    conn: &mut sqlx::PgConnection,
    announcement_id: i64,
) -> Result<Option<A11yScanRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, announcement_id, resource_name, resource_workflow_state, \
                resource_updated_at, workflow_state, error_message, issue_count \
         FROM accessibility_resource_scans \
         WHERE announcement_id = $1 AND workflow_state IN ('queued', 'in_progress') \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(announcement_id)
    .fetch_optional(conn)
    .await
}

pub async fn upsert_announcement_a11y_scan(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    root_account_id: i64,
    topic: &TopicRow,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<A11yScanRow, sqlx::Error> {
    let res_state = if topic.workflow_state == "active" {
        "published"
    } else {
        "unpublished"
    };
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans \
         WHERE announcement_id = $1 ORDER BY id ASC LIMIT 1",
    )
    .bind(topic.id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE accessibility_resource_scans SET \
                course_id = $2, workflow_state = $3, resource_name = $4, \
                resource_workflow_state = $5, resource_updated_at = $6, \
                issue_count = 0, error_message = NULL, updated_at = $7 \
             WHERE id = $1 \
             RETURNING id, course_id, announcement_id, resource_name, resource_workflow_state, \
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(id)
        .bind(course_id)
        .bind(workflow_state)
        .bind(&topic.title)
        .bind(res_state)
        .bind(topic.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO accessibility_resource_scans \
                (course_id, root_account_id, announcement_id, workflow_state, resource_name, \
                 resource_workflow_state, resource_updated_at, issue_count, is_syllabus, \
                 created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 0, false, $8, $8) \
             RETURNING id, course_id, announcement_id, resource_name, resource_workflow_state, \
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(course_id)
        .bind(root_account_id)
        .bind(topic.id)
        .bind(workflow_state)
        .bind(&topic.title)
        .bind(res_state)
        .bind(topic.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

pub async fn delete_rescannable_a11y_issues(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM accessibility_issues \
         WHERE accessibility_resource_scan_id = $1 \
           AND workflow_state IN ('active', 'resolved')",
    )
    .bind(scan_id)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn count_active_course_a11y_issues(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM accessibility_issues \
         WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_one(conn)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_announcement_a11y_issue(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
    course_id: i64,
    root_account_id: i64,
    announcement_id: i64,
    rule_type: &str,
    node_path: &str,
    metadata_json: &str,
    now: NaiveDateTime,
) -> Result<A11yIssueRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO accessibility_issues \
            (accessibility_resource_scan_id, course_id, root_account_id, announcement_id, \
             rule_type, node_path, metadata, workflow_state, is_syllabus, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, 'active', false, $8, $8) \
         RETURNING id, rule_type, node_path, workflow_state, metadata::text AS metadata",
    )
    .bind(scan_id)
    .bind(course_id)
    .bind(root_account_id)
    .bind(announcement_id)
    .bind(rule_type)
    .bind(node_path)
    .bind(metadata_json)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn finish_announcement_a11y_scan(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
    workflow_state: &str,
    issue_count: i32,
    error_message: Option<&str>,
    now: NaiveDateTime,
) -> Result<A11yScanRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE accessibility_resource_scans SET \
            workflow_state = $2, issue_count = $3, error_message = $4, \
            closed_at = NULL, updated_at = $5 \
         WHERE id = $1 \
         RETURNING id, course_id, announcement_id, resource_name, resource_workflow_state, \
                   resource_updated_at, workflow_state, error_message, issue_count",
    )
    .bind(scan_id)
    .bind(workflow_state)
    .bind(issue_count)
    .bind(error_message)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn list_active_a11y_scan_issues(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
) -> Result<Vec<A11yIssueRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, rule_type, node_path, workflow_state, metadata::text AS metadata \
         FROM accessibility_issues \
         WHERE accessibility_resource_scan_id = $1 AND workflow_state = 'active' \
         ORDER BY id ASC",
    )
    .bind(scan_id)
    .fetch_all(conn)
    .await
}

/// `Accessibility::CourseStatisticCalculatorService.queue_calculation(course)` DB part.
/// Returns `Some(stat_id)` if transitioned to `'queued'` and needs a delayed job.
pub async fn upsert_and_queue_a11y_course_statistic(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, workflow_state FROM accessibility_course_statistics \
         WHERE course_id = $1 LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(&mut *conn)
    .await?;
    match existing {
        Some((_, state)) if state == "queued" || state == "in_progress" => Ok(None),
        Some((id, _)) => {
            sqlx::query(
                "UPDATE accessibility_course_statistics \
                 SET workflow_state = 'queued', updated_at = $2 WHERE id = $1",
            )
            .bind(id)
            .bind(now)
            .execute(conn)
            .await?;
            Ok(Some(id))
        }
        None => {
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO accessibility_course_statistics \
                    (course_id, root_account_id, workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, 'queued', $3, $3) RETURNING id",
            )
            .bind(course_id)
            .bind(root_account_id)
            .bind(now)
            .fetch_one(conn)
            .await?;
            Ok(Some(id))
        }
    }
}

#[derive(sqlx::FromRow)]
pub struct LatestSummary {
    pub id: i64,
    pub summary: String,
    pub user_input: Option<String>,
    pub raw_hash: Option<String>,
}

pub async fn find_latest_discussion_summary(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    llm_config_version: &str,
) -> Result<Option<LatestSummary>, sqlx::Error> {
    // Pick the latest summary even when its parent is missing.
    sqlx::query_as(
        "SELECT s.id, s.summary, s.user_input, p.dynamic_content_hash AS raw_hash \
         FROM discussion_topic_summaries s \
         LEFT JOIN discussion_topic_summaries p ON p.id = s.parent_id \
         WHERE s.discussion_topic_id = $1 AND s.user_id = $2 AND s.llm_config_version = $3 \
         ORDER BY s.created_at DESC LIMIT 1",
    )
    .bind(topic_id)
    .bind(user_id)
    .bind(llm_config_version)
    .fetch_optional(pool)
    .await
}

pub async fn user_is_course_instructor(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM enrollments \
            WHERE course_id = $1 AND user_id = $2 \
              AND workflow_state IN ('active', 'completed', 'invited', 'creation_pending') \
              AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn course_feed_uuid(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT uuid FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

/// Returns `(enrollment_uuid, enrollment_type)` for the user's primary active/completed enrollment in the course.
pub async fn user_course_enrollment_feed(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<(Option<String>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT uuid, type FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state IN ('active', 'completed', 'invited', 'creation_pending') \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn side_comment_count(pool: &PgPool, kind: &str, id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM discussion_topics \
         WHERE context_type = $2 AND context_id = $1 \
           AND workflow_state <> 'deleted' AND type IS NULL \
           AND discussion_type = 'side_comment'",
    )
    .bind(id)
    .bind(kind)
    .fetch_one(pool)
    .await
}

pub async fn course_has_grading_periods(
    pool: &PgPool,
    course_id: i64,
    enrollment_term_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let course_gp: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM grading_period_groups gpg \
            JOIN grading_periods gp ON gp.grading_period_group_id = gpg.id \
            WHERE gpg.course_id = $1 AND gpg.workflow_state = 'active' \
              AND gp.workflow_state = 'active' \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if course_gp {
        return Ok(true);
    }
    let Some(term_id) = enrollment_term_id else {
        return Ok(false);
    };
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM enrollment_terms et \
            JOIN grading_period_groups gpg ON gpg.id = et.grading_period_group_id \
            JOIN grading_periods gp ON gp.grading_period_group_id = gpg.id \
            WHERE et.id = $1 AND gpg.workflow_state = 'active' \
              AND gp.workflow_state = 'active' \
         )",
    )
    .bind(term_id)
    .fetch_one(pool)
    .await
}

pub async fn user_unfiled_folder_id(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM folders \
         WHERE context_type = 'User' AND context_id = $1 \
           AND full_name = 'my files/unfiled' AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_access(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    display_name: Option<&str>,
    membership_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let context_type = context_type.to_owned();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = asset_group_code.to_owned();
    let display_name = display_name.map(str::to_owned);
    let membership_type = membership_type.map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let context_type = context_type.as_str();
        let asset_code = crate::asset_access::local_asset_code(&asset_code);
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let display_name = display_name.as_deref();
        let membership_type = membership_type.as_deref();
        let existing: Option<(i64, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score FROM asset_user_accesses \
             WHERE user_id = $1 AND context_id = $2 AND context_type = $3 AND asset_code = $4 \
             ORDER BY id ASC LIMIT 1",
        )
        .bind(user_id)
        .bind(context_id)
        .bind(context_type)
        .bind(asset_code)
        .fetch_optional(pool)
        .await?;

        if let Some((id, view_score)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses \
                 SET view_score = $2, last_access = $3, updated_at = $3, \
                     membership_type = COALESCE(membership_type, $4) \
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
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses \
                 (asset_code, asset_group_code, user_id, context_id, context_type, \
                  last_access, created_at, updated_at, asset_category, view_score, \
                  action_level, display_name, membership_type, root_account_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $6, $6, $7, 1.0, 'view', $8, $9, $10) RETURNING id",
            )
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(context_id)?)
            .bind(context_type)
            .bind(now)
            .bind(asset_category)
            .bind(crate::asset_access::display_name(asset_code, crate::asset_access::default_shard_display_name(context_id, display_name)))
            .bind(membership_type)
            .bind(scope.stored(root_account_id)?)
            .fetch_one(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|id| crate::asset_access::record(id, false))
        }
    })
    .await
}

pub async fn topic_module_sequence_tag(
    pool: &PgPool,
    course_id: i64,
    topic_id: i64,
    root_topic_id: Option<i64>,
    assignment_id: Option<i64>,
    preferred_tag_id: Option<i64>,
) -> Result<Option<(String, i64, i64)>, sqlx::Error> {
    let mut topic_ids = vec![topic_id];
    if let Some(rt) = root_topic_id {
        topic_ids.push(rt);
    }
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT ct.id, ct.content_type, ct.content_id, ct.context_id \
         FROM content_tags ct \
         JOIN context_modules cm ON cm.id = ct.context_module_id \
         WHERE ct.context_type = 'Course' AND ct.context_id = $1 \
           AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted' \
           AND cm.workflow_state <> 'deleted' \
           AND ( \
             (ct.content_type = 'DiscussionTopic' AND ct.content_id = ANY($2)) \
             OR ($3::bigint IS NOT NULL AND ct.content_type = 'Assignment' AND ct.content_id = $3) \
           ) \
         ORDER BY cm.position ASC, ct.position ASC, ct.id ASC",
    )
    .bind(course_id)
    .bind(&topic_ids)
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;

    if rows.is_empty() {
        return Ok(None);
    }
    if let Some(pref) = preferred_tag_id {
        if let Some((_, ctype, cid, ctx_id)) = rows.iter().find(|r| r.0 == pref) {
            return Ok(Some((ctype.clone(), *cid, *ctx_id)));
        }
    }
    let (_, ctype, cid, ctx_id) = &rows[0];
    Ok(Some((ctype.clone(), *cid, *ctx_id)))
}

pub async fn course_enrollment_term_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT enrollment_term_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn course_has_post_grades_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM context_external_tools \
            WHERE workflow_state <> 'deleted' \
              AND settings LIKE '%post_grades%' \
              AND ((context_type = 'Course' AND context_id = $1) \
                   OR (context_type = 'Account' AND context_id = ANY($2))) \
         )",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

pub async fn course_allows_speed_grader(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let ws: Option<String> = sqlx::query_scalar("SELECT workflow_state FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?;
    Ok(ws.as_deref() != Some("deleted"))
}

/// The assignment fields a graded group topic's show page checks.
#[derive(Debug, sqlx::FromRow)]
pub struct GroupTopicAssignmentRow {
    pub context_id: i64,
    pub workflow_state: String,
    pub has_sub_assignments: bool,
    pub only_visible_to_overrides: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

pub async fn group_topic_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<GroupTopicAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.context_id, a.workflow_state, COALESCE(a.has_sub_assignments, false) AS has_sub_assignments, \
                COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides, a.unlock_at, a.lock_at \
         FROM assignments a WHERE a.id = $1 AND a.context_type = 'Course'",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn topic_assignment_meta(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(i64, bool, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT context_id, has_sub_assignments, grading_type, submission_types \
         FROM assignments WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// Announcement#bulk_insert_participants. Existing read and subscription
/// states are preserved if the user still has visibility.
async fn add_announcement_participants(
    scope: &mut crate::shards::WriteScope,
    stored_topic_id: i64,
    root_account_id: i64,
    others: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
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
        .bind(stored_topic_id)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .bind(scope.stored_slice(others)?)
        .execute(&mut *scope.tx)
        .await?;
    }

    Ok(())
}

pub async fn sync_announcement_participants(
    pool: &PgPool,
    topic_id: i64,
    root_account_id: i64,
    users: &[i64],
    remove_invisible: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    if remove_invisible {
        sqlx::query(
            "DELETE FROM discussion_topic_participants
             WHERE discussion_topic_id = $1 AND NOT (user_id = ANY($2))",
        )
        .bind(scope.stored(topic_id)?)
        .bind(scope.stored_slice(users)?)
        .execute(&mut *scope.tx)
        .await?;
    }
    let current: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM discussion_topic_participants WHERE discussion_topic_id = $1",
    )
    .bind(scope.stored(topic_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;
    let current = current.into_iter().map(|u| scope.returned(u)).collect::<Result<Vec<_>, _>>()?;
    let new: Vec<_> = users.iter().copied().filter(|u| !current.contains(u)).collect();
    let stored_topic = scope.stored(topic_id)?;
    add_announcement_participants(&mut scope, stored_topic, root_account_id, &new, now).await?;
    scope.tx.commit().await
}

pub async fn topic_in_unpublished_module(pool: &PgPool, topic_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM content_tags ct
            LEFT JOIN context_modules cm ON cm.id = ct.context_module_id
            WHERE ct.content_type = 'DiscussionTopic' AND ct.content_id = $1
              AND (ct.workflow_state = 'unpublished' OR cm.workflow_state = 'unpublished')
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

/// `Course#visibility_limited_to_course_sections?(user)`: every enrollment
/// `section_visibilities_for` keeps limits privileges to its section (true
/// with none). Only active temporary enrollments count.
pub async fn course_visibility_limited_to_sections(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (
           SELECT 1 FROM enrollments e
           WHERE e.course_id = $1 AND e.user_id = $2
             AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
             AND e.limit_privileges_to_course_section IS NOT TRUE
             AND (e.temporary_enrollment_source_user_id IS NULL OR EXISTS (
                SELECT 1 FROM enrollment_states es WHERE es.enrollment_id = e.id AND es.state = 'active'
             ))
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn course_visible_section_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    // `Course#course_section_visibility`: section-limited staff, and users whose every
    // enrollment is a student, test student or observer one, see their own sections.
    let rows: Vec<(Option<bool>, Option<i64>, String)> = sqlx::query_as(
        "SELECT limit_privileges_to_course_section, course_section_id, type \
         FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state IN ('active', 'completed', 'invited', 'creation_pending')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let restricted = |(lim, _, ty): &(Option<bool>, Option<i64>, String)| {
        lim.unwrap_or(false)
            || matches!(ty.as_str(), "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment")
    };
    if !rows.iter().all(restricted) {
        return Ok(None); // :all
    }
    let mut ids: Vec<i64> = rows.into_iter().filter_map(|(_, sid, _)| sid).collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(Some(ids))
}

pub async fn user_enrolled_section_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT course_section_id \
         FROM enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) \
           AND course_section_id IS NOT NULL \
           AND workflow_state IN ('active', 'completed', 'invited', 'creation_pending')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Child group topics matching `DiscussionTopicsController#groups_and_group_topics`.
/// Returns `(child_topic_id, group_id)` pairs.
pub async fn user_group_child_topics_for_redirect(
    pool: &PgPool,
    root_topic_id: i64,
    group_category_id: i64,
    assignment_id: Option<i64>,
    user_id: i64,
    read_as_admin: bool,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    let mut override_group_ids: Option<Vec<i64>> = None;
    if let Some(aid) = assignment_id {
        let ov_only: Option<bool> = sqlx::query_scalar(
            "SELECT only_visible_to_overrides FROM assignments \
             WHERE id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(aid)
        .fetch_optional(pool)
        .await?;
        if ov_only == Some(true) {
            let ids: Vec<i64> = sqlx::query_scalar(
                "SELECT DISTINCT g.id FROM groups g \
                 INNER JOIN assignment_overrides ao \
                   ON ao.set_type = 'Group' AND ao.set_id = g.id \
                 WHERE g.group_category_id = $1 AND g.workflow_state <> 'deleted' \
                   AND ao.workflow_state = 'active' AND ao.assignment_id = $2",
            )
            .bind(group_category_id)
            .bind(aid)
            .fetch_all(pool)
            .await?;
            if !ids.is_empty() {
                override_group_ids = Some(ids);
            }
        }
    }

    if read_as_admin {
        sqlx::query_as(
            "SELECT dt.id, dt.context_id \
             FROM discussion_topics dt \
             WHERE dt.root_topic_id = $1 AND dt.workflow_state <> 'deleted' \
               AND dt.context_type = 'Group' \
               AND ($2::bigint[] IS NULL OR dt.context_id = ANY($2)) \
             ORDER BY dt.id ASC",
        )
        .bind(root_topic_id)
        .bind(override_group_ids.as_deref())
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT dt.id, dt.context_id \
             FROM discussion_topics dt \
             INNER JOIN groups g ON g.id = dt.context_id \
             INNER JOIN group_memberships gm ON gm.group_id = g.id \
             WHERE dt.root_topic_id = $1 AND dt.workflow_state <> 'deleted' \
               AND dt.context_type = 'Group' \
               AND g.group_category_id = $2 AND g.workflow_state <> 'deleted' \
               AND gm.user_id = $3 AND gm.workflow_state <> 'deleted' \
               AND ($4::bigint[] IS NULL OR g.id = ANY($4)) \
             ORDER BY dt.id ASC",
        )
        .bind(root_topic_id)
        .bind(group_category_id)
        .bind(user_id)
        .bind(override_group_ids.as_deref())
        .fetch_all(pool)
        .await
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct DeepLinkEntryRow {
    pub id: i64,
    pub root_entry_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub created_at: NaiveDateTime,
}

pub async fn find_entry_for_deep_link(
    pool: &PgPool,
    topic_id: i64,
    entry_id: i64,
) -> Result<Option<(DeepLinkEntryRow, NaiveDateTime)>, sqlx::Error> {
    let Some(entry) = sqlx::query_as::<_, DeepLinkEntryRow>(
        "SELECT id, root_entry_id, parent_id, created_at \
         FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND id = $2 \
         LIMIT 1",
    )
    .bind(topic_id)
    .bind(entry_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let mut top_created_at = entry.created_at;
    let mut cur_parent = entry.parent_id;
    let mut hops = 0;
    while let Some(pid) = cur_parent {
        if hops >= 64 {
            break;
        }
        hops += 1;
        let next: Option<(Option<i64>, NaiveDateTime)> = sqlx::query_as(
            "SELECT parent_id, created_at FROM discussion_entries WHERE id = $1 LIMIT 1",
        )
        .bind(pid)
        .fetch_optional(pool)
        .await?;
        match next {
            Some((next_pid, ca)) => {
                top_created_at = ca;
                cur_parent = next_pid;
            }
            None => break,
        }
    }
    Ok(Some((entry, top_created_at)))
}

pub async fn count_root_entries_before(
    pool: &PgPool,
    topic_id: i64,
    created_at: NaiveDateTime,
    desc: bool,
) -> Result<i64, sqlx::Error> {
    let sql = if desc {
        "SELECT COUNT(*) FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND parent_id IS NULL \
           AND workflow_state <> 'deleted' AND created_at > $2"
    } else {
        "SELECT COUNT(*) FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND parent_id IS NULL \
           AND workflow_state <> 'deleted' AND created_at < $2"
    };
    sqlx::query_scalar(sql)
        .bind(topic_id)
        .bind(created_at)
        .fetch_one(pool)
        .await
}

// ---------------------------------------------------------------------------
// DiscussionTopicsController#new / #edit HTML shell helpers
// ---------------------------------------------------------------------------

/// `Course#require_assignment_group`: creates default `"Assignments"` group if none active.
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_course_assignment_group(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_groups \
           WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if exists {
        return Ok(());
    }
    {
        let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
        let local_course = scope.stored(course_id)?;
        let context_code = format!("course_{local_course}");
        let __r = sqlx::query(
            "INSERT INTO assignment_groups ( \
               name, position, group_weight, context_id, context_type, context_code, \
               root_account_id, workflow_state, created_at, updated_at \
             ) VALUES ('Assignments', 1, 0.0, $1, 'Course', $2, $3, 'available', $4, $4)",
        )
        .bind(local_course)
        .bind(&context_code)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
        __r
    };
    Ok(())
}

pub async fn assignment_has_active_overrides(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_overrides \
           WHERE assignment_id = $1 AND workflow_state = 'active' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `DiscussionTopic#has_threaded_replies?`
pub async fn topic_has_threaded_replies(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM discussion_entries de \
           WHERE de.parent_id IS NOT NULL AND de.workflow_state <> 'deleted' \
             AND (de.discussion_topic_id = $1 \
                  OR de.discussion_topic_id IN ( \
                    SELECT id FROM discussion_topics WHERE root_topic_id = $1 \
                  )) \
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

/// `AbstractAssignment#has_student_submissions?`
pub async fn assignment_has_student_submissions(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM submissions \
           WHERE assignment_id = $1 AND submission_type IS NOT NULL AND user_id IS NOT NULL \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `DiscussionTopic#can_unpublish?` / `can_group?` (for non-announcements).
pub async fn topic_can_unpublish(
    pool: &PgPool,
    course_id: i64,
    topic_id: i64,
    assignment_id: Option<i64>,
    is_group_discussion: bool,
) -> Result<bool, sqlx::Error> {
    if let Some(aid) = assignment_id {
        if assignment_has_student_submissions(pool, aid).await? {
            return Ok(false);
        }
        let sub_has: bool = sqlx::query_scalar(
            "SELECT EXISTS( \
               SELECT 1 FROM submissions s \
               JOIN assignments sa ON sa.id = s.assignment_id \
               WHERE sa.parent_assignment_id = $1 AND sa.workflow_state <> 'deleted' \
                 AND s.workflow_state <> 'deleted' AND s.submission_type IS NOT NULL \
                 AND s.user_id IS NOT NULL \
             )",
        )
        .bind(aid)
        .fetch_one(pool)
        .await?;
        return Ok(!sub_has);
    }
    let has_entries: bool = if is_group_discussion {
        sqlx::query_scalar(
            "SELECT EXISTS( \
               SELECT 1 FROM discussion_entries de \
               JOIN discussion_topics ct ON ct.id = de.discussion_topic_id \
               JOIN enrollments e ON e.user_id = de.user_id \
               WHERE ct.root_topic_id = $1 AND de.workflow_state <> 'deleted' \
                 AND e.course_id = $2 AND e.type = 'StudentEnrollment' \
                 AND e.workflow_state <> 'deleted' \
             )",
        )
        .bind(topic_id)
        .bind(course_id)
        .fetch_one(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS( \
               SELECT 1 FROM discussion_entries de \
               JOIN enrollments e ON e.user_id = de.user_id \
               WHERE de.discussion_topic_id = $1 AND de.workflow_state <> 'deleted' \
                 AND e.course_id = $2 AND e.type = 'StudentEnrollment' \
                 AND e.workflow_state <> 'deleted' \
             )",
        )
        .bind(topic_id)
        .bind(course_id)
        .fetch_one(pool)
        .await?
    };
    Ok(!has_entries)
}

/// Active collaborative non-student-organized course group categories for `#new`/`#edit` ENV.
pub async fn course_group_categories_for_edit(
    pool: &PgPool,
    course_id: i64,
    extra_gc_id: Option<i64>,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM group_categories \
         WHERE ((context_type = 'Course' AND context_id = $1 AND deleted_at IS NULL) \
                OR ($2::bigint IS NOT NULL AND id = $2)) \
           AND COALESCE(role, '') <> 'student_organized' \
           AND COALESCE(non_collaborative, false) = false \
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(extra_gc_id)
    .fetch_all(pool)
    .await
}

pub async fn topic_section_visibility_ids(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT course_section_id FROM discussion_topic_section_visibilities \
         WHERE discussion_topic_id = $1 AND workflow_state = 'active'",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

/// `Course#grading_standard_id || Course#default_grading_standard&.id`
pub async fn course_default_grading_standard_id(
    pool: &PgPool,
    course_id: i64,
    account_id: i64,
    concluded: bool,
) -> Result<Option<i64>, sqlx::Error> {
    let c_gs: Option<Option<i64>> =
        sqlx::query_scalar("SELECT grading_standard_id FROM courses WHERE id = $1 LIMIT 1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    if let Some(Some(id)) = c_gs {
        return Ok(Some(id));
    }
    if concluded {
        return Ok(None);
    }
    let mut cur = Some(account_id);
    for _ in 0..16 {
        let Some(aid) = cur else { break };
        let row: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
            "SELECT grading_standard_id, parent_account_id FROM accounts WHERE id = $1 LIMIT 1",
        )
        .bind(aid)
        .fetch_optional(pool)
        .await?;
        match row {
            Some((Some(gs_id), _)) => return Ok(Some(gs_id)),
            Some((None, parent)) => cur = parent,
            None => break,
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// DiscussionTopicsController#create / #update write helpers
// ---------------------------------------------------------------------------

pub async fn topic_has_attachment_associations(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM attachment_associations \
           WHERE context_type = 'DiscussionTopic' AND context_id = $1 \
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

pub async fn topic_has_stream_items(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM stream_items \
           WHERE asset_type = 'DiscussionTopic' AND asset_id = $1 \
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

pub async fn max_pinned_topic_position(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<i32, sqlx::Error> {
    let max_pos: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 AND pinned = true \
           AND workflow_state <> 'deleted'",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await?;
    Ok(max_pos.unwrap_or(0))
}

/// `process_pin_parameters`' `add_to_list_bottom`: the list scope's
/// maximum runs outside the save transaction, so on `Shard.current` (the login
/// shard) with the context id as Rails holds it. A remote-shard course finds
/// no rows there and pins at position 1.
pub async fn max_pinned_position_for_pin(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<i32, sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    let max_pos: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 AND pinned = true",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(max_pos.unwrap_or(0))
}

pub struct CreateTopicInput<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub user_id: i64,
    pub title: &'a str,
    pub message: Option<&'a str>,
    pub workflow_state: &'a str,
    pub discussion_type: &'a str,
    pub delayed_post_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub todo_date: Option<crate::civil_date::WideTime>,
    pub podcast_enabled: bool,
    pub podcast_has_student_posts: bool,
    pub require_initial_post: bool,
    pub pinned: bool,
    pub position: Option<i32>,
    pub locked: bool,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub sort_by_rating: bool,
    pub sort_order: &'a str,
    pub sort_order_locked: bool,
    pub expanded: bool,
    pub expanded_locked: bool,
    pub anonymous_state: Option<&'a str>,
    pub is_section_specific: bool,
    pub section_ids: &'a [i64],
    /// A group-set topic; `subtopics_refreshed_at` starts at 2000-01-01 (`default_values`).
    pub group_category_id: Option<i64>,
    /// An `Announcement` row: `type` is set and the author's participant is unsubscribed
    /// (`subscription_hold` is `:topic_is_announcement`).
    pub is_announcement: bool,
    /// `Announcement#create_participants_for_course`: other visible users, as unread
    pub announcement_participant_ids: &'a [i64],
    pub now: NaiveDateTime,
}

/// `Announcement`'s `acts_as_list` bottom: every row of the type in the context.
pub async fn max_announcement_position(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<i32, sqlx::Error> {
    let max_pos: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 AND type = 'Announcement'",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await?;
    Ok(max_pos.unwrap_or(0))
}

/// Whether `create_observer_alerts` would find an observer linked to a student.
pub async fn course_has_linked_observers(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments \
         WHERE course_id = $1 AND type = 'ObserverEnrollment' \
           AND workflow_state = 'active' AND associated_user_id IS NOT NULL)",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn insert_discussion_topic(
    pool: &PgPool,
    inp: &CreateTopicInput<'_>,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, inp.context_id).await?;
    let local_ctx = scope.stored(inp.context_id)?;
    let context_code = format!(
        "{}_{}",
        if inp.context_type == "Course" {
            "course"
        } else {
            "group"
        },
        local_ctx
    );
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO discussion_topics ( \
           title, message, context_id, context_type, context_code, user_id, \
           workflow_state, discussion_type, delayed_post_at, unlock_at, lock_at, \
           todo_date, posted_at, last_reply_at, podcast_enabled, podcast_has_student_posts, \
           require_initial_post, pinned, position, locked, allow_rating, \
           only_graders_can_rate, sort_by_rating, sort_order, sort_order_locked, \
           expanded, expanded_locked, anonymous_state, is_section_specific, \
           root_account_id, created_at, updated_at, group_category_id, subtopics_refreshed_at, type \
         ) VALUES ( \
           $1, $2, $3, $4, $5, $6, \
           $7, $8, $9, $9, $10, \
           $11, $12, NULL, $13, $14, \
           $15, $16, $17, $18, $19, \
           $20, $21, $22, $23, \
           $24, $25, $26, $27, \
           $28, $12, $12, $29::bigint, \
           CASE WHEN $29::bigint IS NULL THEN NULL ELSE TIMESTAMP '2000-01-01 00:00:00' END, \
           CASE WHEN $30 THEN 'Announcement' END \
         ) RETURNING id",
    )
    .bind(inp.title)
    .bind(inp.message)
    .bind(scope.stored(inp.context_id)?)
    .bind(inp.context_type)
    .bind(&context_code)
    .bind(scope.stored(inp.user_id)?)
    .bind(inp.workflow_state)
    .bind(inp.discussion_type)
    .bind(inp.delayed_post_at)
    .bind(inp.lock_at)
    .bind(inp.todo_date)
    .bind(inp.now)
    .bind(inp.podcast_enabled)
    .bind(inp.podcast_has_student_posts)
    .bind(inp.require_initial_post)
    .bind(inp.pinned)
    .bind(inp.position)
    .bind(inp.locked)
    .bind(inp.allow_rating)
    .bind(inp.only_graders_can_rate)
    .bind(inp.sort_by_rating)
    .bind(inp.sort_order)
    .bind(inp.sort_order_locked)
    .bind(inp.expanded)
    .bind(inp.expanded_locked)
    .bind(inp.anonymous_state)
    .bind(inp.is_section_specific)
    .bind(scope.stored(inp.root_account_id)?)
    .bind(scope.stored_opt(inp.group_category_id)?)
    .bind(inp.is_announcement)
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

    // after_create :create_participant
    sqlx::query(
        "INSERT INTO discussion_topic_participants \
         (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
          root_account_id, created_at, updated_at, sort_order, summary_enabled, \
          show_pinned_entries, has_unread_pinned_entry) \
         VALUES ($1, $2, 0, 'read', $5, $3, $4, $4, 'inherit', FALSE, TRUE, FALSE)",
    )
    .bind(id)
    .bind(scope.stored(inp.user_id)?)
    .bind(scope.stored(inp.root_account_id)?)
    .bind(inp.now)
    .bind(!inp.is_announcement)
    .execute(&mut *scope.tx)
    .await?;
    let others: Vec<i64> = inp.announcement_participant_ids.iter().copied().filter(|&u| u != inp.user_id).collect();
    add_announcement_participants(&mut scope, id, inp.root_account_id, &others, inp.now).await?;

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

pub struct UpdateTopicInput<'a> {
    pub remove_attachment: bool,
    pub id: i64,
    pub context_type: &'a str,
    pub context_id: i64,
    pub title: &'a str,
    pub message: Option<&'a str>,
    pub workflow_state: &'a str,
    pub discussion_type: &'a str,
    pub delayed_post_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub todo_date: Option<crate::civil_date::WideTime>,
    pub posted_at: Option<NaiveDateTime>,
    /// Set when `Some` (`publish` stamps it); kept otherwise.
    pub last_reply_at: Option<NaiveDateTime>,
    pub editor_id: Option<i64>,
    pub edited_at: Option<NaiveDateTime>,
    pub podcast_enabled: bool,
    pub podcast_has_student_posts: bool,
    pub require_initial_post: bool,
    pub pinned: bool,
    pub position: Option<i32>,
    pub locked: bool,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub sort_by_rating: bool,
    pub sort_order: &'a str,
    pub sort_order_locked: bool,
    pub expanded: bool,
    pub expanded_locked: bool,
    pub anonymous_state: Option<&'a str>,
    pub is_section_specific: bool,
    pub replace_sections: bool,
    pub section_ids: &'a [i64],
    pub topic_updated_at: NaiveDateTime,
    pub now: NaiveDateTime,
}

/// Assigning a persisted topic's course_sections writes the join rows
/// independently of any subsequent validation of the topic itself.
pub async fn replace_topic_sections(
    conn: &mut sqlx::PgConnection,
    topic_id: i64,
    section_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let existing: Vec<i64> = sqlx::query_scalar(
        "SELECT course_section_id FROM discussion_topic_section_visibilities \
         WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .fetch_all(&mut *conn)
    .await?;
    for &old_sid in &existing {
        if !section_ids.contains(&old_sid) {
            sqlx::query(
                "UPDATE discussion_topic_section_visibilities \
                 SET workflow_state = 'deleted', updated_at = $1 \
                 WHERE discussion_topic_id = $2 AND course_section_id = $3 \
                   AND workflow_state <> 'deleted'",
            )
            .bind(now)
            .bind(topic_id)
            .bind(old_sid)
            .execute(&mut *conn)
            .await?;
        }
    }
    for &new_sid in section_ids {
        if !existing.contains(&new_sid) {
            sqlx::query(
                "INSERT INTO discussion_topic_section_visibilities \
                 (discussion_topic_id, course_section_id, workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, 'active', $3, $3)",
            )
            .bind(topic_id)
            .bind(new_sid)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

pub async fn update_discussion_topic(
    pool: &PgPool,
    inp: &UpdateTopicInput<'_>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, inp.id).await?;
    sqlx::query(
        "UPDATE discussion_topics SET \
           title = $1, message = $2, workflow_state = $3, discussion_type = $4, \
           delayed_post_at = $5, unlock_at = $6, lock_at = $7, todo_date = $8, \
           posted_at = $9, editor_id = $10, edited_at = $11, \
           podcast_enabled = $12, podcast_has_student_posts = $13, \
           require_initial_post = $14, pinned = $15, position = $16, locked = $17, \
           allow_rating = $18, only_graders_can_rate = $19, sort_by_rating = $20, \
           sort_order = $21, sort_order_locked = $22, expanded = $23, expanded_locked = $24, \
           anonymous_state = $25, is_section_specific = $26, \
           updated_at = $27, last_reply_at = COALESCE($29, last_reply_at), \
           attachment_id = CASE WHEN $30 THEN NULL ELSE attachment_id END \
         WHERE id = $28",
    )
    .bind(inp.title)
    .bind(inp.message)
    .bind(inp.workflow_state)
    .bind(inp.discussion_type)
    .bind(inp.delayed_post_at)
    .bind(inp.unlock_at)
    .bind(inp.lock_at)
    .bind(inp.todo_date)
    .bind(inp.posted_at)
    .bind(scope.stored_opt(inp.editor_id)?)
    .bind(inp.edited_at)
    .bind(inp.podcast_enabled)
    .bind(inp.podcast_has_student_posts)
    .bind(inp.require_initial_post)
    .bind(inp.pinned)
    .bind(inp.position)
    .bind(inp.locked)
    .bind(inp.allow_rating)
    .bind(inp.only_graders_can_rate)
    .bind(inp.sort_by_rating)
    .bind(inp.sort_order)
    .bind(inp.sort_order_locked)
    .bind(inp.expanded)
    .bind(inp.expanded_locked)
    .bind(inp.anonymous_state)
    .bind(inp.is_section_specific)
    .bind(inp.topic_updated_at)
    .bind(scope.stored(inp.id)?)
    .bind(inp.last_reply_at)
    .bind(inp.remove_attachment)
    .execute(&mut *scope.tx)
    .await?;

    if inp.replace_sections {
        if !inp.is_section_specific {
            sqlx::query(
                "UPDATE discussion_topic_section_visibilities \
                 SET workflow_state = 'deleted', updated_at = $1 \
                 WHERE discussion_topic_id = $2 AND workflow_state <> 'deleted'",
            )
            .bind(inp.now)
            .bind(scope.stored(inp.id)?)
            .execute(&mut *scope.tx)
            .await?;
        } else {
            replace_topic_sections(&mut scope.tx, inp.id, inp.section_ids, inp.now).await?;
        }
    }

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

    scope.tx.commit().await?;
    Ok(())
}

/// `ContextModuleItem.find_tag_with_preferred([@topic, @topic.root_topic, @topic.assignment], preferred_id)`.
/// Returns `Some((content_type, content_id))` of the matched tag's content asset.
pub async fn find_topic_module_tag(
    pool: &PgPool,
    topic_id: i64,
    root_topic_id: Option<i64>,
    assignment_id: Option<i64>,
    preferred_id: Option<i64>,
) -> Result<Option<(&'static str, i64)>, sqlx::Error> {
    let mut candidates: Vec<(&'static str, i64)> = vec![("DiscussionTopic", topic_id)];
    if let Some(rt) = root_topic_id {
        candidates.push(("DiscussionTopic", rt));
    }
    if let Some(aid) = assignment_id {
        candidates.push(("Assignment", aid));
    }
    if let Some(pid) = preferred_id {
        for &(ctype, cid) in &candidates {
            let hit: bool = sqlx::query_scalar(
                "SELECT EXISTS( \
                    SELECT 1 FROM content_tags \
                    WHERE id = $1 AND tag_type = 'context_module' \
                      AND workflow_state <> 'deleted' \
                      AND content_type = $2 AND content_id = $3 \
                 )",
            )
            .bind(pid)
            .bind(ctype)
            .bind(cid)
            .fetch_one(pool)
            .await?;
            if hit {
                return Ok(Some((ctype, cid)));
            }
        }
    }
    for &(ctype, cid) in &candidates {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM content_tags \
             WHERE tag_type = 'context_module' \
               AND workflow_state <> 'deleted' \
               AND content_type = $1 AND content_id = $2",
        )
        .bind(ctype)
        .bind(cid)
        .fetch_one(pool)
        .await?;
        if count > 1 {
            return Ok(None);
        }
        if count == 1 {
            return Ok(Some((ctype, cid)));
        }
    }
    Ok(None)
}

/// Whether the assignment has any non-deleted `Lti::AssetProcessor` rows.
pub async fn assignment_has_lti_asset_processors(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM lti_asset_processors \
            WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct MasterTemplateRow {
    pub id: i64,
    pub default_restrictions: Option<String>,
    pub use_default_restrictions_by_type: bool,
    pub default_restrictions_by_type: Option<String>,
}

/// `MasterCourses::MasterTemplate.full_template_for(course)`.
pub async fn find_full_master_template(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<MasterTemplateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, default_restrictions, use_default_restrictions_by_type, \
                default_restrictions_by_type \
         FROM master_courses_master_templates \
         WHERE course_id = $1 AND workflow_state = 'active' AND full_course = TRUE \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Restrictions on a blueprint master course for the given `(content_type, content_ids)`.
pub async fn master_content_tag_restrictions_by_content(
    pool: &PgPool,
    master_template_id: i64,
    content_type: &str,
    content_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if content_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT content_id, restrictions \
         FROM master_courses_master_content_tags \
         WHERE master_template_id = $1 AND content_type = $2 AND content_id = ANY($3)",
    )
    .bind(master_template_id)
    .bind(content_type)
    .bind(content_ids)
    .fetch_all(pool)
    .await
}

pub async fn topic_migration_ids(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, migration_id FROM discussion_topics WHERE id = ANY($1)")
        .bind(topic_ids)
        .fetch_all(pool)
        .await
}

/// Restrictions on a blueprint child course by `migration_id`.
pub async fn child_content_restrictions_by_migration_ids(
    pool: &PgPool,
    migration_ids: &[String],
) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    if migration_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT migration_id, restrictions \
         FROM master_courses_master_content_tags \
         WHERE migration_id = ANY($1)",
    )
    .bind(migration_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct UngradedOverrideRow {
    pub id: i64,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub assignment_id: Option<i64>,
    pub assignment_version: Option<i32>,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub title: Option<String>,
    pub workflow_state: Option<String>,
    pub due_at_overridden: Option<bool>,
    pub due_at: Option<NaiveDateTime>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<NaiveDate>,
    pub unlock_at_overridden: Option<bool>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: Option<bool>,
    pub lock_at: Option<NaiveDateTime>,
    pub quiz_id: Option<i64>,
    pub quiz_version: Option<i32>,
    pub root_account_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub unassign_item: Option<bool>,
    pub wiki_page_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub parent_override_id: Option<i64>,
}

pub async fn active_ungraded_overrides_for_topics(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<UngradedOverrideRow>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, created_at, updated_at, assignment_id, assignment_version, \
                set_type, set_id, title, workflow_state, due_at_overridden, due_at, \
                all_day, all_day_date, unlock_at_overridden, unlock_at, \
                lock_at_overridden, lock_at, quiz_id, quiz_version, root_account_id, \
                context_module_id, unassign_item, wiki_page_id, discussion_topic_id, \
                attachment_id, parent_override_id \
         FROM assignment_overrides \
         WHERE discussion_topic_id = ANY($1) AND workflow_state = 'active' \
         ORDER BY id ASC",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_section_ids_in_course(
    pool: &PgPool,
    course_id: i64,
    section_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM course_sections WHERE course_id = $1 AND id = ANY($2)")
        .bind(course_id)
        .bind(section_ids)
        .fetch_all(pool)
        .await
}

pub async fn course_active_section_ids(
    pool: &PgPool,
    course_id: i64,
    section_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM course_sections \
         WHERE course_id = $1 AND workflow_state <> 'deleted' AND id = ANY($2) \
         ORDER BY id ASC",
    )
    .bind(course_id)
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

pub async fn find_active_topic_position(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    topic_id: i64,
) -> Result<Option<Option<i32>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT position FROM discussion_topics \
         WHERE id = $1 AND context_type = $2 AND context_id = $3 \
           AND workflow_state <> 'deleted' AND type IS NULL",
    )
    .bind(topic_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// `acts_as_list scope: { context: self, pinned: true }` `insert_at(target_pos)`.
pub async fn insert_topic_at_position(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    topic_id: i64,
    target_pos: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let cur_pos: Option<i32> = sqlx::query_scalar(
        "SELECT position FROM discussion_topics WHERE id = $1",
    )
    .bind(scope.stored(topic_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;

    let pos = target_pos.max(1);
    match cur_pos {
        Some(old) if old == pos => {
            scope.tx.commit().await?;
            return Ok(());
        }
        Some(old) if pos < old => {
            sqlx::query(
                "UPDATE discussion_topics \
                 SET position = position + 1 \
                 WHERE context_type = $1 AND context_id = $2 \
                   AND pinned = TRUE AND workflow_state <> 'deleted' \
                   AND position >= $3 AND position < $4",
            )
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(pos)
            .bind(old)
            .execute(&mut *scope.tx)
            .await?;
        }
        Some(old) => {
            sqlx::query(
                "UPDATE discussion_topics \
                 SET position = position - 1 \
                 WHERE context_type = $1 AND context_id = $2 \
                   AND pinned = TRUE AND workflow_state <> 'deleted' \
                   AND position > $3 AND position <= $4",
            )
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(old)
            .bind(pos)
            .execute(&mut *scope.tx)
            .await?;
        }
        None => {
            sqlx::query(
                "UPDATE discussion_topics \
                 SET position = position + 1 \
                 WHERE context_type = $1 AND context_id = $2 \
                   AND pinned = TRUE AND workflow_state <> 'deleted' \
                   AND position >= $3",
            )
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(pos)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    sqlx::query(
        "UPDATE discussion_topics SET position = $1, updated_at = $2 WHERE id = $3",
    )
    .bind(pos)
    .bind(now)
    .bind(scope.stored(topic_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn topic_titles_starting_with(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    prefix: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let pattern = format!("{prefix}%");
    sqlx::query_scalar(
        "SELECT title FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 \
           AND workflow_state <> 'deleted' AND title IS NOT NULL \
           AND title ILIKE $3",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(pattern)
    .fetch_all(pool)
    .await
}

pub async fn pinned_topic_positions(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<(i64, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, position FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2 \
           AND workflow_state <> 'deleted' AND pinned = TRUE \
         ORDER BY id ASC",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

pub async fn max_any_topic_position(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<i32, sqlx::Error> {
    let max_pos: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM discussion_topics \
         WHERE context_type = $1 AND context_id = $2",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await?;
    Ok(max_pos.unwrap_or(0))
}

#[derive(Clone, Debug, FromRow)]
pub struct RewriteAttachmentRow {
    pub id: i64,
    pub uuid: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub file_state: String,
    pub content_type: Option<String>,
    pub replacement_attachment_id: Option<i64>,
    pub root_account_id: i64,
}

/// Resolves attachment IDs (following `replacement_attachment_id` hops) for `api_user_content`.
pub async fn find_attachments_for_rewrite(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, RewriteAttachmentRow>, sqlx::Error> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let initial: Vec<RewriteAttachmentRow> = sqlx::query_as(
        "SELECT id, uuid, context_type, context_id, file_state, content_type, \
                replacement_attachment_id, root_account_id \
         FROM attachments WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    for mut row in initial {
        let orig_id = row.id;
        let mut hops = 0;
        while let Some(rep_id) = row.replacement_attachment_id {
            if hops >= 8 || rep_id == row.id {
                break;
            }
            hops += 1;
            let Some(next) = sqlx::query_as::<_, RewriteAttachmentRow>(
                "SELECT id, uuid, context_type, context_id, file_state, content_type, \
                        replacement_attachment_id, root_account_id \
                 FROM attachments WHERE id = $1 LIMIT 1",
            )
            .bind(rep_id)
            .fetch_optional(pool)
            .await?
            else {
                break;
            };
            row = next;
        }
        out.insert(orig_id, row);
    }
    Ok(out)
}

/// Duplicates a non-graded, non-group-category `DiscussionTopic` matching
/// `DiscussionTopic#duplicate_base_model` + `#duplicate`.
pub async fn duplicate_discussion_topic(
    pool: &PgPool,
    src: &TopicRow,
    new_title: &str,
    user_id: i64,
    workflow_state: &str,
    position: Option<i32>,
    last_reply_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let context_code = src
        .context_code
        .clone()
        .unwrap_or_else(|| src.effective_context_code());
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO discussion_topics ( \
           title, message, context_id, context_type, context_code, user_id, \
           workflow_state, could_be_locked, podcast_enabled, require_initial_post, \
           podcast_has_student_posts, discussion_type, delayed_post_at, unlock_at, lock_at, \
           pinned, position, locked, allow_rating, only_graders_can_rate, sort_by_rating, \
           sort_order, sort_order_locked, expanded, expanded_locked, todo_date, \
           is_section_specific, anonymous_state, reply_to_entry_required_count, \
           posted_at, root_account_id, created_at, updated_at, \
           group_category_id, subtopics_refreshed_at, last_reply_at \
         ) VALUES ( \
           $1, $2, $3, $4, $5, $6, \
           $7, $8, $9, $10, \
           $11, $12, $13, $13, $14, \
           $15, $16, $17, $18, $19, $20, \
           $21, $22, $23, $24, $25, \
           $26, $27, $28, \
           $29, $30, $29, $29, \
           $31::bigint, CASE WHEN $31::bigint IS NULL THEN NULL ELSE TIMESTAMP '2000-01-01 00:00:00' END, $32 \
         ) RETURNING id",
    )
    .bind(new_title)
    .bind(src.message.as_deref())
    .bind(scope.stored(src.context_id)?)
    .bind(&src.context_type)
    .bind(&context_code)
    .bind(scope.stored(user_id)?)
    .bind(workflow_state)
    .bind(src.could_be_locked)
    .bind(src.podcast_enabled)
    .bind(src.require_initial_post)
    .bind(src.podcast_has_student_posts)
    .bind(src.effective_discussion_type())
    .bind(src.delayed_post_at)
    .bind(src.lock_at)
    .bind(src.pinned)
    .bind(position)
    .bind(src.locked)
    .bind(src.allow_rating)
    .bind(src.only_graders_can_rate)
    .bind(src.sort_by_rating)
    .bind(&src.sort_order)
    .bind(src.sort_order_locked)
    .bind(src.expanded)
    .bind(src.expanded_locked)
    .bind(src.todo_date)
    .bind(src.is_section_specific)
    .bind(src.anonymous_state.as_deref())
    .bind(src.reply_to_entry_required_count)
    .bind(now)
    .bind(scope.stored(src.root_account_id)?)
    .bind(scope.stored_opt(src.group_category_id)?)
    .bind(last_reply_at)
    .fetch_one(&mut *scope.tx)
    .await?;

    if src.is_section_specific {
        let sids: Vec<i64> = sqlx::query_scalar(
            "SELECT course_section_id FROM discussion_topic_section_visibilities \
             WHERE discussion_topic_id = $1 AND workflow_state = 'active' \
             ORDER BY id ASC",
        )
        .bind(scope.stored(src.id)?)
        .fetch_all(&mut *scope.tx)
        .await?;
        for sid in sids {
            sqlx::query(
                "INSERT INTO discussion_topic_section_visibilities \
                 (discussion_topic_id, course_section_id, workflow_state, created_at, updated_at) \
                 VALUES ($1, $2, 'active', $3, $3)",
            )
            .bind(id)
            .bind(sid)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }

    sqlx::query(
        "INSERT INTO discussion_topic_participants \
         (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
          root_account_id, created_at, updated_at, sort_order, summary_enabled, \
          show_pinned_entries, has_unread_pinned_entry) \
         VALUES ($1, $2, 0, 'read', TRUE, $3, $4, $4, 'inherit', FALSE, TRUE, FALSE)",
    )
    .bind(id)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(src.root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "INSERT INTO discussion_topic_materialized_views \
         (discussion_topic_id, json_structure, generation_started_at, created_at, updated_at) \
         VALUES ($1, '[]', $2, $2, $2)",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;

    if src.context_type == "Course" {
        sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(scope.stored(src.context_id)?)
            .execute(&mut *scope.tx)
            .await?;
    } else if src.context_type == "Group" {
        sqlx::query("UPDATE groups SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(scope.stored(src.context_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }

    let __res = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Port of `DiscussionTopic#sync_attachment_with_publish_state`:
/// if the attachment exists and is not hidden (neither `file_state == 'hidden'` nor in a
/// hidden folder ancestor), update `locked` (and `updated_at`) when it changed.
pub async fn sync_attachment_publish_state(
    pool: &PgPool,
    attachment_id: i64,
    locked: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let row: Option<(Option<String>, Option<i64>, Option<bool>)> = sqlx::query_as(
        "SELECT file_state, folder_id, locked FROM attachments WHERE id = $1",
    )
    .bind(attachment_id)
    .fetch_optional(pool)
    .await?;
    let Some((file_state, mut folder_id, cur_locked)) = row else {
        return Ok(());
    };
    if file_state.as_deref() == Some("hidden") {
        return Ok(());
    }
    let mut hops = 0u8;
    while let Some(fid) = folder_id {
        if hops >= 64 {
            break;
        }
        hops += 1;
        let frow: Option<(Option<i64>, Option<String>)> = sqlx::query_as(
            "SELECT parent_folder_id, workflow_state FROM folders WHERE id = $1",
        )
        .bind(fid)
        .fetch_optional(pool)
        .await?;
        let Some((parent_id, ws)) = frow else {
            break;
        };
        if ws.as_deref() == Some("hidden") {
            return Ok(());
        }
        folder_id = parent_id;
    }
    if cur_locked != Some(locked) {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, attachment_id).await?; let __r = sqlx::query("UPDATE attachments SET locked = $1, updated_at = $2 WHERE id = $3")
            .bind(locked)
            .bind(now)
            .bind(scope.stored(attachment_id)?)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    Ok(())
}

/// `@context.group_memberships.where(user_id: @current_user).first` → `uuid`
/// (any workflow state, as `get_context` loads it).
pub async fn user_group_membership_uuid(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT uuid FROM group_memberships \
         WHERE group_id = $1 AND user_id = $2 ORDER BY id ASC LIMIT 1",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(|o: Option<Option<String>>| o.flatten())
}

/// `DiscussionTopic#as_json` (every column but `type`, in table order, times in UTC
/// with second precision) for `ids`, keyed by id. Callers order the result.
pub async fn topics_ar_json(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    const T: &str = "YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"";
    let cols = [
        "id", "title", "message", "context_id", "context_type", "user_id", "workflow_state",
        "@last_reply_at", "@created_at", "@updated_at", "@delayed_post_at", "@posted_at",
        "assignment_id", "attachment_id", "@deleted_at", "root_topic_id", "could_be_locked",
        "cloned_item_id", "context_code", "position", "migration_id", "old_assignment_id",
        "@subtopics_refreshed_at", "last_assignment_id", "external_feed_id", "editor_id",
        "podcast_enabled", "podcast_has_student_posts", "require_initial_post", "discussion_type",
        "@lock_at", "pinned", "locked", "group_category_id", "allow_rating",
        "only_graders_can_rate", "sort_by_rating", "@todo_date", "is_section_specific",
        "root_account_id", "anonymous_state", "is_anonymous_author",
        "reply_to_entry_required_count", "@unlock_at", "only_visible_to_overrides",
        "summary_enabled", "@edited_at", "sort_order", "sort_order_locked", "expanded",
        "expanded_locked", "ordered_pinned_posts",
    ];
    let sel: Vec<String> = cols
        .iter()
        .map(|c| match c.strip_prefix('@') {
            Some(c) => format!("to_char(dt.{c} AT TIME ZONE 'UTC', '{T}') AS {c}"),
            None => format!("dt.{c}"),
        })
        .collect();
    let sql = format!(
        "SELECT x.id, row_to_json(x)::text FROM (SELECT {} FROM discussion_topics dt \
         WHERE dt.id = ANY($1)) x",
        sel.join(", ")
    );
    sqlx::query_as(&sql).bind(ids).fetch_all(pool).await
}

/// Whether any of `topic_ids` has assignment or discussion-topic overrides.
pub async fn topics_have_overrides(pool: &PgPool, topic_ids: &[i64]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM assignment_overrides ao \
         LEFT JOIN discussion_topics dt ON dt.assignment_id = ao.assignment_id \
         WHERE ao.workflow_state = 'active' \
           AND (ao.discussion_topic_id = ANY($1) OR dt.id = ANY($1)))",
    )
    .bind(topic_ids)
    .fetch_one(pool)
    .await
}

/// `content.context_module_tags` (`tag_type = 'context_module'`, not deleted) for each
/// `(content_type, content_id)`, as `(tag_id, context_module_id)` ordered by id.
pub async fn context_module_tags_for_contents(
    pool: &PgPool,
    contents: &[(&str, i64)],
) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    let types: Vec<&str> = contents.iter().map(|c| c.0).collect();
    let ids: Vec<i64> = contents.iter().map(|c| c.1).collect();
    sqlx::query_as(
        "SELECT ct.id, ct.context_module_id FROM content_tags ct \
         JOIN unnest($1::text[], $2::bigint[]) WITH ORDINALITY AS c(t, i, ord) \
           ON ct.content_type = c.t AND ct.content_id = c.i \
         WHERE ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted' \
         ORDER BY c.ord, ct.id",
    )
    .bind(&types)
    .bind(&ids)
    .fetch_all(pool)
    .await
}

/// `log_asset_access(asset, category, group, "participate")` as `AssetUserAccess#log`
/// records it: view and participate scores both bump, `action_level` becomes participate.
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_participate(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    display_name: Option<&str>,
    membership_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let context_type = context_type.to_owned();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = asset_group_code.to_owned();
    let display_name = display_name.map(str::to_owned);
    let membership_type = membership_type.map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let context_type = context_type.as_str();
        let asset_code = crate::asset_access::local_asset_code(&asset_code);
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let display_name = display_name.as_deref();
        let membership_type = membership_type.as_deref();
        let updated: Option<i64> = { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __raw = sqlx::query_scalar(
            "UPDATE asset_user_accesses \
             SET view_score = COALESCE(view_score, 0) + 1, \
                 participate_score = COALESCE(participate_score, 0) + 1, \
                 action_level = 'participate', last_access = $5, updated_at = $5, \
                 membership_type = COALESCE(membership_type, $6) \
             WHERE id = (SELECT id FROM asset_user_accesses \
                         WHERE user_id = $1 AND context_id = $2 AND context_type = $3 AND asset_code = $4 \
                         ORDER BY id ASC LIMIT 1) RETURNING id",
        )
        .bind(scope.stored(user_id)?)
        .bind(scope.stored(context_id)?)
        .bind(context_type)
        .bind(asset_code)
        .bind(now)
        .bind(membership_type)
        .fetch_optional(&mut *scope.tx)
        .await?; let __r = scope.returned_opt(__raw)?; scope.tx.commit().await?; __r };
        if let Some(id) = updated {
            crate::asset_access::record(id, true);
            return Ok(());
        }
        { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query_scalar::<_, i64>(
            "INSERT INTO asset_user_accesses \
             (asset_code, asset_group_code, user_id, context_id, context_type, \
              last_access, created_at, updated_at, asset_category, view_score, participate_score, \
              action_level, display_name, membership_type, root_account_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $6, $6, $7, 1.0, 1.0, 'participate', $8, $9, $10) RETURNING id",
        )
        .bind(asset_code)
        .bind(asset_group_code)
        .bind(scope.stored(user_id)?)
        .bind(scope.stored(context_id)?)
        .bind(context_type)
        .bind(now)
        .bind(asset_category)
        .bind(crate::asset_access::display_name(asset_code, crate::asset_access::default_shard_display_name(context_id, display_name)))
        .bind(membership_type)
        .bind(scope.stored(root_account_id)?)
        .fetch_one(&mut *scope.tx)
        .await?; scope.tx.commit().await?; Ok(__r) }
        .map(|id| crate::asset_access::record(id, true))
    })
    .await
}

/// `StreamItem.delete_all_for(topic, topic)` (`item.destroy` with its instances).
pub async fn delete_topic_stream_items(pool: &PgPool, topic_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    sqlx::query(
        "DELETE FROM stream_item_instances WHERE stream_item_id IN ( \
           SELECT id FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $1)",
    )
    .bind(scope.stored(topic_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $1")
        .bind(scope.stored(topic_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `DiscussionTopic#locked_by_module?`: the topic has module tags and every active
/// one's module waits on a future `unlock_at`.
pub async fn topic_locked_by_module(pool: &PgPool, topic_id: i64, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM content_tags WHERE content_type = 'DiscussionTopic' AND content_id = $1 \
                          AND tag_type = 'context_module' AND workflow_state <> 'deleted') \
            AND NOT EXISTS (SELECT 1 FROM content_tags ct JOIN context_modules cm ON cm.id = ct.context_module_id \
                          WHERE ct.content_type = 'DiscussionTopic' AND ct.content_id = $1 \
                            AND ct.tag_type = 'context_module' AND ct.workflow_state = 'active' \
                            AND (cm.unlock_at IS NULL OR cm.unlock_at <= $2))",
    )
    .bind(topic_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// The users holding an instance of the topic's stream item.
pub async fn topic_stream_instance_users(pool: &PgPool, topic_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT sii.user_id FROM stream_item_instances sii \
         JOIN stream_items si ON si.id = sii.stream_item_id \
         WHERE si.asset_type = 'DiscussionTopic' AND si.asset_id = $1 ORDER BY sii.user_id",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

/// `partially_clear_stream_items(section_specific: true)`: drop the topic's stream
/// item instances for users outside its remaining `participants`.
pub async fn delete_topic_stream_instances_except(pool: &PgPool, topic_id: i64, keep: &[i64]) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    sqlx::query(
        "DELETE FROM stream_item_instances WHERE stream_item_id IN ( \
           SELECT id FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $1) \
         AND NOT (user_id = ANY($2))",
    )
    .bind(scope.stored(topic_id)?)
    .bind(scope.stored_slice(keep)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Active groups and the full (untruncated) titles for `refresh_subtopics`.
pub async fn subtopic_titles(
    pool: &PgPool,
    root_id: i64,
    title: Option<&str>,
    category: Option<i64>,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    let title_override = title;
    let row: Option<(Option<i64>, Option<i64>, String, Option<String>)> = sqlx::query_as(
        "SELECT group_category_id, root_topic_id, workflow_state, title FROM discussion_topics WHERE id = $1",
    )
    .bind(root_id)
    .fetch_optional(pool)
    .await?;
    let row = row.map(|(c, r, w, t)| (category.or(c), r, w, t));
    let Some((Some(cat), None, ws, title)) = row else {
        return Ok(Vec::new());
    };
    if ws == "deleted" {
        return Ok(Vec::new());
    }
    let groups: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, name FROM groups \
         WHERE group_category_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(cat)
    .fetch_all(pool)
    .await?;
    let title = title.unwrap_or_default();
    let title = title_override.map(str::to_string).unwrap_or(title);
    Ok(groups.into_iter().map(|(gid, name)| {
        (gid, format!("{title} - {}", name.unwrap_or_default()))
    }).collect())
}

/// `DiscussionTopic#ensure_child_topic_for` from the group index. This
/// synchronizes one child without deleting or changing its siblings.
pub async fn ensure_child_topic(
    pool: &PgPool,
    root_id: i64,
    group_id: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<(i64, bool), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let id = sync_child_topic(&mut tx, root_id, group_id, title, now).await?;
    tx.commit().await?;
    Ok(id)
}

async fn sync_child_topic(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    root_id: i64,
    gid: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<(i64, bool), sqlx::Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM discussion_topics \
         WHERE context_type = 'Group' AND context_id = $1 AND root_topic_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(gid)
    .bind(root_id)
    .fetch_optional(&mut **tx)
    .await?;
    let synced = "message = r.message, \
         reply_to_entry_required_count = COALESCE(r.reply_to_entry_required_count, c.reply_to_entry_required_count), \
         title = $3, assignment_id = r.assignment_id, old_assignment_id = COALESCE(r.assignment_id, c.old_assignment_id), attachment_id = r.attachment_id, \
         group_category_id = r.group_category_id, \
         discussion_type = r.discussion_type, workflow_state = r.workflow_state, \
         allow_rating = r.allow_rating, only_graders_can_rate = r.only_graders_can_rate, \
         sort_by_rating = r.sort_by_rating, sort_order = r.sort_order, \
         sort_order_locked = r.sort_order_locked, expanded = r.expanded, \
         expanded_locked = r.expanded_locked";
    let id = match existing {
        Some(cid) => {
            // `topic.save if topic.changed?`: a different author triggers a save,
            // but user_id is attr_readonly and is omitted from the UPDATE.
            let changed: bool = sqlx::query_scalar(&format!(
                "SELECT (c.message, c.title, c.assignment_id, c.attachment_id, c.group_category_id, \
                         c.user_id, c.discussion_type, c.workflow_state, c.allow_rating, \
                         c.only_graders_can_rate, c.sort_by_rating, c.sort_order, c.sort_order_locked, \
                         c.expanded, c.expanded_locked, \
                         COALESCE(r.reply_to_entry_required_count, c.reply_to_entry_required_count)) \
                   IS DISTINCT FROM \
                        (r.message, $3::text, r.assignment_id, r.attachment_id, r.group_category_id, \
                         r.user_id, r.discussion_type, r.workflow_state, r.allow_rating, \
                         r.only_graders_can_rate, r.sort_by_rating, r.sort_order, r.sort_order_locked, \
                         r.expanded, r.expanded_locked, c.reply_to_entry_required_count) \
                 FROM discussion_topics c, discussion_topics r \
                 WHERE c.id = $1 AND r.id = $2"
            ))
            .bind(cid)
            .bind(root_id)
            .bind(title)
            .fetch_one(&mut **tx)
            .await?;
            if changed {
                sqlx::query(&format!(
                    "UPDATE discussion_topics c SET {synced}, updated_at = $4 \
                     , edited_at = CASE WHEN (c.message,c.title) IS DISTINCT FROM (r.message,$3::text) \
                         THEN $4 ELSE c.edited_at END \
                     FROM discussion_topics r WHERE c.id = $1 AND r.id = $2"
                ))
                .bind(cid)
                .bind(root_id)
                .bind(title)
                .bind(now)
                .execute(&mut **tx)
                .await?;
                sqlx::query("UPDATE groups SET updated_at = $1 WHERE id = $2")
                    .bind(now)
                    .bind(gid)
                    .execute(&mut **tx)
                    .await?;
            }
            cid
        }
        None => {
            let cid: i64 = sqlx::query_scalar(
                "INSERT INTO discussion_topics ( \
                   title, message, context_id, context_type, context_code, user_id, root_topic_id, \
                   reply_to_entry_required_count, assignment_id, old_assignment_id, attachment_id, group_category_id, \
                   workflow_state, discussion_type, posted_at, allow_rating, only_graders_can_rate, \
                   sort_by_rating, sort_order, sort_order_locked, expanded, expanded_locked, \
                   root_account_id, subtopics_refreshed_at, created_at, updated_at) \
                 SELECT $3, r.message, $1, 'Group', 'group_' || $1, r.user_id, r.id, \
                   COALESCE(r.reply_to_entry_required_count, 0), r.assignment_id, r.assignment_id, r.attachment_id, \
                   r.group_category_id, r.workflow_state, r.discussion_type, $4, r.allow_rating, \
                   r.only_graders_can_rate, r.sort_by_rating, r.sort_order, r.sort_order_locked, \
                   r.expanded, r.expanded_locked, r.root_account_id, \
                   CASE WHEN r.group_category_id IS NULL THEN NULL ELSE TIMESTAMP '2000-01-01 00:00:00' END, $4, $4 \
                 FROM discussion_topics r WHERE r.id = $2 RETURNING id",
            )
            .bind(gid)
            .bind(root_id)
            .bind(title)
            .bind(now)
            .fetch_one(&mut **tx)
            .await?;
            // after_create :create_participant, :create_materialized_view; after_save :touch_context
            sqlx::query(
                "INSERT INTO discussion_topic_participants \
                 (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
                  root_account_id, created_at, updated_at, sort_order, summary_enabled, \
                  show_pinned_entries, has_unread_pinned_entry) \
                 SELECT $1, t.user_id, 0, 'read', \
                   EXISTS (SELECT 1 FROM group_memberships gm \
                           WHERE gm.group_id = t.context_id AND gm.user_id = t.user_id \
                             AND gm.workflow_state = 'accepted'), \
                   t.root_account_id, $2, $2, 'inherit', FALSE, TRUE, FALSE \
                 FROM discussion_topics t WHERE t.id = $1 AND t.user_id IS NOT NULL",
            )
            .bind(cid)
            .bind(now)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "INSERT INTO discussion_topic_materialized_views \
                 (discussion_topic_id, json_structure, generation_started_at, created_at, updated_at) \
                 VALUES ($1, '[]', $2, $2, $2)",
            )
            .bind(cid)
            .bind(now)
            .execute(&mut **tx)
            .await?;
            sqlx::query("UPDATE groups SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(gid)
                .execute(&mut **tx)
                .await?;
            cid
        }
    };
    Ok((id, existing.is_none()))
}

/// `DiscussionTopic#refresh_subtopics`: `ensure_child_topic_for` each planned group (a
/// new child gets the after_create participant and materialized view), then deletes
/// lingering children.
pub async fn refresh_subtopics(
    pool: &PgPool,
    root_id: i64,
    groups: &[(i64, String)],
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_id).await?;
    let mut ids = Vec::with_capacity(groups.len());
    for (gid, title) in groups {
        let (id, _) = sync_child_topic(&mut scope.tx, root_id, *gid, title, now).await?;
        ids.push(id);
    }
    // `AttachmentAssociation.copy_associations(self, sub_topics) if sub_topics.any?`
    if !ids.is_empty() {
        sqlx::query(
            "DELETE FROM attachment_associations \
             WHERE context_type = 'DiscussionTopic' AND context_id = ANY($1) AND context_concern IS NULL",
        )
        .bind(&ids)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query(
            "INSERT INTO attachment_associations \
               (context_type, context_id, attachment_id, user_id, context_concern, root_account_id, created_at, updated_at) \
             SELECT 'DiscussionTopic', t.id, a.attachment_id, a.user_id, NULL, t.root_account_id, $3, $3 \
             FROM attachment_associations a \
             CROSS JOIN unnest($2::bigint[]) WITH ORDINALITY AS k(id, n) \
             JOIN discussion_topics t ON t.id = k.id \
             WHERE a.context_type = 'DiscussionTopic' AND a.context_id = $1 AND a.context_concern IS NULL \
             ORDER BY a.id, k.n",
        )
        .bind(scope.stored(root_id)?)
        .bind(&ids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    sqlx::query(
        "UPDATE discussion_topics SET workflow_state = 'deleted' \
         WHERE root_topic_id = $1 AND NOT (id = ANY($2))",
    )
    .bind(scope.stored(root_id)?)
    .bind(&ids)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(ids)
}

/// `subscribed: !subscription_hold(user, nil)` for the author participant `create_participant`
/// just made.
pub async fn set_author_participant_subscribed(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    subscribed: bool,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topic_participants SET subscribed = $3 \
         WHERE discussion_topic_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(topic_id)?)
    .bind(scope.stored(user_id)?)
    .bind(subscribed)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Group#has_member?(user)`.
pub async fn group_has_member(pool: &PgPool, group_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM group_memberships \
         WHERE group_id = $1 AND user_id = $2 AND workflow_state = 'accepted')",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `Course#short_name` (`course_code`), the stream item `context_short_name`.
pub async fn course_code(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT course_code FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|o: Option<Option<String>>| o.flatten())
}

/// `@context.group_categories.find(id)` for a course (`None`: RecordNotFound).
pub async fn course_group_category(pool: &PgPool, course_id: i64, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM group_categories \
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2 AND deleted_at IS NULL \
           AND NOT COALESCE(non_collaborative, FALSE)",
    )
    .bind(id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CrAssignmentRow {
    pub title: Option<String>,
    pub description: Option<String>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub submission_types: Option<String>,
    pub grading_standard_id: Option<i64>,
}

/// `ConditionalRelease::Service.assignment_attributes` columns.
pub async fn cr_assignment_attributes_row(pool: &PgPool, assignment_id: i64) -> Result<Option<CrAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT title, description, points_possible, grading_type, submission_types, grading_standard_id \
         FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `courses.grading_standard_id`.
pub async fn course_grading_standard_id(pool: &PgPool, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT grading_standard_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|o: Option<Option<i64>>| o.flatten())
}

/// `DiscussionTopic#can_lock?` inputs: the assignment's `due_at` and whether it
/// has checkpoints (`None` when the assignment row is missing).
pub async fn assignment_due_at_and_checkpoints(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(Option<NaiveDateTime>, bool)>, sqlx::Error> {
    sqlx::query_as("SELECT due_at, COALESCE(has_sub_assignments, false) FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
}

/// `group_category=` on a topic update (`process_group_parameters`).
pub async fn set_topic_group_category(pool: &PgPool, topic_id: i64, category_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query("UPDATE discussion_topics SET group_category_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(topic_id)?)
        .bind(scope.stored(category_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// What blocks moving a graded topic into a group category here: entries
/// (`can_group?`), section visibility, or the overrides that
/// `validate_assignment_overrides(force_override_destroy: true)` cleans up.
pub async fn group_category_change_blocked(pool: &PgPool, topic_id: i64, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM discussion_entries WHERE discussion_topic_id = $1)
             OR EXISTS (SELECT 1 FROM discussion_topics WHERE id = $1 AND (is_section_specific OR type = 'Announcement'))
             OR EXISTS (SELECT 1 FROM assignment_overrides WHERE assignment_id = $2 AND workflow_state = 'active' AND set_type IN ('Group', 'ADHOC'))",
    )
    .bind(topic_id)
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn set_topic_summary_enabled(
    pool: &PgPool,
    topic_id: i64,
    enabled: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topics SET summary_enabled = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(topic_id)?)
    .bind(enabled)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_summary_for_topic(
    pool: &PgPool,
    topic_id: i64,
    summary_id: i64,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_account_id FROM discussion_topic_summaries \
         WHERE discussion_topic_id = $1 AND id = $2 LIMIT 1",
    )
    .bind(topic_id)
    .bind(summary_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SummaryFeedbackRow {
    pub id: i64,
    pub liked: bool,
    pub disliked: bool,
    pub summary_disabled: bool,
    pub comment: Option<String>,
}

pub async fn find_summary_feedback(
    pool: &PgPool,
    summary_id: i64,
    user_id: i64,
) -> Result<Option<SummaryFeedbackRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, liked, disliked, summary_disabled, comment \
         FROM discussion_topic_summary_feedback \
         WHERE discussion_topic_summary_id = $1 AND user_id = $2 LIMIT 1",
    )
    .bind(summary_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn upsert_summary_feedback(
    pool: &PgPool,
    summary_id: i64,
    user_id: i64,
    root_account_id: i64,
    liked: bool,
    disliked: bool,
    summary_disabled: bool,
    comment: Option<&str>,
    now: NaiveDateTime,
) -> Result<SummaryFeedbackRow, sqlx::Error> {
    if let Some(existing) = find_summary_feedback(pool, summary_id, user_id).await? {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let mut __r: SummaryFeedbackRow = sqlx::query_as(
            "UPDATE discussion_topic_summary_feedback \
             SET liked = $2, disliked = $3, summary_disabled = $4, comment = $5, updated_at = $6 \
             WHERE id = $1 \
             RETURNING id, liked, disliked, summary_disabled, comment",
        )
        .bind(scope.stored(existing.id)?)
        .bind(liked)
        .bind(disliked)
        .bind(summary_disabled)
        .bind(comment)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?; __r.id = scope.returned(__r.id)?; scope.tx.commit().await?; Ok(__r) }
    } else {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?; let mut __r: SummaryFeedbackRow = sqlx::query_as(
            "INSERT INTO discussion_topic_summary_feedback \
             (root_account_id, discussion_topic_summary_id, user_id, liked, disliked, summary_disabled, comment, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8) \
             RETURNING id, liked, disliked, summary_disabled, comment",
        )
        .bind(scope.stored(root_account_id)?)
        .bind(scope.stored(summary_id)?)
        .bind(scope.stored(user_id)?)
        .bind(liked)
        .bind(disliked)
        .bind(summary_disabled)
        .bind(comment)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?; __r.id = scope.returned(__r.id)?; scope.tx.commit().await?; Ok(__r) }
    }
}

pub async fn create_insight(
    conn: &mut sqlx::PgConnection,
    topic_id: i64,
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO discussion_topic_insights \
         (discussion_topic_id, user_id, root_account_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, 'created', $4, $4) RETURNING id",
    )
    .bind(topic_id)
    .bind(user_id)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn find_insight_entry_for_topic(
    pool: &PgPool,
    topic_id: i64,
    entry_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM discussion_topic_insight_entries \
         WHERE discussion_topic_id = $1 AND id = $2 LIMIT 1",
    )
    .bind(topic_id)
    .bind(entry_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_insight_entry_feedback(
    pool: &PgPool,
    entry_id: i64,
    reviewer_id: i64,
    liked: bool,
    disliked: bool,
    notes: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, entry_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topic_insight_entries \
         SET ai_evaluation_human_reviewer_id = $2, \
             ai_evaluation_human_feedback_liked = $3, \
             ai_evaluation_human_feedback_disliked = $4, \
             ai_evaluation_human_feedback_notes = $5, \
             updated_at = $6 \
         WHERE id = $1",
    )
    .bind(scope.stored(entry_id)?)
    .bind(scope.stored(reviewer_id)?)
    .bind(liked)
    .bind(disliked)
    .bind(notes)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn migrate_disallow_side_comment_topics(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let res = sqlx::query(
        "UPDATE discussion_topics \
         SET discussion_type = 'threaded', updated_at = $2 \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND workflow_state <> 'deleted' \
           AND (type IS NULL OR type = 'DiscussionTopic') \
           AND discussion_type = 'side_comment'",
    )
    .bind(scope.stored(course_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    let __res = res.rows_affected() as i64;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn list_side_comment_topic_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM discussion_topics \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND workflow_state <> 'deleted' \
           AND (type IS NULL OR type = 'DiscussionTopic') \
           AND discussion_type = 'side_comment'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn update_topics_discussion_type(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
    discussion_type: &str,
    now: NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    if ids.is_empty() {
        return Ok(0);
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;    let res = sqlx::query(
        "UPDATE discussion_topics \
         SET discussion_type = $3, updated_at = $4 \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND id = ANY($2) \
           AND workflow_state <> 'deleted' \
           AND (type IS NULL OR type = 'DiscussionTopic') \
           AND discussion_type = 'side_comment'",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored_slice(ids)?)
    .bind(discussion_type)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_pending_topic_a11y_scan(
    conn: &mut sqlx::PgConnection,
    topic_id: i64,
    is_announcement: bool,
) -> Result<Option<A11yScanRow>, sqlx::Error> {
    if is_announcement {
        return find_pending_announcement_a11y_scan(conn, topic_id).await;
    }
    sqlx::query_as(
        "SELECT id, course_id, discussion_topic_id AS announcement_id, resource_name, resource_workflow_state, \
                resource_updated_at, workflow_state, error_message, issue_count \
         FROM accessibility_resource_scans \
         WHERE discussion_topic_id = $1 AND workflow_state IN ('queued', 'in_progress') \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(topic_id)
    .fetch_optional(conn)
    .await
}

pub async fn upsert_topic_a11y_scan(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    root_account_id: i64,
    topic: &TopicRow,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<A11yScanRow, sqlx::Error> {
    if topic.is_announcement() {
        return upsert_announcement_a11y_scan(conn, course_id, root_account_id, topic, workflow_state, now).await;
    }
    let res_state = if topic.workflow_state == "active" {
        "published"
    } else {
        "unpublished"
    };
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans \
         WHERE discussion_topic_id = $1 ORDER BY id ASC LIMIT 1",
    )
    .bind(topic.id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE accessibility_resource_scans SET \
                course_id = $2, workflow_state = $3, resource_name = $4, \
                resource_workflow_state = $5, resource_updated_at = $6, \
                issue_count = 0, error_message = NULL, updated_at = $7 \
             WHERE id = $1 \
             RETURNING id, course_id, discussion_topic_id AS announcement_id, resource_name, resource_workflow_state, \
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(id)
        .bind(course_id)
        .bind(workflow_state)
        .bind(&topic.title)
        .bind(res_state)
        .bind(topic.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO accessibility_resource_scans \
                (course_id, root_account_id, discussion_topic_id, workflow_state, resource_name, \
                 resource_workflow_state, resource_updated_at, issue_count, is_syllabus, \
                 created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 0, false, $8, $8) \
             RETURNING id, course_id, discussion_topic_id AS announcement_id, resource_name, resource_workflow_state, \
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(course_id)
        .bind(root_account_id)
        .bind(topic.id)
        .bind(workflow_state)
        .bind(&topic.title)
        .bind(res_state)
        .bind(topic.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

pub async fn finish_topic_a11y_scan(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
    workflow_state: &str,
    issue_count: i32,
    error_message: Option<&str>,
    now: NaiveDateTime,
) -> Result<A11yScanRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE accessibility_resource_scans \
         SET workflow_state = $2, issue_count = $3, error_message = $4, updated_at = $5 \
         WHERE id = $1 \
         RETURNING id, course_id, COALESCE(announcement_id, discussion_topic_id) AS announcement_id, \
                   resource_name, resource_workflow_state, resource_updated_at, \
                   workflow_state, error_message, issue_count",
    )
    .bind(scan_id)
    .bind(workflow_state)
    .bind(issue_count)
    .bind(error_message)
    .bind(now)
    .fetch_one(conn)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_topic_a11y_issue(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
    course_id: i64,
    root_account_id: i64,
    topic_id: i64,
    is_announcement: bool,
    rule_type: &str,
    node_path: &str,
    metadata_json: &str,
    now: NaiveDateTime,
) -> Result<A11yIssueRow, sqlx::Error> {
    if is_announcement {
        return insert_announcement_a11y_issue(
            conn,
            scan_id,
            course_id,
            root_account_id,
            topic_id,
            rule_type,
            node_path,
            metadata_json,
            now,
        )
        .await;
    }
    sqlx::query_as(
        "INSERT INTO accessibility_issues \
            (accessibility_resource_scan_id, course_id, root_account_id, discussion_topic_id, \
             rule_type, node_path, metadata, workflow_state, is_syllabus, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, 'active', false, $8, $8) \
         RETURNING id, rule_type, node_path, workflow_state, metadata::text AS metadata",
    )
    .bind(scan_id)
    .bind(course_id)
    .bind(root_account_id)
    .bind(topic_id)
    .bind(rule_type)
    .bind(node_path)
    .bind(metadata_json)
    .bind(now)
    .fetch_one(conn)
    .await
}

// --- Wave 16 Batch 2 (discussions_store.rs) ---
pub async fn find_entry_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    entry_id: i64,
) -> Result<Option<EntryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT de.id, de.message, de.discussion_topic_id, de.user_id, de.parent_id,
                de.created_at, de.updated_at, de.attachment_id, de.workflow_state,
                de.deleted_at, de.editor_id, de.root_entry_id, de.depth,
                de.rating_count, de.rating_sum, de.root_account_id,
                de.is_anonymous_author, de.edited_at
         FROM discussion_entries de
         JOIN discussion_topics dt ON dt.id = de.discussion_topic_id
         WHERE de.id = $1 AND dt.context_type = $2 AND dt.context_id = $3",
    )
    .bind(entry_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

pub async fn entry_is_read_by_user(
    pool: &PgPool,
    entry_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM discussion_entry_participants
            WHERE discussion_entry_id = $1 AND user_id = $2 AND workflow_state = 'read'
         )",
    )
    .bind(entry_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}


pub async fn entry_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(t)::text FROM discussion_entries t WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn topic_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(t)::text FROM discussion_topics t WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `ActiveRecord::Base.current_xlog_location`: the primary's WAL position (`pg_lsn` text).
pub async fn current_xlog_location(pool: &PgPool) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT pg_current_wal_lsn()::text").fetch_one(pool).await
}

/// Existing `mentions.user_id` rows for a `DiscussionEntry`.
pub async fn existing_mention_user_ids(
    pool: &PgPool,
    entry_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM mentions WHERE discussion_entry_id = $1",
    )
    .bind(entry_id)
    .fetch_all(pool)
    .await
}

/// Upserts a `stream_items` row + its `stream_item_instances`, trying `UPDATE`
/// before `INSERT` so updating an existing row does not advance
/// `stream_items_id_seq` (matching Rails `StreamItem.find_or_initialize_by`).
#[allow(clippy::too_many_arguments)]
pub async fn upsert_stream_item_preserving_seq(
    pool: &PgPool,
    asset_type: &str,
    asset_id: i64,
    context_type: &str,
    context_id: i64,
    data_yaml: &str,
    user_ids: &[i64],
    read_states: &std::collections::HashMap<i64, String>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let local_yaml = scope.localize_yaml_ids(data_yaml);
    let existing: Option<i64> = sqlx::query_scalar(
        "UPDATE stream_items \
         SET data = $1, updated_at = $2 \
         WHERE asset_type = $3 AND asset_id = $4 \
         RETURNING id",
    )
    .bind(&local_yaml)
    .bind(now)
    .bind(asset_type)
    .bind(scope.stored(asset_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let raw_stream_item_id = match existing {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO stream_items \
                 (asset_type, asset_id, context_type, context_id, data, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $6) \
                 ON CONFLICT (asset_type, asset_id) \
                 DO UPDATE SET data = EXCLUDED.data, updated_at = EXCLUDED.updated_at \
                 RETURNING id",
            )
            .bind(asset_type)
            .bind(scope.stored(asset_id)?)
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(&local_yaml)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?
        }
    };
    let stream_item_id = scope.returned(raw_stream_item_id)?;
    scope.tx.commit().await?;

    let mut sorted = user_ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    for (_, group) in crate::shards::group_by_shard(&sorted) {
        let mut uscope = crate::shards::WriteScope::for_parent(pool, group[0]).await?;
        let local_stream_item_id = uscope.stored(stream_item_id)?;
        let local_context_id = uscope.stored(context_id)?;
        let local_users = uscope.stored_slice(&group)?;
        sqlx::query(
            "DELETE FROM stream_item_instances \
             WHERE stream_item_id = $1 AND user_id = ANY($2)",
        )
        .bind(local_stream_item_id)
        .bind(&local_users)
        .execute(&mut *uscope.tx)
        .await?;
        let states: Vec<&str> = group
            .iter()
            .map(|uid| read_states.get(uid).map_or("unread", String::as_str))
            .collect();
        sqlx::query(
            "INSERT INTO stream_item_instances \
             (stream_item_id, user_id, hidden, workflow_state, context_type, context_id) \
             SELECT $1, u.uid, false, u.ws, $2, $3 \
             FROM UNNEST($4::bigint[], $5::varchar[]) AS u(uid, ws)",
        )
        .bind(local_stream_item_id)
        .bind(context_type)
        .bind(local_context_id)
        .bind(&local_users)
        .bind(&states)
        .execute(&mut *uscope.tx)
        .await?;
        sqlx::query("UPDATE users SET updated_at = $1 WHERE id = ANY($2)")
            .bind(now)
            .bind(&local_users)
            .execute(&mut *uscope.tx)
            .await?;
        uscope.tx.commit().await?;
    }
    Ok(())
}

/// `each_submission_type` inside a graded topic's own `destroy`: the topic is
/// the assignment's in-memory `discussion_topic` (`inverse_of`), already
/// deleted, so only the quiz (or a page) is left to destroy.
pub async fn graded_topic_assignment_submittable(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<crate::assignments_store::DestroySubmittable, sqlx::Error> {
    use crate::assignments_store::DestroySubmittable;
    let quizzes: Vec<(i64, String)> = sqlx::query_as("SELECT id, workflow_state FROM quizzes WHERE assignment_id = $1")
        .bind(assignment_id)
        .fetch_all(pool)
        .await?;
    let page: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(match quizzes.as_slice() {
        _ if page || quizzes.len() > 1 => DestroySubmittable::Other,
        [(id, state)] if state != "deleted" => DestroySubmittable::Quiz(*id),
        _ => DestroySubmittable::None,
    })
}
