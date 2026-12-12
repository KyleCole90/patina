//! LTI 2 / IMS service endpoints and ToolProxy management API:
//! - `LtiServiceCall`: request extractor skipping Canvas user `load_user` & CSRF
//! - `authorized_lti2_tool`: `Lti::IMS::AccessTokenHelper` (JWT Bearer + ToolProxy + security_contract)
//! - `POST /api/lti/accounts/{account_id}/authorize` (`lti/ims/authorization#authorize`)
//! - `GET /api/lti/assignments/{assignment_id}` (`lti/plagiarism_assignments_api#show`)
//! - `GET /api/lti/users/{id}` (`lti/users_api#show`)
//! - `GET /api/lti/groups/{group_id}/users` (`lti/users_api#group_index`)
//! - `GET /api/lti/accounts/{account_id}/tool_consumer_profile[/{tool_consumer_profile_id}]`
//! - `GET /api/lti/tool_proxy/{tool_proxy_guid}` (`lti/ims/tool_proxy#show`)
//! - `POST /api/lti/accounts/{account_id}/tool_proxy` (`lti/ims/tool_proxy#re_reg`)
//! - `PUT/DELETE /api/v1/{accounts,courses}/{id}/tool_proxies/{tool_proxy_id}` (`lti/tool_proxy`)

use std::future::Future;

use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::id::{GlobalId, IDS_PER_SHARD};
use canvas_core::yaml;
use canvas_db::PgPool;
use canvas_db::lti_rows::{self as db, LtiUserRow, ToolProxyRow};
use canvas_flags::{Env as FlagEnv, Target};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Value, json};

use super::crypto::{
    self, OAuthVerifyError, RedisClient, ValidatedLti2Token, create_lti2_access_token,
    decode_jwt_unverified, hmac_sha1_hex, json_timestamp, validate_lti2_access_token,
    verify_jwt_hmac, verify_oauth_request,
};
use super::settings::yaml_to_json;
use super::{ContextKind, Env, Outcome, path_id, require_user};
use crate::api::{self, ApiError, Encoding, Fallback, Page, Params};
use crate::ctx::Clock;
use crate::{AppState, canvas_http, proxy};
use canvas_db::tool_proxy_update as tpu;

mod ims_model;

const MAX_BODY: usize = 1 << 20;

/// Request context for LTI service routes (`skip_before_action :load_user, :require_user, :verify_authenticity_token`).
#[allow(dead_code)]
pub struct ServiceCall {
    pub app: AppState,
    pub pool: PgPool,
    pub clock: Clock,
    pub enc: Encoding,
    pub method: String,
    pub path: String,
    pub query: String,
    pub scheme: String,
    pub host_with_port: String,
    pub host: String,
    pub origin: String,
    pub full_url: String,
    pub authorization: Option<String>,
    pub content_type: Option<String>,
    pub raw_body: Vec<u8>,
    pub params: Params,
    pub domain_root_account_id: Option<i64>,
    /// `RequestContextGenerator.request_id` (the page view slot's id)
    pub request_id: Option<String>,
    /// The request's `meta_headers`, for an ErrorReport
    pub request_context: Option<crate::request_context::RequestContext>,
}

impl ServiceCall {
    pub fn json(&self, status: StatusCode, value: Value) -> Response {
        self.enc.render(status, value)
    }

    pub fn json_ct(&self, status: StatusCode, value: Value, content_type: &'static str) -> Response {
        let mut res = (status, self.enc.encode(value)).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        res
    }

    pub fn error(&self, e: ApiError) -> Response {
        e.render(self.enc)
    }

    pub fn bearer_token(&self) -> Option<&str> {
        self.authorization
            .as_deref()
            .and_then(|h| h.strip_prefix("Bearer "))
            .or_else(|| self.params.get("access_token"))
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    pub fn now_naive(&self) -> NaiveDateTime {
        self.clock.now_naive()
    }

    pub async fn default_shard(&self) -> Result<i64, Fallback> {
        Ok(canvas_db::default_shard_id(&self.pool).await?)
    }

    pub fn local_id(&self, raw: &str, shard: i64) -> Result<i64, Fallback> {
        let id = GlobalId::parse(raw).ok_or(Fallback("lti service non-numeric id"))?;
        if id.shard() != 0 && id.shard() != shard {
            return Err(Fallback("lti service cross-shard id"));
        }
        Ok(id.local())
    }
}

pub fn with_no_store(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

pub async fn serve_lti2_api<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(ServiceCall) -> Fut,
    Fut: Future<Output = Outcome>,
{
    let mut res = serve_lti_service(app, req, handler).await;
    if res.extensions().get::<proxy::Proxied>().is_some() {
        res
    } else if res.status().is_success() {
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=0, private, must-revalidate"),
        );
        res
    } else {
        with_no_store(res)
    }
}

pub async fn serve_lti_service<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(ServiceCall) -> Fut,
    Fut: Future<Output = Outcome>,
{
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
        return proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let call = match build_service_call(&app, &parts, bytes.to_vec()) {
        Ok(c) => c,
        Err(Fallback(why)) => return proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
    };
    if let Some(rc) = &call.request_context {
        rc.store_request_meta(parts.method.as_str(), parts.uri.path());
    }
    let (domain_root, now) = (call.domain_root_account_id, call.clock.now().naive_utc());
    match handler(call).await {
        Ok(res) => res,
        Err(Fallback(why)) => {
            // a token isn't `@current_user`: the ErrorReport names only the domain root account
            if why == Fallback::RAISED.0 {
                let root = match domain_root {
                    Some(id) => Some(id),
                    None => crate::site_admin::default_at(&app, now).await.ok().map(|a| a.id),
                };
                if let Some(root) = root {
                    crate::after_write::note_who(None, root);
                }
            }
            proxy::forward_parts(&app, parts, Body::from(bytes), why).await
        }
    }
}

fn build_service_call(app: &AppState, parts: &Parts, raw_body: Vec<u8>) -> Result<ServiceCall, Fallback> {
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let clock = if app.test_mode {
        match h("x-canvas-test-now").and_then(|v| DateTime::parse_from_rfc3339(v).ok()) {
            Some(dt) => {
                let utc = dt.with_timezone(&Utc);
                if h("x-canvas-test-time-frozen") == Some("1") {
                    Clock::Frozen(utc)
                } else {
                    Clock::Travel { offset: utc - Utc::now() }
                }
            }
            None => Clock::Real,
        }
    } else {
        Clock::Real
    };

    let domain_root_account_id = if app.test_mode {
        h("x-canvas-test-domain-root-account").and_then(|v| v.parse().ok())
    } else {
        None
    };

    let scheme = h("x-forwarded-proto").unwrap_or("http").to_string();
    let host_with_port = h("host").unwrap_or("localhost").to_string();
    let host = host_with_port
        .rsplit_once(':')
        .filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit()))
        .map(|(h, _)| h)
        .unwrap_or(&host_with_port)
        .to_string();
    let origin = format!("{scheme}://{host_with_port}");
    let path = parts.uri.path().to_string();
    let query = parts.uri.query().unwrap_or("").to_string();
    let full_url = if query.is_empty() {
        format!("{origin}{path}")
    } else {
        format!("{origin}{path}?{query}")
    };

    let content_type = h("content-type").map(str::to_string);
    let mut params = Params::from_query(&query);
    if !raw_body.is_empty() {
        let ct = content_type.as_deref().unwrap_or("").to_ascii_lowercase();
        if ct.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(&raw_body);
        } else if ct.starts_with("application/json") || ct.contains("+json") {
            if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&raw_body) {
                params = params.with_json(map);
            }
        }
    }

    Ok(ServiceCall {
        pool: app.db.default_pool().clone(),
        app: app.clone(),
        clock,
        enc: Encoding::from_headers(&parts.headers),
        method: parts.method.as_str().to_string(),
        path,
        query,
        scheme,
        host_with_port,
        host,
        origin,
        full_url,
        authorization: h("authorization").map(str::to_string),
        content_type,
        raw_body,
        params,
        domain_root_account_id,
        request_id: parts.extensions.get::<crate::page_view::Slot>().map(|s| s.request_id()),
        request_context: parts.extensions.get::<crate::request_context::RequestContext>().cloned(),
    })
}

// ============================================================================
// `Lti::IMS::AccessTokenHelper` (`authorized_lti2_tool`, `validate_services!`)
// ============================================================================

#[allow(dead_code)]
pub struct Lti2Auth {
    pub token: ValidatedLti2Token,
    pub tool_proxy: Option<ToolProxyRow>,
    pub dev_key: Option<db::DevKeyRow>,
}

/// Port of `Lti::IMS::AccessTokenHelper#validate_access_token!` + `developer_key` + `validate_services!`.
pub async fn validate_lti2_bearer(
    call: &ServiceCall,
    service_names: &[&str],
) -> Result<Result<Lti2Auth, Response>, Fallback> {
    let Some(raw_jwt) = call.bearer_token() else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    let token = match validate_lti2_access_token(raw_jwt, &call.host, call.now()) {
        Ok(t) => t,
        Err(_) => return Ok(Err(call.error(ApiError::Unauthenticated))),
    };

    let shard = call.default_shard().await?;
    let tp = db::find_tool_proxy_by_guid(&call.pool, &token.sub).await?;
    let dev_key = if let Some(ref proxy) = tp {
        if proxy.workflow_state != "active" {
            return Ok(Err(call.error(ApiError::Unauthenticated)));
        }
        if !tool_proxy_allows_service(&proxy.raw_data, service_names, &call.method)? {
            return Ok(Err(call.error(ApiError::Unauthenticated)));
        }
        match proxy.developer_key_id {
            Some(dk_id) => db::find_developer_key(&call.pool, dk_id).await?,
            None => None,
        }
    } else if let Some(gid) = GlobalId::parse(&token.sub) {
        // `DeveloperKey.find_cached`: an id on another shard stays whole
        let id = if gid.shard() == 0 || gid.shard() == shard { gid.local() } else { gid.0 };
        db::find_developer_key(&call.pool, id).await?
    } else {
        None
    };

    if let Some(ref dk) = dev_key {
        if dk.workflow_state != "active" {
            return Ok(Err(call.error(ApiError::Unauthenticated)));
        }
    }

    Ok(Ok(Lti2Auth { token, tool_proxy: tp, dev_key }))
}

