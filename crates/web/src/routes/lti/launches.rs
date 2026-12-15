//! External tool launches:
//! - `GET /api/v1/{courses,accounts}/{id}/external_tools/sessionless_launch`
//!   (`ExternalToolsController#generate_sessionless_launch`)
//! - `GET /{courses,accounts}/{id}/external_tools/sessionless_launch`
//!   (`ExternalToolsController#sessionless_launch`)
//! - `GET /courses/{course_id}/external_tools/{id}`
//!   (`ExternalToolsController#show` HTML via shared `page::render`)

use std::collections::BTreeMap;

use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use canvas_core::id::IDS_PER_SHARD;
use canvas_db::lti_rows::{self as db, ExternalToolRow};
use serde_json::{Map, Value, json};

use super::crypto::{RedisClient, hmac_sha1_hex, random_hex, random_uuid_v4, sign_lti1_post_params};
use super::settings::{
    extension_setting_prop, has_placement, label_for, parse_settings, tool_matches_domain,
    tool_matches_host, tool_matches_url, valid_placements,
};
use super::{ContextKind, Env, Outcome, path_id, require_user};

mod content_item;
pub(super) mod messages;
pub(super) mod other_context;
mod deep_linking;
pub(super) mod eula;
pub(super) mod jwt_token;
pub(crate) use jwt_token::course_jwt_token;
mod report_review;
pub(crate) use report_review::{launch_report, launch_settings};
pub(crate) use eula::eula_launch_urls;
mod resource_link;
mod variables;
pub(super) use variables::membership_custom;
pub(crate) use eula::{account_eula_launch, course_eula_launch};
use crate::AppState;
use crate::api::{self, ApiError, Fallback};
use crate::auth::Source;
use crate::page::nav::{Crumb, esc};
use crate::page::{self, AccountShell, CourseShell, LoadOpts, Page, Shell};

const SESSIONLESS_LAUNCH_PREFIX: &str = "external_tool:sessionless_launch:";
const IFRAME_ALLOWANCES: &str = "geolocation *; microphone *; camera *; midi *; encrypted-media *; autoplay *; clipboard-write *; display-capture *; fullscreen *";

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn course_generate_sessionless_launch(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let cid = e.local_id(path_id(&course_id)?)?;
        let Some(c) = db::find_course(e.pool, cid).await? else {
            return e.render(ApiError::NotFound);
        };
        if c.workflow_state == "deleted" {
            return e.render(ApiError::NotFound);
        }
        if !e.grants_course(c.id, "read").await? {
            if e.call.ctx.login.is_none() {
                return Ok(e.call.error(ApiError::Unauthenticated));
            }
            return e.render(e.unauthorized_error());
        }
        generate_sessionless_launch_action(&e, ContextKind::Course(c)).await
    })
    .await
}

pub async fn account_generate_sessionless_launch(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let Some(a) = e.find_account(path_id(&account_id)?).await? else {
            return e.render(ApiError::NotFound);
        };
        if let Some(res) = require_user(&call) {
            return Ok(res);
        }
        generate_sessionless_launch_action(&e, ContextKind::Account(a)).await
    })
    .await
}

pub async fn course_external_tool_show_html(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve(app, req, move |req| async move {
        external_tool_show_html_action(req, course_id, tool_id, &parts).await
    })
    .await
}

// ============================================================================
// `generate_sessionless_launch`
// ============================================================================

async fn generate_sessionless_launch_action(e: &Env<'_>, ctx: ContextKind) -> Outcome {
    let params = &e.call.params;

    crate::after_write::note_context(ctx.db_type(), ctx.id());
    // 1. Check launch_type dispatch
    let resource_link_lookup_uuid = params
        .get("resource_link_lookup_uuid")
        .filter(|s| !s.is_empty());

    let mut launch_url_opt = params.get("url").filter(|s| !s.is_empty()).map(str::to_string);
    let mut assignment_row: Option<db::AssignmentLookupRow> = None;
    let mut assignment_tag: Option<db::ContentTagRow> = None;
    let mut module_item_row: Option<db::ContentTagRow> = None;

    if resource_link_lookup_uuid.is_none() {
        match params.get("launch_type") {
            Some("module_item") => {
                let Some(raw_mid) = params.get("module_item_id").filter(|s| !s.is_empty()) else {
                    return Ok(e.call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "errors": {
                                "module_item_id": [{
                                    "attribute": "module_item_id",
                                    "type": "A module item id must be provided for module item LTI launch",
                                    "message": "A module item id must be provided for module item LTI launch"
                                }]
                            }
                        }),
                    )));
                };
                let mid = e.local_id(raw_mid)?;
                let Some(tag) = db::find_content_tag(e.pool, mid).await? else {
                    return e.render(ApiError::NotFound);
                };
                if tag.context_module_id.is_none() {
                    return Ok(e.call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "errors": {
                                "module_item_id": [{
                                    "attribute": "module_item_id",
                                    "type": "The content tag with the specified id is not a content item",
                                    "message": "The content tag with the specified id is not a content item"
                                }]
                            }
                        }),
                    )));
                }
                if launch_url_opt.is_none() {
                    launch_url_opt = tag.url.clone();
                }
                module_item_row = Some(tag);
            }
            Some("assessment") => {
                // `unless params[:assignment_id]`: only a missing param; "" goes on to `api_find`
                let Some(raw_aid) = params.get("assignment_id") else {
                    return Ok(e.call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "errors": {
                                "assignment_id": [{
                                    "attribute": "assignment_id",
                                    "type": "An assignment id must be provided for assessment LTI launch",
                                    "message": "An assignment id must be provided for assessment LTI launch"
                                }]
                            }
                        }),
                    )));
                };
                let ContextKind::Course(ref course) = ctx else {
                    return e.render(ApiError::NotFound);
                };
                // `api_find`: an id that is neither numeric nor a `sis_*:` lookup finds nothing
                if !raw_aid.contains(':') && canvas_core::id::GlobalId::parse(raw_aid).is_none() {
                    return e.render(ApiError::NotFound);
                }
                let aid = e.local_id(raw_aid)?;
                let Some(asgn) = db::find_assignment_by_id(e.pool, aid).await? else {
                    return e.render(ApiError::NotFound);
                };
                if asgn.context_type != "Course" || asgn.context_id != course.id || asgn.workflow_state == "deleted" {
                    return e.render(ApiError::NotFound);
                }
                let Some(me) = e.user_id() else {
                    return e.render(e.unauthorized_error());
                };
                // Course no longer defines :manage_assignments, so participating
                // students also need :submit after assignment overrides.
                let submit = e.grants_course(course.id, "participate_as_student").await?;
                if !assignment_allowed(&e.call.ctx, e.site_admin, course.id, asgn.id, me, submit).await? {
                    return e.render(e.unauthorized_error());
                }
                let Some(tag) = db::find_assignment_external_tool_tag(e.pool, asgn.id).await? else {
                    return Ok(e.call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "errors": {
                                "assignment_id": [{
                                    "attribute": "assignment_id",
                                    "type": "The assignment must have an external tool tag",
                                    "message": "The assignment must have an external tool tag"
                                }]
                            }
                        }),
                    )));
                };
                if launch_url_opt.is_none() {
                    launch_url_opt = tag.url.clone();
                }
                assignment_row = Some(asgn);
                assignment_tag = Some(tag);
            }
            _ => {}
        }
    }

    let tool_id_param = params.get("id").filter(|s| !s.is_empty());
    let launch_type = params.get("launch_type").filter(|s| !s.is_empty());

    if tool_id_param.is_none()
        && launch_url_opt.is_none()
        && module_item_row.is_none()
        && resource_link_lookup_uuid.is_none()
    {
        let msg = "A tool id, tool url, module item id, or resource link lookup uuid must be provided";
        let err = |attr: &str| json!([{ "attribute": attr, "type": msg, "message": msg }]);
        return Ok(e.call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({
                "errors": {
                    "id": err("id"),
                    "url": err("url"),
                    "module_item_id": err("module_item_id"),
                    "resource_link_lookup_uuid": err("resource_link_lookup_uuid"),
                }
            }),
        )));
    }

    // 2. Load candidate tools in context + account chain
    let chain = db::account_chain(e.pool, ctx.account_id()).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let course_id = match &ctx {
        ContextKind::Course(c) => Some(c.id),
        ContextKind::Account(_) => None,
    };
    let tools = launch_candidates(e.pool, course_id, &account_ids).await?;

    // 3. Resolve tool
    let tool: Option<ExternalToolRow> = if let Some(lookup_uuid) = resource_link_lookup_uuid {
        let rl = db::find_resource_link_by_lookup_uuid(
            e.pool,
            ctx.db_type(),
            ctx.id(),
            lookup_uuid,
        )
        .await?;
        if let Some(rl) = rl {
            if let Some(u) = rl.url.filter(|s| !s.is_empty()) {
                launch_url_opt = Some(u.clone());
                tools
                    .iter()
                    .find(|t| t.id == rl.context_external_tool_id)
                    .cloned()
                    .or_else(|| find_tool_from_url(&tools, &u, None))
            } else if let Some(ref u) = launch_url_opt {
                find_tool_from_url(&tools, u, None)
            } else {
                None
            }
        } else if let Some(ref u) = launch_url_opt {
            find_tool_from_url(&tools, u, None)
        } else {
            return Err(Fallback::raised(
                "ExternalToolsController::InvalidSettingsError",
                "Couldn't find valid settings for this link".into(),
            ));
        }
    } else if let (Some(u), true) = (launch_url_opt.as_deref(), module_item_row.is_none()) {
        let pref_id = tool_id_param.and_then(|s| e.local_id(s).ok());
        find_tool_from_url(&tools, u, pref_id)
    } else if let Some(ref tag) = module_item_row {
        if tag.content_type.as_deref() == Some("ContextExternalTool") {
            tag.content_id.and_then(|cid| tools.iter().find(|t| t.id == cid).cloned())
        } else {
            None
        }
        .or_else(|| tag.url.as_deref().and_then(|u| find_tool_from_url(&tools, u, None)))
    } else if let Some(raw_tid) = tool_id_param {
        let tid = e.local_id(raw_tid)?;
        let root_id = ctx.root_account_id();
        let valid_pl = valid_placements(
            e.account_flag(root_id, "conference_selection").await?,
            e.account_flag(root_id, "lti_asset_processor").await?,
            e.account_flag(root_id, "lti_asset_processor_discussions").await?,
            e.account_flag(root_id, "top_navigation_placement").await?,
        );
        let placement_ok = match launch_type {
            None => true,
            Some(lt) => valid_pl.iter().any(|p| *p == lt),
        };
        if placement_ok {
            tools.iter().find(|t| t.id == tid).cloned()
        } else {
            None
        }
    } else {
        None
    };

    let Some(tool) = tool else {
        return Ok(e.call.json(json!({
            "errors": { "external_tool": "Unable to find a matching external tool" }
        })));
    };
    let settings = parse_settings(tool.settings.as_deref())?;
    let placement_url = launch_type
        .map(|lt| extension_setting_prop(&tool, &settings, lt, "url"))
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.is_empty());
    let effective_url = launch_url_opt
        .clone()
        .or(placement_url)
        .or_else(|| tool.url.clone().filter(|s| !s.is_empty()));
    let Some(effective_url) = effective_url else {
        return Ok(e.call.json(json!({
            "errors": { "external_tool": "Unable to find a matching external tool" }
        })));
    };

    if tool.lti_version == "1.3" {
        let Some(token) = maybe_session_token(e).await? else {
            return e.render(e.unauthorized_error());
        };
        let mut query = BTreeMap::from([("display", "borderless"), ("session_token", token.as_str())]);
        let path = if let (Some(a), Some(tag)) = (&assignment_row, &assignment_tag) {
            resource_link::assignment_migration(&e.call.ctx, a.id, tag.id, &tool, e.shard).await?;
            format!("assignments/{}", a.id)
        } else if let Some(item) = &module_item_row {
            format!("modules/items/{}", item.id)
        } else if (resource_link_lookup_uuid.is_some() || params.get("url").is_some())
            && tool_id_param.is_none() && launch_type.is_none()
        {
            if let Some(uuid) = resource_link_lookup_uuid {
                query.insert("resource_link_lookup_uuid", uuid);
            } else if let Some(url) = params.get("url") {
                query.insert("url", url);
            }
            "external_tools/retrieve".into()
        } else {
            if let Some(placement) = launch_type {
                query.insert("launch_type", placement);
            }
            if resource_link_lookup_uuid.is_none() && let Some(url) = params.get("url") {
                query.insert("launch_url", url);
            }
            format!("external_tools/{}", tool.id)
        };
        let qs = query.into_iter().map(|(k, v)| format!("{k}={}", cgi_escape(v))).collect::<Vec<_>>().join("&");
        let url = format!("{}/{}/{}/{path}?{qs}", e.call.origin, ctx.url_segment(), ctx.id());
        return Ok(e.call.json(json!({"id": tool.id, "name": tool.name, "url": url})));
    }
    let tz_iana = preflight_custom_fields_ctx(&e.call.ctx, &settings, launch_type, false).await?;

    // 4. Build LTI 1.1 OAuth 1.0a signed launch payload
    let return_url = format!("{}/{}/{}", e.call.origin, ctx.url_segment(), ctx.id());
    let link_code = if let Some(tag) = module_item_row.as_ref().or(assignment_tag.as_ref()) {
        opaque_id_for_tag(e, tag.id)?
    } else {
        e.opaque_id_for_context(ctx.db_type(), ctx.id()).await?
    };
    let title_override = module_item_row
        .as_ref()
        .and_then(|t| t.title.as_deref())
        .or_else(|| assignment_row.as_ref().and_then(|a| a.title.as_deref()));

    let mut lti_params = build_lti1_launch_params(
        e,
        &ctx,
        &tool,
        &settings,
        &effective_url,
        &link_code,
        &return_url,
        launch_type,
        title_override,
        assignment_row.as_ref(),
        &tz_iana,
    )
    .await?;

    if let Some(platform) = params.get("platform").filter(|s| !s.is_empty()) {
        lti_params.insert("ext_platform".into(), platform.to_string());
    }

    let disable_post_only = e.account_flag(ctx.root_account_id(), "disable_lti_post_only").await?
        || settings
            .get("oauth_compliant")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let now = e.call.ctx.clock.now().timestamp();
    let nonce = random_hex(24);
    let signed = sign_lti1_post_params(
        lti_params,
        &effective_url,
        &tool.consumer_key,
        &tool.shared_secret,
        disable_post_only,
        now,
        &nonce,
    )
    .ok_or_else(|| Fallback::after_write(crate::after_write::RubyError {
        class: "Lti::Errors::InvalidLaunchUrlError",
        message: format!("Invalid launch url: {effective_url} caused by bad URI (is not URI?): {effective_url:?}"),
    }))?;

    let post_only = settings
        .get("post_only")
        .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
    let final_launch_url = if post_only && !disable_post_only {
        effective_url.split('?').next().unwrap_or(&effective_url).to_string()
    } else {
        effective_url.clone()
    };

    let launch_type_meta = if module_item_row.is_some() || assignment_row.is_some() {
        "content_item"
    } else if tool_id_param.is_some() {
        "direct_link"
    } else {
        "indirect_link"
    };
    let tool_settings_json: Map<String, Value> = signed
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    let launch_settings = json!({
        "launch_url": final_launch_url,
        "tool_name": tool.name,
        "analytics_id": tool.tool_id,
        "tool_settings": tool_settings_json,
        "metadata": {
            "placement": launch_type,
            "launch_type": launch_type_meta,
            "tool_id": tool_id_param,
        }
    });

    // 5. Store launch settings in Redis (300s TTL)
    let verifier = random_hex(32);
    let redis_key = format!("{}:{SESSIONLESS_LAUNCH_PREFIX}{verifier}", ctx.db_type());
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(e.call.ctx.app.test_mode))?;
    let payload_str = serde_json::to_string(&launch_settings).expect("a serde_json Value serializes");
    redis.setex(&redis_key, 300, &payload_str).map_err(|err| err.raised(e.call.ctx.app.test_mode))?;

    // 6. Optional session_token if authenticated via unscoped API access token
    let session_token = maybe_session_token(e).await?;
    let mut qs = format!("verifier={verifier}");
    if let Some(st) = session_token {
        qs = format!("session_token={st}&verifier={verifier}");
    }
    let url = format!(
        "{}/{}/{}/external_tools/sessionless_launch?{qs}",
        e.call.origin,
        ctx.url_segment(),
        ctx.id()
    );

    Ok(e.call.json(json!({
        "id": tool.id,
        "name": tool.name,
        "url": url,
    })))
}

// ============================================================================
// `GET /courses/{course_id}/external_tools/{id}` (HTML via shared `page::render`)
// ============================================================================

/// The student card is the only placement that passes a selected user
/// through to the adapter. Both versions require the same visibility and
/// enrollment checks.
struct CardStudent {
    global_id: i64,
    lti_id: Option<String>,
}

async fn card_student(
    req: &page::Req, shell: &Shell, target: PolicyTarget, tool: &ExternalToolRow,
    settings: &Map<String, Value>, placement: Option<&str>,
) -> Result<Option<CardStudent>, Fallback> {
    let Some(raw) = req.params.get("student_id").filter(|_| placement == Some("student_context_card")) else {
        return Ok(None);
    };
    let pool = req.ctx.app.db.default_pool();
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let uid = api::find::user_id(pool, req.ctx.domain_root_account.id, me, raw).await?.ok_or(Fallback::NOT_FOUND)?;
    if !canvas_db::lti_gates_rows::user_exists(pool, uid).await? {
        return Err(Fallback::NOT_FOUND);
    }
    let PolicyTarget::Course(cid) = target else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'user_has_been_student?' for an instance of Account".into()));
    };
    let permissions = extension_setting_prop(tool, settings, "student_context_card", "required_permissions");
    if !visible_with_permission_check(req, shell, target, tool, settings, placement, permissions.as_str().unwrap_or_default()).await?
        || canvas_db::courses_self_enroll::users_who_have_been_students(pool, cid, &[uid]).await?.is_empty()
    {
        return Err(selection_unauthorized(cid));
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    let (lti_id, _) = db::user_lti_ids(pool, uid).await?;
    Ok(Some(CardStudent { global_id: shard * IDS_PER_SHARD + uid, lti_id }))
}

/// `LtiAdvantageAdapter#generate_lti_params` treats an unspecified message
/// type as a resource link, including when there is no placement.
async fn deep_link_request(req: &page::Req, parts: &Parts, key_id: Option<i64>, placement: Option<&str>, message: &Value) -> Result<bool, Fallback> {
    let message_type = message.as_str();
    if (!matches!(message, Value::Null | Value::Bool(false)) && message_type.is_none())
        || !super::reg_services::supported_message_type(placement, message_type)
    {
        const CLASS: &str = "Lti::InvalidMessageTypeForPlacementError";
        // The adapter captures this exception before re-raising it.
        use canvas_core::yaml::Value as Y;
        let metadata = vec![(Y::Str("developer_key_id".into()), key_id.map_or(Y::Nil, |id| Y::Int(id.into())))];
        // Prepare the HTML rescue before persisting the adapter's own
        // report. The rescue then logs the re-raised exception as well.
        let exception = Fallback::raised(CLASS, CLASS.into());
        api::error_report::capture_with_context(&req.ctx, parts, CLASS, CLASS, metadata, vec![], None)
            .await.map_err(Fallback::after_write)?;
        return Err(exception);
    }
    Ok(message_type == Some("LtiDeepLinkingRequest"))
}

pub(super) fn user_context(req: &page::Req, shell: &Shell, id: i64) -> Option<Value> {
    (id == shell.user.id).then(|| json!({
        "id": id.to_string(),
        "name": shell.user.short_name(),
        "type": "User",
        "url": format!("{}/about/{id}", req.base_url()),
    }))
}

/// These HTML actions skip require_user. Course visibility decides
/// whether a logged-out visitor can launch the tool.
async fn launch_shell(req: &page::Req) -> Result<Shell, Fallback> {
    if req.ctx.login.is_some() { Shell::load(req).await } else { Shell::load_anonymous(req).await }
}

