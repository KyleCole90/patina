//! `AuthenticationProvidersController`:
//! - `GET    /api/v1/accounts/:account_id/authentication_providers`
//! - `POST   /api/v1/accounts/:account_id/authentication_providers`
//! - `GET    /api/v1/accounts/:account_id/authentication_providers/:id`
//! - `PUT    /api/v1/accounts/:account_id/authentication_providers/:id`
//! - `DELETE /api/v1/accounts/:account_id/authentication_providers/:id`
//! - `GET    /api/v1/accounts/:account_id/sso_settings`
//! - `PUT    /api/v1/accounts/:account_id/sso_settings`
//! - HTML write routes:
//!   - `POST      /accounts/:account_id/authentication_providers`
//!   - `DELETE    /accounts/:account_id/authentication_providers`
//!   - `PUT/PATCH /accounts/:account_id/authentication_providers/:id`
//!   - `DELETE    /accounts/:account_id/authentication_providers/:id`
//!   - `PUT       /accounts/:account_id/sso_settings`

use std::time::Duration;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthProviderRow};
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::crypto::encrypt_canvas_password;
use super::{
    Outcome, account_setting_bool, account_setting_str, eval_policy, resolve_account,
    strip_json_ext,
};
use crate::AppState;
use crate::api::params::{Param, Params};
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;
use crate::redirect;

pub const VALID_AUTH_TYPES: &[&str] = &[
    "apple",
    "canvas",
    "cas",
    "clever",
    "facebook",
    "github",
    "google",
    "ldap",
    "linkedin",
    "microsoft",
    "openid_connect",
    "saml",
    "saml_idp_discovery",
];

const CANVAS_ALLOWED_FEDERATED_ATTRIBUTES: &[&str] = &[
    "admin_roles",
    "display_name",
    "email",
    "given_name",
    "integration_id",
    "locale",
    "name",
    "sis_user_id",
    "sortable_name",
    "surname",
    "time_zone",
];

const SAML_RSA_SHA1: &str = "http://www.w3.org/2000/09/xmldsig#rsa-sha1";
const SAML_RSA_SHA256: &str = "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256";
const SAML_NAMEID_UNSPECIFIED: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified";

fn is_valid_auth_type(t: &str) -> bool {
    VALID_AUTH_TYPES.contains(&t)
}

fn is_singleton(auth_type: &str) -> bool {
    matches!(
        auth_type,
        "canvas" | "apple" | "facebook" | "github" | "linkedin"
    )
}

fn is_delegated(auth_type: &str) -> bool {
    matches!(
        auth_type,
        "cas"
            | "saml"
            | "saml_idp_discovery"
            | "apple"
            | "clever"
            | "facebook"
            | "github"
            | "google"
            | "linkedin"
            | "microsoft"
            | "openid_connect"
    )
}

fn recognized_federated_attributes(auth_type: &str) -> Option<&'static [&'static str]> {
    match auth_type {
        "cas" | "saml" | "openid_connect" => None,
        "apple" => Some(&["email", "firstName", "lastName", "sub"]),
        "clever" => Some(&[
            "id",
            "sis_id",
            "email",
            "student_number",
            "teacher_number",
            "state_id",
            "district_username",
            "first_name",
            "last_name",
            "home_language",
        ]),
        "facebook" => Some(&["email", "first_name", "id", "last_name", "locale", "name"]),
        "github" => Some(&["email", "id", "login", "name"]),
        "google" => Some(&["email", "family_name", "given_name", "locale", "name", "sub"]),
        "linkedin" => Some(&["emailAddress", "firstName", "id", "lastName"]),
        "microsoft" => Some(&["email", "name", "preferred_username", "oid", "sub", "upn"]),
        _ => Some(&[]),
    }
}

fn supports_federated_attributes(auth_type: &str) -> bool {
    match recognized_federated_attributes(auth_type) {
        None => true,
        Some(list) => !list.is_empty(),
    }
}

fn value_to_bool(v: &str) -> bool {
    let s = v.trim().to_ascii_lowercase();
    !matches!(s.as_str(), "" | "0" | "f" | "false" | "off" | "no" | "n")
}

fn param_bool(p: &Param) -> bool {
    match p {
        Param::Bool(b) => *b,
        Param::Num(s) => value_to_bool(s),
        Param::Null => false,
        Param::Str(s) => value_to_bool(s),
        _ => true,
    }
}

fn param_str(p: &Param) -> Option<String> {
    match p {
        Param::Null => None,
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        Param::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        _ => None,
    }
}

fn param_nonempty_str(p: &Param) -> Option<String> {
    param_str(p).and_then(|s| if s.trim().is_empty() { None } else { Some(s) })
}

fn auth_over_tls_setting(val: Option<&str>, tls_required: bool) -> Result<Option<String>, String> {
    match val.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("false") | Some("f") | Some("0") => Ok(if tls_required {
            Some("simple_tls".to_string())
        } else {
            None
        }),
        Some("true") | Some("t") | Some("1") | Some("simple_tls") => {
            Ok(Some("simple_tls".to_string()))
        }
        Some("start_tls") => Ok(Some("start_tls".to_string())),
        Some(other) => Err(format!("invalid auth_over_tls setting: {other}")),
    }
}

fn parse_settings_obj(raw: &str) -> Map<String, Value> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

fn account_mfa_settings(account: &AuthAccountRow) -> &'static str {
    let Some(raw) = account.settings.as_deref() else {
        return "disabled";
    };
    let Ok(Yaml::Hash(entries)) = yaml::decode(raw) else {
        return "disabled";
    };
    for (k, v) in entries {
        let key_match = match &k {
            Yaml::Symbol(s) | Yaml::Str(s) => s == "mfa_settings",
            _ => false,
        };
        if key_match {
            return match v {
                Yaml::Symbol(s) | Yaml::Str(s) => match s.as_str() {
                    "required" => "required",
                    "optional" => "optional",
                    _ => "disabled",
                },
                _ => "disabled",
            };
        }
    }
    "disabled"
}

