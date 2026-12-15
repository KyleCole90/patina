//! `Polling::PollsController`, `Polling::PollChoicesController`,
//! `Polling::PollSessionsController`, and `Polling::PollSubmissionsController`.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use canvas_db::polls_ai::{self as db, PollChoiceRow, PollRow, PollSessionRow, PollSubmissionRow};
use serde_json::{Map, Value, json};

use super::{
    Env, Outcome, accepts_jsonapi, format_time, is_blank_param, parse_bool_param, parse_id,
};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, Page, Param};
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/polls", ported(get(polls_index).post(polls_create)))
        .route(
            "/api/v1/polls/{id}",
            ported(get(polls_show).put(polls_update).delete(polls_destroy)),
        )
        .route(
            "/api/v1/polls/{poll_id}/poll_choices",
            ported(get(poll_choices_index).post(poll_choices_create)),
        )
        .route(
            "/api/v1/polls/{poll_id}/poll_choices/{id}",
            ported(
                get(poll_choices_show)
                    .put(poll_choices_update)
                    .delete(poll_choices_destroy),
            ),
        )
        .route(
            "/api/v1/polls/{poll_id}/poll_sessions",
            ported(get(poll_sessions_index).post(poll_sessions_create)),
        )
        .route(
            "/api/v1/polls/{poll_id}/poll_sessions/{id}",
            ported(
                get(poll_sessions_show)
                    .put(poll_sessions_update)
                    .delete(poll_sessions_destroy),
            ),
        )
        .route(
            "/api/v1/polls/{poll_id}/poll_sessions/{id}/open",
            ported(get(poll_sessions_open)),
        )
        .route(
            "/api/v1/polls/{poll_id}/poll_sessions/{id}/close",
            ported(get(poll_sessions_close)),
        )
        .route("/api/v1/poll_sessions/opened", ported(get(poll_sessions_opened)))
        .route("/api/v1/poll_sessions/closed", ported(get(poll_sessions_closed)))
        .route(
            "/api/v1/polls/{poll_id}/poll_sessions/{poll_session_id}/poll_submissions",
            ported(post(poll_submissions_create)),
        )
        .route(
            "/api/v1/polls/{poll_id}/poll_sessions/{poll_session_id}/poll_submissions/{id}",
            ported(get(poll_submissions_show)),
        )
}

// ---------------------------------------------------------------------------
// Axum entrypoints
// ---------------------------------------------------------------------------

async fn polls_index(State(app): State<AppState>, req: Request) -> Response {
    let jsonapi = accepts_jsonapi(&req);
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_polls_index(&e, jsonapi).await
    })
    .await
}

async fn polls_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_polls_show(&e, &id).await
    })
    .await
}

async fn polls_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_polls_create(&e).await
    })
    .await
}

async fn polls_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_polls_update(&e, &id).await
    })
    .await
}

async fn polls_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_polls_destroy(&e, &id).await
    })
    .await
}

async fn poll_choices_index(
    State(app): State<AppState>,
    Path(poll_id): Path<String>,
    req: Request,
) -> Response {
    let jsonapi = accepts_jsonapi(&req);
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_choices_index(&e, &poll_id, jsonapi).await
    })
    .await
}

async fn poll_choices_show(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_choices_show(&e, &poll_id, &id).await
    })
    .await
}

async fn poll_choices_create(
    State(app): State<AppState>,
    Path(poll_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_choices_create(&e, &poll_id).await
    })
    .await
}

async fn poll_choices_update(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_choices_update(&e, &poll_id, &id).await
    })
    .await
}

async fn poll_choices_destroy(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_choices_destroy(&e, &poll_id, &id).await
    })
    .await
}

async fn poll_sessions_index(
    State(app): State<AppState>,
    Path(poll_id): Path<String>,
    req: Request,
) -> Response {
    let jsonapi = accepts_jsonapi(&req);
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_index(&e, &poll_id, jsonapi).await
    })
    .await
}

async fn poll_sessions_show(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_show(&e, &poll_id, &id).await
    })
    .await
}

