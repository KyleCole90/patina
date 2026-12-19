//! The part of `routes::lti::reg_services` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/reg_services.rs.

use canvas_core::id::IDS_PER_SHARD;
use canvas_db::lti_gates_rows as grows;
use canvas_db::lti_gates_rows::RegistrationFull;
use canvas_db::lti_reg_rows as reg_rows;
use canvas_db::lti_rows::{self as db, AccountRow};
use canvas_jobs::ruby::{self as rjob, RubyJob, RubyOptions};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::Env;
use crate::api::Fallback;
use crate::routes::auth::redis_client::RedisClient;

/// Clear `MultiCache` keys in Redis for a Site Admin registration/developer key.
/// In `test_mode`, Rails uses `NullStore`, so this is a no-op.
pub fn clear_multi_cache_for_reg(
    test_mode: bool,
    shard: i64,
    reg_id: i64,
    dk_id: i64,
    vendor_code: Option<&str>,
    is_site_admin: bool,
) {
    if test_mode || !is_site_admin {
        return;
    }
    let Ok(mut r) = RedisClient::connect(test_mode) else { return };
    let reg_gid = canvas_db::shards::global_id(shard, reg_id);
    let dk_gid = canvas_db::shards::global_id(shard, dk_id);
    let keys: Vec<String> = vec![
        format!("lti_registration/{reg_gid}"),
        format!("lti_registration_overlay/{reg_gid}"),
        format!("lti_registration_account_binding/{reg_gid}"),
        format!("developer_key/{dk_gid}"),
    ];
    for k in &keys {
        let _ = r.cmd(&["DEL", k]);
    }
    if let Some(vc) = vendor_code.filter(|s| !s.is_empty()) {
        let k = format!("developer_key_vendor_code/{vc}");
        let _ = r.cmd(&["DEL", &k]);
    }
}

/// Invalidate `Lti::NavigationCache` key in Redis (no-op in `test_mode`).
pub fn invalidate_navigation_cache(
    test_mode: bool,
    shard: i64,
    account_id: i64,
    updated_at: NaiveDateTime,
) {
    if test_mode {
        return;
    }
    let Ok(mut r) = RedisClient::connect(test_mode) else { return };
    let acct_gid = canvas_db::shards::global_id(shard, account_id);
    let ts = updated_at.and_utc().timestamp();
    let k = format!("lti_navigation_cache/{acct_gid}/{ts}");
    let _ = r.cmd(&["DEL", &k]);
}

/// `ActiveRecord::RecordInvalid` from `create!` or `save!`: the record's
/// errors in the order `errors.add` ran, as (attribute, message, type).
/// `rescue_action_in_api` renders it 422 with no `ErrorReport`.
#[derive(Debug)]
pub struct Invalid(pub Vec<(&'static str, String, String)>);

impl Invalid {
    /// `Api::Errors::Reporter.to_hash`.
    pub fn to_hash(&self) -> Value {
        let list: Vec<Value> = self
            .0
            .iter()
            .map(|(a, m, t)| json!({ "field": if *a == "base" { Value::Null } else { json!(a) }, "message": m, "error_code": t }))
            .collect();
        json!({ "errors": list })
    }

    pub fn render(&self, call: &crate::api::Call) -> axum::response::Response {
        call.error(crate::api::ApiError::Json(axum::http::StatusCode::UNPROCESSABLE_ENTITY, self.to_hash()))
    }
}
pub const ROOT_KEYS: &[&str] = &[
    "title",
    "description",
    "custom_fields",
    "target_link_uri",
    "oidc_initiation_url",
    "domain",
    "privacy_level",
];
pub const LAUNCH_SETTINGS_KEYS: &[&str] = &[
    "message_settings",
    "custom_fields",
    "icon_url",
    "target_link_uri",
];

pub fn no_method(method: &str, v: &Value) -> Fallback {
    Fallback::raised(
        "NoMethodError",
        format!("undefined method '{method}' for {}", super::schema::receiver(v)),
    )
}

/// Ruby's `to_s` of a JSON value, as string interpolation prints it.
pub fn ruby_to_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Number(n) => crate::api::params::ruby_num_to_s(&n.to_string()),
        other => super::schema::ruby_s(other),
    }
}

