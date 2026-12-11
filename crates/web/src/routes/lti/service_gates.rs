//! The `before_action` chains of LTI 1.1/2.0 service and message routes
//! whose actions stay in Rails: the context, `require_user`, the bearer
//! token, and the read check. A request that passes them goes to Rails.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::ims_services::{ServiceCall, serve_lti2_api, serve_lti_service};
use super::{ContextKind, Env, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;

fn param(p: &[(String, String)], key: &str) -> Option<String> {
    p.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// `Lti::MessageController`: `require_context` (a course or an account),
/// then `require_user`; the launch or registration page is Rails'.
pub async fn message(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let course = param(&p, "course_id");
    let account = param(&p, "account_id");
    let post = req.method() == axum::http::Method::POST;
    let run = move |call: Call| async move {
        let e = Env::new(&call).await?;
        let at = if let Some(raw) = course {
            let cid = e.local_id(path_id(&raw)?)?;
            match canvas_db::lti_rows::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted") {
                Some(c) => ErrorAt::new("Course", c.id, None),
                None => return Err(Fallback::not_found_at(ErrorAt::default())),
            }
        } else {
            match e.find_account(path_id(&account.unwrap_or_default())?).await? {
                Some(a) => ErrorAt::new("Account", a.id, None),
                None => return Err(Fallback::not_found_at(ErrorAt::default())),
            }
        };
        if call.ctx.login.is_none() {
            return Err(Fallback::unauthorized_at(at));
        }
        Err(Fallback("lti message launch or registration"))
    };
    if post {
        // `registration` skips `verify_authenticity_token`
        return api::serve_json_no_csrf(app, req, run).await;
    }
    api::serve(app, req, run).await
}

/// `Lti::MembershipServiceController`: the course or group, then a
/// signed-in user needs `:read`; without one the root account must allow
/// tool access (else `head :unauthorized`) and the OAuth check is Rails'.
pub async fn membership_service(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let course = param(&p, "course_id");
    let group = param(&p, "group_id");
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let (ctx, root) = if let Some(raw) = course {
            let cid = e.local_id(path_id(&raw)?)?;
            let Some(c) = canvas_db::lti_rows::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted") else {
                return e.render(ApiError::NotFound);
            };
            let root = c.root_account_id;
            (Ok(ContextKind::Course(c)), root)
        } else {
            let gid = e.local_id(path_id(&group.unwrap_or_default())?)?;
            let Some(g) = canvas_db::lti_rows::find_group(e.pool, gid).await?.filter(|g| g.workflow_state != "deleted") else {
                return e.render(ApiError::NotFound);
            };
            let root = g.root_account_id;
            (Err(g), root)
        };
        if e.user_id().is_some() {
            let ok = match &ctx {
                Ok(c) => e.grants_context(c, "read").await?,
                Err(g) => e.grants_group(g).await?,
            };
            if !ok {
                return e.render(ApiError::Unauthorized);
            }
            return Err(Fallback("lti membership service page"));
        }
        if !e.account_flag(root, "membership_service_for_lti_tools").await? {
            return Ok(head_unauthorized());
        }
        Err(Fallback("lti membership service OAuth signature"))
    })
    .await
}

fn head_unauthorized() -> Response {
    let mut res = StatusCode::UNAUTHORIZED.into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    res
}

/// `authorized_lti2_tool`: without a valid LTI 2 access token,
/// `render_unauthorized_action` (no user is loaded).
fn lti2_token(call: &ServiceCall) -> Option<Response> {
    let Some(jwt) = call.bearer_token() else {
        return Some(call.error(ApiError::Unauthenticated));
    };
    match super::crypto::validate_lti2_access_token(jwt, &call.host, call.now()) {
        Ok(_) => None,
        Err(_) => Some(call.error(ApiError::Unauthenticated)),
    }
}

/// `Lti::SubscriptionsApiController` and `Lti::SubmissionsApiController`:
/// the token; the tool's service checks and the action are Rails'.
pub async fn lti2_service(State(app): State<AppState>, req: Request) -> Response {
    serve_lti2_api(app, req, move |call| async move {
        if let Some(res) = lti2_token(&call) {
            return Ok(res);
        }
        Err(Fallback("lti2 subscriptions or submissions service"))
    })
    .await
}