fn provider_mfa_required(ap: &AuthProviderRow, account: &AuthAccountRow) -> bool {
    match account_mfa_settings(account) {
        "disabled" => false,
        "required" => true,
        _ => parse_settings_obj(&ap.settings)
            .get("mfa_required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

fn provider_skip_internal_mfa(ap: &AuthProviderRow) -> bool {
    parse_settings_obj(&ap.settings)
        .get("skip_internal_mfa")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn provider_otp_via_sms(ap: &AuthProviderRow) -> bool {
    let settings = parse_settings_obj(&ap.settings);
    match settings.get("otp_via_sms") {
        Some(v) => v.as_bool().unwrap_or(false),
        None => true,
    }
}

fn provider_federated_attributes_for_api(ap: &AuthProviderRow) -> Value {
    let settings = parse_settings_obj(&ap.settings);
    let fed = match settings.get("federated_attributes") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    if ap.jit_provisioning {
        Value::Object(fed)
    } else {
        let mut out = Map::new();
        for (k, v) in fed {
            if let Value::Object(cfg) = v {
                let prov_only = cfg
                    .get("provisioning_only")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                if prov_only {
                    continue;
                }
                let attr = cfg.get("attribute").cloned().unwrap_or(Value::Null);
                out.insert(k, attr);
            }
        }
        Value::Object(out)
    }
}

fn opt_str(s: &Option<String>) -> Value {
    match s {
        Some(v) => Value::String(v.clone()),
        None => Value::Null,
    }
}

fn aac_json(
    ap: &AuthProviderRow,
    account: &AuthAccountRow,
    verify_ldap_certs: bool,
    default_recaptcha_enable: bool,
) -> Value {
    let auth_type = ap.auth_type.as_deref().unwrap_or("");
    let settings = parse_settings_obj(&ap.settings);
    let acct_settings = account.settings.as_deref();
    let mut obj = Map::new();
    obj.insert("auth_type".into(), Value::String(auth_type.to_string()));
    obj.insert("id".into(), Value::from(ap.id));
    obj.insert(
        "position".into(),
        ap.position.map(Value::from).unwrap_or(Value::Null),
    );
    obj.insert(
        "mfa_required".into(),
        Value::Bool(provider_mfa_required(ap, account)),
    );
    obj.insert(
        "skip_internal_mfa".into(),
        Value::Bool(provider_skip_internal_mfa(ap)),
    );
    obj.insert("otp_via_sms".into(), Value::Bool(provider_otp_via_sms(ap)));

    match auth_type {
        "canvas" => {
            let self_reg = if ap.jit_provisioning {
                ap.auth_filter
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null)
            } else {
                Value::String("none".into())
            };
            obj.insert("self_registration".into(), self_reg);
            let captcha = match settings.get("enable_captcha").and_then(|v| v.as_bool()) {
                Some(b) => b,
                None => default_recaptcha_enable,
            };
            obj.insert("enable_captcha".into(), Value::Bool(captcha));
        }
        "cas" => {
            obj.insert("auth_base".into(), opt_str(&ap.auth_base));
            obj.insert("log_in_url".into(), opt_str(&ap.log_in_url));
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
            obj.insert(
                "unknown_user_url".into(),
                opt_str(&account_setting_str(acct_settings, "unknown_user_url")),
            );
        }
        "ldap" => {
            obj.insert("auth_host".into(), opt_str(&ap.auth_host));
            obj.insert(
                "auth_port".into(),
                ap.auth_port.map(Value::from).unwrap_or(Value::Null),
            );
            let tls = auth_over_tls_setting(ap.auth_over_tls.as_deref(), verify_ldap_certs)
                .unwrap_or_else(|_| ap.auth_over_tls.clone());
            obj.insert("auth_over_tls".into(), opt_str(&tls));
            obj.insert("auth_base".into(), opt_str(&ap.auth_base));
            obj.insert("auth_filter".into(), opt_str(&ap.auth_filter));
            obj.insert("auth_username".into(), opt_str(&ap.auth_username));
            obj.insert("identifier_format".into(), opt_str(&ap.identifier_format));
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert("internal_ca".into(), opt_str(&ap.internal_ca));
            obj.insert(
                "verify_tls_cert_opt_in".into(),
                Value::Bool(ap.verify_tls_cert_opt_in),
            );
        }
        "saml" => {
            obj.insert("log_in_url".into(), opt_str(&ap.log_in_url));
            obj.insert("log_out_url".into(), opt_str(&ap.log_out_url));
            obj.insert(
                "requested_authn_context".into(),
                opt_str(&ap.requested_authn_context),
            );
            obj.insert(
                "certificate_fingerprint".into(),
                opt_str(&ap.certificate_fingerprint),
            );
            obj.insert("identifier_format".into(), opt_str(&ap.identifier_format));
            let login_attr = match ap.login_attribute.as_deref() {
                None | Some("nameid") => "NameID".to_string(),
                Some("eduPersonPrincipalName_stripped") => "eduPersonPrincipalName".to_string(),
                Some(s) => s.to_string(),
            };
            obj.insert("login_attribute".into(), Value::String(login_attr));
            obj.insert("idp_entity_id".into(), opt_str(&ap.idp_entity_id));
            obj.insert(
                "parent_registration".into(),
                Value::Bool(ap.parent_registration),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert("metadata_uri".into(), opt_str(&ap.metadata_uri));
            let sig_alg = settings
                .get("sig_alg")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null);
            obj.insert("sig_alg".into(), sig_alg);
            let strip = ap.login_attribute.as_deref() == Some("eduPersonPrincipalName_stripped")
                || settings
                    .get("strip_domain_from_login_attribute")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            obj.insert("strip_domain_from_login_attribute".into(), Value::Bool(strip));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
            obj.insert(
                "change_password_url".into(),
                opt_str(&account_setting_str(acct_settings, "change_password_url")),
            );
            obj.insert(
                "login_handle_name".into(),
                opt_str(&account_setting_str(acct_settings, "login_handle_name")),
            );
            obj.insert(
                "unknown_user_url".into(),
                opt_str(&account_setting_str(acct_settings, "unknown_user_url")),
            );
        }
        "facebook" => {
            obj.insert("app_id".into(), opt_str(&ap.entity_id));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .unwrap_or_else(|| "id".to_string()),
                ),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "github" => {
            obj.insert("domain".into(), opt_str(&ap.auth_host));
            obj.insert("client_id".into(), opt_str(&ap.entity_id));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .unwrap_or_else(|| "id".to_string()),
                ),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "google" => {
            obj.insert("client_id".into(), opt_str(&ap.entity_id));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .unwrap_or_else(|| "sub".to_string()),
                ),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert("hosted_domain".into(), opt_str(&ap.auth_filter));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "clever" => {
            obj.insert("client_id".into(), opt_str(&ap.entity_id));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .unwrap_or_else(|| "id".to_string()),
                ),
            );
            obj.insert("district_id".into(), opt_str(&ap.auth_filter));
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "linkedin" => {
            obj.insert("client_id".into(), opt_str(&ap.entity_id));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .unwrap_or_else(|| "id".to_string()),
                ),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "apple" => {
            obj.insert("client_id".into(), opt_str(&ap.entity_id));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .unwrap_or_else(|| "sub".to_string()),
                ),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "microsoft" => {
            obj.insert("application_id".into(), opt_str(&ap.entity_id));
            obj.insert("tenant".into(), opt_str(&ap.auth_filter));
            let tenants: Vec<Value> = ap
                .auth_filter
                .as_deref()
                .map(|s| {
                    s.split(',')
                        .map(|t| t.trim())
                        .filter(|t| !t.is_empty())
                        .map(|t| Value::String(t.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            obj.insert("tenants".into(), Value::Array(tenants));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "tid+oid".to_string()),
                ),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "openid_connect" => {
            obj.insert("client_id".into(), opt_str(&ap.entity_id));
            obj.insert("issuer".into(), opt_str(&ap.idp_entity_id));
            obj.insert("authorize_url".into(), opt_str(&ap.log_in_url));
            obj.insert("token_url".into(), opt_str(&ap.auth_base));
            obj.insert("scope".into(), opt_str(&ap.requested_authn_context));
            obj.insert(
                "login_attribute".into(),
                Value::String(
                    ap.login_attribute
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "sub".to_string()),
                ),
            );
            obj.insert("end_session_endpoint".into(), opt_str(&ap.log_out_url));
            obj.insert(
                "userinfo_endpoint".into(),
                settings
                    .get("userinfo_endpoint")
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
            obj.insert(
                "token_endpoint_auth_method".into(),
                settings
                    .get("token_endpoint_auth_method")
                    .cloned()
                    .unwrap_or_else(|| Value::String("client_secret_post".to_string())),
            );
            obj.insert(
                "jwks_uri".into(),
                settings.get("jwks_uri").cloned().unwrap_or(Value::Null),
            );
            obj.insert("discovery_url".into(), opt_str(&ap.metadata_uri));
            obj.insert(
                "federated_attributes".into(),
                provider_federated_attributes_for_api(ap),
            );
        }
        "saml_idp_discovery" => {
            obj.insert("log_in_url".into(), opt_str(&ap.log_in_url));
            obj.insert("idp_entity_id".into(), opt_str(&ap.idp_entity_id));
            obj.insert("jit_provisioning".into(), Value::Bool(ap.jit_provisioning));
        }
        _ => {}
    }

    Value::Object(obj)
}

enum ParamSrc<'a> {
    Top(&'a Params),
    Map(&'a indexmap::IndexMap<String, Param>),
}

impl<'a> ParamSrc<'a> {
    fn get(&self, key: &str) -> Option<&'a Param> {
        match self {
            ParamSrc::Top(p) => p.value(key),
            ParamSrc::Map(m) => m.get(key),
        }
    }

    fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    fn str_val(&self, key: &str) -> Option<String> {
        self.get(key).and_then(param_str)
    }

    fn nonempty_str(&self, key: &str) -> Option<String> {
        self.get(key).and_then(param_nonempty_str)
    }
}

fn aac_param_src(params: &Params) -> ParamSrc<'_> {
    if let Some(Param::Hash(m)) = params.value("authentication_provider") {
        ParamSrc::Map(m)
    } else {
        ParamSrc::Top(params)
    }
}

async fn check_root_account_management(
    call: &Call,
    account: &AuthAccountRow,
    api_req: bool,
) -> Result<Option<Response>, Fallback> {
    if account.parent_account_id.is_some() {
        return Ok(Some(redirect::found(&format!("/accounts/{}", account.id))));
    }
    let Some(user_id) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(Some(if api_req {
            call.error(ApiError::Unauthenticated)
        } else {
            redirect::found("/login")
        }));
    };
    let granted = eval_policy(&call.ctx, &[user_id], &[account.id], |p| {
        p.grants(
            p.account(AccountId(account.id)),
            Some(UserId(user_id)),
            "manage_account_settings",
        )
    })
    .await?;
    if !granted {
        return Ok(Some(if api_req {
            call.error(ApiError::Unauthorized)
        } else {
            redirect::found("/")
        }));
    }
    Ok(None)
}

async fn load_aac(
    pool: &canvas_db::PgPool,
    account_id: i64,
    raw_id: &str,
) -> Result<Option<AuthProviderRow>, Fallback> {
    let id_str = strip_json_ext(raw_id);
    if is_valid_auth_type(id_str) {
        db::find_active_auth_provider_by_type(pool, account_id, id_str)
            .await
            .map_err(crate::api::raised::db_err)
    } else if let Ok(id) = id_str.parse::<i64>() {
        db::find_active_auth_provider_by_id(pool, account_id, id)
            .await
            .map_err(crate::api::raised::db_err)
    } else {
        Ok(None)
    }
}

fn validate_and_normalize_federated_attributes(
    auth_type: &str,
    param: &Param,
) -> Result<Map<String, Value>, String> {
    if matches!(param, Param::Str(s) if s.is_empty()) || matches!(param, Param::Null) {
        return Ok(Map::new());
    }
    let Param::Hash(raw_map) = param else {
        return Ok(Map::new());
    };
    let mut normalized = Map::new();
    let mut bad_keys = Vec::new();
    for k in raw_map.keys() {
        if !CANVAS_ALLOWED_FEDERATED_ATTRIBUTES.contains(&k.as_str()) {
            bad_keys.push(k.clone());
        }
    }
    if !bad_keys.is_empty() {
        return Err(format!(
            "{} is not an attribute that can be federated",
            bad_keys.join(", ")
        ));
    }

    let allowed_provider_attrs = recognized_federated_attributes(auth_type);
    for (k, v) in raw_map {
        let mut entry = Map::new();
        match v {
            Param::Str(s) => {
                entry.insert("attribute".into(), Value::String(s.clone()));
                // Rails sets `autoconfirm` on the plain hash after storing it
                // into the params' HashWithIndifferentAccess, which copied it,
                // so a string definition is saved without `autoconfirm`
                entry.insert("provisioning_only".into(), Value::Bool(false));
            }
            Param::Hash(h) => {
                let mut bad_sub = Vec::new();
                for sub_k in h.keys() {
                    if sub_k != "attribute"
                        && sub_k != "provisioning_only"
                        && !(sub_k == "autoconfirm" && k == "email")
                    {
                        bad_sub.push(sub_k.clone());
                    }
                }
                if !bad_sub.is_empty() {
                    return Err(format!(
                        "unrecognized key {} in {k} attribute definition",
                        bad_sub.join(", ")
                    ));
                }
                let Some(attr_p) = h.get("attribute") else {
                    return Err(format!("missing key attribute in {k} attribute definition"));
                };
                let attr_s = param_str(attr_p).unwrap_or_default();
                entry.insert("attribute".into(), Value::String(attr_s));
                let prov_only = h.get("provisioning_only").map(param_bool).unwrap_or(false);
                entry.insert("provisioning_only".into(), Value::Bool(prov_only));
                if k == "email" {
                    let autoconfirm = h.get("autoconfirm").map(param_bool).unwrap_or(false);
                    entry.insert("autoconfirm".into(), Value::Bool(autoconfirm));
                }
            }
            _ => {
                return Err(format!("invalid attribute definition for {k}"));
            }
        }
        if let Some(allowed) = allowed_provider_attrs {
            let attr_val = entry
                .get("attribute")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if !allowed.contains(&attr_val) {
                return Err(format!("{attr_val} is not a valid attribute"));
            }
        }
        normalized.insert(k.clone(), Value::Object(entry));
    }

    Ok(normalized)
}

fn validate_http_url(raw: &str) -> Result<String, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(());
    }
    if trimmed.bytes().any(|b| {
        b <= 0x20
            || b == 0x7f
            || matches!(
                b,
                b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`'
            )
    }) {
        return Err(());
    }
    let normalized = if trimmed.contains("://") {
        trimmed.to_string()
    } else if let Some(colon) = trimmed.find(':') {
        let maybe_scheme = &trimmed[..colon];
        if !maybe_scheme.is_empty()
            && maybe_scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && maybe_scheme.as_bytes()[0].is_ascii_alphabetic()
        {
            let scheme_lower = maybe_scheme.to_ascii_lowercase();
            if scheme_lower != "http" && scheme_lower != "https" {
                return Err(());
            }
            trimmed.to_string()
        } else {
            format!("http://{trimmed}")
        }
    } else {
        format!("http://{trimmed}")
    };

    let (scheme, rest) = normalized.split_once("://").ok_or(())?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "http" && scheme_lower != "https" {
        return Err(());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.trim().is_empty() {
        return Err(());
    }
    Ok(normalized)
}

fn is_valid_uri_loose(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return true;
    }
    !s.bytes().any(|b| {
        b <= 0x20
            || b == 0x7f
            || matches!(
                b,
                b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`'
            )
    })
}

/// AuthenticationProvider::SAML#synthetic_idp_metadata
pub fn build_synthetic_saml_metadata(ap: &AuthProviderRow, certs: &[String]) -> String {
    use canvas_xmlsec::{metadata::HTTP_REDIRECT, xml_attr};

    let entity_id = xml_attr(ap.idp_entity_id.as_deref().unwrap_or_default());
    let id = super::saml::random_saml_id();
    let login = xml_attr(ap.log_in_url.as_deref().unwrap_or_default());
    let mut services = String::new();
    for cert in certs {
        services.push_str(&super::saml::signing_descriptor(&super::saml::key_info_xml(cert)));
    }
    if let Some(url) = ap.log_out_url.as_deref().filter(|v| !v.is_empty()) {
        services.push_str(&format!(
            "    <md:SingleLogoutService Location=\"{}\" Binding=\"{HTTP_REDIRECT}\"/>\n",
            xml_attr(url),
        ));
    }
    format!(
        r#"<?xml version="1.0"?>
<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" xmlns:dsig="http://www.w3.org/2000/09/xmldsig#" xmlns:xenc="http://www.w3.org/2001/04/xmlenc#" entityID="{entity_id}" ID="{id}">
  <md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
{services}    <md:SingleSignOnService Location="{login}" Binding="{HTTP_REDIRECT}"/>
  </md:IDPSSODescriptor>
</md:EntityDescriptor>
"#
    )
}

pub(super) fn update_account_yaml_settings(
    account: &AuthAccountRow,
    updates: &[(&str, Option<Yaml>)],
) -> String {
    let mut entries = match account.settings.as_deref().and_then(|s| yaml::decode(s).ok()) {
        Some(Yaml::Hash(e)) => e,
        _ => Vec::new(),
    };
    for (key, new_val) in updates {
        entries.retain(|(k, _)| !matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key));
        if let Some(v) = new_val {
            entries.push((Yaml::Symbol((*key).to_string()), v.clone()));
        }
    }
    yaml::encode(&Yaml::Hash(entries))
}

