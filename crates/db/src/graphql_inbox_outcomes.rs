//! Database queries for GraphQL inbox, learning outcomes, and rubrics operations
//! (`routes/graphql/ops_inbox_outcomes.rs`).

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool};

use crate::outcomes_rubrics_rows::LearningOutcomeGroupRow;
use crate::outcomes_rubrics_writes::{RubricAssociationFullRow, RubricFullRow};

const GROUP_COLS: &str = "id, context_id, context_type, title, learning_outcome_group_id, \
    root_learning_outcome_group_id, workflow_state, description, created_at, updated_at, \
    vendor_guid, root_account_id, outcome_import_id, source_outcome_group_id";

const RUBRIC_FULL_COLS_PREFIXED: &str = "r.id, r.user_id, r.rubric_id, r.context_id, \
    r.context_type, r.data, r.points_possible, r.title, r.description, r.created_at, \
    r.updated_at, r.reusable, r.public, r.read_only, r.association_count, \
    r.free_form_criterion_comments, r.context_code, r.migration_id, r.hide_score_total, \
    r.workflow_state, r.root_account_id, r.hide_points, r.rating_order, r.button_display, \
    r.rubric_imports_id";

const RA_FULL_COLS: &str = "id, rubric_id, association_id, association_type, use_for_grading, \
    created_at, updated_at, title, summary_data, purpose, url, context_id, context_type, \
    hide_score_total, bookmarked, context_code, hide_points, hide_outcome_results, \
    root_account_id, workflow_state";

// ============================================================================
// Inbox / Conversations GraphQL queries
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ConversationParticipantBriefRow {
    pub id: i64,
    pub conversation_id: i64,
    pub user_id: i64,
    pub label: Option<String>,
    pub subscribed: Option<bool>,
    pub workflow_state: String,
    pub updated_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct VisibleConversationMessageRow {
    pub id: i64,
    pub conversation_id: i64,
    pub author_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub body: Option<String>,
    pub media_comment_id: Option<String>,
    pub has_attachments: Option<bool>,
    pub has_media_objects: Option<bool>,
}

/// `accounts.default_time_zone` for UTC fast-path checks.
pub async fn account_default_time_zone(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT default_time_zone FROM public.accounts WHERE id = $1 LIMIT 1")
            .bind(account_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(tz,)| tz))
}

/// Horizon courses where `user_id` has a `StudentEnrollment` and course is `available`.
pub async fn horizon_student_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id \
         FROM public.enrollments e \
         INNER JOIN public.courses c ON c.id = e.course_id \
         WHERE e.user_id = $1 \
           AND e.type = 'StudentEnrollment' \
           AND c.workflow_state = 'available' \
           AND c.horizon_course = true",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `ConversationType#conversation_messages_count` for a batch of conversations.
pub async fn conversation_messages_counts_for_user(
    pool: &PgPool,
    user_id: i64,
    conversation_ids: &[i64],
) -> Result<HashMap<i64, i64>, Error> {
    if conversation_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT cm.conversation_id, COUNT(DISTINCT cm.id) \
         FROM public.conversation_messages cm \
         INNER JOIN public.conversation_message_participants cmp \
           ON cmp.conversation_message_id = cm.id \
         WHERE cm.conversation_id = ANY($1) \
           AND cmp.user_id = $2 \
           AND (cmp.workflow_state = 'active' OR cmp.workflow_state IS NULL) \
         GROUP BY cm.conversation_id",
    )
    .bind(conversation_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// `Conversation#conversation_participants` for a batch of conversations.
pub async fn conversation_participants_by_conversation_ids(
    pool: &PgPool,
    conversation_ids: &[i64],
) -> Result<Vec<ConversationParticipantBriefRow>, Error> {
    if conversation_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, conversation_id, user_id, label, subscribed, workflow_state, updated_at \
         FROM public.conversation_participants \
         WHERE conversation_id = ANY($1)",
    )
    .bind(conversation_ids)
    .fetch_all(pool)
    .await
}

