//! `GET /api/lti/authorize` (`Lti::IMS::AuthenticationController#authorize`),
//! the second step of an LTI 1.3 launch: it validates the OIDC request,
//! takes the cached launch out of Redis, and signs the id_token with
//! `Lti::KeyStorage.present_key`. With no key configured for the Rails
//! environment (no consul, no `lti-keys` in `dynamic_settings.yml`, no
//! `dynamic_settings:` Setting override) the signing raises `NoMethodError`
//! and Rails answers the API 500 with its ErrorReport. A failed check sets
//! `@oidc_error` and renders the auto-submitting form that posts the error
//! to the tool; a request without a user gets the missing-cookie retry page.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::Response;
use canvas_core::id::IDS_PER_SHARD;
use canvas_db::lti_rows as db;
use serde_json::{Value, json};

use super::Outcome;
use super::crypto::{RedisClient, decode_canvas_jwt};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::nav::esc;
use crate::page::{self, Page, Shell};

const REQUIRED_PARAMS: [&str; 9] =
    ["client_id", "login_hint", "lti_message_hint", "nonce", "prompt", "redirect_uri", "response_mode", "response_type", "scope"];

pub async fn authorize(State(app): State<AppState>, req: Request) -> Response {
    let parts = super::ims_services::parts_snapshot(&req);
    api::serve(app, req, move |call| async move { authorize_action(call, parts).await }).await
}

/// `Lti::KeyStorage.present_key` via `DynamicSettings.find("lti-keys", tree: :store)["jwk-present.json"]`.
async fn present_key_configured(pool: &canvas_db::PgPool, test_mode: bool) -> bool {
    crate::dynamic_settings::find(Some("lti-keys"))
        .tree("store")
        .get_failsafe(Some(pool), test_mode, "jwk-present.json")
        .await
        .is_some_and(|v| !v.is_empty())
}

