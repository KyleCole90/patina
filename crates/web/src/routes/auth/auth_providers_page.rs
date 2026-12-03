//! HTML page for `AuthenticationProvidersController#index`:
//! - `GET /accounts/{account_id}/authentication_providers`
//!
//! Security-sensitive endpoint:
//! - Enforces `require_root_account_management` BEFORE rendering any HTML:
//!   - Sub-account (`parent_account_id.is_some()`): `302 Found` to `/accounts/{id}`
//!   - Unauthenticated or missing `manage_account_settings`: Rails
//! - Never emits stored secret values (`auth_crypted_password`, `client_secret`,
//!   `app_secret`, `application_secret`) into form fields.
//! - Emits BREACH-masked `authenticity_token` inputs matching `_csrf_token` cookie.
//! - Escapes all DB/user strings with `html_escape`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use canvas_core::csrf;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthProviderRow};
use serde_json::{Map, Value, json};

use super::crypto::random_bytes;
use super::providers::VALID_AUTH_TYPES;
use super::session_cookie::{cookie_raw, fresh_csrf_cookie};
use super::{account_setting_bool, account_setting_str, resolve_account};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::redirect;

const SAML_NAME_ID_FORMATS: &[&str] = &[
    "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress",
    "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified",
    "urn:oasis:names:tc:SAML:1.1:nameid-format:WindowsDomainQualifiedName",
    "urn:oasis:names:tc:SAML:1.1:nameid-format:X509SubjectName",
    "urn:oasis:names:tc:SAML:2.0:nameid-format:entity",
    "urn:oasis:names:tc:SAML:2.0:nameid-format:kerberos",
    "urn:oasis:names:tc:SAML:2.0:nameid-format:persistent",
    "urn:oasis:names:tc:SAML:2.0:nameid-format:transient",
];

const SAML_AUTHN_CONTEXTS: &[&str] = &[
    "http://schemas.microsoft.com/claims/multipleauthn",
    "http://schemas.microsoft.com/claims/wiaormultiauthn",
    "https://refeds.org/profile/mfa",
    "https://refeds.org/profile/sfa",
    "urn:federation:authentication:windows",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:AuthenticatedTelephony",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:InternetProtocol",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:InternetProtocolPassword",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:Kerberos",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:MobileOneFactorContract",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:MobileOneFactorUnregistered",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:MobileTwoFactorContract",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:MobileTwoFactorUnregistered",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:NomadTelephony",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:PGP",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:Password",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:PersonalTelephony",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:PreviousSession",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:SPKI",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:SecureRemotePassword",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:Smartcard",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:SmartcardPKI",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:SoftwarePKI",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:TLSClient",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:Telephony",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:TimeSyncToken",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:X509",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:XMLDSig",
    "urn:oasis:names:tc:SAML:2.0:ac:classes:unspecified",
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

pub async fn web_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let cookie_hdr = req.headers().get(header::COOKIE).cloned();
    page::serve(app, req, move |r| index_page(r, account_id, cookie_hdr)).await
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn ensure_csrf_token(cookie_hdr: Option<&HeaderValue>) -> (String, Option<HeaderValue>) {
    let mut hdrs = HeaderMap::new();
    if let Some(c) = cookie_hdr {
        hdrs.insert(header::COOKIE, c.clone());
    }
    if let Some(raw_cookie) = cookie_raw(&hdrs, "_csrf_token")
        && let Some(raw) = csrf::unmask(raw_cookie)
    {
        return (csrf::mask(&raw, random_bytes()), None);
    }
    let (raw, set_cookie) = fresh_csrf_cookie();
    let masked = csrf::mask(&raw, random_bytes());
    (masked, Some(set_cookie))
}

fn display_name(auth_type: &str) -> &'static str {
    match auth_type {
        "apple" => "Apple",
        "canvas" => "Canvas",
        "cas" => "CAS",
        "clever" => "Clever",
        "facebook" => "Facebook",
        "github" => "GitHub",
        "google" => "Google",
        "ldap" => "LDAP",
        "linkedin" => "LinkedIn",
        "microsoft" => "Microsoft",
        "openid_connect" => "OpenID Connect",
        "saml" => "SAML",
        "saml_idp_discovery" => "SAML IdP Discovery",
        _ => "SSO",
    }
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

fn login_attributes_for(auth_type: &str) -> &'static [&'static str] {
    match auth_type {
        "apple" => &["sub", "email"],
        "clever" => &[
            "id",
            "sis_id",
            "email",
            "student_number",
            "teacher_number",
            "state_id",
            "district_username",
        ],
        "facebook" => &["id", "email"],
        "github" => &["id", "email", "login"],
        "google" => &["sub", "email"],
        "linkedin" => &["id", "emailAddress"],
        "microsoft" => &["tid+oid", "sub", "email", "oid", "preferred_username", "upn"],
        _ => &[],
    }
}

fn account_mfa_settings(account: &AuthAccountRow) -> &'static str {
    let Some(raw) = account.settings.as_deref() else {
        return "disabled";
    };
    let Ok(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = yaml::decode(raw)
    else {
        return "disabled";
    };
    for (k, v) in entries {
        if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "mfa_settings")
            && let Yaml::Symbol(s) | Yaml::Str(s) = v
        {
            return match s.as_str() {
                "required" => "required",
                "optional" => "optional",
                _ => "disabled",
            };
        }
    }
    "disabled"
}

fn parse_settings(ap: &AuthProviderRow) -> Map<String, Value> {
    serde_json::from_str::<Value>(&ap.settings)
        .ok()
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

fn s_str<'a>(m: &'a Map<String, Value>, key: &str) -> &'a str {
    m.get(key).and_then(Value::as_str).unwrap_or("")
}

