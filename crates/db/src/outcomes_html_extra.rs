//! DB queries for `OutcomesController` HTML actions, `OutcomeGroupsController` HTML writes,
//! and `OutcomeResultsController#enqueue_outcome_rollup_calculation`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, Clone, FromRow)]
pub struct OgFullRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub title: Option<String>,
    pub learning_outcome_group_id: Option<i64>,
    pub root_learning_outcome_group_id: Option<i64>,
    pub workflow_state: String,
    pub description: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
    pub vendor_guid: Option<String>,
    pub low_grade: Option<String>,
    pub high_grade: Option<String>,
    pub vendor_guid_2: Option<String>,
    pub migration_id_2: Option<String>,
    pub outcome_import_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub source_outcome_group_id: Option<i64>,
    pub archived_at: Option<NaiveDateTime>,
}

const OG_COLS: &str = "id, context_id, context_type, title, learning_outcome_group_id, \
    root_learning_outcome_group_id, workflow_state, description, created_at, updated_at, \
    migration_id, vendor_guid, low_grade, high_grade, vendor_guid_2, migration_id_2, \
    outcome_import_id, root_account_id, source_outcome_group_id, archived_at";

#[derive(Debug, Clone, FromRow)]
pub struct LoFullRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub short_description: Option<String>,
    pub context_code: Option<String>,
    pub description: Option<String>,
    pub data: Option<String>,
    pub workflow_state: String,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
    pub vendor_guid: Option<String>,
    pub low_grade: Option<String>,
    pub high_grade: Option<String>,
    pub display_name: Option<String>,
    pub calculation_method: Option<String>,
    pub calculation_int: Option<i16>,
    pub vendor_guid_2: Option<String>,
    pub migration_id_2: Option<String>,
    pub outcome_import_id: Option<i64>,
    pub root_account_ids: Option<Vec<i64>>,
    pub copied_from_outcome_id: Option<i64>,
    pub archived_at: Option<NaiveDateTime>,
}

const LO_COLS: &str = "id, context_id, context_type, short_description, context_code, \
    description, data, workflow_state, created_at, updated_at, migration_id, vendor_guid, \
    low_grade, high_grade, display_name, calculation_method, calculation_int, vendor_guid_2, \
    migration_id_2, outcome_import_id, root_account_ids, copied_from_outcome_id, archived_at";

#[derive(Debug, Clone, FromRow)]
pub struct LorFullRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub context_code: Option<String>,
    pub association_id: Option<i64>,
    pub association_type: Option<String>,
    pub content_tag_id: Option<i64>,
    pub learning_outcome_id: Option<i64>,
    pub mastery: Option<bool>,
    pub user_id: Option<i64>,
    pub score: Option<f64>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub attempt: Option<i32>,
    pub possible: Option<f64>,
    pub original_score: Option<f64>,
    pub original_possible: Option<f64>,
    pub original_mastery: Option<bool>,
    pub artifact_id: Option<i64>,
    pub artifact_type: Option<String>,
    pub assessed_at: Option<NaiveDateTime>,
    pub title: Option<String>,
    pub percent: Option<f64>,
    pub associated_asset_id: Option<i64>,
    pub associated_asset_type: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub hide_points: bool,
    pub hidden: bool,
    pub user_uuid: Option<String>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
}

const LOR_COLS: &str = "id, context_id, context_type, context_code, association_id, \
    association_type, content_tag_id, learning_outcome_id, mastery, user_id, score, \
    created_at, updated_at, attempt, possible, original_score, original_possible, \
    original_mastery, artifact_id, artifact_type, assessed_at, title, percent, \
    associated_asset_id, associated_asset_type, submitted_at, COALESCE(hide_points, FALSE) AS hide_points, \
    COALESCE(hidden, FALSE) AS hidden, user_uuid, root_account_id, workflow_state";

