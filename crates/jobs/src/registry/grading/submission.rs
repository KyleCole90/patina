use super::{Env, JobError};

/// Course#refresh_content_participation_counts refreshes existing counters only.
pub(super) async fn refresh_counts(env: &Env<'_>, course: i64) -> Result<(), JobError> {
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, user_id, content_type FROM public.content_participation_counts
         WHERE context_type='Course' AND context_id=$1",
    )
    .bind(course)
    .fetch_all(env.pool)
    .await?;
    for (id, user, kind) in rows {
        let unread = if kind == "Submission" {
            canvas_db::submissions_rows::compute_unread_submission_count(env.pool, course, user).await?
        } else {
            0
        };
        sqlx::query(
            "UPDATE public.content_participation_counts SET unread_count=$2, updated_at=$3
             WHERE id=$1 AND unread_count IS DISTINCT FROM $2",
        )
        .bind(id)
        .bind(unread)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    }
    Ok(())
}
