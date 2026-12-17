//! Extra Postgres queries for `CommunicationChannelsController` routes:
//! `reset_bounce_count`, `delete_push_token`, `bouncing_channel_report`,
//! `unconfirmed_channel_report`, `bulk_reset_bounce_counts`, `bulk_confirm`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

use crate::auth_rows::AuthCommChannelRow;

/// Resets `bounce_count = 0` on a communication channel (`reset_bounce_count!`).
pub async fn reset_comm_channel_bounce_count(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<AuthCommChannelRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: AuthCommChannelRow = {
    sqlx::query_as(
        "UPDATE communication_channels
         SET bounce_count = 0, updated_at = $2
         WHERE id = $1
         RETURNING id, path, path_type, position, user_id, pseudonym_id, bounce_count,
                   workflow_state, confirmation_code, created_at, updated_at,
                   build_pseudonym_on_confirm, last_bounce_at, last_bounce_details,
                   last_suppression_bounce_at, last_transient_bounce_at,
                   last_transient_bounce_details, confirmation_code_expires_at,
                   confirmation_sent_count, root_account_ids, confirmation_redirect",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.pseudonym_id = scope.returned_opt(__res.pseudonym_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// First unretired push communication channel for `user_id`.
pub async fn find_unretired_push_channel(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.communication_channels
         WHERE user_id = $1 AND workflow_state <> 'retired' AND path_type = 'push'
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct UserNotificationEndpointRow {
    pub id: i64,
    pub access_token_id: i64,
    pub arn: Option<String>,
    pub sns_arn: Option<String>,
}

/// `@current_user.notification_endpoints.where("lower(token) = ?", token.downcase)`
/// (`User#access_tokens` scopes to active/pending; `AccessToken#notification_endpoints`
/// scopes to active).
pub async fn find_user_notification_endpoints(
    pool: &PgPool,
    user_id: i64,
    token_lower: &str,
) -> Result<Vec<UserNotificationEndpointRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ne.id, ne.access_token_id, ne.arn, dk.sns_arn
         FROM public.notification_endpoints ne
         INNER JOIN public.access_tokens at ON at.id = ne.access_token_id
         LEFT JOIN public.developer_keys dk ON dk.id = at.developer_key_id
         WHERE at.user_id = $1
           AND at.workflow_state IN ('active', 'pending')
           AND ne.workflow_state = 'active'
           AND lower(ne.token) = $2",
    )
    .bind(user_id)
    .bind(token_lower)
    .fetch_all(pool)
    .await
}

/// `Canvas::SoftDeletable#destroy` on a `NotificationEndpoint`.
pub async fn soft_delete_notification_endpoint(
    pool: impl sqlx::PgExecutor<'_>,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE notification_endpoints
         SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct BulkChannelRow {
    pub id: i64,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub path: String,
    pub path_type: String,
    pub created_at: NaiveDateTime,
    pub last_bounce_at: Option<NaiveDateTime>,
    pub last_bounce_details: Option<String>,
}

#[derive(Clone, Copy)]
pub enum BulkKind {
    Bounced,
    Unconfirmed,
}

pub struct BulkFilter<'a> {
    pub account_id: i64,
    pub kind: BulkKind,
    pub after: Option<crate::civil_date::WideTime>,
    pub before: Option<crate::civil_date::WideTime>,
    pub pattern: Option<&'a str>,
    pub path_type: Option<&'a str>,
    pub with_invalid_paths: bool,
    pub desc: bool,
    pub limit: i64,
}

fn push_bulk_where<'a>(qb: &mut QueryBuilder<'a, Postgres>, f: &'a BulkFilter<'a>) {
    qb.push(
        " WHERE cc.workflow_state <> 'retired'
          AND cc.user_id IN (
              SELECT u.id FROM public.users u
              INNER JOIN public.user_account_associations uaa ON uaa.user_id = u.id
              WHERE uaa.account_id = ",
    );
    qb.push_bind(f.account_id);
    qb.push(")");

    match f.kind {
        BulkKind::Bounced => {
            qb.push(" AND cc.bounce_count > 0");
            if let Some(before) = f.before {
                qb.push(" AND cc.last_bounce_at < ");
                qb.push_bind(before.pg_literal()).push("::text::timestamp");
            }
            if let Some(after) = f.after {
                qb.push(" AND cc.last_bounce_at > ");
                qb.push_bind(after.pg_literal()).push("::text::timestamp");
            }
        }
        BulkKind::Unconfirmed => {
            qb.push(" AND cc.workflow_state = 'unconfirmed'");
            if let Some(before) = f.before {
                qb.push(" AND cc.created_at < ");
                qb.push_bind(before.pg_literal()).push("::text::timestamp");
            }
            if let Some(after) = f.after {
                qb.push(" AND cc.created_at > ");
                qb.push_bind(after.pg_literal()).push("::text::timestamp");
            }
        }
    }

    if let Some(pat) = f.pattern {
        qb.push(" AND lower(cc.path) LIKE lower(");
        qb.push_bind(pat);
        qb.push(")");
    }
    if let Some(pt) = f.path_type {
        qb.push(" AND cc.path_type = ");
        qb.push_bind(pt);
    }
    if !f.with_invalid_paths {
        qb.push(" AND (cc.path_type != 'email' OR lower(cc.path) LIKE '%_@%_.%_')");
    }
}

pub async fn query_bulk_channels(
    pool: &PgPool,
    f: &BulkFilter<'_>,
) -> Result<Vec<BulkChannelRow>, sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT cc.id, cc.user_id, u.name AS user_name, cc.path, cc.path_type,
                cc.created_at, cc.last_bounce_at, cc.last_bounce_details
         FROM public.communication_channels cc
         INNER JOIN public.users u ON u.id = cc.user_id",
    );
    push_bulk_where(&mut qb, f);
    match (f.kind, f.desc) {
        (BulkKind::Bounced, false) => qb.push(" ORDER BY cc.last_bounce_at ASC"),
        (BulkKind::Bounced, true) => qb.push(" ORDER BY cc.last_bounce_at DESC"),
        (BulkKind::Unconfirmed, false) => qb.push(" ORDER BY cc.created_at ASC"),
        (BulkKind::Unconfirmed, true) => qb.push(" ORDER BY cc.created_at DESC"),
    };
    qb.push(" LIMIT ");
    qb.push_bind(f.limit);
    qb.build_query_as().fetch_all(pool).await
}