/// `ConversationType#conversation_messages_connection(first: 1)` for a batch of conversations.
/// Matches `has_many :conversation_messages, -> { order(created_at: :desc, id: :desc) }`
/// filtered by `should_return_message?` (active or NULL `cmp.workflow_state`).
pub async fn latest_visible_message_per_conversation(
    pool: &PgPool,
    user_id: i64,
    conversation_ids: &[i64],
) -> Result<Vec<VisibleConversationMessageRow>, Error> {
    if conversation_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (cm.conversation_id) \
                cm.id, cm.conversation_id, cm.author_id, cm.created_at, cm.body, \
                cm.media_comment_id, cm.has_attachments, cm.has_media_objects \
         FROM public.conversation_messages cm \
         INNER JOIN public.conversation_message_participants cmp \
           ON cmp.conversation_message_id = cm.id \
         WHERE cm.conversation_id = ANY($1) \
           AND cmp.user_id = $2 \
           AND (cmp.workflow_state = 'active' OR cmp.workflow_state IS NULL) \
         ORDER BY cm.conversation_id, cm.created_at DESC, cm.id DESC",
    )
    .bind(conversation_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// All visible messages for `user_id` in one `conversation_id`, ordered `created_at DESC, id DESC`.
pub async fn visible_messages_for_conversation(
    pool: &PgPool,
    user_id: i64,
    conversation_id: i64,
) -> Result<Vec<VisibleConversationMessageRow>, Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (cm.created_at, cm.id) \
                cm.id, cm.conversation_id, cm.author_id, cm.created_at, cm.body, \
                cm.media_comment_id, cm.has_attachments, cm.has_media_objects \
         FROM public.conversation_messages cm \
         INNER JOIN public.conversation_message_participants cmp \
           ON cmp.conversation_message_id = cm.id \
         WHERE cm.conversation_id = $1 \
           AND cmp.user_id = $2 \
           AND (cmp.workflow_state = 'active' OR cmp.workflow_state IS NULL) \
         ORDER BY cm.created_at DESC, cm.id DESC",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// All `(conversation_message_id, user_id)` rows from `conversation_message_participants`
/// for a batch of messages.
pub async fn message_participant_user_ids(
    pool: &PgPool,
    message_ids: &[i64],
) -> Result<Vec<(i64, i64)>, Error> {
    if message_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT conversation_message_id, user_id \
         FROM public.conversation_message_participants \
         WHERE conversation_message_id = ANY($1) \
           AND user_id IS NOT NULL \
         ORDER BY id ASC",
    )
    .bind(message_ids)
    .fetch_all(pool)
    .await
}

/// Message IDs that have at least one `attachment_associations` row.
pub async fn messages_with_attachment_associations(
    pool: &PgPool,
    message_ids: &[i64],
) -> Result<HashSet<i64>, Error> {
    if message_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT context_id \
         FROM public.attachment_associations \
         WHERE context_type = 'ConversationMessage' \
           AND context_id = ANY($1)",
    )
    .bind(message_ids)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

// ============================================================================
// Learning Outcomes GraphQL queries
// ============================================================================

