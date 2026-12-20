//! Postgres queries for the wave 30 GraphQL resolvers
//! (`web-graphql` `routes/graphql/ops_w30`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The assignment columns `legacyNode(type: Assignment)` and
/// `submissionsConnection` read.
#[derive(Clone, Debug, FromRow)]
pub struct W30Assignment {
    pub id: i64,
    pub type_name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub title: Option<String>,
    pub anonymous_grading: bool,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub anonymous_peer_reviews: bool,
    pub settings: Option<String>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub submission_types: Option<String>,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: Option<bool>,
}

pub async fn assignment(pool: &PgPool, id: i64) -> Result<Option<W30Assignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, type AS type_name, context_type, context_id, title,
                COALESCE(anonymous_grading, FALSE) AS anonymous_grading,
                COALESCE(moderated_grading, FALSE) AS moderated_grading, grades_published_at,
                COALESCE(anonymous_peer_reviews, FALSE) AS anonymous_peer_reviews, settings::text AS settings,
                points_possible::float8 AS points_possible, grading_type, submission_types, group_category_id,
                grade_group_students_individually
         FROM assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct W30Submission {
    pub id: i64,
    pub user_id: i64,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub workflow_state: String,
    pub user_name: Option<String>,
    pub attempt: Option<i32>,
    pub excused: Option<bool>,
    pub submission_type: Option<String>,
    pub grade_matches_current_submission: Option<bool>,
}

/// `SubmissionSearch#search` over `assignment.all_submissions` with a states
/// filter, for `users`, ordered by `user_id` (or `anonymous_id COLLATE "C"`
/// when the assignment anonymizes students).
pub async fn assignment_submissions(
    pool: &PgPool,
    assignment_id: i64,
    states: &[&str],
    users: &[i64],
    anonymous_order: bool,
) -> Result<Vec<W30Submission>, sqlx::Error> {
    let order = if anonymous_order { r#"s.anonymous_id COLLATE "C""# } else { "s.user_id" };
    sqlx::query_as(&format!(
        "SELECT s.id, s.user_id, s.grade, s.score, s.workflow_state, u.name AS user_name,
                s.attempt, s.excused, s.submission_type, s.grade_matches_current_submission
         FROM submissions s LEFT JOIN users u ON u.id = s.user_id
         WHERE s.assignment_id = $1 AND s.workflow_state = ANY($2) AND s.user_id = ANY($3)
         ORDER BY {order}"
    ))
    .bind(assignment_id)
    .bind(states)
    .bind(users)
    .fetch_all(pool)
    .await
}

/// `NotificationPolicyOverride.find_all_for(user, [course], channel: cc)`.
pub async fn course_overrides(
    pool: &PgPool,
    cc_id: i64,
    course_id: i64,
) -> Result<Vec<crate::graphql_notif_prefs::Policy>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, notification_id, communication_channel_id, frequency, created_at, updated_at
         FROM notification_policy_overrides
         WHERE communication_channel_id = $1 AND context_id = $2 AND context_type = 'Course'",
    )
    .bind(cc_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `NotificationPolicyOverride.enabled_for(user, course)`: no context-wide
/// override (no notification) of the user's channels is disabled.
pub async fn course_notifications_enabled(pool: &PgPool, user_id: i64, course_id: i64) -> Result<bool, sqlx::Error> {
    let disabled: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM notification_policy_overrides o
           JOIN communication_channels cc ON cc.id = o.communication_channel_id
           WHERE cc.user_id = $1 AND o.context_id = $2 AND o.context_type = 'Course'
             AND o.notification_id IS NULL AND o.workflow_state = 'disabled')",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(!disabled)
}

