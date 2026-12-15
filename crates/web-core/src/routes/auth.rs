//! The part of `routes::auth` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth.rs.

pub mod cas;
pub use cas::ruby_uri_ok;
pub mod cc_extra;
pub use cc_extra::delete_platform_endpoint;
pub use sns::creds as sns_credentials;
pub mod communication_channels;
pub mod sns;
pub mod crypto;
pub mod ldap_login;
pub use ldap_login::ldap_provider_for_password;
pub mod ldap_net;
pub mod ldap_provider;
pub mod login;
pub use login::{LoginError, audit_login_registry, check_require_acceptance_of_terms, destroy_remember_me_cookie};
pub mod login_redirect;
pub mod oauth2;
pub mod otp;
pub mod otp_mail;
pub use otp_mail::send_notification;
pub mod pseudonyms;
pub use pseudonyms::validate_password_policy;
pub mod redis_client;
pub mod session_cookie;
pub mod tokens;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load};
use chrono::NaiveDateTime;
use crate::api::{Fallback, json as api_json};
use crate::ctx::Ctx;
use crate::policy_flags::PolicyFlags;

pub type Outcome = Result<Response, Fallback>;

/// Strip optional `.json` suffix on an ID segment if axum captures it.
pub fn strip_json_ext(s: &str) -> &str {
    s.strip_suffix(".json").unwrap_or(s)
}

/// Parse a numeric or `shard~local` GlobalId on the default shard.
pub fn parse_local_id(raw: &str) -> Result<Option<i64>, Fallback> {
    let clean = strip_json_ext(raw);
    let Some(gid) = GlobalId::parse(clean) else {
        return Ok(None);
    };
    Ok(Some(gid.0))
}

/// Evaluate a `canvas_policy::Policy` predicate using `PolicyFlags`.
pub async fn eval_policy<T>(
    ctx: &Ctx,
    users: &[i64],
    accounts: &[i64],
    mut ask: impl FnMut(&Policy<'_>) -> T,
) -> Result<T, Fallback> {
    let pool = ctx.app.db.default_pool();
    let scope = Scope {
        users: users.iter().copied().map(UserId).collect(),
        accounts: accounts.iter().copied().map(AccountId).collect(),
        ..Default::default()
    };
    let facts = load(pool, &scope)
        .await
        .map_err(crate::api::raised::db_err)?;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
        .map(|a| a.id);
    let flag_env = FlagEnv {
        pool,
        registry: &ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let mut flags = PolicyFlags::new(&ctx.app.flags);
    let now = ctx.clock.now_naive();
    flags
        .settle(&flag_env, |f| {
            let p = Policy::new(&facts, f, now);
            ask(&p)
        })
        .await
        .map_err(crate::api::raised::db_err)
}

/// Format NaiveDateTime (UTC) in Rails API ISO-8601 format (`%Y-%m-%dT%H:%M:%SZ`).
pub fn fmt_time(t: NaiveDateTime) -> String {
    api_json::time(t.and_utc())
}

/// Read a boolean setting from serialized `accounts.settings` Psych YAML.
pub fn account_setting_bool(settings_yaml: Option<&str>, key: &str, default: bool) -> bool {
    let Some(raw) = settings_yaml else {
        return default;
    };
    let entries = match yaml::decode(raw) {
        Ok(Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)) => e,
        _ => return default,
    };
    for (k, v) in entries {
        let name = match &k {
            Yaml::Symbol(s) | Yaml::Str(s) => s.as_str(),
            _ => continue,
        };
        if name == key {
            return match v {
                Yaml::Bool(b) => b,
                Yaml::Str(s) => matches!(s.as_str(), "true" | "1" | "t" | "yes"),
                Yaml::Int(n) => n != 0,
                Yaml::Hash(inner) | Yaml::HashWithIndifferentAccess(inner) => inner
                    .into_iter()
                    .find_map(|(ik, iv)| match (&ik, iv) {
                        (Yaml::Symbol(s) | Yaml::Str(s), Yaml::Bool(b)) if s == "value" => Some(b),
                        _ => None,
                    })
                    .unwrap_or(default),
                _ => default,
            };
        }
    }
    default
}

/// `User#check_accounts_right?(actor, right)` over `canvas_policy::Policy` facts.
pub fn user_check_accounts_right(
    p: &Policy<'_>,
    target_user_id: i64,
    actor_id: i64,
    right: &str,
) -> bool {
    let target_uid = UserId(target_user_id);
    let Some(target) = p.facts.users.get(&target_uid) else {
        return false;
    };
    if p.fake_student(target_uid) {
        let home = p
            .pseudonyms_of(target_uid)
            .find(|ps| ps.active)
            .map_or(p.facts.default_account, |ps| ps.account);
        return p.grants(p.account(home), Some(UserId(actor_id)), right);
    }
    let mut search: Vec<AccountId> = p
        .facts
        .user_accounts
        .iter()
        .filter(|(u, _, _)| *u == target_uid)
        .map(|&(_, a, _)| a)
        .collect();
    if search.is_empty() {
        search = p.pseudonyms_of(target_uid).map(|ps| ps.account).collect();
    }
    if search.is_empty() {
        if target.deleted {
            return false;
        }
        return p.grants(
            p.account(p.facts.default_account),
            Some(UserId(actor_id)),
            right,
        );
    }
    search
        .into_iter()
        .any(|a| p.grants(p.account(a), Some(UserId(actor_id)), right))
}