/// Unscoped `Loaders::IDLoader.for(LearningOutcomeGroup).load(id)`.
pub async fn find_outcome_group_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<LearningOutcomeGroupRow>, Error> {
    let sql = format!(
        "SELECT {GROUP_COLS} FROM public.learning_outcome_groups WHERE id = $1 LIMIT 1"
    );
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

/// `object.child_outcome_groups.active` (`workflow_state NOT IN ('deleted', 'archived')`).
pub async fn active_child_outcome_groups(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Vec<LearningOutcomeGroupRow>, Error> {
    let sql = format!(
        "SELECT {GROUP_COLS} FROM public.learning_outcome_groups \
         WHERE learning_outcome_group_id = $1 \
           AND workflow_state NOT IN ('deleted', 'archived') \
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(parent_id).fetch_all(pool).await
}

/// `Outcomes::LearningOutcomeGroupChildren#children_ids_with_self`.
pub async fn recursive_outcome_group_ids(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE levels AS ( \
           SELECT id, id AS parent_id \
           FROM public.learning_outcome_groups \
           WHERE id = $1 AND workflow_state NOT IN ('deleted', 'archived') \
           UNION ALL \
           SELECT child.id AS id, parent.parent_id AS parent_id \
           FROM public.learning_outcome_groups child \
           INNER JOIN levels parent ON parent.id = child.learning_outcome_group_id \
           WHERE child.workflow_state <> 'deleted' \
         ) \
         SELECT id FROM levels",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

pub async fn outcome_group_exists(pool: &PgPool, group_id: i64) -> Result<bool, Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.learning_outcome_groups WHERE id = $1)",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Distinct active non-deleted `content_id` (outcome ids) linked under `group_ids`.
pub async fn distinct_outcome_ids_in_groups(
    pool: &PgPool,
    group_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT ct.content_id \
         FROM public.content_tags ct \
         INNER JOIN public.learning_outcomes lo ON lo.id = ct.content_id \
         WHERE ct.associated_asset_id = ANY($1) \
           AND ct.associated_asset_type = 'LearningOutcomeGroup' \
           AND ct.tag_type = 'learning_outcome_association' \
           AND ct.content_type = 'LearningOutcome' \
           AND ct.workflow_state <> 'deleted' \
           AND lo.workflow_state <> 'deleted'",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SearchOutcomeLinkRow {
    pub tag_id: i64,
    pub tag_created_at: NaiveDateTime,
    pub tag_updated_at: NaiveDateTime,
    pub tag_context_id: i64,
    pub tag_context_type: String,
    pub group_id: i64,
    pub group_title: String,
    pub outcome_id: i64,
    pub outcome_short_description: String,
    pub outcome_display_name: Option<String>,
    pub outcome_description: Option<String>,
    pub outcome_data: Option<String>,
    pub outcome_calculation_method: Option<String>,
    pub outcome_calculation_int: Option<i16>,
    pub outcome_context_id: Option<i64>,
    pub outcome_context_type: Option<String>,
}

/// `pg_ts_config` names supported by this Postgres instance.
pub async fn supported_pg_ts_configs(pool: &PgPool) -> Result<Vec<String>, Error> {
    sqlx::query_scalar("SELECT cfgname::text FROM pg_ts_config")
        .fetch_all(pool)
        .await
}

/// `SELECT unnest(tsvector_to_array(to_tsvector([lang,] query)))` matching
/// `Outcomes::LearningOutcomeGroupChildren#add_search_query`.
pub async fn tokenize_outcome_search(
    pool: &PgPool,
    pg_lang: Option<&str>,
    query: &str,
) -> Result<Vec<String>, Error> {
    let tokens: Vec<String> = if let Some(lang) = pg_lang {
        sqlx::query_scalar(
            "SELECT DISTINCT unnest(tsvector_to_array(to_tsvector($1::regconfig, $2)))",
        )
        .bind(lang)
        .bind(query)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar("SELECT DISTINCT unnest(tsvector_to_array(to_tsvector($1)))")
            .bind(query)
            .fetch_all(pool)
            .await?
    };
    Ok(tokens)
}

/// `Outcomes::LearningOutcomeGroupChildren#suboutcomes_by_group_id`.
pub async fn search_group_outcomes(
    pool: &PgPool,
    group_ids: &[i64],
    search_query: Option<&str>,
    tokens: Option<&[String]>,
) -> Result<Vec<SearchOutcomeLinkRow>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    if let (Some(q), Some(toks)) = (search_query, tokens) {
        if toks.is_empty() {
            return Ok(vec![]);
        }
        sqlx::query_as(
            "SELECT ct.id AS tag_id, ct.created_at AS tag_created_at, ct.updated_at AS tag_updated_at, \
                    ct.context_id AS tag_context_id, \
                    ct.context_type AS tag_context_type, \
                    logs.id AS group_id, \
                    logs.title AS group_title, \
                    lo.id AS outcome_id, \
                    lo.short_description AS outcome_short_description, \
                    lo.display_name AS outcome_display_name, \
                    lo.description AS outcome_description, \
                    lo.data AS outcome_data, \
                    lo.calculation_method AS outcome_calculation_method, \
                    lo.calculation_int AS outcome_calculation_int, \
                    lo.context_id AS outcome_context_id, \
                    lo.context_type AS outcome_context_type \
             FROM public.content_tags ct \
             INNER JOIN public.learning_outcomes lo ON lo.id = ct.content_id \
             INNER JOIN public.learning_outcome_groups logs ON logs.id = ct.associated_asset_id \
             WHERE ct.associated_asset_id = ANY($1) \
               AND ct.associated_asset_type = 'LearningOutcomeGroup' \
               AND ct.tag_type = 'learning_outcome_association' \
               AND ct.content_type = 'LearningOutcome' \
               AND ct.workflow_state <> 'deleted' \
               AND lo.workflow_state <> 'deleted' \
               AND (coalesce(lo.short_description, '') ~* ANY($2) \
                    OR regexp_replace(regexp_replace(coalesce(lo.description, ''), E'<[^>]+>', '', 'gi'), E'&\\w+;', ' ', 'gi') ~* ANY($2)) \
             ORDER BY GREATEST( \
                        public.word_similarity($3, coalesce(lo.short_description, '')), \
                        public.word_similarity($3, regexp_replace(regexp_replace(coalesce(lo.description, ''), E'<[^>]+>', '', 'gi'), E'&\\w+;', ' ', 'gi')) \
                      ) DESC, \
                      (logs.title COLLATE public.\"und-u-kn-true\"), \
                      (lo.short_description COLLATE public.\"und-u-kn-true\"), \
                      ct.id ASC",
        )
        .bind(group_ids)
        .bind(toks)
        .bind(q)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT ct.id AS tag_id, ct.created_at AS tag_created_at, ct.updated_at AS tag_updated_at, \
                    ct.context_id AS tag_context_id, \
                    ct.context_type AS tag_context_type, \
                    logs.id AS group_id, \
                    logs.title AS group_title, \
                    lo.id AS outcome_id, \
                    lo.short_description AS outcome_short_description, \
                    lo.display_name AS outcome_display_name, \
                    lo.description AS outcome_description, \
                    lo.data AS outcome_data, \
                    lo.calculation_method AS outcome_calculation_method, \
                    lo.calculation_int AS outcome_calculation_int, \
                    lo.context_id AS outcome_context_id, \
                    lo.context_type AS outcome_context_type \
             FROM public.content_tags ct \
             INNER JOIN public.learning_outcomes lo ON lo.id = ct.content_id \
             INNER JOIN public.learning_outcome_groups logs ON logs.id = ct.associated_asset_id \
             WHERE ct.associated_asset_id = ANY($1) \
               AND ct.associated_asset_type = 'LearningOutcomeGroup' \
               AND ct.tag_type = 'learning_outcome_association' \
               AND ct.content_type = 'LearningOutcome' \
               AND ct.workflow_state <> 'deleted' \
               AND lo.workflow_state <> 'deleted' \
             ORDER BY (logs.title COLLATE public.\"und-u-kn-true\"), \
                      (lo.short_description COLLATE public.\"und-u-kn-true\"), \
                      ct.id ASC",
        )
        .bind(group_ids)
        .fetch_all(pool)
        .await
    }
}

/// Active learning outcome link counts grouped by `(context_type, context_id, content_id)`
/// for a batch of outcome IDs — used to check `other_link` in `ContentTag#can_destroy?`.
pub async fn active_outcome_link_counts(
    pool: &PgPool,
    outcome_ids: &[i64],
) -> Result<HashMap<(String, i64, i64), i64>, Error> {
    if outcome_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT context_type, context_id, content_id, COUNT(*) \
         FROM public.content_tags \
         WHERE tag_type = 'learning_outcome_association' \
           AND associated_asset_type = 'LearningOutcomeGroup' \
           AND content_type = 'LearningOutcome' \
           AND workflow_state <> 'deleted' \
           AND content_id = ANY($1) \
         GROUP BY context_type, context_id, content_id",
    )
    .bind(outcome_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(ct, cid, oid, cnt)| ((ct, cid, oid), cnt))
        .collect())
}