fn s_bool(m: &Map<String, Value>, key: &str, default: bool) -> bool {
    m.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn new_stub_ap(auth_type: &str, account_id: i64) -> AuthProviderRow {
    AuthProviderRow {
        id: 0,
        account_id,
        auth_type: Some(auth_type.to_string()),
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
        identifier_format: if auth_type == "saml" {
            Some(SAML_NAMEID_UNSPECIFIED.to_string())
        } else {
            None
        },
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
        created_at: chrono::NaiveDateTime::default(),
        updated_at: chrono::NaiveDateTime::default(),
    }
}

async fn index_page(
    req: Req,
    account_id_raw: String,
    cookie_hdr: Option<HeaderValue>,
) -> Result<Response, Fallback> {
    // Rails order: require_context, then require_root_account_management
    // (sub-account -> account url), then authorized_action.
    let Some(account) = resolve_account(&req.ctx, &account_id_raw).await? else {
        return Err(Fallback("auth_providers account not found"));
    };
    if !account.is_root_account() {
        return Ok(redirect::found(&format!(
            "{}/accounts/{}",
            req.base_url(),
            account.id
        )));
    }
    if req.ctx.login.is_none() {
        return Err(Fallback("auth_providers unauthenticated"));
    }

    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account.id, &["manage_account_settings"]).await?;
    if !ctx.can("manage_account_settings") {
        return Err(Fallback("auth_providers unauthorized"));
    }

    let pool = req.ctx.app.db.default_pool();
    let configs = db::list_active_auth_providers(pool, account.id)
        .await
        .map_err(crate::api::raised::db_err)?;

    // If any LDAP provider has a `last_timeout_failure` or non-empty `internal_ca` or
    // `ldap_validate_tls_cert_help_text_format` is dated, keep rendering cleanly (all handled).
    let (masked_csrf, csrf_set_cookie) = ensure_csrf_token(cookie_hdr.as_ref());
    let base_url = req.base_url();
    let host = &req.host;

    let mut flag_acc_ids = vec![account.id];
    if shell.site_admin != account.id {
        flag_acc_ids.push(shell.site_admin);
    }
    let (native_disc_flag, password_complexity_flag, verify_ldap_certs) =
        crate::routes::auth::eval_policy(&req.ctx, &[], &flag_acc_ids, |p| {
            let aid = canvas_policy::ids::AccountId(account.id);
            (
                p.feature_enabled(aid, "native_discovery_page"),
                p.feature_enabled(aid, "password_complexity"),
                p.feature_enabled(aid, "verify_ldap_certs"),
            )
        })
        .await?;
    let discovery_allowed = native_disc_flag && account.id != shell.site_admin;
    let password_complexity = password_complexity_flag && account.id != shell.site_admin;
    let mfa_settings = account_mfa_settings(&account);

    let new_auth_types: Vec<&str> = VALID_AUTH_TYPES
        .iter()
        .copied()
        .filter(|&t| {
            if is_singleton(t) && configs.iter().any(|c| c.auth_type.as_deref() == Some(t)) {
                return false;
            }
            true
        })
        .collect();

    let sso_options: Vec<Value> = new_auth_types
        .iter()
        .map(|&t| json!({ "name": display_name(t), "value": t }))
        .collect();
    let sso_options_json = serde_json::to_string(&sso_options).unwrap_or_else(|_| "[]".into());

    let has_ldap = configs.iter().any(|c| c.auth_type.as_deref() == Some("ldap"));
    let needs_unknown_user_url = configs
        .iter()
        .any(|c| c.auth_type.as_deref().is_some_and(is_delegated));
    let current_ps_aac_id = match req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()) {
        Some(p) => db::find_pseudonym_by_id(pool, p.id)
            .await
            .map_err(crate::api::raised::db_err)?
            .and_then(|row| row.authentication_provider_id),
        None => None,
    };

    let mut env = Map::new();
    if discovery_allowed {
        let aps: Vec<Value> = configs
            .iter()
            .map(|ap| {
                let t = ap.auth_type.as_deref().unwrap_or("");
                json!({
                    "id": ap.id,
                    "url": format!("/login/{t}/{}", ap.id),
                    "auth_type": t,
                })
            })
            .collect();
        env.insert("auth_providers".into(), Value::Array(aps));
        env.insert(
            "discovery_page_url".into(),
            json!(format!("{base_url}/login/discovery")),
        );
    }
    if has_ldap {
        env.insert("LDAP_SETTINGS_TEST".into(), json!({ "ldap_ips": "" }));
    }

    // ---- Right side ----
    let mut right = String::with_capacity(1024);
    right.push_str("<div id=\"auth-config-right-side\">\n");
    if has_ldap {
        right.push_str("  <div id=\"ldap_settings_test_mount_point\"></div>\n");
    }
    right.push_str(&format!(
        "  <div id=\"add-authentication-provider\" class=\"add_auth_div\" data-options=\"{}\"></div>\n",
        html_escape(&sso_options_json)
    ));
    if !configs.is_empty() {
        right.push_str(&format!(
            "  <br/>\n  <a data-confirm=\"Are you sure? Users may not be able to log in if this is removed.\" class=\"delete_auth_link Button Button--danger icon-trash button-sidebar-wide\" rel=\"nofollow\" data-method=\"delete\" href=\"{base_url}/accounts/{}/authentication_providers\">Remove Authentication</a>\n",
            account.id
        ));
    }
    right.push_str("</div>\n");

    // ---- Main content ----
    let mut content = String::with_capacity(16384);
    let current_user_row = db::find_user(pool, shell.user.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let friendly = current_user_row
        .as_ref()
        .and_then(|u| u.sortable_name.as_deref())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| shell.user.short_name());
    content.push_str("<h1>Authentication Settings</h1>\n<p>\n");
    content.push_str(
        "  In order for a user to authenticate through an external identity provider (IdP), the user must have a login identifier that is both linked to this account and that matches the unique identifier returned by the IdP. To see a user&#39;s current logins, see the &quot;Login Information&quot; section on the user&#39;s profile page. (Found by searching for the user on the &quot;Users&quot; tab.)<br/>\n",
    );
    content.push_str(&format!(
        "  For example, here is your profile page: <a href=\"{base_url}/accounts/{}/users/{}\">{}</a>\n</p>\n",
        account.id,
        shell.user.id,
        html_escape(friendly)
    ));

    // ---- SSO Settings form ----
    let login_handle = account_setting_str(account.settings.as_deref(), "login_handle_name")
        .unwrap_or_default();
    let change_pw_url = account_setting_str(account.settings.as_deref(), "change_password_url")
        .unwrap_or_default();
    let discovery_url = account_setting_str(account.settings.as_deref(), "auth_discovery_url")
        .unwrap_or_default();
    let unknown_user_url = account_setting_str(account.settings.as_deref(), "unknown_user_url")
        .unwrap_or_default();
    let login_help_url = account_setting_str(account.settings.as_deref(), "login_help_url")
        .unwrap_or_default();
    let discovery_active =
        account_setting_bool(account.settings.as_deref(), "discovery_page_active", false);
    let csrf_esc = html_escape(&masked_csrf);

    content.push_str("<h2>SSO Settings</h2>\n<div class=\"content-box\">\n  <div class=\"grid-row\">\n    <div class=\"col-xs-12 col-lg-11 off-lg-1\">\n");
    content.push_str(&format!(
        "      <form class=\"ic-Form ic-Form--horizontal\" id=\"edit_sso_settings\" action=\"/accounts/{}/sso_settings\" accept-charset=\"UTF-8\" method=\"post\"><input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" /><input type=\"hidden\" name=\"authenticity_token\" value=\"{csrf_esc}\" autocomplete=\"off\" />\n",
        account.id
    ));
    content.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"sso_settings_login_handle_name\">Login Label</label>\n          <input placeholder=\"Login\" class=\"ic-Input\" aria-describedby=\"login_handle_name_description\" type=\"text\" value=\"{}\" name=\"sso_settings[login_handle_name]\" id=\"sso_settings_login_handle_name\" />\n          <div class=\"ic-Form-help-text\" id=\"login_handle_name_description\">The label used for unique login identifiers. Examples: Login, Username, Student ID, etc.</div>\n        </div>\n",
        html_escape(&login_handle)
    ));
    content.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"sso_settings_change_password_url\">Forgot Password URL</label>\n          <input class=\"ic-Input\" aria-describedby=\"change_password_url_description\" type=\"text\" value=\"{}\" name=\"sso_settings[change_password_url]\" id=\"sso_settings_change_password_url\" />\n          <div class=\"ic-Form-help-text\" id=\"change_password_url_description\">Leave blank for default Canvas behavior</div>\n        </div>\n",
        html_escape(&change_pw_url)
    ));
    content.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"sso_settings_auth_discovery_url\">Discovery URL</label>\n          <input class=\"ic-Input\" aria-describedby=\"auth_discovery_url_description\" type=\"text\" value=\"{}\" name=\"sso_settings[auth_discovery_url]\" id=\"sso_settings_auth_discovery_url\" />\n          <div class=\"ic-Form-help-text\" id=\"auth_discovery_url_description\">Enter an external URL where users can choose how to log in. This page should direct users to a specific Canvas authentication provider (e.g., /login/saml/3). If left blank, Canvas defaults to your first listed authentication method.</div>\n        </div>\n",
        html_escape(&discovery_url)
    ));
    if discovery_allowed {
        content.push_str(&format!(
            "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"sso_settings_discovery_page_active\">Discovery Page</label>\n          <input id=\"discovery_page_active_field\" value=\"{discovery_active}\" autocomplete=\"off\" type=\"hidden\" name=\"sso_settings[discovery_page_active]\" />\n          <div id=\"discovery-page-root\"></div>\n        </div>\n"
        ));
    }
    if needs_unknown_user_url {
        content.push_str(&format!(
            "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"sso_settings_unknown_user_url\">Unknown User URL</label>\n          <input placeholder=\"{base_url}/login\" class=\"ic-Input\" aria-describedby=\"unknown_user_url_description\" type=\"text\" value=\"{}\" name=\"sso_settings[unknown_user_url]\" id=\"sso_settings_unknown_user_url\" />\n          <div class=\"ic-Form-help-text\" id=\"unknown_user_url_description\">The url to redirect to when an authenticated user is not found in Canvas.</div>\n        </div>\n",
            html_escape(&unknown_user_url)
        ));
    }
    content.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"sso_settings_login_help_url\">Login Help URL</label>\n          <input class=\"ic-Input\" aria-describedby=\"login_help_url_description\" type=\"text\" value=\"{}\" name=\"sso_settings[login_help_url]\" id=\"sso_settings_login_help_url\" />\n          <div class=\"ic-Form-help-text\" id=\"login_help_url_description\">A URL to help users who are having trouble logging in. If set, a &#39;Trouble logging in?&#39; link will appear on the login page.</div>\n        </div>\n",
        html_escape(&login_help_url)
    ));
    content.push_str(
        "        <div class=\"ic-Form-actions\">\n          <button name=\"button\" type=\"submit\" class=\"Button Button--primary\">Save</button>\n        </div>\n      </form>\n    </div>\n  </div>\n</div>\n",
    );

    // ---- Current Provider list ----
    content.push_str("<h2>Current Provider</h2>\n");
    content.push_str("<datalist id=\"saml_login_attributes\">\n  <option value=\"NameID\">NameID</option>\n  <option value=\"eduPersonPrincipalName\">eduPersonPrincipalName</option>\n</datalist>\n");

    let ldap_help_format =
        canvas_db::settings::get(pool, "ldap_validate_tls_cert_help_text_format")
            .await?
            .unwrap_or_default();
    let ldap_help_text: Option<String> = if verify_ldap_certs {
        None
    } else if ldap_help_format == "undated" {
        Some("TLS certificate verification will be required soon, but you may enable it early to ensure your LDAP server is compliant.".to_string())
    } else if ldap_help_format == "dated" {
        canvas_db::settings::get(pool, "ldap_validate_tls_cert_enforcement_date")
            .await?
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| s.trim().parse::<i64>().ok())
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
            .map(|dt| {
                let d = dt.format("%b %-d, %Y");
                format!("TLS certificate verification will be required on <strong>{d}</strong>, but you may enable it early to ensure your LDAP server is compliant.")
            })
    } else {
        None
    };

    if configs.is_empty() {
        content.push_str("<div id=\"no_auth\">This account does not currently integrate with an identity provider.</div>\n");
    } else {
        for ap in &configs {
            render_aac_form(
                &mut content,
                ap,
                false,
                &account,
                &configs,
                &base_url,
                host,
                &csrf_esc,
                mfa_settings,
                password_complexity,
                verify_ldap_certs,
                ldap_help_text.as_deref(),
                current_ps_aac_id,
            );
        }
    }

    for &t in &new_auth_types {
        let stub = new_stub_ap(t, account.id);
        render_aac_form(
            &mut content,
            &stub,
            true,
            &account,
            &configs,
            &base_url,
            host,
            &csrf_esc,
            mfa_settings,
            password_complexity,
            verify_ldap_certs,
            ldap_help_text.as_deref(),
            current_ps_aac_id,
        );
    }

    let mut js_bundles = vec!["authentication_providers", "ldap_cert_upload"];
    if password_complexity {
        js_bundles.push("password_complexity_configuration");
    }
    if discovery_allowed {
        js_bundles.push("discovery_page");
    }

    let page = ctx.page(Page {
        title: Some("Authentication Settings".into()),
        css_bundles: vec!["federated_attributes", "saml_fields"],
        js_bundles,
        env,
        crumbs: vec![Crumb::text("Authentication Settings")],
        active_tab: Some("authentication"),
        instui_topnav: true,
        content,
        right_side: Some(right),
        ..Page::default()
    });
    let mut res = page::render(&req, &shell, page).await?;
    if let Some(c) = csrf_set_cookie {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(res)
}