async fn external_tool_show_html_action(
    req: page::Req,
    raw_course_id: String,
    raw_tool_id: String,
    parts: &Parts,
) -> Result<Response, Fallback> {
    let headers = &parts.headers;
    let shard = canvas_db::default_shard_id(req.ctx.app.db.default_pool()).await?;
    let cid = parse_local_id(&raw_course_id, shard)?;
    let tid = parse_local_id(&raw_tool_id, shard).or_else(|e| if e.0 == Fallback::NOT_FOUND.0 { Ok(0) } else { Err(e) })?;


    let shell = launch_shell(&req).await?;
    let cshell = CourseShell::load(&req, &shell, cid, &["read", "manage"]).await?;
    if !cshell.can("read") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Course", cid, None) }));
    }
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let asked_placement = req.params.get("placement").or_else(|| req.params.get("launch_type")).filter(|s| !s.is_empty());
    if let Some(res) = unverified_redirect(&req, &shell, headers, asked_placement.unwrap_or("course_navigation")).await? {
        return Ok(res);
    }
    let chain = db::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let tools = db::list_active_tools_for_contexts(pool, &[course.id], &account_ids, &[]).await?;
    let Some(tool) = tools.into_iter().find(|t| t.id == tid) else {
        return tool_not_found(&req, headers, course.id);
    };
    let is_13 = tool.lti_version == "1.3";

    let placement = req
        .params
        .get("placement")
        .or_else(|| req.params.get("launch_type"))
        .filter(|s| !s.is_empty())
        .unwrap_or("course_navigation");
    let placement_rows = db::placements_for_tools(pool, &[tool.id]).await?;
    let tp: Vec<String> = placement_rows.into_iter().map(|(_, p)| p).collect();
    if !has_placement(&tool, &tp, placement) {
        return tool_not_found(&req, headers, course.id);
    }
    // `ToolFinder.from_id`'s `filter_by_unavailable_context_controls` (1.1 tools pass)
    if is_13
        && page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(course.root_account_id), "lti_registrations_next").await?
    {
        let paths = super::lti_apps::context_control_paths(&account_ids, Some(course.id));
        if !db::context_control_available_deployment_ids(pool, &paths).await?.contains(&tool.id) {
            return tool_not_found(&req, headers, course.id);
        }
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    let msg_type = extension_setting_prop(&tool, &settings, placement, "message_type");
    let content = content_item::Message::prepare(&req, course.id, "Course", &course.name, placement, &msg_type).await?;

    let req_perms = extension_setting_prop(&tool, &settings, placement, "required_permissions")
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let base_url = req.base_url();
    let success_url = if placement == "course_settings_sub_navigation" {
        format!("{base_url}/courses/{}/settings", course.id)
    } else {
        format!("{base_url}/courses/{}", course.id)
    };
    let cancel_url = if placement == "course_home_sub_navigation" {
        format!("{base_url}/courses/{}", course.id)
    } else {
        success_url.clone()
    };
    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let mut error_env = Map::new();
    error_env.insert("redirect_return_success_url".into(), json!(success_url));
    error_env.insert("redirect_return_cancel_url".into(), json!(cancel_url));
    error_env.insert("course_id".into(), json!(course.id));
    error_env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    crate::after_write::note_page(page::Page {
        env: error_env,
        active_tab: Some(format!("context_external_tool_{}", tool.id).into()),
        ..page::Page::default()
    });
    let (student, denied) = match card_student(&req, &shell, PolicyTarget::Course(course.id), &tool, &settings, Some(placement)).await {
        Ok(student) => (student, false),
        Err(e) if e.0 == Fallback::UNAUTHORIZED.0 => (None, true),
        Err(e) if e.0 == Fallback::NOT_FOUND.0 => {
            let page = cshell.page(*crate::after_write::take_page().unwrap_or_default());
            let response = crate::page::error_pages::not_found_in_context(&req, &shell, headers, page).await?;
            if !is_13 {
                eula::context_opaque_id(&req.ctx, &eula::LaunchCtx::course(&course), shard).await?;
            }
            return Ok(response);
        }
        Err(e) => return Err(e),
    };
    let resource_link = LaunchLink::load(&req, "Course", course.id).await?
        .checked(&req, &shell, &account_ids, &tool).await?;
    if denied || (req_perms.is_some() && !visible_with_permission_check(
        &req, &shell, PolicyTarget::Course(course.id), &tool, &settings, Some(placement),
        req_perms.as_deref().unwrap_or_default(),
    ).await?) {
        let tab = format!("context_external_tool_{}", tool.id);
        let s_url = success_url.clone();
        let c_url = cancel_url.clone();
        let fid = tool_form_id.clone();
        let cid_val = course.id;
        let wrap = Box::new(move |p: Page| {
            let mut p = cshell.page(p);
            p.active_tab = Some(tab.into());
            p.env.insert("redirect_return_success_url".into(), json!(s_url));
            p.env.insert("redirect_return_cancel_url".into(), json!(c_url));
            p.env.insert("course_id".into(), json!(cid_val));
            p.env.insert("LTI_TOOL_FORM_ID".into(), json!(fid));
            p
        });
        let res = crate::routes::groups_collab::pages::render_unauthorized_page(&req, &shell, headers, wrap, None, None, false).await?;
        let now = req.ctx.clock.now_naive();
        let enc_key = req.ctx.app.encryption_keys.current();
        // the 1.1 adapter's `prepare_tool_launch` saved the opaque ids
        // before the check; the 1.3 adapter reads nothing yet
        if !is_13 && course.lti_context_id.is_none() {
            let computed = hmac_sha1_hex(&format!("course_{}", shard * IDS_PER_SHARD + course.id), enc_key);
            let _ = db::set_course_lti_context_id(pool, course.id, &computed, now).await;
        }
        if let Some(ref login) = req.ctx.login {
            if !is_13 {
                let computed = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + login.user.id), enc_key);
                let _ = user_opaque_identifier(pool, login.user.id, "Course", course.id, computed, now).await;
            }
            let _ = db::log_asset_user_access(
                pool,
                login.user.id,
                course.id,
                course.root_account_id,
                &format!("context_external_tool_{}", tool.id),
                "external_tools",
                "external_tools",
                Some(tool.name.as_str()),
                now,
            )
            .await;
        }
        return Ok(res);
    }
    let tz_iana = if is_13 { String::new() } else { preflight_custom_fields_ctx(&req.ctx, &settings, Some(placement), true).await? };

    let is_valid_display = |d: &str| {
        matches!(
            d,
            "borderless"
                | "in_rce"
                | "full_width"
                | "in_context"
                | "in_nav_context"
                | "default"
                | "full_width_in_context"
                | "full_width_with_nav"
        )
    };
    let tool_display = extension_setting_prop(&tool, &settings, placement, "display_type")
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| "in_context".to_string());
    let mut display_type = if is_valid_display(&tool_display) {
        tool_display
    } else {
        "default".to_string()
    };
    let display_override = req
        .params
        .get("borderless")
        .map(|_| "borderless")
        .or_else(|| req.params.get("display"));
    if let Some(ov) = display_override {
        if is_valid_display(ov) {
            display_type = ov.to_string();
        }
    }
    let is_in_rce = display_type == "in_rce";
    let is_borderless = display_type == "borderless";
    let quizzes_alert = if is_borderless && tool.tool_id.as_deref() == Some("Quizzes 2") {
        quizzes_next_unavailable_alert(&req, &shell, &course).await?
    } else {
        None
    };

    let preferred_url = req
        .params
        .get("launch_url")
        .filter(|u| tool_matches_host(&tool, u))
        .map(str::to_string);
    let return_url = format!("{base_url}/courses/{}/external_content/success/external_tool_redirect", course.id);
    let launch = if is_13 && deep_link_request(&req, parts, tool.developer_key_id, Some(placement), &msg_type).await? {
        Some(deep_linking::resource_selection_login(
            &req, &shell, &eula::LaunchCtx::course(&course), &tool, &settings, placement, req.params.get("secure_params"),
            &return_url, preferred_url.as_deref(),
        ).await?)
    } else if is_13 {
        // `adapter.target_link_uri`: the param, else the placement's
        // (`extension_setting` is nil without the placement's settings)
        let target_link_uri = match preferred_url {
            Some(u) => u,
            None => deep_linking::target_link_uri(&tool, &settings, placement)?,
        };
        let spec = resource_link::CourseLaunch {
            student: student.as_ref(),
            parent_frame_context: req.params.value("parent_frame_context").map(|p| p.to_json()),
            placement: Some(placement),
            target_link_uri,
            return_url: &return_url,
            tag_id: None,
            assignment: None,
            resource_link,
            link_tag_title: None,
        };
        let form = resource_link::course_login(&req, &shell, &course, &tool, &settings, spec).await?;
        Some((form.action, form.params))
    } else {
        lti11_show_form(&req, &shell, &course, &tool, &settings, preferred_url, content.as_ref(), student.as_ref(), placement, &return_url, shard, &tz_iana).await?
    };

    // Log asset access
    if let Some(ref login) = req.ctx.login {
        let _ = db::log_asset_user_access(
            pool,
            login.user.id,
            course.id,
            course.root_account_id,
            &format!("context_external_tool_{}", tool.id),
            "external_tools",
            "external_tools",
            Some(tool.name.as_str()),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    let Some((resource_url, form_params)) = launch else {
        return launch_url_error(&req, &shell, &format!("{base_url}/courses/{}", course.id));
    };

    let label = label_for(&tool, &settings, Some(placement), "en");
    let post_message_token = random_uuid_v4();
    let analytics_id = tool
        .tool_id
        .clone()
        .unwrap_or_else(|| host_of_url(&resource_url).unwrap_or_else(|| "unknown".into()));
    let resource_path = path_of_url(&resource_url);
    let launch_type_attr = if is_borderless { "self" } else { "" };

    let delay_key = format!(
        "interop_8200_delay_form_submit_{}",
        shell.global_id(shell.root.id)
    );
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?;

    let has_quizzes_alert = quizzes_alert.is_some();
    let html = if let Some(alert) = quizzes_alert {
        alert
    } else if is_in_rce {
        render_launch_iframe_body_only(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &post_message_token,
            launch_type_attr,
            &analytics_id,
            &resource_path,
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    } else {
        render_lti_message_html(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &post_message_token,
            launch_type_attr,
            &analytics_id,
            &resource_path,
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    };

    let mut page = Page::default();
    if is_in_rce {
        page.title = None;
        page.crumbs.push(Crumb { name: label, url: None });
        page.js_bundles.push("external_tools_show");
    } else if has_quizzes_alert {
        page.title = None;
        page.crumbs.push(Crumb { name: label, url: None });
    } else {
        page.title = Some(label.clone());
        // `add_crumb(@tool.label_for(placement, I18n.locale))`, with no link
        page.crumbs.push(Crumb { name: label, url: None });
        page.js_bundles.push("external_tools_show");
        page.js_bundles.push("external_tool_redirect");
        let enhanced_rubrics_assignments =
            page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.site_admin), "enhanced_rubrics_assignments").await?
                && page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Course(course.id), "enhanced_rubrics").await?;
        if !enhanced_rubrics_assignments {
            page.js_bundles.push("edit_rubric");
        }
    }
    // `set_tutorial_js_env`, after `LTI_LAUNCH_RESOURCE_URL` below
    let mut tutorial_env = serde_json::Map::new();
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    crate::page::env_helpers::insert_tutorial_js_env(&mut tutorial_env, pool, &fenv, &shell, true, cshell.can("manage"))
        .await?;
    let mut page = cshell.page(page);
    // `set_active_tab @tool.asset_string`: the tool's course nav tab
    page.active_tab = Some(format!("context_external_tool_{}", tool.id).into());
    if is_in_rce {
        page.in_rce_lti = true;
        page.css_bundles = vec!["external_tool_full_width"];
    } else if is_borderless {
        page.borderless_lti = true;
    } else {
        match display_type.as_str() {
            "full_width" => {
                page.tabs = None;
                page.crumbs.clear();
                page.body_classes
                    .push("full-width ic-no-flex-layout ic-full-screen-lti-tool");
                page.css_bundles.push("external_tool_full_width");
            }
            "full_width_in_context" | "in_nav_context" => {
                page.body_classes.push("full-width");
                page.css_bundles.push("external_tool_full_width_in_context");
            }
            "full_width_with_nav" => {
                page.body_classes
                    .push("full-width ic-full-screen-lti-tool ic-full-width-with-nav");
                page.css_bundles.push("external_tool_full_width_with_nav");
            }
            _ => {
                page.body_classes.push("ic-framed-lti-tool");
            }
        }
    }

    page.env
        .insert("redirect_return_success_url".into(), json!(success_url));
    page.env
        .insert("redirect_return_cancel_url".into(), json!(cancel_url));
    page.env.insert("course_id".into(), json!(course.id));
    page.env
        .insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    page.env
        .insert("LTI_LAUNCH_RESOURCE_URL".into(), json!(resource_url));
    page.env.extend(tutorial_env);
    if let Some(delay) = form_submit_delay.filter(|s| !s.is_empty()) {
        page.env
            .insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    page.content = html;

    page::render(&req, &shell, page).await
}

/// The 1.1 show launch: the launch url and its signed form params, in
/// Rails' order (`None`: `InvalidLaunchUrlError`). Saves the course's
/// `lti_context_id` if unset.
#[allow(clippy::too_many_arguments)]
async fn lti11_show_form(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    preferred_url: Option<String>,
    content: Option<&content_item::Message>,
    student: Option<&CardStudent>,
    placement: &str,
    return_url: &str,
    shard: i64,
    tz_iana: &str,
) -> Result<Option<(String, Vec<(String, String)>)>, Fallback> {
    if matches!(content, Some(content_item::Message::UnsupportedExport)) {
        return Ok(None);
    }
    let pool = req.ctx.app.db.default_pool();
    let placement_url = extension_setting_prop(tool, settings, placement, "url")
        .as_str()
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let effective_url = preferred_url
        .or(placement_url)
        .or_else(|| tool.url.clone().filter(|s| !s.is_empty()))
        .unwrap_or_default();

    let key = req
        .ctx
        .app
        .encryption_keys.current();
    let global_course_id = shard * IDS_PER_SHARD + course.id;
    let link_code = match course.lti_context_id.clone() {
        Some(id) => id,
        None => {
            let computed = hmac_sha1_hex(&format!("course_{global_course_id}"), key);
            db::set_course_lti_context_id(pool, course.id, &computed, req.ctx.clock.now_naive()).await?;
            computed
        }
    };

    // Selection requests build the default LTI parameters before validating
    // the placement. An invalid export fails before that step.
    if matches!(content, Some(content_item::Message::UnsupportedPlacement)) {
        return Ok(None);
    }
    if effective_url.is_empty() {
        return Err(missing_launch_url("Course", course.id));
    }
    let lti_params = build_lti1_html_params(
        req,
        shell,
        content,
        student,
        course,
        tool,
        settings,
        &effective_url,
        &link_code,
        return_url,
        placement,
        shard,
        tz_iana,
    )
    .await?;

    let disable_post_only = page_flag_enabled(
        req,
        shell,
        canvas_db::feature_flags::ContextRef::Account(shell.root.id),
        "disable_lti_post_only",
    )
    .await?
        || settings
            .get("oauth_compliant")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let now = req.ctx.clock.now().timestamp();
    let nonce = random_hex(24);
    let Some(signed) = sign_lti1_post_params(
        lti_params,
        &effective_url,
        &tool.consumer_key,
        &tool.shared_secret,
        disable_post_only,
        now,
        &nonce,
    ) else {
        return Ok(None);
    };

    let post_only = settings
        .get("post_only")
        .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
    let resource_url = if post_only && !disable_post_only {
        effective_url.split('?').next().unwrap_or(&effective_url).to_string()
    } else {
        effective_url.clone()
    };

    Ok(Some((resource_url, oauth_body_order(&signed).into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())))
}

/// `lti_launch`'s `rescue Lti::Errors::InvalidLaunchUrlError` (captured at
/// `:info`): a flash error back to the context. The tool's access is
/// logged first, as `log_asset_access` ran.
fn launch_url_error(req: &page::Req, shell: &Shell, context_url: &str) -> Result<Response, Fallback> {
    let msg = crate::i18n::t(
        &shell.locale,
        "there_was_an_error_generating_the_tool_launch_fb3f47ac",
        "There was an error generating the tool launch",
        &[],
    );
    crate::routes::auth::session_cookie::flash_redirect(&req.ctx, context_url, "error", &msg, true)
}

/// `find_tool`'s `verified_user_check` (skipped for `editor_button`): with
/// the root account's `require_confirmed_email`, a user without an active
/// email gets a flash warning and `redirect_back_or_to root_url`.
async fn unverified_redirect(req: &page::Req, shell: &Shell, headers: &HeaderMap, placement: &str) -> Result<Option<Response>, Fallback> {
    if placement == "editor_button" || !shell.root_settings.truthy("require_confirmed_email") {
        return Ok(None);
    }
    let pool = req.ctx.app.db.default_pool();
    let verified = match req.ctx.login.as_ref() {
        Some(l) => canvas_db::courses_rows::user_has_active_email(pool, l.user.id).await?,
        None => false,
    };
    if verified {
        return Ok(None);
    }
    let (key, default) = match req.ctx.login {
        Some(_) => (
            "complete_registration_by_clicking_the_finish_the_r_6c1c958b",
            "Complete registration by clicking the \u{201c}finish the registration process\u{201d} link sent to your email.",
        ),
        None => ("please_log_in_to_view_this_content_eec6cd0", "Please Log in to view this content"),
    };
    let msg = crate::i18n::t(&shell.locale, key, default, &[]);
    let base = req.base_url();
    let to = crate::redirect::back_or(headers, &base, format!("{base}/")).unwrap_or_else(|| base.clone());
    crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &to, "warning", &msg, true).map(Some)
}

// ============================================================================
// `GET /accounts/{account_id}/external_tools/{id}` (HTML)
// ============================================================================

