//! `Lti::LtiAppsController#launch_definitions`, `#index`, and
//! `Lti::ToolDefaultIconController#show`.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::lti_rows::{self as db, ExternalToolRow, MessageHandlerLaunchRow, ToolProxyRow};
use serde_json::{Map, Value, json};

use super::settings::{
    LEGACY_DEFAULT_PLACEMENTS, account_chain_i64_list, deployment_id, extension_default_value,
    extension_setting_prop, has_placement, label_for, parse_settings, placement_object,
};
use super::{ContextKind, Env, Outcome, path_id, require_user};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::api::paginate::ruby_to_i;

// ============================================================================
// Route handlers
// ============================================================================

/// Ports `Lti::ContextControl.self_and_all_parent_paths` (`app/models/lti/context_control.rb:148-224`).
/// `account_ids` is leaf-to-root (as returned by `db::account_chain`).
pub(crate) fn context_control_paths(account_ids: &[i64], course_id: Option<i64>) -> Vec<String> {
    let mut paths = Vec::with_capacity(account_ids.len() + usize::from(course_id.is_some()));
    let mut cur = String::new();
    for &aid in account_ids.iter().rev() {
        cur.push_str(&format!("a{aid}."));
        paths.push(cur.clone());
    }
    if let Some(cid) = course_id {
        cur.push_str(&format!("c{cid}."));
        paths.push(cur);
    }
    paths
}

pub async fn course_launch_definitions(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::acting_as(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let Some(course) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if course.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        launch_definitions_action(&e, ContextKind::Course(course)).await
    })
    .await
}

pub async fn account_launch_definitions(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::acting_as(&call).await?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        launch_definitions_action(&e, ContextKind::Account(acc)).await
    })
    .await
}

pub async fn course_lti_apps_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let Some(course) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if course.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        lti_apps_index_action(&e, ContextKind::Course(course)).await
    })
    .await
}

/// `Lti::RegistrationsController#list` for an account with no registrations
/// to list: `{ total: 0, data: [] }` and the ordinal `Link` header.
pub async fn account_lti_registrations_list(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return Err(Fallback("lti_registrations account not found"));
        };
        if acc.parent_account_id.is_some() {
            return Err(Fallback("lti_registrations sub-account"));
        }
        let ctx = ContextKind::Account(acc);
        if !e.grants_context(&ctx, "manage_lti_registrations").await? {
            return Err(Fallback("lti_registrations unauthorized"));
        }
        let page_ok = e.call.params.get("page").is_none_or(|p| api::paginate::ruby_to_i(p) > 0);
        let dir_ok = matches!(e.call.params.get("dir"), None | Some("asc" | "desc"));
        if !page_ok || !dir_ok {
            return Err(Fallback("lti_registrations invalid list params"));
        }
        if db::lti_registrations_visible(e.pool, ctx.id(), e.site_admin).await? {
            return Err(Fallback("lti_registrations list with registrations"));
        }
        // `Api.per_page_for(self, default: 15)` over an empty Array
        let per_page = e
            .call
            .params
            .get("per_page")
            .map_or(15, api::paginate::ruby_to_i)
            .clamp(1, api::paginate::MAX_PER_PAGE);
        let current = e.call.params.get("page").map_or(1, |p| i128::from(api::paginate::ruby_to_i(p)));
        let page = api::paginate::Page { current, per_page, total: 0 };
        let base = format!("{}/api/v1/accounts/{account_id}/lti_registrations", e.call.origin);
        let link = page.link_header(&base, &e.call.params);
        Ok(api::with_link(e.call.json(json!({ "total": 0, "data": [] })), &link))
    })
    .await
}

pub async fn account_lti_apps_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(err) = require_user(&call) {
            return Ok(err);
        }
        let e = Env::new(&call).await?;
        let Some(acc) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        lti_apps_index_action(&e, ContextKind::Account(acc)).await
    })
    .await
}

// ============================================================================
// `lti/lti_apps#launch_definitions`
// ============================================================================

const CONTENT_MESSAGE_TYPES: &[&str] = &[
    "ContentItemSelection",
    "ContentItemSelectionRequest",
    "LtiDeepLinkingRequest",
];

enum LaunchItem {
    ExternalTool(ExternalToolRow),
    MessageHandler(MessageHandlerLaunchRow),
}

impl LaunchItem {
    fn merge_entry(&self) -> (usize, i64, &str) {
        match self {
            LaunchItem::ExternalTool(t) => (0, t.id, &t.name),
            LaunchItem::MessageHandler(mh) => (1, mh.id, &mh.resource_name),
        }
    }
}

