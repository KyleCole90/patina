//! Postgres queries for the `submissions` route group and its serializer extensions
//! (`submission_comments`, `rubric_assessments`, `versions`, `content_participations`,
//! `assessment_requests`, `allocation_rules`, `user_preference_values`, and submission
//! listing / summary / read-state / peer-review operations).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ---------------------------------------------------------------------------
// Row types for serializer extensions
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionCommentRow {
    pub id: i64,
    pub comment: Option<String>,
    pub submission_id: Option<i64>,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub group_comment_id: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub attachment_ids: Option<String>,
    pub assessment_request_id: Option<i64>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub cached_attachments: Option<String>,
    pub anonymous: Option<bool>,
    pub teacher_only_comment: Option<bool>,
    pub hidden: Option<bool>,
    pub provisional_grade_id: Option<i64>,
    pub draft: bool,
    pub edited_at: Option<NaiveDateTime>,
    pub attempt: Option<i32>,
    pub root_account_id: Option<i64>,
    pub workflow_state: Option<String>,
}

impl SubmissionCommentRow {
    /// Parses the comma-separated `attachment_ids` column the way `SubmissionComment#parse_attachment_ids` does.
    pub fn parsed_attachment_ids(&self) -> Vec<i64> {
        let Some(raw) = self.attachment_ids.as_deref() else {
            return vec![];
        };
        if raw.trim().is_empty() {
            return vec![];
        }
        raw.split(',')
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .collect()
    }
}

pub async fn submission_comments_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SubmissionCommentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, comment, submission_id, author_id, author_name, group_comment_id,
                created_at, updated_at, attachment_ids, assessment_request_id,
                media_comment_id, media_comment_type, context_id, context_type,
                cached_attachments, anonymous, teacher_only_comment, hidden,
                provisional_grade_id, draft, edited_at, attempt, root_account_id, workflow_state
         FROM submission_comments
         WHERE submission_id = ANY($1)
           AND provisional_grade_id IS NULL
         ORDER BY created_at ASC, id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_comment_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<SubmissionCommentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, comment, submission_id, author_id, author_name, group_comment_id,
                created_at, updated_at, attachment_ids, assessment_request_id,
                media_comment_id, media_comment_type, context_id, context_type,
                cached_attachments, anonymous, teacher_only_comment, hidden,
                provisional_grade_id, draft, edited_at, attempt, root_account_id, workflow_state
         FROM submission_comments
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn assignment_attachment_ids(
    pool: &PgPool,
    assignment_ids: &[i64],
    attachment_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if assignment_ids.is_empty() || attachment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT context_id, id
         FROM attachments
         WHERE context_type = 'Assignment'
           AND context_id = ANY($1)
           AND id = ANY($2)
           AND file_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(assignment_ids)
    .bind(attachment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssessmentRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub rubric_id: i64,
    pub rubric_association_id: Option<i64>,
    pub score: Option<f64>,
    pub data: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub artifact_id: i64,
    pub artifact_type: String,
    pub assessment_type: String,
    pub assessor_id: Option<i64>,
    pub artifact_attempt: Option<i32>,
    pub hide_points: bool,
    pub root_account_id: Option<i64>,
}

/// `Submission#rubric_assessment` (`has_one` joined with active `rubric_associations`,
/// `assessment_type = 'grading'`).
pub async fn grading_rubric_assessments_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<RubricAssessmentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (ra.artifact_id)
                ra.id, ra.user_id, ra.rubric_id, ra.rubric_association_id, ra.score, ra.data,
                ra.created_at, ra.updated_at, ra.artifact_id, ra.artifact_type,
                ra.assessment_type, ra.assessor_id, ra.artifact_attempt, ra.hide_points,
                ra.root_account_id
         FROM rubric_assessments ra
         INNER JOIN rubric_associations rassoc ON rassoc.id = ra.rubric_association_id
         WHERE ra.artifact_type = 'Submission'
           AND ra.artifact_id = ANY($1)
           AND ra.assessment_type = 'grading'
           AND rassoc.workflow_state = 'active'
         ORDER BY ra.artifact_id, ra.id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RubricAssociationFullRow {
    pub id: i64,
    pub rubric_id: i64,
    pub association_id: i64,
    pub association_type: String,
    pub use_for_grading: Option<bool>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub title: Option<String>,
    pub summary_data: Option<String>,
    pub purpose: String,
    pub url: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub hide_score_total: Option<bool>,
    pub bookmarked: Option<bool>,
    pub context_code: Option<String>,
    pub hide_points: Option<bool>,
    pub hide_outcome_results: Option<bool>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
}

pub async fn rubric_associations_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<RubricAssociationFullRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, rubric_id, association_id, association_type, use_for_grading,
                created_at, updated_at, title, summary_data, purpose, url,
                context_id, context_type, hide_score_total, bookmarked, context_code,
                hide_points, hide_outcome_results, root_account_id, workflow_state
         FROM rubric_associations
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionVersionRow {
    pub id: i64,
    pub versionable_id: i64,
    pub number: Option<i32>,
    pub yaml: Option<String>,
    pub created_at: Option<NaiveDateTime>,
}

pub async fn submission_versions_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SubmissionVersionRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    let mut rows: Vec<SubmissionVersionRow> = sqlx::query_as(
        "SELECT id, versionable_id, number, yaml, created_at
         FROM versions
         WHERE versionable_type = 'Submission'
           AND versionable_id = ANY($1)
         ORDER BY created_at ASC, id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await?;
    if rows.iter().any(|r| canvas_core::id::GlobalId(r.versionable_id).shard() != 0) {
        let login = crate::default_shard_id(pool).await?;
        for r in &mut rows {
            if let Some(y) = r.yaml.as_mut() {
                // the history json shows the model's own `id` and `user_id` raw
                *y = crate::shards::yaml_ids_from_home(y, login, r.versionable_id, &["id", "user_id"]);
            }
        }
    }
    Ok(rows)
}

pub async fn quiz_submission_max_versions(
    pool: &PgPool,
    quiz_submission_ids: &[i64],
) -> Result<HashMap<i64, i32>, sqlx::Error> {
    if quiz_submission_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i32)> = sqlx::query_as(
        "SELECT versionable_id, COALESCE(MAX(number), 0)::int
         FROM versions
         WHERE versionable_type = 'Quizzes::QuizSubmission'
           AND versionable_id = ANY($1)
         GROUP BY versionable_id",
    )
    .bind(quiz_submission_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct ContentParticipationRow {
    pub id: i64,
    pub content_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub content_item: String,
}

pub async fn content_participations_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
    user_id: i64,
) -> Result<Vec<ContentParticipationRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, content_id, user_id, workflow_state, content_item
         FROM content_participations
         WHERE content_type = 'Submission'
           AND content_id = ANY($1)
           AND user_id = $2",
    )
    .bind(submission_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessmentRequestRow {
    pub id: i64,
    pub rubric_assessment_id: Option<i64>,
    pub user_id: i64,
    pub asset_id: i64,
    pub asset_type: String,
    pub assessor_asset_id: i64,
    pub assessor_asset_type: String,
    pub workflow_state: String,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub uuid: Option<String>,
    pub rubric_association_id: Option<i64>,
    pub assessor_id: i64,
    pub peer_review_sub_assignment_id: Option<i64>,
}

pub async fn assessment_requests_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
    submission_id: Option<i64>,
    assessee_id: Option<i64>,
) -> Result<Vec<AssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id, ar.rubric_assessment_id, ar.user_id, ar.asset_id, ar.asset_type,
                ar.assessor_asset_id, ar.assessor_asset_type, ar.workflow_state,
                ar.created_at, ar.updated_at, ar.uuid, ar.rubric_association_id,
                ar.assessor_id, ar.peer_review_sub_assignment_id
         FROM assessment_requests ar
         INNER JOIN submissions s ON s.id = ar.asset_id
         WHERE s.assignment_id = $1
           AND ($2::bigint IS NULL OR ar.asset_id = $2)
           AND ($3::bigint IS NULL OR ar.user_id = $3)
         ORDER BY ar.id ASC",
    )
    .bind(assignment_id)
    .bind(submission_id)
    .bind(assessee_id)
    .fetch_all(pool)
    .await
}

pub async fn assessment_request_by_keys(
    pool: &PgPool,
    asset_id: i64,
    assessor_id: i64,
    assessee_id: i64,
) -> Result<Option<AssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, rubric_assessment_id, user_id, asset_id, asset_type,
                assessor_asset_id, assessor_asset_type, workflow_state,
                created_at, updated_at, uuid, rubric_association_id,
                assessor_id, peer_review_sub_assignment_id
         FROM assessment_requests
         WHERE asset_id = $1 AND assessor_id = $2 AND user_id = $3
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(asset_id)
    .bind(assessor_id)
    .bind(assessee_id)
    .fetch_optional(pool)
    .await
}

pub async fn assessment_requests_for_assessor_in_assignment(
    pool: &PgPool,
    assignment_id: i64,
    assessor_id: i64,
) -> Result<Vec<AssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id, ar.rubric_assessment_id, ar.user_id, ar.asset_id, ar.asset_type,
                ar.assessor_asset_id, ar.assessor_asset_type, ar.workflow_state,
                ar.created_at, ar.updated_at, ar.uuid, ar.rubric_association_id,
                ar.assessor_id, ar.peer_review_sub_assignment_id
         FROM assessment_requests ar
         INNER JOIN submissions s ON s.id = ar.asset_id
         WHERE s.assignment_id = $1
           AND ar.assessor_id = $2
         ORDER BY ar.id ASC",
    )
    .bind(assignment_id)
    .bind(assessor_id)
    .fetch_all(pool)
    .await
}

pub async fn assessment_request_counts_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT asset_id, COUNT(*)::bigint
         FROM assessment_requests
         WHERE asset_type = 'Submission' AND asset_id = ANY($1)
         GROUP BY asset_id",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct AllocationRuleRow {
    pub id: i64,
    pub assignment_id: i64,
    pub assessor_id: i64,
    pub assessee_id: i64,
    pub must_review: bool,
    pub review_permitted: bool,
}

pub async fn active_allocation_rules(
    pool: &PgPool,
    assignment_id: i64,
    assessor_id: i64,
) -> Result<Vec<AllocationRuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, assessor_id, assessee_id, must_review, review_permitted
         FROM allocation_rules
         WHERE assignment_id = $1
           AND assessor_id = $2
           AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .bind(assessor_id)
    .fetch_all(pool)
    .await
}