/// `ExternalToolsController#show` in an account for an LTI 1.1 tool
/// (`account_navigation` unless a placement is named; `global_navigation`
/// returns to the dashboard).
pub(super) async fn account_show_html_with_headers(
    req: page::Req,
    account_id: i64,
    raw_tool_id: String,
    parts: &Parts,
) -> Result<Response, Fallback> {
    let headers = &parts.headers;
    let shard = canvas_db::default_shard_id(req.ctx.app.db.default_pool()).await?;
    let tid = parse_local_id(&raw_tool_id, shard).or_else(|e| if e.0 == Fallback::NOT_FOUND.0 { Ok(0) } else { Err(e) })?;
    if req.ctx.login.is_none() {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::default()));
    }
    let shell = Shell::load(&req).await?;
    let ashell = AccountShell::load(&req, &shell, account_id, &[]).await?;
    let pool = req.ctx.app.db.default_pool();
    let account = db::find_account(pool, account_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let root_account_id = account.root_account_id.filter(|r| *r != 0).unwrap_or(account.id);
    let base_url = req.base_url();
    let back = format!("{base_url}/accounts/{account_id}");
    let placement = req
        .params
        .get("placement")
        .or_else(|| req.params.get("launch_type"))
        .filter(|s| !s.is_empty())
        .unwrap_or("account_navigation")
        .to_string();
    let placement = placement.as_str();
    if let Some(res) = unverified_redirect(&req, &shell, headers, placement).await? {
        return Ok(res);
    }
    let chain = db::account_chain(pool, account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let tools = db::list_active_tools_for_contexts(pool, &[], &account_ids, &[]).await?;
    let placement_rows = db::placements_for_tools(pool, &[tid]).await?;
    let tp: Vec<String> = placement_rows.into_iter().map(|(_, p)| p).collect();
    let tool = tools.into_iter().find(|t| t.id == tid).filter(|t| super::settings::ALL_PLACEMENTS.contains(&placement) && has_placement(t, &tp, placement));
    let Some(tool) = tool else {
        let msg = crate::i18n::t(&shell.locale, "application.errors.invalid_external_tool_id", "Couldn't find valid settings for this tool", &[]);
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &back, "error", &msg, true);
    };
    let is_13 = tool.lti_version == "1.3";
    // `ToolFinder.from_id`'s `filter_by_unavailable_context_controls` (1.1 tools pass)
    if is_13
        && page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(root_account_id), "lti_registrations_next").await?
    {
        let paths = super::lti_apps::context_control_paths(&account_ids, None);
        if !db::context_control_available_deployment_ids(pool, &paths).await?.contains(&tool.id) {
            let msg = crate::i18n::t(&shell.locale, "application.errors.invalid_external_tool_id", "Couldn't find valid settings for this tool", &[]);
            return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &back, "error", &msg, true);
        }
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    let msg_type = extension_setting_prop(&tool, &settings, placement, "message_type");
    let content = content_item::Message::prepare(&req, account.id, "Account", &account.name, placement, &msg_type).await?;

    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let success_url = if placement == "global_navigation" { format!("{base_url}/") } else { back.clone() };
    let mut error_env = Map::new();
    error_env.insert("redirect_return_success_url".into(), json!(success_url));
    error_env.insert("redirect_return_cancel_url".into(), json!(success_url));
    error_env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    crate::after_write::note_page(page::Page {
        env: error_env,
        account_external_tool: true,
        active_tab: Some(format!("context_external_tool_{}", tool.id).into()),
        ..page::Page::default()
    });
    if let Some(rp) = extension_setting_prop(&tool, &settings, placement, "required_permissions").as_str().filter(|s| !s.is_empty()) {
        if !visible_with_permission_check(&req, &shell, PolicyTarget::Account(account.id), &tool, &settings, Some(placement), rp).await? {
            let tab = format!("context_external_tool_{}", tool.id);
            let s_url = success_url.clone();
            let fid = tool_form_id.clone();
            let wrap = Box::new(move |p: Page| {
                let mut p = ashell.page(p);
                p.active_tab = Some(tab.into());
                p.account_external_tool = true;
                p.env.insert("redirect_return_success_url".into(), json!(s_url));
                p.env.insert("redirect_return_cancel_url".into(), json!(s_url));
                p.env.insert("LTI_TOOL_FORM_ID".into(), json!(fid));
                p
            });
            let res = crate::routes::groups_collab::pages::render_unauthorized_page(&req, &shell, headers, wrap, None, None, false).await?;
            let now = req.ctx.clock.now_naive();
            let enc_key = req.ctx.app.encryption_keys.current();
            // the 1.1 adapter's `prepare_tool_launch` saved the opaque ids
            // before the check; the 1.3 adapter reads nothing yet
            if !is_13 && account.lti_context_id.is_none() {
                let computed = hmac_sha1_hex(&format!("account_{}", shard * IDS_PER_SHARD + account.id), enc_key);
                let _ = db::set_account_lti_context_id(pool, account.id, &computed, now).await;
            }
            if let Some(ref login) = req.ctx.login {
                if !is_13 {
                    let computed = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + login.user.id), enc_key);
                    let _ = user_opaque_identifier(pool, login.user.id, "Account", account.id, computed, now).await;
                }
                let _ = db::log_asset_user_access_in(
                    pool,
                    login.user.id,
                    "Account",
                    account.id,
                    root_account_id,
                    &format!("context_external_tool_{}", tool.id),
                    "external_tools",
                    "external_tools",
                    Some(tool.name.as_str()),
                    now,
                )
                .await;
            }
            return Ok(res);
        }
    }
    let tz_iana = if is_13 { String::new() } else { preflight_custom_fields_ctx(&req.ctx, &settings, Some(placement), true).await? };
    let valid = |d: &str| {
        matches!(
            d,
            "borderless" | "in_rce" | "full_width" | "in_context" | "in_nav_context" | "default" | "full_width_in_context" | "full_width_with_nav"
        )
    };
    let configured = extension_setting_prop(&tool, &settings, placement, "display_type").as_str().map(str::to_string);
    // `ContextExternalTool#display_type`: global navigation is full width
    // unless the placement names a known template
    let mut display_type = if placement == "global_navigation" {
        let own = settings.get(placement).and_then(|p| p.get("display_type")).and_then(Value::as_str);
        match own.filter(|d| valid(d)) {
            Some(_) => configured.unwrap_or_else(|| "full_width".into()),
            None => "full_width".into(),
        }
    } else {
        configured.unwrap_or_else(|| "in_context".into())
    };
    if !valid(&display_type) {
        display_type = "default".into();
    }
    if let Some(ov) = req.params.get("display").filter(|d| valid(d)) {
        display_type = ov.to_string();
    }
    let is_in_rce = display_type == "in_rce";
    let is_borderless = display_type == "borderless";

    let preferred_url = req.params.get("launch_url").filter(|u| tool_matches_host(&tool, u)).map(str::to_string);
    let return_url = format!("{base_url}/accounts/{account_id}/external_content/success/external_tool_redirect");
    let student = card_student(&req, &shell, PolicyTarget::Account(account.id), &tool, &settings, Some(placement)).await?;
    let resource_link = LaunchLink::load(&req, "Account", account_id).await?
        .checked(&req, &shell, &account_ids, &tool).await?;
    let launch = if is_13 {
        let c = eula::LaunchCtx {
            kind: "Account",
            id: account.id,
            name: account.name.clone(),
            label: None,
            lti_context_id: account.lti_context_id.clone(),
            account_id: account.id,
            root_account_id,
        };
        if deep_link_request(&req, parts, tool.developer_key_id, Some(placement), &msg_type).await? {
            Some(deep_linking::resource_selection_login(
                &req, &shell, &c, &tool, &settings, placement, None, &return_url, preferred_url.as_deref(),
            ).await?)
        } else {
        let target_link_uri = match preferred_url {
            Some(u) => u,
            None => deep_linking::target_link_uri(&tool, &settings, placement)?,
        };
        let spec = resource_link::CourseLaunch {
            student: student.as_ref(),
            parent_frame_context: req.params.value("parent_frame_context").map(|p| p.to_json()),
            placement: Some(placement),
            target_link_uri,
            return_url: &return_url,
            tag_id: None,
            assignment: None,
            resource_link,
            link_tag_title: None,
        };
        let form = resource_link::context_login(&req.ctx, &req.params, Some(&shell), &shell.default_host, &req.base_url(), &c, &tool, &settings, spec).await?;
        Some((form.action, form.params))
        }
    } else {
        let placement_url = extension_setting_prop(&tool, &settings, placement, "url").as_str().map(str::to_string).filter(|s| !s.is_empty());
        let effective_url = preferred_url
            .or(placement_url)
            .or_else(|| tool.url.clone().filter(|s| !s.is_empty()))
            .unwrap_or_default();
        let key = req.ctx.app.encryption_keys.current();
        let link_code = match account.lti_context_id.clone() {
            Some(id) => id,
            None => {
                let computed = hmac_sha1_hex(&format!("account_{}", shard * IDS_PER_SHARD + account.id), key);
                if !matches!(content, Some(content_item::Message::UnsupportedExport)) {
                    db::set_account_lti_context_id(pool, account.id, &computed, req.ctx.clock.now_naive()).await?;
                }
                computed
            }
        };
        if effective_url.is_empty() {
            if let Some(login) = &req.ctx.login {
                let computed = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + login.user.id), key);
                user_opaque_identifier(pool, login.user.id, "Account", account.id, computed, req.ctx.clock.now_naive()).await?;
            }
            return Err(missing_launch_url("Account", account.id));
        }
        let lti_account = LtiAccount {
            id: account.id,
            name: account.name.clone(),
            root_account_id,
            sis_source_id: db::account_sis_source_id(pool, account.id).await?,
        };
        let shape = LaunchShape { resource_link_id: &link_code, resource_link_title: &tool.name, resource_type: Some(placement) };
        let lti_params = lti1_html_params(
            &LaunchReq::of(&req, &shell).with_content(content.as_ref(), student.as_ref()),
            LtiContext::Account(&lti_account),
            &tool,
            &settings,
            &effective_url,
            &link_code,
            &return_url,
            &shape,
            shard,
            &tz_iana,
        )
        .await?;
        let disable_post_only = page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.root.id), "disable_lti_post_only")
            .await?
            || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
        let signed = sign_lti1_post_params(
            lti_params,
            &effective_url,
            &tool.consumer_key,
            &tool.shared_secret,
            disable_post_only,
            req.ctx.clock.now().timestamp(),
            &random_hex(24),
        );
        signed.filter(|_| content.as_ref().is_none_or(content_item::Message::supported)).map(|signed| {
            let post_only = settings.get("post_only").is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
            let resource_url = if post_only && !disable_post_only {
                effective_url.split('?').next().unwrap_or(&effective_url).to_string()
            } else {
                effective_url.clone()
            };
            (resource_url, oauth_body_order(&signed).into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>())
        })
    };
    if let Some(ref login) = req.ctx.login {
        let _ = db::log_asset_user_access_in(
            pool,
            login.user.id,
            "Account",
            account.id,
            root_account_id,
            &format!("context_external_tool_{}", tool.id),
            "external_tools",
            "external_tools",
            Some(tool.name.as_str()),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    let Some((resource_url, form_params)) = launch else {
        return launch_url_error(&req, &shell, &format!("{}/accounts/{}", req.base_url(), account.id));
    };
    let label = label_for(&tool, &settings, Some(placement), "en");
    let analytics_id = tool.tool_id.clone().unwrap_or_else(|| host_of_url(&resource_url).unwrap_or_else(|| "unknown".into()));
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?;
    let html = if is_in_rce {
        render_launch_iframe_body_only(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &random_uuid_v4(),
            if is_borderless { "self" } else { "" },
            &analytics_id,
            &path_of_url(&resource_url),
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    } else {
        render_lti_message_html(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &random_uuid_v4(),
            if is_borderless { "self" } else { "" },
            &analytics_id,
            &path_of_url(&resource_url),
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    };
    let mut page = Page::default();
    if is_in_rce {
        page.title = None;
        page.crumbs.push(Crumb { name: label, url: None });
        page.js_bundles.push("external_tools_show");
    } else {
        page.title = Some(label.clone());
        page.crumbs.push(Crumb { name: label, url: None });
        page.js_bundles.push("external_tools_show");
        page.js_bundles.push("external_tool_redirect");
        let enhanced_rubrics_assignments =
            page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.site_admin), "enhanced_rubrics_assignments").await?
                && page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(account.id), "enhanced_rubrics").await?;
        if !enhanced_rubrics_assignments {
            page.js_bundles.push("edit_rubric");
        }
    }
    let mut tutorial_env = serde_json::Map::new();
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    crate::page::env_helpers::insert_tutorial_js_env(&mut tutorial_env, pool, &fenv, &shell, false, false).await?;
    let mut page = ashell.page(page);
    page.active_tab = Some(format!("context_external_tool_{}", tool.id).into());
    page.account_external_tool = true;
    if is_in_rce {
        page.in_rce_lti = true;
        page.css_bundles = vec!["external_tool_full_width"];
    } else if is_borderless {
        page.borderless_lti = true;
    } else {
        match display_type.as_str() {
            "full_width" => {
                page.tabs = None;
                page.crumbs.clear();
                page.body_classes.push("full-width ic-no-flex-layout ic-full-screen-lti-tool");
                page.css_bundles.push("external_tool_full_width");
            }
            "full_width_in_context" | "in_nav_context" => {
                page.body_classes.push("full-width");
                page.css_bundles.push("external_tool_full_width_in_context");
            }
            "full_width_with_nav" => {
                page.body_classes.push("full-width ic-full-screen-lti-tool ic-full-width-with-nav");
                page.css_bundles.push("external_tool_full_width_with_nav");
            }
            _ => page.body_classes.push("ic-framed-lti-tool"),
        }
    }
    page.env.insert("redirect_return_success_url".into(), json!(success_url));
    page.env.insert("redirect_return_cancel_url".into(), json!(success_url));
    page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    page.env.insert("LTI_LAUNCH_RESOURCE_URL".into(), json!(resource_url));
    page.env.extend(tutorial_env);
    if let Some(delay) = form_submit_delay.filter(|s| !s.is_empty()) {
        page.env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    page.content = html;
    page::render(&req, &shell, page).await
}

// ============================================================================
// `GET /users/{user_id}/external_tools/{id}` (`UsersController#external_tool`)
// ============================================================================

pub async fn user_external_tool_html(
    State(app): State<AppState>,
    Path((_user_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve(app, req, move |req| async move { user_external_tool_action(req, tool_id, &parts).await }).await
}

/// A `user_navigation` LTI 1.1 launch for the current user (the path's
/// user is not read), in the domain root account's context.
async fn user_external_tool_action(req: page::Req, raw_tool_id: String, parts: &Parts) -> Result<Response, Fallback> {
    if req.ctx.login.is_none() {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::default()));
    }
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let shell = Shell::load(&req).await?;
    let root = db::find_account(pool, shell.root.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let placement = "user_navigation";
    // `Lti::ToolFinder.from_id!`: a miss raises RecordNotFound
    let Ok(tid) = parse_local_id(&raw_tool_id, shard) else {
        return Err(Fallback::NOT_FOUND);
    };
    let chain = db::account_chain(pool, root.id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let tools = db::list_active_tools_for_contexts(pool, &[], &account_ids, &[]).await?;
    let tp: Vec<String> = db::placements_for_tools(pool, &[tid]).await?.into_iter().map(|(_, p)| p).collect();
    let Some(tool) = tools.into_iter().find(|t| t.id == tid && has_placement(t, &tp, placement)) else {
        return Err(Fallback::NOT_FOUND);
    };
    let is_13 = tool.lti_version == "1.3";
    // `filter_by_unavailable_context_controls` in the domain root account
    if is_13
        && page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(root.id), "lti_registrations_next").await?
    {
        let paths = super::lti_apps::context_control_paths(&account_ids, None);
        if !db::context_control_available_deployment_ids(pool, &paths).await?.contains(&tool.id) {
            return Err(Fallback::NOT_FOUND);
        }
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    if is_13 {
        // `generate_lti_params`: `InvalidMessageTypeForPlacementError`
        // (`user_navigation` takes only resource links)
        deep_link_request(&req, parts, tool.developer_key_id, Some(placement), &extension_setting_prop(&tool, &settings, placement, "message_type")).await?;
    }
    let tz_iana = if is_13 { String::new() } else { preflight_custom_fields_ctx(&req.ctx, &settings, Some(placement), true).await? };
    let login = req.ctx.login.as_ref().ok_or(Fallback::NOT_FOUND)?;
    let me = login.user.id;
    let key = req.ctx.app.encryption_keys.current();
    // `@tool.opaque_identifier_for(@current_user, context: @domain_root_account)`
    let computed = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + me), key);
    // 1.3: the launch saves the same id after its checks
    let link_code = if is_13 {
        String::new()
    } else {
        user_opaque_identifier(pool, me, "Account", root.id, computed, req.ctx.clock.now_naive()).await?
    };
    let base_url = req.base_url();
    let return_url = format!("{base_url}/users/{me}/external_content/success/external_tool_redirect");
    let root_account_id = root.root_account_id.filter(|r| *r != 0).unwrap_or(root.id);
    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let profile = format!("{base_url}/about/{me}");
    let mut error_env = Map::new();
    error_env.insert("redirect_return_success_url".into(), json!(profile));
    error_env.insert("redirect_return_cancel_url".into(), json!(profile));
    error_env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    crate::after_write::note_page(page::Page { env: error_env, ..page::Page::default() });
    crate::after_write::note_context("User", login.user.id);
    let (resource_url, form_params) = if is_13 {
        let target_link_uri = deep_linking::target_link_uri(&tool, &settings, placement)?;
        // the adapter's context is the domain root account
        let c = eula::LaunchCtx {
            kind: "Account",
            id: root.id,
            name: root.name.clone(),
            label: None,
            lti_context_id: root.lti_context_id.clone(),
            account_id: root.id,
            root_account_id,
        };
        let spec = resource_link::CourseLaunch {
            student: None,
            parent_frame_context: None,
            placement: Some(placement),
            target_link_uri,
            return_url: &return_url,
            tag_id: None,
            assignment: None,
            resource_link: None,
            link_tag_title: None,
        };
        let form = resource_link::context_login(&req.ctx, &req.params, Some(&shell), &shell.default_host, &req.base_url(), &c, &tool, &settings, spec).await?;
        (form.action, form.params)
    } else {
        let launch_url = extension_setting_prop(&tool, &settings, placement, "url")
            .as_str()
            .map(str::to_string)
            .filter(|s| !s.is_empty())
            .or_else(|| tool.url.clone().filter(|s| !s.is_empty()))
            .unwrap_or_default();
        let context_id = match root.lti_context_id.clone() {
            Some(id) => id,
            None => {
                let computed = hmac_sha1_hex(&format!("account_{}", shard * IDS_PER_SHARD + root.id), key);
                db::set_account_lti_context_id(pool, root.id, &computed, req.ctx.clock.now_naive()).await?;
                computed
            }
        };
        if launch_url.is_empty() {
            return Err(missing_launch_url("User", login.user.id));
        }
        let lti_account =
            LtiAccount { id: root.id, name: root.name.clone(), root_account_id, sis_source_id: db::account_sis_source_id(pool, root.id).await? };
        let shape = LaunchShape { resource_link_id: &link_code, resource_link_title: &tool.name, resource_type: Some(placement) };
        let lti_params = lti1_html_params(
            &LaunchReq::unselected(&req, &shell),
            LtiContext::Account(&lti_account),
            &tool,
            &settings,
            &launch_url,
            &context_id,
            &return_url,
            &shape,
            shard,
            &tz_iana,
        )
        .await?;
        let disable_post_only = page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.root.id), "disable_lti_post_only")
            .await?
            || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
        let signed = sign_lti1_post_params(
            lti_params,
            &launch_url,
            &tool.consumer_key,
            &tool.shared_secret,
            disable_post_only,
            req.ctx.clock.now().timestamp(),
            &random_hex(24),
        )
        .ok_or_else(|| invalid_launch_url(&launch_url))?;
        let post_only = settings.get("post_only").is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
        let resource_url =
            if post_only && !disable_post_only { launch_url.split('?').next().unwrap_or(&launch_url).to_string() } else { launch_url.clone() };
        (resource_url, oauth_body_order(&signed).into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>())
    };
    let valid = |d: &str| {
        matches!(
            d,
            "borderless" | "in_rce" | "full_width" | "in_context" | "in_nav_context" | "default" | "full_width_in_context" | "full_width_with_nav"
        )
    };
    let configured =
        extension_setting_prop(&tool, &settings, placement, "display_type").as_str().map(str::to_string).unwrap_or_else(|| "in_context".into());
    let mut display_type = if valid(&configured) { configured } else { "default".into() };
    if extension_setting_prop(&tool, &settings, placement, "windowTarget").as_str() == Some("_blank") {
        display_type = "borderless".into();
    }
    let is_in_rce = display_type == "in_rce";
    let is_borderless = display_type == "borderless";
    let label = label_for(&tool, &settings, Some(placement), "en");
    let analytics_id = tool.tool_id.clone().unwrap_or_else(|| host_of_url(&resource_url).unwrap_or_else(|| "unknown".into()));
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?;
    let html = if is_in_rce {
        render_launch_iframe_body_only(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &random_uuid_v4(),
            if is_borderless { "self" } else { "" },
            &analytics_id,
            &path_of_url(&resource_url),
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    } else {
        render_lti_message_html(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &random_uuid_v4(),
            if is_borderless { "self" } else { "" },
            &analytics_id,
            &path_of_url(&resource_url),
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    };
    let mut page = Page {
        title: if is_in_rce { None } else { Some(label) },
        crumbs: vec![Crumb::link(shell.user.short_name().to_string(), format!("/about/{me}"))],
        active_tab: Some(format!("context_external_tool_{}", tool.id).into()),
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        user_current_context: user_context(&req, &shell, me),
        ..Page::default()
    };
    if is_in_rce {
        page.in_rce_lti = true;
        page.css_bundles = vec!["external_tool_full_width"];
        page.js_bundles.push("external_tools_show");
    } else {
        page.js_bundles.push("external_tools_show");
        page.js_bundles.push("external_tool_redirect");
        // `Rubric.enhanced_rubrics_assignments_enabled?(user)`: a user has no `enhanced_rubrics`
        page.js_bundles.push("edit_rubric");
        if is_borderless {
            page.borderless_lti = true;
        } else {
            match display_type.as_str() {
                "full_width" => {
                    page.tabs = None;
                    page.crumbs.clear();
                    page.body_classes.push("full-width ic-no-flex-layout ic-full-screen-lti-tool");
                    page.css_bundles.push("external_tool_full_width");
                }
                "full_width_in_context" | "in_nav_context" => {
                    page.body_classes.push("full-width");
                    page.css_bundles.push("external_tool_full_width_in_context");
                }
                "full_width_with_nav" => {
                    page.body_classes.push("full-width ic-full-screen-lti-tool ic-full-width-with-nav");
                    page.css_bundles.push("external_tool_full_width_with_nav");
                }
                _ => page.body_classes.push("ic-framed-lti-tool"),
            }
        }
    }
    page.env.insert("redirect_return_success_url".into(), json!(profile));
    page.env.insert("redirect_return_cancel_url".into(), json!(profile));
    page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    if let Some(delay) = form_submit_delay.filter(|s| !s.is_empty()) {
        page.env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    page.content = html;
    page::render(&req, &shell, page).await
}

// ============================================================================
// `GET /courses/{course_id}/external_tools/retrieve`
// ============================================================================

pub async fn course_retrieve_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve(app, req, move |req| async move { framed_launch(req, course_id, None, parts).await }).await
}

/// `ExternalToolsController#retrieve` in a course for an LTI 1.1 tool: the
/// tool `Lti::ToolFinder.from_url` matches, launched at that url with no
/// placement, returning to the course.
/// `find_tool_and_url` may still try the supplied URL when a link was
/// requested but missing. `lookup_resource_link` rejects it later.
struct LaunchLink {
    requested: bool,
    row: Option<canvas_db::lti_gates_rows::ResourceLinkRow>,
}

impl LaunchLink {
    async fn load(req: &page::Req, kind: &str, id: i64) -> Result<Self, Fallback> {
        let key = req.params.get("resource_link_id");
        let uuid = key.or_else(|| req.params.get("resource_link_lookup_id"))
            .or_else(|| req.params.get("resource_link_lookup_uuid"));
        let row = match uuid.and_then(canonical_uuid) {
            Some(uuid) => canvas_db::lti_gates_rows::launch_link(
                req.ctx.app.db.default_pool(), kind, id, key.is_some(), &uuid,
            ).await?,
            None => None,
        };
        Ok(Self { requested: uuid.is_some(), row })
    }

    /// Resolve the original installation in this context. An installation
    /// can have been replaced since the link was created.
    async fn current_tool(
        &self, req: &page::Req, shell: &Shell, accounts: &[i64],
    ) -> Result<Option<ExternalToolRow>, Fallback> {
        let Some(row) = &self.row else { return Ok(None) };
        let pool = req.ctx.app.db.default_pool();
        let Some(original) = db::find_external_tool(pool, row.context_external_tool_id).await? else {
            return Ok(None);
        };
        let course = (row.context_type == "Course").then_some(row.context_id);
        let url = original.url.as_deref().or(original.domain.as_deref()).unwrap_or_default();
        ranked_launch_tool(req, shell, course, accounts, row.root_account_id, url, Some(original.id)).await
    }

    async fn checked(
        self, req: &page::Req, shell: &Shell, accounts: &[i64], tool: &ExternalToolRow,
    ) -> Result<Option<canvas_db::lti13_launch::ResourceLink>, Fallback> {
        if !self.requested {
            return Ok(None);
        }
        if self.row.as_ref().is_none_or(|r| r.root_account_id != tool.root_account_id) {
            return Err(Fallback::raised("ExternalToolsController::InvalidSettingsError",
                "Couldn't find valid settings for this link: Resource link not found".into()));
        }
        if let Some(url) = req.params.get("url")
            && !self.current_tool(req, shell, accounts).await?.is_some_and(|t| tool_matches_host(&t, url))
        {
            return Ok(None);
        }
        Ok(self.row.map(|r| canvas_db::lti13_launch::ResourceLink {
            id: r.id, resource_link_uuid: r.resource_link_uuid, custom: r.custom,
            lti_1_1_id: r.lti_1_1_id, title: r.title,
        }))
    }
}

/// `ToolFinder.from_url` with either an existing resource link's tool
/// preference or the client and LTI version requested by `retrieve`.
/// URL lookups follow Lti::ToolFinder's deployment priority. The
/// tool index's alphabetical order can pick an unrelated deployment.
async fn launch_candidates(
    pool: &canvas_db::PgPool,
    course: Option<i64>,
    accounts: &[i64],
) -> Result<Vec<ExternalToolRow>, Fallback> {
    use super::tool_finder::{self, ToolContext};
    let contexts: Vec<_> = course.into_iter().map(ToolContext::Course)
        .chain(accounts.iter().copied().map(ToolContext::Account)).collect();
    Ok(tool_finder::potential_matching_tools(pool, &contexts, false, None, None).await?
        .into_iter().map(|r| r.tool)
        .filter(|t| !matches!(t.workflow_state.as_str(), "deleted" | "disabled"))
        .collect())
}

async fn ranked_launch_tool(
    req: &page::Req, shell: &Shell, course: Option<i64>, accounts: &[i64],
    root: i64, url: &str, original: Option<i64>,
) -> Result<Option<ExternalToolRow>, Fallback> {
    use super::tool_finder::{self, ToolContext};
    let pool = req.ctx.app.db.default_pool();
    let contexts: Vec<_> = course.into_iter().map(ToolContext::Course)
        .chain(accounts.iter().copied().map(ToolContext::Account)).collect();
    let prefer_11 = original.is_none() && req.params.has("prefer_1_1");
    let mut tools = tool_finder::potential_matching_tools(pool, &contexts, prefer_11, original, None).await?;
    tools.retain(|r| !matches!(r.tool.workflow_state.as_str(), "deleted" | "disabled"));
    if tools.iter().any(|r| r.tool.lti_version == "1.3")
        && page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(root), "lti_registrations_next").await?
    {
        let paths = super::lti_apps::context_control_paths(accounts, course);
        let available = db::context_control_available_deployment_ids(pool, &paths).await?;
        tools.retain(|r| r.tool.lti_version == "1.1" || available.contains(&r.tool.id));
    }
    let preferred = original.and_then(|id| tools.iter().find(|r| r.tool.id == id)
        .filter(|r| url.trim().is_empty() || tool_matches_host(&r.tool, url)).map(|r| r.tool.clone()));
    if original.is_some() {
        tools.retain(|r| r.tool.lti_version == "1.3");
    } else if let Some(client) = req.params.get("client_id") {
        let id = api::find::where_id(client);
        tools.retain(|r| id.is_some() && r.tool.developer_key_id == id);
    }
    let matched = tool_finder::first_matching_tool(url, &tools);
    Ok(match preferred {
        Some(t) if t.lti_version == "1.3" || matched.is_none() => Some(t),
        _ => matched,
    })
}

/// `set_extra_csp_frame_ancestor!` applies to retrieve and resource_selection.
async fn framed_launch(
    req: page::Req, course_id: String, tool_id: Option<String>, parts: Parts,
) -> Result<Response, Fallback> {
    let ctx = req.ctx.clone();
    let mut frame = super::authorize::ParentFrame::default();
    let origin = super::authorize::resolve_parent_frame_origin(
        &mut frame, &ctx, req.params.get("parent_frame_context"),
    ).await?.filter(|o| super::authorize::valid_csp_frame_ancestor(o));
    let response = match tool_id {
        Some(tool) => resource_selection_action(req, course_id, tool, &parts, origin).await?,
        None => retrieve_html_action(req, course_id, &parts, origin).await?,
    };
    frame.finish(&ctx, &parts).await?;
    Ok(response)
}

async fn launch_assignment(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
    shard: i64,
    secure_id: Option<&str>,
) -> Result<(Option<db::HomeworkAssignmentRow>, Option<String>), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let key = req.ctx.app.encryption_keys.current();
    let assignment_param = req.params.get("assignment_id").filter(|id| !id.trim().is_empty());
    // `assignment_from_assignment_id`: `api_find(@context.assignments.active, ...)`,
    // then `UnauthorizedError` unless the user can read it.
    let assignment_id = match (assignment_param, secure_id) {
        (Some(raw), _) => Some(parse_local_id(raw, shard)?),
        (None, Some(lti_id)) if !lti_id.is_empty() => {
            db::find_assignment_by_lti_context_id(pool, lti_id).await?
                .filter(|a| a.context_type == "Course" && a.context_id == course.id && a.workflow_state != "deleted")
                .map(|a| a.id)
        }
        _ => None,
    };
    let mut link_override = None;
    let assignment = match assignment_id {
        None => None,
        Some(aid) => {
            let Some(a) = db::find_active_course_assignment(pool, course.id, aid).await? else {
                return Err(Fallback::NOT_FOUND);
            };
            let me = req.ctx.login.as_ref().map(|l| l.user.id).ok_or_else(|| selection_unauthorized(course.id))?;
            if !assignment_readable(req, shell, course.id, a.id, me).await? {
                return Err(selection_unauthorized(course.id));
            }
            // `quiz_lti?` and this flag swap in the assignment's link code and title.
            let tag = db::find_assignment_external_tool_tag(pool, a.id).await?;
            let quiz = match tag.as_ref().and_then(|t| t.content_id) {
                Some(id) if a.submission_types.as_deref() == Some("external_tool") => {
                    db::find_external_tool(pool, id).await?.is_some_and(|t| t.tool_id.as_deref() == Some("Quizzes 2"))
                }
                _ => false,
            };
            if quiz || page_flag_enabled(
                    req,
                    shell,
                    canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
                    "lti_resource_link_id_speedgrader_launches_reference_assignment",
                )
                .await?
            {
                if let Some(tag) = tag {
                    link_override = Some(hmac_sha1_hex(&format!("content_tag_{}", shard * IDS_PER_SHARD + tag.id), key));
                }
            }
            Some(a)
        }
    };

    Ok((assignment, link_override))
}