async fn launch_definitions_action(e: &Env<'_>, ctx: ContextKind) -> Outcome {
    let bookmark = parse_merge_page(&e.call.params)?;

    let placements: Vec<String> = match e.call.params.value("placements") {
        None | Some(api::Param::Null) => vec![],
        Some(api::Param::List(items)) => items
            .iter()
            .filter_map(api::Param::text)
            .map(str::to_string)
            .collect(),
        _ => return Err(Fallback("non-array placements param")),
    };

    // Authorization: special case for Account + placements == ["global_navigation"]
    let authorized = if let ContextKind::Account(ref acc) = ctx {
        if placements.len() == 1 && placements[0] == "global_navigation" {
            if let Some(uid) = e.user_id() {
                if db::user_in_account(e.pool, uid, acc.id).await? {
                    true
                } else {
                    e.grants_context(&ctx, "read").await?
                }
            } else {
                e.grants_context(&ctx, "read").await?
            }
        } else {
            e.grants_context(&ctx, "read").await?
        }
    } else {
        e.grants_context(&ctx, "read").await?
    };

    if !authorized {
        return e.render(e.unauthorized_error());
    }

    let only_visible =
        !(placements.len() == 1 && placements[0] == "global_navigation" && !e.call.params.boolean("only_visible"));

    let account_chain = db::account_chain(e.pool, ctx.account_id()).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let root_account_id = ctx.root_account_id();

    let course_ids = match &ctx {
        ContextKind::Course(c) => vec![c.id],
        ContextKind::Account(_) => vec![],
    };

    // Check federated parent feature flag
    if e.site_admin_flag("lti_tools_from_federated_parents").await? {
        // Only matters if root_account is not primary_settings_root_account, rare in test env
    }

    let mut all_tools = db::list_active_tools_for_contexts(e.pool, &course_ids, &account_ids, &[]).await?;
    // Context controls check (LTI 1.3 only, when `lti_registrations_next` is enabled)
    if e.account_flag(root_account_id, "lti_registrations_next").await?
        && all_tools.iter().any(|t| t.lti_version != "1.1")
    {
        let paths = context_control_paths(&account_ids, course_ids.first().copied());
        let allowed_ids: std::collections::HashSet<i64> =
            db::context_control_available_deployment_ids(e.pool, &paths)
                .await?
                .into_iter()
                .collect();
        all_tools.retain(|t| t.lti_version == "1.1" || allowed_ids.contains(&t.id));
    }
    let tool_ids: Vec<i64> = all_tools.iter().map(|t| t.id).collect();

    let placement_rows = db::placements_for_tools(e.pool, &tool_ids).await?;
    let mut tool_placements: HashMap<i64, Vec<String>> = HashMap::new();
    for (tid, p) in placement_rows {
        tool_placements.entry(tid).or_default().push(p);
    }

    // Filter tools by placements
    let placements_include_legacy = placements
        .iter()
        .any(|p| LEGACY_DEFAULT_PLACEMENTS.contains(&p.as_str()));
    let mut candidate_tools: Vec<ExternalToolRow> = if placements.is_empty() {
        all_tools
    } else {
        all_tools
            .into_iter()
            .filter(|t| {
                let tp = tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
                if placements.iter().any(|p| tp.iter().any(|x| x == p)) {
                    return true;
                }
                if placements_include_legacy
                    && t.lti_version == "1.1"
                    && !t.not_selectable
                    && (t.url.as_deref().is_some_and(|s| !s.is_empty())
                        || t.domain.as_deref().is_some_and(|s| !s.is_empty()))
                {
                    return true;
                }
                false
            })
            .collect()
    };

    // Filter tools by visibility (`ContextExternalTool.visible`)
    if only_visible {
        let read_as_admin = e.grants_context(&ctx, "read_as_admin").await?;
        if !read_as_admin {
            if placements.is_empty() {
                candidate_tools.clear();
            } else {
                let participate = e.grants_context(&ctx, "participate_as_student").await?;
                let mut allowed = vec!["public"];
                if participate {
                    allowed.push("members");
                }
                let mut visible_tools = Vec::with_capacity(candidate_tools.len());
                for t in candidate_tools {
                    let s = parse_settings(t.settings.as_deref())?;
                    let mut include = false;
                    for p in &placements {
                        if let Some(Value::Object(p_obj)) = s.get(p) {
                            let vis = p_obj.get("visibility").and_then(Value::as_str);
                            if vis.is_none() || vis.is_some_and(|v| allowed.contains(&v)) {
                                include = true;
                                break;
                            }
                        }
                    }
                    if include {
                        visible_tools.push(t);
                    }
                }
                candidate_tools = visible_tools;
            }
        }
    }

    // Load LTI 2 MessageHandlers for context
    let proxies = db::find_proxies_for_context(
        e.pool,
        ctx.db_type(),
        ctx.id(),
        &account_ids,
        true,
    )
    .await?;
    let proxy_ids: Vec<i64> = proxies.iter().map(|p| p.id).collect();
    let exclude_migrated = e.account_flag(root_account_id, "lti_asset_processor_tii_migration").await?;
    let message_handlers =
        db::find_message_handlers_for_proxies(e.pool, &proxy_ids, &placements, exclude_migrated).await?;
    let mh_ids: Vec<i64> = message_handlers.iter().map(|m| m.id).collect();
    let mh_placement_rows = db::placements_for_message_handlers(e.pool, &mh_ids).await?;
    let mut mh_placements: HashMap<i64, Vec<String>> = HashMap::new();
    for (mid, p) in mh_placement_rows {
        mh_placements.entry(mid).or_default().push(p);
    }

    let mut items: Vec<LaunchItem> = Vec::with_capacity(candidate_tools.len() + message_handlers.len());
    items.extend(candidate_tools.into_iter().map(LaunchItem::ExternalTool));
    items.extend(message_handlers.into_iter().map(LaunchItem::MessageHandler));
    let per_page = e
        .call
        .params
        .get("per_page")
        .map_or(10i64, ruby_to_i)
        .clamp(1, 100) as usize;
    let (mut items, next) = merge_page(items, LaunchItem::merge_entry, bookmark.as_ref(), per_page)?;

    // Filter out Quizzes 2 if new quizzes feature is disabled on a Course
    if let ContextKind::Course(ref course) = ctx {
        let has_q2 = items
            .iter()
            .any(|it| matches!(it, LaunchItem::ExternalTool(t) if t.tool_id.as_deref() == Some("Quizzes 2")));
        if has_q2 {
            let nq_flag = e.course_flag(course.id, "quizzes_next").await?;
            let nq_enabled = nq_flag && db::has_quiz_lti_tool(e.pool, course.id, &account_ids).await?;
            if !nq_enabled {
                items.retain(|it| !matches!(it, LaunchItem::ExternalTool(t) if t.tool_id.as_deref() == Some("Quizzes 2")));
            }
        }
    }

    // Batch-load context names if requested
    let include_context_name = e.call.params.boolean("include_context_name");
    let mut context_names: HashMap<(String, i64), Option<String>> = HashMap::new();
    if include_context_name {
        let mut a_ids = Vec::new();
        let mut c_ids = Vec::new();
        for it in &items {
            if let LaunchItem::ExternalTool(t) = it {
                match (t.context_type.as_deref(), t.context_id) {
                    (Some("Account"), Some(id)) => a_ids.push(id),
                    (Some("Course"), Some(id)) => c_ids.push(id),
                    _ => {}
                }
            }
        }
        for (id, name) in db::account_names(e.pool, &a_ids).await? {
            context_names.insert(("Account".into(), id), name);
        }
        for (id, name) in db::course_names(e.pool, &c_ids).await? {
            context_names.insert(("Course".into(), id), name);
        }
    }

    let target_link_uri_flag = if placements.iter().any(|p| p == "assignment_edit" || p == "assignment_view") {
        e.site_admin_flag("lti_target_link_uri_for_assignment_edit_view").await?
    } else {
        false
    };

    let mut out = Vec::with_capacity(items.len());
    for it in &items {
        match it {
            LaunchItem::ExternalTool(t) => {
                let tp = tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
                out.push(lti1_launch_definition(
                    t,
                    tp,
                    &placements,
                    &context_names,
                    target_link_uri_flag,
                )?);
            }
            LaunchItem::MessageHandler(mh) => {
                let mp = mh_placements.get(&mh.id).map(Vec::as_slice).unwrap_or(&[]);
                out.push(lti2_launch_definition(mh, mp, &placements));
            }
        }
    }

    // BookmarkedCollection single-page Link header: `current` and `first`
    let base_url = format!(
        "{}/api/v1/{}/{}/lti_apps/launch_definitions",
        e.call.origin,
        ctx.url_segment(),
        ctx.id()
    );
    let link = merge_page_link(&base_url, &e.call.params, per_page as i64, bookmark.as_ref(), next.as_ref());

    let mut res = api::with_link(e.call.json(Value::Array(out)), &link);
    // `cancel_cache_buster; expires_in 10.minutes`
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("max-age=600, private"),
    );
    Ok(res)
}