#[allow(clippy::too_many_arguments)]
fn render_aac_form(
    out: &mut String,
    ap: &AuthProviderRow,
    is_new: bool,
    account: &AuthAccountRow,
    configs: &[AuthProviderRow],
    base_url: &str,
    host: &str,
    csrf_esc: &str,
    mfa_settings: &str,
    password_complexity: bool,
    verify_ldap_certs: bool,
    ldap_help_text: Option<&str>,
    current_ps_aac_id: Option<i64>,
) {
    let t = ap.auth_type.as_deref().unwrap_or("");
    let suffix = if is_new {
        t.to_string()
    } else {
        format!("{t}_{}", ap.id)
    };
    let form_id = if is_new {
        format!("new_{suffix}")
    } else {
        format!("edit_{suffix}")
    };
    let action_url = if is_new {
        format!("{base_url}/accounts/{}/authentication_providers", account.id)
    } else {
        format!(
            "{base_url}/accounts/{}/authentication_providers/{}",
            account.id, ap.id
        )
    };
    let settings = parse_settings(ap);

    if is_new {
        out.push_str(&format!(
            "<div class=\"content-box auth-form-container--new\" id=\"{t}_form\" style=\"display: none;\">\n"
        ));
    } else {
        out.push_str("<div class=\"content-box auth-form-container--new\" id=\"\">\n");
    }
    out.push_str("  <div class=\"grid-row\">\n    <div class=\"col-xs-12 col-lg-11 off-lg-1\">\n");
    out.push_str(&format!(
        "      <form id=\"{form_id}\" class=\"ic-Form-group ic-Form-group--horizontal authentication_provider_form\" action=\"{}\" accept-charset=\"UTF-8\" method=\"post\">",
        html_escape(&action_url)
    ));
    if !is_new {
        out.push_str("<input type=\"hidden\" name=\"_method\" value=\"patch\" autocomplete=\"off\" />");
    }
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"authenticity_token\" value=\"{csrf_esc}\" autocomplete=\"off\" />\n"
    ));
    out.push_str(&format!(
        "        <input value=\"{t}\" autocomplete=\"off\" type=\"hidden\" name=\"authentication_provider[auth_type]\" />\n"
    ));
    if is_new {
        out.push_str("        <input autocomplete=\"off\" type=\"hidden\" name=\"authentication_provider[id]\" />\n");
    } else {
        out.push_str(&format!(
            "        <input autocomplete=\"off\" type=\"hidden\" value=\"{}\" name=\"authentication_provider[id]\" />\n",
            ap.id
        ));
    }
    out.push_str(&format!("        <h3>{}</h3>\n", display_name(t)));

    if !is_new {
        let same_count = configs
            .iter()
            .filter(|o| o.auth_type.as_deref() == Some(t))
            .count();
        let login_url = if t != "ldap" && same_count > 1 {
            if t == "openid_connect"
                && let Some(ref iss) = ap.idp_entity_id
                && !iss.is_empty()
            {
                let qs: String = form_urlencoded::Serializer::new(String::new())
                    .append_pair("iss", iss)
                    .finish();
                format!("{base_url}/login/{t}?{qs}")
            } else {
                format!("{base_url}/login/{t}/{}", ap.id)
            }
        } else {
            format!("{base_url}/login/{t}")
        };
        out.push_str(&format!(
            "        <p>You can log in directly with this provider by going to {}</p>\n",
            html_escape(&login_url)
        ));
    }

    // Provider-specific fields
    match t {
        "canvas" => render_canvas_fields(out, ap, &suffix, &settings, mfa_settings, password_complexity),
        "cas" => render_cas_fields(out, ap, &suffix),
        "ldap" => render_ldap_fields(out, ap, &suffix, verify_ldap_certs, ldap_help_text),
        "saml" => render_saml_fields(out, ap, &suffix, &settings, base_url, host),
        "saml_idp_discovery" => {
            let val = html_escape(ap.log_in_url.as_deref().unwrap_or(""));
            out.push_str(&format!(
                "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"discovery_service_url_{suffix}\">Discovery Service URL</label>\n          <input class=\"ic-Input\" id=\"discovery_service_url_{suffix}\" type=\"text\" value=\"{val}\" name=\"authentication_provider[discovery_service_url]\" />\n        </div>\n"
            ));
        }
        "openid_connect" => render_oidc_fields(out, ap, &suffix, &settings, base_url),
        "apple" => {
            let cid = html_escape(s_str(&settings, "client_id"));
            out.push_str(&format!(
                "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"client_id_{suffix}\">Service ID</label>\n          <input class=\"ic-Input\" id=\"client_id_{suffix}\" type=\"text\" value=\"{cid}\" name=\"authentication_provider[client_id]\" />\n        </div>\n"
            ));
            render_login_attr_dropdown(out, t, ap.login_attribute.as_deref(), &suffix);
            render_jit_field(out, ap.jit_provisioning, &suffix);
        }
        "clever" => {
            render_oauth2_fields(out, &settings, &suffix);
            let did = html_escape(s_str(&settings, "district_id"));
            out.push_str(&format!(
                "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"district_id_{suffix}\">District ID</label>\n          <input class=\"ic-Input\" id=\"district_id_{suffix}\" type=\"text\" value=\"{did}\" name=\"authentication_provider[district_id]\" />\n        </div>\n"
            ));
            render_login_attr_dropdown(out, t, ap.login_attribute.as_deref(), &suffix);
            render_jit_field(out, ap.jit_provisioning, &suffix);
        }
        "facebook" => {
            let aid = html_escape(s_str(&settings, "app_id"));
            out.push_str(&format!(
                "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"app_id_{suffix}\">App ID</label>\n          <input class=\"ic-Input\" id=\"app_id_{suffix}\" type=\"text\" value=\"{aid}\" name=\"authentication_provider[app_id]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"app_secret_{suffix}\">App Secret</label>\n          <input class=\"ic-Input\" id=\"app_secret_{suffix}\" type=\"password\" name=\"authentication_provider[app_secret]\" />\n        </div>\n"
            ));
            render_login_attr_dropdown(out, t, ap.login_attribute.as_deref(), &suffix);
            render_jit_field(out, ap.jit_provisioning, &suffix);
        }
        "github" => {
            let dom = html_escape(s_str(&settings, "domain"));
            out.push_str(&format!(
                "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"domain_{suffix}\">Domain</label>\n          <input placeholder=\"github.com\" class=\"ic-Input\" id=\"domain_{suffix}\" type=\"text\" value=\"{dom}\" name=\"authentication_provider[domain]\" />\n        </div>\n"
            ));
            render_oauth2_fields(out, &settings, &suffix);
            render_login_attr_dropdown(out, t, ap.login_attribute.as_deref(), &suffix);
            render_jit_field(out, ap.jit_provisioning, &suffix);
        }
        "google" | "linkedin" => {
            render_oauth2_fields(out, &settings, &suffix);
            if t == "google" {
                let hd = html_escape(s_str(&settings, "hosted_domain"));
                out.push_str(&format!(
                    "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"hosted_domain_{suffix}\">Hosted Domain</label>\n          <input class=\"ic-Input\" id=\"hosted_domain_{suffix}\" type=\"text\" value=\"{hd}\" name=\"authentication_provider[hosted_domain]\" />\n        </div>\n"
                ));
            }
            render_login_attr_dropdown(out, t, ap.login_attribute.as_deref(), &suffix);
            render_jit_field(out, ap.jit_provisioning, &suffix);
        }
        "microsoft" => {
            let aid = html_escape(s_str(&settings, "application_id"));
            let tenants = settings
                .get("tenants")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            out.push_str(&format!(
                "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"application_id_{suffix}\">Application ID</label>\n          <input class=\"ic-Input\" id=\"application_id_{suffix}\" type=\"text\" value=\"{aid}\" name=\"authentication_provider[application_id]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"application_secret_{suffix}\">Application Secret</label>\n          <input class=\"ic-Input\" id=\"application_secret_{suffix}\" type=\"password\" name=\"authentication_provider[application_secret]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"tenants_{suffix}\">Tenants</label>\n          <input class=\"ic-Input\" id=\"tenants_{suffix}\" value=\"{}\" placeholder=\"00000000-0000-0000-0000-000000000000,11111111-1111-1111-1111-111111111111\" type=\"text\" name=\"authentication_provider[tenants]\" />\n        </div>\n",
                html_escape(&tenants)
            ));
            render_login_attr_dropdown(out, t, ap.login_attribute.as_deref(), &suffix);
            render_jit_field(out, ap.jit_provisioning, &suffix);
        }
        _ => {}
    }

    // Federated attributes
    if recognized_federated_attributes(t) != Some(&[]) {
        render_federated_attributes(out, t, ap.jit_provisioning, &settings, &suffix);
    }

    // Debugging block for SAML/CAS
    if !is_new && matches!(t, "saml" | "cas") {
        let dbg_url = format!(
            "{base_url}/accounts/{}/authentication_providers/{}/debugging",
            account.id, ap.id
        );
        out.push_str(&format!(
            "        <div class=\"debugging\">\n          <h4>Debugging</h4>\n          <div>\n            <p><a href=\"{dbg_url}\" class=\"start_debugging btn\">Start Debugging</a> <a href=\"{dbg_url}\" class=\"refresh_debugging btn\" style=\"display: none;\">Refresh</a> <a href=\"{dbg_url}\" class=\"stop_debugging btn\" style=\"display: none;\">Stop Debugging</a></p>\n            <div class=\"debug_data\" style=\"display: none;\"></div>\n          </div>\n        </div>\n"
        ));
    }

    // MFA options
    if mfa_settings != "disabled" && (t != "canvas" || mfa_settings != "required") {
        let mfa_req_setting = s_bool(&settings, "mfa_required", false);
        let skip_mfa = s_bool(&settings, "skip_internal_mfa", false);
        let otp_sms = s_bool(&settings, "otp_via_sms", true);
        let req_val = if mfa_settings != "required" || mfa_req_setting {
            "required"
        } else {
            "default"
        };
        let req_chk = if mfa_req_setting || (!skip_mfa && mfa_settings == "required") {
            " checked=\"checked\""
        } else {
            ""
        };
        out.push_str("        <div class=\"ic-Form-control ic-Form-control--radio\">\n          <span class=\"ic-Label\">MFA Required</span>\n");
        out.push_str(&format!(
            "          <div class=\"ic-Radio\">\n            <input id=\"mfa_option_required_{suffix}\"{req_chk} type=\"radio\" value=\"{req_val}\" name=\"authentication_provider[mfa_option]\" />\n            <label for=\"mfa_option_required_{suffix}\" class=\"ic-Label\">Canvas enforces MFA<br/><span class=\"ic-Form-help-text\">When logging in through this Provider, Canvas will challenge the user with MFA, or require it to be configured.</span></label>\n          </div>\n"
        ));
        if t != "canvas" {
            let sms_chk = if otp_sms { " checked=\"checked\"" } else { "" };
            let byp_chk = if skip_mfa { " checked=\"checked\"" } else { "" };
            out.push_str(&format!(
                "          <div class=\"ic-Checkbox-group\" style=\"margin-left: 22px\">\n            <div class=\"ic-Form-control ic-Form-control--checkbox\">\n              <input name=\"authentication_provider[otp_via_sms]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"otp_via_sms_checkbox\" id=\"otp_via_sms_{suffix}\" type=\"checkbox\" value=\"1\"{sms_chk} name=\"authentication_provider[otp_via_sms]\" />\n              <label for=\"otp_via_sms_{suffix}\" class=\"ic-Label\">Send one-time passcodes via SMS (US carriers only)</label>\n            </div>\n          </div>\n"
            ));
            out.push_str(&format!(
                "          <div class=\"ic-Radio\">\n            <input id=\"mfa_option_bypass_{suffix}\"{byp_chk} type=\"radio\" value=\"bypass\" name=\"authentication_provider[mfa_option]\" />\n            <label for=\"mfa_option_bypass_{suffix}\" class=\"ic-Label\">Provider enforces MFA<br/><span class=\"ic-Form-help-text\">When logging in through this Provider, Canvas will explicitly skip MFA enforcement.</span></label>\n          </div>\n"
            ));
        }
        if mfa_settings != "required" {
            let opt_chk = if !mfa_req_setting && !skip_mfa {
                " checked=\"checked\""
            } else {
                ""
            };
            out.push_str(&format!(
                "          <div class=\"ic-Radio\">\n            <input id=\"mfa_option_optional_{suffix}\"{opt_chk} type=\"radio\" value=\"optional\" name=\"authentication_provider[mfa_option]\" />\n            <label for=\"mfa_option_optional_{suffix}\" class=\"ic-Label\">User can opt in to MFA<br/><span class=\"ic-Form-help-text\">Canvas will only challenge the user with MFA if they have configured it previously.</span></label>\n          </div>\n"
            ));
        }
        out.push_str("        </div>\n");
    }

    // Position dropdown when more than 1 configured provider
    if configs.len() > 1 {
        out.push_str(&format!(
            "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"aac_position_{suffix}\">Position</label>\n          <select class=\"ic-Input\" id=\"aac_position_{suffix}\" name=\"authentication_provider[position]\">\n"
        ));
        if is_new {
            out.push_str("            <option value=\"\">Last</option>\n");
        }
        for i in 1..=configs.len() {
            let sel = if !is_new && ap.position == Some(i as i32) {
                " selected=\"selected\""
            } else {
                ""
            };
            out.push_str(&format!("            <option{sel} value=\"{i}\">{i}</option>\n"));
        }
        out.push_str("          </select>\n        </div>\n");
    }

    // Actions
    out.push_str("        <div class=\"ic-Form-actions\">\n");
    if !is_new && t == "saml" && current_ps_aac_id != Some(ap.id) {
        out.push_str(&format!(
            "          <a id=\"refresh-metadata-{}\" data-disable-with=\"refreshing...\" class=\"Button\" data-method=\"get\" href=\"{base_url}/accounts/{}/authentication_providers/{}/refresh_metadata\">Refresh Metadata</a>\n",
            ap.id, account.id, ap.id
        ));
    }
    if !is_new && current_ps_aac_id != Some(ap.id) {
        out.push_str(&format!(
            "          <a rel=\"nofollow\" id=\"delete-aac-{}\" data-confirm=\"Are you sure?\" data-disable-with=\"deleting...\" class=\"Button Button--danger\" data-method=\"delete\" href=\"{base_url}/accounts/{}/authentication_providers/{}\">Delete</a>\n",
            ap.id, account.id, ap.id
        ));
    }
    out.push_str("          <button name=\"button\" type=\"submit\" class=\"Button Button--primary\">Save</button>\n");
    out.push_str("        </div>\n      </form>\n    </div>\n  </div>\n</div>\n");
}

