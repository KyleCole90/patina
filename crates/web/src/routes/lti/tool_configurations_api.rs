//! `Lti::ToolConfigurationsApiController`:
//! - `GET /api/lti/accounts/{account_id}/developer_keys/{developer_key_id}/tool_configuration`
//! - `GET /api/lti/courses/{course_id}/developer_keys/{developer_key_id}/tool_configuration`
//! - `POST /api/lti/accounts/{account_id}/developer_keys/tool_configuration`
//! - `PUT /api/lti/developer_keys/{developer_key_id}/tool_configuration`
//! - `DELETE /api/lti/developer_keys/{developer_key_id}/tool_configuration`

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::dev_keys_lti::{self, ImsRegistration};
use canvas_db::dev_keys_store::{self as dk_store, Binding, Key};
use canvas_db::lti_gates_rows as grows;
use canvas_db::lti_reg_rows::{self as reg_rows, ToolConfigFull};
use canvas_db::lti_rows::{self as db, AccountRow, CourseRow};
use chrono::{NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};

use super::deployments::{int_id, param};
use super::gates;
use super::reg_services::{self, CreateInput, UpdateInput};
use super::registrations::{apply_overlay_str, overlay_for};
use super::schema;
use super::{ContextKind, Env, Outcome, path_id};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};
use crate::canvas_http::{self, HttpError};
use crate::routes::dev_keys::{lti_config, scopes};

const GRANULAR_MANAGE_LTI: &[&str] = &["manage_lti_add", "manage_lti_edit", "manage_lti_delete"];
const DEPRECATED_RESOURCE_SELECTION_WARNING: &str =
    "Warning: the resource_selection placement is deprecated. Please use assignment_selection and/or link_selection instead.";

fn head(status: StatusCode) -> Response {
    let mut res = status.into_response();
    if status != StatusCode::NO_CONTENT {
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
    }
    res
}

/// `ContextExternalTool.find_custom_fields_from_string(str)`
fn find_custom_fields_from_string(s: Option<&str>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(s) = s else {
        return out;
    };
    for line in s.split(['\r', '\n']) {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('=');
        let key = parts.next().unwrap_or("");
        let val = parts.next();
        if let Some(v) = val {
            if !key.trim().is_empty() && !v.trim().is_empty() {
                out.insert(key.to_string(), Value::String(v.to_string()));
            }
        }
    }
    out
}

/// Ruby `Hash#deep_merge` (in place on `target`).
fn deep_merge(target: &mut Map<String, Value>, other: Map<String, Value>) {
    for (k, v) in other {
        match (target.get_mut(&k), v) {
            (Some(Value::Object(t_obj)), Value::Object(o_obj)) => deep_merge(t_obj, o_obj),
            (_, val) => {
                target.insert(k, val);
            }
        }
    }
}

/// `DeveloperKey.nondeleted.find(params[:developer_key_id])`
pub(super) async fn find_nondeleted_dk(e: &Env<'_>, raw: &str) -> Result<Option<Key>, Fallback> {
    let Some(id) = int_id(e, raw)? else {
        return Ok(None);
    };
    Ok(dk_store::find(e.pool, id).await?.filter(|k| k.workflow_state != "deleted"))
}

/// `developer_key.owner_account`: `developer_key.account || Account.site_admin`.
async fn owner_account(e: &Env<'_>, dk: &Key) -> Result<AccountRow, Fallback> {
    let id = dk.account_id.unwrap_or(e.site_admin);
    db::find_account(e.pool, id)
        .await?
        // `account_id` is a foreign key, and Site Admin always exists
        .ok_or(canvas_db::Error::RowNotFound.into())
}

