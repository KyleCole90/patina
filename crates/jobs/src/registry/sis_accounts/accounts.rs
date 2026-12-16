use super::{Env, JobError, update_associations};

/// Account#update_account_associations. Root accounts use all_courses.
/// Subaccounts include courses still linked to the old parent through
/// the course-level (nil section) association after a move.
pub(super) async fn rebuild(env: &Env<'_>, account: i64) -> Result<(), JobError> {
    let root: bool = sqlx::query_scalar("SELECT root_account_id = 0 FROM accounts WHERE id = $1")
        .bind(account)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let courses: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM courses WHERE CASE WHEN $2 THEN root_account_id = $1
           ELSE account_id = $1 OR id IN (SELECT course_id FROM course_account_associations
                WHERE account_id = $1 AND course_section_id IS NULL) END ORDER BY id",
    )
    .bind(account)
    .bind(root)
    .fetch_all(env.pool)
    .await?;
    let (_, mut users) = course_associations(env, &courses).await?;
    let associated: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM user_account_associations WHERE account_id = $1
         UNION SELECT user_id FROM pseudonyms WHERE $2 AND account_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(account)
    .bind(root)
    .fetch_all(env.pool)
    .await?;
    users.extend(associated);
    update_associations(env, users, false).await
}

/// Rebuild the course and section chains, returning changed courses and
/// the users whose derived memberships now need to be refreshed.
async fn course_associations(env: &Env<'_>, courses: &[i64]) -> Result<(Vec<i64>, Vec<i64>), JobError> {
    let mut changed_courses = Vec::new();
    let mut users = Vec::new();
    for batch in courses.chunks(500) {
        let mut tx = env.pool.begin().await?;
        // A cross-listed section inherits both account chains. Choose
        // the shortest path when the chains meet, as User.calculate_account_associations_from_accounts does.
        let changed: Vec<i64> = sqlx::query_scalar(
            "WITH RECURSIVE starts AS (
                 SELECT c.id AS course_id, s.id AS section_id, c.account_id
                 FROM courses c JOIN course_sections s ON s.course_id = c.id
                 WHERE c.id = ANY($1) AND s.workflow_state = 'active'
                 UNION ALL
                 SELECT s.course_id, s.id, c.account_id FROM course_sections s
                 JOIN courses c ON c.id = s.nonxlist_course_id
                 WHERE s.course_id = ANY($1) AND s.workflow_state = 'active'
                 UNION ALL SELECT id, NULL, account_id FROM courses WHERE id = ANY($1)
             ), paths AS (
                 SELECT course_id, section_id, account_id, 0 AS depth, ARRAY[account_id] AS path FROM starts
                 UNION ALL
                 SELECT p.course_id, p.section_id, a.parent_account_id, p.depth + 1, p.path || a.parent_account_id
                 FROM paths p JOIN accounts a ON a.id = p.account_id
                 WHERE a.root_account_id <> 0 AND a.parent_account_id IS NOT NULL AND NOT a.parent_account_id = ANY(p.path)
             ), wanted AS (
                 SELECT p.course_id, p.section_id, p.account_id, min(p.depth) AS depth,
                        COALESCE(NULLIF(a.root_account_id,0),a.id) AS root
                 FROM paths p JOIN accounts a ON a.id = p.account_id
                 GROUP BY p.course_id, p.section_id, p.account_id, a.id
             ), removed AS (
                 DELETE FROM course_account_associations x WHERE x.course_id = ANY($1)
                 AND NOT EXISTS (SELECT FROM wanted w WHERE w.course_id = x.course_id
                     AND w.section_id IS NOT DISTINCT FROM x.course_section_id AND w.account_id = x.account_id)
                 RETURNING course_id
             ), adjusted AS (
                 UPDATE course_account_associations x SET depth = w.depth FROM wanted w
                 WHERE w.course_id = x.course_id AND w.section_id IS NOT DISTINCT FROM x.course_section_id
                   AND w.account_id = x.account_id AND x.depth <> w.depth RETURNING x.course_id
             ), added AS (
                 INSERT INTO course_account_associations
                    (course_id, course_section_id, account_id, depth, root_account_id, created_at, updated_at)
                 SELECT course_id, section_id, account_id, depth, root, $2, $2 FROM wanted w
                 WHERE NOT EXISTS (SELECT FROM course_account_associations x WHERE w.course_id = x.course_id
                     AND w.section_id IS NOT DISTINCT FROM x.course_section_id AND w.account_id = x.account_id)
                 ORDER BY course_id, section_id, depth, account_id RETURNING course_id
             ) SELECT course_id FROM removed UNION SELECT course_id FROM adjusted UNION SELECT course_id FROM added")
            .bind(batch).bind(env.now()).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        let enrolled: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM enrollments WHERE course_id = ANY($1) AND workflow_state <> 'deleted'",
        )
        .bind(&changed)
        .fetch_all(env.pool)
        .await?;
        users.extend(enrolled);
        changed_courses.extend(changed);
    }
    Ok((changed_courses, users))
}

pub async fn update_course_associations(
    env: &Env<'_>, courses: &[i64], skip_users: bool,
) -> Result<Vec<i64>, JobError> {
    let (changed, users) = course_associations(env, courses).await?;
    if !skip_users && !users.is_empty() {
        update_associations(env, users, false).await?;
    }
    Ok(changed)
}