async fn retrieve_html_action(
    mut req: page::Req, raw_course_id: String, parts: &Parts, origin: Option<String>,
) -> Result<Response, Fallback> {
    let headers = &parts.headers;
    let shard = canvas_db::default_shard_id(req.ctx.app.db.default_pool()).await?;
    let cid = parse_local_id(&raw_course_id, shard)?;
    let shell = launch_shell(&req).await?;
    let cshell = CourseShell::load(&req, &shell, cid, &["read"]).await?;
    if !cshell.can("read") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", cid, None)
        }));
    }
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let chain = db::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let link = LaunchLink::load(&req, "Course", cid).await?;
    let (url, found) = if let Some(url) = link.row.as_ref().and_then(|l| l.url.clone()) {
        (Some(url), link.current_tool(&req, &shell, &account_ids).await?)
    } else if let Some(value @ (api::Param::Hash(_) | api::Param::List(_))) = req.params.value("url") {
        let receiver = match value {
            api::Param::Hash(_) => "ActionController::Parameters",
            _ => "Array",
        };
        crate::after_write::note_context("Course", cid);
        return Err(Fallback::raised("NoMethodError", format!("undefined method 'gsub' for an instance of {receiver}")));
    } else if let Some(url) = req.params.get("url") {
        let found = ranked_launch_tool(&req, &shell, Some(cid), &account_ids, course.root_account_id, url, None).await?;
        (Some(url.to_owned()), found)
    } else {
        (None, None)
    };
    let (Some(url), Some(tool)) = (url, found) else {
        // `invalid_settings_error`, rescued as `InvalidSettingsError`
        let msg = crate::i18n::t(&shell.locale, "application.errors.invalid_external_tool", "Couldn't find valid settings for this link", &[]);
        let to = format!("{}/courses/{}", req.base_url(), course.id);
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &to, "error", &msg, true);
    };
    let is_13 = tool.lti_version == "1.3";
    let placement = req.params.get("placement").or_else(|| req.params.get("launch_type")).filter(|s| !s.is_empty()).map(str::to_string);
    let placement = placement.as_deref();
    if link.requested && link.row.as_ref().is_none_or(|l| l.root_account_id != tool.root_account_id) {
        if let Some(login) = &req.ctx.login {
            db::log_asset_user_access(pool, login.user.id, course.id, course.root_account_id,
                &format!("context_external_tool_{}", tool.id), "external_tools", "external_tools",
                Some(&tool.name), req.ctx.clock.now_naive()).await?;
        }
        let msg = "Couldn't find valid settings for this link: Resource link not found";
        let to = format!("{}/courses/{}", req.base_url(), course.id);
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &to, "error", msg, true);
    }
    let resource_link = link.checked(&req, &shell, &account_ids, &tool).await?;
    let claims = match req.params.get("secure_params").filter(|s| !s.trim().is_empty())
        .map(|token| super::crypto::decode_canvas_jwt(token, req.ctx.clock.now(), false)).transpose()
    {
        Ok(claims) => claims,
        Err(_) => {
            let nf = crate::page::error_pages::NotFound { layout: Some(Box::new(move |p| cshell.page(p))), ..Default::default() };
            return crate::page::error_pages::render_unreported(&mut req, Some(&shell), headers, nf, StatusCode::UNAUTHORIZED).await;
        }
    };
    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    if placement == Some("collaboration")
        && let Some(raw) = req.params.get("content_item_id").filter(|id| !id.trim().is_empty())
    {
        let id = parse_local_id(raw, shard)?;
        let collab = canvas_db::groups_collab_store::find_collaboration(pool, id).await?;
        if !collab.is_some_and(|c| c.kind.as_deref() == Some("ExternalToolCollaboration")) {
            let mut page = cshell.page(Page::default());
            page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
            return crate::page::error_pages::not_found_in_context(&req, &shell, headers, page).await;
        }
    }
    let secure_id = claims.as_ref().and_then(|c| c.get("lti_assignment_id")).and_then(Value::as_str);
    let (assignment, link_override) = match launch_assignment(&req, &shell, &course, shard, secure_id).await {
        Err(f) if f.0 == Fallback::NOT_FOUND.0 => {
            let mut page = cshell.page(Page::default());
            page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
            return crate::page::error_pages::not_found_in_context(&req, &shell, headers, page).await;
        }
        result => result?,
    };
    let settings = parse_settings(tool.settings.as_deref())?;
    let student = card_student(&req, &shell, PolicyTarget::Course(course.id), &tool, &settings, placement).await?;
    let prop = |key: &str| match placement {
        Some(p) => extension_setting_prop(&tool, &settings, p, key),
        None => settings.get(key).filter(|v| !v.is_null() && **v != Value::Bool(false)).cloned().unwrap_or(Value::Null),
    };
    let content = match placement {
        Some(pl) => content_item::Message::prepare(&req, course.id, "Course", &course.name, pl, &prop("message_type")).await?,
        None => None,
    };
    if let Some(rp) = prop("required_permissions").as_str().filter(|s| !s.is_empty()) {
        if !visible_with_permission_check(&req, &shell, PolicyTarget::Course(course.id), &tool, &settings, placement, rp).await? {
            let fid = tool_form_id.clone();
            let wrap = Box::new(move |p: Page| {
                let mut p = cshell.page(p);
                p.env.insert("LTI_TOOL_FORM_ID".into(), json!(fid));
                p
            });
            let res = crate::routes::groups_collab::pages::render_unauthorized_page(&req, &shell, headers, wrap, None, None, false).await?;
            let now = req.ctx.clock.now_naive();
            let enc_key = req.ctx.app.encryption_keys.current();
            // the 1.1 adapter's `prepare_tool_launch` saved the opaque ids
            // before the check; the 1.3 adapter reads nothing yet
            if !is_13 && course.lti_context_id.is_none() {
                let computed = hmac_sha1_hex(&format!("course_{}", shard * IDS_PER_SHARD + course.id), enc_key);
                let _ = db::set_course_lti_context_id(pool, course.id, &computed, now).await;
            }
            if let Some(ref login) = req.ctx.login {
                if !is_13 {
                    let computed = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + login.user.id), enc_key);
                    let _ = user_opaque_identifier(pool, login.user.id, "Course", course.id, computed, now).await;
                }
                let _ = db::log_asset_user_access(
                    pool,
                    login.user.id,
                    course.id,
                    course.root_account_id,
                    &format!("context_external_tool_{}", tool.id),
                    "external_tools",
                    "external_tools",
                    Some(tool.name.as_str()),
                    now,
                )
                .await;
            }
            return Ok(res);
        }
    }
    let tz_iana = if is_13 { String::new() } else { preflight_custom_fields_ctx(&req.ctx, &settings, placement, true).await? };
    let is_valid_display = |d: &str| {
        matches!(
            d,
            "borderless" | "in_rce" | "full_width" | "in_context" | "in_nav_context" | "default" | "full_width_in_context" | "full_width_with_nav"
        )
    };
    let tool_display = prop("display_type").as_str().map(str::to_string).unwrap_or_else(|| "in_context".to_string());
    let mut display_type = if is_valid_display(&tool_display) { tool_display } else { "default".to_string() };
    let display_override = req.params.get("borderless").map(|_| "borderless").or_else(|| req.params.get("display"));
    if let Some(ov) = display_override
        && is_valid_display(ov)
    {
        display_type = ov.to_string();
    }
    let is_in_rce = display_type == "in_rce";
    let is_borderless = display_type == "borderless";
    let quizzes_alert = if is_borderless && tool.tool_id.as_deref() == Some("Quizzes 2") {
        quizzes_next_unavailable_alert(&req, &shell, &course).await?
    } else {
        None
    };

    let base_url = req.base_url();
    // `@return_url ||= url_for(@context)`
    let return_url = format!("{base_url}/courses/{}", course.id);
    let launch = if is_13 && deep_link_request(&req, parts, tool.developer_key_id, placement, &prop("message_type")).await? {
        Some(deep_linking::resource_selection_login(
            &req, &shell, &eula::LaunchCtx::course(&course), &tool, &settings, placement.unwrap_or_default(),
            req.params.get("secure_params"), &return_url, Some(&url),
        ).await?)
    } else if is_13 {
        let spec = resource_link::CourseLaunch {
            student: student.as_ref(),
            parent_frame_context: req.params.value("parent_frame_context").map(|p| p.to_json()),
            placement,
            target_link_uri: url.clone(),
            return_url: &return_url,
            tag_id: None,
            assignment: None,
            resource_link,
            link_tag_title: None,
        };
        let form = resource_link::course_login(&req, &shell, &course, &tool, &settings, spec).await?;
        Some((form.action, form.params))
    } else {
        let key = req.ctx.app.encryption_keys.current();
        let link_code = match course.lti_context_id.clone() {
            Some(id) => id,
            None => {
                let computed = hmac_sha1_hex(&format!("course_{}", shard * IDS_PER_SHARD + course.id), key);
                if !matches!(content, Some(content_item::Message::UnsupportedExport)) {
                    db::set_course_lti_context_id(pool, course.id, &computed, req.ctx.clock.now_naive()).await?;
                }
                computed
            }
        };
        let shape = LaunchShape { resource_link_id: &link_code, resource_link_title: &tool.name, resource_type: placement };
        let mut lti_params =
            lti1_html_params(&LaunchReq::of(&req, &shell).with_content(content.as_ref(), student.as_ref()), LtiContext::Course(&course), &tool, &settings, &url, &link_code, &return_url, &shape, shard, &tz_iana).await?;
        if content.is_none() {
            if let Some(id) = secure_id {
                lti_params.insert("ext_lti_assignment_id".into(), id.to_owned());
            }
            if let Some(code) = link_override {
                lti_params.insert("resource_link_id".into(), code);
                if let Some(title) = assignment.and_then(|a| a.title) {
                    lti_params.insert("resource_link_title".into(), title);
                }
            }
        }
        let disable_post_only = page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.root.id), "disable_lti_post_only")
            .await?
            || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
        let nonce = random_hex(24);
        let signed = sign_lti1_post_params(
            lti_params,
            &url,
            &tool.consumer_key,
            &tool.shared_secret,
            disable_post_only,
            req.ctx.clock.now().timestamp(),
            &nonce,
        );
        signed.filter(|_| content.as_ref().is_none_or(content_item::Message::supported)).map(|signed| {
            let post_only = settings.get("post_only").is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
            let resource_url =
                if post_only && !disable_post_only { url.split('?').next().unwrap_or(&url).to_string() } else { url.clone() };
            (resource_url, oauth_body_order(&signed).into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>())
        })
    };
    if let Some(ref login) = req.ctx.login {
        let _ = db::log_asset_user_access(
            pool,
            login.user.id,
            course.id,
            course.root_account_id,
            &format!("context_external_tool_{}", tool.id),
            "external_tools",
            "external_tools",
            Some(tool.name.as_str()),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    let Some((resource_url, form_params)) = launch else {
        return launch_url_error(&req, &shell, &return_url);
    };
    let label = label_for(&tool, &settings, placement, "en");
    let analytics_id = tool.tool_id.clone().unwrap_or_else(|| host_of_url(&resource_url).unwrap_or_else(|| "unknown".into()));
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?;
    let has_quizzes_alert = quizzes_alert.is_some();
    let html = if let Some(alert) = quizzes_alert {
        alert
    } else if is_in_rce {
        render_launch_iframe_body_only(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &random_uuid_v4(),
            if is_borderless { "self" } else { "" },
            &analytics_id,
            &path_of_url(&resource_url),
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    } else {
        render_lti_message_html(
            &resource_url,
            form_params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            Some(&tool_form_id),
            &random_uuid_v4(),
            if is_borderless { "self" } else { "" },
            &analytics_id,
            &path_of_url(&resource_url),
            "tool_launch",
            &label,
            "100%",
            "100%",
        )
    };
    let mut page = Page::default();
    page.extra_frame_ancestors.extend(origin);
    if is_in_rce {
        page.title = None;
        page.crumbs.push(Crumb { name: tool.name.clone(), url: None });
        page.js_bundles.push("external_tools_show");
    } else if has_quizzes_alert {
        page.title = None;
        page.crumbs.push(Crumb { name: tool.name.clone(), url: None });
    } else {
        page.title = Some(label);
        // `add_crumb(@tool.name)`
        page.crumbs.push(Crumb { name: tool.name.clone(), url: None });
        page.js_bundles.push("external_tools_show");
        let enhanced_rubrics_assignments =
            page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.site_admin), "enhanced_rubrics_assignments").await?
                && page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Course(course.id), "enhanced_rubrics").await?;
        if !enhanced_rubrics_assignments {
            page.js_bundles.push("edit_rubric");
        }
    }
    let mut page = cshell.page(page);
    if is_in_rce {
        page.in_rce_lti = true;
        page.css_bundles = vec!["external_tool_full_width"];
    } else if is_borderless {
        page.borderless_lti = true;
    } else {
        match display_type.as_str() {
            "full_width" => {
                page.tabs = None;
                page.crumbs.clear();
                page.body_classes.push("full-width ic-no-flex-layout ic-full-screen-lti-tool");
                page.css_bundles.push("external_tool_full_width");
            }
            "full_width_in_context" | "in_nav_context" => {
                page.body_classes.push("full-width");
                page.css_bundles.push("external_tool_full_width_in_context");
            }
            "full_width_with_nav" => {
                page.body_classes.push("full-width ic-full-screen-lti-tool ic-full-width-with-nav");
                page.css_bundles.push("external_tool_full_width_with_nav");
            }
            _ => page.body_classes.push("ic-framed-lti-tool"),
        }
    }
    page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    if let Some(delay) = form_submit_delay.filter(|s| !s.is_empty()) {
        page.env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    page.content = html;
    page::render(&req, &shell, page).await
}

// ============================================================================
// `GET /courses/{course_id}/external_tools/{id}/resource_selection`
// ============================================================================

pub async fn course_resource_selection_html(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve(app, req, move |req| async move {
        framed_launch(req, course_id, Some(tool_id), parts).await
    })
    .await
}

/// `POST` to the same action: `resource_selection` skips the authenticity
/// token check.
pub async fn course_resource_selection_post(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve_csrf_exempt(app, req, move |req| async move {
        framed_launch(req, course_id, Some(tool_id), parts).await
    })
    .await
}

fn selection_unauthorized(course_id: i64) -> Fallback {
    Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None))
}

/// A missing LTI 1.1 URL raises from ToolLaunch#generate, after
/// prepare_tool_launch saved the context's opaque identifier.
fn missing_launch_url(kind: &'static str, id: i64) -> Fallback {
    crate::after_write::note_context(kind, id);
    // The only prior write is a lazy opaque id (UPDATE ... WHERE ... IS NULL).
    Fallback::raised("RuntimeError", "URL required for generating LTI content".into())
}

async fn resource_selection_action(
    mut req: page::Req,
    raw_course_id: String,
    raw_tool_id: String,
    parts: &Parts,
    origin: Option<String>,
) -> Result<Response, Fallback> {
    let headers = &parts.headers;
    let shard = canvas_db::default_shard_id(req.ctx.app.db.default_pool()).await?;
    let cid = parse_local_id(&raw_course_id, shard)?;
    let tid = parse_local_id(&raw_tool_id, shard).or_else(|e| if e.0 == Fallback::NOT_FOUND.0 { Ok(0) } else { Err(e) })?;
    let secure_params = req.params.get("secure_params").map(str::to_string);
    let mut selection_type = req
        .params
        .get("placement")
        .or_else(|| req.params.get("launch_type"))
        .unwrap_or("resource_selection")
        .to_string();
    if req.params.get("editor").is_some() {
        selection_type = "editor_button".into();
    }
    if req.params.get("homework").is_some() {
        selection_type = "homework_submission".into();
    }
    let selection_type = selection_type.as_str();

    // `assignment_from_assignment_id` only feeds the 1.1 payload for
    // `generate_post_payload_for_homework_submission`.
    let assignment_param = req.params.get("assignment_id").filter(|s| !s.is_empty()).map(str::to_string);
    let shell = launch_shell(&req).await?;
    let cshell = CourseShell::load_any_root(&req, &shell, cid, &["read"]).await?;
    if !cshell.can("read") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Course", cid, None) }));
    }
    if let Some(res) = unverified_redirect(&req, &shell, headers, selection_type).await? {
        return Ok(res);
    }
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = db::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let chain = db::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let tools = db::list_active_tools_for_contexts(pool, &[course.id], &account_ids, &[]).await?;
    let Some(tool) = tools.into_iter().find(|t| t.id == tid) else {
        return tool_not_found(&req, headers, course.id);
    };
    let claims = match secure_params.as_deref().filter(|s| !s.trim().is_empty())
        .map(|token| super::crypto::decode_canvas_jwt(token, req.ctx.clock.now(), false)).transpose()
    {
        Ok(claims) => claims,
        Err(_) => {
            let nf = crate::page::error_pages::NotFound { layout: Some(Box::new(move |p| cshell.page(p))), ..Default::default() };
            return crate::page::error_pages::render_unreported(&mut req, Some(&shell), headers, nf, StatusCode::UNAUTHORIZED).await;
        }
    };
    if tool.lti_version == "1.3" {
        return lti13_resource_selection(&req, &shell, cshell, &course, &tool, &chain, selection_type, secure_params.as_deref(), assignment_param.as_deref(), parts, origin).await;
    }
    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let mut error_env = Map::new();
    error_env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    crate::after_write::note_page(page::Page { env: error_env, ..page::Page::default() });
    LaunchLink::load(&req, "Course", course.id).await?.checked(&req, &shell, &account_ids, &tool).await?;
    let placement_rows = db::placements_for_tools(pool, &[tool.id]).await?;
    let tp: Vec<String> = placement_rows.into_iter().map(|(_, p)| p).collect();
    if !has_placement(&tool, &tp, selection_type) {
        return tool_not_found(&req, headers, course.id);
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    let msg_type = extension_setting_prop(&tool, &settings, selection_type, "message_type");
    let student = card_student(&req, &shell, PolicyTarget::Course(course.id), &tool, &settings, Some(selection_type)).await?;
    let content = content_item::Message::prepare(&req, course.id, "Course", &course.name, selection_type, &msg_type).await?;
    if let Some(rp) = extension_setting_prop(&tool, &settings, selection_type, "required_permissions")
        .as_str()
        .filter(|s| !s.is_empty())
    {
        if !visible_with_permission_check(&req, &shell, PolicyTarget::Course(course.id), &tool, &settings, Some(selection_type), rp).await? {
            let wrap = Box::new(move |p: Page| cshell.page(p));
            return crate::routes::groups_collab::pages::render_unauthorized_page(&req, &shell, headers, wrap, None, None, false).await;
        }
    }
    let tz_iana = preflight_custom_fields_ctx(&req.ctx, &settings, Some(selection_type), true).await?;

    let placement_url = extension_setting_prop(&tool, &settings, selection_type, "url")
        .as_str()
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let effective_url = placement_url
        .or_else(|| tool.url.clone().filter(|s| !s.is_empty()))
        .unwrap_or_default();

    let base_url = req.base_url();
    let return_url = format!("{base_url}/courses/{}/external_content/success/external_tool_dialog", course.id);
    let key = req
        .ctx
        .app
        .encryption_keys.current();
    let global_course_id = shard * IDS_PER_SHARD + course.id;
    // Rails saves a missing context id only after validating the assignment
    // and the export selections. Compute it now and persist it below.
    let unsaved_link_code = course.lti_context_id.is_none();
    let link_code = course
        .lti_context_id
        .clone()
        .unwrap_or_else(|| hmac_sha1_hex(&format!("course_{global_course_id}"), key));

    let secure_id = claims.as_ref().and_then(|c| c.get("lti_assignment_id")).and_then(Value::as_str);
    let (assignment, link_override) = match launch_assignment(&req, &shell, &course, shard, secure_id).await {
        Err(f) if f.0 == Fallback::NOT_FOUND.0 => {
            let mut page = cshell.page(Page::default());
            page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
            return crate::page::error_pages::not_found_in_context(&req, &shell, headers, page).await;
        }
        result => result?,
    };
    let mut lti_params = build_lti1_html_params(
        &req,
        &shell,
        content.as_ref(),
        student.as_ref(),
        &course,
        &tool,
        &settings,
        &effective_url,
        &link_code,
        &return_url,
        selection_type,
        shard,
        &tz_iana,
    )
    .await?;
    if content.is_none() {
        if let Some(id) = secure_id {
            lti_params.insert("ext_lti_assignment_id".into(), id.to_owned());
        }
        if let Some(code) = link_override {
            lti_params.insert("resource_link_id".into(), code);
            if let Some(title) = assignment.as_ref().and_then(|a| a.title.as_ref()) {
                lti_params.insert("resource_link_title".into(), title.clone());
            }
        }
        let rt = resource_type_keys(selection_type);
        for (k, v) in rt {
            lti_params.insert((*k).into(), (*v).into());
        }
        if let Some(a) = assignment.as_ref().filter(|_| selection_type == "homework_submission") {
            // `LtiOutbound::ToolLaunch#for_homework_submission!` and
            // `add_assignment_substitutions!`, expanded.
            const TYPES: &[(&str, &[&str])] = &[
                ("online_upload", &["file"]),
                ("online_url", &["url"]),
                ("external_tool", &["url", "text"]),
                ("basic_lti_launch", &["url"]),
            ];
            let types: Vec<&str> = a
                .submission_types
                .as_deref()
                .unwrap_or("")
                .split(',')
                .flat_map(|t| TYPES.iter().find(|(k, _)| *k == t).map(|(_, v)| *v).unwrap_or(&[]))
                .copied()
                .collect();
            let exts = canvas_db::serializer_assignment_rows::yaml_string_array(a.allowed_extensions.as_deref())
                .map_err(crate::api::raised::db_err)?
                .unwrap_or_default();
            // `expand_variables!` keeps the variable when the value is nil
            let points = match a.points_possible {
                None => "$Canvas.assignment.pointsPossible".to_string(),
                Some(p) if p.fract() == 0.0 && p.abs() < 1e15 => format!("{}", p as i64),
                Some(p) => format!("{p}"),
            };
            lti_params.insert("ext_content_return_types".into(), types.join(","));
            lti_params.insert("ext_content_file_extensions".into(), exts.join(","));
            lti_params.insert("custom_canvas_assignment_title".into(), a.title.clone().unwrap_or_else(|| "$Canvas.assignment.title".into()));
            lti_params.insert("custom_canvas_assignment_points_possible".into(), points);
        }
        if !rt.is_empty() {
            lti_params.insert("ext_content_return_url".into(), return_url.clone());
        }

    }
    let disable_post_only = page_flag_enabled(
        &req,
        &shell,
        canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
        "disable_lti_post_only",
    )
    .await?
        || settings
            .get("oauth_compliant")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let now = req.ctx.clock.now().timestamp();
    let nonce = random_hex(24);
    let signed = sign_lti1_post_params(
        lti_params,
        &effective_url,
        &tool.consumer_key,
        &tool.shared_secret,
        disable_post_only,
        now,
        &nonce,
    );

    if unsaved_link_code && !matches!(content, Some(content_item::Message::UnsupportedExport)) {
        db::set_course_lti_context_id(pool, course.id, &link_code, req.ctx.clock.now_naive()).await?;
    }
    if effective_url.is_empty() {
        return Err(missing_launch_url("Course", course.id));
    }
    if let Some(ref login) = req.ctx.login {
        let _ = db::log_asset_user_access(
            pool,
            login.user.id,
            course.id,
            course.root_account_id,
            &format!("context_external_tool_{}", tool.id),
            "external_tools",
            "external_tools",
            Some(tool.name.as_str()),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    let Some(signed) = signed.filter(|_| content.as_ref().is_none_or(content_item::Message::supported)) else {
        return launch_url_error(&req, &shell, &format!("{}/courses/{}", req.base_url(), course.id));
    };
    let post_only = settings
        .get("post_only")
        .is_some_and(|v| !v.is_null() && *v != Value::Bool(false));
    let resource_url = if post_only && !disable_post_only {
        effective_url.split('?').next().unwrap_or(&effective_url).to_string()
    } else {
        effective_url.clone()
    };

    let label = label_for(&tool, &settings, Some(selection_type), "en");
    let post_message_token = random_uuid_v4();
    let analytics_id = tool
        .tool_id
        .clone()
        .unwrap_or_else(|| host_of_url(&resource_url).unwrap_or_else(|| "unknown".into()));
    let resource_path = path_of_url(&resource_url);
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?;
    let html = render_lti_message_html(
        &resource_url,
        oauth_body_order(&signed),
        Some(&tool_form_id),
        &post_message_token,
        "self",
        &analytics_id,
        &resource_path,
        "tool_launch",
        &label,
        "100%",
        "100%",
    );

    let mut page = Page::default();
    page.extra_frame_ancestors.extend(origin);
    page.title = Some(label);
    page.js_bundles.push("external_tools_show");
    let enhanced_rubrics_assignments =
        page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.site_admin), "enhanced_rubrics_assignments").await?
            && page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Course(course.id), "enhanced_rubrics").await?;
    if !enhanced_rubrics_assignments {
        page.js_bundles.push("edit_rubric");
    }
    let mut page = cshell.page(page);
    page.borderless_lti = true;
    // `resource_selection` sets `@headers = false`
    page.no_headers = true;
    page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    if let Some(delay) = form_submit_delay.filter(|s| !s.is_empty()) {
        page.env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    page.content = html;
    page::render(&req, &shell, page).await
}

/// LtiOutbound::ToolLaunch#set_resource_type_keys for all launch contexts.
fn resource_type_keys(selection_type: &str) -> &'static [(&'static str, &'static str)] {
    match selection_type {
        "editor_button" => &[
            ("selection_directive", "embed_content"),
            ("ext_content_intended_use", "embed"),
            ("ext_content_return_types", "oembed,lti_launch_url,url,image_url,iframe"),
        ],
        "resource_selection" => &[
            ("selection_directive", "select_link"),
            ("ext_content_intended_use", "navigation"),
            ("ext_content_return_types", "lti_launch_url"),
        ],
        "homework_submission" => &[("ext_content_intended_use", "homework")],
        "migration_selection" => &[
            ("ext_content_intended_use", "content_package"),
            ("ext_content_return_types", "file"),
            ("ext_content_file_extensions", "zip,imscc"),
        ],
        _ => &[],
    }
}

/// `generate_params_deprecated`'s body order: the OAuth header params, the
/// rest sorted, then the signature.
fn oauth_body_order(signed: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
    const HEAD: [&str; 5] = ["oauth_consumer_key", "oauth_signature_method", "oauth_timestamp", "oauth_nonce", "oauth_version"];
    let mut ordered: Vec<(&str, &str)> = HEAD.iter().filter_map(|k| signed.get(*k).map(|v| (*k, v.as_str()))).collect();
    ordered.extend(
        signed
            .iter()
            .filter(|(k, _)| !HEAD.contains(&k.as_str()) && k.as_str() != "oauth_signature")
            .map(|(k, v)| (k.as_str(), v.as_str())),
    );
    if let Some(sig) = signed.get("oauth_signature") {
        ordered.push(("oauth_signature", sig.as_str()));
    }
    ordered
}