/// Active learning outcome alignment rows `(learning_outcome_id, context_type, context_id)`
/// for a batch of outcome IDs — used for `ContentTag#can_destroy?`.
pub async fn active_outcome_alignments(
    pool: &PgPool,
    outcome_ids: &[i64],
) -> Result<Vec<(i64, String, i64)>, Error> {
    if outcome_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT learning_outcome_id, context_type, context_id \
         FROM public.content_tags \
         WHERE tag_type = 'learning_outcome' \
           AND workflow_state <> 'deleted' \
           AND learning_outcome_id = ANY($1)",
    )
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
struct FriendlyDescWithIdRow {
    id: i64,
    learning_outcome_id: i64,
    context_type: String,
    context_id: i64,
    description: Option<String>,
}

/// `Loaders::OutcomeFriendlyDescriptionLoader`: returns `(id, description)` per `learning_outcome_id`,
/// preferring `Course`, then `account_chain` order.
pub async fn friendly_descriptions_with_id(
    pool: &PgPool,
    account_chain: &[i64],
    course_id: Option<i64>,
    outcome_ids: &[i64],
) -> Result<HashMap<i64, (i64, Option<String>)>, Error> {
    if outcome_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<FriendlyDescWithIdRow> = sqlx::query_as(
        "SELECT id, learning_outcome_id, context_type, context_id, description \
         FROM public.outcome_friendly_descriptions \
         WHERE workflow_state <> 'deleted' \
           AND learning_outcome_id = ANY($1) \
           AND ((context_type = 'Course' AND context_id = $2) \
             OR (context_type = 'Account' AND context_id = ANY($3)))",
    )
    .bind(outcome_ids)
    .bind(course_id.unwrap_or(-1))
    .bind(account_chain)
    .fetch_all(pool)
    .await?;

    let mut by_outcome: HashMap<i64, Vec<FriendlyDescWithIdRow>> = HashMap::new();
    for r in rows {
        by_outcome.entry(r.learning_outcome_id).or_default().push(r);
    }
    let mut out = HashMap::new();
    for (oid, mut list) in by_outcome {
        list.sort_by_key(|r| {
            if r.context_type == "Course" {
                0
            } else {
                account_chain
                    .iter()
                    .position(|&a| a == r.context_id)
                    .map(|p| p + 1)
                    .unwrap_or(usize::MAX)
            }
        });
        if let Some(first) = list.into_iter().next() {
            out.insert(oid, (first.id, first.description));
        }
    }
    Ok(out)
}