async fn poll_sessions_create(
    State(app): State<AppState>,
    Path(poll_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_create(&e, &poll_id).await
    })
    .await
}

async fn poll_sessions_update(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_update(&e, &poll_id, &id).await
    })
    .await
}

async fn poll_sessions_destroy(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_destroy(&e, &poll_id, &id).await
    })
    .await
}

async fn poll_sessions_open(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_toggle(&e, &poll_id, &id, true).await
    })
    .await
}

async fn poll_sessions_close(
    State(app): State<AppState>,
    Path((poll_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_toggle(&e, &poll_id, &id, false).await
    })
    .await
}

async fn poll_sessions_opened(State(app): State<AppState>, req: Request) -> Response {
    let jsonapi = accepts_jsonapi(&req);
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_available(&e, true, jsonapi).await
    })
    .await
}

async fn poll_sessions_closed(State(app): State<AppState>, req: Request) -> Response {
    let jsonapi = accepts_jsonapi(&req);
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_sessions_available(&e, false, jsonapi).await
    })
    .await
}

async fn poll_submissions_show(
    State(app): State<AppState>,
    Path((poll_id, poll_session_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_submissions_show(&e, &poll_id, &poll_session_id, &id).await
    })
    .await
}

async fn poll_submissions_create(
    State(app): State<AppState>,
    Path((poll_id, poll_session_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let e = match Env::new(&call).await? {
            Ok(e) => e,
            Err(err) => return Ok(call.error(err)),
        };
        handle_poll_submissions_create(&e, &poll_id, &poll_session_id).await
    })
    .await
}

// ---------------------------------------------------------------------------
// Polling policy helpers (exact translation of set_policy blocks)
// ---------------------------------------------------------------------------

