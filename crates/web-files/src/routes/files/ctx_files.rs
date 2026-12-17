//! `FilesController` under the contexts no other route covers:
//! `/assessment_questions/:id/files...` (`get_context` finds the question),
//! `/quizzes/quiz_submissions/:id/files...` and
//! `/quiz_statistics/:id/files/:file_id/download` (no `get_context` branch,
//! so `@context` is nil), and `/assignments/:id/files/:id/download` (the
//! path starts with `/assignments`, so `@context` is the viewer, exactly as
//! on `/files/:id/download`).
//!
//! With `@context` nil, `require_context` raises `RecordNotFound` ("Context
//! is required") and `show` reads the file by id alone, as `/files/:id`
//! does for nobody logged in. A question's own pages render in the
//! question's context; those go to Rails.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::HeaderValue;
use axum::http::header;
use axum::response::Response;
use axum::routing::{get, post};
use canvas_db::files_store as fdb;

use super::{Outcome, file_download_action, full_path_of, parse_numeric_id, render_unauthorized_marker};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::error_pages::ErrorAt;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        // `POST .../files` is `action_not_found`'s
        .route("/assessment_questions/{assessment_question_id}/files", get(|s, p, req| index(s, p, req, Kind::Question)))
        .route("/assessment_questions/{assessment_question_id}/files/folder", ported(get(|s, p, req| react_files(s, p, req, Kind::Question))))
        .route(
            "/assessment_questions/{assessment_question_id}/files/folder/{*full_path}",
            ported(get(|s, p: Path<(String, String)>, req| react_files(s, Path(p.0.0), req, Kind::Question))),
        )
        .route("/assessment_questions/{assessment_question_id}/files/search", ported(get(|s, p, req| react_files(s, p, req, Kind::Question))))
        .route("/assessment_questions/{assessment_question_id}/files/quota", ported(get(|s, p, req| quota(s, p, req, Kind::Question))))
        .route("/assessment_questions/{assessment_question_id}/files/reorder", ported(post(|s, p, req| reorder(s, p, req, Kind::Question))))
        .route(
            "/assessment_questions/{assessment_question_id}/files/{file_id}",
            ported(
                get(|s, p, req| show(s, p, req, Kind::Question, Show::Page))
                    .put(|s, p, req| update(s, p, req, Kind::Question))
                    .patch(|s, p, req| update(s, p, req, Kind::Question))
                    .delete(|s, p, req| destroy(s, p, req, Kind::Question)),
            ),
        )
        .route("/assessment_questions/{assessment_question_id}/files/{file_id}/download", ported(get(|s, p, req| show(s, p, req, Kind::Question, Show::Download))))
        .route("/assessment_questions/{assessment_question_id}/files/{file_id}/preview", ported(get(|s, p, req| show(s, p, req, Kind::Question, Show::Download))))
        .route("/assessment_questions/{assessment_question_id}/files/{file_id}/inline_view", ported(post(|s, p, req| show(s, p, req, Kind::Question, Show::Inline))))
        .route("/assessment_questions/{assessment_question_id}/files/{file_id}/{*file_path}", ported(get(|s, p, req| show_relative(s, p, req, Kind::Question))))
        // `POST .../files` is `action_not_found`'s
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files", get(|s, p, req| index(s, p, req, Kind::Nil)))
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/folder", ported(get(|s, p, req| react_files(s, p, req, Kind::Nil))))
        .route(
            "/quizzes/quiz_submissions/{quiz_submission_id}/files/folder/{*full_path}",
            ported(get(|s, p: Path<(String, String)>, req| react_files(s, Path(p.0.0), req, Kind::Nil))),
        )
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/search", ported(get(|s, p, req| react_files(s, p, req, Kind::Nil))))
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/quota", ported(get(|s, p, req| quota(s, p, req, Kind::Nil))))
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/reorder", ported(post(|s, p, req| reorder(s, p, req, Kind::Nil))))
        .route(
            "/quizzes/quiz_submissions/{quiz_submission_id}/files/{file_id}",
            ported(
                get(|s, p, req| show(s, p, req, Kind::Nil, Show::Page))
                    .put(|s, p, req| update(s, p, req, Kind::Nil))
                    .patch(|s, p, req| update(s, p, req, Kind::Nil))
                    .delete(|s, p, req| destroy(s, p, req, Kind::Nil)),
            ),
        )
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/{file_id}/download", ported(get(|s, p, req| show(s, p, req, Kind::Nil, Show::Download))))
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/{file_id}/preview", ported(get(|s, p, req| show(s, p, req, Kind::Nil, Show::Download))))
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/{file_id}/inline_view", ported(post(|s, p, req| show(s, p, req, Kind::Nil, Show::Inline))))
        .route("/quizzes/quiz_submissions/{quiz_submission_id}/files/{file_id}/{*file_path}", ported(get(|s, p, req| show_relative(s, p, req, Kind::Nil))))
        .route("/assignments/{assignment_id}/files/{id}/download", ported(get(assignment_download)))
        .route("/quiz_statistics/{quiz_statistics_id}/files/{file_id}/download", ported(get(quiz_statistics_download)))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `@context` is the `AssessmentQuestion` (or `RecordNotFound`).
    Question,
    /// No `get_context` branch: `@context` stays nil.
    Nil,
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    Page,
    Download,
    Inline,
}

