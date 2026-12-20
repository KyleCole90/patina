//! Account-scoped institutional tag writes.
use super::*;
use sqlx::Error;

#[derive(FromRow)]
pub struct Tag {
    pub id: i64,
    pub category_id: Option<i64>,
    pub name: String,
    pub description: Option<String>,
    pub stuck_sis_fields: Option<String>,
    pub workflow_state: String,
}

pub async fn find(pool: &PgPool, root: i64, category: bool, id: i64) -> Result<Option<Tag>, Error> {
    let sql = if category {
        "SELECT id, NULL::bigint AS category_id, name, description, stuck_sis_fields, workflow_state
         FROM institutional_tag_categories WHERE account_id = $1 AND id = $2"
    } else {
        "SELECT id, category_id, name, description, stuck_sis_fields, workflow_state
         FROM institutional_tags WHERE root_account_id = $1 AND id = $2"
    };
    sqlx::query_as(sql)
        .bind(root)
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn count(pool: &PgPool, root: i64, category_id: Option<i64>) -> Result<i64, Error> {
    let (sql, key) = match category_id {
        Some(id) => (
            "SELECT COUNT(*) FROM institutional_tags WHERE category_id = $1 AND workflow_state = 'active'",
            id,
        ),
        None => (
            "SELECT COUNT(*) FROM institutional_tag_categories WHERE root_account_id = $1 AND workflow_state = 'active'",
            root,
        ),
    };
    sqlx::query_scalar(sql).bind(key).fetch_one(pool).await
}

pub async fn duplicate(pool: &PgPool, root: i64, row: &Tag) -> Result<bool, Error> {
    let sql = if row.category_id.is_none() {
        "SELECT EXISTS(SELECT FROM institutional_tag_categories WHERE root_account_id = $1
         AND id <> $2 AND workflow_state = 'active' AND lower(name) = lower($3))"
    } else {
        "SELECT EXISTS(SELECT FROM institutional_tags WHERE root_account_id = $1
         AND id <> $2 AND workflow_state = 'active' AND lower(name) = lower($3))"
    };
    sqlx::query_scalar(sql)
        .bind(root)
        .bind(row.id)
        .bind(&row.name)
        .fetch_one(pool)
        .await
}

pub async fn save(
    conn: &mut PgConnection,
    root: i64,
    row: &Tag,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    let sql = match (row.id, row.category_id) {
        (0,None) => "INSERT INTO institutional_tag_categories (name,description,stuck_sis_fields,workflow_state,created_at,updated_at,account_id,root_account_id)
            VALUES ($1,$2,$3,$4,$5,$5,$6,$6) RETURNING id",
        (0,Some(_)) => "INSERT INTO institutional_tags (name,description,stuck_sis_fields,workflow_state,created_at,updated_at,root_account_id,category_id)
            VALUES ($1,$2,$3,$4,$5,$5,$6,$7) RETURNING id",
        (_,None) => "UPDATE institutional_tag_categories SET name=$1,description=$2,stuck_sis_fields=$3,workflow_state=$4,updated_at=$5
            WHERE account_id=$6 AND id=$7 RETURNING id",
        (_,Some(_)) => "UPDATE institutional_tags SET name=$1,description=$2,stuck_sis_fields=$3,workflow_state=$4,updated_at=$5,category_id=$7
            WHERE root_account_id=$6 AND id=$8 RETURNING id",
    };
    let mut query = sqlx::query_scalar(sql)
        .bind(&row.name)
        .bind(&row.description)
        .bind(&row.stuck_sis_fields)
        .bind(&row.workflow_state)
        .bind(now)
        .bind(root);
    if let Some(category) = row.category_id {
        query = query.bind(category);
    }
    if row.id != 0 {
        query = query.bind(row.id);
    }
    query.fetch_one(conn).await
}

pub async fn cascade(
    conn: &mut PgConnection,
    category: bool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let ids: Vec<i64> = if category {
        sqlx::query_scalar(
            "SELECT id FROM institutional_tags WHERE category_id=$1 AND workflow_state='active'",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?
    } else {
        vec![id]
    };
    sqlx::query(
        "UPDATE institutional_tag_associations SET workflow_state='deleted',updated_at=$2
        WHERE institutional_tag_id=ANY($1) AND workflow_state='active'",
    )
    .bind(&ids)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    if category {
        sqlx::query(
            "UPDATE institutional_tags SET workflow_state='deleted',updated_at=$2
            WHERE id=ANY($1) AND workflow_state='active'",
        )
        .bind(&ids)
        .bind(now)
        .execute(conn)
        .await?;
    }
    Ok(())
}

#[derive(FromRow)]
pub struct Association {
    pub id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub workflow_state: String,
}

pub async fn membership(
    pool: &PgPool,
    root: i64,
    tag: i64,
    user: i64,
    remove: bool,
    now: NaiveDateTime,
) -> Result<Option<Association>, Error> {
    let current = sqlx::query_as::<_,Association>(
        "SELECT id, created_at, updated_at, workflow_state FROM institutional_tag_associations
         WHERE root_account_id=$1 AND institutional_tag_id=$2 AND user_id=$3 AND ($4=false OR workflow_state='active') LIMIT 1"
    ).bind(root).bind(tag).bind(user).bind(remove).fetch_optional(pool).await?;
    if let Some(mut row) = current {
        let state = if remove { "deleted" } else { "active" };
        if row.workflow_state != state {
            sqlx::query("UPDATE institutional_tag_associations SET workflow_state=$2,updated_at=$3 WHERE id=$1")
                .bind(row.id).bind(state).bind(now).execute(pool).await?;
            row.workflow_state = state.into();
            row.updated_at = now;
        }
        Ok(Some(row))
    } else if remove {
        Ok(None)
    } else {
        sqlx::query_as(
            "INSERT INTO institutional_tag_associations
            (root_account_id,institutional_tag_id,user_id,workflow_state,created_at,updated_at)
            VALUES ($1,$2,$3,'active',$4,$4) RETURNING id,created_at,updated_at,workflow_state",
        )
        .bind(root)
        .bind(tag)
        .bind(user)
        .bind(now)
        .fetch_one(pool)
        .await
        .map(Some)
    }
}

pub async fn active_ids(pool: &PgPool, root: i64, categories: bool) -> Result<Vec<i64>, Error> {
    let sql = if categories {
        "SELECT id FROM institutional_tag_categories
         WHERE account_id = $1 AND workflow_state = 'active' ORDER BY name"
    } else {
        "SELECT id FROM institutional_tags
         WHERE root_account_id = $1 AND workflow_state = 'active' ORDER BY name"
    };
    sqlx::query_scalar(sql).bind(root).fetch_all(pool).await
}
