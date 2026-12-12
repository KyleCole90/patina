//! `AiExperiencesController` (HTML pages + JSON API) and
//! `AiConversationsController` (`active_conversation`, `create`).

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{delete, get, post};
use canvas_db::feature_flags::ContextRef;
use canvas_db::polls_ai::{self as db, AiExperienceRow, CourseRow};
use canvas_flags::{Env as FlagEnv, Target};
use serde_json::{Map, Value, json};

use super::{
    Env, Outcome, apply_cache_buster, eval_fallback, format_time, is_xhr,
    wants_json,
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
use super::conversation::{Client, sync_context, sync_status};

fn conversation_error(e: &Env<'_>, message: String) -> Response {
    e.call.error(ApiError::Json(StatusCode::SERVICE_UNAVAILABLE, json!({"error":message})))
}

fn messages_json(id: Option<i64>, messages: &Value) -> Value {
    json!({"id":id, "messages": messages["messages"], "progress": messages["progress"]})
}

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
            ported(get(web_show).put(web_update).patch(web_update).delete(web_destroy)),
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
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{id}/edit",
            ported(get(api_edit)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{id}/ai_conversations",
            ported(get(api_ai_conversations_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{id}/ai_conversations/{conversation_id}",
            ported(get(api_ai_conversation_show)),
        )
        // AI Conversations
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{ai_experience_id}/conversations",
            ported(get(conv_active).post(conv_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{ai_experience_id}/conversations/{id}",
            ported(get(conv_show).delete(conv_destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{ai_experience_id}/conversations/{id}/evaluation",
            ported(get(conv_evaluation)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{ai_experience_id}/conversations/{id}/messages",
            ported(post(conv_post_message)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{ai_experience_id}/conversations/{id}/messages/{message_id}/feedback",
            ported(post(conv_create_feedback)),
        )
        .route(
            "/api/v1/courses/{course_id}/ai_experiences/{ai_experience_id}/conversations/{id}/messages/{message_id}/feedback/{feedback_id}",
            ported(delete(conv_delete_feedback)),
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
        // write-safety-reset: only the JSON branch above polls document status.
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
        // write-safety-reset: only the JSON branch above polls document status.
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
    let req_headers = req.headers().clone();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(web_json_error(&call, err, xhr)),
        };
        let mut res = apply_cache_buster(handle_json_update(&e, &course_id, &id).await?, xhr, false);
        crate::routes::misc::ensure_web_session_cookie(&call.ctx, &req_headers, rc.as_ref(), &mut res).await;
        Ok(res)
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

async fn api_edit(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        let ctx = match load_course_ctx(&e, &course_id).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        if !ctx.can_manage {
            return Ok(call.error(ApiError::Unauthorized));
        }
        if let Err(res) = load_experience_for_course(&e, ctx.course.id, &id).await? {
            return Ok(res);
        }
        // `js_env(...)` returns `nil` on `/api/` requests, so `js_env[:FEATURES] ||= {}` raises.
        Err(Fallback::raised("NoMethodError", "undefined method '[]=' for nil".into()))
    })
    .await
}

async fn api_ai_conversations_index(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_ai_conversations_index(&e, &course_id, &id).await
    })
    .await
}

async fn api_ai_conversation_show(
    State(app): State<AppState>,
    Path((course_id, id, conv_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_ai_conversation_show(&e, &course_id, &id, &conv_id).await
    })
    .await
}

async fn conv_show(
    State(app): State<AppState>,
    Path((course_id, exp_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_show_or_eval(&e, &course_id, &exp_id, &id, false).await
    })
    .await
}

async fn conv_destroy(
    State(app): State<AppState>,
    Path((course_id, exp_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_destroy(&e, &course_id, &exp_id, &id).await
    })
    .await
}

async fn conv_evaluation(
    State(app): State<AppState>,
    Path((course_id, exp_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_show_or_eval(&e, &course_id, &exp_id, &id, true).await
    })
    .await
}

async fn conv_post_message(
    State(app): State<AppState>,
    Path((course_id, exp_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_post_message(&e, &course_id, &exp_id, &id).await
    })
    .await
}

async fn conv_create_feedback(
    State(app): State<AppState>,
    Path((course_id, exp_id, id, msg_id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_llm_action(&e, &course_id, &exp_id, &id, &msg_id, None).await
    })
    .await
}

async fn conv_delete_feedback(
    State(app): State<AppState>,
    Path((course_id, exp_id, id, msg_id, fb_id)): Path<(String, String, String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_conv_llm_action(&e, &course_id, &exp_id, &id, &msg_id, Some(&fb_id)).await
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
    // `require_context`: `api_find(Course, params[:course_id])`
    let Some(course_id) = crate::api::find::course_id(e.call, course_id_raw).await? else {
        return Ok(Err(e.call.error(ApiError::NotFound)));
    };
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

fn context_changes(incoming: Option<&Param>, current: &[i64]) -> Option<Vec<i64>> {
    let Some(Param::List(values)) = incoming else { return None };
    if values.iter().any(|v| matches!(v, Param::List(_) | Param::Hash(_))) {
        return None;
    }
    let ids: Vec<_> = values.iter().map(|v| crate::api::paginate::ruby_to_i(&v.ruby_to_s())).collect();
    (ids != current).then_some(ids)
}

/// Validate new associations and resolve file URLs before the experience
/// is written. Rails treats a missing array differently from an empty one.
async fn context_files(
    e: &Env<'_>, enabled: bool, experience: Option<i64>, incoming: Option<&Param>,
) -> Result<(Option<Vec<i64>>, Vec<Value>), Fallback> {
    if !enabled { return Ok((None, Vec::new())); }
    let current = match experience {
        Some(id) => db::context_attachment_ids(e.pool, id).await?,
        None => Vec::new(),
    };
    let changes = context_changes(incoming, &current);
    let ids = changes.as_ref().unwrap_or(&current);
    let files = canvas_db::files_store::attachments_by_ids(e.pool, ids).await?;
    let mut out = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        let file = files.iter().find(|a| a.id == id);
        if !current.contains(&id) {
            let invalid = if file.is_none() {
                Some("Attachment can't be blank")
            } else if ids[..index].contains(&id) {
                Some("Attachment has already been taken")
            } else if file.and_then(|f| f.size).is_some_and(|size| size > 314_572_800) {
                Some("Attachment file size must be less than 300 MB")
            } else { None };
            if let Some(message) = invalid {
                return Err(Fallback::raised("ActiveRecord::RecordInvalid", format!("Validation failed: {message}")));
            }
        }
        if let Some(file) = file.filter(|f| f.file_state.as_deref().is_some_and(|s| s != "deleted")) {
            let url = crate::routes::files::attachment_public_url(e.call, file).await?;
            out.push(json!({
                "id": file.id.to_string(), "display_name": file.display_name, "size": file.size,
                "content_type": file.content_type, "url": url,
            }));
        }
    }
    Ok((changes, out))
}

async fn serialize_ai_experience(
    e: &Env<'_>,
    exp: &AiExperienceRow,
    context_file_upload: bool,
    can_manage_opt: Option<bool>,
    submission_status: Option<&str>,
    prepared_files: Option<Vec<Value>>,
) -> Result<Value, Fallback> {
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
        let files = match prepared_files {
            Some(files) => files,
            None => context_files(e, true, Some(exp.id), None).await?.1,
        };
        m.insert("context_files".into(), Value::Array(files));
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
    let mut experiences =
        db::list_ai_experiences(e.pool, ctx.course.id, !ctx.can_manage, ws_filter).await?;

    let mut prepared = Vec::with_capacity(experiences.len());
    for exp in &experiences {
        prepared.push(context_files(e, ctx.context_file_upload, Some(exp.id), None).await?.1);
    }
    if ctx.context_file_upload {
        sync_status(&e.call.ctx, ctx.course.account_id, &mut experiences, true).await?;
    }
    let mut out = Vec::with_capacity(experiences.len());
    for (exp, files) in experiences.iter().zip(prepared) {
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
                Some(files),
            )
            .await.map_err(Fallback::after_write)?,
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
    let mut exp = match load_experience_for_course(e, ctx.course.id, id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    // AiExperience :read policy
    let can_read = ctx.can_manage || (exp.workflow_state == "published" && ctx.read_as_member);
    if !can_read {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let (_, files) = context_files(e, ctx.context_file_upload, Some(exp.id), None).await?;
    let failed = if ctx.context_file_upload {
        sync_status(&e.call.ctx, ctx.course.account_id, std::slice::from_mut(&mut exp), false).await?
    } else { Vec::new() };
    let mut body = serialize_ai_experience(
        e,
        &exp,
        ctx.context_file_upload,
        Some(ctx.can_manage),
        None,
        Some(files),
    )
    .await.map_err(Fallback::after_write)?;
    if ctx.can_manage && !failed.is_empty() {
        body["failed_context_file_names"] = json!(failed);
    }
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
    let Some(exp_param) = e.call.params.value("ai_experience").filter(|p| matches!(p, Param::Hash(_))) else {
        return Ok(e.call.error(ApiError::param_missing("ai_experience")));
    };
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

    let (changes, files) = context_files(e, ctx.context_file_upload, None, exp_param.get("context_file_ids")).await?;
    let sync = sync_context(&e.call.ctx, &ctx.course, None, ctx.context_file_upload,
        changes.as_deref(), &files, &pedagogical_guidance, facts.as_deref(), &learning_objective).await?;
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
        changes.as_deref(),
        sync,
        e.call.ctx.clock.now_naive(),
    )
    .await?;

    let body =
        serialize_ai_experience(e, &created, ctx.context_file_upload, None, None, Some(files)).await.map_err(crate::api::Fallback::after_write)?;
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
    let Some(exp_param) = e.call.params.value("ai_experience").filter(|p| matches!(p, Param::Hash(_))) else {
        return Ok(e.call.error(ApiError::param_missing("ai_experience")));
    };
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

    // sync_context_files removes old documents before validating new
    // associations. A missing service setting aborts the model save.
    if ctx.context_file_upload && exp.llm_conversation_context_id.as_deref().is_some_and(|s| !s.is_empty())
        && let Some(incoming) = exp_param.get("context_file_ids")
    {
        let current = db::context_attachment_ids(e.pool, exp.id).await?;
        if let Some(ids) = context_changes(Some(incoming), &current)
            && (current.iter().any(|id| !ids.contains(id)) || ids.iter().any(|id| !current.contains(id)))
            && Client::load(&e.call.ctx, ctx.course.account_id).await?.base.is_none()
        {
            let msg = "llm_conversation_base_url setting is not configured";
            return Ok(e.call.error(ApiError::Json(StatusCode::BAD_REQUEST,
                json!({"errors":{"base":[{"attribute":null,"message":msg,"type":msg}]}}))));
        }
    }
    let (changes, files) = context_files(e, ctx.context_file_upload, Some(exp.id), exp_param.get("context_file_ids")).await?;
    let sync = sync_context(&e.call.ctx, &ctx.course, Some(&exp), ctx.context_file_upload,
        changes.as_deref(), &files, &pedagogical_guidance, facts.as_deref(), &learning_objective).await?;
    let updated = db::update_ai_experience(
        e.pool,
        exp.id,
        &title,
        description.as_deref(),
        facts.as_deref(),
        &learning_objective,
        &pedagogical_guidance,
        &workflow_state,
        changes.as_deref(),
        sync,
        e.call.ctx.clock.now_naive(),
    )
    .await?;

    let body =
        serialize_ai_experience(e, &updated, ctx.context_file_upload, None, None, Some(files)).await.map_err(crate::api::Fallback::after_write)?;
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
    let (_, files) = context_files(e, ctx.context_file_upload, Some(exp.id), None).await?;
    let deleted = db::soft_delete_ai_experience(e.pool, exp.id)
        .await?
        .unwrap_or(exp);
    let body =
        serialize_ai_experience(e, &deleted, ctx.context_file_upload, None, None, Some(files)).await.map_err(crate::api::Fallback::after_write)?;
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

async fn handle_ai_conversations_index(
    e: &Env<'_>,
    course_id_raw: &str,
    exp_id_raw: &str,
) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !ctx.can_manage {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let exp = match load_experience_for_course(e, ctx.course.id, exp_id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    let students = db::course_students_for_ai(e.pool, ctx.course.id).await?;
    let student_ids: Vec<i64> = students.iter().map(|s| s.id).collect();
    let latest = db::latest_ai_conversations_for_students(e.pool, exp.id, &student_ids).await?;
    let by_user: std::collections::HashMap<i64, &db::AiConversationRow> =
        latest.iter().map(|c| (c.user_id, c)).collect();
    let mut conversations = Vec::with_capacity(students.len());
    for st in &students {
        if let Some(conv) = by_user.get(&st.id) {
            let mut row = Map::new();
            row.insert("id".into(), json!(conv.id));
            row.insert("root_account_id".into(), json!(conv.root_account_id));
            row.insert("account_id".into(), json!(conv.account_id));
            row.insert("course_id".into(), json!(conv.course_id));
            row.insert("user_id".into(), json!(conv.user_id));
            row.insert("ai_experience_id".into(), json!(conv.ai_experience_id));
            row.insert("llm_conversation_id".into(), json!(conv.llm_conversation_id));
            row.insert("workflow_state".into(), json!(conv.workflow_state));
            row.insert("created_at".into(), json!(format_time(conv.created_at)));
            row.insert("updated_at".into(), json!(format_time(conv.updated_at)));
            row.insert("student".into(), student_json(st));
            conversations.push(Value::Object(row));
        } else {
            conversations.push(json!({
                "id": Value::Null,
                "user_id": st.id.to_string(),
                "student": {
                    "id": st.id.to_string(),
                    "name": st.name,
                    "avatar_url": Value::Null
                },
                "has_conversation": false
            }));
        }
    }
    Ok(e.call.json(json!({ "conversations": conversations })))
}

fn student_json(st: &db::AiStudentRow) -> Value {
    let mut student_obj = Map::new();
    student_obj.insert("id".into(), json!(st.id));
    student_obj.insert("name".into(), json!(st.name));
    student_obj.insert("created_at".into(), st.created_at.map_or(Value::Null, |t| json!(format_time(t))));
    student_obj.insert("sortable_name".into(), json!(st.sortable_name.as_deref().or(st.name.as_deref())));
    student_obj.insert("short_name".into(), json!(st.short_name.as_deref().or(st.name.as_deref())));
    student_obj.insert("sis_user_id".into(), json!(st.sis_user_id));
    student_obj.insert("integration_id".into(), json!(st.integration_id));
    student_obj.insert("login_id".into(), json!(st.login_id));
    Value::Object(student_obj)
}

async fn handle_ai_conversation_show(
    e: &Env<'_>,
    course_id_raw: &str,
    exp_id_raw: &str,
    conv_id_raw: &str,
) -> Outcome {
    let ctx = match load_course_ctx(e, course_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !ctx.can_manage {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let exp = match load_experience_for_course(e, ctx.course.id, exp_id_raw).await? {
        Ok(exp) => exp,
        Err(res) => return Ok(res),
    };
    let conv = match crate::api::find::where_id(conv_id_raw) {
        Some(cid) => db::find_ai_conversation(e.pool, cid).await?,
        None => None,
    };
    let Some(conv) = conv.filter(|c| c.ai_experience_id == exp.id && c.course_id == ctx.course.id) else {
        return Ok(e.call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "error": "Conversation not found" }),
        )));
    };
    let student = db::course_students_for_ai(e.pool, ctx.course.id).await?.iter()
        .find(|s| s.id == conv.user_id).map(student_json);
    let mut client = Client::load(&e.call.ctx, ctx.course.account_id).await?;
    let messages = match client.messages(&conv.llm_conversation_id, true, None).await {
        Ok(data) => data, Err(error) => return Ok(conversation_error(e,error.message()?)),
    };
    let mut body = json!({
        "id":conv.id, "user_id":conv.user_id, "llm_conversation_id":conv.llm_conversation_id,
        "workflow_state":conv.workflow_state, "created_at":format_time(conv.created_at),
        "updated_at":format_time(conv.updated_at), "student":student, "messages":messages["messages"],
    });
    if !messages["progress"].is_null() { body["progress"] = messages["progress"].clone(); }
    Ok(e.call.json(body))
}

async fn load_conversation_for_action(
    e: &Env<'_>,
    ctx: &CourseCtx,
    exp_id: i64,
    conv_id_raw: &str,
) -> Result<Result<db::AiConversationRow, Response>, Fallback> {
    let conv = match crate::api::find::where_id(conv_id_raw) {
        Some(cid) => db::find_ai_conversation(e.pool, cid).await?,
        None => None,
    };
    let found = conv.filter(|c| {
        if c.ai_experience_id != exp_id {
            return false;
        }
        ctx.can_manage || (c.workflow_state == "active" && c.user_id == e.user_id)
    });
    match found {
        Some(c) => Ok(Ok(c)),
        None => Ok(Err(json_404(e))),
    }
}

async fn handle_conv_show_or_eval(
    e: &Env<'_>,
    course_id_raw: &str,
    exp_id_raw: &str,
    conv_id_raw: &str,
    evaluation: bool,
) -> Outcome {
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
    let conv = match load_conversation_for_action(e, &ctx, exp.id, conv_id_raw).await? {
        Ok(c) => c, Err(res) => return Ok(res),
    };
    if !ctx.can_manage {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let mut client = Client::load(&e.call.ctx, ctx.course.account_id).await?;
    if evaluation {
        let path = format!("/conversations/{}/evaluate", conv.llm_conversation_id);
        return Ok(match client.request("POST", &path, None).await {
            Ok(data) => e.call.json(json!({"id":conv.id, "evaluation":data["data"]})),
            Err(error) => conversation_error(e,error.message()?),
        });
    }
    Ok(match client.messages(&conv.llm_conversation_id, true, None).await {
        Ok(data) => e.call.json(json!({
            "id":conv.id, "user_id":conv.user_id.to_string(), "llm_conversation_id":conv.llm_conversation_id,
            "workflow_state":conv.workflow_state, "created_at":format_time(conv.created_at),
            "updated_at":format_time(conv.updated_at), "messages":data["messages"], "progress":data["progress"],
        })),
        Err(error) => conversation_error(e,error.message()?),
    })
}

async fn handle_conv_destroy(
    e: &Env<'_>,
    course_id_raw: &str,
    exp_id_raw: &str,
    conv_id_raw: &str,
) -> Outcome {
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
    let conv = match load_conversation_for_action(e, &ctx, exp.id, conv_id_raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    db::complete_ai_conversation(e.pool, conv.id)
        .await
        .map_err(api::raised::db_err)?;
    Ok(e.call.json(json!({ "message": "Conversation completed successfully" })))
}

async fn handle_conv_post_message(
    e: &Env<'_>,
    course_id_raw: &str,
    exp_id_raw: &str,
    conv_id_raw: &str,
) -> Outcome {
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
    let conv = match load_conversation_for_action(e, &ctx, exp.id, conv_id_raw).await? {
        Ok(c) => c, Err(res) => return Ok(res),
    };
    if e.call.params.get("message").is_none_or(|m| m.trim().is_empty()) {
        return Ok(e.call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "message is required" }),
        )));
    }
    let mut client = Client::load(&e.call.ctx, ctx.course.account_id).await?;
    let path = format!("/conversations/{}/messages/add", conv.llm_conversation_id);
    let body = json!({"role":"User", "text":e.call.params.get("message"), "include_progress":true});
    let response = match client.request("POST", &path, Some(body)).await {
        Ok(data) => data, Err(error) => return Ok(conversation_error(e,error.message()?)),
    };
    Ok(match client.messages(&conv.llm_conversation_id, true, Some(&response["data"]["learning_objective_progress"])).await {
        Ok(data) => e.call.json(messages_json(Some(conv.id), &data)),
        Err(error) => conversation_error(e,error.message()?),
    })
}

async fn handle_conv_llm_action(
    e: &Env<'_>,
    course_id_raw: &str,
    exp_id_raw: &str,
    conv_id_raw: &str,
    message_id: &str, feedback_id: Option<&str>,
) -> Outcome {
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
    let conv = match load_conversation_for_action(e, &ctx, exp.id, conv_id_raw).await? {
        Ok(c) => c, Err(res) => return Ok(res),
    };
    let mut client = Client::load(&e.call.ctx, ctx.course.account_id).await?;
    let path = format!("/conversations/{}/messages/{message_id}/feedback", conv.llm_conversation_id);
    if let Some(id) = feedback_id {
        return Ok(match client.request("DELETE", &format!("{path}/{id}"), None).await {
            Ok(_) => e.call.json(json!({"success":true})), Err(error) => conversation_error(e,error.message()?),
        });
    }
    let mut body = json!({"user_id":client.user_uuid, "vote":e.call.params.get("vote")});
    if let Some(comment) = e.call.params.get("feedback_message").filter(|s| !s.trim().is_empty()) {
        body["feedback_message"] = json!(comment);
    }
    Ok(match client.request("POST", &path, Some(body)).await {
        Ok(data) => e.call.json(json!({"feedback":data["data"]})), Err(error) => conversation_error(e,error.message()?),
    })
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
        Some(conv) => {
            let mut client = Client::load(&e.call.ctx, ctx.course.account_id).await?;
            Ok(match client.messages(&conv.llm_conversation_id, true, None).await {
                Ok(data) => e.call.json(messages_json(Some(conv.id), &data)),
                Err(error) => conversation_error(e,error.message()?),
            })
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
    let existing = db::active_ai_conversation_for_user(e.pool, exp.id, e.user_id).await?;
    let mut client = Client::load(&e.call.ctx, ctx.course.account_id).await?;
    if let Some(existing) = existing {
        db::complete_ai_conversation(e.pool, existing.id).await?;
    }
    let (id, messages) = match client.start(&exp).await {
        Ok(data) => data, Err(error) => return Ok(conversation_error(e,error.message()?)),
    };
    let local = match id {
        Some(id) => Some(db::create_ai_conversation(e.pool, &exp, e.user_id, &id, e.call.ctx.clock.now_naive())
            .await.map_err(Fallback::after_write)?),
        None => None,
    };
    Ok(e.call.enc.render(StatusCode::CREATED, messages_json(local, &messages)))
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
    // `require_context`: `api_find(Course, params[:course_id])`
    let course_id = crate::api::find::course_id_in(&req.ctx, course_id_raw).await?.ok_or(Fallback::NOT_FOUND)?;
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
        let opts = CourseUnauthOpts { halted_before_action: true, ..CourseUnauthOpts { js_env_from_view: true, ..Default::default() } };
        return Ok(Err(render_course_unauthorized(req, &h.shell, h.ctx, headers, opts).await?));
    }
    Ok(Ok(h))
}

/// `AiExperiencesController#render_404`: `shared/errors/404_message` in the course layout.
async fn render_404_page(req: &mut Req, shell: &Shell, ctx: CourseShell, headers: &HeaderMap) -> Outcome {
    let mut res = page::error_pages::render_404_message(req, shell, headers, ctx.page(Page { js_env_from_view: true, ..Page::default() })).await?;
    // a before_action halted the request
    let h = res.headers_mut();
    h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    h.remove(axum::http::header::PRAGMA);
    Ok(res)
}

async fn handle_html_index(mut req: Req, course_id_raw: String, headers: HeaderMap) -> Outcome {
    let Html { shell, ctx, can_manage, .. } = match html_gate(&mut req, &course_id_raw, &headers, false).await? {
        Ok(h) => h,
        Err(res) => return Ok(res),
    };
    let course_id = ctx.course.id;
    let context_file_upload =
        page_course_flag(&req, &shell, course_id, "ai_experiences_context_file_upload").await?;
    let account = ctx.course.account_id;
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
    let res = page::render(&req, &shell, page).await?;
    if context_file_upload {
        let pool = req.ctx.app.db.default_pool();
        let mut exps = db::list_ai_experiences(pool, course_id, !can_manage, None).await?;
        sync_status(&req.ctx, account, &mut exps, true).await?;
    }
    Ok(res)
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
        let opts = CourseUnauthOpts { js_env_from_view: true, ..Default::default() };
        return render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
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