async fn authorize_action(call: Call, parts: Parts) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let param = |k: &str| call.params.get(k);
    // `validate_oidc_params!`: the scope message replaces the missing one
    let mut oidc_error: Option<(&str, String)> = None;
    let missing: Vec<&str> = REQUIRED_PARAMS.iter().copied().filter(|k| param(k).is_none()).collect();
    if !missing.is_empty() {
        oidc_error = Some(("invalid_request_object", format!("The following parameters are missing: {}", missing.join(","))));
    }
    if param("scope") != Some("openid") {
        oidc_error = Some(("invalid_request_object", "The 'scope' must be 'openid'".into()));
    }
    // `decoded_jwt`
    let now = call.ctx.clock.now();
    let hint = decode_canvas_jwt(param("lti_message_hint").unwrap_or_default(), now, false)
        .map_err(|_| Fallback("authorize invalid lti_message_hint"))?;
    if hint.get("parent_frame_context").is_some_and(|v| !v.is_null()) {
        return Err(Fallback("authorize parent_frame_context csp"));
    }
    let verifier = hint.get("verifier").and_then(Value::as_str).ok_or(Fallback("authorize hint without verifier"))?.to_string();
    let shard = canvas_db::default_shard_id(pool).await?;
    let local = |gid: i64| if gid >= shard * IDS_PER_SHARD && gid < (shard + 1) * IDS_PER_SHARD { Some(gid - shard * IDS_PER_SHARD) } else { None };
    let ctx_gid = hint.get("context_id").and_then(Value::as_i64).ok_or(Fallback("authorize hint context_id"))?;
    let ctx_id = local(ctx_gid).ok_or(Fallback("authorize cross-shard context"))?;
    let kind = match hint.get("context_type").and_then(Value::as_str) {
        Some("Course") => "Course",
        Some("Account") => "Account",
        _ => return Err(Fallback("authorize context type")),
    };
    // `context`, the account `validate_client_id!` binds against, and `public_course?`
    let (binding_account, root_account_id, public_course) = match kind {
        "Course" => {
            let course = db::find_course(pool, ctx_id).await?.ok_or(Fallback("authorize course not found"))?;
            let public = course.workflow_state == "available" && course.is_public == Some(true);
            (course.account_id, course.root_account_id, public)
        }
        _ => {
            let a = db::find_account(pool, ctx_id).await?.ok_or(Fallback("authorize account not found"))?;
            let root = a.root_account_id.filter(|r| *r != 0 && a.parent_account_id.is_some()).unwrap_or(a.id);
            (a.id, root, false)
        }
    };
    // `validate_current_user!`: a signed-in user whose opaque id is the login hint
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if public_course && me.is_none() {
        return Err(Fallback("authorize public course without a user"));
    }
    let hint_matches = match me {
        None => false,
        Some(me) => {
            let expected = match db::find_past_lti_id(pool, me, kind, ctx_id).await? {
                Some(old) => old,
                None => db::user_lti_ids(pool, me)
                    .await?
                    .1
                    .ok_or(Fallback("authorize user without lti_context_id (saved on read)"))?,
            };
            Some(expected.as_str()) == param("login_hint")
        }
    };
    if !hint_matches {
        oidc_error = Some(("login_required", "Must have an active user session".into()));
    }
    // `validate_client_id!`: `DeveloperKey.find_cached(client_id.to_i).usable_in_context?`
    let client_gid: i64 = param("client_id").unwrap_or_default().parse().map_err(|_| Fallback("authorize client_id"))?;
    let dk_id = local(client_gid).ok_or(Fallback("authorize cross-shard developer key"))?;
    let dk = db::find_developer_key(pool, dk_id).await?.ok_or(Fallback("authorize developer key not found"))?;
    if dk.test_cluster_only {
        return Err(Fallback("authorize test_cluster_only developer key"));
    }
    let active = dk.workflow_state == "active";
    let env = super::Env::new(&call).await?;
    let usable = if dk.is_lti_key && env.account_flag(root_account_id, "lti_deactivate_registrations").await? {
        // `usable? && lti_registration&.active?`
        active
            && match dk.lti_registration_id {
                Some(rid) => canvas_db::lti13_launch::registration_state(pool, rid).await?.as_deref() == Some("active"),
                None => false,
            }
    } else {
        let key = canvas_db::developer_keys::find(pool, dk_id).await?.ok_or(Fallback("authorize developer key"))?;
        let chain = db::account_chain(pool, binding_account).await?;
        let chain_root_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        canvas_db::developer_keys::binding_state(pool, &key, site_admin, &chain_root_first).await?.as_deref() == Some("on")
            && active
    };
    if !usable {
        oidc_error = Some(("unauthorized_client", "Client not authorized in requested context".into()));
    }
    // a request without the session cookie: retry it once, then the error screen
    if me.is_none() {
        let retried = param("retried") == Some("true");
        let req = page_req(call, &parts);
        return if retried {
            error_page(&req, StatusCode::UNAUTHORIZED, "Launch Error", LOGIN_REQUIRED_SCREEN.into()).await
        } else {
            let content = missing_cookie_fix(&req);
            error_page(&req, StatusCode::OK, "Retrying Login", content).await
        };
    }
    if let Some((error, description)) = oidc_error {
        let redirect_uri = param("redirect_uri").ok_or(Fallback("authorize nil redirect_uri"))?.to_string();
        if !redirect_uri_allowed(&dk.redirect_uris, &redirect_uri) {
            return Ok(invalid_redirect_uri(&call));
        }
        let state = param("state").map(str::to_string);
        let req = page_req(call, &parts);
        let content = authorize_form(&req, &redirect_uri, &[("error", Some(error)), ("error_description", Some(&description)), ("state", state.as_deref())]);
        return error_page(&req, StatusCode::OK, "", content).await;
    }
    if present_key_configured(pool, call.ctx.app.test_mode).await {
        return Err(Fallback("authorize RS256 id_token signing"));
    }
    // `validate_launch_eligibility!` → `cached_launch_with_nonce`
    let redis_key = format!("{kind}:external_tool:id_token:{verifier}");
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(call.ctx.app.test_mode))?;
    let Some(payload) = redis.get(&redis_key) else {
        // `InvalidLaunch`, captured at `:info` (no ErrorReport)
        let redirect_uri = param("redirect_uri").ok_or(Fallback("authorize nil redirect_uri"))?.to_string();
        if !redirect_uri_allowed(&dk.redirect_uris, &redirect_uri) {
            return Ok(invalid_redirect_uri(&call));
        }
        let state = param("state").map(str::to_string);
        let req = page_req(call, &parts);
        let content = authorize_form(
            &req,
            &redirect_uri,
            &[
                ("error", Some("launch_no_longer_valid")),
                ("error_description", Some("The launch has either expired or already been consumed")),
                ("state", state.as_deref()),
            ],
        );
        return error_page(&req, StatusCode::OK, "", content).await;
    };
    let launch: Value = serde_json::from_str(&payload).map_err(|_| Fallback("authorize unparseable cached launch"))?;
    if launch.get("post_payload").is_none_or(|p| !p.is_object()) {
        return Err(Fallback("authorize cached launch shape"));
    }
    // `fetch_and_delete_launch`: the launch is consumed before signing
    redis.del(&redis_key);
    // `JwtMessage.generate_id_token` → `create_jws(body, nil)`
    let path_parameters = [("format", "json"), ("controller", "lti/ims/authentication"), ("action", "authorize")];
    // `context` loaded the launch context, which tags the request
    let meta_headers = format!("o=lti/ims/authentication;n=authorize;t={kind};i={ctx_id};");
    let raised = api::error_report::Raised {
        class: "NoMethodError",
        message: "undefined method 'sign' for nil",
        response_code: 500,
        meta_headers: &meta_headers,
        path_parameters: &path_parameters,
        request_parameters: "{}",
        json: true,
    };
    let id = api::error_report::log(&call.ctx, &parts, &raised, &api::error_report::request_context_id()).await?;
    Ok(call.enc.render(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }], "error_report_id": id }),
    ))
}

