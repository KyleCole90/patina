//! The `feature_flags` table, plus the context rows flag evaluation reads:
//! the account chain, a course's account, and account `settings`.
//! TODO(db): move `ChainAccount` and `FlagCourse` into `accounts` and
//! `courses` once those modules carry the columns.

use sqlx::{FromRow, PgPool};

/// A context's `(context_type, context_id)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextRef {
    Account(i64),
    Course(i64),
    User(i64),
}

impl ContextRef {
    pub fn type_name(self) -> &'static str {
        match self {
            ContextRef::Account(_) => "Account",
            ContextRef::Course(_) => "Course",
            ContextRef::User(_) => "User",
        }
    }

    pub fn id(self) -> i64 {
        match self {
            ContextRef::Account(id) | ContextRef::Course(id) | ContextRef::User(id) => id,
        }
    }

    fn parse(type_name: &str, id: i64) -> Option<ContextRef> {
        match type_name {
            "Account" => Some(ContextRef::Account(id)),
            "Course" => Some(ContextRef::Course(id)),
            "User" => Some(ContextRef::User(id)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct FlagRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub feature: String,
    pub state: String,
}

impl FlagRow {
    pub fn context(&self) -> Option<ContextRef> {
        ContextRef::parse(&self.context_type, self.context_id)
    }
}

const FLAG_COLUMNS: &str = "id, context_id, context_type, feature, state";

/// Every flag for `feature` on any of `contexts`.
pub async fn for_contexts(
    pool: &PgPool,
    contexts: &[ContextRef],
    feature: &str,
) -> Result<Vec<FlagRow>, sqlx::Error> {
    let types: Vec<&str> = contexts.iter().map(|c| c.type_name()).collect();
    let ids: Vec<i64> = contexts.iter().map(|c| c.id()).collect();
    sqlx::query_as(&format!(
        "SELECT {FLAG_COLUMNS} FROM public.feature_flags f
         JOIN unnest($1::text[], $2::bigint[]) AS c(t, i) ON f.context_type = c.t AND f.context_id = c.i
         WHERE f.feature = $3"
    ))
    .bind(types)
    .bind(ids)
    .bind(feature)
    .fetch_all(pool)
    .await
}

/// Every flag on any of `contexts`, for evaluating many features at once.
pub async fn all_for_contexts(
    pool: &PgPool,
    contexts: &[ContextRef],
) -> Result<Vec<FlagRow>, sqlx::Error> {
    let types: Vec<&str> = contexts.iter().map(|c| c.type_name()).collect();
    let ids: Vec<i64> = contexts.iter().map(|c| c.id()).collect();
    sqlx::query_as(&format!(
        "SELECT {FLAG_COLUMNS} FROM public.feature_flags f
         JOIN unnest($1::text[], $2::bigint[]) AS c(t, i) ON f.context_type = c.t AND f.context_id = c.i"
    ))
    .bind(types)
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct ChainAccount {
    pub id: i64,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    /// YAML, as Rails serializes `Account#settings`.
    pub settings: Option<String>,
}

impl ChainAccount {
    /// `Account#root_account?` for a saved account: root accounts store 0.
    pub fn root(&self) -> bool {
        self.root_account_id == Some(0)
    }

    /// `root_account`: itself when root.
    pub fn root_account_id(&self) -> i64 {
        match self.root_account_id {
            Some(0) | None => self.id,
            Some(r) => r,
        }
    }
}

const ACCOUNT_COLUMNS: &str = "id, parent_account_id, root_account_id, workflow_state, settings";

pub async fn account(pool: &PgPool, id: i64) -> Result<Option<ChainAccount>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {ACCOUNT_COLUMNS} FROM public.accounts WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Account.account_chain(id)`: the account, then each parent up to the root.
pub async fn account_chain(pool: &PgPool, id: i64) -> Result<Vec<ChainAccount>, sqlx::Error> {
    sqlx::query_as(&format!(
        "WITH RECURSIVE t AS (
           SELECT {ACCOUNT_COLUMNS}, 0 AS depth FROM public.accounts WHERE id = $1
           UNION
           SELECT a.id, a.parent_account_id, a.root_account_id, a.workflow_state, a.settings, t.depth + 1
           FROM public.accounts a JOIN t ON a.id = t.parent_account_id
         )
         SELECT {ACCOUNT_COLUMNS} FROM t ORDER BY depth"
    ))
    .bind(id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct FlagCourse {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
}

pub async fn course(pool: &PgPool, id: i64) -> Result<Option<FlagCourse>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, workflow_state FROM public.courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}