pub async fn canvadocs_plugin_enabled(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM plugin_settings
         WHERE name = 'canvadocs' AND (disabled IS NULL OR disabled = FALSE)
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

pub async fn user_group_memberships(
    pool: &PgPool,
    user_ids: &[i64],
    group_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() || group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT user_id, group_id
         FROM group_memberships
         WHERE user_id = ANY($1)
           AND group_id = ANY($2)
           AND workflow_state = 'accepted'",
    )
    .bind(user_ids)
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

/// `AbstractAssignment#anonymous_student_identities`:
/// `all_submissions.active.order('anonymous_id COLLATE "C" ASC').order('md5(id::text) ASC')`
pub async fn anonymous_student_identities(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT user_id, anonymous_id
           FROM submissions
           WHERE assignment_id = $1
             AND workflow_state <> 'deleted'
           ORDER BY anonymous_id COLLATE "C" ASC, md5(id::text) ASC"#,
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Route-level lookups (sections, assignments, enrollments, submissions)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct SectionRef {
    pub id: i64,
    pub course_id: i64,
    pub workflow_state: String,
}

pub async fn section_by_id(pool: &PgPool, id: i64) -> Result<Option<SectionRef>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, workflow_state
         FROM course_sections
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn section_by_sis_source_id(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
) -> Result<Option<SectionRef>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, workflow_state
         FROM course_sections
         WHERE sis_source_id = $1
           AND root_account_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(sis_source_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentLookup {
    pub id: i64,
    pub context_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub submission_types: Option<String>,
    pub allowed_extensions: Option<String>,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: bool,
    pub peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
    pub intra_group_peer_reviews: bool,
    pub moderated_grading: bool,
    pub anonymous_grading: Option<bool>,
    pub parent_assignment_id: Option<i64>,
    pub has_sub_assignments: bool,
    pub post_to_sis: bool,
    pub root_account_id: i64,
    pub grades_published_at: Option<NaiveDateTime>,
    pub quiz_id: Option<i64>,
}

/// `AbstractAssignment.assignment_or_peer_review.where(context: @context).active`
pub async fn find_active_assignment(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    allow_peer_review: bool,
) -> Result<Option<AssignmentLookup>, sqlx::Error> {
    let sql = if allow_peer_review {
        "SELECT id, context_id, type, workflow_state, submission_types, allowed_extensions,
                group_category_id, grade_group_students_individually, peer_reviews,
                anonymous_peer_reviews, peer_review_count, peer_review_submission_required,
                peer_review_across_sections, intra_group_peer_reviews, moderated_grading,
                anonymous_grading, parent_assignment_id, has_sub_assignments, post_to_sis,
                root_account_id, grades_published_at,
                (SELECT q.id FROM quizzes q
                 WHERE q.assignment_id = assignments.id AND q.workflow_state <> 'deleted'
                 ORDER BY q.id ASC LIMIT 1) AS quiz_id
         FROM assignments
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course'
           AND type IN ('Assignment', 'PeerReviewSubAssignment')
           AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating')"
    } else {
        "SELECT id, context_id, type, workflow_state, submission_types, allowed_extensions,
                group_category_id, grade_group_students_individually, peer_reviews,
                anonymous_peer_reviews, peer_review_count, peer_review_submission_required,
                peer_review_across_sections, intra_group_peer_reviews, moderated_grading,
                anonymous_grading, parent_assignment_id, has_sub_assignments, post_to_sis,
                root_account_id, grades_published_at,
                (SELECT q.id FROM quizzes q
                 WHERE q.assignment_id = assignments.id AND q.workflow_state <> 'deleted'
                 ORDER BY q.id ASC LIMIT 1) AS quiz_id
         FROM assignments
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course'
           AND type = 'Assignment'
           AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating')"
    };
    sqlx::query_as(sql)
        .bind(assignment_id)
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// `AbstractAssignment.assignment_or_peer_review.where(context: @context).published`
pub async fn published_course_assignment_ids(
    pool: &PgPool,
    course_id: i64,
    filter_ids: Option<&[i64]>,
    post_to_sis_only: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    if let Some(ids) = filter_ids {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        sqlx::query_scalar(
            "SELECT id FROM assignments
             WHERE context_id = $1 AND context_type = 'Course'
               AND type IN ('Assignment', 'PeerReviewSubAssignment')
               AND workflow_state = 'published'
               AND id = ANY($2)
               AND ($3 = FALSE OR post_to_sis = TRUE)
             ORDER BY id ASC",
        )
        .bind(course_id)
        .bind(ids)
        .bind(post_to_sis_only)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT id FROM assignments
             WHERE context_id = $1 AND context_type = 'Course'
               AND type IN ('Assignment', 'PeerReviewSubAssignment')
               AND workflow_state = 'published'
               AND ($2 = FALSE OR post_to_sis = TRUE)
             ORDER BY id ASC",
        )
        .bind(course_id)
        .bind(post_to_sis_only)
        .fetch_all(pool)
        .await
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseEnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_section_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub effective_state: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub sis_pseudonym_id: Option<i64>,
    pub limit_privileges_to_course_section: bool,
    pub associated_user_id: Option<i64>,
}

/// All non-deleted enrollments in a course (optionally restricted to one section),
/// joined with `enrollment_states` for `active_by_date` / `completed_by_date` / ranking.
pub async fn course_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<CourseEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_section_id, e.type, e.workflow_state,
                es.state AS effective_state, e.sis_batch_id, e.sis_pseudonym_id,
                COALESCE(e.limit_privileges_to_course_section, FALSE) AS limit_privileges_to_course_section,
                e.associated_user_id
         FROM enrollments e
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted'
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseScoreRow {
    pub enrollment_id: i64,
    pub current_score: Option<f64>,
    pub final_score: Option<f64>,
    pub unposted_current_score: Option<f64>,
    pub unposted_final_score: Option<f64>,
}

pub async fn course_scores_for_enrollments(
    pool: &PgPool,
    enrollment_ids: &[i64],
) -> Result<HashMap<i64, CourseScoreRow>, sqlx::Error> {
    if enrollment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<CourseScoreRow> = sqlx::query_as(
        "SELECT enrollment_id, current_score, final_score,
                unposted_current_score, unposted_final_score
         FROM scores
         WHERE enrollment_id = ANY($1)
           AND grading_period_id IS NULL
           AND workflow_state <> 'deleted'",
    )
    .bind(enrollment_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.enrollment_id, r)).collect())
}

pub async fn submission_id_for_assignment_and_user(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM submissions
         WHERE assignment_id = $1 AND user_id = $2
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn submission_by_assignment_and_anon_id(
    pool: &PgPool,
    assignment_id: i64,
    anonymous_id: &str,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id FROM submissions
         WHERE assignment_id = $1 AND anonymous_id = $2
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(anonymous_id)
    .fetch_optional(pool)
    .await
}

pub async fn submission_by_id_in_assignment(
    pool: &PgPool,
    assignment_id: i64,
    submission_id: i64,
) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id FROM submissions
         WHERE assignment_id = $1 AND id = $2",
    )
    .bind(assignment_id)
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// Active submissions for an assignment and a list of student user_ids, ordered by `user_id ASC`.
pub async fn assignment_submissions_ordered_by_user(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let mut rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, user_id FROM submissions
         WHERE assignment_id = $1
           AND user_id = ANY($2)
           AND workflow_state <> 'deleted'
         ORDER BY user_id ASC, id ASC",
    )
    .bind(assignment_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    // `order(:user_id)` runs on the assignment's shard: by the stored user id
    let active = canvas_core::id::GlobalId(assignment_id).shard();
    if active != 0 {
        let login = crate::shards::default_shard_id(pool).await?;
        let mut keyed: Vec<(i64, (i64, i64))> = rows
            .into_iter()
            .map(|r| Ok((crate::shards::relative_to(r.1, login, active)?, r)))
            .collect::<Result<_, sqlx::Error>>()?;
        keyed.sort_by_key(|(stored, r)| (*stored, r.0));
        rows = keyed.into_iter().map(|(_, r)| r).collect();
    }
    Ok(rows)
}

#[derive(Clone, Debug, FromRow)]
pub struct FlatSubmissionRef {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub graded_at: Option<NaiveDateTime>,
}

/// Submissions for `submissions_api#for_students` (flat or grouped).
#[allow(clippy::too_many_arguments)]
pub async fn submissions_for_students(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
    user_ids: &[i64],
    workflow_state: Option<&str>,
    submitted_since: Option<NaiveDateTime>,
    graded_since: Option<NaiveDateTime>,
    // `(by graded_at, descending)`; None: grouped mode's unordered scope
    order: Option<(bool, bool)>,
) -> Result<Vec<FlatSubmissionRef>, sqlx::Error> {
    if assignment_ids.is_empty() || user_ids.is_empty() {
        return Ok(vec![]);
    }
    let login = crate::default_shard_id(pool).await?;
    let Some(order) = order else {
        return grouped_submissions_for_students(pool, login, assignment_ids, user_ids, workflow_state, submitted_since, graded_since).await;
    };
    let id = crate::shards::stored_key_sql("id", login, course_id);
    let order = match order {
        (true, true) => format!("ORDER BY graded_at DESC NULLS LAST, {id} ASC"),
        (true, false) => format!("ORDER BY graded_at ASC, {id} ASC"),
        (false, true) => format!("ORDER BY {id} DESC NULLS LAST"),
        (false, false) => format!("ORDER BY {id} ASC"),
    };
    let sql = format!(
        "SELECT id, assignment_id, user_id, graded_at
         FROM submissions
         WHERE course_id = $1
           AND assignment_id = ANY($2)
           AND user_id = ANY($3)
           AND workflow_state <> 'deleted'
           AND ($4::text IS NULL OR workflow_state = $4)
           AND ($5::timestamp IS NULL OR submitted_at > $5)
           AND ($6::timestamp IS NULL OR graded_at > $6)
         {order}"
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(assignment_ids)
        .bind(user_ids)
        .bind(workflow_state)
        .bind(submitted_since)
        .bind(graded_since)
        .fetch_all(pool)
        .await
}

/// Grouped `for_students`' `Submission.active.where(user_id:, assignment_id:)`
/// has no ORDER BY, so its order is the plan's: this sends Rails' exact
/// statement (ids inlined in the caller's order, unprepared).
async fn grouped_submissions_for_students(
    pool: &PgPool,
    login: i64,
    assignment_ids: &[i64],
    user_ids: &[i64],
    workflow_state: Option<&str>,
    submitted_since: Option<NaiveDateTime>,
    graded_since: Option<NaiveDateTime>,
) -> Result<Vec<FlatSubmissionRef>, sqlx::Error> {
    let list = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    // ActiveRecord's `quoted_date`
    let date = |t: NaiveDateTime| {
        let micros = t.and_utc().timestamp_subsec_micros();
        let base = t.format("%Y-%m-%d %H:%M:%S");
        if micros == 0 { format!("'{base}'") } else { format!("'{base}.{micros:06}'") }
    };
    let table = if login == 0 { "\"public\".\"submissions\"" } else { "\"submissions\"" };
    let mut sql = format!(
        "SELECT \"submissions\".* FROM {table} WHERE (submissions.workflow_state <> 'deleted') \
         AND \"submissions\".\"user_id\" IN ({}) AND \"submissions\".\"assignment_id\" IN ({})",
        list(user_ids),
        list(assignment_ids)
    );
    if let Some(t) = submitted_since {
        sql.push_str(&format!(" AND (submitted_at>{})", date(t)));
    }
    if let Some(t) = graded_since {
        sql.push_str(&format!(" AND (graded_at>{})", date(t)));
    }
    if let Some(ws) = workflow_state {
        sql.push_str(&format!(" AND \"submissions\".\"workflow_state\" = '{}'", ws.replace('\'', "''")));
    }
    sqlx::query_as(&sql).persistent(false).fetch_all(pool).await
}

/// Gradeable students' submissions for `submissions_api#gradeable_students`.
pub async fn gradeable_student_submissions(
    pool: &PgPool,
    assignment_id: i64,
    student_ids: &[i64],
    sort_by_name: bool,
    can_view_student_names: bool,
    descending: bool,
) -> Result<Vec<(i64, i64, Option<String>)>, sqlx::Error> {
    if student_ids.is_empty() {
        return Ok(vec![]);
    }
    let login = crate::default_shard_id(pool).await?;
    let sql = if sort_by_name && can_view_student_names {
        let dir = if descending { "DESC" } else { "ASC" };
        format!(
            r#"SELECT s.id, s.user_id, s.anonymous_id
             FROM submissions s
             INNER JOIN users u ON u.id = s.user_id
             WHERE s.assignment_id = $1
               AND s.user_id = ANY($2)
               AND s.workflow_state <> 'deleted'
             ORDER BY (u.sortable_name COLLATE "public"."und-u-kn-true") {dir}, s.id ASC"#
        )
    } else if !can_view_student_names {
        let dir = if sort_by_name && descending { "DESC" } else { "ASC" };
        format!(
            "SELECT id, user_id, anonymous_id
             FROM submissions
             WHERE assignment_id = $1
               AND user_id = ANY($2)
               AND workflow_state <> 'deleted'
             ORDER BY anonymous_id {dir}, id ASC"
        )
    } else {
        "SELECT id, user_id, anonymous_id
         FROM submissions
         WHERE assignment_id = $1
           AND user_id = ANY($2)
           AND workflow_state <> 'deleted'
         ORDER BY user_id ASC, id ASC"
            .replace("user_id ASC", &format!("{} ASC", crate::shards::stored_key_sql("user_id", login, assignment_id)))
    };
    sqlx::query_as(&sql)
        .bind(assignment_id)
        .bind(student_ids)
        .fetch_all(pool)
        .await
}

/// `submissions_api#submission_summary` counts: `(graded, ungraded)`.
pub async fn submission_summary_counts(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    student_ids: &[i64],
) -> Result<(i64, i64), sqlx::Error> {
    if student_ids.is_empty() {
        return Ok((0, 0));
    }
    // `Submission.graded`:
    //   excused = true OR (score IS NOT NULL AND workflow_state = 'graded' AND grade_matches_current_submission != false)
    // Wait: let's match Rails `Submission.graded` scope exactly:
    //   `where("submissions.excused = true OR (submissions.workflow_state = 'graded' AND (submissions.grade_matches_current_submission = true OR submissions.grade_matches_current_submission IS NULL))")`
    // Wait: check `Submission.graded` vs `needs_grading.having_submission`!
    let graded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint
         FROM submissions
         WHERE course_id = $1
           AND assignment_id = $2
           AND user_id = ANY($3)
           AND workflow_state <> 'deleted'
           AND (
             excused = TRUE
             OR (
               workflow_state = 'graded'
               AND score IS NOT NULL
               AND (grade_matches_current_submission = TRUE OR grade_matches_current_submission IS NULL)
             )
           )",
    )
    .bind(course_id)
    .bind(assignment_id)
    .bind(student_ids)
    .fetch_one(pool)
    .await?;

    let ungraded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint
         FROM submissions
         WHERE course_id = $1
           AND assignment_id = $2
           AND user_id = ANY($3)
           AND workflow_state <> 'deleted'
           AND (excused IS NULL OR excused = FALSE)
           AND submission_type IS NOT NULL
           AND (
             workflow_state = 'pending_review'
             OR (
               workflow_state IN ('submitted', 'graded')
               AND (score IS NULL OR grade_matches_current_submission = FALSE)
             )
           )",
    )
    .bind(course_id)
    .bind(assignment_id)
    .bind(student_ids)
    .fetch_one(pool)
    .await?;

    Ok((graded, ungraded))
}

pub async fn group_category_group_count(
    pool: &PgPool,
    group_category_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*)::bigint
         FROM groups
         WHERE group_category_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(group_category_id)
    .fetch_one(pool)
    .await
}

pub async fn user_exists_in_course_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(id.is_some())
}

pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    let id: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    Ok(id.is_some())
}

// ---------------------------------------------------------------------------
// UserPreferenceValue (unread_submission_annotations / unread_rubric_comments)
// ---------------------------------------------------------------------------

pub async fn user_preference_truthy(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key_id: i64,
) -> Result<bool, sqlx::Error> {
    let sub_key_str = sub_key_id.to_string();
    let val: Option<String> = sqlx::query_scalar(
        "SELECT value FROM user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key = $3
         LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .bind(&sub_key_str)
    .fetch_optional(pool)
    .await?;
    let Some(raw) = val else {
        return Ok(false);
    };
    let trimmed = raw.trim();
    // Rails YAML serialized boolean `--- true\n` (or `--- false\n` / `---\n`).
    Ok(!trimmed.is_empty()
        && trimmed != "---"
        && trimmed != "--- false"
        && trimmed != "---\nfalse"
        && trimmed != "false"
        && trimmed != "--- ~"
        && trimmed != "--- null")
}

pub async fn delete_user_preference(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key_id: i64,
) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let sub_key_str = sub_key_id.to_string();
    let res = sqlx::query(
        "DELETE FROM user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key = $3",
    )
    .bind(scope.stored(user_id)?)
    .bind(key)
    .bind(&sub_key_str)
    .execute(&mut *scope.tx)
    .await?;
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

// ---------------------------------------------------------------------------
// Read-state writes (content_participations, viewed_submission_comments, stream_item_instances)
// ---------------------------------------------------------------------------

// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn find_or_create_submission_minimal(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = submission_id_for_assignment_and_user(pool, assignment_id, user_id).await? {
        return Ok(id);
    }
    let id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO submissions
            (assignment_id, user_id, course_id, root_account_id, workflow_state,
             grade_matches_current_submission, created_at, updated_at, lti_id)
         VALUES ($1, $2, $3, $4, 'unsubmitted', TRUE, $5, $5, gen_random_uuid()::text)
         ON CONFLICT (assignment_id, user_id) DO UPDATE SET updated_at = submissions.updated_at
         RETURNING id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
    Ok(id)
}

