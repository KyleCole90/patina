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
pub async fn reviewer_assigned(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    reviewer_id: i64,
    reviewee_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.submissions s
           JOIN public.assessment_requests ar
             ON ar.assessor_asset_id = s.id AND ar.assessor_asset_type = 'Submission' AND ar.user_id = $3
           WHERE s.assignment_id = $1 AND s.user_id = $2 AND s.submission_type IS NOT NULL
             AND s.workflow_state <> 'deleted'
             AND EXISTS (SELECT 1 FROM public.enrollments e
                         WHERE e.user_id = $2 AND e.course_id = $4 AND e.type = 'StudentEnrollment'
                           AND e.workflow_state IN ('active', 'invited', 'completed')))",
    )
    .bind(assignment_id)
    .bind(reviewer_id)
    .bind(reviewee_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// A `plugin_settings` row for `name`, whatever its state.
pub async fn plugin_setting_exists(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.plugin_settings WHERE name = $1)")
        .bind(name)
        .fetch_one(pool)
        .await
}
