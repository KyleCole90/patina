//! `NewQuizzesController` routes:
//! - `GET /courses/{course_id}/assignments/{assignment_id}/{banks,build,course_concluded,errors,exports,launch,moderation,observing,reporting,settings,taking,version}` (+ wildcard subpaths)
//! - `GET /courses/{course_id}/banks` (+ wildcard subpaths)
//! - `GET /accounts/{account_id}/banks` (+ wildcard subpaths)

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::get;
use canvas_db::feature_flags::ContextRef;
use canvas_db::lti_rows as db;
use canvas_flags::{Env as FlagEnv, Target};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, CourseShell, Req, Shell};
use crate::routes::ported;

const NQ_RIGHTS: &[&'static str] = &["read", "participate_as_student", "manage_assignments"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{course_id}/assignments/{assignment_id}/banks", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/banks/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/build", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/build/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/course_concluded", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/errors", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/errors/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/exports", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/exports/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/launch", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/moderation", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/moderation/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/observing", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/observing/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/reporting", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/reporting/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/settings", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/settings/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/taking", ported(get(launch)))
        .route("/courses/{course_id}/assignments/{assignment_id}/taking/{*path}", ported(get(launch_sub)))
        .route("/courses/{course_id}/assignments/{assignment_id}/version", ported(get(launch)))
        .route("/courses/{course_id}/banks", ported(get(course_banks)))
        .route("/courses/{course_id}/banks/{*path}", ported(get(course_banks_sub)))
        .route("/accounts/{account_id}/banks", ported(get(account_banks)))
        .route("/accounts/{account_id}/banks/{*path}", ported(get(account_banks_sub)))
}

async fn launch(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| launch_page(r, course_id, assignment_id, headers)).await
}

async fn launch_sub(
    State(app): State<AppState>,
    Path((course_id, assignment_id, _path)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| launch_page(r, course_id, assignment_id, headers)).await
}

async fn course_banks(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| course_banks_page(r, course_id, headers)).await
}

async fn course_banks_sub(
    State(app): State<AppState>,
    Path((course_id, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| course_banks_page(r, course_id, headers)).await
}

async fn account_banks(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| account_banks_page(r, account_id, headers)).await
}

async fn account_banks_sub(
    State(app): State<AppState>,
    Path((account_id, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| account_banks_page(r, account_id, headers)).await
}

async fn flag_enabled_on(req: &Req, shell: &Shell, ctx: ContextRef, flag: &str) -> Result<bool, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(t) = Target::load(&fenv, ctx).await? else {
        return Ok(false);
    };
    Ok(fenv.feature_enabled(&t, flag).await?)
}

async fn launch_page(
    req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_asg)?;
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // `require_context`: `api_find(Course.active, ..)`; `launch`: `@context.assignments.find(..)`
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let aid = crate::api::find::find_id(&raw_asg)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, NQ_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();

    // `before_action :require_new_quizzes_native_experience`
    let native_enabled = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Course(cid),
        "new_quizzes_native_experience",
    )
    .await?;
    if !native_enabled {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                halted_before_action: true,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }

    let assignment = match aid {
        Some(aid) => db::find_assignment_by_id(pool, aid).await?,
        None => None,
    };
    let Some(asg) = assignment.filter(|a| a.context_type == "Course" && a.context_id == cid) else {
        return Box::pin(super::not_found::quiz_not_found(
            &req,
            &shell,
            cid,
            &headers,
            super::not_found::Before::NoTab,
        ))
        .await;
    };
    let tag = db::find_assignment_external_tool_tag(pool, asg.id).await?;
    let tool = match tag.as_ref().filter(|t| t.content_type.as_deref() == Some("ContextExternalTool")).and_then(|t| t.content_id) {
        Some(id) => db::find_external_tool(pool, id).await?.filter(|t| t.tool_id.as_deref() == Some("Quizzes 2")),
        None => None,
    };
    let taking = ctx.can("participate_as_student") && req.path.contains("/taking") && !ctx.can("manage_assignments");
    if asg.submission_types.as_deref() != Some("external_tool")
        || tool.is_none()
        || !crate::routes::assignments::native_assignment_allowed(&req, &shell, cid, asg.id, taking).await?
    {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                halted_before_action: !native_enabled,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    let tool = tool.ok_or(Fallback::NOT_FOUND)?;
    let tag = tag.ok_or(Fallback::NOT_FOUND)?;
    if req.params.value("sessionless_launch").is_none() && let Some(raw) = req.params.get("module_item_id") {
        let id = crate::api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
        db::find_content_tag(pool, id).await?.filter(|t| t.context_type == "Course" && t.context_id == cid
            && t.tag_type == "context_module" && t.workflow_state != "deleted").ok_or(Fallback::NOT_FOUND)?;
    }
    let referer = headers.get(axum::http::header::REFERER).and_then(|v| v.to_str().ok());
    let return_url = crate::routes::assignments::native_return_url(&req, &shell, cid, referer).await?;
    let page = native_page(&req, &shell, &tool, Some(cid), ctx.course.account_id, Some((&asg, tag.id)), return_url).await?;
    page::render(&req, &shell, ctx.page(page)).await.map_err(Fallback::after_write)
}

