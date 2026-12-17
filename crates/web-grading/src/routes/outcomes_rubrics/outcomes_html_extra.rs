//! Batch 3 routes:
//! - `OutcomeGroupsController` HTML writes (`create`, `update`, `destroy` for course & account)
//! - `OutcomesController` HTML actions (`create`, `update`, `destroy`, `details`, `outcome_results`,
//!   `outcome_result`, `list`, `add_outcome`, `align`, `alignment_redirect`, `remove_alignment`,
//!   account `show`, account `user_outcome_results`, `/users/:user_id/outcomes`)
//! - `OutcomeResultsController#enqueue_outcome_rollup_calculation`
//! - `OutcomeGroupsApiController#account_chain` on global scope

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, RubyValue};
use canvas_db::outcomes_html_extra as edb;
use canvas_db::outcomes_rubrics_rows as db;
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, Outcome, Perm, ScopeKind, iso8601_utc, json_number_f64, load_context, opt_time,
    not_found_in, parse_id, require_user, scope_for_context, unauthorized, unauthorized_in,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::redirect::html_escape;

// ============================================================================
// 1. GET /api/v1/global/outcome_groups/account_chain
// ============================================================================

pub async fn global_account_chain(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(unauthorized(&call));
        }
        // On global scope `@context` is nil, so `OutcomeGroupsApiController#account_chain`
        // calls `@context.grants_any_right?(...)` and raises `NoMethodError`.
        let act = crate::rescue::Action {
            controller: "outcome_groups_api",
            action: "account_chain",
            path_params: &[],
            format_json: true,
            context: None,
        };
        let raised = crate::rescue::Raised {
            class: "NoMethodError",
            message: "undefined method 'grants_any_right?' for nil",
        };
        crate::rescue::api_error(&call, &facts, &act, &raised).await
    })
    .await
}

// ============================================================================
// 2. POST /api/v1/enqueue_outcome_rollup_calculation
// ============================================================================

pub async fn enqueue_outcome_rollup_calculation(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(unauthorized(&call));
        }
        let perm = Perm::load(
            &call,
            canvas_policy::enrollment_facts::GroupScope::default(),
            &OutcomesRubricsScope::default(),
        )
        .await?;
        if !perm.site_admin_feature_enabled("outcomes_rollup_propagation").await? {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let course_id_raw = call.params.get("course_id").filter(|s| !s.trim().is_empty());
        let student_uuid = call.params.get("student_uuid").filter(|s| !s.trim().is_empty());
        let (Some(cid_str), Some(suuid)) = (course_id_raw, student_uuid) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "course id and student uuid are required" }),
            )));
        };
        let Ok(course_id) = parse_id(cid_str) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "error": "Invalid course or student" }),
            )));
        };
        let pool = call.ctx.app.db.default_pool();
        let Some(course) = db::find_course(pool, course_id).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "error": "Invalid course or student" }),
            )));
        };
        let Some(student_id) = edb::find_course_student_by_uuid(pool, course.id, suuid).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "error": "Invalid course or student" }),
            )));
        };
        super::callbacks::enqueue_student_rollups(pool, course.id, &[student_id], call.ctx.clock.now_naive()).await?;

        Ok(call.json(json!({
            "message": format!("Rollup calculation enqueued for student {student_id} in course {}", course.id),
            "type": "student",
        })))
    })
    .await
}

// ============================================================================
// 3. OutcomeGroupsController HTML writes (course & account)
// ============================================================================

struct ReqHead {
    host: String,
    scheme: String,
    path: String,
    fullpath: String,
    accept_language: Option<String>,
    user_agent: Option<String>,
    test_host: Option<String>,
    cdn_host: Option<String>,
}

impl ReqHead {
    fn from_parts(parts: &axum::http::request::Parts) -> Self {
        let h = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let path = parts.uri.path().to_string();
        let fullpath = parts
            .uri
            .path_and_query()
            .map(|pq| pq.as_str().to_string())
            .unwrap_or_else(|| path.clone());
        Self {
            scheme: h("x-forwarded-proto").unwrap_or_else(|| "http".to_string()),
            host: h("host").unwrap_or_else(|| "localhost".to_string()),
            path,
            fullpath,
            accept_language: h("accept-language"),
            user_agent: h("user-agent"),
            test_host: h("x-canvas-test-host"),
            cdn_host: h("x-canvas-test-cdn-host"),
        }
    }

    fn into_req(self, call: Call) -> Req {
        Req {
            ctx: call.ctx,
            params: call.params,
            host: self.host,
            scheme: self.scheme,
            path: self.path,
            fullpath: self.fullpath,
            accept_language: self.accept_language,
            user_agent: self.user_agent,
            test_host: self.test_host,
            cdn_host: self.cdn_host,
            html_format: false,
        }
    }
}

pub async fn course_og_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let head = ReqHead::from_parts(&parts);
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| og_create(call, ScopeKind::Course, cid, facts, head)).await
}
pub async fn account_og_create(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let head = ReqHead::from_parts(&parts);
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| og_create(call, ScopeKind::Account, aid, facts, head)).await
}
pub async fn course_og_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let head = ReqHead::from_parts(&parts);
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| og_update(call, ScopeKind::Course, cid, id, facts, head)).await
}
pub async fn account_og_update(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let head = ReqHead::from_parts(&parts);
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| og_update(call, ScopeKind::Account, aid, id, facts, head)).await
}
pub async fn course_og_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| og_destroy(call, ScopeKind::Course, cid, id)).await
}
pub async fn account_og_destroy(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| og_destroy(call, ScopeKind::Account, aid, id)).await
}

async fn og_create(
    call: Call,
    scope: ScopeKind,
    raw_ctx: String,
    facts: crate::rescue::RequestFacts,
    head: ReqHead,
) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, None));
    }
    let h = match call.params.value("learning_outcome_group") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::nil_method("delete")),
        Some(other) => return Err(Fallback::no_method_on("delete", other)),
    };
    let pool = call.ctx.app.db.default_pool();
    if let Some(pid_s) = h
        .get("learning_outcome_group_id")
        .and_then(Param::text)
        .filter(|s| !s.trim().is_empty())
    {
        let Ok(pid) = parse_id(pid_s) else {
            return Err(not_found_in(&ctx, None));
        };
        if edb::find_og_in_context_any_state(pool, ct, cid, pid).await?.is_none() {
            return Err(not_found_in(&ctx, None));
        }
    }
    // `OutcomeGroupsController#create:28` passes unpermitted `params[:learning_outcome_group]`
    // directly to `child_outcome_groups.build(...)`, raising `ActiveModel::ForbiddenAttributesError`.
    let ctx_key = if ct == "Course" { "course_id" } else { "account_id" };
    let req = head.into_req(call);
    let shell = Shell::load(&req).await?;
    let act = crate::rescue::Action {
        controller: "outcome_groups",
        action: "create",
        path_params: &[(ctx_key, &raw_ctx)],
        format_json: false,
        context: Some((ct, cid)),
    };
    let raised = crate::rescue::Raised {
        class: "ActiveModel::ForbiddenAttributesError",
        message: "ActiveModel::ForbiddenAttributesError",
    };
    crate::rescue::server_error(&req, &shell, &facts, &act, &raised, Page::default()).await
}

