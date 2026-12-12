//! `Lti::RegistrationsController` reads behind `gates::account_checks`:
//! `show`, `show_by_client_id`, `show_by_utid`, `install_status` and
//! `list`, with `Api::V1::Lti::Registration#lti_registration_json`.
//! Site Admin registrations (cached bindings and overlays) fall back.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::dev_keys_lti;
use canvas_db::lti_gates_rows::{self as rows, BindingRow, ControlRow, DeploymentRow, OverlayRow, RegistrationFull, RegistrationParts};
use canvas_db::lti_reg_rows::OverlayVersionRow;
use canvas_db::lti_rows::AccountRow;
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::bookmark;
use super::controls_json;
use super::deployments::{int_id, param};
use super::gates::{self, Family};
use super::{Env, Outcome};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};
use crate::routes::dev_keys::lti_config;

macro_rules! handler {
    ($name:ident, $flag:expr, |$e:ident, $acc:ident, $p:ident| $body:expr) => {
        pub async fn $name(State(app): State<AppState>, Path($p): Path<Vec<(String, String)>>, req: Request) -> Response {
            let raw = param(&$p, "account_id").to_string();
            let json = gates::api_json(&req);
            api::serve_json(app, req, move |call| async move {
                let ($e, $acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Registrations($flag)).await?);
                $body
            })
            .await
        }
    };
}

fn t(d: NaiveDateTime) -> Value {
    Value::String(api::json::time(d.and_utc()))
}

/// `Array(params[:include]).map(&:to_sym)`.
fn includes(e: &Env<'_>) -> Result<Vec<String>, Fallback> {
    Ok(match e.call.params.value("include") {
        None | Some(Param::Null) => vec![],
        Some(Param::List(l)) => l.iter().map(to_sym).collect::<Result<_, _>>()?,
        Some(v) => vec![to_sym(v)?],
    })
}

/// `Symbol#to_sym` and `String#to_sym`; anything else raises.
fn to_sym(v: &Param) -> Result<String, Fallback> {
    match v {
        Param::Str(s) => Ok(s.clone()),
        other => Err(Fallback::no_method_on("to_sym", other)),
    }
}

fn not_found_json(e: &Env<'_>, message: &str) -> Response {
    e.call.enc.render(StatusCode::NOT_FOUND, json!({ "errors": message }))
}

/// A registration with the first row of each `has_one` association.
pub(crate) struct Loaded {
    pub reg: RegistrationFull,
    parts: RegistrationParts,
    /// `developer_key`: its own, else the template's
    developer_key: Option<i64>,
}

pub(crate) async fn load(e: &Env<'_>, reg: RegistrationFull) -> Result<Loaded, Fallback> {
    let parts = rows::registration_parts(e.pool, reg.id).await?;
    let mut developer_key = parts.developer_keys.first().copied();
    if developer_key.is_none() {
        if let Some(template) = reg.template_registration_id {
            let t = rows::registration_parts(e.pool, template).await?;
            developer_key = t.developer_keys.first().copied();
        }
    }
    Ok(Loaded { reg, parts, developer_key })
}

/// `internal_lti_configuration(include_overlay: false)`.
async fn base_config(e: &Env<'_>, l: &Loaded) -> Result<Map<String, Value>, Fallback> {
    // a row gone since `load` reads as Rails' later query would: absent
    if !l.parts.ims.is_empty() {
        if let Some(ims) = dev_keys_lti::ims_for_registration(e.pool, l.reg.id).await?.first() {
            return lti_config::internal_lti_configuration(ims);
        }
    }
    if !l.parts.manual.is_empty() {
        if let Some(c) = dev_keys_lti::manual_configuration(e.pool, l.reg.id).await? {
            return Ok(lti_config::manual_internal_lti_configuration(&c));
        }
    }
    Ok(Map::new())
}