fn apply_provider_params(
    ap: &mut AuthProviderRow,
    account: &AuthAccountRow,
    src: &ParamSrc<'_>,
    is_create: bool,
    verify_ldap_certs: bool,
    encryption_key: &str,
) -> Result<(), (StatusCode, Value)> {
    let auth_type = ap.auth_type.clone().unwrap_or_default();
    let mut settings = parse_settings_obj(&ap.settings);
    if supports_federated_attributes(&auth_type) {
        settings.entry("federated_attributes").or_insert_with(|| json!({}));
    }

    if let Some(opt) = src.nonempty_str("mfa_option") {
        let mfa_req = if account_mfa_settings(account) == "disabled" {
            false
        } else {
            opt == "required"
        };
        settings.insert("mfa_required".into(), Value::Bool(mfa_req));
        settings.insert("skip_internal_mfa".into(), Value::Bool(opt == "bypass"));
    } else {
        if let Some(p) = src.get("mfa_required") {
            let v = if account_mfa_settings(account) == "disabled" {
                false
            } else {
                param_bool(p)
            };
            settings.insert("mfa_required".into(), Value::Bool(v));
        }
        if let Some(p) = src.get("skip_internal_mfa") {
            settings.insert("skip_internal_mfa".into(), Value::Bool(param_bool(p)));
        }
    }
    if let Some(p) = src.get("otp_via_sms") {
        settings.insert("otp_via_sms".into(), Value::Bool(param_bool(p)));
    }

    if supports_federated_attributes(&auth_type)
        && let Some(fed_p) = src.get("federated_attributes")
    {
        match validate_and_normalize_federated_attributes(&auth_type, fed_p) {
            Ok(fed_map) => {
                settings.insert("federated_attributes".into(), Value::Object(fed_map));
            }
            Err(msg) => {
                return Err((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "errors": [{ "field": "federated_attributes", "message": msg }] }),
                ));
            }
        }
    }

    match auth_type.as_str() {
        "canvas" => {
            if let Some(p) = src.get("self_registration") {
                match param_str(p).as_deref() {
                    Some("none") => {
                        ap.jit_provisioning = false;
                        ap.auth_filter = None;
                    }
                    Some("observer") => {
                        ap.jit_provisioning = true;
                        ap.auth_filter = Some("observer".to_string());
                    }
                    Some("all") => {
                        ap.jit_provisioning = true;
                        ap.auth_filter = Some("all".to_string());
                    }
                    _ => {
                        let b = param_bool(p);
                        ap.jit_provisioning = b;
                        ap.auth_filter = if b { Some("all".to_string()) } else { None };
                    }
                }
            }
            if let Some(p) = src.get("enable_captcha") {
                settings.insert("enable_captcha".into(), Value::Bool(param_bool(p)));
            }
        }
        "cas" => {
            if src.has("auth_base") {
                ap.auth_base = src.str_val("auth_base");
            }
            if src.has("log_in_url") {
                ap.log_in_url = src.str_val("log_in_url");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "ldap" => {
            if src.has("auth_host") {
                ap.auth_host = src.str_val("auth_host");
            }
            if src.has("auth_port") {
                ap.auth_port = src
                    .str_val("auth_port")
                    .and_then(|s| s.trim().parse::<i32>().ok());
            }
            if src.has("auth_over_tls") {
                let raw = src.str_val("auth_over_tls");
                match auth_over_tls_setting(raw.as_deref(), verify_ldap_certs) {
                    Ok(v) => ap.auth_over_tls = v,
                    Err(msg) => {
                        return Err((
                            StatusCode::BAD_REQUEST,
                            json!({ "errors": [{ "message": msg }] }),
                        ));
                    }
                }
            } else if is_create {
                ap.auth_over_tls = Some("start_tls".to_string());
            }
            if src.has("auth_base") {
                ap.auth_base = src.str_val("auth_base");
            }
            if src.has("auth_filter") {
                ap.auth_filter = src.str_val("auth_filter");
            }
            if src.has("auth_username") {
                ap.auth_username = src.str_val("auth_username");
            }
            if let Some(pw) = src.nonempty_str("auth_password") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("identifier_format") {
                ap.identifier_format = src.str_val("identifier_format");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
            if src.has("internal_ca") {
                ap.internal_ca = src.nonempty_str("internal_ca");
            }
            if let Some(p) = src.get("verify_tls_cert_opt_in") {
                ap.verify_tls_cert_opt_in = param_bool(p);
            }
        }
        "saml" => {
            if is_create {
                if !settings.contains_key("sig_alg") && src.nonempty_str("metadata").is_none() {
                    settings.insert("sig_alg".into(), Value::String(SAML_RSA_SHA256.to_string()));
                }
                if ap.identifier_format.is_none() {
                    ap.identifier_format = Some(SAML_NAMEID_UNSPECIFIED.to_string());
                }
            }
            if src.has("log_in_url") {
                ap.log_in_url = src.str_val("log_in_url");
            }
            if src.has("log_out_url") {
                ap.log_out_url = src.str_val("log_out_url");
            }
            if src.has("requested_authn_context") {
                ap.requested_authn_context = src.nonempty_str("requested_authn_context");
            }
            if src.has("certificate_fingerprint") {
                ap.certificate_fingerprint = src.str_val("certificate_fingerprint");
            }
            if src.has("identifier_format") {
                ap.identifier_format = src.str_val("identifier_format");
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if src.has("idp_entity_id") {
                ap.idp_entity_id = src.str_val("idp_entity_id");
            }
            if let Some(p) = src.get("parent_registration") {
                ap.parent_registration = param_bool(p);
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
            if src.has("metadata_uri") {
                let uri = src.nonempty_str("metadata_uri");
                if let Some(ref u) = uri
                    && !u.starts_with("http://")
                    && !u.starts_with("https://")
                    && !u.starts_with("urn:")
                {
                    return Err((
                        StatusCode::UNPROCESSABLE_ENTITY,
                        json!({
                            "errors": [{
                                "field": "metadata_uri",
                                "message": "Invalid metadata_uri"
                            }]
                        }),
                    ));
                }
                ap.metadata_uri = uri;
            }
            if src.has("sig_alg") {
                let raw = src.nonempty_str("sig_alg");
                let resolved = match raw.as_deref().map(|s| s.to_ascii_lowercase()).as_deref() {
                    None | Some("false") | Some("0") => Ok(None),
                    Some("rsa-sha1") => Ok(Some(SAML_RSA_SHA1.to_string())),
                    Some("rsa-sha256") => Ok(Some(SAML_RSA_SHA256.to_string())),
                    _ => match raw.as_deref() {
                        Some(SAML_RSA_SHA1) => Ok(Some(SAML_RSA_SHA1.to_string())),
                        Some(SAML_RSA_SHA256) => Ok(Some(SAML_RSA_SHA256.to_string())),
                        Some(other) => Err(format!("Unsupported signing algorithm {other}")),
                        None => Ok(None),
                    },
                };
                match resolved {
                    Ok(Some(alg)) => {
                        settings.insert("sig_alg".into(), Value::String(alg));
                    }
                    Ok(None) => {
                        settings.insert("sig_alg".into(), Value::Null);
                    }
                    Err(msg) => {
                        return Err((
                            StatusCode::UNPROCESSABLE_ENTITY,
                            json!({ "errors": [{ "field": "sig_alg", "message": msg }] }),
                        ));
                    }
                }
            }
            if let Some(p) = src.get("strip_domain_from_login_attribute") {
                settings.insert(
                    "strip_domain_from_login_attribute".into(),
                    Value::Bool(param_bool(p)),
                );
            }
            if let Some(ref u) = ap.log_in_url
                && !is_valid_uri_loose(u)
            {
                return Err((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "errors": [{ "field": "log_out_url", "message": "Log in URL is not a valid URI" }] }),
                ));
            }
            if let Some(ref u) = ap.log_out_url
                && !is_valid_uri_loose(u)
            {
                return Err((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "errors": [{ "field": "log_out_url", "message": "Log out URL is not a valid URI" }] }),
                ));
            }
            let metadata_source = settings
                .get("metadata_source")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let metadata_blank = settings
                .get("metadata")
                .and_then(|v| v.as_str())
                .map(|s| s.is_empty())
                .unwrap_or(true);
            if metadata_blank
                || metadata_source == "generated"
                || (metadata_source == "url" && ap.metadata_uri.is_none())
            {
                settings.insert(
                    "metadata".into(),
                    Value::String(build_synthetic_saml_metadata(ap, &super::saml_binding::signing_certificates(ap))),
                );
                settings.insert("metadata_source".into(), Value::String("generated".into()));
            }
        }
        "facebook" => {
            if src.has("app_id") {
                ap.entity_id = src.str_val("app_id");
            }
            if let Some(pw) = src.nonempty_str("app_secret") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "github" => {
            if src.has("domain") {
                ap.auth_host = src.str_val("domain");
            }
            if src.has("client_id") {
                ap.entity_id = src.str_val("client_id");
            }
            if let Some(pw) = src.nonempty_str("client_secret") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "google" => {
            if src.has("client_id") {
                ap.entity_id = src.str_val("client_id");
            }
            if let Some(pw) = src.nonempty_str("client_secret") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("hosted_domain") {
                ap.auth_filter = src.nonempty_str("hosted_domain").map(|s| s.trim().to_string());
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "clever" => {
            if src.has("client_id") {
                ap.entity_id = src.str_val("client_id");
            }
            if let Some(pw) = src.nonempty_str("client_secret") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("district_id") {
                ap.auth_filter = src.str_val("district_id");
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "linkedin" | "apple" => {
            if src.has("client_id") {
                ap.entity_id = src.str_val("client_id");
            }
            if let Some(pw) = src.nonempty_str("client_secret") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "microsoft" => {
            if src.has("application_id") {
                ap.entity_id = src.str_val("application_id");
            }
            if let Some(pw) = src.nonempty_str("application_secret") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("tenant") {
                ap.auth_filter = src.nonempty_str("tenant");
            }
            if let Some(Param::List(list)) = src.get("tenants") {
                let joined: Vec<String> = list.iter().filter_map(param_nonempty_str).collect();
                ap.auth_filter = if joined.is_empty() {
                    None
                } else {
                    Some(joined.join(","))
                };
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "openid_connect" => {
            if src.has("discovery_url") {
                ap.metadata_uri = src.nonempty_str("discovery_url");
            }
            if src.has("client_id") {
                ap.entity_id = src.str_val("client_id");
            }
            if let Some(pw) = src.nonempty_str("client_secret") {
                let (ct, iv) = encrypt_canvas_password(&pw, "instructure_auth", encryption_key);
                ap.auth_crypted_password = Some(ct);
                ap.auth_password_salt = Some(iv);
            }
            if src.has("issuer") {
                ap.idp_entity_id = src.str_val("issuer");
            }
            if src.has("authorize_url") {
                ap.log_in_url = src.str_val("authorize_url");
            }
            if src.has("token_url") {
                ap.auth_base = src.str_val("token_url");
            }
            if src.has("scope") {
                ap.requested_authn_context = src.str_val("scope");
            }
            if src.has("login_attribute") {
                ap.login_attribute = src.str_val("login_attribute");
            }
            if src.has("end_session_endpoint") {
                ap.log_out_url = src.str_val("end_session_endpoint");
            }
            if src.has("userinfo_endpoint") {
                settings.insert(
                    "userinfo_endpoint".into(),
                    src.nonempty_str("userinfo_endpoint")
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
            }
            if src.has("token_endpoint_auth_method") {
                let method = src
                    .nonempty_str("token_endpoint_auth_method")
                    .unwrap_or_else(|| "client_secret_basic".to_string());
                if method != "client_secret_basic" && method != "client_secret_post" {
                    return Err((
                        StatusCode::UNPROCESSABLE_ENTITY,
                        json!({
                            "errors": [{
                                "field": "token_endpoint_auth_method",
                                "message": "is not included in the list"
                            }]
                        }),
                    ));
                }
                settings.insert("token_endpoint_auth_method".into(), Value::String(method));
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        "saml_idp_discovery" => {
            if src.has("log_in_url") {
                ap.log_in_url = src.str_val("log_in_url");
            }
            if src.has("idp_entity_id") {
                ap.idp_entity_id = src.str_val("idp_entity_id");
            }
            if let Some(p) = src.get("jit_provisioning") {
                ap.jit_provisioning = param_bool(p);
            }
        }
        _ => {}
    }

    ap.settings = serde_json::to_string(&Value::Object(settings)).unwrap_or_else(|_| "{}".into());
    Ok(())
}

/// Only accept metadata after the complete document and all signing keys
/// have been validated. A failed refresh must leave the current IdP intact.
pub fn assign_saml(ap: &mut AuthProviderRow, xml: &str, source: &str) -> Result<(), String> {
    use canvas_xmlsec::metadata::{self, HTTP_REDIRECT, choose_endpoint};
    use rsa::pkcs8::{EncodePublicKey, LineEnding};

    let idp = metadata::assigned(xml, ap.idp_entity_id.as_deref())?;
    let mut settings = parse_settings_obj(&ap.settings);
    let mut fingerprints = Vec::new();
    let mut certs = Vec::new();
    let mut keys = Vec::new();
    let mut first = None;
    for (index, key) in idp.keys.iter().enumerate() {
        let signing = key.use_.as_deref().is_none_or(|v| v == "signing");
        if let Some(cert) = &key.x509 {
            let fp = canvas_xmlsec::keys::Certificate::from_base64(cert)
                .map_err(|_| "PEM_read_bio_X509: no start line")?.fingerprint();
            if index == 0 {
                first = Some(fp.clone());
            }
            if signing {
                fingerprints.push(fp);
                certs.push(cert);
            }
        }
        if signing && let Some(canvas_xmlsec::keys::PublicKey::Rsa(key)) = &key.key {
            keys.push(key.to_public_key_pem(LineEnding::LF).map_err(|e| e.to_string())?);
        }
    }
    let mut formats = Vec::new();
    for value in idp.formats {
        if super::auth_providers_page::SAML_NAME_ID_FORMATS.contains(&value.as_str()) && !formats.contains(&value) {
            formats.push(value);
        }
    }
    if formats.len() == 1 {
        ap.identifier_format = formats.pop();
    } else if !ap.identifier_format.as_ref().is_some_and(|f| formats.contains(f)) {
        ap.identifier_format = Some(SAML_NAMEID_UNSPECIFIED.into());
    }
    ap.idp_entity_id = idp.entity_id;
    ap.log_in_url = choose_endpoint(&idp.sso, HTTP_REDIRECT).and_then(|e| e.location.clone());
    ap.log_out_url = choose_endpoint(&idp.slo, HTTP_REDIRECT).and_then(|e| e.location.clone());
    ap.certificate_fingerprint = if fingerprints.is_empty() { first } else { Some(fingerprints.join(" ")) };
    settings.insert("signing_certificates".into(), json!(certs));
    settings.insert("signing_keys".into(), json!(keys));
    match idp.want_signed {
        Some(true) if settings.get("sig_alg").is_none_or(Value::is_null) => {
            settings.insert("sig_alg".into(), json!(SAML_RSA_SHA1));
        }
        Some(false) => { settings.insert("sig_alg".into(), Value::Null); }
        _ => {}
    }
    settings.insert("metadata".into(), json!(xml));
    settings.insert("metadata_source".into(), json!(source));
    ap.settings = Value::Object(settings).to_string();
    Ok(())
}

async fn download(ctx: &crate::ctx::Ctx, service: &str, url: &str) -> Result<String, String> {
    use crate::canvas_http;
    let fetch = canvas_http::request_checked("GET", url, &[], &[], ctx.app.test_mode);
    let result = canvas_http::timeout_protection(ctx.app.db.default_pool(), service, ctx.app.test_mode, ctx.clock, fetch)
        .await.map_err(|_| "Error reading timeout settings")?.ok_or("execution expired")?;
    let response = result.map_err(|e| canvas_http::ruby_error(&e, url).1)?;
    if !(200..300).contains(&response.status) {
        let reason = StatusCode::from_u16(response.status).ok().and_then(|s| s.canonical_reason()).unwrap_or("");
        return Err(format!("{} \"{reason}\"", response.status));
    }
    String::from_utf8(response.body).map_err(|_| "Invalid encoding".into())
}

const UK_FEDERATION: &str = "http://ukfederation.org.uk";
const UK_FEDERATION_DEFAULT_URL: &str = "http://metadata.ukfederation.org.uk/ukfederation-metadata.xml";
const INCOMMON_URN: &str = "urn:mace:incommon";
const INCOMMON_DEFAULT_URL: &str = "https://mdq.incommon.org/";

/// Bulk federation data is trusted only after verifying the whole
/// EntitiesDescriptor against the configured pin and its expiration.
pub fn verify_federation(ctx: &crate::ctx::Ctx, xml: &str) -> Result<(), String> {
    verify_federation_at(ctx.clock.now().timestamp(), xml)
}

/// [`verify_federation`] at a Unix time, for jobs without a request context.
pub fn verify_federation_at(now: i64, xml: &str) -> Result<(), String> {
    let doc = canvas_xmlsec::parse(xml).map_err(|_| "Invalid XML")?;
    let group = doc.root_element();
    if !group.has_tag_name((canvas_xmlsec::ns::MD, "EntitiesDescriptor")) {
        return Err("Expected a group of entities".into());
    }
    let until = group.attribute("validUntil").unwrap_or_default();
    match chrono::DateTime::parse_from_rfc3339(until) {
        Ok(date) if date.timestamp() > now => {}
        Ok(date) => {
            let formatted = date.with_timezone(&chrono::Utc).format("%Y-%m-%d %H:%M:%S UTC");
            return Err(format!("Problem with validUntil: {formatted}"));
        }
        Err(_) => return Err(format!("Problem with validUntil: {until}")),
    }
    if !canvas_xmlsec::slo::signed(xml) {
        return Err("Not signed!".into());
    }
    let pem = super::saml_binding::resolve("saml/ukfederation.pem")
        .and_then(|p| std::fs::read(p).ok()).ok_or("Missing UK federation certificate")?;
    let cert = canvas_xmlsec::keys::Certificate::from_pem_or_der(&pem).map_err(|_| "Invalid UK federation certificate")?;
    if !canvas_xmlsec::slo::validate_signature(xml, &[cert]).is_ok_and(|errors| errors.is_empty()) {
        return Err("Invalid signature!".into());
    }
    Ok(())
}

/// `AuthenticationProvider::SAML::Federation.metadata` / `refresh_if_necessary`
/// for UKFederation: reads/writes Zlib-deflated `ukfederation_metadata` and
/// ETag `auth_provider_refresh_<md5(endpoint)>_etag` in Redis.
pub async fn fetch_ukfederation_xml(
    test_mode: bool,
    endpoint: &str,
    use_cached_on_304: bool,
) -> Result<Option<String>, String> {
    use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
    use std::io::{Read, Write};

    let mut redis = super::redis_client::RedisClient::connect(test_mode).ok();
    let existing = if use_cached_on_304 {
        redis.as_mut()
            .and_then(|r| r.get_bytes("ukfederation_metadata").ok().flatten())
            .and_then(|raw| {
                let mut dec = ZlibDecoder::new(raw.as_slice());
                let mut s = String::new();
                dec.read_to_string(&mut s).ok().map(|_| s)
            })
    } else {
        None
    };
    let force_fetch = use_cached_on_304 && existing.is_none();
    let etag_key = format!(
        "auth_provider_refresh_{}_etag",
        crate::routes::migrations::md5_hex(endpoint.as_bytes()),
    );
    let etag = if !force_fetch {
        redis.as_mut().and_then(|r| r.get(&etag_key).ok().flatten())
    } else {
        None
    };
    let headers: Vec<_> = etag
        .as_deref()
        .filter(|v| !v.chars().any(char::is_control))
        .map(|v| ("If-None-Match", v))
        .into_iter()
        .collect();
    let response = crate::canvas_http::request_checked("GET", endpoint, &headers, &[], test_mode)
        .await
        .map_err(|e| crate::canvas_http::ruby_error(&e, endpoint).1)?;
    if response.status == 304 {
        return Ok(existing);
    }
    if !(200..300).contains(&response.status) {
        let reason = StatusCode::from_u16(response.status)
            .ok()
            .and_then(|s| s.canonical_reason())
            .unwrap_or("");
        return Err(format!("{} \"{reason}\"", response.status));
    }
    let etag = response.header("etag").map(str::to_owned);
    let body = String::from_utf8(response.body).map_err(|_| "Invalid encoding".to_string())?;
    if let Some(r) = redis.as_mut() {
        if let Some(tag) = etag.as_deref() {
            let _ = r.cmd(&["SET", &etag_key, tag]);
        }
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
        if enc.write_all(body.as_bytes()).is_ok()
            && let Ok(deflated) = enc.finish()
        {
            let _ = r.cmd_bytes(&[b"SET", b"ukfederation_metadata", &deflated]);
        }
    }
    Ok(Some(body))
}

fn group_has_entity(xml: &str, entity_id: &str) -> bool {
    let Ok(doc) = canvas_xmlsec::parse(xml) else { return false };
    doc.descendants().any(|n| {
        n.has_tag_name((canvas_xmlsec::ns::MD, "EntityDescriptor"))
            && n.attribute("entityID") == Some(entity_id)
    })
}

fn store_synthetic_saml_metadata(ap: &mut AuthProviderRow) {
    let mut settings = parse_settings_obj(&ap.settings);
    let certs: Vec<String> = settings
        .get("signing_certificates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    settings.insert("metadata".into(), json!(build_synthetic_saml_metadata(ap, &certs)));
    settings.insert("metadata_source".into(), json!("generated"));
    ap.settings = Value::Object(settings).to_string();
}

async fn normalize_federation_uri(ctx: &crate::ctx::Ctx, ap: &mut AuthProviderRow) -> Result<(), String> {
    let Some(uri) = ap.metadata_uri.as_deref() else { return Ok(()) };
    let uk_endpoint = canvas_db::settings::get(ctx.app.db.default_pool(), "ukfederation_metadata_url")
        .await
        .map_err(|_| "Missing federation endpoint")?
        .unwrap_or_else(|| UK_FEDERATION_DEFAULT_URL.into());
    if uri == uk_endpoint {
        ap.metadata_uri = Some(UK_FEDERATION.into());
        return Ok(());
    }
    let incommon_endpoint = canvas_db::settings::get(ctx.app.db.default_pool(), "incommon_metadata_query_url")
        .await
        .map_err(|_| "Missing federation endpoint")?
        .unwrap_or_else(|| INCOMMON_DEFAULT_URL.into());
    if uri == incommon_endpoint {
        ap.metadata_uri = Some(INCOMMON_URN.into());
    }
    Ok(())
}

pub async fn effective_uri(ctx: &crate::ctx::Ctx, ap: &AuthProviderRow) -> Result<String, String> {
    let uri = ap.metadata_uri.as_deref().unwrap_or_default();
    if uri == UK_FEDERATION {
        if ap.idp_entity_id.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Err("can't be blank".into());
        }
        return Ok(canvas_db::settings::get(ctx.app.db.default_pool(), "ukfederation_metadata_url").await
            .map_err(|_| "Missing federation endpoint")?.unwrap_or_else(|| UK_FEDERATION_DEFAULT_URL.into()));
    }
    if uri != INCOMMON_URN {
        return Ok(uri.to_string());
    }
    let endpoint = canvas_db::settings::get(ctx.app.db.default_pool(), "incommon_metadata_query_url").await
        .map_err(|_| "Missing federation endpoint")?.unwrap_or_else(|| INCOMMON_DEFAULT_URL.into());
    let entity = ap.idp_entity_id.as_deref().filter(|s| !s.trim().is_empty()).ok_or("can't be blank")?;
    Ok(format!("{}/entities/{}", endpoint.trim_end_matches('/'), super::saml_binding::www_form_escape(entity)))
}

pub fn assign_discovery(ap: &mut AuthProviderRow, settings: &mut Map<String, Value>, doc: &Map<String, Value>) {
    let value = |k: &str| doc.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    ap.idp_entity_id = value("issuer");
    ap.log_in_url = value("authorization_endpoint");
    ap.auth_base = value("token_endpoint");
    ap.log_out_url = value("end_session_endpoint");
    settings.insert("userinfo_endpoint".into(), json!(value("userinfo_endpoint")));
    settings.insert("jwks_uri".into(), json!(value("jwks_uri")));
}

async fn apply_metadata(
    ctx: &crate::ctx::Ctx,
    ap: &mut AuthProviderRow,
    old: Option<&AuthProviderRow>,
    src: &ParamSrc<'_>,
) -> Result<(), (StatusCode, Value)> {
    let invalid = |field: &str, msg: &str| (
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({"errors": [{"field": field, "message": msg, "error_code": msg}]}),
    );
    let invalid_code = |field: &str, msg: &str, code: &str| (
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({"errors": [{"field": field, "message": msg, "error_code": code}]}),
    );
    let changed_uri = old.and_then(|p| p.metadata_uri.as_ref()) != ap.metadata_uri.as_ref();
    let changed_id = old.and_then(|p| p.idp_entity_id.as_ref()) != ap.idp_entity_id.as_ref();
    match ap.auth_type.as_deref() {
        Some("saml") => {
            if let Some(xml) = src.nonempty_str("metadata") {
                assign_saml(ap, &xml, "manual").map_err(|msg| invalid("metadata", &msg))?;
            }
            if ap.metadata_uri.is_some() && (changed_uri || changed_id) {
                normalize_federation_uri(ctx, ap).await.map_err(|msg| invalid("metadata_uri", &msg))?;
                let uri = effective_uri(ctx, ap).await.map_err(|msg| {
                    if msg == "can't be blank" {
                        invalid_code("idp_entity_id", &msg, "blank")
                    } else {
                        invalid("idp_entity_id", &msg)
                    }
                })?;
                if ap.metadata_uri.as_deref() == Some(UK_FEDERATION) {
                    let xml = fetch_ukfederation_xml(ctx.app.test_mode, &uri, true)
                        .await
                        .map_err(|msg| invalid("metadata_uri", &msg))?
                        .ok_or_else(|| invalid("metadata_uri", "Invalid XML"))?;
                    verify_federation(ctx, &xml).map_err(|msg| invalid("metadata_uri", &msg))?;
                    let entity_id = ap.idp_entity_id.as_deref().unwrap_or_default();
                    if !group_has_entity(&xml, entity_id) {
                        let msg = format!("Entity {entity_id} not found in UKFederation Metadata");
                        return Err(invalid("idp_entity_id", &msg));
                    }
                    assign_saml(ap, &xml, "generated").map_err(|msg| invalid("metadata_uri", &msg))?;
                    store_synthetic_saml_metadata(ap);
                } else {
                    let xml = download(ctx, "saml_metadata_fetch", &uri).await.map_err(|msg| invalid("metadata_uri", &msg))?;
                    assign_saml(ap, &xml, "url").map_err(|msg| invalid("metadata_uri", &msg))?;
                }
            }
        }
        Some("openid_connect") => {
            let mut settings = parse_settings_obj(&ap.settings);
            let old_keys = settings.get("jwks_uri").cloned();
            if src.has("jwks_uri") {
                settings.insert("jwks_uri".into(), json!(src.nonempty_str("jwks_uri")));
            }
            let explicit = ap.metadata_uri.is_some();
            let url = if explicit && changed_uri {
                ap.metadata_uri.clone()
            } else if !explicit && changed_id {
                ap.idp_entity_id.as_deref().filter(|v| !v.is_empty()).map(|issuer|
                    format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/')))
            } else { None };
            if let Some(url) = url {
                let discovery = download(ctx, "oidc_discovery_fetch", &url).await.and_then(|s|
                    serde_json::from_str::<Map<String, Value>>(&s).map_err(|_| "Invalid JSON".to_string()));
                match discovery {
                    Ok(doc) => {
                        ap.metadata_uri = Some(url);
                        assign_discovery(ap, &mut settings, &doc);
                    }
                    Err(msg) if explicit => return Err(invalid("discovery_url", &msg)),
                    Err(_) => {}
                }
            }
            if let Some(uri) = settings.get("jwks_uri").and_then(Value::as_str) {
                if old_keys.as_ref() != settings.get("jwks_uri") || settings.get("jwks").is_none_or(Value::is_null) {
                    let keys = download(ctx, "oidc_jwks_fetch", uri).await
                        .map_err(|_| invalid("jwks_uri", &format!("Failed to download JWKS from {uri}")))?;
                    serde_json::from_str::<Value>(&keys)
                        .map_err(|_| invalid("jwks_uri", &format!("{uri} does not refer to a JWKS")))?;
                    settings.insert("jwks".into(), json!(keys));
                }
            } else {
                settings.insert("jwks".into(), Value::Null);
            }
            ap.settings = Value::Object(settings).to_string();
        }
        _ => {}
    }
    Ok(())
}

fn used_on_discovery_page(ap: &AuthProviderRow, account: &AuthAccountRow) -> bool {
    let Some(raw) = account.settings.as_deref() else {
        return false;
    };
    let Ok(Yaml::Hash(entries)) = yaml::decode(raw) else {
        return false;
    };
    let mut disc: Option<&Vec<(Yaml, Yaml)>> = None;
    for (k, v) in &entries {
        if matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "discovery_page")
            && let Yaml::Hash(h) = v
        {
            disc = Some(h);
            break;
        }
    }
    let Some(disc_h) = disc else {
        return false;
    };
    let mut active = false;
    let mut found = false;
    for (k, v) in disc_h {
        let ks = match k {
            Yaml::Symbol(s) | Yaml::Str(s) => s.as_str(),
            _ => continue,
        };
        if ks == "active" {
            active = matches!(v, Yaml::Bool(true));
        } else if (ks == "primary" || ks == "secondary")
            && let Yaml::Array(items) = v
        {
            for item in items {
                if let Yaml::Hash(ih) = item {
                    for (ik, iv) in ih {
                        if matches!(ik, Yaml::Symbol(s) | Yaml::Str(s) if s == "authentication_provider_id")
                        {
                            let matches_id = match iv {
                                Yaml::Int(n) => *n == ap.id,
                                Yaml::Str(s) => s.parse::<i64>().ok() == Some(ap.id),
                                _ => false,
                            };
                            if matches_id {
                                found = true;
                            }
                        }
                    }
                }
            }
        }
    }
    active && found
}

fn sso_settings_value(account: &AuthAccountRow) -> Value {
    let s = account.settings.as_deref();
    json!({
        "sso_settings": {
            "login_handle_name": account_setting_str(s, "login_handle_name"),
            "change_password_url": account_setting_str(s, "change_password_url"),
            "auth_discovery_url": account_setting_str(s, "auth_discovery_url"),
            "unknown_user_url": account_setting_str(s, "unknown_user_url"),
            "login_help_url": account_setting_str(s, "login_help_url"),
        }
    })
}

async fn apply_deprecated_account_settings(
    pool: &canvas_db::PgPool,
    account: &mut AuthAccountRow,
    auth_type: &str,
    src: &ParamSrc<'_>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let deprecated: &[&str] = match auth_type {
        "cas" => &["unknown_user_url"],
        "saml" => &["change_password_url", "login_handle_name", "unknown_user_url"],
        _ => &[],
    };
    let mut updates: Vec<(&str, Option<Yaml>)> = Vec::new();
    for &key in deprecated {
        if src.has(key) {
            let val = src.nonempty_str(key).map(Yaml::Str);
            updates.push((key, val));
        }
    }
    if !updates.is_empty() {
        let new_yaml = update_account_yaml_settings(account, &updates);
        db::update_account_settings(pool, account.id, &new_yaml, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        account.settings = Some(new_yaml);
    }
    Ok(())
}

// ============================================================================
// Route Entrypoints
// ============================================================================

pub async fn api_index(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| index_action(call, account_id_raw)).await
}

pub async fn api_show(
    State(app): State<AppState>,
    Path((account_id_raw, id_raw)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show_action(call, account_id_raw, id_raw)).await
}

pub async fn api_create(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_action(call, account_id_raw, true)
    })
    .await
}

pub async fn web_create(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        if call
            .params
            .get("_method")
            .is_some_and(|m| m.eq_ignore_ascii_case("delete"))
        {
            destroy_all_action(call, account_id_raw).await
        } else {
            create_action(call, account_id_raw, false).await
        }
    })
    .await
}

pub async fn web_post_member(
    State(app): State<AppState>,
    Path((account_id_raw, id_raw)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let method = call
            .params
            .get("_method")
            .map(|m| m.to_ascii_lowercase());
        match method.as_deref() {
            Some("delete") => destroy_action(call, account_id_raw, id_raw, false).await,
            Some("put") | Some("patch") => update_action(call, account_id_raw, id_raw, false).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

pub async fn web_post_sso_settings(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let method = call
            .params
            .get("_method")
            .map(|m| m.to_ascii_lowercase());
        match method.as_deref() {
            Some("put") | Some("patch") => update_sso_settings_action(call, account_id_raw, false).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

pub async fn api_update(
    State(app): State<AppState>,
    Path((account_id_raw, id_raw)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_action(call, account_id_raw, id_raw, true)
    })
    .await
}

pub async fn web_update(
    State(app): State<AppState>,
    Path((account_id_raw, id_raw)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_action(call, account_id_raw, id_raw, false)
    })
    .await
}

pub async fn api_destroy(
    State(app): State<AppState>,
    Path((account_id_raw, id_raw)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        destroy_action(call, account_id_raw, id_raw, true)
    })
    .await
}

pub async fn web_destroy(
    State(app): State<AppState>,
    Path((account_id_raw, id_raw)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        destroy_action(call, account_id_raw, id_raw, false)
    })
    .await
}

pub async fn web_destroy_all(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| destroy_all_action(call, account_id_raw)).await
}

pub async fn api_show_sso_settings(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        show_sso_settings_action(call, account_id_raw)
    })
    .await
}

pub async fn api_update_sso_settings(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_sso_settings_action(call, account_id_raw, true)
    })
    .await
}

pub async fn web_update_sso_settings(
    State(app): State<AppState>,
    Path(account_id_raw): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_sso_settings_action(call, account_id_raw, false)
    })
    .await
}

// ============================================================================
// Actions
// ============================================================================

async fn index_action(call: Call, account_id_raw: String) -> Outcome {
    let Some(account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, true).await? {
        return Ok(resp);
    }
    let pool = call.ctx.app.db.default_pool();
    let providers = db::list_active_auth_providers(pool, account.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let body: Vec<Value> = providers
        .iter()
        .map(|ap| aac_json(ap, &account, false, false))
        .collect();
    Ok(call.json(Value::Array(body)))
}

async fn show_action(call: Call, account_id_raw: String, id_raw: String) -> Outcome {
    let Some(account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let aac = load_aac(pool, account.id, &id_raw).await?;
    match aac {
        Some(ap) => {
            if ap.auth_type.as_deref() != Some("canvas") {
                if let Some(resp) = check_root_account_management(&call, &account, true).await? {
                    return Ok(resp);
                }
            } else if call.ctx.login.is_none() {
                return Ok(call.error(ApiError::Unauthenticated));
            }
            let body = aac_json(&ap, &account, false, false);
            Ok(call.json(body))
        }
        None => {
            if let Some(resp) = check_root_account_management(&call, &account, true).await? {
                return Ok(resp);
            }
            Ok(call.error(ApiError::NotFound))
        }
    }
}

async fn create_action(call: Call, account_id_raw: String, api_req: bool) -> Outcome {
    let Some(mut account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, api_req).await? {
        return Ok(resp);
    }

    let src = aac_param_src(&call.params);
    let auth_type = src.str_val("auth_type").unwrap_or_default();
    if !is_valid_auth_type(&auth_type) {
        let msg = format!(
            "invalid or missing auth_type '{auth_type}', must be one of {}",
            VALID_AUTH_TYPES.join(",")
        );
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": msg }] }),
        ));
    }


    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    if is_singleton(&auth_type)
        && db::find_active_auth_provider_by_type(pool, account.id, &auth_type)
            .await
            .map_err(crate::api::raised::db_err)?
            .is_some()
    {
        if api_req {
            return Ok(call.enc.render(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": [{ "message": format!("duplicate provider {auth_type}") }] }),
            ));
        }
        return Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )));
    }

    let position = src
        .nonempty_str("position")
        .and_then(|s| s.trim().parse::<i32>().ok());
    let encryption_key = call
        .ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .unwrap_or("");

    let mut ap = AuthProviderRow {
        id: 0,
        account_id: account.id,
        auth_type: Some(auth_type.clone()),
        workflow_state: "active".to_string(),
        position: None,
        auth_port: None,
        auth_host: None,
        auth_base: None,
        auth_username: None,
        auth_crypted_password: None,
        auth_password_salt: None,
        auth_over_tls: Some("start_tls".into()),
        log_in_url: None,
        log_out_url: None,
        identifier_format: None,
        certificate_fingerprint: None,
        entity_id: None,
        auth_filter: None,
        requested_authn_context: None,
        login_attribute: None,
        idp_entity_id: None,
        parent_registration: false,
        jit_provisioning: false,
        metadata_uri: None,
        settings: "{}".to_string(),
        internal_ca: None,
        verify_tls_cert_opt_in: false,
        created_at: now,
        updated_at: now,
    };

    let applied = match apply_provider_params(&mut ap, &account, &src, true, false, encryption_key) {
        Ok(()) => apply_metadata(&call.ctx, &mut ap, None, &src).await,
        Err(e) => Err(e),
    };
    if let Err((status, body)) = applied {
        if api_req {
            return Ok(call.enc.render(status, body));
        }
        return Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )));
    }

    if ap.parent_registration {
        db::deselect_parent_registration(pool, account.id, None)
            .await
            .map_err(crate::api::raised::db_err)?;
    }

    apply_deprecated_account_settings(pool, &mut account, &auth_type, &src, now).await?;

    let mut inserted = db::insert_auth_provider(pool, &ap, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    if is_delegated(&auth_type)
        && account_setting_bool(account.settings.as_deref(), "open_registration", false)
    {
        let new_yaml = update_account_yaml_settings(
            &account,
            &[("open_registration", Some(Yaml::Bool(false)))],
        );
        db::update_account_settings(pool, account.id, &new_yaml, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        account.settings = Some(new_yaml);
    }

    if let Some(pos) = position {
        inserted = db::move_auth_provider_to_position(pool, account.id, inserted.id, pos, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    if api_req {
        let body = aac_json(&inserted, &account, false, false);
        Ok(call.json(body))
    } else {
        Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )))
    }
}

