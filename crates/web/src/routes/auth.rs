//! Route group `auth` (`rust/docs/route-groups.md`):
//! - `tokens` (`TokensController`)
//! - `communication_channels` (`CommunicationChannelsController`)
//! - `pseudonyms` (`PseudonymsController`)
//! - `authentication_providers` (`AuthenticationProvidersController`)
//! - `login`, `login/canvas` (`LoginController`, `Login::CanvasController`)
//! - `oauth2_provider` (`OAuth2ProviderController`)
//!
//! External SSO login callbacks (SAML/CAS/LDAP) remain proxied to Rails.

mod aac_debug;
mod auth_providers_page;
mod cas;
pub(crate) use cas::ruby_uri_ok;
mod cc_extra;
pub(crate) use cc_extra::delete_platform_endpoint;
pub(crate) use sns::creds as sns_credentials;
mod communication_channels;
mod federated;
mod sns;
pub mod crypto;
mod jwts;
pub(crate) mod ldap_login;
pub(crate) use ldap_login::ldap_provider_for_password;
mod ldap_net;
mod ldap_provider;
pub(crate) use ldap_provider::account_feature;
mod login;
pub(crate) use login::{LoginError, audit_login_registry, check_require_acceptance_of_terms, destroy_remember_me_cookie};
pub(crate) mod login_redirect;
mod login_pages;
mod mobile_login;
pub(crate) mod oauth2;
mod oidc;
mod oidc_login;
mod oidc_jwks;
pub(crate) mod otp;
mod otp_extra;
mod login_success;
pub(crate) mod otp_mail;
pub(crate) use otp_mail::send_notification;
mod qr_png;
pub(crate) mod totp;
mod provider_debugging;
mod providers;
pub(crate) mod pseudonyms;
pub(crate) use pseudonyms::{confirm_change_password, validate_password_policy};
pub mod redis_client;
mod saml;
mod saml_binding;
mod saml_login;
mod saml_slo;
pub mod session_cookie;
mod session_token;
mod tokens;

use axum::Router;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccountRow};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde_json::Value;

use super::ported;
use crate::AppState;
use crate::api::{Fallback, json as api_json};
use crate::ctx::Ctx;
use crate::policy_flags::PolicyFlags;