fn render_canvas_fields(
    out: &mut String,
    ap: &AuthProviderRow,
    suffix: &str,
    settings: &Map<String, Value>,
    mfa_settings: &str,
    password_complexity: bool,
) {
    let self_reg = if ap.jit_provisioning {
        ap.auth_filter.as_deref().unwrap_or("none")
    } else {
        "none"
    };
    let chk = |want: &str| if self_reg == want { " checked=\"checked\"" } else { "" };
    out.push_str(&format!(
        "        <div class=\"ic-Form-control ic-Form-control--radio\">\n          <span id=\"self-registration-label\" class=\"ic-Label\">Self Registration</span>\n          <div role=\"radiogroup\" aria-labelledby=\"self-registration-label\">\n            <div class=\"ic-Radio\">\n              <input id=\"self_registration_none_{suffix}\"{} type=\"radio\" value=\"none\" name=\"authentication_provider[self_registration]\" />\n              <label for=\"self_registration_none_{suffix}\" class=\"ic-Label\">Disabled</label>\n            </div>\n            <div class=\"ic-Radio\">\n              <input id=\"self_registration_all_{suffix}\"{} type=\"radio\" value=\"all\" name=\"authentication_provider[self_registration]\" />\n              <label for=\"self_registration_all_{suffix}\" class=\"ic-Label\">All Account Types</label>\n            </div>\n            <div class=\"ic-Radio\">\n              <input id=\"self_registration_observers_{suffix}\"{} type=\"radio\" value=\"observer\" name=\"authentication_provider[self_registration]\" />\n              <label for=\"self_registration_observers_{suffix}\" class=\"ic-Label\">Observer Accounts Only</label>\n            </div>\n          </div>\n          <div class=\"ic-Checkbox-group\">\n",
        chk("none"),
        chk("all"),
        chk("observer")
    ));
    if mfa_settings != "disabled" {
        let sms_chk = if s_bool(settings, "otp_via_sms", true) {
            " checked=\"checked\""
        } else {
            ""
        };
        out.push_str(&format!(
            "            <div class=\"ic-Form-control ic-Form-control--checkbox\">\n              <input name=\"authentication_provider[otp_via_sms]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"otp_via_sms_checkbox\" id=\"otp_via_sms_{suffix}\" type=\"checkbox\" value=\"1\"{sms_chk} name=\"authentication_provider[otp_via_sms]\" />\n              <label for=\"otp_via_sms_{suffix}\" class=\"ic-Label\">Send one-time passcodes via SMS (US carriers only)</label>\n            </div>\n"
        ));
    }
    out.push_str("          </div>\n");
    if password_complexity {
        out.push_str("          <div id=\"password_complexity_configuration\"></div>\n");
    }
    out.push_str("        </div>\n");
}