async fn course_banks_page(
    req: Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, cid, NQ_RIGHTS).await?;
    let native_enabled = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Course(cid),
        "new_quizzes_native_experience",
    )
    .await?;
    let tool = if native_enabled && ctx.can("read") {
        bank_tool(&req, &shell, Some(cid), ctx.course.account_id).await?
    } else {
        None
    };
    let Some(tool) = tool else {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                halted_before_action: !native_enabled,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    };
    let page = native_page(&req, &shell, &tool, Some(cid), ctx.course.account_id, None, None).await?;
    page::render(&req, &shell, ctx.page(page)).await.map_err(Fallback::after_write)
}

async fn account_banks_page(
    req: Req,
    raw_account: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_account)?;
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // `require_context`: `api_find(Account.active, ..)`
    let aid = crate::api::find::account_id(&req.ctx, &raw_account).await?.ok_or(Fallback::NOT_FOUND)?;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, aid, &["read"]).await?;
    let native_enabled = flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(aid),
        "new_quizzes_native_experience",
    )
    .await?;
    let tool = if native_enabled && ctx.can("read") {
        bank_tool(&req, &shell, None, aid).await?
    } else {
        None
    };
    let Some(tool) = tool else {
        let res = crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            Box::new(move |mut p| {
                p.js_env_from_view = true;
                ctx.page(p)
            }),
            None,
            None,
            false,
        )
        .await?;
        return Ok(if native_enabled {
            crate::routes::auth::login_redirect::cache_buster(crate::page::error_pages::is_xhr(&headers), res)
        } else {
            crate::routes::auth::login_redirect::halted_before_cache_buster(res)
        });
    };
    let page = native_page(&req, &shell, &tool, None, aid, None, None).await?;
    page::render(&req, &shell, ctx.page(page)).await.map_err(Fallback::after_write)
}

/// Lti::ContextToolFinder.all_tools_for(context, type: placement).quiz_lti.order(:id).first.
async fn bank_tool(req: &Req, shell: &Shell, course: Option<i64>, account: i64) -> Result<Option<db::ExternalToolRow>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let chain = canvas_db::outcomes_rubrics_rows::account_chain_ids(pool, account).await?;
    let placement = if course.is_some() { "course_navigation" } else { "account_navigation" };
    let selected = shell.tools.iter().filter(|tool| {
        tool.tool_id.as_deref() == Some("Quizzes 2")
            && ((tool.context_type == "Course" && course == Some(tool.context_id))
                || (tool.context_type == "Account" && chain.contains(&tool.context_id)))
            && tool.placements.iter().any(|p| p == placement)
    }).min_by_key(|tool| tool.id);
    match selected {
        Some(tool) => Ok(db::find_external_tool(pool, tool.id).await?),
        None => Ok(None),
    }
}

fn backend_url(tool: &db::ExternalToolRow) -> Option<String> {
    if let Some(url) = tool.url.as_deref().filter(|s| !s.is_empty()) {
        let uri = url.parse::<axum::http::Uri>().ok()?;
        let scheme = uri.scheme_str()?;
        let host = uri.host()?;
        let port = match (scheme, uri.port_u16()) {
            ("http", Some(80)) | ("https", Some(443)) | (_, None) => String::new(),
            (_, Some(port)) => format!(":{port}"),
        };
        return Some(format!("{scheme}://{host}{port}"));
    }
    tool.domain.as_ref().filter(|d| !d.is_empty()).map(|d| format!("https://{d}"))
}