#[derive(Debug, Clone, FromRow)]
pub struct CtFullRow {
    pub id: i64,
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub title: Option<String>,
    pub tag: Option<String>,
    pub url: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub comments: Option<String>,
    pub tag_type: Option<String>,
    pub context_module_id: Option<i64>,
    pub position: Option<i32>,
    pub indent: Option<i32>,
    pub migration_id: Option<String>,
    pub learning_outcome_id: Option<i64>,
    pub context_code: Option<String>,
    pub mastery_score: Option<f64>,
    pub rubric_association_id: Option<i64>,
    pub workflow_state: String,
    pub cloned_item_id: Option<i64>,
    pub associated_asset_id: Option<i64>,
    pub associated_asset_type: Option<String>,
    pub new_tab: Option<bool>,
    pub link_settings: Option<String>,
    pub root_account_id: Option<i64>,
    pub external_data: Option<String>,
}

const CT_COLS: &str = "id, content_id, content_type, context_id, context_type, title, tag, url, \
    created_at, updated_at, comments, tag_type, context_module_id, position, indent, migration_id, \
    learning_outcome_id, context_code, mastery_score, rubric_association_id, workflow_state, \
    cloned_item_id, associated_asset_id, associated_asset_type, new_tab, \
    link_settings::text AS link_settings, root_account_id, external_data::text AS external_data";