async fn update_action(
    call: Call,
    account_id_raw: String,
    id_raw: String,
    api_req: bool,
) -> Outcome {
    let Some(mut account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, api_req).await? {
        return Ok(resp);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(mut ap) = load_aac(pool, account.id, &id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let src = aac_param_src(&call.params);
    let existing_type = ap.auth_type.clone().unwrap_or_default();
    if let Some(req_type) = src.nonempty_str("auth_type")
        && req_type != existing_type
    {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({
                "message": "Can not change type of authorization config, please delete and create new config."
            }),
        ));
    }


    let now = call.ctx.clock.now_naive();
    apply_deprecated_account_settings(pool, &mut account, &existing_type, &src, now).await?;

    let position = src
        .nonempty_str("position")
        .and_then(|s| s.trim().parse::<i32>().ok());
    let encryption_key = call
        .ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .unwrap_or("");

    let previous = ap.clone();
    let applied = match apply_provider_params(&mut ap, &account, &src, false, false, encryption_key) {
        Ok(()) => apply_metadata(&call.ctx, &mut ap, Some(&previous), &src).await,
        Err(e) => Err(e),
    };
    if let Err((status, body)) = applied {
        if api_req {
            return Ok(call.enc.render(status, body));
        }
        return Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )));
    }

    if ap.parent_registration {
        db::deselect_parent_registration(pool, account.id, Some(ap.id))
            .await
            .map_err(Fallback::after_write)?;
    }

    let mut updated = db::update_auth_provider(pool, &ap, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    if let Some(pos) = position {
        updated = db::move_auth_provider_to_position(pool, account.id, updated.id, pos, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    if api_req {
        let body = aac_json(&updated, &account, false, false);
        Ok(call.json(body))
    } else {
        Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )))
    }
}

