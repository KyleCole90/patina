//! `Lti::IMS::DynamicRegistrationController`:
//! - `GET /api/lti/accounts/{account_id}/registration_token`
//! - `GET /api/lti/accounts/{account_id}/dr_iframe`
//! - `GET /api/lti/accounts/{account_id}/registrations/{registration_id}`
//! - `GET /api/lti/accounts/{account_id}/registrations/{registration_id}/view`
//! - `PUT /api/lti/accounts/{account_id}/registrations/{registration_id}/overlay`
//! - `GET /api/lti/accounts/{account_id}/registrations/uuid/{registration_uuid}`
//! - `GET /api/lti/accounts/{account_id}/lti_registrations/uuid/{registration_uuid}`
//! - `GET /api/lti/accounts/{account_id}/lti_registration_update_request/uuid/{registration_uuid}`
//! - `POST /api/lti/registrations`
//! - `GET /api/lti/registrations/{registration_id}`
//! - `PUT /api/lti/registrations/{registration_id}`

use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::id::IDS_PER_SHARD;
use yaml_rust2::{Yaml, YamlLoader};
use canvas_db::dev_keys_lti::ImsRegistration;
use canvas_db::dev_keys_store::{self as dk_store, Key};
use canvas_db::lti_gates_rows as grows;
use canvas_db::lti_reg_rows::{
    self as reg_rows, ImsRegistrationInsert, NewLtiDeveloperKey, NewRegistration, UpdateRequestInsert,
};
use canvas_db::lti_rows::{self as db, AccountRow};
use canvas_flags::{Env as FlagEnv, Target};
use chrono::SecondsFormat;
use serde_json::{Map, Value, json};

use super::advantage;
use super::crypto;
use super::deployments::{int_id, param};
use super::gates;
use super::hashdiff;
use super::ims_services::{ServiceCall, serve_lti_service};
use super::reg_services::{self, ALL_LTI_SCOPES, PreparedDevKey};
use super::registrations::{apply_overlay_str, overlay_for, registration_json};
use super::schema::{self, Schema};
use super::update_requests;
use super::{ContextKind, Env, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};
use crate::routes::dev_keys::{lti_config, scopes};

const LTI_REGISTRATION_SCOPE: &str = "https://purl.imsglobal.org/spec/lti-reg/scope/registration";
const LTI_REGISTRATION_READ_ONLY_SCOPE: &str = "https://purl.imsglobal.org/spec/lti-reg/scope/registration.readonly";
const CANVAS_EXT_PREFIX: &str = "https://canvas.instructure.com/lti";

fn json_status(status: StatusCode, body: Value) -> Response {
    let mut res = (status, body.to_string()).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res
}

fn error_message(status: StatusCode, msg: &str) -> Response {
    json_status(status, json!({ "errorMessage": msg }))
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

/// `require_account` + optional `require_site_admin_modify_permission`.
/// Returns `(env, @context, account_context)`.
async fn dr_account_checks<'a>(
    call: &'a api::Call,
    json: bool,
    raw_account: &str,
    check_sa_modify: bool,
) -> Result<Result<(Env<'a>, AccountRow, AccountRow), Response>, Fallback> {
    if let Some(err) = gates::require_login(call) {
        return Ok(Err(err));
    }
    let e = Env::new(call).await?;
    let Some(acc) = e.find_account(path_id(raw_account)?).await? else {
        return Ok(Err(e.render(ApiError::NotFound)?));
    };
    let account_ctx = if acc.id == call.ctx.domain_root_account.id {
        acc.clone()
    } else {
        db::find_account(e.pool, e.site_admin)
            .await?
            // `Account.site_admin` always exists
            .ok_or(canvas_db::Error::RowNotFound)?
    };
    if !e
        .grants_context(&ContextKind::Account(account_ctx.clone()), "manage_developer_keys")
        .await?
    {
        return Ok(Err(gates::refuse_permission(&e, json)?));
    }
    if check_sa_modify
        && account_ctx.resolved_root_id() == e.site_admin
        && e.account_flag(e.site_admin, "modify_site_admin_developer_keys_permission")
            .await?
        && !e.grants_account(e.site_admin, "modify_site_admin_developer_keys").await?
    {
        return Ok(Err(gates::refuse_permission(&e, json)?));
    }
    Ok(Ok((e, acc, account_ctx)))
}

/// `Lti::IMS::Registration#as_json(context:)` with overlay applied to `tool_configuration`.
async fn ims_as_json_with_overlay(
    e: &Env<'_>,
    ims: &ImsRegistration,
    ctx_root_id: i64,
) -> Result<Value, Fallback> {
    let shard = e.shard;
    let mut val = lti_config::ims_as_json(ims, move |id| canvas_db::shards::global_id(shard, id))?;
    if let Some(reg_id) = ims.lti_registration_id {
        if let Some(reg) = grows::active_registration_full(e.pool, reg_id).await? {
            if let Some(ov) = overlay_for(e, reg_id, reg.account_id, ctx_root_id).await? {
                let internal = lti_config::internal_lti_configuration(ims)?;
                let overlaid = apply_overlay_str(&ov.data, internal)?;
                if let Value::Object(ref mut m) = val {
                    m.insert("tool_configuration".into(), lti_config::from_internal(overlaid)?);
                }
            }
        }
    }
    Ok(val)
}