/// `resource_selection` for a 1.3 tool: `find_tool`'s placement and context
/// control checks, then the deep linking launch on the borderless page.
#[allow(clippy::too_many_arguments)]
async fn lti13_resource_selection(
    req: &page::Req,
    shell: &Shell,
    cshell: CourseShell,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    chain: &[db::AccountRow],
    selection_type: &str,
    secure_params: Option<&str>,
    assignment_param: Option<&str>,
    parts: &Parts,
    origin: Option<String>,
) -> Result<Response, Fallback> {
    let headers = &parts.headers;
    let pool = req.ctx.app.db.default_pool();
    // `ToolFinder.from_id(placement:)`: a 1.3 tool needs the placement row
    let placements: Vec<String> = db::placements_for_tools(pool, &[tool.id]).await?.into_iter().map(|(_, p)| p).collect();
    if !placements.iter().any(|p| p == selection_type) {
        return tool_not_found(&req, headers, course.id);
    }
    // `filter_by_unavailable_context_controls`
    if page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(course.root_account_id), "lti_registrations_next").await? {
        let ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
        let paths = super::lti_apps::context_control_paths(&ids, Some(course.id));
        if !db::context_control_available_deployment_ids(pool, &paths).await?.contains(&tool.id) {
            return tool_not_found(&req, headers, course.id);
        }
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let mut error_env = Map::new();
    error_env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    crate::after_write::note_page(page::Page { env: error_env, ..page::Page::default() });
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let resource_link = LaunchLink::load(req, "Course", course.id).await?
        .checked(req, shell, &account_ids, tool).await?;
    if let Some(raw) = assignment_param {
        let id = api::find::find_id(raw)?.unwrap_or(0);
        if db::find_active_course_assignment(pool, course.id, id).await?.is_none() {
            let mut page = cshell.page(Page::default());
            page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
            return crate::page::error_pages::not_found_in_context(req, shell, headers, page).await;
        }
        let me = req.ctx.login.as_ref().map(|l| l.user.id).ok_or_else(|| selection_unauthorized(course.id))?;
        if !assignment_readable(req, shell, course.id, id, me).await? {
            return Err(selection_unauthorized(course.id));
        }
    }
    let student = card_student(req, shell, PolicyTarget::Course(course.id), tool, &settings, Some(selection_type)).await?;
    let deep_link = deep_link_request(req, parts, tool.developer_key_id, Some(selection_type),
        &extension_setting_prop(tool, &settings, selection_type, "message_type")).await?;
    if let Some(rp) = extension_setting_prop(tool, &settings, selection_type, "required_permissions")
        .as_str()
        .filter(|s| !s.is_empty())
    {
        if !visible_with_permission_check(req, shell, PolicyTarget::Course(course.id), tool, &settings, Some(selection_type), rp).await? {
            let wrap = Box::new(move |p: Page| cshell.page(p));
            return crate::routes::groups_collab::pages::render_unauthorized_page(req, shell, headers, wrap, None, None, false).await;
        }
    }
    // `deep_linking_cancel_url(include_host: true, placement:)` with the raw
    // `placement` param (nil for `editor`/`homework` alone)
    let raw = req.params.get("placement").or_else(|| req.params.get("launch_type"));
    let enc = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let return_url = match raw {
        Some(p) => format!("{}/deep_linking_cancel?include_host=true&placement={}", req.base_url(), enc(p)),
        None => format!("{}/deep_linking_cancel?include_host=true", req.base_url()),
    };
    let (login_url, params) = if deep_link {
        deep_linking::resource_selection_login(req, shell, &eula::LaunchCtx::course(course), tool, &settings, selection_type, secure_params, &return_url, None).await?
    } else {
        let target_link_uri = deep_linking::target_link_uri(tool, &settings, selection_type)?;
        let spec = resource_link::CourseLaunch {
            student: student.as_ref(),
            parent_frame_context: req.params.value("parent_frame_context").map(|p| p.to_json()),
            placement: Some(selection_type),
            target_link_uri,
            return_url: &return_url,
            tag_id: None,
            assignment: None,
            resource_link,
            link_tag_title: None,
        };
        let form = resource_link::course_login(req, shell, course, tool, &settings, spec).await?;
        (form.action, form.params)
    };
    if let Some(login) = req.ctx.login.as_ref() {
        let _ = db::log_asset_user_access(
            pool,
            login.user.id,
            course.id,
            course.root_account_id,
            &format!("context_external_tool_{}", tool.id),
            "external_tools",
            "external_tools",
            Some(tool.name.as_str()),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    let label = label_for(tool, &settings, Some(selection_type), "en");
    let analytics_id = tool.tool_id.clone().unwrap_or_else(|| host_of_url(&login_url).unwrap_or_else(|| "unknown".into()));
    let html = render_lti_message_html(
        &login_url,
        params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        Some(&tool_form_id),
        &random_uuid_v4(),
        "self",
        &analytics_id,
        &path_of_url(&login_url),
        "tool_launch",
        &label,
        "100%",
        "100%",
    );
    let mut page = Page::default();
    page.extra_frame_ancestors.extend(origin);
    page.title = Some(label);
    page.js_bundles.push("external_tools_show");
    let enhanced_rubrics_assignments =
        page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(shell.site_admin), "enhanced_rubrics_assignments").await?
            && page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Course(course.id), "enhanced_rubrics").await?;
    if !enhanced_rubrics_assignments {
        page.js_bundles.push("edit_rubric");
    }
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?;
    let mut page = cshell.page(page);
    page.borderless_lti = true;
    // `resource_selection` sets `@headers = false`
    page.no_headers = true;
    page.env.insert("LTI_TOOL_FORM_ID".into(), json!(tool_form_id));
    if let Some(delay) = form_submit_delay.filter(|s| !s.is_empty()) {
        page.env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    page.content = html;
    page::render(req, shell, page).await
}

// ============================================================================
// `Test::MockLtiController#login` and `Lti::IMS::AuthenticationController#authorize_redirect`
// ============================================================================

pub async fn mock_lti_login(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let facts = crate::rescue::RequestFacts::with_body(&parts, &bytes);
    let head = parts.clone();
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    page::serve_csrf_exempt(app, req, move |req| mock_lti_login_action(req, facts, head)).await
}

/// `Test::MockLtiController#login` (`test/mock_lti/login.html.erb`, no layout).
async fn mock_lti_login_action(
    mut req: page::Req,
    facts: crate::rescue::RequestFacts,
    parts: axum::http::request::Parts,
) -> Result<Response, Fallback> {
    if !req.ctx.app.test_mode {
        // the `Rails.env.test?` routes: no route elsewhere
        return Err(Fallback::NO_ROUTE);
    }
    let pool = req.ctx.app.db.default_pool();
    let Some(dk) = db::last_developer_key_id(pool).await? else {
        // `DeveloperKey.last.global_id` raises; the controller skips
        // `load_user`, so the 500 page is the logged-out one
        req.ctx.login = None;
        let shell = Shell::load_anonymous(&req).await?;
        let act = crate::rescue::Action {
            controller: "test/mock_lti",
            action: "login",
            path_params: &[],
            format_json: false,
            context: None,
        };
        let raised = crate::rescue::Raised { class: "NoMethodError", message: "undefined method 'global_id' for nil" };
        return crate::rescue::server_error(&req, &shell, &facts, &act, &raised, Page::default()).await;
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let client_id = shard * IDS_PER_SHARD + dk;
    let host = req.test_host.clone().unwrap_or_else(|| "localhost".into());
    let field = |name: &str, value: Option<&str>| match value {
        Some(v) => format!(
            "<input type=\"hidden\" name=\"{name}\" id=\"{name}\" value=\"{}\" autocomplete=\"off\" />",
            esc(v)
        ),
        None => format!("<input type=\"hidden\" name=\"{name}\" id=\"{name}\" autocomplete=\"off\" />"),
    };
    let client = client_id.to_string();
    let redirect_uri = format!("http://{host}/test/mock_lti/ui");
    let fields = [
        field("scope", Some("openid")),
        field("response_type", Some("id_token")),
        field("client_id", Some(&client)),
        field("redirect_uri", Some(&redirect_uri)),
        field("login_hint", req.params.get("login_hint")),
        field("lti_message_hint", req.params.get("lti_message_hint")),
        field("state", Some("asdf")),
        field("response_mode", Some("form_post")),
        field("nonce", Some("jkl")),
        field("prompt", Some("none")),
    ];
    let mut body = format!(
        "<html>\n  <body>\n    <form id=\"redirect-form\" action=\"http://{host}/api/lti/authorize_redirect\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />"
    );
    // `form_tag` adds a token only while forgery protection is on (the
    // test env's default is off)
    if req.ctx.csrf.protect {
        let mut pad = [0u8; 32];
        let _ = getrandom::fill(&mut pad);
        let csrf = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
        body.push_str(&format!(
            "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
            esc(&csrf)
        ));
    }
    for f in fields {
        body.push_str("\n      ");
        body.push_str(&f);
    }
    body.push_str("\n</form>\n    <script type=\"text/javascript\">\n      document.getElementById('redirect-form').submit();\n    </script>\n  </body>\n</html>\n");
    let mut res = (StatusCode::OK, body).into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    page::vary_accept(&parts, &mut res);
    // the controller skips `load_user`: no session is read, so none is
    // logged, stored or reported
    if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
        rc.forget_session_id();
    }
    if let Some(slot) = &req.ctx.session_writes {
        slot.clear();
    }
    let xhr = parts.headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}

pub async fn authorize_redirect(State(app): State<AppState>, req: Request) -> Response {
    page::serve_csrf_exempt(app, req, authorize_redirect_action).await
}

/// Ruby's `CGI.escape` (what `Hash#to_query` uses).
pub(crate) fn cgi_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `redirect_to authorize_redirect_url`: `lti_1_3_authorization_url(params:
/// oidc_params)` moved to the hint's `canvas_domain`.
async fn authorize_redirect_action(req: page::Req) -> Result<Response, Fallback> {
    let json_400 = |body: Value| {
        let mut res = (StatusCode::BAD_REQUEST, body.to_string()).into_response();
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
        );
        res
    };
    let Some(hint) = req.params.get("lti_message_hint").filter(|s| !s.is_empty()) else {
        return Ok(json_400(json!({ "errors": [{ "message": "lti_message_hint is missing" }] })));
    };
    let Ok(claims) = super::crypto::decode_canvas_jwt(hint, req.ctx.clock.now(), false) else {
        return Ok(json_400(json!({ "status": "bad_request", "message": "Invalid lti_message_hint" })));
    };
    let domain = claims
        .get("canvas_domain")
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty())
        .ok_or_else(|| Fallback::nil_method("split"))?;
    // `params.permit(*(OPTIONAL_PARAMS + REQUIRED_PARAMS))`, then `to_query` (sorted)
    let mut pairs = Vec::new();
    for k in [
        "client_id", "login_hint", "lti_message_hint", "nonce", "prompt", "redirect_uri",
        "response_mode", "response_type", "scope", "state",
    ] {
        if let Some(v) = req.params.get(k) {
            pairs.push(format!("{}={}", cgi_escape(k), cgi_escape(v)));
        }
    }
    // `url.host = parts.first; url.port = parts.last if parts.size > 1`
    let (dhost, dport) = match domain.split_once(':') {
        Some((h, p)) => (h.to_string(), Some(p.to_string())),
        None => (domain.to_string(), req.host.split_once(':').map(|(_, p)| p.to_string())),
    };
    let default_port = if req.scheme == "https" { "443" } else { "80" };
    let authority = match dport.filter(|p| p != default_port) {
        Some(p) => format!("{dhost}:{p}"),
        None => dhost,
    };
    let mut url = format!("{}://{authority}/api/lti/authorize", req.scheme);
    if !pairs.is_empty() {
        url.push('?');
        url.push_str(&pairs.join("&"));
    }
    Ok(crate::redirect::found(&url))
}

// ============================================================================
// Helpers
// ============================================================================

fn parse_local_id(raw: &str, shard: i64) -> Result<i64, Fallback> {
    let id = canvas_core::id::GlobalId(api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?);
    Ok(if id.shard() == shard { id.local() } else { id.0 })
}

/// `Lti::ToolFinder.from_url`: the exact, then query-tolerant, then domain
/// match; the preferred tool wins when it `matches_host?` the url, unless it
/// is 1.1 and the match is 1.3.
fn find_tool_from_url(
    tools: &[ExternalToolRow],
    url: &str,
    preferred_tool_id: Option<i64>,
) -> Option<ExternalToolRow> {
    let matched = tools
        .iter()
        .find(|t| tool_matches_url(t, url, true))
        .or_else(|| tools.iter().find(|t| tool_matches_url(t, url, false)))
        .or_else(|| tools.iter().find(|t| tool_matches_domain(t, url)));
    let preferred = preferred_tool_id.and_then(|pid| {
        tools
            .iter()
            .find(|t| t.id == pid && tool_matches_host(t, url))
    });
    match preferred {
        Some(p) if !(matched.is_some_and(|m| m.lti_version == "1.3") && p.lti_version != "1.3") => Some(p.clone()),
        _ => matched.cloned(),
    }
}

pub(super) async fn preflight_custom_fields_ctx(
    ctx: &crate::ctx::Ctx,
    settings: &Map<String, Value>,
    placement: Option<&str>,
    allow_logout_service: bool,
) -> Result<String, Fallback> {
    let pool = ctx.app.db.default_pool();
    let uid = ctx.login.as_ref().map_or(0, |l| l.user.id);
    let (user_tz, root_tz) =
        canvas_db::gradebook_rows::user_and_root_time_zones(pool, uid, ctx.domain_root_account.id).await?;
    variables::preflight_custom_fields(settings, placement, allow_logout_service, user_tz.as_deref(), root_tz.as_deref())
}

fn opaque_id_for_tag(e: &Env<'_>, tag_id: i64) -> Result<String, Fallback> {
    let key = e
        .call
        .ctx
        .app
        .encryption_keys.current();
    let global_id = e.shard * IDS_PER_SHARD + tag_id;
    Ok(hmac_sha1_hex(&format!("content_tag_{global_id}"), key))
}

async fn maybe_session_token(e: &Env<'_>) -> Result<Option<String>, Fallback> {
    let Some(ref login) = e.call.ctx.login else {
        return Ok(None);
    };
    let Source::Token(ref at) = login.source else {
        return Ok(None);
    };
    if let Some(dk) = canvas_db::developer_keys::find(e.pool, at.developer_key_id).await? {
        if dk.require_scopes {
            return Ok(None);
        }
    }
    let Some(ref pseudo) = login
        .real
        .as_ref()
        .and_then(|r| r.pseudonym.as_ref())
        .or(login.pseudonym.as_ref())
    else {
        return Ok(None);
    };
    let key = e
        .call
        .ctx
        .app
        .encryption_keys.current();
    let created_at = e.call.ctx.clock.now().timestamp();
    let pseudo_gid = e.shard * IDS_PER_SHARD + pseudo.id;
    let cur_gid = login
        .real
        .as_ref()
        .map(|_| e.shard * IDS_PER_SHARD + login.user.id);
    let cur_str = cur_gid.map(|id| id.to_string()).unwrap_or_default();
    let sig_str = format!("{created_at}::{pseudo_gid}::{cur_str}::true");
    let sig = hmac_sha1_hex(&sig_str, key);
    let payload = json!({
        "created_at": created_at,
        "pseudonym_id": pseudo_gid,
        "current_user_id": cur_gid,
        "used_remember_me_token": true,
        "consent_from_mobile": Value::Null,
        "signature": {"_binary": format!("{}\n", STANDARD.encode(sig))},
    });
    Ok(Some(api::paginate::json_token_encode(&payload)))
}

#[allow(clippy::too_many_arguments)]
async fn build_lti1_launch_params(
    e: &Env<'_>,
    ctx: &ContextKind,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    effective_url: &str,
    link_code: &str,
    return_url: &str,
    placement: Option<&str>,
    title_override: Option<&str>,
    assignment: Option<&db::AssignmentLookupRow>,
    tz_iana: &str,
) -> Result<BTreeMap<String, String>, Fallback> {
    let mut out = BTreeMap::new();
    let root = db::find_account(e.pool, ctx.root_account_id())
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let key = e
        .call
        .ctx
        .app
        .encryption_keys.current();

    out.insert("lti_message_type".into(), "basic-lti-launch-request".into());
    out.insert("lti_version".into(), "LTI-1p0".into());
    out.insert("resource_link_id".into(), link_code.to_string());
    out.insert(
        "resource_link_title".into(),
        title_override.unwrap_or(&tool.name).to_string(),
    );

    let ctx_opaque = e.opaque_id_for_context(ctx.db_type(), ctx.id()).await?;
    out.insert("context_id".into(), ctx_opaque);
    match ctx {
        ContextKind::Course(c) => {
            out.insert("context_title".into(), c.name.clone());
        }
        ContextKind::Account(a) => {
            out.insert("context_title".into(), a.name.clone());
        }
    }

    let privacy = tool.workflow_state.as_str();
    let is_public = privacy == "public";
    let include_name = is_public || privacy == "name_only";
    let include_email = is_public || privacy == "email_only";

    if let Some(ref login) = e.call.ctx.login {
        let user = &login.user;
        let uname = user.name.as_deref().unwrap_or("");
        let user_opaque = hmac_sha1_hex(&format!("user_{}", e.shard * IDS_PER_SHARD + user.id), key);
        if privacy != "anonymous" || !effective_url.contains("edu-apps.org") {
            out.insert("user_id".into(), user_opaque);
        }
        if include_name {
            out.insert("lis_person_name_full".into(), uname.to_string());
            let (first, last) = uname.split_once(' ').unwrap_or((uname, ""));
            out.insert("lis_person_name_given".into(), first.to_string());
            out.insert("lis_person_name_family".into(), last.to_string());
        }
        if include_email {
            if let Some(ref p) = login.pseudonym {
                out.insert("lis_person_contact_email_primary".into(), p.unique_id.clone());
            }
        }
        if is_public {
            out.insert("custom_canvas_user_id".into(), user.id.to_string());
            if let Some(ref p) = login.pseudonym {
                out.insert("custom_canvas_user_login_id".into(), p.unique_id.clone());
            }
            match ctx {
                ContextKind::Course(c) => {
                    out.insert("custom_canvas_course_id".into(), c.id.to_string());
                    out.insert("custom_canvas_workflow_state".into(), c.workflow_state.clone());
                }
                ContextKind::Account(a) => {
                    out.insert("custom_canvas_account_id".into(), a.id.to_string());
                }
            }
            if let Some(host) = host_of_url(&e.call.origin) {
                out.insert("custom_canvas_api_domain".into(), host);
            }
        }
        let (course_id_opt, ctx_account_id) = match ctx {
            ContextKind::Course(c) => (Some(c.id), c.account_id),
            ContextKind::Account(a) => (None, a.id),
        };
        let computed = compute_lti_roles(
            e.pool,
            user.id,
            course_id_opt,
            ctx_account_id,
            ctx.root_account_id(),
        )
        .await?;
        out.insert("roles".into(), computed.roles);
        out.insert("ext_roles".into(), computed.ext_roles);
        if let Some(state) = computed.enrollment_state {
            out.insert("custom_canvas_enrollment_state".into(), state);
        }
    }

    let dim_param = |key: &str, default: &str| -> String {
        let v = placement
            .map(|p| extension_setting_prop(tool, settings, p, key))
            .filter(|v| !v.is_null())
            .or_else(|| settings.get(key).cloned())
            .unwrap_or(Value::Null);
        match v {
            Value::Number(n) if n.as_i64().unwrap_or(0) > 0 => n.to_string(),
            Value::String(s) if !s.is_empty() && s != "0" => s,
            _ => default.to_string(),
        }
    };
    out.insert("launch_presentation_width".into(), dim_param("selection_width", "800"));
    out.insert("launch_presentation_height".into(), dim_param("selection_height", "400"));
    out.insert("launch_presentation_locale".into(), "en".into());
    out.insert("launch_presentation_document_target".into(), "iframe".into());
    out.insert("launch_presentation_return_url".into(), return_url.to_string());
    if let Some(guid) = root.lti_guid {
        out.insert("tool_consumer_instance_guid".into(), guid);
    }
    out.insert("tool_consumer_instance_name".into(), root.name);
    out.insert("tool_consumer_info_product_family_code".into(), "canvas".into());
    out.insert("tool_consumer_info_version".into(), "cloud".into());
    out.insert("oauth_callback".into(), "about:blank".into());

    if let Some(asgn) = assignment {
        if is_public {
            out.insert("custom_canvas_assignment_id".into(), asgn.id.to_string());
        }
        if let Some(ref title) = asgn.title {
            out.insert("custom_canvas_assignment_title".into(), title.clone());
        }
        if let Some(pts) = asgn.points_possible {
            out.insert("custom_canvas_assignment_points_possible".into(), pts.to_string());
        }
        out.insert(
            "lis_outcome_service_url".into(),
            format!("{}/api/lti/v1/tools/{}/grade_passback", e.call.origin, tool.id),
        );
        out.insert(
            "ext_ims_lis_basic_outcome_url".into(),
            format!("{}/api/lti/v1/tools/{}/ext_grade_passback", e.call.origin, tool.id),
        );
        out.insert(
            "ext_outcomes_tool_placement_url".into(),
            format!(
                "{}/api/lti/v1/turnitin/outcomes_placement/{}",
                e.call.origin, tool.id
            ),
        );
        if let Some(ref lcid) = asgn.lti_context_id {
            out.insert("ext_lti_assignment_id".into(), lcid.clone());
        }
    }

    let ctx_name = match ctx {
        ContextKind::Course(c) => c.name.as_str(),
        ContextKind::Account(a) => a.name.as_str(),
    };
    let (course_id, course_name, course_wf) = match ctx {
        ContextKind::Course(c) => (Some(c.id), Some(c.name.as_str()), Some(c.workflow_state.as_str())),
        ContextKind::Account(_) => (None, None, None),
    };
    let (scheme, api_domain) = e.call.origin.split_once("://").unwrap_or(("http", e.call.origin.as_str()));
    let ctx_opaque_ref = out.get("context_id").map(String::as_str).unwrap_or("");
    let enroll_state_ref = out.get("custom_canvas_enrollment_state").cloned();
    let root_guid_ref = out.get("tool_consumer_instance_guid").cloned();
    let res_title = title_override.unwrap_or(&tool.name);
    let launch_ctx = eula::LaunchCtx {
        kind: ctx.db_type(), id: ctx.id(), name: ctx_name.to_owned(), label: match ctx {
            ContextKind::Course(c) => c.course_code.clone(), _ => None,
        },
        lti_context_id: Some(ctx_opaque_ref.to_owned()), account_id: ctx.account_id(), root_account_id: ctx.root_account_id(),
    };
    let extra = variables::Vars13::for_legacy(&e.call.ctx, &e.call.params, None, api_domain, &e.call.origin, &launch_ctx, tool, settings, assignment.map(|a| a.id), None).await?;
    let ectx = variables::ExpandCtx {
        extra: extra.as_ref(),
        shard: e.shard,
        tool_id: tool.id,
        context_opaque_id: ctx_opaque_ref,
        context_name: ctx_name,
        course_id,
        course_name,
        course_workflow_state: course_wf,
        account_id: ctx.account_id(),
        root_account_id: ctx.root_account_id(),
        root_lti_guid: root_guid_ref.as_deref(),
        user_id: e.call.ctx.login.as_ref().map(|l| l.user.id),
        user_name: e.call.ctx.login.as_ref().and_then(|l| l.user.name.as_deref()),
        time_zone_iana: tz_iana,
        pseudonym_id: e.call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|p| p.id),
        pseudonym_unique_id: e.call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|p| p.unique_id.as_str()),
        enrollment_state: enroll_state_ref.as_deref(),
        resource_link_id: link_code,
        resource_link_title: res_title,
        api_domain,
        base_url: &e.call.origin,
        scheme,
        locale: "en",
        allow_logout_service: false,
        encryption_key: key,
        now_ts: e.call.ctx.clock.now().timestamp(),
    };
    let mut expanded = BTreeMap::new();
    variables::append_and_expand_custom_fields(&mut expanded, settings, placement, &ectx);
    out.extend(expanded);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn build_lti1_html_params(
    req: &page::Req,
    shell: &Shell,
    content: Option<&content_item::Message>,
    student: Option<&CardStudent>,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    effective_url: &str,
    link_code: &str,
    return_url: &str,
    placement: &str,
    shard: i64,
    tz_iana: &str,
) -> Result<BTreeMap<String, String>, Fallback> {
    let shape = LaunchShape {
        resource_link_id: link_code,
        resource_link_title: &tool.name,
        resource_type: Some(placement),
    };
    lti1_html_params(&LaunchReq::of(req, shell).with_content(content, student), LtiContext::Course(course), tool, settings, effective_url, link_code, return_url, &shape, shard, tz_iana).await
}

/// What a 1.1 launch reads from the request: the context, and
/// `request.host_with_port` and its scheme.
pub(super) struct LaunchReq<'a> {
    shell: Option<&'a Shell>,
    params: &'a crate::api::Params,
    pub ctx: &'a crate::ctx::Ctx,
    pub host: &'a str,
    pub scheme: &'a str,
    assignment_id: Option<i64>,
    tag_id: Option<i64>,
    selection: Option<&'a str>,
    content: Option<&'a content_item::Message>,
    student: Option<&'a CardStudent>,
}

impl<'a> LaunchReq<'a> {
    pub fn of(req: &'a page::Req, shell: &'a Shell) -> LaunchReq<'a> {
        LaunchReq { shell: Some(shell), params: &req.params, assignment_id: None, tag_id: None, ctx: &req.ctx, host: &req.host, scheme: &req.scheme, student: None, content: None, selection: req.params.get("selection") }
    }

    fn with_content(mut self, content: Option<&'a content_item::Message>, student: Option<&'a CardStudent>) -> Self {
        self.content = content;
        self.student = student;
        self
    }

    fn unselected(req: &'a page::Req, shell: &'a Shell) -> LaunchReq<'a> {
        LaunchReq { selection: None, ..Self::of(req, shell) }
    }

    fn base_url(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }
}

/// What `LtiOutbound::ToolLaunch#generate` takes from its caller: the
/// resource link and, for a placement launch, its `resource_type`.
struct LaunchShape<'a> {
    resource_link_id: &'a str,
    resource_link_title: &'a str,
    resource_type: Option<&'a str>,
}

/// The context `LtiContextCreator#convert` describes to a 1.1 launch.
#[derive(Clone, Copy)]
pub(super) enum LtiContext<'a> {
    Course(&'a db::CourseRow),
    Account(&'a LtiAccount),
    Group(&'a db::GroupRow),
}

/// An account as `Lti::LtiAccountCreator` reads it.
pub(super) struct LtiAccount {
    pub id: i64,
    pub name: String,
    pub root_account_id: i64,
    pub sis_source_id: Option<String>,
}

impl LtiContext<'_> {
    fn id(self) -> i64 {
        match self {
            LtiContext::Course(c) => c.id,
            LtiContext::Group(g) => g.id,
            LtiContext::Account(a) => a.id,
        }
    }
    fn db_type(self) -> &'static str {
        match self {
            LtiContext::Course(_) => "Course",
            LtiContext::Group(_) => "Group",
            LtiContext::Account(_) => "Account",
        }
    }
    fn name(&self) -> &str {
        match self {
            LtiContext::Course(c) => &c.name,
            LtiContext::Group(g) => g.name.as_deref().unwrap_or_default(),
            LtiContext::Account(a) => &a.name,
        }
    }
    fn course_id(self) -> Option<i64> {
        match self {
            LtiContext::Course(c) => Some(c.id),
            LtiContext::Group(g) => (g.context_type == "Course").then_some(g.context_id),
            LtiContext::Account(_) => None,
        }
    }
    /// the account whose chain the roles read
    fn account_id(self) -> i64 {
        match self {
            LtiContext::Course(c) => c.account_id,
            LtiContext::Group(g) => g.account_id,
            LtiContext::Account(a) => a.id,
        }
    }
    fn root_account_id(self) -> i64 {
        match self {
            LtiContext::Course(c) => c.root_account_id,
            LtiContext::Group(g) => g.root_account_id,
            LtiContext::Account(a) => a.root_account_id,
        }
    }
}

