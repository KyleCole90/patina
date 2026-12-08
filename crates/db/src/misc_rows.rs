//! Small reads for the routes outside any big area (security, misc pages).

use sqlx::{FromRow, PgPool};

use crate::Error;

/// The account columns `SecurityController#openid_configuration` reads.
#[derive(Clone, Debug, FromRow)]
pub struct OpenidAccount {
    pub id: i64,
    pub name: Option<String>,
    pub lti_guid: Option<String>,
    pub root_account_id: Option<i64>,
}

/// `Account.find_by(id:)`, any workflow state.
pub async fn openid_account(pool: &PgPool, id: i64) -> Result<Option<OpenidAccount>, Error> {
    sqlx::query_as("SELECT id, name, lti_guid, root_account_id FROM public.accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// A `bookmarks_bookmarks` row.
#[derive(Clone, Debug, FromRow)]
pub struct Bookmark {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub url: String,
    pub position: Option<i32>,
    pub json: Option<String>,
}

const BOOKMARK_COLS: &str = "id, user_id, name, url, position, json";

/// `Bookmarks::Bookmark.where(user_id:).ordered`.
pub async fn bookmarks(pool: &PgPool, user_id: i64) -> Result<Vec<Bookmark>, Error> {
    sqlx::query_as(&format!(
        "SELECT {BOOKMARK_COLS} FROM public.bookmarks_bookmarks WHERE user_id = $1 ORDER BY position, id"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Bookmarks::Bookmark.find_by(id:, user_id:)`.
pub async fn bookmark(pool: &PgPool, id: i64, user_id: i64) -> Result<Option<Bookmark>, Error> {
    sqlx::query_as(&format!(
        "SELECT {BOOKMARK_COLS} FROM public.bookmarks_bookmarks WHERE id = $1 AND user_id = $2"
    ))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `Bookmarks::Bookmark.create`: acts_as_list's `add_to_list_bottom` puts
/// it after the user's last bookmark. Then `insert_at(position)`.
pub async fn create_bookmark(
    pool: &PgPool,
    user_id: i64,
    name: &str,
    url: &str,
    json: Option<&str>,
    position: Option<i32>,
) -> Result<Bookmark, Error> {
    let mut tx = pool.begin().await?;
    let row: Bookmark = sqlx::query_as(&format!(
        "INSERT INTO public.bookmarks_bookmarks (user_id, name, url, position, json) \
         VALUES ($1, $2, $3, (SELECT COALESCE(MAX(position), 0) + 1 FROM public.bookmarks_bookmarks WHERE user_id = $1), $4) \
         RETURNING {BOOKMARK_COLS}"
    ))
    .bind(user_id)
    .bind(name)
    .bind(url)
    .bind(json)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(p) = position {
        insert_at(&mut tx, &row, p).await?;
    }
    tx.commit().await?;
    reload(pool, row.id).await
}

/// `@bookmark.update(valid_params)` (a `None` keeps the column), then
/// `insert_at(position)`.
pub async fn update_bookmark(
    pool: &PgPool,
    row: &Bookmark,
    name: Option<&str>,
    url: Option<&str>,
    json: Option<Option<&str>>,
    position: Option<i32>,
) -> Result<Bookmark, Error> {
    let mut tx = pool.begin().await?;
    if name.is_some() || url.is_some() || json.is_some() {
        sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET name = COALESCE($2, name), url = COALESCE($3, url), \
             json = CASE WHEN $4 THEN $5 ELSE json END WHERE id = $1",
        )
        .bind(row.id)
        .bind(name)
        .bind(url)
        .bind(json.is_some())
        .bind(json.flatten())
        .execute(&mut *tx)
        .await?;
    }
    if let Some(p) = position {
        insert_at(&mut tx, row, p).await?;
    }
    tx.commit().await?;
    reload(pool, row.id).await
}

/// `@bookmark.destroy`: acts_as_list closes the gap first.
pub async fn destroy_bookmark(pool: &PgPool, row: &Bookmark) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE public.bookmarks_bookmarks SET position = (position - 1) WHERE user_id = $1 AND position > $2")
        .bind(row.user_id)
        .bind(row.position)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM public.bookmarks_bookmarks WHERE id = $1")
        .bind(row.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// acts_as_list `insert_at(p)` within the user's bookmarks, from the
/// position `row` was loaded with.
async fn insert_at(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, row: &Bookmark, p: i32) -> Result<(), Error> {
    let shift = match row.position {
        Some(cur) if cur == p => return Ok(()),
        Some(cur) if p < cur => sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET position = (position + 1) \
             WHERE user_id = $1 AND position BETWEEN $2 AND $3",
        )
        .bind(row.user_id)
        .bind(p)
        .bind(cur - 1),
        Some(cur) => sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET position = (position - 1) \
             WHERE user_id = $1 AND position BETWEEN $2 AND $3",
        )
        .bind(row.user_id)
        .bind(cur + 1)
        .bind(p),
        None => sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET position = (position + 1) WHERE user_id = $1 AND position >= $2",
        )
        .bind(row.user_id)
        .bind(p),
    };
    shift.execute(&mut **tx).await?;
    sqlx::query("UPDATE public.bookmarks_bookmarks SET position = $2 WHERE id = $1")
        .bind(row.id)
        .bind(p)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn reload(pool: &PgPool, id: i64) -> Result<Bookmark, Error> {
    sqlx::query_as(&format!("SELECT {BOOKMARK_COLS} FROM public.bookmarks_bookmarks WHERE id = $1"))
        .bind(id)
        .fetch_one(pool)
        .await
}