pub async fn course_submissions_by_ids(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<(i64, i64, i64, i64)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    // (id, user_id, assignment_id, root_account_id)
    sqlx::query_as(
        "SELECT id, user_id, assignment_id, root_account_id
         FROM submissions
         WHERE course_id = $1 AND id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn mark_visible_comments_viewed(
    pool: &PgPool,
    submission_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let comment_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM submission_comments
         WHERE submission_id = $1
           AND draft = FALSE
           AND (hidden IS NULL OR hidden = FALSE)
           AND provisional_grade_id IS NULL",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await?;
    if comment_ids.is_empty() {
        return Ok(());
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query(
        "INSERT INTO viewed_submission_comments (user_id, submission_comment_id, viewed_at)
         SELECT $1, unnest($2::bigint[]), $3
         ON CONFLICT DO NOTHING",
    )
    .bind(scope.stored(user_id)?)
    .bind(&comment_ids)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    Ok(())
}

/// Implements `ContentParticipation.participate(content:, user:, workflow_state:, content_item:)`
/// and updates `content_participation_counts`.
#[allow(clippy::too_many_arguments)]
pub async fn participate_submission(
    pool: &PgPool,
    submission_id: i64,
    course_id: i64,
    user_id: i64,
    root_account_id: i64,
    content_item: &str,
    workflow_state: &str,
    content_posted: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    participate_submission_counted(
        pool, submission_id, course_id, user_id, root_account_id, content_item, workflow_state, content_posted, None, now,
    )
    .await?;
    // `change_item_read_state`: the stream item follows the new read state
    crate::submission_callbacks::sync_stream_read_state(pool, submission_id).await
}

/// [`participate_submission`] with the unread count a new count row starts
/// from, when the caller counted it before its own writes (`None`: count now).
#[allow(clippy::too_many_arguments)]
// write-safety: moves the participation to the asked state; Rails' rerun finds it there and changes nothing
pub async fn participate_submission_counted(
    pool: &PgPool,
    submission_id: i64,
    course_id: i64,
    user_id: i64,
    root_account_id: i64,
    content_item: &str,
    workflow_state: &str,
    content_posted: bool,
    unread_before: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let existing = content_participations_for_submissions(pool, &[submission_id], user_id).await?;
    let mut offset: i32 = 0;
    let mut changed = false;

    if existing.is_empty() {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "INSERT INTO content_participations
                (content_type, content_id, user_id, workflow_state, root_account_id,
                 content_item, created_at, updated_at)
             VALUES ('Submission', $1, $2, $3, $4, $5, $6, $6)",
        )
        .bind(scope.stored(submission_id)?)
        .bind(scope.stored(user_id)?)
        .bind(workflow_state)
        .bind(scope.stored(root_account_id)?)
        .bind(content_item)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        offset = if workflow_state == "unread" { 1 } else { 0 };
        changed = true;
    } else if let Some(found) = existing.iter().find(|p| p.content_item == content_item) {
        if content_posted && found.workflow_state != workflow_state {
            let others_all_read = existing
                .iter()
                .filter(|p| p.id != found.id)
                .all(|p| p.workflow_state == "read");
            offset = if others_all_read {
                if workflow_state == "unread" { 1 } else { -1 }
            } else {
                0
            };
            { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
                "UPDATE content_participations
                 SET workflow_state = $1, updated_at = $2
                 WHERE id = $3",
            )
            .bind(workflow_state)
            .bind(now)
            .bind(scope.stored(found.id)?)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
            changed = true;
        }
    } else {
        let all_read = existing.iter().all(|p| p.workflow_state == "read");
        offset = if all_read && workflow_state == "unread" { 1 } else { 0 };
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "INSERT INTO content_participations
                (content_type, content_id, user_id, workflow_state, root_account_id,
                 content_item, created_at, updated_at)
             VALUES ('Submission', $1, $2, $3, $4, $5, $6, $6)",
        )
        .bind(scope.stored(submission_id)?)
        .bind(scope.stored(user_id)?)
        .bind(workflow_state)
        .bind(scope.stored(root_account_id)?)
        .bind(content_item)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        changed = true;
    }

    if changed {
        let effective_offset = if content_posted { offset } else { 0 };
        update_participation_count(pool, course_id, user_id, root_account_id, effective_offset, unread_before, now)
            .await?;
    }
    Ok(())
}

async fn update_participation_count(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    root_account_id: i64,
    offset: i32,
    unread_before: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let existing: Option<(i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, unread_count
         FROM content_participation_counts
         WHERE context_type = 'Course'
           AND context_id = $1
           AND user_id = $2
           AND content_type = 'Submission'
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    if let Some((id, current)) = existing {
        let next = (current.unwrap_or(0) + offset).max(0);
        if Some(next) != current {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
                "UPDATE content_participation_counts
                 SET unread_count = $1, updated_at = $2
                 WHERE id = $3",
            )
            .bind(next)
            .bind(now)
            .bind(scope.stored(id)?)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
    } else {
        let unread = match unread_before {
            Some(n) => n,
            None => compute_unread_submission_count(pool, course_id, user_id).await?,
        };
        let next = unread.max(0);
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
            "INSERT INTO content_participation_counts
                (content_type, context_type, context_id, user_id, unread_count,
                 root_account_id, created_at, updated_at)
             VALUES ('Submission', 'Course', $1, $2, $3, $4, $5, $5)
             ON CONFLICT DO NOTHING",
        )
        .bind(scope.stored(course_id)?)
        .bind(scope.stored(user_id)?)
        .bind(next)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    Ok(())
}

pub async fn compute_unread_submission_count(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<i32, sqlx::Error> {
    // Only students get unread submission counts (`Course#user_is_student?`).
    let is_student: Option<i64> = sqlx::query_scalar(
        "SELECT e.id FROM enrollments e
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2
           AND e.type = 'StudentEnrollment'
           AND COALESCE(es.state, e.workflow_state) = 'active'
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    if is_student.is_none() {
        return Ok(0);
    }

    let potential: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT s.id
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         INNER JOIN post_policies pp ON pp.assignment_id = a.id
         WHERE s.user_id = $1
           AND s.workflow_state <> 'deleted'
           AND a.context_type = 'Course'
           AND a.context_id = $2
           AND a.workflow_state NOT IN ('deleted', 'unpublished')
           AND COALESCE(a.submission_types, '') <> 'not_graded'
           AND (s.posted_at IS NOT NULL OR pp.post_manually = FALSE)
           AND (
             (s.workflow_state = 'graded' AND s.score IS NOT NULL)
             OR EXISTS (
               SELECT 1 FROM submission_comments sc
               WHERE sc.submission_id = s.id
                 AND (sc.hidden IS NULL OR sc.hidden = FALSE)
                 AND sc.draft = FALSE
                 AND sc.provisional_grade_id IS NULL
                 AND sc.author_id <> $1
             )
             OR EXISTS (
               SELECT 1 FROM rubric_assessments ra
               WHERE ra.artifact_type = 'Submission'
                 AND ra.artifact_id = s.id
                 AND ra.data IS NOT NULL
             )
           )",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    if potential.is_empty() {
        return Ok(0);
    }

    let already_read: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM (
           SELECT content_id
           FROM content_participations
           WHERE content_type = 'Submission'
             AND content_id = ANY($1)
             AND user_id = $2
           GROUP BY content_id
           HAVING SUM(CASE workflow_state WHEN 'unread' THEN 1 ELSE 0 END) = 0
         ) t",
    )
    .bind(&potential)
    .bind(user_id)
    .fetch_one(pool)
    .await?;

    Ok((potential.len() as i64 - already_read).max(0) as i32)
}

pub async fn update_stream_item_instances_read_state(
    pool: &PgPool,
    submission_id: i64,
    user_id: i64,
    new_state: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let target_state = if new_state == "read" { "read" } else { "unread" };
    sqlx::query(
        "UPDATE stream_item_instances sii
         SET workflow_state = $1
         FROM stream_items si
         WHERE sii.stream_item_id = si.id
           AND si.asset_type = 'Submission'
           AND si.asset_id = $2
           AND sii.user_id = $3
           AND sii.workflow_state <> $1",
    )
    .bind(target_state)
    .bind(scope.stored(submission_id)?)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Submission comment writes (`submission_comments_api` & `submission_comments`)
// ---------------------------------------------------------------------------

pub async fn update_submission_comment(
    pool: &PgPool,
    id: i64,
    comment: Option<&str>,
    draft: Option<bool>,
    set_edited_at: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    update_submission_comment_with_author(pool, id, comment, draft, set_edited_at, now, None).await
}

/// SubmissionComment#infer_details fills an absent name during the same save.
pub async fn update_submission_comment_with_author(
    pool: &PgPool,
    id: i64,
    comment: Option<&str>,
    draft: Option<bool>,
    set_edited_at: bool,
    now: NaiveDateTime,
    author_name: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE submission_comments
         SET comment = COALESCE($2, comment),
             author_name = COALESCE(author_name, $6),
             draft = COALESCE($3, draft),
             edited_at = CASE WHEN $4 THEN $5 ELSE edited_at END,
             updated_at = $5
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(comment)
    .bind(draft)
    .bind(set_edited_at)
    .bind(now)
    .bind(author_name)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn delete_submission_comment(
    pool: &PgPool,
    id: i64,
    submission_id: Option<i64>,
    hidden: bool,
    provisional_grade_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("DELETE FROM viewed_submission_comments WHERE submission_comment_id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("DELETE FROM submission_comments WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    let Some(sub_id) = submission_id else { return Ok(()) };
    // after_destroy `clear_stream_items` regenerates from the submission
    // before after_commit `update_submission` recounts its comments
    crate::submission_callbacks::regenerate_stream_item(pool, sub_id, now).await?;
    if !hidden && provisional_grade_id.is_none() {
        let mut scope = crate::shards::WriteScope::for_parent(pool, sub_id).await?;
        sqlx::query(
            "UPDATE submissions
             SET submission_comments_count = (
               SELECT COUNT(*)::int FROM submission_comments
               WHERE submission_id = $1
                 AND draft = FALSE
                 AND hidden = FALSE
                 AND provisional_grade_id IS NULL
             )
             WHERE id = $1",
        )
        .bind(scope.stored(sub_id)?)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
    }
    Ok(())
}

pub async fn submission_has_unread_comments(
    pool: &PgPool,
    submission_id: i64,
    owner_user_id: i64,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT sc.id
         FROM submission_comments sc
         LEFT JOIN viewed_submission_comments vsc ON vsc.submission_comment_id = sc.id
         WHERE sc.submission_id = $1
           AND sc.draft = FALSE
           AND (sc.hidden IS NULL OR sc.hidden = FALSE)
           AND sc.provisional_grade_id IS NULL
           AND sc.author_id <> $2
           AND vsc.id IS NULL
         LIMIT 1",
    )
    .bind(submission_id)
    .bind(owner_user_id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

// ---------------------------------------------------------------------------
// Peer review / AssessmentRequest writes
// ---------------------------------------------------------------------------

pub async fn delete_assessment_request(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "DELETE FROM ignores WHERE asset_type = 'AssessmentRequest' AND asset_id = $1",
    )
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM assessment_requests WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    // `send_to_streams`' destroy: the item and its instances on its own shard
    sqlx::query(
        "DELETE FROM stream_item_instances WHERE stream_item_id IN ( \
           SELECT id FROM stream_items WHERE asset_type = 'AssessmentRequest' AND asset_id = $1)",
    )
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM stream_items WHERE asset_type = 'AssessmentRequest' AND asset_id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Checks if any `notifications` row exists for peer review reminders so we know
/// whether `send_reminder!` would broadcast.
pub async fn peer_review_notification_exists(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.notifications
         WHERE name IN ('Peer Review Invitation', 'Rubric Assessment Submission Reminder')
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

// ---------------------------------------------------------------------------
// User submissions folder (`User#submissions_folder(course)`)
// ---------------------------------------------------------------------------

/// Finds or creates `<user root folder>/Submissions/<course.name>` matching
/// `User#submissions_folder(for_course)`.
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_user_submissions_folder(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
    course_name: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    // 1. User's root folder (parent_folder_id IS NULL).
    let root_folder_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM folders
         WHERE context_type = 'User' AND context_id = $1
           AND parent_folder_id IS NULL
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    let root_id = match root_folder_id {
        Some(id) => id,
        None => {
            // Create the default "my files" root folder just like Folder.root_folders(user).
            { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO folders
                    (name, full_name, context_type, context_id, root_account_id, workflow_state, created_at, updated_at)
                 VALUES ('my files', 'my files', 'User', $1, $2, 'visible', $3, $3)
                 RETURNING id",
            )
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(root_account_id)?)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
        }
    };

    // 2. "Submissions" folder with submission_context_code = 'root'.
    let sub_root_id: i64 = match sqlx::query_scalar(
        "SELECT id FROM folders
         WHERE context_type = 'User' AND context_id = $1
           AND parent_folder_id = $2
           AND submission_context_code = 'root'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(user_id)
    .bind(root_id)
    .fetch_optional(pool)
    .await?
    {
        Some(id) => id,
        None => {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO folders
                    (name, full_name, context_type, context_id, parent_folder_id, root_account_id,
                     submission_context_code, workflow_state, created_at, updated_at)
                 VALUES ('Submissions', 'my files/Submissions', 'User', $1, $2, $3, 'root', 'visible', $4, $4)
                 RETURNING id",
            )
            .bind(scope.stored(user_id)?)
            .bind(root_id)
            .bind(scope.stored(root_account_id)?)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
        }
    };

    // 3. Course submissions subfolder with submission_context_code = 'course_<id>'.
    let code = format!("course_{course_id}");
    let course_folder_id: i64 = match sqlx::query_scalar(
        "SELECT id FROM folders
         WHERE context_type = 'User' AND context_id = $1
           AND parent_folder_id = $2
           AND submission_context_code = $3
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(user_id)
    .bind(sub_root_id)
    .bind(&code)
    .fetch_optional(pool)
    .await?
    {
        Some(id) => id,
        None => {
            let full_name = format!("my files/Submissions/{course_name}");
            { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO folders
                    (name, full_name, context_type, context_id, parent_folder_id, root_account_id,
                     submission_context_code, workflow_state, created_at, updated_at)
                 VALUES ($1, $2, 'User', $3, $4, $5, $6, 'visible', $7, $7)
                 RETURNING id",
            )
            .bind(course_name)
            .bind(&full_name)
            .bind(scope.stored(user_id)?)
            .bind(sub_root_id)
            .bind(scope.stored(root_account_id)?)
            .bind(&code)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r }
        }
    };

    Ok(Some(course_folder_id))
}

// ---------------------------------------------------------------------------
// YAML parsers for RubricAssessment#data and Submission Version#yaml
// ---------------------------------------------------------------------------

use canvas_core::yaml::{self, Value as Yaml};
use chrono::{NaiveDate, NaiveTime, TimeDelta};

use crate::serializer_assignment_rows::{SimpleVal, Submission};

#[derive(Clone, Debug)]
pub struct RubricAssessmentCriterion {
    pub raw_pairs: Vec<(String, SimpleVal)>,
    pub criterion_id: Option<String>,
    pub rating_id: Option<String>,
    pub comments: Option<String>,
    pub has_comments: bool,
    pub points: Option<f64>,
    pub has_points: bool,
}

fn yaml_key(v: &Yaml) -> Option<&str> {
    match v {
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.as_str()),
        _ => None,
    }
}

fn yaml_pairs(v: &Yaml) -> Option<&[(Yaml, Yaml)]> {
    match v {
        Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => Some(p.as_slice()),
        _ => None,
    }
}

fn yaml_to_simple(v: &Yaml) -> Result<SimpleVal, String> {
    match v {
        Yaml::Nil => Ok(SimpleVal::Null),
        Yaml::Bool(b) => Ok(SimpleVal::Bool(*b)),
        Yaml::Int(n) => Ok(SimpleVal::Int(*n)),
        Yaml::BigInt(n) => n.as_f64().map(SimpleVal::Float).ok_or_else(|| "integer out of range".into()),
        Yaml::Float(f) => Ok(SimpleVal::Float(*f)),
        Yaml::Str(s) | Yaml::Symbol(s) => Ok(SimpleVal::Str(s.clone())),
        Yaml::BigDecimal(raw) => {
            // Ruby BigDecimal dump: "<prec>:<num>" e.g. "9:0.5e1" or "18:0.125e2"
            let num_part = raw.split_once(':').map_or(raw.as_str(), |(_, n)| n);
            if let Ok(f) = num_part.parse::<f64>() {
                Ok(SimpleVal::Float(f))
            } else {
                Ok(SimpleVal::Str(raw.clone()))
            }
        }
        Yaml::Time(t) | Yaml::DateTime(t) => {
            if let Some(ndt) = yaml_time_to_naive_utc(t) {
                Ok(SimpleVal::Str(ndt.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
            } else {
                Err("invalid yaml time".into())
            }
        }
        Yaml::Date(d) => Ok(SimpleVal::Str(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))),
        Yaml::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(yaml_to_simple(item)?);
            }
            Ok(SimpleVal::Array(out))
        }
        Yaml::Hash(pairs) | Yaml::HashWithIndifferentAccess(pairs) => {
            let mut out = Vec::with_capacity(pairs.len());
            for (k, val) in pairs {
                let Some(ks) = yaml_key(k) else {
                    return Err("non-string yaml map key".into());
                };
                out.push((ks.to_string(), yaml_to_simple(val)?));
            }
            Ok(SimpleVal::Map(out))
        }
        Yaml::Binary(_) | Yaml::Object { .. } => Err("unsupported yaml value".into()),
    }
}

fn yaml_time_to_naive_utc(t: &yaml::Time) -> Option<NaiveDateTime> {
    let d = NaiveDate::from_ymd_opt(t.year, t.month as u32, t.day as u32)?;
    let tm = NaiveTime::from_hms_nano_opt(t.hour as u32, t.min as u32, t.sec as u32, t.nsec)?;
    let mut ndt = NaiveDateTime::new(d, tm);
    if !t.utc && t.utc_offset != 0 {
        ndt -= TimeDelta::seconds(t.utc_offset as i64);
    }
    Some(ndt)
}

fn yaml_opt_str(v: &Yaml) -> Option<String> {
    match v {
        Yaml::Nil => None,
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.clone()),
        Yaml::Int(n) => Some(n.to_string()),
        Yaml::BigInt(n) => Some(n.to_string()),
        Yaml::Float(f) => Some(f.to_string()),
        _ => None,
    }
}

fn yaml_opt_f64(v: &Yaml) -> Option<f64> {
    match v {
        Yaml::Nil => None,
        Yaml::Int(n) => Some(*n as f64),
        Yaml::Float(f) => Some(*f),
        Yaml::Str(s) => s.parse::<f64>().ok(),
        Yaml::BigDecimal(raw) => raw.split_once(':').map_or(raw.as_str(), |(_, n)| n).parse::<f64>().ok(),
        _ => None,
    }
}

fn yaml_opt_i64(v: &Yaml) -> Option<i64> {
    match v {
        Yaml::Nil => None,
        Yaml::Int(n) => Some(*n),
        Yaml::Str(s) => s.parse::<i64>().ok(),
        _ => None,
    }
}

fn yaml_opt_i32(v: &Yaml) -> Option<i32> {
    yaml_opt_i64(v).and_then(|n| i32::try_from(n).ok())
}

fn yaml_opt_bool(v: &Yaml) -> Option<bool> {
    match v {
        Yaml::Nil => None,
        Yaml::Bool(b) => Some(*b),
        _ => None,
    }
}

fn yaml_opt_datetime(v: &Yaml) -> Option<NaiveDateTime> {
    match v {
        Yaml::Nil => None,
        Yaml::Time(t) | Yaml::DateTime(t) => yaml_time_to_naive_utc(t),
        Yaml::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => ivars
            .iter()
            .find(|(k, _)| yaml_key(k) == Some("utc"))
            .and_then(|(_, val)| yaml_opt_datetime(val)),
        Yaml::Str(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.naive_utc())
            .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f UTC").ok())
            .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").ok())
            .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok()),
        _ => None,
    }
}

/// Parses `rubric_assessments.data` YAML array for `indexed_rubric_assessment_json`
/// and `full_rubric_assessment_json_for_submissions`.
pub fn parse_rubric_assessment_data(
    raw: Option<&str>,
) -> Result<Vec<RubricAssessmentCriterion>, String> {
    let Some(raw) = raw else {
        return Ok(vec![]);
    };
    if raw.trim().is_empty() {
        return Ok(vec![]);
    }
    let cleaned = raw.replace(": !str ", ": ");
    let val = yaml::decode(&cleaned).map_err(|e| e.to_string())?;
    let Yaml::Array(rows) = val else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let Some(pairs) = yaml_pairs(row) else {
            return Err("rubric assessment datum is not a hash".into());
        };
        let mut raw_pairs = Vec::with_capacity(pairs.len());
        let mut criterion_id = None;
        let mut rating_id = None;
        let mut comments = None;
        let mut has_comments = false;
        let mut points = None;
        let mut has_points = false;
        for (k, v) in pairs {
            let Some(ks) = yaml_key(k) else {
                return Err("rubric assessment datum has non-string key".into());
            };
            raw_pairs.push((ks.to_string(), yaml_to_simple(v)?));
            match ks {
                "criterion_id" => criterion_id = yaml_opt_str(v),
                "id" => rating_id = yaml_opt_str(v),
                "comments" => {
                    has_comments = true;
                    comments = yaml_opt_str(v);
                }
                "points" => {
                    has_points = true;
                    points = yaml_opt_f64(v);
                }
                _ => {}
            }
        }
        out.push(RubricAssessmentCriterion {
            raw_pairs,
            criterion_id,
            rating_id,
            comments,
            has_comments,
            points,
            has_points,
        });
    }
    Ok(out)
}

/// Decodes a `versions.yaml` snapshot for a `Submission` into a `Submission` row struct
/// suitable for `submission_attempt_json`.
pub fn parse_submission_version_yaml(
    base: &Submission,
    raw_yaml: &str,
) -> Result<Submission, String> {
    let val = yaml::decode(raw_yaml).map_err(|e| e.to_string())?;
    let Some(pairs) = yaml_pairs(&val) else {
        return Err("submission version yaml is not a hash".into());
    };
    let mut s = base.clone();
    // Reset optional/mutable attributes before applying version attributes,
    // matching `Version#model` (`Submission.new` + attributes from YAML).
    s.url = None;
    s.score = None;
    s.grade = None;
    s.excused = None;
    s.attempt = None;
    s.submission_type = None;
    s.submitted_at = None;
    s.body = None;
    s.graded_at = None;
    s.grade_matches_current_submission = None;
    s.grader_id = None;
    s.late_policy_status = None;
    s.points_deducted = None;
    s.grading_period_id = None;
    // `cached_due_date` stays the current row's: Submission's `on_load` copies it.
    s.extra_attempts = None;
    s.posted_at = None;
    s.redo_request = false;
    s.sticker = None;
    s.custom_grade_status_id = None;
    s.seconds_late_override = None;
    s.group_id = None;
    s.media_comment_id = None;
    s.media_comment_type = None;
    s.attachment_id = None;
    s.attachment_ids = None;
    s.turnitin_data = None;
    s.proxy_submitter_id = None;
    s.student_entered_score = None;
    s.posted_comments_at = None;

    for (k, v) in pairs {
        let Some(ks) = yaml_key(k) else { continue };
        match ks {
            "id" => if let Some(n) = yaml_opt_i64(v) { s.id = n; },
            "user_id" => if let Some(n) = yaml_opt_i64(v) { s.user_id = n; },
            "assignment_id" => if let Some(n) = yaml_opt_i64(v) { s.assignment_id = n; },
            "course_id" => if let Some(n) = yaml_opt_i64(v) { s.course_id = n; },
            "url" => s.url = yaml_opt_str(v),
            "score" => s.score = yaml_opt_f64(v),
            "grade" => s.grade = yaml_opt_str(v),
            "excused" => s.excused = yaml_opt_bool(v),
            "attempt" => s.attempt = yaml_opt_i32(v),
            "submission_type" => s.submission_type = yaml_opt_str(v),
            "submitted_at" => s.submitted_at = yaml_opt_datetime(v),
            "body" => s.body = yaml_opt_str(v),
            "graded_at" => s.graded_at = yaml_opt_datetime(v),
            "grade_matches_current_submission" => s.grade_matches_current_submission = yaml_opt_bool(v),
            "grader_id" => s.grader_id = yaml_opt_i64(v),
            "workflow_state" => if let Some(ws) = yaml_opt_str(v) { s.workflow_state = ws; },
            "late_policy_status" => s.late_policy_status = yaml_opt_str(v),
            "points_deducted" => s.points_deducted = yaml_opt_f64(v),
            "grading_period_id" => s.grading_period_id = yaml_opt_i64(v),
            "cached_due_date" => {}
            "extra_attempts" => s.extra_attempts = yaml_opt_i32(v),
            "posted_at" => s.posted_at = yaml_opt_datetime(v),
            "redo_request" => s.redo_request = yaml_opt_bool(v).unwrap_or(false),
            "sticker" => s.sticker = yaml_opt_str(v),
            "custom_grade_status_id" => s.custom_grade_status_id = yaml_opt_i64(v),
            "seconds_late_override" => s.seconds_late_override = yaml_opt_i64(v),
            "cached_quiz_lti" => s.cached_quiz_lti = yaml_opt_bool(v).unwrap_or(false),
            "anonymous_id" => s.anonymous_id = yaml_opt_str(v),
            "group_id" => s.group_id = yaml_opt_i64(v),
            "media_comment_id" => s.media_comment_id = yaml_opt_str(v),
            "media_comment_type" => s.media_comment_type = yaml_opt_str(v),
            "attachment_id" => s.attachment_id = yaml_opt_i64(v),
            "attachment_ids" => s.attachment_ids = yaml_opt_str(v),
            "quiz_submission_id" => s.quiz_submission_id = yaml_opt_i64(v),
            "turnitin_data" => s.turnitin_data = yaml_opt_str(v),
            "proxy_submitter_id" => s.proxy_submitter_id = yaml_opt_i64(v),
            "student_entered_score" => s.student_entered_score = yaml_opt_f64(v),
            "posted_comments_at" => s.posted_comments_at = yaml_opt_datetime(v),
            _ => {}
        }
    }
    Ok(s)
}

pub async fn course_name(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|opt| opt.flatten())
}

