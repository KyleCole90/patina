//! Route group `eportfolios` (`rust/docs/route-groups.md`):
//! API actions, web pages, forms and exports.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use canvas_core::id::GlobalId;
use canvas_db::PgPool;
use canvas_db::eportfolios::{self as store, EportfolioCategoryRow, EportfolioEntryRow, EportfolioRow};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::facts::{Facts, Settings};
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::load::{Scope, load};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};

use super::ported;

mod show_html;
mod submission_html;
mod tail;
mod user_index_html;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::policy_flags::PolicyFlags;
use crate::proxy;

pub fn routes() -> Router<AppState> {
    Router::new()
        // EportfoliosApiController
        .route("/api/v1/users/{user_id}/eportfolios", ported(get(api_index).put(api_moderate_all)))
        .route("/api/v1/eportfolios/{id}", ported(get(api_show).delete(api_delete)))
        .route("/api/v1/eportfolios/{eportfolio_id}/pages", ported(get(api_pages)))
        .route("/api/v1/eportfolios/{eportfolio_id}/moderate", ported(put(api_moderate)))
        .route("/api/v1/eportfolios/{eportfolio_id}/restore", ported(put(api_restore)))
        // EportfoliosController
        .route("/dashboard/eportfolios", ported(get(html_user_index)))
        .route("/eportfolios", ported(post(web_create)))
        .route("/eportfolios/{id}", ported(get(web_show).put(web_form).patch(web_form).delete(web_form).post(web_form)))
        .route("/eportfolios/{eportfolio_id}/recent_submissions", ported(get(web_recent_submissions)))
        .route("/eportfolios/{eportfolio_id}/export", ported(get(web_export)))
        .route("/eportfolios/{eportfolio_id}/export.json", ported(get(web_export)))
        .route("/eportfolios/{eportfolio_id}/export.html", ported(get(web_export)))
        .route("/eportfolios/{eportfolio_id}/export.zip", ported(get(web_export)))
        .route("/eportfolios/{eportfolio_id}/reorder_categories", ported(post(tail::reorder_categories)))
        .route("/feeds/eportfolios/{eportfolio_id}", ported(get(tail::public_feed)))
        // EportfolioCategoriesController
        .route("/eportfolios/{eportfolio_id}/categories", ported(get(cat_form).post(cat_form)))
        .route(
            "/eportfolios/{eportfolio_id}/categories/{id}",
            ported(get(cat_show).put(cat_form).patch(cat_form).delete(cat_form).post(cat_form)),
        )
        .route(
            "/eportfolios/{eportfolio_id}/categories/{category_id}/pages",
            ported(get(cat_pages)),
        )
        // EportfolioEntriesController
        .route("/eportfolios/{eportfolio_id}/entries", ported(post(entry_form)))
        .route(
            "/eportfolios/{eportfolio_id}/entries/{id}",
            ported(
                get(show_html::html_entry_show)
                    .patch(entry_form)
                    .put(entry_form)
                    .delete(entry_form)
                    .post(entry_form),
            ),
        )
        .route(
            "/eportfolios/{eportfolio_id}/entries/{entry_id}/edit",
            ported(get(crate::routes::chrome::routing_not_found_legacy_math_route)),
        )
        .route(
            "/eportfolios/{eportfolio_id}/entries/{entry_id}/files/{attachment_id}",
            ported(get(tail::entry_attachment)),
        )
        .route(
            "/eportfolios/{eportfolio_id}/entries/{entry_id}/submissions/{submission_id}",
            ported(get(submission_html::html_submission)),
        )
        .route(
            "/eportfolios/{eportfolio_id}/{category_name}/reorder_entries",
            ported(post(tail::reorder_entries)),
        )
        // Named HTML routes
        .route("/eportfolios/{eportfolio_id}/{category_name}", ported(get(html_named_category)))
        .route(
            "/eportfolios/{eportfolio_id}/{category_name}/{entry_name}",
            ported(get(html_named_entry)),
        )
}

type Outcome = Result<Response, Fallback>;

/// True when Rails picks `format.json` over `format.html` for the request.
/// Rejects bare `application/json+canvas-string-ids` on non-API routes (Rails returns 406).
fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("");
    let json_pos = accept.match_indices("application/json").find_map(|(i, m)| {
        let next = accept.as_bytes().get(i + m.len()).copied();
        (next != Some(b'+')).then_some(i)
    });
    if let Some(jp) = json_pos {
        match accept.find("text/html") {
            Some(hp) => jp < hp,
            None => true,
        }
    } else {
        false
    }
}

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn has_bare_string_ids_accept(req: &Request) -> bool {
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    accept.contains("application/json+canvas-string-ids") && !wants_json(req)
}

/// `ApplicationController#cache_buster`: sets `Pragma: no-cache` and
/// `Cache-Control: no-store` on non-API, non-XHR responses.
fn apply_cache_buster(mut res: Response, xhr: bool, api: bool) -> Response {
    if !xhr && !api {
        let h = res.headers_mut();
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// `render_json_unauthorized` with no user on non-API routes omits `WWW-Authenticate`.
fn web_unauthenticated(call: &Call) -> Response {
    let mut res = call.error(ApiError::Unauthenticated);
    res.headers_mut().remove(header::WWW_AUTHENTICATE);
    res
}

async fn fallback_req(app: AppState, req: Request, why: &'static str) -> Response {
    let (parts, body) = req.into_parts();
    proxy::forward_parts(&app, parts, body, why).await
}

async fn html_user_index(State(app): State<AppState>, req: Request) -> Response {
    user_index_html::html_user_index(State(app), req).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Json,
    Html,
    Zip,
    Other,
}

fn export_format(req: &Request) -> ExportFormat {
    let seg = req.uri().path().rsplit('/').next().unwrap_or("");
    if let Some((_, ext)) = seg.rsplit_once('.') {
        return match crate::api::format::mime_symbol(ext) {
            "json" => ExportFormat::Json,
            "html" => ExportFormat::Html,
            "zip" => ExportFormat::Zip,
            _ => ExportFormat::Other,
        };
    }
    if wants_json(req) {
        return ExportFormat::Json;
    }
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("");
    if let Some(zp) = accept.find("application/zip") {
        if accept.find("text/html").is_none_or(|hp| zp < hp) {
            return ExportFormat::Zip;
        }
    }
    ExportFormat::Html
}

async fn web_export(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let fmt = export_format(&req);
    let xhr = is_xhr(&req);
    let headers = req.headers().clone();
    let uri = req.uri().clone();
    let mut response = api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            if fmt == ExportFormat::Json || xhr {
                return Ok(web_unauthenticated(&call));
            }
            if fmt == ExportFormat::Zip {
                let mut res = (StatusCode::UNAUTHORIZED, "Unauthenticated").into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
                );
                return Ok(res);
            }
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let e = Env::new(&call, false, xhr).await?;
        if let Some(res) = e.reject_student_view().await? {
            return Ok(e.finish(res));
        }
        match web_export_action(&e, params, fmt, &headers).await {
            Err(f) if f.0 == Fallback::PARAMETER_MISSING.0 => {
                let mut req = page_req_from_call(&call, &headers, &uri, true);
                let layout = |mut page: crate::page::Page| {
                    page.content = page.content.replacen(
                        r#"<div class="ic-Error-form">"#,
                        r#"<p>Error: Invalid file path</p> <div class="ic-Error-form">"#,
                        1,
                    );
                    page
                };
                let nf = crate::page::error_pages::NotFound { layout: Some(Box::new(layout)), ..Default::default() };
                crate::page::error_pages::render_unreported(&mut req, None, &headers, nf, StatusCode::BAD_REQUEST)
                    .await.map_err(Fallback::after_write)
            }
            result => result,
        }
    })
    .await;
    if fmt == ExportFormat::Zip && matches!(response.status(), StatusCode::BAD_REQUEST | StatusCode::INTERNAL_SERVER_ERROR) {
        response.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/zip; charset=utf-8"));
    }
    response
}

