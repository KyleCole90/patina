//! `@current_user.current_groups` for the files page, as Rails reads it.

use sqlx::{PgPool, Row};

/// A group the user belongs to: `Group#context`, `name`, `root_account_id`.
pub struct CurrentGroup {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub root_account_id: Option<i64>,
}

/// `User#current_groups`: Rails' query word for word, with no `ORDER BY`,
/// so Postgres returns the rows in the order Rails gets them.
/// `only`: `only_contexts`' group ids (`where(id: group_ids)`).
pub async fn current_groups(pool: &PgPool, user_id: i64, only: Option<&[i64]>) -> Result<Vec<CurrentGroup>, sqlx::Error> {
    let filter = if only.is_some() { r#" AND "groups"."id" = ANY($2)"# } else { "" };
    let sql = format!(
        r#"SELECT "groups".* FROM "public"."groups" INNER JOIN "public"."group_memberships" ON "groups"."id" = "group_memberships"."group_id" WHERE "group_memberships"."user_id" = $1 AND "groups"."non_collaborative" = FALSE AND (group_memberships.workflow_state = 'accepted' AND groups.workflow_state <> 'deleted') AND (groups.workflow_state <> 'deleted'){filter}"#
    );
    let q = sqlx::query(&sql).bind(user_id);
    let rows = match only {
        Some(ids) => q.bind(ids).fetch_all(pool).await?,
        None => q.fetch_all(pool).await?,
    };
    rows.iter()
        .map(|r| {
            Ok(CurrentGroup {
                id: r.try_get("id")?,
                name: r.try_get("name")?,
                context_type: r.try_get("context_type")?,
                context_id: r.try_get("context_id")?,
                root_account_id: r.try_get("root_account_id")?,
            })
        })
        .collect()
}