/// `NotificationPolicyOverride.enable_for_context(user, course, enable:)`,
/// on the user's shard.
pub async fn enable_course_notifications(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
    enable: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query(
        "INSERT INTO notification_policy_overrides
           (context_id, context_type, communication_channel_id, workflow_state, created_at, updated_at)
         SELECT $2, 'Course', cc.id, $3, $4, $4 FROM communication_channels cc
         WHERE cc.user_id = $1 ORDER BY cc.position ASC
         ON CONFLICT (context_id, context_type, communication_channel_id) WHERE notification_id IS NULL
         DO UPDATE SET workflow_state = excluded.workflow_state, updated_at = excluded.updated_at
         WHERE notification_policy_overrides.workflow_state <> excluded.workflow_state",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(course_id)?)
    .bind(if enable { "active" } else { "disabled" })
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// One step of `NotificationPolicyOverride.create_or_update_for`: the
/// channel's override of `notification_id` in the course gets `frequency`
/// (on the channel's shard).
pub async fn set_course_override(
    pool: &PgPool,
    cc_id: i64,
    notification_id: i64,
    course_id: i64,
    frequency: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, cc_id).await?;
    let (cc, notification, course) = (scope.stored(cc_id)?, notification_id, scope.stored(course_id)?);
    let found: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, frequency FROM notification_policy_overrides
         WHERE communication_channel_id = $1 AND notification_id = $2 AND context_id = $3 AND context_type = 'Course'
         ORDER BY id LIMIT 1",
    )
    .bind(cc)
    .bind(notification)
    .bind(course)
    .fetch_optional(&mut *scope.tx)
    .await?;
    match found {
        Some((_, Some(f))) if f == frequency => {}
        Some((id, _)) => {
            sqlx::query("UPDATE notification_policy_overrides SET frequency = $2, updated_at = $3 WHERE id = $1")
                .bind(id)
                .bind(frequency)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
        }
        None => {
            sqlx::query(
                "INSERT INTO notification_policy_overrides
                   (context_type, context_id, communication_channel_id, notification_id, workflow_state, frequency, created_at, updated_at)
                 VALUES ('Course', $1, $2, $3, 'active', $4, $5, $5)",
            )
            .bind(course)
            .bind(cc)
            .bind(notification)
            .bind(frequency)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    scope.tx.commit().await
}

/// `user.get_preference(:send_scores_in_emails_override, sub_key)` when the
/// preference is external: the row's YAML value.
pub async fn preference_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM user_preference_values WHERE user_id = $1 AND key = $2 AND sub_key = $3")
        .bind(user_id)
        .bind(key)
        .bind(sub_key)
        .fetch_optional(pool)
        .await
}

/// `Course.find(id)`: its name and root account.
pub async fn course_name_root(pool: &PgPool, id: i64) -> Result<Option<(Option<String>, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT name, root_account_id FROM courses WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Assignment#rubric_association` (the first `grading` association by
/// `created_at`) per assignment, as `(assignment_id, id, active)`.
pub async fn grading_rubric_associations(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (association_id) association_id, id, workflow_state = 'active'
         FROM rubric_associations
         WHERE association_type = 'Assignment' AND association_id = ANY($1) AND purpose = 'grading'
         ORDER BY association_id, created_at, id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// `assignments.rubric_self_assessment_enabled` as stored (nullable).
pub async fn rubric_self_assessment_enabled(pool: &PgPool, assignment_id: i64) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar("SELECT rubric_self_assessment_enabled FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `AssignmentRubricAssessmentsCountLoader`: assessments on the
/// assignment's rubric associations by users with a submission and an
/// active or completed student enrollment in its course.
pub async fn rubric_assessments_count(pool: &PgPool, assignment_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(ra.id) FROM rubric_assessments ra
         JOIN rubric_associations rassoc ON rassoc.id = ra.rubric_association_id
         JOIN assignments a ON a.id = rassoc.association_id
         WHERE rassoc.association_type = 'Assignment' AND rassoc.association_id = $1
           AND EXISTS (SELECT 1 FROM submissions s WHERE s.assignment_id = rassoc.association_id AND s.user_id = ra.user_id)
           AND EXISTS (SELECT 1 FROM enrollments e WHERE e.user_id = ra.user_id AND e.course_id = a.context_id
                         AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                         AND e.workflow_state IN ('active', 'completed'))",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}
