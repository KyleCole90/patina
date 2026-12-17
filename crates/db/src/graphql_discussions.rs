//! Postgres rows and queries for Wave 5 discussion GraphQL operations
//! (`GetDiscussionQuery`, `GetDiscussionTopicForEdit`, `GetDiscussionSubentriesQuery`,
//! `GetDiscussionEntryAllRootEntriesQuery`, and discussion mutations).

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

pub const TOPIC_SELECT: &str = "\
    id, title, message, context_id, context_type, type AS kind, user_id, workflow_state, \
    last_reply_at, created_at, updated_at, delayed_post_at, unlock_at, posted_at, edited_at, \
    assignment_id, attachment_id, deleted_at, root_topic_id, could_be_locked, cloned_item_id, \
    editor_id, podcast_enabled, podcast_has_student_posts, require_initial_post, \
    discussion_type, lock_at, pinned, locked, group_category_id, allow_rating, \
    only_graders_can_rate, sort_by_rating, todo_date, is_section_specific, root_account_id, \
    anonymous_state, is_anonymous_author, reply_to_entry_required_count, \
    only_visible_to_overrides, summary_enabled, sort_order, sort_order_locked, \
    expanded, expanded_locked";

pub const ENTRY_SELECT: &str = "\
    id, message, discussion_topic_id, user_id, parent_id, created_at, updated_at, edited_at, \
    attachment_id, workflow_state, deleted_at, editor_id, root_entry_id, depth, rating_count, \
    rating_sum, root_account_id, is_anonymous_author, quoted_entry_id, pin_type, pinned_by_id";

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionTopicFullRow {
    pub id: i64,
    pub title: Option<String>,
    pub message: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub kind: Option<String>,
    pub user_id: Option<i64>,
    pub workflow_state: String,
    pub last_reply_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub posted_at: Option<NaiveDateTime>,
    pub edited_at: Option<NaiveDateTime>,
    pub assignment_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub deleted_at: Option<NaiveDateTime>,
    pub root_topic_id: Option<i64>,
    pub could_be_locked: bool,
    pub cloned_item_id: Option<i64>,
    pub editor_id: Option<i64>,
    pub podcast_enabled: bool,
    pub podcast_has_student_posts: bool,
    pub require_initial_post: bool,
    pub discussion_type: Option<String>,
    pub lock_at: Option<NaiveDateTime>,
    pub pinned: bool,
    pub locked: bool,
    pub group_category_id: Option<i64>,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub sort_by_rating: bool,
    pub todo_date: Option<NaiveDateTime>,
    pub is_section_specific: bool,
    pub root_account_id: i64,
    pub anonymous_state: Option<String>,
    pub is_anonymous_author: bool,
    pub reply_to_entry_required_count: i32,
    pub only_visible_to_overrides: bool,
    pub summary_enabled: bool,
    pub sort_order: String,
    pub sort_order_locked: bool,
    pub expanded: bool,
    pub expanded_locked: bool,
}

impl DiscussionTopicFullRow {
    pub fn is_announcement(&self) -> bool {
        self.kind.as_deref() == Some("Announcement")
    }

    pub fn published(&self) -> bool {
        if self.is_announcement() {
            true
        } else {
            self.workflow_state != "unpublished"
        }
    }

    pub fn effective_delayed_post_at(&self) -> Option<NaiveDateTime> {
        self.unlock_at.or(self.delayed_post_at)
    }

    pub fn anonymous(&self) -> bool {
        matches!(
            self.anonymous_state.as_deref(),
            Some("partial_anonymity" | "full_anonymity")
        )
    }