fn is_json(req: &Request) -> bool {
    crate::routes::inbox::wants_json(req)
}

/// `RecordNotFound` before `@context` is set: the 404 page with no context.
fn not_found() -> Fallback {
    Fallback::not_found_at(ErrorAt::default())
}

/// [`not_found`] in `show` and `show_relative`, which set `active_tab` first.
fn not_found_in_tab() -> Fallback {
    Fallback::not_found_at(ErrorAt { tab: Some("files"), ..ErrorAt::default() })
}

/// `require_user` (`redirect_to_login`): the login page, or a JSON 401.
fn require_user(call: &Call, wants_json: bool) -> Option<Outcome> {
    if call.ctx.login.is_some() {
        return None;
    }
    if wants_json {
        return Some(super::web_refuse(call, true, Default::default()));
    }
    Some(Err(Fallback::unauthorized_at(ErrorAt { no_context: true, js_env_from_view: true, login_no_store: false, ..ErrorAt::default() })))
}

/// `api_find(AssessmentQuestion, params[:assessment_question_id])`.
pub(super) async fn question(call: &Call, raw: &str) -> Result<Option<i64>, Fallback> {
    let Some(id) = crate::api::find::plain_id(raw)? else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    Ok(fdb::assessment_question_context(pool, id).await?.map(|_| id))
}

/// `require_context`: the question, or `RecordNotFound` (both kinds).
async fn require_context(call: &Call, kind: Kind, raw: &str) -> Result<i64, Fallback> {
    match kind {
        Kind::Nil => Err(not_found()),
        Kind::Question => question(call, raw).await?.ok_or_else(not_found),
    }
}

/// `index`: `require_context`, then `react_files`, which answers 400 to a
/// non-HTML format before its `authorized_action`.
async fn index(State(app): State<AppState>, Path(raw): Path<String>, req: Request, kind: Kind) -> Response {
    let json = is_json(&req);
    api::serve(app, req, move |call| async move {
        let aq = require_context(&call, kind, &raw).await?;
        if json {
            let res = (
                axum::http::StatusCode::BAD_REQUEST,
                [
                    (header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8")),
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    (header::PRAGMA, HeaderValue::from_static("no-cache")),
                ],
                "endpoint does not support json",
            );
            return Ok(axum::response::IntoResponse::into_response(res));
        }
        question_refusal(&call, aq)
    })
    .await
}

/// `react_files` (the route's format is always HTML): `require_context`,
/// then `authorized_action(@context, :read_files...)`, which a question
/// never grants.
async fn react_files(State(app): State<AppState>, Path(raw): Path<String>, req: Request, kind: Kind) -> Response {
    api::serve(app, req, move |call| async move {
        let aq = require_context(&call, kind, &raw).await?;
        question_refusal(&call, aq)
    })
    .await
}

/// `render_unauthorized_action` with the question as `@context`: the login
/// page for nobody; the 401 page renders in the question's context.
fn question_refusal(call: &Call, aq: i64) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::unauthorized_at(ErrorAt { no_context: true, login_no_store: true, ..ErrorAt::default() }));
    }
    Err(Fallback::unauthorized_at(ErrorAt { js_env_from_view: true, ..in_question(aq) }))
}

