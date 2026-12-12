//! `ExternalToolsController` JSON API actions:
//! - `index` (Course, Account, Group)
//! - `show` (Course, Account)
//! - `create`, `update`, `destroy` (Course, Account)
//! - `all_visible_nav_tools`, `visible_course_nav_tools`
//! - `mark_rce_favorite`, `unmark_rce_favorite`

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::IDS_PER_SHARD;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::lti_rows::{self as db, AccountRow, CourseRow, ExternalToolRow, NewExternalTool};
use serde_json::{Map, Value, json};

use super::settings::{
    ALL_PLACEMENTS, LEGACY_DEFAULT_PLACEMENTS, ToolJsonOpts, account_chain_i64_list,
    calculate_identity_hash, deployment_id, dump_settings, extension_keys_for_placement,
    extension_setting_prop, external_tool_json, has_placement, parse_settings, placement_object,
    valid_placements, yaml_to_json,
};
use super::{ContextKind, Env, Outcome, path_id, require_user};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Page, Param};

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn course_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let cid = e.course_id(path_id(&course_id)?).await?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        index_action(&e, IndexContext::Course(c), None).await
    })
    .await
}

pub async fn account_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let Some(a) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        index_action(&e, IndexContext::Account(a), None).await
    })
    .await
}

pub async fn group_index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let gid = api::find::group_id(&call.ctx, path_id(&group_id)?).await?.unwrap_or(api::find::NO_ROW);
        let Some(g) = db::find_group(e.pool, gid).await? else {
            return e.render(ApiError::NotFound);
        };
        if g.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        index_action(&e, IndexContext::Group(g), None).await
    })
    .await
}

pub async fn course_show(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let cid = e.course_id(path_id(&course_id)?).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        show_action(&e, ContextKind::Course(c), tid).await
    })
    .await
}

pub async fn account_show(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(a) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        show_action(&e, ContextKind::Account(a), tid).await
    })
    .await
}

pub async fn course_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let (facts, body) = req.into_parts();
    let req = Request::from_parts(facts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.course_id(path_id(&course_id)?).await?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return not_found(&e);
        };
        if c.workflow_state == "deleted" {
            return not_found(&e);
        }
        create_action(&e, ContextKind::Course(c), &facts).await
    })
    .await
}

pub async fn account_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let (facts, body) = req.into_parts();
    let req = Request::from_parts(facts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(a) = e.find_account(path_id(&account_id)?).await? else {
            return not_found(&e);
        };
        create_action(&e, ContextKind::Account(a), &facts).await
    })
    .await
}

pub async fn course_update(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.course_id(path_id(&course_id)?).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return not_found(&e);
        };
        if c.workflow_state == "deleted" {
            return not_found(&e);
        }
        update_action(&e, ContextKind::Course(c), tid).await
    })
    .await
}

pub async fn account_update(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(a) = e.find_account(path_id(&account_id)?).await? else {
            return not_found(&e);
        };
        update_action(&e, ContextKind::Account(a), tid).await
    })
    .await
}

pub async fn course_destroy(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.course_id(path_id(&course_id)?).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return not_found(&e);
        };
        if c.workflow_state == "deleted" {
            return not_found(&e);
        }
        destroy_action(&e, ContextKind::Course(c), tid).await
    })
    .await
}

pub async fn account_destroy(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(a) = e.find_account(path_id(&account_id)?).await? else {
            return not_found(&e);
        };
        destroy_action(&e, ContextKind::Account(a), tid).await
    })
    .await
}

pub async fn all_visible_nav_tools(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        all_visible_nav_tools_action(&e).await
    })
    .await
}

pub async fn visible_course_nav_tools(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let cid = e.course_id(path_id(&course_id)?).await?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        if !e.grants_course(c.id, "read").await? {
            return e.render(e.unauthorized_error());
        }
        let out = visible_nav_tools_for_courses(&e, &[c]).await?;
        Ok(e.call.json(Value::Array(out)))
    })
    .await
}

pub async fn mark_rce_favorite(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        mark_rce_favorite_action(&e, acc, tid).await
    })
    .await
}

pub async fn unmark_rce_favorite(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        unmark_rce_favorite_action(&e, acc, tid).await
    })
    .await
}

// ============================================================================
// Implementations
// ============================================================================

pub(super) enum IndexContext {
    Course(CourseRow),
    Account(AccountRow),
    Group(db::GroupRow),
}

pub(super) async fn index_action(
    e: &Env<'_>,
    ctx: IndexContext,
    html: Option<(&axum::http::request::Parts, crate::page::error_pages::ErrorAt)>,
) -> Outcome {
    let denied = || match html {
        Some((_, at)) => Err(Fallback::unauthorized_at(at)),
        None => e.render(e.unauthorized_error()),
    };
    // Authorization + context chain resolution
    let (course_ids, account_chain, group_ids, root_account_id, base_url, fav_chain_acc_id) = match &ctx {
        IndexContext::Course(c) => {
            if !e.grants_course(c.id, "read").await? {
                return denied();
            }
            let chain = db::account_chain(e.pool, c.account_id).await?;
            let url = format!("{}/api/v1/courses/{}/external_tools", e.call.origin, c.id);
            (vec![c.id], chain, vec![], c.root_account_id, url, c.account_id)
        }
        IndexContext::Account(a) => {
            if !e.grants_account(a.id, "read").await? {
                return denied();
            }
            let chain = db::account_chain(e.pool, a.id).await?;
            let url = format!("{}/api/v1/accounts/{}/external_tools", e.call.origin, a.id);
            (vec![], chain, vec![], a.resolved_root_id(), url, a.id)
        }
        IndexContext::Group(g) => {
            if !e.grants_group(g).await? {
                return denied();
            }
            let (c_ids, acc_id) = if g.context_type == "Course" {
                let Some(c) = db::find_course(e.pool, g.context_id).await? else {
                    return e.render(ApiError::NotFound);
                };
                (vec![c.id], c.account_id)
            } else {
                (vec![], g.context_id)
            };
            let chain = db::account_chain(e.pool, acc_id).await?;
            let url = format!("{}/api/v1/groups/{}/external_tools", e.call.origin, g.id);
            (c_ids, chain, vec![g.id], g.root_account_id, url, acc_id)
        }
    };

    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let include_parents = e.call.params.boolean("include_parents");

    let mut tools = if include_parents {
        db::list_active_tools_for_contexts(e.pool, &course_ids, &account_ids, &group_ids).await?
    } else {
        match &ctx {
            IndexContext::Course(c) => db::list_active_tools_only_for(e.pool, "Course", c.id).await?,
            IndexContext::Account(a) => db::list_active_tools_only_for(e.pool, "Account", a.id).await?,
            // Group does not have context_external_tools association (`ContextToolFinder.only_for` returns none)
            IndexContext::Group(_) => vec![],
        }
    };

    if e.account_flag(root_account_id, "lti_registrations_next").await?
        && tools.iter().any(|t| t.lti_version != "1.1")
    {
        let paths = super::lti_apps::context_control_paths(&account_ids, course_ids.first().copied());
        let allowed_ids: std::collections::HashSet<i64> =
            db::context_control_available_deployment_ids(e.pool, &paths)
                .await?
                .into_iter()
                .collect();
        tools.retain(|t| t.lti_version == "1.1" || allowed_ids.contains(&t.id));
    }
    let tool_ids: Vec<i64> = tools.iter().map(|t| t.id).collect();

    // `search_term` filter (case-insensitive substring match on `name`)
    if let Some(term) = e.call.params.get("search_term").filter(|s| !s.is_empty()) {
        let needle = term.to_lowercase();
        tools.retain(|t| t.name.to_lowercase().contains(&needle));
    }

    let placement_rows = db::placements_for_tools(e.pool, &tool_ids).await?;
    let mut tool_placements: HashMap<i64, Vec<String>> = HashMap::new();
    for (tid, p) in placement_rows {
        tool_placements.entry(tid).or_default().push(p);
    }

    if let Some(placement) = e.call.params.get("placement").filter(|s| !s.is_empty()) {
        let is_legacy = LEGACY_DEFAULT_PLACEMENTS.contains(&placement);
        tools.retain(|t| {
            let tp = tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
            if tp.iter().any(|x| x == placement) {
                return true;
            }
            is_legacy
                && t.lti_version == "1.1"
                && !t.not_selectable
                && (t.url.as_deref().is_some_and(|s| !s.is_empty())
                    || t.domain.as_deref().is_some_and(|s| !s.is_empty()))
        });
    }

    if e.call.params.boolean("selectable") {
        tools.retain(|t| !t.not_selectable);
    }

    let Some(page) = Page::from_params(&e.call.params, tools.len()) else {
        return e.render(ApiError::Status(StatusCode::NOT_FOUND));
    };
    // Api.paginate runs inside respond_to before Rails looks for a
    // matching format. Only the JSON block serializes the tools.
    let link = page.link_header(&base_url, &e.call.params);
    if let Some((parts, at)) = html {
        let mut req = crate::page::Req::from_parts(e.call.ctx.clone(), parts);
        let page = crate::page::error_pages::render_not_acceptable_at(&mut req, &parts.headers, at).await?;
        return Ok(api::with_link(page, &link));
    }
    let slice = page.slice(&tools);
    let serialized = serialize_tools(e, slice, &tool_placements, fav_chain_acc_id, root_account_id).await?;
    Ok(api::with_link(e.call.json(Value::Array(serialized)), &link))
}