fn overlay_data(o: &OverlayRow) -> Map<String, Value> {
    match serde_json::from_str(&o.data) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

pub(super) fn apply_overlay_str(overlay_json: &str, config: Map<String, Value>) -> Result<Map<String, Value>, Fallback> {
    let map = match serde_json::from_str(overlay_json) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    super::reg_services::apply_overlay(Some(&map), config)
}

/// `config.dig(:launch_settings, :icon_url)`.
fn icon_url(config: &Map<String, Value>) -> Value {
    match config.get("launch_settings") {
        Some(Value::Object(ls)) => ls.get("icon_url").cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// `overlay_for(context)`: the root account's overlay, else Site Admin's
/// for a Site Admin registration (`Lti::Overlay.find_in_site_admin`).
pub(super) async fn overlay_for(e: &Env<'_>, reg_id: i64, reg_account: i64, root_account_id: i64) -> Result<Option<OverlayRow>, Fallback> {
    let mut o = rows::overlays_for(e.pool, reg_id, root_account_id).await?;
    if o.is_empty() && reg_account == e.site_admin && root_account_id != e.site_admin {
        o = rows::overlays_for(e.pool, reg_id, e.site_admin).await?;
    }
    Ok(o.into_iter().next())
}

/// `account_binding_for(account)` on a root account: Site Admin's binding
/// (not `allow`) for a Site Admin registration, else the account's own.
async fn binding_for(e: &Env<'_>, reg_id: i64, reg_account: i64, root_account_id: i64) -> Result<Option<BindingRow>, Fallback> {
    if reg_account == e.site_admin {
        let sa = rows::bindings_for(e.pool, reg_id, e.site_admin, false).await?;
        if let Some(b) = sa.into_iter().next().filter(|b| b.workflow_state != "allow") {
            return Ok(Some(b));
        }
    }
    Ok(rows::bindings_for(e.pool, reg_id, root_account_id, false).await?.into_iter().next())
}

/// `Account.site_admin.grants_right?(user, :read)` ? "Instructure" : `user_json`.
pub(super) async fn by_user(e: &Env<'_>, uid: Option<i64>, account_id: i64) -> Result<Option<Value>, Fallback> {
    let Some(uid) = uid else { return Ok(None) };
    if !rows::user_exists(e.pool, uid).await? {
        return Ok(None);
    }
    let sa = e.site_admin;
    let instructure = crate::routes::auth::eval_policy(&e.call.ctx, &[uid], &[sa], |p| p.grants(p.account(AccountId(sa)), Some(UserId(uid)), "read")).await?;
    if instructure {
        return Ok(Some(json!("Instructure")));
    }
    let excludes = ["pseudonym".to_string()];
    Ok(Some(crate::routes::outcomes_rubrics::common::serialize_user_json_in_account(e.call, uid, None, account_id, &[], &excludes).await?))
}

fn binding_json_base(b: &BindingRow) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(b.id));
    m.insert("account_id".into(), json!(b.account_id));
    m.insert("root_account_id".into(), json!(b.root_account_id));
    m.insert("registration_id".into(), json!(b.registration_id));
    m.insert("workflow_state".into(), json!(b.workflow_state));
    m.insert("created_at".into(), t(b.created_at));
    m.insert("updated_at".into(), t(b.updated_at));
    m
}

pub(super) async fn binding_json(e: &Env<'_>, b: &BindingRow, account_id: i64) -> Result<Value, Fallback> {
    let mut m = binding_json_base(b);
    if let Some(v) = by_user(e, b.created_by_id, account_id).await? {
        m.insert("created_by".into(), v);
    }
    if let Some(v) = by_user(e, b.updated_by_id, account_id).await? {
        m.insert("updated_by".into(), v);
    }
    Ok(Value::Object(m))
}

async fn overlay_json(e: &Env<'_>, o: &OverlayRow, account_id: i64) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(o.id));
    m.insert("account_id".into(), json!(o.account_id));
    m.insert("root_account_id".into(), json!(o.root_account_id));
    m.insert("registration_id".into(), json!(o.registration_id));
    m.insert("workflow_state".into(), json!(o.workflow_state));
    m.insert("created_at".into(), t(o.created_at));
    m.insert("updated_at".into(), t(o.updated_at));
    m.insert("data".into(), Value::Object(overlay_data(o)));
    let by = match o.updated_by_id {
        Some(uid) if rows::user_exists(e.pool, uid).await? => {
            let excludes = ["pseudonym".to_string()];
            crate::routes::outcomes_rubrics::common::serialize_user_json_in_account(e.call, uid, None, account_id, &[], &excludes).await?
        }
        _ => Value::Null,
    };
    m.insert("updated_by".into(), by);
    Ok(Value::Object(m))
}

const OVERLAY_VERSION_DEFAULT_LIMIT: i64 = 5;

/// `lti_overlay_versions_json`: `api_json(only: JSON_ATTRS)` in
/// `JSON_ATTRS` order, then `created_by`.
async fn overlay_versions_json(e: &Env<'_>, vs: &[OverlayVersionRow], account_id: i64) -> Result<Value, Fallback> {
    let mut out = Vec::with_capacity(vs.len());
    for v in vs {
        let mut m = Map::new();
        m.insert("id".into(), json!(v.id));
        m.insert("account_id".into(), json!(v.account_id));
        m.insert("root_account_id".into(), json!(v.root_account_id));
        m.insert("lti_overlay_id".into(), json!(v.lti_overlay_id));
        m.insert("created_at".into(), t(v.created_at));
        m.insert("updated_at".into(), t(v.updated_at));
        // a jsonb column: Postgres hands back only JSON
        let diff: Value = serde_json::from_str(&v.diff).unwrap_or(Value::Null);
        m.insert("diff".into(), diff);
        m.insert("caused_by_reset".into(), json!(v.caused_by_reset));
        if let Some(by) = by_user(e, v.created_by_id, account_id).await? {
            m.insert("created_by".into(), by);
        }
        out.push(Value::Object(m));
    }
    Ok(Value::Array(out))
}

/// `lti_registration_json(registration, ..., @context, includes:,
/// account_binding:, overlay:, pending_update:)`.
pub(crate) async fn registration_json(
    e: &Env<'_>,
    l: &Loaded,
    acc: &AccountRow,
    includes: &[String],
    binding: Option<&BindingRow>,
    overlay: Option<&OverlayRow>,
    pending_update: Option<i64>,
) -> Result<Value, Fallback> {
    let has = |k: &str| includes.iter().any(|i| i == k);
    let r = &l.reg;
    let mut m = Map::new();
    // `api_json(only: JSON_ATTRS)`: in `JSON_ATTRS` order
    m.insert("id".into(), json!(r.id));
    m.insert("account_id".into(), json!(r.account_id));
    m.insert("root_account_id".into(), json!(r.root_account_id));
    m.insert("internal_service".into(), json!(r.internal_service));
    m.insert("vendor".into(), json!(r.vendor));
    m.insert("name".into(), json!(r.name));
    m.insert("admin_nickname".into(), json!(r.admin_nickname));
    m.insert("workflow_state".into(), json!(r.workflow_state));
    m.insert("created_at".into(), t(r.created_at));
    m.insert("updated_at".into(), t(r.updated_at));
    m.insert("description".into(), json!(r.description));
    m.insert("lock_deploying".into(), json!(r.lock_deploying));
    m.insert("template_registration_id".into(), json!(r.template_registration_id));
    m.insert("inherited".into(), json!(r.template_registration_id.is_some() || acc.id != r.account_id));
    m.insert("lti_version".into(), json!("1.3"));
    let base = base_config(e, l).await?;
    let overlaid_by_row = match overlay {
        Some(o) => Some(super::reg_services::apply_overlay(Some(&overlay_data(o)), base.clone())?),
        None => None,
    };
    m.insert("icon_url".into(), icon_url(overlaid_by_row.as_ref().unwrap_or(&base)));
    let ims = l.parts.ims.first();
    if ims.is_some() {
        m.insert("dynamic_registration".into(), json!(true));
    }
    m.insert("developer_key_id".into(), json!(l.developer_key.map(|id| e.shard * canvas_core::id::IDS_PER_SHARD + id)));
    m.insert("ims_registration_id".into(), json!(ims.map(|i| i.0)));
    m.insert("dynamic_registration_url".into(), json!(ims.and_then(|i| i.1.clone())));
    let reinstall_disabled = match ims {
        None => Value::Null,
        Some((_, _, root, flag)) => json!(!e.account_flag(*root, "lti_dr_registrations_update").await? || *flag == Some(true)),
    };
    m.insert("reinstall_disabled".into(), reinstall_disabled);
    m.insert("manual_configuration_id".into(), json!(l.parts.manual.first()));
    // `registration.site_admin?`: "Instructure" whoever wrote it
    if r.account_id == e.site_admin {
        m.insert("created_by".into(), json!("Instructure"));
        m.insert("updated_by".into(), json!("Instructure"));
    } else {
        if let Some(v) = by_user(e, r.created_by_id, acc.id).await? {
            m.insert("created_by".into(), v);
        }
        if let Some(v) = by_user(e, r.updated_by_id, acc.id).await? {
            m.insert("updated_by".into(), v);
        }
    }
    if has("configuration") {
        m.insert("configuration".into(), Value::Object(base.clone()));
    }
    if has("overlaid_configuration") || has("overlaid_legacy_configuration") {
        // `internal_lti_configuration(context:)`: the context's own overlay
        let ctx_overlay = overlay_for(e, r.id, r.account_id, acc.id).await?;
        let data = ctx_overlay.as_ref().map(overlay_data);
        let overlaid = super::reg_services::apply_overlay(data.as_ref(), base.clone())?;
        if has("overlaid_configuration") {
            m.insert("overlaid_configuration".into(), Value::Object(overlaid.clone()));
        }
        if has("overlaid_legacy_configuration") {
            m.insert("overlaid_legacy_configuration".into(), lti_config::from_internal(overlaid)?);
        }
    }
    if has("account_binding") {
        if let Some(b) = binding {
            m.insert("account_binding".into(), binding_json(e, b, acc.id).await?);
        }
    }
    if has("overlay") {
        if let Some(o) = overlay {
            let mut oj = overlay_json(e, o, acc.id).await?;
            if has("overlay_versions") {
                let vs = canvas_db::lti_reg_rows::overlay_versions(e.pool, o.id, true, OVERLAY_VERSION_DEFAULT_LIMIT).await?;
                oj["versions"] = overlay_versions_json(e, &vs, acc.id).await?;
            }
            m.insert("overlay".into(), oj);
        }
    }
    m.insert("pending_update".into(), json!(pending_update.map(|id| id.to_string())));
    Ok(Value::Object(m))
}

/// The newest update request when it is pending, under
/// `lti_dr_registrations_update`.
async fn pending_update(e: &Env<'_>, acc: &AccountRow, reg_id: i64) -> Result<Option<i64>, Fallback> {
    if !e.account_flag(acc.id, "lti_dr_registrations_update").await? {
        return Ok(None);
    }
    // the same query as `most_recent?`, so a `created_at` tie resolves alike
    let latest = canvas_db::lti_reg_rows::most_recent_update_request(e.pool, reg_id).await?;
    Ok(latest.filter(|u| u.accepted_at.is_none() && u.rejected_at.is_none()).map(|u| u.id))
}

/// `require_in_account_or_site_admin`.
fn wrong_account(e: &Env<'_>, reg: &RegistrationFull, acc: &AccountRow) -> Option<Response> {
    (reg.account_id != acc.id && reg.account_id != e.site_admin)
        .then(|| e.call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": "registration does not belong to account" })))
}

handler!(show, None, |e, acc, p| {
    let Some(id) = int_id(&e, param(&p, "id"))? else {
        return e.render(ApiError::NotFound);
    };
    let Some(reg) = rows::active_registration_full(e.pool, id).await? else {
        return e.render(ApiError::NotFound);
    };
    if let Some(res) = wrong_account(&e, &reg, &acc) {
        return Ok(res);
    }
    let l = load(&e, reg).await?;
    let mut inc = vec!["account_binding".to_string(), "configuration".to_string()];
    inc.extend(includes(&e)?);
    let binding = binding_for(&e, l.reg.id, l.reg.account_id, acc.id).await?;
    let overlay = if inc.iter().any(|i| i == "overlay") { overlay_for(&e, l.reg.id, l.reg.account_id, acc.id).await? } else { None };
    let pending = pending_update(&e, &acc, l.reg.id).await?;
    Ok(e.call.json(registration_json(&e, &l, &acc, &inc, binding.as_ref(), overlay.as_ref(), pending).await?))
});

/// `DeveloperKey.find(params[:client_id])`: its registration id, `Err` a
/// rendered 404.
async fn key_registration(e: &Env<'_>, raw: &str) -> Result<Result<Option<i64>, Response>, Fallback> {
    let Some(id) = int_id(e, raw)? else {
        return Ok(Err(e.render(ApiError::NotFound)?));
    };
    match rows::developer_key_registration(e.pool, id).await? {
        None => Ok(Err(e.render(ApiError::NotFound)?)),
        Some(r) => Ok(Ok(r)),
    }
}

// `overlay_history`: the overlay's versions in table order, up to `limit`.
// On an invalid limit `validate_limit_param` renders 422 JSON, then
// `.limit(rendered_json)` raises `ArgumentError`; Rails captures the
// ErrorReport and keeps the 422 response (`rescue::log_only`).
pub async fn overlay_history(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = param(&p, "account_id").to_string();
    let raw_id = param(&p, "id").to_string();
    let json = gates::api_json(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| async move {
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Registrations(Some("lti_registrations_next"))).await?);
        let Some(id) = int_id(&e, &raw_id)? else {
            return e.render(ApiError::NotFound);
        };
        let Some(reg) = rows::active_registration_full(e.pool, id).await? else {
            return e.render(ApiError::NotFound);
        };
        if let Some(res) = wrong_account(&e, &reg, &acc) {
            return Ok(res);
        }
        let Some(o) = overlay_for(&e, reg.id, reg.account_id, acc.id).await? else {
            return Ok(e.call.json(json!([])));
        };
        let limit = match e.call.params.value("limit") {
            None | Some(Param::Null) => api::paginate::PER_PAGE,
            Some(Param::Str(s)) if s.trim().is_empty() => api::paginate::PER_PAGE,
            Some(Param::Str(s) | Param::Num(s)) => api::paginate::ruby_to_i(s),
            // `limit_param.blank?`, else `to_i`, which a list, hash or `true` lacks
            Some(Param::Bool(false)) => api::paginate::PER_PAGE,
            Some(v) if v.blank() => api::paginate::PER_PAGE,
            Some(other) => return Err(Fallback::no_method_on("to_i", other)),
        };
        if limit <= 0 || limit > api::paginate::MAX_PER_PAGE {
            let msg = if limit <= 0 {
                "limit must be a positive integer".to_string()
            } else {
                format!("limit cannot exceed {}", api::paginate::MAX_PER_PAGE)
            };
            let body = json!({ "errors": [{ "code": "invalid_limit", "message": msg }] });
            let body_str = serde_json::to_string(&body).unwrap_or_default();
            let exc_msg = format!("invalid value for Integer(): {body_str:?}");
            let act = crate::rescue::Action {
                controller: "lti/registrations",
                action: "overlay_history",
                path_params: &[("account_id", raw.as_str()), ("id", raw_id.as_str())],
                format_json: true,
                context: Some(("Account", acc.id)),
            };
            let raised = crate::rescue::Raised { class: "ArgumentError", message: &exc_msg };
            crate::rescue::log_only(&e.call.ctx, &facts, &act, &raised).await?;
            if let Some(slot) = &activity {
                slot.clear();
            }
            return Ok(e.call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, body));
        }
        let vs = canvas_db::lti_reg_rows::overlay_versions(e.pool, o.id, false, limit).await?;
        Ok(e.call.json(overlay_versions_json(&e, &vs, acc.id).await?))
    })
    .await
}

