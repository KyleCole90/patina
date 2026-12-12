//! `Lti::RegistrationsController#show_registration_update_request` and
//! `#latest_registration_update_request`, with
//! `Api::V1::Lti::RegistrationUpdateRequest#lti_registration_update_request_json`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_gates_rows::{self as rows, RegistrationFull};
use canvas_db::lti_reg_rows::{self as reg_rows, UpdateRequestRow};
use canvas_db::lti_rows::AccountRow;
use serde_json::{Map, Value, json};

use super::deployments::{int_id, param};
use super::gates;
use super::registration_writes::{Action, chain};
use super::registrations::by_user;
use super::schema;
use super::{Env, Outcome};
use crate::AppState;
use crate::api::{self, ApiError, Fallback};
use crate::routes::dev_keys::lti_config;

const EXT: &str = "https://canvas.instructure.com/lti";

fn put(h: &mut Map<String, Value>, k: &str, v: Option<&Value>) {
    if let Some(v) = v.filter(|v| !v.is_null()) {
        h.insert(k.into(), v.clone());
    }
}

/// `Lti::IMS::Registration.to_internal_lti_configuration(hash)` (the
/// `normalize_lti_ims_config_access` hash branch).
fn ims_hash_internal(source: &Map<String, Value>) -> Result<Map<String, Value>, Fallback> {
    let raw = source.get("lti_tool_configuration").unwrap_or(&Value::Null);
    let config = match raw {
        Value::Object(config) => config,
        Value::Array(_) | Value::Number(_) if !raw.is_f64() => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of String into Integer".into(),
            ));
        }
        Value::String(_) => return Err(Fallback::raised("TypeError", "String does not have #dig method".into())),
        _ => return Err(super::reg_services::no_method("[]", raw)),
    };
    let mut h = Map::new();
    put(&mut h, "title", source.get("client_name"));
    put(&mut h, "description", config.get("description"));
    put(&mut h, "custom_fields", config.get("custom_parameters"));
    put(&mut h, "target_link_uri", config.get("target_link_uri"));
    put(&mut h, "oidc_initiation_url", source.get("initiate_login_uri"));
    put(&mut h, "public_jwk_url", source.get("jwks_uri"));
    put(&mut h, "scopes", source.get("scopes"));
    put(&mut h, "redirect_uris", source.get("redirect_uris"));
    put(&mut h, "domain", config.get("domain"));
    put(&mut h, "tool_id", config.get(&format!("{EXT}/tool_id")));
    put(&mut h, "privacy_level", source.get(&format!("{EXT}/privacy_level")));
    h.insert("placements".into(), Value::Array(lti_config::placements(config)?));
    let mut ls = Map::new();
    put(&mut ls, "icon_url", source.get("logo_uri"));
    put(&mut ls, "text", source.get("client_name"));
    put(&mut ls, "content_migration", config.get(&format!("{EXT}/content_migration")));
    put(&mut ls, "message_settings", lti_config::message_settings(config)?.as_ref());
    h.insert("launch_settings".into(), Value::Object(ls));
    Ok(h)
}

/// A jsonb column's text: Postgres hands back only JSON.
fn jsonb(s: &Option<String>) -> Result<Value, Fallback> {
    Ok(s.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null))
}

/// `Lti::RegistrationUpdateRequest#as_json`'s `internal_lti_configuration`.
pub(super) fn internal_configuration(u: &UpdateRequestRow) -> Result<Map<String, Value>, Fallback> {
    match jsonb(&u.lti_ims_registration)? {
        Value::Null | Value::Bool(false) => match jsonb(&u.canvas_lti_configuration)? {
            Value::Object(c) => schema::from_lti_configuration(&c).map_err(crate::api::raised::before_write),
            v => Err(super::reg_services::no_method("deep_symbolize_keys", &v)),
        },
        Value::Object(ims) => ims_hash_internal(&ims),
        v => Err(super::reg_services::no_method("lti_tool_configuration", &v)),
    }
}