/// Parse `ToolProxy#raw_data` (Psych YAML or JSON) into `serde_json::Value`.
pub fn parse_raw_data(raw: &str) -> Result<Value, Fallback> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') {
        serde_json::from_str(trimmed).map_err(|_| Fallback("unparseable tool_proxy JSON raw_data"))
    } else {
        let val = crate::api::raised::yaml(trimmed)?;
        Ok(yaml_to_json(&val))
    }
}

/// `Lti::IMS::AccessTokenHelper#validate_services!`.
pub fn tool_proxy_allows_service(
    raw_data: &str,
    service_names: &[&str],
    method: &str,
) -> Result<bool, Fallback> {
    let data = parse_raw_data(raw_data)?;
    let services: Vec<&Value> = match data
        .get("security_contract")
        .and_then(|sc| sc.get("tool_service"))
    {
        Some(Value::Array(arr)) => arr.iter().collect(),
        Some(obj @ Value::Object(_)) => vec![obj],
        _ => return Ok(false),
    };
    let method_lc = method.to_ascii_lowercase();
    for s in services {
        let Some(svc_uri) = s.get("service").and_then(Value::as_str) else {
            continue;
        };
        let suffix = svc_uri
            .rsplit(':')
            .next()
            .unwrap_or(svc_uri)
            .rsplit('#')
            .next()
            .unwrap_or(svc_uri);
        if service_names.contains(&suffix) {
            let actions_ok = match s.get("action") {
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|a| a.to_ascii_lowercase() == method_lc),
                Some(Value::String(a)) => a.to_ascii_lowercase() == method_lc,
                _ => false,
            };
            return Ok(actions_ok);
        }
    }
    Ok(false)
}

/// `Lti::PermissionChecker.authorized_lti2_action?(tool:, context:)`.
pub async fn tool_proxy_active_in_course(
    pool: &PgPool,
    tool_proxy: &ToolProxyRow,
    course_id: i64,
    course_account_id: i64,
) -> Result<bool, Fallback> {
    let chain = db::account_chain(pool, course_account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let active = db::find_proxies_for_context(pool, "Course", course_id, &account_ids, true).await?;
    Ok(active.iter().any(|p| p.id == tool_proxy.id))
}

// ============================================================================
// `POST /api/lti/accounts/{account_id}/authorize` (`lti/ims/authorization#authorize`)
// ============================================================================

const JWT_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
const AUTH_CODE_GRANT_TYPE: &str = "authorization_code";

pub async fn ims_authorize(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| ims_authorize_action(call, account_id)).await
}

async fn ims_authorize_action(call: ServiceCall, raw_account_id: String) -> Outcome {
    let shard = call.default_shard().await?;
    let acc_id = match raw_account_id.as_str() {
        "self" => match call.domain_root_account_id {
            Some(id) => id,
            None => crate::site_admin::default_at(&call.app, call.clock.now_naive()).await?.id,
        },
        raw => call.local_id(raw, shard)?,
    };
    let Some(account) = db::find_account(&call.pool, acc_id)
        .await?
        .filter(|a| a.workflow_state != "deleted")
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let invalid_grant = |cat: &'static str, msg: &'static str| async {
        // write-safety: inside a closure that answers right away
        let _ = db::insert_error_report(&call.pool, cat, msg, msg, call.now_naive()).await;
        Ok(call.json(StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant" })))
    };

    let grant_type = call.params.get("grant_type").unwrap_or("");
    let assertion = call.params.get("assertion").unwrap_or("");
    if (grant_type != JWT_GRANT_TYPE && grant_type != AUTH_CODE_GRANT_TYPE) || assertion.is_empty() {
        return invalid_grant("Lti::IMS::AuthorizationController::InvalidGrant", "InvalidGrant").await;
    }

    let code = call.params.get("code").filter(|s| !s.is_empty());

    // Step 1: decode unverified JWT
    let (_hdr, unverified) = match decode_jwt_unverified(assertion) {
        Ok(v) => v,
        Err(e) => {
            let (cat, msg) = e.rails_category_and_message();
            return invalid_grant(cat, msg).await;
        }
    };
    let raw_sub = match unverified.get("sub") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };

    // Step 2: find signing secret (ToolProxy -> DeveloperKey -> cached registration password)
    let mut secret: Option<String> = None;
    let mut resolved_sub = raw_sub.clone();

    if let Some(tp) = db::find_tool_proxy_by_guid(&call.pool, &raw_sub).await? {
        if tp.workflow_state == "active" {
            if let Some(dk_id) = tp.developer_key_id {
                if let Some(dk) = db::find_developer_key(&call.pool, dk_id).await? {
                    if dk.workflow_state != "active" {
                        return invalid_grant(
                            "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
                            "the Developer Key is not active or available in this environment",
                        )
                        .await;
                    }
                }
            }
            let raw_data = parse_raw_data(&tp.raw_data)?;
            let has_split = raw_data
                .get("enabled_capability")
                .and_then(Value::as_array)
                .is_some_and(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .any(|c| c == "Security.splitSecret" || c == "OAuth.splitSecret")
                });
            if !has_split {
                return invalid_grant(
                    "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
                    "the Tool Proxy must be using a split secret",
                )
                .await;
            }
            resolved_sub = tp.guid.clone();
            secret = Some(tp.shared_secret);
        }
    }

    if secret.is_none() {
        if let Some(gid) = GlobalId::parse(&raw_sub) {
            if gid.shard() == 0 || gid.shard() == shard {
                if let Some(dk) = db::find_developer_key(&call.pool, gid.local()).await? {
                    if code.is_none() {
                        return invalid_grant(
                            "Lti::OAuth2::AuthorizationValidator::MissingAuthorizationCode",
                            "MissingAuthorizationCode",
                        )
                        .await;
                    }
                    let global_dk_id = shard * IDS_PER_SHARD + dk.id;
                    resolved_sub = global_dk_id.to_string();
                    secret = dk.api_key;
                }
            }
        }
    }

    if secret.is_none() {
        // `RegistrationRequestService.retrieve_registration_password` reads
        // `Rails.cache`, a `:null_store` in the test environment, so no reg
        // password is ever found: `SecretNotFound`.
        if !call.app.test_mode {
            return Err(Fallback("ims/authorize reg_key cache lookup"));
        }
        return invalid_grant(
            "Lti::OAuth2::AuthorizationValidator::SecretNotFound",
            "either the tool proxy or developer key were not found",
        )
        .await;
    }

    let secret = secret.unwrap();
    let claims = match verify_jwt_hmac(assertion, &secret) {
        Ok(c) => c,
        Err(e) => {
            let (cat, msg) = e.rails_category_and_message();
            return invalid_grant(cat, msg).await;
        }
    };

    // Validate claims (`Canvas::Security::JwtValidator`)
    for req in ["sub", "aud", "exp", "iat", "jti"] {
        if !claims.contains_key(req) {
            return invalid_grant(
                "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
                "missing required assertion",
            )
            .await;
        }
    }
    let expected_aud = format!("{}/api/lti/accounts/{}/authorize", call.origin, account.id);
    let aud_ok = match claims.get("aud") {
        Some(Value::String(s)) => s == &expected_aud,
        Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str() == Some(&expected_aud)),
        _ => false,
    };
    if !aud_ok {
        return invalid_grant(
            "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
            "the 'aud' is invalid",
        )
        .await;
    }

    let now_s = call.now().timestamp();
    let Some(exp) = claims.get("exp").and_then(json_timestamp) else {
        return invalid_grant(
            "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
            "the 'exp' must be a number",
        )
        .await;
    };
    if exp < now_s {
        return invalid_grant(
            "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
            "the JWT has expired",
        )
        .await;
    }
    let Some(iat) = claims.get("iat").and_then(json_timestamp) else {
        return invalid_grant(
            "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
            "the 'iat' must be a number",
        )
        .await;
    };
    if iat < now_s - 300 || iat > now_s + 30 {
        return invalid_grant(
            "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
            "the 'iat' is invalid",
        )
        .await;
    }

    // Check and store `jti` nonce (`Canvas::Security::JwtValidator#jti` -> `Lti::Security.check_and_store_nonce`)
    let sub_claim = match claims.get("sub") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let jti_claim = match claims.get("jti") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let nonce_age = (exp - iat).max(0);
    let nonce_key = format!("nonce:{sub_claim}:{jti_claim}");
    if !check_and_store_nonce_redis(&nonce_key, iat, nonce_age, now_s)? {
        return invalid_grant(
            "Lti::OAuth2::AuthorizationValidator::InvalidAuthJwt",
            "the 'jti' is invalid",
        )
        .await;
    }

    // Build `aud` array: `[file_host, request.host, *HostUrl.context_hosts]`
    let mut auds = vec!["localhost".to_string()];
    if !auds.contains(&call.host) {
        auds.push(call.host.clone());
    }
    let reg_key = code.unwrap_or(&resolved_sub);
    let access_token = create_lti2_access_token(&auds, &resolved_sub, Some(reg_key), shard, call.now())?;

    Ok(call.json(
        StatusCode::OK,
        json!({
            "access_token": access_token,
            "token_type": "bearer",
            "expires_in": "3600",
        }),
    ))
}

// ============================================================================
// `GET /api/lti/assignments/{assignment_id}` (`lti/plagiarism_assignments_api#show`)
// ============================================================================

pub async fn plagiarism_assignment_show(
    State(app): State<AppState>,
    Path(assignment_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| {
        plagiarism_assignment_show_action(call, assignment_id)
    })
    .await
}

