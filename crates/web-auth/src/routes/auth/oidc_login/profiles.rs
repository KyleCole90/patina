//! Provider-specific OAuth2 profiles. The common callback owns the
//! nonce, code exchange, validation errors, and Canvas login.
use super::{AuthProviderRow, Callback, Failed, Map, Token, Value, canvas_http, http_failure, oauth2_error, parsed, ruby_inspect};

const MICROSOFT_TENANT: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

pub(in crate::routes::auth) fn attr(aac: &AuthProviderRow) -> &str {
    aac.login_attribute.as_deref().filter(|s| !s.is_empty()).unwrap_or(match aac.auth_type.as_deref() {
        Some("microsoft") => "tid+oid",
        Some("openid_connect" | "google" | "apple") => "sub",
        _ => "id",
    })
}

pub(in crate::routes::auth) fn requested(aac: &AuthProviderRow, settings: &Value) -> Vec<String> {
    let mut names = vec![attr(aac).to_string()];
    if let Some(attrs) = settings.get("federated_attributes").and_then(Value::as_object) {
        for v in attrs.values() {
            if let Some(name) = v.get("attribute").and_then(Value::as_str)
                && !names.iter().any(|s| s == name)
            {
                names.push(name.to_string());
            }
        }
    }
    names
}

fn tenants<'a>(aac: &'a AuthProviderRow, settings: &'a Value) -> Vec<&'a str> {
    let extra = settings.get("allowed_tenants").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    aac.auth_filter.as_deref().into_iter().flat_map(|s| s.split(',')).chain(extra)
        .map(str::trim).filter(|s| !s.is_empty())
        .map(|s| if s == "microsoft" { MICROSOFT_TENANT } else { s }).collect()
}

pub(in crate::routes::auth) fn tenant<'a>(aac: &'a AuthProviderRow, settings: &'a Value) -> &'a str {
    let mut allowed = tenants(aac, settings);
    allowed.retain(|s| *s != "guests");
    if allowed.len() == 1 { allowed[0] } else { "common" }
}

pub(in crate::routes::auth) fn github_domain(aac: &AuthProviderRow) -> &str {
    aac.auth_host.as_deref().filter(|s| !s.is_empty()).unwrap_or("github.com")
}

pub(super) fn token_url(aac: &AuthProviderRow, settings: &Value) -> String {
    match aac.auth_type.as_deref() {
        Some("google") => "https://accounts.google.com/o/oauth2/token".into(),
        Some("microsoft") => format!("https://login.microsoftonline.com/{}/oauth2/v2.0/token", tenant(aac, settings)),
        Some("clever") => "https://clever.com/oauth/tokens".into(),
        Some("github") => format!("https://{}/login/oauth/access_token", github_domain(aac)),
        Some("facebook") => "https://graph.facebook.com/oauth/access_token".into(),
        Some("linkedin") => "https://www.linkedin.com/oauth/v2/accessToken".into(),
        _ => aac.auth_base.clone().unwrap_or_default(),
    }
}

fn missing(field: &str) -> Failed {
    Failed::Raised("NoMethodError", format!("undefined method '{field}' for nil"))
}

async fn profile(token: &Token, url: &str) -> Result<Value, Failed> {
    let auth = format!("Bearer {}", token.access);
    let response = canvas_http::service_request("GET", url, &[("Authorization", &auth)], &[])
        .await.map_err(|e| http_failure(e, url))?;
    if !(200..300).contains(&response.status) {
        let body = String::from_utf8_lossy(&response.body);
        return Err(Failed::Raised("OAuth2::Error", oauth2_error(parsed(&response).ok().flatten().as_ref(), &body)));
    }
    serde_json::from_slice(&response.body).map_err(|_| Failed::Raised("JSON::ParserError", "unexpected token".into()))
}