/// `Lti::V1p1::Asset.opaque_identifier_for(user, context: course)`
/// (`Lti::LtiUserCreator`): the user's past id in the course or the stored
/// `lti_context_id`; with none stored, `computed` is saved and used.
pub(in crate::routes) async fn user_opaque_identifier(
    pool: &canvas_db::PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    computed: String,
    now: chrono::NaiveDateTime,
) -> Result<String, Fallback> {
    match db::user_lti_ids(pool, user_id).await?.1 {
        Some(stored) => Ok(db::find_past_lti_id(pool, user_id, context_type, context_id).await?.unwrap_or(stored)),
        None => {
            db::set_user_lti_context_id(pool, user_id, &computed, now).await?;
            Ok(computed)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn lti1_html_params(
    req: &LaunchReq<'_>,
    lctx: LtiContext<'_>,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    effective_url: &str,
    context_id: &str,
    return_url: &str,
    shape: &LaunchShape<'_>,
    shard: i64,
    tz_iana: &str,
) -> Result<BTreeMap<String, String>, Fallback> {
    launch_fields(req, lctx, tool, settings, effective_url, context_id, return_url, shape, shard, tz_iana, false).await
}

fn add_assignment_outcomes(
    params: &mut BTreeMap<String, String>, tool_id: i64, course_id: i64, assignment_id: i64,
    submission_types: &str, me: i64, key: &str, base_url: &str,
) {
    // `ToolLaunch#for_assignment!`
    let learner = params
        .get("roles")
        .is_some_and(|r| r.split(',').any(|x| x == "Learner" || x == "urn:lti:role:ims/lis/Learner"));
    if learner {
        let payload = format!("{}-{}-{}-{me}", tool_id, course_id, assignment_id);
        let sig = hmac_sha1_hex(&payload, key);
        params.insert("lis_result_sourcedid".into(), format!("{payload}-{sig}"));
    }
    params.insert(
        "lis_outcome_service_url".into(),
        format!("{base_url}/api/lti/v1/tools/{}/grade_passback", tool_id),
    );
    params.insert(
        "ext_ims_lis_basic_outcome_url".into(),
        format!("{base_url}/api/lti/v1/tools/{}/ext_grade_passback", tool_id),
    );
    // `LtiAssignmentCreator::SUBMISSION_TYPES_MAP`
    let return_types: Vec<&str> = submission_types
        .split(',')
        .flat_map(|t| match t.trim() {
            "online_upload" => &["file"][..],
            "online_url" | "basic_lti_launch" => &["url"][..],
            "external_tool" => &["url", "text"][..],
            _ => &[][..],
        })
        .copied()
        .collect();
    params.insert("ext_outcome_data_values_accepted".into(), return_types.join(","));
    for k in [
        "ext_outcome_result_total_score_accepted",
        "ext_outcome_submission_submitted_at_accepted",
        "ext_outcome_submission_needs_additional_review_accepted",
        "ext_outcome_submission_prioritize_non_tool_grade_accepted",
    ] {
        params.insert(k.into(), "true".into());
    }
    params.insert(
        "ext_outcomes_tool_placement_url".into(),
        format!("{base_url}/api/lti/v1/turnitin/outcomes_placement/{}", tool_id),
    );
}

/// NewQuizzes::LaunchDataBuilder requests a subset of VariableExpander's
/// fields. It does not create a user identifier or an OAuth launch.
pub(crate) async fn new_quiz_fields(
    req: &page::Req,
    tool: &ExternalToolRow,
    course: Option<&db::CourseRow>,
    account_id: i64,
    assignment: Option<(&db::AssignmentLookupRow, i64)>,
    return_url: &str,
) -> Result<BTreeMap<String, String>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let me = req.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
    let account;
    let (lctx, stored) = if let Some(course) = course {
        (LtiContext::Course(course), course.lti_context_id.clone())
    } else {
        let row = db::find_account(pool, account_id).await?.ok_or(Fallback::NOT_FOUND)?;
        account = LtiAccount {
            id: row.id,
            root_account_id: row.resolved_root_id(),
            sis_source_id: db::account_sis_source_id(pool, account_id).await?,
            name: row.name,
        };
        (LtiContext::Account(&account), row.lti_context_id)
    };
    let placement = if assignment.is_some() {
        None
    } else if course.is_some() {
        Some("course_navigation")
    } else {
        Some("account_navigation")
    };
    let settings = parse_settings(tool.settings.as_deref())?;
    let tz = preflight_custom_fields_ctx(&req.ctx, &settings, placement, true).await?;
    let ctx = eula::LaunchCtx {
        kind: lctx.db_type(), id: lctx.id(), name: lctx.name().into(),
        label: course.and_then(|c| c.course_code.clone()), lti_context_id: stored,
        account_id: lctx.account_id(), root_account_id: lctx.root_account_id(),
    };
    let key = req.ctx.app.encryption_keys.current();
    let context_id = eula::context_opaque_id(&req.ctx, &ctx, shard).await?;
    let resource = match assignment {
        Some((_, tag)) => hmac_sha1_hex(&format!("content_tag_{}", shard * IDS_PER_SHARD + tag), key),
        None => context_id.clone(),
    };
    let shape = LaunchShape {
        resource_link_id: &resource,
        resource_link_title: assignment.and_then(|(a, _)| a.title.as_deref()).unwrap_or(&tool.name),
        resource_type: placement,
    };
    let mut fields = launch_fields(
        &LaunchReq {
            shell: None, params: &req.params, ctx: &req.ctx, host: &req.host, scheme: &req.scheme,
            assignment_id: None, tag_id: None, selection: None, content: None, student: None,
        },
        lctx, tool, &settings, tool.url.as_deref().unwrap_or_default(),
        &context_id, return_url, &shape, shard, &tz, true,
    ).await.map_err(Fallback::after_write)?;
    if let Some((a, _)) = assignment
        && req.params.get("participant_session_id").is_none_or(|s| s.trim().is_empty())
    {
        add_assignment_outcomes(&mut fields, tool.id, a.context_id, a.id, a.submission_types.as_deref().unwrap_or(""),
                                me, key, &req.base_url());
    }
    Ok(fields)
}

async fn launch_fields(
    req: &LaunchReq<'_>,
    lctx: LtiContext<'_>,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    effective_url: &str,
    context_id: &str,
    return_url: &str,
    shape: &LaunchShape<'_>,
    shard: i64,
    tz_iana: &str,
    native: bool,
) -> Result<BTreeMap<String, String>, Fallback> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    // LtiOutbound::ToolLaunch#generate escapes the selected HTML before signing.
    if let Some(html) = req.selection {
        out.insert("text".into(), cgi_escape(html));
    }
    let pool = req.ctx.app.db.default_pool();
    let root = db::find_account(pool, lctx.root_account_id())
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let key = req
        .ctx
        .app
        .encryption_keys.current();

    out.insert("lti_message_type".into(), "basic-lti-launch-request".into());
    out.insert("lti_version".into(), "LTI-1p0".into());
    out.insert("resource_link_id".into(), shape.resource_link_id.to_string());
    out.insert("resource_link_title".into(), shape.resource_link_title.to_string());
    out.insert("context_id".into(), context_id.to_string());
    out.insert("context_title".into(), lctx.name().to_string());
    if let LtiContext::Course(course) = lctx
        && let Some(code) = &course.course_code
    {
        out.insert("context_label".into(), code.clone());
    }
    // `HostUrl.outgoing_email_address` with no `outgoing_mail.yml`
    out.insert(
        "tool_consumer_instance_contact_email".into(),
        "notifications@unknowndomain.example.com".into(),
    );

    let privacy = tool.workflow_state.as_str();
    let is_public = native || privacy == "public";
    let include_name = is_public || privacy == "name_only";
    let include_email = is_public || privacy == "email_only";

    if let Some(ref login) = req.ctx.login {
        let user = &login.user;
        let uname = user.name.as_deref().unwrap_or("");
        if !native {
            let computed = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + user.id), key);
            let user_opaque = user_opaque_identifier(pool, user.id, lctx.db_type(), lctx.id(), computed, req.ctx.clock.now_naive()).await?;
            if privacy != "anonymous" || !effective_url.contains("edu-apps.org") {
                out.insert("user_id".into(), user_opaque);
            }
        }
        if include_name {
            out.insert("lis_person_name_full".into(), uname.to_string());
            let (first, last) = uname.split_once(' ').unwrap_or((uname, ""));
            out.insert("lis_person_name_given".into(), first.to_string());
            out.insert("lis_person_name_family".into(), last.to_string());
        }
        let prefer_sis_email = |v: Option<&Value>| match v {
            Some(Value::Bool(true)) => true,
            Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
            _ => false,
        };
        let wants_sis_email = prefer_sis_email(settings.get("prefer_sis_email"))
            || prefer_sis_email(settings.get("tool_configuration").and_then(|tc| tc.get("prefer_sis_email")));
        let sis_ps = if is_public || (include_email && wants_sis_email) {
            canvas_db::lti13_launch::sis_pseudonym(pool, user.id, lctx.course_id(), lctx.root_account_id()).await?
        } else {
            None
        };
        let user_email = if include_email || is_public {
            canvas_db::lti13_launch::email(pool, user.id).await?
        } else {
            None
        };
        if include_email {
            let sis_em = if wants_sis_email {
                match &sis_ps {
                    Some(sp) => canvas_db::lti13_launch::sis_email_for_pseudonym(pool, sp.id, sp.sis_communication_channel_id).await?,
                    None => None,
                }
            } else {
                None
            };
            if let Some(em) = sis_em.or_else(|| user_email.clone()) {
                out.insert("lis_person_contact_email_primary".into(), em);
            }
        }
        if is_public {
            let (avatar_url, avatar_source, _) =
                db::user_public_launch_facts(pool, user.id, login.pseudonym.as_ref().map(|p| p.id)).await?;
            let host = req.ctx.test_host.clone().unwrap_or_else(|| "localhost".into());
            let file_assoc = account_flag_enabled(req.ctx, lctx.root_account_id(), "file_association_access").await?;
            let avatar = lti_user_avatar_url(
                user.id,
                avatar_url.as_deref(),
                avatar_source.as_deref(),
                user_email.as_deref(),
                &host,
                file_assoc,
            );
            out.insert("user_image".into(), avatar);
            if let Some(sis_uid) = sis_ps.as_ref().and_then(|sp| sp.sis_user_id.as_deref()) {
                out.insert("lis_person_sourcedid".into(), sis_uid.to_string());
            } else if matches!(req.content, Some(content_item::Message::Request(..))) {
                out.insert("lis_person_sourcedid".into(), String::new());
            }
            if let LtiContext::Course(course) = lctx {
                if let Some(csis) = canvas_db::lti13_launch::course_sis_source_id(pool, course.id).await? {
                    out.insert("lis_course_offering_sourcedid".into(), csis);
                }
            }
            out.insert("custom_canvas_user_id".into(), user.id.to_string());
            if let Some(ref p) = login.pseudonym {
                out.insert("custom_canvas_user_login_id".into(), p.unique_id.clone());
            }
            match lctx {
                LtiContext::Course(course) => {
                    out.insert("custom_canvas_course_id".into(), course.id.to_string());
                    out.insert("custom_canvas_workflow_state".into(), course.workflow_state.clone());
                }
                LtiContext::Group(_) => {}
                LtiContext::Account(a) => {
                    out.insert("custom_canvas_account_id".into(), a.id.to_string());
                    // `$Canvas.account.sisSourceId` stays as written when nil
                    out.insert(
                        "custom_canvas_account_sis_id".into(),
                        a.sis_source_id.clone().unwrap_or_else(|| "$Canvas.account.sisSourceId".into()),
                    );
                }
            }
            // `$Canvas.api.domain`: `HostUrl.context_host`, the default host
            out.insert("custom_canvas_api_domain".into(), host);
        }
        let computed = compute_lti_roles(
            pool,
            user.id,
            lctx.course_id(),
            lctx.account_id(),
            lctx.root_account_id(),
        )
        .await?;
        if !native && is_public && computed.roles.contains("Mentor") {
            if let Some(cid) = lctx.course_id() {
                let obs = canvas_db::lti13_launch::current_observee_ids(pool, user.id, cid).await?;
                let mut mentor_ids = Vec::with_capacity(obs.len());
                for (obs_id, _, obs_ctx_id) in obs {
                    let oid = match obs_ctx_id {
                        Some(s) => s,
                        None => {
                            let c = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + obs_id), key);
                            user_opaque_identifier(pool, obs_id, lctx.db_type(), lctx.id(), c, req.ctx.clock.now_naive()).await?
                        }
                    };
                    if !mentor_ids.contains(&oid) {
                        mentor_ids.push(oid);
                    }
                }
                if !mentor_ids.is_empty() {
                    out.insert("role_scope_mentor".into(), mentor_ids.join(","));
                }
            }
        }
        out.insert("roles".into(), computed.roles);
        out.insert("ext_roles".into(), computed.ext_roles);
        // an account context fails `COURSE_GUARD`: the variable stays as written
        let state = computed.enrollment_state.unwrap_or_else(|| "$Canvas.enrollment.enrollmentState".into());
        out.insert("custom_canvas_enrollment_state".into(), state);
    }

    if let Some(placement) = shape.resource_type {
        let dim_param = |key: &str, default: &str| -> String {
            match extension_setting_prop(tool, settings, placement, key) {
                Value::Number(n) if n.as_i64().unwrap_or(0) > 0 => n.to_string(),
                Value::String(s) if !s.is_empty() && s != "0" => s,
                _ => default.to_string(),
            }
        };
        out.insert("launch_presentation_width".into(), dim_param("selection_width", "800"));
        out.insert("launch_presentation_height".into(), dim_param("selection_height", "400"));
    }
    let locale = req.shell.map_or("en", |s| s.locale.as_str());
    out.insert("launch_presentation_locale".into(), locale.into());
    out.insert("launch_presentation_document_target".into(), "iframe".into());
    out.insert("launch_presentation_return_url".into(), return_url.to_string());
    if let Some(guid) = root.lti_guid {
        out.insert("tool_consumer_instance_guid".into(), guid);
    }
    out.insert("tool_consumer_instance_name".into(), root.name);
    out.insert("tool_consumer_info_product_family_code".into(), "canvas".into());
    out.insert("tool_consumer_info_version".into(), "cloud".into());
    out.insert("oauth_callback".into(), "about:blank".into());

    let api_domain = req.ctx.test_host.as_deref().unwrap_or("localhost");
    let base_url = req.base_url();
    let (course_id, course_name, course_wf) = match lctx {
        LtiContext::Course(c) => (Some(c.id), Some(c.name.as_str()), Some(c.workflow_state.as_str())),
        LtiContext::Account(_) | LtiContext::Group(_) => (None, None, None),
    };
    let enroll_state_ref = out
        .get("custom_canvas_enrollment_state")
        .filter(|s| s.as_str() != "$Canvas.enrollment.enrollmentState")
        .cloned();
    let root_guid_ref = out.get("tool_consumer_instance_guid").cloned();
    let launch_ctx = eula::LaunchCtx {
        kind: lctx.db_type(), id: lctx.id(), name: lctx.name().to_owned(), label: match lctx {
            LtiContext::Course(c) => c.course_code.clone(), _ => None,
        },
        lti_context_id: Some(context_id.to_owned()), account_id: lctx.account_id(), root_account_id: lctx.root_account_id(),
    };
    let extra = variables::Vars13::for_legacy(req.ctx, req.params, req.shell, api_domain, &base_url, &launch_ctx, tool, settings, req.assignment_id, req.tag_id).await?;
    let ectx = variables::ExpandCtx {
        extra: extra.as_ref(),
        shard,
        tool_id: tool.id,
        context_opaque_id: context_id,
        context_name: lctx.name(),
        course_id,
        course_name,
        course_workflow_state: course_wf,
        account_id: lctx.account_id(),
        root_account_id: lctx.root_account_id(),
        root_lti_guid: root_guid_ref.as_deref(),
        user_id: req.ctx.login.as_ref().map(|l| l.user.id),
        user_name: req.ctx.login.as_ref().and_then(|l| l.user.name.as_deref()),
        time_zone_iana: tz_iana,
        pseudonym_id: req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|p| p.id),
        pseudonym_unique_id: req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|p| p.unique_id.as_str()),
        enrollment_state: enroll_state_ref.as_deref(),
        resource_link_id: shape.resource_link_id,
        resource_link_title: shape.resource_link_title,
        api_domain,
        base_url: &base_url,
        scheme: req.scheme,
        locale,
        allow_logout_service: true,
        encryption_key: key,
        now_ts: req.ctx.clock.now().timestamp(),
    };
    let mut expanded = BTreeMap::new();
    variables::append_and_expand_custom_fields(&mut expanded, settings, shape.resource_type, &ectx);
    if native {
        out.retain(|k, _| matches!(k.as_str(),
            "roles" | "ext_roles" | "resource_link_id" | "resource_link_title" |
            "context_id" | "context_title" | "context_label" | "user_image" |
            "lis_person_name_full" | "lis_person_name_given" | "lis_person_name_family" |
            "lis_person_contact_email_primary" | "launch_presentation_locale" |
            "launch_presentation_return_url" | "tool_consumer_instance_guid" |
            "tool_consumer_instance_name" | "tool_consumer_info_product_family_code" |
            "tool_consumer_info_version" | "custom_canvas_workflow_state" |
            "custom_canvas_account_id" | "custom_canvas_account_sis_id"
        ));
    }
    if let Some(student) = req.student {
        out.insert("ext_lti_student_id".into(), student.global_id.to_string());
    }
    if let Some(message) = req.content {
        message.apply(&mut out, effective_url);
    }
    out.extend(expanded);
    Ok(out)
}

/// An `external_tool` assignment, as `content_tag_redirect` launches it.
pub(crate) struct AssignmentLaunchArgs<'a> {
    pub course_id: i64,
    pub assignment_id: i64,
    pub title: &'a str,
    pub points_possible: Option<f64>,
    pub lti_context_id: Option<&'a str>,
    pub submission_types: &'a str,
    /// `@assignment.quiz_lti?`: the tag's own tool is the Quizzes 2 tool
    pub quiz_lti: bool,
    /// `set_return_url`'s answer for a `quiz_lti?` assignment, from the
    /// referer; `None` keeps the `external_tool_redirect` success url
    pub quiz_return_url: Option<String>,
}

/// What the assignment page needs from the launch.
pub(crate) struct AssignmentLaunch {
    pub tool_id: i64,
    pub tool_name: String,
    pub selection_width: Value,
    pub selection_height: Value,
    /// `tag.new_tab`: a window launch, with no `redirect_return_*` ENV
    pub new_tab: bool,
    pub success_url: String,
    pub tool_form_id: String,
    pub form_submit_delay: Option<String>,
    /// The insecure-content notice and `lti/_launch_iframe`
    pub html: String,
    /// The `Lti::AppUtil::TOOL_DISPLAY_TEMPLATES` key rendered
    pub display_type: String,
}

/// How `content_tag_redirect` renders a tag launch.
#[derive(Clone, Copy)]
pub(crate) enum TagFrame<'a> {
    /// `lti/framed_launch`
    Framed,
    /// `lti/unframed_launch` (`assignments#tool_launch` with `display=borderless`)
    Borderless,
    /// A module item: `params[:display]` when present, else the tool's
    /// `assignment_selection` display_type
    Display(Option<&'a str>),
}

/// `Lti::AppUtil::TOOL_DISPLAY_TEMPLATES`' keys
const TOOL_DISPLAY_TYPES: &[&str] =
    &["borderless", "in_rce", "full_width", "in_context", "in_nav_context", "default", "full_width_in_context", "full_width_with_nav"];

/// `ApplicationController#content_tag_redirect` for an assignment's LTI 1.1
/// tool tag: `LtiOutboundAdapter#generate_post_payload_for_assignment`.
pub(crate) async fn assignment_launch(
    req: &page::Req,
    shell: &Shell,
    a: &AssignmentLaunchArgs<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    assignment_launch_inner(req, shell, a, TagFrame::Framed).await
}

/// Like [`assignment_launch`], rendered with `lti/unframed_launch` for
/// `display=borderless` (`assignments#tool_launch`).
pub(crate) async fn assignment_launch_borderless(
    req: &page::Req,
    shell: &Shell,
    a: &AssignmentLaunchArgs<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    assignment_launch_inner(req, shell, a, TagFrame::Borderless).await
}

async fn assignment_launch_inner(
    req: &page::Req,
    shell: &Shell,
    a: &AssignmentLaunchArgs<'_>,
    frame: TagFrame<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let Some(tag) = db::find_assignment_external_tool_tag(pool, a.assignment_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if tag.content_type.as_deref() == Some("Lti::MessageHandler") {
        let handler = tag.content_id.ok_or(Fallback::NOT_FOUND)?;
        let module = req.params.get("module_item_id")
            .map(|id| format!("module_item_id={}&", cgi_escape(id))).unwrap_or_default();
        return Ok(Err(crate::redirect::found(&format!(
            "{}/courses/{}/lti/basic_lti_launch_request/{handler}?{module}resource_link_fragment=ContentTag%3A{}",
            req.base_url(), a.course_id, tag.id
        ))));
    }
    let url = tag.url.unwrap_or_default();
    let new_tab = db::content_tag_new_tab(pool, tag.id).await?;
    let tag = TagLaunch {
        course_id: a.course_id,
        tag_id: tag.id,
        url: &url,
        content_id: tag.content_id,
        new_tab,
        title: a.title,
        tab: if req.params.get("module_item_id").is_some_and(|id| !id.trim().is_empty()) { "modules" } else { "assignments" },
    };
    let frame = match frame {
        TagFrame::Framed => {
            let display = req.params.get("display").filter(|d| !d.trim().is_empty());
            let quiz_module = a.quiz_lti && display.is_none()
                && (tag.tab == "modules" || canvas_db::lti13_launch::assignment_first_module_tag_id(pool, a.assignment_id).await?.is_some());
            TagFrame::Display(if quiz_module { Some("in_nav_context") } else { display })
        }
        other => other,
    };
    tag_launch_inner(req, shell, &tag, Some(a), frame).await
}

/// A content tag `content_tag_redirect` launches: an assignment's tool tag,
/// or a `ContextExternalTool` module item.
pub(crate) struct TagLaunch<'a> {
    pub course_id: i64,
    pub tag_id: i64,
    pub url: &'a str,
    pub content_id: Option<i64>,
    pub new_tab: bool,
    /// `@resource_title`
    pub title: &'a str,
    /// `success_url`'s page: `assignments` or `modules`
    pub tab: &'a str,
}

/// `content_tag_redirect`'s LTI 1.1 launch for `tag`; with an assignment,
/// `generate_post_payload_for_assignment`, else `generate_post_payload`.
pub(crate) async fn tag_launch(
    req: &page::Req,
    shell: &Shell,
    tag: &TagLaunch<'_>,
    assignment: Option<&AssignmentLaunchArgs<'_>>,
    frame: TagFrame<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    tag_launch_inner(req, shell, tag, assignment, frame).await
}