async fn plagiarism_assignment_show_action(call: ServiceCall, raw_id: String) -> Outcome {
    let auth = match validate_lti2_bearer(&call, &["vnd.Canvas.Assignment"]).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let Some(tp) = auth.tool_proxy else {
        return Ok(call.error(ApiError::Unauthenticated));
    };

    let shard = call.default_shard().await?;
    let assignment = match db::find_assignment_by_lti_context_id(&call.pool, &raw_id).await? {
        Some(a) => a,
        None => match GlobalId::parse(&raw_id) {
            Some(gid) if gid.shard() == 0 || gid.shard() == shard => {
                match db::find_assignment_by_id(&call.pool, gid.local()).await? {
                    Some(a) => a,
                    None => return Ok(call.error(ApiError::NotFound)),
                }
            }
            _ => return Ok(call.error(ApiError::NotFound)),
        },
    };

    // `tool_proxy_related_to_assignment?`
    let Some(cfg) = db::find_assignment_tool_lookup(&call.pool, assignment.id).await? else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let codes_match = cfg.tool_vendor_code.as_deref() == Some(tp.vendor_code.as_str())
        && cfg.tool_product_code.as_deref() == Some(tp.product_code.as_str())
        && match cfg.tool_resource_type_code.as_deref() {
            Some(rtc) => db::resource_type_codes_for_tool_proxy(&call.pool, tp.id)
                .await?
                .iter()
                .any(|c| c == rtc),
            None => false,
        };
    if !codes_match {
        return Ok(call.error(ApiError::Unauthenticated));
    }

    let mut overridden_due_at: Option<Option<chrono::NaiveDateTime>> = None;
    // `user_related_to_assignment?`
    if let Some(raw_uid) = call.params.get("user_id").filter(|s| !s.is_empty()) {
        let user = find_lti_user(&call, raw_uid).await?;
        let Some(u) = user else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !db::user_is_student_in_course(&call.pool, assignment.context_id, u.id).await? {
            return Ok(call.error(ApiError::Unauthenticated));
        }
        // `AssignmentOverrideApplicator.assignment_overridden_for(assignment, user)`
        if db::assignment_has_overrides(&call.pool, assignment.id).await? {
            match db::adhoc_overridden_due_at(&call.pool, assignment.id, u.id).await? {
                Err(()) => return Err(Fallback("plagiarism assignment overrides")),
                Ok(Some(due)) => overridden_due_at = Some(due),
                Ok(None) => {}
            }
        }
    }

    // Compute `lti_course_id`
    let key = call
        .app
        .encryption_keys.current();
    let course = db::find_course(&call.pool, assignment.context_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let global_course_id = shard * IDS_PER_SHARD + course.id;
    let lti_course_id = match course.lti_context_id {
        Some(id) => id,
        None => {
            let computed = hmac_sha1_hex(&format!("course_{global_course_id}"), key);
            db::set_course_lti_context_id(&call.pool, course.id, &computed, call.now_naive()).await?;
            computed
        }
    };

    Ok(call.json(
        StatusCode::OK,
        json!({
            "id": assignment.id,
            "name": assignment.title,
            "description": assignment.description,
            "due_at": overridden_due_at.unwrap_or(assignment.due_at).map(|t| api::json::time(t.and_utc())),
            "points_possible": assignment.points_possible,
            "lti_id": assignment.lti_context_id,
            "lti_course_id": lti_course_id,
            "course_id": global_course_id,
        }),
    ))
}

// ============================================================================
// `GET /api/lti/users/{id}` & `GET /api/lti/groups/{group_id}/users`
// ============================================================================

pub async fn lti_users_show(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| lti_users_show_action(call, user_id)).await
}

pub async fn lti_users_group_index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti2_api(app, req, move |call| lti_users_group_index_action(call, group_id)).await
}

async fn find_lti_user(call: &ServiceCall, raw_id: &str) -> Result<Option<LtiUserRow>, Fallback> {
    if let Some(u) = db::find_user_by_past_lti_id(&call.pool, raw_id).await? {
        return Ok(Some(u));
    }
    if let Some(u) = db::find_active_user_by_lti_context_id(&call.pool, raw_id).await? {
        return Ok(Some(u));
    }
    // `User.active.find(params[:id])`
    match crate::api::find::find_id(raw_id)? {
        Some(id) => Ok(db::find_active_user_by_id(&call.pool, id).await?),
        None => Ok(None),
    }
}

async fn lti_users_show_action(call: ServiceCall, raw_id: String) -> Outcome {
    let auth = match validate_lti2_bearer(&call, &["vnd.Canvas.User"]).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let Some(tp) = auth.tool_proxy else {
        return Ok(call.error(ApiError::Unauthenticated));
    };

    let shard = call.default_shard().await?;
    // `params[:id]` can be overridden by query param `id` (Rails merges query over path in request specs? Wait: in Rails path param wins unless spec passes query `params: { id: ... }` which in Rails request specs IS `params[:id]` only for query? No! In Rails route `/api/lti/users/:id`, path param wins EXCEPT if spec passed query param? Wait: look at `users_api_spec.rb:97`: `get "/api/lti/users/#{student.id}", params: { id: student.lti_context_id }` — Rails merges path params over query params? No, `path_parameters` win in Rails 7+! So `raw_id` is path `:id`.)
    let Some(user) = find_lti_user(&call, &raw_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let rtcs = db::resource_type_codes_for_tool_proxy(&call.pool, tp.id).await?;
    let visible = db::user_visible_to_tool_proxy(
        &call.pool,
        user.id,
        &tp.vendor_code,
        &tp.product_code,
        &rtcs,
    )
    .await?;
    if !visible {
        return Ok(call.error(ApiError::Unauthenticated));
    }

    let body = lti_user_json(&call, &user, &tp.context_type, tp.context_id, shard).await?;
    Ok(call.json(StatusCode::OK, body))
}

async fn lti_users_group_index_action(call: ServiceCall, raw_group_id: String) -> Outcome {
    let auth = match validate_lti2_bearer(&call, &["vnd.Canvas.User"]).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let Some(tp) = auth.tool_proxy else {
        return Ok(call.error(ApiError::Unauthenticated));
    };

    let shard = call.default_shard().await?;
    let gid = call.local_id(&raw_group_id, shard)?;
    let Some(group) = db::find_group(&call.pool, gid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `tool_in_context`: `PermissionChecker.authorized_lti2_action?(tool: tool_proxy, context: group.course) && group.active?`
    if group.workflow_state == "deleted" || group.context_type != "Course" {
        return Ok(call.error(ApiError::Unauthenticated));
    }
    let Some(course) = db::find_course(&call.pool, group.context_id).await? else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    if !tool_proxy_active_in_course(&call.pool, &tp, course.id, course.account_id).await? {
        return Ok(call.error(ApiError::Unauthenticated));
    }

    let users = db::group_participating_users(&call.pool, group.id).await?;
    let Some(page) = Page::from_params(&call.params, users.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut out = Vec::new();
    for u in page.slice(&users) {
        out.push(lti_user_json(&call, u, &group.context_type, group.context_id, shard).await?);
    }
    let base = format!("{}/api/lti/groups/{}/users", call.origin, group.id);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(StatusCode::OK, Value::Array(out)), &link))
}

async fn lti_user_json(
    call: &ServiceCall,
    u: &LtiUserRow,
    context_type: &str,
    context_id: i64,
    shard: i64,
) -> Result<Value, Fallback> {
    let lti_id = if let Some(past) =
        db::find_past_lti_id(&call.pool, u.id, context_type, context_id).await?
    {
        past
    } else if let Some(ref cur) = u.lti_context_id {
        cur.clone()
    } else {
        let key = call
            .app
            .encryption_keys.current();
        let gid = shard * IDS_PER_SHARD + u.id;
        let computed = hmac_sha1_hex(&format!("user_{gid}"), key);
        db::set_user_lti_context_id(&call.pool, u.id, &computed, call.now_naive()).await?;
        computed
    };

    let sortable = u
        .sortable_name
        .clone()
        .or_else(|| u.name.clone())
        .unwrap_or_default();
    let short = u.short_name.clone().or_else(|| u.name.clone());
    Ok(json!({
        "id": u.id,
        "name": u.name,
        "created_at": api::json::time(u.created_at.and_utc()),
        "sortable_name": sortable,
        "short_name": short,
        "lti_id": lti_id,
        "email": u.email,
    }))
}

// ============================================================================
// `GET /api/lti/accounts/{account_id}/tool_consumer_profile[/{tcp_id}]`
// ============================================================================

const DEFAULT_TCP_UUID: &str = "339b6700-e4cb-47c5-a54f-3ee0064921a9";

pub async fn tool_consumer_profile_show(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| tcp_show_action(call, account_id, None)).await
}

pub async fn tool_consumer_profile_show_with_id(
    State(app): State<AppState>,
    Path((account_id, tcp_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        tcp_show_action(call, account_id, Some(tcp_id))
    })
    .await
}

pub async fn course_tool_consumer_profile_show(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| tcp_course_show_action(call, course_id, None)).await
}

pub async fn course_tool_consumer_profile_show_with_id(
    State(app): State<AppState>,
    Path((course_id, tcp_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        tcp_course_show_action(call, course_id, Some(tcp_id))
    })
    .await
}