pub(super) async fn attributes(cb: &Callback<'_>, token: &Token, settings: &Value) -> Result<Map<String, Value>, Failed> {
    let fields = requested(cb.aac, settings);
    let has = |k: &str| fields.iter().any(|v| v == k);
    let result = match cb.aac.auth_type.as_deref() {
        Some("github") => {
            let base = match cb.aac.auth_host.as_deref().filter(|s| !s.is_empty()) {
                Some(host) => format!("https://{host}/api/v3"),
                None => "https://api.github.com".into(),
            };
            let mut user = profile(token, &format!("{base}/user")).await?;
            if has("email") && user["email"].is_null() {
                let emails = profile(token, &format!("{base}/user/emails")).await?;
                if let Some(entry) = emails.as_array().and_then(|a| a.iter().find(|e| e["primary"] == true)) {
                    user["email"] = entry["email"].clone();
                }
            }
            user
        }
        Some("facebook") => {
            let query = super::super::saml_binding::www_form_escape(&fields.join(","));
            profile(token, &format!("https://graph.facebook.com/me?fields={query}")).await?
        }
        Some("linkedin") => {
            let mut me = profile(token, "https://api.linkedin.com/v2/me").await?;
            for name in ["firstName", "lastName"] {
                me[name] = me[name]["localized"].as_object().and_then(|m| m.values().next()).cloned().ok_or_else(|| missing("[]"))?;
            }
            if has("emailAddress") {
                let data = profile(token, "https://api.linkedin.com/v2/emailAddress?q=members&projection=(elements*(handle~))").await?;
                me["emailAddress"] = data["elements"][0]["handle~"]["emailAddress"].clone();
            }
            me
        }
        Some("clever") => {
            let me = profile(token, "https://api.clever.com/v3.0/me").await?;
            let id = me["data"]["id"].as_str().ok_or_else(|| missing("[]"))?;
            let path = super::super::saml_binding::www_form_escape(id);
            let mut data = profile(token, &format!("https://api.clever.com/v3.0/users/{path}")).await?["data"].take();
            if let Some(district) = cb.aac.auth_filter.as_deref().filter(|s| !s.is_empty())
                && data["district"] != district
            {
                return Err(Failed::Raised("RuntimeError", format!("Non-matching district: {}", ruby_inspect(&data["district"]))));
            }
            data["first_name"] = data["name"]["first"].clone();
            data["last_name"] = data["name"]["last"].clone();
            data["home_language"] = data["demographics"]["home_language"].clone();
            for key in ["student_number", "teacher_number", "sis_id", "state_id", "district_username"] {
                let roles = match key {
                    "student_number" => &["student"][..],
                    "teacher_number" => &["teacher"][..],
                    "state_id" => &["student", "teacher"][..],
                    _ => &["student", "teacher", "staff", "district_admin"][..],
                };
                let value = roles.iter().find_map(|role| {
                    let mut record = &data["roles"][*role];
                    if key == "district_username" { record = &record["credentials"]; }
                    record.get(key).filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()))
                }).cloned().unwrap_or(Value::Null);
                data[key] = value;
            }
            data
        }
        _ => return Err(missing("provider_attributes")),
    };
    result.as_object().cloned().ok_or_else(|| missing("[]"))
}

pub(super) fn check_claims(cb: &Callback<'_>, settings: &Value, claims: &mut Map<String, Value>) -> Result<(), Failed> {
    match cb.aac.auth_type.as_deref() {
        Some("google") => {
            if let Some(expected) = cb.aac.auth_filter.as_deref().filter(|s| !s.is_empty()) {
                let domain = claims.get("hd").and_then(Value::as_str)
                    .ok_or_else(|| Failed::Raised("RuntimeError", "Google Apps user not received, but required".into()))?;
                if expected != "*" && !expected.split(',').any(|s| s.trim() == domain) {
                    return Err(Failed::Unknown(cb.t("User is from unacceptable domain %{domain}.", &[("domain", &ruby_inspect(&claims["hd"]))])));
                }
            }
        }
        Some("microsoft") => {
            let allowed = tenants(cb.aac, settings);
            let tid = claims.get("tid").unwrap_or(&Value::Null);
            if !allowed.is_empty() && !allowed.contains(&"common") && settings.get("skip_tenant_verification") != Some(&Value::Bool(true)) {
                if allowed.contains(&"guests") {
                    if !allowed.iter().any(|t| *t != "guests" && claims["iss"] == format!("https://login.microsoftonline.com/{t}/v2.0")) {
                        return Err(Failed::Unknown(cb.t("User is from unacceptable issuer %{issuer}.", &[("issuer", &ruby_inspect(&claims["iss"]))])));
                    }
                } else if !tid.as_str().is_some_and(|s| allowed.contains(&s)) {
                    return Err(Failed::Unknown(cb.t("User is from unacceptable tenant %{tenant}.", &[("tenant", &ruby_inspect(tid))])));
                }
            }
            if let (Some(t), Some(o)) = (tid.as_str(), claims.get("oid").and_then(Value::as_str)) {
                claims.insert("tid+oid".into(), Value::String(format!("{t}#{o}")));
            }
        }
        Some("apple") => {
            if let Some(raw) = cb.params.get("user") {
                let user: Value = serde_json::from_str(raw).map_err(|_| Failed::Raised("JSON::ParserError", "unexpected token".into()))?;
                for field in ["firstName", "lastName"] {
                    if let Some(value) = user["name"].get(field) {
                        claims.insert(field.into(), value.clone());
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}