async fn show_action(e: &Env<'_>, ctx: ContextKind, tool_id: i64) -> Outcome {
    if matches!(ctx, ContextKind::Course(_)) && !e.grants_context(&ctx, "read").await? {
        return e.render(e.unauthorized_error());
    }
    let Some(tool) = db::find_active_tool_in_context(e.pool, ctx.db_type(), ctx.id(), tool_id).await? else {
        return e.render(ApiError::NotFound);
    };

    let placement_rows = db::placements_for_tools(e.pool, &[tool.id]).await?;
    let mut tool_placements: HashMap<i64, Vec<String>> = HashMap::new();
    for (tid, p) in placement_rows {
        tool_placements.entry(tid).or_default().push(p);
    }

    let mut list =
        serialize_tools(e, &[tool], &tool_placements, ctx.account_id(), ctx.root_account_id()).await?;
    Ok(e.call.json(list.remove(0)))
}

mod duration;
mod upgrade;

/// `ContextExternalTool#duplicated_in_context?` checks URLs against the
/// ranked tools, then exact domain equality in the course/account chain.
pub(super) async fn duplicate(
    pool: &canvas_db::PgPool,
    course: Option<i64>,
    account: i64,
    url: Option<&str>,
    domain: Option<&str>,
) -> Result<bool, Fallback> {
    use super::tool_finder as finder;
    let contexts = match course {
        Some(id) => finder::course_contexts(pool, id, account).await?,
        None => finder::account_contexts(pool, account).await?,
    };
    let tools = finder::potential_matching_tools(pool, &contexts, false, None, None).await?;
    Ok(url.is_some_and(|url| !matches!(finder::find_matching_tool(url, &tools), finder::Match::None))
        || domain.is_some_and(|d| tools.iter().any(|t| t.tool.domain.as_deref() == Some(d))))
}

pub(super) fn duplicate_errors() -> Value {
    let message = "The tool is already installed in this context.";
    json!({"errors": {"tool_currently_installed": [{
        "attribute": "tool_currently_installed", "message": message, "type": message,
    }]}})
}

