//! Reads for `discussion_topics#show` with nobody logged in.

use sqlx::PgPool;

/// The `courses.horizon_course` column (`horizon_course?` also needs the
/// account's `horizon_course_setting` flag).
pub async fn course_horizon_column(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let v: Option<Option<bool>> = sqlx::query_scalar("SELECT horizon_course FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?;
    Ok(v.flatten().unwrap_or(false))
}