/// `eportfolios#export`: the owner's latest `eportfolio.zip`, or a fresh one
/// queued for `ContentZipper`.
async fn web_export_action(
    e: &Env<'_>,
    params: Vec<(String, String)>,
    fmt: ExportFormat,
    headers: &axum::http::HeaderMap,
) -> Outcome {
    use canvas_jobs::ruby::{self as ruby_jobs, shard_id_from_default};
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "update").await? {
        if fmt == ExportFormat::Json || e.xhr {
            return Ok(e.finish(e.unauthorized()));
        }
        if fmt == ExportFormat::Zip {
            let loc = format!("{}/eportfolios/{}/export", e.call.origin, ep.id);
            let mut res = crate::redirect::found(&loc);
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip; charset=utf-8"),
            );
            return Ok(e.finish(res));
        }
        let at = crate::page::error_pages::ErrorAt {
            no_context: true,
            login_no_store: true,
            ..Default::default()
        };
        return Err(Fallback::unauthorized_at(at));
    }
    let me = e.me().expect("update needs the owner logged in");
    let now = e.now();
    let mut atts = store::eportfolio_zip_attachments(e.pool, ep.id, me).await?;
    let attachment = atts.pop();
    // `stale_zip_file?`, decided before anything is destroyed
    let stale = match &attachment {
        None => false,
        Some(att) => {
            let Some(created) = att.created_at else {
                return Err(Fallback::nil_method("<"));
            };
            let newest = store::list_entries_for_eportfolio(e.pool, ep.id)
                .await?
                .iter()
                .map(|x| x.updated_at)
                .max();
            created < now - chrono::Duration::hours(1) || newest.is_some_and(|n| created < n)
        }
    };
    let local_store = if atts.iter().any(|a| a.filename.is_some())
        || attachment.as_ref().is_some_and(|a| a.filename.is_some())
    {
        Some(crate::file_store::LocalStore::from_env(e.call.ctx.app.test_mode)?)
    } else {
        None
    };
    // Check the format before deleting older zips. safe_send_file runs after cleanup.
    let preloaded_zip_bytes = if let Some(ref att) = attachment
        && !stale
    {
        if fmt == ExportFormat::Other {
            return Err(Fallback::UNKNOWN_FORMAT);
        }
        if att.workflow_state.as_deref() == Some("zipped")
            && matches!(fmt, ExportFormat::Html | ExportFormat::Zip)
        {
            Some(match att.filename.as_deref().filter(|name| !name.trim().is_empty()) {
                // A blank filename makes full_filename nil and fails safe_send_file's path check.
                None => Err(Fallback::PARAMETER_MISSING),
                Some(name) => {
                    let store = local_store.as_ref().expect("loaded above");
                    store.read(att.id, name).map_err(|err| {
                        let full = store.rails_full_filename(att.id, name);
                        let path: std::path::PathBuf = std::path::Path::new(&full).components().collect();
                        let path = path.display();
                        if err.kind() == std::io::ErrorKind::NotFound {
                            Fallback::raised("Errno::ENOENT", format!("No such file or directory @ rb_file_s_size - {path}"))
                        } else {
                            Fallback::raised("ActionController::MissingFile", format!("Cannot read file {path}"))
                        }
                    })
                }
            })
        } else {
            None
        }
    } else {
        None
    };
    // `@attachments.where.not(id: @attachment).find_each(&:destroy_permanently_plus)`
    if !atts.is_empty() {
        if let Some(ref st) = local_store {
            for a in &atts {
                if let Some(ref name) = a.filename {
                    let _ = std::fs::remove_file(st.full_filename(a.id, name));
                }
            }
        }
        let ids: Vec<i64> = atts.iter().map(|a| a.id).collect();
        canvas_db::submissions_rows::delete_attachments_permanently(e.pool, &ids).await?;
    }
    let attachment = match attachment {
        Some(att) if stale => {
            if let (Some(st), Some(name)) = (&local_store, &att.filename) {
                let _ = std::fs::remove_file(st.full_filename(att.id, name));
            }
            canvas_db::submissions_rows::delete_attachments_permanently(e.pool, &[att.id]).await?;
            None
        }
        other => other,
    };
    if let Some(att) = attachment {
        if att.workflow_state.as_deref() == Some("zipped") {
            return match fmt {
                ExportFormat::Json => {
                    Ok(e.finish(e.call.json(crate::routes::submissions::zip_attachment_json(&att, now))))
                }
                ExportFormat::Html | ExportFormat::Zip => {
                    // Both failures above are rendered locally. The cleanup must
                    // still run before answering an invalid or missing zip.
                    let bytes = preloaded_zip_bytes.expect("checked above")?;
                    let ct = match (&att.content_type, &att.encoding) {
                        (Some(c), Some(enc)) if !enc.is_empty() => format!("{c}; charset={enc}"),
                        (Some(c), _) => c.clone(),
                        (None, _) => "application/octet-stream".into(),
                    };
                    let dname = att.filename.as_deref().unwrap_or("eportfolio.zip");
                    let disp = format!("inline; {}", crate::file_store::disposition_filename(dname));
                    let mut res = Response::new(axum::body::Body::from(bytes));
                    let h = res.headers_mut();
                    if let Ok(v) = HeaderValue::from_str(&ct) {
                        h.insert(header::CONTENT_TYPE, v);
                    }
                    if let Ok(v) = HeaderValue::from_str(&disp) {
                        h.insert(header::CONTENT_DISPOSITION, v);
                    }
                    h.insert(
                        header::HeaderName::from_static("content-transfer-encoding"),
                        HeaderValue::from_static("binary"),
                    );
                    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private"));
                    // `cancel_cache_buster`: no Pragma / no-store
                    Ok(res)
                }
                ExportFormat::Other => unreachable!("checked before write"),
            };
        }
        let msg = "File zipping still in process...";
        let key = &e.call.ctx.app.cookie_key;
        let now_ts = e.call.ctx.clock.now().timestamp();
        let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers_with_expiry(
            key,
            headers,
            now_ts,
            e.call.ctx.session_expire_after,
        );
        sess.flash_keep_set("notice", msg);
        let cookie = sess.to_set_cookie(key, now_ts);
        let mut res = match fmt {
            ExportFormat::Json => e.call.json(crate::routes::submissions::zip_attachment_json(&att, now)),
            ExportFormat::Html | ExportFormat::Zip => {
                let loc = format!("{}/eportfolios/{}", e.call.origin, ep.id);
                let mut res = crate::redirect::found(&loc);
                if fmt == ExportFormat::Zip {
                    res.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/zip; charset=utf-8"),
                    );
                }
                res
            }
            ExportFormat::Other => unreachable!("checked before write"),
        };
        res.headers_mut().append(header::SET_COOKIE, cookie);
        res.extensions_mut().insert(crate::page::FlashSwept);
        return Ok(e.finish(res));
    }
    let root = e.call.ctx.domain_root_account.id;
    let uuid = crate::file_store::generate_uuid();
    let created = store::create_eportfolio_zip_attachment(e.pool, ep.id, me, root, &uuid, now).await?;
    store::touch_eportfolio(e.pool, ep.id, now).await.map_err(Fallback::after_write)?;
    let shard_id = shard_id_from_default(e.shard);
    let (job, opts) = ruby_jobs::content_zipper_process_attachment(created.id, shard_id);
    // `ContentZipper.delay` from the controller: `Rails.env.local?` records `Sender::Other`
    let job = if e.call.ctx.app.test_mode {
        match job {
            ruby_jobs::RubyJob::PerformableMethod(pm) => {
                ruby_jobs::RubyJob::PerformableMethod(pm.sender(ruby_jobs::Sender::Other))
            }
            other => other,
        }
    } else {
        job
    };
    let mut conn = e.pool.acquire().await.map_err(canvas_db::Error::from)?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(e.finish(e.call.json(crate::routes::submissions::zip_attachment_json(&created, now))))
}

async fn html_named_category(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    if params
        .get(1)
        .is_some_and(|(_, v)| v.starts_with("export.") && v.len() > "export.".len())
    {
        return web_export(State(app), Path(params), req).await;
    }
    show_html::html_named(State(app), Path(params), req).await
}

async fn html_named_entry(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    show_html::html_named(State(app), Path(params), req).await
}

// --- API handlers ---

macro_rules! api_handler {
    ($name:ident, $serve:ident, $action:ident) => {
        async fn $name(
            State(app): State<AppState>,
            Path(params): Path<Vec<(String, String)>>,
            req: Request,
        ) -> Response {
            api::$serve(app, req, move |call| async move {
                if call.ctx.login.is_none() {
                    return Ok(call.error(ApiError::Unauthenticated));
                }
                let e = Env::new(&call, true, false).await?;
                if let Some(res) = e.reject_student_view().await? {
                    return Ok(res);
                }
                if let Some(res) = e.verified_user_check().await? {
                    return Ok(res);
                }
                $action(&e, params).await
            })
            .await
        }
    };
}

api_handler!(api_index, serve, api_index_action);
api_handler!(api_show, serve, api_show_action);
api_handler!(api_delete, serve, api_delete_action);
api_handler!(api_pages, serve, api_pages_action);
api_handler!(api_moderate, serve_json, api_moderate_action);
api_handler!(api_moderate_all, serve_json, api_moderate_all_action);
api_handler!(api_restore, serve_json, api_restore_action);

// --- Web JSON handlers ---

async fn web_create(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    if !wants_json(&req) {
        let uri = req.uri().clone();
        // the new-portfolio form
        let headers = req.headers().clone();
        return api::serve_json(app, req, move |call| async move {
            if call.ctx.login.is_none() {
                return Err(Fallback::LOGIN_REQUIRED);
            }
            let e = Env::new(&call, true, xhr).await?;
            if let Some(res) = e.reject_student_view().await? {
                return Ok(e.finish(res));
            }
            if let Some(res) = e.unverified_page(&headers).await? {
                return Ok(res);
            }
            web_create_html(&e, &headers, &uri).await
        })
        .await;
    }
    api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(web_unauthenticated(&call));
        }
        let e = Env::new(&call, true, xhr).await?;
        if let Some(res) = e.reject_student_view().await? {
            return Ok(e.finish(res));
        }
        if let Some(res) = e.verified_user_check().await? {
            return Ok(res);
        }
        web_create_action(&e).await.map(|r| e.finish(r))
    })
    .await
}

async fn web_show(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    if !wants_json(&req) {
        return show_html::html_show(State(app), Path(params), req).await;
    }
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        let mut e = Env::new(&call, false, xhr).await?;
        if let Some(res) = e.reject_student_view().await? {
            return Ok(e.finish(res));
        }
        web_show_action(&mut e, params).await.map(|r| e.finish(r))
    })
    .await
}

async fn web_recent_submissions(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    if has_bare_string_ids_accept(&req) {
        return fallback_req(app, req, "non-API string-ids format").await;
    }
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call, false, xhr).await?;
        if let Some(res) = e.reject_student_view().await? {
            return Ok(e.finish(res));
        }
        web_recent_submissions_action(&e, params).await.map(|r| e.finish(r))
    })
    .await
}

async fn cat_show(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    if !wants_json(&req) {
        return show_html::html_category(State(app), Path(params), req).await;
    }
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(web_unauthenticated(&call));
        }
        let mut e = Env::new(&call, false, xhr).await?;
        if let Some(res) = e.reject_student_view().await? {
            return Ok(e.finish(res));
        }
        cat_show_action(&mut e, params).await.map(|r| e.finish(r))
    })
    .await
}

async fn cat_pages(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    if has_bare_string_ids_accept(&req) {
        return fallback_req(app, req, "non-API string-ids format").await;
    }
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return Ok(web_unauthenticated(&call));
        }
        let e = Env::new(&call, false, xhr).await?;
        if let Some(res) = e.reject_student_view().await? {
            return Ok(e.finish(res));
        }
        cat_pages_action(&e, params).await.map(|r| e.finish(r))
    })
    .await
}

#[derive(Clone, Copy)]
enum Form {
    Portfolio,
    Category,
    Entry,
}

/// Direct and method-overridden writes go through the same authorization
/// and model callbacks. Only a POST on a member needs a method override.
async fn form(
    app: AppState,
    req: Request,
    params: Vec<(String, String)>,
    resource: Form,
) -> Response {
    use axum::http::Method;
    let method = req.method().clone();
    let collection = params.len() == 1 && !matches!(resource, Form::Portfolio);
    let json = wants_json(&req);
    let xhr = is_xhr(&req);
    let headers = req.headers().clone();
    let uri = req.uri().clone();
    api::serve_json(app, req, move |call| async move {
        let method = if method == Method::POST && !collection {
            let override_method = call.params.get("_method").map(str::to_ascii_lowercase);
            match override_method.as_deref() {
                Some("put" | "patch") => Method::PUT,
                Some("delete") => Method::DELETE,
                other => return Err(Fallback::method_override_or_no_route(other)),
            }
        } else {
            method
        };
        if call.ctx.login.is_none() {
            return if json || xhr { Ok(web_unauthenticated(&call)) } else { Err(Fallback::LOGIN_REQUIRED) };
        }
        let e = Env::new(&call, false, xhr).await?;
        if let Some(res) = e.reject_student_view().await? {
            return Ok(e.finish(res));
        }
        let result = match (resource, method) {
            (Form::Portfolio, Method::DELETE) if !json => return web_destroy_html(&e, params, &headers).await,
            (Form::Portfolio, Method::DELETE) => web_destroy_action(&e, params).await,
            (Form::Portfolio, _) => web_update_action(&e, params, json, &headers, &uri).await,
            (Form::Category, Method::GET | Method::HEAD) => cat_index_action(&e, params, json).await,
            (Form::Category, Method::POST) => cat_create_action(&e, params, json).await,
            (Form::Category, Method::DELETE) => cat_destroy_action(&e, params, json).await,
            (Form::Category, _) => cat_update_action(&e, params, json).await,
            (Form::Entry, Method::POST) => entry_create_action(&e, params, json).await,
            (Form::Entry, Method::DELETE) => entry_destroy_action(&e, params, json).await,
            (Form::Entry, _) => return entry_update_action(&e, params, json, &headers, &uri).await,
        };
        if !json && !xhr && !matches!(resource, Form::Portfolio) {
            let legacy = matches!(resource, Form::Entry);
            let mut req = page_req_from_call(&call, &headers, &uri, true);
            match &result {
                Err(f) if f.0 == Fallback::NOT_FOUND.0 => return not_found_after_rce(&req, &headers, legacy).await,
                Err(f) if f.0 == Fallback::UNKNOWN_FORMAT.0 => {
                    return error_after_rce(&mut req, &headers, legacy, StatusCode::NOT_ACCEPTABLE).await;
                }
                Err(f) if f.0 == Fallback::UNAUTHORIZED.0 => return unauthorized_after_rce(&req, &headers, legacy).await,
                _ => {}
            }
        }
        result.map(|r| if r.status().is_server_error() { r } else { e.finish(r) })
    }).await
}

