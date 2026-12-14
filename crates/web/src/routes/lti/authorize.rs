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
    let parts = capture_parts(&req);
    api::serve(app, req, move |call| async move { authorize_action(call, parts).await }).await
}

/// `Lti::KeyStorage.present_key` via `DynamicSettings.find("lti-keys", tree: :store)["jwk-present.json"]`.
pub(super) async fn present_key_raw(pool: &canvas_db::PgPool, test_mode: bool) -> Option<String> {
    crate::dynamic_settings::find(Some("lti-keys"))
        .tree("store")
        .get_failsafe(Some(pool), test_mode, "jwk-present.json")
        .await
        .filter(|v| !v.is_empty())
}

/// `DeveloperKey#test_cluster_only` check: `ApplicationController.test_cluster?` is `false`.
pub(crate) async fn dev_key_test_cluster_blocked(
    pool: &canvas_db::PgPool,
    test_cluster_only: bool,
) -> Result<bool, Fallback> {
    if !test_cluster_only {
        return Ok(false);
    }
    Ok(canvas_db::settings::get(pool, "dev_key_test_cluster_checks_enabled")
        .await?
        .is_some_and(|v| !v.trim().is_empty()))
}

pub(crate) fn origin_from_url(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme_l = scheme.to_ascii_lowercase();
    if !matches!(scheme_l.as_str(), "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => (h, p.parse::<u16>().ok()),
        _ => (host_port, None),
    };
    if host.is_empty() {
        return None;
    }
    let default_port = if scheme_l == "http" { 80 } else { 443 };
    Some(match port.filter(|p| *p != default_port) {
        Some(p) => format!("{scheme_l}://{host}:{p}"),
        None => format!("{scheme_l}://{host}"),
    })
}

pub(crate) fn valid_csp_frame_ancestor(origin: &str) -> bool {
    (origin.starts_with("http:") || origin.starts_with("https:"))
        && !origin.contains([' ', '*', ';'])
}

pub(super) fn capture_parts(req: &Request) -> Parts {
    let mut parts = super::ims_services::parts_snapshot(req);
    if let Some(rc) = req.extensions().get::<crate::request_context::RequestContext>() {
        parts.extensions.insert(rc.clone());
    }
    parts
}

/// Defer CanvasErrors.capture until the action won't proxy. The report
/// has the original query, including nested parameters but no POST data.
#[derive(Default)]
pub(super) struct ParentFrame {
    invalid: bool,
}

impl ParentFrame {
    pub(super) async fn finish(self, ctx: &crate::ctx::Ctx, parts: &Parts) -> Result<(), Fallback> {
        use canvas_core::yaml::Value as Y;
        if !self.invalid {
            return Ok(());
        }
        fn query_value(v: Value) -> Y {
            match v {
                Value::Object(map) => Y::HashWithIndifferentAccess(map.into_iter().map(|(k, v)| (Y::Str(k), query_value(v))).collect()),
                Value::Array(a) => Y::Array(a.into_iter().map(query_value).collect()),
                Value::String(s) => Y::Str(s),
                _ => Y::Nil,
            }
        }
        let q = api::Params::from_query(parts.uri.query().unwrap_or_default()).tree_json();
        let extra = vec![(Y::Str("query_params".into()), query_value(Value::Object(q)))];
        let data = api::error_report::capture_message_data(parts, extra);
        canvas_db::lti_gates_rows::capture_invalid_parent(
            ctx.app.db.default_pool(), &api::error_report::unknown_email(), "Invalid CSP header for nested LTI launch",
            "Nested LTI launch likely failed. Check query parameters,\ntool may have ignored query string in launch/content return URL.\n",
            &data, ctx.clock.now_naive(),
        ).await.map_err(Fallback::after_write)
    }
}