async fn poll_grants(e: &Env<'_>, poll: &PollRow, right: &str) -> Result<bool, Fallback> {
    match right {
        "create" => Ok(db::user_has_active_teacher_enrollment(e.pool, e.user_id).await?),
        "read" => {
            if poll.user_id == e.user_id {
                return Ok(true);
            }
            if db::poll_has_session_for_user_enrollments(e.pool, poll.id, e.user_id).await? {
                return Ok(true);
            }
            let cids = db::poll_session_course_ids(e.pool, poll.id).await?;
            for r in [
                "manage_course_content_add",
                "manage_course_content_edit",
                "manage_course_content_delete",
            ] {
                if e.any_course_grants(&cids, r).await? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        "update" => {
            if poll.user_id == e.user_id {
                return Ok(true);
            }
            let cids = db::poll_session_course_ids(e.pool, poll.id).await?;
            e.any_course_grants(&cids, "manage_course_content_edit").await
        }
        "delete" => {
            if poll.user_id == e.user_id {
                return Ok(true);
            }
            let cids = db::poll_session_course_ids(e.pool, poll.id).await?;
            e.any_course_grants(&cids, "manage_course_content_delete").await
        }
        "submit" => {
            let cids = db::poll_session_course_ids(e.pool, poll.id).await?;
            e.any_course_grants(&cids, "manage_course_content_add").await
        }
        _ => Ok(false),
    }
}

async fn poll_session_grants(
    e: &Env<'_>,
    poll: &PollRow,
    session: &PollSessionRow,
    right: &str,
) -> Result<bool, Fallback> {
    match right {
        "create" | "delete" | "publish" => poll_grants(e, poll, "update").await,
        "read" => {
            if poll_grants(e, poll, "update").await? {
                return Ok(true);
            }
            e.course_and_section_visible(session.course_id, session.course_section_id)
                .await
        }
        "submit" => {
            if !session.is_published {
                return Ok(false);
            }
            e.course_and_section_visible(session.course_id, session.course_section_id)
                .await
        }
        _ => Ok(false),
    }
}

// ---------------------------------------------------------------------------
// JSON:API / Canvas::APIArraySerializer formatting
// ---------------------------------------------------------------------------

fn jsonapi_meta(page: &Page, base_url: &str, params: &api::Params, primary: &str) -> Value {
    let links = page.links(base_url, params);
    let mut pag = Map::new();
    pag.insert("per_page".into(), json!(page.per_page));
    let mut current_url = String::new();
    for (rel, url) in links {
        if rel == "current" {
            current_url = url.clone();
        }
        pag.insert(rel.into(), json!(url));
    }
    pag.insert("page".into(), json!(page.current));
    let template = replace_page_param(&current_url);
    pag.insert("template".into(), json!(template));
    pag.insert("count".into(), json!(page.total));
    pag.insert("page_count".into(), json!(page.last()));

    let mut meta = Map::new();
    meta.insert("pagination".into(), Value::Object(pag));
    meta.insert("primaryCollection".into(), json!(primary));
    Value::Object(meta)
}

fn replace_page_param(url: &str) -> String {
    if let Some(pos) = url.find("page=") {
        let after = &url[pos + 5..];
        let digits_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        format!("{}page={{page}}{}", &url[..pos], &after[digits_len..])
    } else {
        url.to_string()
    }
}

fn wrap_collection(root: &str, items: Vec<Value>, meta: Option<Value>) -> Value {
    let mut out = Map::new();
    out.insert(root.into(), Value::Array(items));
    out.insert("meta".into(), meta.unwrap_or_else(|| json!({})));
    Value::Object(out)
}

async fn serialize_poll(e: &Env<'_>, poll: &PollRow) -> Result<Value, Fallback> {
    let can_update = poll_grants(e, poll, "update").await?;
    let mut m = Map::new();
    m.insert("id".into(), json!(poll.id.to_string()));
    m.insert("question".into(), json!(poll.question));
    m.insert("description".into(), json!(poll.description));
    m.insert("created_at".into(), json!(format_time(poll.created_at)));
    if can_update {
        let counts = db::poll_total_results(e.pool, poll.id).await?;
        let mut results = Map::new();
        for (choice_id, cnt) in counts {
            results.insert(choice_id.to_string(), json!(cnt));
        }
        m.insert("total_results".into(), Value::Object(results));
        m.insert("user_id".into(), json!(poll.user_id.to_string()));
    }
    Ok(Value::Object(m))
}

async fn serialize_poll_choice(
    e: &Env<'_>,
    poll: &PollRow,
    choice: &PollChoiceRow,
    can_update: bool,
    closed_viewable: bool,
) -> Value {
    let _ = (e, poll);
    let mut m = Map::new();
    m.insert("id".into(), json!(choice.id.to_string()));
    m.insert("text".into(), json!(choice.text));
    m.insert("position".into(), json!(choice.position));
    if can_update || closed_viewable {
        m.insert("is_correct".into(), json!(choice.is_correct));
    }
    Value::Object(m)
}

fn serialize_poll_submission(sub: &PollSubmissionRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(sub.id.to_string()));
    m.insert("poll_session_id".into(), json!(sub.poll_session_id.to_string()));
    m.insert("poll_choice_id".into(), json!(sub.poll_choice_id.to_string()));
    m.insert("user_id".into(), json!(sub.user_id.to_string()));
    m.insert("created_at".into(), json!(format_time(sub.created_at)));
    Value::Object(m)
}

async fn serialize_poll_session(
    e: &Env<'_>,
    poll: &PollRow,
    session: &PollSessionRow,
) -> Result<Value, Fallback> {
    let can_view_results =
        session.has_public_results || poll_grants(e, poll, "update").await?;
    let has_submitted = db::poll_session_has_submission_from(e.pool, session.id, e.user_id).await?;
    let subs = db::list_poll_submissions_for_session(
        e.pool,
        session.id,
        if can_view_results { None } else { Some(e.user_id) },
    )
    .await?;
    let subs_json: Vec<Value> = subs.iter().map(serialize_poll_submission).collect();

    let mut m = Map::new();
    m.insert("id".into(), json!(session.id.to_string()));
    m.insert("is_published".into(), json!(session.is_published));
    m.insert("course_id".into(), json!(session.course_id.to_string()));
    m.insert(
        "course_section_id".into(),
        match session.course_section_id {
            Some(id) => json!(id.to_string()),
            None => Value::Null,
        },
    );
    m.insert("created_at".into(), json!(format_time(session.created_at)));
    m.insert("poll_id".into(), json!(session.poll_id.to_string()));
    m.insert("has_submitted".into(), json!(has_submitted));
    m.insert("poll_submissions".into(), Value::Array(subs_json));
    if can_view_results {
        m.insert("has_public_results".into(), json!(session.has_public_results));
        let counts = db::poll_session_results(e.pool, session.id).await?;
        let mut results = Map::new();
        for (choice_id, cnt) in counts {
            results.insert(choice_id.to_string(), json!(cnt));
        }
        m.insert("results".into(), Value::Object(results));
    }
    Ok(Value::Object(m))
}

fn first_item_hash<'a>(call: &'a api::Call, key: &str) -> Result<Result<&'a Param, Response>, Fallback> {
    let Some(Param::List(items)) = call.params.value(key) else {
        return Ok(Err(call.error(ApiError::param_missing(key))));
    };
    let Some(first) = items.first() else {
        return Ok(Err(call.error(ApiError::param_missing(key))));
    };
    if !matches!(first, Param::Hash(_)) {
        return Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'permit' for {}", api::raised::receiver(first)),
        ));
    }
    Ok(Ok(first))
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