/// `Lti::SubmissionsApiController#attachment`: `around_action
/// :activate_tool_shard` answers a missing or invalid token first.
pub async fn lti2_attachment(State(app): State<AppState>, req: Request) -> Response {
    serve_lti_service(app, req, move |call| async move {
        // `render_unauthorized` for a missing or unreadable token
        if lti2_token(&call).is_some() {
            return Ok(call.json(StatusCode::UNAUTHORIZED, serde_json::json!({"error": "unauthorized"})));
        }
        Err(Fallback("lti2 submission attachment"))
    })
    .await
}

/// `Lti::IMS::AuthorizationController` and `Lti::IMS::ToolProxyController`
/// in a course: `require_context` only (no user is loaded); the JWT or
/// OAuth checks are Rails'.
pub async fn course_service(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    serve_lti_service(app, req, move |call| async move {
        let shard = call.default_shard().await?;
        let cid = call.local_id(&raw, shard)?;
        if canvas_db::lti_rows::find_course(&call.pool, cid).await?.filter(|c| c.workflow_state != "deleted").is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        Err(Fallback("lti2 authorization or tool proxy in a course"))
    })
    .await
}

const LTI_PUBLIC_SCOPES: &[&str] = &[
    "https://purl.imsglobal.org/spec/lti-reg/scope/registration.readonly",
    "https://purl.imsglobal.org/spec/lti-reg/scope/registration",
    "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem",
    "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly",
    "https://purl.imsglobal.org/spec/lti-ags/scope/result.readonly",
    "https://purl.imsglobal.org/spec/lti-ags/scope/score",
    "https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly",
    "https://purl.imsglobal.org/spec/lti/scope/noticehandlers",
    "https://purl.imsglobal.org/spec/lti/scope/asset.readonly",
    "https://purl.imsglobal.org/spec/lti/scope/report",
    "https://purl.imsglobal.org/spec/lti/scope/eula/deployment",
    "https://purl.imsglobal.org/spec/lti/scope/eula/user",
    "https://canvas.instructure.com/lti/public_jwk/scope/update",
    "https://canvas.instructure.com/lti/account_lookup/scope/show",
    "https://canvas.instructure.com/lti-ags/progress/scope/show",
    "https://canvas.instructure.com/lti/page_content/show",
];

/// `Lti::TokenController#advantage_access_token` and `#lti_2_token`.
pub async fn token(State(app): State<AppState>, req: Request) -> Response {
    let is_lti2 = req.uri().path().contains("lti_2_token");
    api::serve(app, req, move |call| token_action(call, is_lti2)).await
}