fn render_cas_fields(out: &mut String, ap: &AuthProviderRow, suffix: &str) {
    let val = html_escape(ap.auth_base.as_deref().unwrap_or(""));
    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"auth_base_{suffix}\">CAS URL</label>\n          <input class=\"ic-Input\" id=\"auth_base_{suffix}\" type=\"text\" value=\"{val}\" name=\"authentication_provider[auth_base]\" />\n        </div>\n"
    ));
    render_jit_field(out, ap.jit_provisioning, suffix);
}

fn render_ldap_fields(
    out: &mut String,
    ap: &AuthProviderRow,
    suffix: &str,
    verify_ldap_certs: bool,
    ldap_help_text: Option<&str>,
) {
    let host_v = html_escape(ap.auth_host.as_deref().unwrap_or(""));
    let port_v = ap.auth_port.map(|p| p.to_string()).unwrap_or_default();
    let base_v = html_escape(ap.auth_base.as_deref().unwrap_or(""));
    let filter_v = html_escape(ap.auth_filter.as_deref().unwrap_or(""));
    let ident_v = html_escape(ap.identifier_format.as_deref().unwrap_or(""));
    let ca_v = html_escape(ap.internal_ca.as_deref().unwrap_or(""));
    let user_v = html_escape(ap.auth_username.as_deref().unwrap_or(""));
    let tls = ap.auth_over_tls.as_deref();
    let start_chk = if tls == Some("start_tls") { " checked=\"checked\"" } else { "" };
    let simple_chk = if tls == Some("simple_tls") { " checked=\"checked\"" } else { "" };
    let verify_dis = if verify_ldap_certs { " disabled=\"disabled\"" } else { "" };
    let verify_chk = if verify_ldap_certs || ap.verify_tls_cert_opt_in {
        " checked=\"checked\""
    } else {
        ""
    };

    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"auth_host_{suffix}\">Host</label>\n          <input class=\"ic-Input\" id=\"auth_host_{suffix}\" type=\"text\" value=\"{host_v}\" name=\"authentication_provider[auth_host]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"auth_port_{suffix}\">Port</label>\n          <input class=\"ic-Input\" style=\"width: 50px;\" id=\"auth_port_{suffix}\" type=\"text\" value=\"{port_v}\" name=\"authentication_provider[auth_port]\" />\n        </div>\n        <fieldset class=\"ic-Fieldset ic-Fieldset--radio-checkbox\">\n          <legend class=\"ic-Legend\">TLS</legend>\n          <div class=\"ic-Form-control ic-Form-control--radio\">\n            <div class=\"ic-Radio\">\n              <input id=\"start_tls_{suffix}\"{start_chk} type=\"radio\" value=\"start_tls\" name=\"authentication_provider[auth_over_tls]\" />\n              <label for=\"start_tls_{suffix}\" class=\"ic-Label\">Start TLS</label>\n            </div>\n            <div class=\"ic-Radio\">\n              <input id=\"simple_tls_{suffix}\"{simple_chk} type=\"radio\" value=\"simple_tls\" name=\"authentication_provider[auth_over_tls]\" />\n              <label for=\"simple_tls_{suffix}\" class=\"ic-Label\">Simple TLS</label>\n            </div>\n"
    ));
    if tls.is_none() {
        out.push_str(&format!(
            "            <div class=\"ic-Radio\">\n              <input id=\"no_tls_{suffix}\" checked=\"checked\" type=\"radio\" value=\"false\" name=\"authentication_provider[auth_over_tls]\" />\n              <label for=\"no_tls_{suffix}\" class=\"ic-Label\">No TLS</label>\n            </div>\n"
        ));
    }
    out.push_str(&format!(
        "          </div>\n        </fieldset>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"auth_base_{suffix}\">Base</label>\n          <input class=\"ic-Input\" id=\"auth_base_{suffix}\" type=\"text\" value=\"{base_v}\" name=\"authentication_provider[auth_base]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"auth_filter_{suffix}\">Filter</label>\n          <input class=\"ic-Input\" id=\"auth_filter_{suffix}\" type=\"text\" value=\"{filter_v}\" name=\"authentication_provider[auth_filter]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"identifier_format_{suffix}\">Login Attribute</label>\n          <input class=\"ic-Input\" id=\"identifier_format_{suffix}\" type=\"text\" value=\"{ident_v}\" name=\"authentication_provider[identifier_format]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"internal_ca_{suffix}\">Internal Certificate Authority (CA)</label>\n          <textarea style=\"display: none;\" id=\"internal_ca_{suffix}\" name=\"authentication_provider[internal_ca]\">{ca_v}</textarea>\n          <div id=\"internal-ca-select-{suffix}\" style=\"flex: 1\"></div>\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"verify_tls_cert_opt_in_{suffix}\">Verify TLS Certificate</label>\n          <input name=\"authentication_provider[verify_tls_cert_opt_in]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"verify_tls_cert_opt_in_checkbox\"{verify_dis}{verify_chk} id=\"verify_tls_cert_opt_in_{suffix}\" type=\"checkbox\" value=\"1\" name=\"authentication_provider[verify_tls_cert_opt_in]\" />\n"
    ));
    if let Some(help) = ldap_help_text {
        out.push_str(&format!(
            "          <div class=\"ic-Form-help-text ldap-verify-tls-cert-opt-in-help-text\">{help}</div>\n"
        ));
    }
    out.push_str(&format!(
        "        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"auth_username_{suffix}\">Username</label>\n          <input class=\"ic-Input\" id=\"auth_username_{suffix}\" type=\"text\" value=\"{user_v}\" name=\"authentication_provider[auth_username]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"auth_password_{suffix}\">Password</label>\n          <input class=\"ic-Input\" id=\"auth_password_{suffix}\" type=\"password\" name=\"authentication_provider[auth_password]\" />\n        </div>\n"
    ));
    render_jit_field(out, ap.jit_provisioning, suffix);
}

