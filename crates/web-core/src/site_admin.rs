//! `Account.site_admin` and `Account.default`: the special accounts, created
//! on first use when missing (`Account.get_special_account`, outside
//! production).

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
    special_at(app, now, "site_admin", "Site Admin").await
}

pub async fn id_at(app: &AppState, now: NaiveDateTime) -> Result<i64, Fallback> {
    Ok(account_at(app, now).await?.id)
}

/// `Account.default`. `Ctx` already created it, unless the test request named
/// its domain root account (`x-canvas-test-domain-root-account`).
pub async fn default_account(ctx: &Ctx) -> Result<Account, Fallback> {
    default_at(&ctx.app, ctx.clock.now_naive()).await
}

pub async fn default_id(ctx: &Ctx) -> Result<i64, Fallback> {
    Ok(default_account(ctx).await?.id)
}

/// [`default_account`] for code that holds the app and the request's time.
pub async fn default_at(app: &AppState, now: NaiveDateTime) -> Result<Account, Fallback> {
    special_at(app, now, "default", "Default Account").await
}

async fn special_at(
    app: &AppState,
    now: NaiveDateTime,
    kind: &str,
    name: &str,
) -> Result<Account, Fallback> {
    let pool = app.db.default_pool();
    if let Some(a) = accounts::special(pool, kind).await? {
        return Ok(a);
    }
    if !app.test_mode {
        // Account.find_cached converts a stale setting to AccountCacheError.
        // Without a setting get_special_account returns nil and the caller
        // cannot resolve the account id.
        if let Some(id) = canvas_db::settings::get(pool, &format!("{kind}_account_id")).await? {
            return Err(Fallback::raised(
                "Canvas::AccountCacheError",
                format!("Couldn't find Account with 'id'={id}"),
            ));
        }
        return Err(Fallback::nil_method("id"));
    }
    accounts::ensure_special(pool, kind, name, &random_alnum(40), &random_alnum(40), now)
        .await?
        .ok_or_else(|| Fallback::nil_method("id"))
}
