//! `AiExperiencesController` (HTML pages + JSON API) and
//! `AiConversationsController` (`active_conversation`, `create`).

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use canvas_db::feature_flags::ContextRef;
use canvas_db::polls_ai::{self as db, AiExperienceRow, CourseRow};
use canvas_flags::{Env as FlagEnv, Target};
use serde_json::{Map, Value, json};

use super::{
    Env, Outcome, apply_cache_buster, eval_fallback, format_time, is_xhr,
    llm_base_url_configured, parse_id, wants_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Param};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
use crate::routes::discussions::pages::{CourseUnauthOpts, render_course_unauthorized};
use crate::routes::ported;

const MANAGE_RIGHTS: &[&str] = &[
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
];

const CONTEXT_FILE_MAX_SIZE_MB: i64 = 300;
const LLM_UNCONFIGURED_MSG: &str = "llm_conversation_base_url setting is not configured";

pub fn routes() -> Router<AppState> {
    Router::new()
        // Web routes (HTML + JSON)
        .route(
            "/courses/{course_id}/ai_experiences",
            ported(get(web_index).post(web_create)),
        )
        .route("/courses/{course_id}/ai_experiences/new", ported(get(html_new)))
        .route(
            "/courses/{course_id}/ai_experiences/{id}",
            ported(get(web_show).put(web_update).delete(web_destroy)),
        )
        .route(
            "/courses/{course_id}/ai_experiences/{id}/edit",
            ported(get(html_edit)),
        )
        // API routes (JSON)
        .route(
            "/api/v1/courses/{course_id}/ai_experiences",
            ported(get(api_index).post(api_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{id}",
            ported(get(api_show).put(api_update).delete(api_destroy)),
        )
        // AI Conversations
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{ai_experience_id}/conversations",
            ported(get(conv_active).post(conv_create)),
        )
}

// ---------------------------------------------------------------------------
// Axum entrypoints
// ---------------------------------------------------------------------------

fn web_json_error(call: &api::Call, err: ApiError, _xhr: bool) -> Response {
    let mut res = call.error(err);
    // Non-API routes omit WWW-Authenticate on 401 and don't run cache_buster when require_user halts
    if res.status() == StatusCode::UNAUTHORIZED {
        res.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
    }
    res
}

async fn web_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    if wants_json(&req) {
        let xhr = is_xhr(&req);
        api::serve(app, req, move |call| async move {
            let e = match Env::new(&call).await? {
                Ok(e) => e,
                Err(err) => return Ok(web_json_error(&call, err, xhr)),
            };
            let res = handle_json_index(&e, &course_id).await?;
            Ok(apply_cache_buster(res, xhr, false))
        })
        .await
    } else {
        let headers = req.headers().clone();
        page::serve(app, req, move |req| handle_html_index(req, course_id, headers)).await
    }
}

async fn web_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if wants_json(&req) {
        let xhr = is_xhr(&req);
        api::serve(app, req, move |call| async move {
            let e = match Env::new(&call).await? {
                Ok(e) => e,
                Err(err) => return Ok(web_json_error(&call, err, xhr)),
            };
            let res = handle_json_show(&e, &course_id, &id).await?;
            Ok(apply_cache_buster(res, xhr, false))
        })
        .await
    } else {
        let headers = req.headers().clone();
        page::serve(app, req, move |req| handle_html_show(req, course_id, id, headers)).await
    }
}

async fn html_new(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| handle_html_new(req, course_id, headers)).await
}

async fn html_edit(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| handle_html_edit(req, course_id, id, headers)).await
}

async fn web_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(web_json_error(&call, err, xhr)),
        };
        let res = handle_json_create(&e, &course_id).await?;
        Ok(apply_cache_buster(res, xhr, false))
    })
    .await
}

async fn web_update(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(web_json_error(&call, err, xhr)),
        };
        let res = handle_json_update(&e, &course_id, &id).await?;
        Ok(apply_cache_buster(res, xhr, false))
    })
    .await
}

