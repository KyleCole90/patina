//! `Lti::RegistrationsController` actions outside the read-only set: the
//! `before_action` chain they share and `validate_lti_configuration`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_gates_rows::{self as rows, RegistrationFull};
use canvas_db::lti_reg_rows as reg_rows;
use canvas_core::id::IDS_PER_SHARD;
use canvas_db::lti_rows::AccountRow;
use serde_json::{Map, Value, json};

use super::deployments::{int_id, param};
use super::gates::{self, Family, Gate};
use super::reg_services::{self, CreateInput, UpdateInput};
use super::schema::{self, Schema};
use super::{Env, Outcome};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};
use crate::canvas_http;

/// The actions whose `before_action`s differ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Validate,
    Create,
    Update,
    Destroy,
    Bind,
    Unbind,
    InstallFromTemplate,
    ShowUpdateRequest,
    LatestUpdateRequest,
    ApplyUpdateRequest,
}

/// What the chain hands the action: the account, and `registration`
/// when a filter already loaded it.
pub(super) struct Ctx {
    pub acc: AccountRow,
    pub reg: Option<RegistrationFull>,
}

fn errors_json(e: &Env<'_>, status: StatusCode, message: &str) -> Response {
    e.call.enc.render(status, json!({ "errors": message }))
}

/// `render_error(code, message, status:)`.
pub(super) fn render_error(e: &Env<'_>, code: &str, message: &str, status: StatusCode) -> Response {
    e.call.enc.render(status, json!({"errors": [{"code": code, "message": message}]}))
}

/// `render_configuration_errors`.
fn configuration_errors(e: &Env<'_>, errors: Vec<String>) -> Response {
    e.call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors }))
}

/// `params[:x].present?` for a param.
fn present(p: Option<&Param>) -> bool {
    p.is_some_and(|v| !v.blank() && *v != Param::Bool(false))
}

/// A param as Ruby holds it once it is JSON, when serde reads its numbers
/// the same way: integers within 64 bits, floats Ruby prints without an
/// exponent.
pub(super) fn param_json(p: &Param) -> Result<Value, Fallback> {
    fn check(p: &Param) -> Result<(), Fallback> {
        match p {
            Param::Num(n) => {
                if n.parse::<i64>().is_ok() || n.parse::<u64>().is_ok() {
                    return Ok(());
                }
                let is_int = !n.contains(['.', 'e', 'E']);
                let f: f64 = n.parse().map_err(|_| Fallback("lti registration param number serde can't read"))?;
                let a = f.abs();
                if is_int || !f.is_finite() || (a != 0.0 && !(1e-4..1e16).contains(&a)) {
                    return Err(Fallback("lti registration param number Ruby prints differently"));
                }
                Ok(())
            }
            Param::List(l) => l.iter().try_for_each(check),
            Param::Hash(h) => h.values().try_for_each(check),
            _ => Ok(()),
        }
    }
    check(p)?;
    Ok(p.to_json())
}

/// `Lti::AccountBindingService.resolve_workflow_state`: `(binding,
/// registration)`.
pub(super) fn resolve_workflow_state(s: &str) -> Option<(&'static str, &'static str)> {
    match s {
        "on" | "active" => Some(("on", "active")),
        "off" | "inactive" => Some(("off", "inactive")),
        "allow" => Some(("allow", "active")),
        _ => None,
    }
}

/// `params[:workflow_state]` as `to_sym` takes it: `Ok(None)` when nil.
pub(super) fn workflow_state_param(e: &Env<'_>) -> Result<Option<String>, Fallback> {
    match e.call.params.value("workflow_state") {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s)) => Ok(Some(s.clone())),
        Some(_) => Err(Fallback("lti registration workflow_state that isn't a string (to_sym raises)")),
    }
}