async fn og_update(
    call: Call,
    scope: ScopeKind,
    raw_ctx: String,
    raw_id: String,
    facts: crate::rescue::RequestFacts,
    head: ReqHead,
) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, None));
    }
    let Ok(id) = parse_id(&raw_id) else {
        return Err(not_found_in(&ctx, None));
    };
    let pool = call.ctx.app.db.default_pool();
    if edb::find_active_og_in_context(pool, ct, cid, id).await?.is_none() {
        return Err(not_found_in(&ctx, None));
    }
    match call.params.value("learning_outcome_group") {
        Some(Param::Hash(_)) => {}
        None | Some(Param::Null) => return Err(Fallback::nil_method("delete")),
        Some(other) => return Err(Fallback::no_method_on("delete", other)),
    }
    // `OutcomeGroupsController#update:66` assigns unpermitted `params[:learning_outcome_group]`
    // directly to `@outcome_group.attributes =`, raising `ActiveModel::ForbiddenAttributesError`.
    let ctx_key = if ct == "Course" { "course_id" } else { "account_id" };
    let req = head.into_req(call);
    let shell = Shell::load(&req).await?;
    let act = crate::rescue::Action {
        controller: "outcome_groups",
        action: "update",
        path_params: &[(ctx_key, &raw_ctx), ("id", &raw_id)],
        format_json: false,
        context: Some((ct, cid)),
    };
    let raised = crate::rescue::Raised {
        class: "ActiveModel::ForbiddenAttributesError",
        message: "ActiveModel::ForbiddenAttributesError",
    };
    crate::rescue::server_error(&req, &shell, &facts, &act, &raised, Page::default()).await
}