async fn tcp_course_show_action(
    call: ServiceCall,
    raw_course_id: String,
    tcp_id_param: Option<String>,
) -> Outcome {
    let shard = call.default_shard().await?;
    let cid = call.local_id(&raw_course_id, shard)?;
    let Some(course) = db::find_course(&call.pool, cid)
        .await?
        .filter(|c| c.workflow_state != "deleted")
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let root_account = db::find_account(&call.pool, course.root_account_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    tcp_render(call, shard, "courses", course.id, root_account, tcp_id_param).await
}

async fn tcp_show_action(
    call: ServiceCall,
    raw_account_id: String,
    tcp_id_param: Option<String>,
) -> Outcome {
    let shard = call.default_shard().await?;
    let acc_id = match raw_account_id.as_str() {
        "self" => match call.domain_root_account_id {
            Some(id) => id,
            None => crate::site_admin::default_at(&call.app, call.clock.now_naive()).await?.id,
        },
        raw => call.local_id(raw, shard)?,
    };
    let Some(account) = db::find_account(&call.pool, acc_id)
        .await?
        .filter(|a| a.workflow_state != "deleted")
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let root_account = if account.is_root() {
        account.clone()
    } else {
        db::find_account(&call.pool, account.resolved_root_id())
            .await?
            .ok_or(Fallback::NOT_FOUND)?
    };
    tcp_render(call, shard, "accounts", account.id, root_account, tcp_id_param).await
}

async fn tcp_render(
    call: ServiceCall,
    shard: i64,
    ctx_segment: &str,
    ctx_id: i64,
    root_account: canvas_db::lti_rows::AccountRow,
    tcp_id_param: Option<String>,
) -> Outcome {

    // Check Bearer token for custom developer key TCP
    let dev_key_tcp = if call
        .authorization
        .as_deref()
        .is_some_and(|a| a.starts_with("Bearer "))
    {
        let raw_jwt = call.bearer_token().unwrap_or("");
        if let Ok(tok) = validate_lti2_access_token(raw_jwt, &call.host, call.now()) {
            let dk_id = if let Some(tp) = db::find_tool_proxy_by_guid(&call.pool, &tok.sub).await? {
                tp.developer_key_id
            } else {
                GlobalId::parse(&tok.sub)
                    .filter(|g| g.shard() == 0 || g.shard() == shard)
                    .map(|g| g.local())
            };
            if let Some(id) = dk_id {
                db::find_tcp_by_developer_key(&call.pool, id).await?
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let tcp_uuid: String = tcp_id_param
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| dev_key_tcp.as_ref().map(|t| t.uuid.as_str()))
        .unwrap_or(DEFAULT_TCP_UUID)
        .to_string();

    let matched_tcp = dev_key_tcp.filter(|t| t.uuid == tcp_uuid);
    let tcp_url = format!(
        "{}/api/lti/{}/{}/tool_consumer_profile/{}",
        call.origin, ctx_segment, ctx_id, tcp_uuid
    );
    let endpoint_slug = format!("{}/", call.origin);

    let mut services = default_tcp_services(&tcp_url, &endpoint_slug, ctx_segment, ctx_id);

    if let Some(ref custom) = matched_tcp {
        if let Some(raw_svcs) = custom.services.as_deref().filter(|s| !s.trim().is_empty()) {
            let val = crate::api::raised::yaml(raw_svcs)?;
            if let Value::Array(arr) = yaml_to_json(&val) {
                for item in arr {
                    if let Value::Object(m) = item {
                        let id = m.get("id").and_then(Value::as_str).unwrap_or("");
                        let ep = m.get("endpoint").and_then(Value::as_str).unwrap_or("");
                        let fmts: Vec<String> = m
                            .get("format")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                            .unwrap_or_default();
                        let acts: Vec<String> = m
                            .get("action")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                            .unwrap_or_default();
                        let ep = format!("{endpoint_slug}{ep}");
                        let fmts: Vec<&str> = fmts.iter().map(String::as_str).collect();
                        let acts: Vec<&str> = acts.iter().map(String::as_str).collect();
                        services.push(rest_service(&tcp_url, id, &ep, &fmts, &acts));
                    }
                }
            }
        }
    }

    let mut capabilities = default_tcp_capabilities();

    if let Some(ref custom) = matched_tcp {
        if let Some(raw_caps) = custom.capabilities.as_deref().filter(|s| !s.trim().is_empty()) {
            let val = crate::api::raised::yaml(raw_caps)?;
            if let Value::Array(arr) = yaml_to_json(&val) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        capabilities.push(s.to_string());
                    }
                }
            }
        }
    }

    let site_admin = canvas_db::accounts::special(&call.pool, "site_admin")
        .await?
        .map(|a| a.id);
    let flag_env = FlagEnv {
        pool: &call.pool,
        registry: &call.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: call.domain_root_account_id.or(Some(root_account.id)),
        local: call.app.test_mode,
    };
    if let Ok(target) = Target::account(&flag_env, root_account.id).await {
        if flag_env.feature_enabled(&target, "lti2_rereg").await.unwrap_or(false) {
            capabilities.push("ToolProxyUpdateRequest".into());
        }
    }

    let profile_guid = matched_tcp
        .as_ref()
        .map(|t| t.uuid.as_str())
        .unwrap_or(DEFAULT_TCP_UUID);

    // `IMS::LTI::Models::ToolConsumerProfile#to_json`: attributes in the
    // models' definition order, the JSON-LD keys last
    let profile = json!({
        "lti_version": "LTI-2p0",
        "guid": profile_guid,
        "capability_offered": capabilities,
        "security_profile": [
            {
                "security_profile_name": "lti_oauth_hash_message_security",
                "digest_algorithm": ["HMAC-SHA1"]
            },
            {
                "security_profile_name": "oauth2_access_token_ws_security"
            },
            {
                "security_profile_name": "lti_jwt_ws_security",
                "digest_algorithm": ["HS256"]
            },
            {
                "security_profile_name": "lti_jwt_message_security",
                "digest_algorithm": ["HS256"]
            }
        ],
        "product_instance": {
            "guid": root_account.lti_guid,
            "product_info": {
                "product_version": "none",
                "product_family": {
                    "code": "canvas",
                    "vendor": {
                        "code": "https://instructure.com",
                        "vendor_name": {
                            "default_value": "Instructure",
                            "key": "vendor.name"
                        },
                        "timestamp": "2008-03-27T06:00:00Z"
                    }
                },
                "product_name": {
                    "default_value": "Canvas by Instructure",
                    "key": "product.name"
                }
            },
            "service_owner": {
                "description": {
                    "default_value": root_account.name,
                    "key": "service_owner.description"
                },
                "service_owner_name": {
                    "default_value": root_account.name,
                    "key": "service_owner.name"
                }
            }
        },
        "service_offered": services,
        "@id": tcp_url,
        "@type": "ToolConsumerProfile",
        "@context": ["http://purl.imsglobal.org/ctx/lti/v2/ToolConsumerProfile"]
    });

    Ok(call.json_ct(
        StatusCode::OK,
        profile,
        "application/vnd.ims.lti.v2.toolconsumerprofile+json; charset=utf-8",
    ))
}

/// `Lti::VariableExpander.expansion_keys`: the capabilities after the 11
/// fixed ones `DEFAULT_CAPABILITIES` starts with.
pub(crate) fn expansion_keys() -> Vec<String> {
    default_tcp_capabilities().split_off(11)
}

