//! Rows for `CalendarEventsApiController#public_feed` (`/feeds/calendars/:feed_code`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// `find_user_from_uuid`: a merged user's old uuid (`UserPastLtiId`) first, then `users.uuid`.
pub async fn user_id_for_feed_uuid(pool: &PgPool, uuid: &str) -> Result<Option<i64>, sqlx::Error> {
    let past: Option<i64> = sqlx::query_scalar(
        "SELECT u.id FROM public.user_past_lti_ids p JOIN public.users u ON u.id = p.user_id
         WHERE p.user_uuid = $1 ORDER BY p.id LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await?;
    if past.is_some() {
        return Ok(past);
    }
    sqlx::query_scalar("SELECT id FROM public.users WHERE uuid = $1 ORDER BY id LIMIT 1")
        .bind(uuid)
        .fetch_optional(pool)
        .await
}

/// `Course.where(uuid:).first`.
pub async fn course_id_for_uuid(pool: &PgPool, uuid: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM public.courses WHERE uuid = $1 ORDER BY id LIMIT 1")
        .bind(uuid)
        .fetch_optional(pool)
        .await
}

/// `(id, name, course_code)` per course.
pub async fn course_names(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, course_code FROM public.courses WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `(id, has_sub_assignments)` for `course.assignments.active` (STI type `Assignment`).
pub async fn course_active_assignment_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, has_sub_assignments FROM public.assignments
         WHERE context_type = 'Course' AND context_id = $1 AND type = 'Assignment'
           AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `SubAssignment.active.where(parent_assignment_id:)` ids.
pub async fn active_sub_assignment_ids(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.assignments
         WHERE type = 'SubAssignment' AND parent_assignment_id = ANY($1)
           AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// `assignment.discussion_topic&.reply_to_entry_required_count` per assignment id
/// (`has_one :discussion_topic, -> { where(root_topic_id: nil).order(:created_at) }`).
pub async fn reply_to_entry_required_counts(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (assignment_id) assignment_id, reply_to_entry_required_count
         FROM public.discussion_topics
         WHERE assignment_id = ANY($1) AND root_topic_id IS NULL
         ORDER BY assignment_id, created_at, id",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Users among `user_ids` in `context.users` (a course's non-deleted enrollments,
/// or a group's non-deleted memberships), with their names.
pub async fn context_user_names(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    let sql = match context_type {
        "Course" => {
            "SELECT u.id, u.name FROM public.users u WHERE u.id = ANY($2) AND EXISTS (
               SELECT 1 FROM public.enrollments e
               WHERE e.user_id = u.id AND e.course_id = $1 AND e.workflow_state <> 'deleted')"
        }
        _ => {
            "SELECT u.id, u.name FROM public.users u WHERE u.id = ANY($2) AND EXISTS (
               SELECT 1 FROM public.group_memberships m
               WHERE m.user_id = u.id AND m.group_id = $1 AND m.workflow_state <> 'deleted')"
        }
    };
    sqlx::query_as(sql)
        .bind(context_id)
        .bind(user_ids)
        .fetch_all(pool)
        .await
}

/// `AssetUserAccess.log(user, user, { code:, category: "calendar", group_code: "other" })`
/// with the user as context; `root_account_id` comes from the logged asset.
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_user_asset_access(
    pool: &PgPool,
    user_id: i64,
    asset_code: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let pool = pool.clone();
    let asset_code = asset_code.to_owned();
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let asset_code = asset_code.as_str();
        let existing: Option<(i64, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score FROM public.asset_user_accesses
             WHERE user_id = $1 AND context_id = $1 AND context_type = 'User' AND asset_code = $2
             ORDER BY id LIMIT 1",
        )
        .bind(user_id)
        .bind(asset_code)
        .fetch_optional(pool)
        .await?;
        if let Some((id, view_score)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses
                 SET view_score = $2, last_access = $3, updated_at = $3,
                     action_level = CASE WHEN action_level = 'participate' THEN action_level ELSE 'view' END
                 WHERE id = $1",
            )
            .bind(id)
            .bind(view_score.unwrap_or(0.0) + 1.0)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|_| crate::asset_access::record(id, false))
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses
                    (asset_code, asset_group_code, user_id, context_id, context_type,
                     last_access, created_at, updated_at, asset_category, view_score,
                     action_level, root_account_id)
                 VALUES ($1, 'other', $2, $2, 'User', $3, $3, $3, 'calendar', 1.0, 'view', $4) RETURNING id",
            )
            .bind(asset_code)
            .bind(scope.stored(user_id)?)
            .bind(now)
            .bind(scope.stored(root_account_id)?)
            .fetch_one(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|id| crate::asset_access::record(id, false))
        }
    })
    .await
}