/// `Lti::Overlay.apply_to(overlay, internal_config)`.
pub fn apply_overlay(
    overlay: Option<&Map<String, Value>>,
    mut config: Map<String, Value>,
) -> Result<Map<String, Value>, Fallback> {
    let Some(overlay) = overlay.filter(|o| !o.is_empty()) else {
        return Ok(config);
    };
    for k in ROOT_KEYS {
        if let Some(v) = overlay.get(*k) {
            config.insert((*k).to_string(), v.clone());
        }
    }
    if let Value::Object(ls) = config.entry("launch_settings").or_insert_with(|| Value::Object(Map::new())) {
        for k in LAUNCH_SETTINGS_KEYS {
            if let Some(v) = overlay.get(*k) {
                ls.insert((*k).to_string(), v.clone());
            }
        }
    }
    let disabled_scopes = overlay
        .get("disabled_scopes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Value::Array(scopes_arr) = config.entry("scopes").or_insert_with(|| Value::Array(Vec::new())) {
        scopes_arr.retain(|s| !disabled_scopes.contains(s));
        let mut seen: Vec<Value> = Vec::new();
        scopes_arr.retain(|s| {
            if seen.contains(s) {
                false
            } else {
                seen.push(s.clone());
                true
            }
        });
    }
    let placement_overlays = overlay.get("placements").and_then(Value::as_object);
    if let Value::Array(placements) = config.entry("placements").or_insert_with(|| Value::Array(Vec::new())) {
        for p in placements.iter_mut() {
            let Some(p) = p.as_object_mut() else { continue };
            let Some(name) = p.get("placement").and_then(Value::as_str).map(str::to_string) else { continue };
            if let Some(Value::Object(o)) = placement_overlays.and_then(|m| m.get(&name)) {
                p.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        if let Some(Value::Array(names)) = overlay.get("disabled_placements") {
            for name in names {
                if let Some(m) = placements.iter_mut().find_map(|p| match p {
                    Value::Object(m) if m.get("placement") == Some(name) => Some(m),
                    _ => None,
                }) {
                    m.insert("enabled".into(), Value::Bool(false));
                }
            }
        }
    }
    config.retain(|_, v| !v.is_null());
    Ok(config)
}

pub fn dk_manage_job(
    dk_id: i64,
    dk_account_id: Option<i64>,
    method: &str,
    affected_account_id: Option<i64>,
    site_admin: i64,
    now: NaiveDateTime,
    shard: i64,
) -> (RubyJob, RubyOptions) {
    let owner_global = dk_account_id.map(|id| if id >= IDS_PER_SHARD { id } else { canvas_db::shards::global_id(shard, id) });
    let shard_opt = rjob::shard_id_from_default(shard);
    let ts = now.and_utc().timestamp();
    match affected_account_id {
        None => rjob::developer_key_manage_external_tools_multi_shard(dk_id, owner_global, method, None, ts, shard_opt),
        Some(a) if a == site_admin => {
            rjob::developer_key_manage_external_tools_multi_shard(dk_id, owner_global, method, Some(a), ts, shard_opt)
        }
        Some(a) => rjob::developer_key_manage_external_tools(dk_id, owner_global, method, a, ts, shard_opt),
    }
}

pub fn normalize_sizes_in_map(m: &mut Map<String, Value>) -> Result<(), Fallback> {
    for k in ["selection_width", "selection_height"] {
        if let Some(v) = m.get(k) {
            if !matches!(v, Value::Null | Value::Bool(false)) {
                let n = match v {
                    Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)).unwrap_or(0),
                    Value::String(s) => crate::api::paginate::ruby_to_i(s),
                    _ => return Err(no_method("to_i", v)),
                };
                m.insert(k.into(), json!(n));
            }
        }
    }
    Ok(())
}

// ============================================================================
// Service 5: Lti::Registration#destroy
// ============================================================================