async fn web_form(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    form(app, req, params, Form::Portfolio).await
}

async fn cat_form(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    form(app, req, params, Form::Category).await
}

async fn entry_form(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    form(app, req, params, Form::Entry).await
}

/// `RecordNotFound` after `rce_js_env` (the categories and entries
/// controllers run it before `get_eportfolio`): the 404 page with its env.
/// `legacy_math`: the action is in `eportfolio_entries`, where
/// `use_new_math_equation_handling?` is false.
pub(super) async fn not_found_after_rce(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
    legacy_math: bool,
) -> Result<Response, Fallback> {
    not_found_after_rce_ep(req, headers, legacy_math, None).await
}

pub(super) async fn not_found_after_rce_ep(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
    legacy_math: bool,
    ep_id: Option<i64>,
) -> Result<Response, Fallback> {
    use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
    let shell = match req.ctx.login {
        Some(_) => crate::page::Shell::load(req).await?,
        None => crate::page::Shell::load_anonymous(req).await?,
    };
    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool: req.ctx.app.db.default_pool(),
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: req.ctx.login.is_some(),
            context: RceContext::None,
            account_chain: None,
        },
    )
    .await?;
    if let Some(id) = ep_id {
        env.insert("eportfolio_id".into(), json!(id.to_string()));
    }
    let layout = move |mut p: crate::page::Page| {
        p.legacy_math = legacy_math;
        p
    };
    let nf = crate::page::error_pages::NotFound { env, layout: Some(Box::new(layout)), ..Default::default() };
    crate::page::error_pages::render_not_found(req, Some(&shell), headers, nf).await
}

/// `render_unauthorized_action` after `rce_js_env`: HTML 401 page with RCE env
/// and `legacy_math`.
pub(super) async fn unauthorized_after_rce(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
    legacy_math: bool,
) -> Result<Response, Fallback> {
    use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
    let shell = crate::page::Shell::load(req).await?;
    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool: req.ctx.app.db.default_pool(),
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::None,
            account_chain: None,
        },
    )
    .await?;
    crate::routes::groups_collab::pages::render_unauthorized_no_context_wrap(
        req,
        &shell,
        headers,
        Box::new(move |mut p| {
            p.env = env;
            p.legacy_math = legacy_math;
            p.js_env_from_view = false;
            p
        }),
    )
    .await
}

/// Missing form templates and invalid entries both render with the editor environment.
async fn error_after_rce(
    req: &mut crate::page::Req,
    headers: &axum::http::HeaderMap,
    legacy_math: bool,
    status: StatusCode,
) -> Result<Response, Fallback> {
    use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
    let shell = match req.ctx.login {
        Some(_) => crate::page::Shell::load(req).await?,
        None => crate::page::Shell::load_anonymous(req).await?,
    };
    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool: req.ctx.app.db.default_pool(),
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: req.ctx.login.is_some(),
            context: RceContext::None,
            account_chain: None,
        },
    )
    .await?;
    let layout = move |mut p: crate::page::Page| {
        p.legacy_math = legacy_math;
        p
    };
    let nf = crate::page::error_pages::NotFound { env, layout: Some(Box::new(layout)), ..Default::default() };
    crate::page::error_pages::render_unreported(req, Some(&shell), headers, nf, status).await
}

/// `session[:eportfolio_ids] << @portfolio.id` and a fresh
/// `permissions_key` when `params[:verifier]` is the portfolio's uuid, so
/// the read right sees it: the changed session, which the response stores
/// whatever it renders.
fn verify_session(
    e: &mut Env<'_>,
    ep: &EportfolioRow,
) -> Option<crate::routes::auth::session_cookie::SessionHash> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
    if Some(e.call.params.get("verifier")?) != ep.uuid.as_deref() {
        return None;
    }
    let mut sess = SessionHash::from_ctx(&e.call.ctx);
    let mut ids = match sess.get("eportfolio_ids") {
        Some(SessionVal::Array(ids)) => ids.clone(),
        _ => vec![],
    };
    ids.push(SessionVal::Int(ep.id));
    sess.set("eportfolio_ids", SessionVal::Array(ids));
    sess.set_str("permissions_key", &crate::file_store::generate_uuid_v4_like());
    e.verified_portfolio = Some(ep.id);
    Some(sess)
}

/// `res` with the session [`verify_session`] changed.
fn with_session(e: &Env<'_>, sess: Option<crate::routes::auth::session_cookie::SessionHash>, mut res: Response) -> Response {
    if let Some(mut sess) = sess {
        let now = e.call.ctx.clock.now().timestamp();
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&e.call.ctx.app.cookie_key, now));
    }
    res
}

// --- Shared environment & policy evaluation ---

struct Env<'a> {
    call: &'a Call,
    pool: &'a PgPool,
    shard: i64,
    xhr: bool,
    root_settings: Settings,
    /// The verifier granted this request access before the cookie is written.
    verified_portfolio: Option<i64>,
    /// The action runs `verified_user_check`.
    check_verified: bool,
}