fn render_saml_fields(
    out: &mut String,
    ap: &AuthProviderRow,
    suffix: &str,
    settings: &Map<String, Value>,
    base_url: &str,
    host: &str,
) {
    let entity_id = ap
        .entity_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("http://{host}/saml2"));
    let _ = base_url;
    let meta = html_escape(ap.metadata_uri.as_deref().unwrap_or(""));
    let idp_eid = html_escape(ap.idp_entity_id.as_deref().unwrap_or(""));
    let login_u = html_escape(ap.log_in_url.as_deref().unwrap_or(""));
    let logout_u = html_escape(ap.log_out_url.as_deref().unwrap_or(""));
    let fp = html_escape(ap.certificate_fingerprint.as_deref().unwrap_or(""));
    let login_attr = html_escape(ap.login_attribute.as_deref().unwrap_or("NameID"));
    let strip_dom = if s_bool(settings, "strip_domain_from_login_attribute", false) {
        " checked=\"checked\""
    } else {
        ""
    };
    let ident_fmt = ap
        .identifier_format
        .as_deref()
        .unwrap_or(SAML_NAMEID_UNSPECIFIED);
    let authn_ctx = ap.requested_authn_context.as_deref().unwrap_or("");
    let sig_alg = settings.get("sig_alg").and_then(Value::as_str);

    out.push_str(&format!(
        "        <p>The Canvas SAML Entity ID is <a href=\"{0}\">{0}</a>, and the Service Provider metadata is available at that URL.</p>\n",
        html_escape(&entity_id)
    ));
    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"metadata_uri_{suffix}\">IdP Metadata URI</label>\n          <input class=\"ic-Input\" id=\"metadata_uri_{suffix}\" type=\"text\" value=\"{meta}\" name=\"authentication_provider[metadata_uri]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"idp_entity_id_{suffix}\">IdP Entity ID</label>\n          <input class=\"ic-Input\" id=\"idp_entity_id_{suffix}\" type=\"text\" value=\"{idp_eid}\" name=\"authentication_provider[idp_entity_id]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"log_in_url_{suffix}\">Log On URL</label>\n          <input class=\"ic-Input\" id=\"log_in_url_{suffix}\" type=\"text\" value=\"{login_u}\" name=\"authentication_provider[log_in_url]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"log_out_url_{suffix}\">Log Out URL</label>\n          <input class=\"ic-Input\" id=\"log_out_url_{suffix}\" type=\"text\" value=\"{logout_u}\" name=\"authentication_provider[log_out_url]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"certificate_fingerprint_{suffix}\">Certificate Fingerprint</label>\n          <input class=\"ic-Input\" id=\"certificate_fingerprint_{suffix}\" type=\"text\" value=\"{fp}\" name=\"authentication_provider[certificate_fingerprint]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"login_attributes_{suffix}\">Login Attribute</label>\n          <input class=\"ic-Input\" id=\"login_attributes_{suffix}\" list=\"saml_login_attributes\" type=\"text\" value=\"{login_attr}\" name=\"authentication_provider[login_attribute]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"strip_domain_from_login_attribute_{suffix}\">Strip Domain From Login Attribute Value</label>\n          <input name=\"authentication_provider[strip_domain_from_login_attribute]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"strip_domain_from_login_attribute_checkbox\" id=\"strip_domain_from_login_attribute_{suffix}\" type=\"checkbox\" value=\"1\"{strip_dom} name=\"authentication_provider[strip_domain_from_login_attribute]\" />\n        </div>\n"
    ));

    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"identifier_format_{suffix}\">Identifier Format</label>\n          <select class=\"ic-Input\" id=\"identifier_format_{suffix}\" name=\"authentication_provider[identifier_format]\">\n"
    ));
    for &f in SAML_NAME_ID_FORMATS {
        let sel = if ident_fmt == f { " selected=\"selected\"" } else { "" };
        out.push_str(&format!("            <option{sel} value=\"{f}\">{f}</option>\n"));
    }
    out.push_str("          </select>\n        </div>\n");

    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"requested_authn_context_{suffix}\">Authentication Context</label>\n          <select class=\"ic-Input\" id=\"requested_authn_context_{suffix}\" name=\"authentication_provider[requested_authn_context]\">\n            <option value=\"\">No Value</option>\n"
    ));
    for &c in SAML_AUTHN_CONTEXTS {
        let sel = if authn_ctx == c { " selected=\"selected\"" } else { "" };
        out.push_str(&format!("            <option{sel} value=\"{c}\">{c}</option>\n"));
    }
    out.push_str("          </select>\n        </div>\n");

    let no_sig = if sig_alg.is_none() { " checked=\"checked\"" } else { "" };
    let sha1 = if sig_alg == Some(SAML_RSA_SHA1) { " checked=\"checked\"" } else { "" };
    let sha256 = if sig_alg == Some(SAML_RSA_SHA256) { " checked=\"checked\"" } else { "" };
    out.push_str(&format!(
        "        <fieldset class=\"ic-Fieldset ic-Fieldset--radio-checkbox\">\n          <legend class=\"ic-Legend\">Message Signing</legend>\n          <div class=\"ic-Form-control ic-Form-control--radio\">\n            <div class=\"ic-Radio\">\n              <input id=\"no_sig_alg_{suffix}\"{no_sig} type=\"radio\" value=\"false\" name=\"authentication_provider[sig_alg]\" />\n              <label for=\"no_sig_alg_{suffix}\" class=\"ic-Label\">Not Signed</label>\n            </div>\n            <div class=\"ic-Radio\">\n              <input id=\"rsa_sha1_{suffix}\"{sha1} type=\"radio\" value=\"{SAML_RSA_SHA1}\" name=\"authentication_provider[sig_alg]\" />\n              <label for=\"rsa_sha1_{suffix}\" class=\"ic-Label\">RSA-SHA1</label>\n            </div>\n            <div class=\"ic-Radio\">\n              <input id=\"rsa_sha256_{suffix}\"{sha256} type=\"radio\" value=\"{SAML_RSA_SHA256}\" name=\"authentication_provider[sig_alg]\" />\n              <label for=\"rsa_sha256_{suffix}\" class=\"ic-Label\">RSA-SHA256</label>\n            </div>\n          </div>\n        </fieldset>\n"
    ));
    render_jit_field(out, ap.jit_provisioning, suffix);
}

