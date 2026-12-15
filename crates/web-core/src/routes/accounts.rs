//! The part of `routes::accounts` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts.rs.

pub mod admins;
pub mod csp;
pub mod notifications;
pub use notifications::notifications_for_user_and_account;
pub mod pages;
pub mod reports_misc;
pub mod roles;
pub use roles::available_roles_json;
pub mod settings_data;
pub mod web_update;
pub use web_update::invalidate_inherited_setting;
pub use web_update::invalidate_inherited_caches_on_create;
use axum::response::Response;
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::{Rows, View};
use serde_json::{Map, Value};
use crate::api::{ApiError, Call, Fallback, Param};
use crate::policy_flags::PolicyFlags;

pub fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// `infer_locale(context: @account)`.
pub async fn english_account(call: &Call, account_id: i64) -> Result<(), Fallback> {
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::Account(account_id)).await
}

/// `render_unauthorized_action` (with `set_no_cache_headers` for both 401 and 403).
pub fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        call.error(ApiError::Unauthorized)
    } else {
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        h.insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        res
    }
}

/// `api_find(Account.active, raw)`: `self`, `site_admin`, `default`, a plain
/// id, or `sis_account_id:` / `sis_integration_id:`. Named columns use the shared account lookup.
pub async fn resolve_account(
    call: &Call,
    raw: &str,
) -> Result<Result<AccountRow, Response>, Fallback> {
    let raw = strip_json(raw);
    let pool = call.ctx.app.db.default_pool();

    if raw == "self" {
        let Some(acct) = adb::find_account(pool, call.ctx.domain_root_account.id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        if acct.workflow_state == "deleted" {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        return Ok(Ok(acct));
    }
    if raw == "site_admin" {
        let sa = crate::site_admin::account(&call.ctx).await?;
        let Some(acct) = adb::find_account(pool, sa.id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(acct));
    }
    if raw == "default" {
        let def = crate::site_admin::default_account(&call.ctx).await?;
        let Some(acct) = adb::find_account(pool, def.id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(acct));
    }

    if let Some(crate::api::find::SisKey::Column(key, value)) = crate::api::find::sis_key(raw)?
        && matches!(key.as_str(), "sis_account_id" | "sis_integration_id")
    {
        let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        let root_id = call.ctx.domain_root_account.id;
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        let can_sis = perm
            .ask(|p| {
                let a = p.account(AccountId(root_id));
                p.grants(a, Some(UserId(me)), "read_sis") || p.grants(a, Some(UserId(me)), "manage_sis")
            })
            .await?;
        if !can_sis {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        let account = if key == "sis_account_id" {
            adb::find_active_account_by_sis(pool, root_id, &value).await?
        } else {
            adb::find_active_account_by_integration_id(pool, root_id, &value).await?
        };
        return Ok(account.ok_or_else(|| call.error(ApiError::NotFound)));
    }

    let id = match crate::api::find::global_id(raw) {
        Some(global) => crate::shard::local_id(pool, global).await?,
        None => crate::api::find::account_id(&call.ctx, raw).await?,
    };
    let Some(id) = id else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let Some(acct) = adb::find_account(pool, id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if acct.workflow_state == "deleted" {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(acct))
}

/// One request's policy facts, with flags loaded on demand.
pub struct Perm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: chrono::NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        // `Account.site_admin` creates the account when it is missing (not in production)
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut f: impl FnMut(&Policy<'_>) -> T) -> Result<T, Fallback> {
        let facts = &self.facts;
        let now = self.now;
        self.flags
            .settle(&self.env, |flags| {
                let p = Policy::new(facts, flags, now);
                f(&p)
            })
            .await
            .map_err(crate::routes::courses::flag_error)
    }

    pub async fn feature_enabled_account(
        &self,
        account_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let target = canvas_flags::Target::account(&self.env, account_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        self.env.feature_enabled(&target, flag).await.map_err(crate::routes::courses::flag_error)
    }
}

pub fn view<'a>(call: &'a Call, p: &'a Policy<'a>, rows: &'a Rows) -> View<'a> {
    View {
        p,
        rows,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        domain_root: call.ctx.domain_root_account.id,
        origin: &call.origin,
    }
}

/// Matches `rust/harness/rails_test_mode.rb`: in test mode,
/// `Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"`.
pub fn apply_test_mode_default_tz(call: &Call, rows: &mut Rows) {
    if call.ctx.app.test_mode {
        for a in rows.account_details.values_mut() {
            if a.root_account_id == 0 && a.default_time_zone.is_none() {
                a.default_time_zone = Some("UTC".into());
            }
        }
    }
}

/// `Canvas::Plugin.value_to_boolean(val)`, nil read as false. Strings and
/// Integers match the yes/no words, else `to_i != 0`. Any other value (a
/// Float, a list, a hash) is unrecognized: Ruby returns nil, which callers
/// store, so it goes to Rails.
pub fn param_to_bool(val: Option<&Param>) -> Result<bool, Fallback> {
    let words = |s: &str| {
        let low = s.to_lowercase();
        if ["yes", "y", "true", "t", "on", "1"].contains(&low.as_str()) {
            true
        } else if ["no", "n", "false", "f", "off", "0"].contains(&low.as_str()) {
            false
        } else {
            crate::api::paginate::ruby_to_i128(s) != 0
        }
    };
    match val {
        None | Some(Param::Null) => Ok(false),
        Some(Param::Bool(b)) => Ok(*b),
        Some(Param::Str(s)) => Ok(words(s.as_str())),
        Some(Param::Num(n)) if !n.contains(['.', 'e', 'E']) => Ok(words(n.as_str())),
        // Canvas::Plugin.value_to_boolean returns nil for arrays, hashes and floats.
        Some(_) => Ok(false),
    }
}

/// Calls `View::account_json` and also supports `include[]=global_id` in exact Rails key order.
pub fn build_account_json(
    v: &View<'_>,
    id: i64,
    includes: &[String],
    read_only: bool,
    global_base: i64,
) -> Result<Map<String, Value>, Fallback> {
    let want_global_id = !read_only && includes.iter().any(|i| i == "global_id");
    let want_horizon = !read_only && includes.iter().any(|i| i == "horizon_account");
    let mut filtered: Vec<String> = includes
        .iter()
        .filter(|i| *i != "global_id" && (!want_global_id || *i != "horizon_account"))
        .cloned()
        .collect();
    // If `global_id` is requested alongside `horizon_account`, add `global_id` before `horizon_account`
    // to match Rails' exact key order (`lib/api/v1/account.rb:75-79`).
    if !want_global_id && want_horizon && !filtered.iter().any(|i| i == "horizon_account") {
        filtered.push("horizon_account".into());
    }
    let mut obj = v.account_json(id, &filtered, read_only)?;
    if want_global_id {
        obj.insert("global_id".into(), (global_base + id).into());
        if want_horizon {
            let on = v.p.inherited_setting(AccountId(id), "horizon_account", false).0;
            obj.insert("horizon_account".into(), on.into());
        }
    }
    Ok(obj)
}
