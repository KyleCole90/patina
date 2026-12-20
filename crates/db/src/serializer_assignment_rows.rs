//! Batch row queries for the assignment, assignment_group, submission,
//! locked_for and avatar API serializers (`lib/api/v1/{assignment,
//! assignment_group,submission,locked,avatar}.rb`).

use canvas_core::yaml::{self, Value as Yaml};
pub use canvas_core::yaml::{Error as YamlError, decode as decode_yaml};
use chrono::{NaiveDate, NaiveDateTime};
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct Assignment {
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub position: Option<i32>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
    pub context_id: i64,
    pub context_type: String,
    pub assignment_group_id: Option<i64>,
    pub grading_standard_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub all_day: bool,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub could_be_locked: bool,
    pub peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub intra_group_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<crate::civil_date::WideTime>,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
    pub post_to_sis: bool,
    pub grade_group_students_individually: bool,
    pub group_category_id: Option<i64>,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub final_grader_id: Option<i64>,
    pub grader_count: Option<i32>,
    pub graders_anonymous_to_graders: Option<bool>,
    pub grader_comments_visible_to_graders: Option<bool>,
    pub grader_names_visible_to_final_grader: Option<bool>,
    pub hide_in_gradebook: bool,
    pub omit_from_final_grade: bool,
    pub suppress_assignment: bool,
    pub anonymous_instructor_annotations: bool,
    pub anonymous_grading: Option<bool>,
    pub allowed_attempts: Option<i32>,
    pub annotatable_attachment_id: Option<i64>,
    pub lti_context_id: Option<String>,
    pub only_visible_to_overrides: bool,
    pub muted: bool,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub integration_data: Option<String>,
    pub allowed_extensions: Option<String>,
    pub turnitin_enabled: bool,
    pub turnitin_settings: Option<String>,
    pub vericite_enabled: bool,
    pub freeze_on_copy: bool,
    pub copied: bool,
    pub duplicate_of_id: Option<i64>,
    pub migrate_from_id: Option<i64>,
    pub important_dates: bool,
    pub settings: Option<String>,
    pub ab_guid: Option<Vec<Option<String>>>,
    pub parent_assignment_id: Option<i64>,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub sub_assignment_tag: Option<String>,
    pub has_sub_assignments: bool,
    pub root_account_id: i64,
    pub migration_id: Option<String>,
}

pub async fn assignments(pool: &PgPool, ids: &[i64]) -> Result<Vec<Assignment>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, title, description, position, points_possible, grading_type, submission_types,
                workflow_state, context_id, context_type, assignment_group_id, grading_standard_id,
                created_at, updated_at, due_at, lock_at, unlock_at, all_day, all_day_date,
                could_be_locked, peer_reviews, anonymous_peer_reviews, automatic_peer_reviews,
                intra_group_peer_reviews, peer_review_count, peer_reviews_due_at,
                peer_review_submission_required, peer_review_across_sections, post_to_sis,
                grade_group_students_individually, group_category_id, moderated_grading,
                grades_published_at, final_grader_id, grader_count, graders_anonymous_to_graders,
                grader_comments_visible_to_graders, grader_names_visible_to_final_grader,
                hide_in_gradebook, omit_from_final_grade, suppress_assignment,
                anonymous_instructor_annotations, anonymous_grading, allowed_attempts,
                annotatable_attachment_id, lti_context_id, only_visible_to_overrides, muted,
                sis_source_id, integration_id, integration_data, allowed_extensions,
                turnitin_enabled, turnitin_settings, vericite_enabled, freeze_on_copy, copied,
                duplicate_of_id, migrate_from_id, important_dates, settings::text AS settings,
                ab_guid, parent_assignment_id, type, sub_assignment_tag, has_sub_assignments,
                root_account_id, migration_id
         FROM assignments
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DuplicateOf {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
}

pub async fn duplicate_of_targets(pool: &PgPool, ids: &[i64]) -> Result<Vec<DuplicateOf>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, context_id, title FROM assignments WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentGroup {
    pub id: i64,
    pub name: Option<String>,
    pub position: Option<i32>,
    pub group_weight: Option<f64>,
    pub sis_source_id: Option<String>,
    pub integration_data: Option<String>,
    pub rules: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
}

pub async fn assignment_groups(pool: &PgPool, ids: &[i64]) -> Result<Vec<AssignmentGroup>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, position, group_weight, sis_source_id, integration_data, rules,
                context_id, context_type, workflow_state
         FROM assignment_groups
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Active assignment groups in a course, ordered like `Course#assignment_groups.active`
/// (`acts_as_list` default scope: `position, id`).
pub async fn course_active_assignment_group_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignment_groups
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'
         ORDER BY position, id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active `Assignment` rows (STI `type = 'Assignment'`) in a course for the given groups,
/// matching `Course#active_assignments` (excludes deleted, sub-assignments, and ungraded
/// New Quizzes surveys when filtered in the caller).
#[derive(Clone, Debug, FromRow)]
pub struct CourseAssignmentRef {
    pub id: i64,
    pub assignment_group_id: Option<i64>,
    pub group_position: Option<i32>,
    pub position: Option<i32>,
    pub due_at: Option<NaiveDateTime>,
    pub title: Option<String>,
    pub workflow_state: String,
    pub submission_types: Option<String>,
    pub hide_in_gradebook: bool,
    pub post_to_sis: bool,
    pub has_sub_assignments: bool,
    pub settings: Option<String>,
}

