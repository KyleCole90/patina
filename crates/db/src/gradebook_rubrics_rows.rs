//! Queries for `gradebooks#grading_rubrics` (`Context#rubric_contexts` and
//! `Context.sorted_rubrics`, legacy branch).

use sqlx::{Error, PgPool};

/// `user.participating_instructor_course_with_concluded_ids`:
/// `of_instructor_type.current_and_concluded.not_inactive_by_date`.
pub async fn instructor_course_ids_with_concluded(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id FROM enrollments e \
         JOIN courses c ON c.id = e.course_id \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.user_id = $1 AND e.type IN ('TeacherEnrollment', 'TaEnrollment') \
           AND ((e.workflow_state = 'active' AND c.workflow_state <> 'deleted') \
                OR e.workflow_state = 'completed') \
           AND es.restricted_access = false \
           AND es.state IN ('active', 'invited', 'completed', 'pending_invited', 'pending_active')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// The account and its ancestors.
pub async fn account_and_ancestor_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE t(id, parent) AS ( \
           SELECT id, parent_account_id FROM accounts WHERE id = $1 \
           UNION SELECT a.id, a.parent_account_id FROM accounts a JOIN t ON a.id = t.parent) \
         SELECT id FROM t",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// `(rubric_id, context_type, context_id)` of active bookmarked associations
/// to active rubrics in `codes`, unordered like Rails.
pub async fn bookmarked_associations(
    pool: &PgPool,
    codes: &[String],
) -> Result<Vec<(i64, String, i64)>, Error> {
    sqlx::query_as(
        "SELECT ra.rubric_id, ra.context_type, ra.context_id FROM rubric_associations ra \
         JOIN rubrics r ON r.id = ra.rubric_id \
         WHERE ra.workflow_state <> 'deleted' AND ra.bookmarked = true \
           AND ra.context_code = ANY($1) AND r.workflow_state = 'active'",
    )
    .bind(codes)
    .fetch_all(pool)
    .await
}

/// Same scope for one code, with `row_to_json` of the association and the
/// rubric: `(rubric_id, association json, rubric json, rubric context_type,
/// rubric context_id, rubric title)`.
pub async fn bookmarked_association_records(
    pool: &PgPool,
    code: &str,
) -> Result<Vec<(i64, String, String, String, i64, Option<String>)>, Error> {
    sqlx::query_as(
        "SELECT ra.rubric_id, row_to_json(ra)::text, row_to_json(r)::text, \
                r.context_type, r.context_id, r.title \
         FROM rubric_associations ra JOIN rubrics r ON r.id = ra.rubric_id \
         WHERE ra.workflow_state <> 'deleted' AND ra.bookmarked = true \
           AND ra.context_code = $1 AND r.workflow_state = 'active'",
    )
    .bind(code)
    .fetch_all(pool)
    .await
}

/// `context.short_name`: a course's `course_code`, an account's `name`.
/// `None` when the row is missing.
pub async fn context_short_name(
    pool: &PgPool,
    context_type: &str,
    id: i64,
) -> Result<Option<Option<String>>, Error> {
    let sql = match context_type {
        "Course" => "SELECT course_code FROM courses WHERE id = $1",
        _ => "SELECT name FROM accounts WHERE id = $1",
    };
    sqlx::query_scalar(sql).bind(id).fetch_optional(pool).await
}

/// Indices of `keys` in numeric ICU root order (`Canvas::ICU.collate_by`),
/// nil last.
pub async fn icu_numeric_order(
    pool: &PgPool,
    keys: &[Option<String>],
) -> Result<Vec<usize>, Error> {
    let idxs: Vec<i32> = (0..keys.len() as i32).collect();
    let ordered: Vec<i32> = sqlx::query_scalar(
        "SELECT i FROM unnest($1::int4[], $2::text[]) AS t(i, k) \
         ORDER BY k COLLATE public.\"und-u-kn-true\" NULLS LAST, i",
    )
    .bind(&idxs)
    .bind(keys)
    .fetch_all(pool)
    .await?;
    Ok(ordered.into_iter().map(|i| i as usize).collect())
}