async fn tag_launch_inner(
    req: &page::Req,
    shell: &Shell,
    tag: &TagLaunch<'_>,
    assignment: Option<&AssignmentLaunchArgs<'_>>,
    frame: TagFrame<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let (url, new_tab) = (tag.url.to_string(), tag.new_tab);
    let Some(course) = db::find_course(pool, tag.course_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let chain = db::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|x| x.id).collect();
    let tools = launch_candidates(pool, Some(course.id), &account_ids).await?;
    // `ToolFinder.from_content_tag`: a 1.1 tool never short-circuits, so
    // the tag's url is matched with its content as the preferred tool
    let Some(tool) = find_tool_from_url(&tools, &url, tag.content_id) else {
        let msg = crate::i18n::t(&shell.locale, "application.errors.invalid_external_tool", "Couldn't find valid settings for this link", &[]);
        let suffix = if assignment.is_some() { "" } else { "/modules" };
        let to = format!("{}/courses/{}{suffix}", req.base_url(), course.id);
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &to, "error", &msg, true).map(Err);
    };
    if tool.tool_id.as_deref() == Some("Quizzes 2")
        && page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Course(course.id), "new_quizzes_native_experience").await?
    {
        let a = assignment.ok_or(Fallback::NOT_FOUND)?;
        let mut to = format!("{}/courses/{}/assignments/{}/launch", req.base_url(), course.id, a.assignment_id);
        let query = req.params.to_query(&[]);
        if !query.is_empty() {
            to.push('?');
            to.push_str(&query);
        }
        return Ok(Err(crate::redirect::found(&to)));
    }
    if tool.lti_version == "1.3" {
        return lti13_tag_launch(req, shell, &course, &tool, tag, assignment, frame).await.map(Ok);
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    let tz_iana = preflight_custom_fields_ctx(&req.ctx, &settings, None, true).await?;
    let root = canvas_db::feature_flags::ContextRef::Account(shell.root.id);
    let me = shell.user.id;
    let module_item = if let Some(a) = assignment.filter(|_| tool.workflow_state == "public") {
        let id = match req.params.get("module_item_id") {
            Some(raw) => Some(api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?),
            None => canvas_db::lti13_launch::assignment_first_module_tag_id(pool, a.assignment_id).await?,
        };
        match id {
            Some(id) => {
                let row = canvas_db::modules_rows::content_tags_by_ids(pool, &[id]).await?
                    .into_iter().find(|t| t.context_id == course.id && t.context_type == "Course"
                        && t.tag_type.as_deref() == Some("context_module") && !t.deleted())
                    .ok_or(Fallback::NOT_FOUND)?;
                Some((id, row.context_module_id))
            }
            None => Some((tag.tag_id, None)),
        }
    } else {
        None
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let key = req
        .ctx
        .app
        .encryption_keys.current();
    let base_url = req.base_url();
    let context_id = match course.lti_context_id.clone() {
        Some(id) => id,
        None => {
            let computed = hmac_sha1_hex(&format!("course_{}", shard * IDS_PER_SHARD + course.id), key);
            db::set_course_lti_context_id(pool, course.id, &computed, req.ctx.clock.now_naive()).await?;
            computed
        }
    };
    // `opaque_identifier_for(@tag)`: content tags have no `lti_context_id`
    let resource_link_id = hmac_sha1_hex(&format!("content_tag_{}", shard * IDS_PER_SHARD + tag.tag_id), key);
    let success_url = format!("{base_url}/courses/{}/{}", course.id, tag.tab);
    let quiz_return_url = assignment.filter(|a| a.quiz_lti).and_then(|a| a.quiz_return_url.clone());
    let return_url = if new_tab {
        success_url.clone()
    } else if let Some(url) = quiz_return_url {
        url
    } else {
        format!("{base_url}/courses/{}/external_content/success/external_tool_redirect", course.id)
    };
    let shape = LaunchShape {
        resource_link_id: &resource_link_id,
        resource_link_title: tag.title,
        resource_type: None,
    };
    let mut params =
        lti1_html_params(&LaunchReq { assignment_id: assignment.map(|a| a.assignment_id), tag_id: Some(tag.tag_id), ..LaunchReq::unselected(req, shell) }, LtiContext::Course(&course), &tool, &settings, &url, &context_id, &return_url, &shape, shard, &tz_iana).await?;

    if let Some(a) = assignment {
        // `ToolLaunch#for_assignment!`
        let learner = params
            .get("roles")
            .is_some_and(|r| r.split(',').any(|x| x == "Learner" || x == "urn:lti:role:ims/lis/Learner"));
        if learner {
            let sourcedid = if page_flag_enabled(req, shell, root, "encrypted_sourcedids").await? {
                encrypted_sourcedid(req, tool.id, course.id, a.assignment_id, me)?
            } else {
                let payload = format!("{}-{}-{}-{me}", tool.id, course.id, a.assignment_id);
                let sig = hmac_sha1_hex(&payload, key);
                format!("{payload}-{sig}")
            };
            params.insert("lis_result_sourcedid".into(), sourcedid);
        }
        if let Some((item, module)) = module_item {
            params.insert("custom_canvas_assignment_id".into(), a.assignment_id.to_string());
            params.insert("custom_canvas_module_item_id".into(), item.to_string());
            params.insert("custom_canvas_module_id".into(), module.map(|id| id.to_string()).unwrap_or_else(|| "$Canvas.module.id".into()));
        }
        params.insert(
            "lis_outcome_service_url".into(),
            format!("{base_url}/api/lti/v1/tools/{}/grade_passback", tool.id),
        );
        params.insert(
            "ext_ims_lis_basic_outcome_url".into(),
            format!("{base_url}/api/lti/v1/tools/{}/ext_grade_passback", tool.id),
        );
        // `LtiAssignmentCreator::SUBMISSION_TYPES_MAP`
        let return_types: Vec<&str> = a
            .submission_types
            .split(',')
            .flat_map(|t| match t.trim() {
                "online_upload" => &["file"][..],
                "online_url" | "basic_lti_launch" => &["url"][..],
                "external_tool" => &["url", "text"][..],
                _ => &[][..],
            })
            .copied()
            .collect();
        params.insert("ext_outcome_data_values_accepted".into(), return_types.join(","));
        for k in [
            "ext_outcome_result_total_score_accepted",
            "ext_outcome_submission_submitted_at_accepted",
            "ext_outcome_submission_needs_additional_review_accepted",
            "ext_outcome_submission_prioritize_non_tool_grade_accepted",
        ] {
            params.insert(k.into(), "true".into());
        }
        params.insert(
            "ext_outcomes_tool_placement_url".into(),
            format!("{base_url}/api/lti/v1/turnitin/outcomes_placement/{}", tool.id),
        );
        params.insert("custom_canvas_assignment_title".into(), a.title.to_string());
        // `$Canvas.assignment.pointsPossible`: `round_if_whole`, or the literal when nil
        let points = match a.points_possible {
            Some(p) if p.is_finite() && p.trunc() == p => format!("{}", p as i64),
            Some(p) => format!("{p:?}"),
            None => "$Canvas.assignment.pointsPossible".into(),
        };
        params.insert("custom_canvas_assignment_points_possible".into(), points);
        if let Some(lcid) = a.lti_context_id.filter(|s| !s.is_empty()) {
            params.insert("ext_lti_assignment_id".into(), lcid.to_string());
        }
    }

    let disable_post_only = page_flag_enabled(req, shell, root, "disable_lti_post_only").await?
        || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
    let now = req.ctx.clock.now().timestamp();
    let nonce = random_hex(24);
    let signed = sign_lti1_post_params(params, &url, &tool.consumer_key, &tool.shared_secret, disable_post_only, now, &nonce)
        .ok_or_else(|| invalid_launch_url(&url))?;
    let url = if !disable_post_only && settings.get("post_only").is_some_and(|v| !v.is_null() && *v != Value::Bool(false)) {
        url.split('?').next().unwrap_or(&url).to_owned()
    } else {
        url
    };

    tag_form(req, shell, tag, &tool, &settings, success_url, &url, oauth_body_order(&signed), frame).await.map(Ok)
}

fn encrypted_sourcedid(req: &page::Req, tool: i64, course: i64, assignment: i64, user: i64) -> Result<String, Fallback> {
    let creds = crate::inst_access::credentials_section("lti", req.ctx.app.test_mode);
    let secret = |name: &str| creds.as_ref().and_then(|c| c[name].as_str())
        .and_then(|v| STANDARD.decode(v.trim()).ok());
    let invalid = || Fallback::raised("CanvasSecurity::InvalidJwtKey", "CanvasSecurity::InvalidJwtKey".into());
    let signing = secret("signing_secret").ok_or_else(invalid)?;
    let encryption: [u8; 32] = secret("encryption_secret").and_then(|s| s.try_into().ok()).ok_or_else(invalid)?;
    let payload = json!({
        "iss": "Canvas", "aud": ["Instructure"], "iat": req.ctx.clock.now().timestamp(),
        "tool_id": tool, "course_id": course, "assignment_id": assignment, "user_id": user
    });
    let env = req.ctx.app.test_mode.then_some("test");
    Ok(page::services_jwt::encode_services_jwt(&payload, &signing, &encryption, env))
}

fn invalid_launch_url(url: &str) -> Fallback {
    Fallback::raised("Lti::Errors::InvalidLaunchUrlError",
        format!("Invalid launch url: {url} caused by bad URI (is not URI?): {url:?}"))
}

async fn tag_form<'a>(
    req: &page::Req,
    shell: &Shell,
    tag: &TagLaunch<'_>,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    success_url: String,
    url: &str,
    ordered: impl IntoIterator<Item = (&'a str, &'a str)>,
    frame: TagFrame<'_>,
) -> Result<AssignmentLaunch, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let new_tab = tag.new_tab;
    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let analytics_id = tool
        .tool_id
        .clone()
        .unwrap_or_else(|| host_of_url(&url).unwrap_or_else(|| "unknown".into()));
    // `external_tool_redirect_display_type`, then `Lti::AppUtil.display_template`
    let display_type = match frame {
        TagFrame::Framed => "default".to_string(),
        TagFrame::Borderless => "borderless".to_string(),
        TagFrame::Display(param) => param
            .filter(|d| !d.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                settings
                    .get("assignment_selection")
                    .and_then(|p| p.get("display_type"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default(),
    };
    let display_type = if TOOL_DISPLAY_TYPES.contains(&display_type.as_str()) { display_type } else { "default".into() };
    let launch_type_attr = if new_tab {
        "window"
    } else if display_type == "borderless" {
        "self"
    } else {
        ""
    };
    // The assignment and module views append their own rubric and
    // sequence footer after the iframe in both layouts; `in_rce_launch`
    // renders the iframe alone.
    let html = render_launch_iframe_inner(
        &url,
        ordered,
        Some(&tool_form_id),
        &random_uuid_v4(),
        launch_type_attr,
        &analytics_id,
        &path_of_url(&url),
        "tool_launch",
        tag.title,
        "100%",
        "100%",
        display_type != "in_rce",
        &shell.locale,
    );
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?.filter(|s| !s.is_empty());
    Ok(AssignmentLaunch {
        tool_id: tool.id,
        tool_name: tool.name.clone(),
        selection_width: settings.get("selection_width").cloned().unwrap_or(Value::Null),
        selection_height: settings.get("selection_height").cloned().unwrap_or(Value::Null),
        new_tab,
        success_url,
        tool_form_id,
        form_submit_delay,
        html,
        display_type,
    })
}

/// [`tag_launch`] for a 1.3 tool: `generate_post_payload_for_assignment`'s
/// login-initiation form in the same iframe page.
async fn lti13_tag_launch(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    tag: &TagLaunch<'_>,
    assignment: Option<&AssignmentLaunchArgs<'_>>,
    frame: TagFrame<'_>,
) -> Result<AssignmentLaunch, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let settings = parse_settings(tool.settings.as_deref())?;
    let base_url = req.base_url();
    let success_url = format!("{base_url}/courses/{}/{}", course.id, tag.tab);
    let return_url = if tag.new_tab {
        success_url.clone()
    } else if let Some(url) = assignment.filter(|a| a.quiz_lti).and_then(|a| a.quiz_return_url.clone()) {
        url
    } else {
        format!("{base_url}/courses/{}/external_content/success/external_tool_redirect", course.id)
    };
    // a module item: `tag.migrate_to_1_3_if_needed!(@tool)`, then the
    // tag's `associated_asset_lti_resource_link`
    let mut migrated = false;
    let (resource_link, link_tag_title) = match assignment {
        Some(_) => (None, None),
        None => {
            let mut found = canvas_db::lti13_launch::tag_resource_link(pool, tag.tag_id).await?;
            let has_1_1_id = found.as_ref().is_some_and(|(l, _)| l.lti_1_1_id.as_deref().is_some_and(|s| !s.is_empty()));
            if !has_1_1_id {
                let content_13 = match tag.content_id {
                    Some(id) => canvas_db::lti13_launch::tool_lti_version(pool, id).await?.as_deref() == Some("1.3"),
                    None => false,
                };
                if !content_13 {
                    let shard = canvas_db::default_shard_id(pool).await?;
                    let code = hmac_sha1_hex(&format!("content_tag_{}", shard * IDS_PER_SHARD + tag.tag_id),
                        req.ctx.app.encryption_keys.current());
                    canvas_db::lti_gates_rows::migrate_module_launch(
                        pool, tag.tag_id, tool.id, &code, req.ctx.clock.now_naive(),
                    ).await?;
                    migrated = true;
                    found = canvas_db::lti13_launch::tag_resource_link(pool, tag.tag_id).await.map_err(Fallback::after_write)?;
                }
            }
            match found {
                Some((link, title)) => (Some(link), title),
                None => (None, None),
            }
        }
    };
    let spec = resource_link::CourseLaunch {
        student: None,
        parent_frame_context: None,
        placement: None,
        target_link_uri: tag.url.to_string(),
        return_url: &return_url,
        tag_id: Some(tag.tag_id),
        assignment,
        resource_link,
        link_tag_title,
    };
    let form = resource_link::course_login(req, shell, course, tool, &settings, spec).await
        .map_err(|err| if migrated { Fallback::after_write(err) } else { err })?;
    tag_form(req, shell, tag, tool, &settings, success_url, &form.action,
        form.params.iter().map(|(k, v)| (k.as_str(), v.as_str())), frame).await
}

struct ComputedLtiRoles {
    roles: String,
    ext_roles: String,
    enrollment_state: Option<String>,
}

/// Ports `Lti::SubstitutionsHelper#current_lis_roles` (`roles`) and `#all_roles("lis1")` (`ext_roles`)
/// from `lib/lti/substitutions_helper.rb`.
async fn compute_lti_roles(
    pool: &canvas_db::PgPool,
    user_id: i64,
    course_id: Option<i64>,
    context_account_id: i64,
    root_account_id: i64,
) -> Result<ComputedLtiRoles, Fallback> {
    let chain = db::account_chain(pool, context_account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let facts = db::user_lti_role_facts(pool, user_id, course_id, &chain_ids, root_account_id).await?;

    // 1. `current_lis_roles` (`Lti::LtiUserCreator::ENROLLMENT_MAP`)
    let mut lis_roles: Vec<&'static str> = Vec::new();
    let push_uniq = |vec: &mut Vec<&'static str>, val: &'static str| {
        if !vec.contains(&val) {
            vec.push(val);
        }
    };
    for etype in &facts.course_enrollment_types {
        if let Some(mapped) = match etype.as_str() {
            "StudentEnrollment" | "StudentViewEnrollment" => Some("Learner"),
            "TeacherEnrollment" => Some("Instructor"),
            "TaEnrollment" => Some("urn:lti:role:ims/lis/TeachingAssistant"),
            "DesignerEnrollment" => Some("ContentDeveloper"),
            "ObserverEnrollment" => Some("urn:lti:instrole:ims/lis/Observer,urn:lti:role:ims/lis/Mentor"),
            _ => None,
        } {
            push_uniq(&mut lis_roles, mapped);
        }
    }
    if facts.has_context_account_admin {
        push_uniq(&mut lis_roles, "urn:lti:instrole:ims/lis/Administrator");
    }
    if facts.is_site_admin {
        push_uniq(&mut lis_roles, "urn:lti:sysrole:ims/lis/SysAdmin");
    }
    let roles = if lis_roles.is_empty() {
        "urn:lti:sysrole:ims/lis/None".to_string()
    } else {
        lis_roles.join(",")
    };

    // 2. `all_roles("lis1")` (`Lti::SubstitutionsHelper::LIS_ROLE_MAP`)
    let mut all: Vec<&'static str> = Vec::new();
    for etype in &facts.course_enrollment_types {
        if let Some(mapped) = match etype.as_str() {
            "StudentEnrollment" | "StudentViewEnrollment" => Some("urn:lti:role:ims/lis/Learner"),
            "TeacherEnrollment" => Some("urn:lti:role:ims/lis/Instructor"),
            "TaEnrollment" => Some("urn:lti:role:ims/lis/TeachingAssistant"),
            "DesignerEnrollment" => Some("urn:lti:role:ims/lis/ContentDeveloper"),
            "ObserverEnrollment" => {
                Some("urn:lti:role:ims/lis/Learner/NonCreditLearner,urn:lti:role:ims/lis/Mentor")
            }
            _ => None,
        } {
            all.push(mapped);
        }
    }
    // Institution roles (`user.roles(root_account, true)`)
    all.push("urn:lti:sysrole:ims/lis/User");
    let has_student = facts
        .root_active_enrollment_types
        .iter()
        .any(|t| t == "StudentEnrollment" || t == "StudentViewEnrollment");
    let has_observer = facts
        .root_active_enrollment_types
        .iter()
        .any(|t| t == "ObserverEnrollment");
    let has_teacher = facts
        .root_active_enrollment_types
        .iter()
        .any(|t| t == "TeacherEnrollment" || t == "TaEnrollment" || t == "DesignerEnrollment");
    if has_student {
        all.push("urn:lti:instrole:ims/lis/Student");
    }
    if has_observer {
        all.push("urn:lti:role:ims/lis/Learner/NonCreditLearner,urn:lti:role:ims/lis/Mentor");
    }
    if has_teacher {
        all.push("urn:lti:instrole:ims/lis/Instructor");
    }
    if facts.has_root_account_admin {
        all.push("urn:lti:instrole:ims/lis/Administrator");
    }
    if facts.is_site_admin {
        all.push("urn:lti:sysrole:ims/lis/SysAdmin");
    }
    all.sort_unstable();
    all.dedup();
    let ext_roles = all.join(",");

    let enrollment_state = if course_id.is_some() {
        if facts.course_enrollment_types.is_empty() {
            Some(String::new())
        } else {
            Some("active".to_string())
        }
    } else {
        None
    };

    Ok(ComputedLtiRoles {
        roles,
        ext_roles,
        enrollment_state,
    })
}

fn host_of_url(raw: &str) -> Option<String> {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    let authority = rest.split('/').next()?;
    let host = authority.split(':').next()?;
    (!host.is_empty()).then(|| host.to_string())
}

fn path_of_url(raw: &str) -> String {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    match rest.find('/') {
        Some(idx) => {
            let p = rest[idx..].split('?').next().unwrap_or("/");
            if p.is_empty() { "/".into() } else { p.to_string() }
        }
        None => "/".into(),
    }
}

/// `ApplicationController#tool_dimensions` (`app/controllers/application_controller.rb`).
/// `assignment.grants_right?(@current_user, :read)`.
async fn assignment_readable(req: &page::Req, shell: &Shell, course_id: i64, assignment_id: i64, me: i64) -> Result<bool, Fallback> {
    assignment_allowed(&req.ctx, shell.site_admin, course_id, assignment_id, me, false).await
}

async fn assignment_allowed(
    ctx: &crate::ctx::Ctx, site_admin: i64, course_id: i64, assignment_id: i64, me: i64, submit: bool,
) -> Result<bool, Fallback> {
    use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{AccountId, CourseId, UserId};
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let gscope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(ctx.domain_root_account.id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(pool, &mut facts, &CourseworkScope { assignments: vec![assignment_id], ..Default::default() }).await?;
    let mut pflags = crate::policy_flags::PolicyFlags::new(&ctx.app.flags);
    Ok(pflags
        .settle(&fenv, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            facts.coursework.assignments.get(&assignment_id).is_some_and(|a| {
                p.grants(a, Some(UserId(me)), "read") && (!submit || p.grants(a, Some(UserId(me)), "submit"))
            })
        })
        .await?)
}

async fn page_flag_enabled(
    req: &page::Req,
    shell: &Shell,
    target_ref: canvas_db::feature_flags::ContextRef,
    flag: &str,
) -> Result<bool, Fallback> {
    let fenv = canvas_flags::Env {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(t) = canvas_flags::Target::load(&fenv, target_ref)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    fenv.feature_enabled(&t, flag)
        .await
        .map_err(crate::api::raised::db_err)
}

/// Renders `app/views/lti/_lti_message.html.erb` + `app/views/lti/_launch_iframe.html.erb`.
#[allow(clippy::too_many_arguments)]
fn render_lti_message_html<K: AsRef<str>, V: AsRef<str>>(
    resource_url: &str,
    params: impl IntoIterator<Item = (K, V)>,
    tool_form_id: Option<&str>,
    post_message_token: &str,
    launch_type_attr: &str,
    analytics_id: &str,
    resource_path: &str,
    message_type: &str,
    label: &str,
    selection_width: &str,
    selection_height: &str,
) -> String {
    let mut html = render_launch_iframe_html(
        resource_url,
        params,
        tool_form_id,
        post_message_token,
        launch_type_attr,
        analytics_id,
        resource_path,
        message_type,
        label,
        selection_width,
        selection_height,
    );
    html.push_str("<!--Show partial rubrics ERB if enhanced_rubrics_assignments is not enabled or in Student View-->");
    html.push_str("<div id=\"module_sequence_footer\"></div>");
    html
}

/// The insecure-content notice and `lti/_launch_iframe`, without what
/// `_lti_message` renders after them.
#[allow(clippy::too_many_arguments)]
fn render_launch_iframe_html<K: AsRef<str>, V: AsRef<str>>(
    resource_url: &str,
    params: impl IntoIterator<Item = (K, V)>,
    tool_form_id: Option<&str>,
    post_message_token: &str,
    launch_type_attr: &str,
    analytics_id: &str,
    resource_path: &str,
    message_type: &str,
    label: &str,
    selection_width: &str,
    selection_height: &str,
) -> String {
    render_launch_iframe_inner(
        resource_url,
        params,
        tool_form_id,
        post_message_token,
        launch_type_attr,
        analytics_id,
        resource_path,
        message_type,
        label,
        selection_width,
        selection_height,
        true,
        "en",
    )
}

/// `lti/_launch_iframe` without the insecure-content alert (for `in_rce_launch`).
#[allow(clippy::too_many_arguments)]
fn render_launch_iframe_body_only<K: AsRef<str>, V: AsRef<str>>(
    resource_url: &str,
    params: impl IntoIterator<Item = (K, V)>,
    tool_form_id: Option<&str>,
    post_message_token: &str,
    launch_type_attr: &str,
    analytics_id: &str,
    resource_path: &str,
    message_type: &str,
    label: &str,
    selection_width: &str,
    selection_height: &str,
) -> String {
    render_launch_iframe_inner(
        resource_url,
        params,
        tool_form_id,
        post_message_token,
        launch_type_attr,
        analytics_id,
        resource_path,
        message_type,
        label,
        selection_width,
        selection_height,
        false,
        "en",
    )
}

#[allow(clippy::too_many_arguments)]
fn render_launch_iframe_inner<K: AsRef<str>, V: AsRef<str>>(
    resource_url: &str,
    params: impl IntoIterator<Item = (K, V)>,
    tool_form_id: Option<&str>,
    post_message_token: &str,
    launch_type_attr: &str,
    analytics_id: &str,
    resource_path: &str,
    message_type: &str,
    label: &str,
    selection_width: &str,
    selection_height: &str,
    include_insecure_notice: bool,
    locale: &str,
) -> String {
    // Lti::Launch#analytics_message_type uses the actual form field
    // when the adapter has not supplied an explicit analytics type.
    let params: Vec<_> = params.into_iter().collect();
    let message_type = if message_type == "tool_launch" {
        params.iter().find(|(k, _)| k.as_ref() == "lti_message_type")
            .map(|(_,v)| v.as_ref()).filter(|s| !matches!(*s, "basic-lti-launch-request" | "ToolProxyUpdateRequest"))
            .unwrap_or(message_type)
    } else {
        message_type
    };
    let mut html = String::with_capacity(4096);
    if include_insecure_notice && resource_url.starts_with("http://") {
        html.push_str(&format!(
            r#"<div class="alert alert-error" id="insecure_content_msg">
    <p>{insecure}</p>
    <p id="load_failure" class="hide">{failure}</p>
</div>
"#,
            insecure = esc(&crate::i18n::t_inferred(locale, "You are trying to launch insecure content from within a secure site (canvas).  Some web browsers may prevent this content from loading.", &[])),
            failure = esc(&crate::i18n::t_inferred(locale, "It looks like your content might not load.  You can use this button to try launching it in a new tab.", &[])),
        ));
    }
    let full_height = selection_height == "100%";
    let custom_cls = if full_height { "" } else { "custom_height" };
    let height_attr = if full_height {
        ""
    } else {
        " data-height_overridden=\"true\""
    };
    let (target_name, form_id) = match tool_form_id {
        Some(fid) => (format!("tool_content_{fid}"), format!("tool_form_{fid}")),
        None => ("tool_content".to_string(), "tool_form".to_string()),
    };
    html.push_str(&format!(
        r#"<div class="tool_content_wrapper {cls}" data-tool-wrapper-id="{pmt}"{hattr} >
  <form action="{action}" class="hide" method="POST" target="{target}" id="{fid}" data-tool-launch-type="{ltype}" data-tool-id="{aid}" data-tool-path="{rpath}" data-message-type="{mtype}">
"#,
        cls = custom_cls,
        pmt = esc(post_message_token),
        hattr = height_attr,
        action = esc(resource_url),
        target = esc(&target_name),
        fid = esc(&form_id),
        ltype = esc(launch_type_attr),
        aid = esc(analytics_id),
        rpath = esc(resource_path),
        mtype = esc(message_type),
    ));
    for (k, v) in params {
        let (k, v) = (k.as_ref(), v.as_ref());
        html.push_str(&format!(
            "      <input type=\"hidden\" name=\"{}\" id=\"{}\" value=\"{}\" autocomplete=\"off\" />\n",
            esc(k),
            esc(k),
            esc(v),
        ));
    }
    html.push_str(&format!(
        r#"  <div style="margin-bottom: 20px;">
      <div class="load_tab">
          {new_tab}
          <div style="margin: 10px 0;">
              <button class="btn" type="submit" data-expired_message="{new_tab_expired}">
                  {load_tool_new_tab_button}
              </button>
          </div>
      </div>
      <div class="tab_loaded" style="display: none;">
          {new_tab_loaded}
      </div>
  </div>
  </form>
"#,
        new_tab = esc(&crate::i18n::t(locale, "lti.launch_iframe.new_tab", "This tool needs to be loaded in a new browser window", &[])),
        new_tab_expired = esc(&crate::i18n::t(locale, "lti.launch_iframe.new_tab_expired", "The session for this tool has expired. Please reload the page to access the tool again", &[])),
        load_tool_new_tab_button = esc(&crate::i18n::t(locale, "lti.launch_iframe.load_tool_new_tab_button", "Load %{tool} in a new window", &[("tool", label)])),
        new_tab_loaded = esc(&crate::i18n::t(locale, "lti.launch_iframe.new_tab_loaded", "This tool was successfully loaded in a new browser window. Reload the page to access the tool again.", &[])),
    ));
    if launch_type_attr != "window" {
        html.push_str(&format!(
            r#"  <iframe src="about:blank" name="{target}" id="{target}" class="tool_launch" allowfullscreen="allowfullscreen" webkitallowfullscreen="true" mozallowfullscreen="true" tabindex="0" title="{title}" style="height:{h};width:{w};" allow="{allow}" data-lti-launch="true"></iframe>
"#,
            target = esc(&target_name),
            title = esc(label),
            h = esc(selection_height),
            w = esc(selection_width),
            allow = IFRAME_ALLOWANCES,
        ));
    }
    html.push_str("</div>\n");
    html
}

#[derive(Clone, Copy)]
enum SessionlessContext {
    Course,
    Account,
}

/// `GET /courses/{course_id}/external_tools/sessionless_launch`:
/// returns 404 plain text when verifier is missing/expired, or renders
/// `lti/unframed_launch` with `layout: "borderless_lti"` and consumes the Redis key.
pub async fn course_sessionless_launch_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    sessionless_launch_html(app, req, SessionlessContext::Course, course_id).await
}

pub async fn account_sessionless_launch_html(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    sessionless_launch_html(app, req, SessionlessContext::Account, account_id).await
}

fn sessionless_not_found() -> Response {
    let mut res = (
        StatusCode::NOT_FOUND,
        "Cannot locate launch request, please try again.",
    )
        .into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    super::ims_services::with_no_store(res)
}

async fn sessionless_launch_html(
    app: AppState,
    req: Request,
    context_type: SessionlessContext,
    raw_context_id: String,
) -> Response {
    let params = api::Params::from_query(req.uri().query().unwrap_or(""));
    let verifier = params.get("verifier").unwrap_or_default();
    let kind = match context_type {
        SessionlessContext::Course => "Course",
        SessionlessContext::Account => "Account",
    };
    let redis_key = format!("{kind}:{SESSIONLESS_LAUNCH_PREFIX}{verifier}");
    if params.has("session_token") {
        // Let page::serve run initiate_session_from_token before looking up
        // the launch. An invalid token falls through to the action.
        return page::serve(app, req, move |r| async move {
            sessionless_launch_page(r, context_type, raw_context_id, redis_key).await
        }).await;
    }
    if verifier.is_empty() {
        return sessionless_not_found();
    }
    // an unreachable Redis raises in the page, as `fetch_and_delete_launch`
    // does; that DELs a missing key too, which raises where DEL is refused
    let missing = RedisClient::connect().and_then(|mut r| r.get(&redis_key).is_none().then(|| r.del(&redis_key)));
    match missing {
        Some(Ok(())) => return sessionless_not_found(),
        Some(Err(err)) => {
            let test_mode = app.test_mode;
            return page::serve(app, req, move |_| async move { Err(err.raised(test_mode)) }).await;
        }
        None => {}
    }
    page::serve(app, req, move |req| async move {
        sessionless_launch_page(req, context_type, raw_context_id, redis_key).await
    })
    .await
}

async fn sessionless_launch_page(
    req: page::Req,
    context_type: SessionlessContext,
    raw_context_id: String,
    redis_key: String,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let ctx_id = parse_local_id(&raw_context_id, shard)?;

    crate::after_write::note_context(match context_type {
        SessionlessContext::Course => "Course",
        SessionlessContext::Account => "Account",
    }, ctx_id);
    let shell = if req.ctx.login.is_some() {
        Shell::load_borderless(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(req.ctx.app.test_mode))?;
    let Some(raw_json) = redis.get(&redis_key) else {
        return Ok(sessionless_not_found());
    };
    let ls: Value = match serde_json::from_str(&raw_json) {
        Ok(ls) => ls,
        Err(e) => {
            redis.del(&redis_key).map_err(|err| err.raised(req.ctx.app.test_mode))?;
            return Err(Fallback::raised("JSON::ParserError", super::return_pages::parse_error(raw_json.as_bytes(), e)));
        }
    };
    let raw_launch_url = ls
        .get("launch_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let tool_name = ls
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut tool_params = BTreeMap::new();
    if let Some(obj) = ls.get("tool_settings").and_then(Value::as_object) {
        for (k, v) in obj {
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            tool_params.insert(k.clone(), s);
        }
    }

    // Look up tool (to check quizzes_next redirect / environment overrides / asset logging).
    let tool_id_meta = ls
        .pointer("/metadata/tool_id")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let mut found_tool: Option<ExternalToolRow> = None;
    let sa_enh_rubrics = page_flag_enabled(
        &req,
        &shell,
        canvas_db::feature_flags::ContextRef::Account(shell.site_admin),
        "enhanced_rubrics_assignments",
    )
    .await?;

    let (mut page, enhanced_rubrics_assignments, course_root_for_log) = match context_type {
        SessionlessContext::Course => {
            let cshell = CourseShell::load_opts(&req, &shell, ctx_id, &[], LoadOpts { borderless: true, ..LoadOpts::default() }).await?;
            let Some(course) = db::find_course(pool, ctx_id).await? else {
                return Err(Fallback::NOT_FOUND);
            };
            let chain = db::account_chain(pool, course.account_id).await?;
            let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            let tools =
                launch_candidates(pool, Some(course.id), &account_ids).await?;
            if let Some(tid) = tool_id_meta {
                found_tool = tools.iter().find(|t| t.id == tid).cloned();
            }
            if found_tool.is_none() && !raw_launch_url.is_empty() {
                found_tool = find_tool_from_url(&tools, &raw_launch_url, None);
            }
            let enh = sa_enh_rubrics
                && page_flag_enabled(
                    &req,
                    &shell,
                    canvas_db::feature_flags::ContextRef::Course(course.id),
                    "enhanced_rubrics",
                )
                .await?;
            (cshell.page(Page::default()), enh, Some((course.id, course.root_account_id)))
        }
        SessionlessContext::Account => {
            let ashell = AccountShell::load_borderless(&req, &shell, ctx_id, &[]).await?;
            let chain = db::account_chain(pool, ctx_id).await?;
            let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            let tools = launch_candidates(pool, None, &account_ids).await?;
            if let Some(tid) = tool_id_meta {
                found_tool = tools.iter().find(|t| t.id == tid).cloned();
            }
            if found_tool.is_none() && !raw_launch_url.is_empty() {
                found_tool = find_tool_from_url(&tools, &raw_launch_url, None);
            }
            let enh = sa_enh_rubrics
                && page_flag_enabled(
                    &req,
                    &shell,
                    canvas_db::feature_flags::ContextRef::Account(ctx_id),
                    "enhanced_rubrics",
                )
                .await?;
            (ashell.page(Page::default()), enh, None)
        }
    };

    if found_tool.as_ref().and_then(|t| t.tool_id.as_deref()) == Some("Quizzes 2")
        && let Some((cid, _)) = course_root_for_log
        && let Some(raw) = tool_params.get("custom_canvas_assignment_id")
    {
        let target = canvas_db::feature_flags::ContextRef::Course(cid);
        let native = page_flag_enabled(&req, &shell, target, "new_quizzes_native_experience").await?;
        let sessionless = match req.params.get("new_quizzes_native_experience_sessionless") {
            Some("true") => true,
            Some("false") => false,
            _ => page_flag_enabled(&req, &shell, target, "new_quizzes_native_experience_sessionless").await?,
        };
        if native && sessionless {
            let id = parse_local_id(raw, shard)?;
            let assignment = db::find_assignment_by_id(pool, id).await?;
            redis.del(&redis_key).map_err(|err| err.raised(req.ctx.app.test_mode))?;
            if !assignment.is_some_and(|a| a.context_type == "Course" && a.context_id == cid) {
                return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
            }
            return Ok(super::ims_services::with_no_store(crate::redirect::found(&format!(
                "{}/courses/{cid}/assignments/{id}/launch?content_only=true&sessionless_launch=true", req.base_url(),
            ))));
        }
    }

    if found_tool.is_some() {
        // LogService checks the launch type even when Pandata is off.
        let launch_type = ls.pointer("/metadata/launch_type").unwrap_or(&Value::Null);
        let error = match launch_type {
            Value::String(t) if matches!(t.as_str(), "direct_link" | "indirect_link" | "content_item" | "resource_selection") => None,
            Value::String(_) => Some(Fallback::raised("ArgumentError",
                "launch_type must be one of direct_link, indirect_link, content_item, resource_selection".into())),
            other => Some(Fallback::raised("NoMethodError", format!("undefined method 'to_sym' for {}", super::schema::receiver(other)))),
        };
        if let Some(error) = error {
            redis.del(&redis_key).map_err(|err| err.raised(req.ctx.app.test_mode))?;
            return Err(error);
        }
    }

    let resource_url = if raw_launch_url.starts_with("http://") || raw_launch_url.starts_with("https://") {
        raw_launch_url
    } else {
        "about:blank".to_string()
    };
    let analytics_id = ls
        .get("analytics_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| host_of_url(&resource_url))
        .unwrap_or_else(|| "unknown".into());
    let resource_path = path_of_url(&resource_url);
    let msg_type = match tool_params.get("lti_message_type").map(String::as_str) {
        Some("basic-lti-launch-request") | None => "tool_launch",
        Some(other) => other,
    };
    let post_message_token = random_uuid_v4();
    let html = render_lti_message_html(
        &resource_url,
        &tool_params,
        None,
        &post_message_token,
        "self",
        &analytics_id,
        &resource_path,
        msg_type,
        &tool_name,
        "100%",
        "100%",
    );

    let delay_key = format!(
        "interop_8200_delay_form_submit_{}",
        shell.global_id(shell.root.id)
    );
    if let Some(delay) = canvas_db::settings::get(pool, &delay_key).await?.filter(|s| !s.is_empty()) {
        page.env
            .insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    page.title = Some(tool_name);
    page.js_bundles.push("external_tools_show");
    if !enhanced_rubrics_assignments {
        page.js_bundles.push("edit_rubric");
    }
    page.borderless_lti = true;
    page.js_env_from_view = true;
    page.content = html;

    let res = page::render(&req, &shell, page).await?;
    // Only consume the single-use verifier once Rust is definitely serving the response.
    redis.del(&redis_key).map_err(|err| err.raised(req.ctx.app.test_mode))?;
    if let (Some(tool), Some((cid, raid)), Some(login)) =
        (found_tool, course_root_for_log, req.ctx.login.as_ref())
    {
        let _ = db::log_asset_user_access(
            pool,
            login.user.id,
            cid,
            raid,
            &format!("context_external_tool_{}", tool.id),
            "external_tools",
            "external_tools",
            Some(tool.name.as_str()),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    Ok(res)
}

/// `find_tool` found no tool for the placement: `flash[:error]` and a
/// redirect to the course.
fn tool_not_found(req: &page::Req, headers: &HeaderMap, course_id: i64) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let msg = "Couldn't find valid settings for this tool";
    let val = SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![("discard", SessionVal::Array(Vec::new())), ("flashes", marshal_hash(vec![("error", val)]))]),
    );
    // `find_tool`'s `redirect_to` in the action: the cache buster runs
    let mut res = crate::routes::modules::redirect_302(&format!("{}/courses/{course_id}", req.base_url()), true)?;
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    // the `_csrf_token` cookie every response carries
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    let _ = getrandom::fill(&mut pad);
    let masked = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
    let csrf = HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)).expect("base64 CSRF token");
    res.headers_mut().append(header::SET_COOKIE, csrf);
    Ok(res)
}

#[derive(Copy, Clone)]
enum PolicyTarget {
    Course(i64),
    Account(i64),
}

async fn account_flag_enabled(ctx: &crate::ctx::Ctx, account_id: i64, flag: &str) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = Some(crate::site_admin::id(ctx).await?);
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&fenv, account_id).await?;
    Ok(fenv.feature_enabled(&target, flag).await?)
}

/// `ContextExternalTool#visible_with_permission_check?(placement, user, context)`.
async fn visible_with_permission_check(
    req: &page::Req,
    shell: &Shell,
    target: PolicyTarget,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    placement: Option<&str>,
    required_permissions: &str,
) -> Result<bool, Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::ids::{AccountId, CourseId, UserId};
    use canvas_policy::load::{Scope, load};
    use crate::policy_flags::PolicyFlags;

    let pool = req.ctx.app.db.default_pool();
    let uid = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = match target {
        PolicyTarget::Course(cid) => Scope {
            users: uid.into_iter().collect(),
            accounts: vec![AccountId(shell.site_admin)],
            courses: vec![CourseId(cid)],
        },
        PolicyTarget::Account(aid) => Scope {
            users: uid.into_iter().collect(),
            accounts: vec![AccountId(aid), AccountId(shell.site_admin)],
            courses: vec![],
        },
    };
    let facts = load(pool, &scope).await?;
    let flag_env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let vis_val = match placement {
        Some(p) => extension_setting_prop(tool, settings, p, "visibility"),
        None => settings.get("visibility").cloned().unwrap_or(Value::Null),
    };
    let visibility = vis_val.as_str().unwrap_or_default().to_string();
    let rights: Vec<&str> = required_permissions.split(',').filter(|s| !s.is_empty()).collect();
    let check = |p: &Policy<'_>| -> bool {
        let grants = |right: &str| match target {
            PolicyTarget::Course(cid) => facts.courses.get(&CourseId(cid)).is_some_and(|c| p.grants(c, uid, right)),
            PolicyTarget::Account(aid) => facts.accounts.get(&AccountId(aid)).is_some_and(|a| p.grants(a, uid, right)),
        };
        let visible = match visibility.as_str() {
            "admins" => grants("read_as_admin"),
            "members" => grants("participate_as_student") || grants("read_as_admin"),
            _ => true,
        };
        if !visible {
            return false;
        }
        rights.iter().all(|r| grants(r))
    };
    Ok(PolicyFlags::new(&req.ctx.app.flags)
        .settle(&flag_env, |flags| {
            let p = Policy::new(&facts, flags, now);
            check(&p)
        })
        .await?)
}