fn render_oidc_fields(
    out: &mut String,
    ap: &AuthProviderRow,
    suffix: &str,
    settings: &Map<String, Value>,
    _base_url: &str,
) {
    render_oauth2_fields(out, settings, suffix);
    let disc = html_escape(ap.metadata_uri.as_deref().unwrap_or(""));
    let iss = html_escape(ap.idp_entity_id.as_deref().unwrap_or(""));
    let auth_u = html_escape(s_str(settings, "authorize_url"));
    let tok_u = html_escape(s_str(settings, "token_url"));
    let auth_m = s_str(settings, "token_endpoint_auth_method");
    let end_u = html_escape(ap.log_out_url.as_deref().unwrap_or(""));
    let ui_u = html_escape(s_str(settings, "userinfo_endpoint"));
    let scope = html_escape(s_str(settings, "scope"));
    let jwks = html_escape(s_str(settings, "jwks_uri"));
    let la = html_escape(ap.login_attribute.as_deref().unwrap_or(""));

    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"discovery_url_{suffix}\">Discovery URL</label>\n          <input class=\"ic-Input\" id=\"discovery_{suffix}\" type=\"text\" value=\"{disc}\" name=\"authentication_provider[discovery_url]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"issuer_{suffix}\">Issuer Identifier</label>\n          <input class=\"ic-Input\" id=\"issuer_{suffix}\" type=\"text\" value=\"{iss}\" name=\"authentication_provider[issuer]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"authorize_url_{suffix}\">Authorize URL</label>\n          <input class=\"ic-Input\" id=\"authorize_url_{suffix}\" type=\"text\" value=\"{auth_u}\" name=\"authentication_provider[authorize_url]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"token_url_{suffix}\">Token URL</label>\n          <input class=\"ic-Input\" id=\"token_url_{suffix}\" type=\"text\" value=\"{tok_u}\" name=\"authentication_provider[token_url]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"token_endpoint_auth_method_{suffix}\">Token Endpoint Authentication Method</label>\n          <select class=\"ic-Input\" id=\"token_endpoint_auth_method_{suffix}\" name=\"authentication_provider[token_endpoint_auth_method]\">\n"
    ));
    for m in ["client_secret_basic", "client_secret_post"] {
        let sel = if auth_m == m { " selected=\"selected\"" } else { "" };
        out.push_str(&format!("            <option{sel} value=\"{m}\">{m}</option>\n"));
    }
    out.push_str(&format!(
        "          </select>\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"end_session_endpoint_{suffix}\">End Session Endpoint</label>\n          <input class=\"ic-Input\" id=\"end_session_endpoint_{suffix}\" type=\"text\" value=\"{end_u}\" name=\"authentication_provider[end_session_endpoint]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"userinfo_endpoint_{suffix}\">UserInfo Endpoint</label>\n          <input class=\"ic-Input\" id=\"userinfo_endpoint_{suffix}\" type=\"text\" value=\"{ui_u}\" name=\"authentication_provider[userinfo_endpoint]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"scope_{suffix}\">Scope</label>\n          <input class=\"ic-Input\" id=\"scope_{suffix}\" type=\"text\" value=\"{scope}\" name=\"authentication_provider[scope]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"jwks_uri_{suffix}\">JWKS URI</label>\n          <input class=\"ic-Input\" id=\"jwks_uri_{suffix}\" type=\"text\" value=\"{jwks}\" name=\"authentication_provider[jwks_uri]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"login_attribute_{suffix}\">Login Attribute</label>\n          <input class=\"ic-Input\" id=\"login_attribute_{suffix}\" value=\"{la}\" placeholder=\"sub\" type=\"text\" name=\"authentication_provider[login_attribute]\" />\n        </div>\n"
    ));
    render_jit_field(out, ap.jit_provisioning, suffix);
}

fn render_oauth2_fields(out: &mut String, settings: &Map<String, Value>, suffix: &str) {
    let cid = html_escape(s_str(settings, "client_id"));
    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"client_id_{suffix}\">Client ID</label>\n          <input class=\"ic-Input\" id=\"client_id_{suffix}\" type=\"text\" value=\"{cid}\" name=\"authentication_provider[client_id]\" />\n        </div>\n        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"client_secret_{suffix}\">Client Secret</label>\n          <input class=\"ic-Input\" id=\"client_secret_{suffix}\" type=\"password\" name=\"authentication_provider[client_secret]\" />\n        </div>\n"
    ));
}