impl<'a> Env<'a> {
    async fn new(call: &'a Call, check_verified: bool, xhr: bool) -> Result<Env<'a>, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        // Match Rails' `before_action :verified_user_check` up front before any
        // resource lookup, failing closed if the root account row is missing.
        let raw_settings = store::account_settings(pool, call.ctx.domain_root_account.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let root_settings = Settings::parse(raw_settings.as_deref());
        let shard = canvas_db::default_shard_id(pool).await?;
        Ok(Env { call, pool, shard, xhr, root_settings, verified_portfolio: None, check_verified })
    }

    /// `verified_user_check`: with `require_confirmed_email` on, a user
    /// without an active email gets `render_unverified_error`'s JSON 401.
    /// A page request gets the flash and a redirect instead, which only
    /// `user_index` renders ([`Env::unverified_page`]).
    async fn verified_user_check(&self) -> Result<Option<Response>, Fallback> {
        let Some(msg) = self.unverified_message().await? else {
            return Ok(None);
        };
        let l = crate::api::locale::infer(&self.call.ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(&l, msg, &[]);
        let res = self.call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "unverified", "errors": [{ "message": msg }] }),
        ));
        Ok(Some(crate::routes::auth::login_redirect::no_cache(res)))
    }

    /// `@domain_root_account.user_needs_verification?(@current_user)`'s JSON message.
    async fn unverified_message(&self) -> Result<Option<&'static str>, Fallback> {
        if !self.check_verified || !self.root_settings.truthy("require_confirmed_email") {
            return Ok(None);
        }
        Ok(match self.me() {
            Some(me) if canvas_db::courses_rows::user_has_active_email(self.pool, me).await? => None,
            Some(_) => Some("user not authorized to perform that action until verifying email"),
            None => Some("must be logged in and registered to perform that action"),
        })
    }

    /// [`Env::verified_user_check`] on a page: `flash[:warning]` and
    /// `redirect_back_or_to root_url` (`Referer`, else the root).
    async fn unverified_page(&self, headers: &axum::http::HeaderMap) -> Result<Option<Response>, Fallback> {
        if self.unverified_message().await?.is_none() {
            return Ok(None);
        }
        let flash = if self.me().is_some() {
            "Complete registration by clicking the \u{201c}finish the registration process\u{201d} link sent to your email."
        } else {
            "Please Log in to view this content"
        };
        let l = crate::api::locale::infer(&self.call.ctx, crate::api::locale::Context::None).await?;
        let flash = crate::i18n::t_inferred(&l, flash, &[]);
        let root = format!("{}/", self.call.origin);
        let location = crate::redirect::back_or(headers, &self.call.origin, root.clone()).unwrap_or(root);
        let now = self.call.ctx.clock.now().timestamp();
        let mut res = crate::routes::groups_collab::before::flash_redirect_with(
            &self.call.ctx.app.cookie_key,
            now,
            headers,
            &location,
            "warning",
            &flash,
            // `render_unverified_error`'s `set_no_cache_headers`
            true,
        )?;
        // still a `before_action` halt
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
        Ok(Some(res))
    }

    fn finish(&self, res: Response) -> Response {
        apply_cache_buster(res, self.xhr, self.call.ctx.api)
    }

    /// `reject_student_view_student` (the first before_action after
    /// `require_user`): the 401 for a Student View user.
    async fn reject_student_view(&self) -> Result<Option<Response>, Fallback> {
        if let Some(me) = self.me()
            && canvas_db::auth_rows::user_is_fake_student(self.pool, me).await?
        {
            return Ok(Some(self.unauthorized()));
        }
        Ok(None)
    }

    fn me(&self) -> Option<i64> {
        self.call.ctx.login.as_ref().map(|l| l.user.id)
    }

    fn now(&self) -> NaiveDateTime {
        self.call.ctx.clock.now_naive()
    }

    fn local_id(&self, raw: &str) -> Result<i64, Fallback> {
        if let Some(none) = crate::api::find::no_row(raw) {
            return Ok(none);
        }
        let id = GlobalId::parse(raw).ok_or(Fallback::NOT_FOUND)?;
        if id.shard() != 0 && id.shard() != self.shard {
            return Ok(id.0);
        }
        Ok(id.local())
    }

    async fn resolve_user_id(&self, raw: &str) -> Result<Option<i64>, Fallback> {
        if raw == "self" {
            return Ok(self.me());
        }
        let id = self.local_id(raw)?;
        let u = canvas_db::users::find(self.pool, id).await?;
        Ok(u.map(|r| r.id))
    }

    async fn load_facts(&self, users: &[i64]) -> Result<Facts, Fallback> {
        let mut uids: Vec<UserId> = users.iter().copied().map(UserId).collect();
        if let Some(me) = self.me() {
            if !users.contains(&me) {
                uids.push(UserId(me));
            }
        }
        let scope = Scope {
            users: uids,
            accounts: vec![AccountId(self.call.ctx.domain_root_account.id)],
            courses: vec![],
        };
        let facts = load(self.pool, &scope).await?;
        if let Some(me) = self.me() {
            let site_admin_id = canvas_db::accounts::special(self.pool, "site_admin").await?.map(|a| a.id);
            let fenv = FlagEnv {
                pool: self.pool,
                registry: &self.call.ctx.app.flags,
                site_admin_id,
                domain_root_account_id: Some(self.call.ctx.domain_root_account.id),
                local: self.call.ctx.app.test_mode,
            };
            let now = self.now();
            let is_fake = PolicyFlags::new(&self.call.ctx.app.flags)
                .settle(&fenv, |flags| Policy::new(&facts, flags, now).fake_student(UserId(me)))
                .await?;
            // `reject_student_view_student` answered in each handler
            debug_assert!(!is_fake, "a handler skipped reject_student_view");
        }
        Ok(facts)
    }

    async fn deprecation_notice(&self) -> Result<bool, Fallback> {
        if !matches!(self.root_settings.get("enable_eportfolios"), Some(yaml_rust2::Yaml::Boolean(true))) {
            return Ok(false);
        }
        let root_id = self.call.ctx.domain_root_account.id;
        let site_admin_id = canvas_db::accounts::special(self.pool, "site_admin").await?.map(|a| a.id);
        let fenv = FlagEnv {
            pool: self.pool,
            registry: &self.call.ctx.app.flags,
            site_admin_id,
            domain_root_account_id: Some(root_id),
            local: self.call.ctx.app.test_mode,
        };
        let Some(target) =
            canvas_flags::Target::load(&fenv, canvas_db::feature_flags::ContextRef::Account(root_id)).await?
        else {
            return Ok(false);
        };
        Ok(fenv.feature_enabled(&target, "eportfolio_deprecation_notice").await?)
    }

    fn eportfolios_enabled(&self, facts: &Facts, user_id: i64) -> bool {
        let root_id = AccountId(self.call.ctx.domain_root_account.id);
        let roots: Vec<AccountId> = facts
            .user_accounts
            .iter()
            .filter(|&&(u, a, _)| {
                u == UserId(user_id) && facts.accounts.get(&a).is_some_and(|acc| acc.root.is_none())
            })
            .map(|&(_, a, _)| a)
            .collect();
        roots.is_empty()
            || (roots.contains(&root_id) && self.root_settings.not_false("enable_eportfolios"))
    }

    async fn user_grants_right(&self, facts: &Facts, target_user_id: i64, right: &'static str) -> Result<bool, Fallback> {
        let Some(me) = self.me() else {
            return Ok(false);
        };
        let Some(target) = facts.users.get(&UserId(target_user_id)) else {
            return Ok(false);
        };
        let site_admin_id = canvas_db::accounts::special(self.pool, "site_admin").await?.map(|a| a.id);
        let fenv = FlagEnv {
            pool: self.pool,
            registry: &self.call.ctx.app.flags,
            site_admin_id,
            domain_root_account_id: Some(self.call.ctx.domain_root_account.id),
            local: self.call.ctx.app.test_mode,
        };
        let now = self.now();
        let granted = PolicyFlags::new(&self.call.ctx.app.flags)
            .settle(&fenv, |flags| Policy::new(facts, flags, now).grants(target, Some(UserId(me)), right))
            .await?;
        Ok(granted)
    }

    async fn can_moderate_owner(&self, facts: &Facts, owner_id: i64) -> Result<bool, Fallback> {
        let Some(me) = self.me() else {
            return Ok(false);
        };
        if owner_id == me {
            return Ok(false);
        }
        self.user_grants_right(facts, owner_id, "moderate_user_content").await
    }

    async fn can_create_eportfolio(&self, facts: &Facts) -> Result<bool, Fallback> {
        let Some(me) = self.me() else {
            return Ok(false);
        };
        if !self.eportfolios_enabled(facts, me) {
            return Ok(false);
        }
        if store::user_has_active_spam_eportfolio(self.pool, me).await? {
            return Ok(false);
        }
        let has_enrollment = facts
            .enrollments
            .iter()
            .any(|e| e.user == UserId(me) && e.workflow_state == "active");
        let has_account = facts
            .account_users
            .iter()
            .any(|au| au.user == UserId(me) && au.active);
        Ok(has_enrollment || has_account)
    }

    async fn ep_grants(&self, facts: &Facts, ep: &EportfolioRow, right: &str) -> Result<bool, Fallback> {
        let active = ep.workflow_state != "deleted";
        let deleted = ep.workflow_state == "deleted";
        let spam = is_spam(ep);
        let me = self.me();
        let is_owner = me == Some(ep.user_id);
        let enabled = self.eportfolios_enabled(facts, ep.user_id);

        match right {
            "read" => {
                if !active {
                    return Ok(false);
                }
                if is_owner && enabled {
                    return Ok(true);
                }
                if ep.public == Some(true) && !spam && enabled {
                    return Ok(true);
                }
                if self.can_moderate_owner(facts, ep.user_id).await? {
                    return Ok(true);
                }
                // Private portfolio with a session cookie may carry `session[:eportfolio_ids]`
                if !spam && enabled {
                    use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
                    let sess = SessionHash::from_ctx(&self.call.ctx);
                    return Ok(self.verified_portfolio == Some(ep.id)
                        || matches!(sess.get("eportfolio_ids"), Some(SessionVal::Array(ids))
                            if ids.contains(&SessionVal::Int(ep.id))));
                }
                Ok(false)
            }
            "delete" => {
                if !active {
                    return Ok(false);
                }
                if is_owner && enabled {
                    return Ok(true);
                }
                self.can_moderate_owner(facts, ep.user_id).await
            }
            "update" | "manage" => Ok(active && is_owner && enabled && !spam),
            "moderate" => {
                if !active {
                    return Ok(false);
                }
                self.can_moderate_owner(facts, ep.user_id).await
            }
            "restore" => {
                if !active && !deleted {
                    return Ok(false);
                }
                self.can_moderate_owner(facts, ep.user_id).await
            }
            _ => unreachable!("ep_grants callers pass a known right"),
        }
    }

    async fn ep_permissions_json(&self, facts: &Facts, ep: &EportfolioRow) -> Result<Value, Fallback> {
        Ok(json!({
            "create": self.can_create_eportfolio(facts).await?,
            "read": self.ep_grants(facts, ep, "read").await?,
            "delete": self.ep_grants(facts, ep, "delete").await?,
            "update": self.ep_grants(facts, ep, "update").await?,
            "manage": self.ep_grants(facts, ep, "manage").await?,
            "moderate": self.ep_grants(facts, ep, "moderate").await?,
            "restore": self.ep_grants(facts, ep, "restore").await?,
        }))
    }

    fn form_denied(&self, json: bool) -> Outcome {
        if json || self.xhr {
            Ok(self.unauthorized())
        } else {
            Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() }))
        }
    }

    fn unauthorized(&self) -> Response {
        if self.me().is_some() {
            self.call.error(ApiError::Unauthorized)
        } else if self.call.ctx.api {
            self.call.error(ApiError::Unauthenticated)
        } else {
            // `render_unauthorized_action` always sets no-cache headers even on XHR
            apply_cache_buster(web_unauthenticated(self.call), false, false)
        }
    }

    /// Eportfolio.spam_criteria_regexp quotes each configured phrase before
    /// applying case-insensitive word boundaries around the alternation.
    async fn spam_pattern(&self, setting: &str) -> Result<Option<regex::Regex>, Fallback> {
        let keywords = canvas_db::settings::get(self.pool, setting).await?.unwrap_or_default();
        let phrases = keywords.split(',')
            .map(|s| s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0' || c == '\u{b}'))
            .filter(|s| !s.is_empty())
            .map(regex::escape)
            .collect::<Vec<_>>();
        if phrases.is_empty() {
            return Ok(None);
        }
        regex::Regex::new(&format!(r"(?i)\b(?:{})\b", phrases.join("|")))
            .map(Some)
            .map_err(|err| Fallback::raised("RegexpError", err.to_string()))
    }

    /// Entries save their parent too. Check its title alongside the entry
    /// title, but only scan the String or :content of each saved section.
    async fn spam_match(&self, titles: &[&str], content: Option<&str>) -> Result<bool, Fallback> {
        use canvas_core::yaml::Value as Yaml;
        if let Some(pattern) = self.spam_pattern("eportfolio_title_spam_keywords").await?
            && titles.iter().any(|s| pattern.is_match(s))
        {
            return Ok(true);
        }
        let Some(raw) = content else { return Ok(false) };
        let Some(pattern) = self.spam_pattern("eportfolio_content_spam_keywords").await? else {
            return Ok(false);
        };
        let matches = |section: &Yaml| {
            section.as_str().or_else(|| section.get("content")?.as_str()).is_some_and(|s| pattern.is_match(s))
        };
        Ok(match crate::api::raised::yaml(raw)? {
            Yaml::Array(items) => items.iter().any(matches),
            item => matches(&item),
        })
    }

    async fn flag_spam(&self, id: i64, flagged: bool) -> Result<(), Fallback> {
        if flagged {
            store::moderate_eportfolio(self.pool, id, "flagged_as_possible_spam", self.now())
                .await.map_err(Fallback::after_write)?;
        }
        Ok(())
    }

    async fn ensure_defaults(&self, ep: &EportfolioRow) -> Result<EportfolioCategoryRow, Fallback> {
        let cats = store::list_categories(self.pool, ep.id).await?;
        let needs_category = cats.is_empty();
        let cat = match cats.into_iter().next() {
            Some(c) => c,
            None => {
                let now = self.now();
                // write-safety: default Home category; Rails' rerun finds it
                store::create_category(self.pool, ep.id, "Home", 1, "home", now).await?
            }
        };
        let entries = store::list_entries_for_category(self.pool, cat.id).await?;
        if entries.is_empty() {
            let flagged = ep.workflow_state != "deleted" && ep.spam_status.is_none()
                && self.spam_match(
                    &[ep.name.as_deref().unwrap_or_default(), if needs_category { "Home" } else { "" }, "Welcome"],
                    Some("--- Nothing entered yet\n"),
                ).await.map_err(Fallback::after_write)?;
            let now = self.now();
            store::create_entry(
                self.pool,
                ep.id,
                cat.id,
                1,
                "Welcome",
                None,
                Some(false),
                "welcome",
                Some("--- Nothing entered yet\n"),
                now,
            )
            .await?;
            store::touch_eportfolio(self.pool, ep.id, now).await?;
            self.flag_spam(ep.id, flagged).await?;
        }
        Ok(cat)
    }

    fn nested_param(&self, prefix: &str, key: &str) -> Option<String> {
        // Params merges a JSON body into the same tree as form keys.
        self.call.params.get(&format!("{prefix}[{key}]")).map(str::to_string)
    }

    fn top_param(&self, key: &str) -> Option<String> {
        self.call.params.get(key).map(str::to_string)
    }
}

fn parse_bool(s: &str) -> bool {
    match s.to_ascii_lowercase().as_str() {
        "yes" | "y" | "true" | "t" | "on" | "1" => true,
        "no" | "n" | "false" | "f" | "off" | "0" | "" => false,
        other => other.trim().parse::<i64>().unwrap_or(0) != 0,
    }
}

fn is_spam(ep: &EportfolioRow) -> bool {
    matches!(
        ep.spam_status.as_deref(),
        Some("marked_as_spam" | "flagged_as_possible_spam")
    )
}

// --- API actions ---