/// `lti_registration_update_request_json`.
pub(super) async fn update_request_json(e: &Env<'_>, u: &UpdateRequestRow, account_id: i64) -> Result<Value, Fallback> {
    let time = |d: chrono::NaiveDateTime| Value::String(api::json::time(d.and_utc()));
    let date = |d: Option<chrono::NaiveDate>| d.map_or(Value::Null, |d| json!(api::json::date(d)));
    let mut m = Map::new();
    m.insert("id".into(), json!(u.id));
    m.insert("root_account_id".into(), json!(u.root_account_id));
    m.insert("lti_registration_id".into(), json!(u.lti_registration_id));
    m.insert("uuid".into(), json!(u.uuid));
    m.insert("reinstall".into(), json!(u.reinstall));
    m.insert("tool_initiated".into(), json!(u.tool_initiated));
    m.insert("comment".into(), json!(u.comment));
    m.insert("created_at".into(), time(u.created_at));
    m.insert("updated_at".into(), time(u.updated_at));
    m.insert("accepted_at".into(), date(u.accepted_at));
    m.insert("rejected_at".into(), date(u.rejected_at));
    m.insert("internal_lti_configuration".into(), Value::Object(internal_configuration(u)?));
    let status = if u.accepted_at.is_some() {
        "applied"
    } else if u.rejected_at.is_some() {
        "rejected"
    } else {
        "pending"
    };
    m.insert("status".into(), json!(status));
    if let Some(c) = by_user(e, u.created_by_id, account_id).await? {
        m.insert("created_by".into(), c);
    }
    if let Some(c) = by_user(e, u.updated_by_id, account_id).await? {
        m.insert("updated_by".into(), c);
    }
    Ok(Value::Object(m))
}

/// `registration` (`Lti::Registration.active.find(params[:id])`).
async fn registration(e: &Env<'_>, p: &[(String, String)]) -> Result<Result<RegistrationFull, Response>, Fallback> {
    let Some(id) = int_id(e, param(p, "id"))? else {
        return Ok(Err(e.render(ApiError::NotFound)?));
    };
    match rows::active_registration_full(e.pool, id).await? {
        Some(r) => Ok(Ok(r)),
        None => Ok(Err(e.render(ApiError::NotFound)?)),
    }
}

fn not_ours(e: &Env<'_>, reg: &RegistrationFull, acc: &AccountRow) -> Option<Response> {
    (reg.account_id != acc.id).then(|| e.call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": "registration does not belong to account" })))
}

/// The newest request of a registration; `None` when it has none.
pub(super) async fn newest(e: &Env<'_>, reg_id: i64) -> Result<Option<UpdateRequestRow>, Fallback> {
    Ok(reg_rows::most_recent_update_request(e.pool, reg_id).await?)
}

macro_rules! action {
    ($name:ident, $action:expr, |$e:ident, $acc:ident, $p:ident| $body:expr) => {
        pub async fn $name(State(app): State<AppState>, Path($p): Path<Vec<(String, String)>>, req: Request) -> Response {
            let json = gates::api_json(&req);
            api::serve_json(app, req, move |call| async move {
                let ($e, ctx) = gates::pass!(chain(&call, json, &$p, $action).await?);
                let $acc = ctx.acc;
                $body
            })
            .await
        }
    };
}

async fn show_body(e: &Env<'_>, acc: &AccountRow, p: &[(String, String)]) -> Outcome {
    let reg = match registration(e, p).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    let u = match int_id(e, param(p, "update_request_id"))? {
        Some(id) => reg_rows::update_request(e.pool, id, Some(reg.id), false).await?,
        None => None,
    };
    let Some(u) = u else {
        return e.render(ApiError::NotFound);
    };
    if let Some(res) = not_ours(e, &reg, acc) {
        return Ok(res);
    }
    Ok(e.call.json(update_request_json(e, &u, acc.id).await?))
}

action!(show, Action::ShowUpdateRequest, |e, acc, p| {
    show_body(&e, &acc, &p).await
});

/// `POST .../update_requests/:update_request_id` via `Rack::MethodOverride`
/// (`X-HTTP-Method-Override: GET` or `_method=GET`, e.g. `get ..., params:, as: :json`).
pub async fn show_post(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let json = gates::api_json(&req);
    let header = crate::routes::users::method_override_header(&req);
    api::serve_json(app, req, move |call| async move {
        let ov = call.params.get("_method").or(header.as_deref());
        if !ov.is_some_and(|m| m.trim().eq_ignore_ascii_case("get")) {
            return Err(Fallback::method_override_or_no_route(ov));
        }
        let (e, ctx) = gates::pass!(chain(&call, json, &p, Action::ShowUpdateRequest).await?);
        show_body(&e, &ctx.acc, &p).await
    })
    .await
}

action!(latest, Action::LatestUpdateRequest, |e, acc, p| {
    let reg = match registration(&e, &p).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    if let Some(res) = not_ours(&e, &reg, &acc) {
        return Ok(res);
    }
    let Some(u) = newest(&e, reg.id).await? else {
        return e.render(ApiError::NotFound);
    };
    let out: Outcome = Ok(e.call.json(update_request_json(&e, &u, acc.id).await?));
    out
});