async fn check_manage_dev_keys(e: &Env<'_>, acc: &AccountRow) -> Result<Option<Response>, Fallback> {
    if !e.grants_context(&ContextKind::Account(acc.clone()), "manage_developer_keys").await? {
        return Ok(Some(e.render(ApiError::Unauthorized)?));
    }
    if acc.id == e.site_admin
        && e.account_flag(e.site_admin, "modify_site_admin_developer_keys_permission").await?
        && !e.grants_account(e.site_admin, "modify_site_admin_developer_keys").await?
    {
        return Ok(Some(e.call.enc.render(
            StatusCode::FORBIDDEN,
            json!({ "errors": [{ "message": "You don't have permission to modify Site Admin developer keys" }] }),
        )));
    }
    Ok(None)
}

/// `developer_key.usable_in_context?(context)`.
pub(super) async fn usable_in_context(e: &Env<'_>, dk: &Key, ctx_account_id: i64, root_account_id: i64) -> Result<bool, Fallback> {
    if canvas_db::settings::get(e.pool, "dev_key_test_cluster_checks_enabled")
        .await?
        .is_some_and(|v| !v.trim().is_empty())
        && dk.test_cluster_only
        && std::env::var("CANVAS_TEST_CLUSTER").is_err()
    {
        return Ok(false);
    }
    if dk.is_lti_key && e.account_flag(root_account_id, "lti_deactivate_registrations").await? {
        return Ok(match dk.lti_registration_id {
            Some(id) => dev_keys_lti::registration(e.pool, id)
                .await?
                .is_some_and(|r| r.workflow_state == "active"),
            None => false,
        });
    }
    let chain = db::account_chain(e.pool, ctx_account_id).await?;
    let root_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
    let binding = dk_store::binding_for(e.pool, dk, e.site_admin, &root_first).await?;
    Ok(binding.is_some_and(|b| b.workflow_state == "on"))
}

/// `developer_key.tool_configuration` (`ims_registration.presence || referenced_tool_configuration`).
enum DevKeyToolConfig {
    Ims(ImsRegistration, String /* workflow_state */),
    Manual(ToolConfigFull),
}

async fn load_dk_tool_config(e: &Env<'_>, dk: &Key) -> Result<Option<DevKeyToolConfig>, Fallback> {
    if let Some((ims, ws)) = reg_rows::ims_for_dk(e.pool, dk.id).await? {
        return Ok(Some(DevKeyToolConfig::Ims(ims, ws)));
    }
    if let Some(tc) = reg_rows::tool_config_for_dk(e.pool, dk.id).await? {
        return Ok(Some(DevKeyToolConfig::Manual(tc)));
    }
    Ok(None)
}

impl DevKeyToolConfig {
    fn is_active(&self) -> bool {
        match self {
            DevKeyToolConfig::Ims(_, ws) => ws != "deleted",
            DevKeyToolConfig::Manual(tc) => tc.workflow_state != "deleted",
        }
    }
}