pub async fn destroy_registration(e: &Env<'_>, acc: &AccountRow, reg: &RegistrationFull) -> Result<Result<(), Invalid>, Fallback> {
    let templates = e.account_flag(acc.resolved_root_id(), "lti_registrations_templates").await?;
    let parts = grows::registration_parts(e.pool, reg.id).await?;
    let dk = match parts.developer_keys.first().copied() {
        Some(id) => reg_rows::developer_key_full(e.pool, id).await?,
        None => None,
    };
    let dkabs = match &dk {
        Some(d) if reg.template_registration_id.is_none() => reg_rows::active_dkabs_for_key(e.pool, d.id).await?,
        _ => Vec::new(),
    };
    let deployments = reg_rows::deployment_ids_for_reg(e.pool, reg.id, templates).await?;
    let mut planned_destroys = Vec::with_capacity(deployments.len());
    for (dep_id, _, _) in &deployments {
        let Some(tool) = db::find_external_tool(e.pool, *dep_id).await? else {
            continue;
        };
        match super::deployment_writes::plan_tool_destroy(e, &tool).await? {
            Ok(plan) => planned_destroys.push(plan),
            Err(invalid) => return Ok(Err(invalid)),
        }
    }
    let shard = canvas_db::default_shard_id(e.pool).await?;
    let now = e.call.ctx.clock.now_naive();

    let mut tx = e.pool.begin().await?;
    reg_rows::soft_delete_tool_configs_for_reg(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;
    reg_rows::soft_delete_ims_for_reg(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;

    let mut jobs = Vec::new();
    if reg.template_registration_id.is_none() {
        if let Some(ref d) = dk {
            for (dkab_id, dkab_account_id) in &dkabs {
                reg_rows::soft_delete_dkab(&mut *tx, *dkab_id, now)
                    .await
                    .map_err(Fallback::after_write)?;
                if d.has_tool_configuration {
                    jobs.push(dk_manage_job(
                        d.id,
                        d.account_id,
                        "disable_tools_on_active_shard!",
                        Some(*dkab_account_id),
                        e.site_admin,
                        now,
                        shard,
                    ));
                }
            }
            if d.workflow_state != "deleted" {
                reg_rows::soft_delete_developer_key(&mut *tx, d.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
                if d.has_tool_configuration {
                    jobs.push(dk_manage_job(
                        d.id,
                        d.account_id,
                        "destroy_tools_from_active_shard!",
                        d.account_id,
                        e.site_admin,
                        now,
                        shard,
                    ));
                }
            }
        }
    }

    reg_rows::soft_delete_reg_bindings_for_reg(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;

    for d in &planned_destroys {
        super::deployment_writes::write_tool_destroy(&mut *tx, d, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    reg_rows::soft_delete_registration(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;

    for (job, opts) in &jobs {
        rjob::enqueue(&mut *tx, job, opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;

    for d in &planned_destroys {
        super::deployment_writes::touch_after_tool_destroy(e, d, now).await?;
    }
    if let Some(ref d) = dk {
        clear_multi_cache_for_reg(
            e.call.ctx.app.test_mode,
            shard,
            reg.id,
            d.id,
            d.vendor_code.as_deref(),
            acc.id == e.site_admin || reg.account_id == e.site_admin,
        );
    }
    Ok(Ok(()))
}

// ============================================================================
// Lti::AccountBindingService (inside transaction)
// ============================================================================

/// `Lti::AccountBindingService.resolve_workflow_state`: `(binding,
/// registration)`.
pub fn resolve_workflow_state(s: &str) -> Option<(&'static str, &'static str)> {
    match s {
        "on" | "active" => Some(("on", "active")),
        "off" | "inactive" => Some(("off", "inactive")),
        "allow" => Some(("allow", "active")),
        _ => None,
    }
}

pub struct AccountBindingResult {
    pub rab_id: i64,
    pub jobs: Vec<(RubyJob, RubyOptions)>,
}

/// `Lti::AccountBindingService#call` inside the caller's transaction; the
/// jobs it returns are enqueued by the caller before commit.
#[allow(clippy::too_many_arguments)]
pub async fn run_account_binding_tx(
    tx: &mut canvas_db::PgConnection,
    reg_id: i64,
    reg_account_id: i64,
    reg_workflow_state: &str,
    dk_id: i64,
    dk_account_id: Option<i64>,
    dk_has_tool_config: bool,
    account: &AccountRow,
    site_admin: i64,
    user_id: Option<i64>,
    workflow_state: &str,
    overwrite_created_by: bool,
    now: NaiveDateTime,
    shard: i64,
) -> Result<AccountBindingResult, canvas_db::Error> {
    let mut jobs = Vec::new();
    let root_id = account.resolved_root_id();

    // 1. update_registration (only when registration.account == account)
    if reg_account_id == account.id {
        if let Some((_, target_reg_state)) = resolve_workflow_state(workflow_state) {
            if reg_workflow_state != target_reg_state {
                reg_rows::update_registration_workflow_state(&mut *tx, reg_id, target_reg_state, Some(user_id), now).await?;
            }
        }
    }

    // 2. bind_to_registration
    let rab_id = match reg_rows::find_reg_binding(&mut *tx, reg_id, account.id).await? {
        Some(existing) => {
            let created_by = if overwrite_created_by { user_id } else { existing.created_by_id };
            reg_rows::update_reg_binding(&mut *tx, existing.id, created_by, user_id, workflow_state, now).await?;
            existing.id
        }
        None => {
            reg_rows::insert_reg_binding(&mut *tx, reg_id, account.id, root_id, user_id, user_id, workflow_state, now).await?
        }
    };

    // 3. bind_to_developer_key
    let dkab_id = match reg_rows::find_dkab_for(&mut *tx, dk_id, account.id).await? {
        Some(existing) => {
            reg_rows::set_reg_binding_dkab_id(&mut *tx, rab_id, existing.id, now).await?;
            let changed = existing.workflow_state != workflow_state;
            if changed {
                reg_rows::update_dkab_state(&mut *tx, existing.id, workflow_state, now).await?;
                if dk_has_tool_config {
                    let method = match workflow_state {
                        "off" | "deleted" => Some("disable_tools_on_active_shard!"),
                        "on" => Some("enable_tools_on_active_shard!"),
                        "allow" => Some("restore_tools_on_active_shard!"),
                        _ => None,
                    };
                    if let Some(m) = method {
                        jobs.push(dk_manage_job(dk_id, dk_account_id, m, Some(account.id), site_admin, now, shard));
                    }
                }
            }
            existing.id
        }
        None => {
            let new_id = reg_rows::insert_dkab(&mut *tx, dk_id, account.id, root_id, workflow_state, now).await?;
            reg_rows::set_reg_binding_dkab_id(&mut *tx, rab_id, new_id, now).await?;
            new_id
        }
    };
    let _ = dkab_id;

    Ok(AccountBindingResult { rab_id, jobs })
}