// `reset`: `overlay_for(@context)&.update!(data: {}, updated_by:)`, then
// the registration with its overlay and versions
handler!(reset, Some("lti_registrations_next"), |e, acc, p| {
    let Some(id) = int_id(&e, param(&p, "id"))? else {
        return e.render(ApiError::NotFound);
    };
    let Some(reg) = rows::active_registration_full(e.pool, id).await? else {
        return e.render(ApiError::NotFound);
    };
    // `require_manage_lti_registrations_in_registrations_account`
    if reg.account_id != acc.id {
        return Ok(e.call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": "registration does not belong to account" })));
    }
    let user = e.user_id().expect("require_login");
    let inc: Vec<String> = ["overlaid_configuration", "overlay", "overlay_versions"].map(String::from).to_vec();
    let l = load(&e, reg).await?;
    let overlay = overlay_for(&e, l.reg.id, l.reg.account_id, acc.id).await?;
    if let Some(o) = &overlay {
        let data = overlay_data(o);
        // the response with the reset overlay must render before writing
        let reset = OverlayRow { data: "{}".into(), updated_by_id: Some(user), ..o.clone() };
        registration_json(&e, &l, &acc, &inc, None, Some(&reset), None).await?;
        // `create_version`: `Hashdiff.diff(data_was, {})`, deleted keys
        // sorted by name
        let mut keys: Vec<&String> = data.keys().collect();
        keys.sort();
        let diff = Value::Array(keys.iter().map(|k| json!(["-", k, data[k.as_str()]])).collect());
        if !data.is_empty() || o.updated_by_id != Some(user) {
            let now = e.call.ctx.clock.now_naive();
            let mut tx = e.pool.begin().await?;
            if !data.is_empty() {
                canvas_db::lti_reg_rows::insert_reset_version(&mut *tx, o.account_id, o.id, user, &diff.to_string(), acc.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            canvas_db::lti_reg_rows::reset_overlay(&mut *tx, o.id, !data.is_empty(), user, now)
                .await
                .map_err(Fallback::after_write)?;
            tx.commit().await.map_err(Fallback::after_write)?;
            if acc.id == e.site_admin {
                super::reg_services::clear_multi_cache_for_reg(
                    e.call.ctx.app.test_mode,
                    e.shard,
                    l.reg.id,
                    l.developer_key.unwrap_or(0),
                    None,
                    true,
                );
            }
        }
    }
    let overlay = overlay_for(&e, l.reg.id, l.reg.account_id, acc.id).await.map_err(Fallback::after_write)?;
    let body = registration_json(&e, &l, &acc, &inc, None, overlay.as_ref(), None).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
});

/// A jsonb column's text: Postgres hands back only JSON.
fn jsonb(s: &Option<String>) -> Result<Value, Fallback> {
    Ok(s.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null))
}

/// `serialize_context_controls`: each deployment with a control in the
/// snapshot, its snapshot controls' JSON merged with the stored values.
async fn history_controls(
    e: &Env<'_>,
    historical: &Value,
    groups: &[(DeploymentRow, Vec<ControlRow>)],
    calc: &HashMap<i64, controls_json::Calc>,
) -> Result<Value, Fallback> {
    if !groups.is_empty() && historical.as_array().is_some_and(|a| !a.is_empty()) {
        return Err(super::reg_services::no_method("key?", historical));
    }
    let Some(hist) = historical.as_object().filter(|h| !h.is_empty()) else {
        return Ok(json!([]));
    };
    let mut out = Vec::new();
    let mut tpl = controls_json::Templates::new(e);
    for (d, controls) in groups {
        let picked: Vec<ControlRow> = controls.iter().filter(|c| hist.contains_key(&c.id.to_string())).cloned().collect();
        if picked.is_empty() {
            continue;
        }
        let mut dj = controls_json::deployment_json(e, &mut tpl, d, Some((&picked, calc))).await?;
        if let Some(Value::Array(list)) = dj.get_mut("context_controls") {
            for c in list.iter_mut() {
                let id = c["id"].to_string();
                // `control.merge(historical_attrs[id])`
                let attrs = match hist.get(&id) {
                    Some(Value::Object(attrs)) => attrs,
                    other => {
                        let what = match other {
                            None | Some(Value::Null) => "nil",
                            Some(Value::Bool(true)) => "true",
                            Some(Value::Bool(false)) => "false",
                            Some(Value::Number(n)) if n.is_f64() => "Float",
                            Some(Value::Number(_)) => "Integer",
                            Some(Value::String(_)) => "String",
                            Some(_) => "Array",
                        };
                        return Err(Fallback::raised("TypeError", format!("no implicit conversion of {what} into Hash")));
                    }
                };
                let Value::Object(m) = c else { unreachable!() };
                for (k, v) in attrs {
                    m.insert(k.clone(), v.clone());
                }
            }
        }
        out.push(dj);
    }
    Ok(Value::Array(out))
}

pub async fn history(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let json = gates::api_json(&req);
    // Api.paginate sets the header before history serialization. The
    // header survives rescue_action_in_api when a stored snapshot is bad.
    let mut link = None;
    let slot = &mut link;
    let res = api::serve_json(app, req, move |call| async move {
        let (e, acc) = gates::pass!(
            gates::account_checks(
                &call,
                json,
                param(&p, "account_id"),
                Family::Registrations(Some("lti_registrations_history"))
            )
            .await?
        );
        history_page(e, acc, &p, slot).await
    })
    .await;
    match link {
        Some(link) => api::with_link(res, &link),
        None => res,
    }
}

async fn history_page(e: Env<'_>, acc: AccountRow, p: &[(String, String)], link: &mut Option<String>) -> Outcome {
    let Some(id) = int_id(&e, param(&p, "id"))? else {
        return e.render(ApiError::NotFound);
    };
    let Some(reg) = rows::active_registration_full(e.pool, id).await? else {
        return e.render(ApiError::NotFound);
    };
    if let Some(res) = wrong_account(&e, &reg, &acc) {
        return Ok(res);
    }
    let after_id = match bookmark::page(&e.call.params)? {
        bookmark::Bookmark::First => None,
        bookmark::Bookmark::After(arr) => {
            if arr.len() == 2 {
                let ts_ok = arr[0].as_str().and_then(bookmark::time).is_some();
                if ts_ok {
                    bookmark::int(&arr[1])
                } else {
                    None
                }
            } else {
                None
            }
        }
    };
    let per_page = bookmark::per_page_for(&e.call.params, api::paginate::PER_PAGE);
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let mut entries = match after_id {
        Some(aid) => canvas_db::lti_reg_rows::history_entries_after(e.pool, reg.id, templates, acc.id, aid, per_page + 1).await?,
        None => canvas_db::lti_reg_rows::history_entries(e.pool, reg.id, templates, acc.id, per_page + 1).await?,
    };
    let next = (entries.len() as i64 > per_page).then(|| {
        entries.truncate(per_page as usize);
        let last = entries.last().expect("a full page");
        json!([bookmark::format_time(last.created_at), last.id])
    });
    let base = format!(
        "{}/api/v1/accounts/{}/lti_registrations/{}/history",
        e.call.origin,
        param(p, "account_id"),
        param(p, "id")
    );
    *link = Some(bookmark::link_header(&e.call.params, &base, per_page, None, next.as_ref()));
    // `preload_context_controls_for_entries`
    let mut snaps = Vec::with_capacity(entries.len());
    let mut ids: Vec<i64> = Vec::new();
    for en in &entries {
        let (old, new) = (jsonb(&en.old_context_controls)?, jsonb(&en.new_context_controls)?);
        // `[old, new].compact.flatten` before each snapshot's `keys`.
        let mut pending = [&new, &old].into_iter().filter(|v| !v.is_null()).collect::<Vec<_>>();
        while let Some(v) = pending.pop() {
            match v {
                Value::Object(m) => ids.extend(m.keys().filter_map(|k| api::find::where_id(k))),
                Value::Array(a) => pending.extend(a.iter().rev()),
                _ => return Err(super::reg_services::no_method("keys", v)),
            }
        }
        snaps.push((old, new));
    }
    ids.sort_unstable();
    ids.dedup();
    let controls = if ids.is_empty() { vec![] } else { rows::controls_by_ids_unordered(e.pool, &ids).await? };
    let mut order: Vec<i64> = Vec::new();
    let mut by_dep: HashMap<i64, Vec<ControlRow>> = HashMap::new();
    for c in &controls {
        if !by_dep.contains_key(&c.deployment_id) {
            order.push(c.deployment_id);
        }
        by_dep.entry(c.deployment_id).or_default().push(c.clone());
    }
    let deps: HashMap<i64, DeploymentRow> = rows::deployments_by_ids(e.pool, &order).await?.into_iter().map(|d| (d.id, d)).collect();
    let mut groups = Vec::with_capacity(order.len());
    for d in &order {
        // `deployment_id` is a foreign key: the row exists
        let dep = deps.get(d).cloned().ok_or(canvas_db::Error::RowNotFound)?;
        groups.push((dep, by_dep.remove(d).unwrap_or_default()));
    }
    let calc = controls_json::preload_calculated_attrs(&e, &controls).await?;
    let mut out = Vec::with_capacity(entries.len());
    for (en, (old, new)) in entries.iter().zip(&snaps) {
        let mut m = Map::new();
        m.insert("id".into(), json!(en.id));
        m.insert("root_account_id".into(), json!(en.root_account_id));
        m.insert("lti_registration_id".into(), json!(en.lti_registration_id));
        m.insert("created_at".into(), t(en.created_at));
        m.insert("updated_at".into(), t(en.updated_at));
        m.insert("diff".into(), jsonb(&en.diff)?);
        m.insert("update_type".into(), json!(en.update_type));
        m.insert("comment".into(), json!(en.comment));
        m.insert("old_configuration".into(), jsonb(&en.old_configuration)?);
        m.insert("new_configuration".into(), jsonb(&en.new_configuration)?);
        if let Some(by) = by_user(&e, en.created_by_id, acc.id).await? {
            m.insert("created_by".into(), by);
        }
        m.insert("old_controls_by_deployment".into(), history_controls(&e, old, &groups, &calc).await?);
        m.insert("new_controls_by_deployment".into(), history_controls(&e, new, &groups, &calc).await?);
        out.push(Value::Object(m));
    }
    Ok(e.call.json(Value::Array(out)))
}

handler!(show_by_client_id, None, |e, acc, p| {
    let reg_id = match key_registration(&e, param(&p, "client_id")).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    // `developer_key&.lti_registration` (any state), then active and ours
    let reg = match reg_id {
        Some(id) => rows::find_registration(e.pool, id).await?,
        None => None,
    };
    let Some(reg) = reg else {
        return Ok(not_found_json(&e, "LTI registration not found"));
    };
    if reg.workflow_state == "deleted" || (reg.account_id != acc.id && reg.account_id != e.site_admin) {
        return Ok(not_found_json(&e, "LTI registration not found"));
    }
    let full = rows::active_registration_full(e.pool, reg.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let l = load(&e, full).await?;
    let inc: Vec<String> = ["account_binding", "configuration", "overlaid_configuration"].map(String::from).to_vec();
    let binding = binding_for(&e, l.reg.id, l.reg.account_id, acc.id).await?;
    Ok(e.call.json(registration_json(&e, &l, &acc, &inc, binding.as_ref(), None, None).await?))
});

/// `render json: lti_registration_json(registration, ..., includes:,
/// account_binding: registration.account_binding_for(@context), overlay:
/// registration.overlay_for(@context))` in a root account.
pub(super) async fn registration_reply(e: &Env<'_>, acc: &AccountRow, reg_id: i64, inc: &[&str]) -> Outcome {
    registration_reply_with_binding(e, acc, reg_id, inc, None).await
}

/// Like [`registration_reply`], using `explicit_binding` when `Some`
/// (e.g. `install_from_template`, which passes the template's binding for
/// the newly created local copy).
pub(super) async fn registration_reply_value(
    e: &Env<'_>,
    acc: &AccountRow,
    reg_id: i64,
    inc: &[&str],
    explicit_binding: Option<&BindingRow>,
) -> Result<Value, Fallback> {
    let full = rows::active_registration_full(e.pool, reg_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let l = load(e, full).await?;
    let inc: Vec<String> = inc.iter().map(|s| s.to_string()).collect();
    let loaded_binding = match explicit_binding {
        Some(_) => None,
        None => binding_for(e, l.reg.id, l.reg.account_id, acc.id).await?,
    };
    let binding = explicit_binding.or(loaded_binding.as_ref());
    let overlay = overlay_for(e, l.reg.id, l.reg.account_id, acc.id).await?;
    registration_json(e, &l, acc, &inc, binding, overlay.as_ref(), None).await
}

pub(super) async fn registration_reply_with_binding(
    e: &Env<'_>,
    acc: &AccountRow,
    reg_id: i64,
    inc: &[&str],
    explicit_binding: Option<&BindingRow>,
) -> Outcome {
    Ok(e.call.json(registration_reply_value(e, acc, reg_id, inc, explicit_binding).await?))
}

/// `@context.feature_enabled?(:lti_registrations_templates)` else 404.
async fn templates_or_404(e: &Env<'_>, acc: &AccountRow) -> Result<Option<Response>, Fallback> {
    Ok((!e.account_flag(acc.id, "lti_registrations_templates").await?).then(|| not_found_json(e, "Not found")))
}

async fn plain_json(e: &Env<'_>, acc: &AccountRow, reg_id: i64) -> Outcome {
    let full = rows::active_registration_full(e.pool, reg_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let l = load(e, full).await?;
    Ok(e.call.json(registration_json(e, &l, acc, &[], None, None, None).await?))
}

handler!(show_by_utid, None, |e, acc, p| {
    if let Some(res) = templates_or_404(&e, &acc).await? {
        return Ok(res);
    }
    let utid = param(&p, "utid");
    let reg_id = rows::utid_registration(e.pool, utid).await?.flatten();
    let reg = match reg_id {
        Some(id) => rows::find_registration(e.pool, id).await?,
        None => None,
    };
    match reg {
        Some(r) if r.workflow_state != "deleted" && r.account_id == acc.id => plain_json(&e, &acc, r.id).await,
        _ => Ok(not_found_json(&e, "LTI registration not found")),
    }
});

handler!(install_status, None, |e, acc, p| {
    if let Some(res) = templates_or_404(&e, &acc).await? {
        return Ok(res);
    }
    let reg_id = match key_registration(&e, param(&p, "client_id")).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    let template = match reg_id {
        Some(id) => rows::find_registration(e.pool, id).await?,
        None => None,
    };
    let Some(template) = template else {
        return Ok(not_found_json(&e, "LTI registration not found"));
    };
    let reg = if template.account_id == e.site_admin {
        // `template_registration.local_copies.active.find_by(account: @context)`
        match rows::local_copy(e.pool, template.id, acc.id).await? {
            Some(id) => id,
            None => return Ok(not_found_json(&e, "LTI registration not found")),
        }
    } else if template.account_id == acc.id {
        if template.workflow_state == "deleted" {
            return Ok(not_found_json(&e, "LTI registration not found"));
        }
        template.id
    } else {
        return Ok(not_found_json(&e, "LTI registration not found"));
    };
    plain_json(&e, &acc, reg).await
});

/// `validate_list_params`'s errors, in order. `params[:page].to_i` raises
/// on a list, hash or boolean.
fn list_param_errors(e: &Env<'_>) -> Result<Vec<(&'static str, String)>, Fallback> {
    let p = &e.call.params;
    let mut errors: Vec<(&'static str, String)> = Vec::new();
    match p.value("page") {
        None | Some(Param::Null) => {}
        Some(Param::Str(s) | Param::Num(s)) => {
            if api::paginate::ruby_to_i(s) <= 0 {
                errors.push(("invalid_page", "page param should be an integer".into()));
            }
        }
        Some(other) => return Err(Fallback::no_method_on("to_i", other)),
    }
    match p.value("dir") {
        None | Some(Param::Null) => {}
        Some(Param::Str(s)) if s == "asc" || s == "desc" => {}
        Some(_) => errors.push(("invalid_dir", "dir param should be asc, desc, or empty".into())),
    }
    const SORTS: &[&str] = &["name", "nickname", "lti_version", "installed", "installed_by", "updated_by", "updated", "on", "status"];
    match p.value("sort") {
        None | Some(Param::Null) => {}
        Some(Param::Str(s)) if SORTS.contains(&s.as_str()) => {}
        Some(v) => errors.push(("invalid_sort", format!("{} is not a valid field for sorting", super::reg_services::ruby_to_s(&v.to_json())))),
    }
    Ok(errors)
}

/// `params[:query]&.downcase&.split`: Ruby's `split` breaks on ASCII
/// whitespace only.
fn search_terms(e: &Env<'_>) -> Result<Option<Vec<String>>, Fallback> {
    match e.call.params.value("query") {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(q)) => Ok(Some(
            downcase(q)
                .split([' ', '\t', '\n', '\x0b', '\x0c', '\r'])
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect(),
        )),
        Some(other) => Err(Fallback::no_method_on("downcase", other)),
    }
}

/// `String#downcase`: each character on its own (no final sigma).
fn downcase(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

fn lower(s: &Option<String>) -> String {
    match s {
        None => String::new(),
        Some(s) => downcase(s),
    }
}

/// A sort key as Ruby's `sort_by` compares it.
#[derive(Clone, PartialEq, PartialOrd)]
enum Key {
    /// `nil`; only the `NULLS FIRST` user sorts mix it with others
    Nil,
    S(String),
    T(NaiveDateTime),
}

// `list`. `validate_list_params` is a `before_action`: an invalid param
// renders 422 JSON, and a second invalid one raises `DoubleRenderError`,
// whose ErrorReport Rails captures while keeping the first 422.
pub async fn list(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let raw = param(&p, "account_id").to_string();
    let json = gates::api_json(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| async move {
        let (e, acc) = gates::pass!(gates::account_checks(&call, json, &raw, Family::Registrations(None)).await?);
        let mut errors = list_param_errors(&e)?.into_iter();
        if let Some((code, message)) = errors.next() {
            let body = json!({ "errors": [{ "code": code, "message": message }] });
            if errors.next().is_some() {
                let act = crate::rescue::Action {
                    controller: "lti/registrations",
                    action: "list",
                    path_params: &[("account_id", raw.as_str())],
                    format_json: true,
                    context: Some(("Account", acc.id)),
                };
                let raised = crate::rescue::Raised { class: "AbstractController::DoubleRenderError", message: crate::rescue::DOUBLE_RENDER };
                crate::rescue::log_only(&e.call.ctx, &facts, &act, &raised).await?;
                if let Some(slot) = &activity {
                    slot.clear();
                }
            }
            return Ok(e.call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, body));
        }
            let is_sa = acc.id == e.site_admin;
            let mut inc = vec!["account_binding".to_string()];
            inc.extend(includes(&e)?.into_iter().filter(|i| i != "overlay_versions"));
            let terms = search_terms(&e)?;
            let sort = e.call.params.get("sort").unwrap_or("installed").to_string();
            let desc = e.call.params.get("dir").unwrap_or("desc") == "desc";
            let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
            if templates && terms.iter().flatten().any(|t| t.contains('\0')) {
                // `Lti::Registration.wildcard` quotes each term
                return Err(Fallback::raised("ArgumentError", "string contains null byte".into()));
            }
            let mut regs = rows::account_registrations_full(e.pool, acc.id, templates).await?;
            if !templates && !is_sa {
                // `forced_on_in_site_admin`, then `inherited_on_registrations`
                // (consortia add none: a root account is its own settings root)
                let forced = rows::site_admin_forced_on_registrations(e.pool, e.site_admin).await?;
                let mut exclude: Vec<i64> = regs.iter().chain(&forced).map(|r| r.id).collect();
                exclude.dedup();
                let deactivate = e.account_flag(acc.id, "lti_deactivate_registrations").await?;
                let inherited_ids = rows::inherited_binding_registration_ids(e.pool, acc.id, &exclude, deactivate).await?;
                let inherited = rows::active_registrations_full(e.pool, &inherited_ids).await?;
                regs.extend(forced);
                regs.extend(inherited);
            }
            if let Some(terms) = &terms {
                let mut kept = Vec::with_capacity(regs.len());
                for r in regs {
                    let fields = [lower(&Some(r.name.clone())), lower(&r.admin_nickname), lower(&r.vendor)];
                    // `LIKE '%term%'` on `LOWER(col)` and `include?(term)` agree on
                    // ASCII; a nil column matches neither
                    let present = [true, r.admin_nickname.is_some(), r.vendor.is_some()];
                    if terms.iter().all(|t| fields.iter().zip(present).any(|(f, p)| p && f.contains(t.as_str()))) {
                        kept.push(r);
                    }
                }
                regs = kept;
            }
            let ids: Vec<i64> = regs.iter().map(|r| r.id).collect();
            let mut overlays = rows::overlays_for_list(e.pool, acc.id, &ids).await?;
            let mut bindings = rows::bindings_for_list(e.pool, acc.id, &ids).await?;
            if !templates && !is_sa {
                // `find_all_in_site_admin` for the Site Admin registrations
                // (`MultiCache`: the null store in tests, the same rows otherwise),
                // after the account's own: `group_by(...).first` keeps the own
                let sa_ids: Vec<i64> = regs.iter().filter(|r| r.account_id == e.site_admin).map(|r| r.id).collect();
                if !sa_ids.is_empty() {
                    let sa_overlays = rows::overlays_for_list(e.pool, e.site_admin, &sa_ids).await?;
                    let sa_bindings = rows::site_admin_bindings_for_list(e.pool, e.site_admin, &sa_ids).await?;
                    for o in sa_overlays {
                        if !overlays.iter().any(|x| x.registration_id == o.registration_id) {
                            overlays.push(o);
                        }
                    }
                    for b in sa_bindings {
                        if !bindings.iter().any(|x| x.registration_id == b.registration_id) {
                            bindings.push(b);
                        }
                    }
                }
            }
            let mut overlay_by: HashMap<i64, OverlayRow> = HashMap::new();
            for o in overlays {
                overlay_by.entry(o.registration_id).or_insert(o);
            }
            let mut binding_by: HashMap<i64, BindingRow> = HashMap::new();
            for b in bindings {
                binding_by.entry(b.registration_id).or_insert(b);
            }
            let regs: Vec<RegistrationFull> = if templates {
                // `apply_database_sort`: run the exact SQL query (same joins, search WHERE, ORDER BY)
                let dr_update = sort == "status" && e.account_flag(e.site_admin, "lti_dr_registrations_update").await?;
                let order = rows::registration_ids_ordered(e.pool, acc.id, &sort, desc, dr_update, terms.as_deref()).await?;
                let mut by_id: HashMap<i64, RegistrationFull> = regs.into_iter().map(|r| (r.id, r)).collect();
                let mut ordered = Vec::with_capacity(order.len());
                for id in order {
                    if let Some(r) = by_id.remove(&id) {
                        ordered.push(r);
                    }
                }
                ordered
            } else {
                // `sort_registrations`: Ruby 3.4 glibc `qsort_r` `sort_by` on String/Time keys is stable,
                // followed by `.reverse` for `desc`.
                let deactivate = e.account_flag(acc.id, "lti_deactivate_registrations").await?;
                let mut keyed: Vec<(Key, RegistrationFull)> = Vec::with_capacity(regs.len());
                for r in regs {
                    let k = match sort.as_str() {
                        "name" => Key::S(lower(&Some(r.name.clone()))),
                        "nickname" => Key::S(lower(&r.admin_nickname)),
                        "updated" => Key::T(r.updated_at),
                        "installed" => Key::T(r.created_at),
                        "installed_by" => Key::S(lower(&r.created_by_name)),
                        "updated_by" => Key::S(lower(&r.updated_by_name)),
                        "on" if deactivate => Key::S(r.workflow_state.clone()),
                        "on" => Key::S(binding_by.get(&r.id).map_or(String::new(), |b| b.workflow_state.clone())),
                        // `lti_version` is constant "1.3"; unknown / `status` return nil: all tie
                        _ => Key::Nil,
                    };
                    keyed.push((k, r));
                }
                keyed.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("keys of one kind"));
                if desc {
                    keyed.reverse();
                }
                keyed.into_iter().map(|(_, r)| r).collect()
            };
            let total = regs.len();
            let per_page = e.call.params.get("per_page").map_or(15, api::paginate::ruby_to_i).clamp(1, api::paginate::MAX_PER_PAGE);
            let current = e.call.params.get("page").map_or(1, |p| i128::from(api::paginate::ruby_to_i(p)));
            let page = api::paginate::Page { current, per_page, total: total as i64 };
            let mut data = Vec::new();
            for r in page.slice(&regs) {
                let pending = pending_update(&e, &acc, r.id).await?;
                let l = load(&e, r.clone()).await?;
                data.push(registration_json(&e, &l, &acc, &inc, binding_by.get(&r.id), overlay_by.get(&r.id), pending).await?);
            }
            let base = format!("{}/api/v1/accounts/{}/lti_registrations", e.call.origin, raw);
            let link = page.link_header(&base, &e.call.params);
            Ok(api::with_link(e.call.json(json!({ "total": total, "data": data })), &link))
    })
    .await
}