/// `Lti::ToolConsumerProfile::DEFAULT_CAPABILITIES`
fn default_tcp_capabilities() -> Vec<String> {
    vec![
        "basic-lti-launch-request",
        "ToolProxyRegistrationRequest",
        "Canvas.placements.accountNavigation",
        "Canvas.placements.courseNavigation",
        "Canvas.placements.assignmentEdit",
        "Canvas.placements.assignmentSelection",
        "Canvas.placements.assignmentView",
        "Canvas.placements.linkSelection",
        "Canvas.placements.postGrades",
        "Security.splitSecret",
        "Context.sourcedId",
        "ResourceLink.id",
        "ResourceLink.description",
        "ResourceLink.title",
        "ResourceLink.available.startDateTime",
        "ResourceLink.available.endDateTime",
        "ResourceLink.submission.endDateTime",
        "com.instructure.User.observees",
        "com.instructure.User.sectionNames",
        "com.instructure.RCS.app_host",
        "com.instructure.User.student_view",
        "com.instructure.RCS.service_jwt",
        "com.instructure.instui_nav",
        "com.instructure.Observee.sisIds",
        "Context.title",
        "com.instructure.Editor.contents",
        "com.instructure.Editor.selection",
        "com.instructure.PostMessageToken",
        "com.instructure.Assignment.lti.id",
        "com.instructure.Assignment.description",
        "com.instructure.Assignment.allowedFileExtensions",
        "com.instructure.OriginalityReport.id",
        "com.instructure.Submission.id",
        "com.instructure.File.id",
        "CourseOffering.sourcedId",
        "Context.id",
        "com.instructure.Context.globalId",
        "com.instructure.Context.uuid",
        "Context.sourcedId",
        "Context.id.history",
        "Activity.id.history",
        "Message.documentTarget",
        "Message.locale",
        "ToolConsumerInstance.guid",
        "Canvas.api.domain",
        "Canvas.api.collaborationMembers.url",
        "Canvas.api.baseUrl",
        "ToolProxyBinding.memberships.url",
        "Canvas.account.id",
        "Canvas.account.name",
        "Canvas.account.sisSourceId",
        "Canvas.account.horizonMode",
        "Canvas.rootAccount.id",
        "Canvas.rootAccount.sisSourceId",
        "com.instructure.Account.instructureIdentityOrganizationId",
        "Canvas.externalTool.global_id",
        "Canvas.externalTool.url",
        "com.instructure.brandConfigJSON.url",
        "com.instructure.brandConfigJSON",
        "com.instructure.brandConfigJS.url",
        "Canvas.css.common",
        "Canvas.shard.id",
        "Canvas.root_account.global_id",
        "Canvas.root_account.id",
        "vnd.Canvas.root_account.uuid",
        "Canvas.root_account.sisSourceId",
        "Canvas.course.id",
        "vnd.instructure.Course.uuid",
        "Canvas.course.name",
        "Canvas.course.sisSourceId",
        "com.instructure.Course.integrationId",
        "Canvas.course.startAt",
        "Canvas.course.endAt",
        "Canvas.course.workflowState",
        "Canvas.course.hideDistributionGraphs",
        "Canvas.course.gradePassbackSetting",
        "Canvas.course.horizonMode",
        "Canvas.term.startAt",
        "Canvas.term.endAt",
        "Canvas.term.name",
        "Canvas.term.id",
        "CourseSection.sourcedId",
        "Canvas.enrollment.enrollmentState",
        "com.instructure.Assignment.anonymous_grading",
        "com.instructure.Assignment.restrict_quantitative_data",
        "com.instructure.Course.gradingScheme",
        "com.Instructure.membership.roles",
        "Canvas.membership.roles",
        "Canvas.membership.concludedRoles",
        "Canvas.membership.permissions<>",
        "Canvas.course.previousContextIds",
        "Canvas.course.previousContextIds.recursive",
        "Canvas.course.previousCourseIds",
        "com.instructure.Course.rce_studio_embed_improvements",
        "Person.name.full",
        "Person.name.display",
        "Person.name.family",
        "Person.name.given",
        "com.instructure.Person.name_sortable",
        "Person.email.primary",
        "com.instructure.Person.pronouns",
        "vnd.Canvas.Person.email.sis",
        "Person.address.timezone",
        "User.image",
        "User.id",
        "Canvas.user.id",
        "vnd.instructure.User.uuid",
        "vnd.instructure.User.current_uuid",
        "com.instructure.User.instructureIdentityGlobalUserId",
        "com.instructure.User.instructureIdentityOrganizationUserId",
        "Canvas.user.prefersHighContrast",
        "Canvas.user.prefersDyslexicFont",
        "com.instructure.Course.groupIds",
        "Canvas.group.contextIds",
        "Membership.role",
        "Canvas.xuser.allRoles",
        "com.instructure.User.allRoles",
        "Canvas.user.globalId",
        "Canvas.user.isRootAccountAdmin",
        "Canvas.user.adminableAccounts",
        "User.username",
        "Canvas.user.loginId",
        "Canvas.user.sisSourceId",
        "Canvas.user.sisIntegrationId",
        "Person.sourcedId",
        "Canvas.logoutService.url",
        "Canvas.masqueradingUser.id",
        "Canvas.masqueradingUser.userId",
        "Canvas.xapi.url",
        "Caliper.url",
        "Canvas.course.sectionIds",
        "Canvas.course.sectionRestricted",
        "Canvas.course.sectionSisSourceIds",
        "com.instructure.contextLabel",
        "Canvas.module.id",
        "Canvas.moduleItem.id",
        "Canvas.assignment.id",
        "Canvas.assignment.new_quizzes_type",
        "Canvas.assignment.anonymous_participants",
        "Canvas.assignment.description",
        "CourseGroup.id",
        "com.instructure.Group.id",
        "com.instructure.Group.name",
        "com.instructure.Tag.id",
        "com.instructure.Tag.name",
        "Canvas.assignment.title",
        "Canvas.assignment.pointsPossible",
        "Canvas.assignment.hideInGradebook",
        "Canvas.assignment.omitFromFinalGrade",
        "Canvas.assignment.unlockAt",
        "Canvas.assignment.lockAt",
        "Canvas.assignment.dueAt",
        "Canvas.assignment.unlockAt.iso8601",
        "Canvas.assignment.lockAt.iso8601",
        "Canvas.assignment.dueAt.iso8601",
        "Canvas.assignment.earliestEnrollmentDueAt.iso8601",
        "Canvas.assignment.allDueAts.iso8601",
        "Canvas.assignment.published",
        "Canvas.assignment.lockdownEnabled",
        "Canvas.assignment.allowedAttempts",
        "Canvas.assignment.submission.studentAttempts",
        "LtiLink.custom.url",
        "ToolProxyBinding.custom.url",
        "ToolProxy.custom.url",
        "ToolConsumerProfile.url",
        "vnd.Canvas.OriginalityReport.url",
        "vnd.Canvas.submission.url",
        "vnd.Canvas.submission.history.url",
        "Canvas.file.media.id",
        "Canvas.file.media.type",
        "Canvas.file.media.duration",
        "Canvas.file.media.size",
        "Canvas.file.media.title",
        "Canvas.file.usageRights.name",
        "Canvas.file.usageRights.url",
        "Canvas.file.usageRights.copyrightText",
        "com.instructure.Course.accept_canvas_resource_types",
        "com.instructure.Course.canvas_resource_type",
        "com.instructure.Course.canvas_resource_id",
        "com.instructure.Course.allow_canvas_resource_selection",
        "com.instructure.Course.available_canvas_resources",
        "com.instructure.Account.usage_metrics_enabled",
        "com.instructure.user.lti_1_1_id.history",
        "LineItem.resultValue.max",
        "Canvas.account.decimal_separator",
        "Canvas.account.thousand_separator",
        "Canvas.course.aiQuizGeneration",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// `Lti::ToolConsumerProfile::DEFAULT_SERVICES` as `RestService` JSON.
fn default_tcp_services(tcp_url: &str, endpoint_slug: &str, ctx_segment: &str, ctx_id: i64) -> Vec<Value> {
    vec![
        rest_service(
            &tcp_url,
            "ToolProxy.collection",
            &format!("{endpoint_slug}api/lti/{ctx_segment}/{ctx_id}/tool_proxy"),
            &["application/vnd.ims.lti.v2.toolproxy+json"],
            &["POST"],
        ),
        rest_service(
            &tcp_url,
            "ToolProxy.item",
            &format!("{endpoint_slug}api/lti/tool_proxy/{{tool_proxy_guid}}"),
            &["application/vnd.ims.lti.v2.toolproxy+json"],
            &["GET"],
        ),
        rest_service(
            &tcp_url,
            "vnd.Canvas.authorization",
            &format!("{endpoint_slug}api/lti/{ctx_segment}/{ctx_id}/authorize"),
            &["application/json"],
            &["POST"],
        ),
        rest_service(
            &tcp_url,
            "ToolProxySettings",
            &format!("{endpoint_slug}api/lti/tool_settings/tool_proxy/{{tool_proxy_id}}"),
            &[
                "application/vnd.ims.lti.v2.toolsettings+json",
                "application/vnd.ims.lti.v2.toolsettings.simple+json",
            ],
            &["GET", "PUT"],
        ),
        rest_service(
            &tcp_url,
            "ToolProxyBindingSettings",
            &format!("{endpoint_slug}api/lti/tool_settings/bindings/{{binding_id}}"),
            &[
                "application/vnd.ims.lti.v2.toolsettings+json'",
                "application/vnd.ims.lti.v2.toolsettings.simple+json",
            ],
            &["GET", "PUT"],
        ),
        rest_service(
            &tcp_url,
            "LtiLinkSettings",
            &format!("{endpoint_slug}api/lti/tool_proxy/{{tool_proxy_guid}}/courses/{{course_id}}/resource_link_id/{{resource_link_id}}/tool_setting"),
            &[
                "application/vnd.ims.lti.v2.toolsettings+json",
                "application/vnd.ims.lti.v2.toolsettings.simple+json",
            ],
            &["GET", "PUT"],
        ),
    ]
}

fn rest_service(
    tcp_url: &str,
    id: &str,
    endpoint: &str,
    formats: &[&str],
    actions: &[&str],
) -> Value {
    // the ims-lti model's attribute order, not the assignment order
    json!({
        "endpoint": endpoint,
        "format": formats,
        "action": actions,
        "@id": format!("{tcp_url}#{id}"),
        "@type": "RestService",
    })
}

// ============================================================================
// `Lti::IMS::ToolProxyController#show` & `#re_reg`
// ============================================================================

pub async fn ims_tool_proxy_show(
    State(app): State<AppState>,
    Path(guid): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| ims_tool_proxy_show_action(call, guid)).await
}

async fn ims_tool_proxy_show_action(call: ServiceCall, guid: String) -> Outcome {
    let Some(tp) = db::find_tool_proxy_by_guid(&call.pool, &guid).await? else {
        return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
    };
    let Some(auth_hdr) = call.authorization.as_deref() else {
        return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
    };
    if verify_oauth_request(
        &call.method,
        &call.full_url,
        auth_hdr,
        call.content_type.as_deref(),
        &call.raw_body,
        &tp.shared_secret,
        call.now().timestamp(),
        true,
    )
    .is_err()
    {
        return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
    }
    let raw = parse_raw_data(&tp.raw_data)?;
    Ok(call.json_ct(
        StatusCode::OK,
        raw,
        "application/vnd.ims.lti.v2.toolproxy+json; charset=utf-8",
    ))
}

pub async fn ims_tool_proxy_re_reg(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| ims_tool_proxy_re_reg_action(call, account_id)).await
}

async fn ims_tool_proxy_re_reg_action(call: ServiceCall, raw_account_id: String) -> Outcome {
    let shard = call.default_shard().await?;
    let acc_id = match raw_account_id.as_str() {
        "self" => match call.domain_root_account_id {
            Some(id) => id,
            None => crate::site_admin::default_at(&call.app, call.clock.now_naive()).await?.id,
        },
        raw => call.local_id(raw, shard)?,
    };
    if db::find_account(&call.pool, acc_id)
        .await?
        .filter(|a| a.workflow_state != "deleted")
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }

    // Authenticate via Bearer OAuth2 or OAuth 1.0a; refuse unauthorized requests directly in Rust!
    let Some(auth_hdr) = call.authorization.as_deref() else {
        return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
    };
    if auth_hdr.starts_with("Bearer ") {
        match validate_lti2_bearer(&call, &["ToolProxy.collection", "ToolProxy.item"]).await? {
            Ok(a) if a.tool_proxy.is_some() => {
                // Valid authenticated re_reg payload processing uses IMS::LTI::Services::ToolProxyValidator
                return Err(Fallback("ims/tool_proxy authenticated re_reg"));
            }
            _ => {
                return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
            }
        }
    } else if auth_hdr.starts_with("OAuth ") || auth_hdr.starts_with("oauth ") {
        let Some(parsed) = crypto::parse_oauth_header(auth_hdr) else {
            return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
        };
        let Some(tp) = db::find_tool_proxy_by_guid(&call.pool, &parsed.consumer_key).await? else {
            return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
        };
        match verify_oauth_request(
            &call.method,
            &call.full_url,
            auth_hdr,
            call.content_type.as_deref(),
            &call.raw_body,
            &tp.shared_secret,
            call.now().timestamp(),
            true,
        ) {
            Ok(_) => return Err(Fallback("ims/tool_proxy authenticated re_reg")),
            Err(OAuthVerifyError::InvalidHeader)
            | Err(OAuthVerifyError::UnsupportedMethod)
            | Err(OAuthVerifyError::InvalidBodyHash)
            | Err(OAuthVerifyError::InvalidSignature)
            | Err(OAuthVerifyError::ExpiredTimestamp)
            | Err(OAuthVerifyError::DuplicateNonce) => {
                return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
            }
        }
    } else {
        return Ok(call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" })));
    }
}

