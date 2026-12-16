//! Additional web `SubmissionsController` and `AnonymousSubmissionsController` routes:
//! - `GET /courses/{course_id}/assignments/{assignment_id}/submissions/{submission_id}/audit_events`
//! - `PUT /courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}`
//! - `PUT /courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anonymous_id}/reassign`
//! - `GET/POST /courses/{course_id}/submissions`
//! - `GET/PUT/PATCH /courses/{course_id}/submissions/{id}`
//! - `GET/POST /accounts/{account_id}/submissions`
//! - `GET/PUT/PATCH /accounts/{account_id}/submissions/{id}`

use axum::extract::{Path, Request, State};
use axum::http::header;
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::courses::{Outcome, accept_language, english, english_context, unauthorized};
use super::super::grading_content::serve_web;
use super::{SubPerm, parse_local_id, resolve_course_or_section, strip_json_suffix};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::{self, AccountShell, Page, Shell};
use crate::rescue::{Action, Raised, RequestFacts, server_error};

fn query_param(req: &Request, key: &str) -> Option<String> {
    form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// `request.format` is HTML (or `js` for an XHR): Rails ignores a missing or
/// browser-like Accept, so `respond_to { format.json }` raises
/// `UnknownFormat`.
fn html_format(req: &Request) -> bool {
    let accept = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let xhr = crate::routes::inbox::is_xhr(req);
    if req.uri().query().is_some_and(|q| q.split('&').any(|p| p.starts_with("format="))) {
        return false;
    }
    accept.trim().is_empty() || (!xhr && crate::routes::files::browser_like_accept(accept)) || accept.trim() == "text/html"
}

fn accepts_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    crate::routes::modules::wants_json(
        crate::api::format::negotiated_accept(req.headers()),
    )
}

// ---------------------------------------------------------------------------
// 1. `submissions#audit_events`
// ---------------------------------------------------------------------------

pub(super) async fn audit_events(
    State(app): State<AppState>,
    Path((course_id, _assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = accepts_json(&req);
    let html = html_format(&req);
    serve_web(app, req, false, move |call| {
        audit_events_action(call, course_id, submission_id, wants_json, html, lang)
    })
    .await
}

async fn audit_events_action(
    call: Call,
    raw_course: String,
    raw_sub: String,
    wants_json: bool,
    html: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    english_context(&call, &ctx.course).await?;
    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(ctx.course.id)], Some(UserId(viewer)), "view_audit_trail"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let sub_id = parse_local_id(&raw_sub)?;
    let Some(meta) = sdb::find_audit_submission_meta(pool, sub_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if html || !wants_json {
        return Err(Fallback::unknown_format_at(crate::page::error_pages::ErrorAt::new("Course", ctx.course.id, None)));
    }

    let events = sdb::audit_events_for_submission(pool, meta.assignment_id, meta.id).await?;
    let mut user_ids: Vec<i64> = events.iter().filter_map(|e| e.user_id).collect();
    user_ids.sort_unstable();
    user_ids.dedup();
    let mut tool_ids: Vec<i64> = events.iter().filter_map(|e| e.context_external_tool_id).collect();
    tool_ids.sort_unstable();
    tool_ids.dedup();
    let mut quiz_ids: Vec<i64> = events.iter().filter_map(|e| e.quiz_id).collect();
    quiz_ids.sort_unstable();
    quiz_ids.dedup();

    let users_rows = sdb::audit_event_users(pool, &user_ids).await?;
    let tools_rows = sdb::audit_event_tools(pool, &tool_ids).await?;
    let quizzes_rows = sdb::audit_event_quizzes(pool, &quiz_ids).await?;

    // Determine account_membership_allows for non-student, non-final-grader users
    let chain = canvas_db::page_env_store::account_chain_settings(pool, meta.account_id).await?;
    let mut chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    if let Some(sa) = canvas_db::accounts::special(pool, "site_admin").await? {
        if !chain_ids.contains(&sa.id) {
            chain_ids.push(sa.id);
        }
    }

    let mut users_json = Vec::with_capacity(users_rows.len());
    for (uid, uname) in users_rows {
        let role = if uid == meta.user_id {
            "student"
        } else if meta.moderated_grading && meta.final_grader_id == Some(uid) {
            "final_grader"
        } else if canvas_db::assignments_store::user_has_account_membership(pool, uid, &chain_ids).await? {
            "admin"
        } else {
            "grader"
        };
        users_json.push(json!({
            "id": uid,
            "name": uname,
            "role": role,
        }));
    }
    let tools_json: Vec<Value> = tools_rows
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "role": "grader" }))
        .collect();
    let quizzes_json: Vec<Value> = quizzes_rows
        .into_iter()
        .map(|(id, title)| json!({ "id": id, "name": title, "role": "grader" }))
        .collect();

    let events_json: Vec<Value> = events
        .into_iter()
        .map(|e| {
            let mut m = Map::new();
            m.insert("id".into(), json!(e.id));
            m.insert("assignment_id".into(), json!(e.assignment_id));
            m.insert("user_id".into(), json!(e.user_id));
            m.insert("submission_id".into(), json!(e.submission_id));
            m.insert("canvadoc_id".into(), json!(e.canvadoc_id));
            m.insert("event_type".into(), json!(e.event_type));
            let payload_val: Value = serde_json::from_str(&e.payload).unwrap_or_else(|_| json!({}));
            m.insert("payload".into(), payload_val);
            m.insert("created_at".into(), json!(api::json::time(e.created_at.and_utc())));
            m.insert("updated_at".into(), json!(api::json::time(e.updated_at.and_utc())));
            m.insert("context_external_tool_id".into(), json!(e.context_external_tool_id));
            m.insert("quiz_id".into(), json!(e.quiz_id));
            Value::Object(m)
        })
        .collect();

    let mut body = Map::new();
    body.insert("audit_events".into(), Value::Array(events_json));
    body.insert("users".into(), Value::Array(users_json));
    body.insert("tools".into(), Value::Array(tools_json));
    body.insert("quizzes".into(), Value::Array(quizzes_json));
    Ok(call.json(Value::Object(body)))
}