/// `after_commit :update_unified_tool_id` on name, URL, domain or settings changes.
pub(super) async fn schedule_update(
    conn: &mut canvas_db::PgConnection,
    shard: i64,
    now: chrono::NaiveDateTime,
    tool: i64,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby as jobs;
    let (job, opts) = jobs::update_unified_tool_id("ContextExternalTool", tool, jobs::shard_id_from_default(shard));
    jobs::enqueue(conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

mod config;

/// ExternalToolsController#create with a client ID uses the registration
/// importer and records both the deployment and its primary control.
async fn install(e: &Env<'_>, ctx: &ContextKind, verify: bool, facts: &axum::http::request::Parts) -> Outcome {
    use super::reg_services::{self as services, DeployContext};
    use super::tool_configurations_api::{find_nondeleted_dk, usable_in_context};
    let Some(raw) = e.call.params.value("client_id").and_then(Param::text) else {
        return e.render(ApiError::NotFound);
    };
    let Some(key) = find_nondeleted_dk(e, raw).await? else {
        return e.render(ApiError::NotFound);
    };
    if !usable_in_context(e, &key, ctx.account_id(), ctx.root_account_id()).await? {
        // RecordInvalid raised without a record. The error reporter itself
        // raises, leaving an empty 422 and logging the secondary exception.
        let meta = facts.extensions.get::<crate::request_context::RequestContext>()
            .map(|rc| format!("{}t={};i={};", rc.meta(), ctx.db_type(), ctx.id()));
        crate::api::error_report::capture_at(
            e.pool, e.call.ctx.clock.now_naive(), facts, "NoMethodError",
            "undefined method 'errors' for nil caused by Record invalid", vec![], None, meta,
        ).await?;
        return Ok(axum::response::IntoResponse::into_response((
            StatusCode::UNPROCESSABLE_ENTITY, [(axum::http::header::CONTENT_TYPE, "application/json")],
        )));
    }
    let Some(reg_id) = key.lti_registration_id else {
        return Err(Fallback::nil_method("new_external_tool"));
    };
    if e.account_flag(ctx.root_account_id(), "lock_lti_registrations").await?
        && db::registration_locks_deploying(e.pool, reg_id).await?
    {
        return e.render(ApiError::Json(StatusCode::FORBIDDEN, json!({
            "errors": [{"message": "This app has been locked by an administrator and cannot be installed via client ID."}]
        })));
    }
    let reg = canvas_db::lti_gates_rows::find_registration(e.pool, reg_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let app_id = services::resolve_app_id(e, reg_id, reg.account_id, ctx.root_account_id()).await?;
    let target = match ctx {
        ContextKind::Course(c) => DeployContext::Course { id: c.id, account_id: c.account_id, root_account_id: c.root_account_id },
        ContextKind::Account(a) => DeployContext::Account { id: a.id, root_account_id: ctx.root_account_id() },
    };
    let prepared = match services::prepare_registration_deployment(e.pool, e.site_admin, &reg, app_id, target, None).await? {
        Ok(plan) => plan,
        Err(errors) => return e.render(ApiError::Json(StatusCode::BAD_REQUEST, Value::Object(errors))),
    };
    let course = matches!(ctx, ContextKind::Course(_)).then(|| ctx.id());
    if verify && duplicate(e.pool, course, ctx.account_id(), prepared.url.as_deref(), prepared.domain.as_deref()).await? {
        return e.render(ApiError::Json(StatusCode::BAD_REQUEST, duplicate_errors()));
    }
    let upgrade = upgrade::plan(e, ctx, prepared.url.as_deref().or(prepared.domain.as_deref())).await?;
    let id = services::save_deployment(e.pool, &prepared, e.user_id(), e.call.ctx.clock.now_naive(), e.call.ctx.app.test_mode).await?;
    if let Some(upgrade) = upgrade {
        upgrade.run(e, id, ctx.root_account_id()).await.map_err(Fallback::after_write)?;
    }
    if !e.call.ctx.api {
        return model_json(e, id, &[]).await.map_err(Fallback::after_write);
    }
    let tool = db::find_external_tool(e.pool, id).await.map_err(Fallback::after_write)?.ok_or(Fallback::AFTER_WRITE)?;
    let placements = HashMap::from([(id, prepared.placements)]);
    let mut list = serialize_tools(e, &[tool], &placements, ctx.account_id(), ctx.root_account_id()).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(list.remove(0)))
}

async fn create_action(e: &Env<'_>, ctx: ContextKind, facts: &axum::http::request::Parts) -> Outcome {
    // `require_tool_create_rights` runs before `require_access_to_context`
    if !e.grants_context(&ctx, "manage_lti_add").await? {
        return e.render(ApiError::Unauthorized);
    }
    if matches!(ctx, ContextKind::Course(_)) && !e.grants_context(&ctx, "read").await? {
        return e.render(ApiError::Unauthorized);
    }

    let p = &e.call.params;
    let verify = p.value("external_tool[verify_uniqueness]").is_some_and(|v| !v.blank() && *v != Param::Bool(false));
    if p.has("client_id") {
        return install(e, &ctx, verify, facts).await;
    }
    let root_obj = match p.value("external_tool") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let duration = duration::plan(e, &ctx, None).await?;
    create_configured(e, ctx, root_obj, verify, duration).await
}

/// App Center only permits the credentials, name and app id, then supplies
/// its own by_url configuration. Both actions run the same save callbacks.
pub(super) async fn create_from_center(e: &Env<'_>, ctx: ContextKind, url: String) -> Outcome {
    let mut fields = indexmap::IndexMap::new();
    for name in ["name", "consumer_key", "shared_secret", "app_center_id"] {
        if let Some(v) = e.call.params.value(name)
            && let Some(s) = super::reg_services::ar_string(&v.to_json())
            && (name != "shared_secret" || (!v.blank() && *v != Param::Bool(false)))
        {
            fields.insert(name.into(), Param::Str(s));
        }
    }
    fields.insert("config_type".into(), Param::Str("by_url".into()));
    fields.insert("config_url".into(), Param::Str(url));
    create_configured(e, ctx, Some(&fields), false, duration::Change::None).await
}

async fn create_configured(
    e: &Env<'_>, ctx: ContextKind, root_obj: Option<&indexmap::IndexMap<String, Param>>,
    verify: bool, duration: duration::Change,
) -> Outcome {
    let p = &e.call.params;
    let get_str = |key: &str| -> Option<String> {
        if let Some(h) = root_obj {
            h.get(key).and_then(Param::text).map(str::to_string)
        } else {
            p.get(key).map(str::to_string)
        }
    };
    let config = config::load(get_str("config_type"), get_str("config_xml"), get_str("config_url"), e.call.ctx.app.test_mode).await?;
    let imported = config.settings.is_some();
    let name = get_str("name").filter(|s| !imported || !s.trim().is_empty()).or(config.name).unwrap_or_default();
    let fallback_key = if imported { "fake" } else { "" };
    let consumer_key = get_str("consumer_key").or(config.key).unwrap_or_else(|| fallback_key.into());
    let shared_secret = get_str("shared_secret").filter(|s| !s.trim().is_empty()).or(config.secret).unwrap_or_else(|| fallback_key.into());
    let description = if imported { config.description } else { get_str("description") };
    let url = config.url.or_else(|| get_str("url")).filter(|s| !s.trim().is_empty());
    let domain = if imported { config.domain } else { get_str("domain").filter(|s| !s.trim().is_empty()) };
    let privacy_level = if imported { Some(config.privacy.unwrap_or_else(|| "name_only".into())) } else { get_str("privacy_level") };
    let workflow_state = match privacy_level.as_deref() {
        Some(w @ ("anonymous" | "name_only" | "email_only" | "public")) => w.to_string(),
        _ => "anonymous".to_string(),
    };
    let not_selectable = get_str("not_selectable").as_deref().map(str_to_bool).or(config.not_selectable).unwrap_or(false);
    let app_center_id = get_str("app_center_id");
    let unified_tool_id = get_str("unified_tool_id");
    let allow_membership_flag = e
        .account_flag(ctx.root_account_id(), "membership_service_for_lti_tools")
        .await?;
    let allow_membership = if allow_membership_flag {
        get_str("allow_membership_service_access")
            .as_deref()
            .is_some_and(str_to_bool)
    } else {
        false
    };

    let mut settings = config.settings.unwrap_or_default();
    apply_settings_params(&mut settings, e, root_obj, ctx.root_account_id(), imported).await?;

    let mut is_rce_favorite = get_str("is_rce_favorite").as_deref().is_some_and(str_to_bool);

    // Normalize sizes & infer defaults
    normalize_and_infer_settings(&mut settings, url.as_deref());
    is_rce_favorite = is_rce_favorite && placement_object(&settings, "editor_button").is_some();

    if verify {
        let course = matches!(ctx, ContextKind::Course(_)).then(|| ctx.id());
        if duplicate(e.pool, course, ctx.account_id(), url.as_deref(), domain.as_deref()).await? {
            return e.render(ApiError::Json(StatusCode::BAD_REQUEST, duplicate_errors()));
        }
    }
    let errors = validate_configured_tool(&name, &consumer_key, &shared_secret, url.as_deref(), domain.as_deref(), &settings, config.error);
    if !errors.is_empty() {
        return e.render(ApiError::Json(StatusCode::BAD_REQUEST, Value::Object(errors)));
    }

    let placements: Vec<String> = ALL_PLACEMENTS
        .iter()
        .filter(|&&pl| settings.get(pl).is_some_and(|v| !v.is_null()))
        .map(|s| (*s).to_string())
        .collect();
    let settings_yaml = dump_settings(&settings);
    let raw_hash = calculate_identity_hash(
        &name,
        ctx.id(),
        ctx.db_type(),
        domain.as_deref(),
        url.as_deref(),
        &consumer_key,
        &shared_secret,
        description.as_deref(),
        &workflow_state,
        &settings,
    );
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    let identity_hash = if db::identity_hash_exists(&mut *tx, &raw_hash).await? {
        "duplicate".to_string()
    } else {
        raw_hash
    };
    let tool = db::insert_external_tool(
        &mut *tx,
        &NewExternalTool {
            context_type: ctx.db_type(),
            context_id: ctx.id(),
            root_account_id: ctx.root_account_id(),
            name: &name,
            description: description.as_deref(),
            url: url.as_deref(),
            domain: domain.as_deref(),
            consumer_key: &consumer_key,
            shared_secret: &shared_secret,
            workflow_state: &workflow_state,
            settings: Some(&settings_yaml),
            not_selectable,
            app_center_id: app_center_id.as_deref(),
            allow_membership_service_access: allow_membership,
            is_rce_favorite,
            identity_hash: &identity_hash,
            tool_id: config.tool_id.as_deref(),
            lti_version: config.lti_version.as_deref().unwrap_or("1.1"),
            unified_tool_id: unified_tool_id.as_deref(),
            now,
        },
    )
    .await?;
    schedule_update(&mut tx, e.shard, now, tool.id).await?;
    duration.save(&mut tx, tool.id, ctx.root_account_id(), now).await?;
    db::sync_tool_placements(&mut *tx, tool.id, &placements).await?;
    db::touch_context(&mut *tx, ctx.db_type(), ctx.id(), now).await?;
    tx.commit().await?;

    if !e.call.ctx.api {
        return model_json(e, tool.id, &[])
            .await
            .map_err(crate::api::Fallback::after_write);
    }
    let mut tp_map = HashMap::new();
    tp_map.insert(tool.id, placements);
    let mut list =
        serialize_tools(e, &[tool], &tp_map, ctx.account_id(), ctx.root_account_id()).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(list.remove(0)))
}

pub(super) async fn update_action(e: &Env<'_>, ctx: ContextKind, tool_id: i64) -> Outcome {
    if matches!(ctx, ContextKind::Course(_)) && !e.grants_context(&ctx, "read").await? {
        return e.render(ApiError::Unauthorized);
    }
    let Some(existing) = db::find_active_tool_in_context(e.pool, ctx.db_type(), ctx.id(), tool_id).await?
    else {
        return tool_not_found(e, &ctx);
    };
    if !e.grants_context(&ctx, "manage_lti_edit").await? {
        return e.render(ApiError::Unauthorized);
    }
    let p = &e.call.params;
    let root_obj = match p.value("external_tool") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let get_str = |key: &str| -> Option<String> {
        if let Some(h) = root_obj {
            h.get(key).and_then(Param::text).map(str::to_string)
        } else {
            p.get(key).map(str::to_string)
        }
    };
    let has_key = |key: &str| -> bool {
        if let Some(h) = root_obj {
            h.contains_key(key)
        } else {
            p.has(key)
        }
    };
    let config = config::load(get_str("config_type"), get_str("config_xml"), get_str("config_url"), e.call.ctx.app.test_mode).await?;
    let duration = duration::plan(e, &ctx, Some(existing.id)).await?;

    let name = if has_key("name") {
        get_str("name").unwrap_or_default()
    } else {
        existing.name.clone()
    };
    let imported = config.settings.is_some();
    let name = if imported && name.trim().is_empty() { config.name.unwrap_or_default() } else { name };
    let description = if imported {
        config.description
    } else if has_key("description") {
        get_str("description")
    } else {
        existing.description.clone()
    };
    let url = if config.url.is_some() {
        config.url
    } else if has_key("url") {
        get_str("url").filter(|s| !s.trim().is_empty())
    } else {
        existing.url.clone()
    };
    let domain = if imported {
        config.domain
    } else if has_key("domain") {
        get_str("domain").filter(|s| !s.trim().is_empty())
    } else {
        existing.domain.clone()
    };
    let consumer_key = if has_key("consumer_key") {
        get_str("consumer_key").unwrap_or_default()
    } else {
        existing.consumer_key.clone()
    };
    let shared_secret = if has_key("shared_secret") {
        match get_str("shared_secret").filter(|s| !s.trim().is_empty()) {
            Some(v) => v,
            None => existing.shared_secret.clone(),
        }
    } else {
        existing.shared_secret.clone()
    };
    let workflow_state = if imported || has_key("privacy_level") {
        let level = if imported { Some(config.privacy.unwrap_or_else(|| "name_only".into())) } else { get_str("privacy_level") };
        match level.as_deref() {
            Some(w @ ("anonymous" | "name_only" | "email_only" | "public")) => w.to_string(),
            _ => existing.workflow_state.clone(),
        }
    } else {
        existing.workflow_state.clone()
    };
    let mut not_selectable = if has_key("not_selectable") {
        get_str("not_selectable").as_deref().is_some_and(str_to_bool)
    } else {
        config.not_selectable.unwrap_or(existing.not_selectable)
    };
    let app_center_id = if has_key("app_center_id") {
        get_str("app_center_id")
    } else {
        existing.app_center_id.clone()
    };
    let unified_tool_id = if has_key("unified_tool_id") {
        get_str("unified_tool_id")
    } else {
        existing.unified_tool_id.clone()
    };
    let allow_membership_flag = e
        .account_flag(ctx.root_account_id(), "membership_service_for_lti_tools")
        .await?;
    let allow_membership = if allow_membership_flag && has_key("allow_membership_service_access") {
        get_str("allow_membership_service_access")
            .as_deref()
            .is_some_and(str_to_bool)
    } else {
        existing.allow_membership_service_access
    };

    let original_settings = parse_settings(existing.settings.as_deref())?;
    let mut settings = config.settings.unwrap_or_else(|| original_settings.clone());
    let ns_override = apply_settings_params(&mut settings, e, root_obj, ctx.root_account_id(), imported).await?;
    if let Some(ns) = ns_override {
        not_selectable = ns;
    }
    let mut is_rce_favorite = if has_key("is_rce_favorite") {
        get_str("is_rce_favorite").as_deref().is_some_and(str_to_bool)
    } else {
        existing.is_rce_favorite
    };
    normalize_and_infer_settings(&mut settings, url.as_deref());
    is_rce_favorite = is_rce_favorite && placement_object(&settings, "editor_button").is_some();

    let errors = validate_configured_tool(
        &name,
        &consumer_key,
        &shared_secret,
        url.as_deref(),
        domain.as_deref(),
        &settings,
        config.error,
    );
    if !errors.is_empty() {
        return e.render(ApiError::Json(StatusCode::BAD_REQUEST, Value::Object(errors)));
    }

    let placements: Vec<String> = ALL_PLACEMENTS
        .iter()
        .filter(|&&pl| settings.get(pl).is_some_and(|v| !v.is_null()))
        .map(|s| (*s).to_string())
        .collect();
    let settings_yaml = dump_settings(&settings);
    let raw_hash = calculate_identity_hash(
        &name,
        ctx.id(),
        ctx.db_type(),
        domain.as_deref(),
        url.as_deref(),
        &consumer_key,
        &shared_secret,
        description.as_deref(),
        &workflow_state,
        &settings,
    );
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    let unchanged = !imported && name == existing.name && description == existing.description
        && url == existing.url && domain == existing.domain && consumer_key == existing.consumer_key
        && shared_secret == existing.shared_secret && workflow_state == existing.workflow_state
        && settings == original_settings && not_selectable == existing.not_selectable
        && app_center_id == existing.app_center_id && allow_membership == existing.allow_membership_service_access
        && is_rce_favorite == existing.is_rce_favorite && unified_tool_id == existing.unified_tool_id;
    let tool = if unchanged {
        existing.clone()
    } else {
        let identity_hash = if existing.identity_hash.as_deref() == Some(raw_hash.as_str()) {
            raw_hash
        } else if db::identity_hash_exists(&mut *tx, &raw_hash).await? {
            "duplicate".to_string()
        } else {
            raw_hash
        };
        db::update_external_tool(
            &mut *tx,
            existing.id,
            &NewExternalTool {
                context_type: ctx.db_type(),
                context_id: ctx.id(),
                root_account_id: ctx.root_account_id(),
                name: &name,
                description: description.as_deref(),
                url: url.as_deref(),
                domain: domain.as_deref(),
                consumer_key: &consumer_key,
                shared_secret: &shared_secret,
                workflow_state: &workflow_state,
                settings: Some(&settings_yaml),
                not_selectable,
                app_center_id: app_center_id.as_deref(),
                allow_membership_service_access: allow_membership,
                is_rce_favorite,
                identity_hash: &identity_hash,
                tool_id: if imported { config.tool_id.as_deref() } else { existing.tool_id.as_deref() },
                lti_version: if imported { config.lti_version.as_deref().unwrap_or("1.1") } else { &existing.lti_version },
                unified_tool_id: unified_tool_id.as_deref(),
                now,
            },
        )
        .await?
    };
    if name != existing.name || url != existing.url || domain != existing.domain || tool.tool_id != existing.tool_id || settings != original_settings {
        schedule_update(&mut tx, e.shard, now, tool.id).await?;
    }
    duration.save(&mut tx, tool.id, ctx.root_account_id(), now).await?;
    db::sync_tool_placements(&mut *tx, tool.id, &placements).await?;
    db::touch_context(&mut *tx, ctx.db_type(), ctx.id(), now).await?;
    tx.commit().await?;

    if !e.call.ctx.api {
        // set_tool_attributes assigns these columns in this order. The
        // remaining reads are validation, identity hashing and the UPDATE.
        let mut front = vec!["context_id"];
        for key in ["name", "description", "url", "domain", "privacy_level", "consumer_key",
            "not_selectable", "app_center_id", "is_rce_favorite", "is_top_nav_favorite",
            "unified_tool_id", "allow_membership_service_access"] {
            if has_key(key) { front.push(if key == "privacy_level" { "workflow_state" } else { key }); }
        }
        front.extend(["workflow_state", "domain", "name", "context_type", "url", "consumer_key", "description"]);
        if tool.identity_hash != existing.identity_hash { front.push("identity_hash"); }
        front.push("id");
        return model_json(e, tool.id, &front).await.map_err(Fallback::after_write);
    }
    let mut tp_map = HashMap::new();
    tp_map.insert(tool.id, placements);
    let mut list =
        serialize_tools(e, &[tool], &tp_map, ctx.account_id(), ctx.root_account_id()).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(list.remove(0)))
}