/// `@context` is the question, under the controller's `active_tab`.
fn in_question(aq: i64) -> ErrorAt {
    ErrorAt { ctx: Some(("AssessmentQuestion", aq)), tab: Some("files"), ..ErrorAt::default() }
}

/// A question has no folders: `@context.folders` raises before `respond_to`.
fn no_folders(aq: i64) -> Fallback {
    crate::after_write::note_error_at(ErrorAt { before_format: true, ..in_question(aq) });
    crate::after_write::note_context("AssessmentQuestion", aq);
    Fallback::raised("NoMethodError", "undefined method 'folders' for an instance of AssessmentQuestion".into())
}

/// `quota`: `require_user`, `require_context`, then `authorized_action`
/// on a new attachment in the question, which it never grants.
async fn quota(State(app): State<AppState>, Path(raw): Path<String>, req: Request, kind: Kind) -> Response {
    let json = is_json(&req);
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call, json) {
            return res;
        }
        let aq = require_context(&call, kind, &raw).await?;
        if json {
            return super::web_refuse(&call, true, Default::default());
        }
        question_refusal(&call, aq)
    })
    .await
}

/// `reorder`: `require_user`, `require_context`, then `@context.folders`,
/// which a question doesn't have (`NoMethodError`).
async fn reorder(State(app): State<AppState>, Path(raw): Path<String>, req: Request, kind: Kind) -> Response {
    let json = is_json(&req);
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call, json) {
            return res;
        }
        let aq = require_context(&call, kind, &raw).await?;
        Err(no_folders(aq))
    })
    .await
}

/// `update`: `require_user`, `require_context`,
/// `@context.attachments.find(params[:id])`, then `@context.folders` for a
/// `folder_id`, or `authorized_action(@attachment, :update)`, which a
/// question's file never grants.
async fn update(State(app): State<AppState>, Path((raw, raw_file)): Path<(String, String)>, req: Request, kind: Kind) -> Response {
    let json = is_json(&req);
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call, json) {
            return res;
        }
        let aq = require_context(&call, kind, &raw).await?;
        let id = parse_numeric_id(&raw_file)?;
        let pool = call.ctx.app.db.default_pool();
        match fdb::attachment_or_replacement(pool, "AssessmentQuestion", aq, id).await? {
            Some(_) => {
                let folder_id = super::w16_b2_more::attachment_hash(&call)
                    .map_err(|f| {
                        crate::after_write::note_error_at(ErrorAt { before_format: true, ..in_question(aq) });
                        crate::after_write::note_context("AssessmentQuestion", aq);
                        f
                    })?
                    .and_then(|h| h.get("folder_id"))
                    .filter(|v| !matches!(v, crate::api::Param::Null));
                if folder_id.is_some() {
                    return Err(no_folders(aq));
                }
                if json {
                    return super::web_refuse(&call, true, Default::default());
                }
                question_refusal(&call, aq)
            }
            // `@context.attachments.find` raises after `get_context`
            None => Err(Fallback::not_found_at(in_question(aq))),
        }
    })
    .await
}

/// `destroy` reads the file by id alone (no `require_context`); only its
/// HTML answer calls `require_context` after committing the deletion.
async fn destroy(State(app): State<AppState>, Path((raw, raw_file)): Path<(String, String)>, req: Request, kind: Kind) -> Response {
    let json = is_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let (parts, body) = req.into_parts();
    let question = (kind == Kind::Question).then_some(raw);
    api::serve_json(app, Request::from_parts(parts.clone(), body), move |call| {
        super::w16_b2_more::destroy_in(call, None, raw_file, json, xhr, activity, Some((parts, question)))
    }).await
}

/// `show_relative`: `require_context`, then a question's own file by id
/// or `Folder.find_attachment_in_context_with_path`, which calls
/// `@context.folders` (`NoMethodError`).
async fn show_relative(
    State(app): State<AppState>,
    Path((raw, raw_file, file_path)): Path<(String, String, String)>,
    req: Request,
    kind: Kind,
) -> Response {
    if file_path.strip_prefix("download.").is_some_and(|ext| !ext.is_empty() && !ext.contains('/')) {
        return show(State(app), Path((raw, raw_file)), req, kind, Show::Download).await;
    }
    if file_path == "file_preview" {
        let headers = req.headers().clone();
        return crate::page::serve(app, req, move |r| async move {
            if kind == Kind::Nil {
                return Err(Fallback::nil_method("attachments"));
            }
            super::file_preview_page(r, "AssessmentQuestion", raw, raw_file, headers).await
        }).await;
    }
    api::serve(app, req, move |call| async move {
        let Some(aq) = (if kind == Kind::Nil { None } else { question(&call, &raw).await? }) else {
            return Err(not_found_in_tab());
        };
        // a question's file has no folder (`infer_folder` skips a context
        // without folders), so its paths never match and the folder lookup
        // raises
        Err(no_folders(aq))
    })
    .await
}