pub async fn count_bulk_channels(pool: &PgPool, f: &BulkFilter<'_>) -> Result<i64, sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT COUNT(*) FROM (SELECT cc.id FROM public.communication_channels cc",
    );
    push_bulk_where(&mut qb, f);
    match (f.kind, f.desc) {
        (BulkKind::Bounced, false) => qb.push(" ORDER BY cc.last_bounce_at ASC"),
        (BulkKind::Bounced, true) => qb.push(" ORDER BY cc.last_bounce_at DESC"),
        (BulkKind::Unconfirmed, false) => qb.push(" ORDER BY cc.created_at ASC"),
        (BulkKind::Unconfirmed, true) => qb.push(" ORDER BY cc.created_at DESC"),
    };
    qb.push(" LIMIT ");
    qb.push_bind(f.limit);
    qb.push(") sub");
    qb.build_query_scalar().fetch_one(pool).await
}

/// `matching_channels.update_all(workflow_state: "active")` for `BulkActions::Confirm#perform!`.
pub async fn bulk_confirm_channels(pool: &PgPool, f: &BulkFilter<'_>) -> Result<u64, sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "UPDATE communication_channels SET workflow_state = 'active' WHERE id IN (SELECT cc.id FROM communication_channels cc",
    );
    push_bulk_where(&mut qb, f);
    match (f.kind, f.desc) {
        (BulkKind::Bounced, false) => qb.push(" ORDER BY cc.last_bounce_at ASC"),
        (BulkKind::Bounced, true) => qb.push(" ORDER BY cc.last_bounce_at DESC"),
        (BulkKind::Unconfirmed, false) => qb.push(" ORDER BY cc.created_at ASC"),
        (BulkKind::Unconfirmed, true) => qb.push(" ORDER BY cc.created_at DESC"),
    };
    qb.push(" LIMIT ");
    qb.push_bind(f.limit);
    qb.push(")");
    let res = qb.build().execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(res.rows_affected())
}
