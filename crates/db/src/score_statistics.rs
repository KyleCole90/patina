//! `ScoreStatisticsGenerator.update_score_statistics`, which
//! `GradeCalculator#update_score_statistics` runs after a course's final
//! scores are saved (inline, as `delay_if_production` does outside
//! production).

use chrono::NaiveDateTime;
use sqlx::PgPool;

use crate::grade_calculator::f64_to_dec;

// write-safety: a recomputation from the same rows; Rails' rerun writes the same statistics
pub async fn update(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let root_account_id: Option<i64> = sqlx::query_scalar("SELECT root_account_id FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?
        .flatten();
    update_assignment_score_statistics(pool, course_id, root_account_id, now).await?;
    update_course_score_statistic(pool, course_id, now).await
}

async fn update_assignment_score_statistics(
    pool: &PgPool,
    course_id: i64,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    // Rails reads the statistics, then writes each row through `to_json`
    // and `::DOUBLE PRECISION`, which round-trips a float exactly
    sqlx::query(
        "WITH want_assignments AS (
           SELECT a.id, a.created_at FROM assignments a
           WHERE a.context_id = $1 AND a.context_type = 'Course' AND a.workflow_state = 'published'
         ), interesting_submissions AS (
           SELECT s.assignment_id, s.user_id, s.score, a.created_at
           FROM submissions s JOIN want_assignments a ON s.assignment_id = a.id
           WHERE s.excused IS NOT true AND s.score IS NOT NULL AND s.workflow_state = 'graded'
         ), want_users AS (
           SELECT e.user_id FROM enrollments e
           WHERE e.type = 'StudentEnrollment' AND e.course_id = $1
             AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         ), stats AS (
           SELECT s.assignment_id AS id, MAX(s.score) AS max, MIN(s.score) AS min, AVG(s.score) AS avg,
                  percentile_cont(0.25) WITHIN GROUP (ORDER BY s.score) AS lower_q,
                  percentile_cont(0.5) WITHIN GROUP (ORDER BY s.score) AS median,
                  percentile_cont(0.75) WITHIN GROUP (ORDER BY s.score) AS upper_q,
                  COUNT(*) AS count
           FROM interesting_submissions s
           WHERE s.user_id IN (SELECT user_id FROM want_users)
           GROUP BY s.assignment_id
           ORDER BY MIN(s.created_at)
         )
         INSERT INTO score_statistics
           (assignment_id, maximum, minimum, mean, lower_q, median, upper_q, count, created_at, updated_at, root_account_id)
         SELECT id, max, min, avg, lower_q, median, upper_q, count::int, $2, $2, $3 FROM stats
         ON CONFLICT (assignment_id) DO UPDATE SET
           minimum = excluded.minimum, maximum = excluded.maximum, mean = excluded.mean,
           lower_q = excluded.lower_q, median = excluded.median, upper_q = excluded.upper_q,
           count = excluded.count, updated_at = excluded.updated_at, root_account_id = excluded.root_account_id
         WHERE score_statistics.minimum IS DISTINCT FROM excluded.minimum OR
           score_statistics.maximum IS DISTINCT FROM excluded.maximum OR
           score_statistics.mean IS DISTINCT FROM excluded.mean OR
           score_statistics.lower_q IS DISTINCT FROM excluded.lower_q OR
           score_statistics.median IS DISTINCT FROM excluded.median OR
           score_statistics.upper_q IS DISTINCT FROM excluded.upper_q OR
           score_statistics.count IS DISTINCT FROM excluded.count OR
           score_statistics.root_account_id IS DISTINCT FROM excluded.root_account_id",
    )
    .bind(scope.stored(course_id)?)
    .bind(now)
    .bind(scope.stored_opt(root_account_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

async fn update_course_score_statistic(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    // one enrollment per user (the first by id), then its course score
    let scores: Vec<Option<f64>> = sqlx::query_scalar(
        "SELECT sc.current_score FROM (
           SELECT DISTINCT ON (user_id) id FROM public.enrollments
           WHERE type = 'StudentEnrollment' AND type <> 'StudentViewEnrollment'
             AND course_id = $1 AND workflow_state IN ('active', 'invited')
           ORDER BY user_id, id
         ) e JOIN public.scores sc ON sc.enrollment_id = e.id AND sc.course_score",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let scores: Vec<f64> = scores.into_iter().flatten().collect();
    if scores.is_empty() {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query("DELETE FROM course_score_statistics WHERE course_id = $1")
            .bind(scope.stored(course_id)?)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        return Ok(());
    }
    let Some(average) = average_round2(&scores) else {
        return Ok(());
    };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
        "INSERT INTO course_score_statistics (course_id, average, score_count, created_at, updated_at)
         VALUES ($1, $2::numeric, $3, $4, $4)
         ON CONFLICT (course_id) DO UPDATE SET
           average = excluded.average, score_count = excluded.score_count, updated_at = excluded.updated_at
         WHERE course_score_statistics.average IS DISTINCT FROM excluded.average OR
           course_score_statistics.score_count IS DISTINCT FROM excluded.score_count",
    )
    .bind(scope.stored(course_id)?)
    .bind(average)
    .bind(scores.len() as i32)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; Ok(__r) }
    .map(drop)
}

/// `(scores.sum(&:to_d) / count).round(2)` as decimal text, or `None` past
/// the column's `±999_999.99` guard.
fn average_round2(scores: &[f64]) -> Option<String> {
    let sum: i128 = scores.iter().map(|s| f64_to_dec(*s)).sum();
    // the sum is scaled by 10^20; hundredths are sum / (count * 10^18)
    let den = scores.len() as i128 * 1_000_000_000_000_000_000;
    let q = sum.abs() / den;
    let r = sum.abs() % den;
    let hundredths = if r * 2 >= den { q + 1 } else { q };
    // BigDecimal's guard compares the unrounded average
    let over = sum.abs() > 99_999_999 * den || (sum.abs() == 99_999_999 * den && r > 0);
    if over {
        return None;
    }
    let sign = if sum < 0 && hundredths != 0 { "-" } else { "" };
    Some(format!("{sign}{}.{:02}", hundredths / 100, hundredths % 100))
}

#[cfg(test)]
mod tests {
    #[test]
    fn rounds_half_up() {
        assert_eq!(super::average_round2(&[80.0, 85.0, 90.0]).as_deref(), Some("85.00"));
        assert_eq!(super::average_round2(&[66.665, 66.665]).as_deref(), Some("66.67"));
        assert_eq!(super::average_round2(&[-1.005]).as_deref(), Some("-1.01"));
        assert_eq!(super::average_round2(&[1_000_000.0]), None);
    }
}