async fn native_page(
    req: &Req, shell: &Shell, tool: &db::ExternalToolRow, course_id: Option<i64>, account: i64,
    assignment: Option<(&db::AssignmentLookupRow, i64)>, return_url: Option<String>,
) -> Result<page::Page, Fallback> {
    use serde_json::{Value, json};
    let pool = req.ctx.app.db.default_pool();
    let course = match course_id {
        Some(id) => Some(db::find_course(pool, id).await?.ok_or(Fallback::NOT_FOUND)?),
        None => None,
    };
    let context = course_id.map_or_else(|| format!("/accounts/{account}"), |id| format!("/courses/{id}"));
    let basename = assignment.map_or_else(|| context.clone(), |(a, _)| format!("{context}/assignments/{}", a.id));
    let participant = req.params.get("participant_session_id").filter(|v| !v.trim().is_empty());
    let origin = req.base_url();
    let return_url = if participant.is_some() {
        format!("{origin}{context}")
    } else {
        return_url.unwrap_or_else(|| format!("{origin}{context}/external_content/success/external_tool_redirect"))
    };
    let ds = crate::dynamic_settings::find(None).tree("private");
    let conf = ds.get_failsafe(Some(pool), req.ctx.app.test_mode, "new_quizzes.yml").await;
    let config = crate::api::raised::yaml_as_json(&crate::api::raised::yaml(conf.as_deref().unwrap_or("{}"))?)?;
    let environment = std::env::var("CANVAS_ENVIRONMENT").unwrap_or_else(|_| "edge".into());
    let development = !req.ctx.app.test_mode && std::env::var("RAILS_ENV").as_deref() == Ok("development");
    let host = match environment.as_str() {
        _ if development => config["new_quizzes_cloudfront_host_edge"].as_str(),
        "beta" => config["new_quizzes_cloudfront_host_beta"].as_str(),
        "edge" | "cd" => config["new_quizzes_cloudfront_host_edge"].as_str(),
        "production" => None,
        _ => return Err(Fallback::raised("ArgumentError", format!("Unknown environment: {environment}"))),
    }.or_else(|| config["new_quizzes_cloudfront_host_production"].as_str()).unwrap_or_default();
    let version = if development { "none" } else { "us-east-1" };
    let region = if !development && tool.url.as_deref().is_some_and(|u| u.contains("quiz-lti-pdx-edge")) {
        "edge"
    } else { version };
    let remote = format!("{host}/{region}/remoteEntry.js");
    let mut backend = backend_url(tool);
    if let Some(gateway) = config["new_quizzes_api_gateway_host"].as_str().filter(|s| !s.trim().is_empty()) {
        let target = course_id.map_or(ContextRef::Account(account), ContextRef::Course);
        if flag_enabled_on(req, shell, target, "new_quizzes_native_experience_api_gateway").await? {
            backend = Some(format!("{gateway}/new-quizzes-lti"));
        }
    }

    let mut fields = crate::routes::lti::new_quiz_fields(req, tool, course.as_ref(), account, assignment, &return_url).await?;
    if let Some(url) = backend { fields.insert("backend_url".into(), url); }
    fields.insert("ui_version".into(), version.into());
    for name in ["participant_session_id", "quiz_session_id"] {
        if let Some(value) = req.params.get(name).filter(|v| !v.trim().is_empty()) {
            fields.insert(name.into(), value.into());
        }
    }
    if assignment.is_some() && let Some(id) = req.params.get("module_item_id").filter(|v| !v.trim().is_empty()) {
        fields.insert("platform_redirect_url".into(), format!("{origin}{basename}?module_item_id={id}"));
    }
    // Canonical order is by key. URI.encode_www_form signs boolean values
    // as strings, but the browser receives the original JSON types.
    let signed = form_urlencoded::Serializer::new(String::new()).extend_pairs(&fields).finish();
    let signature = crate::routes::lti::crypto::hmac_sha256_b64_std(tool.shared_secret.as_bytes(), signed.as_bytes());
    // Keep the base parameters ahead of the expanded custom fields in ENV.
    let mut params = serde_json::Map::new();
    for key in [
        "backend_url", "roles", "ext_roles", "tool_consumer_info_product_family_code",
        "tool_consumer_info_version", "tool_consumer_instance_guid", "tool_consumer_instance_name",
        "resource_link_id", "resource_link_title", "launch_presentation_return_url", "platform_redirect_url",
        "ui_version", "participant_session_id", "quiz_session_id", "context_id", "context_title",
        "context_label", "lis_person_name_full", "lis_person_name_given", "lis_person_name_family",
        "lis_person_contact_email_primary", "user_image", "launch_presentation_locale",
        "lis_result_sourcedid", "lis_outcome_service_url", "ext_ims_lis_basic_outcome_url",
        "ext_outcome_data_values_accepted", "ext_outcome_result_total_score_accepted",
        "ext_outcome_submission_submitted_at_accepted", "ext_outcome_submission_needs_additional_review_accepted",
        "ext_outcome_submission_prioritize_non_tool_grade_accepted", "ext_outcomes_tool_placement_url",
    ] {
        if let Some(v) = fields.remove(key) {
            let boolean = key.starts_with("ext_outcome_") && key.ends_with("_accepted") && v == "true";
            params.insert(key.into(), if boolean { Value::Bool(true) } else { Value::String(v) });
        }
    }
    let mut custom: Vec<_> = fields.into_iter().collect();
    custom.sort_by_key(|(name, _)| matches!(name.as_str(),
        "custom_canvas_account_id" | "custom_canvas_account_sis_id" | "custom_canvas_workflow_state"));
    params.extend(custom.into_iter().map(|(k, v)| (k,Value::String(v))));
    let mut page = page::Page {
        js_bundles: vec!["new_quizzes"],
        css_bundles: vec!["native_new_quizzes"],
        body_classes: vec!["native-new-quizzes", "full-width"],
        remotes: Some(json!({"new_quizzes":{"launch_url":remote}})),
        context_in_env: true,
        content: "\n<div id=\"new-quizzes-root\"></div>\n".into(),
        ..Default::default()
    };
    page.env.insert("NEW_QUIZZES".into(), json!({
        "params":params, "signature":signature, "basename":basename, "launchType":"regular"
    }));
    Ok(page)
}