const LOGIN_REQUIRED_SCREEN: &str = "\n<div class=\"ic-Error-page full-width\">\n  <img class=\"ic-Error-img\" src=\"/images/500_pageerror.svg\" role=\"presentation\" aria-hidden=\"true\">\n\n  <h1>Launch Error</h1>\n  <p>We apologize for the inconvenience, but an error occurred while launching the tool. Please try launching the tool again. If the issue persists, please contact support. You can do so by reaching out to your institution or click on the &#39;Help&#39; button in the Canvas sidebar for assistance.</p>\n\n</div>\n";

/// `lti/ims/authentication/missing_cookie_fix`: resubmits the request with `retried=true`.
fn missing_cookie_fix(req: &page::Req) -> String {
    let v = |k: &str| esc(req.params.get(k).unwrap_or_default());
    let mut out = String::from("\n\n<p>You&#39;re probably using Safari with &#39;Prevent cross-site tracking&#39; enabled. This may cause your login information to not be properly sent with the LTI launch. Let&#39;s try to fix this.</p>\n\n");
    out.push_str(&format!("<form id=\"retry_login\" action=\"{}/api/lti/authorize\" method=\"get\">\n", esc(&req.base_url())));
    out.push_str("  <input type=\"hidden\" name=\"retried\" id=\"retried\" value=\"true\" />\n");
    for k in REQUIRED_PARAMS.iter().copied().chain(["state"]) {
        out.push_str(&format!("  <input type=\"hidden\" name=\"{k}\" value=\"{}\" />\n", v(k)));
    }
    out.push_str("</form>\n\n<script type=\"text/javascript\">\n  document.getElementById('retry_login').submit();\n</script>\n");
    out
}