pub async fn find_og_full(pool: &PgPool, id: i64) -> Result<Option<OgFullRow>, sqlx::Error> {
    let sql = format!("SELECT {OG_COLS} FROM public.learning_outcome_groups WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn find_active_og_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<OgFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {OG_COLS} FROM public.learning_outcome_groups
         WHERE id = $1 AND context_type = $2 AND context_id = $3 AND workflow_state = 'active'"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_og_in_context_any_state(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<OgFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {OG_COLS} FROM public.learning_outcome_groups
         WHERE id = $1 AND context_type = $2 AND context_id = $3 AND workflow_state <> 'deleted'"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn touch_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let sql = match context_type {
        "Course" => "UPDATE courses SET updated_at = $2 WHERE id = $1",
        "Account" => "UPDATE accounts SET updated_at = $2 WHERE id = $1",
        _ => return Ok(()),
    };

    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let __res = {    sqlx::query(sql)
        .bind(scope.stored(context_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_lo_full(pool: &PgPool, id: i64) -> Result<Option<LoFullRow>, sqlx::Error> {
    let sql = format!("SELECT {LO_COLS} FROM public.learning_outcomes WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn find_created_lo_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<LoFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {LO_COLS} FROM public.learning_outcomes
         WHERE id = $1 AND context_type = $2 AND context_id = $3 AND workflow_state <> 'deleted'"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_linked_lo_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<LoFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT DISTINCT lo.id, lo.context_id, lo.context_type, lo.short_description, lo.context_code, \
         lo.description, lo.data, lo.workflow_state, lo.created_at, lo.updated_at, lo.migration_id, \
         lo.vendor_guid, lo.low_grade, lo.high_grade, lo.display_name, lo.calculation_method, \
         lo.calculation_int, lo.vendor_guid_2, lo.migration_id_2, lo.outcome_import_id, \
         lo.root_account_ids, lo.copied_from_outcome_id, lo.archived_at \
         FROM public.learning_outcomes lo \
         INNER JOIN public.content_tags ct \
           ON ct.content_id = lo.id AND ct.content_type = 'LearningOutcome' \
         WHERE lo.id = $1 AND lo.workflow_state <> 'deleted' \
           AND ct.context_type = $2 AND ct.context_id = $3 \
           AND ct.tag_type = 'learning_outcome_association' \
           AND ct.workflow_state <> 'deleted' \
         LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await
}

pub async fn soft_delete_lo_and_links(
    pool: &PgPool,
    outcome_id: i64,
    now: NaiveDateTime,
) -> Result<Option<LoFullRow>, sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, outcome_id).await?; let __r = sqlx::query(
        "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2
         WHERE content_type = 'LearningOutcome' AND content_id = $1
           AND tag_type = 'learning_outcome_association' AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(outcome_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, outcome_id).await?; let __r = sqlx::query(
        "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2
         WHERE learning_outcome_id = $1 AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(outcome_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, outcome_id).await?; let __r = sqlx::query(
        "UPDATE learning_outcomes SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(outcome_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    find_lo_full(pool, outcome_id).await
}

pub async fn find_outcome_link_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    link_id: i64,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_id FROM public.content_tags
         WHERE id = $1 AND context_type = $2 AND context_id = $3
           AND content_type = 'LearningOutcome'
           AND tag_type = 'learning_outcome_association'
           AND workflow_state <> 'deleted'",
    )
    .bind(link_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_child_outcome_link(
    pool: &PgPool,
    group_id: i64,
    outcome_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.content_tags
         WHERE associated_asset_type = 'LearningOutcomeGroup' AND associated_asset_id = $1
           AND content_type = 'LearningOutcome' AND content_id = $2
           AND tag_type = 'learning_outcome_association'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(group_id)
    .bind(outcome_id)
    .fetch_optional(pool)
    .await
}

pub async fn account_all_course_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE tree AS (
             SELECT id FROM public.accounts WHERE id = $1
             UNION ALL
             SELECT a.id FROM public.accounts a INNER JOIN tree t ON a.parent_account_id = t.id
             WHERE a.workflow_state <> 'deleted'
         )
         SELECT c.id FROM public.courses c WHERE c.account_id IN (SELECT id FROM tree)
           AND c.workflow_state <> 'deleted'",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn count_outcome_results_for_codes(
    pool: &PgPool,
    outcome_id: i64,
    codes: Option<&[String]>,
) -> Result<i64, sqlx::Error> {
    match codes {
        None => {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.learning_outcome_results
                 WHERE learning_outcome_id = $1 AND workflow_state = 'active'",
            )
            .bind(outcome_id)
            .fetch_one(pool)
            .await
        }
        Some(list) => {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM public.learning_outcome_results
                 WHERE learning_outcome_id = $1 AND workflow_state = 'active'
                   AND context_code = ANY($2)",
            )
            .bind(outcome_id)
            .bind(list)
            .fetch_one(pool)
            .await
        }
    }
}

pub async fn list_outcome_results_for_codes(
    pool: &PgPool,
    outcome_id: i64,
    codes: Option<&[String]>,
    sort: Option<&str>,
    offset: i64,
    limit: i64,
) -> Result<Vec<LorFullRow>, sqlx::Error> {
    let order = match sort {
        Some("highest") => "score DESC NULLS LAST, id ASC",
        Some("oldest") => "score ASC NULLS LAST, id ASC",
        _ => "assessed_at DESC NULLS LAST, id ASC",
    };
    match codes {
        None => {
            let sql = format!(
                "SELECT {LOR_COLS} FROM public.learning_outcome_results
                 WHERE learning_outcome_id = $1 AND workflow_state = 'active'
                 ORDER BY {order} LIMIT $2 OFFSET $3"
            );
            sqlx::query_as(&sql)
                .bind(outcome_id)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await
        }
        Some(list) => {
            let sql = format!(
                "SELECT {LOR_COLS} FROM public.learning_outcome_results
                 WHERE learning_outcome_id = $1 AND workflow_state = 'active'
                   AND context_code = ANY($2)
                 ORDER BY {order} LIMIT $3 OFFSET $4"
            );
            sqlx::query_as(&sql)
                .bind(outcome_id)
                .bind(list)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await
        }
    }
}

pub async fn find_active_lor_for_outcome(
    pool: &PgPool,
    outcome_id: i64,
    lor_id: i64,
) -> Result<Option<LorFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {LOR_COLS} FROM public.learning_outcome_results
         WHERE id = $1 AND learning_outcome_id = $2 AND workflow_state = 'active'"
    );
    sqlx::query_as(&sql)
        .bind(lor_id)
        .bind(outcome_id)
        .fetch_optional(pool)
        .await
}

pub async fn submission_assignment_and_user(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT assignment_id, user_id FROM public.submissions WHERE id = $1")
        .bind(submission_id)
        .fetch_optional(pool)
        .await
}

pub async fn rubric_assessment_artifact(
    pool: &PgPool,
    ra_id: i64,
) -> Result<Option<(String, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT artifact_type, artifact_id FROM public.rubric_assessments WHERE id = $1")
        .bind(ra_id)
        .fetch_optional(pool)
        .await
}

pub async fn account_ancestor_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
             SELECT id, parent_account_id, 0 AS depth FROM public.accounts WHERE id = $1
             UNION ALL
             SELECT a.id, a.parent_account_id, c.depth + 1
             FROM public.accounts a INNER JOIN chain c ON a.id = c.parent_account_id
             WHERE c.depth < 32
         )
         SELECT id FROM chain ORDER BY depth ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn list_outcomes_for_context_codes(
    pool: &PgPool,
    codes: &[String],
) -> Result<Vec<LoFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {LO_COLS} FROM public.learning_outcomes
         WHERE context_code = ANY($1) AND workflow_state <> 'deleted'
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(codes).fetch_all(pool).await
}