async fn api_index_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let raw_uid = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let Some(target_uid) = e.resolve_user_id(raw_uid).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let me = e.me().expect("require_user");
    let facts = e.load_facts(&[target_uid]).await?;
    let is_self = target_uid == me;
    if !is_self && !e.user_grants_right(&facts, target_uid, "moderate_user_content").await? {
        return Ok(e.unauthorized());
    }
    let include = e.call.params.array("include");
    let include_deleted = !is_self && include.iter().any(|s| s == "deleted");
    let rows = store::list_user_eportfolios(e.pool, target_uid, include_deleted).await?;
    let Some(page) = Page::from_params(&e.call.params, rows.len()) else {
        return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let items: Vec<Value> = page.slice(&rows).iter().map(eportfolio_api_json).collect();
    let base = format!("{}/api/v1/users/{raw_uid}/eportfolios", e.call.origin);
    let link = page.link_header(&base, &e.call.params);
    Ok(api::with_link(e.call.json(Value::Array(items)), &link))
}

async fn api_show_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_eportfolio(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return Ok(e.unauthorized());
    }
    Ok(e.call.json(eportfolio_api_json(&ep)))
}

async fn api_delete_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_eportfolio(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "delete").await? {
        return Ok(e.unauthorized());
    }
    let deleted = store::soft_delete_eportfolio(e.pool, ep.id, e.now()).await?;
    Ok(e.call.json(eportfolio_api_json(&deleted)))
}

async fn api_pages_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let raw_id = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let id = e.local_id(raw_id)?;
    let Some(ep) = store::find_eportfolio(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return Ok(e.unauthorized());
    }
    let rows = store::list_entries_for_eportfolio(e.pool, ep.id).await?;
    let Some(page) = Page::from_params(&e.call.params, rows.len()) else {
        return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut items = Vec::new();
    for entry in page.slice(&rows) {
        items.push(eportfolio_entry_api_json(entry)?);
    }
    let base = format!("{}/api/v1/eportfolios/{raw_id}/pages", e.call.origin);
    let link = page.link_header(&base, &e.call.params);
    Ok(api::with_link(e.call.json(Value::Array(items)), &link))
}

async fn api_moderate_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_eportfolio(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "moderate").await? {
        return Ok(e.unauthorized());
    }
    let spam_status = e.top_param("spam_status");
    let Some(status) = spam_status.as_deref().filter(|s| matches!(*s, "marked_as_safe" | "marked_as_spam")) else {
        return Ok(e.call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"error": "spam_status must be one of [\"marked_as_safe\", \"marked_as_spam\"]"}),
        )));
    };
    let updated = store::moderate_eportfolio(e.pool, ep.id, status, e.now()).await?;
    Ok(e.call.json(eportfolio_api_json(&updated)))
}

async fn api_moderate_all_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let raw_uid = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let Some(target_uid) = e.resolve_user_id(raw_uid).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let facts = e.load_facts(&[target_uid]).await?;
    if !e.user_grants_right(&facts, target_uid, "moderate_user_content").await? {
        return Ok(e.unauthorized());
    }
    let spam_status = e.top_param("spam_status");
    let Some(status) = spam_status.as_deref().filter(|s| matches!(*s, "marked_as_safe" | "marked_as_spam")) else {
        return Ok(e.call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"error": "spam_status must be one of [\"marked_as_safe\", \"marked_as_spam\"]"}),
        )));
    };
    store::moderate_all_user_eportfolios(e.pool, target_uid, status, e.now()).await?;
    Ok(e.call.json(Value::String("success".into())))
}

async fn api_restore_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_eportfolio(e.pool, id).await? else {
        return Ok(e.call.error(ApiError::NotFound));
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "restore").await? {
        return Ok(e.unauthorized());
    }
    let flagged = ep.spam_status.is_none()
        && e.spam_match(&[ep.name.as_deref().unwrap_or_default()], None).await?;
    let mut restored = store::restore_eportfolio(e.pool, ep.id, e.now()).await?;
    e.flag_spam(ep.id, flagged).await?;
    if flagged {
        restored.spam_status = Some("flagged_as_possible_spam".into());
    }
    Ok(e.call.json(eportfolio_api_json(&restored)))
}

// --- Web EportfoliosController JSON actions ---

async fn web_show_action(e: &mut Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let sess = verify_session(e, &ep);
    let e = &*e;
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return Ok(with_session(e, sess, e.unauthorized()));
    }
    let owner_url = match e.me() {
        None => None,
        Some(me) => {
            let profile = if !e.root_settings.truthy("enable_profiles") {
                false
            } else if me == ep.user_id {
                true
            } else {
                use crate::routes::inbox::address_book::AddressBook;
                let mut book = AddressBook::load(e.call, me, &[], &[]).await?;
                book.load_messageable_users(e.pool, &[ep.user_id], None, None, true).await?
                    .iter().any(|entry| entry.user.id == ep.user_id)
            };
            if profile {
                Some(format!("{}/about/{}", e.call.origin, ep.user_id))
            } else if me == ep.user_id {
                Some(format!("{}/profile", e.call.origin))
            } else if e.user_grants_right(&facts, ep.user_id, "view_statistics").await? {
                Some(format!("{}/users/{}", e.call.origin, ep.user_id))
            } else {
                None
            }
        }
    };
    e.ensure_defaults(&ep).await?;
    let ep = store::find_active_eportfolio(e.pool, ep.id)
        .await?
        .unwrap_or(ep);
    let mut val = eportfolio_api_json(&ep);
    if let Value::Object(ref mut m) = val {
        m.insert(
            "profile_url".into(),
            owner_url.map_or(Value::Null, Value::String),
        );
    }
    Ok(with_session(e, sess, e.call.json(val)))
}

/// `render json: record.errors` (`status`) when `validates :name, length:
/// { maximum: maximum_string_length }` fails, as `set_locale` left it.
async fn name_too_long(e: &Env<'_>, status: StatusCode) -> Outcome {
    crate::api::locale::english(&e.call.ctx, crate::api::locale::Context::None).await?;
    let errors = crate::api::error::record_errors(&[("name", "is too long (maximum is 255 characters)", "too_long")]);
    Ok(e.call.enc.render(status, errors))
}

/// Why `eportfolios#create` saved nothing.
enum CreateRefused {
    Unauthorized,
    NameTooLong,
}

/// What `eportfolios#create` saves, once it may.
struct NewEportfolio {
    facts: Facts,
    name: Option<String>,
    public: Option<bool>,
}

/// `eportfolios#create`'s checks before the save, for both formats.
async fn check_create(e: &Env<'_>) -> Result<Result<NewEportfolio, CreateRefused>, Fallback> {
    let me = e.me().expect("require_user");
    let facts = e.load_facts(&[me]).await?;
    if !e.can_create_eportfolio(&facts).await? {
        return Ok(Err(CreateRefused::Unauthorized));
    }
    let name = e.nested_param("eportfolio", "name");
    if name.as_deref().is_some_and(|n| n.chars().count() > 255) {
        return Ok(Err(CreateRefused::NameTooLong));
    }
    let public = e.nested_param("eportfolio", "public").map(|v| parse_bool(&v));
    Ok(Ok(NewEportfolio { facts, name, public }))
}

/// The save and `ensure_defaults`.
async fn save_eportfolio(e: &Env<'_>, new: &NewEportfolio) -> Result<store::EportfolioRow, Fallback> {
    let me = e.me().expect("require_user");
    let uuid = generate_securish_uuid();
    let ep = store::create_eportfolio(e.pool, me, new.name.as_deref(), new.public, &uuid, e.now()).await?;
    e.ensure_defaults(&ep).await.map_err(Fallback::after_write)?;
    Ok(store::find_active_eportfolio(e.pool, ep.id).await?.unwrap_or(ep))
}

/// `format.html`: the flash notice and a redirect to the new portfolio.
async fn web_create_html(e: &Env<'_>, headers: &axum::http::HeaderMap, uri: &axum::http::Uri) -> Outcome {
    use crate::routes::auth::session_cookie::SessionHash;
    let l = crate::api::locale::infer(&e.call.ctx, crate::api::locale::Context::None).await?;
    let new = match check_create(e).await? {
        Ok(new) => new,
        Err(CreateRefused::Unauthorized) => {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                no_context: true,
                ..Default::default()
            }));
        }
        Err(CreateRefused::NameTooLong) => {
            let mut req = page_req_from_call(e.call, headers, uri, true);
            return error_after_rce(&mut req, headers, false, StatusCode::INTERNAL_SERVER_ERROR).await;
        }
    };
    let ep = save_eportfolio(e, &new).await?;
    let key = &e.call.ctx.app.cookie_key;
    let now_ts = e.call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now_ts, e.call.ctx.session_expire_after);
    sess.flash_keep_set("notice", &crate::i18n::t(&l, "eportfolios.notices.created", "ePortfolio successfully created", &[]));
    let mut res = crate::redirect::found(&format!("{}/eportfolios/{}", e.call.origin, ep.id));
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(e.finish(res))
}

async fn web_create_action(e: &Env<'_>) -> Outcome {
    let new = match check_create(e).await? {
        Ok(new) => new,
        Err(CreateRefused::Unauthorized) => return Ok(e.unauthorized()),
        Err(CreateRefused::NameTooLong) => return name_too_long(e, StatusCode::BAD_REQUEST).await,
    };
    let ep = save_eportfolio(e, &new).await?;
    let facts = new.facts;
    let perms = e.ep_permissions_json(&facts, &ep).await?;
    let mut inner = eportfolio_as_json_map(&ep);
    inner.insert("permissions".into(), perms);
    let mut outer = Map::new();
    outer.insert("eportfolio".into(), Value::Object(inner));
    if e.top_param("include_redirect").is_some() {
        outer.insert(
            "eportfolio_url".into(),
            Value::String(format!("{}/eportfolios/{}", e.call.origin, ep.id)),
        );
    }
    Ok(e.call.json(Value::Object(outer)))
}