// ---------------------------------------------------------------------------
// Polls handlers
// ---------------------------------------------------------------------------

async fn handle_polls_index(e: &Env<'_>, jsonapi: bool) -> Outcome {
    let polls = db::list_polls_for_user(e.pool, e.user_id).await?;
    let Some(page) = Page::from_params(&e.call.params, polls.len()) else {
        return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut items = Vec::new();
    for poll in page.slice(&polls) {
        items.push(serialize_poll(e, poll).await?);
    }
    let base = format!("{}/api/v1/polls", e.call.origin);
    let link = page.link_header(&base, &e.call.params);
    let meta = jsonapi.then(|| jsonapi_meta(&page, &base, &e.call.params, "polls"));
    Ok(api::with_link(
        e.call.json(wrap_collection("polls", items, meta)),
        &link,
    ))
}

async fn handle_polls_show(e: &Env<'_>, id_raw: &str) -> Outcome {
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "read").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let item = serialize_poll(e, &poll).await?;
    Ok(e.call.json(wrap_collection("polls", vec![item], None)))
}

async fn handle_polls_create(e: &Env<'_>) -> Outcome {
    let item = match first_item_hash(e.call, "polls")? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };
    let question = item.get("question").and_then(Param::text).map(str::to_string);
    let description = item.get("description").and_then(Param::text).map(str::to_string);

    let dummy = PollRow {
        id: 0,
        question: question.clone(),
        description: description.clone(),
        created_at: e.call.ctx.clock.now_naive(),
        updated_at: e.call.ctx.clock.now_naive(),
        user_id: e.user_id,
    };
    if !poll_grants(e, &dummy, "create").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let errors = text_errors(&[("question", question.as_deref(), true), ("description", description.as_deref(), false)]);
    if !errors.is_empty() {
        return invalid(e, &errors).await;
    }
    let q = question.as_deref().unwrap_or("");
    let poll = db::create_poll(
        e.pool,
        e.user_id,
        q,
        description.as_deref(),
        e.call.ctx.clock.now_naive(),
    )
    .await?;
    let json = serialize_poll(e, &poll).await?;
    Ok(e.call.json(wrap_collection("polls", vec![json], None)))
}