async fn web_destroy(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(web_json_error(&call, err, xhr)),
        };
        let res = handle_json_destroy(&e, &course_id, &id).await?;
        Ok(apply_cache_buster(res, xhr, false))
    })
    .await
}

async fn api_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_json_index(&e, &course_id).await
    })
    .await
}

async fn api_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_json_show(&e, &course_id, &id).await
    })
    .await
}

async fn api_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_json_create(&e, &course_id).await
    })
    .await
}

async fn api_update(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_json_update(&e, &course_id, &id).await
    })
    .await
}

async fn api_destroy(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_json_destroy(&e, &course_id, &id).await
    })
    .await
}

async fn conv_active(
    State(app): State<AppState>,
    Path((course_id, exp_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_active(&e, &course_id, &exp_id).await
    })
    .await
}

async fn conv_create(
    State(app): State<AppState>,
    Path((course_id, exp_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_create(&e, &course_id, &exp_id).await
    })
    .await
}

// ---------------------------------------------------------------------------
// Shared context + permission + serialization helpers
// ---------------------------------------------------------------------------

struct CourseCtx {
    course: CourseRow,
    can_manage: bool,
    read_as_member: bool,
    context_file_upload: bool,
}

fn json_404(e: &Env<'_>) -> Response {
    e.call.error(ApiError::Json(
        StatusCode::NOT_FOUND,
        json!({ "error": "Resource Not Found" }),
    ))
}

async fn load_course_ctx(
    e: &Env<'_>,
    course_id_raw: &str,
) -> Result<Result<CourseCtx, Response>, Fallback> {
    let course_id = parse_id(course_id_raw)?;
    let Some(course) = db::find_course(e.pool, course_id).await? else {
        return Ok(Err(e.call.error(ApiError::NotFound)));
    };
    if course.workflow_state == "deleted" {
        crate::api::find::deleted_course(&e.call.ctx)?;
        return Ok(Err(e.call.error(ApiError::NotFound)));
    }
    if !e.course_feature_enabled(course.id, "ai_experiences").await? {
        return Ok(Err(json_404(e)));
    }
    let rights = e
        .course_grants(
            course.id,
            &[
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
                "read_as_member",
            ],
        )
        .await?;
    let can_manage = rights[0] || rights[1] || rights[2];
    let read_as_member = rights[3];
    let context_file_upload = e
        .course_feature_enabled(course.id, "ai_experiences_context_file_upload")
        .await?;
    Ok(Ok(CourseCtx {
        course,
        can_manage,
        read_as_member,
        context_file_upload,
    }))
}

async fn load_experience_for_course(
    e: &Env<'_>,
    course_id: i64,
    id_raw: &str,
) -> Result<Result<AiExperienceRow, Response>, Fallback> {
    let id = match id_raw.parse::<i64>() {
        Ok(n) => n,
        Err(_) => return Ok(Err(json_404(e))),
    };
    let Some(exp) = db::find_ai_experience(e.pool, id).await? else {
        return Ok(Err(json_404(e)));
    };
    if exp.course_id != course_id || exp.workflow_state == "deleted" {
        return Ok(Err(json_404(e)));
    }
    Ok(Ok(exp))
}

async fn indexing_allows_publish_changes(
    e: &Env<'_>,
    exp: &AiExperienceRow,
    context_file_upload: bool,
) -> Result<bool, Fallback> {
    if !context_file_upload {
        return Ok(true);
    }
    if !db::has_context_files(e.pool, exp.id).await? {
        return Ok(true);
    }
    Ok(exp.context_index_status == "completed")
}