/// `developer_key_json(key, nil, nil, key.owner_account)` for `ToolConfigurationSerializer`.
async fn serialize_dk_for_tool_config(e: &Env<'_>, dk: &Key, owner: &AccountRow) -> Result<Value, Fallback> {
    let at = |t: NaiveDateTime| json!(api::json::time(Utc.from_utc_datetime(&t)));
    let global = |id: i64| e.shard * canvas_core::id::IDS_PER_SHARD + id;
    let chain = db::account_chain(e.pool, owner.id).await?;
    let root_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
    let binding: Option<Binding> = dk_store::binding_for(e.pool, dk, e.site_admin, &root_first).await?;
    let test_cluster_checks = canvas_db::settings::get(e.pool, "dev_key_test_cluster_checks_enabled")
        .await?
        .is_some_and(|v| !v.trim().is_empty());
    let has_ims = !dev_keys_lti::ims_for_key(e.pool, dk.id).await?.is_empty();
    let reg_ws = if dk.is_lti_key && e.account_flag(owner.id, "lti_deactivate_registrations").await? {
        match dk.lti_registration_id {
            Some(id) => Some(match dev_keys_lti::registration(e.pool, id).await? {
                Some(r) => json!(r.workflow_state),
                None => Value::Null,
            }),
            None => Some(Value::Null),
        }
    } else {
        None
    };

    let mut h = Map::new();
    h.insert("name".into(), json!(dk.name));
    h.insert("created_at".into(), at(dk.created_at));
    h.insert("email".into(), json!(dk.email));
    h.insert("user_id".into(), json!(dk.user_id));
    h.insert("user_name".into(), json!(dk.user_name));
    h.insert("icon_url".into(), json!(dk.icon_url));
    h.insert("notes".into(), json!(dk.notes));
    h.insert("workflow_state".into(), json!(dk.workflow_state));
    h.insert("scopes".into(), json!(scopes::parse(dk.scopes.as_deref())?));
    h.insert("require_scopes".into(), json!(dk.require_scopes));
    h.insert("client_credentials_audience".into(), json!(dk.client_credentials_audience));
    h.insert("lti_registration_id".into(), json!(dk.lti_registration_id));
    if test_cluster_checks {
        h.insert("test_cluster_only".into(), json!(dk.test_cluster_only));
    }
    // `developer_key_json(key, nil, nil, owner)`: `user.try(:id) == key.user_id` is true iff `key.user_id.is_none()`.
    if dk.user_id.is_none() {
        h.insert("api_key".into(), json!(dk.api_key));
        h.insert("redirect_uri".into(), json!(dk.redirect_uri));
        h.insert("redirect_uris".into(), json!(dk.redirect_uris.join("\n")));
        h.insert("access_token_count".into(), json!(dk.access_token_count));
        h.insert("last_used_at".into(), dk.last_used_at.map_or(Value::Null, at));
        h.insert("unified_tool_id".into(), json!(dk.unified_tool_id));
        h.insert("vendor_code".into(), json!(dk.vendor_code));
        let jwk = dk
            .public_jwk
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or(Value::Null);
        h.insert("public_jwk".into(), jwk);
        h.insert("public_jwk_url".into(), json!(dk.public_jwk_url));
        h.insert("allow_includes".into(), json!(dk.allow_includes));
    }
    if let Some(b) = binding {
        h.insert(
            "developer_key_account_binding".into(),
            json!({
                "id": global(b.id),
                "account_id": global(b.account_id),
                "developer_key_id": global(b.developer_key_id),
                "workflow_state": b.workflow_state,
                "account_owns_binding": b.account_id == owner.id,
            }),
        );
    }
    if let Some(ws) = reg_ws {
        h.insert("lti_registration_workflow_state".into(), ws);
    }
    h.insert("account_name".into(), json!(dk.account_name));
    h.insert("visible".into(), json!(dk.visible));
    h.insert("is_lti_key".into(), json!(dk.is_lti_key));
    h.insert("is_lti_registration".into(), json!(has_ims));
    h.insert("id".into(), json!(global(dk.id)));
    Ok(Value::Object(h))
}

/// `Lti::Registration#canvas_configuration(context:)` with overlay applied.
pub(crate) async fn canvas_configuration_for(e: &Env<'_>, reg_id: i64, ctx_root_id: i64) -> Result<Value, Fallback> {
    // `lti_registration` (any state); `reg_id` is a foreign key
    let reg = canvas_db::lti_reg_rows::registration_full_any_state(e.pool, reg_id)
        .await?
        .ok_or(canvas_db::Error::RowNotFound)?;
    let ims = dev_keys_lti::ims_for_registration(e.pool, reg_id).await?;
    let mut internal = if let Some(i) = ims.first() {
        lti_config::internal_lti_configuration(i)?
    } else if let Some(m) = dev_keys_lti::manual_configuration(e.pool, reg_id).await? {
        lti_config::manual_internal_lti_configuration(&m)
    } else {
        Map::new()
    };
    let ov = overlay_for(e, reg_id, reg.account_id, ctx_root_id).await?;
    if let Some(ov) = ov {
        internal = apply_overlay_str(&ov.data, internal)?;
    }
    lti_config::from_internal(internal)
}