async fn token_action(call: Call, is_lti2: bool) -> Result<Response, Fallback> {
    use canvas_core::id::IDS_PER_SHARD;
    use canvas_db::lti_rows as db;
    use serde_json::{Map, Value, json};

    if let Some(res) = super::gates::require_login(&call) {
        return Ok(res);
    }
    if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "update").await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let local = |raw: &str| -> Result<Option<i64>, Fallback> {
        let Some(gid) = canvas_core::id::GlobalId::parse(raw) else { return Ok(None) };
        if gid.shard() != 0 && gid.shard() != shard {
            return Err(Fallback("cross-shard lti id"));
        }
        Ok(Some(gid.local()))
    };
    let param_missing = |name: &str| {
        call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": format!("{name} is missing") }] }),
        )
    };

    if is_lti2 {
        let guid = if let Some(raw) = call.params.get("basic_launch_lti2_id") {
            if raw.is_empty() {
                return Ok(param_missing("basic_launch_lti2_id"));
            }
            let Some(id) = local(raw)? else { return Ok(call.error(ApiError::NotFound)) };
            match db::tool_proxy_guid_by_message_handler(pool, id).await? {
                None => return Ok(call.error(ApiError::NotFound)),
                Some(g) => g,
            }
        } else {
            let Some(raw) = call.params.get("tool_proxy_id").filter(|s| !s.is_empty()) else {
                return Ok(param_missing("tool_proxy_id"));
            };
            let Some(id) = local(raw)? else { return Ok(call.error(ApiError::NotFound)) };
            match db::tool_proxy_guid_by_id(pool, id).await? {
                None => return Ok(call.error(ApiError::NotFound)),
                Some(g) => Some(g),
            }
        };
        let Some(guid) = guid else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "status": "bad_request",
                    "errors": [{ "message": "Unable to find tool for given parameters" }]
                }),
            ));
        };
        let key = crate::security_yml::jwt_encryption_key()?;
        let now_s = call.ctx.clock.now().timestamp();
        let host = call.origin.split_once("://").map_or("", |(_, h)| h).split(':').next().unwrap_or("");
        let mut body = Map::new();
        body.insert("iss".into(), json!("Canvas"));
        body.insert("sub".into(), json!(guid));
        body.insert("exp".into(), json!(now_s + 3600));
        body.insert("aud".into(), json!(host));
        body.insert("iat".into(), json!(now_s));
        body.insert("nbf".into(), json!(now_s - 30));
        body.insert("jti".into(), json!(super::crypto::random_uuid_v4()));
        body.insert("shard_id".into(), if shard == 0 { json!("default") } else { json!(shard) });
        let tok = super::crypto::sign_jwt_hs256(&Value::Object(body), key);
        let mut res = (StatusCode::OK, tok).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        return Ok(res);
    }

    // advantage_access_token
    let dk = if let Some(raw) = call.params.get("client_id") {
        if raw.is_empty() {
            return Ok(param_missing("client_id"));
        }
        let Some(id) = local(raw)? else { return Ok(call.error(ApiError::NotFound)) };
        let Some(k) = canvas_db::dev_keys_store::find(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        Some(k)
    } else {
        let Some(raw) = call.params.get("tool_id").filter(|s| !s.is_empty()) else {
            return Ok(param_missing("tool_id"));
        };
        let Some(id) = local(raw)? else { return Ok(call.error(ApiError::NotFound)) };
        let Some(tool) = db::find_external_tool(pool, id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        match tool.developer_key_id {
            Some(dk_id) => canvas_db::dev_keys_store::find(pool, dk_id).await?,
            None => None,
        }
    };
    let Some(dk) = dk.filter(|k| k.is_lti_key) else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({
                "status": "bad_request",
                "errors": [{ "message": "Tool/Developer Key must be for LTI 1.3 tool" }]
            }),
        ));
    };
    let iss = crate::security_yml::lti_iss().ok_or(Fallback("advantage_token no lti_iss"))?;
    let now_s = call.ctx.clock.now().timestamp();
    let scopes = LTI_PUBLIC_SCOPES.join(" ");
    let mut custom = Map::new();
    if let Some(aid) = dk.account_id {
        let uuid = db::account_uuid(pool, aid).await?;
        custom.insert("account_uuid".into(), json!(uuid));
    }
    let user_gid = shard * IDS_PER_SHARD + call.ctx.login.as_ref().expect("require_login").user.id;
    custom.insert("token_generated_for".into(), json!("site_admin"));
    custom.insert("token_generated_by".into(), json!(user_gid));

    let mut claims = Map::new();
    claims.insert("iss".into(), json!(iss));
    claims.insert("sub".into(), json!(shard * IDS_PER_SHARD + dk.id));
    claims.insert("aud".into(), json!(format!("{}/login/oauth2/token", call.origin)));
    claims.insert("iat".into(), json!(now_s));
    claims.insert("exp".into(), json!(now_s + 3600));
    claims.insert("jti".into(), json!(super::crypto::random_uuid_v4()));
    claims.insert("scopes".into(), json!(scopes));
    claims.insert("canvas.instructure.com".into(), Value::Object(custom));

    let jwt = if dk.client_credentials_audience.as_deref() == Some("external") {
        let raw_jwk = crate::dynamic_settings::find(Some("oauth2-asymmetric"))
            .tree("store")
            .get_failsafe(Some(pool), call.ctx.app.test_mode, "jwk-present.json")
            .await
            .ok_or(Fallback("advantage_token external key missing"))?;
        let jwk: Map<String, Value> = serde_json::from_str(&raw_jwk).map_err(|_| Fallback("advantage_token external jwk"))?;
        super::crypto::sign_jwt_rs256_jwk(&Value::Object(claims), &jwk).ok_or(Fallback("advantage_token rs256 sign"))?
    } else {
        let key = crate::security_yml::jwt_encryption_key()?;
        super::crypto::sign_jwt_hs256(&Value::Object(claims), key)
    };
    Ok(call.json(json!({
        "access_token": jwt,
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": scopes,
    })))
}