/// `Lti::QuizzesNextHelper`: returns the alert HTML when a borderless `"Quizzes 2"`
/// launch is blocked for an anonymous user or concluded student.
async fn quizzes_next_unavailable_alert(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
) -> Result<Option<String>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let Some(ref login) = req.ctx.login else {
        return Ok(Some(
            "<div class=\"alert alert-danger lock_explanation\" role=\"alert\">\n    The quiz is unavailable if you are not logged in\n  </div>".into(),
        ));
    };
    if db::has_account_admin_role(pool, login.user.id, course.root_account_id).await? {
        return Ok(None);
    }
    let allow_completed = page_flag_enabled(
        req,
        shell,
        canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
        "new_quizzes_enable_quiz_visibility_after_course_conclusion",
    )
    .await?;
    if !db::quizzes_next_has_allowed_enrollment(pool, course.id, login.user.id, allow_completed).await? {
        return Ok(Some(
            "<div class=\"alert alert-danger lock_explanation\" role=\"alert\">\n    This quiz is no longer available as your enrollment has been concluded.\n  </div>".into(),
        ));
    }
    Ok(None)
}

/// `User#avatar_url` (no args: size=50, avatar_setting="enabled", use_fallback=true).
pub(crate) fn lti_user_avatar_url(
    user_id: i64,
    avatar_image_url: Option<&str>,
    avatar_image_source: Option<&str>,
    email: Option<&str>,
    host: &str,
    file_association_access: bool,
) -> String {
    let fallback = format!("http://{host}/images/messages/avatar-50.png");
    if let Some(url) = avatar_image_url.filter(|u| !u.is_empty()) {
        if file_association_access
            && matches!(avatar_image_source, Some("attachment" | "external"))
        {
            if let Some(rewritten) = avatar_location_url(url, user_id) {
                return rewritten;
            }
        }
        return url.to_string();
    }
    if avatar_image_source == Some("no_pic") {
        return fallback;
    }
    if avatar_image_source == Some("gravatar") {
        if let Some(em) = email {
            let digest = super::crypto::md5_digest(em.as_bytes());
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            let esc_fb = cgi_escape(&fallback);
            return format!("https://secure.gravatar.com/avatar/{hex}?s=50&d={esc_fb}");
        }
    }
    fallback
}

fn avatar_location_url(url: &str, user_id: i64) -> Option<String> {
    let (without_frag, frag) = match url.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (url, None),
    };
    let (base, query) = match without_frag.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (without_frag, None),
    };
    let path = if let Some((_, rest)) = base.split_once("://") {
        match rest.find('/') {
            Some(i) => &rest[i..],
            None => "",
        }
    } else {
        base
    };
    let is_id = |s: &str| {
        !s.is_empty()
            && match s.split_once('~') {
                Some((a, b)) => {
                    !a.is_empty()
                        && !b.is_empty()
                        && a.bytes().all(|c| c.is_ascii_digit())
                        && b.bytes().all(|c| c.is_ascii_digit())
                }
                None => s.bytes().all(|c| c.is_ascii_digit()),
            }
    };
    let matched = path
        .rsplit_once("/images/thumbnails/")
        .is_some_and(|(_, tail)| is_id(tail))
        || path
            .strip_suffix("/download")
            .and_then(|p| p.rsplit_once("/files/"))
            .is_some_and(|(_, tail)| is_id(tail));
    if !matched {
        return None;
    }
    let mut out = base.to_string();
    out.push('?');
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        out.push_str(q);
        out.push('&');
    }
    out.push_str(&format!("location=avatar_{user_id}"));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// `Schemas::Lti::PublicJwk.simple_validation_errors(jwk)`.
pub(crate) fn public_jwk_validation_errors(jwk: &Map<String, Value>) -> Vec<String> {
    let mut errs = Vec::new();
    let missing: Vec<&str> = ["kty", "e", "n", "kid", "alg", "use"]
        .into_iter()
        .filter(|k| !jwk.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        errs.push(format!(
            "The following fields are required: object at root is missing required properties: {}",
            missing.join(", ")
        ));
    }
    let fmt_val = |v: &Value| -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    };
    for (k, expected) in [("kty", Some("RSA")), ("alg", Some("RS256")), ("e", None), ("n", None), ("kid", None), ("use", None)] {
        let Some(v) = jwk.get(k) else { continue };
        let schema_str = match expected {
            Some(c) => format!(r#"{{"type" => "string", "const" => "{c}"}}"#),
            None => r#"{"type" => "string"}"#.to_string(),
        };
        let ok = match (v.as_str(), expected) {
            (Some(s), Some(c)) => s == c,
            (Some(_), None) => true,
            _ => false,
        };
        if !ok {
            errs.push(format!("{} /{k}. Schema: {schema_str}", fmt_val(v)));
        }
    }
    errs
}

/// AR `OID::Uuid` canonicalization: accepts canonical 8-4-4-4-12, unhyphenated 32-hex,
/// or `{...}` braced forms, returning lowercase canonical `8-4-4-4-12`.
pub(crate) fn canonical_uuid(raw: &str) -> Option<String> {
    let s = raw
        .strip_prefix('{')
        .and_then(|x| x.strip_suffix('}'))
        .unwrap_or(raw);
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if s.contains('-') && !(s.len() == 36
        && s.as_bytes()[8] == b'-'
        && s.as_bytes()[13] == b'-'
        && s.as_bytes()[18] == b'-'
        && s.as_bytes()[23] == b'-')
    {
        return None;
    }
    let h = hex.to_ascii_lowercase();
    Some(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]))
}

/// Parse `Version#yaml` list (ordered newest-first) using `canvas_core::yaml`
/// matching `Submission#submission_history`: dedup by `submitted_at.to_i`, skip nil `submitted_at`.
pub(crate) fn submission_history_body_for_attempt(yamls: &[String], target_attempt: i32) -> Option<String> {
    use canvas_core::yaml::{self, Value as Yaml};
    use chrono::{Duration, NaiveDate};
    fn field<'a>(pairs: &'a [(Yaml, Yaml)], k: &str) -> Option<&'a Yaml> {
        pairs.iter().find_map(|(key, v)| match key {
            Yaml::Str(s) | Yaml::Symbol(s) if s == k => Some(v),
            _ => None,
        })
    }
    let time_secs = |y: &Yaml| -> Option<i64> {
        let t = match y {
            Yaml::Time(t) | Yaml::DateTime(t) => Some(*t),
            Yaml::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
                match field(ivars, "utc") {
                    Some(Yaml::Time(t) | Yaml::DateTime(t)) => Some(*t),
                    _ => None,
                }
            }
            _ => None,
        }?;
        let dt = NaiveDate::from_ymd_opt(t.year, u32::from(t.month), u32::from(t.day))?
            .and_hms_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec))?;
        let utc = if t.utc || t.utc_offset == 0 {
            dt
        } else {
            dt - Duration::seconds(i64::from(t.utc_offset))
        };
        Some(utc.and_utc().timestamp())
    };
    let mut seen = std::collections::HashSet::new();
    for raw in yamls {
        let Ok(doc) = yaml::decode(raw) else { continue };
        let pairs = match &doc {
            Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => p.as_slice(),
            _ => continue,
        };
        let Some(secs) = field(pairs, "submitted_at").and_then(time_secs) else { continue };
        if !seen.insert(secs) {
            continue;
        }
        let attempt = match field(pairs, "attempt") {
            Some(Yaml::Int(n)) => *n as i32,
            _ => continue,
        };
        if attempt == target_attempt {
            return match field(pairs, "body") {
                Some(Yaml::Str(s)) => Some(s.clone()),
                _ => None,
            };
        }
    }
    None
}

/// `Lti::Asset#attempt_number` for attachment assets: find version whose `attachment_ids` includes `attachment_id`.
pub(crate) fn submission_history_attempt_for_attachment(
    yamls: &[String],
    attachment_id: i64,
    fallback: Option<i32>,
) -> Option<i32> {
    use canvas_core::yaml::{self, Value as Yaml};
    fn field<'a>(pairs: &'a [(Yaml, Yaml)], k: &str) -> Option<&'a Yaml> {
        pairs.iter().find_map(|(key, v)| match key {
            Yaml::Str(s) | Yaml::Symbol(s) if s == k => Some(v),
            _ => None,
        })
    }
    let needle = attachment_id.to_string();
    for raw in yamls {
        let Ok(doc) = yaml::decode(raw) else { continue };
        let pairs = match &doc {
            Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => p.as_slice(),
            _ => continue,
        };
        let has = match field(pairs, "attachment_ids") {
            Some(Yaml::Str(s)) => s.split(',').any(|id| id.trim() == needle),
            _ => false,
        };
        if has {
            if let Some(Yaml::Int(n)) = field(pairs, "attempt") {
                return Some(*n as i32);
            }
        }
    }
    fallback
}

/// PNS has a user and a course but no controller or current login.
pub(super) async fn notice_fields(
    pool: &canvas_db::PgPool, tool: &ExternalToolRow, course: &db::CourseRow,
    user_id: i64, shard: i64, host: &str, extra: Option<&str>,
    claims: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let user = canvas_db::lti13_launch::user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let vars = variables::Vars13::launch(
        user_id, user.name.as_deref(), user.sortable_name.as_deref(),
        Some((course.id, &course.name, course.course_code.as_deref())),
        &course.name, course.account_id, course.root_account_id, shard, host,
    );
    let settings = parse_settings(tool.settings.as_deref())?;
    let mut custom = deep_linking::custom_claim(&settings, None, &vars)?;
    if let Some(extra) = extra.and_then(|s| serde_json::from_str::<Map<String,Value>>(s).ok()) {
        for (k, v) in extra { custom.insert(k, vars.expand(&v)?); }
    }
    claims.insert(format!("{}custom", eula::CLAIM), Value::Object(custom));
    if let Some(key) = tool.developer_key_id {
        let scopes = canvas_db::lti13_launch::developer_key_scopes(pool, key).await?;
        let services = resource_link::service_scopes(scopes.as_deref())?;
        let mut fields = Map::new();
        services.service_claims(&mut fields, host, course.id);
        claims.extend(fields.into_iter().filter(|(k, _)| k.ends_with("/endpoint")));
    }
    Ok(())
}