// ---------------------------------------------------------------------------
// 2. `anonymous_submissions#update` and `anonymous_submissions#redo_submission`
// ---------------------------------------------------------------------------

pub(super) async fn anonymous_web_update(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = accepts_json(&req);
    let (anonymous_id, text) = split_text_format(anonymous_id);
    serve_web(app, req, true, move |call| async move {
        let uid = resolve_anon_user_id(&call, &course_id, &assignment_id, &anonymous_id, true).await?;
        let Some(uid) = uid else {
            return Ok(call.error(ApiError::NotFound));
        };
        super::updates::web_update_action_pub(
            call,
            course_id,
            assignment_id,
            uid.to_string(),
            lang,
            json,
            None,
            text,
        )
        .await
    })
    .await
}

pub(super) async fn anonymous_web_update_override(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = accepts_json(&req);
    let (anonymous_id, text) = split_text_format(anonymous_id);
    serve_web(app, req, true, move |call| async move {
        super::require_put_override(&call)?;
        let uid = resolve_anon_user_id(&call, &course_id, &assignment_id, &anonymous_id, true).await?;
        let Some(uid) = uid else {
            return Ok(call.error(ApiError::NotFound));
        };
        super::updates::web_update_action_pub(
            call,
            course_id,
            assignment_id,
            uid.to_string(),
            lang,
            json,
            None,
            text,
        )
        .await
    })
    .await
}

pub(super) async fn anonymous_web_redo(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    serve_web(app, req, true, move |call| async move {
        let uid = resolve_anon_user_id(&call, &course_id, &assignment_id, &anonymous_id, false).await?;
        let Some(uid) = uid else {
            return Ok(call.error(ApiError::NotFound));
        };
        super::files_and_comments::web_redo_submission_action_pub(
            call,
            course_id,
            assignment_id,
            uid.to_string(),
            lang,
        )
        .await
    })
    .await
}

pub(super) async fn anonymous_web_redo_override(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    serve_web(app, req, true, move |call| async move {
        super::require_put_override(&call)?;
        let uid = resolve_anon_user_id(&call, &course_id, &assignment_id, &anonymous_id, false).await?;
        let Some(uid) = uid else {
            return Ok(call.error(ApiError::NotFound));
        };
        super::files_and_comments::web_redo_submission_action_pub(
            call,
            course_id,
            assignment_id,
            uid.to_string(),
            lang,
        )
        .await
    })
    .await
}

async fn resolve_anon_user_id(
    call: &Call,
    raw_course: &str,
    raw_asg: &str,
    anonymous_id: &str,
    include_peer_review: bool,
) -> Result<Option<i64>, Fallback> {
    let ctx = match resolve_course_or_section(call, Some(raw_course), None).await? {
        Ok(c) => c,
        Err(_) => return Ok(None),
    };
    let asg_id = parse_local_id(raw_asg)?;
    let pool = call.ctx.app.db.default_pool();
    if sdb::find_active_assignment(pool, ctx.course.id, asg_id, include_peer_review)
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let sub = sdb::find_submission_by_anonymous_id(pool, asg_id, strip_json_suffix(anonymous_id)).await?;
    Ok(sub.map(|s| s.user_id))
}

fn split_text_format(raw: String) -> (String, bool) {
    match raw.strip_suffix(".text") {
        Some(id) => (id.to_string(), true),
        None => (raw, false),
    }
}

// ---------------------------------------------------------------------------
// 3. `/courses/{course_id}/submissions` and `/courses/{course_id}/submissions/{id}`
// ---------------------------------------------------------------------------