pub(crate) fn lti1_launch_definition(
    tool: &ExternalToolRow,
    tool_placements: &[String],
    placements: &[String],
    context_names: &HashMap<(String, i64), Option<String>>,
    target_link_uri_flag: bool,
) -> Result<Value, Fallback> {
    let settings = parse_settings(tool.settings.as_deref())?;
    let mut def = Map::new();
    def.insert("definition_type".into(), json!("ContextExternalTool"));
    def.insert("definition_id".into(), json!(tool.id));
    def.insert("url".into(), tool.url.as_deref().map_or(Value::Null, |s| json!(s)));
    def.insert(
        "name".into(),
        json!(label_for(tool, &settings, placements.first().map(String::as_str), "en")),
    );
    def.insert(
        "description".into(),
        tool.description.as_deref().map_or(Value::Null, |s| json!(s)),
    );
    def.insert(
        "domain".into(),
        tool.domain.as_deref().map_or(Value::Null, |s| json!(s)),
    );

    let mut pl_map = Map::new();
    for p in placements {
        if !has_placement(tool, tool_placements, p) {
            continue;
        }
        let msg_type = {
            let v = extension_setting_prop(tool, &settings, p, "message_type");
            if v.is_null() {
                extension_default_value(tool, p, "message_type")
            } else {
                v
            }
        };
        let mut p_url = {
            let v = extension_setting_prop(tool, &settings, p, "url");
            if v.is_null() {
                let d = extension_default_value(tool, p, "url");
                if d.is_null() {
                    extension_default_value(tool, p, "target_link_uri")
                } else {
                    d
                }
            } else {
                v
            }
        };

        let mut p_obj = Map::new();
        p_obj.insert("message_type".into(), msg_type.clone());
        p_obj.insert("url".into(), p_url.clone());
        p_obj.insert("title".into(), json!(label_for(tool, &settings, Some(p), "en")));

        if p == "global_navigation" {
            let icon_url = extension_setting_prop(tool, &settings, "global_navigation", "icon_url");
            let icon_svg = extension_setting_prop(tool, &settings, "global_navigation", "icon_svg_path_64");
            let window_target = extension_setting_prop(tool, &settings, "global_navigation", "windowTarget");
            let cid = tool.context_id.unwrap_or(0);
            let html_url = if window_target.as_str() == Some("_blank") {
                format!("/accounts/{cid}/external_tools/{}?display=borderless&launch_type=global_navigation", tool.id)
            } else {
                format!("/accounts/{cid}/external_tools/{}?launch_type=global_navigation", tool.id)
            };
            p_obj.insert("icon_url".into(), icon_url);
            p_obj.insert("icon_svg_path_64".into(), icon_svg);
            p_obj.insert("html_url".into(), json!(html_url));
        }

        if p == "ActivityAssetProcessor" || p == "ActivityAssetProcessorContribution" {
            let icon_url = extension_setting_prop(tool, &settings, p, "icon_url");
            p_obj.insert("icon_url".into(), icon_url);
            p_obj.insert("tool_name_for_default_icon".into(), json!(tool.name));
        }

        if target_link_uri_flag && (p == "assignment_edit" || p == "assignment_view") {
            let tlu = extension_setting_prop(tool, &settings, p, "target_link_uri");
            if let Some(s) = tlu.as_str().filter(|s| !s.is_empty()) {
                p_url = json!(s);
                p_obj.insert("url".into(), p_url);
            }
        }

        let mt_str = msg_type.as_str().unwrap_or("");
        if CONTENT_MESSAGE_TYPES.contains(&mt_str) || p == "resource_selection" {
            for prop in ["selection_width", "selection_height"] {
                let rs_val = extension_setting_prop(tool, &settings, "resource_selection", prop);
                let val = if !rs_val.is_null() {
                    rs_val
                } else {
                    extension_setting_prop(tool, &settings, p, prop)
                };
                if !val.is_null() {
                    p_obj.insert(prop.into(), val);
                }
            }
        }

        for prop in ["launch_width", "launch_height"] {
            let val = extension_setting_prop(tool, &settings, p, prop);
            if !val.is_null() && val != Value::Bool(false) {
                p_obj.insert(prop.into(), val);
            }
        }

        pl_map.insert(p.clone(), Value::Object(p_obj));
    }

    def.insert("placements".into(), Value::Object(pl_map));
    if !context_names.is_empty() {
        let key = (
            tool.context_type.clone().unwrap_or_default(),
            tool.context_id.unwrap_or(0),
        );
        def.insert(
            "context_name".into(),
            context_names
                .get(&key)
                .and_then(|opt| opt.as_deref())
                .map_or(Value::Null, |s| json!(s)),
        );
    }

    Ok(Value::Object(def))
}