async fn canvas_configuration_from_manual(
    e: &Env<'_>,
    reg_id: i64,
    ctx_root_id: i64,
    tc: &ToolConfigFull,
) -> Result<Value, Fallback> {
    // `lti_registration` (any state); `reg_id` is a foreign key
    let reg = canvas_db::lti_reg_rows::registration_full_any_state(e.pool, reg_id)
        .await?
        .ok_or(canvas_db::Error::RowNotFound)?;
    let m = dev_keys_lti::ManualConfiguration {
        title: tc.title.clone(),
        description: tc.description.clone(),
        domain: tc.domain.clone(),
        tool_id: tc.tool_id.clone(),
        privacy_level: tc.privacy_level.clone(),
        target_link_uri: tc.target_link_uri.clone(),
        oidc_initiation_url: tc.oidc_initiation_url.clone(),
        oidc_initiation_urls: Some(tc.oidc_initiation_urls.clone()),
        public_jwk_url: tc.public_jwk_url.clone(),
        public_jwk: tc.public_jwk.clone(),
        custom_fields: Some(tc.custom_fields.clone()),
        scopes: Some(tc.scopes.clone()),
        redirect_uris: Some(tc.redirect_uris.clone()),
        launch_settings: Some(tc.launch_settings.clone()),
        placements: Some(tc.placements.clone()),
    };
    let mut internal = lti_config::manual_internal_lti_configuration(&m);
    let ov = overlay_for(e, reg_id, reg.account_id, ctx_root_id).await?;
    if let Some(ov) = ov {
        internal = apply_overlay_str(&ov.data, internal)?;
    }
    lti_config::from_internal(internal)
}

/// `Lti::ToolConfigurationSerializer.new(tc, include_warnings:).as_json`.
async fn serialize_tool_configuration(
    e: &Env<'_>,
    tc: &ToolConfigFull,
    dk: &Key,
    owner: &AccountRow,
    include_warnings: bool,
) -> Result<Value, Fallback> {
    let at = |t: NaiveDateTime| json!(api::json::time(Utc.from_utc_datetime(&t)));
    let parse = |s: &str| serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
    let parse_opt = |s: &Option<String>| s.as_deref().map(parse).unwrap_or(Value::Null);
    let reg_id = tc.lti_registration_id.or(dk.lti_registration_id).ok_or(Fallback::nil_method("canvas_configuration"))?;
    let settings = canvas_configuration_from_manual(e, reg_id, owner.resolved_root_id(), tc).await?;

    let placements_val = parse(&tc.placements);
    let mut inner = Map::new();
    inner.insert("id".into(), json!(tc.id));
    inner.insert("developer_key_id".into(), json!(tc.developer_key_id));
    inner.insert("created_at".into(), at(tc.created_at));
    inner.insert("updated_at".into(), at(tc.updated_at));
    inner.insert("disabled_placements".into(), json!(tc.disabled_placements));
    inner.insert("privacy_level".into(), json!(tc.privacy_level));
    inner.insert("unified_tool_id".into(), json!(tc.unified_tool_id));
    inner.insert("lti_registration_id".into(), json!(tc.lti_registration_id));
    inner.insert("title".into(), json!(tc.title));
    inner.insert("description".into(), json!(tc.description));
    inner.insert("target_link_uri".into(), json!(tc.target_link_uri));
    inner.insert("domain".into(), json!(tc.domain));
    inner.insert("tool_id".into(), json!(tc.tool_id));
    inner.insert("public_jwk_url".into(), json!(tc.public_jwk_url));
    inner.insert("oidc_initiation_url".into(), json!(tc.oidc_initiation_url));
    inner.insert("oidc_initiation_urls".into(), parse(&tc.oidc_initiation_urls));
    inner.insert("custom_fields".into(), parse(&tc.custom_fields));
    inner.insert("launch_settings".into(), parse(&tc.launch_settings));
    inner.insert("placements".into(), placements_val.clone());
    inner.insert("public_jwk".into(), parse_opt(&tc.public_jwk));
    inner.insert("scopes".into(), json!(tc.scopes));
    inner.insert("redirect_uris".into(), json!(tc.redirect_uris));
    inner.insert("workflow_state".into(), json!(tc.workflow_state));
    inner.insert("settings".into(), settings);

    let mut out = Map::new();
    out.insert("tool_configuration".into(), Value::Object(inner));
    out.insert("developer_key".into(), serialize_dk_for_tool_config(e, dk, owner).await?);
    if include_warnings {
        let mut warnings = Vec::new();
        if let Value::Array(arr) = &placements_val {
            if arr.iter().any(|p| p.get("placement").and_then(Value::as_str) == Some("resource_selection")) {
                warnings.push(Value::String(DEPRECATED_RESOURCE_SELECTION_WARNING.to_string()));
            }
        }
        out.insert("warning_message".into(), Value::Array(warnings));
    }
    Ok(Value::Object(out))
}