async fn serialize_ai_experience(
    e: &Env<'_>,
    exp: &AiExperienceRow,
    context_file_upload: bool,
    can_manage_opt: Option<bool>,
    submission_status: Option<&str>,
) -> Result<Value, Fallback> {
    if context_file_upload && db::has_context_files(e.pool, exp.id).await? {
        return Err(Fallback("ai_experience context_files attachment urls"));
    }
    let show_teacher_fields = can_manage_opt == Some(true);
    let mut m = Map::new();
    // Exact key order of Api::V1::AiExperience::API_JSON_OPTS
    m.insert("id".into(), json!(exp.id));
    m.insert("title".into(), json!(exp.title));
    m.insert("description".into(), json!(exp.description));
    if show_teacher_fields {
        m.insert("facts".into(), json!(exp.facts));
    }
    m.insert("learning_objective".into(), json!(exp.learning_objective));
    if show_teacher_fields {
        m.insert("pedagogical_guidance".into(), json!(exp.pedagogical_guidance));
    }
    m.insert("workflow_state".into(), json!(exp.workflow_state));
    m.insert("course_id".into(), json!(exp.course_id));
    m.insert("context_index_status".into(), json!(exp.context_index_status));
    m.insert("created_at".into(), json!(format_time(exp.created_at)));
    m.insert("updated_at".into(), json!(format_time(exp.updated_at)));

    if let Some(cm) = can_manage_opt {
        m.insert("can_manage".into(), json!(cm));
    }
    if let Some(status) = submission_status {
        m.insert("submission_status".into(), json!(status));
    }
    if show_teacher_fields {
        let indexing_ok = indexing_allows_publish_changes(e, exp, context_file_upload).await?;
        let has_convs = db::has_student_conversations(e.pool, exp.id, exp.course_id).await?;
        m.insert("can_unpublish".into(), json!(!has_convs && indexing_ok));
        m.insert("context_ready".into(), json!(indexing_ok));
    }
    if context_file_upload {
        m.insert("context_files".into(), Value::Array(vec![]));
    }
    Ok(Value::Object(m))
}

// ---------------------------------------------------------------------------
// JSON API handlers
// ---------------------------------------------------------------------------

async fn handle_json_index(e: &Env<'_>, course_id_raw: &str) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !(ctx.can_manage || ctx.read_as_member) {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let ws_filter = e
        .call
        .params
        .get("workflow_state")
        .filter(|s| !s.trim().is_empty());
    let experiences =
        db::list_ai_experiences(e.pool, ctx.course.id, !ctx.can_manage, ws_filter).await?;

    if ctx.context_file_upload
        && experiences
            .iter()
            .any(|exp| exp.llm_conversation_context_id.is_some() && exp.context_index_status == "in_progress")
    {
        return Err(Fallback("sync_in_progress_index_statuses"));
    }

    let mut out = Vec::with_capacity(experiences.len());
    for exp in &experiences {
        let submission_status = if ctx.can_manage {
            None
        } else {
            let conv = db::latest_ai_conversation_for_user(e.pool, exp.id, e.user_id).await?;
            Some(match conv {
                None => "not_started",
                Some(c) if c.workflow_state == "completed" => "submitted",
                Some(_) => "in_progress",
            })
        };
        out.push(
            serialize_ai_experience(
                e,
                exp,
                ctx.context_file_upload,
                Some(ctx.can_manage),
                submission_status,
            )
            .await?,
        );
    }
    Ok(e.call.json(json!({
        "experiences": out,
        "can_manage": ctx.can_manage,
    })))
}