pub type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        // ---- TokensController ----
        .route(
            "/api/v1/users/{user_id}/user_generated_tokens",
            ported(get(tokens::user_generated_tokens)),
        )
        .route(
            "/api/v1/users/{user_id}/user_generated_tokens.json",
            ported(get(tokens::user_generated_tokens)),
        )
        .route("/profile/tokens/{id}/activate", ported(post(tokens::activate)))
        .route(
            "/api/v1/users/{user_id}/tokens",
            ported(post(tokens::create)),
        )
        .route(
            "/api/v1/users/{user_id}/tokens.json",
            ported(post(tokens::create)),
        )
        .route(
            "/api/v1/users/{user_id}/tokens/{id}",
            ported(
                get(tokens::show)
                    .put(tokens::update)
                    .delete(tokens::destroy)
                    .post(tokens::method_override),
            ),
        )
        // ---- CommunicationChannelsController ----
        .route(
            "/api/v1/users/{user_id}/communication_channels",
            ported(
                get(communication_channels::index).post(communication_channels::create_api),
            ),
        )
        .route(
            "/api/v1/users/{user_id}/communication_channels.json",
            ported(
                get(communication_channels::index).post(communication_channels::create_api),
            ),
        )
        .route(
            "/api/v1/users/self/communication_channels/push",
            ported(delete(cc_extra::delete_push_token)),
        )
        .route(
            "/api/v1/users/{user_id}/communication_channels/{id}",
            ported(
                delete(communication_channels::destroy_by_id)
                    .post(cc_extra::reset_bounce_count),
            ),
        )
        .route(
            "/api/v1/users/{user_id}/communication_channels/{type}/{address}",
            ported(delete(communication_channels::destroy_by_type_address)),
        )
        .route(
            "/api/v1/accounts/{account_id}/bounced_communication_channels",
            ported(get(cc_extra::bouncing_report_json)),
        )
        .route(
            "/api/v1/accounts/{account_id}/bounced_communication_channels.csv",
            ported(get(cc_extra::bouncing_report_csv)),
        )
        .route(
            "/api/v1/accounts/{account_id}/bounced_communication_channels/reset",
            ported(post(cc_extra::bulk_reset_bounce_counts)),
        )
        .route(
            "/api/v1/accounts/{account_id}/unconfirmed_communication_channels",
            ported(get(cc_extra::unconfirmed_report_json)),
        )
        .route(
            "/api/v1/accounts/{account_id}/unconfirmed_communication_channels.csv",
            ported(get(cc_extra::unconfirmed_report_csv)),
        )
        .route(
            "/api/v1/accounts/{account_id}/unconfirmed_communication_channels/confirm",
            ported(post(cc_extra::bulk_confirm)),
        )
        .route(
            "/communication_channels",
            ported(get(cc_extra::index_web).post(communication_channels::create_web)),
        )
        .route(
            "/communication_channels/{id}",
            ported(delete(cc_extra::destroy_web)),
        )
        .route(
            "/confirmations/{user_id}/limit_reached",
            ported(get(communication_channels::limit_reached_no_id)),
        )
        .route(
            "/confirmations/{user_id}/limit_reached/{id}",
            ported(get(communication_channels::limit_reached_with_id)),
        )
        // ---- PseudonymsController ----
        .route("/users/{user_id}/pseudonyms", ported(post(pseudonyms::create_web)))
        .route(
            "/api/v1/accounts/{account_id}/logins",
            ported(get(pseudonyms::index_account).post(pseudonyms::create_api)),
        )
        .route(
            "/api/v1/accounts/{account_id}/logins.json",
            ported(get(pseudonyms::index_account).post(pseudonyms::create_api)),
        )
        .route(
            "/api/v1/accounts/{account_id}/logins/{id}",
            ported(put(pseudonyms::update_api)),
        )
        .route(
            "/api/v1/users/{user_id}/logins",
            ported(get(pseudonyms::index_user)),
        )
        .route(
            "/api/v1/users/{user_id}/logins.json",
            ported(get(pseudonyms::index_user)),
        )
        .route(
            "/api/v1/users/{user_id}/logins/{id}",
            ported(delete(pseudonyms::destroy_api)),
        )
        .route(
            "/api/v1/users/reset_password",
            ported(post(pseudonyms::forgot_password_api)),
        )
        .route(
            "/api/v1/users/reset_password.json",
            ported(post(pseudonyms::forgot_password_api)),
        )
        .route(
            "/forgot_password",
            ported(get(pseudonyms::forgot_password_web).post(pseudonyms::forgot_password_web)),
        )
        .route("/profile/pseudonyms", ported(post(pseudonyms::create_profile_web)))
        .route("/profile/pseudonyms/new", ported(get(pseudonyms::new_web)))
        .route(
            "/profile/pseudonyms/{id}",
            ported(
                get(pseudonyms::show_or_edit_web)
                    .put(pseudonyms::update_profile_web)
                    .patch(pseudonyms::update_profile_web)
                    .delete(pseudonyms::destroy_profile_web),
            ),
        )
        .route(
            "/profile/pseudonyms/{id}/edit",
            ported(get(pseudonyms::show_or_edit_web)),
        )
        .route("/users/{user_id}/pseudonyms/new", ported(get(pseudonyms::new_web)))
        .route(
            "/users/{user_id}/pseudonyms/{id}",
            ported(
                get(pseudonyms::show_or_edit_web)
                    .put(pseudonyms::update_user_web)
                    .patch(pseudonyms::update_user_web)
                    .delete(pseudonyms::destroy_user_web),
            ),
        )
        .route(
            "/users/{user_id}/pseudonyms/{id}/edit",
            ported(get(pseudonyms::show_or_edit_web)),
        )
        // ---- LoginController & Login::CanvasController ----
        .route("/accounts/{account_id}/test_ldap_connections", ported(get(providers::test_ldap_connections)))
        .route("/accounts/{account_id}/test_ldap_binds", ported(get(providers::test_ldap_binds)))
        .route("/accounts/{account_id}/test_ldap_searches", ported(get(providers::test_ldap_searches)))
        .route("/accounts/{account_id}/test_ldap_logins", ported(get(providers::test_ldap_logins).post(providers::test_ldap_logins)))
        // ---- Login::SamlController ----
        .route("/saml2", ported(get(saml::metadata)))
        .route("/login/saml", ported(get(saml::new_no_id).post(saml::create)))
        .route("/login/saml/logout", ported(get(saml::destroy).post(saml::destroy)))
        .route("/login/saml/{id}", ported(get(saml::new_with_id)))
        .route("/saml_consume", ported(post(saml::create)))
        .route("/saml_logout", ported(get(saml::destroy)))
        .route("/saml_observee", ported(get(saml::observee_validation)))
        .route("/login", ported(get(login::login_new)))
        .route(
            "/login/canvas",
            ported(get(login_pages::canvas_new).post(login::canvas_create)),
        )
        .route("/login/ldap", ported(get(login_pages::ldap_new)))
        .route("/login/canvas/forgot-password", ported(get(login_pages::canvas_new)))
        .route("/login/canvas/register", ported(get(login_pages::canvas_new)))
        .route("/login/canvas/register/student", ported(get(login_pages::canvas_new)))
        .route("/login/canvas/register/parent", ported(get(login_pages::canvas_new)))
        .route("/login/canvas/register/teacher", ported(get(login_pages::canvas_new)))
        .route("/login/canvas.json", ported(post(login::canvas_create)))
        .route("/login/{id}", ported(get(login::login_new_with_id).post(login::saml_create)))
        // ---- Login::OpenidConnectController#new, Login::OAuth2Controller#create ----
        .route("/login/openid_connect/{id}", ported(get(login::oidc_new_with_id)))
        .route("/login/oauth2/callback", ported(get(login::oauth2_callback).post(login::oauth2_callback)))
        .route(
            "/logout",
            ported(
                get(login::logout_landing)
                    .delete(login::logout_destroy)
                    .post(login::logout_post),
            ),
        )
        // ---- OAuth2ProviderController ----
        .route("/login/oauth2/auth", ported(get(oauth2::auth)))
        .route("/login/oauth2/confirm", ported(get(login_pages::oauth2_confirm)))
        .route("/login/oauth2/accept", ported(post(oauth2::accept)))
        .route("/login/oauth2/deny", ported(get(oauth2::deny).post(oauth2::deny)))
        .route(
            "/login/oauth2/token",
            ported(post(oauth2::token).delete(oauth2::destroy)),
        )
        // ---- AuthenticationProvidersController ----
        .route(
            "/api/v1/accounts/{account_id}/authentication_providers",
            ported(get(providers::api_index).post(providers::api_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/authentication_providers.json",
            ported(get(providers::api_index).post(providers::api_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/authentication_providers/{id}",
            ported(
                get(providers::api_show)
                    .put(providers::api_update)
                    .delete(providers::api_destroy),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/authentication_providers/{id}/restore",
            ported(put(providers::restore)),
        )
        .route(
            "/api/v1/accounts/{account_id}/sso_settings",
            ported(
                get(providers::api_show_sso_settings).put(providers::api_update_sso_settings),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/sso_settings.json",
            ported(
                get(providers::api_show_sso_settings).put(providers::api_update_sso_settings),
            ),
        )
        .route(
            "/accounts/{account_id}/authentication_providers",
            ported(
                get(auth_providers_page::web_index)
                    .post(providers::web_create)
                    .delete(providers::web_destroy_all),
            ),
        )
        .route(
            "/accounts/{account_id}/authentication_providers/{id}",
            ported(
                get(providers::api_show)
                    .post(providers::web_post_member)
                    .put(providers::web_update)
                    .patch(providers::web_update)
                    .delete(providers::web_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/authentication_providers/{id}/refresh_metadata.json",
            ported(get(providers::refresh_metadata)),
        )
        .route(
            "/accounts/{account_id}/authentication_providers/{id}/refresh_metadata",
            ported(get(providers::refresh_metadata)),
        )
        .route(
            "/accounts/{account_id}/authentication_providers/{id}/debugging",
            ported(
                get(provider_debugging::show)
                    .put(provider_debugging::start)
                    .delete(provider_debugging::stop)
                    .post(provider_debugging::method_override),
            ),
        )
        .route(
            "/accounts/{account_id}/sso_settings",
            ported(
                post(providers::web_post_sso_settings)
                    .put(providers::web_update_sso_settings),
            ),
        )
        // ---- LoginController#session_token (API alias), JwtsController#create, InstAccessTokensController#create ----
        .route(
            "/api/v1/login/session_token",
            ported(get(session_token::session_token)),
        )
        .route(
            "/api/v1/login/session_token.json",
            ported(get(session_token::session_token)),
        )
        .route("/api/v1/jwts", ported(post(jwts::create)))
        .route("/api/v1/jwts.json", ported(post(jwts::create)))
        .route(
            "/api/v1/inst_access_tokens",
            ported(post(jwts::inst_access_token_create)),
        )
        .route(
            "/api/v1/inst_access_tokens.json",
            ported(post(jwts::inst_access_token_create)),
        )
        // ---- Medium-tier unregistered auth routes (OTP, CAS, OIDC/OAuth2, SAML IdP discovery, external observers) ----
        .route("/login/otp/cancel", ported(delete(otp_extra::cancel_otp)))
        .route("/login/otp/sms", ported(post(otp::send_via_sms)))
        .route("/users/{user_id}/mfa", ported(delete(otp_extra::destroy_mfa)))
        .route(
            "/users/self/otps",
            ported(get(otp_extra::otps_index).delete(otp_extra::otps_destroy_all)),
        )
        .route(
            "/login/cas/{id}",
            ported(get(cas::new_with_id).post(cas::destroy_with_id)),
        )
        .route("/login/google/{id}", ported(get(oidc::google_new_with_id)))
        .route("/login/microsoft/{id}", ported(get(oidc::microsoft_new_with_id)))
        .route("/login/clever/{id}", ported(get(oidc::clever_new_with_id)))
        .route("/login/clever/callback", ported(get(oidc::clever_callback)))
        .route("/login/oauth/callback", ported(get(otp_extra::oauth1_callback)))
        .route(
            "/login/openid_connect/logout",
            ported(post(oidc::backchannel_logout)),
        )
        .route(
            "/login/saml_idp_discovery/{id}",
            ported(get(saml::idp_discovery_with_id)),
        )
        .route(
            "/external_auth_observers/redirect_login",
            ported(post(otp_extra::external_auth_observer_redirect_login)),
        )
}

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

/// `api_find(User, raw)` in the request domain, restricted to active users.
pub async fn resolve_user_id(
    ctx: &Ctx,
    raw: &str,
    current_user_id: i64,
) -> Result<Option<i64>, Fallback> {
    let clean = strip_json_ext(raw);
    if clean == "self" {
        return Ok(Some(current_user_id));
    }
    let pool = ctx.app.db.default_pool();
    let Some(id) = crate::api::find::user_id(pool, ctx.domain_root_account.id, Some(current_user_id), clean).await? else {
        return Ok(None);
    };
    let user = db::find_active_user(pool, id)
        .await
        .map_err(crate::api::raised::db_err)?;
    Ok(user.map(|u| u.id))
}

/// `api_find(Account, raw)`: `"self"`, `"site_admin"`, `"default"`, or numeric id.
pub async fn resolve_account(
    ctx: &Ctx,
    raw: &str,
) -> Result<Option<AuthAccountRow>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let clean = strip_json_ext(raw);
    let id = match clean {
        "self" => ctx.domain_root_account.id,
        "site_admin" => crate::site_admin::id(ctx).await?,
        "default" => crate::site_admin::default_id(ctx).await?,
        other => match crate::api::find::account_id(ctx, other).await? {
            Some(id) => id,
            None => return not_found(ctx),
        },
    };
    let acct = db::find_account(pool, id)
        .await
        .map_err(crate::api::raised::db_err)?
        .filter(|a| a.workflow_state != "deleted");
    if acct.is_none() {
        return not_found(ctx);
    }
    Ok(acct)
}

/// A logged-out request gets `require_user`'s answer (the API's 401, a
/// page's login redirect) before the lookup raises.
fn not_found(ctx: &Ctx) -> Result<Option<AuthAccountRow>, Fallback> {
    if ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    Ok(None)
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

pub fn fmt_time_opt(t: Option<NaiveDateTime>) -> Value {
    match t {
        Some(ts) => Value::String(fmt_time(ts)),
        None => Value::Null,
    }
}

/// Parse ISO-8601 / RFC3339 / `YYYY-MM-DD` / `YYYY-MM-DD HH:MM:SS` datetimes (UTC default).
pub fn parse_ruby_datetime(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S %Z",
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S%.f %z",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
            return Some(dt.with_timezone(&Utc));
        }
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(ndt.and_utc());
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0).map(|ndt| ndt.and_utc());
    }
    None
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

/// Read a string setting from serialized `accounts.settings` Psych YAML.
pub fn account_setting_str(settings_yaml: Option<&str>, key: &str) -> Option<String> {
    let raw = settings_yaml?;
    let entries = match yaml::decode(raw) {
        Ok(Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)) => e,
        _ => return None,
    };
    for (k, v) in entries {
        let name = match &k {
            Yaml::Symbol(s) | Yaml::Str(s) => s.as_str(),
            _ => continue,
        };
        if name == key {
            return match v {
                Yaml::Str(s) if !s.is_empty() => Some(s),
                Yaml::Symbol(s) if !s.is_empty() => Some(s),
                Yaml::Int(n) => Some(n.to_string()),
                Yaml::Hash(inner) | Yaml::HashWithIndifferentAccess(inner) => {
                    inner.into_iter().find_map(|(ik, iv)| match (&ik, iv) {
                        (Yaml::Symbol(s) | Yaml::Str(s), Yaml::Str(val))
                            if s == "value" && !val.is_empty() =>
                        {
                            Some(val)
                        }
                        _ => None,
                    })
                }
                _ => None,
            };
        }
    }
    None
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