async fn og_destroy(call: Call, scope: ScopeKind, raw_ctx: String, raw_id: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, None));
    }
    let Ok(id) = parse_id(&raw_id) else {
        return Err(not_found_in(&ctx, None));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = edb::find_active_og_in_context(pool, ct, cid, id).await? else {
        return Err(not_found_in(&ctx, None));
    };
    let now = call.ctx.clock.now_naive();
    writes::soft_delete_outcome_group(pool, existing.id, now).await?;
    edb::touch_context(pool, ct, cid, now).await?;
    let full = edb::find_og_full(pool, existing.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    Ok(call.json(json!({ "learning_outcome_group": og_full_json(&full) })))
}

// ============================================================================
// 4. OutcomesController JSON/redirect actions (course & account)
// ============================================================================

pub async fn course_outcome_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| outcome_create(call, ScopeKind::Course, cid)).await
}
pub async fn account_outcome_create(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| outcome_create(call, ScopeKind::Account, aid)).await
}
pub async fn course_outcome_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| outcome_update(call, ScopeKind::Course, cid, id)).await
}
pub async fn account_outcome_update(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| outcome_update(call, ScopeKind::Account, aid, id)).await
}
pub async fn course_outcome_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let html = destroy_wants_html(&req);
    api::serve_json(app, req, move |call| outcome_destroy(call, ScopeKind::Course, cid, id, html)).await
}
pub async fn account_outcome_destroy(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let html = destroy_wants_html(&req);
    api::serve_json(app, req, move |call| outcome_destroy(call, ScopeKind::Account, aid, id, html)).await
}
pub async fn course_outcome_details(
    State(app): State<AppState>,
    Path((cid, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| outcome_details(call, ScopeKind::Course, cid, oid)).await
}
pub async fn account_outcome_details(
    State(app): State<AppState>,
    Path((aid, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| outcome_details(call, ScopeKind::Account, aid, oid)).await
}
pub async fn course_outcome_results(
    State(app): State<AppState>,
    Path((cid, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| outcome_results(call, ScopeKind::Course, cid, oid)).await
}
pub async fn account_outcome_results(
    State(app): State<AppState>,
    Path((aid, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| outcome_results(call, ScopeKind::Account, aid, oid)).await
}
pub async fn course_outcome_result_redirect(
    State(app): State<AppState>,
    Path((cid, oid, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| outcome_result_redirect(call, ScopeKind::Course, cid, oid, id)).await
}
pub async fn account_outcome_result_redirect(
    State(app): State<AppState>,
    Path((aid, oid, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| outcome_result_redirect(call, ScopeKind::Account, aid, oid, id)).await
}
pub async fn course_outcome_list(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    let res = api::serve(app, req, move |call| outcome_list(call, ScopeKind::Course, cid)).await;
    crate::routes::auth::login_redirect::cache_buster(xhr, res)
}
pub async fn account_outcome_list(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    let res = api::serve(app, req, move |call| outcome_list(call, ScopeKind::Account, aid)).await;
    crate::routes::auth::login_redirect::cache_buster(xhr, res)
}
pub async fn course_add_outcome(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| add_outcome(call, ScopeKind::Course, cid)).await
}
pub async fn account_add_outcome(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| add_outcome(call, ScopeKind::Account, aid)).await
}
pub async fn course_outcome_align(
    State(app): State<AppState>,
    Path((cid, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let res = align_outcome(call, ScopeKind::Course, cid, oid).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    })
    .await
}
pub async fn account_outcome_align(
    State(app): State<AppState>,
    Path((aid, oid)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let res = align_outcome(call, ScopeKind::Account, aid, oid).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    })
    .await
}
pub async fn course_alignment_redirect(
    State(app): State<AppState>,
    Path((cid, oid, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| alignment_redirect(call, ScopeKind::Course, cid, oid, id)).await
}
pub async fn account_alignment_redirect(
    State(app): State<AppState>,
    Path((aid, oid, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| alignment_redirect(call, ScopeKind::Account, aid, oid, id)).await
}
pub async fn course_remove_alignment(
    State(app): State<AppState>,
    Path((cid, oid, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| remove_alignment(call, ScopeKind::Course, cid, oid, id)).await
}
pub async fn account_remove_alignment(
    State(app): State<AppState>,
    Path((aid, oid, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| remove_alignment(call, ScopeKind::Account, aid, oid, id)).await
}

async fn outcome_create(call: Call, scope: ScopeKind, raw_ctx: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let h = match call.params.require("learning_outcome") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(_) => {
            return Err(Fallback::parameter_missing_at(
                crate::page::error_pages::ErrorAt::new(ct, cid, Some("outcomes")),
            ));
        }
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let root_account_id = ctx.root_account_id(call.ctx.domain_root_account.id);

    let group_id = if let Some(gid_s) = call
        .params
        .get("learning_outcome_group_id")
        .filter(|s| !s.trim().is_empty())
    {
        let Ok(gid) = parse_id(gid_s) else {
            return Err(not_found_in(&ctx, Some("outcomes")));
        };
        let Some(g) = edb::find_og_in_context_any_state(pool, ct, cid, gid).await? else {
            return Err(not_found_in(&ctx, Some("outcomes")));
        };
        g.id
    } else {
        match db::find_root_outcome_group(pool, Some((ct, cid))).await? {
            Some(g) => g.id,
            None => {
                writes::create_outcome_group(
                    pool,
                    Some((ct, cid)),
                    None,
                    ctx.name(),
                    None,
                    None,
                    root_account_id,
                    now,
                )
                .await?
                .id
            }
        }
    };

    // `title` is an alias for `short_description` in `LearningOutcome`
    let short_desc = h
        .get("title")
        .and_then(Param::text)
        .or_else(|| h.get("short_description").and_then(Param::text))
        .unwrap_or("");
    if short_desc.trim().is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "short_description": ["can't be blank"] }),
        )));
    }
    let description = h.get("description").and_then(Param::text);
    let display_name = h.get("display_name").and_then(Param::text);
    let vendor_guid = h.get("vendor_guid").and_then(Param::text);

    // Default criterion YAML (matches `LearningOutcome#default_rubric_criterion`)
    let data_yaml = default_outcome_data_yaml();
    let ctx_code = format!("{}_{cid}", ct.to_ascii_lowercase());
    let created = writes::create_outcome(
        pool,
        &writes::NewOutcome {
            context_type: Some(ct),
            context_id: Some(cid),
            context_code: Some(&ctx_code),
            short_description: short_desc,
            display_name,
            description,
            vendor_guid,
            calculation_method: "standard_decaying_average",
            calculation_int: Some(65),
            data: Some(&data_yaml),
            root_account_ids: &[root_account_id],
            now,
        },
    )
    .await?;
    writes::create_outcome_link(
        pool,
        group_id,
        created.id,
        short_desc,
        ct,
        cid,
        &ctx_code,
        root_account_id,
        now,
    )
    .await?;
    writes::touch_outcome_group_chain(pool, group_id, now).await?;
    let full = edb::find_lo_full(pool, created.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    Ok(call.json(json!({ "learning_outcome": lo_full_json(&full, None, None, None).map_err(crate::api::Fallback::after_write)? })))
}

async fn outcome_update(call: Call, scope: ScopeKind, raw_ctx: String, raw_id: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let Ok(id) = parse_id(&raw_id) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = edb::find_created_lo_in_context(pool, ct, cid, id).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let h = match call.params.require("learning_outcome") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(_) => {
            return Err(Fallback::parameter_missing_at(
                crate::page::error_pages::ErrorAt::new(ct, cid, Some("outcomes")),
            ));
        }
    };
    let short_desc = h
        .get("title")
        .and_then(Param::text)
        .or_else(|| h.get("short_description").and_then(Param::text));
    if let Some(s) = short_desc {
        if s.trim().is_empty() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "short_description": ["can't be blank"] }),
            )));
        }
    }
    let description = h.get("description").map(|p| p.text());
    let display_name = h.get("display_name").map(|p| p.text());
    let vendor_guid = h.get("vendor_guid").map(|p| p.text());
    let now = call.ctx.clock.now_naive();
    let default_data_yaml = if existing.data.is_none() {
        Some(default_outcome_data_yaml())
    } else {
        None
    };
    let data_ref = existing.data.as_deref().or(default_data_yaml.as_deref());
    { let mut tx = canvas_db::shards::begin_translated(pool, existing.id).await?; let r = writes::update_outcome(
        &mut *tx,
        &writes::UpdateOutcome {
            id: existing.id,
            short_description: short_desc.unwrap_or_else(|| existing.short_description.as_deref().unwrap_or("")),
            display_name: display_name.unwrap_or(existing.display_name.as_deref()),
            description: description.unwrap_or(existing.description.as_deref()),
            vendor_guid: vendor_guid.unwrap_or(existing.vendor_guid.as_deref()),
            calculation_method: existing.calculation_method.as_deref().unwrap_or("standard_decaying_average"),
            calculation_int: existing.calculation_int,
            data: data_ref,
            now,
        },
    )
    .await?; tx.commit().await?; r };
    let full = edb::find_lo_full(pool, existing.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    Ok(call.json(json!({ "learning_outcome": lo_full_json(&full, None, None, None).map_err(crate::api::Fallback::after_write)? })))
}

/// `outcomes#destroy`'s `respond_to` lists `json` first, so only an
/// HTML-first or browser-like `Accept` (outside an XHR) gets the redirect,
/// after the delete.
fn destroy_wants_html(req: &Request) -> bool {
    let accept = req.headers().get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !crate::routes::inbox::is_xhr(req) && crate::routes::files::browser_like_accept(accept) {
        return true;
    }
    !crate::routes::inbox::wants_json(req) && accept.contains("text/html")
}

async fn outcome_destroy(call: Call, scope: ScopeKind, raw_ctx: String, raw_id: String, html: bool) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let redirect = |notice| {
        let location = format!("{}/{}/outcomes", call.origin, ctx.api_segment());
        crate::routes::auth::session_cookie::flash_redirect(&call.ctx, &location, "notice", notice, true)
            .map_err(Fallback::after_write)
    };
    let parsed_id = parse_id(&raw_id).ok();
    if let Some(oid) = parsed_id {
        if let Some(existing) = edb::find_created_lo_in_context(pool, ct, cid, oid).await? {
            let deleted = edb::soft_delete_lo_and_links(pool, existing.id, now)
                .await?
                .ok_or(crate::api::Fallback::AFTER_WRITE)?;
            if html {
                return redirect("Outcome successfully deleted");
            }
            return Ok(call.json(json!({ "learning_outcome": lo_full_json(&deleted, None, None, None).map_err(crate::api::Fallback::after_write)? })));
        }
        if let Some((link_id, content_id)) = edb::find_outcome_link_in_context(pool, ct, cid, oid).await? {
            writes::soft_delete_outcome_link(pool, link_id, None, now).await?;
            if html {
                return redirect("Outcome successfully removed");
            }
            let lo = edb::find_lo_full(pool, content_id)
                .await?
                .ok_or(crate::api::Fallback::AFTER_WRITE)?;
            return Ok(call.json(json!({ "learning_outcome": lo_full_json(&lo, None, None, None).map_err(crate::api::Fallback::after_write)? })));
        }
    }
    if html {
        return redirect("Couldn't find that learning outcome");
    }
    Ok(call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({ "errors": { "base": "Couldn't find that learning outcome" } }),
    )))
}