async fn handle_json_show(e: &Env<'_>, course_id_raw: &str, id_raw: &str) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !(ctx.can_manage || ctx.read_as_member) {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let exp = match load_experience_for_course(e, ctx.course.id, id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    // AiExperience :read policy
    let can_read = ctx.can_manage || (exp.workflow_state == "published" && ctx.read_as_member);
    if !can_read {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    if ctx.context_file_upload && exp.llm_conversation_context_id.is_some() {
        return Err(Fallback("sync_index_status"));
    }
    let body = serialize_ai_experience(
        e,
        &exp,
        ctx.context_file_upload,
        Some(ctx.can_manage),
        None,
    )
    .await?;
    Ok(e.call.json(body))
}

async fn handle_json_create(e: &Env<'_>, course_id_raw: &str) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !ctx.can_manage {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let Some(exp_param) = e.call.params.value("ai_experience") else {
        return Err(Fallback("missing ai_experience param"));
    };
    if !matches!(exp_param, Param::Hash(_)) {
        return Err(Fallback("non-hash ai_experience param"));
    }
    if ctx.context_file_upload {
        match exp_param.get("context_file_ids") {
            None | Some(Param::Null) => {}
            Some(Param::List(v)) if v.is_empty() => {}
            Some(_) => return Err(Fallback("ai_experience context_file_ids")),
        }
    }
    if llm_base_url_configured(e.pool).await? {
        return Err(Fallback("llm_conversation_base_url configured"));
    }

    let title = exp_param
        .get("title")
        .and_then(Param::text)
        .unwrap_or("")
        .to_string();
    let description = exp_param
        .get("description")
        .and_then(Param::text)
        .map(str::to_string);
    let facts = exp_param
        .get("facts")
        .and_then(Param::text)
        .map(str::to_string);
    let learning_objective = exp_param
        .get("learning_objective")
        .and_then(Param::text)
        .unwrap_or("")
        .to_string();
    let pedagogical_guidance = exp_param
        .get("pedagogical_guidance")
        .and_then(Param::text)
        .unwrap_or("")
        .to_string();
    let workflow_state = match exp_param.get("workflow_state") {
        None => "unpublished".to_string(),
        Some(Param::Null) => String::new(),
        Some(p) => p.text().unwrap_or("").to_string(),
    };

    if let Some(errs) = validate_ai_experience(
        &title,
        &learning_objective,
        &pedagogical_guidance,
        &workflow_state,
    ) {
        return Ok(e.call.error(ApiError::Json(StatusCode::BAD_REQUEST, errs)));
    }

    let created = db::create_ai_experience(
        e.pool,
        ctx.course.root_account_id,
        ctx.course.account_id,
        ctx.course.id,
        &title,
        description.as_deref(),
        facts.as_deref(),
        &learning_objective,
        &pedagogical_guidance,
        &workflow_state,
        e.call.ctx.clock.now_naive(),
    )
    .await?;

    let body =
        serialize_ai_experience(e, &created, ctx.context_file_upload, None, None).await.map_err(crate::api::Fallback::after_write)?;
    Ok(e.call.enc.render(StatusCode::CREATED, body))
}