pub async fn course_active_assignments(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<CourseAssignmentRef>, sqlx::Error> {
    let mut rows: Vec<CourseAssignmentRef> = sqlx::query_as(
        "SELECT a.id, a.assignment_group_id, g.position AS group_position, a.position,
                a.due_at, a.title, a.workflow_state, a.submission_types, a.hide_in_gradebook,
                a.post_to_sis, a.has_sub_assignments, a.settings::text AS settings
         FROM assignments a
         LEFT JOIN assignment_groups g ON g.id = a.assignment_group_id
         WHERE a.context_id = $1 AND a.context_type = 'Course'
           AND a.type = 'Assignment'
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating')
         ORDER BY a.position, a.due_at, a.title, a.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let gid = canvas_core::id::GlobalId(course_id);
    if gid.shard() != 0 && !rows.is_empty() {
        // Rails joins the group on the course's shard by the stored id; a
        // group id stored in login-relative form (from a cross-shard
        // `move_assignments_to`) matches no group there.
        let mut tx = crate::shards::read_on(pool, Some(gid.shard())).await?;
        let raw: Vec<(i64, Option<i32>)> = sqlx::query_as(
            "SELECT a.id, g.position FROM assignments a
             LEFT JOIN assignment_groups g ON g.id = a.assignment_group_id
             WHERE a.context_id = $1 AND a.context_type = 'Course'",
        )
        .bind(gid.local())
        .fetch_all(&mut *tx)
        .await?;
        let raw: std::collections::HashMap<i64, Option<i32>> = raw.into_iter().collect();
        for r in &mut rows {
            if let Some(pos) = raw.get(&canvas_core::id::GlobalId(r.id).local()) {
                r.group_position = *pos;
            }
        }
    }
    Ok(rows)
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentOverride {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub wiki_page_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub parent_override_id: Option<i64>,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub title: String,
    pub workflow_state: String,
    pub due_at_overridden: bool,
    pub due_at: Option<NaiveDateTime>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<NaiveDate>,
    pub unlock_at_overridden: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unassign_item: bool,
}

pub async fn overrides_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
    module_ids: &[i64],
) -> Result<Vec<AssignmentOverride>, sqlx::Error> {
    if assignment_ids.is_empty() && module_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_id, context_module_id, discussion_topic_id,
                wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title,
                workflow_state, due_at_overridden, due_at, all_day, all_day_date,
                unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item
         FROM assignment_overrides
         WHERE (assignment_id = ANY($1))
            OR (context_module_id = ANY($2) AND workflow_state = 'active')
         ORDER BY id",
    )
    .bind(assignment_ids)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct OverrideStudent {
    pub assignment_override_id: i64,
    pub user_id: i64,
}

pub async fn override_students(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<Vec<OverrideStudent>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_override_id, user_id
         FROM assignment_override_students
         WHERE assignment_override_id = ANY($1) AND workflow_state = 'active'
         ORDER BY id",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Submission {
    pub id: i64,
    pub user_id: i64,
    pub url: Option<String>,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub excused: Option<bool>,
    pub attempt: Option<i32>,
    pub submission_type: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub body: Option<String>,
    pub assignment_id: i64,
    pub graded_at: Option<NaiveDateTime>,
    pub grade_matches_current_submission: Option<bool>,
    pub grader_id: Option<i64>,
    pub workflow_state: String,
    pub late_policy_status: Option<String>,
    pub points_deducted: Option<f64>,
    pub grading_period_id: Option<i64>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub extra_attempts: Option<i32>,
    pub posted_at: Option<NaiveDateTime>,
    pub redo_request: bool,
    pub sticker: Option<String>,
    pub custom_grade_status_id: Option<i64>,
    pub seconds_late_override: Option<i64>,
    pub cached_quiz_lti: bool,
    pub anonymous_id: Option<String>,
    pub group_id: Option<i64>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub quiz_submission_id: Option<i64>,
    pub turnitin_data: Option<String>,
    pub proxy_submitter_id: Option<i64>,
    pub student_entered_score: Option<f64>,
    pub course_id: i64,
    pub posted_comments_at: Option<NaiveDateTime>,
}

pub async fn submissions(pool: &PgPool, ids: &[i64]) -> Result<Vec<Submission>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, user_id, url, score, grade, excused, attempt, submission_type, submitted_at,
                body, assignment_id, graded_at, grade_matches_current_submission, grader_id,
                workflow_state, late_policy_status, points_deducted::float8 AS points_deducted,
                grading_period_id, cached_due_date, extra_attempts, posted_at, redo_request,
                sticker, custom_grade_status_id, seconds_late_override, cached_quiz_lti,
                anonymous_id, group_id, media_comment_id, media_comment_type, attachment_id,
                attachment_ids, quiz_submission_id, turnitin_data, proxy_submitter_id,
                student_entered_score, course_id, posted_comments_at
         FROM submissions
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn submissions_for_assignments_and_users(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<Submission>, sqlx::Error> {
    if assignment_ids.is_empty() || user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, user_id, url, score, grade, excused, attempt, submission_type, submitted_at,
                body, assignment_id, graded_at, grade_matches_current_submission, grader_id,
                workflow_state, late_policy_status, points_deducted::float8 AS points_deducted,
                grading_period_id, cached_due_date, extra_attempts, posted_at, redo_request,
                sticker, custom_grade_status_id, seconds_late_override, cached_quiz_lti,
                anonymous_id, group_id, media_comment_id, media_comment_type, attachment_id,
                attachment_ids, quiz_submission_id, turnitin_data, proxy_submitter_id,
                student_entered_score, course_id, posted_comments_at
         FROM submissions
         WHERE course_id = $1 AND assignment_id = ANY($2) AND user_id = ANY($3)
         ORDER BY id",
    )
    .bind(course_id)
    .bind(assignment_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_max_versions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<(i64, i32)>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT versionable_id, COALESCE(MAX(number), 0)::int
         FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = ANY($1)
         GROUP BY versionable_id",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_ids_with_originality_reports(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT submission_id FROM originality_reports WHERE submission_id = ANY($1)",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_ids_with_comments(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT submission_id FROM submission_comments WHERE submission_id = ANY($1)",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssociation {
    pub id: i64,
    pub rubric_id: i64,
    pub association_id: i64,
    pub use_for_grading: Option<bool>,
    pub hide_score_total: Option<bool>,
    pub hide_points: Option<bool>,
    pub workflow_state: String,
}

pub async fn rubric_associations(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<RubricAssociation>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (association_id)
                id, rubric_id, association_id, use_for_grading, hide_score_total, hide_points, workflow_state
         FROM rubric_associations
         WHERE association_type = 'Assignment' AND purpose = 'grading' AND association_id = ANY($1)
         ORDER BY association_id, created_at ASC, id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Rubric {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub free_form_criterion_comments: Option<bool>,
    pub data: Option<String>,
}

pub async fn rubrics(pool: &PgPool, ids: &[i64]) -> Result<Vec<Rubric>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, title, points_possible, free_form_criterion_comments, data
         FROM rubrics WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Rubric#learning_outcome_alignments includes alignments even when
/// criteria have been changed independently of their content tags.
pub async fn rubric_guids(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.content_id, o.vendor_guid
         FROM content_tags t JOIN learning_outcomes o ON o.id = t.learning_outcome_id
         WHERE t.content_type = 'Rubric' AND t.content_id = ANY($1)
           AND t.tag_type = 'learning_outcome' AND t.workflow_state <> 'deleted'
           AND o.vendor_guid IS NOT NULL",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentDuration {
    pub assignment_id: i64,
    pub id: i64,
    pub duration: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn assignment_durations(pool: &PgPool, ids: &[i64]) -> Result<Vec<AssignmentDuration>, sqlx::Error> {
    sqlx::query_as(
        "SELECT assignment_id, id, TRUNC(EXTRACT(EPOCH FROM duration))::bigint AS duration, created_at, updated_at
         FROM estimated_durations WHERE assignment_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn learning_outcome_vendor_guids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, vendor_guid FROM learning_outcomes WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Quiz {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub quiz_type: Option<String>,
    pub anonymous_submissions: bool,
    pub workflow_state: String,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub manually_unlocked_user_ids: Vec<i64>,
    pub could_be_locked: bool,
}

pub async fn quizzes_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<Quiz>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_type, anonymous_submissions, workflow_state,
                lock_at, unlock_at, could_be_locked,
                ARRAY(SELECT qs.user_id FROM quiz_submissions qs
                      WHERE qs.quiz_id = q.id AND qs.manually_unlocked AND qs.user_id IS NOT NULL)
                    AS manually_unlocked_user_ids
         FROM quizzes q
         WHERE assignment_id = ANY($1)
         ORDER BY id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionTopic {
    pub id: i64,
    pub assignment_id: Option<i64>,
    pub workflow_state: String,
    pub locked: Option<bool>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub could_be_locked: bool,
    pub group_category_id: Option<i64>,
}

pub async fn discussion_topics_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<DiscussionTopic>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, workflow_state, locked, lock_at, unlock_at,
                delayed_post_at, could_be_locked, group_category_id
         FROM discussion_topics
         WHERE assignment_id = ANY($1)
         ORDER BY id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn wiki_pages_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_id, id FROM wiki_pages WHERE assignment_id = ANY($1) ORDER BY id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ExternalToolTag {
    pub id: i64,
    pub context_id: i64,
    pub url: Option<String>,
    pub new_tab: Option<bool>,
    pub external_data: Option<String>,
    pub content_type: Option<String>,
    pub content_id: Option<i64>,
}

pub async fn external_tool_tags(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<ExternalToolTag>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (context_id)
                id, context_id, url, new_tab, external_data::text AS external_data,
                content_type, content_id
         FROM content_tags
         WHERE context_type = 'Assignment' AND context_id = ANY($1)
         ORDER BY context_id, id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn external_tool_ids_quiz_lti(
    pool: &PgPool,
    tool_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if tool_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM context_external_tools WHERE id = ANY($1) AND tool_id = 'Quizzes 2'",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct LtiResourceLink {
    pub context_id: i64,
    pub resource_link_uuid: String,
    pub title: Option<String>,
    pub custom: Option<String>,
}

pub async fn primary_resource_links(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<LtiResourceLink>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT context_id, resource_link_uuid::text AS resource_link_uuid, title, custom::text AS custom
         FROM lti_resource_links
         WHERE context_type = 'Assignment' AND context_id = ANY($1)
         ORDER BY id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextModuleTag {
    pub id: i64,
    pub content_type: String,
    pub content_id: i64,
    pub context_module_id: i64,
    pub position: Option<i32>,
}

pub async fn context_module_tags(
    pool: &PgPool,
    assignment_ids: &[i64],
    quiz_ids: &[i64],
    topic_ids: &[i64],
    wiki_page_ids: &[i64],
) -> Result<Vec<ContextModuleTag>, sqlx::Error> {
    if assignment_ids.is_empty() && quiz_ids.is_empty() && topic_ids.is_empty() && wiki_page_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, content_type, content_id, context_module_id, position
         FROM content_tags
         WHERE tag_type = 'context_module' AND workflow_state <> 'deleted'
           AND context_module_id IS NOT NULL
           AND (
             (content_type = 'Assignment' AND content_id = ANY($1))
             OR (content_type = 'Quizzes::Quiz' AND content_id = ANY($2))
             OR (content_type = 'DiscussionTopic' AND content_id = ANY($3))
             OR (content_type = 'WikiPage' AND content_id = ANY($4))
           )
         ORDER BY id",
    )
    .bind(assignment_ids)
    .bind(quiz_ids)
    .bind(topic_ids)
    .bind(wiki_page_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ContextModule {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
    pub unlock_at: Option<NaiveDateTime>,
    pub prerequisites: Option<String>,
    pub require_sequential_progress: Option<bool>,
}

pub async fn context_modules(pool: &PgPool, ids: &[i64]) -> Result<Vec<ContextModule>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, context_type, context_id, workflow_state, unlock_at,
                prerequisites, require_sequential_progress
         FROM context_modules
         WHERE id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoreStatistic {
    pub assignment_id: i64,
    pub minimum: f64,
    pub maximum: f64,
    pub mean: f64,
    pub count: i32,
    pub lower_q: Option<f64>,
    pub median: Option<f64>,
    pub upper_q: Option<f64>,
}

pub async fn score_statistics(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<ScoreStatistic>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_id, minimum, maximum, mean, count, lower_q, median, upper_q
         FROM score_statistics
         WHERE assignment_id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PostPolicy {
    pub assignment_id: Option<i64>,
    pub course_id: Option<i64>,
    pub post_manually: bool,
}

pub async fn post_policies(
    pool: &PgPool,
    course_ids: &[i64],
    assignment_ids: &[i64],
) -> Result<Vec<PostPolicy>, sqlx::Error> {
    if course_ids.is_empty() && assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_id, course_id, post_manually
         FROM post_policies
         WHERE assignment_id = ANY($1)
            OR (assignment_id IS NULL AND course_id = ANY($2))",
    )
    .bind(assignment_ids)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub group_category_id: Option<i64>,
    pub workflow_state: String,
    pub non_collaborative: bool,
}

pub async fn groups(pool: &PgPool, ids: &[i64]) -> Result<Vec<GroupRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT g.id, g.name, g.group_category_id, g.workflow_state,
                COALESCE(gc.non_collaborative, false) AS non_collaborative
         FROM groups g
         LEFT JOIN group_categories gc ON gc.id = g.group_category_id
         WHERE g.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn user_groups_for_categories(
    pool: &PgPool,
    user_ids: &[i64],
    category_ids: &[i64],
) -> Result<Vec<(i64, i64, i64, Option<String>)>, sqlx::Error> {
    if user_ids.is_empty() || category_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT gm.user_id, g.id, g.group_category_id, g.name
         FROM group_memberships gm
         JOIN groups g ON g.id = gm.group_id
         WHERE gm.user_id = ANY($1) AND gm.workflow_state = 'accepted'
           AND g.group_category_id = ANY($2) AND g.workflow_state <> 'deleted'
         ORDER BY g.id",
    )
    .bind(user_ids)
    .bind(category_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, Default, FromRow)]
pub struct AssignmentCounts {
    pub assignment_id: i64,
    pub submitted_count: i64,
    pub graded_count: i64,
    pub has_student_submissions: bool,
    pub has_unposted_anonymous: bool,
    pub has_provisional_grades: bool,
    pub has_sub_assignment_submissions: bool,
}

pub async fn assignment_counts(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<AssignmentCounts>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id AS assignment_id,
                (SELECT COUNT(*) FROM submissions s
                 WHERE s.assignment_id = a.id AND s.submission_type IS NOT NULL) AS submitted_count,
                (SELECT COUNT(*) FROM submissions s
                 WHERE s.assignment_id = a.id AND s.workflow_state = 'graded'
                   AND (s.score IS NOT NULL OR s.excused = true)) AS graded_count,
                EXISTS(SELECT 1 FROM submissions s
                       WHERE s.assignment_id = a.id AND s.submission_type IS NOT NULL
                         AND s.user_id IS NOT NULL AND s.workflow_state <> 'deleted') AS has_student_submissions,
                (COALESCE(a.anonymous_grading, false) AND EXISTS(
                    SELECT 1 FROM submissions s
                    JOIN enrollments e ON e.user_id = s.user_id AND e.course_id = a.context_id
                    WHERE s.assignment_id = a.id
                      AND s.workflow_state <> 'deleted'
                      AND s.posted_at IS NULL
                      AND e.type = 'StudentEnrollment'
                      AND e.workflow_state = 'active'
                )) AS has_unposted_anonymous,
                (a.moderated_grading AND EXISTS(
                    SELECT 1 FROM moderated_grading_provisional_grades pg
                    JOIN submissions s ON s.id = pg.submission_id
                    WHERE s.assignment_id = a.id AND s.submission_type IS NOT NULL
                      AND pg.score IS NOT NULL
                )) AS has_provisional_grades,
                (a.has_sub_assignments AND EXISTS(
                    SELECT 1 FROM submissions s
                    JOIN assignments sa ON sa.id = s.assignment_id
                    WHERE sa.parent_assignment_id = a.id
                      AND sa.workflow_state <> 'deleted'
                      AND s.workflow_state <> 'deleted'
                      AND s.submission_type IS NOT NULL
                )) AS has_sub_assignment_submissions
         FROM assignments a
         WHERE a.id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseExtras {
    pub horizon_course: bool,
    pub id: i64,
    pub turnitin_id: Option<i64>,
    pub time_zone: Option<String>,
    pub enrollment_term_id: i64,
    pub has_grading_periods: bool,
    pub has_closed_grading_periods: bool,
    pub is_master_course: bool,
    pub is_child_course: bool,
}

pub async fn course_extras(pool: &PgPool, ids: &[i64], now: NaiveDateTime) -> Result<Vec<CourseExtras>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT c.id, COALESCE(c.horizon_course, false) AS horizon_course, c.turnitin_id, c.time_zone, c.enrollment_term_id,
                (EXISTS(SELECT 1 FROM grading_period_groups gpg
                        WHERE gpg.course_id = c.id AND gpg.workflow_state = 'active')
                 OR EXISTS(SELECT 1 FROM enrollment_terms et
                           JOIN grading_period_groups gpg ON gpg.id = et.grading_period_group_id
                           WHERE et.id = c.enrollment_term_id AND gpg.workflow_state = 'active'))
                  AS has_grading_periods,
                (EXISTS(SELECT 1 FROM grading_periods gp
                        JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
                        WHERE gpg.course_id = c.id AND gpg.workflow_state = 'active'
                          AND gp.workflow_state = 'active' AND COALESCE(gp.close_date, gp.end_date) <= $2)
                 OR EXISTS(SELECT 1 FROM enrollment_terms et
                           JOIN grading_period_groups gpg ON gpg.id = et.grading_period_group_id
                           JOIN grading_periods gp ON gp.grading_period_group_id = gpg.id
                           WHERE et.id = c.enrollment_term_id AND gpg.workflow_state = 'active'
                             AND gp.workflow_state = 'active' AND COALESCE(gp.close_date, gp.end_date) <= $2))
                  AS has_closed_grading_periods,
                EXISTS(SELECT 1 FROM master_courses_master_templates t
                       WHERE t.course_id = c.id AND t.workflow_state = 'active') AS is_master_course,
                EXISTS(SELECT 1 FROM master_courses_child_subscriptions s
                       WHERE s.child_course_id = c.id AND s.workflow_state <> 'deleted') AS is_child_course
         FROM courses c
         WHERE c.id = ANY($1)",
    )
    .bind(ids)
    .bind(now)
    .fetch_all(pool)
    .await
}

pub async fn active_plugin_names(pool: &PgPool, names: &[&str]) -> Result<Vec<String>, sqlx::Error> {
    let owned: Vec<String> = names.iter().map(|s| (*s).to_string()).collect();
    sqlx::query_scalar(
        "SELECT name FROM plugin_settings
         WHERE name = ANY($1) AND COALESCE(disabled, false) = false",
    )
    .bind(&owned)
    .fetch_all(pool)
    .await
}

pub async fn accounts_have_brand_overrides(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM accounts a
            JOIN brand_configs bc ON bc.md5 = a.brand_config_md5
            WHERE a.id = ANY($1)
              AND (bc.variables::text LIKE '%mobile_css_overrides%'
                   OR bc.variables::text LIKE '%mobile_js_overrides%')
         )",
    )
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

/// Active students in a course (for `include[]=assignment_visibility`).
pub async fn course_student_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT users.id
         FROM users
         INNER JOIN enrollments ON users.id = enrollments.user_id
         WHERE enrollments.course_id = $1
           AND (enrollments.workflow_state <> 'deleted'
                AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment'))
           AND (enrollments.workflow_state NOT IN ('inactive', 'rejected'))",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut seen = std::collections::HashSet::with_capacity(rows.len());
    Ok(rows.into_iter().filter(|id| seen.insert(*id)).collect())
}

/// Needs grading count per assignment for a non-moderated (or grades-published) assignment,
/// filtered optionally to `visible_section_ids`.
pub async fn needs_grading_counts(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    visible_section_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(secs) = visible_section_ids {
        sqlx::query_as(
            "SELECT s.assignment_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE s.assignment_id = ANY($1)
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND e.course_section_id = ANY($3)
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY s.assignment_id",
        )
        .bind(assignment_ids)
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT s.assignment_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE s.assignment_id = ANY($1)
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY s.assignment_id",
        )
        .bind(assignment_ids)
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

/// Needs grading count per `(assignment_id, course_section_id)`.
pub async fn needs_grading_counts_by_section(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    visible_section_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(secs) = visible_section_ids {
        sqlx::query_as(
            "SELECT s.assignment_id, e.course_section_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE s.assignment_id = ANY($1)
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND e.course_section_id = ANY($3)
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY s.assignment_id, e.course_section_id
             ORDER BY s.assignment_id, e.course_section_id",
        )
        .bind(assignment_ids)
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT s.assignment_id, e.course_section_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE s.assignment_id = ANY($1)
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY s.assignment_id, e.course_section_id
             ORDER BY s.assignment_id, e.course_section_id",
        )
        .bind(assignment_ids)
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

/// Active `profile pictures` file attachments for `user_ids` (used by `avatars_json_for_user`).
#[derive(Clone, Debug, FromRow)]
pub struct ProfilePicAttachment {
    pub id: i64,
    pub context_id: i64,
    pub display_name: Option<String>,
    pub has_thumbnail: bool,
}

pub async fn user_profile_pic_attachments(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<ProfilePicAttachment>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, f.context_id, a.display_name,
                EXISTS(SELECT 1 FROM thumbnails t WHERE t.parent_id = a.id) AS has_thumbnail
         FROM folders f
         JOIN attachments a ON a.folder_id = f.id
         WHERE f.context_type = 'User' AND f.context_id = ANY($1)
           AND f.name = 'profile pictures' AND f.workflow_state <> 'deleted'
           AND a.file_state = 'available' AND a.workflow_state <> 'deleted'
         ORDER BY a.id DESC",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Check if a user has any assigned assessments (peer review `assessment_requests`).
pub async fn user_has_assigned_assessments(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assessment_requests WHERE assessor_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Check if assignments have peer review sub-assignments (`type = 'PeerReviewSubAssignment'`).
pub async fn peer_review_sub_assignments(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT parent_assignment_id, id FROM assignments
         WHERE parent_assignment_id = ANY($1)
           AND type = 'PeerReviewSubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// Active discussion checkpoint sub-assignments (`type = 'SubAssignment'`) for `parent_ids`.
pub async fn sub_assignments_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT parent_assignment_id, id FROM assignments
         WHERE parent_assignment_id = ANY($1)
           AND type = 'SubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// Feature flag rows for `feature` on any of `course_ids` or `account_ids`.
pub async fn feature_flag_states(
    pool: &PgPool,
    feature: &str,
    course_ids: &[i64],
    account_ids: &[i64],
) -> Result<Vec<(String, i64, String)>, sqlx::Error> {
    if course_ids.is_empty() && account_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT context_type, context_id, state FROM feature_flags
         WHERE feature = $1
           AND ((context_type = 'Course' AND context_id = ANY($2))
             OR (context_type = 'Account' AND context_id = ANY($3)))",
    )
    .bind(feature)
    .bind(course_ids)
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

/// Check if any assignment has a peer review completed submission (`peer_review_submissions?`).
pub async fn assignments_with_peer_review_submissions(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id
         FROM assessment_requests ar
         JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission'
         WHERE ar.workflow_state = 'completed' AND s.assignment_id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Course sections (active) for `course_ids` (used by `dates_hash_visible_to` active_sections_count).
pub async fn active_course_section_counts(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT course_id, COUNT(*) FROM course_sections
         WHERE course_id = ANY($1) AND workflow_state <> 'deleted'
         GROUP BY course_id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Observed student ids for a user in a course (`ObserverEnrollment.observed_students`).
pub async fn observed_student_ids(
    pool: &PgPool,
    course_id: i64,
    observer_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.associated_user_id
         FROM enrollments e
         WHERE e.course_id = $1 AND e.user_id = $2
           AND e.type = 'ObserverEnrollment'
           AND e.workflow_state = 'active'
           AND e.associated_user_id IS NOT NULL
           AND EXISTS (
               SELECT 1 FROM enrollments e2
               WHERE e2.course_id = $1 AND e2.user_id = e.associated_user_id
                 AND e2.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                 AND e2.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           )
         ORDER BY e.associated_user_id",
    )
    .bind(course_id)
    .bind(observer_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// YAML helpers (delegating to canvas_core::yaml so canvas-serializers needs no
// extra crate dependencies).
// ---------------------------------------------------------------------------

pub fn parse_yaml(input: &str) -> Result<Yaml, String> {
    yaml::decode(input).map_err(|e| e.to_string())
}

pub fn yaml_string_array(input: Option<&str>) -> Result<Option<Vec<String>>, String> {
    let Some(raw) = input else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    match yaml::decode(raw).map_err(|e| e.to_string())? {
        Yaml::Nil => Ok(None),
        Yaml::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Yaml::Str(s) => out.push(s),
                    Yaml::Symbol(s) => out.push(s),
                    Yaml::Int(n) => out.push(n.to_string()),
                    _ => return Err("non-string array element".into()),
                }
            }
            Ok(Some(out))
        }
        _ => Err("expected YAML array".into()),
    }
}

/// Parsed rubric criterion row from `rubrics.data` YAML.
#[derive(Clone, Debug)]
pub struct RubricCriterion {
    pub id: Option<String>,
    pub points: Option<f64>,
    pub integer_points: Option<i64>,
    pub description: Option<String>,
    pub long_description: Option<String>,
    pub ignore_for_scoring: Option<bool>,
    pub criterion_use_range: Option<bool>,
    pub learning_outcome_id: Option<i64>,
    pub ratings: Vec<RubricRating>,
    /// Keys present in the criterion hash, in YAML order (for `row.slice(...)`).
    pub present_keys: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct RubricRating {
    pub id: Option<String>,
    pub points: Option<f64>,
    pub integer_points: Option<i64>,
    pub description: Option<String>,
    pub long_description: Option<String>,
    pub present_keys: Vec<String>,
}

fn yaml_key(v: &Yaml) -> Option<&str> {
    match v {
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.as_str()),
        _ => None,
    }
}

fn yaml_f64(v: &Yaml) -> Option<f64> {
    match v {
        Yaml::Float(f) => Some(*f),
        Yaml::Int(i) => Some(*i as f64),
        Yaml::BigDecimal(s) => yaml::parse_bigdecimal(s).ok(),
        _ => None,
    }
}

fn yaml_str(v: &Yaml) -> Option<String> {
    match v {
        Yaml::Str(s) => Some(s.clone()),
        Yaml::Symbol(s) => Some(s.clone()),
        _ => None,
    }
}

fn yaml_pairs(v: &Yaml) -> Option<&[(Yaml, Yaml)]> {
    match v {
        Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => Some(p),
        _ => None,
    }
}

pub fn parse_rubric_data(raw: Option<&str>) -> Result<Vec<RubricCriterion>, String> {
    let Some(raw) = raw else {
        return Ok(vec![]);
    };
    if raw.trim().is_empty() {
        return Ok(vec![]);
    }
    let val = yaml::decode(raw).map_err(|e| e.to_string())?;
    let Yaml::Array(rows) = val else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let Some(pairs) = yaml_pairs(row) else {
            return Err("rubric criterion is not a hash".into());
        };
        let mut c = RubricCriterion {
            id: None,
            points: None,
            integer_points: None,
            description: None,
            long_description: None,
            ignore_for_scoring: None,
            criterion_use_range: None,
            learning_outcome_id: None,
            ratings: vec![],
            present_keys: vec![],
        };
        for (k, v) in pairs {
            let Some(k) = yaml_key(k) else { continue };
            c.present_keys.push(k.to_string());
            match k {
                "id" => c.id = yaml_str(v),
                "points" => {
                    c.points = yaml_f64(v);
                    c.integer_points = match v { Yaml::Int(n) => Some(*n), _ => None };
                }
                "description" => c.description = yaml_str(v),
                "long_description" => c.long_description = yaml_str(v),
                "ignore_for_scoring" => c.ignore_for_scoring = match v { Yaml::Bool(b) => Some(*b), _ => None },
                "criterion_use_range" => c.criterion_use_range = match v { Yaml::Bool(b) => Some(*b), _ => None },
                "learning_outcome_id" => c.learning_outcome_id = match v { Yaml::Int(n) => Some(*n), _ => None },
                "ratings" => {
                    if let Yaml::Array(rs) = v {
                        for r in rs {
                            let Some(rp) = yaml_pairs(r) else {
                                return Err("rubric rating is not a hash".into());
                            };
                            let mut rating = RubricRating {
                                id: None,
                                points: None,
                                integer_points: None,
                                description: None,
                                long_description: None,
                                present_keys: vec![],
                            };
                            for (rk, rv) in rp {
                                let Some(rk) = yaml_key(rk) else { continue };
                                rating.present_keys.push(rk.to_string());
                                match rk {
                                    "id" => rating.id = yaml_str(rv),
                                    "points" => {
                                        rating.points = yaml_f64(rv);
                                        rating.integer_points = match rv { Yaml::Int(n) => Some(*n), _ => None };
                                    }
                                    "description" => rating.description = yaml_str(rv),
                                    "long_description" => rating.long_description = yaml_str(rv),
                                    _ => {}
                                }
                            }
                            c.ratings.push(rating);
                        }
                    }
                }
                _ => {}
            }
        }
        out.push(c);
    }
    Ok(out)
}

/// Converts a simple YAML Hash (like `integration_data` or `turnitin_settings`)
/// into a `Vec<(String, YamlScalar)>` or returns `Err` for complex values.
#[derive(Clone, Debug)]
pub enum SimpleVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<SimpleVal>),
    Map(Vec<(String, SimpleVal)>),
}

fn to_simple(v: &Yaml) -> Result<SimpleVal, String> {
    match v {
        Yaml::Nil => Ok(SimpleVal::Null),
        Yaml::Bool(b) => Ok(SimpleVal::Bool(*b)),
        Yaml::Int(n) => Ok(SimpleVal::Int(*n)),
        Yaml::BigInt(n) => n.as_f64().map(SimpleVal::Float).ok_or_else(|| "integer out of range".into()),
        Yaml::Float(f) => Ok(SimpleVal::Float(*f)),
        Yaml::BigDecimal(s) => Ok(SimpleVal::Float(yaml::parse_bigdecimal(s).map_err(|e| e.to_string())?)),
        Yaml::Str(s) | Yaml::Symbol(s) => Ok(SimpleVal::Str(s.clone())),
        Yaml::Array(a) => Ok(SimpleVal::Array(a.iter().map(to_simple).collect::<Result<_, _>>()?)),
        Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => {
            let mut m = Vec::with_capacity(p.len());
            for (k, v) in p {
                let key = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    Yaml::BigInt(n) => n.to_string(),
                    _ => return Err("non-string YAML hash key".into()),
                };
                m.push((key, to_simple(v)?));
            }
            Ok(SimpleVal::Map(m))
        }
        _ => Err("unsupported YAML value".into()),
    }
}

pub fn parse_yaml_hash(raw: Option<&str>) -> Result<Vec<(String, SimpleVal)>, String> {
    let Some(raw) = raw else {
        return Ok(vec![]);
    };
    if raw.trim().is_empty() {
        return Ok(vec![]);
    }
    let v = yaml::decode(raw).map_err(|e| e.to_string())?;
    match v {
        Yaml::Nil => Ok(vec![]),
        Yaml::Hash(_) | Yaml::HashWithIndifferentAccess(_) => match to_simple(&v)? {
            SimpleVal::Map(m) => Ok(m),
            _ => unreachable!(),
        },
        _ => Err("expected YAML hash".into()),
    }
}

/// Needs grading count per parent assignment for assignments with `has_sub_assignments = true`,
/// matching `NeedsGradingCountQuery#sub_assignment_submissions`.
pub async fn needs_grading_counts_for_sub_assignments(
    pool: &PgPool,
    course_id: i64,
    parent_ids: &[i64],
    visible_section_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(secs) = visible_section_ids {
        sqlx::query_as(
            "SELECT sa.parent_assignment_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN assignments sa ON sa.id = s.assignment_id
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE sa.parent_assignment_id = ANY($1)
               AND sa.workflow_state <> 'deleted'
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND e.course_section_id = ANY($3)
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY sa.parent_assignment_id",
        )
        .bind(parent_ids)
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT sa.parent_assignment_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN assignments sa ON sa.id = s.assignment_id
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE sa.parent_assignment_id = ANY($1)
               AND sa.workflow_state <> 'deleted'
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY sa.parent_assignment_id",
        )
        .bind(parent_ids)
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

/// Needs grading count per `(parent_assignment_id, course_section_id)` for assignments
/// with `has_sub_assignments = true`.
pub async fn needs_grading_counts_by_section_for_sub_assignments(
    pool: &PgPool,
    course_id: i64,
    parent_ids: &[i64],
    visible_section_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(secs) = visible_section_ids {
        sqlx::query_as(
            "SELECT sa.parent_assignment_id, e.course_section_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN assignments sa ON sa.id = s.assignment_id
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE sa.parent_assignment_id = ANY($1)
               AND sa.workflow_state <> 'deleted'
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND e.course_section_id = ANY($3)
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY sa.parent_assignment_id, e.course_section_id
             ORDER BY sa.parent_assignment_id, e.course_section_id",
        )
        .bind(parent_ids)
        .bind(course_id)
        .bind(secs)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT sa.parent_assignment_id, e.course_section_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN assignments sa ON sa.id = s.assignment_id
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE sa.parent_assignment_id = ANY($1)
               AND sa.workflow_state <> 'deleted'
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
             GROUP BY sa.parent_assignment_id, e.course_section_id
             ORDER BY sa.parent_assignment_id, e.course_section_id",
        )
        .bind(parent_ids)
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct AccountTurnitinRow {
    pub id: i64,
    pub parent_account_id: Option<i64>,
    pub turnitin_account_id: Option<String>,
    pub turnitin_crypted_secret: Option<String>,
    pub settings: Option<String>,
    pub turnitin_originality: Option<String>,
}

/// Loads Turnitin account configuration fields for resolving `Account#turnitin_settings`
/// and `Account#closest_turnitin_originality`.
pub async fn accounts_turnitin_info(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<Vec<AccountTurnitinRow>, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, parent_account_id, turnitin_account_id, turnitin_crypted_secret,
                settings::text AS settings, turnitin_originality
         FROM accounts
         WHERE id = ANY($1)",
    )
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessmentRequestRow {
    pub assignment_id: i64,
    pub workflow_state: String,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub asset_anonymous_id: Option<String>,
    pub asset_submission_type: Option<String>,
    pub assessor_submission_type: Option<String>,
}

/// Assigned peer review assessment requests for `viewer_id` on `assignment_ids`,
/// matching `user.assigned_assessments.where(assessor_asset: submission)`.
pub async fn viewer_assessment_requests(
    pool: &PgPool,
    viewer_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<AssessmentRequestRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assessor_sub.assignment_id, ar.workflow_state, ar.user_id,
                u.name AS user_name,
                asset_sub.anonymous_id AS asset_anonymous_id,
                asset_sub.submission_type AS asset_submission_type,
                assessor_sub.submission_type AS assessor_submission_type
         FROM assessment_requests ar
         JOIN submissions assessor_sub
           ON assessor_sub.id = ar.assessor_asset_id AND ar.assessor_asset_type = 'Submission'
         JOIN submissions asset_sub
           ON asset_sub.id = ar.asset_id AND ar.asset_type = 'Submission'
         JOIN users u ON u.id = ar.user_id
         WHERE ar.assessor_id = $1
           AND assessor_sub.user_id = $1
           AND assessor_sub.assignment_id = ANY($2)
           AND assessor_sub.workflow_state <> 'deleted'
         ORDER BY ar.id",
    )
    .bind(viewer_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Assignment IDs in `assignment_ids` that are in a closed grading period per
/// `AbstractAssignment#in_closed_grading_period?`.
pub async fn assignments_in_closed_grading_period(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id
         FROM submissions s
         JOIN grading_periods gp ON gp.id = s.grading_period_id
         JOIN enrollments e ON e.user_id = s.user_id
         WHERE s.assignment_id = ANY($1)
           AND s.workflow_state <> 'deleted'
           AND gp.workflow_state = 'active'
           AND gp.close_date < $3
           AND e.course_id = $2
           AND e.type = 'StudentEnrollment'
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(assignment_ids)
    .bind(course_id)
    .bind(now)
    .fetch_all(pool)
    .await
}

/// Assignment IDs in `assignment_ids` that are in a closed grading period per
/// `Api::V1::AssignmentGroup#in_closed_grading_period_hash`.
pub async fn assignment_group_in_closed_grading_period_ids(
    pool: &PgPool,
    course_id: i64,
    enrollment_term_id: i64,
    assignment_ids: &[i64],
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    // Resolve GradingPeriodGroup.for_course(context): course's own active group first,
    // otherwise enrollment_term's active group.
    let gpg_id: Option<i64> = sqlx::query_scalar(
        "SELECT COALESCE(
           (SELECT id FROM grading_period_groups
            WHERE course_id = $1 AND workflow_state = 'active'
            ORDER BY id LIMIT 1),
           (SELECT gpg.id FROM enrollment_terms et
            JOIN grading_period_groups gpg ON gpg.id = et.grading_period_group_id
            WHERE et.id = $2 AND gpg.workflow_state = 'active'
            LIMIT 1)
         )",
    )
    .bind(course_id)
    .bind(enrollment_term_id)
    .fetch_one(pool)
    .await?;
    let Some(gpg_id) = gpg_id else {
        return Ok(vec![]);
    };
    let periods: Vec<(i64, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT id, end_date, COALESCE(close_date, end_date)
         FROM grading_periods
         WHERE grading_period_group_id = $1 AND workflow_state = 'active'
         ORDER BY end_date DESC, id ASC",
    )
    .bind(gpg_id)
    .fetch_all(pool)
    .await?;
    let closed_ids: Vec<i64> = periods
        .iter()
        .filter(|(_, _, close_date)| *close_date < now)
        .map(|(id, _, _)| *id)
        .collect();
    if closed_ids.is_empty() {
        return Ok(vec![]);
    }
    let last_close_closed = periods.first().is_some_and(|(_, _, close_date)| now > *close_date);
    if last_close_closed {
        sqlx::query_scalar(
            "SELECT DISTINCT s.assignment_id
             FROM submissions s
             WHERE s.assignment_id = ANY($1)
               AND s.workflow_state <> 'deleted'
               AND (s.grading_period_id = ANY($2) OR s.grading_period_id IS NULL)",
        )
        .bind(assignment_ids)
        .bind(&closed_ids)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT s.assignment_id
             FROM submissions s
             WHERE s.assignment_id = ANY($1)
               AND s.workflow_state <> 'deleted'
               AND s.grading_period_id = ANY($2)",
        )
        .bind(assignment_ids)
        .bind(&closed_ids)
        .fetch_all(pool)
        .await
    }
}

/// Needs grading count for unpublished moderated assignments per
/// `NeedsGradingCountQueryLegacy#needs_moderated_grading_count`.
pub async fn needs_moderated_grading_counts(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    viewer_id: i64,
    visible_section_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    if let Some(secs) = visible_section_ids {
        sqlx::query_as(
            "WITH graded_by_me AS (
               SELECT DISTINCT s.id AS sub_id
               FROM submissions s
               JOIN moderated_grading_provisional_grades pg ON pg.submission_id = s.id
               WHERE s.assignment_id = ANY($1)
                 AND pg.final = false AND pg.scorer_id = $3 AND pg.score IS NOT NULL
             ),
             other_pg_counts AS (
               SELECT s.id AS sub_id, s.assignment_id, s.user_id, COUNT(*) AS cnt
               FROM submissions s
               JOIN moderated_grading_provisional_grades pg ON pg.submission_id = s.id
               WHERE s.assignment_id = ANY($1)
                 AND pg.final = false AND pg.scorer_id <> $3
               GROUP BY s.id, s.assignment_id, s.user_id
             ),
             enough_other_pg AS (
               SELECT o.sub_id
               FROM other_pg_counts o
               LEFT JOIN moderated_grading_selections sel
                 ON sel.assignment_id = o.assignment_id AND sel.student_id = o.user_id
               WHERE o.cnt >= CASE WHEN sel.id IS NOT NULL THEN 2 ELSE 1 END
             )
             SELECT s.assignment_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE s.assignment_id = ANY($1)
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND e.course_section_id = ANY($4)
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
               AND s.id NOT IN (SELECT sub_id FROM graded_by_me)
               AND s.id NOT IN (SELECT sub_id FROM enough_other_pg)
             GROUP BY s.assignment_id",
        )
        .bind(assignment_ids)
        .bind(course_id)
        .bind(viewer_id)
        .bind(secs)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "WITH graded_by_me AS (
               SELECT DISTINCT s.id AS sub_id
               FROM submissions s
               JOIN moderated_grading_provisional_grades pg ON pg.submission_id = s.id
               WHERE s.assignment_id = ANY($1)
                 AND pg.final = false AND pg.scorer_id = $3 AND pg.score IS NOT NULL
             ),
             other_pg_counts AS (
               SELECT s.id AS sub_id, s.assignment_id, s.user_id, COUNT(*) AS cnt
               FROM submissions s
               JOIN moderated_grading_provisional_grades pg ON pg.submission_id = s.id
               WHERE s.assignment_id = ANY($1)
                 AND pg.final = false AND pg.scorer_id <> $3
               GROUP BY s.id, s.assignment_id, s.user_id
             ),
             enough_other_pg AS (
               SELECT o.sub_id
               FROM other_pg_counts o
               LEFT JOIN moderated_grading_selections sel
                 ON sel.assignment_id = o.assignment_id AND sel.student_id = o.user_id
               WHERE o.cnt >= CASE WHEN sel.id IS NOT NULL THEN 2 ELSE 1 END
             )
             SELECT s.assignment_id, COUNT(DISTINCT s.user_id)
             FROM submissions s
             JOIN enrollments e ON e.user_id = s.user_id
             WHERE s.assignment_id = ANY($1)
               AND e.course_id = $2
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state = 'active'
               AND s.submission_type IS NOT NULL
               AND COALESCE(s.excused, false) = false
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
               AND s.id NOT IN (SELECT sub_id FROM graded_by_me)
               AND s.id NOT IN (SELECT sub_id FROM enough_other_pg)
             GROUP BY s.assignment_id",
        )
        .bind(assignment_ids)
        .bind(course_id)
        .bind(viewer_id)
        .fetch_all(pool)
        .await
    }
}

/// Master course restrictions YAML keyed by `migration_id` for blueprint child content.
pub async fn master_course_child_restrictions_by_mids(
    pool: &PgPool,
    migration_ids: &[String],
) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    if migration_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT migration_id, restrictions
         FROM master_courses_master_content_tags
         WHERE migration_id = ANY($1)",
    )
    .bind(migration_ids)
    .fetch_all(pool)
    .await
}

/// Master course restrictions YAML keyed by `(content_type, content_id)` for a blueprint master course.
pub async fn master_course_template_restrictions(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(String, i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT mct.content_type, mct.content_id, mct.restrictions
         FROM master_courses_master_content_tags mct
         JOIN master_courses_master_templates mt ON mt.id = mct.master_template_id
         WHERE mt.course_id = $1
           AND mt.full_course = true
           AND mt.workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Parse `PluginSetting` YAML for `assignment_freezer` and evaluate
/// `Canvas::Plugin.value_to_boolean(settings[attr])`.
pub fn freezer_attr_enabled(raw_yaml: &str, attr: &str) -> bool {
    let Ok(val) = canvas_core::yaml::decode(raw_yaml) else {
        return false;
    };
    match val.get(attr) {
        Some(canvas_core::yaml::Value::Bool(b)) => *b,
        Some(canvas_core::yaml::Value::Int(i)) => *i == 1,
        Some(canvas_core::yaml::Value::Str(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "t" | "on" | "1"
        ),
        _ => false,
    }
}