async fn result_codes_for_outcome(
    pool: &canvas_db::PgPool,
    ctx: &ContextObj,
    outcome: &edb::LoFullRow,
) -> Result<Option<Vec<String>>, Fallback> {
    let (ct, cid) = ctx.context_pair().unwrap();
    if ct == "Account" {
        if outcome.context_type.as_deref() == Some("Account") && outcome.context_id == Some(cid) {
            return Ok(None); // "all"
        }
        let cids = edb::account_all_course_ids(pool, cid).await?;
        return Ok(Some(cids.into_iter().map(|id| format!("course_{id}")).collect()));
    }
    Ok(Some(vec![format!("course_{cid}")]))
}

async fn outcome_details(call: Call, scope: ScopeKind, raw_ctx: String, raw_oid: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let Ok(oid) = parse_id(&raw_oid) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(outcome) = edb::find_linked_lo_in_context(pool, ct, cid, oid).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "read").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let codes = result_codes_for_outcome(pool, &ctx, &outcome).await?;
    let count = edb::count_outcome_results_for_codes(pool, outcome.id, codes.as_deref()).await?;
    Ok(call.json(json!({
        "learning_outcome": lo_full_json(&outcome, Some(count), None, None)?
    })))
}

async fn outcome_results(call: Call, scope: ScopeKind, raw_ctx: String, raw_oid: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let Ok(oid) = parse_id(&raw_oid) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(outcome) = edb::find_linked_lo_in_context(pool, ct, cid, oid).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "read").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let codes = result_codes_for_outcome(pool, &ctx, &outcome).await?;
    let sort = call.params.get("sort");
    let rows = edb::list_outcome_results_for_codes(
        pool,
        outcome.id,
        codes.as_deref(),
        sort,
        0,
        100_000,
    )
    .await?;
    let Some(page) = api::Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let items: Vec<Value> = page
        .slice(&rows)
        .iter()
        .map(|r| json!({ "learning_outcome_result": lor_full_json(r) }))
        .collect();
    let base_url = format!(
        "{}/{}/{cid}/outcomes/{}/results",
        call.origin,
        if ct == "Course" { "courses" } else { "accounts" },
        outcome.id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(items)), &link))
}

async fn outcome_result_redirect(
    call: Call,
    scope: ScopeKind,
    raw_ctx: String,
    raw_oid: String,
    raw_id: String,
) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new(ct, cid, Some("outcomes")));
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let (Ok(oid), Ok(rid)) = (parse_id(&raw_oid), parse_id(&raw_id)) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(outcome) = edb::find_linked_lo_in_context(pool, ct, cid, oid).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let Some(result) = edb::find_active_lor_for_outcome(pool, outcome.id, rid).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let Some(rcid) = result.context_id else {
        return Err(Fallback::nil_method("grants_any_right?"));
    };
    let rctx = match load_context(&call, ScopeKind::Course, Some(&rcid.to_string())).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let mut rperm = Perm::load(&call, scope_for_context(&rctx, me), &OutcomesRubricsScope::default()).await?;
    if !rperm.context_grants(&rctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    // `@result.artifact` (or a rubric assessment's own artifact) when it is a `Submission`
    let sub_id = match (result.artifact_type.as_deref(), result.artifact_id) {
        (Some("Submission"), Some(sid)) => Some(sid),
        (Some("RubricAssessment"), Some(raid)) => match edb::rubric_assessment_artifact(pool, raid).await? {
            Some((atype, aid)) if atype == "Submission" => Some(aid),
            _ => None,
        },
        (Some("Quizzes::QuizSubmission"), Some(qsid)) => {
            if let Some(loc) = quiz_artifact_location(&call, rcid, oid, qsid, &result).await? {
                return crate::routes::modules::redirect_302(&loc, true);
            }
            None
        }
        _ => None,
    };
    let found = match sub_id {
        Some(sid) => edb::submission_assignment_and_user(pool, sid).await?,
        None => None,
    };
    let Some((asg_id, user_id)) = found else {
        // the `else` branch: a flash error and the outcome's page
        let kind = result.artifact_type.as_deref().unwrap_or("nil");
        let prefix = if ct == "Account" { "accounts" } else { "courses" };
        let loc = format!("{}/{prefix}/{cid}/outcomes/{}", call.origin, outcome.id);
        // a web action's redirect: `no-store`, as Rails sends it to a session
        let res = crate::routes::modules::redirect_302(&loc, true)?;
        return Ok(crate::routes::auth::session_cookie::with_flash(
            &call.ctx,
            res,
            "error",
            &format!("Unrecognized artifact type: {kind}"),
        ));
    };
    let loc = format!("{}/courses/{rcid}/assignments/{asg_id}/submissions/{user_id}", call.origin);
    crate::routes::modules::redirect_302(&loc, true)
}

async fn quiz_artifact_location(
    call: &Call,
    course_id: i64,
    outcome_id: i64,
    qsid: i64,
    result: &edb::LorFullRow,
) -> Result<Option<String>, Fallback> {
    use canvas_db::quizzes_store as qdb;
    let pool=call.ctx.app.db.default_pool();
    let Some(asset)=result.associated_asset_id else {return Ok(None)};
    let Some(qs)=qdb::find_quiz_submission(pool,None,qsid,false).await? else {return Ok(None)};
    let question=match result.associated_asset_type.as_deref() {
        Some("Quizzes::Quiz") if qdb::find_quiz_by_id(pool,asset).await?.is_some() => {
            let alignment=match result.content_tag_id {
                Some(id)=>edb::find_outcome_alignment_by_id(pool,outcome_id,id).await?,
                None=>None,
            };
            match alignment
                .filter(|a| a.content_type.as_deref() == Some("AssessmentQuestionBank"))
                .and_then(|a| a.content_id)
            {
                Some(bank) => edb::first_question_in_aligned_bank(pool, asset, bank).await?,
                None => None,
            }
        }
        Some("AssessmentQuestion") if qdb::find_assessment_question(pool,asset).await?.is_some() => {
            let data=qs.quiz_data.as_deref().map(api::raised::yaml).transpose()?;
            let found=data.as_ref().and_then(|v|v.as_array()).and_then(|questions|
                questions.iter().find(|q|q.get("assessment_question_id").and_then(|v|v.as_i64())==Some(asset))
            );
            Some(found.and_then(|q|q.get("id")).and_then(|v|v.as_i64()).unwrap_or(asset))
        }
        _ => return Ok(None),
    };
    let current = qs.attempt.ok_or_else(|| Fallback::nil_method("<="))?;
    let target = result
        .attempt
        .ok_or_else(|| Fallback::raised("ArgumentError", "comparison of Integer with nil failed".into()))?;
    let version = if current <= target {
        qdb::version_number(pool, "Quizzes::QuizSubmission", qs.id).await?
    } else {
        crate::routes::quizzes::common::load_submitted_attempts(pool, &qs)
            .await?
            .into_iter()
            .find(|(_, row)| row.attempt.is_some_and(|a| a >= target))
            .map(|(number, _)| number)
            .ok_or_else(|| Fallback::nil_method("version_number"))?
    };
    let anchor = question.map(|id| format!("#question_{id}")).unwrap_or_default();
    Ok(Some(format!(
        "{}/courses/{course_id}/quizzes/{}/history?quiz_submission_id={qsid}&version={version}{anchor}",
        call.origin, qs.quiz_id
    )))
}