pub(super) async fn destroy_action(e: &Env<'_>, ctx: ContextKind, tool_id: i64) -> Outcome {
    if matches!(ctx, ContextKind::Course(_)) && !e.grants_context(&ctx, "read").await? {
        return e.render(ApiError::Unauthorized);
    }
    let Some(existing) = db::find_active_tool_in_context(e.pool, ctx.db_type(), ctx.id(), tool_id).await?
    else {
        return tool_not_found(e, &ctx);
    };
    if !e.grants_context(&ctx, "manage_lti_delete").await? {
        return e.render(ApiError::Unauthorized);
    }

    // `ContextExternalTool#destroy`, shared with the deployment destroy
    let plan = match super::deployment_writes::plan_tool_destroy(e, &existing).await? {
        Ok(plan) => plan,
        Err(invalid) => return Ok(invalid.render(e.call)),
    };
    let now = e.call.ctx.clock.now_naive();
    let mut tx = e.pool.begin().await?;
    super::deployment_writes::write_tool_destroy(&mut tx, &plan, now).await?;
    tx.commit().await?;
    super::deployment_writes::touch_after_tool_destroy(e, &plan, now).await?;
    let deleted = db::find_external_tool(e.pool, existing.id)
        .await
        .map_err(Fallback::after_write)?
        .ok_or(Fallback::AFTER_WRITE)?;

    if !e.call.ctx.api {
        // `delete_tool`: `destroy` sets workflow_state, then the identity
        // hash reads the tool's fields
        const READ: &[&str] = &[
            "context_id", "workflow_state", "name", "context_type", "domain", "url", "consumer_key", "description",
            "identity_hash", "id",
        ];
        return model_json(e, deleted.id, READ)
            .await
            .map_err(crate::api::Fallback::after_write);
    }
    let placement_rows = db::placements_for_tools(e.pool, &[deleted.id]).await?;
    let mut tp_map: HashMap<i64, Vec<String>> = HashMap::new();
    for (tid, p) in placement_rows {
        tp_map.entry(tid).or_default().push(p);
    }
    let mut list =
        serialize_tools(e, &[deleted], &tp_map, ctx.account_id(), ctx.root_account_id()).await.map_err(Fallback::after_write)?;
    Ok(e.call.json(list.remove(0)))
}