/// `Lti::Registration.active.find(params[:id])`: `Err` the rendered 404.
async fn find_registration(e: &Env<'_>, raw: &str) -> Result<Result<RegistrationFull, Response>, Fallback> {
    let Some(id) = int_id(e, raw)? else {
        return Ok(Err(e.render(ApiError::NotFound)?));
    };
    match rows::active_registration_full(e.pool, id).await? {
        Some(r) => Ok(Ok(r)),
        None => Ok(Err(e.render(ApiError::NotFound)?)),
    }
}

/// The controller's `before_action`s for `action`, in their order.
pub(super) async fn chain<'a>(
    call: &'a api::Call,
    json: bool,
    p: &[(String, String)],
    action: Action,
) -> Result<Gate<'a, Ctx>, Fallback> {
    use Action::*;
    let flag = if action == Unbind { Some("lti_deactivate_registrations") } else { None };
    let (e, acc) = match gates::account_checks(call, json, param(p, "account_id"), Family::RegistrationsAnyAccount(flag)).await? {
        Gate::Pass(e, acc) => (e, acc),
        Gate::Done(res) => return Ok(Gate::Done(res)),
    };
    let done = |r: Response| -> Result<Gate<'a, Ctx>, Fallback> { Ok(Gate::Done(r)) };
    let mut reg: Option<RegistrationFull> = None;
    // `require_manage_lti_registrations_in_registrations_account`
    if matches!(action, Update | Destroy) {
        let r = match find_registration(&e, param(p, "id")).await? {
            Ok(r) => r,
            Err(res) => return done(res),
        };
        if r.account_id != acc.id {
            return done(errors_json(&e, StatusCode::BAD_REQUEST, "registration does not belong to account"));
        }
        reg = Some(r);
    }
    // `restrict_sub_account_to_read_only`
    if !acc.is_root() {
        return done(errors_json(&e, StatusCode::FORBIDDEN, "sub-accounts can only view registrations"));
    }
    // `validate_workflow_state`
    if matches!(action, Bind | Create | Update) {
        if let Some(ws) = workflow_state_param(&e)? {
            let site_admin = acc.id == e.site_admin;
            let ok = (resolve_workflow_state(&ws).is_some() && ws != "allow") || (ws == "allow" && site_admin);
            if !ok {
                let msg = if ws == "allow" {
                    "only site admin registrations can have a state of 'allow'"
                } else {
                    "workflow_state must be one of 'on', 'off', 'allow', 'active', or 'inactive'"
                };
                return done(render_error(&e, "invalid_workflow_state", msg, StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
    }
    // `validate_registration_params`
    if matches!(action, Create | Update) {
        if let Some(errors) = registration_param_errors(&e)? {
            return done(configuration_errors(&e, errors));
        }
    }
    // `restrict_dynamic_registration_updates`
    if action == Update && !configuration_params(&e)?.is_none_or(|c| c.is_empty()) {
        let r = reg.as_ref().expect("loaded above");
        if !rows::registration_parts(e.pool, r.id).await?.ims.is_empty() {
            return done(render_error(
                &e,
                "tool_configuration_required",
                "Only manual configurations can be updated. Please create a new registration if you need to update the base tool configuration of a Dynamic Registration.",
                StatusCode::UNPROCESSABLE_ENTITY,
            ));
        }
    }
    // `require_registration_params`: `params.require(:configuration)`
    if action == Create {
        if let Err(err) = e.call.params.require("configuration") {
            return done(e.render(err)?);
        }
    }
    // `require_in_account_or_site_admin`
    if matches!(action, Bind | Unbind | Update) {
        if reg.is_none() {
            reg = match find_registration(&e, param(p, "id")).await? {
                Ok(r) => Some(r),
                Err(res) => return done(res),
            };
        }
        let r = reg.as_ref().expect("loaded");
        if r.account_id != acc.id && r.account_id != e.site_admin {
            return done(errors_json(&e, StatusCode::BAD_REQUEST, "registration does not belong to account"));
        }
    }
    Ok(Gate::Pass(e, Ctx { acc, reg }))
}

/// `params[:configuration]` / `params[:overlay]` `.to_unsafe_h` when a hash.
fn hash_param(e: &Env<'_>, name: &str) -> Result<Option<Map<String, Value>>, Fallback> {
    match e.call.params.value(name) {
        Some(p @ Param::Hash(_)) => match param_json(p)? {
            Value::Object(o) => Ok(Some(o)),
            _ => unreachable!("a hash param is an object"),
        },
        _ => Ok(None),
    }
}

/// `validate_registration_params`: the errors to render, if any.
fn registration_param_errors(e: &Env<'_>) -> Result<Option<Vec<String>>, Fallback> {
    let conf = e.call.params.value("configuration");
    let over = e.call.params.value("overlay");
    if present(conf) && !matches!(conf, Some(Param::Hash(_))) {
        return Ok(Some(vec!["configuration must be an object".into()]));
    }
    if present(over) && !matches!(over, Some(Param::Hash(_))) {
        return Ok(Some(vec!["overlay must be an object".into()]));
    }
    // `configuration&.dig(:extensions)` raises on anything but nil or a hash
    if !matches!(conf, None | Some(Param::Null) | Some(Param::Hash(_))) {
        return Err(Fallback("lti configuration param dig raises"));
    }
    let mut errors = Vec::new();
    if let Some(c) = hash_param(e, "configuration")? {
        let c = Value::Object(c);
        if c.get("extensions").is_some_and(present_json) {
            errors.extend(Schema::LtiConfiguration.validation_errors(&c, true));
        } else if present(conf) {
            errors.extend(Schema::InternalLtiConfiguration.validation_errors(&c, true));
        }
    }
    if present(over) {
        if let Some(o) = hash_param(e, "overlay")? {
            errors.extend(Schema::Overlay.validation_errors(&Value::Object(o), true));
        }
    }
    Ok((!errors.is_empty()).then_some(errors))
}

/// A JSON value's `present?`.
fn present_json(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.chars().all(char::is_whitespace),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => true,
    }
}

/// `configuration_params`: `params[:configuration]`, converted from the
/// external shape when it has `extensions`, sliced to the internal
/// schema's properties.
pub(super) fn configuration_params(e: &Env<'_>) -> Result<Option<Map<String, Value>>, Fallback> {
    let Some(c) = hash_param(e, "configuration")? else {
        return match e.call.params.value("configuration") {
            None | Some(Param::Null) => Ok(None),
            Some(_) => Err(Fallback("lti configuration param that isn't a hash (to_unsafe_h raises)")),
        };
    };
    let c = if c.get("extensions").is_some_and(present_json) {
        schema::from_lti_configuration(&c).ok_or(Fallback("lti configuration extensions from_lti_configuration can't convert"))?
    } else {
        c
    };
    let allowed = Schema::InternalLtiConfiguration.property_names();
    // `Hash#slice` keeps the order of the keys asked for
    Ok(Some(allowed.iter().filter_map(|k| c.get(*k).map(|v| (k.to_string(), v.clone()))).collect()))
}

macro_rules! action {
    ($name:ident, $action:expr, |$e:ident, $ctx:ident, $p:ident| $body:expr) => {
        pub async fn $name(State(app): State<AppState>, Path($p): Path<Vec<(String, String)>>, req: Request) -> Response {
            let json = gates::api_json(&req);
            api::serve_json(app, req, move |call| async move {
                let ($e, $ctx) = gates::pass!(chain(&call, json, &$p, $action).await?);
                $body
            })
            .await
        }
    };
}

action!(validate, Action::Validate, |e, _ctx, _p| validate_configuration(&e).await);

/// `validate_lti_configuration`.
async fn validate_configuration(e: &Env<'_>) -> Outcome {
    let conf = e.call.params.value("lti_configuration");
    let url = e.call.params.value("url");
    if !present(conf) && !present(url) {
        return Ok(configuration_errors(e, vec!["one of lti_configuration or url is required".into()]));
    }
    if present(conf) && present(url) {
        return Ok(configuration_errors(e, vec!["only one of lti_configuration or url is allowed".into()]));
    }
    let config: Value = if present(conf) {
        match conf {
            Some(p @ Param::Hash(_)) => param_json(p)?,
            _ => return Err(Fallback("validate lti_configuration that isn't a hash (to_unsafe_h raises)")),
        }
    } else {
        let Some(Param::Str(url)) = url else {
            return Err(Fallback("validate url that isn't a string"));
        };
        if !canvas_http::plain_absolute_url(url) {
            return Err(Fallback("validate url URI.parse may read differently"));
        }
        let res = match canvas_http::get(url, 3, e.call.ctx.app.test_mode).await {
            Ok(r) if (200..300).contains(&r.status) => r,
            _ => return Ok(configuration_errors(e, vec!["invalid configuration url".into()])),
        };
        match serde_json::from_slice::<Value>(&res.body) {
            Ok(v) => v,
            Err(_) => return Ok(configuration_errors(e, vec!["url does not return JSON".into()])),
        }
    };
    let errors = Schema::LtiConfiguration.validation_errors(&config, true);
    if !errors.is_empty() {
        return Ok(configuration_errors(e, errors));
    }
    let Value::Object(config) = config else { unreachable!("the schema requires an object") };
    let mut c = schema::from_lti_configuration(&config).ok_or(Fallback("validate configuration from_lti_configuration can't convert"))?;
    // `configuration[:redirect_uris] ||= [configuration[:target_link_uri]]`
    let target = c.get("target_link_uri").cloned().unwrap_or(Value::Null);
    let ru = c.entry("redirect_uris").or_insert(Value::Null);
    if matches!(ru, Value::Null | Value::Bool(false)) {
        *ru = Value::Array(vec![target]);
    }
    // `Array(configuration[:redirect_uris])`
    *ru = match std::mem::take(ru) {
        Value::Array(a) => Value::Array(a),
        Value::Object(o) => Value::Array(o.into_iter().map(|(k, v)| Value::Array(vec![Value::String(k), v])).collect()),
        v => Value::Array(vec![v]),
    };
    Ok(e.call.json(json!({ "configuration": c })))
}

/// Read a permitted scalar param (`params.permit(...)`): returns `Ok(None)`
/// if absent or non-scalar (Rails `permit` drops arrays/hashes).
fn permitted_str(e: &Env<'_>, name: &str) -> Result<Option<Option<String>>, Fallback> {
    match e.call.params.value(name) {
        None => Ok(None),
        Some(Param::Null) => Ok(Some(None)),
        Some(Param::Str(s)) => Ok(Some(Some(s.clone()))),
        Some(Param::Num(n)) => Ok(Some(Some(n.clone()))),
        Some(Param::Bool(b)) => Ok(Some(Some(b.to_string()))),
        Some(Param::List(_) | Param::Hash(_)) => Ok(None),
    }
}

fn permitted_bool_opt(e: &Env<'_>, name: &str) -> Result<Option<bool>, Fallback> {
    match e.call.params.value(name) {
        None | Some(Param::List(_) | Param::Hash(_)) => Ok(None),
        Some(Param::Null) => Ok(Some(false)),
        Some(Param::Bool(b)) => Ok(Some(*b)),
        Some(v) => match v.text() {
            Some(s) if s.is_empty() => Ok(Some(false)),
            Some(s) => Ok(Some(!matches!(s, "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF"))),
            None => Err(Fallback("lti registration boolean param non-scalar")),
        },
    }
}

action!(create, Action::Create, |e, ctx, _p| {
    let user_id = e.user_id().ok_or(Fallback("lti registration create without user"))?;
    let config = configuration_params(&e)?.ok_or(Fallback("lti registration create missing configuration"))?;
    let overlay = hash_param(&e, "overlay")?;
    let lock_flag = e.account_flag(ctx.acc.id, "lock_lti_registrations").await?;

    let name = match permitted_str(&e, "name")? {
        Some(Some(s)) => s,
        Some(None) => String::new(),
        None => config.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
    };
    let admin_nickname = permitted_str(&e, "admin_nickname")?.flatten();
    let vendor = permitted_str(&e, "vendor")?.flatten();
    let description = permitted_str(&e, "description")?.flatten();
    let workflow_state = permitted_str(&e, "workflow_state")?.flatten();
    let lock_deploying = if lock_flag {
        permitted_bool_opt(&e, "lock_deploying")?.unwrap_or(true)
    } else {
        true
    };
    let unified_tool_id = match e.call.params.value("unified_tool_id") {
        None | Some(Param::Null) => None,
        Some(Param::Str(s)) => Some(s.clone()),
        Some(_) => return Err(Fallback("lti registration create unified_tool_id non-string")),
    };

    let (reg_id, placements, _custom_fields) = reg_services::create_registration(
        &e,
        &ctx.acc,
        user_id,
        CreateInput {
            name,
            admin_nickname,
            vendor,
            description,
            workflow_state,
            lock_deploying,
            unified_tool_id,
            configuration: config,
            overlay,
            developer_key_params: Map::new(),
        },
    )
    .await?;

    let mut body = super::registrations::registration_reply_value(&e, &ctx.acc, reg_id, &["account_binding", "configuration", "overlay"], None)
        .await
        .map_err(Fallback::after_write)?;
    if let Some(cfg) = body.get_mut("configuration").and_then(Value::as_object_mut) {
        cfg.insert("placements".into(), Value::Array(placements));
    }
    Ok(e.call.enc.render(StatusCode::CREATED, body))
});

action!(update, Action::Update, |e, ctx, _p| {
    let user_id = e.user_id().ok_or(Fallback("lti registration update without user"))?;
    let reg = ctx.reg.expect("loaded in before_action");
    let lock_flag = e.account_flag(ctx.acc.id, "lock_lti_registrations").await?;

    let mut reg_params = Map::new();
    for k in ["admin_nickname", "vendor", "name", "description", "workflow_state"] {
        if let Some(opt) = permitted_str(&e, k)? {
            reg_params.insert(k.into(), opt.map(Value::String).unwrap_or(Value::Null));
        }
    }
    if lock_flag {
        if let Some(b) = permitted_bool_opt(&e, "lock_deploying")? {
            reg_params.insert("lock_deploying".into(), Value::Bool(b));
        }
    }
    let config = configuration_params(&e)?;
    let overlay = hash_param(&e, "overlay")?;
    let comment = match e.call.params.value("comment") {
        None | Some(Param::Null) => None,
        Some(v) => Some(v.text().ok_or(Fallback("lti registration update comment non-scalar"))?.to_string()),
    };

    reg_services::update_registration(
        &e,
        &ctx.acc,
        &reg,
        Some(user_id),
        UpdateInput {
            reg_params,
            config_params: config,
            overlay_params: overlay,
            dev_key_params: Map::new(),
            comment,
        },
    )
    .await?;

    let res = super::registrations::registration_reply(
        &e,
        &ctx.acc,
        reg.id,
        &["account_binding", "configuration", "overlay", "overlay_versions"],
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(res)
});

action!(destroy, Action::Destroy, |e, ctx, _p| {
    let reg = ctx.reg.expect("loaded in before_action");
    if ctx.acc.id != reg.account_id {
        return Ok(e.call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({"errors": "registration does not belong to account"}),
        ));
    }
    reg_services::destroy_registration(&e, &ctx.acc, &reg).await?;
    let deleted = reg_rows::registration_full_any_state(e.pool, reg.id)
        .await
        .map_err(Fallback::after_write)?
        .ok_or(Fallback::AFTER_WRITE)?;
    let loaded = super::registrations::load(&e, deleted)
        .await
        .map_err(Fallback::after_write)?;
    let ov = super::registrations::overlay_for(&e, reg.id, reg.account_id, ctx.acc.resolved_root_id())
        .await
        .map_err(Fallback::after_write)?;
    let binding = reg_rows::bindings_for_any_state(e.pool, reg.id, ctx.acc.id)
        .await
        .map_err(Fallback::after_write)?
        .into_iter()
        .next();
    let includes = vec![
        "account_binding".to_string(),
        "configuration".to_string(),
        "overlay".to_string(),
    ];
    let body = super::registrations::registration_json(&e, &loaded, &ctx.acc, &includes, binding.as_ref(), ov.as_ref(), None)
        .await
        .map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
});

/// `Lti::InstallTemplateRegistrationService.new`'s `ArgumentError`s for a
/// template in a root account.
async fn template_error(e: &Env<'_>, template: &RegistrationFull) -> Result<Option<&'static str>, Fallback> {
    if template.workflow_state != "active" {
        return Ok(Some("template registration is off"));
    }
    if !rows::registration_parts(e.pool, template.id).await?.ims.is_empty() {
        return Ok(Some("Dynamic Registrations cannot be used as templates"));
    }
    Ok(None)
}

action!(bind, Action::Bind, |e, ctx, _p| {
    if ctx.acc.id == e.site_admin {
        return Err(Fallback("lti registration bind in Site Admin (renders twice)"));
    }
    let ws = match workflow_state_param(&e)?.as_deref() {
        Some("on") => "on",
        Some("off") => "off",
        _ => return Err(Fallback("lti registration bind without on or off (renders twice)")),
    };
    let template = ctx.reg.expect("require_in_account_or_site_admin loaded it");
    if let Some(msg) = template_error(&e, &template).await? {
        return Ok(render_error(&e, "invalid_template", msg, StatusCode::UNPROCESSABLE_ENTITY));
    }
    let user_id = e.user_id().ok_or(Fallback("lti registration bind without user"))?;
    let res = match reg_services::install_template_registration(&e, &ctx.acc, &template, user_id, ws, true).await? {
        reg_services::InstallOutcome::Ok(r) => r,
        reg_services::InstallOutcome::Invalid(msg) => {
            return Ok(api::error::record_invalid(e.call, &[("template_registration", msg, msg)]));
        }
    };
    let rab = rows::bindings_for(e.pool, template.id, ctx.acc.id, false)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?
        .into_iter()
        .find(|b| b.id == res.rab_id)
        .ok_or(Fallback::AFTER_WRITE)?;
    let body = super::registrations::binding_json(&e, &rab, ctx.acc.id)
        .await
        .map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
});

action!(install_from_template, Action::InstallFromTemplate, |e, ctx, p| {
    let template = match find_registration(&e, param(&p, "id")).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    if let Some(msg) = template_error(&e, &template).await? {
        return Ok(render_error(&e, "invalid_template", msg, StatusCode::UNPROCESSABLE_ENTITY));
    }
    let user_id = e.user_id().ok_or(Fallback("lti registration install_from_template without user"))?;
    let res = match reg_services::install_template_registration(&e, &ctx.acc, &template, user_id, "on", true).await? {
        reg_services::InstallOutcome::Ok(r) => r,
        reg_services::InstallOutcome::Invalid(msg) => {
            return Ok(api::error::record_invalid(e.call, &[("template_registration", msg, msg)]));
        }
    };
    let rab = rows::bindings_for(e.pool, template.id, ctx.acc.id, false)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?
        .into_iter()
        .find(|b| b.id == res.rab_id)
        .ok_or(Fallback::AFTER_WRITE)?;
    let reply = super::registrations::registration_reply_with_binding(
        &e,
        &ctx.acc,
        res.local_copy_id,
        &["account_binding", "configuration", "overlay"],
        Some(&rab),
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(reply)
});

action!(unbind, Action::Unbind, |e, ctx, _p| {
    if ctx.acc.id == e.site_admin {
        return Ok(render_error(&e, "invalid_context", "site admin local bindings are not allowed", StatusCode::UNPROCESSABLE_ENTITY));
    }
    let reg = ctx.reg.expect("require_in_account_or_site_admin loaded it");
    if reg.account_id == ctx.acc.id {
        return Ok(render_error(&e, "invalid_registration", "use destroy to delete local registrations", StatusCode::UNPROCESSABLE_ENTITY));
    }
    // `Lti::RegistrationAccountBinding.active.find_by(account:, registration:)`
    let mut found = rows::bindings_for(e.pool, reg.id, ctx.acc.id, true).await?;
    let Some(mut rab) = found.pop() else {
        return Ok(render_error(&e, "not_found", "No binding found for this registration in this account.", StatusCode::NOT_FOUND));
    };
    unbind_writes(&e, &ctx.acc, &reg, &rab).await?;
    rab.workflow_state = "deleted".into();
    rab.updated_at = e.call.ctx.clock.now_naive();
    let body = super::registrations::binding_json(&e, &rab, ctx.acc.id).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
});

/// `unbind`'s transaction: the binding, its developer key binding (whose
/// `update_tools!` queues `disable_tools_on_active_shard!`) and the
/// account's local copy of the registration, each `destroy`ed. Everything
/// that could make a `save!` differ falls back before the first write.
async fn unbind_writes(e: &Env<'_>, acc: &AccountRow, reg: &RegistrationFull, rab: &rows::BindingRow) -> Result<(), Fallback> {
    let dkab = match reg_rows::binding_dkab_id(e.pool, rab.id).await? {
        Some(id) => Some(reg_rows::dkab(e.pool, id).await?.ok_or(Fallback("unbind developer key binding race"))?),
        None => None,
    };
    let dkab = dkab.filter(|b| b.workflow_state != "deleted");
    if let Some(b) = &dkab {
        // `set_root_account` and `protect_default_key_binding`
        if b.root_account_id.is_none() || b.key_name.as_deref() == Some("User-Generated") {
            return Err(Fallback("unbind of a developer key binding its save! changes"));
        }
    }
    // `registration.local_copy_for(@context)`
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let Some((copy_id, copy_state)) = reg_rows::local_copy(e.pool, reg.id, acc.id).await? else {
        return Err(Fallback(if templates {
            "unbind without a local copy (LocalAppNotFound)"
        } else {
            "unbind without a local copy (capture_exception)"
        }));
    };
    let mut tools = Vec::new();
    let mut tool_configuration = None;
    if copy_state != "deleted" {
        let a = reg_rows::associations(e.pool, copy_id, templates).await?;
        if a.has_ims_registration || a.has_live_binding {
            return Err(Fallback("unbind of a local copy with an ims registration or bindings"));
        }
        tool_configuration = a.tool_configuration.filter(|(_, state)| state != "deleted").map(|(id, _)| id);
        for id in a.deployment_ids {
            let tool = canvas_db::lti_rows::find_external_tool(e.pool, id).await?.ok_or(Fallback("unbind deployment race"))?;
            tools.push(super::deployment_writes::plan_tool_destroy(e, &tool).await?);
        }
    }
    let now = e.call.ctx.clock.now_naive();
    let job = match &dkab {
        Some(b) if b.has_tool_configuration => {
            let shard = canvas_db::default_shard_id(e.pool).await?;
            let owner = b.key_account_id.map(|id| if id >= IDS_PER_SHARD { id } else { shard * IDS_PER_SHARD + id });
            Some(canvas_jobs::ruby::developer_key_manage_external_tools(
                b.developer_key_id,
                owner,
                "disable_tools_on_active_shard!",
                acc.id,
                now.and_utc().timestamp(),
                canvas_jobs::ruby::shard_id_from_default(shard),
            ))
        }
        _ => None,
    };
    use reg_rows::Deletable;
    let mut tx = e.pool.begin().await?;
    reg_rows::mark_deleted(&mut tx, Deletable::RegistrationAccountBinding, rab.id, now).await?;
    if let Some(b) = &dkab {
        reg_rows::mark_deleted(&mut tx, Deletable::DeveloperKeyAccountBinding, b.id, now).await?;
        if let Some((job, opts)) = &job {
            canvas_jobs::ruby::enqueue(&mut tx, job, opts, now).await.map_err(|_| Fallback("developer key tool job"))?;
        }
    }
    if copy_state != "deleted" {
        // `destroy_associations`, then the copy's own `save!`
        if let Some(id) = tool_configuration {
            reg_rows::mark_deleted(&mut tx, Deletable::ToolConfiguration, id, now).await?;
        }
        for plan in &tools {
            super::deployment_writes::write_tool_destroy(&mut tx, plan, now).await?;
        }
        reg_rows::mark_deleted(&mut tx, Deletable::Registration, copy_id, now).await?;
    }
    tx.commit().await?;
    for plan in &tools {
        super::deployment_writes::touch_after_tool_destroy(e, plan, now).await?;
    }
    Ok(())
}

action!(apply_update_request, Action::ApplyUpdateRequest, |e, ctx, p| {
    let u = match int_id(&e, param(&p, "update_request_id"))? {
        Some(id) => reg_rows::update_request(e.pool, id, None, true).await?,
        None => None,
    };
    let reg = match find_registration(&e, param(&p, "id")).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    let Some(u) = u else {
        return e.render(ApiError::NotFound);
    };
    if reg.account_id != ctx.acc.id {
        return Ok(errors_json(&e, StatusCode::BAD_REQUEST, "registration does not belong to account"));
    }
    let Some(accepted) = e.call.params.value("accepted") else {
        return Ok(errors_json(&e, StatusCode::BAD_REQUEST, "accepted parameter is required"));
    };
    // `most_recent?`
    if super::update_requests::newest(&e, u.lti_registration_id).await?.map(|n| n.id) != Some(u.id) {
        return Ok(errors_json(&e, StatusCode::BAD_REQUEST, "Cannot apply an outdated registration update request. A newer update request exists."));
    }
    if !matches!(accepted, Param::Null | Param::Bool(false)) {
        let user_id = e.user_id().ok_or(Fallback("lti registration apply without user"))?;
        let overlay = match e.call.params.value("overlay") {
            None | Some(Param::Null) => None,
            Some(Param::Hash(_)) => hash_param(&e, "overlay")?,
            Some(_) => return Err(Fallback("lti registration apply overlay non-hash")),
        };
        let comment = match e.call.params.value("comment") {
            None | Some(Param::Null) => None,
            Some(Param::Str(s)) => Some(s.clone()),
            Some(_) => return Err(Fallback("lti registration apply comment non-string")),
        };
        reg_services::apply_update_request(&e, &ctx.acc, &reg, &u, user_id, overlay, comment).await?;
        let reply = super::registrations::registration_reply(
            &e,
            &ctx.acc,
            reg.id,
            &["account_binding", "configuration", "overlay", "overlay_versions"],
        )
        .await
        .map_err(Fallback::after_write)?;
        return Ok(reply);
    }
    // the reply reads nothing the rejection writes: render it first
    let now = e.call.ctx.clock.now_naive();
    let today = crate::time_parse::request_zone(&e.call.ctx).await?.today(now);
    let reply = super::registrations::registration_reply(&e, &ctx.acc, reg.id, &["account_binding", "configuration", "overlay", "overlay_versions"]).await?;
    // `registration_update_request.update!(rejected_at: Time.current)`
    reg_rows::reject_update_request(e.pool, u.id, today, now).await.map_err(Fallback::after_write)?;
    Ok(reply)
});