async fn destroy_action(
    call: Call,
    account_id_raw: String,
    id_raw: String,
    api_req: bool,
) -> Outcome {
    let Some(mut account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, api_req).await? {
        return Ok(resp);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(ap) = load_aac(pool, account.id, &id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    if used_on_discovery_page(&ap, &account) {
        let msg = "Please remove the authentication provider from the discovery page before deleting it";
        if api_req {
            return Ok(call
                .enc
                .render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": [msg] })));
        }
        return Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )));
    }

    let now = call.ctx.clock.now_naive();
    let deleted = db::soft_delete_auth_provider(pool, account.id, ap.id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    if ap.auth_type.as_deref() == Some("saml")
        && db::find_active_auth_provider_by_type(pool, account.id, "saml")
            .await
            .map_err(crate::api::Fallback::after_write)?
            .is_none()
        && account_setting_str(account.settings.as_deref(), "saml_entity_id").is_some()
    {
        let new_yaml = update_account_yaml_settings(&account, &[("saml_entity_id", None)]);
        let _ = db::update_account_settings(pool, account.id, &new_yaml, now).await;
        account.settings = Some(new_yaml);
    }

    let has_non_canvas = db::account_has_non_canvas_auth(pool, account.id)
        .await
        .unwrap_or(true);
    if !has_non_canvas
        && account.parent_account_id.is_none()
        && db::find_active_auth_provider_by_type(pool, account.id, "canvas")
            .await
            .unwrap_or(None)
            .is_none()
    {
        let canvas_ap = AuthProviderRow {
            id: 0,
            account_id: account.id,
            auth_type: Some("canvas".to_string()),
            workflow_state: "active".to_string(),
            position: None,
            auth_port: None,
            auth_host: None,
            auth_base: None,
            auth_username: None,
            auth_crypted_password: None,
            auth_password_salt: None,
            auth_over_tls: None,
            log_in_url: None,
            log_out_url: None,
            identifier_format: None,
            certificate_fingerprint: None,
            entity_id: None,
            auth_filter: None,
            requested_authn_context: None,
            login_attribute: None,
            idp_entity_id: None,
            parent_registration: false,
            jit_provisioning: false,
            metadata_uri: None,
            settings: "{}".to_string(),
            internal_ca: None,
            verify_tls_cert_opt_in: false,
            created_at: now,
            updated_at: now,
        };
        let _ = db::insert_auth_provider(pool, &canvas_ap, now).await;
    }

    let _ = db::soft_delete_pseudonyms_for_auth_provider(pool, ap.id, now).await;

    if api_req {
        let body = aac_json(&deleted, &account, false, false);
        Ok(call.json(body))
    } else {
        Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )))
    }
}