async fn handle_json_update(e: &Env<'_>, course_id_raw: &str, id_raw: &str) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !ctx.can_manage {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let exp = match load_experience_for_course(e, ctx.course.id, id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    let Some(exp_param) = e.call.params.value("ai_experience") else {
        return Err(Fallback("missing ai_experience param"));
    };
    if !matches!(exp_param, Param::Hash(_)) {
        return Err(Fallback("non-hash ai_experience param"));
    }
    if ctx.context_file_upload {
        let non_empty_incoming = match exp_param.get("context_file_ids") {
            None | Some(Param::Null) => false,
            Some(Param::List(v)) if v.is_empty() => false,
            Some(_) => true,
        };
        if non_empty_incoming
            || (exp_param.get("context_file_ids").is_some()
                && db::has_context_files(e.pool, exp.id).await?)
        {
            return Err(Fallback("ai_experience context_file_ids"));
        }
    }
    if exp.llm_conversation_context_id.is_some() && llm_base_url_configured(e.pool).await? {
        return Err(Fallback("llm_conversation_base_url configured"));
    }

    let title = match exp_param.get("title") {
        None => exp.title.clone(),
        Some(Param::Null) => String::new(),
        Some(p) => p.text().unwrap_or("").to_string(),
    };
    let description = match exp_param.get("description") {
        None => exp.description.clone(),
        Some(Param::Null) => None,
        Some(p) => Some(p.text().unwrap_or("").to_string()),
    };
    let facts = match exp_param.get("facts") {
        None => exp.facts.clone(),
        Some(Param::Null) => None,
        Some(p) => Some(p.text().unwrap_or("").to_string()),
    };
    let learning_objective = match exp_param.get("learning_objective") {
        None => exp.learning_objective.clone(),
        Some(Param::Null) => String::new(),
        Some(p) => p.text().unwrap_or("").to_string(),
    };
    let pedagogical_guidance = match exp_param.get("pedagogical_guidance") {
        None => exp.pedagogical_guidance.clone(),
        Some(Param::Null) => String::new(),
        Some(p) => p.text().unwrap_or("").to_string(),
    };
    let workflow_state = match exp_param.get("workflow_state") {
        None => exp.workflow_state.clone(),
        Some(Param::Null) => String::new(),
        Some(p) => p.text().unwrap_or("").to_string(),
    };

    let mut errors = validate_ai_experience_map(
        &title,
        &learning_objective,
        &pedagogical_guidance,
        &workflow_state,
    );
    if exp.workflow_state != workflow_state {
        let indexing_ok = indexing_allows_publish_changes(e, &exp, ctx.context_file_upload).await?;
        if workflow_state == "unpublished" {
            let has_convs = db::has_student_conversations(e.pool, exp.id, exp.course_id).await?;
            if !indexing_ok {
                let msg = "Cannot unpublish while source files are still processing";
                push_error(&mut errors, "workflow_state", msg, msg);
            } else if has_convs {
                let msg = "Cannot unpublish if students have started conversations";
                push_error(&mut errors, "workflow_state", msg, msg);
            }
        } else if workflow_state == "published" && !indexing_ok {
            let msg = "Cannot publish while source files are still processing";
            push_error(&mut errors, "workflow_state", msg, msg);
        }
    }
    if !errors.is_empty() {
        return Ok(e.call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(errors) }),
        )));
    }

    let updated = db::update_ai_experience(
        e.pool,
        exp.id,
        &title,
        description.as_deref(),
        facts.as_deref(),
        &learning_objective,
        &pedagogical_guidance,
        &workflow_state,
        e.call.ctx.clock.now_naive(),
    )
    .await?;

    let body =
        serialize_ai_experience(e, &updated, ctx.context_file_upload, None, None).await.map_err(crate::api::Fallback::after_write)?;
    Ok(e.call.json(body))
}

async fn handle_json_destroy(e: &Env<'_>, course_id_raw: &str, id_raw: &str) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !ctx.can_manage {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let exp = match load_experience_for_course(e, ctx.course.id, id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    let deleted = db::soft_delete_ai_experience(e.pool, exp.id)
        .await?
        .unwrap_or(exp);
    let body =
        serialize_ai_experience(e, &deleted, ctx.context_file_upload, None, None).await.map_err(crate::api::Fallback::after_write)?;
    Ok(e.call.json(body))
}

fn push_error(map: &mut Map<String, Value>, field: &str, msg: &str, err_type: &str) {
    let entry = map
        .entry(field.to_string())
        .or_insert_with(|| Value::Array(vec![]));
    if let Value::Array(arr) = entry {
        arr.push(json!({
            "attribute": field,
            "message": msg,
            "type": err_type,
        }));
    }
}

fn validate_ai_experience_map(
    title: &str,
    learning_objective: &str,
    pedagogical_guidance: &str,
    workflow_state: &str,
) -> Map<String, Value> {
    let mut errors = Map::new();
    if title.trim().is_empty() {
        push_error(&mut errors, "title", "can't be blank", "blank");
    }
    if title.chars().count() > 255 {
        push_error(
            &mut errors,
            "title",
            "is too long (maximum is 255 characters)",
            "too_long",
        );
    }
    if learning_objective.trim().is_empty() {
        push_error(&mut errors, "learning_objective", "can't be blank", "blank");
    }
    if pedagogical_guidance.trim().is_empty() {
        push_error(&mut errors, "pedagogical_guidance", "can't be blank", "blank");
    }
    if workflow_state.trim().is_empty() {
        push_error(&mut errors, "workflow_state", "can't be blank", "blank");
    }
    if !matches!(workflow_state, "unpublished" | "published" | "deleted") {
        push_error(
            &mut errors,
            "workflow_state",
            "is not included in the list",
            "inclusion",
        );
    }
    errors
}