async fn handle_polls_update(e: &Env<'_>, id_raw: &str) -> Outcome {
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let item = match first_item_hash(e.call, "polls")? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };
    if !poll_grants(e, &poll, "update").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let question = match item.get("question") {
        Some(Param::Null) => None,
        Some(p) => Some(p.text().unwrap_or("").to_string()),
        None => poll.question.clone(),
    };
    let description = match item.get("description") {
        Some(Param::Null) => None,
        Some(p) => Some(p.text().unwrap_or("").to_string()),
        None => poll.description.clone(),
    };
    let errors = text_errors(&[("question", question.as_deref(), true), ("description", description.as_deref(), false)]);
    if !errors.is_empty() {
        return invalid(e, &errors).await;
    }
    let updated = db::update_poll(
        e.pool,
        poll.id,
        question.as_deref(),
        description.as_deref(),
        e.call.ctx.clock.now_naive(),
    )
    .await?;
    let json = serialize_poll(e, &updated).await?;
    Ok(e.call.json(wrap_collection("polls", vec![json], None)))
}

async fn handle_polls_destroy(e: &Env<'_>, id_raw: &str) -> Outcome {
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "delete").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    db::delete_poll_cascade(e.pool, poll.id).await?;
    Ok(no_content())
}

// ---------------------------------------------------------------------------
// Poll Choices handlers
// ---------------------------------------------------------------------------

