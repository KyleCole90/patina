use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct Pseudonym {
    pub id: i64,
    pub user_id: i64,
    pub account_id: i64,
    pub workflow_state: String,
    pub unique_id: String,
    pub sis_user_id: Option<String>,
    pub persistence_token: String,
}

impl Pseudonym {
    pub fn suspended(&self) -> bool {
        self.workflow_state == "suspended"
    }
}

const COLUMNS: &str =
    "id, user_id, account_id, workflow_state, unique_id, sis_user_id, persistence_token";

pub async fn find(pool: &PgPool, id: i64) -> Result<Option<Pseudonym>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM public.pseudonyms WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Authlogic's `persist_by_session_search` fallback when a newly created
/// pseudonym was saved into the session before it had an `id`.
pub async fn find_by_persistence_token(
    pool: &PgPool,
    persistence_token: &str,
) -> Result<Option<Pseudonym>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM public.pseudonyms WHERE persistence_token = $1 LIMIT 1"
    ))
    .bind(persistence_token)
    .fetch_optional(pool)
    .await
}

/// `SisPseudonym.for(user, root_account, type: :implicit, require_sis: false)`
/// for a request with no course context: the user's best non-deleted
/// pseudonym in the root account, else in any account. Rails orders by
/// `sis_user_id IS NULL`, an ICU collation of `unique_id`, then `position`;
/// this uses the database collation for `unique_id`.
pub async fn sis_for(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<Option<Pseudonym>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted'
         ORDER BY account_id = $2 DESC, sis_user_id IS NULL, unique_id, position
         LIMIT 1"
    ))
    .bind(user_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

/// `PseudonymSession#save_record` for a session that only moved
/// `last_request_at` (Authlogic's `last_request_at_threshold`, 10 minutes):
/// a row last seen at least 10 minutes ago gets `now`. A NULL
/// `last_request_at` stays NULL, as Rails' `update_all` condition leaves it.
// write-safety: Rails' rerun finds the row fresh and skips its own
pub async fn touch_last_request_at(
    pool: &PgPool,
    id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE pseudonyms SET last_request_at = $2 WHERE id = $1 AND last_request_at < $2 - interval '10 minutes'")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `PseudonymSession.create!(pseudonym)`'s save: the record save always
/// stamps `updated_at`; Authlogic moves a `last_request_at` older than its
/// 10-minute threshold (or NULL) to `now`.
// write-safety: Rails' rerun finds the row fresh and skips its own
pub async fn record_session_login(
    pool: &PgPool,
    id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE pseudonyms
         SET last_request_at = CASE WHEN last_request_at IS NULL OR last_request_at < $2 - interval '10 minutes'
                                    THEN $2 ELSE last_request_at END,
             updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}