fn validate_ai_experience(
    title: &str,
    learning_objective: &str,
    pedagogical_guidance: &str,
    workflow_state: &str,
) -> Option<Value> {
    let errors = validate_ai_experience_map(
        title,
        learning_objective,
        pedagogical_guidance,
        workflow_state,
    );
    (!errors.is_empty()).then_some(json!({ "errors": Value::Object(errors) }))
}

// ---------------------------------------------------------------------------
// AI Conversations handlers
// ---------------------------------------------------------------------------

async fn handle_conv_active(e: &Env<'_>, course_id_raw: &str, exp_id_raw: &str) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !(ctx.can_manage || ctx.read_as_member) {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let exp = match load_experience_for_course(e, ctx.course.id, exp_id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    let existing = db::active_ai_conversation_for_user(e.pool, exp.id, e.user_id).await?;
    match existing {
        None => Ok(e.call.json(json!({}))),
        Some(_) => {
            if llm_base_url_configured(e.pool).await? {
                return Err(Fallback("llm_conversation_base_url configured"));
            }
            Ok(e.call.error(ApiError::Json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": LLM_UNCONFIGURED_MSG }),
            )))
        }
    }
}

async fn handle_conv_create(e: &Env<'_>, course_id_raw: &str, exp_id_raw: &str) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !(ctx.can_manage || ctx.read_as_member) {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let exp = match load_experience_for_course(e, ctx.course.id, exp_id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    if llm_base_url_configured(e.pool).await? {
        return Err(Fallback("llm_conversation_base_url configured"));
    }
    if let Some(existing) = db::active_ai_conversation_for_user(e.pool, exp.id, e.user_id).await? {
        db::complete_ai_conversation(e.pool, existing.id).await?;
    }
    Ok(e.call.error(ApiError::Json(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({ "error": LLM_UNCONFIGURED_MSG }),
    )))
}

// ---------------------------------------------------------------------------
// HTML Page handlers (built on CourseShell)
// ---------------------------------------------------------------------------

async fn page_course_flag(
    req: &Req,
    shell: &Shell,
    course_id: i64,
    flag: &str,
) -> Result<bool, Fallback> {
    let env = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(target) = Target::load(&env, ContextRef::Course(course_id))
        .await
        .map_err(eval_fallback)?
    else {
        return Ok(false);
    };
    env.feature_enabled(&target, flag)
        .await
        .map_err(eval_fallback)
}

async fn load_html_course(
    req: &Req,
    course_id_raw: &str,
) -> Result<Html, Fallback> {
    let course_id = parse_id(course_id_raw)?;
    let shell = Shell::load(req).await?;
    let extra = [
        "manage_assignments_add",
        "manage_assignments_edit",
        "manage_assignments_delete",
        "read_as_member",
    ];
    let ctx = CourseShell::load(req, &shell, course_id, &extra).await?;
    let enabled = page_course_flag(req, &shell, course_id, "ai_experiences").await?;
    let can_manage = MANAGE_RIGHTS.iter().any(|r| ctx.can(r));
    let read_as_member = ctx.can("read_as_member");
    Ok(Html { shell, ctx, enabled, can_manage, read_as_member })
}

struct Html {
    shell: Shell,
    ctx: CourseShell,
    enabled: bool,
    can_manage: bool,
    read_as_member: bool,
}

/// The before_actions in order: `check_ai_experiences_feature_flag` renders the
/// 404, then `require_access_right` or `require_manage_rights` the 401.
async fn html_gate(req: &mut Req, raw: &str, headers: &HeaderMap, manage_only: bool) -> Result<Result<Html, Response>, Fallback> {
    req.ctx.localized = true;
    let h = load_html_course(req, raw).await?;
    if !h.enabled {
        return Ok(Err(render_404_page(req, &h.shell, h.ctx, headers).await?));
    }
    if !(h.can_manage || (!manage_only && h.read_as_member)) {
        if h.shell.locale != "en" {
            return Err(Fallback("ai_experiences unauthorized in a locale"));
        }
        let opts = CourseUnauthOpts { halted_before_action: true, ..CourseUnauthOpts { js_env_from_view: true, ..Default::default() } };
        return Ok(Err(render_course_unauthorized(req, &h.shell, h.ctx, headers, opts).await?));
    }
    Ok(Ok(h))
}