async fn handle_poll_choices_index(e: &Env<'_>, poll_id_raw: &str, jsonapi: bool) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "read").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let choices = db::list_poll_choices(e.pool, poll.id).await?;
    let Some(page) = Page::from_params(&e.call.params, choices.len()) else {
        return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let can_update = poll_grants(e, &poll, "update").await?;
    let closed_viewable = if can_update {
        false
    } else {
        db::poll_closed_and_viewable_for(e.pool, poll.id, e.user_id).await?
    };
    let mut items = Vec::new();
    for c in page.slice(&choices) {
        items.push(serialize_poll_choice(e, &poll, c, can_update, closed_viewable).await);
    }
    let base = format!("{}/api/v1/polls/{}/poll_choices", e.call.origin, poll.id);
    let link = page.link_header(&base, &e.call.params);
    let meta = jsonapi.then(|| jsonapi_meta(&page, &base, &e.call.params, "poll_choices"));
    Ok(api::with_link(
        e.call.json(wrap_collection("poll_choices", items, meta)),
        &link,
    ))
}

async fn handle_poll_choices_show(e: &Env<'_>, poll_id_raw: &str, id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(choice) = db::find_poll_choice(e.pool, poll.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "read").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let can_update = poll_grants(e, &poll, "update").await?;
    let closed_viewable = if can_update {
        false
    } else {
        db::poll_closed_and_viewable_for(e.pool, poll.id, e.user_id).await?
    };
    let json = serialize_poll_choice(e, &poll, &choice, can_update, closed_viewable).await;
    Ok(e.call.json(wrap_collection("poll_choices", vec![json], None)))
}

async fn handle_poll_choices_create(e: &Env<'_>, poll_id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let item = match first_item_hash(e.call, "poll_choices")? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };
    if !poll_grants(e, &poll, "update").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let text = item.get("text").and_then(Param::text).unwrap_or("");
    let errors = text_errors(&[("text", item.get("text").and_then(Param::text), true)]);
    if !errors.is_empty() {
        return invalid(e, &errors).await;
    }
    let is_correct = match item.get("is_correct") {
        p if is_blank_param(p) => false,
        Some(p) => parse_bool_param(p),
        None => false,
    };
    let position = match item.get("position") {
        None | Some(Param::Null) => None,
        Some(p) => {
            let s = p.text().unwrap_or("");
            if s.trim().is_empty() {
                None
            } else {
                Some(crate::api::paginate::ruby_to_i(s) as i32)
            }
        }
    };
    let choice = db::create_poll_choice(
        e.pool,
        poll.id,
        text,
        is_correct,
        position,
        e.call.ctx.clock.now_naive(),
    )
    .await?;
    let json = serialize_poll_choice(e, &poll, &choice, true, false).await;
    Ok(e.call.json(wrap_collection("poll_choices", vec![json], None)))
}

async fn handle_poll_choices_update(e: &Env<'_>, poll_id_raw: &str, id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let item = match first_item_hash(e.call, "poll_choices")? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };
    let Some(choice) = db::find_poll_choice(e.pool, poll.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "update").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let text = match item.get("text") {
        Some(Param::Null) => None,
        Some(p) => Some(p.text().unwrap_or("").to_string()),
        None => choice.text.clone(),
    };
    let errors = text_errors(&[("text", text.as_deref(), true)]);
    if !errors.is_empty() {
        return invalid(e, &errors).await;
    }
    let is_correct = match item.get("is_correct") {
        None | Some(Param::Null) => choice.is_correct,
        Some(Param::Str(s)) if s.trim().is_empty() => choice.is_correct,
        Some(p) => parse_bool_param(p),
    };
    let position = match item.get("position") {
        None => choice.position,
        Some(Param::Null) => None,
        Some(p) => {
            let s = p.text().unwrap_or("");
            if s.trim().is_empty() {
                None
            } else {
                Some(crate::api::paginate::ruby_to_i(s) as i32)
            }
        }
    };
    let updated = db::update_poll_choice(
        e.pool,
        choice.id,
        text.as_deref(),
        is_correct,
        position,
        e.call.ctx.clock.now_naive(),
    )
    .await?;
    let json = serialize_poll_choice(e, &poll, &updated, true, false).await;
    Ok(e.call.json(wrap_collection("poll_choices", vec![json], None)))
}

async fn handle_poll_choices_destroy(e: &Env<'_>, poll_id_raw: &str, id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(choice) = db::find_poll_choice(e.pool, poll.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "delete").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    db::delete_poll_choice_cascade(e.pool, choice.id).await?;
    Ok(no_content())
}

// ---------------------------------------------------------------------------
// Poll Sessions handlers
// ---------------------------------------------------------------------------

async fn handle_poll_sessions_index(e: &Env<'_>, poll_id_raw: &str, jsonapi: bool) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "update").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let sessions = db::list_poll_sessions(e.pool, poll.id).await?;
    let Some(page) = Page::from_params(&e.call.params, sessions.len()) else {
        return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut items = Vec::new();
    for s in page.slice(&sessions) {
        items.push(serialize_poll_session(e, &poll, s).await?);
    }
    let base = format!("{}/api/v1/polls/{}/poll_sessions", e.call.origin, poll.id);
    let link = page.link_header(&base, &e.call.params);
    let meta = jsonapi.then(|| jsonapi_meta(&page, &base, &e.call.params, "poll_sessions"));
    Ok(api::with_link(
        e.call.json(wrap_collection("poll_sessions", items, meta)),
        &link,
    ))
}

async fn handle_poll_sessions_show(e: &Env<'_>, poll_id_raw: &str, id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(session) = db::find_poll_session(e.pool, poll.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_session_grants(e, &poll, &session, "read").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let json = serialize_poll_session(e, &poll, &session).await?;
    Ok(e.call.json(wrap_collection("poll_sessions", vec![json], None)))
}

async fn handle_poll_sessions_create(e: &Env<'_>, poll_id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let item = match first_item_hash(e.call, "poll_sessions")? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };

    let course_id = match item.get("course_id").and_then(Param::text) {
        Some(s) if !s.trim().is_empty() => parse_id(s)?,
        _ => return Ok(e.call.error(ApiError::NotFound)),
    };
    if db::find_course(e.pool, course_id).await?.is_none() {
        return Ok(e.call.error(ApiError::NotFound));
    }
    let course_section_id = match item.get("course_section_id") {
        None | Some(Param::Null) => None,
        Some(p) => match p.text() {
            Some(s) if !s.trim().is_empty() => {
                let sid = parse_id(s)?;
                if !db::course_section_belongs_to_course(e.pool, course_id, sid).await? {
                    return Ok(e.call.error(ApiError::NotFound));
                }
                Some(sid)
            }
            _ => None,
        },
    };
    let has_public_results = match item.get("has_public_results") {
        p if is_blank_param(p) => false,
        Some(p) => parse_bool_param(p),
        None => false,
    };

    if !poll_grants(e, &poll, "create").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    if !e.course_grants(course_id, &["update"]).await?[0] {
        return Ok(e.call.error(ApiError::Unauthorized));
    }

    let session = db::create_poll_session(
        e.pool,
        poll.id,
        course_id,
        course_section_id,
        has_public_results,
        e.call.ctx.clock.now_naive(),
    )
    .await?;
    let json = serialize_poll_session(e, &poll, &session).await?;
    Ok(e.call.json(wrap_collection("poll_sessions", vec![json], None)))
}

async fn handle_poll_sessions_update(e: &Env<'_>, poll_id_raw: &str, id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(session) = db::find_poll_session(e.pool, poll.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_grants(e, &poll, "update").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let item = match first_item_hash(e.call, "poll_sessions")? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };
    // `validates :course, presence: true`: a blank or unknown course_id
    // leaves no course (a list or hash isn't permitted, so it's kept)
    let course_id = match item.get("course_id") {
        None | Some(Param::List(_) | Param::Hash(_)) => Some(session.course_id),
        Some(Param::Null) => None,
        Some(p) => match p.text() {
            Some(s) if !s.trim().is_empty() => Some(parse_id(s)?),
            _ => None,
        },
    };
    let course_id = match course_id {
        Some(id) if db::find_course(e.pool, id).await?.is_some() => id,
        _ => return invalid(e, &[("course", "can't be blank", "blank")]).await,
    };
    let course_section_id = match item.get("course_section_id") {
        None => session.course_section_id,
        Some(Param::Null) => None,
        Some(p) => match p.text() {
            Some(s) if !s.trim().is_empty() => Some(parse_id(s)?),
            _ => None,
        },
    };
    if let Some(sid) = course_section_id {
        if let Some(c) = db::course_section_course_id(e.pool, sid).await? {
            if c != course_id {
                let msg = "That course section does not belong to the existing course.";
                return invalid(e, &[("base", msg, msg)]).await;
            }
        }
    }
    let has_public_results = match item.get("has_public_results") {
        None => session.has_public_results,
        Some(Param::Null) => false,
        Some(p) => parse_bool_param(p),
    };
    let updated = db::update_poll_session(
        e.pool,
        session.id,
        course_id,
        course_section_id,
        has_public_results,
        e.call.ctx.clock.now_naive(),
    )
    .await
    .map_err(api::raised::db_err)?;
    let json = serialize_poll_session(e, &poll, &updated).await?;
    Ok(e.call.json(wrap_collection("poll_sessions", vec![json], None)))
}

async fn handle_poll_sessions_destroy(e: &Env<'_>, poll_id_raw: &str, id_raw: &str) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(session) = db::find_poll_session(e.pool, poll.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_session_grants(e, &poll, &session, "delete").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    db::delete_poll_session_cascade(e.pool, session.id).await?;
    Ok(no_content())
}

async fn handle_poll_sessions_toggle(
    e: &Env<'_>,
    poll_id_raw: &str,
    id_raw: &str,
    is_published: bool,
) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(session) = db::find_poll_session(e.pool, poll.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_session_grants(e, &poll, &session, "publish").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let updated = db::set_poll_session_published(
        e.pool,
        session.id,
        is_published,
        e.call.ctx.clock.now_naive(),
    )
    .await?;
    let json = serialize_poll_session(e, &poll, &updated).await?;
    Ok(e.call.json(wrap_collection("poll_sessions", vec![json], None)))
}

async fn handle_poll_sessions_available(
    e: &Env<'_>,
    is_published: bool,
    jsonapi: bool,
) -> Outcome {
    let sessions = db::list_available_poll_sessions(e.pool, e.user_id, is_published).await?;
    let Some(page) = Page::from_params(&e.call.params, sessions.len()) else {
        return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut items = Vec::new();
    for s in page.slice(&sessions) {
        let Some(poll) = db::find_poll(e.pool, s.poll_id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        items.push(serialize_poll_session(e, &poll, s).await?);
    }
    let segment = if is_published { "opened" } else { "closed" };
    let base = format!("{}/api/v1/poll_sessions/{segment}", e.call.origin);
    let link = page.link_header(&base, &e.call.params);
    let meta = jsonapi.then(|| jsonapi_meta(&page, &base, &e.call.params, "poll_sessions"));
    Ok(api::with_link(
        e.call.json(wrap_collection("poll_sessions", items, meta)),
        &link,
    ))
}

// ---------------------------------------------------------------------------
// Poll Submissions handlers
// ---------------------------------------------------------------------------

async fn handle_poll_submissions_show(
    e: &Env<'_>,
    poll_id_raw: &str,
    poll_session_id_raw: &str,
    id_raw: &str,
) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let poll_session_id = parse_id(poll_session_id_raw)?;
    let id = parse_id(id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(session) = db::find_poll_session(e.pool, poll.id, poll_session_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(sub) = db::find_poll_submission(e.pool, session.id, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if sub.user_id != e.user_id && !poll_grants(e, &poll, "update").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    let json = serialize_poll_submission(&sub);
    Ok(e.call.json(wrap_collection("poll_submissions", vec![json], None)))
}

async fn handle_poll_submissions_create(
    e: &Env<'_>,
    poll_id_raw: &str,
    poll_session_id_raw: &str,
) -> Outcome {
    let poll_id = parse_id(poll_id_raw)?;
    let poll_session_id = parse_id(poll_session_id_raw)?;
    let Some(poll) = db::find_poll(e.pool, poll_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let Some(session) = db::find_poll_session(e.pool, poll.id, poll_session_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let item = match first_item_hash(e.call, "poll_submissions")? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };
    let choice_id = match item.get("poll_choice_id").and_then(Param::text) {
        Some(s) if !s.trim().is_empty() => parse_id(s)?,
        _ => return Ok(e.call.error(ApiError::NotFound)),
    };
    let Some(choice) = db::find_poll_choice(e.pool, poll.id, choice_id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    if !poll_session_grants(e, &poll, &session, "submit").await? {
        return Ok(e.call.error(ApiError::Unauthorized));
    }
    if db::poll_session_has_submission_from(e.pool, session.id, e.user_id).await? {
        // `validates :user_id, uniqueness: { scope: :poll_session_id, message: ... }`
        let msg = "can only submit one choice per poll session.";
        return invalid(e, &[("user_id", msg, "taken")]).await;
    }
    let sub = db::create_poll_submission(
        e.pool,
        poll.id,
        session.id,
        choice.id,
        e.user_id,
        e.call.ctx.clock.now_naive(),
    )
    .await?;
    let json = serialize_poll_submission(&sub);
    Ok(e.call.json(wrap_collection("poll_submissions", vec![json], None)))
}

/// `render json: record.errors, status: :bad_request`, in English only:
/// the messages are translated.
async fn invalid(e: &Env<'_>, errors: &[api::error::RecordError<'_>]) -> Outcome {
    api::locale::english(&e.call.ctx, api::locale::Context::None).await?;
    Ok(e.call.error(ApiError::Json(StatusCode::BAD_REQUEST, api::error::record_errors(errors))))
}

/// The polling models' `validates attr, presence: true` (when `required`)
/// and `length: { maximum: 255, allow_nil: true }`, in declaration order:
/// every presence check, then every length check.
fn text_errors<'a>(fields: &[(&'a str, Option<&str>, bool)]) -> Vec<api::error::RecordError<'a>> {
    let blank = fields
        .iter()
        .filter(|(_, v, required)| *required && v.is_none_or(|v| v.trim().is_empty()))
        .map(|(attr, _, _)| (*attr, "can't be blank", "blank"));
    let long = fields
        .iter()
        .filter(|(_, v, _)| v.is_some_and(|v| v.chars().count() > 255))
        .map(|(attr, _, _)| (*attr, "is too long (maximum is 255 characters)", "too_long"));
    blank.chain(long).collect()
}