async fn associated_account_codes(
    pool: &canvas_db::PgPool,
    ctx: &ContextObj,
    include_self_course: bool,
) -> Result<Vec<String>, Fallback> {
    let mut codes = Vec::new();
    match ctx {
        ContextObj::Course(c) => {
            if include_self_course {
                codes.push(format!("course_{}", c.id));
            }
            for aid in edb::account_ancestor_ids(pool, c.account_id).await? {
                codes.push(format!("account_{aid}"));
            }
        }
        ContextObj::Account(a) => {
            for aid in edb::account_ancestor_ids(pool, a.id).await? {
                codes.push(format!("account_{aid}"));
            }
        }
        ContextObj::Global => {}
    }
    Ok(codes)
}

async fn outcome_list(call: Call, scope: ScopeKind, raw_ctx: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let pool = call.ctx.app.db.default_pool();
    let mut outcomes = if ct == "Course" {
        edb::list_associated_outcomes_for_course(pool, cid).await?
    } else {
        let codes = associated_account_codes(pool, &ctx, false).await?;
        edb::list_outcomes_for_context_codes(pool, &codes).await?
    };
    if call.params.get("unused").is_some_and(|v| !v.is_empty()) {
        let linked: HashSet<i64> = edb::linked_outcome_ids_for_context(pool, ct, cid)
            .await?
            .into_iter()
            .collect();
        outcomes.retain(|o| !linked.contains(&o.id));
    }
    crate::routes::calendar::collate_by(
        &mut outcomes,
        |o| o.short_description.as_deref().unwrap_or(""),
        |a, b| a.short_description.cmp(&b.short_description).then_with(|| a.id.cmp(&b.id)),
        false,
        "outcomes#list ICU sort key",
    )?;
    let mut name_cache: HashMap<(String, i64), Option<String>> = HashMap::new();
    let mut items = Vec::with_capacity(outcomes.len());
    for o in &outcomes {
        let short_name = match (o.context_type.as_deref(), o.context_id) {
            (Some(oct), Some(ocid)) => {
                let key = (oct.to_string(), ocid);
                if let Some(v) = name_cache.get(&key) {
                    v.clone()
                } else {
                    let v = edb::context_short_name(pool, oct, ocid).await?;
                    name_cache.insert(key, v.clone());
                    v
                }
            }
            _ => None,
        };
        items.push(json!({
            "learning_outcome": lo_full_json(o, None, Some(short_name), None)?
        }));
    }
    Ok(call.json(Value::Array(items)))
}

async fn add_outcome(call: Call, scope: ScopeKind, raw_ctx: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let Some(oid_s) = call.params.get("learning_outcome_id").filter(|s| !s.is_empty()) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let Some(gid_s) = call.params.get("learning_outcome_group_id").filter(|s| !s.is_empty()) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let (Ok(oid), Ok(gid)) = (parse_id(oid_s), parse_id(gid_s)) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let pool = call.ctx.app.db.default_pool();
    let codes = associated_account_codes(pool, &ctx, false).await?;
    let Some(outcome) = edb::find_outcome_in_context_codes(pool, &codes, oid).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let Some(group) = edb::find_og_in_context_any_state(pool, ct, cid, gid).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let now = call.ctx.clock.now_naive();
    let root_account_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    let ctx_code = format!("{}_{cid}", ct.to_ascii_lowercase());
    if let Some(existing_link_id) = edb::find_child_outcome_link(pool, group.id, outcome.id).await? {
        writes::adopt_outcome_link(pool, existing_link_id, group.id, false, now).await?;
    } else {
        writes::create_outcome_link(
            pool,
            group.id,
            outcome.id,
            outcome.short_description.as_deref().unwrap_or(""),
            ct,
            cid,
            &ctx_code,
            root_account_id,
            now,
        )
        .await?;
    }
    writes::touch_outcome_group_chain(pool, group.id, now).await?;
    let short_name = match (outcome.context_type.as_deref(), outcome.context_id) {
        (Some(oct), Some(ocid)) => edb::context_short_name(pool, oct, ocid).await?,
        _ => None,
    };
    // `permissions: { user: @current_user, session: }` on LearningOutcome (`read`, `update`, `delete`)
    let mut or_scope = OutcomesRubricsScope::default();
    or_scope.learning_outcomes.push(outcome.id);
    let mut operm = Perm::load(&call, scope_for_context(&ctx, me), &or_scope).await?;
    let (can_create, can_read, can_update, can_delete) = operm
        .ask(|p| {
            let Some(lo) = p.facts.outcomes_rubrics.learning_outcomes.get(&outcome.id) else {
                return (false, false, false, false);
            };
            (
                p.grants(lo, me, "create"),
                p.grants(lo, me, "read"),
                p.grants(lo, me, "update"),
                p.grants(lo, me, "delete"),
            )
        })
        .await?;
    let perms_json = json!({
        "create": can_create,
        "read": can_read,
        "update": can_update,
        "delete": can_delete,
    });
    Ok(call.json(json!({
        "learning_outcome": lo_full_json(&outcome, None, Some(short_name), Some(perms_json)).map_err(crate::api::Fallback::after_write)?
    })))
}