/// `AiExperiencesController#render_404`: `shared/errors/404_message` in the course layout.
async fn render_404_page(req: &mut Req, shell: &Shell, ctx: CourseShell, headers: &HeaderMap) -> Outcome {
    // `send_broken_content!` reads the referer
    if headers.contains_key(axum::http::header::REFERER) {
        return Err(Fallback("ai_experiences 404 referer send_broken_content"));
    }
    let l = shell.locale.as_str();
    let heading = crate::redirect::html_escape(&crate::i18n::t(
        l,
        "shared.errors.404_message.headings.page",
        "Page Not Found",
        &[],
    ));
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[])),
        js_bundles: vec!["not_found_index"],
        css_bundles: vec!["not_found_index"],
        content: format!(
            "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{heading}</h1>\n</div>\n</div>"
        ),
        ..Page::default()
    });
    let mut res = page::render(req, shell, page).await?;
    *res.status_mut() = axum::http::StatusCode::NOT_FOUND;
    // a before_action halted the request
    let h = res.headers_mut();
    h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    h.remove(axum::http::header::PRAGMA);
    Ok(res)
}

async fn handle_html_index(mut req: Req, course_id_raw: String, headers: HeaderMap) -> Outcome {
    let Html { shell, ctx, can_manage, read_as_member, .. } = match html_gate(&mut req, &course_id_raw, &headers, false).await? {
        Ok(h) => h,
        Err(res) => return Ok(res),
    };
    let course_id = ctx.course.id;
    let context_file_upload =
        page_course_flag(&req, &shell, course_id, "ai_experiences_context_file_upload").await?;
    if context_file_upload {
        let pool = req.ctx.app.db.default_pool();
        let exps = db::list_ai_experiences(pool, course_id, !can_manage, None).await?;
        if exps.iter().any(|e| {
            e.llm_conversation_context_id.is_some() && e.context_index_status == "in_progress"
        }) {
            return Err(Fallback("sync_in_progress_index_statuses"));
        }
    }
    let l = shell.locale.as_str();
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(course_id));
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "page_title.ai_experiences", "AI Experiences", &[])),
        js_bundles: vec!["ai_experiences_index"],
        env,
        body_classes: vec!["with_item_groups"],
        keyboard_navigation: Some("true".into()),
        crumbs: vec![Crumb::text(crate::i18n::t(l, "crumbs.ai_experiences", "AI Experiences", &[]))],
        active_tab: Some("ai_experiences".into()),
        content: "\n\n<div id=\"ai-experiences-index\"></div>".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