/// `lti/ims/authentication/authorize`: `form_tag(redirect_uri)` with a `hidden_field_tag` per parameter.
fn authorize_form(req: &page::Req, redirect_uri: &str, fields: &[(&str, Option<&str>)]) -> String {
    let mut out = format!(
        "\n<form id=\"authorization_redirect_form\" action=\"{}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />",
        esc(redirect_uri)
    );
    // `form_tag` adds a token only while forgery protection is on
    if req.ctx.csrf.protect {
        let mut pad = [0u8; 32];
        let _ = getrandom::fill(&mut pad);
        let csrf = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
        out.push_str(&format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", esc(&csrf)));
    }
    out.push('\n');
    for (k, v) in fields {
        match v {
            Some(v) => out.push_str(&format!("    <input type=\"hidden\" name=\"{k}\" id=\"{k}\" value=\"{}\" autocomplete=\"off\" />\n", esc(v))),
            None => out.push_str(&format!("    <input type=\"hidden\" name=\"{k}\" id=\"{k}\" autocomplete=\"off\" />\n")),
        }
    }
    out.push_str("</form>\n\n<script type=\"text/javascript\">\n  document.getElementById('authorization_redirect_form').submit();\n</script>");
    out
}

/// The page's request: the API route's default format is JSON, so `js_env`
/// stays `{}` whatever the `Accept` header.
fn page_req(call: Call, parts: &Parts) -> page::Req {
    let mut req = page::Req::from_parts(call.ctx, parts);
    req.html_format = false;
    req
}

/// Renders `content` in the `borderless_lti` layout (`formats: :html`).
async fn error_page(req: &page::Req, status: StatusCode, title: &str, content: String) -> Outcome {
    let shell = if req.ctx.login.is_some() { Shell::load_borderless(req).await? } else { Shell::load_anonymous(req).await? };
    let mut p = Page::default();
    p.title = (!title.is_empty()).then(|| title.to_string());
    p.borderless_lti = true;
    p.content = content;
    let mut res = page::render(req, &shell, p).await?;
    *res.status_mut() = status;
    Ok(res)
}

/// `reject! "Invalid redirect_uri"`: a `RequestError`, rendered for the API.
fn invalid_redirect_uri(call: &Call) -> Response {
    call.enc.render(StatusCode::BAD_REQUEST, json!({ "status": "bad_request", "message": "Invalid redirect_uri" }))
}

/// Ruby's `String#split("?")`: trailing empty fields dropped.
fn ruby_split_q(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s.split('?').collect();
    while v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// `CGI.parse(query).to_a`: each key with its values, in first-seen order.
fn cgi_parse(q: &str) -> Vec<(String, Vec<String>)> {
    let un = |s: &str| urlencoding_decode(&s.replace('+', " "));
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for pair in q.split(['&', ';']) {
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (un(k), Some(un(v))),
            None => (un(pair), None),
        };
        let i = match out.iter().position(|(n, _)| *n == k) {
            Some(i) => i,
            None => {
                out.push((k, Vec::new()));
                out.len() - 1
            }
        };
        if let Some(v) = v {
            out[i].1.push(v);
        }
    }
    out
}

/// `%XX` unescaping (`CGI.unescape` after `+` became a space); invalid UTF-8 is kept lossy.
fn urlencoding_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `redirect_uri`'s check: an exact match of the part before `?`, or for a
/// registered URI with a query, every one of its params present.
fn redirect_uri_allowed(registered: &[String], requested: &str) -> bool {
    let parts = ruby_split_q(requested);
    let (base, query) = (parts.first().copied(), parts.get(1).copied());
    registered.iter().any(|uri| {
        if uri.contains('?') {
            let required = cgi_parse(ruby_split_q(uri).last().copied().unwrap_or_default());
            match query {
                None => required.is_empty(),
                Some(q) => {
                    let have = cgi_parse(q);
                    required.iter().all(|r| have.contains(r))
                }
            }
        } else {
            Some(uri.as_str()) == base
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgi_parse_matches_ruby() {
        // CGI.parse("a&b=1&b=2;c=%20+x&=z&d=")
        let got = cgi_parse("a&b=1&b=2;c=%20+x&=z&d=");
        let want: Vec<(String, Vec<String>)> = vec![
            ("a".into(), vec![]),
            ("b".into(), vec!["1".into(), "2".into()]),
            ("c".into(), vec!["  x".into()]),
            ("".into(), vec!["z".into()]),
            ("d".into(), vec!["".into()]),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn redirect_uris() {
        let reg = vec!["https://t.com/launch".to_string(), "https://t.com/q?x=1".to_string()];
        assert!(redirect_uri_allowed(&reg, "https://t.com/launch"));
        assert!(redirect_uri_allowed(&reg, "https://t.com/launch?z=2"));
        assert!(redirect_uri_allowed(&reg, "https://t.com/q?x=1&y=2"));
        assert!(!redirect_uri_allowed(&reg, "https://t.com/q?x=2"));
        assert!(!redirect_uri_allowed(&reg, "https://evil.com/launch"));
        assert!(!redirect_uri_allowed(&reg, "?"));
        assert_eq!(ruby_split_q("a??b"), vec!["a", "", "b"]);
    }
}