/// `LearningOutcomeType::ImportedLoader`: which `outcome_ids` have an active link in target context.
pub async fn imported_outcome_ids(
    pool: &PgPool,
    target_context_type: &str,
    target_context_id: i64,
    outcome_ids: &[i64],
) -> Result<HashSet<i64>, Error> {
    if outcome_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT content_id \
         FROM public.content_tags \
         WHERE tag_type = 'learning_outcome_association' \
           AND associated_asset_type = 'LearningOutcomeGroup' \
           AND content_type = 'LearningOutcome' \
           AND workflow_state <> 'deleted' \
           AND context_type = $1 \
           AND context_id = $2 \
           AND content_id = ANY($3)",
    )
    .bind(target_context_type)
    .bind(target_context_id)
    .bind(outcome_ids)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

// ============================================================================
// Rubrics GraphQL queries
// ============================================================================

/// `CourseType#rubrics_connection` and `AccountType#rubrics_connection`:
/// bookmarked active rubric_associations for context, excluding deleted rubrics,
/// deduplicated by `rubric_id` and collated by `rubrics.title` using `und-u-kn-true`.
pub async fn bookmarked_rubrics_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    filter_rubric_id: Option<i64>,
) -> Result<Vec<RubricFullRow>, Error> {
    let sql = format!(
        "SELECT * FROM ( \
           SELECT DISTINCT ON (r.id) {RUBRIC_FULL_COLS_PREFIXED} \
           FROM public.rubric_associations ra \
           INNER JOIN public.rubrics r ON r.id = ra.rubric_id \
           WHERE ra.context_type = $1 \
             AND ra.context_id = $2 \
             AND ra.workflow_state = 'active' \
             AND ra.bookmarked = true \
             AND r.workflow_state <> 'deleted' \
             AND ($3::bigint IS NULL OR ra.rubric_id = $3) \
           ORDER BY r.id ASC \
         ) sub \
         ORDER BY (COALESCE(sub.title, '') COLLATE public.\"und-u-kn-true\"), sub.id ASC"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(filter_rubric_id)
        .fetch_all(pool)
        .await
}

/// `Loaders::RubricAssociationsLoader`: rubric IDs with active Assignment associations
/// in non-deleted courses.
pub async fn rubric_ids_with_assignment_associations(
    pool: &PgPool,
    rubric_ids: &[i64],
) -> Result<HashSet<i64>, Error> {
    if rubric_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT ra.rubric_id \
         FROM public.rubric_associations ra \
         INNER JOIN public.courses c \
           ON ra.context_id = c.id AND ra.context_type = 'Course' \
         WHERE ra.association_type = 'Assignment' \
           AND ra.workflow_state = 'active' \
           AND ra.rubric_id = ANY($1) \
           AND c.workflow_state <> 'deleted'",
    )
    .bind(rubric_ids)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// `RubricType#unassessed`: checks `Rubric.active.unassessed.where(id: rubric.id).exists?`.
/// Note: in `Rubric`, `unassessed` means `< 2` associations with assessments (actually
/// `rubric_associations` with no `rubric_assessments`? Wait: let's check `Rubric.unassessed`
/// scope directly in `app/models/rubric.rb` before using).
pub async fn rubric_for_grading_association_count(
    pool: &PgPool,
    rubric_id: i64,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active' AND purpose = 'grading'",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await
}

/// `RubricType#rubric_association_for_context`:
/// `object.rubric_associations.where(context: object.context).first`.
pub async fn rubric_association_for_context(
    pool: &PgPool,
    rubric_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Option<RubricAssociationFullRow>, Error> {
    let sql = format!(
        "SELECT {RA_FULL_COLS} FROM public.rubric_associations \
         WHERE rubric_id = $1 \
           AND workflow_state = 'active' \
           AND context_type = $2 \
           AND context_id = $3 \
         ORDER BY id ASC \
         LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(rubric_id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

/// `Rubric.active.unassessed.where(id: rubric_id).exists?`
pub async fn rubric_is_unassessed(pool: &PgPool, rubric_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM public.rubrics r \
           LEFT JOIN public.rubric_associations associations_for_unassessed \
             ON r.id = associations_for_unassessed.rubric_id \
             AND associations_for_unassessed.purpose = 'grading' \
             AND associations_for_unassessed.workflow_state = 'active' \
           LEFT JOIN public.rubric_assessments assessments_for_unassessed \
             ON associations_for_unassessed.id = assessments_for_unassessed.rubric_association_id \
           WHERE r.id = $1 \
             AND r.workflow_state NOT IN ('archived', 'deleted', 'draft') \
             AND assessments_for_unassessed.id IS NULL \
         )",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Address Book GraphQL queries
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CommonCourseEnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub workflow_state: String,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub course_name: Option<String>,
}

/// `MessageableUserType#common_courses_connection`:
/// `object.enrollments.where(course_id: object.common_courses.keys)` with preloaded `course`.
pub async fn enrollments_with_courses_for_users(
    pool: &PgPool,
    user_ids: &[i64],
    course_ids: &[i64],
) -> Result<Vec<CommonCourseEnrollmentRow>, Error> {
    if user_ids.is_empty() || course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_id, e.workflow_state, e.type, c.name AS course_name \
         FROM public.enrollments e \
         LEFT JOIN public.courses c ON c.id = e.course_id \
         WHERE e.user_id = ANY($1) \
           AND e.course_id = ANY($2) \
         ORDER BY e.id ASC",
    )
    .bind(user_ids)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `Course#user_is_instructor?(user)`:
/// `enrollments.for_user(user).active_by_date.of_instructor_type.exists?`
pub async fn user_is_course_instructor(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM public.enrollments e \
           INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
           WHERE e.course_id = $1 \
             AND e.user_id = $2 \
             AND e.workflow_state <> 'deleted' \
             AND e.type IN ('TeacherEnrollment', 'TaEnrollment') \
             AND es.state = 'active' \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ObserverEnrollmentAssociatedRow {
    pub id: i64,
    pub user_id: i64,
    pub associated_user_id: i64,
    pub associated_user_name: Option<String>,
}

/// `course.observer_enrollments.where(user: object).active_or_pending.where.not(associated_user_id: nil).distinct`
pub async fn course_observer_enrollments_for_users(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<ObserverEnrollmentAssociatedRow>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT e.id, e.user_id, e.associated_user_id, u.name AS associated_user_name \
         FROM public.enrollments e \
         LEFT JOIN public.users u ON u.id = e.associated_user_id \
         WHERE e.course_id = $1 \
           AND e.type = 'ObserverEnrollment' \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND e.associated_user_id IS NOT NULL \
           AND e.user_id = ANY($2) \
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}
