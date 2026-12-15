//! The part of `routes::accounts::csp` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts/csp.rs.

use canvas_core::yaml::Value as YVal;
use canvas_db::accounts_rows::{self as adb, AccountRow};
use crate::api::Fallback;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `account.csp_locked?`
pub async fn account_csp_locked(pool: &canvas_db::PgPool, account_id: i64) -> Result<bool, Fallback> {
    let account = adb::find_account(pool, account_id).await?.ok_or(Fallback::NOT_FOUND)?;
    Ok(load_account_csp_state(pool, &account).await?.locked)
}

pub struct AccountCspState {
    pub enabled: bool,
    pub csp_account_id: i64,
    pub inherited: bool,
    pub locked: bool,
}

pub async fn load_account_csp_state(
    pool: &canvas_db::PgPool,
    account: &AccountRow,
) -> Result<AccountCspState, Fallback> {
    let mut chain = adb::account_chain(pool, account.id).await?;
    // `account_chain` returns [self, parent, ..., root]; reverse to walk root -> self
    chain.reverse();

    let mut chosen: Option<(bool, Option<i64>, bool)> = None;
    for a in &chain {
        let Some(parsed) = parse_csp_inherited_data(a.settings.as_deref())? else {
            continue;
        };
        chosen = Some(parsed);
        if parsed.2 {
            break;
        }
    }

    let (enabled, csp_acct_id, locked) = match chosen {
        Some((en, acct_id, lk)) => (en, acct_id, lk),
        None => (false, None, false),
    };
    let inherited = csp_acct_id != Some(account.id);
    Ok(AccountCspState {
        enabled,
        csp_account_id: csp_acct_id.unwrap_or(account.id),
        inherited,
        locked,
    })
}

pub fn parse_csp_inherited_data(
    settings_yaml: Option<&str>,
) -> Result<Option<(bool, Option<i64>, bool)>, Fallback> {
    let Some(s) = settings_yaml else {
        return Ok(None);
    };
    if s.trim().is_empty() {
        return Ok(None);
    }
    let parsed = crate::api::raised::yaml(s)?;
    let Some(data) = parsed.get("csp_inherited_data") else {
        return Ok(None);
    };
    let locked = data.get("locked").and_then(YVal::as_bool).unwrap_or(false);
    let (enabled, acct_id) = match data.get("value").and_then(YVal::as_array) {
        Some(items) if items.len() == 2 => (
            items[0].as_bool().unwrap_or(false),
            items[1].as_i64(),
        ),
        _ => (false, None),
    };
    Ok(Some((enabled, acct_id, locked)))
}