async fn destroy_all_action(call: Call, account_id_raw: String) -> Outcome {
    let Some(account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, false).await? {
        return Ok(resp);
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let active = db::list_active_auth_providers(pool, account.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    for ap in active {
        if !used_on_discovery_page(&ap, &account) {
            let _ = db::soft_delete_auth_provider(pool, account.id, ap.id, now).await;
            let _ = db::soft_delete_pseudonyms_for_auth_provider(pool, ap.id, now).await;
        }
    }
    Ok(redirect::found(&format!(
        "/accounts/{}/authentication_providers",
        account.id
    )))
}

async fn show_sso_settings_action(call: Call, account_id_raw: String) -> Outcome {
    let Some(account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, true).await? {
        return Ok(resp);
    }
    Ok(call.json(sso_settings_value(&account)))
}

async fn update_sso_settings_action(
    call: Call,
    account_id_raw: String,
    api_req: bool,
) -> Outcome {
    let Some(mut account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, api_req).await? {
        return Ok(resp);
    }

    let permitted = [
        "login_handle_name",
        "change_password_url",
        "auth_discovery_url",
        "unknown_user_url",
        "login_help_url",
    ];
    let mut updates: Vec<(&str, Option<Yaml>)> = Vec::new();
    if let Some(Param::Hash(map)) = call.params.value("sso_settings") {
        for &key in &permitted {
            if let Some(p) = map.get(key) {
                let raw = param_nonempty_str(p);
                let val = match (key, raw) {
                    ("login_help_url", Some(u)) => match validate_http_url(&u) {
                        Ok(norm) => Some(Yaml::Str(norm)),
                        Err(()) => {
                            if api_req {
                                return Ok(call.enc.render(
                                    StatusCode::UNPROCESSABLE_ENTITY,
                                    json!({
                                        "login_help_url": ["The login help URL is not valid"]
                                    }),
                                ));
                            }
                            return Ok(redirect::found(&format!(
                                "/accounts/{}/authentication_providers",
                                account.id
                            )));
                        }
                    },
                    ("auth_discovery_url", Some(u)) => match validate_http_url(&u) {
                        Ok(norm) => Some(Yaml::Str(norm)),
                        Err(()) => {
                            if api_req {
                                return Ok(call.enc.render(
                                    StatusCode::UNPROCESSABLE_ENTITY,
                                    json!({
                                        "discovery_url": ["The discovery URL is not valid"]
                                    }),
                                ));
                            }
                            return Ok(redirect::found(&format!(
                                "/accounts/{}/authentication_providers",
                                account.id
                            )));
                        }
                    },
                    (_, Some(s)) => Some(Yaml::Str(s)),
                    (_, None) => None,
                };
                updates.push((key, val));
            }
        }
    }

    if !updates.is_empty() {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let new_yaml = update_account_yaml_settings(&account, &updates);
        db::update_account_settings(pool, account.id, &new_yaml, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        account.settings = Some(new_yaml);
    }

    if api_req {
        Ok(call.json(sso_settings_value(&account)))
    } else {
        Ok(redirect::found(&format!(
            "/accounts/{}/authentication_providers",
            account.id
        )))
    }
}

/// `require_root_account_management` on the provider diagnostics routes.
pub(super) async fn check_provider_management(
    call: &Call,
    account: &AuthAccountRow,
    json: bool,
) -> Result<Option<Response>, Fallback> {
    if account.parent_account_id.is_some() {
        return Ok(Some(redirect::found(&format!("{}/accounts/{}", call.origin, account.id))));
    }
    let denied = check_root_account_management(call, account, true).await?;
    if denied.is_none() || json {
        return Ok(denied);
    }
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    Err(Fallback::unauthorized_at(ErrorAt {
        page_no_cache: true,
        ..ErrorAt::new("Account", account.id, None)
    }))
}

/// [`check_provider_management`] for the `test_ldap_*` actions, which
/// `api::serve` with [`crate::routes::files::render_unauthorized_marker`]:
/// a non-admin's page is `render_unauthorized_action`'s, and a logged-out
/// JSON request gets `render_json_unauthorized` off the API (no Bearer
/// challenge, no session write).
async fn check_web_management(
    call: &Call,
    account: &AuthAccountRow,
    json: bool,
    req_headers: &axum::http::HeaderMap,
) -> Result<Option<Response>, Fallback> {
    match check_provider_management(call, account, json).await {
        Ok(Some(mut res)) if json && call.ctx.login.is_none() => {
            res.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
            if !crate::routes::misc::has_session_cookie(req_headers)
                && let Some(rc) = &call.ctx.request_context
            {
                rc.forget_session_id();
            }
            Ok(Some(res))
        }
        Err(f) if f.0 == Fallback::UNAUTHORIZED.0 => {
            Ok(Some(crate::routes::files::unauthorized_page_marker_no_cache(Some(("Account", account.id)))))
        }
        r => r,
    }
}

/// `GET /accounts/:account_id/test_ldap_connections`
/// (`authentication_providers#test_ldap_connection`): opens a TCP connection
/// to each active LDAP provider's host and port, as `TCPSocket.open` does,
/// and reports the result.
pub async fn test_ldap_connections(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    // `respond_to` ignores a browser's `Accept`
    let wants_json = crate::routes::inbox::wants_json(&req);
    let lang = crate::routes::courses::accept_language(&req);
    let req_headers = req.headers().clone();
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (head, req_body) = req.into_parts();
    let again = head.clone();
    let res = api::serve(app.clone(), Request::from_parts(head, req_body), move |call| async move {
        crate::routes::courses::english(&call, lang.as_deref()).await?;
        let Some(account) = resolve_account(&call.ctx, &account).await? else {
            return Err(Fallback::not_found_for(call.ctx.login.as_ref()));
        };
        if let Some(resp) = check_web_management(&call, &account, wants_json, &req_headers).await? {
            return Ok(resp);
        }
        let pool = call.ctx.app.db.default_pool();
        let timeout = canvas_db::settings::get(pool, "test_ldap_connection_timeout")
            .await
            .map_err(crate::api::raised::db_err)?
            .map(|v| v.trim().parse::<u64>().unwrap_or(0))
            .unwrap_or(5);
        let providers = db::list_active_auth_providers(pool, account.id).await.map_err(crate::api::raised::db_err)?;
        let mut results = Vec::new();
        for p in providers.iter().filter(|p| p.auth_type.as_deref() == Some("ldap")) {
            let error = ldap_connect_error(p.auth_host.as_deref(), p.auth_port, timeout).await;
            results.push(json!({
                "account_authorization_config_id": p.id,
                "ldap_connection_test": error.is_none(),
                "errors": error.map(|e| vec![json!({ "ldap_connection_test": e })]).unwrap_or_default(),
            }));
        }
        let res = super::login_redirect::cache_buster(xhr, call.json(Value::Array(results)));
        Ok(res)
    })
    .await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

/// `AuthenticationProvider::LDAP#test_ldap_connection`'s error message, or
/// `None` when the connection opened: `TCPSocket.open(auth_host, auth_port)`.
async fn ldap_connect_error(host: Option<&str>, port: Option<i32>, timeout_secs: u64) -> Option<String> {
    let unknown = || Some(format!("Unknown host: {}", host.unwrap_or_default()));
    // `getaddrinfo` reads a nil port as 0 and keeps the low 16 bits of a
    // larger one; a negative one doesn't resolve (`SocketError`)
    // `getaddrinfo(NULL, NULL)` fails outright
    if host.is_none() && port.is_none() {
        return unknown();
    }
    let port_num = match port {
        None => 0,
        Some(p) if p < 0 => return unknown(),
        Some(p) => (p as u32 & 0xffff) as u16,
    };
    // `SystemCallError#message` names the host as Ruby inspects it
    let shown_host = host.map_or_else(|| "nil".to_string(), |h| format!("{h:?}"));
    let shown_port = port.map(|p| p.to_string()).unwrap_or_default();
    // `Timeout.timeout(0)` never times out
    let deadline = if timeout_secs == 0 { Duration::from_secs(3600) } else { Duration::from_secs(timeout_secs) };
    let attempt = tokio::time::timeout(deadline, async {
        // a nil or empty host is the loopback address
        let lookup = match host.filter(|h| !h.is_empty()) {
            Some(h) => tokio::net::lookup_host((h, port_num)).await.map(|a| a.collect::<Vec<_>>()),
            None => Ok(vec![
                std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port_num)),
                std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port_num)),
            ]),
        };
        // `SocketError` (`Socket::ResolutionError`) when the host doesn't resolve
        let Ok(addrs) = lookup else { return unknown() };
        let mut last = None;
        for addr in addrs {
            match tokio::net::TcpStream::connect(addr).await {
                Ok(_) => return None,
                Err(e) => last = Some(e),
            }
        }
        let Some(e) = last else { return unknown() };
        Some(format!("{} - connect(2) for {shown_host} port {shown_port}", glibc_strerror(&e)))
    })
    .await;
    attempt.unwrap_or_else(|_| Some("Timeout when connecting".to_string()))
}