/// `GET /api/lti/accounts/{account_id}/registration_token`
pub async fn registration_token(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    let req_host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| h.split(':').next().unwrap_or(h).to_string())
        .unwrap_or_else(|| "localhost".to_string());
    let req_scheme = req
        .headers()
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| "http".to_string());
    api::serve_json(app, req, move |call| async move {
        let (e, _acc, account_ctx) = match dr_account_checks(&call, json, &raw, true).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let signing_key = crate::security_yml::signing_key()?;
        let uuid = crypto::random_uuid_v4();
        let now = e.call.ctx.clock.now();
        let initiated_at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
        let user_id = canvas_db::shards::global_id(e.shard, e.user_id().expect("require_login"));
        let root_account_global_id = canvas_db::shards::global_id(e.shard, account_ctx.id);
        let domains = canvas_db::auth_admin_rows::active_account_domain_hosts(e.pool, account_ctx.id).await;
        let root_account_domain = domains
            .into_iter()
            .next()
            .unwrap_or_else(|| req_host.clone());
        let unified_tool_id = e
            .call
            .params
            .value("unified_tool_id")
            .and_then(Param::text)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let registration_url = e
            .call
            .params
            .value("registration_url")
            .and_then(Param::text)
            .map(str::to_string);
        let existing_registration = match e
            .call
            .params
            .value("registration_id")
            .and_then(Param::text)
            .filter(|s| !s.trim().is_empty())
        {
            Some(rid) if e.account_flag(account_ctx.id, "lti_dr_registrations_update").await? => {
                let Some(id) = int_id(&e, rid)? else {
                    return e.render(ApiError::NotFound);
                };
                let Some(reg) = grows::find_registration(e.pool, id).await? else {
                    return e.render(ApiError::NotFound);
                };
                Some(canvas_db::shards::global_id(e.shard, reg.id))
            }
            _ => None,
        };

        let mut payload = Map::new();
        payload.insert("uuid".into(), json!(uuid));
        payload.insert("initiated_at".into(), json!(initiated_at));
        payload.insert("user_id".into(), json!(user_id));
        if let Some(u) = unified_tool_id {
            payload.insert("unified_tool_id".into(), json!(u));
        }
        payload.insert("root_account_global_id".into(), json!(root_account_global_id));
        payload.insert("root_account_domain".into(), json!(root_account_domain));
        if let Some(u) = registration_url {
            payload.insert("registration_url".into(), json!(u));
        }
        if let Some(er) = existing_registration {
            payload.insert("existing_registration".into(), json!(er));
        }
        payload.insert("exp".into(), json!(now.timestamp() + 3600));
        let token = crypto::sign_jwt_hs256(&Value::Object(payload), signing_key);

        let issuer = crate::security_yml::lti_iss().unwrap_or("https://canvas.instructure.com");
        let (iss_scheme, rest) = issuer.split_once("://").unwrap_or(("https", issuer));
        let host_port = rest.split('/').next().unwrap_or(rest);
        let (iss_host, iss_port) = match host_port.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        };
        let is_dev = !e.call.ctx.app.test_mode && std::env::var("RAILS_ENV").as_deref() == Ok("development");
        let scheme = if is_dev { req_scheme.as_str() } else { iss_scheme };
        let host = if is_dev { req_host.as_str() } else { iss_host };
        let port_str = match (scheme, iss_port) {
            ("http", Some("80")) | ("https", Some("443")) | (_, None) => String::new(),
            (_, Some(p)) => format!(":{p}"),
        };
        let oidc_url = format!("{scheme}://{host}{port_str}/api/lti/security/openid-configuration?registration_token={token}");
        Ok(e.call.json(json!({
            "uuid": uuid,
            "oidc_configuration_url": oidc_url,
            "token": token,
        })))
    })
    .await
}

fn parse_url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().map(|s| &s[1..])?
    } else {
        host_port.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_string())
}

fn csp_enabled_on_account(settings_yaml: Option<&str>) -> bool {
    let Some(s) = settings_yaml else { return false };
    if s.trim().is_empty() {
        return false;
    }
    let Ok(docs) = YamlLoader::load_from_str(s) else { return false };
    let Some(doc) = docs.first() else { return false };
    let data = &doc["csp_inherited_data"];
    if data.is_badvalue() {
        return false;
    }
    match &data["value"] {
        Yaml::Array(a) => a.first().and_then(Yaml::as_bool).unwrap_or(false),
        _ => false,
    }
}

/// `GET /api/lti/accounts/{account_id}/dr_iframe`
pub async fn dr_iframe(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    let req_host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost")
        .to_string();
    api::serve_json(app, req, move |call| async move {
        let (e, acc, _account_ctx) = match dr_account_checks(&call, json, &raw, false).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let dr_url = match e.call.params.require("url") {
            Ok(v) => match v.text() {
                Some(s) if !s.is_empty() => s.to_string(),
                _ => return e.render(ApiError::param_missing("url")),
            },
            Err(err) => return e.render(err),
        };
        let query = dr_url.split_once('?').map(|(_, q)| q).unwrap_or("");
        let query = query.split('#').next().unwrap_or(query);
        let token = form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == "registration_token")
            .map(|(_, v)| v.into_owned());
        let Some(token) = token else {
            return e.render(ApiError::Status(StatusCode::UNAUTHORIZED));
        };
        let jwt = match crypto::decode_canvas_jwt(&token, e.call.ctx.clock.now(), false) {
            Ok(j) => j,
            Err(_) => return e.render(ApiError::Status(StatusCode::UNAUTHORIZED)),
        };
        let expected_acct = canvas_db::shards::global_id(e.shard, acc.id);
        let jwt_acct = jwt.get("root_account_global_id").and_then(Value::as_i64);
        if jwt_acct != Some(expected_acct) {
            return Ok(error_message(StatusCode::UNAUTHORIZED, "Invalid root_account_id in registration_token"));
        }
        let expected_user = canvas_db::shards::global_id(e.shard, e.user_id().expect("require_login"));
        let jwt_user = jwt.get("user_id").and_then(Value::as_i64);
        if jwt_user != Some(expected_user) {
            return Ok(error_message(
                StatusCode::UNAUTHORIZED,
                "registration_token was created for a different user",
            ));
        }
        let escaped = html_escape(&dr_url);
        let html = format!(
            "<style>\n  body {{ \n    margin: 0; \n    padding: 0;\n  }}\n</style>\n\
             <script>\n  function originOfUrl(urlStr) {{\n    const url = new URL(urlStr)\n    return url.origin\n  }}\n\n\
             \x20 const onMessage = function(message) {{\n    if (\n      message.data.subject === 'org.imsglobal.lti.close' &&\n      message.origin === originOfUrl(\"{escaped}\")\n    ) {{\n      window.removeEventListener('message', onMessage)\n      // Forward close message to parent window, which is the DR wizzard\n      window.parent.postMessage(message.data, '*');\n    }}\n  }};\n  window.addEventListener('message', onMessage);\n</script>\n\n\
             <iframe src=\"{escaped}\" style=\"width: 100%; height: 600px; border: 0; display: block\"></iframe>"
        );
        let mut res = (StatusCode::OK, html).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));

        let root_id = acc.resolved_root_id();
        let csp_flag = e.account_flag(root_id, "javascript_csp").await?;
        let mut csp_parts = Vec::new();
        if csp_flag {
            let chain = db::account_chain(e.pool, acc.id).await?;
            let enforced = chain.iter().rev().any(|a| csp_enabled_on_account(a.settings.as_deref()));
            if enforced {
                let mut domains = vec![req_host.clone()];
                if let Some(h) = parse_url_host(&dr_url) {
                    if !domains.contains(&h) {
                        domains.push(h);
                    }
                }
                domains.sort();
                domains.dedup();
                csp_parts.push(format!("frame-src 'self' blob: rldb: {};", domains.join(" ")));
            }
        }
        let host_only = req_host.split(':').next().unwrap_or(&req_host);
        csp_parts.push(format!("frame-ancestors 'self' {host_only};"));
        if let Ok(hv) = HeaderValue::from_str(&csp_parts.join(" ")) {
            res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, hv);
        }
        Ok(res)
    })
    .await
}