fn lti2_launch_definition(
    mh: &MessageHandlerLaunchRow,
    mh_placements: &[String],
    requested: &[String],
) -> Value {
    let host = mh
        .launch_path
        .split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .and_then(|a| a.split(':').next())
        .map(str::to_string);
    let valid_placements: Vec<String> = if mh_placements.is_empty() {
        LEGACY_DEFAULT_PLACEMENTS.iter().map(|s| (*s).to_string()).collect()
    } else {
        mh_placements
            .iter()
            .filter(|p| requested.contains(p))
            .cloned()
            .collect()
    };
    let mut pl_map = Map::new();
    for p in valid_placements {
        pl_map.insert(
            p,
            json!({
                "message_type": mh.message_type,
                "url": mh.launch_path,
                "title": mh.resource_name,
            }),
        );
    }
    json!({
        "definition_type": "Lti::MessageHandler",
        "definition_id": mh.id,
        "name": mh.resource_name,
        "description": mh.resource_description,
        "domain": host,
        "placements": Value::Object(pl_map),
    })
}

// ============================================================================
// `lti/lti_apps#index`
// ============================================================================

enum AppItem {
    ExternalTool(ExternalToolRow),
    ToolProxy(ToolProxyRow),
}

impl AppItem {
    fn merge_entry(&self) -> (usize, i64, &str) {
        match self {
            AppItem::ExternalTool(t) => (0, t.id, &t.name),
            AppItem::ToolProxy(tp) => (1, tp.id, tp.name.as_deref().unwrap_or("")),
        }
    }
}

/// `setup_master_course_restrictions` plus each tool's
/// `master_course_api_restriction_data`, keyed by tool id.
async fn master_course_restriction_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    tool_ids: &[i64],
) -> Result<HashMap<i64, Map<String, Value>>, Fallback> {
    use canvas_db::discussions_store as ddb;
    use canvas_db::page_env_store::{self as pedb, BlueprintStatus};
    use crate::routes::discussions::edit_page::parse_mc_restrictions;

    let mut out = HashMap::new();
    match pedb::course_blueprint_status(pool, course_id).await? {
        BlueprintStatus::Master => {
            let Some(tpl) = ddb::find_full_master_template(pool, course_id).await? else {
                return Ok(out);
            };
            let raw: HashMap<i64, Option<String>> =
                ddb::master_content_tag_restrictions_by_content(pool, tpl.id, "ContextExternalTool", tool_ids)
                    .await?
                    .into_iter()
                    .collect();
            for &id in tool_ids {
                let r = parse_mc_restrictions(raw.get(&id).and_then(|o| o.as_deref()));
                let restricted = r.values().any(|v| !v.is_null() && *v != Value::Bool(false));
                let mut m = Map::new();
                m.insert("is_master_course_master_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(restricted));
                if restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(r));
                }
                out.insert(id, m);
            }
        }
        BlueprintStatus::Child => {
            let mids: Vec<(i64, String)> = db::tool_migration_ids(pool, tool_ids)
                .await?
                .into_iter()
                .filter_map(|(id, m)| m.filter(|m| m.starts_with("mastercourse_")).map(|m| (id, m)))
                .collect();
            let keys: Vec<String> = mids.iter().map(|(_, m)| m.clone()).collect();
            let raw: HashMap<String, Option<String>> =
                ddb::child_content_restrictions_by_migration_ids(pool, &keys).await?.into_iter().collect();
            let on = |r: &Map<String, Value>, k: &str| r.get(k).is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
            for (id, mid) in mids {
                let r = parse_mc_restrictions(raw.get(&mid).and_then(|o| o.as_deref()));
                // `editing_restricted?(:any)` over `restrict_columns :content, :settings`
                let restricted = on(&r, "all") || on(&r, "content") || on(&r, "settings");
                let mut m = Map::new();
                m.insert("is_master_course_child_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(restricted));
                if restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(r));
                }
                out.insert(id, m);
            }
        }
        BlueprintStatus::None => {}
    }
    Ok(out)
}