/// The C library's `strerror` text Ruby (on glibc) puts in a
/// `SystemCallError`; this binary's own libc may word them differently.
fn glibc_strerror(e: &std::io::Error) -> String {
    let text = match e.raw_os_error() {
        Some(libc::ECONNREFUSED) => "Connection refused",
        Some(libc::EHOSTUNREACH) => "No route to host",
        Some(libc::ENETUNREACH) => "Network is unreachable",
        Some(libc::ETIMEDOUT) => "Connection timed out",
        Some(libc::ECONNRESET) => "Connection reset by peer",
        Some(libc::ECONNABORTED) => "Software caused connection abort",
        Some(libc::EADDRNOTAVAIL) => "Cannot assign requested address",
        Some(libc::EADDRINUSE) => "Address already in use",
        Some(libc::ENETDOWN) => "Network is down",
        Some(libc::EHOSTDOWN) => "Host is down",
        Some(libc::EACCES) => "Permission denied",
        Some(libc::EPERM) => "Operation not permitted",
        Some(libc::EAFNOSUPPORT) => "Address family not supported by protocol",
        Some(libc::EINVAL) => "Invalid argument",
        Some(n) => return format!("Unknown error {n}"),
        None => return e.to_string(),
    };
    text.to_string()
}

// Additions to `rust/crates/web/src/routes/auth/providers.rs`:
// - `restore`: `PUT /api/v1/accounts/{account_id}/authentication_providers/{id}/restore`
// - `refresh_metadata`: `GET /accounts/{account_id}/authentication_providers/{id}/refresh_metadata`
// - `test_ldap_binds`: `GET /accounts/{account_id}/test_ldap_binds`
// - `test_ldap_searches`: `GET /accounts/{account_id}/test_ldap_searches`
// - `test_ldap_logins`: `GET/POST /accounts/{account_id}/test_ldap_logins`

pub async fn restore(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = crate::routes::courses::accept_language(&req);
    api::serve_json(app, req, move |call| {
        restore_action(call, account_id, id, lang)
    })
    .await
}