/// `GET /api/lti/accounts/{account_id}/registrations/{registration_id}`
pub async fn show(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, _acc, account_ctx) = match dr_account_checks(&call, json, &raw, false).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let Some(id) = int_id(&e, param(&p, "registration_id"))? else {
            return e.render(ApiError::NotFound);
        };
        let Some((ims, _ws, _root_id)) = reg_rows::ims_by_id(e.pool, id).await? else {
            return e.render(ApiError::NotFound);
        };
        Ok(e.call.json(ims_as_json_with_overlay(&e, &ims, account_ctx.resolved_root_id()).await?))
    })
    .await
}

/// `GET /api/lti/accounts/{account_id}/registrations/uuid/{registration_uuid}`
pub async fn ims_registration_by_uuid(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, _acc, account_ctx) = match dr_account_checks(&call, json, &raw, false).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let guid = param(&p, "registration_uuid");
        let Some((ims, _ws, _root_id)) = reg_rows::ims_by_guid(e.pool, guid).await? else {
            return e.render(ApiError::NotFound);
        };
        Ok(e.call.json(ims_as_json_with_overlay(&e, &ims, account_ctx.resolved_root_id()).await?))
    })
    .await
}

/// `GET /api/lti/accounts/{account_id}/lti_registrations/uuid/{registration_uuid}`
pub async fn lti_registration_by_uuid(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, acc, _account_ctx) = match dr_account_checks(&call, json, &raw, false).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let guid = param(&p, "registration_uuid");
        let Some((ims, _ws, _root_id)) = reg_rows::ims_by_guid(e.pool, guid).await? else {
            return e.render(ApiError::NotFound);
        };
        let Some(reg_id) = ims.lti_registration_id else {
            return e.render(ApiError::NotFound);
        };
        let Some(reg) = reg_rows::registration_full_any_state(e.pool, reg_id).await? else {
            return e.render(ApiError::NotFound);
        };
        let ov = overlay_for(&e, reg.id, reg.account_id, acc.resolved_root_id()).await?;
        let loaded = super::registrations::load(&e, reg).await?;
        let includes = vec!["configuration".to_string(), "overlay".to_string()];
        let body = registration_json(&e, &loaded, &acc, &includes, None, ov.as_ref(), None).await?;
        Ok(e.call.json(body))
    })
    .await
}

/// `GET /api/lti/accounts/{account_id}/lti_registration_update_request/uuid/{registration_uuid}`
pub async fn lti_registration_update_request_by_uuid(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, acc, _account_ctx) = match dr_account_checks(&call, json, &raw, false).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let uuid = param(&p, "registration_uuid");
        let Some(ur) = reg_rows::update_request_by_uuid(e.pool, uuid).await? else {
            return e.render(ApiError::NotFound);
        };
        Ok(e.call.json(update_requests::update_request_json(&e, &ur, acc.id).await?))
    })
    .await
}

/// `GET /api/lti/accounts/{account_id}/registrations/{registration_id}/view`
pub async fn registration_view(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    api::serve_json(app, req, move |call| async move {
        let (e, _acc, _account_ctx) = match dr_account_checks(&call, json, &raw, false).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let Some(id) = int_id(&e, param(&p, "registration_id"))? else {
            return e.render(ApiError::NotFound);
        };
        let Some((ims, _ws, root_account_id)) = reg_rows::ims_by_id(e.pool, id).await? else {
            return e.render(ApiError::NotFound);
        };
        let Some(reg_id) = ims.lti_registration_id else {
            return e.render(ApiError::NotFound);
        };
        let loc = format!("{}/accounts/{}/apps/manage/{}/configuration", e.call.origin, root_account_id, reg_id);
        let mut res = (StatusCode::FOUND, "").into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        if let Ok(hv) = HeaderValue::from_str(&loc) {
            res.headers_mut().insert(header::LOCATION, hv);
        }
        Ok(res)
    })
    .await
}

/// `Schemas::Lti::IMS::RegistrationOverlay.to_lti_overlay`
fn to_lti_overlay(reg_overlay: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let insert_non_null = |m: &mut Map<String, Value>, k: &str, v: Option<&Value>| {
        if let Some(val) = v.filter(|x| !x.is_null()) {
            m.insert(k.into(), val.clone());
        }
    };
    insert_non_null(&mut out, "title", reg_overlay.get("title"));
    insert_non_null(&mut out, "description", reg_overlay.get("description"));
    insert_non_null(&mut out, "disabled_scopes", reg_overlay.get("disabledScopes"));
    insert_non_null(&mut out, "disabled_placements", reg_overlay.get("disabledPlacements"));
    insert_non_null(&mut out, "privacy_level", reg_overlay.get("privacy_level"));

    let to_i = |v: &Value| -> Option<i64> {
        match v {
            Value::Null => None,
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
            Value::String(s) => Some(api::paginate::ruby_to_i(s)),
            _ => None,
        }
    };
    let mut placements_map = Map::new();
    if let Some(Value::Array(pls)) = reg_overlay.get("placements") {
        for p in pls {
            let Some(po) = p.as_object() else { continue };
            let Some(ptype) = po.get("type").and_then(Value::as_str) else { continue };
            let lh = po
                .get("launch_height")
                .filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
                .or_else(|| reg_overlay.get("launch_height").filter(|v| !matches!(v, Value::Null | Value::Bool(false))));
            let lw = po
                .get("launch_width")
                .filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
                .or_else(|| reg_overlay.get("launch_width").filter(|v| !matches!(v, Value::Null | Value::Bool(false))));
            let icon = po
                .get("icon_url")
                .filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
                .or_else(|| reg_overlay.get("icon_url").filter(|v| !matches!(v, Value::Null | Value::Bool(false))));
            let mut pm = Map::new();
            insert_non_null(&mut pm, "text", po.get("label"));
            insert_non_null(&mut pm, "icon_url", icon);
            if let Some(h) = lh.and_then(to_i) {
                pm.insert("launch_height".into(), json!(h));
            }
            if let Some(w) = lw.and_then(to_i) {
                pm.insert("launch_width".into(), json!(w));
            }
            insert_non_null(&mut pm, "default", po.get("default"));
            placements_map.insert(ptype.to_string(), Value::Object(pm));
        }
    }
    out.insert("placements".into(), Value::Object(placements_map));
    out
}