async fn handle_html_show(mut req: Req, course_id_raw: String, id_raw: String, headers: HeaderMap) -> Outcome {
    let Html { shell, ctx, can_manage, read_as_member, .. } = match html_gate(&mut req, &course_id_raw, &headers, false).await? {
        Ok(h) => h,
        Err(res) => return Ok(res),
    };
    let course_id = ctx.course.id;
    // `load_experience`: `find_by(id:)`, else `render_404`
    let Some(exp_id) = crate::api::find::where_id(&id_raw) else {
        return render_404_page(&mut req, &shell, ctx, &headers).await;
    };
    let pool = req.ctx.app.db.default_pool();
    let Some(exp) = db::find_ai_experience(pool, exp_id).await?.filter(|e| e.course_id == course_id && e.workflow_state != "deleted") else {
        return render_404_page(&mut req, &shell, ctx, &headers).await;
    };
    if !(can_manage || (exp.workflow_state == "published" && read_as_member)) {
        return Err(Fallback("ai_experiences unauthorized html"));
    }
    let context_file_upload =
        page_course_flag(&req, &shell, course_id, "ai_experiences_context_file_upload").await?;
    let l = shell.locale.as_str();
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("AI_EXPERIENCE_ID".into(), json!(exp.id));
    let page = ctx.page(Page {
        title: Some(exp.title.clone()),
        js_bundles: vec!["ai_experiences_show"],
        env,
        extra_features: vec![(
            "ai_experiences_context_file_upload",
            json!(context_file_upload),
        )],
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.ai_experiences", "AI Experiences", &[]),
                format!("/courses/{course_id}/ai_experiences"),
            ),
            Crumb::text(exp.title),
        ],
        active_tab: Some("ai_experiences".into()),
        content: r#"<div id="ai_experiences_show"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

async fn handle_html_new(mut req: Req, course_id_raw: String, headers: HeaderMap) -> Outcome {
    let Html { shell, ctx, .. } = match html_gate(&mut req, &course_id_raw, &headers, true).await? {
        Ok(h) => h,
        Err(res) => return Ok(res),
    };
    let course_id = ctx.course.id;
    let context_file_upload =
        page_course_flag(&req, &shell, course_id, "ai_experiences_context_file_upload").await?;
    let l = shell.locale.as_str();
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("CONTEXT_FILE_MAX_SIZE_MB".into(), json!(CONTEXT_FILE_MAX_SIZE_MB));
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "page_title.new_ai_experience", "New AI Experience", &[])),
        js_bundles: vec!["ai_experiences_edit"],
        env,
        extra_features: vec![(
            "ai_experiences_context_file_upload",
            json!(context_file_upload),
        )],
        body_classes: vec!["with_item_groups"],
        keyboard_navigation: Some("true".into()),
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.ai_experiences", "AI Experiences", &[]),
                format!("/courses/{course_id}/ai_experiences"),
            ),
            Crumb::text(crate::i18n::t(l, "crumbs.new_ai_experience", "New AI Experience", &[])),
        ],
        active_tab: Some("ai_experiences".into()),
        content: "\n\n<div id=\"ai-experience-edit\"></div>".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

async fn handle_html_edit(mut req: Req, course_id_raw: String, id_raw: String, headers: HeaderMap) -> Outcome {
    let Html { shell, ctx, .. } = match html_gate(&mut req, &course_id_raw, &headers, true).await? {
        Ok(h) => h,
        Err(res) => return Ok(res),
    };
    let course_id = ctx.course.id;
    // `load_experience`: `find_by(id:)`, else `render_404`
    let Some(exp_id) = crate::api::find::where_id(&id_raw) else {
        return render_404_page(&mut req, &shell, ctx, &headers).await;
    };
    let pool = req.ctx.app.db.default_pool();
    let Some(exp) = db::find_ai_experience(pool, exp_id).await?.filter(|e| e.course_id == course_id && e.workflow_state != "deleted") else {
        return render_404_page(&mut req, &shell, ctx, &headers).await;
    };
    let context_file_upload =
        page_course_flag(&req, &shell, course_id, "ai_experiences_context_file_upload").await?;
    let l = shell.locale.as_str();
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("AI_EXPERIENCE_ID".into(), json!(id_raw));
    env.insert("CONTEXT_FILE_MAX_SIZE_MB".into(), json!(CONTEXT_FILE_MAX_SIZE_MB));
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(
            l,
            "page_title.edit_ai_experience",
            "Edit %{title}",
            &[("title", &exp.title)],
        )),
        js_bundles: vec!["ai_experiences_edit"],
        env,
        extra_features: vec![(
            "ai_experiences_context_file_upload",
            json!(context_file_upload),
        )],
        body_classes: vec!["with_item_groups"],
        keyboard_navigation: Some("true".into()),
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.ai_experiences", "AI Experiences", &[]),
                format!("/courses/{course_id}/ai_experiences"),
            ),
            Crumb::text(exp.title),
        ],
        active_tab: Some("ai_experiences".into()),
        content: "\n\n<div id=\"ai-experience-edit\"></div>".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