/// `Course#associated_outcomes`: `[linked_learning_outcomes, created_learning_outcomes.active].flatten.uniq`.
pub async fn list_associated_outcomes_for_course(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<LoFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT DISTINCT {LO_COLS} FROM public.learning_outcomes
         WHERE workflow_state <> 'deleted'
           AND (
             (context_type = 'Course' AND context_id = $1)
             OR id IN (
               SELECT content_id FROM public.content_tags
               WHERE context_type = 'Course' AND context_id = $1
                 AND content_type = 'LearningOutcome'
                 AND tag_type = 'learning_outcome_association'
                 AND workflow_state <> 'deleted'
             )
           )
         ORDER BY id ASC"
    );
    sqlx::query_as(&sql).bind(course_id).fetch_all(pool).await
}

pub async fn find_outcome_in_context_codes(
    pool: &PgPool,
    codes: &[String],
    outcome_id: i64,
) -> Result<Option<LoFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {LO_COLS} FROM public.learning_outcomes
         WHERE id = $1 AND context_code = ANY($2) AND workflow_state <> 'deleted'"
    );
    sqlx::query_as(&sql)
        .bind(outcome_id)
        .bind(codes)
        .fetch_optional(pool)
        .await
}

pub async fn linked_outcome_ids_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT content_id FROM public.content_tags
         WHERE context_type = $1 AND context_id = $2
           AND content_type = 'LearningOutcome'
           AND tag_type = 'learning_outcome_association'
           AND workflow_state <> 'deleted'",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

pub async fn context_short_name(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    match context_type {
        "Course" => {
            sqlx::query_scalar("SELECT COALESCE(NULLIF(course_code, ''), name) FROM public.courses WHERE id = $1")
                .bind(context_id)
                .fetch_optional(pool)
                .await
        }
        "Account" => {
            sqlx::query_scalar("SELECT name FROM public.accounts WHERE id = $1")
                .bind(context_id)
                .fetch_optional(pool)
                .await
        }
        _ => Ok(None),
    }
}