/// Look up active assignments (and optionally checkpoint sub-assignments) in `course_id`
/// matching `ids`, returning `(id, workflow_state)` pairs.
pub async fn find_assignments_for_bulk_update(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
    include_checkpoints: bool,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    if include_checkpoints {
        sqlx::query_as(
            "SELECT id, workflow_state FROM assignments \
             WHERE id = ANY($1) AND workflow_state <> 'deleted' \
               AND ( \
                 (context_id = $2 AND context_type = 'Course' AND type = 'Assignment') \
                 OR (type = 'SubAssignment' AND parent_assignment_id IN ( \
                   SELECT id FROM assignments \
                   WHERE context_id = $2 AND context_type = 'Course' \
                     AND type = 'Assignment' AND workflow_state <> 'deleted' \
                 )) \
               )",
        )
        .bind(ids)
        .bind(course_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, workflow_state FROM assignments \
             WHERE id = ANY($1) AND context_id = $2 AND context_type = 'Course' \
               AND type = 'Assignment' AND workflow_state <> 'deleted'",
        )
        .bind(ids)
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

/// Set a boolean `user_preference_values` row (matching `User#set_preference(key, sub_key, true)`).
pub async fn set_user_preference_bool(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let sub_key_str = sub_key.to_string();
    sqlx::query(
        "INSERT INTO user_preference_values (user_id, key, sub_key, value) \
         VALUES ($1, $2, $3, '--- true\n') \
         ON CONFLICT (user_id, key, sub_key) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(scope.stored(user_id)?)
    .bind(key)
    .bind(&sub_key_str)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Find an active (non-deleted) user's `(id, name)`.
pub async fn find_active_user_name(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM users \
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Find an active (non-deleted) user's `short_name` (matching `SubmissionComment#infer_details`).
pub async fn find_active_user_short_name(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(NULLIF(short_name, ''), NULLIF(name, ''), 'Someone') \
         FROM users WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Find a notification row ID by exact `name`.
pub async fn notification_id_by_name(
    pool: &PgPool,
    name: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.notifications WHERE name = $1 LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// Accepted member user IDs for a group.
pub async fn group_member_user_ids(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM group_memberships \
         WHERE group_id = $1 AND workflow_state = 'accepted'",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

/// Look up `(id, user_id)` of active submissions for `(assignment_id, user_ids)`.
pub async fn submissions_for_assignment_users(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, user_id FROM submissions \
         WHERE assignment_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Submission lookup for `redo_submission`: returns `(id, cached_due_date, group_id, posted_at)`.
#[derive(Clone, Debug, FromRow)]
pub struct SubmissionBasicRow {
    pub id: i64,
    pub user_id: i64,
    pub cached_due_date: Option<NaiveDateTime>,
    pub group_id: Option<i64>,
    pub posted_at: Option<NaiveDateTime>,
    pub turnitin_data: Option<String>,
}

pub async fn find_submission_basic(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<SubmissionBasicRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, cached_due_date, group_id, posted_at, turnitin_data \
         FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Set `submissions.redo_request = true` (`SubmissionsBaseController#redo_submission`).
pub async fn set_submission_redo_request(
    pool: &PgPool,
    submission_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query("UPDATE submissions SET redo_request = true, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(submission_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Active assignment's `final_grader_id`, `workflow_state`, `turnitin_enabled`.
#[derive(Clone, Debug, FromRow)]
pub struct AssignmentActionMeta {
    pub id: i64,
    pub workflow_state: String,
    pub final_grader_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub turnitin_enabled: Option<bool>,
}

pub async fn find_assignment_action_meta(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<AssignmentActionMeta>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, final_grader_id, root_account_id, turnitin_enabled \
         FROM assignments \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' \
           AND type = 'Assignment' AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Course broadcast metadata (`name`, `account_id`, `root_account_id`).
#[derive(Clone, Debug, FromRow)]
pub struct CourseBroadcastMeta {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
}

pub async fn course_broadcast_meta(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<CourseBroadcastMeta>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Find an active submission by `(assignment_id, anonymous_id)`.
pub async fn find_submission_by_anonymous_id(
    pool: &PgPool,
    assignment_id: i64,
    anonymous_id: &str,
) -> Result<Option<SubmissionBasicRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, cached_due_date, group_id, posted_at, turnitin_data \
         FROM submissions \
         WHERE assignment_id = $1 AND anonymous_id = $2 AND workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(anonymous_id)
    .fetch_optional(pool)
    .await
}

/// Whether any rows exist in `public.notifications` (for broadcast guards).
pub async fn any_notifications_exist(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) =
        sqlx::query_as("SELECT EXISTS(SELECT 1 FROM public.notifications LIMIT 1)")
            .fetch_one(pool)
            .await?;
    Ok(exists)
}

/// Insert a new plain-text `submission_comments` row and touch `submissions.updated_at`.
#[allow(clippy::too_many_arguments)]
pub async fn insert_submission_comment(
    pool: &PgPool,
    submission_id: i64,
    course_id: i64,
    root_account_id: i64,
    author_id: i64,
    author_name: Option<&str>,
    comment: &str,
    hidden: bool,
    anonymous: bool,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    // `infer_details`: `anonymous` from the assignment's anonymous peer
    // reviews, `cached_attachments` as the YAML of no attachments.
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO submission_comments ( \
           submission_id, context_id, context_type, root_account_id, \
           author_id, author_name, comment, hidden, draft, \
           created_at, updated_at, anonymous, attachment_ids, cached_attachments \
         ) VALUES ($1, $2, 'Course', $3, $4, $5, $6, $7, false, $8, $8, $9, '', E'--- []\\n') \
         RETURNING id",
    )
    .bind(scope.stored(submission_id)?)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(author_id)?)
    .bind(author_name)
    .bind(comment)
    .bind(hidden)
    .bind(now)
    .bind(anonymous)
    .fetch_one(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(submission_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;

    let __res = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `submission_comments.attempt`, which `Submission#add_comment` copies from
/// a submitted submission.
pub async fn set_submission_comment_attempt(
    pool: &PgPool,
    comment_id: i64,
    attempt: Option<i32>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, comment_id).await?;
    sqlx::query("UPDATE submission_comments SET attempt = $2 WHERE id = $1")
        .bind(scope.stored(comment_id)?)
        .bind(attempt)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `submission[draft_comment]`: the comment stays a draft.
pub async fn set_submission_comment_draft(pool: &PgPool, comment_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, comment_id).await?;
    sqlx::query("UPDATE submission_comments SET draft = true WHERE id = $1")
        .bind(scope.stored(comment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `SubmissionComment#update_submission` (after_commit, skipped for hidden
/// or provisional comments): recount published, visible, final comments.
pub async fn refresh_submission_comments_count(pool: &PgPool, submission_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query(
        "UPDATE submissions SET submission_comments_count = ( \
           SELECT COUNT(*) FROM submission_comments \
           WHERE submission_id = $1 AND draft = false AND hidden = false \
             AND provisional_grade_id IS NULL) \
         WHERE id = $1",
    )
    .bind(scope.stored(submission_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Update `submissions.sticker` and `updated_at`.
pub async fn update_submission_sticker(
    pool: &PgPool,
    submission_id: i64,
    sticker: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, submission_id).await?;
    sqlx::query("UPDATE submissions SET sticker = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(submission_id)?)
        .bind(sticker)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Set `progresses.completion = 0` inside an open transaction.
pub async fn set_progress_completion_zero(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    progress_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET completion = 0 WHERE id = $1")
        .bind(progress_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Active rubric association id for an assignment (`assignment.active_rubric_association?`).
pub async fn active_rubric_association_id_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM rubric_associations
         WHERE association_id = $1
           AND association_type = 'Assignment'
           AND workflow_state = 'active'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// Active `PeerReviewSubAssignment` id linked to a parent assignment.
pub async fn peer_review_sub_assignment_id(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments
         WHERE parent_assignment_id = $1
           AND type = 'PeerReviewSubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(parent_assignment_id)
    .fetch_optional(pool)
    .await
}

/// Mirrors `Submission#assign_assessor` DB mutations: finds or creates an
/// `assessment_requests` row, updates `updated_at`, and touches reviewer submission on create.
/// Returns `(row, was_newly_created)`.
#[allow(clippy::too_many_arguments)]
pub async fn assign_peer_review_request(
    pool: &PgPool,
    reviewee_submission_id: i64,
    reviewee_user_id: i64,
    reviewer_submission_id: i64,
    reviewer_user_id: i64,
    rubric_association_id: Option<i64>,
    peer_review_sub_assignment_id: Option<i64>,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<(AssessmentRequestRow, bool), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, reviewee_submission_id).await?;
    let local_reviewee_sub = scope.stored(reviewee_submission_id)?;
    let local_reviewee_user = scope.stored(reviewee_user_id)?;
    let local_reviewer_sub = scope.stored(reviewer_submission_id)?;
    let local_reviewer_user = scope.stored(reviewer_user_id)?;
    let local_rubric_assoc = scope.stored_opt(rubric_association_id)?;
    let local_pr_sub = scope.stored_opt(peer_review_sub_assignment_id)?;

    let map_row = |mut ar: AssessmentRequestRow, s: &crate::shards::WriteScope| -> Result<AssessmentRequestRow, sqlx::Error> {
        ar.id = s.returned(ar.id)?;
        ar.rubric_assessment_id = s.returned_opt(ar.rubric_assessment_id)?;
        ar.user_id = s.returned(ar.user_id)?;
        ar.asset_id = s.returned(ar.asset_id)?;
        ar.assessor_asset_id = s.returned(ar.assessor_asset_id)?;
        ar.rubric_association_id = s.returned_opt(ar.rubric_association_id)?;
        ar.assessor_id = s.returned(ar.assessor_id)?;
        ar.peer_review_sub_assignment_id = s.returned_opt(ar.peer_review_sub_assignment_id)?;
        Ok(ar)
    };

    let existing: Option<AssessmentRequestRow> = sqlx::query_as(
        "SELECT id, rubric_assessment_id, user_id, asset_id, asset_type,
                assessor_asset_id, assessor_asset_type, workflow_state,
                created_at, updated_at, uuid, rubric_association_id,
                assessor_id, peer_review_sub_assignment_id
         FROM assessment_requests
         WHERE asset_id = $1 AND asset_type = 'Submission'
           AND assessor_asset_id = $2 AND assessor_asset_type = 'Submission'
           AND assessor_id = $3
           AND rubric_association_id IS NOT DISTINCT FROM $4
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(local_reviewee_sub)
    .bind(local_reviewer_sub)
    .bind(local_reviewer_user)
    .bind(local_rubric_assoc)
    .fetch_optional(&mut *scope.tx)
    .await?;

    if let Some(mut ar) = existing {
        sqlx::query(
            "UPDATE assessment_requests
             SET user_id = $2, updated_at = $3
             WHERE id = $1",
        )
        .bind(ar.id)
        .bind(local_reviewee_user)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        ar.user_id = local_reviewee_user;
        ar.updated_at = Some(now);
        let ar = map_row(ar, &scope)?;
        scope.tx.commit().await?;
        return Ok((ar, false));
    }

    let ar: AssessmentRequestRow = sqlx::query_as(
        "INSERT INTO assessment_requests
            (user_id, asset_id, asset_type, assessor_id, assessor_asset_id, assessor_asset_type,
             rubric_association_id, peer_review_sub_assignment_id, workflow_state, uuid,
             created_at, updated_at)
         VALUES ($1, $2, 'Submission', $3, $4, 'Submission', $5, $6, 'assigned', $7, $8, $8)
         RETURNING id, rubric_assessment_id, user_id, asset_id, asset_type,
                   assessor_asset_id, assessor_asset_type, workflow_state,
                   created_at, updated_at, uuid, rubric_association_id,
                   assessor_id, peer_review_sub_assignment_id",
    )
    .bind(local_reviewee_user)
    .bind(local_reviewee_sub)
    .bind(local_reviewer_user)
    .bind(local_reviewer_sub)
    .bind(local_rubric_assoc)
    .bind(local_pr_sub)
    .bind(uuid)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE submissions SET updated_at = $2 WHERE id = $1")
        .bind(local_reviewer_sub)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;

    let ar = map_row(ar, &scope)?;
    scope.tx.commit().await?;
    Ok((ar, true))
}

#[derive(Clone, Debug, FromRow)]
pub struct AllocSubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub group_id: Option<i64>,
    pub submitted_at: Option<NaiveDateTime>,
    pub submission_type: Option<String>,
}

pub async fn find_assessor_submission_for_allocate(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<AllocSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, group_id, submitted_at, submission_type
         FROM submissions
         WHERE assignment_id = $1 AND user_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn active_submissions_having_submission(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<AllocSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, group_id, submitted_at, submission_type
         FROM submissions
         WHERE assignment_id = $1
           AND workflow_state <> 'deleted'
           AND submission_type IS NOT NULL
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssessorAllocationRuleRow {
    pub must_review: bool,
    pub review_permitted: bool,
    pub assessee_id: i64,
}

pub async fn active_allocation_rules_for_assessor(
    pool: &PgPool,
    assignment_id: i64,
    assessor_id: i64,
) -> Result<Vec<AssessorAllocationRuleRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT must_review, review_permitted, assessee_id
         FROM allocation_rules
         WHERE assignment_id = $1 AND assessor_id = $2
           AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .bind(assessor_id)
    .fetch_all(pool)
    .await
}

pub async fn review_counts_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<std::collections::HashMap<i64, i64>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT asset_id, COUNT(*)::bigint
         FROM assessment_requests
         WHERE asset_type = 'Submission' AND asset_id = ANY($1)
         GROUP BY asset_id",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

// ---------------------------------------------------------------------------
// Preview page (`submissions/previews#show` & `anonymous_previews#show`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct PreviewAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub context_id: i64,
    pub workflow_state: String,
    pub submission_types: Option<String>,
    pub anonymous_grading: Option<bool>,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub anonymous_peer_reviews: bool,
    pub anonymous_instructor_annotations: bool,
    pub group_category_id: Option<i64>,
    pub root_account_id: i64,
    pub peer_reviews: bool,
    pub muted: Option<bool>,
    pub quiz_id: Option<i64>,
}

pub async fn find_preview_assignment(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<PreviewAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, context_id, workflow_state, submission_types,
                anonymous_grading, moderated_grading, grades_published_at,
                anonymous_peer_reviews, anonymous_instructor_annotations,
                group_category_id, root_account_id, peer_reviews, muted,
                (SELECT q.id FROM quizzes q
                 WHERE q.assignment_id = assignments.id AND q.workflow_state <> 'deleted'
                 ORDER BY q.id ASC LIMIT 1) AS quiz_id
         FROM assignments
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course'
           AND type = 'Assignment'
           AND workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating')",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PreviewUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub pronouns: Option<String>,
}

/// `Course#all_students.find(id)` — non-deleted StudentEnrollment or StudentViewEnrollment.
pub async fn find_course_student_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<PreviewUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.short_name, u.pronouns
         FROM users u
         WHERE u.id = $1
           AND EXISTS (
               SELECT 1 FROM enrollments e
               WHERE e.course_id = $2
                 AND e.user_id = u.id
                 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                 AND e.workflow_state <> 'deleted'
           )
         LIMIT 1",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_preview_users_by_ids(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<PreviewUserRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, short_name, pronouns
         FROM users
         WHERE id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PreviewSubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub assignment_id: i64,
    pub course_id: Option<i64>,
    pub workflow_state: String,
    pub submission_type: Option<String>,
    pub body: Option<String>,
    pub url: Option<String>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub quiz_submission_id: Option<i64>,
    pub attempt: Option<i32>,
    pub anonymous_id: Option<String>,
    pub processed: Option<bool>,
    pub turnitin_data: Option<String>,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub graded_at: Option<NaiveDateTime>,
    pub posted_at: Option<NaiveDateTime>,
    pub excused: Option<bool>,
    pub grade_matches_current_submission: Option<bool>,
    pub grader_id: Option<i64>,
    pub grading_period_id: Option<i64>,
    pub submitted_at: Option<NaiveDateTime>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub group_id: Option<i64>,
}

/// `assignment.submissions.where(user_id:).first`: the `active` scope skips deleted rows, and
/// a missing row renders as `first_or_initialize`'s unsaved submission.
pub async fn find_preview_submission_by_user(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<PreviewSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, assignment_id, course_id, workflow_state, submission_type,
                body, url, attachment_id, attachment_ids, media_comment_id, media_comment_type,
                quiz_submission_id, attempt, anonymous_id, processed, turnitin_data,
                score, grade, graded_at, posted_at, excused, grade_matches_current_submission,
                grader_id, grading_period_id, submitted_at, cached_due_date, group_id
         FROM submissions
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_preview_submission_by_anon_id(
    pool: &PgPool,
    assignment_id: i64,
    anonymous_id: &str,
) -> Result<Option<PreviewSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, assignment_id, course_id, workflow_state, submission_type,
                body, url, attachment_id, attachment_ids, media_comment_id, media_comment_type,
                quiz_submission_id, attempt, anonymous_id, processed, turnitin_data,
                score, grade, graded_at, posted_at, excused, grade_matches_current_submission,
                grader_id, grading_period_id, submitted_at, cached_due_date, group_id
         FROM submissions
         WHERE assignment_id = $1 AND anonymous_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .bind(anonymous_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PreviewAssessmentRequestRow {
    pub id: i64,
    pub asset_id: i64,
    pub assessor_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
}

pub async fn find_assessment_request_for_assessor(
    pool: &PgPool,
    submission_id: i64,
    assessor_id: i64,
) -> Result<Option<PreviewAssessmentRequestRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, asset_id, assessor_id, user_id, workflow_state
         FROM assessment_requests
         WHERE asset_type = 'Submission'
           AND asset_id = $1
           AND assessor_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(submission_id)
    .bind(assessor_id)
    .fetch_optional(pool)
    .await
}

pub async fn submission_has_originality_reports(
    pool: &PgPool,
    submission_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM originality_reports
             WHERE submission_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(submission_id)
    .fetch_one(pool)
    .await
}

pub async fn plugin_setting_enabled(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM plugin_settings
             WHERE name = $1 AND (disabled IS NULL OR disabled = false)
         )",
    )
    .bind(name)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PreviewDiscussionTopicRow {
    pub id: i64,
    pub title: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub group_category_id: Option<i64>,
    pub root_topic_id: Option<i64>,
}

pub async fn find_discussion_topic_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<PreviewDiscussionTopicRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, context_id, context_type, group_category_id, root_topic_id
         FROM discussion_topics
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_user_group_in_category(
    pool: &PgPool,
    group_category_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT g.id
         FROM groups g
         INNER JOIN group_memberships gm ON gm.group_id = g.id
         WHERE g.group_category_id = $1
           AND g.workflow_state <> 'deleted'
           AND gm.user_id = $2
           AND gm.workflow_state = 'accepted'
         ORDER BY g.id ASC
         LIMIT 1",
    )
    .bind(group_category_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_child_discussion_topic(
    pool: &PgPool,
    root_topic_id: i64,
    group_id: i64,
) -> Result<Option<PreviewDiscussionTopicRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, context_id, context_type, group_category_id, root_topic_id
         FROM discussion_topics
         WHERE root_topic_id = $1
           AND context_type = 'Group'
           AND context_id = $2
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(root_topic_id)
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PreviewDiscussionEntryRow {
    pub id: i64,
    pub discussion_topic_id: i64,
    pub topic_title: Option<String>,
    pub user_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub message: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub editor_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub context_id: i64,
    pub context_type: String,
}

pub async fn find_discussion_entries_for_topic_and_user(
    pool: &PgPool,
    topic_id: i64,
    user_id: i64,
) -> Result<Vec<PreviewDiscussionEntryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT de.id, de.discussion_topic_id, dt.title AS topic_title,
                de.user_id, de.parent_id, de.message, de.created_at,
                de.editor_id, de.attachment_id, dt.context_id, dt.context_type
         FROM discussion_entries de
         INNER JOIN discussion_topics dt ON dt.id = de.discussion_topic_id
         WHERE de.discussion_topic_id = $1
           AND de.user_id = $2
           AND de.workflow_state <> 'deleted'
         ORDER BY de.created_at ASC, de.id ASC",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_child_discussion_entries_for_user(
    pool: &PgPool,
    root_topic_id: i64,
    user_id: i64,
) -> Result<Vec<PreviewDiscussionEntryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT de.id, de.discussion_topic_id, dt.title AS topic_title,
                de.user_id, de.parent_id, de.message, de.created_at,
                de.editor_id, de.attachment_id, dt.context_id, dt.context_type
         FROM discussion_entries de
         INNER JOIN discussion_topics dt ON dt.id = de.discussion_topic_id
         WHERE dt.root_topic_id = $1
           AND dt.workflow_state <> 'deleted'
           AND de.user_id = $2
           AND de.workflow_state <> 'deleted'
         ORDER BY de.created_at ASC, de.id ASC",
    )
    .bind(root_topic_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn discussion_entry_read_states(
    pool: &PgPool,
    entry_ids: &[i64],
    user_id: i64,
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT discussion_entry_id, workflow_state
         FROM discussion_entry_participants
         WHERE discussion_entry_id = ANY($1) AND user_id = $2",
    )
    .bind(entry_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct PreviewAttachmentRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub content_type: Option<String>,
    pub size: Option<i64>,
    pub uuid: Option<String>,
    pub file_state: Option<String>,
}

pub async fn find_preview_attachments(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<PreviewAttachmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, display_name, content_type, size, uuid, file_state
         FROM attachments
         WHERE id = ANY($1) AND file_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct QuizSubVersionRow {
    pub number: Option<i32>,
    pub yaml: Option<String>,
}

/// Newest first, like simply_versioned's `order(number: :desc)`.
pub async fn quiz_submission_versions(
    pool: &PgPool,
    quiz_submission_id: i64,
) -> Result<Vec<QuizSubVersionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT number, yaml
         FROM versions
         WHERE versionable_type = 'Quizzes::QuizSubmission'
           AND versionable_id = $1
         ORDER BY number DESC, id DESC",
    )
    .bind(quiz_submission_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Discussion checkpoints, discussion entries, and peer-review sub-assignments
// ---------------------------------------------------------------------------

/// Active `SubAssignment` `(parent_assignment_id, sub_assignment_id)` pairs ordered by `id ASC`.
pub async fn sub_assignment_ids_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT parent_assignment_id, id
         FROM assignments
         WHERE parent_assignment_id = ANY($1)
           AND type = 'SubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// Active `PeerReviewSubAssignment` `(parent_assignment_id, sub_assignment_id)` pairs.
pub async fn peer_review_sub_assignment_ids_for_parents(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT parent_assignment_id, id
         FROM assignments
         WHERE parent_assignment_id = ANY($1)
           AND type = 'PeerReviewSubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubAssignmentSubMetaRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub published_grade: Option<String>,
    pub published_score: Option<f64>,
}

/// Unscoped submission metadata for sub-assignments (includes `deleted` rows so callers can
/// distinguish "never had a submission" from "deleted/unsubmitted").
pub async fn sub_assignment_submission_metas(
    pool: &PgPool,
    sub_assignment_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<SubAssignmentSubMetaRow>, sqlx::Error> {
    if sub_assignment_ids.is_empty() || user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, user_id, workflow_state, published_grade, published_score
         FROM submissions
         WHERE assignment_id = ANY($1)
           AND user_id = ANY($2)
         ORDER BY id ASC",
    )
    .bind(sub_assignment_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionTopicApiRow {
    pub id: i64,
    pub assignment_id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub group_category_id: Option<i64>,
    pub reply_to_entry_required_count: i32,
}

pub async fn discussion_topics_for_assignments(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<DiscussionTopicApiRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, context_id, context_type, group_category_id,
                reply_to_entry_required_count
         FROM discussion_topics
         WHERE assignment_id = ANY($1)
           AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionEntryApiRow {
    pub id: i64,
    pub discussion_topic_id: i64,
    pub user_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub root_entry_id: Option<i64>,
    pub editor_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub message: Option<String>,
    pub workflow_state: String,
    pub rating_count: Option<i32>,
    pub rating_sum: Option<i32>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
}

pub async fn discussion_entries_for_topics_and_users(
    pool: &PgPool,
    topic_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<DiscussionEntryApiRow>, sqlx::Error> {
    if topic_ids.is_empty() || user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, discussion_topic_id, user_id, parent_id, root_entry_id, editor_id,
                attachment_id, message, workflow_state, rating_count, rating_sum,
                created_at, updated_at
         FROM discussion_entries
         WHERE discussion_topic_id = ANY($1)
           AND user_id = ANY($2)
           AND workflow_state <> 'deleted'
         ORDER BY created_at ASC, id ASC",
    )
    .bind(topic_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active entries in child group discussion topics for the given root topic IDs & users.
pub async fn child_discussion_entries_for_root_topics_and_users(
    pool: &PgPool,
    root_topic_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<(i64, DiscussionEntryApiRow)>, sqlx::Error> {
    if root_topic_ids.is_empty() || user_ids.is_empty() {
        return Ok(vec![]);
    }
    #[derive(FromRow)]
    struct ChildEntryRow {
        root_topic_id: i64,
        id: i64,
        discussion_topic_id: i64,
        user_id: Option<i64>,
        parent_id: Option<i64>,
        root_entry_id: Option<i64>,
        editor_id: Option<i64>,
        attachment_id: Option<i64>,
        message: Option<String>,
        workflow_state: String,
        rating_count: Option<i32>,
        rating_sum: Option<i32>,
        created_at: Option<NaiveDateTime>,
        updated_at: Option<NaiveDateTime>,
    }
    let rows: Vec<ChildEntryRow> = sqlx::query_as(
        "SELECT dt.root_topic_id, de.id, de.discussion_topic_id, de.user_id, de.parent_id,
                de.root_entry_id, de.editor_id, de.attachment_id, de.message, de.workflow_state,
                de.rating_count, de.rating_sum, de.created_at, de.updated_at
         FROM discussion_entries de
         INNER JOIN discussion_topics dt ON dt.id = de.discussion_topic_id
         WHERE dt.root_topic_id = ANY($1)
           AND dt.workflow_state <> 'deleted'
           AND de.user_id = ANY($2)
           AND de.workflow_state <> 'deleted'
         ORDER BY de.created_at ASC, de.id ASC",
    )
    .bind(root_topic_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.root_topic_id,
                DiscussionEntryApiRow {
                    id: r.id,
                    discussion_topic_id: r.discussion_topic_id,
                    user_id: r.user_id,
                    parent_id: r.parent_id,
                    root_entry_id: r.root_entry_id,
                    editor_id: r.editor_id,
                    attachment_id: r.attachment_id,
                    message: r.message,
                    workflow_state: r.workflow_state,
                    rating_count: r.rating_count,
                    rating_sum: r.rating_sum,
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                },
            )
        })
        .collect())
}

/// Up to 11 active flattened subentries per root entry, newest first (`created_at DESC, id DESC`).
pub async fn discussion_subentries_for_roots(
    pool: &PgPool,
    root_entry_ids: &[i64],
) -> Result<Vec<DiscussionEntryApiRow>, sqlx::Error> {
    if root_entry_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, discussion_topic_id, user_id, parent_id, root_entry_id, editor_id,
                attachment_id, message, workflow_state, rating_count, rating_sum,
                created_at, updated_at
         FROM (
             SELECT id, discussion_topic_id, user_id, parent_id, root_entry_id, editor_id,
                    attachment_id, message, workflow_state, rating_count, rating_sum,
                    created_at, updated_at,
                    ROW_NUMBER() OVER (
                        PARTITION BY root_entry_id
                        ORDER BY created_at DESC, id DESC
                    ) AS rn
             FROM discussion_entries
             WHERE root_entry_id = ANY($1)
               AND workflow_state <> 'deleted'
         ) t
         WHERE rn <= 11
         ORDER BY root_entry_id ASC, created_at DESC, id DESC",
    )
    .bind(root_entry_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct DiscussionEntryParticipantRow {
    pub discussion_entry_id: i64,
    pub workflow_state: String,
    pub forced_read_state: Option<bool>,
}

pub async fn discussion_entry_participants_for_user(
    pool: &PgPool,
    entry_ids: &[i64],
    user_id: i64,
) -> Result<HashMap<i64, DiscussionEntryParticipantRow>, sqlx::Error> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<DiscussionEntryParticipantRow> = sqlx::query_as(
        "SELECT discussion_entry_id, workflow_state, forced_read_state
         FROM discussion_entry_participants
         WHERE discussion_entry_id = ANY($1) AND user_id = $2",
    )
    .bind(entry_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.discussion_entry_id, r))
        .collect())
}

/// `Submission#fetch_checkpoint_completion_time` for `reply_to_entry` checkpoint sub-assignments.
pub async fn reply_to_entry_completion_time(
    pool: &PgPool,
    discussion_topic_id: i64,
    user_id: i64,
    required_count: i32,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    if required_count <= 0 {
        return Ok(None);
    }
    sqlx::query_scalar(
        "SELECT created_at
         FROM discussion_entries
         WHERE discussion_topic_id = $1
           AND user_id = $2
           AND workflow_state <> 'deleted'
           AND root_entry_id IS NOT NULL
         ORDER BY created_at ASC
         OFFSET $3
         LIMIT 1",
    )
    .bind(discussion_topic_id)
    .bind(user_id)
    .bind(i64::from(required_count - 1))
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewSubDatesRow {
    pub id: i64,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

pub async fn peer_review_sub_assignment_dates(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Option<PeerReviewSubDatesRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, unlock_at, lock_at
         FROM assignments
         WHERE parent_assignment_id = $1
           AND type = 'PeerReviewSubAssignment'
           AND workflow_state <> 'deleted'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(parent_assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn assignment_has_active_overrides(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM assignment_overrides
             WHERE assignment_id = $1 AND workflow_state = 'active'
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Originality reports & submission zip helpers
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct OriginalityReportRow {
    pub id: i64,
    pub submission_id: i64,
    pub attachment_id: Option<i64>,
    pub originality_score: Option<f64>,
    pub workflow_state: String,
    pub error_message: Option<String>,
    pub originality_report_url: Option<String>,
    pub submission_time: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn originality_reports_for_submission(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<OriginalityReportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, submission_id, attachment_id,
                originality_score::float8 AS originality_score,
                workflow_state, error_message, originality_report_url,
                submission_time, created_at, updated_at
         FROM originality_reports
         WHERE submission_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn assignment_has_cpf_migrated_processor(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM lti_asset_processors
             WHERE assignment_id = $1
               AND workflow_state <> 'deleted'
               AND custom->>'migrated_from_cpf' = 'true'
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionZipAttachmentRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub size: Option<i64>,
    pub folder_id: Option<i64>,
    pub content_type: Option<String>,
    pub filename: Option<String>,
    pub uuid: Option<String>,
    pub display_name: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub workflow_state: Option<String>,
    pub user_id: Option<i64>,
    pub locked: Option<bool>,
    pub file_state: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub position: Option<i32>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub could_be_locked: Option<bool>,
    pub root_attachment_id: Option<i64>,
    pub cloned_item_id: Option<i64>,
    pub migration_id: Option<String>,
    pub media_entry_id: Option<String>,
    pub md5: Option<String>,
    pub encoding: Option<String>,
    pub need_notify: Option<bool>,
    pub upload_error_message: Option<String>,
    pub replacement_attachment_id: Option<i64>,
    pub usage_rights_id: Option<i64>,
    pub modified_at: Option<NaiveDateTime>,
    pub viewed_at: Option<NaiveDateTime>,
    pub instfs_uuid: Option<String>,
    pub root_account_id: Option<i64>,
    pub category: String,
    pub word_count: Option<i32>,
    pub visibility_level: String,
    pub only_visible_to_overrides: bool,
}

pub(crate) const ZIP_ATT_COLS: &str = "id, context_id, context_type, size, folder_id, content_type,
    filename, uuid, display_name, created_at, updated_at, workflow_state, user_id, locked,
    file_state, deleted_at, position, lock_at, unlock_at, could_be_locked,
    root_attachment_id, cloned_item_id, migration_id, media_entry_id, md5, encoding,
    need_notify, upload_error_message, replacement_attachment_id, usage_rights_id,
    modified_at, viewed_at, instfs_uuid, root_account_id, category, word_count,
    visibility_level, only_visible_to_overrides";

pub async fn find_submission_zip_attachments(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
) -> Result<Vec<SubmissionZipAttachmentRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {ZIP_ATT_COLS}
         FROM attachments
         WHERE context_type = $3
           AND context_id = $1
           AND display_name = 'submissions.zip'
           AND workflow_state IN ('to_be_zipped', 'zipping', 'zipped', 'errored', 'unattached')
           AND user_id = $2
         ORDER BY created_at ASC, id ASC"
    );
    sqlx::query_as(&sql)
        .bind(context_id)
        .bind(user_id)
        .bind(context_type)
        .fetch_all(pool)
        .await
}

pub async fn delete_attachments_permanently(
    pool: &PgPool,
    ids: &[i64],
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }

    let mut scope = crate::shards::WriteScope::for_any(pool, ids).await?;    sqlx::query("DELETE FROM attachments WHERE id = ANY($1)")
        .bind(scope.stored_slice(ids)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn assignment_max_submission_submitted_at(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MAX(submitted_at) FROM submissions WHERE assignment_id = $1",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn course_user_max_enrollment_updated_at(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MAX(updated_at) FROM enrollments WHERE course_id = $1 AND user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn create_submission_zip_attachment(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
    root_account_id: i64,
    locked: bool,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<SubmissionZipAttachmentRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let mut __res: SubmissionZipAttachmentRow = {
    let namespace = format!("account_{root_account_id}");
    let sql = format!(
        "INSERT INTO attachments (
             context_id, context_type, content_type, display_name, uuid,
             created_at, updated_at, modified_at, workflow_state, file_state,
             user_id, locked, namespace, root_account_id, category,
             visibility_level, only_visible_to_overrides
         ) VALUES (
             $1, $8, 'unknown/unknown', 'submissions.zip', $2,
             $3, $3, $3, 'to_be_zipped', '0',
             $4, $5, $6, $7, 'uncategorized',
             'inherit', FALSE
         )
         RETURNING {ZIP_ATT_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(scope.stored(context_id)?)
        .bind(uuid)
        .bind(now)
        .bind(scope.stored(user_id)?)
        .bind(locked)
        .bind(&namespace)
        .bind(scope.stored(root_account_id)?)
        .bind(context_type)
        .fetch_one(&mut *scope.tx)
        .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.folder_id = scope.returned_opt(__res.folder_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_attachment_id = scope.returned_opt(__res.root_attachment_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.replacement_attachment_id = scope.returned_opt(__res.replacement_attachment_id)?;
    __res.usage_rights_id = scope.returned_opt(__res.usage_rights_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}


/// Rails renders a BigDecimal as a string where `yaml_to_simple` makes a float; callers keep
/// those values out of the port.
fn no_bigdecimal(v: &Yaml) -> bool {
    match v {
        Yaml::BigDecimal(_) => false,
        Yaml::Array(items) => items.iter().all(no_bigdecimal),
        Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => p.iter().all(|(_, v)| no_bigdecimal(v)),
        _ => true,
    }
}

/// A `Quizzes::QuizSubmission` rebuilt from one `versions.yaml` row (simply_versioned's
/// `Version#model`), holding the attributes `quiz_submission_attempt_json` reads.
#[derive(Clone, Debug)]
pub struct QuizSubVersionModel {
    pub number: i32,
    pub id: Option<i64>,
    pub user_id: Option<i64>,
    pub submission_id: Option<i64>,
    pub score: Option<f64>,
    pub attempt: Option<i64>,
    pub workflow_state: Option<String>,
    pub extra_attempts: Option<i64>,
    pub finished_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub submission_data: SimpleVal,
}

fn parse_quiz_sub_version(number: i32, raw: &str) -> Result<QuizSubVersionModel, String> {
    let val = yaml::decode(raw).map_err(|e| e.to_string())?;
    let pairs = yaml_pairs(&val).ok_or("quiz submission version is not a map")?;
    let get = |k: &str| pairs.iter().find(|(key, _)| yaml_key(key) == Some(k)).map(|(_, v)| v);
    let strict_i64 = |k: &str| -> Result<Option<i64>, String> {
        match get(k) {
            None | Some(Yaml::Nil) => Ok(None),
            Some(Yaml::Int(n)) => Ok(Some(*n)),
            Some(_) => Err(format!("unexpected {k}")),
        }
    };
    let strict_time = |k: &str| -> Result<Option<NaiveDateTime>, String> {
        match get(k) {
            None | Some(Yaml::Nil) => Ok(None),
            Some(v) => yaml_opt_datetime(v).map(Some).ok_or(format!("unexpected {k}")),
        }
    };
    let score = match get("score") {
        None | Some(Yaml::Nil) => None,
        Some(Yaml::Int(n)) => Some(*n as f64),
        Some(Yaml::Float(f)) => Some(*f),
        Some(_) => return Err("unexpected score".into()),
    };
    let workflow_state = match get("workflow_state") {
        None | Some(Yaml::Nil) => None,
        Some(Yaml::Str(s)) => Some(s.clone()),
        Some(_) => return Err("unexpected workflow_state".into()),
    };
    let submission_data = match get("submission_data") {
        None => SimpleVal::Null,
        Some(v) if no_bigdecimal(v) => yaml_to_simple(v)?,
        Some(_) => return Err("BigDecimal in submission_data".into()),
    };
    Ok(QuizSubVersionModel {
        number,
        id: strict_i64("id")?,
        user_id: strict_i64("user_id")?,
        submission_id: strict_i64("submission_id")?,
        score,
        attempt: strict_i64("attempt")?,
        workflow_state,
        extra_attempts: strict_i64("extra_attempts")?,
        finished_at: strict_time("finished_at")?,
        end_at: strict_time("end_at")?,
        submission_data,
    })
}

/// `quiz_submission.versions` (newest first) for each existing quiz submission id, parsed.
/// A quiz submission row that no longer exists has no entry; a version row whose YAML can't
/// be modelled yields `Err`.
pub async fn quiz_submission_version_models(
    pool: &PgPool,
    quiz_submission_ids: &[i64],
) -> Result<HashMap<i64, Result<Vec<QuizSubVersionModel>, String>>, sqlx::Error> {
    if quiz_submission_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<i32>, Option<String>)> = sqlx::query_as(
        "SELECT qs.id, v.number, v.yaml
         FROM quiz_submissions qs
         LEFT JOIN versions v
           ON v.versionable_type = 'Quizzes::QuizSubmission' AND v.versionable_id = qs.id
         WHERE qs.id = ANY($1)
         ORDER BY qs.id, v.number DESC, v.id DESC",
    )
    .bind(quiz_submission_ids)
    .fetch_all(pool)
    .await?;
    let mut out: HashMap<i64, Result<Vec<QuizSubVersionModel>, String>> = HashMap::new();
    for (qs_id, number, raw) in rows {
        let entry = out.entry(qs_id).or_insert_with(|| Ok(Vec::new()));
        let Some(number) = number else { continue };
        let parsed = match raw.as_deref() {
            Some(raw) => parse_quiz_sub_version(number, raw),
            None => Err("version without yaml".into()),
        };
        match (entry.as_mut(), parsed) {
            (Ok(list), Ok(m)) => list.push(m),
            (Ok(_), Err(e)) => *entry = Err(e),
            (Err(_), _) => {}
        }
    }
    Ok(out)
}

/// `submissions.turnitin_data` as `Submission#originality_data` reads it when the submission
/// has no originality reports: `turnitin_data.except(:webhook_info, :provider,
/// :last_processed_attempt)`, each entry flagged when Rails adds `view_report_url` to it.
#[derive(Clone, Debug, Default)]
pub struct LegacyTurnitinData {
    /// `turnitin_data[:provider].to_s == "vericite"`
    pub provider_vericite: bool,
    /// `(asset_key, value, needs view_report_url)` in stored order.
    pub entries: Vec<(String, SimpleVal, bool)>,
    /// `turnitin_data[:webhook_info]`
    pub webhook_info: Option<SimpleVal>,
    /// `vericite_data(lookup_data: false).except(:last_processed_attempt, :webhook_info)`:
    /// every other pair, `provider` forced to `"vericite"`.
    pub vericite: Vec<(String, SimpleVal)>,
}

pub fn parse_legacy_turnitin_data(raw: Option<&str>) -> Result<LegacyTurnitinData, String> {
    let mut out = LegacyTurnitinData::default();
    let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else {
        return Ok(out);
    };
    let val = yaml::decode(raw).map_err(|e| e.to_string())?;
    let (pairs, indifferent) = match &val {
        Yaml::Nil => return Ok(out),
        Yaml::Hash(p) => (p.as_slice(), false),
        Yaml::HashWithIndifferentAccess(p) => (p.as_slice(), true),
        _ => return Err("turnitin_data is not a hash".into()),
    };
    // A plain Hash only drops symbol keys in `except(:sym)`; HashWithIndifferentAccess drops both.
    let is_sym = |k: &Yaml, name: &str| match k {
        Yaml::Symbol(s) => s == name,
        Yaml::Str(s) => indifferent && s == name,
        _ => false,
    };
    let mut seen = std::collections::HashSet::new();
    for (k, v) in pairs {
        if is_sym(k, "provider") {
            out.provider_vericite = matches!(v, Yaml::Str(s) | Yaml::Symbol(s) if s == "vericite");
        }
        if is_sym(k, "webhook_info") {
            if !no_bigdecimal(v) {
                return Err("BigDecimal in webhook_info".into());
            }
            out.webhook_info = Some(yaml_to_simple(v)?);
        }
        if !["webhook_info", "last_processed_attempt"].iter().any(|n| is_sym(k, n)) {
            let vk = match k {
                Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                Yaml::Int(n) => n.to_string(),
                Yaml::BigInt(n) => n.to_string(),
                _ => return Err("unexpected turnitin_data key".into()),
            };
            if !no_bigdecimal(v) {
                return Err("BigDecimal in turnitin_data".into());
            }
            let vv = if vk == "provider" { SimpleVal::Str("vericite".into()) } else { yaml_to_simple(v)? };
            if !out.vericite.iter().any(|(k2, _)| *k2 == vk) {
                out.vericite.push((vk, vv));
            }
        }
        if ["webhook_info", "provider", "last_processed_attempt"].iter().any(|n| is_sym(k, n)) {
            continue;
        }
        let key = match k {
            Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
            Yaml::Int(n) => n.to_string(),
            Yaml::BigInt(n) => n.to_string(),
            _ => return Err("unexpected turnitin_data key".into()),
        };
        if !seen.insert(key.clone()) {
            return Err("duplicate turnitin_data key".into());
        }
        // `merged_data[asset_key].is_a?(Hash) && !merged_data[asset_key].key?(:view_report_url)`
        let needs_url = match v {
            Yaml::Hash(p) => !p.iter().any(|(k, _)| matches!(k, Yaml::Symbol(s) if s == "view_report_url")),
            Yaml::HashWithIndifferentAccess(p) => !p.iter().any(|(k, _)| yaml_key(k) == Some("view_report_url")),
            _ => false,
        };
        if let Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) = v {
            let mut inner = std::collections::HashSet::new();
            if !p.iter().all(|(k, _)| yaml_key(k).is_some_and(|k| inner.insert(k.to_string()))) {
                return Err("duplicate or odd turnitin_data entry key".into());
            }
        }
        if !no_bigdecimal(v) {
            return Err("BigDecimal in turnitin_data".into());
        }
        out.entries.push((key, yaml_to_simple(v)?, needs_url));
    }
    if !out.vericite.is_empty() && !out.vericite.iter().any(|(k, _)| k == "provider") {
        out.vericite.push(("provider".into(), SimpleVal::Str("vericite".into())));
    }
    Ok(out)
}

/// Assignment ids with any `assignment_configuration_tool_lookups` row (`cpf_migrated?` and
/// the vericite checks read them).
pub async fn assignment_ids_with_tool_lookups(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_id FROM assignment_configuration_tool_lookups
         WHERE assignment_id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// `Submission#quiz_submission_version` per existing quiz submission id: the newest version
/// whose model has `finished_at`, else `None`.
pub async fn quiz_submission_finished_versions(
    pool: &PgPool,
    quiz_submission_ids: &[i64],
) -> Result<HashMap<i64, Result<Option<i32>, String>>, sqlx::Error> {
    Ok(quiz_submission_version_models(pool, quiz_submission_ids)
        .await?
        .into_iter()
        .map(|(id, models)| {
            let v = models.map(|ms| ms.iter().find(|m| m.finished_at.is_some()).map(|m| m.number));
            (id, v)
        })
        .collect())
}

/// Active discussion checkpoints of a parent: `(id, sub_assignment_tag)` by id.
pub async fn checkpoint_tags_for_parent(
    pool: &PgPool,
    parent_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sub_assignment_tag FROM assignments
         WHERE parent_assignment_id = $1 AND type = 'SubAssignment' AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// One `assignments` row as `row_to_json` text (columns in table order), with the table's
/// `(column, data_type)` list, for rendering `Assignment#attributes`.
pub async fn assignment_row_json(
    pool: &PgPool,
    id: i64,
) -> Result<Option<(String, Vec<(String, String)>)>, sqlx::Error> {
    let row: Option<String> =
        sqlx::query_scalar("SELECT row_to_json(a)::text FROM assignments a WHERE a.id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let Some(row) = row else { return Ok(None) };
    let types: Vec<(String, String)> = sqlx::query_as(
        "SELECT column_name::text, data_type::text FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = 'assignments' ORDER BY ordinal_position",
    )
    .fetch_all(pool)
    .await?;
    Ok(Some((row, types)))
}

/// What `AbstractAssignment#representatives` reads for a group assignment.
#[derive(Clone, Debug, Default)]
pub struct RepresentativeInputs {
    pub turnitin_enabled: bool,
    pub vericite_enabled: bool,
    pub only_visible_to_overrides: bool,
    /// active groups of the category by id: `(group_id, name, member user ids)`, members not deleted
    pub groups: Vec<(i64, Option<String>, Vec<i64>)>,
    /// every group of the category, deleted included (`group_category.groups.count`)
    pub group_count: i64,
    /// active submissions: `(user_id, has_submission, turnitin_data blank?, excused)`
    pub submissions: Vec<(i64, bool, Option<String>, bool)>,
}

pub async fn representative_inputs(
    pool: &PgPool,
    assignment_id: i64,
    group_category_id: i64,
) -> Result<RepresentativeInputs, sqlx::Error> {
    let (turnitin_enabled, vericite_enabled, only_visible_to_overrides): (bool, bool, bool) = sqlx::query_as(
        "SELECT COALESCE(turnitin_enabled, false), COALESCE(vericite_enabled, false),
                COALESCE(only_visible_to_overrides, false)
         FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    let rows: Vec<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT g.id, g.name, m.user_id
         FROM groups g
         LEFT JOIN LATERAL (
           SELECT gm.user_id, gm.id FROM group_memberships gm
           JOIN users u ON u.id = gm.user_id AND u.workflow_state <> 'deleted'
           WHERE gm.group_id = g.id AND gm.workflow_state <> 'deleted'
         ) m ON true
         WHERE g.group_category_id = $1 AND g.workflow_state <> 'deleted'
         ORDER BY g.id, m.id",
    )
    .bind(group_category_id)
    .fetch_all(pool)
    .await?;
    let mut groups: Vec<(i64, Option<String>, Vec<i64>)> = Vec::new();
    for (gid, name, uid) in rows {
        if groups.last().map(|(g, _, _)| *g) != Some(gid) {
            groups.push((gid, name, Vec::new()));
        }
        if let Some(uid) = uid {
            groups.last_mut().unwrap().2.push(uid);
        }
    }
    let group_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM groups WHERE group_category_id = $1")
            .bind(group_category_id)
            .fetch_one(pool)
            .await?;
    let submissions: Vec<(i64, bool, Option<String>, bool)> = sqlx::query_as(
        "SELECT user_id, submission_type IS NOT NULL, turnitin_data, COALESCE(excused, false)
         FROM submissions WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    Ok(RepresentativeInputs { turnitin_enabled, vericite_enabled, only_visible_to_overrides, groups, group_count, submissions })
}

/// `(id, name, sortable_name)` of users.
pub async fn user_sortable_names(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name, sortable_name FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `GradingPeriod.active.find(id).assignments(course, scope)` for `submissions_api#for_students`:
/// `None` when no active grading period has the id, else the course's assignment ids
/// `GradebookGradingPeriodAssignments` puts in that period (empty without grading periods).
pub async fn grading_period_assignment_ids(
    pool: &PgPool,
    course_id: i64,
    grading_period_id: i64,
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM grading_periods WHERE id = $1 AND workflow_state = 'active')",
    )
    .bind(grading_period_id)
    .fetch_one(pool)
    .await?;
    if !active {
        return Ok(None);
    }
    // `Course#grading_periods?`: an active course group, or the term's active group
    let has_periods: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM grading_period_groups g
                        WHERE g.course_id = c.id AND g.workflow_state = 'active')
             OR EXISTS (SELECT 1 FROM enrollment_terms t
                        JOIN grading_period_groups g ON g.id = t.grading_period_group_id
                        WHERE t.id = c.enrollment_term_id AND g.workflow_state = 'active')
         FROM courses c WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if !has_periods {
        return Ok(Some(vec![]));
    }
    sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id
         FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id
         JOIN enrollments e ON e.user_id = s.user_id
         WHERE s.workflow_state <> 'deleted' AND s.grading_period_id = $2
           AND a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
           AND e.course_id = $1 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state NOT IN ('deleted', 'completed', 'inactive')",
    )
    .bind(course_id)
    .bind(grading_period_id)
    .fetch_all(pool)
    .await
    .map(Some)
}

/// The ids among `ids` whose quiz submission is `completed?`.
pub async fn completed_quiz_submission_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT id FROM quiz_submissions WHERE id = ANY($1) AND workflow_state IN ('complete', 'pending_review')",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Submission audit events, comments PDF, and plagiarism originality reports
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AuditSubmissionMeta {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub account_id: i64,
    pub moderated_grading: bool,
    pub final_grader_id: Option<i64>,
}

pub async fn find_audit_submission_meta(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<AuditSubmissionMeta>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.user_id, c.account_id,
                COALESCE(a.moderated_grading, false) AS moderated_grading,
                a.final_grader_id
         FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id
         JOIN courses c ON c.id = a.context_id AND a.context_type = 'Course'
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AuditEventRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: Option<i64>,
    pub submission_id: Option<i64>,
    pub canvadoc_id: Option<i64>,
    pub event_type: String,
    pub payload: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub context_external_tool_id: Option<i64>,
    pub quiz_id: Option<i64>,
}

pub async fn audit_events_for_submission(
    pool: &PgPool,
    assignment_id: i64,
    submission_id: i64,
) -> Result<Vec<AuditEventRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, user_id, submission_id, canvadoc_id, event_type,
                payload::text AS payload, created_at, updated_at, context_external_tool_id, quiz_id
         FROM anonymous_or_moderation_events
         WHERE assignment_id = $1 AND (submission_id IS NULL OR submission_id = $2)
         ORDER BY created_at ASC",
    )
    .bind(assignment_id)
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn audit_event_users(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, name FROM users WHERE id = ANY($1) ORDER BY id")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn audit_event_tools(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, name FROM context_external_tools WHERE id = ANY($1) ORDER BY id")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn audit_event_quizzes(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, title FROM quizzes WHERE id = ANY($1) ORDER BY id")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionCommentsPdfInfo {
    pub id: i64,
    pub course_id: i64,
    pub score: Option<f64>,
    pub anonymize_students: bool,
    pub assignment_title: Option<String>,
    pub course_name: Option<String>,
    pub student_name: Option<String>,
    pub account_name: Option<String>,
}

pub async fn find_submission_comments_pdf_info(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<SubmissionCommentsPdfInfo>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id,
                a.context_id AS course_id,
                s.score::float8 AS score,
                COALESCE(a.anonymous_grading, false) AS anonymize_students,
                a.title AS assignment_title,
                c.name AS course_name,
                u.name AS student_name,
                acc.name AS account_name
         FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id AND a.context_type = 'Course'
         JOIN courses c ON c.id = a.context_id
         LEFT JOIN users u ON u.id = s.user_id
         LEFT JOIN accounts acc ON acc.id = c.account_id
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PdfCommentRow {
    pub id: i64,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub comment: Option<String>,
    pub draft: bool,
    pub created_at: NaiveDateTime,
}

pub async fn list_submission_comments_for_pdf(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<PdfCommentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT sc.id, sc.author_id,
                COALESCE(u.name, sc.author_name) AS author_name,
                sc.comment,
                COALESCE(sc.draft, false) AS draft,
                sc.created_at
         FROM submission_comments sc
         LEFT JOIN users u ON u.id = sc.author_id
         WHERE sc.submission_id = $1
           AND sc.workflow_state <> 'deleted'
           AND sc.provisional_grade_id IS NULL
         ORDER BY sc.created_at ASC, sc.id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct OriginalityReportWithLinkRow {
    pub id: i64,
    pub submission_id: i64,
    pub attachment_id: Option<i64>,
    pub workflow_state: String,
    pub originality_report_url: Option<String>,
    pub updated_at: NaiveDateTime,
    pub lti_link_resource_link_id: Option<String>,
}

pub async fn originality_reports_with_lti_link(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<OriginalityReportWithLinkRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT o.id, o.submission_id, o.attachment_id, o.workflow_state,
                o.originality_report_url, o.updated_at,
                (SELECT l.resource_link_id FROM lti_links l
                 WHERE l.linkable_type = 'OriginalityReport' AND l.linkable_id = o.id
                 ORDER BY l.id ASC LIMIT 1) AS lti_link_resource_link_id
         FROM originality_reports o
         WHERE o.submission_id = $1 AND o.workflow_state <> 'deleted'
         ORDER BY o.id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

/// `Assignment.find_by(id:)&.then { |a| a.deleted? && a.discussion_topic? }`
/// (`render_user_not_found`): a deleted assignment of type discussion_topic
/// with a root topic (`has_one :discussion_topic`, `root_topic_id: nil`).
pub async fn assignment_is_deleted_discussion(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM assignments a
             WHERE a.id = $1
               AND a.workflow_state = 'deleted'
               AND a.submission_types = 'discussion_topic'
               AND EXISTS (SELECT 1 FROM discussion_topics d
                           WHERE d.assignment_id = a.id AND d.root_topic_id IS NULL)
         )",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

/// `Assignment.find(id)` for a support fixer: its course's account (`None`
/// inside when the course row is gone); `None` when no `Assignment` has the id.
pub async fn support_assignment_account(pool: &PgPool, id: i64) -> Result<Option<Option<i64>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT c.account_id FROM assignments a
         LEFT JOIN courses c ON a.context_type = 'Course' AND c.id = a.context_id
         WHERE a.id = $1 AND a.type = 'Assignment'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `SupportHelpers::SubmissionLifecycleManage::CourseFixer` before recomputing:
/// the course's root account, its active assignments, and whether any is
/// auditable (anonymous or moderated, which records due date events), a
/// checkpoints parent, or under a late policy. `None` when no course has the id.
pub async fn support_course_recompute(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<(i64, Vec<i64>, bool)>, sqlx::Error> {
    let Some(root): Option<i64> =
        sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id = $1").bind(course_id).fetch_optional(pool).await?
    else {
        return Ok(None);
    };
    let rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT id, (COALESCE(anonymous_grading, false) OR COALESCE(moderated_grading, false)
                     OR COALESCE(has_sub_assignments, false))
         FROM assignments
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    // `LatePolicyApplicator` only acts on a course with a late policy
    let late_policy: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM late_policies WHERE course_id = $1)")
        .bind(course_id)
        .fetch_one(pool)
        .await?;
    let unported = late_policy || rows.iter().any(|(_, u)| *u);
    Ok(Some((root, rows.into_iter().map(|(id, _)| id).collect(), unported)))
}

/// Any active `Lti::ToolProxy` a `PlagiarismPlatform::ServiceAppender` could save.
pub async fn support_active_tool_proxies_exist(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM lti_tool_proxies WHERE workflow_state = 'active')")
        .fetch_one(pool)
        .await
}

// ============================================================================
// DocviewerAuditEventsController#create
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct DocviewerSubRow {
    pub id: i64,
    pub assignment_id: i64,
    pub submission_type: Option<String>,
    pub attempt: Option<i32>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub course_id: i64,
    pub submission_types: Option<String>,
    pub annotatable_attachment_id: Option<i64>,
    pub moderated_grading: Option<bool>,
    pub anonymous_grading: Option<bool>,
    pub grades_published_at: Option<NaiveDateTime>,
    pub grader_count: Option<i32>,
    pub final_grader_id: Option<i64>,
}

pub async fn docviewer_load_submission(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Option<DocviewerSubRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.submission_type, s.attempt,
                s.attachment_id, s.attachment_ids,
                a.context_id AS course_id, a.submission_types,
                a.annotatable_attachment_id, a.moderated_grading,
                a.anonymous_grading, a.grades_published_at,
                a.grader_count, a.final_grader_id
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

pub async fn docviewer_find_canvadoc_by_att_and_doc(
    pool: &PgPool,
    att_ids: &[i64],
    document_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    if att_ids.is_empty() {
        return Ok(None);
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT attachment_id, id FROM canvadocs
         WHERE attachment_id = ANY($1) AND document_id = $2",
    )
    .bind(att_ids)
    .bind(document_id)
    .fetch_all(pool)
    .await?;
    for &aid in att_ids {
        if let Some((_, cd_id)) = rows.iter().find(|(a, _)| *a == aid) {
            return Ok(Some(*cd_id));
        }
    }
    Ok(None)
}

pub async fn docviewer_find_annotation_ctx_canvadoc(
    pool: &PgPool,
    submission_id: i64,
    attempt: Option<i32>,
    document_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT cd.id
         FROM canvadocs_annotation_contexts cac
         INNER JOIN canvadocs cd ON cd.attachment_id = cac.attachment_id
         WHERE cac.submission_id = $1 AND cac.submission_attempt IS NOT DISTINCT FROM $2
           AND cd.document_id = $3
         LIMIT 1",
    )
    .bind(submission_id)
    .bind(attempt)
    .bind(document_id)
    .fetch_optional(pool)
    .await
}

pub async fn docviewer_submission_version_yamls(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT yaml FROM versions
         WHERE versionable_id = $1 AND versionable_type = 'Submission'
         ORDER BY number DESC, id DESC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn docviewer_user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

pub async fn docviewer_user_course_enrollment_type(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT type FROM enrollments
         WHERE user_id = $1 AND course_id = $2
         LIMIT 1",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

async fn docviewer_count_provisional_slots(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    assignment_id: i64,
    final_grader_id: Option<i64>,
) -> Result<i64, sqlx::Error> {
    if let Some(fg) = final_grader_id {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM moderation_graders
             WHERE assignment_id = $1 AND slot_taken = true AND user_id <> $2",
        )
        .bind(assignment_id)
        .bind(fg)
        .fetch_one(&mut **tx)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM moderation_graders
             WHERE assignment_id = $1 AND slot_taken = true",
        )
        .bind(assignment_id)
        .fetch_one(&mut **tx)
        .await
    }
}

/// `Assignment#ensure_grader_can_adjudicate(grader: user, provisional: true, occupy_slot: true)`.
/// Returns `Ok(false)` on `Assignment::MaxGradersReachedError`.
pub async fn docviewer_ensure_grader_can_adjudicate<F>(
    pool: &PgPool,
    assignment_id: i64,
    grader_count: i32,
    final_grader_id: Option<i64>,
    grader_id: i64,
    now: NaiveDateTime,
    make_anon: F,
) -> Result<bool, sqlx::Error>
where
    F: FnOnce(&[String]) -> String,
{
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let existing: Option<(i64, bool)> = sqlx::query_as(
        "SELECT id, slot_taken FROM moderation_graders
         WHERE assignment_id = $1 AND user_id = $2
         LIMIT 1",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(grader_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    let is_final = final_grader_id == Some(grader_id);

    match existing {
        None => {
            let taken = docviewer_count_provisional_slots(&mut scope.tx, assignment_id, final_grader_id).await?;
            if !is_final && taken >= grader_count as i64 {
                scope.tx.rollback().await?;
                return Ok(false);
            }
            let existing_anon: Vec<String> = sqlx::query_scalar(
                "SELECT anonymous_id FROM moderation_graders WHERE assignment_id = $1",
            )
            .bind(scope.stored(assignment_id)?)
            .fetch_all(&mut *scope.tx)
            .await?;
            let new_anon = make_anon(&existing_anon);
            sqlx::query(
                "INSERT INTO moderation_graders
                 (assignment_id, user_id, anonymous_id, slot_taken, created_at, updated_at)
                 VALUES ($1, $2, $3, true, $4, $4)",
            )
            .bind(scope.stored(assignment_id)?)
            .bind(scope.stored(grader_id)?)
            .bind(&new_anon)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
            let after = docviewer_count_provisional_slots(&mut scope.tx, assignment_id, final_grader_id).await?;
            if after > grader_count as i64 {
                scope.tx.rollback().await?;
                return Ok(false);
            }
        }
        Some((mg_id, false)) => {
            let taken = docviewer_count_provisional_slots(&mut scope.tx, assignment_id, final_grader_id).await?;
            if !is_final && taken >= grader_count as i64 {
                scope.tx.rollback().await?;
                return Ok(false);
            }
            sqlx::query(
                "UPDATE moderation_graders SET slot_taken = true, updated_at = $2 WHERE id = $1",
            )
            .bind(mg_id)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
            let after = docviewer_count_provisional_slots(&mut scope.tx, assignment_id, final_grader_id).await?;
            if after > grader_count as i64 {
                scope.tx.rollback().await?;
                return Ok(false);
            }
        }
        Some((_, true)) => {}
    }

    scope.tx.commit().await?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
pub async fn docviewer_insert_audit_event(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
    submission_id: i64,
    canvadoc_id: i64,
    event_type: &str,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO anonymous_or_moderation_events
         (assignment_id, user_id, submission_id, canvadoc_id, event_type, payload, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $7)
         RETURNING id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(submission_id)?)
    .bind(scope.stored(canvadoc_id)?)
    .bind(event_type)
    .bind(payload_json)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_group_comment_siblings_draft(
    pool: &PgPool,
    assignment_id: i64,
    group_comment_id: &str,
    exclude_id: i64,
    draft: bool,
    now: NaiveDateTime,
) -> Result<Vec<(i64, i64, bool, Option<i64>)>, sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __raw: Vec<(i64, i64, bool, Option<i64>)> = sqlx::query_as(
        "UPDATE submission_comments sc \
         SET draft = $4, updated_at = $5 \
         FROM submissions s \
         WHERE sc.submission_id = s.id AND s.assignment_id = $1 \
           AND sc.group_comment_id = $2 AND sc.id <> $3 \
         RETURNING sc.id, sc.submission_id, COALESCE(sc.hidden, FALSE), sc.provisional_grade_id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(group_comment_id)
    .bind(scope.stored(exclude_id)?)
    .bind(draft)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?;
    let __r = __raw
        .into_iter()
        .map(|(id, sub_id, hidden, pg_id)| Ok((scope.returned(id)?, scope.returned(sub_id)?, hidden, scope.returned_opt(pg_id)?)))
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    scope.tx.commit().await?; Ok(__r) }
}

pub async fn delete_group_comment_siblings(
    pool: &PgPool,
    assignment_id: i64,
    group_comment_id: &str,
    exclude_id: i64,
) -> Result<Vec<(i64, i64, bool, Option<i64>)>, sqlx::Error> {
    { let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?; let __raw: Vec<(i64, i64, bool, Option<i64>)> = sqlx::query_as(
        "DELETE FROM submission_comments sc \
         USING submissions s \
         WHERE sc.submission_id = s.id AND s.assignment_id = $1 \
           AND sc.group_comment_id = $2 AND sc.id <> $3 \
         RETURNING sc.id, sc.submission_id, COALESCE(sc.hidden, FALSE), sc.provisional_grade_id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(group_comment_id)
    .bind(scope.stored(exclude_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;
    let __r = __raw
        .into_iter()
        .map(|(id, sub_id, hidden, pg_id)| Ok((scope.returned(id)?, scope.returned(sub_id)?, hidden, scope.returned_opt(pg_id)?)))
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    scope.tx.commit().await?; Ok(__r) }
}

pub async fn insert_anonymous_or_moderation_event(
    pool: &PgPool,
    assignment_id: i64,
    submission_id: Option<i64>,
    user_id: Option<i64>,
    event_type: &str,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query(
        "INSERT INTO anonymous_or_moderation_events \
           (assignment_id, submission_id, user_id, event_type, payload, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5::jsonb, $6, $6)",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored_opt(submission_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(event_type)
    .bind(payload_json)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn support_active_tool_proxies_for_family(
    pool: &PgPool,
    vendor_code: &str,
    product_code: &str,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    let pf_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM lti_product_families \
         WHERE vendor_code = $1 AND product_code = $2 \
         ORDER BY id LIMIT 1",
    )
    .bind(vendor_code)
    .bind(product_code)
    .fetch_optional(pool)
    .await?;
    let Some(pf_id) = pf_id else {
        return Ok(vec![]);
    };
    sqlx::query_as(
        "SELECT id, raw_data FROM lti_tool_proxies \
         WHERE product_family_id = $1 AND workflow_state = 'active' \
         ORDER BY id",
    )
    .bind(pf_id)
    .fetch_all(pool)
    .await
}

pub async fn support_update_tool_proxy_raw_data(
    pool: &PgPool,
    id: i64,
    raw_data: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE lti_tool_proxies SET raw_data = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(raw_data)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn instructor_enrollments_in_charge_of(
    pool: &PgPool,
    course_id: i64,
    student_user_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    let mut section_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT course_section_id FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state IN ('active', 'invited', 'creation_pending') \
           AND course_section_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(student_user_id)
    .fetch_all(pool)
    .await?;
    if section_ids.is_empty() {
        section_ids = sqlx::query_scalar(
            "SELECT DISTINCT course_section_id FROM enrollments \
             WHERE course_id = $1 AND user_id = $2 \
               AND workflow_state = 'completed' \
               AND course_section_id IS NOT NULL",
        )
        .bind(course_id)
        .bind(student_user_id)
        .fetch_all(pool)
        .await?;
    }
    let rows: Vec<(i64, i64, Option<bool>, Option<i64>)> = sqlx::query_as(
        "SELECT e.role_id, e.user_id, e.limit_privileges_to_course_section, e.course_section_id \
         FROM enrollments e \
         LEFT JOIN course_sections cs ON cs.id = e.course_section_id \
         LEFT JOIN courses c ON c.id = e.course_id \
         LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id \
         WHERE e.course_id = $1 \
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
           AND e.workflow_state = 'active' \
           AND (e.start_at IS NULL OR e.start_at <= $2) \
           AND (e.end_at IS NULL OR e.end_at >= $2) \
           AND (COALESCE(cs.restrict_enrollments_to_section_dates, FALSE) = FALSE \
                OR ((cs.start_at IS NULL OR cs.start_at <= $2) AND (cs.end_at IS NULL OR cs.end_at >= $2))) \
           AND (COALESCE(c.restrict_enrollments_to_course_dates, FALSE) = FALSE \
                OR ((c.start_at IS NULL OR c.start_at <= $2) AND (c.end_at IS NULL OR c.end_at >= $2)))",
    )
    .bind(course_id)
    .bind(now)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for (role_id, user_id, limit_sec, sec_id) in rows {
        if !section_ids.is_empty()
            && limit_sec == Some(true)
            && !sec_id.is_some_and(|sid| section_ids.contains(&sid))
        {
            continue;
        }
        out.push((role_id, user_id));
    }
    Ok(out)
}

pub async fn student_active_by_date_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM enrollments e
             LEFT JOIN course_sections cs ON cs.id = e.course_section_id
             LEFT JOIN courses c ON c.id = e.course_id
             WHERE e.course_id = $1 AND e.user_id = $2
               AND e.workflow_state = 'active'
               AND (e.start_at IS NULL OR e.start_at <= $3)
               AND (e.end_at IS NULL OR e.end_at >= $3)
               AND (COALESCE(cs.restrict_enrollments_to_section_dates, FALSE) = FALSE
                    OR ((cs.start_at IS NULL OR cs.start_at <= $3) AND (cs.end_at IS NULL OR cs.end_at >= $3)))
               AND (COALESCE(c.restrict_enrollments_to_course_dates, FALSE) = FALSE
                    OR ((c.start_at IS NULL OR c.start_at <= $3) AND (c.end_at IS NULL OR c.end_at >= $3)))
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn canvadocs_annotation_context(
    pool: &PgPool,
    submission_id: i64,
    attempt: Option<i32>,
) -> Result<Option<(String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE(launch_id, ''), attachment_id \
         FROM canvadocs_annotation_contexts \
         WHERE submission_id = $1 AND submission_attempt IS NOT DISTINCT FROM $2 \
         ORDER BY id LIMIT 1",
    )
    .bind(submission_id)
    .bind(attempt)
    .fetch_optional(pool)
    .await
}

pub async fn turnitin_account_creds(
    pool: &PgPool,
    mut account_id: i64,
) -> Result<Option<(String, String, String, Option<String>)>, sqlx::Error> {
    for _ in 0..32 {
        let row: Option<(Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>)> =
            sqlx::query_as(
                "SELECT turnitin_account_id, turnitin_crypted_secret, turnitin_salt, settings, parent_account_id \
                 FROM accounts WHERE id = $1",
            )
            .bind(account_id)
            .fetch_optional(pool)
            .await?;
        let Some((tii_id, crypted, salt, settings, parent)) = row else {
            return Ok(None);
        };
        if let (Some(aid), Some(cs), Some(sl)) = (
            tii_id.filter(|s| !s.trim().is_empty()),
            crypted.filter(|s| !s.trim().is_empty()),
            salt.filter(|s| !s.trim().is_empty()),
        ) {
            return Ok(Some((aid, cs, sl, settings)));
        }
        let Some(p) = parent else {
            return Ok(None);
        };
        account_id = p;
    }
    Ok(None)
}

pub async fn course_horizon_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<bool>>(
        "SELECT horizon_course FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    .flatten()
    .unwrap_or(false))
}

pub async fn user_group_in_category(
    pool: &PgPool,
    group_category_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT g.id FROM groups g \
         INNER JOIN group_memberships gm ON gm.group_id = g.id \
         WHERE g.group_category_id = $1 AND g.workflow_state <> 'deleted' \
           AND gm.user_id = $2 AND gm.workflow_state = 'accepted' \
         ORDER BY g.id LIMIT 1",
    )
    .bind(group_category_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn observers_for_student_in_course(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND associated_user_id = $2 \
           AND type = 'ObserverEnrollment' AND workflow_state = 'active' \
         ORDER BY user_id ASC",
    )
    .bind(course_id)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

pub async fn quiz_max_finished_at(pool: &PgPool, quiz_id: i64) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar("SELECT MAX(finished_at) FROM quiz_submissions WHERE quiz_id = $1")
        .bind(quiz_id)
        .fetch_one(pool)
        .await
}
