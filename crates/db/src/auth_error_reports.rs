//! `ErrorReport::Reporter#create_error_report` for an exception a request
//! raised (`ApplicationController#rescue_action_in_public`): the columns
//! `assign_data` fills, `http_env` left NULL.

use sqlx::PgPool;

pub struct ExceptionRow<'a> {
    pub message: &'a str,
    pub category: &'a str,
    pub backtrace: &'a str,
    pub email: &'a str,
    pub user_agent: Option<&'a str>,
    pub request_method: &'a str,
    pub request_context_id: &'a str,
    pub user_id: Option<i64>,
    pub account_id: Option<i64>,
    pub data: &'a str,
}

pub async fn insert(pool: &PgPool, r: &ExceptionRow<'_>, now: chrono::NaiveDateTime) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, r.account_id.unwrap_or(0)).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO error_reports
           (backtrace, message, user_id, created_at, updated_at, email, user_agent,
            request_method, request_context_id, account_id, data, category)
         VALUES ($1, $2, $3, $4, $4, $5, $6, $7, $8, $9, $10, $11)
         RETURNING id",
    )
    .bind(r.backtrace)
    .bind(r.message)
    .bind(scope.stored_opt(r.user_id)?)
    .bind(now)
    .bind(r.email)
    .bind(r.user_agent)
    .bind(r.request_method)
    .bind(r.request_context_id)
    .bind(scope.stored_opt(r.account_id)?)
    .bind(r.data)
    .bind(r.category)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `ErrorReport.log_exception` for `Canvas::Errors.capture(e, extra)` inside
/// an action: no request columns; `account_id` from the extra hash.
pub async fn insert_captured(
    pool: &PgPool,
    category: &str,
    message: &str,
    email: &str,
    account_id: Option<i64>,
    data: &str,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id.unwrap_or(0)).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO error_reports (backtrace, message, created_at, updated_at, email, account_id, data, category)
         VALUES ('', $1, $2, $2, $3, $4, $5, $6)
         RETURNING id",
    )
    .bind(message)
    .bind(now)
    .bind(email)
    .bind(scope.stored_opt(account_id)?)
    .bind(data)
    .bind(category)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `ErrorReport.log_error` for a String passed to `Canvas::Errors.capture`
/// inside a request: no backtrace.
pub struct CapturedRow<'a> {
    pub message: &'a str,
    pub category: &'a str,
    pub email: &'a str,
    pub user_agent: Option<&'a str>,
    pub request_method: &'a str,
    pub request_context_id: &'a str,
    pub user_id: Option<i64>,
    pub account_id: Option<i64>,
    pub data: &'a str,
}

pub async fn insert_captured_request(pool: &PgPool, r: &CapturedRow<'_>, now: chrono::NaiveDateTime) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, r.account_id.unwrap_or(0)).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO error_reports
           (message, user_id, created_at, updated_at, email, user_agent,
            request_method, request_context_id, account_id, data, category)
         VALUES ($1, $2, $3, $3, $4, $5, $6, $7, $8, $9, $10)
         RETURNING id",
    )
    .bind(r.message)
    .bind(scope.stored_opt(r.user_id)?)
    .bind(now)
    .bind(r.email)
    .bind(r.user_agent)
    .bind(r.request_method)
    .bind(r.request_context_id)
    .bind(scope.stored_opt(r.account_id)?)
    .bind(r.data)
    .bind(r.category)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}