/// `Lti::Concerns::ParentFrame#parent_frame_origin`.
pub(super) async fn resolve_parent_frame_origin(
    frame: &mut ParentFrame,
    ctx: &crate::ctx::Ctx,
    raw_pfc: Option<&str>,
) -> Result<Option<String>, Fallback> {
    use canvas_core::id::GlobalId;
    use canvas_flags::Env as FlagEnv;
    use canvas_policy::Policy;
    use canvas_policy::ids::{AccountId, CourseId, UserId};
    use canvas_policy::load::{Scope, load};
    use crate::policy_flags::PolicyFlags;

    let Some(login) = ctx.login.as_ref() else {
        return Ok(None);
    };
    if login.pseudonym.is_none() {
        return Ok(None);
    }
    let Some(raw) = raw_pfc.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    if raw.len() > 19 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        frame.invalid = true;
        return Ok(None);
    }
    let pool = ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let Some(gid) = GlobalId::parse(raw) else {
        return Ok(None);
    };
    if gid.shard() != 0 && gid.shard() != shard {
        return Ok(None);
    }
    let Some(tool) = db::find_external_tool(pool, gid.local()).await? else {
        return Ok(None);
    };
    if tool.workflow_state == "deleted" || tool.workflow_state == "disabled" {
        return Ok(None);
    }
    let Some(dk_id) = tool.developer_key_id else {
        return Ok(None);
    };
    if !db::developer_key_is_internal_service(pool, dk_id).await? {
        return Ok(None);
    }
    let can_launch = if login.user.workflow_state == "fake_student" {
        true
    } else {
        let site_admin = crate::site_admin::id(ctx).await?;
        let uid = Some(UserId(login.user.id));
        let flag_env = FlagEnv {
            pool,
            registry: &ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(ctx.domain_root_account.id),
            local: ctx.app.test_mode,
        };
        let now = ctx.clock.now_naive();
        match (tool.context_type.as_deref(), tool.context_id) {
            (Some("Account"), Some(aid)) => {
                let scope = Scope {
                    users: uid.into_iter().collect(),
                    accounts: vec![AccountId(aid), AccountId(site_admin)],
                    courses: vec![],
                };
                let facts = load(pool, &scope).await?;
                match facts.accounts.get(&AccountId(aid)) {
                    Some(target) => PolicyFlags::new(&ctx.app.flags)
                        .settle(&flag_env, |flags| {
                            let p = Policy::new(&facts, flags, now);
                            p.grants(target, uid, "read") || p.grants(target, uid, "launch_external_tool")
                        })
                        .await?,
                    None => false,
                }
            }
            (Some("Course"), Some(cid)) => {
                let scope = Scope {
                    users: uid.into_iter().collect(),
                    accounts: vec![AccountId(site_admin)],
                    courses: vec![CourseId(cid)],
                };
                let facts = load(pool, &scope).await?;
                match facts.courses.get(&CourseId(cid)) {
                    Some(target) => PolicyFlags::new(&ctx.app.flags)
                        .settle(&flag_env, |flags| {
                            let p = Policy::new(&facts, flags, now);
                            p.grants(target, uid, "read") || p.grants(target, uid, "launch_external_tool")
                        })
                        .await?,
                    None => false,
                }
            }
            _ => false,
        }
    };
    if !can_launch {
        return Ok(None);
    }
    if let Some(u) = tool.url.as_deref().filter(|s| !s.is_empty()) {
        return Ok(origin_from_url(u));
    }
    if let Some(d) = tool.domain.as_deref().filter(|s| !s.is_empty()) {
        return Ok(Some(format!("https://{d}")));
    }
    Ok(None)
}

/// DeveloperKey.find_cached(client_id.to_i). A single underscore between
/// digits is part of a Ruby integer. Preserve overflow for AR's range error.
fn client_id(raw: &str) -> Result<i64, Fallback> {
    let raw = raw.trim_start();
    let mut digits = String::new();
    let mut chars = raw.strip_prefix(['+', '-']).unwrap_or(raw).chars().peekable();
    if raw.starts_with('-') {
        digits.push('-');
    }
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else if c != '_' || !digits.ends_with(|c: char| c.is_ascii_digit()) || !chars.peek().is_some_and(char::is_ascii_digit) {
            break;
        }
    }
    Ok(api::find::find_id(&digits)?.unwrap_or(0))
}