async fn lti_apps_index_action(e: &Env<'_>, ctx: ContextKind) -> Outcome {
    if !e.grants_context(&ctx, "read_as_admin").await? {
        return e.render(ApiError::Unauthorized);
    }
    let bookmark = parse_merge_page(&e.call.params)?;

    let account_chain = db::account_chain(e.pool, ctx.account_id()).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let root_account_id = ctx.root_account_id();
    let course_ids = match &ctx {
        ContextKind::Course(c) => vec![c.id],
        ContextKind::Account(_) => vec![],
    };

    let mut tools = db::list_active_tools_for_contexts(e.pool, &course_ids, &account_ids, &[]).await?;
    if e.account_flag(root_account_id, "lti_registrations_next").await?
        && tools.iter().any(|t| t.lti_version != "1.1")
    {
        let paths = context_control_paths(&account_ids, course_ids.first().copied());
        let allowed_ids: std::collections::HashSet<i64> =
            db::context_control_available_deployment_ids(e.pool, &paths)
                .await?
                .into_iter()
                .collect();
        tools.retain(|t| t.lti_version == "1.1" || allowed_ids.contains(&t.id));
    }
    let tool_ids: Vec<i64> = tools.iter().map(|t| t.id).collect();

    let proxies = db::find_proxies_for_context(e.pool, ctx.db_type(), ctx.id(), &account_ids, false).await?;

    let mut items: Vec<AppItem> = Vec::with_capacity(tools.len() + proxies.len());
    items.extend(tools.into_iter().map(AppItem::ExternalTool));
    items.extend(proxies.into_iter().map(AppItem::ToolProxy));
    let per_page = e
        .call
        .params
        .get("per_page")
        .map_or(10i64, ruby_to_i)
        .clamp(1, 100) as usize;
    let (items, next) = merge_page(items, AppItem::merge_entry, bookmark.as_ref(), per_page)?;

    let placement_rows = db::placements_for_tools(e.pool, &tool_ids).await?;
    let mut tool_placements: HashMap<i64, Vec<String>> = HashMap::new();
    for (tid, p) in placement_rows {
        tool_placements.entry(tid).or_default().push(p);
    }
    let migrating_ids = db::migrating_tool_ids(e.pool, &tool_ids).await?;
    let rce_fav_ids = account_chain_i64_list(&account_chain, "rce_favorite_tool_ids");
    let top_nav_fav_ids = account_chain_i64_list(&account_chain, "top_nav_favorite_tool_ids");
    let lti2_rereg = e.account_flag(root_account_id, "lti2_rereg").await?;

    let mc_data = match &ctx {
        ContextKind::Course(c) => master_course_restriction_data(e.pool, c.id, &tool_ids).await?,
        ContextKind::Account(_) => HashMap::new(),
    };

    let mut out = Vec::with_capacity(items.len());
    for it in &items {
        match it {
            AppItem::ExternalTool(t) => {
                let s = parse_settings(t.settings.as_deref())?;
                let tp = tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
                let installed_locally =
                    t.context_type.as_deref() == Some(ctx.db_type()) && t.context_id == Some(ctx.id());
                let ctx_opaque = e
                    .opaque_id_for_context(
                        t.context_type.as_deref().unwrap_or(""),
                        t.context_id.unwrap_or(0),
                    )
                    .await?;
                let dep_id = deployment_id(t.id, &ctx_opaque);
                let global_tool_id = e.shard * canvas_core::id::IDS_PER_SHARD + t.id;
                let mut obj = Map::new();
                obj.insert("app_type".into(), json!("ContextExternalTool"));
                obj.insert("app_id".into(), json!(t.id));
                obj.insert("name".into(), json!(t.name));
                obj.insert(
                    "description".into(),
                    t.description.as_deref().map_or(Value::Null, |v| json!(v)),
                );
                obj.insert("installed_locally".into(), json!(installed_locally));
                obj.insert("enabled".into(), json!(true));
                obj.insert(
                    "tool_configuration".into(),
                    placement_object(&s, "tool_configuration").map_or(Value::Null, Value::Object),
                );
                obj.insert(
                    "context".into(),
                    t.context_type.as_deref().map_or(Value::Null, |v| json!(v)),
                );
                obj.insert(
                    "context_id".into(),
                    t.context_id.map_or(Value::Null, |v| json!(v)),
                );
                obj.insert("reregistration_url".into(), Value::Null);
                obj.insert("has_update".into(), Value::Null);
                obj.insert(
                    "lti_version".into(),
                    json!(if t.lti_version == "1.3" { "1.3" } else { "1.1" }),
                );
                obj.insert("deployment_id".into(), json!(dep_id));
                obj.insert(
                    "editor_button_settings".into(),
                    placement_object(&s, "editor_button").map_or(Value::Null, Value::Object),
                );
                obj.insert(
                    "top_navigation_settings".into(),
                    placement_object(&s, "top_navigation").map_or(Value::Null, Value::Object),
                );
                obj.insert("migration_running".into(), json!(migrating_ids.contains(&t.id)));
                if placement_object(&s, "editor_button").is_some() {
                    let fav = match &rce_fav_ids {
                        Some(ids) => ids.contains(&global_tool_id),
                        None => t.is_rce_favorite,
                    };
                    obj.insert("is_rce_favorite".into(), json!(fav));
                }
                if has_placement(t, tp, "top_navigation") {
                    let fav = top_nav_fav_ids
                        .as_ref()
                        .is_some_and(|ids| ids.contains(&global_tool_id));
                    obj.insert("is_top_nav_favorite".into(), json!(fav));
                }
                if let Some(m) = mc_data.get(&t.id) {
                    obj.extend(m.clone());
                }
                out.push(Value::Object(obj));
            }
            AppItem::ToolProxy(tp) => {
                let installed_locally = tp.context_type == ctx.db_type() && tp.context_id == ctx.id();
                let rereg_url = if lti2_rereg
                    && db::tool_proxy_has_reregistration_handler(e.pool, tp.id).await?
                {
                    Some(format!(
                        "{}/{}/{}/lti/tool_proxy_reregistration/{}",
                        e.call.origin,
                        ctx.url_segment(),
                        ctx.id(),
                        tp.id
                    ))
                } else {
                    None
                };
                let has_update = if lti2_rereg {
                    json!(tp.update_payload.as_deref().is_some_and(|s| !s.trim().is_empty()))
                } else {
                    Value::Null
                };
                let mut obj = Map::new();
                obj.insert("app_type".into(), json!("Lti::ToolProxy"));
                obj.insert("app_id".into(), json!(tp.id));
                obj.insert(
                    "name".into(),
                    tp.name.as_deref().map_or(Value::Null, |v| json!(v)),
                );
                obj.insert(
                    "description".into(),
                    tp.description.as_deref().map_or(Value::Null, |v| json!(v)),
                );
                obj.insert("installed_locally".into(), json!(installed_locally));
                obj.insert("enabled".into(), json!(tp.workflow_state == "active"));
                obj.insert("tool_configuration".into(), Value::Null);
                obj.insert("context".into(), json!(tp.context_type));
                obj.insert("context_id".into(), json!(tp.context_id));
                obj.insert(
                    "reregistration_url".into(),
                    rereg_url.map_or(Value::Null, Value::String),
                );
                obj.insert("has_update".into(), has_update);
                obj.insert("lti_version".into(), json!("2.0"));
                out.push(Value::Object(obj));
            }
        }
    }

    let base_url = format!(
        "{}/api/v1/{}/{}/lti_apps",
        e.call.origin,
        ctx.url_segment(),
        ctx.id()
    );
    let link = merge_page_link(&base_url, &e.call.params, per_page as i64, bookmark.as_ref(), next.as_ref());
    Ok(api::with_link(e.call.json(Value::Array(out)), &link))
}