fn tool_configuration_redirect_uris(e: &Env<'_>) -> Option<Vec<String>> {
    let Some(Param::Hash(dk)) = e.call.params.value("developer_key") else {
        return None;
    };
    match dk.get("redirect_uris") {
        Some(Param::Str(s)) => Some(s.split_whitespace().map(str::to_string).collect()),
        Some(Param::List(l)) => Some(l.iter().filter_map(|item| item.text().map(str::to_string)).collect()),
        _ => None,
    }
}

fn developer_key_params_from(e: &Env<'_>) -> Result<Map<String, Value>, Fallback> {
    let mut out = Map::new();
    let Some(Param::Hash(dk)) = e.call.params.value("developer_key") else {
        return Ok(out);
    };
    for key in ["name", "email", "notes", "client_credentials_audience"] {
        if let Some(v) = dk.get(key) {
            if let Some(s) = v.text() {
                out.insert(key.into(), Value::String(s.to_string()));
            } else if matches!(v, Param::Null) {
                out.insert(key.into(), Value::Null);
            }
        }
    }
    if let Some(v) = dk.get("test_cluster_only") {
        match v {
            Param::Bool(b) => {
                out.insert("test_cluster_only".into(), Value::Bool(*b));
            }
            Param::Null => {
                out.insert("test_cluster_only".into(), Value::Null);
            }
            v => {
                if let Some(s) = v.text() {
                    let b = !matches!(s, "" | "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF");
                    out.insert("test_cluster_only".into(), Value::Bool(b));
                }
            }
        }
    }
    if let Some(Param::List(scopes)) = dk.get("scopes") {
        let arr: Vec<Value> = scopes.iter().filter_map(|v| v.text().map(|s| Value::String(s.to_string()))).collect();
        out.insert("scopes".into(), Value::Array(arr));
    }
    Ok(out)
}

fn build_configuration_params(
    settings: &Map<String, Value>,
    redirect_uris: Option<Vec<String>>,
    default_target_redirect: bool,
    privacy_level: Option<String>,
    disabled_placements: &[String],
) -> Result<Map<String, Value>, Fallback> {
    let converted = schema::from_lti_configuration(settings).map_err(crate::api::raised::before_write)?;
    let mut cfg = Map::new();
    let ruris = match redirect_uris {
        Some(v) if !v.is_empty() => Some(Value::Array(v.into_iter().map(Value::String).collect())),
        _ if default_target_redirect => Some(Value::Array(vec![settings.get("target_link_uri").cloned().unwrap_or(Value::Null)])),
        _ => None,
    };
    if let Some(r) = ruris {
        cfg.insert("redirect_uris".into(), r);
    }
    if let Some(pl) = privacy_level {
        cfg.insert("privacy_level".into(), Value::String(pl));
    }
    for (k, v) in converted {
        cfg.insert(k, v);
    }
    cfg.retain(|_, v| !v.is_null());
    if !disabled_placements.is_empty() {
        if let Some(Value::Array(pls)) = cfg.get_mut("placements") {
            for p in pls {
                if let Value::Object(po) = p {
                    if po.get("placement").and_then(Value::as_str).is_some_and(|n| disabled_placements.iter().any(|d| d == n)) {
                        po.insert("enabled".into(), Value::Bool(false));
                    }
                }
            }
        }
    }
    Ok(cfg)
}