async fn align_outcome(call: Call, scope: ScopeKind, raw_ctx: String, raw_oid: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let Ok(oid) = parse_id(&raw_oid) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(outcome) = edb::find_linked_lo_in_context(pool, ct, cid, oid).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let asset_str = call.params.get("asset_string").unwrap_or("");
    let Some((atype, aid, atitle, mastery_type)) = resolve_align_asset(pool, ct, cid, asset_str).await? else {
        return Ok(call.json(Value::Null));
    };
    let now = call.ctx.clock.now_naive();
    let root_account_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    // `determine_tag_type("points")` -> `"points_mastery"`, else `"explicit_mastery"`
    let tag_name = if mastery_type == "points" {
        "points_mastery"
    } else {
        "explicit_mastery"
    };
    let ct_row = edb::find_or_create_outcome_alignment(
        pool,
        outcome.id,
        atype,
        aid,
        atitle.as_deref(),
        ct,
        cid,
        root_account_id,
        tag_name,
        None,
        now,
    )
    .await?;
    edb::touch_context(pool, ct, cid, now)
        .await
        .map_err(Fallback::after_write)?;
    let mut ct_obj = ct_full_json(&ct_row);
    ct_obj.insert("quiz_lti".into(), json!(false));
    ct_obj.insert(
        "learning_outcome".into(),
        json!({ "learning_outcome": lo_full_json(&outcome, None, None, None).map_err(Fallback::after_write)? }),
    );
    Ok(call.json(json!({ "content_tag": Value::Object(ct_obj) })))
}

async fn resolve_align_asset(
    pool: &canvas_db::PgPool,
    ct: &str,
    cid: i64,
    asset_str: &str,
) -> Result<Option<(&'static str, i64, Option<String>, &'static str)>, Fallback> {
    let Some((key, raw)) = asset_str.rsplit_once('_') else { return Ok(None) };
    let aid = crate::api::paginate::ruby_to_i(raw);
    if key == "context_external_tool" {
        let tool = canvas_db::lti_rows::find_active_tool_in_context(pool, ct, cid, aid).await?;
        return Ok(tool.map(|t| ("ContextExternalTool", aid, Some(t.name), "none")));
    }
    let kind = key.to_ascii_lowercase();
    let found = edb::alignment_asset(pool, ct, cid, &kind, aid).await?;
    Ok(found.map(|(class, title)| {
        let mastery = if class == "Assignment" { "points" } else { "none" };
        (class, aid, Some(title), mastery)
    }))
}

async fn alignment_redirect(
    call: Call,
    scope: ScopeKind,
    raw_ctx: String,
    raw_oid: String,
    raw_id: String,
) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "read").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let pool = call.ctx.app.db.default_pool();
    let oid = crate::api::paginate::ruby_to_i(&raw_oid);
    if oid <= 0 || db::find_active_outcome(pool, oid).await?.is_none() {
        return Err(Fallback::nil_method("alignments"));
    }
    let Ok(al_id) = parse_id(&raw_id) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let Some(al) = edb::find_outcome_alignment_by_id(pool, oid, al_id).await? else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let prefix = if ct == "Course" {
        format!("{}/courses/{cid}", call.origin)
    } else {
        format!("{}/accounts/{cid}", call.origin)
    };
    let loc = match (al.content_type.as_deref(), al.content_id) {
        (Some("Assignment"), Some(id)) => format!("{prefix}/assignments/{id}"),
        (Some("Quizzes::Quiz"), Some(id)) => format!("{prefix}/quizzes/{id}"),
        (Some("AssessmentQuestionBank"), Some(id)) => format!("{prefix}/question_banks/{id}"),
        (Some("Rubric"), Some(id)) => format!("{prefix}/rubrics/{id}"),
        _ => format!("{prefix}/outcomes"),
    };
    Ok(redirect_302(&loc))
}

async fn remove_alignment(
    call: Call,
    scope: ScopeKind,
    raw_ctx: String,
    raw_oid: String,
    raw_id: String,
) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
        return Err(unauthorized_in(&ctx, Some("outcomes")));
    }
    let (Ok(oid), Ok(al_id)) = (parse_id(&raw_oid), parse_id(&raw_id)) else {
        return Err(not_found_in(&ctx, Some("outcomes")));
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    edb::soft_delete_outcome_alignment(pool, oid, al_id, ct, cid, now).await?;
    // Rails `OutcomesController#remove_alignment` renders `@alignment.as_json(...)` where
    // `@alignment` is never assigned -> `null`.
    Ok(call.json(Value::Null))
}

// ============================================================================
// 5. HTML pages: Account outcomes#show, Account user_outcome_results, /users/:id/outcomes
// ============================================================================

const ACCOUNT_OUTCOMES_RIGHTS: &[&str] = &[
    "read",
    "manage",
    "manage_outcomes",
    "manage_rubrics",
    "manage_files_add",
    "manage_files_edit",
];

pub async fn account_outcomes_show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| account_outcome_show_page(req, account_id, id, headers)).await
}

pub async fn account_user_outcome_results(
    State(app): State<AppState>,
    Path((account_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        account_user_outcome_results_page(req, account_id, user_id, headers)
    })
    .await
}

pub async fn user_outcomes(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    page::serve(app, req, move |req| user_outcomes_page(req, user_id, facts)).await
}

