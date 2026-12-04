//! `Account.site_admin`: the Site Admin account, created on first use when
//! it is missing (`Account.get_special_account`, outside production).

use canvas_db::accounts::{self, Account};
use chrono::NaiveDateTime;

use crate::AppState;
use crate::api::Fallback;
use crate::ctx::{Ctx, random_alnum};

/// Rails creates the account only outside production. In production a
/// missing Site Admin makes `Account.site_admin` nil, which Rails answers.
pub async fn account(ctx: &Ctx) -> Result<Account, Fallback> {
    account_at(&ctx.app, ctx.clock.now_naive()).await
}

pub async fn id(ctx: &Ctx) -> Result<i64, Fallback> {
    Ok(account(ctx).await?.id)
}

/// [`account`] for code that holds the app and the request's time, not a `Ctx`.
pub async fn account_at(app: &AppState, now: NaiveDateTime) -> Result<Account, Fallback> {
    let pool = app.db.default_pool();
    if let Some(a) = accounts::special(pool, "site_admin").await? {
        return Ok(a);
    }
    if !app.test_mode {
        return Err(Fallback("Account.site_admin nil in production"));
    }
    accounts::ensure_special(
        pool,
        "site_admin",
        "Site Admin",
        &random_alnum(40),
        &random_alnum(40),
        now,
    )
    .await?
    .ok_or(Fallback("site_admin_account_id names a missing account"))
}

pub async fn id_at(app: &AppState, now: NaiveDateTime) -> Result<i64, Fallback> {
    Ok(account_at(app, now).await?.id)
}