// ============================================================================
// `Lti::ToolProxyController#{update, destroy}` (v1 API)
// ============================================================================

pub async fn account_tool_proxy_update(
    State(app): State<AppState>,
    Path((account_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        let state = e.call.params.get("workflow_state").unwrap_or("").to_string();
        tool_proxy_set_state(&e, ContextKind::Account(acc), tpid, &state).await
    })
    .await
}

pub async fn course_tool_proxy_update(
    State(app): State<AppState>,
    Path((course_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        let state = e.call.params.get("workflow_state").unwrap_or("").to_string();
        tool_proxy_set_state(&e, ContextKind::Course(c), tpid, &state).await
    })
    .await
}

pub async fn account_tool_proxy_destroy(
    State(app): State<AppState>,
    Path((account_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        tool_proxy_set_state(&e, ContextKind::Account(acc), tpid, "deleted").await
    })
    .await
}

pub async fn course_tool_proxy_destroy(
    State(app): State<AppState>,
    Path((course_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        tool_proxy_set_state(&e, ContextKind::Course(c), tpid, "deleted").await
    })
    .await
}

async fn tool_proxy_set_state(
    e: &Env<'_>,
    ctx: ContextKind,
    tpid: i64,
    workflow_state: &str,
) -> Outcome {
    let Some(tp) = db::find_tool_proxy_by_id(e.pool, tpid).await? else {
        return e.render(ApiError::NotFound);
    };
    if !e.grants_context(&ctx, "update").await? {
        return e.render(ApiError::Unauthorized);
    }
    // Plagiarism live-event subscriptions make external HTTP calls; fall back when present.
    let raw = parse_raw_data(&tp.raw_data)?;
    let is_plagiarism = raw
        .get("enabled_capability")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|v| v.as_str() == Some("Canvas.placements.similarityDetection"))
        });
    if tp.subscription_id.is_some() || (workflow_state == "active" && is_plagiarism) {
        return Err(Fallback("tool_proxy plagiarism subscription HTTP"));
    }
    // `Lti::NavigationCache#invalidate_cache_key` deletes a `Rails.cache` key:
    // a no-op under the test environment's `:null_store`.
    if !e.call.ctx.app.test_mode && db::tool_proxy_has_nav_placements(e.pool, tp.id).await? {
        return Err(Fallback("tool_proxy navigation cache invalidation"));
    }
    db::update_tool_proxy_workflow_state(e.pool, tp.id, workflow_state, e.call.ctx.clock.now_naive())
        .await?;
    Ok(e.call.json(json!({ "status": "success" })))
}

/// Check and store a nonce in Redis byte-compatibly with Rails' `Lti::Security.check_and_store_nonce`.
/// Uses Rails' `ActiveSupport::Cache::RedisCacheStore` key (`rails80:{cache_key}` on the default shard)
/// and Marshal 4.8 entry value so Rails and Rust share the exact same nonce store.
/// If Redis is unavailable or errors, fails closed via `Err(Fallback)` rather than accepting.
pub fn check_and_store_nonce_redis(
    cache_key: &str,
    timestamp: i64,
    nonce_age: i64,
    now_secs: i64,
) -> Result<bool, Fallback> {
    let allowed_future_skew = 60;
    if timestamp <= now_secs - nonce_age || timestamp > now_secs + allowed_future_skew {
        return Ok(false);
    }
    let mut r = RedisClient::connect().ok_or(Fallback("redis unavailable for lti nonce"))?;
    let key = format!("rails80:{cache_key}");
    let ttl = (nonce_age + allowed_future_skew).max(1);
    let val = crypto::encode_rails_cache_ok_entry((now_secs + ttl) as f64);
    r.set_nx_ex(&key, &val, ttl)
        .ok_or(Fallback("redis error storing lti nonce"))
}

/// `PUT /api/v1/accounts/:account_id/tool_proxies/:tool_proxy_id/update`
/// (`lti/tool_proxy#accept_update`).
pub async fn account_tool_proxy_accept_update(
    State(app): State<AppState>,
    Path((account_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let snap = parts_snapshot(&req);
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        accept_update(&e, &snap, ContextKind::Account(acc), tpid).await
    })
    .await
}

/// `PUT /api/v1/courses/:course_id/tool_proxies/:tool_proxy_id/update`
pub async fn course_tool_proxy_accept_update(
    State(app): State<AppState>,
    Path((course_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let snap = parts_snapshot(&req);
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        accept_update(&e, &snap, ContextKind::Course(c), tpid).await
    })
    .await
}

/// The request line and headers, for the ErrorReport a raise writes.
pub(crate) fn parts_snapshot(req: &Request) -> Parts {
    let mut b = Request::builder().method(req.method().clone()).uri(req.uri().clone()).version(req.version());
    if let Some(h) = b.headers_mut() {
        *h = req.headers().clone();
    }
    let (mut parts, ()) = b.body(()).expect("request parts").into_parts();
    if let Some(ci) = req.extensions().get::<axum::extract::ConnectInfo<std::net::SocketAddr>>() {
        parts.extensions.insert(*ci);
    }
    parts
}