/// `get_context`'s `RecordNotFound`: the API's JSON 404, or off the API
/// path Rails' 404 page with no `@context`.
fn not_found(e: &Env<'_>) -> Outcome {
    if !e.call.ctx.api {
        return Err(Fallback::NOT_FOUND);
    }
    e.render(ApiError::NotFound)
}

/// A tool missing from a found context: off the API path the 404 page
/// renders in that context.
fn tool_not_found(e: &Env<'_>, ctx: &ContextKind) -> Outcome {
    if !e.call.ctx.api {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(ctx.db_type(), ctx.id(), None)));
    }
    e.render(ApiError::NotFound)
}

/// `ApplicationController`'s `before_action :require_user` (this controller
/// skips it only for its launch and read actions): with no user it halts in
/// `redirect_to_login` before `require_context`, so the 401 has no cache
/// headers of its own (Rack's `no-cache`), and `WWW-Authenticate` only on
/// the API path.
pub(super) fn require_user_halt(call: &api::Call) -> Option<Response> {
    if call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).is_some() {
        return None;
    }
    let mut res = call.error(ApiError::Unauthenticated);
    let h = res.headers_mut();
    h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    h.remove(axum::http::header::PRAGMA);
    if !call.ctx.api {
        h.remove(axum::http::header::WWW_AUTHENTICATE);
    }
    Some(res)
}

/// Outside `/api/v1`, `create`, `update` and `destroy` render
/// `@tool.as_json(methods: [:readable_state, :custom_fields_string])`.
/// `front`: the attributes the action read or wrote first, which
/// ActiveRecord's lazy attribute set lists before the rest (table order).
async fn model_json(e: &Env<'_>, tool_id: i64, front: &[&str]) -> Outcome {
    let t = db::tool_model_row(e.pool, tool_id).await?.ok_or(Fallback::AFTER_WRITE)?;
    let at = |v: Option<chrono::NaiveDateTime>| v.map_or(Value::Null, |t| json!(api::json::time(chrono::TimeZone::from_utc_datetime(&chrono::Utc, &t))));
    let ws = t.workflow_state.clone().unwrap_or_default();
    // `String#titleize`
    let readable_state = ws
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ");
    // `custom_fields_string`: "key=value" lines, sorted
    let settings = parse_settings(t.settings.as_deref())?;
    let mut lines: Vec<String> = match settings.get("custom_fields") {
        None | Some(Value::Null) => vec![],
        Some(Value::Object(m)) => m.iter().map(|(k, v)| format!("{k}={}", super::reg_services::ruby_to_s(v))).collect(),
        Some(Value::Array(items)) => items.iter().map(|v| {
            let (key, val) = match v {
                Value::Array(pair) => (pair.first().unwrap_or(&Value::Null), pair.get(1).unwrap_or(&Value::Null)),
                _ => (v, &Value::Null),
            };
            format!("{}={}", super::reg_services::ruby_to_s(key), super::reg_services::ruby_to_s(val))
        }).collect(),
        Some(Value::Bool(false)) => vec![],
        Some(v) => return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: format!("undefined method 'map' for {}", super::schema::receiver(v)),
        })),
    };
    lines.sort();
    let row = json!({
        "id": t.id,
        "context_id": t.context_id,
        "context_type": t.context_type,
        "domain": t.domain,
        "url": t.url,
        "consumer_key": t.consumer_key,
        "name": t.name,
        "description": t.description,
        "workflow_state": t.workflow_state,
        "created_at": at(t.created_at),
        "updated_at": at(t.updated_at),
        "migration_id": t.migration_id,
        "cloned_item_id": t.cloned_item_id,
        "tool_id": t.tool_id,
        "not_selectable": t.not_selectable,
        "app_center_id": t.app_center_id,
        "allow_membership_service_access": t.allow_membership_service_access,
        "developer_key_id": t.developer_key_id,
        "root_account_id": t.root_account_id,
        "is_rce_favorite": t.is_rce_favorite,
        "identity_hash": t.identity_hash,
        "lti_version": t.lti_version,
        "unified_tool_id": t.unified_tool_id,
        "unified_tool_id_needs_update": t.unified_tool_id_needs_update,
        "unified_tool_id_last_updated_at": at(t.unified_tool_id_last_updated_at),
        "lti_registration_id": t.lti_registration_id,
        "asset_processor_eula_required": t.asset_processor_eula_required,
        "app_id": t.app_id,
    });
    let Value::Object(mut row) = row else { unreachable!("an object literal") };
    let mut out = Map::new();
    for k in front {
        if let Some(v) = row.shift_remove(*k) {
            out.insert((*k).to_string(), v);
        }
    }
    out.extend(row);
    out.insert("readable_state".into(), json!(readable_state));
    out.insert("custom_fields_string".into(), json!(lines.join("\n")));
    Ok(e.call.json(Value::Object(out)))
}

// ============================================================================
// `all_visible_nav_tools` & `visible_course_nav_tools`
// ============================================================================

async fn all_visible_nav_tools_action(e: &Env<'_>) -> Outcome {
    let codes: Vec<String> = match e.call.params.value("context_codes") {
        None | Some(Param::Null) => vec![],
        Some(Param::List(items)) => items
            .iter()
            .filter_map(Param::text)
            .map(str::to_string)
            .collect(),
        Some(p) => p.text().map(|s| vec![s.to_string()]).unwrap_or_default(),
    };
    if codes.is_empty() {
        return e.render(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Missing context_codes" }),
        ));
    }

    let mut course_ids = Vec::with_capacity(codes.len());
    for code in &codes {
        let Some(rest) = code.strip_prefix("course_") else {
            return e.render(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Invalid context_codes; only `course` codes are supported" }),
            ));
        };
        let cid = e.course_id(rest).await?;
        course_ids.push(cid);
    }

    let found = db::find_courses_by_ids(e.pool, &course_ids).await?;
    let by_id: HashMap<i64, CourseRow> = found.into_iter().map(|c| (c.id, c)).collect();
    let mut courses = Vec::with_capacity(course_ids.len());
    for cid in &course_ids {
        let Some(c) = by_id.get(cid) else {
            return e.render(ApiError::NotFound);
        };
        courses.push(c.clone());
    }

    for c in &courses {
        if !e.grants_course(c.id, "read").await? {
            return e.render(e.unauthorized_error());
        }
    }

    let out = visible_nav_tools_for_courses(e, &courses).await?;
    Ok(e.call.json(Value::Array(out)))
}