/// Context.find_asset_by_asset_string. SQL identifiers and expressions
/// come solely from Context::ASSET_TYPES, never from the request.
pub async fn alignment_asset(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    kind: &str,
    id: i64,
) -> Result<Option<(&'static str, String)>, sqlx::Error> {
    let (class, table, title, scoped, state) = match kind {
        "assignment" => ("Assignment", "assignments", "title", true, true),
        "assignment_group" => ("AssignmentGroup", "assignment_groups", "name", true, true),
        "assessment_question" => ("AssessmentQuestion", "assessment_questions", "name", true, true),
        "assessment_question_bank" => (
            "AssessmentQuestionBank",
            "assessment_question_banks",
            "title",
            true,
            true,
        ),
        "attachment" => ("Attachment", "attachments", "display_name", true, true),
        "calendar_event" => ("CalendarEvent", "calendar_events", "title", true, true),
        "collaboration" => ("Collaboration", "collaborations", "title", true, true),
        "content_tag" => ("ContentTag", "content_tags", "title", true, true),
        "context_module" => ("ContextModule", "context_modules", "name", true, true),
        "discussion_entry" => ("DiscussionEntry", "discussion_entries", "NULL", false, true),
        "discussion_topic" | "announcement" => ("DiscussionTopic", "discussion_topics", "title", true, true),
        "folder" => ("Folder", "folders", "name", true, true),
        "learning_outcome" => ("LearningOutcome", "learning_outcomes", "short_description", true, true),
        "learning_outcome_group" => ("LearningOutcomeGroup", "learning_outcome_groups", "title", true, true),
        "media_object" => ("MediaObject", "media_objects", "title", true, true),
        "progress" => ("Progress", "progresses", "NULL", true, true),
        "quiz" => ("Quizzes::Quiz", "quizzes", "title", true, true),
        "quiz_group" => ("Quizzes::QuizGroup", "quiz_groups", "name", false, false),
        "quiz_question" => ("Quizzes::QuizQuestion", "quiz_questions", "NULL", false, true),
        "quiz_submission" => ("Quizzes::QuizSubmission", "quiz_submissions", "NULL", false, true),
        "rubric" => ("Rubric", "rubrics", "title", true, true),
        "rubric_association" => ("RubricAssociation", "rubric_associations", "title", true, true),
        "submission" => ("Submission", "submissions", "NULL", false, true),
        "web_conference" => ("WebConference", "web_conferences", "title", true, false),
        "wiki" => ("Wiki", "wikis", "title", false, false),
        "wiki_page" => ("WikiPage", "wiki_pages", "title", true, true),
        "eportfolio" => ("Eportfolio", "eportfolios", "name", false, true),
        _ => return Ok(None),
    };
    let mut sql = format!("SELECT COALESCE({title}, 'No title')::text FROM public.{table} WHERE id = $1");
    if scoped {
        sql.push_str(" AND context_type = $2 AND context_id = $3");
    }
    if state {
        sql.push_str(" AND workflow_state IS DISTINCT FROM 'deleted'");
    }
    if kind == "announcement" {
        sql.push_str(" AND type = 'Announcement'");
    }
    let mut query = sqlx::query_scalar(&sql).bind(id);
    if scoped {
        query = query.bind(context_type).bind(context_id);
    }
    Ok(query.fetch_optional(pool).await?.map(|title| (class, title)))
}