async fn accept_update(e: &Env<'_>, parts: &Parts, ctx: ContextKind, tpid: i64) -> Outcome {
    let Some(tp) = db::find_tool_proxy_by_id(e.pool, tpid).await? else {
        return e.render(ApiError::NotFound);
    };
    if !e.grants_context(&ctx, "update").await? {
        return e.render(ApiError::Unauthorized);
    }
    let raw = |status: StatusCode, body: &'static str| {
        let mut res = (status, body).into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
        res
    };
    // `@tool_proxy.update?`
    let payload = match tp.update_payload.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => return Ok(raw(StatusCode::FAILED_DEPENDENCY, r#"{"status": "Failed"}"#)),
        Some(text) => crate::api::raised::yaml(text)?,
    };
    if payload.as_hash().is_none_or(|h| h.is_empty()) {
        return Ok(raw(StatusCode::FAILED_DEPENDENCY, r#"{"status": "Failed"}"#));
    }
    // `update_payload[:payload]`: a symbol key on a plain Hash
    let json = match &payload {
        yaml::Value::Hash(h) => h.iter().find_map(|(key, val)| matches!(key, yaml::Value::Symbol(s) if s == "payload").then_some(val)),
        _ => None,
    };
    let Some(json) = json else {
        return Err(Fallback("accept_update payload key"));
    };
    // `ToolProxy.new.from_json(json)`, then `tp.tool_proxy_guid = guid`
    if !matches!(json, yaml::Value::Hash(_) | yaml::Value::HashWithIndifferentAccess(_)) {
        return Err(Fallback("accept_update non-hash payload"));
    }
    let mut model = ims_model::Obj::from_json(&ims_model::TOOL_PROXY, &ims_model::json_roundtrip(json)?)?;
    model.set_raw("tool_proxy_guid", yaml::Value::Str(tp.guid.clone()));
    // a payload without a `tool_consumer_profile` URL reaches
    // `URI.parse(nil)` in `ToolConsumerProfileCreator.new`, before any write
    let tcp_url = match model.raw("tool_consumer_profile") {
        None => {
            // `Canvas::Errors` appends the cause
            return tool_proxy_raise(
                e,
                parts,
                &ctx,
                "accept_update",
                "URI::InvalidURIError",
                "bad URI (is not URI?): nil caused by undefined method 'to_str' for nil",
            )
            .await;
        }
        Some(yaml::Value::Str(s)) if uri_parses(s) => s.clone(),
        Some(_) => return Err(Fallback("accept_update tool_consumer_profile URI.parse shape")),
    };
    let sym = |name: &str| match &payload {
        yaml::Value::Hash(h) => h.iter().find_map(|(k, v)| matches!(k, yaml::Value::Symbol(s) if s == name).then_some(v)),
        _ => None,
    };
    let test_mode = e.call.ctx.app.test_mode;
    // `CanvasHttp.put(ack_url)` must not raise before it sends
    let ack_url = match sym("acknowledgement_url") {
        Some(yaml::Value::Str(s)) if !s.trim().is_empty() => s.trim().to_string(),
        _ => return Err(Fallback("accept_update acknowledgement_url shape")),
    };
    if !canvas_http::plain_absolute_url(&ack_url) || canvas_http::circuit_tripped(&ack_url, test_mode) {
        return Err(Fallback("accept_update acknowledgement_url URI.parse shape or tripped breaker"));
    }

    // `Lti::ToolConsumerProfileCreator#create` + `Lti::ToolProxyValidator#validate!`
    let mut capabilities = default_tcp_capabilities();
    if e.account_flag(ctx.root_account_id(), "lti2_rereg").await? {
        capabilities.push("ToolProxyUpdateRequest".into());
    }
    let services: Vec<(String, Vec<String>)> = default_tcp_services(&tcp_url, "", "accounts", 0)
        .iter()
        .map(|s| {
            let id = s["@id"].as_str().unwrap_or_default();
            let id = id.rsplit('#').next().unwrap_or_default().trim().to_string();
            let actions = s["action"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            (id, actions)
        })
        .collect();
    if ims_model::invalid_tool_proxy(&model, &capabilities, &services)? && !ims_model::deprecated_split_secret(&model)? {
        return Err(Fallback("accept_update Lti::Errors::InvalidToolProxyError"));
    }

    let update = tool_proxy_update_plan(e, &model, &tp, &ctx, sym("tc_half_shared_secret")).await?;
    // `create_or_update_tool_settings`
    let custom = model.raw("custom").filter(|c| ims_model::present(Some(c)));
    let setting = match custom {
        None => None,
        Some(custom) => {
            let found = tpu::first_tool_setting(e.pool, tp.id).await?;
            let merged = merged_custom(found.as_ref().and_then(|f| f.1.as_deref()), custom)?;
            Some((found, merged))
        }
    };

    let mut tx = tpu::ToolProxyUpdateTx::begin(e.pool).await?;
    tx.apply(&update).await?;
    if let Some((found, merged)) = &setting {
        if tx.first_tool_setting(tp.id).await? != *found {
            return Err(Fallback("accept_update tool setting changed mid-request"));
        }
        match (found, merged) {
            (None, Some(text)) => tx.create_tool_setting(tp.id, text, update.now).await?,
            (Some((id, _)), Some(text)) => tx.update_tool_setting_custom(*id, text, update.now).await?,
            _ => {}
        }
    }
    match canvas_http::request("PUT", &ack_url, 3, test_mode).await {
        Ok(res) if res.status == 200 => {
            tx.commit().await?;
            Ok(raw(StatusCode::OK, r#"{"status": "Success"}"#))
        }
        Ok(_) => {
            tx.rollback().await?;
            Ok(raw(StatusCode::FAILED_DEPENDENCY, r#"{"status": "Failed"}"#))
        }
        Err(err) => {
            tx.rollback().await?;
            let host = canvas_http::host(&ack_url).unwrap_or_default();
            let (class, message) = ruby_http_error(&err, &host, &ack_url);
            tool_proxy_raise(e, parts, &ctx, "accept_update", class, &message).await
        }
    }
}

/// Whether `URI.parse` takes `url` (RFC 3986 characters, valid escapes, one fragment).
fn uri_parses(url: &str) -> bool {
    let b = url.as_bytes();
    b.iter().all(|c| c.is_ascii_alphanumeric() || b"-._~:/?#@!$&'()*+,;=%".contains(c))
        && b.iter().filter(|c| **c == b'#').count() <= 1
        && b.iter().enumerate().all(|(i, c)| *c != b'%' || (b.len() > i + 2 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit()))
}

/// A `varchar(255)` value `save!` accepts: present (when required) and short enough.
fn column(v: Option<&str>, required: bool) -> Result<Option<String>, Fallback> {
    match v {
        Some(s) if s.chars().count() > 255 => Err(Fallback("accept_update value over 255 characters")),
        Some(s) if required && s.trim().is_empty() => Err(Fallback("accept_update blank required value")),
        None if required => Err(Fallback("accept_update missing required value")),
        _ => Ok(v.map(str::to_string)),
    }
}

/// `ToolSetting#custom.merge(tp.custom)` as YAML; `None` when unchanged.
fn merged_custom(existing: Option<&str>, custom: &yaml::Value) -> Result<Option<String>, Fallback> {
    let yaml::Value::Hash(add) = custom else {
        return Err(Fallback("accept_update custom not a Hash"));
    };
    let old = match existing.map(yaml::decode) {
        None => yaml::Value::Hash(Vec::new()),
        Some(Ok(yaml::Value::Nil)) => yaml::Value::Hash(Vec::new()),
        Some(Ok(v @ yaml::Value::Hash(_))) => v,
        Some(_) => return Err(Fallback("accept_update tool setting custom shape")),
    };
    let yaml::Value::Hash(mut merged) = old.clone() else { unreachable!() };
    for (k, v) in add {
        match merged.iter_mut().find(|(mk, _)| mk == k) {
            Some(slot) => slot.1 = v.clone(),
            None => merged.push((k.clone(), v.clone())),
        }
    }
    let merged = yaml::Value::Hash(merged);
    Ok((existing.is_none() || merged != old).then(|| yaml::encode(&merged)))
}

/// `create_product_family`, `create_tool_proxy` and `process_resources` as
/// the rows they write, checked against every validation that would raise.
async fn tool_proxy_update_plan(
    e: &Env<'_>,
    model: &ims_model::Obj,
    tp: &ToolProxyRow,
    ctx: &ContextKind,
    tc_half: Option<&yaml::Value>,
) -> Result<tpu::ToolProxyUpdate, Fallback> {
    use ims_model::present;
    use yaml::Value as Y;
    let profile = model.need("tool_profile")?;
    let info = profile.need("product_instance")?.need("product_info")?;
    let pf = info.need("product_family")?;
    let vendor = pf.need("vendor")?;
    let vendor_code = column(vendor.string("code")?, true)?.unwrap_or_default();
    let product_code = column(pf.string("code")?, true)?.unwrap_or_default();
    // `developer_key_mismatch?` with no developer key
    if tpu::vendor_has_developer_keys(e.pool, &vendor_code).await? {
        return Err(Fallback("accept_update Developer key mismatch"));
    }
    let existing_family = tpu::find_product_family(e.pool, &vendor_code, &product_code).await?;
    let family = tpu::FamilySpec {
        vendor_name: column(vendor.localized("vendor_name")?, existing_family.is_none())?,
        vendor_description: vendor.localized("description")?.map(str::to_string),
        website: column(vendor.string("website")?, false)?,
        vendor_email: match vendor.one("contact")? {
            Some(c) => column(c.string("email")?, false)?,
            None => None,
        },
        vendor_code,
        product_code,
        root_account_id: ctx.root_account_id(),
    };

    // `create_secret`
    let contract = model.need("security_contract")?;
    let enabled = model.splat("enabled_capability")?;
    let split = enabled.iter().any(|c| matches!(c, Y::Str(s) if s == "OAuth.splitSecret" || s == "Security.splitSecret"));
    let tp_half = contract.raw("tp_half_shared_secret");
    let shared_secret = if split && present(tp_half) {
        let Some(Y::Str(half)) = tp_half else {
            return Err(Fallback("accept_update tp_half_shared_secret not a String"));
        };
        let tc = match tc_half {
            None | Some(Y::Nil | Y::Bool(false)) => crypto::random_hex(64),
            Some(Y::Str(s)) => s.clone(),
            Some(_) => return Err(Fallback("accept_update tc_half_shared_secret not a String")),
        };
        format!("{tc}{half}")
    } else {
        match contract.raw("shared_secret") {
            Some(Y::Str(s)) if present(Some(&Y::Str(s.clone()))) => s.clone(),
            _ => return Err(Fallback("accept_update shared_secret presence")),
        }
    };

    if !tp.guid.is_empty() && tpu::guid_taken(e.pool, &tp.guid, tp.id).await? {
        return Err(Fallback("accept_update guid uniqueness"));
    }
    let raw_data = model.as_json();
    // `after_save :manage_subscription`
    let plagiarism = match raw_data.get("enabled_capability") {
        Some(Y::Array(a)) => a.iter().any(|v| matches!(v, Y::Str(s) if s == "Canvas.placements.similarityDetection")),
        Some(Y::Str(s)) => s.contains("Canvas.placements.similarityDetection"),
        None | Some(Y::Nil) => false,
        Some(_) => return Err(Fallback("accept_update enabled_capability include? shape")),
    };
    let subscribed = tp.subscription_id.as_deref().is_some_and(|s| !s.trim().is_empty());
    if (!subscribed && tp.workflow_state == "active" && plagiarism) || (subscribed && tp.workflow_state != "active") {
        return Err(Fallback("tool_proxy plagiarism subscription HTTP"));
    }
    let proxy = tpu::ProxySpec {
        id: tp.id,
        shared_secret,
        product_version: column(info.string("product_version")?, true)?.unwrap_or_default(),
        lti_version: column(profile.string("lti_version")?, true)?.unwrap_or_default(),
        name: column(info.localized("product_name")?, false)?,
        description: info.localized("description")?.map(str::to_string),
        raw_data: yaml::encode(&raw_data),
    };

    // `process_resources`: the profile's handlers, then the default one
    // carrying `tool_profile.messages`
    let mut handlers: Vec<ims_model::Obj> = profile.many("resource_handler").into_iter().cloned().collect();
    let messages = profile.many("message");
    if !messages.is_empty() {
        let name = match info.get("product_name") {
            Some(v) => ims_model::support_json(&ims_model::val_json(v))?,
            None => Y::Nil,
        };
        let json = Y::Hash(vec![
            (Y::Str("resource_type".into()), Y::Hash(vec![(Y::Str("code".into()), Y::Str("instructure.com:default".into()))])),
            (Y::Str("resource_name".into()), name),
        ]);
        let mut r = ims_model::Obj::from_json(&ims_model::RESOURCE_HANDLER, &json)?;
        r.set("message", ims_model::Val::Many(messages.into_iter().cloned().collect()));
        handlers.push(r);
    }
    let base = ims_model::base_message_url(profile)?;
    let encode_opt = |v: Option<Y>| v.filter(|v| !matches!(v, Y::Nil)).map(|v| yaml::encode(&v));
    let mut resources = Vec::new();
    for rh in &handlers {
        let mut msgs = Vec::new();
        for mh in rh.many("message") {
            let path = match mh.raw("path") {
                None => String::new(),
                Some(Y::Str(s)) => s.clone(),
                Some(_) => return Err(Fallback("accept_update message path not a String")),
            };
            let lookup = |c: &Y| match c {
                Y::Str(s) => match s.as_str() {
                    "Canvas.placements.accountNavigation" => Some("account_navigation"),
                    "Canvas.placements.assignmentEdit" => Some("assignment_edit"),
                    "Canvas.placements.assignmentSelection" => Some("assignment_selection"),
                    "Canvas.placements.assignmentView" => Some("assignment_view"),
                    "Canvas.placements.courseNavigation" => Some("course_navigation"),
                    "Canvas.placements.linkSelection" => Some("link_selection"),
                    "Canvas.placements.postGrades" => Some("post_grades"),
                    "Canvas.placements.similarityDetection" => Some("similarity_detection"),
                    _ => None,
                },
                _ => None,
            };
            const LEGACY: [&str; 2] = ["assignment_selection", "link_selection"];
            let placements = if mh.splat("enabled_capability")?.iter().any(|c| lookup(c).is_some()) {
                let Some(Y::Array(caps)) = mh.raw("enabled_capability") else {
                    return Err(Fallback("accept_update enabled_capability.map on a String"));
                };
                let mut create: Vec<String> = Vec::new();
                for p in caps.iter().filter_map(lookup) {
                    if !create.iter().any(|c| c == p) {
                        create.push(p.to_string());
                    }
                }
                let keep = LEGACY.iter().filter(|l| create.iter().any(|c| c == *l)).map(|l| l.to_string()).collect();
                tpu::PlacementSpec { keep, create }
            } else {
                let legacy: Vec<String> = LEGACY.iter().map(|l| l.to_string()).collect();
                tpu::PlacementSpec { keep: legacy.clone(), create: legacy }
            };
            msgs.push(tpu::MessageSpec {
                message_type: column(mh.string("message_type")?, true)?.unwrap_or_default(),
                launch_path: column(Some(format!("{base}{path}").as_str()), true)?.unwrap_or_default(),
                capabilities: encode_opt(mh.raw("enabled_capability").map(ims_model::support_json).transpose()?),
                parameters: encode_opt(mh.get("parameter").map(|v| ims_model::support_json(&ims_model::val_json(v))).transpose()?),
                placements,
            });
        }
        resources.push(tpu::ResourceSpec {
            code: column(rh.need("resource_type")?.string("code")?, true)?.unwrap_or_default(),
            name: column(rh.localized("resource_name")?, true)?.unwrap_or_default(),
            description: rh.localized("description")?.map(str::to_string),
            icon_info: encode_opt(rh.get("icon_info").map(ims_model::val_json)),
            messages: msgs,
        });
    }
    Ok(tpu::ToolProxyUpdate {
        family,
        proxy,
        resources,
        context_id: ctx.id(),
        context_type: ctx.db_type(),
        now: e.call.ctx.clock.now_naive(),
    })
}

/// An exception raised in a `lti/tool_proxy` action: Rails' ErrorReport
/// row and the API 500.
async fn tool_proxy_raise(e: &Env<'_>, parts: &Parts, ctx: &ContextKind, action: &str, class: &str, message: &str) -> Outcome {
    // `request.path_parameters`, the path's raw segments
    let segs: Vec<&str> = parts.uri.path().split('/').collect();
    let (ctx_key, ctx_type, ctx_id) = match ctx {
        ContextKind::Course(c) => ("course_id", "Course", c.id),
        _ => ("account_id", "Account", ctx.id()),
    };
    let path_params = [
        ("format", "json"),
        ("controller", "lti/tool_proxy"),
        ("action", action),
        (ctx_key, segs.get(4).copied().unwrap_or_default()),
        ("tool_proxy_id", segs.get(6).copied().unwrap_or_default()),
    ];
    let meta_headers = format!("o=lti/tool_proxy;n={action};t={ctx_type};i={ctx_id};");
    let request_parameters = api::error_report::inspect_form(&[]);
    let raised = api::error_report::Raised {
        class,
        message,
        response_code: 500,
        meta_headers: &meta_headers,
        path_parameters: &path_params,
        request_parameters: &request_parameters,
        json: true,
    };
    let id = api::error_report::log(&e.call.ctx, parts, &raised, &api::error_report::request_context_id()).await?;
    Ok(e.call.enc.render(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }], "error_report_id": id }),
    ))
}

/// `DELETE /api/v1/accounts/:account_id/tool_proxies/:tool_proxy_id/update`
/// (`lti/tool_proxy#dismiss_update`).
pub async fn account_tool_proxy_dismiss_update(
    State(app): State<AppState>,
    Path((account_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let snap = parts_snapshot(&req);
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        dismiss_update(&e, &snap, ContextKind::Account(acc), tpid).await
    })
    .await
}

/// `DELETE /api/v1/courses/:course_id/tool_proxies/:tool_proxy_id/update`
pub async fn course_tool_proxy_dismiss_update(
    State(app): State<AppState>,
    Path((course_id, tool_proxy_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let snap = parts_snapshot(&req);
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let tpid = e.local_id(path_id(&tool_proxy_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        dismiss_update(&e, &snap, ContextKind::Course(c), tpid).await
    })
    .await
}

/// Rails clears `update_payload`, saves, then `CanvasHttp.delete`s the
/// acknowledgement URL and renders success whatever the tool answers. A
/// raise in the call comes after the save, so Rust saves too, makes the
/// same call, and writes the ErrorReport Rails writes for that raise.
async fn dismiss_update(e: &Env<'_>, parts: &Parts, ctx: ContextKind, tpid: i64) -> Outcome {
    let Some(tp) = db::find_tool_proxy_by_id(e.pool, tpid).await? else {
        return e.render(ApiError::NotFound);
    };
    if !e.grants_context(&ctx, "update").await? {
        return e.render(ApiError::Unauthorized);
    }
    let test_mode = e.call.ctx.app.test_mode;
    // `@tool_proxy.update_payload[:acknowledgement_url]`
    let payload = match tp.update_payload.as_deref() {
        None => return tool_proxy_raise(e, parts, &ctx, "dismiss_update", "NoMethodError", "undefined method '[]' for nil").await,
        Some(text) if text.starts_with("---") => crate::api::raised::yaml(text)?,
        Some(_) => return Err(Fallback("dismiss_update non-YAML update_payload")),
    };
    // a plain Hash answers the symbol key, an indifferent one the string key
    let ack_url = match &payload {
        yaml::Value::Hash(h) => h.iter().find_map(|(k, v)| matches!(k, yaml::Value::Symbol(s) if s == "acknowledgement_url").then_some(v)),
        yaml::Value::HashWithIndifferentAccess(h) => {
            h.iter().find_map(|(k, v)| matches!(k, yaml::Value::Str(s) if s == "acknowledgement_url").then_some(v))
        }
        _ => return Err(Fallback("dismiss_update non-hash update_payload")),
    };
    // `CanvasHttp.validate_url`: `value&.strip`, blank raises ArgumentError
    let url = match ack_url {
        None | Some(yaml::Value::Nil) => None,
        Some(yaml::Value::Str(s)) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Some(_) => return Err(Fallback("dismiss_update non-string acknowledgement_url")),
    };
    if let Some(url) = &url {
        if !canvas_http::plain_absolute_url(url) {
            return Err(Fallback("dismiss_update acknowledgement_url URI.parse shape"));
        }
        // a tripped breaker is rescued as an expected error, not a 500
        if canvas_http::circuit_tripped(url, test_mode) {
            return Err(Fallback("dismiss_update circuit breaker tripped"));
        }
    }
    // Lti::ToolProxy#manage_subscription runs after the save
    let raw = parse_raw_data(&tp.raw_data)?;
    let is_plagiarism = raw
        .get("enabled_capability")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("Canvas.placements.similarityDetection")));
    if (tp.subscription_id.is_none() && tp.workflow_state == "active" && is_plagiarism)
        || (tp.subscription_id.is_some() && tp.workflow_state != "active")
    {
        return Err(Fallback("tool_proxy plagiarism subscription HTTP"));
    }
    db::clear_tool_proxy_update_payload(e.pool, tp.id, e.call.ctx.clock.now_naive()).await?;
    let Some(url) = url else {
        return tool_proxy_raise(e, parts, &ctx, "dismiss_update", "ArgumentError", "ArgumentError").await;
    };
    match canvas_http::request("DELETE", &url, 3, test_mode).await {
        Ok(_) => Ok(e.call.json(json!({ "status": "success" }))),
        Err(err) => {
            let host = canvas_http::host(&url).unwrap_or_default();
            let (class, message) = ruby_http_error(&err, &host, &url);
            tool_proxy_raise(e, parts, &ctx, "dismiss_update", class, &message).await
        }
    }
}

/// The exception class and message `CanvasHttp.request` raises for `err`.
fn ruby_http_error(err: &canvas_http::HttpError, host: &str, url: &str) -> (&'static str, String) {
    use canvas_http::HttpError as H;
    let port = if url.starts_with("https://") { 443 } else { 80 };
    let port = url
        .split_once("://")
        .and_then(|(_, r)| r.split(['/', '?', '#']).next())
        .and_then(|a| a.rsplit_once(':'))
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(port);
    match err {
        H::Url => ("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")),
        H::Unresolvable => ("CanvasHttp::UnresolvableUriError", format!("{host} cannot be resolved to any address")),
        H::Insecure => ("CanvasHttp::InsecureUriError", "CanvasHttp::InsecureUriError".into()),
        H::CircuitOpen => ("CanvasHttp::CircuitBreakerError", "CanvasHttp::CircuitBreakerError".into()),
        H::TooManyRedirects => ("CanvasHttp::TooManyRedirectsError", "CanvasHttp::TooManyRedirectsError".into()),
        H::OpenTimeout => ("Net::OpenTimeout", format!("Failed to open TCP connection to {host}:{port} (execution expired)")),
        H::ReadTimeout => ("Net::ReadTimeout", "Net::ReadTimeout with #<TCPSocket:(closed)>".into()),
        H::Io(m) if m.contains("Connection refused") => (
            "Errno::ECONNREFUSED",
            format!("Failed to open TCP connection to {host}:{port} (Connection refused - connect(2) for \"{host}\" port {port})"),
        ),
        H::Io(m) if m.contains("Connection reset") => ("Errno::ECONNRESET", "Connection reset by peer".into()),
        H::Io(m) => ("SystemCallError", m.clone()),
    }
}