    pub fn is_root_topic(&self) -> bool {
        self.root_topic_id.is_none() && self.group_category_id.is_some()
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionEntryFullRow {
    pub id: i64,
    pub message: Option<String>,
    pub discussion_topic_id: Option<i64>,
    pub user_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub edited_at: Option<NaiveDateTime>,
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
    pub quoted_entry_id: Option<i64>,
    pub pin_type: Option<String>,
    pub pinned_by_id: Option<i64>,
}

impl DiscussionEntryFullRow {
    pub fn deleted(&self) -> bool {
        self.workflow_state.as_deref() == Some("deleted")
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct TopicParticipantFullRow {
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
    pub preferred_language: Option<String>,
    pub show_pinned_entries: bool,
    pub has_unread_pinned_entry: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct EntryParticipantFullRow {
    pub id: i64,
    pub discussion_entry_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub forced_read_state: Option<bool>,
    pub rating: Option<i32>,
    pub report_type: Option<String>,
    pub read_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct EntryCountsRow {
    pub object_id: i64,
    pub replies_count: i64,
    pub deleted_count: i64,
    pub read_count: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct EntryVersionRow {
    pub id: i64,
    pub discussion_entry_id: i64,
    pub version: Option<i64>,
    pub message: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
    pub time_zone: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AttachmentFullRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub filename: Option<String>,
    pub uuid: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub folder_id: Option<i64>,
    pub locked: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub file_state: Option<String>,
    pub workflow_state: String,
    pub usage_rights_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct UsageRightsRow {
    pub id: i64,
    pub legal_copyright: Option<String>,
    pub license: Option<String>,
    pub use_justification: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseSectionFullRow {
    pub id: i64,
    pub name: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupCategoryInfoRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub context_type: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupWithCountRow {
    pub id: i64,
    pub name: Option<String>,
    pub non_collaborative: Option<bool>,
    pub members_count: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct ChildTopicRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub context_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseMetaRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub time_zone: Option<String>,
    pub settings: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub conclude_at: Option<NaiveDateTime>,
    pub enrollment_term_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupContextRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
    pub root_account_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub workflow_state: String,
    pub context_id: i64,
    pub assignment_group_id: Option<i64>,
    pub grading_standard_id: Option<i64>,
    pub peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<NaiveDateTime>,
    pub intra_group_peer_reviews: bool,
    pub only_visible_to_overrides: bool,
    pub post_to_sis: Option<bool>,
    pub important_dates: bool,
    pub has_sub_assignments: bool,
    pub suppress_assignment: bool,
    pub group_category_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub could_be_locked: bool,
    pub sub_assignment_tag: Option<String>,
    pub parent_assignment_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentOverrideFullRow {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub title: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub due_at_overridden: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub unlock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub unassign_item: bool,
    pub context_module_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct TopicModuleTagLockRow {
    pub tag_id: i64,
    pub position: Option<i32>,
    pub module_id: i64,
    pub module_name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
    pub unlock_at: Option<NaiveDateTime>,
    pub prerequisites: Option<String>,
    pub require_sequential_progress: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SubAssignmentSubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub submission_type: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub cached_tardiness: Option<String>,
    pub late_policy_status: Option<String>,
    pub excused: Option<bool>,
    pub sub_assignment_tag: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessmentRequestRow {
    pub id: i64,
    pub user_id: i64,
    pub user_short_name: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentGroupSimpleRow {
    pub id: i64,
    pub name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextModuleSimpleRow {
    pub id: i64,
    pub name: Option<String>,
}

// ============================================================================
// Topic & Context Lookups
// ============================================================================

pub async fn find_topic(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Option<DiscussionTopicFullRow>, sqlx::Error> {
    let sql = format!("SELECT {TOPIC_SELECT} FROM public.discussion_topics WHERE id = $1");
    sqlx::query_as(&sql).bind(topic_id).fetch_optional(pool).await
}

pub async fn find_course_meta(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<CourseMetaRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, time_zone, settings, account_id, root_account_id, \
                conclude_at, enrollment_term_id \
         FROM public.courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_group_context(
    pool: &PgPool,
    group_id: i64,
) -> Result<Option<GroupContextRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_id, context_type, workflow_state, root_account_id \
         FROM public.groups WHERE id = $1",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

pub async fn topic_has_master_course_restrictions(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.master_courses_child_content_tags \
           WHERE content_type = 'DiscussionTopic' AND content_id = $1 \
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn course_user_count(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    let row: (i64,) = sqlx::query_as(
        "SELECT COUNT(DISTINCT e.user_id) \
         FROM public.enrollments e \
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 \
           AND e.type <> 'StudentViewEnrollment' \
           AND es.state IN ('active', 'invited', 'creation_pending')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn section_user_counts(
    pool: &PgPool,
    section_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if section_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT e.course_section_id, COUNT(DISTINCT e.user_id) \
         FROM public.enrollments e \
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_section_id = ANY($1) \
           AND e.type <> 'StudentViewEnrollment' \
           AND es.state IN ('active', 'invited', 'creation_pending') \
         GROUP BY e.course_section_id",
    )
    .bind(section_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn topic_course_sections(
    pool: &PgPool,
    topic_id: i64,
    filter_student_user_id: Option<i64>,
) -> Result<Vec<CourseSectionFullRow>, sqlx::Error> {
    if let Some(uid) = filter_student_user_id {
        sqlx::query_as(
            "SELECT DISTINCT cs.id, cs.name, cs.created_at, cs.updated_at \
             FROM public.course_sections cs \
             INNER JOIN public.discussion_topic_section_visibilities v \
               ON v.course_section_id = cs.id \
             INNER JOIN public.enrollments e \
               ON e.course_section_id = cs.id \
              AND e.user_id = $2 \
              AND e.type = 'StudentEnrollment' \
              AND e.workflow_state <> 'deleted' \
             WHERE v.discussion_topic_id = $1 \
               AND v.workflow_state = 'active' \
               AND cs.workflow_state <> 'deleted' \
             ORDER BY cs.id ASC",
        )
        .bind(topic_id)
        .bind(uid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT cs.id, cs.name, cs.created_at, cs.updated_at \
             FROM public.course_sections cs \
             INNER JOIN public.discussion_topic_section_visibilities v \
               ON v.course_section_id = cs.id \
             WHERE v.discussion_topic_id = $1 \
               AND v.workflow_state = 'active' \
               AND cs.workflow_state <> 'deleted' \
             ORDER BY cs.id ASC",
        )
        .bind(topic_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn child_topics_for_root(
    pool: &PgPool,
    root_topic_id: i64,
) -> Result<Vec<ChildTopicRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT dt.id, dt.context_id, dt.context_type, g.name AS context_name \
         FROM public.discussion_topics dt \
         INNER JOIN public.groups g ON dt.context_type = 'Group' AND g.id = dt.context_id \
         WHERE dt.root_topic_id = $1 \
           AND dt.workflow_state <> 'deleted' \
           AND g.workflow_state <> 'deleted' \
         ORDER BY g.name ASC, dt.id ASC",
    )
    .bind(root_topic_id)
    .fetch_all(pool)
    .await
}

pub async fn find_group_category(
    pool: &PgPool,
    category_id: i64,
) -> Result<Option<GroupCategoryInfoRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_id, context_type \
         FROM public.group_categories \
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(category_id)
    .fetch_optional(pool)
    .await
}

pub async fn active_groups_in_category(
    pool: &PgPool,
    category_id: i64,
) -> Result<Vec<GroupWithCountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.name, g.non_collaborative, \
                (SELECT COUNT(*) FROM public.group_memberships gm \
                 WHERE gm.group_id = g.id AND gm.workflow_state = 'accepted') AS members_count \
         FROM public.groups g \
         WHERE g.group_category_id = $1 \
           AND g.workflow_state <> 'deleted' \
         ORDER BY LOWER(COALESCE(g.name, '')) ASC, g.id ASC",
    )
    .bind(category_id)
    .fetch_all(pool)
    .await
}

pub async fn user_accepted_group_ids_in_category(
    pool: &PgPool,
    category_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT g.id \
         FROM public.groups g \
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id \
         WHERE g.group_category_id = $1 \
           AND g.workflow_state <> 'deleted' \
           AND gm.user_id = $2 \
           AND gm.workflow_state = 'accepted' \
         ORDER BY g.id ASC",
    )
    .bind(category_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub async fn user_is_group_member(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.group_memberships \
           WHERE group_id = $1 AND user_id = $2 AND workflow_state = 'accepted' \
         )",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn child_topic_for_user(
    pool: &PgPool,
    root_topic_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT dt.id \
         FROM public.discussion_topics dt \
         INNER JOIN public.groups g ON dt.context_type = 'Group' AND g.id = dt.context_id \
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id \
         WHERE dt.root_topic_id = $1 \
           AND dt.workflow_state <> 'deleted' \
           AND g.workflow_state <> 'deleted' \
           AND gm.user_id = $2 \
           AND gm.workflow_state = 'accepted' \
         LIMIT 1",
    )
    .bind(root_topic_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.0))
}

// ============================================================================
// Topic Participants, Unread Counts, Initial Post Gating, Can Unpublish
// ============================================================================

pub async fn find_topic_participant(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<Option<TopicParticipantFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, discussion_topic_id, user_id, unread_entry_count, workflow_state, \
                subscribed, root_account_id, sort_order, expanded, summary_enabled, \
                preferred_language, show_pinned_entries, has_unread_pinned_entry \
         FROM public.discussion_topic_participants \
         WHERE discussion_topic_id = $1 AND user_id = $2 \
         LIMIT 1",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_child_topic_participant(
    pool: &PgPool,
    child_topic_ids: &[i64],
    user_id: i64,
) -> Result<Option<TopicParticipantFullRow>, sqlx::Error> {
    if child_topic_ids.is_empty() {
        return Ok(None);
    }
    sqlx::query_as(
        "SELECT id, discussion_topic_id, user_id, unread_entry_count, workflow_state, \
                subscribed, root_account_id, sort_order, expanded, summary_enabled, \
                preferred_language, show_pinned_entries, has_unread_pinned_entry \
         FROM public.discussion_topic_participants \
         WHERE discussion_topic_id = ANY($1) AND user_id = $2 \
         LIMIT 1",
    )
    .bind(child_topic_ids)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_topic_participants_by_users(
    pool: &PgPool,
    topic_id: i64,
    user_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT user_id, id \
         FROM public.discussion_topic_participants \
         WHERE discussion_topic_id = $1 AND user_id = ANY($2)",
    )
    .bind(topic_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn insert_default_topic_participant(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
    root_account_id: i64,
    unread_entry_count: i32,
    subscribed: bool,
    summary_enabled: bool,
    now: NaiveDateTime,
) -> Result<TopicParticipantFullRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let mut __res: TopicParticipantFullRow = {
    sqlx::query_as(
        "INSERT INTO discussion_topic_participants \
           (discussion_topic_id, user_id, unread_entry_count, workflow_state, subscribed, \
            root_account_id, sort_order, summary_enabled, created_at, updated_at) \
         VALUES ($1, $2, $3, 'unread', $4, $5, 'inherit', $6, $7, $7) \
         ON CONFLICT (discussion_topic_id, user_id) DO UPDATE SET updated_at = discussion_topic_participants.updated_at \
         RETURNING id, discussion_topic_id, user_id, unread_entry_count, workflow_state, \
                   subscribed, root_account_id, sort_order, expanded, summary_enabled, \
                   preferred_language, show_pinned_entries, has_unread_pinned_entry",
    )
    .bind(scope.stored(topic_id)?)
    .bind(scope.stored(user_id)?)
    .bind(unread_entry_count.max(0))
    .bind(subscribed)
    .bind(scope.stored(root_account_id)?)
    .bind(summary_enabled)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.discussion_topic_id = scope.returned(__res.discussion_topic_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn user_has_active_entry_in_topic(
    pool: &PgPool,
    topic_id: i64,
    user_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(false);
    }
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.discussion_entries \
           WHERE discussion_topic_id = $1 \
             AND workflow_state <> 'deleted' \
             AND user_id = ANY($2) \
         )",
    )
    .bind(topic_id)
    .bind(user_ids)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn user_has_top_level_entry_in_topic(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.discussion_entries \
           WHERE discussion_topic_id = $1 \
             AND workflow_state <> 'deleted' \
             AND root_entry_id IS NULL \
             AND user_id = $2 \
         )",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn observer_associated_user_ids(
    pool: &PgPool,
    course_id: i64,
    observer_user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT associated_user_id \
         FROM public.enrollments \
         WHERE course_id = $1 \
           AND user_id = $2 \
           AND type = 'ObserverEnrollment' \
           AND workflow_state = 'active' \
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(observer_user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub async fn course_admin_enrollment_user_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(false);
    }
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.enrollments \
           WHERE course_id = $1 \
             AND user_id = ANY($2) \
             AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
             AND workflow_state = 'active' \
         )",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn topic_has_student_entries(
    pool: &PgPool,
    topic_ids: &[i64],
    course_id: Option<i64>,
    group_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(false);
    }
    if let Some(cid) = course_id {
        let row: (bool,) = sqlx::query_as(
            "SELECT EXISTS( \
               SELECT 1 FROM public.discussion_entries de \
               INNER JOIN public.enrollments e \
                 ON e.user_id = de.user_id \
                AND e.course_id = $2 \
                AND e.type = 'StudentEnrollment' \
                AND e.workflow_state <> 'deleted' \
               WHERE de.discussion_topic_id = ANY($1) \
                 AND de.workflow_state <> 'deleted' \
             )",
        )
        .bind(topic_ids)
        .bind(cid)
        .fetch_one(pool)
        .await?;
        Ok(row.0)
    } else if let Some(gid) = group_id {
        let row: (bool,) = sqlx::query_as(
            "SELECT EXISTS( \
               SELECT 1 FROM public.discussion_entries de \
               INNER JOIN public.group_memberships gm \
                 ON gm.user_id = de.user_id \
                AND gm.group_id = $2 \
                AND gm.workflow_state = 'accepted' \
               WHERE de.discussion_topic_id = ANY($1) \
                 AND de.workflow_state <> 'deleted' \
             )",
        )
        .bind(topic_ids)
        .bind(gid)
        .fetch_one(pool)
        .await?;
        Ok(row.0)
    } else {
        Ok(false)
    }
}

pub async fn assignment_has_any_submissions(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.submissions s \
           INNER JOIN public.enrollments e \
             ON e.user_id = s.user_id AND e.course_id = s.course_id \
            AND e.type = 'StudentEnrollment' AND e.workflow_state <> 'deleted' \
           WHERE (s.assignment_id = $1 \
                  OR s.assignment_id IN (SELECT id FROM public.assignments WHERE parent_assignment_id = $1)) \
             AND s.workflow_state NOT IN ('deleted', 'unsubmitted') \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn assignment_has_rubric(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.rubric_associations \
           WHERE association_type = 'Assignment' \
             AND association_id = $1 \
             AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

// ============================================================================
// Discussion Entries, Counts, Versions, Reports, Participants
// ============================================================================

pub async fn find_entry(
    pool: &PgPool,
    entry_id: i64,
) -> Result<Option<DiscussionEntryFullRow>, sqlx::Error> {
    let sql = format!("SELECT {ENTRY_SELECT} FROM public.discussion_entries WHERE id = $1");
    sqlx::query_as(&sql).bind(entry_id).fetch_optional(pool).await
}

pub async fn entries_by_ids(
    pool: &PgPool,
    entry_ids: &[i64],
) -> Result<HashMap<i64, DiscussionEntryFullRow>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!("SELECT {ENTRY_SELECT} FROM public.discussion_entries WHERE id = ANY($1)");
    let rows: Vec<DiscussionEntryFullRow> = sqlx::query_as(&sql)
        .bind(entry_ids)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn all_entries_for_topic(
    pool: &PgPool,
    topic_id: i64,
    sort_asc: bool,
) -> Result<Vec<DiscussionEntryFullRow>, sqlx::Error> {
    let dir = if sort_asc { "ASC" } else { "DESC" };
    let sql = format!(
        "SELECT {ENTRY_SELECT} FROM public.discussion_entries \
         WHERE discussion_topic_id = $1 \
         ORDER BY created_at {dir}, id {dir}"
    );
    sqlx::query_as(&sql).bind(topic_id).fetch_all(pool).await
}

pub async fn pinned_entries_for_topic(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Vec<DiscussionEntryFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {ENTRY_SELECT} FROM public.discussion_entries \
         WHERE discussion_topic_id = $1 AND pin_type IS NOT NULL \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(topic_id).fetch_all(pool).await
}

pub async fn root_discussion_replies(
    pool: &PgPool,
    root_entry_id: i64,
    sort_asc: bool,
) -> Result<Vec<DiscussionEntryFullRow>, sqlx::Error> {
    let dir = if sort_asc { "ASC" } else { "DESC" };
    let sql = format!(
        "SELECT {ENTRY_SELECT} FROM public.discussion_entries \
         WHERE root_entry_id = $1 AND parent_id = root_entry_id \
         ORDER BY created_at {dir}, id {dir}"
    );
    sqlx::query_as(&sql)
        .bind(root_entry_id)
        .fetch_all(pool)
        .await
}

pub async fn child_discussion_subentries(
    pool: &PgPool,
    parent_entry_id: i64,
    sort_asc: bool,
) -> Result<Vec<DiscussionEntryFullRow>, sqlx::Error> {
    let dir = if sort_asc { "ASC" } else { "DESC" };
    let sql = format!(
        "SELECT {ENTRY_SELECT} FROM public.discussion_entries \
         WHERE parent_id = $1 \
         ORDER BY created_at {dir}, id {dir}"
    );
    sqlx::query_as(&sql)
        .bind(parent_entry_id)
        .fetch_all(pool)
        .await
}

pub async fn flattened_subentries_for_root(
    pool: &PgPool,
    root_entry_id: i64,
) -> Result<Vec<DiscussionEntryFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {ENTRY_SELECT} FROM public.discussion_entries \
         WHERE root_entry_id = $1 \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql)
        .bind(root_entry_id)
        .fetch_all(pool)
        .await
}

pub async fn subentries_counts_by_parent(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT parent_id, COUNT(*) \
         FROM public.discussion_entries \
         WHERE parent_id = ANY($1) \
         GROUP BY parent_id",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn last_reply_created_at_by_root(
    pool: &PgPool,
    root_ids: &[i64],
) -> Result<HashMap<i64, NaiveDateTime>, sqlx::Error> {
    if root_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, NaiveDateTime)> = sqlx::query_as(
        "SELECT root_entry_id, MAX(created_at) \
         FROM public.discussion_entries \
         WHERE root_entry_id = ANY($1) \
         GROUP BY root_entry_id",
    )
    .bind(root_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn entry_counts_for_topics(
    pool: &PgPool,
    topic_ids: &[i64],
    user_id: i64,
) -> Result<HashMap<i64, (i64, i64)>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<EntryCountsRow> = sqlx::query_as(
        "SELECT de.discussion_topic_id AS object_id, \
                COALESCE(SUM(CASE WHEN de.workflow_state <> 'deleted' THEN 1 ELSE 0 END), 0)::bigint AS replies_count, \
                COALESCE(SUM(CASE WHEN de.workflow_state = 'deleted' THEN 1 ELSE 0 END), 0)::bigint AS deleted_count, \
                COALESCE(SUM(CASE WHEN dep.workflow_state = 'read' AND de.workflow_state <> 'deleted' THEN 1 ELSE 0 END), 0)::bigint AS read_count \
         FROM public.discussion_entries de \
         LEFT OUTER JOIN public.discussion_entry_participants dep \
           ON dep.discussion_entry_id = de.id AND dep.user_id = $2 \
         WHERE de.discussion_topic_id = ANY($1) \
         GROUP BY de.discussion_topic_id",
    )
    .bind(topic_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.object_id, (r.replies_count, r.replies_count - r.read_count)))
        .collect())
}

pub async fn entry_counts_for_roots(
    pool: &PgPool,
    root_ids: &[i64],
    user_id: i64,
) -> Result<HashMap<i64, (i64, i64)>, sqlx::Error> {
    if root_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<EntryCountsRow> = sqlx::query_as(
        "SELECT de.root_entry_id AS object_id, \
                COALESCE(SUM(CASE WHEN de.workflow_state <> 'deleted' THEN 1 ELSE 0 END), 0)::bigint AS replies_count, \
                COALESCE(SUM(CASE WHEN de.workflow_state = 'deleted' THEN 1 ELSE 0 END), 0)::bigint AS deleted_count, \
                COALESCE(SUM(CASE WHEN dep.workflow_state = 'read' AND de.workflow_state <> 'deleted' THEN 1 ELSE 0 END), 0)::bigint AS read_count \
         FROM public.discussion_entries de \
         LEFT OUTER JOIN public.discussion_entry_participants dep \
           ON dep.discussion_entry_id = de.id AND dep.user_id = $2 \
         WHERE de.root_entry_id = ANY($1) \
         GROUP BY de.root_entry_id",
    )
    .bind(root_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.object_id, (r.replies_count, r.replies_count - r.read_count)))
        .collect())
}

pub async fn entry_participants_for_user(
    pool: &PgPool,
    entry_ids: &[i64],
    user_id: i64,
) -> Result<HashMap<i64, EntryParticipantFullRow>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<EntryParticipantFullRow> = sqlx::query_as(
        "SELECT id, discussion_entry_id, user_id, workflow_state, forced_read_state, \
                rating, report_type, read_at \
         FROM public.discussion_entry_participants \
         WHERE discussion_entry_id = ANY($1) AND user_id = $2",
    )
    .bind(entry_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.discussion_entry_id, r)).collect())
}

pub async fn entry_versions_for_entries(
    pool: &PgPool,
    entry_ids: &[i64],
) -> Result<HashMap<i64, Vec<EntryVersionRow>>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<EntryVersionRow> = sqlx::query_as(
        "SELECT id, discussion_entry_id, version, message, created_at, updated_at \
         FROM public.discussion_entry_versions \
         WHERE discussion_entry_id = ANY($1) \
         ORDER BY discussion_entry_id ASC, version ASC, id ASC",
    )
    .bind(entry_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<EntryVersionRow>> = HashMap::new();
    for r in rows {
        map.entry(r.discussion_entry_id).or_default().push(r);
    }
    Ok(map)
}

pub async fn entry_report_type_counts(
    pool: &PgPool,
    entry_ids: &[i64],
) -> Result<HashMap<i64, (i64, i64, i64)>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT discussion_entry_id, report_type, COUNT(*) \
         FROM public.discussion_entry_participants \
         WHERE discussion_entry_id = ANY($1) AND report_type IS NOT NULL \
         GROUP BY discussion_entry_id, report_type",
    )
    .bind(entry_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, (i64, i64, i64)> = HashMap::new();
    for (eid, rt, cnt) in rows {
        let entry = map.entry(eid).or_insert((0, 0, 0));
        match rt.as_str() {
            "inappropriate" => entry.0 += cnt,
            "offensive" => entry.1 += cnt,
            "other" => entry.2 += cnt,
            _ => {}
        }
    }
    Ok(map)
}

// ============================================================================
// Users, Course Roles, Attachments, Usage Rights
// ============================================================================

pub async fn users_by_ids(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<HashMap<i64, DiscussionUserRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<DiscussionUserRow> = sqlx::query_as(
        "SELECT id, name, short_name, pronouns, avatar_image_url, avatar_image_source, \
                avatar_state, time_zone \
         FROM public.users WHERE id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

/// `Loaders::CourseRoleLoader` (when `built_in_only` is true or false).
pub async fn course_roles_for_users(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    built_in_only: bool,
) -> Result<HashMap<i64, Vec<String>>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = if built_in_only {
        sqlx::query_as(
            "SELECT DISTINCT e.user_id, e.type \
             FROM public.enrollments e \
             INNER JOIN public.courses c ON c.id = e.course_id \
             INNER JOIN public.roles r ON r.id = e.role_id \
             WHERE e.course_id = $1 \
               AND e.user_id = ANY($2) \
               AND e.workflow_state <> 'deleted' \
               AND c.workflow_state <> 'deleted' \
               AND r.workflow_state = 'built_in' \
             ORDER BY e.user_id ASC, e.type ASC",
        )
        .bind(course_id)
        .bind(user_ids)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT DISTINCT e.user_id, e.type \
             FROM public.enrollments e \
             INNER JOIN public.courses c ON c.id = e.course_id \
             WHERE e.course_id = $1 \
               AND e.user_id = ANY($2) \
               AND e.workflow_state <> 'deleted' \
               AND c.workflow_state <> 'deleted' \
             ORDER BY e.user_id ASC, e.type ASC",
        )
        .bind(course_id)
        .bind(user_ids)
        .fetch_all(pool)
        .await?
    };
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    for (uid, role_type) in rows {
        map.entry(uid).or_default().push(role_type);
    }
    Ok(map)
}

pub async fn attachments_by_ids(
    pool: &PgPool,
    attachment_ids: &[i64],
) -> Result<HashMap<i64, AttachmentFullRow>, sqlx::Error> {
    if attachment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<AttachmentFullRow> = sqlx::query_as(
        "SELECT id, display_name, filename, uuid, \
                COALESCE(context_id, 0) AS context_id, \
                COALESCE(context_type, '') AS context_type, \
                folder_id, \
                COALESCE(locked, false) AS locked, \
                lock_at, unlock_at, \
                COALESCE(could_be_locked, false) AS could_be_locked, \
                file_state, \
                COALESCE(workflow_state, '') AS workflow_state, \
                usage_rights_id \
         FROM public.attachments WHERE id = ANY($1)",
    )
    .bind(attachment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn usage_rights_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, UsageRightsRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<UsageRightsRow> = sqlx::query_as(
        "SELECT id, legal_copyright, license, use_justification \
         FROM public.usage_rights WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

// ============================================================================
// Assignments, Overrides, Checkpoints, Submissions, Peer Reviews
// ============================================================================

pub async fn find_assignment_for_discussion(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<DiscussionAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, description, due_at, unlock_at, lock_at, points_possible, \
                grading_type, workflow_state, context_id, assignment_group_id, \
                grading_standard_id, peer_reviews, anonymous_peer_reviews, \
                automatic_peer_reviews, peer_review_count, peer_reviews_due_at, \
                intra_group_peer_reviews, only_visible_to_overrides, post_to_sis, \
                important_dates, has_sub_assignments, suppress_assignment, \
                group_category_id, sis_source_id, could_be_locked, \
                sub_assignment_tag, parent_assignment_id \
         FROM public.assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn sub_assignments_for_parent(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Vec<DiscussionAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, description, due_at, unlock_at, lock_at, points_possible, \
                grading_type, workflow_state, context_id, assignment_group_id, \
                grading_standard_id, peer_reviews, anonymous_peer_reviews, \
                automatic_peer_reviews, peer_review_count, peer_reviews_due_at, \
                intra_group_peer_reviews, only_visible_to_overrides, post_to_sis, \
                important_dates, has_sub_assignments, suppress_assignment, \
                group_category_id, sis_source_id, could_be_locked, \
                sub_assignment_tag, parent_assignment_id \
         FROM public.assignments \
         WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY CASE sub_assignment_tag \
                    WHEN 'reply_to_topic' THEN 0 \
                    WHEN 'reply_to_entry' THEN 1 \
                    ELSE 2 END, id ASC",
    )
    .bind(parent_assignment_id)
    .fetch_all(pool)
    .await
}

/// DiscussionEntry.unread_for_user_before binds a String to a PostgreSQL
/// timestamp comparison. Offsets are ignored and PostgreSQL accepts date-only
/// values, relative dates and other forms that are not RFC 3339.
pub async fn unread_cutoff(pool: &PgPool, value: &str) -> Result<NaiveDateTime, sqlx::Error> {
    sqlx::query_scalar("SELECT $1::text::timestamp without time zone")
        .bind(value)
        .fetch_one(pool)
        .await
}

pub async fn active_overrides_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<AssignmentOverrideFullRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, assignment_id, discussion_topic_id, set_type, set_id, title, \
                due_at, COALESCE(due_at_overridden, false) AS due_at_overridden, \
                unlock_at, COALESCE(unlock_at_overridden, false) AS unlock_at_overridden, \
                lock_at, COALESCE(lock_at_overridden, false) AS lock_at_overridden, \
                unassign_item, context_module_id \
         FROM public.assignment_overrides \
         WHERE assignment_id = ANY($1) AND workflow_state = 'active' \
         ORDER BY id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn overrides_by_priority(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AssignmentOverrideFullRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, assignment_id, discussion_topic_id, set_type, set_id, title, \
                due_at, COALESCE(due_at_overridden, false) AS due_at_overridden, \
                unlock_at, COALESCE(unlock_at_overridden, false) AS unlock_at_overridden, \
                lock_at, COALESCE(lock_at_overridden, false) AS lock_at_overridden, \
                unassign_item, context_module_id \
         FROM public.assignment_overrides \
         WHERE id = ANY($1) AND workflow_state = 'active' \
         ORDER BY array_position($1::bigint[], id)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn active_overrides_for_topic(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Vec<AssignmentOverrideFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, discussion_topic_id, set_type, set_id, title, \
                due_at, COALESCE(due_at_overridden, false) AS due_at_overridden, \
                unlock_at, COALESCE(unlock_at_overridden, false) AS unlock_at_overridden, \
                lock_at, COALESCE(lock_at_overridden, false) AS lock_at_overridden, \
                unassign_item, context_module_id \
         FROM public.assignment_overrides \
         WHERE discussion_topic_id = $1 AND workflow_state = 'active' \
         ORDER BY id ASC",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

pub async fn active_overrides_for_modules(
    pool: &PgPool,
    module_ids: &[i64],
) -> Result<Vec<AssignmentOverrideFullRow>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, assignment_id, discussion_topic_id, set_type, set_id, title, \
                due_at, COALESCE(due_at_overridden, false) AS due_at_overridden, \
                unlock_at, COALESCE(unlock_at_overridden, false) AS unlock_at_overridden, \
                lock_at, COALESCE(lock_at_overridden, false) AS lock_at_overridden, \
                unassign_item, context_module_id \
         FROM public.assignment_overrides \
         WHERE context_module_id = ANY($1) AND workflow_state = 'active' \
         ORDER BY id ASC",
    )
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn folder_is_locked(
    pool: &PgPool,
    folder_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "WITH RECURSIVE anc AS ( \
           SELECT id, parent_folder_id, locked, lock_at, unlock_at \
           FROM public.folders WHERE id = $1 \
           UNION ALL \
           SELECT f.id, f.parent_folder_id, f.locked, f.lock_at, f.unlock_at \
           FROM public.folders f \
           INNER JOIN anc a ON f.id = a.parent_folder_id \
         ) \
         SELECT EXISTS( \
           SELECT 1 FROM anc \
           WHERE COALESCE(locked, false) \
              OR (lock_at IS NOT NULL AND lock_at < $2) \
              OR (unlock_at IS NOT NULL AND unlock_at > $2) \
         )",
    )
    .bind(folder_id)
    .bind(now)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn attachment_has_active_module_tags(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.content_tags ct \
           INNER JOIN public.context_modules cm ON cm.id = ct.context_module_id \
           WHERE ct.content_type = 'Attachment' \
             AND ct.content_id = $1 \
             AND ct.tag_type = 'context_module' \
             AND ct.workflow_state <> 'deleted' \
             AND cm.workflow_state <> 'deleted' \
         )",
    )
    .bind(attachment_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn topic_module_tags_for_lock(
    pool: &PgPool,
    topic_id: i64,
) -> Result<Vec<TopicModuleTagLockRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ct.id AS tag_id, ct.position, cm.id AS module_id, cm.name AS module_name, \
                cm.context_type, cm.context_id, cm.workflow_state, \
                cm.unlock_at, cm.prerequisites, cm.require_sequential_progress \
         FROM public.content_tags ct \
         INNER JOIN public.context_modules cm ON cm.id = ct.context_module_id \
         WHERE ct.content_type = 'DiscussionTopic' \
           AND ct.content_id = $1 \
           AND ct.tag_type = 'context_module' \
           AND ct.workflow_state <> 'deleted' \
           AND cm.workflow_state <> 'deleted' \
         ORDER BY ct.id ASC",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await
}

pub async fn override_student_ids(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT assignment_override_id, user_id \
         FROM public.assignment_override_students \
         WHERE assignment_override_id = ANY($1) AND workflow_state = 'active' \
         ORDER BY id ASC",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (oid, uid) in rows {
        map.entry(oid).or_default().push(uid);
    }
    Ok(map)
}

pub async fn sub_assignment_submissions_for_user(
    pool: &PgPool,
    parent_assignment_id: i64,
    user_id: i64,
) -> Result<Vec<SubAssignmentSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.user_id, s.workflow_state, s.submission_type, \
                s.submitted_at, s.cached_due_date, s.cached_tardiness, s.late_policy_status, \
                s.excused, a.sub_assignment_tag \
         FROM public.submissions s \
         INNER JOIN public.assignments a ON a.id = s.assignment_id \
         WHERE a.parent_assignment_id = $1 \
           AND a.workflow_state <> 'deleted' \
           AND s.user_id = $2 \
           AND s.workflow_state <> 'deleted' \
         ORDER BY s.id ASC",
    )
    .bind(parent_assignment_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn assessment_requests_for_assignment_and_user(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    assessor_id: i64,
) -> Result<Vec<AssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id, ar.user_id, COALESCE(NULLIF(u.short_name, ''), u.name) AS user_short_name, ar.workflow_state, \
                ar.created_at, ar.updated_at \
         FROM public.assessment_requests ar \
         INNER JOIN public.submissions s \
           ON ar.asset_type = 'Submission' AND s.id = ar.asset_id \
         INNER JOIN public.users u ON u.id = ar.user_id \
         WHERE s.assignment_id = $1 \
           AND ar.assessor_id = $2 \
           AND ar.workflow_state <> 'deleted' \
           AND EXISTS( \
             SELECT 1 FROM public.enrollments e \
             INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
             WHERE e.course_id = $3 \
               AND e.user_id = ar.user_id \
               AND e.type = 'StudentEnrollment' \
               AND es.state = 'active' \
           ) \
         ORDER BY ar.id ASC",
    )
    .bind(assignment_id)
    .bind(assessor_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn find_assignment_group_simple(
    pool: &PgPool,
    ag_id: i64,
) -> Result<Option<AssignmentGroupSimpleRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name FROM public.assignment_groups WHERE id = $1")
        .bind(ag_id)
        .fetch_optional(pool)
        .await
}

pub async fn assignment_has_lti_asset_processors(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.lti_asset_processors \
           WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn course_sections_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, CourseSectionFullRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<CourseSectionFullRow> = sqlx::query_as(
        "SELECT id, name, created_at, updated_at \
         FROM public.course_sections WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn groups_by_ids_with_counts(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, GroupWithCountRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<GroupWithCountRow> = sqlx::query_as(
        "SELECT g.id, g.name, g.non_collaborative, \
                (SELECT COUNT(*) FROM public.group_memberships gm \
                 WHERE gm.group_id = g.id AND gm.workflow_state = 'accepted') AS members_count \
         FROM public.groups g \
         WHERE g.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn context_modules_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, ContextModuleSimpleRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<ContextModuleSimpleRow> = sqlx::query_as(
        "SELECT id, name FROM public.context_modules WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

pub async fn topic_module_ids_without_overrides(
    pool: &PgPool,
    topic_id: i64,
) -> Result<(Vec<i64>, bool, bool), sqlx::Error> {
    let mod_rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT cm.id \
         FROM public.content_tags ct \
         INNER JOIN public.context_modules cm ON cm.id = ct.context_module_id \
         WHERE ct.content_type = 'DiscussionTopic' \
           AND ct.content_id = $1 \
           AND ct.workflow_state <> 'deleted' \
           AND cm.workflow_state <> 'deleted'",
    )
    .bind(topic_id)
    .fetch_all(pool)
    .await?;
    let mod_ids: Vec<i64> = mod_rows.into_iter().map(|r| r.0).collect();
    if mod_ids.is_empty() {
        return Ok((mod_ids, false, false));
    }
    let ov_rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT context_module_id \
         FROM public.assignment_overrides \
         WHERE context_module_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(&mod_ids)
    .fetch_all(pool)
    .await?;
    let ov_set: HashSet<i64> = ov_rows.into_iter().map(|r| r.0).collect();
    let has_mod_without_ov = mod_ids.iter().any(|id| !ov_set.contains(id));
    Ok((mod_ids, has_mod_without_ov, !ov_set.is_empty()))
}

pub async fn assignment_module_ids_without_overrides(
    pool: &PgPool,
    assignment_id: i64,
    topic_id: i64,
) -> Result<(Vec<i64>, bool, bool), sqlx::Error> {
    let mod_rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT cm.id \
         FROM public.content_tags ct \
         INNER JOIN public.context_modules cm ON cm.id = ct.context_module_id \
         WHERE ((ct.content_type = 'DiscussionTopic' AND ct.content_id = $2) \
             OR (ct.content_type = 'Assignment' AND ct.content_id = $1)) \
           AND ct.workflow_state <> 'deleted' \
           AND cm.workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .bind(topic_id)
    .fetch_all(pool)
    .await?;
    let mod_ids: Vec<i64> = mod_rows.into_iter().map(|r| r.0).collect();
    if mod_ids.is_empty() {
        return Ok((mod_ids, false, false));
    }
    let ov_rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT context_module_id \
         FROM public.assignment_overrides \
         WHERE context_module_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(&mod_ids)
    .fetch_all(pool)
    .await?;
    let ov_set: HashSet<i64> = ov_rows.into_iter().map(|r| r.0).collect();
    let has_mod_without_ov = mod_ids.iter().any(|id| !ov_set.contains(id));
    Ok((mod_ids, has_mod_without_ov, !ov_set.is_empty()))
}

pub async fn course_has_grading_periods(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM public.courses c \
           INNER JOIN public.enrollment_terms et ON et.id = c.enrollment_term_id \
           INNER JOIN public.grading_period_groups gpg ON gpg.id = et.grading_period_group_id \
           INNER JOIN public.grading_periods gp ON gp.grading_period_group_id = gpg.id \
           WHERE c.id = $1 \
             AND gpg.workflow_state <> 'deleted' \
             AND gp.workflow_state <> 'deleted' \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn root_account_default_time_zone(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT default_time_zone FROM public.accounts WHERE id = $1")
            .bind(root_account_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|r| r.0))
}

pub async fn account_settings_by_id(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT settings FROM public.accounts WHERE id = $1")
            .bind(account_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|r| r.0))
}

pub async fn topic_has_non_deleted_threaded_replies(
    pool: &PgPool,
    topic_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM public.discussion_entries \
           WHERE discussion_topic_id = $1 AND parent_id IS NOT NULL AND workflow_state <> 'deleted' \
         )",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}