pub async fn find_or_create_outcome_alignment(
    pool: &PgPool,
    outcome_id: i64,
    content_type: &str,
    content_id: i64,
    title: Option<&str>,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    tag_name: &str,
    mastery_score: Option<f64>,
    now: NaiveDateTime,
) -> Result<CtFullRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let mut __res: CtFullRow = {
    let context_code = format!("{}_{context_id}", context_type.to_ascii_lowercase());
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM content_tags
         WHERE learning_outcome_id = $1 AND content_type = $2 AND content_id = $3
           AND context_type = $4 AND context_id = $5
           AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(scope.stored(outcome_id)?)
    .bind(content_type)
    .bind(scope.stored(content_id)?)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let id = if let Some(eid) = existing {
        sqlx::query(
            "UPDATE content_tags
             SET tag = $2, mastery_score = COALESCE($3, mastery_score), updated_at = $4
             WHERE id = $1",
        )
        .bind(eid)
        .bind(tag_name)
        .bind(mastery_score)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        eid
    } else {
        sqlx::query_scalar(
            "INSERT INTO content_tags
                (content_id, content_type, context_id, context_type, context_code,
                 title, tag, comments, tag_type, learning_outcome_id, mastery_score,
                 workflow_state, root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, '', 'learning_outcome', $8, $9, 'active', $10, $11, $11)
             RETURNING id",
        )
        .bind(scope.stored(content_id)?)
        .bind(content_type)
        .bind(scope.stored(context_id)?)
        .bind(context_type)
        .bind(&context_code)
        .bind(title)
        .bind(tag_name)
        .bind(scope.stored(outcome_id)?)
        .bind(mastery_score)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?
    };

    let sql = format!("SELECT {CT_COLS} FROM content_tags WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_one(&mut *scope.tx).await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.content_id = scope.returned_opt(__res.content_id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.context_module_id = scope.returned_opt(__res.context_module_id)?;
    __res.learning_outcome_id = scope.returned_opt(__res.learning_outcome_id)?;
    __res.rubric_association_id = scope.returned_opt(__res.rubric_association_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.associated_asset_id = scope.returned_opt(__res.associated_asset_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_outcome_alignment_by_id(
    pool: &PgPool,
    outcome_id: i64,
    alignment_id: i64,
) -> Result<Option<CtFullRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {CT_COLS} FROM public.content_tags
         WHERE id = $1 AND learning_outcome_id = $2 AND tag_type = 'learning_outcome'"
    );
    sqlx::query_as(&sql)
        .bind(alignment_id)
        .bind(outcome_id)
        .fetch_optional(pool)
        .await
}

pub async fn soft_delete_outcome_alignment(
    pool: &PgPool,
    outcome_id: i64,
    alignment_id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $5
         WHERE id = $1 AND learning_outcome_id = $2 AND context_type = $3 AND context_id = $4
           AND tag_type = 'learning_outcome' AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(alignment_id)?)
    .bind(scope.stored(outcome_id)?)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_course_student_by_uuid(
    pool: &PgPool,
    course_id: i64,
    student_uuid: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT u.id FROM public.users u
         INNER JOIN public.enrollments e ON e.user_id = u.id
         WHERE e.course_id = $1 AND u.uuid = $2
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
         LIMIT 1",
    )
    .bind(course_id)
    .bind(student_uuid)
    .fetch_optional(pool)
    .await
}

pub async fn find_account_user_for_outcome_results(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name FROM public.users u
         WHERE u.id = $2 AND u.workflow_state <> 'deleted'
           AND (
             EXISTS(
               SELECT 1 FROM public.enrollments e
               INNER JOIN public.courses c ON c.id = e.course_id
               WHERE e.user_id = u.id AND (c.account_id = $1 OR c.root_account_id = $1)
                 AND e.workflow_state <> 'deleted'
             )
             OR EXISTS(
               SELECT 1 FROM public.pseudonyms p
               WHERE p.user_id = u.id AND p.account_id = $1 AND p.workflow_state <> 'deleted'
             )
             OR EXISTS(
               SELECT 1 FROM public.account_users au
               WHERE au.user_id = u.id AND au.account_id = $1 AND au.workflow_state <> 'deleted'
             )
           )
         LIMIT 1",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// OutcomesController#outcome_result anchors the history link on the
/// first quiz question in the alignment's bank, including deleted rows.
pub async fn first_question_in_aligned_bank(
    pool: &PgPool,
    quiz_id: i64,
    bank_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT qq.id FROM public.quiz_questions qq
         JOIN public.assessment_questions aq ON aq.id = qq.assessment_question_id
         WHERE qq.quiz_id = $1 AND aq.assessment_question_bank_id = $2
         ORDER BY qq.position, qq.id LIMIT 1",
    )
    .bind(quiz_id)
    .bind(bank_id)
    .fetch_optional(pool)
    .await
}