async fn visible_nav_tools_for_courses(
    e: &Env<'_>,
    courses: &[CourseRow],
) -> Result<Vec<Value>, Fallback> {
    let mut all_results = Vec::new();
    for course in courses {
        let account_chain = db::account_chain(e.pool, course.account_id).await?;
        let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
        let tools =
            db::list_active_tools_for_contexts(e.pool, &[course.id], &account_ids, &[]).await?;
        let tool_ids: Vec<i64> = tools.iter().map(|t| t.id).collect();
        let placement_rows = db::placements_for_tools(e.pool, &tool_ids).await?;
        let mut tp_map: HashMap<i64, Vec<String>> = HashMap::new();
        for (tid, p) in placement_rows {
            tp_map.entry(tid).or_default().push(p);
        }

        // Parse course `tab_configuration` (`[{id: "context_external_tool_5", hidden: true}, ...]`)
        let tab_cfg = parse_tab_configuration(course.tab_configuration.as_deref())?;

        // Filter to `course_navigation` tools, sorted by `id` (matches `Lti::ExternalToolTab#tabs`)
        let mut nav_tools: Vec<ExternalToolRow> = tools
            .into_iter()
            .filter(|t| {
                let tp = tp_map.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
                has_placement(t, tp, "course_navigation")
            })
            .collect();
        nav_tools.sort_by_key(|t| t.id);

        let read_as_admin = e.grants_course(course.id, "read_as_admin").await?;
        let participate = e.grants_course(course.id, "participate_as_student").await?;

        // Apply tab_configuration ordering & hidden flags, plus visibility & feature checks
        let mut ordered: Vec<(ExternalToolRow, bool)> = Vec::new();
        let mut remaining: Vec<ExternalToolRow> = nav_tools;
        for (tab_id, hidden) in &tab_cfg {
            if let Some(tid_str) = tab_id.strip_prefix("context_external_tool_") {
                if let Ok(tid) = tid_str.parse::<i64>() {
                    if let Some(pos) = remaining.iter().position(|t| t.id == tid) {
                        let tool = remaining.remove(pos);
                        ordered.push((tool, *hidden));
                    }
                }
            }
        }
        for tool in remaining {
            let s = parse_settings(tool.settings.as_deref())?;
            let def_disabled = extension_setting_prop(&tool, &s, "course_navigation", "default")
                .as_str()
                == Some("disabled");
            ordered.push((tool, def_disabled));
        }

        let mut visible = Vec::new();
        for (tool, hidden) in ordered {
            if hidden {
                continue;
            }
            if tool.tool_id.as_deref() == Some("admin-analytics")
                && !e.course_flag(course.id, "analytics_2").await?
            {
                continue;
            }
            let s = parse_settings(tool.settings.as_deref())?;
            let vis = extension_setting_prop(&tool, &s, "course_navigation", "visibility");
            match vis.as_str() {
                Some("admins") if !read_as_admin => continue,
                Some("members") if !(read_as_admin || participate) => continue,
                _ => {}
            }
            if let Some(req_perms) =
                extension_setting_prop(&tool, &s, "course_navigation", "required_permissions").as_str()
            {
                let mut ok = true;
                for perm in req_perms.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    if !e.grants_course(course.id, perm).await? {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
            }
            visible.push(tool);
        }

        let serialized =
            serialize_tools(e, &visible, &tp_map, course.account_id, course.root_account_id).await?;
        for mut item in serialized {
            if let Value::Object(ref mut m) = item {
                m.insert("context_id".into(), json!(course.id));
                m.insert("context_name".into(), json!(course.name));
            }
            all_results.push(item);
        }
    }
    Ok(all_results)
}

fn parse_tab_configuration(raw: Option<&str>) -> Result<Vec<(String, bool)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let val = crate::api::raised::yaml(s)?;
    let Value::Array(arr) = yaml_to_json(&val) else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        if let Value::Object(m) = entry {
            if let Some(id) = m.get("id").and_then(Value::as_str) {
                let hidden = m.get("hidden").and_then(Value::as_bool).unwrap_or(false);
                out.push((id.to_string(), hidden));
            }
        }
    }
    Ok(out)
}

// ============================================================================
// `mark_rce_favorite` & `unmark_rce_favorite`
// ============================================================================

async fn mark_rce_favorite_action(e: &Env<'_>, acc: AccountRow, tool_id: i64) -> Outcome {
    if !e.grants_account(acc.id, "manage_lti_edit").await? {
        return e.render(ApiError::Unauthorized);
    }
    let account_chain = db::account_chain(e.pool, acc.id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();

    // `Lti::ToolFinder.from_id(params[:id], @context)`
    let tools = db::list_active_tools_for_contexts(e.pool, &[], &account_ids, &[]).await?;
    let Some(tool) = tools.iter().find(|t| t.id == tool_id) else {
        return e.render(ApiError::NotFound);
    };
    let tool_settings = parse_settings(tool.settings.as_deref())?;
    if placement_object(&tool_settings, "editor_button").is_none() {
        return e.render(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Tool does not have an editor_button placement" }),
        ));
    }

    let mut fav_ids = get_rce_favorite_tool_ids(e, &account_chain, &tools).await?;
    let global_tid = e.shard * IDS_PER_SHARD + tool.id;
    if !fav_ids.contains(&global_tid) {
        fav_ids.push(global_tid);
    }

    if fav_ids.len() > 2 {
        let all_ids: Vec<i64> = tools.iter().map(|t| t.id).collect();
        let pl_rows = db::placements_for_tools(e.pool, &all_ids).await?;
        let valid_global_ids: Vec<i64> = pl_rows
            .into_iter()
            .filter(|(_, p)| p == "editor_button")
            .map(|(tid, _)| e.shard * IDS_PER_SHARD + tid)
            .collect();
        fav_ids.retain(|id| valid_global_ids.contains(id));
    }

    // `on_by_default_ids` don't count towards the limit
    let on_by_default_raw =
        canvas_db::settings::get(e.pool, "rce_always_on_developer_key_ids")
            .await?
            .unwrap_or_default();
    let on_by_default_ids: Vec<i64> = on_by_default_raw
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let local_fav_ids: Vec<i64> = fav_ids.iter().map(|&gid| gid % IDS_PER_SHARD).collect();
    let fav_tools = db::find_external_tools_by_ids(e.pool, &local_fav_ids).await?;
    let non_default_count = fav_tools
        .iter()
        .filter(|t| {
            let gdk = t.developer_key_id.map(|dk| e.shard * IDS_PER_SHARD + dk);
            !gdk.is_some_and(|k| on_by_default_ids.contains(&k))
        })
        .count();

    if non_default_count > 2 {
        return e.render(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Cannot have more than 2 favorited tools" }),
        ));
    }

    save_account_rce_favorites(e, &acc, &fav_ids).await?;
    let rel: Vec<i64> = fav_ids.iter().map(|&gid| gid % IDS_PER_SHARD).collect();
    Ok(e.call.json(json!({ "rce_favorite_tool_ids": rel })))
}

/// `POST /api/v1/accounts/:account_id/external_tools/top_nav_favorites/:id`
pub async fn add_top_nav_favorite(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let tid = e.local_id(path_id(&tool_id)?)?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        if !e.grants_account(acc.id, "manage_lti_add").await? {
            return e.render(ApiError::Unauthorized);
        }
        let chain = db::account_chain(e.pool, acc.id).await?;
        let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
        let root_id = acc.root_account_id.filter(|r| *r != 0).unwrap_or(acc.id);
        let lti_reg_next = e.account_flag(root_id, "lti_registrations_next").await?;
        // `Lti::ToolFinder.from_id(params[:id], @context)`
        let mut tools = db::list_active_tools_for_contexts(e.pool, &[], &account_ids, &[]).await?;
        if lti_reg_next && tools.iter().any(|t| t.lti_version != "1.1") {
            let paths = super::lti_apps::context_control_paths(&account_ids, None);
            let available = db::context_control_available_deployment_ids(e.pool, &paths).await?;
            tools.retain(|t| t.lti_version == "1.1" || available.contains(&t.id));
        }
        let Some(tool) = tools.iter().find(|t| t.id == tid) else {
            return e.render(ApiError::NotFound);
        };
        let placements: Vec<String> = db::placements_for_tools(e.pool, &[tool.id]).await?.into_iter().map(|(_, p)| p).collect();
        if !has_placement(tool, &placements, "top_navigation") {
            return e.render(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Tool does not have top_navigation placement" }),
            ));
        }
        let mut ids = account_chain_i64_list(&chain, "top_nav_favorite_tool_ids").unwrap_or_default();
        let gid = e.shard * IDS_PER_SHARD + tool.id;
        if !ids.contains(&gid) {
            ids.push(gid);
        }
        if ids.len() > 2 {
            let all_ids: Vec<i64> = tools.iter().map(|t| t.id).collect();
            let mut pmap: HashMap<i64, Vec<String>> = HashMap::new();
            for (t_id, p) in db::placements_for_tools(e.pool, &all_ids).await? {
                pmap.entry(t_id).or_default().push(p);
            }
            let valid_gids: Vec<i64> = tools
                .iter()
                .filter(|t| has_placement(t, pmap.get(&t.id).map(Vec::as_slice).unwrap_or(&[]), "top_navigation"))
                .map(|t| e.shard * IDS_PER_SHARD + t.id)
                .collect();
            ids.retain(|id| valid_gids.contains(id));
            if ids.len() > 2 {
                return e.render(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Cannot have more than 2 favorited tools" }),
                ));
            }
        }
        save_account_favorites(&e, &acc, "top_nav_favorite_tool_ids", &ids).await?;
        let rel: Vec<i64> = ids.iter().map(|&g| g % IDS_PER_SHARD).collect();
        Ok(e.call.json(json!({ "top_nav_favorite_tool_ids": rel })))
    })
    .await
}