fn extract_disabled_placements(tc: &indexmap::IndexMap<String, Param>) -> Vec<String> {
    match tc.get("disabled_placements") {
        Some(Param::List(l)) => l.iter().filter_map(|v| v.text().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

pub async fn show_account(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = gates::require_login(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(param(&p, "account_id"))?).await? else {
            return e.render(ApiError::NotFound);
        };
        let root_id = acc.resolved_root_id();
        show_in_context(&e, ContextKind::Account(acc), root_id, param(&p, "developer_key_id")).await
    })
    .await
}

pub async fn show_course(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = gates::require_login(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(param(&p, "course_id"))?)?;
        let Some(c): Option<CourseRow> = db::find_course(e.pool, cid).await?.filter(|c| c.workflow_state != "deleted") else {
            return e.render(ApiError::NotFound);
        };
        let root_id = c.root_account_id;
        show_in_context(&e, ContextKind::Course(c), root_id, param(&p, "developer_key_id")).await
    })
    .await
}

async fn show_in_context(e: &Env<'_>, ctx: ContextKind, root_id: i64, raw_dk_id: &str) -> Outcome {
    let Some(dk) = find_nondeleted_dk(e, raw_dk_id).await? else {
        return e.render(ApiError::NotFound);
    };
    let ctx_account_id = match &ctx {
        ContextKind::Account(a) => a.id,
        ContextKind::Course(c) => c.account_id,
    };
    if !usable_in_context(e, &dk, ctx_account_id, root_id).await? {
        return Ok(head(StatusCode::UNAUTHORIZED));
    }
    let mut has_lti = false;
    for perm in GRANULAR_MANAGE_LTI {
        if e.grants_context(&ctx, perm).await? {
            has_lti = true;
            break;
        }
    }
    if !has_lti {
        return Ok(head(StatusCode::UNAUTHORIZED));
    }
    let Some(tc) = load_dk_tool_config(e, &dk).await?.filter(DevKeyToolConfig::is_active) else {
        return Ok(head(StatusCode::NOT_FOUND));
    };
    match tc {
        DevKeyToolConfig::Ims(ims, _) => {
            let reg_id = ims.lti_registration_id.or(dk.lti_registration_id).ok_or(Fallback::nil_method("canvas_configuration"))?;
            let settings = canvas_configuration_for(e, reg_id, root_id).await?;
            Ok(e.call.json(json!({ "tool_configuration": { "settings": settings } })))
        }
        DevKeyToolConfig::Manual(manual) => {
            let owner = owner_account(e, &dk).await?;
            Ok(e.call.json(serialize_tool_configuration(e, &manual, &dk, &owner, false).await?))
        }
    }
}