async fn account_outcome_show_page(
    req: Req,
    raw_account: String,
    raw_outcome: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let account_id = page::account_id_param(&req, &raw_account).await?;
    // `@context.linked_learning_outcomes.find(params[:id])`
    let outcome_id = api::find::find_id(&raw_outcome)?;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account_id, ACCOUNT_OUTCOMES_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let outcome = match outcome_id {
        Some(id) => edb::find_linked_lo_in_context(pool, "Account", account_id, id).await?,
        None => None,
    };
    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: RceContext::Account {
                account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
            },
            account_chain: None,
        },
    )
    .await?;
    // `linked_learning_outcomes.find` comes before `authorized_action`
    let Some(outcome) = outcome else {
        let p = ctx.page(Page { env, active_tab: Some("outcomes".into()), ..Page::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, p).await;
    };
    if !ctx.can("manage_outcomes") {
        let gp = crate::routes::groups_collab::pages::render_unauthorized_in_account_env;
        return gp(&req, &shell, &headers, ctx, env, Some("outcomes")).await;
    }
    let codes = if outcome.context_type.as_deref() == Some("Account") && outcome.context_id == Some(account_id) {
        None
    } else {
        let cids = edb::account_all_course_ids(pool, account_id).await?;
        Some(cids.into_iter().map(|id| format!("course_{id}")).collect::<Vec<_>>())
    };
    let (content, right_side) = super::html::outcome_show_body(
        &req,
        outcome.id,
        "Account",
        account_id,
        &format!("/accounts/{account_id}"),
        codes.as_deref(),
    )
    .await?;
    env.insert("PERMISSIONS".into(), json!({ "manage_outcomes": true }));
    let short_desc = outcome.short_description.as_deref().unwrap_or("");
    let page_spec = ctx.page(Page {
        title: Some(short_desc.to_string()),
        js_bundles: vec!["outcome_alignment_v2"],
        css_bundles: vec!["learning_outcomes"],
        env,
        crumbs: vec![
            Crumb::link("Outcomes", format!("/accounts/{account_id}/outcomes")),
            Crumb::link(short_desc.to_string(), format!("/accounts/{account_id}/outcomes/{}", outcome.id)),
        ],
        active_tab: Some("outcomes".into()),
        context_in_env: true,
        content,
        right_side: Some(right_side),
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn account_user_outcome_results_page(
    req: Req,
    raw_account: String,
    raw_user: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let account_id = page::account_id_param(&req, &raw_account).await?;
    // `@context.all_users.find(user_id)`
    let user_id = api::find::find_id(&raw_user)?;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account_id, ACCOUNT_OUTCOMES_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let found = match user_id {
        Some(id) => edb::find_account_user_for_outcome_results(pool, account_id, id).await?,
        None => None,
    };
    // `@context.all_users.find(user_id)` comes before `authorized_action`
    let Some((user_id, name_opt)) = found else {
        let p = ctx.page(Page { active_tab: Some("outcomes".into()), ..Page::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, p).await;
    };
    if !ctx.can("manage") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Account", account_id, Some("outcomes"))));
    }
    let user_name = name_opt.unwrap_or_default();
    let title = format!("Outcomes for {user_name}");
    let ancestor_ids = edb::account_ancestor_ids(pool, account_id).await?;
    let codes: Vec<String> = ancestor_ids.into_iter().map(|id| format!("account_{id}")).collect();
    let outcomes = edb::list_outcomes_for_context_codes(pool, &codes).await?;
    let oids: Vec<i64> = outcomes.iter().map(|o| o.id).collect();
    let results = writes::user_outcome_results_for_outcomes(pool, user_id, &oids).await?;
    let mut by_o: HashMap<i64, Vec<&db::LearningOutcomeResultRow>> = HashMap::new();
    for r in &results {
        if let Some(oid) = r.learning_outcome_id {
            by_o.entry(oid).or_default().push(r);
        }
    }

    let mut content = String::with_capacity(2048);
    let _ = writeln!(content, "<h1>{}</h1>", html_escape(&title));
    content.push_str("<div id=\"outcomes_user_results\">\n");
    for o in &outcomes {
        let otitle = html_escape(o.short_description.as_deref().unwrap_or(""));
        let _ = writeln!(content, "  <div class=\"outcome\"><h2>{otitle}</h2><ul>");
        if let Some(list) = by_o.get(&o.id) {
            for r in list {
                let rt = html_escape(r.title.as_deref().unwrap_or(""));
                let _ = writeln!(content, "    <li id=\"result_{}\">{rt}</li>", r.id);
            }
        }
        content.push_str("  </ul></div>\n");
    }
    content.push_str("</div>\n");

    let page_spec = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["rubric_assessment"],
        css_bundles: vec!["learning_outcomes"],
        crumbs: vec![Crumb::link("Outcomes", format!("/accounts/{account_id}/outcomes"))],
        active_tab: Some("outcomes".into()),
        context_in_env: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn user_outcomes_page(
    req: Req,
    raw_user: String,
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    let target_uid = super::html::user_param(&req, &raw_user).await?;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    if !writes::user_exists_by_id(pool, target_uid).await? {
        // gone since `require_context` found it
        return Err(Fallback::NOT_FOUND);
    }
    // `User` `:manage` is granted to the user alone
    if target_uid != shell.user.id {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("User", target_uid, Some("outcomes"))));
    }
    // `OutcomesController#user_outcome_results` line 150 calls `LearningOutcome.has_result_for(@user)`,
    // which does not exist and raises `NoMethodError`.
    let act = crate::rescue::Action {
        controller: "outcomes",
        action: "user_outcome_results",
        path_params: &[("user_id", &raw_user)],
        format_json: false,
        context: Some(("User", target_uid)),
    };
    let raised = crate::rescue::Raised {
        class: "NoMethodError",
        message: "undefined method 'has_result_for' for class LearningOutcome",
    };
    crate::rescue::server_error(&req, &shell, &facts, &act, &raised, Page::default()).await
}

// ============================================================================
// Serializers & helpers
// ============================================================================

fn redirect_302(location: &str) -> Response {
    crate::redirect::found(location)
}

fn default_outcome_data_yaml() -> String {
    let ratings = RubyValue::Array(vec![
        RubyValue::Hash(vec![
            (RubyValue::Symbol("description".into()), RubyValue::Str("Exceeds Expectations".into())),
            (RubyValue::Symbol("points".into()), RubyValue::Int(5)),
        ]),
        RubyValue::Hash(vec![
            (RubyValue::Symbol("description".into()), RubyValue::Str("Meets Expectations".into())),
            (RubyValue::Symbol("points".into()), RubyValue::Int(3)),
        ]),
        RubyValue::Hash(vec![
            (RubyValue::Symbol("description".into()), RubyValue::Str("Does Not Meet Expectations".into())),
            (RubyValue::Symbol("points".into()), RubyValue::Int(0)),
        ]),
    ]);
    let root = RubyValue::Hash(vec![(
        RubyValue::Symbol("rubric_criterion".into()),
        RubyValue::Hash(vec![
            (RubyValue::Symbol("description".into()), RubyValue::Str("No Description".into())),
            (RubyValue::Symbol("points_possible".into()), RubyValue::Int(5)),
            (RubyValue::Symbol("mastery_points".into()), RubyValue::Int(3)),
            (RubyValue::Symbol("ratings".into()), ratings),
        ]),
    )]);
    yaml::encode_ruby(&root)
}

fn og_full_json(g: &edb::OgFullRow) -> Value {
    json!({
        "id": g.id,
        "context_id": g.context_id,
        "context_type": g.context_type,
        "title": g.title,
        "learning_outcome_group_id": g.learning_outcome_group_id,
        "root_learning_outcome_group_id": g.root_learning_outcome_group_id,
        "workflow_state": g.workflow_state,
        "description": g.description,
        "created_at": opt_time(g.created_at),
        "updated_at": opt_time(g.updated_at),
        "migration_id": g.migration_id,
        "vendor_guid": g.vendor_guid,
        "low_grade": g.low_grade,
        "high_grade": g.high_grade,
        "vendor_guid_2": g.vendor_guid_2,
        "migration_id_2": g.migration_id_2,
        "outcome_import_id": g.outcome_import_id,
        "root_account_id": g.root_account_id,
        "source_outcome_group_id": g.source_outcome_group_id,
        "archived_at": opt_time(g.archived_at),
    })
}

fn lo_full_json(
    o: &edb::LoFullRow,
    artifacts_count: Option<i64>,
    cached_context_short_name: Option<Option<String>>,
    permissions: Option<Value>,
) -> Result<Value, Fallback> {
    let data_json = match o.data.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let y = crate::api::raised::yaml(raw)?;
            yaml_value_to_json(&y)
        }
        _ => Value::Null,
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(o.id));
    m.insert("context_id".into(), json!(o.context_id));
    m.insert("context_type".into(), json!(o.context_type));
    m.insert("short_description".into(), json!(o.short_description));
    m.insert("context_code".into(), json!(o.context_code));
    m.insert("description".into(), json!(o.description));
    m.insert("data".into(), data_json);
    m.insert("workflow_state".into(), json!(o.workflow_state));
    m.insert("created_at".into(), opt_time(o.created_at));
    m.insert("updated_at".into(), opt_time(o.updated_at));
    m.insert("migration_id".into(), json!(o.migration_id));
    m.insert("vendor_guid".into(), json!(o.vendor_guid));
    m.insert("low_grade".into(), json!(o.low_grade));
    m.insert("high_grade".into(), json!(o.high_grade));
    m.insert("display_name".into(), json!(o.display_name));
    m.insert("calculation_method".into(), json!(o.calculation_method));
    m.insert("calculation_int".into(), json!(o.calculation_int));
    m.insert("vendor_guid_2".into(), json!(o.vendor_guid_2));
    m.insert("migration_id_2".into(), json!(o.migration_id_2));
    m.insert("outcome_import_id".into(), json!(o.outcome_import_id));
    m.insert("root_account_ids".into(), json!(o.root_account_ids.clone().unwrap_or_default()));
    m.insert("copied_from_outcome_id".into(), json!(o.copied_from_outcome_id));
    m.insert("archived_at".into(), opt_time(o.archived_at));
    if let Some(cnt) = artifacts_count {
        m.insert("artifacts_count_for_tied_context".into(), json!(cnt));
    }
    if let Some(short) = cached_context_short_name {
        m.insert("cached_context_short_name".into(), json!(short));
    }
    if let Some(p) = permissions {
        m.insert("permissions".into(), p);
    }
    Ok(Value::Object(m))
}