fn render_login_attr_dropdown(out: &mut String, auth_type: &str, selected: Option<&str>, suffix: &str) {
    let opts = login_attributes_for(auth_type);
    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"login_attributes_{suffix}\">Login Attribute</label>\n          <select class=\"ic-Input\" id=\"login_attributes_{suffix}\" name=\"authentication_provider[login_attribute]\">\n"
    ));
    for &o in opts {
        let sel = if selected == Some(o) { " selected=\"selected\"" } else { "" };
        out.push_str(&format!("            <option{sel} value=\"{o}\">{o}</option>\n"));
    }
    out.push_str("          </select>\n        </div>\n");
}

fn render_jit_field(out: &mut String, jit: bool, suffix: &str) {
    let chk = if jit { " checked=\"checked\"" } else { "" };
    out.push_str(&format!(
        "        <div class=\"ic-Form-control\">\n          <label class=\"ic-Label\" for=\"jit_provisioning_{suffix}\">Just in Time Provisioning</label>\n          <input name=\"authentication_provider[jit_provisioning]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"jit_provisioning_checkbox\" id=\"jit_provisioning_{suffix}\" type=\"checkbox\" value=\"1\"{chk} name=\"authentication_provider[jit_provisioning]\" />\n        </div>\n"
    ));
}

fn render_federated_attributes(
    out: &mut String,
    auth_type: &str,
    jit: bool,
    settings: &Map<String, Value>,
    suffix: &str,
) {
    let fed = settings
        .get("federated_attributes")
        .and_then(Value::as_object);
    let has_fed = fed.is_some_and(|m| !m.is_empty());
    let rec = recognized_federated_attributes(auth_type);
    let tbl_style = if has_fed { "" } else { "display: none;" };
    let prov_th_style = if jit { "" } else { "display: none;" };
    let prov_td_cls = if jit { "" } else { " federated_attributes_none" };

    out.push_str(&format!(
        "        <div class=\"federated_attributes\">\n          <h4>Federated Attributes</h4>\n          <table class=\"ic-Table\" style=\"{tbl_style}\">\n            <thead><tr><th scope=\"col\">Canvas Attribute</th><th scope=\"col\">Provider Attribute</th><th scope=\"col\" style=\"{prov_th_style}\" class=\"provisioning_only_column\">Provisioning Only</th><th scope=\"col\">Autoconfirm</th><td scope=\"col\">&nbsp;</td></tr></thead>\n            <tbody>\n"
    ));
    if let Some(m) = fed {
        for (canvas_attr, cfg) in m {
            let attr_val = cfg.get("attribute").and_then(Value::as_str).unwrap_or("");
            let prov_only = cfg
                .get("provisioning_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let autoconfirm = cfg
                .get("autoconfirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let ca_esc = html_escape(canvas_attr);
            let input_id = format!("aacfa_{ca_esc}_attribute_{suffix}");
            let input_name = format!("authentication_provider[federated_attributes][{ca_esc}][attribute]");
            out.push_str(&format!(
                "              <tr>\n                <th scope=\"row\" class=\"canvas_attribute\"><span class=\"canvas_attribute_name\">{ca_esc}</span></th>\n                <td><label class=\"ic-Label screenreader-only\" for=\"{input_id}\">Provider Attribute</label>"
            ));
            match rec {
                None => out.push_str(&format!(
                    "<input type=\"text\" name=\"{input_name}\" id=\"{input_id}\" value=\"{}\" />",
                    html_escape(attr_val)
                )),
                Some(opts) => {
                    out.push_str(&format!(
                        "<select name=\"{input_name}\" id=\"{input_id}\" class=\"ic-Input\">"
                    ));
                    for &o in opts {
                        let sel = if attr_val == o { " selected=\"selected\"" } else { "" };
                        out.push_str(&format!("<option{sel} value=\"{o}\">{o}</option>"));
                    }
                    out.push_str("</select>");
                }
            }
            let po_chk = if prov_only { " checked=\"checked\"" } else { "" };
            out.push_str(&format!(
                "</td>\n                <td class=\"provisioning_only_column{prov_td_cls}\"><label class=\"ic-Label screenreader-only\" for=\"aacfa_{ca_esc}_provisioning_only_{suffix}\">Provisioning Only</label><input type=\"checkbox\" id=\"aacfa_{ca_esc}_provisioning_only_{suffix}\" name=\"authentication_provider[federated_attributes][{ca_esc}][provisioning_only]\"{po_chk}/></td>\n                <td class=\"autoconfirm_column\">"
            ));
            if canvas_attr == "email" {
                let ac_chk = if autoconfirm { " checked=\"checked\"" } else { "" };
                out.push_str(&format!(
                    "<label class=\"ic-Label screenreader-only\" for=\"aacfa_email_autoconfirm_{suffix}\">Autoconfirm</label><input type=\"checkbox\" id=\"aacfa_email_autoconfirm_{suffix}\" name=\"authentication_provider[federated_attributes][email][autoconfirm]\"{ac_chk}/>"
                ));
            } else {
                out.push_str("&nbsp;");
            }
            out.push_str("</td>\n                <td><button type=\"button\" class=\"Button Button--icon-action remove_federated_attribute\"><i class=\"icon-trash\"><span class=\"screenreader-only\">Remove Attribute</span></i></button></td>\n              </tr>\n");
        }
    }

    // Template row for JS adding federated attributes
    out.push_str(&format!(
        "              <tr style=\"display: none\" class=\"attribute_template\" data-idsuffix=\"{suffix}\">\n                <th scope=\"row\" class=\"canvas_attribute\"><span class=\"canvas_attribute_name\"></span></th>\n                <td class=\"provider_attribute_column\"><label class=\"ic-Label screenreader-only\">Provider Attribute</label>"
    ));
    match rec {
        None => out.push_str("<input type=\"text\" />"),
        Some(opts) => {
            out.push_str("<select class=\"ic-Input\">");
            for &o in opts {
                out.push_str(&format!("<option value=\"{o}\">{o}</option>"));
            }
            out.push_str("</select>");
        }
    }
    out.push_str(&format!(
        "</td>\n                <td class=\"provisioning_only_column{prov_td_cls}\"><label class=\"ic-Label screenreader-only\">Provisioning Only</label><input type=\"checkbox\" /></td>\n                <td class=\"autoconfirm_column\"><label class=\"ic-Label screenreader-only\">Autoconfirm</label><input type=\"checkbox\" /></td>\n                <td><button type=\"button\" class=\"Button Button--icon-action remove_federated_attribute\"><i class=\"icon-trash\"><span class=\"screenreader-only\">Remove Attribute</span></i></button></td>\n              </tr>\n            </tbody>\n          </table>\n"
    ));

    let available: Vec<&str> = CANVAS_ALLOWED_FEDERATED_ATTRIBUTES
        .iter()
        .copied()
        .filter(|&a| !fed.is_some_and(|m| m.contains_key(a)))
        .collect();
    let div_cls = if available.is_empty() {
        "federated_attributes_none"
    } else {
        "add_attribute"
    };
    out.push_str(&format!(
        "          <div class=\"{div_cls}\">\n            <label class=\"ic-Label screenreader-only\" for=\"aacfa_add_attribute_{suffix}\">Choose attribute to add</label>\n            <select id=\"aacfa_add_attribute_{suffix}\" class=\"ic-Input canvas_attribute federated_attributes_select\">\n"
    ));
    for a in available {
        out.push_str(&format!("              <option>{a}</option>\n"));
    }
    out.push_str("            </select>\n            <button class=\"Button Button--primary addAttribute--Button add_federated_attribute_button\"><i class=\"icon-plus\"></i><span class=\"screenreader-only\">Add Attribute</span><span aria-hidden=\"true\">Attribute</span></button>\n          </div>\n");
    if !has_fed {
        out.push_str("          <input type='hidden' name='authentication_provider[federated_attributes]' value='' class='no_federated_attributes'>\n");
    }
    out.push_str("        </div>\n");
}
