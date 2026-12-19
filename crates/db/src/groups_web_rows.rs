//! Lookups for the context-scoped group web routes
//! (`/courses/:course_id/groups/:id`, `/accounts/:account_id/groups/:id`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// Inserts a `group_and_membership_importers` row (`workflow_state = 'active'`).
pub async fn insert_group_importer(
    pool: &PgPool,
    group_category_id: Option<i64>,
    course_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id.unwrap_or(0)).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO group_and_membership_importers
            (group_category_id, course_id, workflow_state, created_at, updated_at)
         VALUES ($1, $2, 'active', $3, $3)
         RETURNING id",
    )
    .bind(scope.stored_opt(group_category_id)?)
    .bind(scope.stored_opt(course_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Sets `completion` on a newly inserted `progresses` row.
pub async fn set_progress_completion(
    conn: &mut sqlx::PgConnection,
    id: i64,
    completion: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE progresses SET completion = $2 WHERE id = $1")
        .bind(id)
        .bind(completion)
        .execute(conn)
        .await?;
    Ok(())
}

/// Sets `attachment_id` on a `group_and_membership_importers` row.
pub async fn set_group_importer_attachment(
    pool: &PgPool,
    id: i64,
    attachment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE group_and_membership_importers
         SET attachment_id = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(scope.stored(attachment_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `(context_type, context_id)` of a group, any workflow state.
pub async fn group_context(pool: &PgPool, group_id: i64) -> Result<Option<(String, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id FROM groups WHERE id = $1")
        .bind(group_id)
        .fetch_optional(pool)
        .await
}

/// `groups#show`'s `@group.deleted?`, `non_collaborative?` and
/// `@group.context` (its type and id, when that row exists).
pub async fn group_show_state(pool: &PgPool, group_id: i64) -> Result<Option<(String, bool, Option<(String, i64)>)>, sqlx::Error> {
    let row: Option<(String, bool, String, i64, bool)> = sqlx::query_as(
        "SELECT g.workflow_state, COALESCE(g.non_collaborative, false), g.context_type, g.context_id,
                CASE g.context_type
                  WHEN 'Course' THEN EXISTS (SELECT 1 FROM courses c WHERE c.id = g.context_id)
                  WHEN 'Account' THEN EXISTS (SELECT 1 FROM accounts a WHERE a.id = g.context_id)
                  ELSE false END
         FROM groups g WHERE g.id = $1",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(state, non_collab, t, id, exists)| (state, non_collab, exists.then_some((t, id)))))
}

/// Active account and the first account user for `@context_membership.feed_code`.
pub async fn account_membership(pool: &PgPool, account_id: i64, user_id: i64) -> Result<(bool, Option<i64>), sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE((SELECT workflow_state = 'active' FROM accounts WHERE id = $1), false),
                (SELECT id FROM account_users WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active' ORDER BY id LIMIT 1)",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Non-deleted users with a non-deleted membership in `group_id` (`Group#users`).
pub async fn group_member_rows(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.sortable_name, COALESCE(NULLIF(u.short_name, ''), u.name)
         FROM users u
         JOIN group_memberships gm ON gm.user_id = u.id
         WHERE gm.group_id = $1 AND gm.workflow_state <> 'deleted'
           AND u.workflow_state <> 'deleted'
         ORDER BY gm.id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

/// Active student enrollments' sections for `user_ids` in `course_id` (`User#sections_for_course`).
pub async fn student_sections_for_course_users(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64, Option<String>)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT e.user_id, cs.id, cs.name
         FROM enrollments e
         JOIN course_sections cs ON cs.id = e.course_section_id
         WHERE e.course_id = $1 AND e.user_id = ANY($2)
           AND e.type = 'StudentEnrollment' AND e.workflow_state = 'active'
         ORDER BY e.id ASC",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active groups in a `group_category_id`.
pub async fn active_group_ids_in_category(pool: &PgPool, category_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM groups WHERE group_category_id = $1 AND workflow_state = 'available'",
    )
    .bind(category_id)
    .fetch_all(pool)
    .await
}

/// `get_user_section_ids`: `course.enrollments.active_or_pending.where(user:)`'s sections.
pub async fn user_section_ids(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT course_section_id FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND course_section_id IS NOT NULL
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Course#users_not_in_groups` ordered by
/// `User.sortable_name_order_by_clause("users")` (`collation` is
/// `best_unicode_collation_key`'s, a fixed name), with
/// `where(enrollments: { course_section_id: sections })` when given.
pub async fn course_unassigned_members(
    pool: &PgPool,
    course_id: i64,
    group_ids: &[i64],
    sections: Option<&[i64]>,
    collation: &'static str,
) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT DISTINCT u.id, u.sortable_name, COALESCE(NULLIF(u.short_name, ''), u.name), (u.sortable_name COLLATE public.\"{collation}\") AS sort_key
         FROM users u
         JOIN enrollments e ON e.user_id = u.id
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.type = 'StudentEnrollment'
           AND e.workflow_state IN ('active', 'invited', 'creation_pending')
           AND (es.state IS NULL OR es.state NOT IN ('completed', 'deleted', 'inactive', 'rejected'))
           AND (cardinality($2::bigint[]) = 0 OR NOT EXISTS (
               SELECT 1 FROM group_memberships gm
               WHERE gm.user_id = u.id AND gm.workflow_state <> 'deleted' AND gm.group_id = ANY($2)
           ))
           AND ($3::bigint[] IS NULL OR e.course_section_id = ANY($3))
         ORDER BY sort_key ASC, u.id ASC",
    ))
    .bind(course_id)
    .bind(group_ids)
    .bind(sections)
    .fetch_all(pool)
    .await
    .map(|rows: Vec<(i64, Option<String>, Option<String>, Option<String>)>| {
        rows.into_iter().map(|(id, sn, sh, _)| (id, sn, sh)).collect()
    })
}

/// How many rows `Account#users_not_in_groups` has (`users.total_entries`; no
/// `distinct`, so one per association row).
pub async fn account_unassigned_member_count(
    pool: &PgPool,
    account_id: i64,
    group_ids: &[i64],
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM users u
            JOIN user_account_associations uaa ON uaa.user_id = u.id
            WHERE u.workflow_state NOT IN ('deleted')
              AND uaa.account_id = $1
              AND (cardinality($2::bigint[]) = 0 OR NOT EXISTS (
                  SELECT 1 FROM group_memberships gm
                  WHERE gm.user_id = u.id AND gm.workflow_state <> 'deleted' AND gm.group_id = ANY($2)
              ))",
    )
    .bind(account_id)
    .bind(group_ids)
    .fetch_one(pool)
    .await
}

/// Find a non-deleted `group_memberships` row by `group_id` and `uuid`.
pub async fn find_group_membership_by_uuid(
    pool: &PgPool,
    group_id: i64,
    uuid: &str,
) -> Result<Option<crate::groups_collab_store::GroupMembershipRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, group_id, workflow_state, created_at, updated_at, user_id, uuid,
                sis_batch_id, moderator, root_account_id
         FROM group_memberships
         WHERE group_id = $1 AND uuid = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(group_id)
    .bind(uuid)
    .fetch_optional(pool)
    .await
}