/// `PUT /api/lti/accounts/{account_id}/registrations/{registration_id}/overlay`
pub async fn update_registration_overlay(
    State(app): State<AppState>,
    Path(p): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let parsed = reg_services::parse_json(&bytes);
    let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|h| h.to_str().ok()).unwrap_or("");
    let formatted = content_type.starts_with("application/json");
    let parse_failure = formatted && !bytes.is_empty() && parsed.is_err();
    if parse_failure && let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
        rc.skip_action_meta();
    }
    // The action reads request.body directly even for text/plain. Only
    // formatted parameters and forms also contribute to Rails params.
    let include_body =
        (formatted && parsed.is_ok() && bytes.len() <= 1 << 20) || content_type.starts_with("application/x-www-form-urlencoded");
    let req = Request::from_parts(parts, if include_body { Body::from(bytes) } else { Body::empty() });
    let mut snapshot = super::ims_services::parts_snapshot(&req);
    api::serve_json_any(app, req, move |call| async move {
        if let Err(msg) = &parsed
            && parse_failure
        {
            if let Some(rc) = call.ctx.request_context.clone() {
                snapshot.extensions.insert(rc);
            }
            let cause = format!("Error occurred while parsing request parameters caused by {msg}");
            let message = format!("{cause} caused by {cause}");
            api::error_report::capture(
                &call.ctx,
                &snapshot,
                "ActionDispatch::Http::Parameters::ParseError",
                &message,
                vec![],
                None,
            )
            .await?;
            return Ok((StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, "text/html")]).into_response());
        }
        let (e, acc, account_ctx) = match dr_account_checks(&call, json, &raw, true).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let Some(id) = int_id(&e, param(&p, "registration_id"))? else {
            return e.render(ApiError::NotFound);
        };
        let Some((ims, _ws, _root_id)) = reg_rows::ims_by_id(e.pool, id).await? else {
            return e.render(ApiError::NotFound);
        };
        let Some(reg_id) = ims.lti_registration_id else {
            return e.render(ApiError::NotFound);
        };
        let Some(reg) = reg_rows::registration_full_any_state(e.pool, reg_id).await? else {
            return e.render(ApiError::NotFound);
        };
        let reg_overlay = parsed.map_err(|msg| Fallback::raised("JSON::ParserError", msg))?;
        let errors = Schema::RegistrationOverlay.simple_validation_errors(&reg_overlay);
        if !errors.is_empty() {
            return Ok(api::error::record_invalid(e.call, &[]));
        }
        let Value::Object(ref ro_map) = reg_overlay else {
            return Ok(api::error::record_invalid(e.call, &[]));
        };
        let data = to_lti_overlay(ro_map);
        let data_val = Value::Object(data.clone());
        let ov_errors = Schema::Overlay.validation_errors(&data_val, true);
        if !ov_errors.is_empty() {
            let errs: Vec<(String, String, String)> = ov_errors
                .into_iter()
                .map(|m| ("data".to_string(), m.clone(), m))
                .collect();
            let refs: Vec<(&str, &str, &str)> = errs.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())).collect();
            return Ok(api::error::record_invalid(e.call, &refs));
        }

        let dk_for_job = dk_store::find(e.pool, ims.developer_key_id)
            .await?
            // `developer_key_id` is a foreign key: the row exists
            .ok_or(canvas_db::Error::RowNotFound)?;
        let disabled_scopes: Vec<String> = match ro_map.get("disabledScopes") {
            Some(Value::Array(a)) if !a.is_empty() => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            _ => Vec::new(),
        };
        let new_scopes = if !disabled_scopes.is_empty() {
            let kept: Vec<String> = ims
                .scopes
                .iter()
                .filter(|s| !disabled_scopes.contains(s))
                .cloned()
                .collect();
            let old_scopes = scopes::parse(dk_for_job.scopes.as_deref())?;
            let removed = old_scopes.iter().any(|s| !kept.contains(s));
            let yaml = super::reg_services::scopes_yaml(&kept);
            Some((yaml, removed))
        } else {
            None
        };

        let existing_ov = overlay_for(&e, reg.id, reg.account_id, acc.resolved_root_id()).await?;
        let now = e.call.ctx.clock.now_naive();
        let user_id = e.user_id().expect("require_login");
        let data_json = data_val.to_string();

        let mut tx = e.pool.begin().await?;
        if let Some((ref scopes_yaml, removed)) = new_scopes {
            reg_rows::update_dk_scopes_only(&mut *tx, dk_for_job.id, scopes_yaml.as_deref(), now)
                .await
                .map_err(Fallback::after_write)?;
            if removed && e.call.ctx.app.test_mode {
                reg_rows::delete_active_access_tokens(&mut *tx, dk_for_job.id)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        match existing_ov {
            None => {
                reg_rows::insert_overlay(
                    &mut *tx,
                    reg.id,
                    account_ctx.id,
                    account_ctx.resolved_root_id(),
                    Some(user_id),
                    &data_json,
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
            }
            Some(ov) => {
                let old_val: Value = serde_json::from_str(&ov.data).unwrap_or_else(|_| json!({}));
                let diff = hashdiff::diff(&old_val, &data_val, &hashdiff::Opts::default());
                reg_rows::insert_overlay_version(
                    &mut *tx,
                    ov.account_id,
                    ov.id,
                    ov.updated_by_id,
                    &Value::Array(diff).to_string(),
                    ov.root_account_id,
                    false,
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
                reg_rows::update_overlay(&mut *tx, ov.id, Some(user_id), &data_json, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        let (job, opts) = reg_services::dk_manage_job(
            dk_for_job.id,
            dk_for_job.account_id,
            "update_tools_on_active_shard!",
            dk_for_job.account_id,
            e.site_admin,
            now,
            e.shard,
        );
        canvas_jobs::ruby::enqueue(&mut *tx, &job, &opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
        tx.commit().await.map_err(Fallback::after_write)?;

        reg_services::clear_multi_cache_for_reg(
            e.call.ctx.app.test_mode,
            e.shard,
            reg.id,
            ims.developer_key_id,
            dk_for_job.vendor_code.as_deref(),
            account_ctx.id == e.site_admin,
        );

        let body = ims_as_json_with_overlay(&e, &ims, reg.account_id)
            .await
            .map_err(Fallback::after_write)?;
        Ok(e.call.json(body))
    })
    .await
}

/// `Lti::TokenValidationService.verify_developer_key_access_token_and_scopes`
async fn verify_dk_token_and_scopes(
    call: &ServiceCall,
    scopes_ok: impl Fn(&[String]) -> bool,
) -> Result<Result<(i64, Key), Response>, Fallback> {
    let Some(raw) = advantage::raw_token(call.authorization.as_deref(), call.params.get("access_token")) else {
        return Ok(Err(error_message(StatusCode::UNAUTHORIZED, "Missing access token")));
    };
    let token = match advantage::validate(raw, &call.scheme, &call.host_with_port, call.clock.now()) {
        Ok(t) => t,
        Err(e) => return Ok(Err(error_message(StatusCode::UNAUTHORIZED, &e.api_message))),
    };
    let shard = canvas_db::default_shard_id(&call.pool).await?;
    let dk_global = match &token.client_id {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    };
    let key = match dk_global {
        Some(g) => dk_store::find(&call.pool, g % IDS_PER_SHARD).await?,
        None => None,
    };
    let Some(key) = key.filter(|k| k.workflow_state == "active") else {
        return Ok(Err(error_message(StatusCode::UNAUTHORIZED, "Unknown or inactive Developer Key")));
    };
    if token.scopes.is_empty() || !scopes_ok(&token.scopes) {
        return Ok(Err(error_message(StatusCode::UNAUTHORIZED, "Insufficient permissions")));
    }
    Ok(Ok((canvas_db::shards::global_id(shard, key.id), key)))
}

async fn opaque_account_id(call: &ServiceCall, shard: i64, account_id: i64) -> Result<String, Fallback> {
    let key = call.app.encryption_keys.current();
    let global_id = canvas_db::shards::global_id(shard, account_id);
    if let Some(a) = db::find_account(&call.pool, account_id).await? {
        if let Some(id) = a.lti_context_id {
            return Ok(id);
        }
        let computed = crypto::hmac_sha1_hex(&format!("account_{global_id}"), key);
        db::set_account_lti_context_id(&call.pool, account_id, &computed, call.clock.now_naive()).await?;
        return Ok(computed);
    }
    Ok(crypto::hmac_sha1_hex(&format!("account_{global_id}"), key))
}

fn deployment_id_for(tool_id: i64, opaque_ctx: &str) -> String {
    let full = format!("{tool_id}:{opaque_ctx}");
    full.chars().take(255).collect()
}

fn render_registration(
    origin: &str,
    shard: i64,
    ims: &ImsRegistration,
    dk: &Key,
    reg_account_id: i64,
    deployment_id: Option<String>,
) -> Response {
    let global = |id: i64| canvas_db::shards::global_id(shard, id);
    let mut scope_parts = ims.scopes.clone();
    scope_parts.push("openid".to_string());

    let mut lti_cfg: Map<String, Value> = match serde_json::from_str::<Value>(&ims.lti_tool_configuration) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    lti_cfg.insert(
        format!("{CANVAS_EXT_PREFIX}/registration_config_url"),
        json!(format!(
            "{origin}/api/lti/accounts/{}/registrations/{}/view",
            global(reg_account_id),
            global(ims.id)
        )),
    );

    let mut out = Map::new();
    out.insert("client_id".into(), json!(global(dk.id).to_string()));
    out.insert("application_type".into(), json!("web"));
    out.insert("grant_types".into(), json!(["client_credentials", "implicit"]));
    out.insert("initiate_login_uri".into(), json!(ims.initiate_login_uri));
    out.insert("redirect_uris".into(), json!(ims.redirect_uris));
    out.insert("response_types".into(), json!(["id_token"]));
    out.insert("client_name".into(), json!(ims.client_name));
    out.insert("jwks_uri".into(), json!(ims.jwks_uri));
    if let Some(ref logo) = dk.icon_url {
        out.insert("logo_uri".into(), json!(logo));
    }
    out.insert("token_endpoint_auth_method".into(), json!("private_key_jwt"));
    out.insert("scope".into(), json!(scope_parts.join(" ")));
    out.insert(
        "https://purl.imsglobal.org/spec/lti-tool-configuration".into(),
        Value::Object(lti_cfg),
    );
    out.insert(
        "registration_client_uri".into(),
        json!(format!("{origin}/api/lti/registrations/{}", global(ims.id))),
    );
    if let Some(did) = deployment_id {
        out.insert("deployment_id".into(), json!(did));
    }
    json_status(StatusCode::OK, Value::Object(out))
}

fn registration_attrs_match(existing: &ImsRegistration, new_attrs: &Map<String, Value>) -> bool {
    let str_eq = |a: &str, k: &str| new_attrs.get(k).and_then(Value::as_str) == Some(a);
    let opt_str_eq = |a: &Option<String>, k: &str| match (a, new_attrs.get(k)) {
        (None, None | Some(Value::Null)) => true,
        (Some(s), Some(Value::String(t))) => s == t,
        _ => false,
    };
    let arr_eq = |a: &[String], k: &str| {
        let Some(Value::Array(b)) = new_attrs.get(k) else { return false };
        let Some(mut bs): Option<Vec<&str>> = b.iter().map(Value::as_str).collect() else { return false };
        let mut as_: Vec<&str> = a.iter().map(String::as_str).collect();
        as_.sort();
        bs.sort();
        as_ == bs
    };
    if !str_eq(&existing.client_name, "client_name")
        || !arr_eq(&existing.redirect_uris, "redirect_uris")
        || !str_eq(&existing.initiate_login_uri, "initiate_login_uri")
        || !str_eq(&existing.jwks_uri, "jwks_uri")
        || !opt_str_eq(&existing.logo_uri, "logo_uri")
        || !arr_eq(&existing.scopes, "scopes")
    {
        return false;
    }
    let old_cfg: Value = serde_json::from_str(&existing.lti_tool_configuration).unwrap_or_else(|_| json!({}));
    let new_cfg = new_attrs
        .get("lti_tool_configuration")
        .cloned()
        .unwrap_or_else(|| json!({}));
    hashdiff::diff(&old_cfg, &new_cfg, &hashdiff::Opts::default()).is_empty()
}

/// `GET /api/lti/registrations/{registration_id}` (`show_configuration`)
pub async fn show_configuration(
    State(app): State<AppState>,
    Path(registration_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| async move {
        let (token_dk_global, _dk) = match verify_dk_token_and_scopes(&call, |s| {
            s.iter()
                .any(|x| x == LTI_REGISTRATION_SCOPE || x == LTI_REGISTRATION_READ_ONLY_SCOPE)
        })
        .await?
        {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let Some(id) = crate::api::find::find_id(&registration_id)? else {
            return Ok(advantage::not_found());
        };
        let shard = canvas_db::default_shard_id(&call.pool).await?;
        let local_id = id % IDS_PER_SHARD;
        let Some((ims, _ws, root_account_id)) = reg_rows::ims_by_id(&call.pool, local_id).await? else {
            return Ok(advantage::not_found());
        };
        let ims_dk_global = canvas_db::shards::global_id(shard, ims.developer_key_id);
        if token_dk_global != ims_dk_global {
            return Ok(error_message(
                StatusCode::FORBIDDEN,
                "You are not authorized to access this registration",
            ));
        }
        let Some(dk) = dk_store::find(&call.pool, ims.developer_key_id).await? else {
            return Ok(advantage::not_found());
        };
        let Some(reg_id) = ims.lti_registration_id else {
            return Ok(advantage::not_found());
        };
        let Some(reg) = reg_rows::registration_full_any_state(&call.pool, reg_id).await? else {
            return Ok(advantage::not_found());
        };
        let site_admin = canvas_db::accounts::special(&call.pool, "site_admin").await?.map(|a| a.id);
        let flags = FlagEnv {
            pool: &call.pool,
            registry: &call.app.flags,
            site_admin_id: site_admin,
            domain_root_account_id: call.domain_root_account_id.or(Some(root_account_id)),
            local: call.app.test_mode,
        };
        let templates = flags
            .feature_enabled(&Target::account(&flags, root_account_id).await?, "lti_registrations_templates")
            .await?;
        let root_tool_id = reg_rows::root_deployment_any_state(&call.pool, reg.id, templates, root_account_id).await?;
        let dep_id = match root_tool_id {
            Some(tid) => {
                let opaque = opaque_account_id(&call, shard, root_account_id).await?;
                Some(deployment_id_for(tid, &opaque))
            }
            None => None,
        };
        let origin = format!("{}://{}", call.scheme, call.host_with_port);
        Ok(render_registration(&origin, shard, &ims, &dk, reg.account_id, dep_id))
    })
    .await
}

fn is_http_or_https_uri(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && !s.chars().any(char::is_whitespace)
}

pub(super) fn validate_ims_attrs(attrs: &Map<String, Value>) -> Vec<(String, String, String)> {
    let mut errs = Vec::new();
    for field in ["initiate_login_uri", "jwks_uri", "logo_uri", "client_uri", "tos_uri", "policy_uri"] {
        if let Some(Value::String(s)) = attrs.get(field) {
            if !s.trim().is_empty() && !is_http_or_https_uri(s) {
                errs.push((field.to_string(), "is invalid".to_string(), "invalid".to_string()));
            }
        }
    }
    if let Some(Value::Array(ruris)) = attrs.get("redirect_uris") {
        if !ruris.iter().all(|v| v.as_str().is_some_and(is_http_or_https_uri)) {
            errs.push((
                "redirect_uris".to_string(),
                "Must only contain valid URIs".to_string(),
                "Must only contain valid URIs".to_string(),
            ));
        }
    }
    if let Some(Value::Object(cfg)) = attrs.get("lti_tool_configuration") {
        if !cfg
            .get("target_link_uri")
            .and_then(Value::as_str)
            .is_some_and(is_http_or_https_uri)
        {
            errs.push((
                "lti_tool_configuration".to_string(),
                "target_link_uri must be a valid URI".to_string(),
                "target_link_uri must be a valid URI".to_string(),
            ));
        }
        let cfg_errs = Schema::LtiToolConfiguration.simple_validation_errors_hash(&Value::Object(cfg.clone()));
        for ce in cfg_errs {
            let s = ce.to_string();
            errs.push(("lti_tool_configuration".to_string(), s.clone(), s));
        }
    }
    if let Some(Value::Array(sc)) = attrs.get("scopes") {
        let invalid: Vec<&str> = sc
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !ALL_LTI_SCOPES.contains(s))
            .collect();
        if !invalid.is_empty() {
            let msg = format!("Invalid scopes: {}", invalid.join(", "));
            errs.push(("scopes".to_string(), msg.clone(), msg));
        }
    }
    errs
}

/// `POST /api/lti/registrations` (`create`)
pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    serve_lti_service(app, req, move |call| async move {
        let unauth = || {
            json_status(
                StatusCode::UNAUTHORIZED,
                json!({ "errors": [{ "message": "An error occurred.", "error_code": "unauthorized" }] }),
            )
        };
        let Some(raw) = advantage::raw_token(call.authorization.as_deref(), call.params.get("access_token")) else {
            return Ok(unauth());
        };
        let jwt = match crypto::decode_canvas_jwt(raw, call.clock.now(), false) {
            Ok(j) => j,
            Err(_) => return Ok(unauth()),
        };
        let required_keys = [
            "user_id",
            "initiated_at",
            "root_account_global_id",
            "root_account_domain",
            "exp",
            "uuid",
            "registration_url",
        ];
        if !required_keys.iter().all(|k| jwt.contains_key(*k)) {
            return Ok(error_message(
                StatusCode::UNAUTHORIZED,
                "JWT did not include expected contents",
            ));
        }
        let shard = canvas_db::default_shard_id(&call.pool).await?;
        let Some(root_acct_gid) = jwt.get("root_account_global_id").and_then(Value::as_i64) else {
            return Ok(advantage::not_found());
        };
        let root_acct_id = root_acct_gid % IDS_PER_SHARD;
        let Some(root_account) = db::find_account(&call.pool, root_acct_id).await? else {
            return Ok(advantage::not_found());
        };

        let body_val: Value = serde_json::from_slice(&call.raw_body).unwrap_or_else(|_| json!({}));
        let (errors, registration_attrs) = schema::oidc_to_model_attrs(&body_val);
        if !errors.is_empty() {
            return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors })));
        }
        let Some(reg_attrs) = registration_attrs else {
            return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": [] })));
        };

        let site_admin = canvas_db::accounts::special(&call.pool, "site_admin")
            .await?
            .map(|a| a.id)
            .unwrap_or(0);
        let flags = FlagEnv {
            pool: &call.pool,
            registry: &call.app.flags,
            site_admin_id: (site_admin != 0).then_some(site_admin),
            domain_root_account_id: call.domain_root_account_id.or(Some(root_account.id)),
            local: call.app.test_mode,
        };
        let root_target = Target::account(&flags, root_account.id).await?;
        let templates = flags.feature_enabled(&root_target, "lti_registrations_templates").await?;
        let origin = format!("{}://{}", call.scheme, call.host_with_port);
        let now = call.clock.now_naive();

        if let Some(existing_gid) = jwt.get("existing_registration").and_then(Value::as_i64) {
            let existing_id = existing_gid % IDS_PER_SHARD;
            let Some(reg) = reg_rows::registration_full_any_state(&call.pool, existing_id).await? else {
                return Ok(advantage::not_found());
            };
            let created_by_id = match jwt.get("user_id").and_then(Value::as_i64) {
                Some(ugid) => {
                    let uid = ugid % IDS_PER_SHARD;
                    if !grows::user_exists(&call.pool, uid).await? {
                        return Ok(advantage::not_found());
                    }
                    Some(uid)
                }
                None => None,
            };
            let uuid = jwt.get("uuid").and_then(Value::as_str);
            let existing_ims = canvas_db::dev_keys_lti::ims_for_registration(&call.pool, reg.id)
                .await?
                .into_iter()
                .next()
                // `registration_attrs_match?(nil, ...)` calls `nil.slice`
                .ok_or_else(|| Fallback::nil_method("slice"))?;
            let auto_accept = registration_attrs_match(&existing_ims, &reg_attrs);
            if auto_accept {
                if !reg_rows::newest_update_requests(&call.pool, reg.id).await?.is_empty() {
                    // the unsaved request isn't `most_recent?`
                    return Err(Fallback::raised(
                        "ArgumentError",
                        "Cannot apply an outdated registration update request. A newer update request exists.".into(),
                    ));
                }
                if let Err(invalid) = reg_services::apply_unsaved_dr_update(
                    &call.pool,
                    call.app.test_mode,
                    shard,
                    site_admin,
                    &root_account,
                    &reg,
                    &existing_ims,
                    uuid,
                    created_by_id,
                    &reg_attrs,
                    now,
                )
                .await?
                {
                    return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, invalid.to_hash()));
                }
            } else {
                reg_rows::insert_update_request(
                    &call.pool,
                    &UpdateRequestInsert {
                        root_account_id: root_account.id,
                        lti_registration_id: reg.id,
                        uuid,
                        lti_ims_registration: &Value::Object(reg_attrs).to_string(),
                        created_by_id,
                        accepted_at: None,
                    },
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
            }
            let updated_ims = canvas_db::dev_keys_lti::ims_for_registration(&call.pool, reg.id)
                .await
                .map_err(Fallback::after_write)?
                .into_iter()
                .next()
                .ok_or(Fallback::AFTER_WRITE)?;
            let dk = dk_store::find(&call.pool, updated_ims.developer_key_id)
                .await
                .map_err(Fallback::after_write)?
                .ok_or(Fallback::AFTER_WRITE)?;
            let root_tool_id = reg_rows::root_deployment_any_state(&call.pool, reg.id, templates, root_account.id)
                .await
                .map_err(Fallback::after_write)?;
            let dep_id = match root_tool_id {
                Some(tid) => {
                    let opaque = opaque_account_id(&call, shard, root_account.id)
                        .await
                        .map_err(Fallback::after_write)?;
                    Some(deployment_id_for(tid, &opaque))
                }
                None => None,
            };
            return Ok(render_registration(&origin, shard, &updated_ims, &dk, reg.account_id, dep_id));
        }

        // Brand-new Dynamic Registration
        let Some(uid_gid) = jwt.get("user_id").and_then(Value::as_i64) else {
            return Ok(advantage::not_found());
        };
        let current_user_id = uid_gid % IDS_PER_SHARD;
        if !grows::user_exists(&call.pool, current_user_id).await? {
            return Ok(advantage::not_found());
        }

        let ims_errs = validate_ims_attrs(&reg_attrs);
        if !ims_errs.is_empty() {
            let list: Vec<Value> = ims_errs
                .iter()
                .map(|(f, m, c)| json!({ "field": f, "message": m, "error_code": c }))
                .collect();
            return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": list })));
        }

        let client_name = reg_attrs
            .get("client_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let redirect_uris: Vec<String> = reg_attrs
            .get("redirect_uris")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let jwks_uri = reg_attrs.get("jwks_uri").and_then(Value::as_str).unwrap_or("").to_string();
        let initiate_login_uri = reg_attrs
            .get("initiate_login_uri")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let scopes_vec: Vec<String> = reg_attrs
            .get("scopes")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let logo_uri = reg_attrs.get("logo_uri").and_then(Value::as_str).map(str::to_string);
        let client_uri = reg_attrs.get("client_uri").and_then(Value::as_str).map(str::to_string);
        let policy_uri = reg_attrs.get("policy_uri").and_then(Value::as_str).map(str::to_string);
        let tos_uri = reg_attrs.get("tos_uri").and_then(Value::as_str).map(str::to_string);
        let contacts: Vec<String> = reg_attrs
            .get("contacts")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let lti_tool_cfg = reg_attrs
            .get("lti_tool_configuration")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let vendor = lti_tool_cfg
            .get(&format!("{CANVAS_EXT_PREFIX}/vendor"))
            .and_then(Value::as_str)
            .map(str::to_string);

        let dk_account_id = if root_account.id == site_admin {
            None
        } else {
            Some(root_account.id)
        };
        let dk_prep = match PreparedDevKey::prepare_new(
            Some(client_name.clone()),
            logo_uri.clone(),
            None,
            None,
            false,
            None,
            Some(initiate_login_uri.clone()),
            None,
            Some(jwks_uri.clone()),
            redirect_uris.clone(),
            scopes_vec.clone(),
        )? {
            Ok(p) => p,
            // `developer_key.save!`'s `RecordInvalid`, before any write
            Err(invalid) => return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, invalid.to_hash())),
        };
        let api_key = reg_services::generate_api_key();
        let next_enabled = flags.feature_enabled(&root_target, "lti_registrations_next").await?;
        let guid = jwt.get("uuid").and_then(Value::as_str).map(str::to_string);
        let unified_tool_id = jwt.get("unified_tool_id").and_then(Value::as_str).map(str::to_string);
        let registration_url = jwt.get("registration_url").and_then(Value::as_str).map(str::to_string);

        let mut tx = call.pool.begin().await?;
        let reg_id = reg_rows::insert_registration(
            &mut *tx,
            &NewRegistration {
                account_id: root_account.id,
                root_account_id: root_account.id,
                created_by_id: Some(current_user_id),
                updated_by_id: Some(current_user_id),
                name: &client_name,
                admin_nickname: Some(&client_name),
                vendor: vendor.as_deref(),
                description: None,
                workflow_state: "active",
                lock_deploying: false,
                template_registration_id: None,
                internal_service: false,
            },
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        let dk_id = reg_rows::insert_lti_developer_key(
            &mut *tx,
            &NewLtiDeveloperKey {
                account_id: dk_account_id,
                root_account_id: root_account.id,
                lti_registration_id: reg_id,
                name: dk_prep.name.as_deref(),
                icon_url: dk_prep.icon_url.as_deref(),
                email: None,
                notes: None,
                test_cluster_only: false,
                client_credentials_audience: None,
                public_jwk: None,
                public_jwk_url: dk_prep.public_jwk_url.as_deref(),
                redirect_uris: &dk_prep.redirect_uris,
                oidc_initiation_url: dk_prep.oidc_initiation_url.as_deref(),
                scopes: dk_prep.scopes_yaml.as_deref(),
                visible: root_account.id != site_admin,
                require_scopes: dk_prep.require_scopes,
                api_key: &api_key,
            },
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        // DeveloperKey after_create :create_default_account_binding ("off")
        reg_rows::insert_dkab(&mut *tx, dk_id, root_account.id, root_account.id, "off", now)
            .await
            .map_err(Fallback::after_write)?;
        let ims_id = reg_rows::insert_ims_registration(
            &mut *tx,
            &ImsRegistrationInsert {
                lti_tool_configuration: &lti_tool_cfg.to_string(),
                developer_key_id: dk_id,
                lti_registration_id: Some(reg_id),
                redirect_uris: &redirect_uris,
                initiate_login_uri: &initiate_login_uri,
                client_name: &client_name,
                jwks_uri: &jwks_uri,
                logo_uri: logo_uri.as_deref(),
                contacts: &contacts,
                client_uri: client_uri.as_deref(),
                policy_uri: policy_uri.as_deref(),
                tos_uri: tos_uri.as_deref(),
                scopes: &scopes_vec,
                root_account_id: root_account.id,
                guid: guid.as_deref(),
                unified_tool_id: unified_tool_id.as_deref(),
                registration_url: registration_url.as_deref(),
            },
            now,
        )
        .await
        .map_err(Fallback::after_write)?;

        let ims_row = ImsRegistration {
            id: ims_id,
            lti_tool_configuration: lti_tool_cfg.to_string(),
            developer_key_id: dk_id,
            redirect_uris: redirect_uris.clone(),
            initiate_login_uri: initiate_login_uri.clone(),
            client_name: client_name.clone(),
            jwks_uri: jwks_uri.clone(),
            logo_uri: logo_uri.clone(),
            contacts: contacts.clone(),
            client_uri: client_uri.clone(),
            policy_uri: policy_uri.clone(),
            tos_uri: tos_uri.clone(),
            scopes: scopes_vec.clone(),
            created_at: now,
            updated_at: now,
            guid: guid.clone(),
            lti_registration_id: Some(reg_id),
            registration_url: registration_url.clone(),
        };
        let mut dep_tool_id = None;
        if next_enabled {
            let (tid, (cet_job, cet_opts)) = reg_services::create_initial_ims_deployment_in_tx(
                &call.pool,
                &mut *tx,
                &root_account,
                reg_id,
                dk_id,
                &ims_row,
                unified_tool_id.as_deref(),
                Some(current_user_id),
                now,
                shard,
            )
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
            canvas_jobs::ruby::enqueue(&mut *tx, &cet_job, &cet_opts, now)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)?;
            dep_tool_id = Some(tid);
        }
        tx.commit().await.map_err(Fallback::after_write)?;
        if dep_tool_id.is_some() {
            db::touch_context(&call.pool, "Account", root_account.id, now)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)?;
        }
        reg_services::clear_multi_cache_for_reg(
            call.app.test_mode,
            shard,
            reg_id,
            dk_id,
            None,
            root_account.id == site_admin,
        );

        let dk = dk_store::find(&call.pool, dk_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        let dep_id = match dep_tool_id {
            Some(tid) => {
                let opaque = opaque_account_id(&call, shard, root_account.id)
                    .await
                    .map_err(Fallback::after_write)?;
                Some(deployment_id_for(tid, &opaque))
            }
            None => None,
        };
        Ok(render_registration(&origin, shard, &ims_row, &dk, root_account.id, dep_id))
    })
    .await
}