// ============================================================================
// `BookmarkedCollection.merge(["external_tools", ..], ["message_handlers", ..])`
// with `NameBookmarkerBase` leaves: items in `[collation_key(name), id, name]`
// order, then collection index; a page's bookmark is the last item's
// `[collection name, [collation_key, id, name]]`.
// ============================================================================

const MERGE_COLLECTIONS: [&str; 2] = ["external_tools", "message_handlers"];

/// A merged collection's bookmark.
struct MergeBookmark {
    coll: usize,
    key: Vec<u8>,
    id: i64,
    name: String,
}

/// `page`: `first` (or none) or a `bookmark:` token. Tokens this port can't
/// read go to Rails.
fn parse_merge_page(params: &api::Params) -> Result<Option<MergeBookmark>, Fallback> {
    use base64::Engine as _;
    let page = match params.get("page") {
        None | Some("") | Some("first") => return Ok(None),
        Some(p) => p,
    };
    let unusual = || Fallback("lti_apps unusual bookmark page");
    let token = page.strip_prefix("bookmark:").ok_or_else(unusual)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token).map_err(|_| unusual())?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| unusual())?;
    let (Some(coll), Some(leaf)) = (v.get(0).and_then(Value::as_str), v.get(1).and_then(Value::as_array)) else {
        return Err(unusual());
    };
    let coll = MERGE_COLLECTIONS.iter().position(|c| *c == coll).ok_or_else(unusual)?;
    let (Some(bin), Some(id), Some(name), 3) = (
        leaf.first().and_then(|b| b.get("_binary")).and_then(Value::as_str),
        leaf.get(1).and_then(Value::as_i64),
        leaf.get(2).and_then(Value::as_str),
        leaf.len(),
    ) else {
        return Err(unusual());
    };
    let key = base64::engine::general_purpose::STANDARD
        .decode(bin.replace('\n', ""))
        .map_err(|_| unusual())?;
    if v.as_array().map(Vec::len) != Some(2) {
        return Err(unusual());
    }
    Ok(Some(MergeBookmark { coll, key, id, name: name.to_string() }))
}

/// One page of the merged collection, and the next page's bookmark. Each
/// leaf restricts by `(name, id) > bookmark` (`>=` for leaves after the
/// bookmark's collection) in its ICU collation.
fn merge_page<T>(
    items: Vec<T>,
    entry: impl Fn(&T) -> (usize, i64, &str),
    after: Option<&MergeBookmark>,
    per_page: usize,
) -> Result<(Vec<T>, Option<MergeBookmark>), Fallback> {
    let key = |name: &str| {
        canvas_core::icu_collation::collation_key(name).ok_or(Fallback("lti_apps name outside ICU table"))
    };
    let after = match after {
        Some(b) => Some((b.coll, key(&b.name)?, b.id)),
        None => None,
    };
    let mut keyed = Vec::with_capacity(items.len());
    for it in items {
        let (coll, id, name) = entry(&it);
        let (k, name) = (key(name)?, name.to_string());
        if let Some((bcoll, bkey, bid)) = &after {
            let ord = (&k, id).cmp(&(bkey, *bid));
            if ord.is_lt() || (ord.is_eq() && coll <= *bcoll) {
                continue;
            }
        }
        keyed.push((k, id, name, coll, it));
    }
    keyed.sort_by(|a, b| (&a.0, a.1, &a.2, a.3).cmp(&(&b.0, b.1, &b.2, b.3)));
    let more = keyed.len() > per_page;
    keyed.truncate(per_page);
    let next = if more {
        keyed.last().map(|(k, id, name, coll, _)| MergeBookmark { coll: *coll, key: k.clone(), id: *id, name: name.clone() })
    } else {
        None
    };
    Ok((keyed.into_iter().map(|e| e.4).collect(), next))
}