async fn restore_action(
    call: Call,
    account_id_raw: String,
    id_raw: String,
    lang: Option<String>,
) -> Outcome {
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    let Some(account) = resolve_account(&call.ctx, &account_id_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(resp) = check_root_account_management(&call, &account, true).await? {
        return Ok(resp);
    }
    let clean_id = strip_json_ext(&id_raw);
    let Ok(ap_id) = clean_id.parse::<i64>() else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let ap_opt = canvas_db::auth_admin_rows::find_auth_provider_any_state(pool, account.id, ap_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let Some(ap) = ap_opt else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ap.workflow_state != "deleted" {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "There was an error restoring the authentication provider" }),
        ));
    }
    let now = call.ctx.clock.now_naive();
    let restored = canvas_db::auth_admin_rows::restore_auth_provider(pool, account.id, ap.id, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(call.json(aac_json(&restored, &account, false, false)))
}

pub async fn refresh_metadata(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    let lang = crate::routes::courses::accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve(app.clone(), Request::from_parts(parts.clone(), body), move |call| async move {
        crate::routes::courses::english(&call, lang.as_deref()).await?;
        if call.ctx.login.is_none() && !wants_json {
            let req = crate::page::Req::from_parts(call.ctx, &parts);
            let cookie = parts.headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
            return super::login_redirect::redirect_to_login(&req, cookie);
        }
        let Some(account) = resolve_account(&call.ctx, &account_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if let Some(resp) = check_web_management(&call, &account, wants_json, &parts.headers).await? {
            return Ok(resp);
        }
        let res = refresh_metadata_action(call, account, id, wants_json).await?;
        Ok(super::login_redirect::cache_buster(xhr, res))
    }).await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

async fn refresh_metadata_action(
    call: Call,
    account: AuthAccountRow,
    id_raw: String,
    wants_json: bool,
) -> Outcome {
    let clean_id = strip_json_ext(&id_raw);
    let Ok(ap_id) = clean_id.parse::<i64>() else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "message": format!("Couldn't find AuthenticationProvider with 'id'={clean_id}") }),
        ));
    };
    let pool = call.ctx.app.db.default_pool();
    let aps = db::list_active_auth_providers(pool, account.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let Some(ap) = aps.into_iter().find(|a| a.id == ap_id) else {
        return Ok(call.enc.render(
            StatusCode::NOT_FOUND,
            json!({ "message": format!("Couldn't find AuthenticationProvider with 'id'={ap_id}") }),
        ));
    };
    if ap.auth_type.as_deref() != Some("saml") {
        if wants_json {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["Unsupported authentication type"] }),
            ));
        }
        return Ok(redirect::found(&format!(
            "{}/accounts/{}/authentication_providers",
            call.origin, account.id
        )));
    }
    if ap.metadata_uri.as_deref().is_none_or(|s| s.trim().is_empty()) {
        if wants_json {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["A valid metadata URI is required"] }),
            ));
        }
        return Ok(redirect::found(&format!(
            "{}/accounts/{}/authentication_providers",
            call.origin, account.id
        )));
    }
    // The refresher logs failures without changing the controller's answer.
    if let Err(message) = refresh_provider(&call.ctx, ap).await {
        tracing::warn!(ap_id, %message, "SAML metadata refresh failed");
    }
    if wants_json {
        return Ok(call.json(json!({"status": "ok"})));
    }
    let redirect = redirect::found(&format!("{}/accounts/{}/authentication_providers", call.origin, account.id));
    Ok(super::session_cookie::with_flash(
        &call.ctx, redirect, "notice", "Metadata refresh has been initiated. Please check back",
    ))
}

async fn refresh_provider(ctx: &crate::ctx::Ctx, mut ap: AuthProviderRow) -> Result<(), String> {
    let uri = effective_uri(ctx, &ap).await?;
    let is_ukfed = ap.metadata_uri.as_deref() == Some(UK_FEDERATION);
    let xml = if is_ukfed {
        let Some(body) = fetch_ukfederation_xml(ctx.app.test_mode, &uri, false).await? else {
            return Ok(());
        };
        verify_federation(ctx, &body)?;
        body
    } else {
        let key = format!("auth_provider_refresh_{}_etag", crate::routes::migrations::md5_hex(uri.as_bytes()));
        let mut redis = super::redis_client::RedisClient::connect(ctx.app.test_mode).ok();
        let etag = redis.as_mut().and_then(|r| r.get(&key).ok().flatten());
        let headers: Vec<_> = etag.as_deref().filter(|v| !v.chars().any(char::is_control))
            .map(|v| ("If-None-Match", v)).into_iter().collect();
        let response = crate::canvas_http::request_checked("GET", &uri, &headers, &[], ctx.app.test_mode)
            .await.map_err(|e| crate::canvas_http::ruby_error(&e, &uri).1)?;
        if response.status == 304 {
            return Ok(());
        }
        if !(200..300).contains(&response.status) {
            return Err(format!("HTTP {}", response.status));
        }
        if let (Some(r), Some(tag)) = (redis.as_mut(), response.header("ETag")) {
            let _ = r.cmd(&["SET", &key, tag]);
        }
        String::from_utf8(response.body).map_err(|_| "Invalid encoding".to_string())?
    };
    let original = parse_settings_obj(&ap.settings);
    let old_urls = (ap.log_in_url.clone(), ap.log_out_url.clone(), ap.certificate_fingerprint.clone(), ap.identifier_format.clone());
    if is_ukfed {
        assign_saml(&mut ap, &xml, "generated")?;
        let new_settings = parse_settings_obj(&ap.settings);
        let changed = old_urls != (ap.log_in_url.clone(), ap.log_out_url.clone(), ap.certificate_fingerprint.clone(), ap.identifier_format.clone())
            || original.get("signing_certificates") != new_settings.get("signing_certificates")
            || original.get("signing_keys") != new_settings.get("signing_keys")
            || original.get("sig_alg") != new_settings.get("sig_alg")
            || original.get("metadata_source").and_then(Value::as_str) != Some("generated");
        if changed {
            store_synthetic_saml_metadata(&mut ap);
            db::update_auth_provider(ctx.app.db.default_pool(), &ap, ctx.clock.now_naive())
                .await.map_err(|e| e.to_string())?;
        }
    } else {
        assign_saml(&mut ap, &xml, "url")?;
        if parse_settings_obj(&ap.settings) != original {
            db::update_auth_provider(ctx.app.db.default_pool(), &ap, ctx.clock.now_naive())
                .await.map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// The JSON the `test_ldap_*` actions render, with the response
/// decorations `test_ldap_connections` adds.
async fn ldap_test_action<F, Fut>(app: AppState, account: String, req: Request, body: F) -> Response
where
    F: FnOnce(api::Call, AuthAccountRow) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Value, Fallback>> + Send,
{
    // `respond_to` ignores a browser's `Accept`
    let wants_json = crate::routes::inbox::wants_json(&req);
    let lang = crate::routes::courses::accept_language(&req);
    let req_headers = req.headers().clone();
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (head, req_body) = req.into_parts();
    let again = head.clone();
    let res = api::serve(app.clone(), Request::from_parts(head, req_body), move |call| async move {
        crate::routes::courses::english(&call, lang.as_deref()).await?;
        let Some(account) = resolve_account(&call.ctx, &account).await? else {
            return Err(Fallback::not_found_for(call.ctx.login.as_ref()));
        };
        if let Some(resp) = check_web_management(&call, &account, wants_json, &req_headers).await? {
            return Ok(resp);
        }
        let enc = call.enc;
        let json = body(call, account).await?;
        Ok(super::login_redirect::cache_buster(xhr, enc.render(StatusCode::OK, json)))
    })
    .await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

/// `ldap_providers(@account)`
async fn ldap_providers(call: &api::Call, account: &AuthAccountRow) -> Result<Vec<AuthProviderRow>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let providers = db::list_active_auth_providers(pool, account.id).await.map_err(crate::api::raised::db_err)?;
    Ok(providers.into_iter().filter(|p| p.auth_type.as_deref() == Some("ldap")).collect())
}

fn errors_json(errors: &super::ldap_provider::Errors) -> Value {
    Value::Array(errors.iter().map(|(attr, msg)| json!({ *attr: msg })).collect())
}

/// `GET /accounts/:account_id/test_ldap_binds` (`test_ldap_bind`)
pub async fn test_ldap_binds(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    ldap_test_action(app, account, req, |call, account| async move {
        let pool = call.ctx.app.db.default_pool();
        let mut results = Vec::new();
        for p in ldap_providers(&call, &account).await? {
            let timeout = canvas_db::settings::get(pool, "test_ldap_bind_timeout").await.map_err(crate::api::raised::db_err)?;
            let ap = super::ldap_provider::LdapProvider::load(&call.ctx, &p).await?;
            let (ok, errors) = ap.test_ldap_bind(timeout).await;
            results.push(json!({ "account_authorization_config_id": p.id, "ldap_bind_test": ok, "errors": errors_json(&errors) }));
        }
        Ok(Value::Array(results))
    })
    .await
}

/// `GET /accounts/:account_id/test_ldap_searches` (`test_ldap_search`).
/// Its errors block takes `|attr, err|`, so any error is `nil.message`.
pub async fn test_ldap_searches(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    ldap_test_action(app, account, req, |call, account| async move {
        let pool = call.ctx.app.db.default_pool();
        let mut results = Vec::new();
        for p in ldap_providers(&call, &account).await? {
            let timeout = canvas_db::settings::get(pool, "test_ldap_search_timeout").await.map_err(crate::api::raised::db_err)?;
            let ap = super::ldap_provider::LdapProvider::load(&call.ctx, &p).await?;
            let (ok, errors) = ap.test_ldap_search(timeout).await;
            if !errors.is_empty() {
                return Err(Fallback::raised("NoMethodError", "undefined method 'message' for nil".into()));
            }
            results.push(json!({ "account_authorization_config_id": p.id, "ldap_search_test": ok, "errors": [] }));
        }
        Ok(Value::Array(results))
    })
    .await
}

/// `GET|POST /accounts/:account_id/test_ldap_logins` (`test_ldap_login`).
/// Its 400s pass `status_code:`, which `render` ignores, so they are 200s.
pub async fn test_ldap_logins(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    ldap_test_action(app, account, req, |call, account| async move {
        let Some(username) = call.params.get("username").map(str::to_string) else {
            return Ok(json!({ "errors": { "login": "must be supplied" } }));
        };
        let Some(password) = call.params.get("password").map(str::to_string) else {
            return Ok(json!({ "errors": { "password": "must be supplied" } }));
        };
        let mut results = Vec::new();
        for p in ldap_providers(&call, &account).await? {
            // write-safety: this body runs before anything `ldap_test_action` writes
            let ap = super::ldap_provider::LdapProvider::load(&call.ctx, &p).await?;
            let (ok, errors) = ap
                .test_ldap_login(&username, &password)
                .await
                // write-safety: before anything `ldap_test_action` writes
                .map_err(|e| Fallback::raised(e.class_name(), e.message.clone()))?;
            results.push(json!({ "account_authorization_config_id": p.id, "ldap_login_test": ok, "errors": errors_json(&errors) }));
        }
        if results.is_empty() {
            return Ok(json!({ "errors": { "account": "must be LDAP-authenticated" } }));
        }
        Ok(Value::Array(results))
    })
    .await
}