async fn authorize_action(call: Call, parts: Parts) -> Outcome {
    let ctx = call.ctx.clone();
    // Asset.opaque_identifier_for saves the first login hint even on
    // login_required and missing-key responses. Defer this until the
    // action is known to be answered here, so a proxy never repeats it.
    let mut save_user_id = None;
    let mut frame = ParentFrame::default();
    let result = authorize_request(call, parts.clone(), &mut save_user_id, &mut frame).await;
    if result.is_ok() {
        frame.finish(&ctx, &parts).await?;
    }
    if let Some((user, id)) = save_user_id
        && result.as_ref().err().is_none_or(|e| e.0 == Fallback::NOT_FOUND.0 || e.0 == Fallback::RAISED.0)
    {
        db::set_user_lti_context_id(ctx.app.db.default_pool(), user, &id, ctx.clock.now_naive())
            .await.map_err(Fallback::after_write)?;
    }
    result
}

async fn authorize_request(call: Call, parts: Parts, save_user_id: &mut Option<(i64, String)>, frame: &mut ParentFrame) -> Outcome {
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
    let Some(raw_hint) = param("lti_message_hint").filter(|s| !s.is_empty()) else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "lti_message_hint is missing" }] }),
        ));
    };
    let Ok(hint) = decode_canvas_jwt(raw_hint, now, false) else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "status": "bad_request", "message": "Invalid lti_message_hint" }),
        ));
    };
    let raw_pfc = hint.get("parent_frame_context").and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    let parent_origin = resolve_parent_frame_origin(frame, &call.ctx, raw_pfc.as_deref()).await?;
    let verifier = hint.get("verifier").map(super::reg_services::ruby_to_s).unwrap_or_default();
    let shard = canvas_db::default_shard_id(pool).await?;
    // an id on another shard stays whole and matches no row, as in Rails
    let local = |gid: i64| if gid >= shard * IDS_PER_SHARD && gid < (shard + 1) * IDS_PER_SHARD { gid - shard * IDS_PER_SHARD } else { gid };
    let kind = match hint.get("context_type") {
        Some(Value::String(name)) => match name.as_str() {
            "Course" => "Course",
            "Account" => "Account",
            _ => return Err(Fallback::raised("NameError", format!("uninitialized constant {name}"))),
        },
        value => {
            let receiver = super::schema::receiver(value.unwrap_or(&Value::Null));
            return Err(Fallback::raised("NoMethodError", format!("undefined method 'constantize' for {receiver}")));
        }
    };
    let raw_id = hint.get("context_id").map(super::reg_services::ruby_to_s).unwrap_or_default();
    let ctx_id = local(api::find::find_id(&raw_id)?.ok_or(Fallback::NOT_FOUND)?);
    // `context`, the account `validate_client_id!` binds against, and `public_course?`
    let (binding_account, root_account_id, public_course) = match kind {
        "Course" => {
            // `model.find(decoded_jwt["context_id"])`
            let course = db::find_course(pool, ctx_id).await?.ok_or(Fallback::NOT_FOUND)?;
            let public = course.workflow_state == "available" && course.is_public == Some(true);
            (course.account_id, course.root_account_id, public)
        }
        _ => {
            let a = db::find_account(pool, ctx_id).await?.ok_or(Fallback::NOT_FOUND)?;
            let root = a.root_account_id.filter(|r| *r != 0 && a.parent_account_id.is_some()).unwrap_or(a.id);
            (a.id, root, false)
        }
    };
    // `validate_current_user!`: a signed-in user whose opaque id is the login hint
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if !(public_course && me.is_none()) {
        let hint_matches = match me {
            None => false,
            Some(me) => {
                let expected = match db::user_lti_ids(pool, me).await?.1 {
                    Some(stored) => db::find_past_lti_id(pool, me, kind, ctx_id).await?.unwrap_or(stored),
                    None => {
                        let gid = shard * IDS_PER_SHARD + me;
                        let id = super::crypto::hmac_sha1_hex(&format!("user_{gid}"), call.ctx.app.encryption_keys.current());
                        *save_user_id = Some((me, id.clone()));
                        id
                    }
                };
                Some(expected.as_str()) == param("login_hint")
            }
        };
        if !hint_matches {
            oidc_error = Some(("login_required", "Must have an active user session".into()));
        }
    }
    // `validate_client_id!`: `DeveloperKey.find_cached(client_id.to_i).usable_in_context?`
    crate::after_write::note_context(kind, ctx_id);
    let client_gid = client_id(param("client_id").unwrap_or_default())?;
    let dk_id = local(client_gid);
    // `find_cached`'s `or raise ActiveRecord::RecordNotFound`
    let dk = db::find_developer_key(pool, dk_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let tc_blocked = dev_key_test_cluster_blocked(pool, dk.test_cluster_only).await?;
    let active = dk.workflow_state == "active" && !tc_blocked;
    let env = super::Env::new(&call).await?;
    let usable = if !active {
        false
    } else if dk.is_lti_key && env.account_flag(root_account_id, "lti_deactivate_registrations").await? {
        // `usable? && lti_registration&.active?`
        match dk.lti_registration_id {
            Some(rid) => canvas_db::lti13_launch::registration_state(pool, rid).await?.as_deref() == Some("active"),
            None => false,
        }
    } else {
        let key = canvas_db::developer_keys::find(pool, dk_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let chain = db::account_chain(pool, binding_account).await?;
        let chain_root_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
        let site_admin = Some(crate::site_admin::id(&call.ctx).await?);
        canvas_db::developer_keys::binding_state(pool, &key, site_admin, &chain_root_first).await?.as_deref() == Some("on")
    };
    if !usable {
        oidc_error = Some(("unauthorized_client", "Client not authorized in requested context".into()));
    }
    let extra_ancestors: Vec<String> = if oidc_error.is_none() {
        parent_origin.into_iter().filter(|o| valid_csp_frame_ancestor(o)).collect()
    } else {
        Vec::new()
    };
    // a request without the session cookie: retry it once, then the error screen
    if me.is_none() && !public_course {
        let retried = param("retried") == Some("true");
        let req = page_req(call, &parts);
        return if retried {
            error_page(&req, (kind, ctx_id), StatusCode::UNAUTHORIZED, "Launch Error", LOGIN_REQUIRED_SCREEN.into(), extra_ancestors).await
        } else {
            let content = missing_cookie_fix(&req);
            error_page(&req, (kind, ctx_id), StatusCode::OK, "Retrying Login", content, extra_ancestors).await
        };
    }
    // `redirect_uri`'s `oidc_params[:redirect_uri].split("?")`: only a
    // missing-params `@oidc_error` gets here without one
    let redirect_uri = param("redirect_uri").ok_or_else(|| Fallback::nil_method("split"))?.to_string();
    if let Some((error, description)) = oidc_error {
        if !redirect_uri_allowed(&dk.redirect_uris, &redirect_uri) {
            return Ok(invalid_redirect_uri(&call));
        }
        let state = param("state").map(str::to_string);
        let req = page_req(call, &parts);
        let content = authorize_form(&req, &redirect_uri, &[("error", Some(error)), ("error_description", Some(&description)), ("state", state.as_deref())]);
        return error_page(&req, (kind, ctx_id), StatusCode::OK, "", content, extra_ancestors).await;
    }
    // `validate_launch_eligibility!` → `cached_launch_with_nonce`
    let redis_key = format!("{kind}:external_tool:id_token:{verifier}");
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(call.ctx.app.test_mode))?;
    let Some(payload) = redis.get(&redis_key) else {
        // `InvalidLaunch`, captured at `:info` (no ErrorReport)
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
        return error_page(&req, (kind, ctx_id), StatusCode::OK, "", content, extra_ancestors).await;
    };
    // Fetch and delete before decoding, including malformed entries. Do
    // not send the request to Rails once the single-use launch is gone.
    redis.del(&redis_key).map_err(|err| err.raised(call.ctx.app.test_mode))?;
    let launch: Value = serde_json::from_str(&payload)
        .map_err(|e| Fallback::raised("JSON::ParserError", super::return_pages::parse_error(payload.as_bytes(), e)))?;
    let Some(mut post_payload) = launch.get("post_payload").filter(|p| p.is_object()).cloned() else {
        return Err(Fallback::nil_method("[]="));
    };
    if launch.get("assoc_tool_data").is_none_or(Value::is_null) {
        return Err(Fallback::nil_method("[]"));
    }
    let present_jwk = match present_key_raw(pool, call.ctx.app.test_mode).await {
        Some(raw) => Some(serde_json::from_str::<serde_json::Map<String, Value>>(&raw)
            .map_err(|e| Fallback::raised("JSON::ParserError", super::return_pages::parse_error(raw.as_bytes(), e)))?),
        None => None,
    };
    if let Some(jwk) = present_jwk {
        if let Some(nonce) = param("nonce") {
            if let Some(obj) = post_payload.as_object_mut() {
                obj.insert("nonce".into(), json!(nonce));
            }
        }
        if let Some(assoc) = launch.get("assoc_tool_data").and_then(Value::as_object) {
            let ck = assoc.get("consumer_key").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
            let secret = assoc.get("shared_secret").and_then(Value::as_str).unwrap_or("");
            if let Some(ck) = ck {
                let claim_str = |k: &str| match post_payload.get(k) {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => String::new(),
                };
                let dep_id = claim_str("https://purl.imsglobal.org/spec/lti/claim/deployment_id");
                let iss = claim_str("iss");
                let aud = claim_str("aud");
                let exp = claim_str("exp");
                let nonce = claim_str("nonce");
                let base_str = format!("{ck}&{dep_id}&{iss}&{aud}&{exp}&{nonce}");
                let sig = super::crypto::hmac_sha256_b64_std(secret.as_bytes(), base_str.as_bytes());
                if let Some(obj) = post_payload.as_object_mut() {
                    let lti1p1 = obj
                        .entry("https://purl.imsglobal.org/spec/lti/claim/lti1p1".to_string())
                        .or_insert_with(|| json!({}));
                    if let Some(m) = lti1p1.as_object_mut() {
                        m.insert("oauth_consumer_key".into(), json!(ck));
                        m.insert("oauth_consumer_key_sign".into(), json!(sig));
                    }
                }
            }
        }
        let id_token = super::crypto::sign_jwt_rs256_jwk(&post_payload, &jwk)
            .ok_or_else(|| Fallback::raised("OpenSSL::PKey::RSAError", "private key is needed".into()))?;
        if !redirect_uri_allowed(&dk.redirect_uris, &redirect_uri) {
            return Ok(invalid_redirect_uri(&call));
        }
        let state = param("state").map(str::to_string);
        let include_storage = hint
            .get("include_storage_target")
            .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));
        let req = page_req(call, &parts);
        let mut fields: Vec<(&str, Option<&str>)> = vec![("id_token", Some(id_token.as_str()))];
        if let Some(ref st) = state {
            fields.push(("state", Some(st.as_str())));
        }
        if include_storage {
            fields.push(("lti_storage_target", Some("post_message_forwarding")));
        }
        let content = authorize_form(&req, &redirect_uri, &fields);
        return error_page(&req, (kind, ctx_id), StatusCode::OK, "", content, extra_ancestors)
            .await.map_err(Fallback::after_write);
    }
    // JwtMessage.generate_id_token calls create_jws(body, nil).
    Err(Fallback::nil_method("sign"))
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
/// `context` (`@context`) gives the layout its `INST.editorButtons`; an
/// /api/ request skips `cache_buster`, leaving `Rack::ETag`'s `Cache-Control`.
async fn error_page(
    req: &page::Req,
    context: (&str, i64),
    status: StatusCode,
    title: &str,
    content: String,
    extra_frame_ancestors: Vec<String>,
) -> Outcome {
    let shell = if req.ctx.login.is_some() { Shell::load_borderless(req).await? } else { Shell::load_anonymous(req).await? };
    let mut p = Page::default();
    p.editor_buttons = match context {
        ("Course", id) => page::CourseShell::load(req, &shell, id, &[]).await?.into_editor_buttons(),
        (_, id) => page::AccountShell::load(req, &shell, id, &[]).await?.into_editor_buttons(),
    };
    p.title = (!title.is_empty()).then(|| title.to_string());
    p.borderless_lti = true;
    p.extra_frame_ancestors = extra_frame_ancestors;
    p.content = content;
    let mut res = page::render(req, &shell, p).await?;
    *res.status_mut() = status;
    let h = res.headers_mut();
    h.remove(axum::http::header::CACHE_CONTROL);
    h.remove(axum::http::header::PRAGMA);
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
