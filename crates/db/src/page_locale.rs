//! The rows `LocaleSelection#infer_locale` reads for a page's context.

use sqlx::PgPool;

/// A course's `locale` and `account_id` (any workflow state: the page
/// decides what a deleted course shows).
pub async fn course(pool: &PgPool, id: i64) -> Result<Option<(Option<String>, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT locale, account_id FROM public.courses WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// A group's `context_type` and `context_id`.
pub async fn group_context(pool: &PgPool, id: i64) -> Result<Option<(String, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id FROM public.groups WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Account.recursive_default_locale_for_id`'s chain: each account from `id`
/// up to its root, with its `default_locale`.
pub async fn account_chain(pool: &PgPool, id: i64) -> Result<Vec<(i64, Option<i64>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain(id, parent_account_id, default_locale, depth) AS (
           SELECT id, parent_account_id, default_locale, 0 FROM public.accounts WHERE id = $1
           UNION ALL SELECT a.id, a.parent_account_id, a.default_locale, c.depth + 1
           FROM public.accounts a JOIN chain c ON a.id = c.parent_account_id WHERE c.depth < 50)
         SELECT id, parent_account_id, default_locale FROM chain ORDER BY depth",
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

/// The order `sort_by { Canvas::ICU.collation_key(_) }` puts `keys` in, by
/// the database's ICU `collation` (`public."<locale>-u-kn-true"`, one of
/// the names `api::locale::collation` gives): indexes into `keys`.
pub async fn collate(pool: &PgPool, collation: &'static str, keys: &[String]) -> Result<Vec<usize>, sqlx::Error> {
    if !collation.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(sqlx::Error::Protocol(format!("collation name {collation}")));
    }
    let idxs: Vec<i32> = (0..keys.len() as i32).collect();
    let ordered: Vec<i32> = sqlx::query_scalar(&format!(
        "SELECT i FROM unnest($1::int4[], $2::text[]) AS t(i, k) ORDER BY k COLLATE public.\"{collation}\", i"
    ))
    .bind(&idxs)
    .bind(keys)
    .fetch_all(pool)
    .await?;
    Ok(ordered.into_iter().map(|i| i as usize).collect())
}