async fn web_update_action(e: &Env<'_>, params: Vec<(String, String)>, json: bool, headers: &axum::http::HeaderMap, uri: &axum::http::Uri) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    let (new_name, new_public, new_spam) = if e.ep_grants(&facts, &ep, "update").await? {
        let name = e.nested_param("eportfolio", "name").or_else(|| ep.name.clone());
        if name.as_deref().is_some_and(|n| n.chars().count() > 255) {
            if !json {
                let mut req = page_req_from_call(e.call, headers, uri, true);
                return error_after_rce(&mut req, headers, false, StatusCode::INTERNAL_SERVER_ERROR).await;
            }
            return name_too_long(e, StatusCode::BAD_REQUEST).await;
        }
        let public = match e.nested_param("eportfolio", "public") {
            Some(v) => Some(parse_bool(&v)),
            None => ep.public,
        };
        (name, public, ep.spam_status.clone())
    } else if e.ep_grants(&facts, &ep, "moderate").await? {
        let spam = e.nested_param("eportfolio", "spam_status");
        if let Some(ref s) = spam {
            if !matches!(s.as_str(), "flagged_as_possible_spam" | "marked_as_safe" | "marked_as_spam") {
                if !json {
                    let mut req = page_req_from_call(e.call, headers, uri, true);
                    return error_after_rce(&mut req, headers, false, StatusCode::INTERNAL_SERVER_ERROR).await;
                }
                let errors = crate::api::error::record_errors(&[(
                    "spam_status",
                    "is not included in the list",
                    "inclusion",
                )]);
                return Ok(e.call.enc.render(StatusCode::BAD_REQUEST, errors));
            }
        }
        (ep.name.clone(), ep.public, spam.or_else(|| ep.spam_status.clone()))
    } else {
        return e.form_denied(json);
    };
    let new_spam = if new_spam.is_none()
        && e.spam_match(&[new_name.as_deref().unwrap_or_default()], None).await?
    {
        Some("flagged_as_possible_spam".into())
    } else {
        new_spam
    };
    let notice = if json {
        None
    } else {
        let locale = crate::api::locale::infer(&e.call.ctx, crate::api::locale::Context::None).await?;
        Some(crate::i18n::t(&locale, "eportfolios.notices.updated", "ePortfolio successfully updated", &[]))
    };
    let updated = store::update_eportfolio(
        e.pool,
        ep.id,
        new_name.as_deref(),
        new_public,
        new_spam.as_deref(),
        e.now(),
    )
    .await?;
    e.ensure_defaults(&updated).await.map_err(Fallback::after_write)?;
    if let Some(notice) = notice {
        let mut session = crate::routes::auth::session_cookie::SessionHash::from_ctx(&e.call.ctx);
        session.flash_keep_set("notice", &notice);
        let mut res = crate::redirect::found(&format!("{}/eportfolios/{}", e.call.origin, ep.id));
        res.headers_mut().append(header::SET_COOKIE, session.to_set_cookie(&e.call.ctx.app.cookie_key, e.call.ctx.clock.now().timestamp()));
        res.extensions_mut().insert(crate::page::FlashSwept);
        return Ok(res);
    }
    let updated = store::find_active_eportfolio(e.pool, updated.id)
        .await?
        .unwrap_or(updated);
    let perms = e.ep_permissions_json(&facts, &updated).await?;
    let mut inner = eportfolio_as_json_map(&updated);
    inner.insert("permissions".into(), perms);
    let mut outer = Map::new();
    outer.insert("eportfolio".into(), Value::Object(inner));
    Ok(e.call.json(Value::Object(outer)))
}

async fn web_destroy_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "delete").await? {
        return Ok(e.unauthorized());
    }
    let deleted = store::soft_delete_eportfolio(e.pool, ep.id, e.now()).await?;
    let mut outer = Map::new();
    outer.insert("eportfolio".into(), Value::Object(eportfolio_as_json_map(&deleted)));
    Ok(e.call.json(Value::Object(outer)))
}

/// `eportfolios#destroy` as HTML: a flash notice and a redirect to the
/// user's profile.
async fn web_destroy_html(e: &Env<'_>, params: Vec<(String, String)>, headers: &axum::http::HeaderMap) -> Outcome {
    use crate::routes::auth::session_cookie::SessionHash;
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "delete").await? {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() }));
    }
    let me = e.me().ok_or(Fallback::LOGIN_REQUIRED)?;
    let key = &e.call.ctx.app.cookie_key;
    let now_ts = e.call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now_ts, e.call.ctx.session_expire_after);
    sess.flash_keep_set("notice", "ePortfolio successfully deleted");
    store::soft_delete_eportfolio(e.pool, ep.id, e.now()).await?;
    let mut res = crate::redirect::found(&format!("{}/about/{me}", e.call.origin));
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(e.finish(res))
}

/// Submission#attachments counts only associated rows in the current
/// version, even if an older attachment is still linked to this submission.
async fn attachment_count(pool: &PgPool, submission: i64, raw: Option<&str>) -> Result<i64, Fallback> {
    let ids = raw.unwrap_or_default().split(',')
        .filter_map(crate::api::find::where_id)
        .collect::<Vec<_>>();
    Ok(canvas_db::turnitin_rows::submission_attachments(pool, submission, &ids).await?.len() as i64)
}

