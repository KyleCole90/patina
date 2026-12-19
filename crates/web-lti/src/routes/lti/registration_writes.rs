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
use super::reg_services::{self, CreateInput, UpdateInput, resolve_workflow_state};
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

/// `params[:workflow_state]` as `to_sym` takes it: `Ok(None)` when nil.
pub(super) fn workflow_state_param(e: &Env<'_>) -> Result<Option<String>, Fallback> {
    match e.call.params.value("workflow_state") {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s)) => Ok(Some(s.clone())),
        // `resolve_workflow_state`'s `workflow_state&.to_sym`
        Some(other) => Err(Fallback::no_method_on("to_sym", other)),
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
        Some(p @ Param::Hash(_)) => match p.to_json() {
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
    // `configuration&.dig(:extensions)` on a blank configuration that
    // isn't a hash: `""`, `false` or `[]`
    match conf {
        None | Some(Param::Null | Param::Hash(_)) => {}
        Some(Param::List(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        }
        Some(other) => return Err(Fallback::no_method_on("dig", other)),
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
            Some(other) => Err(Fallback::no_method_on("to_unsafe_h", other)),
        };
    };
    let c = if c.get("extensions").is_some_and(present_json) {
        schema::from_lti_configuration(&c).map_err(api::raised::before_write)?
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
            Some(p @ Param::Hash(_)) => p.to_json(),
            // `params.require(:lti_configuration).to_unsafe_h`
            Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
            None => return Err(Fallback::nil_method("to_unsafe_h")),
        }
    } else {
        // `CanvasHttp.validate_url`'s `value&.strip`
        let url = match url {
            Some(Param::Str(url)) => url,
            Some(other) => return Err(Fallback::no_method_on("strip", other)),
            None => return Err(Fallback::nil_method("strip")),
        };
        let url = match crate::ruby_uri::http_url(url) {
            Ok(url) => url,
            Err(("CanvasHttp::RelativeUriError", _)) => return Ok(configuration_errors(e, vec!["invalid configuration url".into()])),
            Err((class, message)) => return Err(Fallback::raised(class, message)),
        };
        let res = match canvas_http::get(&url, 3, e.call.ctx.app.test_mode).await {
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
    let mut c = schema::from_lti_configuration(&config).map_err(api::raised::before_write)?;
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

/// A permitted scalar param (`params.permit(...)`) as Ruby holds it:
/// `None` if absent or not a scalar (`permit` drops arrays and hashes).
fn permitted_value(e: &Env<'_>, name: &str) -> Option<Value> {
    match e.call.params.value(name) {
        None | Some(Param::List(_) | Param::Hash(_)) => None,
        Some(p) => Some(p.to_json()),
    }
}

fn permitted_bool_opt(e: &Env<'_>, name: &str) -> Option<bool> {
    match e.call.params.value(name) {
        None | Some(Param::List(_) | Param::Hash(_)) => None,
        Some(Param::Null) => Some(false),
        Some(Param::Bool(b)) => Some(*b),
        Some(v) => v.text().map(|s| !s.is_empty() && !matches!(s, "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF")),
    }
}

action!(create, Action::Create, |e, ctx, _p| {
    let user_id = e.user_id().expect("require_login");
    let config = configuration_params(&e)?.unwrap_or_default();
    let overlay = hash_param(&e, "overlay")?;
    let lock_flag = e.account_flag(ctx.acc.id, "lock_lti_registrations").await?;

    // `{ name: configuration_params[:title] }.merge(params.permit(...))`,
    // cast by the string columns
    let cast = |k: &str| permitted_value(&e, k).as_ref().and_then(reg_services::ar_string);
    let name = match permitted_value(&e, "name") {
        Some(v) => reg_services::ar_string(&v).unwrap_or_default(),
        None => config.get("title").and_then(reg_services::ar_string).unwrap_or_default(),
    };
    let admin_nickname = cast("admin_nickname");
    let vendor = cast("vendor");
    let description = cast("description");
    let workflow_state = permitted_value(&e, "workflow_state").and_then(|v| v.as_str().map(str::to_string));
    let lock_deploying = if lock_flag {
        permitted_bool_opt(&e, "lock_deploying").unwrap_or(true)
    } else {
        true
    };
    let unified_tool_id = e.call.params.value("unified_tool_id").and_then(Param::text).map(str::to_string);
    // Rails renders the saved configuration's in-memory hashes, in the
    // request's key order; jsonb reorders them
    let input_hashes: Vec<(&str, Value)> = JSONB_HASHES.iter().filter_map(|&k| Some((k, config.get(k)?.clone()))).collect();

    let created = reg_services::create_registration(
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
    let (reg_id, placements, _custom_fields) = match created {
        Ok(c) => c,
        Err(invalid) => return Ok(invalid.render(e.call)),
    };

    let mut body = super::registrations::registration_reply_value(&e, &ctx.acc, reg_id, &["account_binding", "configuration", "overlay"], None)
        .await
        .map_err(Fallback::after_write)?;
    if let Some(cfg) = body.get_mut("configuration").and_then(Value::as_object_mut) {
        cfg.insert("placements".into(), Value::Array(placements));
        for (k, input) in input_hashes {
            if let Some(v) = cfg.get_mut(k).filter(|v| **v == input) {
                *v = input;
            }
        }
    }
    Ok(e.call.enc.render(StatusCode::CREATED, body))
});

/// The tool configuration's jsonb hash columns.
const JSONB_HASHES: [&str; 4] = ["public_jwk", "custom_fields", "launch_settings", "oidc_initiation_urls"];

action!(update, Action::Update, |e, ctx, _p| {
    let user_id = e.user_id().expect("require_login");
    let reg = ctx.reg.expect("loaded in before_action");
    let lock_flag = e.account_flag(ctx.acc.id, "lock_lti_registrations").await?;

    let mut reg_params = Map::new();
    for k in ["admin_nickname", "vendor", "name", "description", "workflow_state"] {
        if let Some(v) = permitted_value(&e, k) {
            reg_params.insert(k.into(), v);
        }
    }
    if lock_flag {
        if let Some(b) = permitted_bool_opt(&e, "lock_deploying") {
            reg_params.insert("lock_deploying".into(), Value::Bool(b));
        }
    }
    let config = configuration_params(&e)?;
    let overlay = hash_param(&e, "overlay")?;
    // `params[:comment]&.to_s`
    let comment = e.call.params.value("comment").filter(|v| !matches!(v, Param::Null)).map(|v| reg_services::ruby_to_s(&v.to_json()));

    if let Err(invalid) = reg_services::update_registration(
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
    .await?
    {
        return Ok(invalid.render(e.call));
    }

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
    if let Err(invalid) = reg_services::destroy_registration(&e, &ctx.acc, &reg).await? {
        return Ok(invalid.render(e.call));
    }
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
/// `DeveloperKeyAccountBindingsController#bind_inherited_lti_key`: its
/// `ArgumentError`s render 422 `{errors:}`; a failed `create!` raises.
pub(super) fn install_for_key_binding<'a>(
    call: &'a crate::api::Call,
    account: i64,
    template: i64,
    state: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Result<(), Response>, Fallback>> + Send + 'a>> {
    Box::pin(async move {
        let e = Env::new(call).await?;
        let acc = canvas_db::lti_rows::find_account(e.pool, account).await?.ok_or(Fallback::NOT_FOUND)?;
        let template = canvas_db::lti_reg_rows::registration_full_any_state(e.pool, template)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        if let Some(msg) = template_error(&e, &template).await? {
            return Ok(Err(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, serde_json::json!({ "errors": msg }))));
        }
        let user = e.user_id().ok_or(Fallback::NOT_FOUND)?;
        match reg_services::install_template_registration(&e, &acc, &template, user, state, true).await? {
            reg_services::InstallOutcome::Ok(_) => Ok(Ok(())),
            reg_services::InstallOutcome::Invalid(_) => Err(Fallback::raised("ActiveRecord::RecordInvalid", "Validation failed".into())),
        }
    })
}

async fn template_error(e: &Env<'_>, template: &RegistrationFull) -> Result<Option<&'static str>, Fallback> {
    if template.workflow_state != "active" {
        return Ok(Some("template registration is off"));
    }
    if !rows::registration_parts(e.pool, template.id).await?.ims.is_empty() {
        return Ok(Some("Dynamic Registrations cannot be used as templates"));
    }
    Ok(None)
}

/// The first render in bind does not return. A state of active or inactive
/// still installs the template, then the second render raises.
pub async fn bind(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let json = gates::api_json(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::response::IntoResponse::into_response(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve_json(app, req, move |call| async move {
        let (e, ctx) = gates::pass!(chain(&call, json, &p, Action::Bind).await?);
        let ws = workflow_state_param(&e)?;
        let invalid = !matches!(ws.as_deref(), Some("on" | "off"));
        let first = if ctx.acc.id == e.site_admin {
            Some(render_error(
                &e,
                "invalid_context",
                "site admin local bindings are not allowed",
                StatusCode::UNPROCESSABLE_ENTITY,
            ))
        } else if invalid {
            Some(render_error(
                &e,
                "invalid_workflow_state",
                "workflow_state must be one of 'on', 'off'",
                StatusCode::UNPROCESSABLE_ENTITY,
            ))
        } else {
            None
        };
        let Some(ws) = ws else {
            // params.require raises ParameterMissing after the first render.
            return Ok(first.expect("a missing state is invalid"));
        };
        let template = ctx.reg.expect("require_in_account_or_site_admin loaded it");
        let mut result = None;
        if !(ctx.acc.id == e.site_admin && invalid) {
            if let Some(msg) = template_error(&e, &template).await? {
                if first.is_none() {
                    return Ok(render_error(&e, "invalid_template", msg, StatusCode::UNPROCESSABLE_ENTITY));
                }
            } else {
                let user = e.user_id().expect("require_login");
                match reg_services::install_template_registration(&e, &ctx.acc, &template, user, &ws, true).await? {
                    reg_services::InstallOutcome::Ok(r) => result = Some(r),
                    reg_services::InstallOutcome::Invalid(invalid) => return Ok(first.unwrap_or_else(|| invalid.render(e.call))),
                }
            }
        }
        if let Some(response) = first {
            let act = crate::rescue::Action {
                controller: "lti/registrations",
                action: "bind",
                path_params: &[("account_id", param(&p, "account_id")), ("id", param(&p, "id"))],
                format_json: true,
                context: Some(("Account", ctx.acc.id)),
            };
            let raised = crate::rescue::Raised {
                class: "AbstractController::DoubleRenderError",
                message: crate::rescue::DOUBLE_RENDER,
            };
            crate::rescue::log_only(&call.ctx, &facts, &act, &raised)
                .await
                .map_err(Fallback::after_write)?;
            if let Some(slot) = activity {
                slot.clear();
            }
            return Ok(response);
        }
        let res = result.ok_or(Fallback::AFTER_WRITE)?;
        let rab = rows::bindings_for(e.pool, template.id, ctx.acc.id, false)
            .await
            .map_err(Fallback::after_write)?
            .into_iter()
            .find(|b| b.id == res.rab_id)
            .ok_or(Fallback::AFTER_WRITE)?;
        let body = super::registrations::binding_json(&e, &rab, ctx.acc.id)
            .await
            .map_err(Fallback::after_write)?;
        Ok(e.call.json(body))
    })
    .await
}

action!(install_from_template, Action::InstallFromTemplate, |e, ctx, p| {
    let template = match find_registration(&e, param(&p, "id")).await? {
        Ok(r) => r,
        Err(res) => return Ok(res),
    };
    if let Some(msg) = template_error(&e, &template).await? {
        return Ok(render_error(&e, "invalid_template", msg, StatusCode::UNPROCESSABLE_ENTITY));
    }
    let user_id = e.user_id().expect("require_login");
    let res = match reg_services::install_template_registration(&e, &ctx.acc, &template, user_id, "on", true).await? {
        reg_services::InstallOutcome::Ok(r) => r,
        reg_services::InstallOutcome::Invalid(invalid) => return Ok(invalid.render(e.call)),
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
    if let Err(invalid) = unbind_writes(&e, &ctx.acc, &reg, &rab).await? {
        return Ok(invalid.render(e.call));
    }
    rab.workflow_state = "deleted".into();
    rab.updated_at = e.call.ctx.clock.now_naive();
    let body = super::registrations::binding_json(&e, &rab, ctx.acc.id).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(body))
});

/// `unbind`'s transaction: the binding, its developer key binding (whose
/// `update_tools!` queues `disable_tools_on_active_shard!`) and the
/// account's local copy of the registration, each `destroy`ed inside the transaction.
async fn unbind_writes(
    e: &Env<'_>,
    acc: &AccountRow,
    reg: &RegistrationFull,
    rab: &rows::BindingRow,
) -> Result<Result<(), reg_services::Invalid>, Fallback> {
    let dkab = match reg_rows::binding_dkab_id(e.pool, rab.id).await? {
        Some(id) => reg_rows::dkab(e.pool, id).await?,
        None => None,
    };
    let dkab = dkab.filter(|b| b.workflow_state != "deleted");
    let mut binding_root = None;
    if let Some(b) = &dkab {
        if b.key_name.as_deref() == Some("User-Generated")
            && canvas_db::auth_rows::default_developer_key(e.pool)
                .await?
                .is_some_and(|k| k.id == b.developer_key_id)
        {
            return Err(Fallback::raised(
                "RuntimeError",
                "Please don't turn off the default developer key".into(),
            ));
        }
        if b.root_account_id.is_none() {
            binding_root = canvas_db::lti_rows::find_account(e.pool, b.account_id)
                .await?
                .map(|a| a.resolved_root_id());
        }
    }
    // `registration.local_copy_for(@context)`
    let templates = e.account_flag(acc.id, "lti_registrations_templates").await?;
    let copy = reg_rows::local_copy(e.pool, reg.id, acc.id).await?;
    if copy.is_none() && templates {
        return Err(Fallback::raised("Lti::LocalAppNotFound", "Lti::LocalAppNotFound".into()));
    }
    let copy_id = copy.as_ref().filter(|(_, state)| state != "deleted").map(|(id, _)| *id);
    let mut tools = Vec::new();
    let mut tool_configuration = None;
    let mut has_ims = false;
    let mut has_bindings = false;
    if let Some(copy_id) = copy_id {
        let a = reg_rows::associations(e.pool, copy_id, templates).await?;
        has_ims = a.has_ims_registration;
        has_bindings = a.has_live_binding;
        tool_configuration = a.tool_configuration.filter(|(_, state)| state != "deleted").map(|(id, _)| id);
        for id in a.deployment_ids {
            let Some(tool) = canvas_db::lti_rows::find_external_tool(e.pool, id).await? else {
                continue;
            };
            match super::deployment_writes::plan_tool_destroy(e, &tool).await? {
                Ok(plan) => tools.push(plan),
                Err(invalid) => return Ok(Err(invalid)),
            }
        }
    }
    let now = e.call.ctx.clock.now_naive();
    let job = match &dkab {
        Some(b) if b.has_tool_configuration => {
            let shard = canvas_db::default_shard_id(e.pool).await?;
            let owner = b.key_account_id.map(|id| if id >= IDS_PER_SHARD { id } else { canvas_db::shards::global_id(shard, id) });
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
        reg_rows::delete_dkab_with_root(&mut tx, b.id, binding_root, now).await?;
        if let Some((job, opts)) = &job {
            canvas_jobs::ruby::enqueue(&mut tx, job, opts, now).await.map_err(|_| Fallback::AFTER_WRITE)?;
        }
    }
    if let Some(copy_id) = copy_id {
        // `destroy_associations`, then the copy's own `save!`
        if let Some(id) = tool_configuration {
            reg_rows::mark_deleted(&mut tx, Deletable::ToolConfiguration, id, now).await?;
        }
        if has_ims {
            reg_rows::soft_delete_ims_for_reg(&mut *tx, copy_id, now).await?;
        }
        if has_bindings {
            reg_rows::soft_delete_reg_bindings_for_reg(&mut *tx, copy_id, now).await?;
        }
        for plan in &tools {
            super::deployment_writes::write_tool_destroy(&mut tx, plan, now).await?;
        }
        reg_rows::mark_deleted(&mut tx, Deletable::Registration, copy_id, now).await?;
    }
    tx.commit().await?;
    if copy.is_none() {
        reg_services::report_missing_copy(e, reg.id, acc.id).await?;
    }
    for plan in &tools {
        super::deployment_writes::touch_after_tool_destroy(e, plan, now).await?;
    }
    Ok(Ok(()))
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
        let user_id = e.user_id().expect("require_login");
        let overlay = hash_param(&e, "overlay")?;
        let comment = super::context_controls::comment_param(&e);
        if let Err(invalid) = reg_services::apply_update_request(&e, &ctx.acc, &reg, &u, user_id, overlay, comment).await? {
            return Ok(invalid.render(e.call));
        }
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