async fn missing_course_assignment(app: AppState, req: Request, course: String, required: bool) -> Response {
    serve_web(app, req, false, move |call| async move {
        let ctx = match resolve_course_or_section(&call, Some(&course), None).await? {
            Ok(ctx) => ctx,
            Err(res) => return Ok(res),
        };
        let at = page::error_pages::ErrorAt::new("Course", ctx.course.id, None);
        // index uses find(nil), show uses params.fetch.
        Err(if required { Fallback::parameter_missing_at(at) } else { Fallback::not_found_at(at) })
    }).await
}

pub(super) async fn course_submissions_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let Some(asg_id) = query_param(&req, "assignment_id") else {
        return missing_course_assignment(app, req, course_id, false).await;
    };
    let lang = accept_language(&req);
    let wants_json = accepts_json(&req);
    serve_web(app, req, false, move |call| {
        super::files_and_comments::web_submissions_index_action_pub(
            call, course_id, asg_id, lang, wants_json,
        )
    })
    .await
}

pub(super) async fn course_submissions_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = accepts_json(&req);
    serve_web(app, req, true, move |call| async move {
        // `find(nil)` / `api_find(scope, nil)` raise `RecordNotFound` like an unknown id
        let asg_id = call.params.get("assignment_id").unwrap_or_default().to_string();
        super::updates::web_create_action_pub(call, course_id, asg_id, wants_json, lang).await
    })
    .await
}

pub(super) async fn course_submissions_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let Some(asg_id) = query_param(&req, "assignment_id") else {
        return missing_course_assignment(app, req, course_id, true).await;
    };
    super::previews::preview_show(State(app), Path((course_id, asg_id, id)), req).await
}

pub(super) async fn course_submissions_update(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = accepts_json(&req);
    let (id, text) = split_text_format(id);
    serve_web(app, req, true, move |call| async move {
        // `find(nil)` / `api_find(scope, nil)` raise `RecordNotFound` like an unknown id
        let asg_id = call.params.get("assignment_id").unwrap_or_default().to_string();
        super::updates::web_update_action_pub(call, course_id, asg_id, id, lang, json, None, text)
            .await
    })
    .await
}

pub(super) async fn course_submissions_update_override(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = accepts_json(&req);
    let (id, text) = split_text_format(id);
    serve_web(app, req, true, move |call| async move {
        super::require_put_override(&call)?;
        // `find(nil)` / `api_find(scope, nil)` raise `RecordNotFound` like an unknown id
        let asg_id = call.params.get("assignment_id").unwrap_or_default().to_string();
        super::updates::web_update_action_pub(call, course_id, asg_id, id, lang, json, None, text)
            .await
    })
    .await
}

// ---------------------------------------------------------------------------
// 4. `/accounts/{account_id}/submissions` and `/accounts/{account_id}/submissions/{id}`
// ---------------------------------------------------------------------------

pub(super) async fn account_submissions_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    account_submissions_no_assignments(app, account_id, "index", req).await
}

pub(super) async fn account_submissions_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    account_submissions_no_assignments(app, account_id, "create", req).await
}

pub(super) async fn account_submissions_show(
    State(app): State<AppState>,
    Path((account_id, _id)): Path<(String, String)>,
    req: Request,
) -> Response {
    account_submission_member(app, req, account_id, false).await
}

pub(super) async fn account_submissions_update(
    State(app): State<AppState>,
    Path((account_id, _id)): Path<(String, String)>,
    req: Request,
) -> Response {
    account_submission_member(app, req, account_id, true).await
}

async fn account_submission_member(app: AppState, req: Request, account: String, update: bool) -> Response {
    if !update && query_param(&req, "assignment_id").is_some() {
        return account_submissions_no_assignments(app, account, "show", req).await;
    }
    serve_web(app, req, update, move |call| async move {
        let aid = api::find::account_id(&call.ctx, &account).await?.ok_or(Fallback::NOT_FOUND)?;
        canvas_db::accounts::layout(call.ctx.app.db.default_pool(), aid).await?.ok_or(Fallback::NOT_FOUND)?;
        let at = page::error_pages::ErrorAt::new("Account", aid, None);
        // update scopes AbstractAssignment to the account, which owns none.
        Err(if call.params.has("assignment_id") {
            Fallback::not_found_at(at)
        } else {
            Fallback::parameter_missing_at(at)
        })
    }).await
}

async fn account_submissions_no_assignments(
    app: AppState,
    raw_account: String,
    action: &'static str,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    page::serve(app, req, move |r| async move {
        let aid = page::account_id_param(&r, &raw_account).await?;
        let shell = Shell::load(&r).await?;
        let ctx = AccountShell::load(&r, &shell, aid, &["read"]).await?;
        let act = Action {
            controller: "submissions",
            action,
            path_params: &[("account_id", &raw_account)],
            format_json: false,
            context: Some(("Account", aid)),
        };
        let raised = Raised {
            class: "NoMethodError",
            message: "undefined method 'assignments' for an instance of Account",
        };
        let mut page = ctx.page(Page::default());
        page.crumbs.clear();
        page.crumb_ids.clear();
        page.tabs = None;
        server_error(&r, &shell, &facts, &act, &raised, page).await
    })
    .await
}