/// `DELETE /api/v1/accounts/:account_id/external_tools/top_nav_favorites/:id`
pub async fn remove_top_nav_favorite(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user_halt(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        if !e.grants_account(acc.id, "manage_lti_delete").await? {
            return e.render(ApiError::Unauthorized);
        }
        let chain = db::account_chain(e.pool, acc.id).await?;
        let mut ids = account_chain_i64_list(&chain, "top_nav_favorite_tool_ids").unwrap_or_default();
        // `Shard.global_id_for(params[:id])`: an id `integral_id_for` can't
        // read stays a string, which no favorite equals
        let gid = crate::api::find::find_id(&tool_id)
            .ok()
            .flatten()
            .map(|id| if id < IDS_PER_SHARD { e.shard * IDS_PER_SHARD + id } else { id });
        if let Some(i) = gid.and_then(|gid| ids.iter().position(|&x| x == gid)) {
            ids.remove(i);
            save_account_favorites(&e, &acc, "top_nav_favorite_tool_ids", &ids).await?;
        }
        let rel: Vec<i64> = ids.iter().map(|&g| g % IDS_PER_SHARD).collect();
        Ok(e.call.json(json!({ "top_nav_favorite_tool_ids": rel })))
    })
    .await
}

async fn unmark_rce_favorite_action(e: &Env<'_>, acc: AccountRow, tool_id: i64) -> Outcome {
    if !e.grants_account(acc.id, "manage_lti_edit").await? {
        return e.render(ApiError::Unauthorized);
    }
    let account_chain = db::account_chain(e.pool, acc.id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let tools = db::list_active_tools_for_contexts(e.pool, &[], &account_ids, &[]).await?;
    let mut fav_ids = get_rce_favorite_tool_ids(e, &account_chain, &tools).await?;
    let global_tid = e.shard * IDS_PER_SHARD + tool_id;
    let before = fav_ids.len();
    fav_ids.retain(|&id| id != global_tid);
    if fav_ids.len() != before {
        save_account_rce_favorites(e, &acc, &fav_ids).await?;
    }
    let rel: Vec<i64> = fav_ids.iter().map(|&gid| gid % IDS_PER_SHARD).collect();
    Ok(e.call.json(json!({ "rce_favorite_tool_ids": rel })))
}

async fn get_rce_favorite_tool_ids(
    e: &Env<'_>,
    account_chain: &[AccountRow],
    tools: &[ExternalToolRow],
) -> Result<Vec<i64>, Fallback> {
    if let Some(ids) = account_chain_i64_list(account_chain, "rce_favorite_tool_ids") {
        return Ok(ids);
    }
    let all_ids: Vec<i64> = tools.iter().map(|t| t.id).collect();
    let pl_rows = db::placements_for_tools(e.pool, &all_ids).await?;
    let mut ids = Vec::new();
    for t in tools {
        if t.is_rce_favorite && pl_rows.iter().any(|(tid, p)| *tid == t.id && p == "editor_button") {
            ids.push(e.shard * IDS_PER_SHARD + t.id);
        }
    }
    Ok(ids)
}

async fn save_account_rce_favorites(
    e: &Env<'_>,
    acc: &AccountRow,
    fav_ids: &[i64],
) -> Result<(), Fallback> {
    save_account_favorites(e, acc, "rce_favorite_tool_ids", fav_ids).await
}

/// `@context.settings[key] = { value: ids }; @context.save!` for an
/// inheritable id-list setting.
async fn save_account_favorites(e: &Env<'_>, acc: &AccountRow, setting: &str, fav_ids: &[i64]) -> Result<(), Fallback> {
    let mut pairs = match acc.settings.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => match crate::api::raised::yaml(raw)? {
            YamlVal::Hash(p) | YamlVal::HashWithIndifferentAccess(p) => p,
            YamlVal::Nil => vec![],
            other => return Err(crate::api::raised::serialization_type_mismatch(
                "settings", "Hash", crate::api::raised::yaml_json_utc(&other)?,
            )),
        },
        None => vec![],
    };
    let val_entry = YamlVal::Hash(vec![(
        YamlVal::Symbol("value".into()),
        YamlVal::Array(fav_ids.iter().map(|&id| YamlVal::Int(id)).collect()),
    )]);
    let key = YamlVal::Symbol(setting.into());
    if let Some(slot) = pairs.iter_mut().find(|(k, _)| {
        matches!(k, YamlVal::Symbol(s) | YamlVal::Str(s) if s == setting)
    }) {
        slot.1 = val_entry;
    } else {
        pairs.push((key, val_entry));
    }
    let dumped = yaml::encode(&YamlVal::Hash(pairs));
    let now = e.call.ctx.clock.now_naive();
    db::update_account_settings(e.pool, acc.id, &dumped, now).await?;
    Ok(())
}

// ============================================================================
// Shared helpers for external_tools
// ============================================================================

pub(crate) async fn serialize_tools(
    e: &Env<'_>,
    tools: &[ExternalToolRow],
    tool_placements: &HashMap<i64, Vec<String>>,
    fav_chain_account_id: i64,
    root_account_id: i64,
) -> Result<Vec<Value>, Fallback> {
    let conf_flag = e.site_admin_flag("conference_selection_lti_placement").await?;
    let ap_flag = e.account_flag(root_account_id, "lti_asset_processor").await?;
    let ap_disc_flag = e
        .account_flag(root_account_id, "lti_asset_processor_discussions")
        .await?;
    let top_nav_flag = e.account_flag(root_account_id, "top_navigation_placement").await?;
    let v_placements = valid_placements(conf_flag, ap_flag, ap_disc_flag, top_nav_flag);
    let allow_membership_flag = e
        .account_flag(root_account_id, "membership_service_for_lti_tools")
        .await?;
    let lti_reg_templates = e
        .account_flag(root_account_id, "lti_registrations_templates")
        .await?;

    let account_chain = db::account_chain(e.pool, fav_chain_account_id).await?;
    let rce_favs = account_chain_i64_list(&account_chain, "rce_favorite_tool_ids");
    let top_nav_favs = account_chain_i64_list(&account_chain, "top_nav_favorite_tool_ids");

    let course_tools: Vec<_> = tools.iter().filter(|t| t.context_type.as_deref() == Some("Course")).map(|t| t.id).collect();
    let mut durations = HashMap::new();
    if !course_tools.is_empty() && e.account_flag(fav_chain_account_id, "horizon_course_setting").await? {
        for (tool, id, duration, created, updated) in db::tool_durations(e.pool, &course_tools).await? {
            durations.insert(tool, json!({
                "id": id, "duration": duration,
                "created_at": api::json::time(created.and_utc()), "updated_at": api::json::time(updated.and_utc()),
            }));
        }
    }
    let mut out = Vec::with_capacity(tools.len());
    for t in tools {
        // Reading settings can fail before deployment_id persists a
        // fresh LTI context id on the course or account.
        let settings = parse_settings(t.settings.as_deref())?;
        let ctx_opaque = e
            .opaque_id_for_context(
                t.context_type.as_deref().unwrap_or(""),
                t.context_id.unwrap_or(0),
            )
            .await?;
        let dep_id = deployment_id(t.id, &ctx_opaque);
        let tp = tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
        let opts = ToolJsonOpts {
            valid_placements: &v_placements,
            allow_membership_flag,
            rce_favorite_ids: rce_favs.as_deref(),
            top_nav_favorite_ids: top_nav_favs.as_deref(),
            tool_placements: tp,
            shard_id: e.shard,
            deployment_id: dep_id,
            lti_registrations_templates_flag: lti_reg_templates,
        };
        let mut value = external_tool_json(t, &opts, &settings);
        if let Some(duration) = durations.remove(&t.id)
            && let Some(course) = t.context_id
            && canvas_db::submissions_rows::course_horizon_course(e.pool, course).await?
        {
            value["estimated_duration"] = duration;
        }
        out.push(value);
    }
    Ok(out)
}

fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Str(s) => Value::String(s.clone()),
        Param::Num(n) => {
            if let Ok(i) = n.parse::<i64>() {
                json!(i)
            } else if let Ok(f) = n.parse::<f64>() {
                json!(f)
            } else {
                Value::String(n.clone())
            }
        }
        Param::Bool(b) => Value::Bool(*b),
        Param::Null => Value::Null,
        Param::List(arr) => Value::Array(arr.iter().map(param_to_json).collect()),
        Param::Hash(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                m.insert(k.clone(), param_to_json(v));
            }
            Value::Object(m)
        }
    }
}

fn str_to_bool(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "yes" | "y" | "true" | "t" | "on" | "1"
    )
}