pub async fn create(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = gates::require_login(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(param(&p, "account_id"))?).await? else {
            return e.render(ApiError::NotFound);
        };
        // `before_action :require_settings_or_url` runs BEFORE `require_manage_developer_keys`
        let tc_hash = match e.call.params.require("tool_configuration") {
            Ok(Param::Hash(h)) => h,
            // `params.require(:tool_configuration).permit(...)`
            Ok(other) => return Err(Fallback::no_method_on("permit", other)),
            Err(err) => return e.render(err),
        };
        let custom_fields = find_custom_fields_from_string(tc_hash.get("custom_fields").and_then(Param::text));
        let settings_url = tc_hash.get("settings_url").and_then(Param::text).filter(|s| !s.trim().is_empty());
        let raw_settings = tc_hash.get("settings").filter(|v| !v.blank());
        let mut settings: Map<String, Value> = if let (Some(url), None) = (settings_url, raw_settings) {
            let url = crate::ruby_uri::http_url(url).map_err(|(class, message)| Fallback::raised(class, message))?;
            match canvas_http::get_full(&url, 3, e.call.ctx.app.test_mode).await {
                Ok(resp) => {
                    let ct = resp.header("content-type").ok_or_else(|| Fallback::nil_method("include?"))?;
                    if !ct.contains("application/json") {
                        return Ok(api::error::record_invalid(
                            e.call,
                            &[("configuration_url", "Content type must be \"application/json\"", "Content type must be \"application/json\"")],
                        ));
                    }
                    if !(200..300).contains(&resp.status) {
                        let msg = StatusCode::from_u16(resp.status)
                            .ok()
                            .and_then(|s| s.canonical_reason())
                            .unwrap_or("Error");
                        return Ok(api::error::record_invalid(e.call, &[("configuration_url", msg, msg)]));
                    }
                    // `JSON.parse(response.body).with_indifferent_access`
                    match super::reg_services::parse_json(&resp.body) {
                        Ok(Value::Object(m)) => m,
                        Ok(other) => {
                            return Err(Fallback::raised(
                                "NoMethodError",
                                format!("undefined method 'with_indifferent_access' for {}", super::schema::receiver(&other)),
                            ));
                        }
                        Err(msg) => return Err(Fallback::raised("JSON::ParserError", msg)),
                    }
                }
                Err(HttpError::OpenTimeout | HttpError::ReadTimeout) => {
                    let msg = "Could not retrieve settings, the server response timed out.";
                    return Ok(api::error::record_invalid(e.call, &[("configuration_url", msg, msg)]));
                }
                Err(err) => return Err(super::ims_services::http_error(&err, &url)),
            }
        } else if let Some(Param::Hash(sh)) = raw_settings {
            match Param::Hash(sh.clone()).to_json() {
                Value::Object(m) => m,
                _ => unreachable!("a hash param is an object"),
            }
        } else {
            return Ok(e.call.enc.render(StatusCode::BAD_REQUEST, json!({ "message": "Configuration must be present" })));
        };
        let mut mcf = Map::new();
        mcf.insert("custom_fields".into(), Value::Object(custom_fields));
        deep_merge(&mut settings, mcf);
        if settings.is_empty() {
            return Ok(e.call.enc.render(StatusCode::BAD_REQUEST, json!({ "message": "Configuration must be present" })));
        }

        if let Some(res) = check_manage_dev_keys(&e, &acc).await? {
            return Ok(res);
        }

        let dk_params = developer_key_params_from(&e)?;
        let redirect_uris = tool_configuration_redirect_uris(&e);
        let privacy_level = tc_hash.get("privacy_level").and_then(Param::text).map(str::to_string);
        let disabled_placements = extract_disabled_placements(tc_hash);
        let configuration_params = build_configuration_params(&settings, redirect_uris, true, privacy_level, &disabled_placements)?;

        let name = dk_params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Unnamed tool")
            .to_string();
        let user_id = e.user_id().expect("require_login");
        let input = CreateInput {
            name,
            admin_nickname: None,
            vendor: None,
            description: None,
            workflow_state: None,
            lock_deploying: true,
            unified_tool_id: None,
            configuration: configuration_params,
            overlay: None,
            developer_key_params: dk_params,
        };
        let (reg_id, placements, custom_fields_val) = match reg_services::create_registration(&e, &acc, user_id, input).await? {
            Ok(c) => c,
            Err(invalid) => return Ok(invalid.render(e.call)),
        };
        let mut tc = reg_rows::tool_config_for_registration(e.pool, reg_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        tc.placements = Value::Array(placements).to_string();
        tc.custom_fields = custom_fields_val.to_string();
        let dk_id = tc.developer_key_id.ok_or(Fallback::AFTER_WRITE)?;
        let dk = dk_store::find(e.pool, dk_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        let body = serialize_tool_configuration(&e, &tc, &dk, &acc, true)
            .await
            .map_err(Fallback::after_write)?;
        Ok(e.call.json(body))
    })
    .await
}

