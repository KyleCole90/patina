//! LTI 1.1 and 2.0 message, roster, submission and token services.

pub use canvas_web_core::routes::lti::service_gates::*;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::{Env, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;

fn param(p: &[(String, String)], key: &str) -> Option<String> {
    p.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// `Lti::MessageController` requires a context and user before looking
/// up the launch target. Registration returns render without a layout.
pub async fn message(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    use super::ContextKind;
    use canvas_db::lti_rows as db;
    use super::launches::messages::{self, Action};
    let parts = super::authorize::capture_parts(&req);
    let xhr = super::web_index::is_xhr(&req);
    let post = req.method() == axum::http::Method::POST;
    let run = move |call: Call| async move {
        let e = Env::new(&call).await?;
        let ctx = if let Some(raw) = param(&p, "course_id") {
            let cid = e.course_id(path_id(&raw)?).await?;
            db::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted").map(ContextKind::Course)
        } else {
            e.find_account(path_id(&param(&p, "account_id").unwrap_or_default())?).await?.map(ContextKind::Account)
        }.ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
        let at = ErrorAt::new(ctx.db_type(), ctx.id(), None);
        if call.ctx.login.is_none() {
            return Err(Fallback::unauthorized_at(at));
        }
        let action = if post {
            if !e.grants_context(&ctx, "update").await? {
                return Err(Fallback::unauthorized_at(at));
            }
            if let Some(url) = call.params.get("tool_consumer_url")
                && crate::ruby_uri::valid_reference(url)
                && !url.split_once(':').is_some_and(|(s, _)| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"))
            {
                let response = (StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, "text/html")]).into_response();
                return Ok(super::web_index::cache_buster(xhr, response));
            }
            let url = call.params.get("tool_consumer_url").unwrap_or_default();
            if !crate::ruby_uri::valid_reference(url) {
                return Err(Fallback::raised("URI::InvalidURIError", format!("bad URI (is not URI?): {url:?}")));
            }
            if url.is_empty() {
                return Ok(super::web_index::cache_buster(xhr, StatusCode::BAD_REQUEST.into_response()));
            }
            Action::Register(url.to_owned())
        } else if let Some(raw) = param(&p, "tool_proxy_id") {
            if !e.grants_context(&ctx, "update").await? {
                return Err(Fallback::not_found_at(at));
            }
            Action::Update(e.local_id(path_id(&raw)?)?)
        } else if let Some(raw) = param(&p, "message_handler_id") {
            Action::Basic(e.local_id(path_id(&raw)?)?)
        } else if let Some(raw) = param(&p, "resource_link_id") {
            Action::Resource(path_id(&raw)?.to_owned())
        } else {
            return registration_return(&e).await.map(|res| super::web_index::cache_buster(xhr, res));
        };
        let mut req = crate::page::Req::from_parts(call.ctx, &parts);
        req.params = call.params;
        Box::pin(messages::launch(req, ctx, action, xhr)).await
    };
    if post {
        // `registration` skips `verify_authenticity_token`
        return api::serve_json_no_csrf(app, req, run).await;
    }
    api::serve(app, req, run).await
}

async fn registration_return(e: &Env<'_>) -> Result<Response, Fallback> {
    const TEMPLATE: &str = include_str!("../../../../../../app/views/lti/message/registration_return.html.erb");
    let params = &e.call.params;
    let proxy = match params.get("tool_proxy_guid") {
        Some(guid) => canvas_db::lti_rows::find_tool_proxy_by_guid(e.pool, guid).await?,
        None => None,
    };
    let tool = proxy.as_ref();
    let data = serde_json::json!({
        "subject": "lti.lti2Registration",
        "status": params.value("status").map(api::Param::to_json),
        "app_id": tool.map(|p| p.id),
        "name": tool.and_then(|p| p.name.as_ref()),
        "description": tool.and_then(|p| p.description.as_ref()),
        "message": params.value("lti_errormsg").or_else(|| params.value("lti_msg")).map(api::Param::to_json),
    });
    let encoded = api::json::escape_html_entities(&data.to_string());
    let (_, html) = TEMPLATE.split_once("%>").expect("ERB license");
    let body = html.replace("<%=raw @data.to_json %>", &encoded);
    Ok(axum::response::Html(body).into_response())
}

mod membership;
pub use membership::membership_service;

pub(super) fn head_unauthorized() -> Response {
    let mut res = StatusCode::UNAUTHORIZED.into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    res
}

mod submissions;
pub(super) use submissions::stored_file;
pub use submissions::{lti2_attachment, lti2_service};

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
        Ok(Some(if gid.shard() == shard { gid.local() } else { gid.0 }))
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
    let iss = crate::security_yml::lti_iss();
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

    let raw = if dk.client_credentials_audience.as_deref() == Some("external") {
        crate::dynamic_settings::find(Some("oauth2-asymmetric"))
            .tree("store")
            .fetch(Some(pool), call.ctx.app.test_mode, "jwk-present.json", None)
            .await
            .map_err(|err| Fallback::raised("StandardError", format!("{err:?}")))?
    } else {
        None
    };
    let claims = Value::Object(claims);
    let jwt = if let Some(raw) = raw.filter(|s| !s.trim().is_empty()) {
        let parsed = super::lti_api::parse_json(raw.as_bytes())
            .map_err(|e| Fallback::raised(e.class, e.message))?;
        let jwk = parsed.as_object().filter(|k| k.get("kty").and_then(Value::as_str) == Some("RSA"))
            .ok_or_else(|| Fallback::raised("JSON::JWK::UnknownAlgorithm", "Unknown Key Type".into()))?;
        super::crypto::sign_jwt_rs256_jwk(&claims, jwk).ok_or_else(||
            Fallback::raised("OpenSSL::PKey::RSAError", "private key is needed".into()))?
    } else {
        // KeyStorage returns nil for a blank entry. Canvas::Security.create_jwt
        // then uses jwt_encryption_key even for an external audience.
        super::crypto::sign_jwt_hs256(&claims, crate::security_yml::jwt_encryption_key()?)
    };
    Ok(call.json(json!({
        "access_token": jwt,
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": scopes,
    })))
}