/// Apply settings & placement params to `settings` map. Returns `Option<bool>` if `not_selectable`
/// was changed by disabling/enabling `resource_selection`.
async fn apply_settings_params(
    settings: &mut Map<String, Value>,
    e: &Env<'_>,
    root_obj: Option<&indexmap::IndexMap<String, Param>>,
    root_account_id: i64,
    imported: bool,
) -> Result<Option<bool>, Fallback> {
    let get_param = |key: &str| -> Option<&Param> {
        // Config replaces settings after placements and custom fields
        // have been assigned. These two setters run after the import.
        if imported && !matches!(key, "oauth_compliant" | "message_settings") {
            return None;
        }
        if let Some(h) = root_obj {
            h.get(key)
        } else {
            e.call.params.value(key)
        }
    };

    if let Some(p) = get_param("icon_url") {
        if let Some(s) = p.text() {
            settings.insert("icon_url".into(), json!(s));
        }
    }
    if let Some(p) = get_param("canvas_icon_class") {
        if let Some(s) = p.text() {
            settings.insert("canvas_icon_class".into(), json!(s));
        }
    }
    if let Some(p) = get_param("text") {
        if let Some(s) = p.text() {
            settings.insert("text".into(), json!(s));
        }
    }
    if let Some(p) = get_param("oauth_compliant") {
        if let Some(s) = p.text() {
            settings.insert("oauth_compliant".into(), json!(str_to_bool(s)));
        }
    }
    if let Some(Param::Hash(cf)) = get_param("custom_fields") {
        let mut m = Map::new();
        for (k, v) in cf {
            m.insert(k.clone(), param_to_json(v));
        }
        settings.insert("custom_fields".into(), Value::Object(m));
    }
    if let Some(cfs) = get_param("custom_fields_string").and_then(Param::text) {
        let mut m = Map::new();
        for line in cfs.split(|c| c == '\r' || c == '\n') {
            if let Some((k, v)) = line.split_once('=') {
                if !k.trim().is_empty() && !v.trim().is_empty() {
                    m.insert(k.to_string(), json!(v));
                }
            }
        }
        settings.insert("custom_fields".into(), Value::Object(m));
    }

    // `ContextExternalTool#message_settings=`
    match get_param("message_settings") {
        None => {}
        Some(Param::List(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Param::Hash(_) = item else {
                    return Err(Fallback::no_method_on("with_indifferent_access", item));
                };
                let mut v = param_to_json(item);
                if let (Value::Object(m), Param::Hash(h)) = (&mut v, item) {
                    if let Some(en) = h.get("enabled") {
                        let b = match en {
                            Param::Bool(b) => *b,
                            other => other.text().is_some_and(str_to_bool),
                        };
                        m.insert("enabled".into(), json!(b));
                    }
                }
                out.push(v);
            }
            settings.insert("message_settings".into(), Value::Array(out));
        }
        Some(p) if p.blank() || *p == Param::Bool(false) => {
            settings.insert("message_settings".into(), param_to_json(p));
        }
        Some(_) => return Err(Fallback::raised("ArgumentError", "message_settings must be an Array if present".into())),
    }

    let conf_flag = e.site_admin_flag("conference_selection_lti_placement").await?;
    let ap_flag = e.account_flag(root_account_id, "lti_asset_processor").await?;
    let ap_disc_flag = e
        .account_flag(root_account_id, "lti_asset_processor_discussions")
        .await?;
    let top_nav_flag = e.account_flag(root_account_id, "top_navigation_placement").await?;
    let v_placements = valid_placements(conf_flag, ap_flag, ap_disc_flag, top_nav_flag);

    let mut ns_override = None;
    for placement in v_placements {
        let Some(p_val) = get_param(placement) else {
            continue;
        };
        let Param::Hash(h) = p_val else {
            // Non-hash removes the placement
            settings.remove(placement);
            if let Some(Value::Object(inact)) = settings.get_mut("inactive_placements") {
                inact.remove(placement);
            }
            continue;
        };

        let allowed_keys = extension_keys_for_placement(placement);
        let mut target = match settings.remove(placement) {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        for key in allowed_keys {
            if let Some(val) = h.get(key) {
                let mut jv = param_to_json(val);
                if key == "enabled" {
                    if let Some(t) = val.text() {
                        jv = json!(str_to_bool(t));
                    }
                }
                if key == "visibility" {
                    if let Some(s) = jv.as_str() {
                        if !matches!(s, "members" | "admins" | "public") {
                            continue;
                        }
                    } else if !jv.is_null() {
                        continue;
                    }
                }
                target.insert(key.into(), jv);
            }
        }

        if target.get("enabled") == Some(&Value::Bool(false)) {
            if placement == "resource_selection" {
                ns_override = Some(true);
            }
            let inact = settings
                .entry("inactive_placements")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(inact_map) = inact {
                inact_map.insert(placement.into(), Value::Object(target));
            }
        } else {
            target.retain(|_, v| !v.is_null());
            settings.insert(placement.into(), Value::Object(target));
        }
    }
    Ok(ns_override)
}

pub(super) fn normalize_and_infer_settings(settings: &mut Map<String, Value>, tool_url: Option<&str>) {
    for k in ["selection_width", "selection_height"] {
        if let Some(v) = settings.get(k).cloned() {
            if let Some(s) = v.as_str() {
                settings.insert(k.into(), json!(api::paginate::ruby_to_i(s)));
            }
        }
    }
    let mut to_remove = Vec::new();
    for &pl in ALL_PLACEMENTS {
        if let Some(Value::Object(p_obj)) = settings.get_mut(pl) {
            for k in ["selection_width", "selection_height"] {
                if let Some(v) = p_obj.get(k).cloned() {
                    if let Some(s) = v.as_str() {
                        p_obj.insert(k.into(), json!(api::paginate::ruby_to_i(s)));
                    }
                }
            }
            if !p_obj.contains_key("enabled") {
                let has_url = p_obj
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                    || tool_url.is_some_and(|s| !s.is_empty());
                if !has_url {
                    to_remove.push(pl);
                }
            }
        }
    }
    for pl in to_remove {
        settings.remove(pl);
    }
}

pub(super) fn validate_tool(
    name: &str,
    consumer_key: &str,
    shared_secret: &str,
    url: Option<&str>,
    domain: Option<&str>,
    settings: &Map<String, Value>,
) -> Map<String, Value> {
    validate_configured_tool(name, consumer_key, shared_secret, url, domain, settings, None)
}

pub(super) fn validate_configured_tool(
    name: &str,
    consumer_key: &str,
    shared_secret: &str,
    url: Option<&str>,
    domain: Option<&str>,
    settings: &Map<String, Value>,
    config: Option<(&str, &str)>,
) -> Map<String, Value> {
    let mut errs = Map::new();
    let mut add = |field: &str, msg: &str| {
        let arr = errs
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(a) = arr {
            let kind = match msg {
                "can't be blank" => "blank",
                s if s.starts_with("is too long") => "too_long",
                _ => msg,
            };
            a.push(json!({ "attribute": field, "message": msg, "type": kind }));
        }
    };
    if name.trim().is_empty() {
        add("name", "can't be blank");
    }
    if consumer_key.trim().is_empty() {
        add("consumer_key", "can't be blank");
    }
    if shared_secret.trim().is_empty() {
        add("shared_secret", "can't be blank");
    }
    if name.chars().count() > 255 {
        add("name", "is too long (maximum is 255 characters)");
    }
    if consumer_key.chars().count() > 2048 {
        add("consumer_key", "is too long (maximum is 2,048 characters)");
    }
    if let Some((field, "can't be blank")) = config {
        add(field, "can't be blank");
    }
    if domain.is_some_and(|v| v.chars().count() > 253) {
        add("domain", "is too long (maximum is 253 characters)");
    }
    let any_placement_url = ALL_PLACEMENTS.iter().any(|&pl| {
        settings.get(pl).and_then(Value::as_object).is_some_and(|m| {
            m.get("url").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
                || m.get("target_link_uri")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        })
    });
    if url.is_none() && domain.is_none() && !any_placement_url {
        let msg = "Either the url or domain should be set.";
        add("url", msg);
        add("domain", msg);
    }
    if let Some((field, msg)) = config.filter(|(_, msg)| *msg != "can't be blank") {
        add(field, msg);
    }
    if !errs.is_empty() {
        let mut wrap = Map::new();
        wrap.insert("errors".into(), Value::Object(errs));
        wrap
    } else {
        errs
    }
}