pub async fn update(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = gates::require_login(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(dk) = find_nondeleted_dk(&e, param(&p, "developer_key_id")).await? else {
            return e.render(ApiError::NotFound);
        };
        let owner = owner_account(&e, &dk).await?;
        if let Some(res) = check_manage_dev_keys(&e, &owner).await? {
            return Ok(res);
        }
        if load_dk_tool_config(&e, &dk).await?.filter(DevKeyToolConfig::is_active).is_none() {
            return Ok(head(StatusCode::NOT_FOUND));
        }

        let tc_hash = match e.call.params.require("tool_configuration") {
            Ok(Param::Hash(h)) => h,
            // `params.require(:tool_configuration).permit(...)`
            Ok(other) => return Err(Fallback::no_method_on("permit", other)),
            Err(err) => return e.render(err),
        };
        let custom_fields = find_custom_fields_from_string(tc_hash.get("custom_fields").and_then(Param::text));
        let mut settings = match tc_hash.get("settings") {
            Some(Param::Hash(sh)) => match Param::Hash(sh.clone()).to_json() {
                Value::Object(m) => m,
                _ => unreachable!("a hash param is an object"),
            },
            // `[:settings]&.to_unsafe_h`, then `from_lti_configuration(nil)`
            None | Some(Param::Null) => return Err(Fallback::nil_method("deep_symbolize_keys")),
            Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
        };
        let mut mcf = Map::new();
        mcf.insert("custom_fields".into(), Value::Object(custom_fields));
        deep_merge(&mut settings, mcf);

        let dk_params = developer_key_params_from(&e)?;
        let redirect_uris = tool_configuration_redirect_uris(&e);
        let privacy_level = tc_hash.get("privacy_level").and_then(Param::text).map(str::to_string);
        let disabled_placements = extract_disabled_placements(tc_hash);
        let configuration_params = build_configuration_params(&settings, redirect_uris, false, privacy_level, &disabled_placements)?;

        // `Lti::Registration.active.find(developer_key.lti_registration_id)`
        let reg = match dk.lti_registration_id {
            Some(id) => grows::active_registration_full(e.pool, id).await?,
            None => None,
        };
        let Some(reg) = reg else {
            return e.render(ApiError::NotFound);
        };
        let mut reg_params = Map::new();
        let name = dk_params.get("name").and_then(Value::as_str).unwrap_or("Unnamed tool");
        reg_params.insert("name".into(), Value::String(name.to_string()));
        let comment = e.call.params.value("comment").and_then(Param::text).map(str::to_string);
        let user_id = e.user_id().expect("require_login");

        let input = UpdateInput {
            reg_params,
            config_params: Some(configuration_params),
            overlay_params: None,
            dev_key_params: dk_params,
            comment,
        };
        if let Err(invalid) = reg_services::update_registration(&e, &owner, &reg, Some(user_id), input).await? {
            return Ok(invalid.render(e.call));
        }

        let tc = reg_rows::tool_config_for_registration(e.pool, reg.id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        let updated_dk = dk_store::find(e.pool, dk.id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        let body = serialize_tool_configuration(&e, &tc, &updated_dk, &owner, true)
            .await
            .map_err(Fallback::after_write)?;
        Ok(e.call.json(body))
    })
    .await
}

pub async fn destroy(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = gates::require_login(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(dk) = find_nondeleted_dk(&e, param(&p, "developer_key_id")).await? else {
            return e.render(ApiError::NotFound);
        };
        let owner = owner_account(&e, &dk).await?;
        if let Some(res) = check_manage_dev_keys(&e, &owner).await? {
            return Ok(res);
        }
        let Some(tc) = load_dk_tool_config(&e, &dk).await?.filter(DevKeyToolConfig::is_active) else {
            return Ok(head(StatusCode::NOT_FOUND));
        };
        let now = e.call.ctx.clock.now_naive();
        match tc {
            DevKeyToolConfig::Ims(ims, _) => {
                reg_rows::soft_delete_ims_by_id(e.pool, ims.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            DevKeyToolConfig::Manual(manual) => {
                reg_rows::soft_delete_tool_config_by_id(e.pool, manual.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        Ok(head(StatusCode::NO_CONTENT))
    })
    .await
}