/// `PUT /api/lti/registrations/{registration_id}` (`update`)
pub async fn update(
    State(app): State<AppState>,
    Path(registration_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| async move {
        let Some(id) = crate::api::find::find_id(&registration_id)? else {
            return Ok(advantage::not_found());
        };
        let shard = canvas_db::default_shard_id(&call.pool).await?;
        let local_id = id % IDS_PER_SHARD;
        let Some((ims, _ws, root_account_id)) = reg_rows::ims_by_id(&call.pool, local_id).await? else {
            return Ok(advantage::not_found());
        };
        let Some(reg_id) = ims.lti_registration_id else {
            return Ok(advantage::not_found());
        };
        let Some(reg) = reg_rows::registration_full_any_state(&call.pool, reg_id).await? else {
            return Ok(advantage::not_found());
        };
        let site_admin = canvas_db::accounts::special(&call.pool, "site_admin").await?.map(|a| a.id);
        let flags = FlagEnv {
            pool: &call.pool,
            registry: &call.app.flags,
            site_admin_id: site_admin,
            domain_root_account_id: call.domain_root_account_id.or(Some(root_account_id)),
            local: call.app.test_mode,
        };
        let root_target = Target::account(&flags, reg.root_account_id).await?;
        if !flags.feature_enabled(&root_target, "lti_dr_registrations_update").await? {
            return Ok(error_message(
                StatusCode::NOT_FOUND,
                "The specified resource does not exist.",
            ));
        }

        let (token_dk_global, _dk) = match verify_dk_token_and_scopes(&call, |s| {
            s.iter().any(|x| x == LTI_REGISTRATION_SCOPE)
        })
        .await?
        {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let ims_dk_global = canvas_db::shards::global_id(shard, ims.developer_key_id);
        if token_dk_global != ims_dk_global {
            return Ok(error_message(
                StatusCode::FORBIDDEN,
                "You are not authorized to update this registration",
            ));
        }

        let body_val: Value = serde_json::from_slice(&call.raw_body).unwrap_or_else(|_| json!({}));
        let (errors, registration_attrs) = schema::oidc_to_model_attrs(&body_val);
        if !errors.is_empty() {
            return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors })));
        }
        let Some(reg_attrs) = registration_attrs else {
            return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": [] })));
        };

        let root_account = db::find_account(&call.pool, reg.root_account_id)
            .await?
            // `root_account_id` is a foreign key: the row exists
            .ok_or(canvas_db::Error::RowNotFound)?;
        let now = call.clock.now_naive();
        if registration_attrs_match(&ims, &reg_attrs) {
            if !reg_rows::newest_update_requests(&call.pool, reg.id).await?.is_empty() {
                // the unsaved request isn't `most_recent?`
                    return Err(Fallback::raised(
                        "ArgumentError",
                        "Cannot apply an outdated registration update request. A newer update request exists.".into(),
                    ));
            }
            if let Err(invalid) = reg_services::apply_unsaved_dr_update(
                &call.pool,
                call.app.test_mode,
                shard,
                site_admin.unwrap_or(0),
                &root_account,
                &reg,
                &ims,
                None,
                None,
                &reg_attrs,
                now,
            )
            .await?
            {
                return Ok(json_status(StatusCode::UNPROCESSABLE_ENTITY, invalid.to_hash()));
            }
        } else {
            reg_rows::insert_update_request(
                &call.pool,
                &UpdateRequestInsert {
                    root_account_id: reg.root_account_id,
                    lti_registration_id: reg.id,
                    uuid: None,
                    lti_ims_registration: &Value::Object(reg_attrs).to_string(),
                    created_by_id: None,
                    accepted_at: None,
                },
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
        let updated_ims = reg_rows::ims_by_id(&call.pool, local_id)
            .await
            .map_err(Fallback::after_write)?
            .map(|(i, _, _)| i)
            .ok_or(Fallback::AFTER_WRITE)?;
        let dk = dk_store::find(&call.pool, updated_ims.developer_key_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        let root_tool_id = reg_rows::deployment_for_account_and_dk(&call.pool, reg.root_account_id, dk.id)
            .await
            .map_err(Fallback::after_write)?;
        let dep_id = match root_tool_id {
            Some(tid) => {
                let opaque = opaque_account_id(&call, shard, reg.root_account_id)
                    .await
                    .map_err(Fallback::after_write)?;
                Some(deployment_id_for(tid, &opaque))
            }
            None => None,
        };
        let origin = format!("{}://{}", call.scheme, call.host_with_port);
        Ok(render_registration(&origin, shard, &updated_ims, &dk, reg.account_id, dep_id))
    })
    .await
}
