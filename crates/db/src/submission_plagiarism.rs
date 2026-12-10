//! Reads for the plagiarism scores on `submissions#show`.

use sqlx::PgPool;

/// `automatic_peer_reviews`, `peer_reviews_assign_at` (the `peer_reviews_due_at` column), `only_visible_to_overrides`.
pub async fn peer_review_settings(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<(Option<bool>, Option<chrono::NaiveDateTime>, Option<bool>), sqlx::Error> {
    sqlx::query_as(
        "SELECT automatic_peer_reviews, peer_reviews_due_at, only_visible_to_overrides FROM public.assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// The reviewer's own submission (`having_submission`, a student of the
/// course) has an assessment request for `reviewee_id`'s work.
#[allow(clippy::too_many_arguments)]
pub async fn reviewer_assigned(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    reviewer_id: i64,
    reviewee_id: i64,
    due_in_past: bool,
    now: chrono::NaiveDateTime,
    overrides_only: bool,
) -> Result<bool, sqlx::Error> {
    if overrides_only {
        let visible: bool = sqlx::query_scalar(
            "SELECT EXISTS (
               SELECT 1 FROM public.assignment_overrides ao
               WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active'
                 AND COALESCE(ao.unassign_item, FALSE) = FALSE
                 AND (
                   ao.set_type = 'Course'
                   OR (ao.set_type = 'ADHOC' AND EXISTS (
                         SELECT 1 FROM public.assignment_override_students aos
                         WHERE aos.assignment_override_id = ao.id AND aos.user_id = $2
                           AND aos.workflow_state <> 'deleted'))
                   OR (ao.set_type = 'CourseSection' AND EXISTS (
                         SELECT 1 FROM public.enrollments e
                         WHERE e.course_id = $3 AND e.user_id = $2 AND e.course_section_id = ao.set_id
                           AND e.workflow_state <> 'deleted'))
                   OR (ao.set_type = 'Group' AND EXISTS (
                         SELECT 1 FROM public.group_memberships gm
                         WHERE gm.group_id = ao.set_id AND gm.user_id = $2
                           AND gm.workflow_state = 'accepted'))
                 ))",
        )
        .bind(assignment_id)
        .bind(reviewer_id)
        .bind(course_id)
        .fetch_one(pool)
        .await?;
        if !visible {
            return Ok(false);
        }
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.submissions s
           JOIN public.assessment_requests ar
             ON ar.assessor_asset_id = s.id AND ar.assessor_asset_type = 'Submission' AND ar.user_id = $3
           WHERE s.assignment_id = $1 AND s.user_id = $2 AND s.submission_type IS NOT NULL
             AND s.workflow_state <> 'deleted'
             AND (NOT $5 OR s.cached_due_date < $6)
             AND EXISTS (SELECT 1 FROM public.enrollments e
                         WHERE e.user_id = $2 AND e.course_id = $4 AND e.type = 'StudentEnrollment'
                           AND e.workflow_state IN ('active', 'invited', 'completed')))",
    )
    .bind(assignment_id)
    .bind(reviewer_id)
    .bind(reviewee_id)
    .bind(course_id)
    .bind(due_in_past)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// The `settings` YAML column of `plugin_settings` for `name`, if any row exists.
pub async fn plugin_setting_yaml(pool: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT settings FROM public.plugin_settings WHERE name = $1 ORDER BY id LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}