fn lor_full_json(r: &edb::LorFullRow) -> Value {
    json!({
        "id": r.id,
        "context_id": r.context_id,
        "context_type": r.context_type,
        "context_code": r.context_code,
        "association_id": r.association_id,
        "association_type": r.association_type,
        "content_tag_id": r.content_tag_id,
        "learning_outcome_id": r.learning_outcome_id,
        "mastery": r.mastery,
        "user_id": r.user_id,
        "score": r.score.map(json_number_f64).unwrap_or(Value::Null),
        "created_at": opt_time(r.created_at),
        "updated_at": opt_time(r.updated_at),
        "attempt": r.attempt,
        "possible": r.possible.map(json_number_f64).unwrap_or(Value::Null),
        "original_score": r.original_score.map(json_number_f64).unwrap_or(Value::Null),
        "original_possible": r.original_possible.map(json_number_f64).unwrap_or(Value::Null),
        "original_mastery": r.original_mastery,
        "artifact_id": r.artifact_id,
        "artifact_type": r.artifact_type,
        "assessed_at": opt_time(r.assessed_at),
        "title": r.title,
        "percent": r.percent.map(json_number_f64).unwrap_or(Value::Null),
        "associated_asset_id": r.associated_asset_id,
        "associated_asset_type": r.associated_asset_type,
        "submitted_at": opt_time(r.submitted_at),
        "hide_points": r.hide_points,
        "hidden": r.hidden,
        "user_uuid": r.user_uuid,
        "root_account_id": r.root_account_id,
        "workflow_state": r.workflow_state,
    })
}

fn ct_full_json(c: &edb::CtFullRow) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    m.insert("content_id".into(), json!(c.content_id));
    m.insert("content_type".into(), json!(c.content_type));
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("title".into(), json!(c.title));
    m.insert("tag".into(), json!(c.tag));
    m.insert("url".into(), json!(c.url));
    m.insert("created_at".into(), opt_time(c.created_at));
    m.insert("updated_at".into(), opt_time(c.updated_at));
    m.insert("comments".into(), json!(c.comments));
    m.insert("tag_type".into(), json!(c.tag_type));
    m.insert("context_module_id".into(), json!(c.context_module_id));
    m.insert("position".into(), json!(c.position));
    m.insert("indent".into(), json!(c.indent));
    m.insert("migration_id".into(), json!(c.migration_id));
    m.insert("learning_outcome_id".into(), json!(c.learning_outcome_id));
    m.insert("context_code".into(), json!(c.context_code));
    m.insert("mastery_score".into(), c.mastery_score.map(json_number_f64).unwrap_or(Value::Null));
    m.insert("rubric_association_id".into(), json!(c.rubric_association_id));
    m.insert("workflow_state".into(), json!(c.workflow_state));
    m.insert("cloned_item_id".into(), json!(c.cloned_item_id));
    m.insert("associated_asset_id".into(), json!(c.associated_asset_id));
    m.insert("associated_asset_type".into(), json!(c.associated_asset_type));
    m.insert("new_tab".into(), json!(c.new_tab));
    let ls = c
        .link_settings
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    m.insert("link_settings".into(), ls);
    m.insert("root_account_id".into(), json!(c.root_account_id));
    let ed = c
        .external_data
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    m.insert("external_data".into(), ed);
    m
}

fn yaml_value_to_json(v: &yaml::Value) -> Value {
    match v {
        yaml::Value::Nil => Value::Null,
        yaml::Value::Bool(b) => Value::Bool(*b),
        yaml::Value::Int(i) => json!(i),
        yaml::Value::Float(f) => json_number_f64(*f),
        yaml::Value::Str(s) | yaml::Value::Symbol(s) => Value::String(s.clone()),
        yaml::Value::Array(arr) => Value::Array(arr.iter().map(yaml_value_to_json).collect()),
        yaml::Value::Hash(pairs) => {
            let mut m = Map::new();
            for (k, val) in pairs {
                let key = match k {
                    yaml::Value::Str(s) | yaml::Value::Symbol(s) => s.clone(),
                    yaml::Value::Int(i) => i.to_string(),
                    _ => continue,
                };
                m.insert(key, yaml_value_to_json(val));
            }
            Value::Object(m)
        }
        yaml::Value::Time(t) => {
            let dt = chrono::NaiveDate::from_ymd_opt(t.year, u32::from(t.month), u32::from(t.day))
                .and_then(|d| d.and_hms_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec)));
            dt.map(|d| Value::String(iso8601_utc(d))).unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}