/// `submission_json(s, s.assignment, @current_user, session)` plus the
/// eportfolio page's `assignment_name`, `course_name`, `attachment_count` and
/// `preview_url`, course by course.
async fn recent_submissions_json(
    e: &Env<'_>,
    me: i64,
    subs: &[(i64, i64, i64, Option<String>, Option<String>, Option<String>, NaiveDateTime)],
) -> Result<Vec<Value>, Fallback> {
    use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
    use canvas_serializers::submission::SubmissionArgs;
    use canvas_serializers::submissions_ext::{SubmissionExtrasNeed, SubmissionExtrasRows, full_submission_json};
    let call = e.call;
    let root = call.ctx.domain_root_account.id;
    let now = e.now();
    let enc_key = call.ctx.app.encryption_keys.current().as_str();
    let jwt_key = super::assignments::jwt_encryption_key()?;
    let mut by_id: std::collections::HashMap<i64, Value> = std::collections::HashMap::new();
    let mut courses: Vec<i64> = subs.iter().map(|s| s.2).collect();
    courses.sort_unstable();
    courses.dedup();
    for course in courses {
        let mine: Vec<_> = subs.iter().filter(|s| s.2 == course).collect();
        let need = AssignmentNeed {
            course: Some(course),
            assignments: mine.iter().map(|s| s.1).collect(),
            submissions: mine.iter().map(|s| s.0).collect(),
            viewer: Some(me),
            ..AssignmentNeed::default()
        };
        let mut rows = AssignmentRows::load(e.pool, &need, root, now).await?;
        crate::user_content::prerender_submissions(call, &mut rows, Some(me)).await;
        let extra_need = SubmissionExtrasNeed {
            submissions: need.submissions,
            assignments: need.assignments,
            viewer: Some(me),
            include_attachments: true,
            ..Default::default()
        };
        let extras = SubmissionExtrasRows::load(e.pool, &extra_need, &rows.submissions, root).await?;
        let (gscope, cw_scope) = rows.policy_scopes(Some(me), root);
        let files = extras.files_scope(Some(me), root);
        let mut perm = super::submissions::SubPerm::load(call, &gscope, &cw_scope, Some(&files)).await?;
        let out = perm
            .ask(|p| {
                let v = super::courses::view(call, p, &rows.base);
                let av = AssignmentView { view: &v, rows: &rows, encryption_key: enc_key, jwt_key };
                mine.iter()
                    .map(|s| {
                        let args = SubmissionArgs { submission: s.0, assignment: s.1, ..Default::default() };
                        full_submission_json(&av, &extras, &args).map(|(j, _)| (s.0, j))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?
            .map_err(Fallback::from)?;
        for (id, j) in out {
            by_id.insert(id, Value::Object(j));
        }
    }
    let mut items = Vec::with_capacity(subs.len());
    for s in subs {
        let mut j = by_id.remove(&s.0).ok_or(Fallback::NOT_FOUND)?;
        if let Value::Object(m) = &mut j {
            m.insert("assignment_name".into(), json!(s.3));
            m.insert("course_name".into(), json!(s.4));
            m.insert("attachment_count".into(), json!(attachment_count(e.pool, s.0, s.5.as_deref()).await?));
            m.insert(
                "preview_url".into(),
                // `context_url` here gives the path
                json!(format!("/courses/{}/assignments/{}/submissions/{me}", s.2, s.1)),
            );
        }
        items.push(j);
    }
    Ok(items)
}

async fn web_recent_submissions_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let raw_id = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let id = e.local_id(raw_id)?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return Ok(e.unauthorized());
    }
    if e.ep_grants(&facts, &ep, "manage").await? && e.me() == Some(ep.user_id) {
        let subs = store::owner_recent_submissions(e.pool, ep.user_id).await?;
        let Some(page) = Page::from_params(&e.call.params, subs.len()) else {
            return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let items = recent_submissions_json(e, ep.user_id, page.slice(&subs)).await?;
        let base = format!("{}/eportfolios/{raw_id}/recent_submissions", e.call.origin);
        let link = page.link_header(&base, &e.call.params);
        Ok(api::with_link(e.call.json(Value::Array(items)), &link))
    } else {
        Ok(e.call.json(Value::Array(vec![])))
    }
}

// --- EportfolioCategoriesController JSON actions ---

async fn cat_index_action(e: &Env<'_>, params: Vec<(String, String)>, json: bool) -> Outcome {
    let id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return e.form_denied(json);
    }
    if !json {
        return Ok(crate::redirect::found(&format!("{}/eportfolios/{id}", e.call.origin)));
    }
    let cats = store::list_categories(e.pool, ep.id).await?;
    let items: Vec<Value> = cats.iter().map(eportfolio_category_api_json).collect();
    Ok(e.call.json(Value::Array(items)))
}

async fn cat_show_action(e: &mut Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let ep_id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let cat_id = e.local_id(params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let sess = verify_session(e, &ep);
    let e = &*e;
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return Ok(with_session(e, sess, e.unauthorized()));
    }
    // `rescue ActiveRecord::RecordNotFound`: `flash[:notice]` and a
    // redirect to the portfolio
    let ep_id = ep.id;
    let missing = |sess: Option<crate::routes::auth::session_cookie::SessionHash>| async move {
        let mut sess = sess.unwrap_or_else(|| crate::routes::auth::session_cookie::SessionHash::from_ctx(&e.call.ctx));
        let locale = crate::api::locale::infer(&e.call.ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t(&locale, "eportfolio_categories.errors.missing_page", "Couldn't find that page", &[]);
        sess.flash_keep_set("notice", &msg);
        let res = crate::routes::modules::redirect_302(&format!("{}/eportfolios/{ep_id}", e.call.origin), false)?;
        Ok::<_, Fallback>(with_session(e, Some(sess), res))
    };
    let Some(cat) = store::find_category(e.pool, ep.id, cat_id).await? else {
        return missing(sess).await;
    };
    let entries = store::list_entries_for_category(e.pool, cat.id).await?;
    if entries.is_empty() {
        if e.ep_grants(&facts, &ep, "update").await? {
            let flagged = ep.spam_status.is_none()
                && e.spam_match(&[ep.name.as_deref().unwrap_or_default(), "New Page"], None).await?;
            let now = e.now();
            store::create_entry(
                e.pool,
                ep.id,
                cat.id,
                1,
                "New Page",
                Some(true),
                Some(true),
                "new-page",
                None,
                now,
            )
            .await?;
            store::touch_eportfolio(e.pool, ep.id, now).await?;
            e.flag_spam(ep.id, flagged).await?;
        } else {
            return missing(sess).await;
        }
    }
    // `eportfolio_page_attributes`: `Folder.unfiled_folder(@current_user)`
    if let Some(l) = &e.call.ctx.login {
        canvas_db::files_store::get_or_create_unfiled_folder(e.pool, "User", l.user.id, 0, e.now())
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(with_session(e, sess, e.call.json(eportfolio_category_api_json(&cat))))
}

async fn cat_create_action(e: &Env<'_>, params: Vec<(String, String)>, json: bool) -> Outcome {
    let ep_id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "update").await? {
        return e.form_denied(json);
    }
    let name = e
        .nested_param("eportfolio_category", "name")
        .unwrap_or_else(|| "Section Name".into());
    if name.chars().count() > 255 {
        if !json { return Err(Fallback::UNKNOWN_FORMAT); }
        return name_too_long(e, StatusCode::OK).await;
    }
    let base_slug = slug_for(&name);
    let match_cnt = store::count_category_slug(e.pool, ep.id, &base_slug, None).await?;
    let slug = if match_cnt > 0 {
        format!("{base_slug}_{}", match_cnt + 1)
    } else {
        base_slug
    };
    let flagged = ep.spam_status.is_none()
        && e.spam_match(&[&name, "New Page", ep.name.as_deref().unwrap_or_default()], None).await?;
    let pos = store::next_category_position(e.pool, ep.id).await?;
    let now = e.now();
    let cat = store::create_category(e.pool, ep.id, &name, pos, &slug, now).await?;
    store::create_entry(
        e.pool,
        ep.id,
        cat.id,
        1,
        "New Page",
        Some(true),
        Some(true),
        "new-page",
        None,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    store::touch_eportfolio(e.pool, ep.id, now).await?;
    e.flag_spam(ep.id, flagged).await?;
    if !json {
        return Ok(crate::redirect::found(&format!("{}/eportfolios/{ep_id}/categories/{cid}", e.call.origin, cid = cat.id)));
    }
    Ok(e.call.json(eportfolio_category_as_json(&cat)))
}

async fn cat_update_action(e: &Env<'_>, params: Vec<(String, String)>, json: bool) -> Outcome {
    let ep_id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let cat_id = e.local_id(params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "update").await? {
        return e.form_denied(json);
    }
    let Some(cat) = store::find_category(e.pool, ep.id, cat_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let new_name = e
        .nested_param("eportfolio_category", "name")
        .or_else(|| cat.name.clone())
        .unwrap_or_else(|| "Section Name".into());
    if new_name.chars().count() > 255 {
        if !json { return Err(Fallback::UNKNOWN_FORMAT); }
        return name_too_long(e, StatusCode::OK).await;
    }
    let slug = if cat.slug.as_deref().unwrap_or("").is_empty() || cat.name.as_deref() != Some(&new_name) {
        let base_slug = slug_for(&new_name);
        let match_cnt = store::count_category_slug(e.pool, ep.id, &base_slug, Some(cat.id)).await?;
        if match_cnt > 0 {
            format!("{base_slug}_{}", match_cnt + 1)
        } else {
            base_slug
        }
    } else {
        cat.slug.clone().unwrap_or_default()
    };
    let flagged = ep.spam_status.is_none()
        && e.spam_match(&[&new_name], None).await?;
    let updated = store::update_category(e.pool, cat.id, &new_name, &slug, e.now()).await?;
    e.flag_spam(ep.id, flagged).await?;
    if !json {
        return Ok(crate::redirect::found(&format!("{}/eportfolios/{ep_id}/categories/{cid}", e.call.origin, cid = updated.id)));
    }
    Ok(e.call.json(eportfolio_category_as_json(&updated)))
}

async fn cat_destroy_action(e: &Env<'_>, params: Vec<(String, String)>, json: bool) -> Outcome {
    let ep_id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let cat_id = e.local_id(params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "update").await? {
        return e.form_denied(json);
    }
    let Some(cat) = store::find_category(e.pool, ep.id, cat_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    store::delete_category(e.pool, &cat).await?;
    store::touch_eportfolio(e.pool, ep.id, e.now()).await?;
    if !json {
        return Ok(crate::redirect::found(&format!("{}/eportfolios/{ep_id}", e.call.origin)));
    }
    Ok(e.call.json(eportfolio_category_as_json(&cat)))
}

async fn cat_pages_action(e: &Env<'_>, params: Vec<(String, String)>) -> Outcome {
    let raw_ep = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let ep_id = e.local_id(raw_ep)?;
    let cat_id = e.local_id(params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return Ok(e.unauthorized());
    }
    let Some(cat) = store::find_category(e.pool, ep.id, cat_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let entries = store::list_entries_for_category(e.pool, cat.id).await?;
    let Some(page) = Page::from_params(&e.call.params, entries.len()) else {
        return Ok(e.call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut items = Vec::new();
    for entry in page.slice(&entries) {
        let mut obj = eportfolio_entry_api_json(entry)?;
        let entry_url = match (cat.slug.as_deref(), entry.slug.as_deref()) {
            (Some(cs), Some(es)) if !cs.is_empty() && !es.is_empty() => {
                Some(format!("/eportfolios/{}/{cs}/{es}", ep.id))
            }
            _ => None,
        };
        if let Value::Object(ref mut m) = obj {
            m.insert("entry_url".into(), entry_url.map_or(Value::Null, Value::String));
        }
        items.push(obj);
    }
    // Rails passes `api_v1_eportfolio_pages_url` here!
    let base = format!("{}/api/v1/eportfolios/{raw_ep}/pages", e.call.origin);
    let link = page.link_header(&base, &e.call.params);
    Ok(api::with_link(e.call.json(Value::Array(items)), &link))
}

// --- EportfolioEntriesController JSON actions ---

async fn entry_create_action(e: &Env<'_>, params: Vec<(String, String)>, json: bool) -> Outcome {
    let ep_id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "update").await? {
        return e.form_denied(json);
    }
    let raw_cat_id = e
        .nested_param("eportfolio_entry", "eportfolio_category_id")
        .ok_or(Fallback::NOT_FOUND)?;
    let cat_id = e.local_id(&raw_cat_id)?;
    let Some(cat) = store::find_category(e.pool, ep.id, cat_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let name = e
        .nested_param("eportfolio_entry", "name")
        .unwrap_or_else(|| "Page Name".into());
    if name.chars().count() > 255 {
        if !json { return Err(Fallback::UNKNOWN_FORMAT); }
        return name_too_long(e, StatusCode::OK).await;
    }
    let allow_comments = e
        .nested_param("eportfolio_entry", "allow_comments")
        .map(|v| parse_bool(&v));
    let show_comments = if allow_comments == Some(true) {
        e.nested_param("eportfolio_entry", "show_comments")
            .map(|v| parse_bool(&v))
    } else {
        Some(false)
    };
    let content_yaml = parse_content(e, &ep).await?;
    let base_slug = slug_for(&name);
    let match_cnt = store::count_entry_slug(e.pool, cat.id, &base_slug, None).await?;
    let slug = if match_cnt > 0 {
        format!("{base_slug}_{}", match_cnt + 1)
    } else {
        base_slug
    };
    if slug.chars().count() > 255 {
        if !json { return Err(Fallback::UNKNOWN_FORMAT); }
        crate::api::locale::english(&e.call.ctx, crate::api::locale::Context::None).await?;
        let errors = crate::api::error::record_errors(&[("slug", "is too long (maximum is 255 characters)", "too_long")]);
        return Ok(e.call.enc.render(StatusCode::OK, errors));
    }
    let flagged = ep.spam_status.is_none()
        && e.spam_match(&[&name, ep.name.as_deref().unwrap_or_default()], Some(&content_yaml)).await?;
    let pos = store::next_entry_position(e.pool, cat.id).await?;
    let now = e.now();
    let entry = store::create_entry(
        e.pool,
        ep.id,
        cat.id,
        pos,
        &name,
        allow_comments,
        show_comments,
        &slug,
        Some(&content_yaml),
        now,
    )
    .await?;
    store::touch_eportfolio(e.pool, ep.id, now).await?;
    e.flag_spam(ep.id, flagged).await?;
    if !json {
        return Ok(crate::redirect::found(&format!("{}/eportfolios/{ep_id}/entries/{eid}", e.call.origin, eid = entry.id)));
    }
    let mut obj = eportfolio_entry_api_json(&entry).map_err(Fallback::after_write)?;
    let entry_url = match (cat.slug.as_deref(), entry.slug.as_deref()) {
        (Some(cs), Some(es)) if !cs.is_empty() && !es.is_empty() => {
            Some(format!("/eportfolios/{}/{cs}/{es}", ep.id))
        }
        _ => None,
    };
    if let Value::Object(ref mut m) = obj {
        m.insert("entry_url".into(), entry_url.map_or(Value::Null, Value::String));
    }
    Ok(e.call.json(obj))
}

pub(crate) fn page_req_from_call(
    call: &Call,
    headers: &axum::http::HeaderMap,
    uri: &axum::http::Uri,
    html_format: bool,
) -> crate::page::Req {
    let hv = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let (scheme, host) = call
        .origin
        .split_once("://")
        .map(|(s, h)| (s.to_string(), h.to_string()))
        .unwrap_or_else(|| ("http".into(), "localhost".into()));
    let path = uri.path().to_string();
    let fullpath = uri.path_and_query().map(|pq| pq.as_str().to_string()).unwrap_or_else(|| path.clone());
    let mut ctx = call.ctx.clone();
    ctx.localized = true;
    crate::page::Req {
        ctx,
        params: call.params.clone(),
        host,
        scheme,
        path,
        fullpath,
        accept_language: hv("accept-language"),
        user_agent: hv("user-agent"),
        test_host: call.ctx.test_host.clone(),
        cdn_host: hv("x-canvas-test-cdn-host"),
        html_format,
    }
}

async fn entry_update_action(
    e: &Env<'_>,
    params: Vec<(String, String)>,
    json_fmt: bool,
    headers: &axum::http::HeaderMap,
    uri: &axum::http::Uri,
) -> Outcome {
    let ep_id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let entry_id = e.local_id(params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        if json_fmt || e.xhr {
            return Err(Fallback::NOT_FOUND);
        }
        let req = page_req_from_call(e.call, headers, uri, true);
        return not_found_after_rce(&req, headers, true).await;
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "update").await? {
        if json_fmt || e.xhr {
            return Ok(e.finish(e.unauthorized()));
        }
        let req = page_req_from_call(e.call, headers, uri, true);
        return unauthorized_after_rce(&req, headers, true).await;
    }
    let Some(entry) = store::find_entry(e.pool, ep.id, entry_id).await? else {
        if json_fmt || e.xhr {
            return Err(Fallback::NOT_FOUND);
        }
        let req = page_req_from_call(e.call, headers, uri, true);
        return not_found_after_rce(&req, headers, true).await;
    };
    let content_yaml = if e.top_param("section_count").is_some() {
        Some(parse_content(e, &ep).await?)
    } else {
        entry.content.clone()
    };
    let mut target_cat_id = entry.eportfolio_category_id;
    if let Some(raw_cat) = e.nested_param("eportfolio_entry", "eportfolio_category_id") {
        let cid = e.local_id(&raw_cat)?;
        if cid != target_cat_id {
            if store::find_category(e.pool, ep.id, cid).await?.is_none() {
                return Err(Fallback::NOT_FOUND);
            }
            target_cat_id = cid;
        }
    }
    let new_name = e
        .nested_param("eportfolio_entry", "name")
        .or_else(|| entry.name.clone())
        .unwrap_or_else(|| "Page Name".into());
    if new_name.chars().count() > 255 {
        let mut req = page_req_from_call(e.call, headers, uri, !json_fmt);
        return error_after_rce(&mut req, headers, true, StatusCode::UNPROCESSABLE_ENTITY).await;
    }
    let allow_comments = match e.nested_param("eportfolio_entry", "allow_comments") {
        Some(v) => Some(parse_bool(&v)),
        None => entry.allow_comments,
    };
    let show_comments = if allow_comments == Some(true) {
        match e.nested_param("eportfolio_entry", "show_comments") {
            Some(v) => Some(parse_bool(&v)),
            None => entry.show_comments,
        }
    } else {
        Some(false)
    };
    let slug = if entry.slug.as_deref().unwrap_or("").is_empty()
        || entry.name.as_deref() != Some(&new_name)
    {
        let base_slug = slug_for(&new_name);
        let match_cnt =
            store::count_entry_slug(e.pool, target_cat_id, &base_slug, Some(entry.id)).await?;
        if match_cnt > 0 {
            format!("{base_slug}_{}", match_cnt + 1)
        } else {
            base_slug
        }
    } else {
        entry.slug.clone().unwrap_or_default()
    };
    if slug.chars().count() > 255 {
        let mut req = page_req_from_call(e.call, headers, uri, !json_fmt);
        return error_after_rce(&mut req, headers, true, StatusCode::UNPROCESSABLE_ENTITY).await;
    }
    let flagged = ep.spam_status.is_none()
        && e.spam_match(&[&new_name, ep.name.as_deref().unwrap_or_default()], content_yaml.as_deref()).await?;
    let now = e.now();
    let updated = store::update_entry(
        e.pool,
        entry.id,
        target_cat_id,
        &new_name,
        allow_comments,
        show_comments,
        &slug,
        content_yaml.as_deref(),
        now,
    )
    .await?;
    store::touch_eportfolio(e.pool, ep.id, now).await?;
    e.flag_spam(ep.id, flagged).await?;
    if !json_fmt {
        let loc = format!("{}/eportfolios/{}/entries/{}", e.call.origin, ep.id, updated.id);
        return Ok(e.finish(crate::redirect::found(&loc)));
    }
    Ok(e.finish(e.call.json(eportfolio_entry_as_json(&updated).map_err(Fallback::after_write)?)))
}

async fn entry_destroy_action(e: &Env<'_>, params: Vec<(String, String)>, json: bool) -> Outcome {
    let ep_id = e.local_id(params.first().map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let entry_id = e.local_id(params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default())?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "update").await? {
        return e.form_denied(json);
    }
    let Some(entry) = store::find_entry(e.pool, ep.id, entry_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    store::delete_entry(e.pool, &entry).await?;
    store::touch_eportfolio(e.pool, ep.id, e.now()).await?;
    if !json {
        return Ok(crate::redirect::found(&format!("{}/eportfolios/{ep_id}/categories/{cid}", e.call.origin, cid = entry.eportfolio_category_id)));
    }
    Ok(e.call.json(eportfolio_entry_as_json(&entry).map_err(Fallback::after_write)?))
}

/// `EportfolioEntry#parse_content(params)`: builds Psych YAML for `content`.
async fn parse_content(e: &Env<'_>, ep: &EportfolioRow) -> Result<String, Fallback> {
    let cnt: usize = e
        .top_param("section_count")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0)
        .max(0) as usize;
    let mut items = Vec::new();
    for idx in 1..=cnt {
        let prefix = format!("section_{idx}");
        let stype = e.nested_param(&prefix, "section_type").unwrap_or_default();
        match stype.as_str() {
            "rich_text" | "html" => {
                // `Sanitize.clean(obj[:content] || "", CanvasSanitize::SANITIZE).strip`
                let raw = e.nested_param(&prefix, "content").unwrap_or_default();
                let clean = crate::user_content::sanitize(&raw)?;
                let content = clean.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0' || c == '\u{b}');
                if !content.is_empty() {
                    use canvas_core::yaml::{RubyValue as R, encode_ruby};
                    let item = R::Array(vec![R::Hash(vec![
                        (R::Symbol("section_type".into()), R::Str(stype.clone())),
                        (R::Symbol("content".into()), R::Str(content.to_string())),
                    ])]);
                    let doc = encode_ruby(&item);
                    let body = doc.strip_prefix("---\n").unwrap_or(&doc);
                    items.push(body.to_string());
                }
            }
            "submission" => {
                if let Some(raw_sid) = e.nested_param(&prefix, "submission_id").filter(|s| !s.is_empty()) {
                    let sid: i64 = raw_sid.trim().parse().unwrap_or(0);
                    if store::submission_exists_for_user(e.pool, ep.user_id, sid).await? {
                        items.push(format!("- :section_type: submission\n  :submission_id: {sid}\n"));
                    }
                }
            }
            "attachment" => {
                if let Some(raw_aid) = e.nested_param(&prefix, "attachment_id").filter(|s| !s.is_empty()) {
                    let aid: i64 = raw_aid.trim().parse().unwrap_or(0);
                    if store::active_attachment_exists_for_user(e.pool, ep.user_id, aid).await? {
                        items.push(format!("- :section_type: attachment\n  :attachment_id: {aid}\n"));
                    }
                }
            }
            _ => {}
        }
    }
    if items.is_empty() {
        Ok("---\n- No Content Added Yet\n".into())
    } else {
        let mut out = String::from("---\n");
        for item in items {
            out.push_str(&item);
        }
        Ok(out)
    }
}

// --- JSON serializers ---

fn fmt_time(t: NaiveDateTime) -> String {
    let dt = DateTime::<Utc>::from_naive_utc_and_offset(t, Utc);
    api::json::time(dt)
}

fn opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |v| Value::String(fmt_time(v)))
}

fn eportfolio_api_json(ep: &EportfolioRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(ep.id));
    m.insert("user_id".into(), json!(ep.user_id));
    m.insert("name".into(), json!(ep.name));
    m.insert("public".into(), json!(ep.public.unwrap_or(false)));
    m.insert("created_at".into(), json!(fmt_time(ep.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(ep.updated_at)));
    m.insert("workflow_state".into(), json!(ep.workflow_state));
    m.insert("deleted_at".into(), opt_time(ep.deleted_at));
    m.insert("spam_status".into(), json!(ep.spam_status));
    Value::Object(m)
}

fn eportfolio_as_json_map(ep: &EportfolioRow) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(ep.id));
    m.insert("user_id".into(), json!(ep.user_id));
    m.insert("name".into(), json!(ep.name));
    m.insert("public".into(), json!(ep.public));
    m.insert("created_at".into(), json!(fmt_time(ep.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(ep.updated_at)));
    m.insert("workflow_state".into(), json!(ep.workflow_state));
    m.insert("deleted_at".into(), opt_time(ep.deleted_at));
    m.insert("spam_status".into(), json!(ep.spam_status));
    m
}

fn eportfolio_category_api_json(cat: &EportfolioCategoryRow) -> Value {
    let category_url = cat
        .slug
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| format!("/eportfolios/{}/{s}", cat.eportfolio_id));
    let mut m = Map::new();
    m.insert("id".into(), json!(cat.id));
    m.insert("eportfolio_id".into(), json!(cat.eportfolio_id));
    m.insert("position".into(), json!(cat.position));
    m.insert("name".into(), json!(cat.name));
    m.insert("created_at".into(), json!(fmt_time(cat.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(cat.updated_at)));
    m.insert("category_url".into(), category_url.map_or(Value::Null, Value::String));
    Value::Object(m)
}

fn eportfolio_category_as_json(cat: &EportfolioCategoryRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(cat.id));
    m.insert("eportfolio_id".into(), json!(cat.eportfolio_id));
    m.insert("name".into(), json!(cat.name));
    m.insert("position".into(), json!(cat.position));
    m.insert("slug".into(), json!(cat.slug));
    m.insert("created_at".into(), json!(fmt_time(cat.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(cat.updated_at)));
    let mut outer = Map::new();
    outer.insert("eportfolio_category".into(), Value::Object(m));
    Value::Object(outer)
}

fn eportfolio_entry_api_json(entry: &EportfolioEntryRow) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(entry.id));
    m.insert("eportfolio_id".into(), json!(entry.eportfolio_id));
    m.insert("position".into(), json!(entry.position));
    m.insert("name".into(), json!(entry.name));
    m.insert("content".into(), decode_entry_content(entry.content.as_deref())?);
    m.insert("created_at".into(), json!(fmt_time(entry.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(entry.updated_at)));
    Ok(Value::Object(m))
}

fn eportfolio_entry_as_json(entry: &EportfolioEntryRow) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(entry.id));
    m.insert("eportfolio_id".into(), json!(entry.eportfolio_id));
    m.insert("eportfolio_category_id".into(), json!(entry.eportfolio_category_id));
    m.insert("position".into(), json!(entry.position));
    m.insert("name".into(), json!(entry.name));
    m.insert("allow_comments".into(), json!(entry.allow_comments));
    m.insert("show_comments".into(), json!(entry.show_comments));
    m.insert("slug".into(), json!(entry.slug));
    m.insert("content".into(), decode_entry_content(entry.content.as_deref())?);
    m.insert("created_at".into(), json!(fmt_time(entry.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(entry.updated_at)));
    let mut outer = Map::new();
    outer.insert("eportfolio_entry".into(), Value::Object(m));
    Ok(Value::Object(outer))
}

/// Decodes ActiveRecord `serialize :content` (Psych YAML) to a JSON `Value`.
fn decode_entry_content(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(s) = raw else {
        return Ok(Value::Null);
    };
    if !s.starts_with("---") {
        return Ok(Value::String(s.to_string()));
    }
    crate::api::raised::yaml_as_json(&crate::api::raised::yaml(s)?)
}

/// `name.to_url.presence || CanvasSlug.generate` (`infer_unique_slug`).
fn slug_for(name: &str) -> String {
    let slug = crate::stringex::to_url(name);
    if slug.is_empty() { crate::routes::auth::crypto::canvas_slug(None, 4) } else { slug }
}

/// `CanvasSlug.generate_securish_uuid`: 40-char base62 random token.
fn generate_securish_uuid() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut buf = [0u8; 40];
    getrandom::fill(&mut buf).expect("OS randomness");
    buf.iter()
        .map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_entry_content_yaml() {
        assert_eq!(decode_entry_content(None).unwrap(), Value::Null);
        assert_eq!(
            decode_entry_content(Some("--- Nothing entered yet\n")).unwrap(),
            json!("Nothing entered yet")
        );
        assert_eq!(
            decode_entry_content(Some("---\n- No Content Added Yet\n")).unwrap(),
            json!(["No Content Added Yet"])
        );
        assert_eq!(
            decode_entry_content(Some(
                "---\n- :section_type: html\n  :content: \"<strong>student</strong>\"\n"
            ))
            .unwrap(),
            json!([{"section_type": "html", "content": "<strong>student</strong>"}])
        );
        assert_eq!(
            decode_entry_content(Some(
                "---\n- :section_type: attachment\n  :attachment_id: 42\n"
            ))
            .unwrap(),
            json!([{"section_type": "attachment", "attachment_id": 42}])
        );
    }

    #[test]
    fn router_builds_without_conflicts() {
        let _ = routes();
    }
}