/// `show` (also `download`, `preview` and `inline_view`). A question's
/// `get_context` raises for a missing question; a user then reads only the
/// question's own files, which render in its context.
async fn show(State(app): State<AppState>, Path((raw, raw_file)): Path<(String, String)>, req: Request, kind: Kind, mode: Show) -> Response {
    let question_id = (kind == Kind::Question).then_some(raw);
    file_show(app, req, question_id, raw_file, mode).await
}

/// `show` with `@context` nil (or a question's, for nobody logged in):
/// `Attachment.find(params[:id])`, then the download path `/files/:id/download`
/// takes, except that a 401 page has no context and a viewer's own file never
/// gets a relative files-domain URL.
async fn file_show(app: AppState, req: Request, question_id: Option<String>, raw_file: String, mode: Show) -> Response {
    let download = mode == Show::Download || req.uri().query().unwrap_or("").split('&').any(|kv| {
        let k = kv.split('=').next().unwrap_or("");
        k == "download" || k == "preview"
    });
    // `@context` nil: the inline ping and JSON preview, as on `/files/:id`
    // but with no implicit viewer context
    if !download && (mode == Show::Inline || super::inline_view::handles(&req)) {
        if let Some(raw) = question_id {
            return super::inline_view::dispatch(app, req, Some(("AssessmentQuestion", raw)), raw_file).await;
        }
        return super::inline_view::dispatch_nil(app, req, raw_file).await;
    }
    let fullpath = full_path_of(&req);
    let origin = req.headers().get(header::ORIGIN).cloned();
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let again_parts = parts.clone();
    let mut res = api::serve(app.clone(), Request::from_parts(parts, body), move |call| async move {
        let mut ctx_spec: Option<(&'static str, String)> = None;
        if let Some(raw) = question_id {
            let aq = question(&call, &raw).await?.ok_or_else(not_found_in_tab)?;
            if !download {
                return super::show_html::contextless_page(call, &again_parts, &raw_file, &fullpath, Some(aq)).await;
            }
            ctx_spec = Some(("AssessmentQuestion", raw));
        } else if mode == Show::Inline || !download {
            return super::show_html::no_context_show(call, &again_parts, &raw_file, &fullpath).await;
        }
        if ctx_spec.is_none() && call.ctx.login.is_some() {
            ctx_spec = Some(("Nil", String::new()));
        }
        file_download_action(call, ctx_spec, Some(raw_file), fullpath, None).await
    })
    .await;
    let mut res = if let Some(mut at) = res.extensions_mut().remove::<ErrorAt>() {
        at.ctx = None;
        at.no_context = true;
        at.tab = Some("files");
        // Let render_unauthorized_action negotiate the download suffix.
        crate::page::finish(app, again, axum::body::Body::empty(), Err(Fallback::unauthorized_at(at))).await
    } else {
        render_unauthorized_marker(app, again, res).await
    };
    // `open_limited_cors` runs before the action
    if res.extensions().get::<crate::proxy::Proxied>().is_none() {
        super::apply_limited_cors(res.headers_mut(), origin.as_ref());
    }
    res
}

/// `/assignments/:assignment_id/files/:id/download`: `/files/:id/download`.
async fn assignment_download(State(app): State<AppState>, Path((_aid, id)): Path<(String, String)>, req: Request) -> Response {
    super::file_download(State(app), Path(id), req).await
}

/// `/quiz_statistics/:quiz_statistics_id/files/:file_id/download`.
async fn quiz_statistics_download(State(app): State<AppState>, Path((_qs, id)): Path<(String, String)>, req: Request) -> Response {
    file_show(app, req, None, id, Show::Download).await
}