/// `JSONToken.encode`: `{"_binary" => Base64.encode64(key)}`, Rails' JSON,
/// then URL-safe base64 without padding.
fn merge_page_token(b: &MergeBookmark) -> String {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&b.key);
    let mut encode64 = String::new();
    for chunk in b64.as_bytes().chunks(60) {
        encode64.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        encode64.push('\n');
    }
    let json = json!([MERGE_COLLECTIONS[b.coll], [{ "_binary": encode64 }, b.id, b.name]]).to_string();
    // ActiveSupport escapes these in JSON strings
    let json = json
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    format!("bookmark:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json))
}

/// `Api.paginate`'s Link for a bookmarked collection: current, next, first,
/// and last only when there is no next page.
fn merge_page_link(
    base_url: &str,
    params: &api::Params,
    per_page: i64,
    current: Option<&MergeBookmark>,
    next: Option<&MergeBookmark>,
) -> String {
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    let prefix = if query.is_empty() {
        format!("{base_url}?")
    } else {
        format!("{base_url}?{query}&")
    };
    let current = current.map_or_else(|| "first".to_string(), merge_page_token);
    let mut links = vec![format!("<{prefix}page={current}&per_page={per_page}>; rel=\"current\"")];
    if let Some(n) = next {
        links.push(format!("<{prefix}page={}&per_page={per_page}>; rel=\"next\"", merge_page_token(n)));
    }
    links.push(format!("<{prefix}page=first&per_page={per_page}>; rel=\"first\""));
    if next.is_none() {
        links.push(format!("<{prefix}page={current}&per_page={per_page}>; rel=\"last\""));
    }
    links.join(",")
}

// ============================================================================
// `GET /lti/tool_default_icon` (`Lti::ToolDefaultIconController#show`)
// ============================================================================

const ICON_COLORS: [&str; 7] = [
    "#fb5607", "#3a86ff", "#5f9207", "#8338ec", "#d81159", "#390099", "#9e0059",
];

const SVG_FONT_B64: &str = "d09GMgABAAAAAAfMAA8AAAAAD/gAAAdxAAME3QAAAAAAAAAAAAAAAAAAAAAAAAAAGhYbhTQcKgZgP1NUQVREADQRCAqQDIwIATYCJANsCzgABCAFg1YHIBu3DIgehU3ZM3bCI6ltNcnHBB0BtMaavVtENUSSaYYGmQTNPIqGBilrKDRrJEKU/zUAN+2SICGkIZWJ8xOr8asZTA2dVgwq9nSVtM6MMlNnqk87E2uAf//387/m6h36iZPXsSudR2iETCnfzmaOqdelhQZtCXHveNPQNWkphBLYxK2p5yDVK1nJnBe9EwGUA8gQCI0RCFCqtU7I6e59deDW4q1Z4IiA34t6q8l5WaBBCyYioyXCGBLwxZPhnQjhJwuEF9bQIFWU0+IKZX2F9RO9GJLqvyBthv/X/vIizIM5WlrozVtOKnBC7AiT3hm1tUYLiij3vZnFnUIvQZR6fbRu5t/FrVy9Q7slL0vt+MtyiU8tsmT7/y5245vtwgu3p3vY90CeJEn9+dEDb4MkRSNQPLkBIpYCEPAIMgwxEXce5CQ4z3gKwSZikhyhU8iTEgMDK9HTn9mobbUPbNhsWDsW+VE2iKFoUDIX8Ioh+RucVG5GnCPpJwIhXnJhsZ8WTmgMLV392wRUpyZXA+EOoBANdGMRCDQS1AdM/1TbqWYroQDW17KwFA+CSDgLCD2UDXDiVUIDgPQFZFbMgV0YFSJKJhJdu3Qm00QatM6IvHRko6/3fG2AIdALWSmQHwEgAr+eatoYcdwH5ZqyWOTFMG3lcpbpwIo13CQ8y/MNaUgWBdL18Xgcwyg4QVHEFTNWT9JDLrjX3K9FhculQ21tutS1e0yKW81VorKujmEpeYrTZIYROB3lkp0GUIHN575qzHRdc91jHA+eUNVPH7rV3K+97s4L7hPuXyerrt3Lm4vSsnJBIHnSHUTZk0RY+sRcQs9S7nMltk2+QVXeTH3kS+jlgkKikCqKOCknEW4mQRAl10OAsZuMCk+SaowUBFJhHZOmEwkxRe5ki8PqnIwpZIsZmptL743diuQyoerRPXbjA0y4/zincivkpWivX0YSR7kdRCqaPWj0ycnsUEOZXsQVC4+6ms7fkpr0ekC5znVmw9DjmFotpJQ2GB48MdbdfAUwyRcogeSOrqugSoRooF+bRSiKXVyxYkSS3k0rwxQKFnn6leQzZk4oLrZVKOLEckrgKYEsdCdnmzr2xDf4x03t4nO8/zLzYjNsoBV+R5cufTw/N2HPlpJRDbyqRVeLy+umrN4o1sy4O2ufyFFjTu2pSSwM0LOmR72yfaMNMbFjk8yvUP6MwIJunXJNg0t9BjqcYxN+b92f9OtQ2dh+RW2H9Ao1yzQBlKyylH3yQDv+fuOD78lanUHqOvTO60g3y+czM9phthdo7PC5Tz/OqNXfz5z+1OKqa3ZdfM7burq8t7fiFx+DDbTh43DOjuvr7Bs33WkAQ90/a1xTZ1Mlhq0MPxYycHBoRlON49jolJ9bt8f/PTx2cvnqXtqxw2NlLoejacNXjoVXWO+jv3/Vdv0zd6wnZ7Ff3Bma8m7/NEIxBzbQfLrvKX0QwBuXCABGzt6a+AAnT/gNX/3weLdxh9vipQ/Z18+iC4yK1gV5p6H/E/Yw3LRtdeQ47y6TfbrmzD77d9d4+zIk45FO0PPY3uzYuIYw1XbQlPd8U9vknnABs/nVShQUA8Uu+XUNZAN9QLvma1PxKti6wlDiOvqufsMjH2iXzkC7jrxrWF+fSuaK0O+O+7W/ym4PIXbfLZMl/0KsX/ptB7rduHVEM3LDC37z4gR7197lRlPvEnvnhGOQTCPs4dvmeUel3sZFrz42WfYylJy8jmLFgRC178g5ClXvdFWWPbBa+y7rldT64S3uzwj9ZiqkibbssYaM9gHdWK8XXfwsbXpyq1qtafU+f87Cnsdhdfpkg7wpIrljwY2eQHUcoS2frUkbUuAd1Y/gwruPDs1teNZbER7qhbc4cqX1qGUfv1lWHPPBKYhe1M5sNZxmSMZbw1LQFcOHuPvFHd2E3VIZxNzSvVCn8nkXq50+XRsbN02LNWPhPY/GM8t50Fu/EUvgss0pZNTYXvFex149C03veNn8LsOW49VwrJCHLcH3FAMWea02o21XtHtCyXIsnyxb2K4r2kYgL0ZGC6Xmwz1k+ItLbO1tcARGjmaPOc0VEO4KgADyeHtExyOLYxWRn+kmcgAfH/Y1AfjUD6z7/u23qmka2xhQiPSi/26mjhMn+BPoAYRhu21ln4KadkJdZIKNtqKkmIdNcg1MGdDZCkYdRAXmFKJF0S2UeoaAUZukn0LkpygpCmWOYf9ZpDoMLHKgb9E7129Tl9NQFSdBV2yGqmg5HCBAm1gSscR70eZtbBm71CDKALeAzBHqm8yROCs5io/t3UUUTizYvXCJ+qF+BUIBNviEHA8mhHZrwHlK4h8woTO6yJajSB6LVGZWSp2oIEZJZ2GTc3rJYpVWy6M0UJ5saZIlklfXyGdlli3Pf5Tas8RY5Wgx4fzH2FQWwiryJfCTKFsmf7KUCSgyWth7dlhp9c4yxEuUbrBkqfL1j84TwI/Kv8JEGEyrH60Iz4i+jIFE3i2yZVG2dF8lfanEC7KNjUqwZCoJXIxRfElarRWRmrutlCG6/yo4AQAAAA==";

pub async fn tool_default_icon(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call: Call| async move {
        let name = call.params.get("name").unwrap_or("");
        if name.trim().is_empty() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "A tool name must be provided" }),
            )));
        }
        let glyph: String = name
            .chars()
            .find(|c| c.is_ascii_digit() || c.is_alphabetic())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default();
        let md5 = super::crypto::md5_digest(name.as_bytes());
        let hash_int = u128::from_be_bytes(md5);
        let color = ICON_COLORS[(hash_int % 7) as usize];
        let escaped_glyph = crate::page::nav::esc(&glyph);
        let svg = format!(
            r#"<svg viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg">
  <defs>
    <style type="text/css">
      @font-face {{
        font-family: 'Inter';
        font-weight: 1000;
        /* Contains only A-Z */
        src: url(data:font/woff2;base64,{SVG_FONT_B64}) format('woff2');
        unicode-range: U+0000-00FF;
      }}
    </style>
  </defs>
  <rect width="24" height="24" rx="2" fill="{color}" />
  <path
    fill-rule="evenodd" clip-rule="evenodd" fill="white" fill-opacity="0.4"
    d="M19.6863 9.17647C19.6863 11.9012 17.4699 14.1176 14.7452 14.1176H11.9216C9.19692 14.1176 6.98045 11.9012 6.98045 9.17647V7.05882H19.6863V9.17647ZM22.5098 5.64706H21.0981H18.2745V0H16.8628V5.64706H9.80396V0H8.3922V5.64706H5.56867H4.1569V7.05882H5.56867V9.17647C5.56867 12.6791 8.41902 15.5294 11.9216 15.5294H12.6275V20.4706C12.6275 21.6381 11.6774 22.5882 10.5098 22.5882C9.34231 22.5882 8.3922 21.6381 8.3922 20.4706C8.3922 18.5252 6.8082 16.9412 4.86279 16.9412C2.91737 16.9412 1.33337 18.5252 1.33337 20.4706V24H2.74514V20.4706C2.74514 19.3031 3.69526 18.3529 4.86279 18.3529C6.03031 18.3529 6.98043 19.3031 6.98043 20.4706C6.98043 22.416 8.56443 24 10.5098 24C12.4567 24 14.0393 22.416 14.0393 20.4706V15.5294H14.7451C18.2477 15.5294 21.0981 12.6791 21.0981 9.17647V7.05882H22.5098V5.64706Z"
  />
  <text x="50%" y="57%" dominant-baseline="middle" text-anchor="middle"
    font-size="20" font-family="Inter, Arial, sans-serif" font-weight="1000"
    fill="white">{escaped_glyph}</text>
</svg>


"#
        );
        let mut res = (StatusCode::OK, svg).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("image/svg+xml; charset=utf-8"),
        );
        // 1.month.seconds in ActiveSupport = 30 days = 2592000 (or 30.436875 * 86400 = 2629746)
        res.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=2629746, private"),
        );
        Ok(res)
    })
    .await
}
