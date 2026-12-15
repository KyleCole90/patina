//! Route group `enrollments`:
//! - `SectionsController` (`sections.rs`)
//! - `TermsApiController` & `TermsController` (`terms.rs`)
//! - `EnrollmentsApiController` (`api.rs`)
//! - `TemporaryEnrollmentPairingsApiController` (`pairings.rs`)

pub(crate) mod api;
pub(crate) use api::compute_enrollment_state;
pub(crate) mod callbacks;
pub(crate) mod current_state;
mod pairings;
mod sections;
mod terms;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::header;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_core::id::GlobalId;
use canvas_db::enrollments_store::{self as store, AccountRow, CourseRow, SectionRow, TermRow, UserRow};
use chrono::{DateTime, NaiveDateTime};
use serde_json::Value;

use super::courses::{accept_language, english, unauthorized};
use super::ported;
use crate::api::{self as web_api, ApiError, Call, Fallback};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Sections API
        .route("/api/v1/courses/{course_id}/sections", ported(get(sections_index).post(sections_api_create)))
        .route("/api/v1/courses/{course_id}/sections.json", ported(get(sections_index).post(sections_api_create)))
        .route("/api/v1/courses/{course_id}/sections/{id}", ported(get(sections_api_course_show)))
        .route("/api/v1/sections/{id}", ported(get(sections_api_show).put(sections_api_update).delete(sections_api_destroy)))
        .route("/api/v1/sections/{id}/users", ported(get(sections_api_users)))
        .route("/api/v1/sections/{id}/users.json", ported(get(sections_api_users)))
        .route("/api/v1/sections/{id}/crosslist/{new_course_id}", ported(post(sections_api_crosslist)))
        .route("/api/v1/sections/{id}/crosslist", ported(delete(sections_api_uncrosslist)))
        .route("/api/v1/sections/{id}/crosslist.json", ported(delete(sections_api_uncrosslist)))
        // Sections web (non-API)
        .route("/courses/{course_id}/sections", ported(post(sections_web_create)))
        .route("/courses/{course_id}/sections/user_count", ported(get(sections_user_count)))
        .route(
            "/courses/{course_id}/sections/{id}",
            ported(
                get(sections_web_show)
                    .post(sections_web_method_override)
                    .put(sections_web_update)
                    .patch(sections_web_update)
                    .delete(sections_web_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/sections/{id}/crosslist/confirm/{new_course_id}",
            ported(get(sections_crosslist_check)),
        )
        .route(
            "/courses/{course_id}/sections/{id}/crosslist",
            ported(post(sections_web_crosslist).delete(sections_web_uncrosslist)),
        )
        // Terms API & web
        .route("/api/v1/accounts/{account_id}/terms", ported(get(terms_api_index).post(terms_api_create)))
        .route("/api/v1/accounts/{account_id}/terms.json", ported(get(terms_api_index).post(terms_api_create)))
        .route(
            "/api/v1/accounts/{account_id}/terms/{id}",
            ported(get(terms_api_show).put(terms_api_update).delete(terms_api_destroy)),
        )
        .route("/accounts/{account_id}/terms", ported(get(terms_web_index).post(terms_web_create)))
        .route(
            "/accounts/{account_id}/terms/{id}",
            ported(put(terms_web_update).patch(terms_web_update).delete(terms_web_destroy).post(terms_web_method_override)),
        )
        // Enrollments API
        .route("/api/v1/courses/{course_id}/enrollments", ported(get(enrollments_course_index).post(enrollments_course_create)))
        .route("/api/v1/courses/{course_id}/enrollments.json", ported(get(enrollments_course_index).post(enrollments_course_create)))
        .route("/api/v1/sections/{id}/enrollments", ported(get(enrollments_section_index).post(enrollments_section_create)))
        .route("/api/v1/sections/{id}/enrollments.json", ported(get(enrollments_section_index).post(enrollments_section_create)))
        .route("/api/v1/users/{user_id}/enrollments", ported(get(enrollments_user_index)))
        .route("/api/v1/users/{user_id}/enrollments.json", ported(get(enrollments_user_index)))
        .route("/api/v1/accounts/{account_id}/enrollments/{id}", ported(get(enrollments_show)))
        .route(
            "/api/v1/courses/{course_id}/enrollments/{id}",
            ported(delete(enrollments_destroy).post(enrollments_destroy_override)),
        )
        .route("/api/v1/courses/{course_id}/enrollments/{id}/accept", ported(post(enrollments_accept)))
        .route("/api/v1/courses/{course_id}/enrollments/{id}/accept.json", ported(post(enrollments_accept)))
        .route("/api/v1/courses/{course_id}/enrollments/{id}/reject", ported(post(enrollments_reject)))
        .route("/api/v1/courses/{course_id}/enrollments/{id}/reject.json", ported(post(enrollments_reject)))
        .route(
            "/api/v1/courses/{course_id}/enrollments/{id}/reactivate",
            ported(put(enrollments_reactivate).post(enrollments_reactivate_override)),
        )
        .route("/api/v1/courses/{course_id}/enrollments/{id}/reactivate.json", ported(put(enrollments_reactivate)))
        .route("/api/v1/courses/{course_id}/users/{user_id}/last_attended", ported(put(enrollments_last_attended)))
        .route("/api/v1/courses/{course_id}/users/{user_id}/last_attended.json", ported(put(enrollments_last_attended)))
        .route("/api/v1/accounts/{account_id}/bulk_enrollment", ported(post(enrollments_bulk)))
        .route("/api/v1/accounts/{account_id}/bulk_enrollment.json", ported(post(enrollments_bulk)))
        .route("/api/v1/temporary_enrollment_status", ported(get(enrollments_bulk_temp_status)))
        .route("/api/v1/temporary_enrollment_status.json", ported(get(enrollments_bulk_temp_status)))
        .route("/api/v1/users/{user_id}/temporary_enrollment_status", ported(get(enrollments_show_temp_status)))
        .route("/api/v1/users/{user_id}/temporary_enrollment_status.json", ported(get(enrollments_show_temp_status)))
        // Temporary Enrollment Pairings API
        .route(
            "/api/v1/accounts/{account_id}/temporary_enrollment_pairings",
            ported(get(pairings_index).post(pairings_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/temporary_enrollment_pairings.json",
            ported(get(pairings_index).post(pairings_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/temporary_enrollment_pairings/new",
            ported(get(pairings_new)),
        )
        .route(
            "/api/v1/accounts/{account_id}/temporary_enrollment_pairings/{id}",
            ported(get(pairings_show).delete(pairings_destroy)),
        )
}

// ---------------------------------------------------------------------------
// Axum handler wrappers
// ---------------------------------------------------------------------------

fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("");
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    accept.contains("application/json") || (xhr && !accept.contains("text/html"))
}

fn is_xhr(req: &Request) -> bool {
    req.headers().get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"))
}

/// The `cache_buster` after_action on whatever a web section action
/// rendered; a 404 is `require_context`'s, which halts before it.
fn web_buster(xhr: bool, out: Result<Response, Fallback>) -> Result<Response, Fallback> {
    match out {
        Ok(res) if res.status() != axum::http::StatusCode::NOT_FOUND => {
            Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
        }
        out => out,
    }
}

async fn sections_index(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| async move {
        let locale = crate::api::locale::course_locale_for(&call, &course).await?;
        let res = sections::index(call, course, lang).await?;
        crate::api::locale::localized(res, locale.as_deref()).await
    })
    .await
}

async fn sections_api_create(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| sections::create(call, course, true, lang, true)).await
}

async fn sections_web_create(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let xhr = is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move { web_buster(xhr, sections::create(call, course, false, lang, json).await) }).await
}

async fn sections_api_course_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| sections::api_show(call, Some(course), id, lang)).await
}

async fn sections_api_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| sections::api_show(call, None, id, lang)).await
}

async fn sections_api_users(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| sections::api_users(call, id, lang)).await
}

async fn sections_web_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if crate::api::format::segment(&course).is_err() || crate::api::format::split(&id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    if !wants_json(&req) {
        let headers = req.headers().clone();
        return crate::page::serve(app, req, move |r| sections::web_show_html(r, course, id, headers)).await;
    }
    let lang = accept_language(&req);
    let xhr = req.headers().get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    web_api::serve(app, req, move |call| async move {
        // `require_user`'s 401 halts before `cache_buster` runs
        let buster = !xhr && call.ctx.login.is_some();
        let mut res = super::courses::non_api_json(sections::api_show(call, Some(course), id, lang).await)?;
        if buster {
            // `cache_buster`, which the `/api/v1` route skips
            res.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            res.headers_mut().insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        }
        Ok(res)
    })
    .await
}

async fn sections_web_method_override(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let headers = req.headers().clone();
    let xhr = is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase);
        web_buster(xhr, match method.as_deref() {
            Some("put") | Some("patch") => sections::update(call, Some(course), id, false, lang, json, headers).await,
            Some("delete") => sections::destroy(call, Some(course), id, false, lang, json).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        })
    })
    .await
}

async fn sections_api_update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    web_api::serve_json(app, req, move |call| sections::update(call, None, id, true, lang, true, headers)).await
}

async fn sections_web_update(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let headers = req.headers().clone();
    let xhr = is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move {
        web_buster(xhr, sections::update(call, Some(course), id, false, lang, json, headers).await)
    })
    .await
}

async fn sections_api_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| sections::destroy(call, None, id, true, lang, true)).await
}

async fn sections_web_destroy(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let xhr = is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move {
        web_buster(xhr, sections::destroy(call, Some(course), id, false, lang, json).await)
    })
    .await
}

async fn sections_user_count(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| sections::user_count(call, course, lang)).await
}

async fn sections_crosslist_check(
    State(app): State<AppState>,
    Path((course, section, new_course)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| sections::crosslist_check(call, course, section, new_course, lang)).await
}

async fn sections_api_crosslist(
    State(app): State<AppState>,
    Path((section, new_course)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| {
        sections::crosslist(call, None, section, Some(new_course), true, lang, true)
    })
    .await
}

async fn sections_web_crosslist(
    State(app): State<AppState>,
    Path((course, section)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let xhr = is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move {
        web_buster(xhr, sections::crosslist(call, Some(course), section, None, false, lang, json).await)
    })
    .await
}

async fn sections_api_uncrosslist(State(app): State<AppState>, Path(section): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| sections::uncrosslist(call, None, section, true, lang, true)).await
}

async fn sections_web_uncrosslist(
    State(app): State<AppState>,
    Path((course, section)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = wants_json(&req);
    let xhr = is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move {
        web_buster(xhr, sections::uncrosslist(call, Some(course), section, false, lang, json).await)
    })
    .await
}

async fn terms_api_index(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| terms::api_index(call, account, lang)).await
}

async fn terms_web_index(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    if crate::api::format::segment(&account).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    if !wants_json(&req) {
        return crate::page::serve(app, req, move |r| terms::web_index_html(r, account)).await;
    }
    let lang = accept_language(&req);
    let xhr = is_xhr(&req);
    web_api::serve(app, req, move |call| async move {
        web_buster(xhr, terms::api_index(call, account, lang).await)
    }).await
}

async fn terms_api_show(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| terms::api_show(call, account, id, lang)).await
}

async fn terms_api_create(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| terms::create(call, account, true, lang)).await
}

async fn terms_web_create(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| terms::create(call, account, false, lang)).await
}

async fn terms_api_update(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| terms::update(call, account, id, true, lang)).await
}

async fn terms_web_update(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    web_api::serve_json(app, req, move |call| async move {
        let res = terms::update(call, account, id, false, lang).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

async fn terms_api_destroy(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| terms::destroy(call, account, id, true, lang)).await
}

async fn terms_web_destroy(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move {
        let res = terms::destroy(call, account, id, false, lang).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    }).await
}

// jQuery forms send PUT/DELETE as POST with `_method`; Rack rewrites it.
async fn terms_web_method_override(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    web_api::serve_json(app, req, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put") | Some("patch") => terms::update(call, account, id, false, lang).await,
            Some("delete") => {
                let res = terms::destroy(call, account, id, false, lang).await?;
                Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
            }
            // write-safety-reset: only the PUT, PATCH and DELETE arms can write.
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

async fn enrollments_course_index(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let (req, raw) = match crate::routes::raw_request::RawRequest::split(req).await {
        Ok(x) => x,
        Err(res) => return res,
    };
    web_api::serve(app, req, move |call| api::course_or_section_index(call, Some(course), None, lang, raw)).await
}

async fn enrollments_section_index(State(app): State<AppState>, Path(section): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let (req, raw) = match crate::routes::raw_request::RawRequest::split(req).await {
        Ok(x) => x,
        Err(res) => return res,
    };
    web_api::serve(app, req, move |call| api::course_or_section_index(call, None, Some(section), lang, raw)).await
}

async fn enrollments_user_index(State(app): State<AppState>, Path(user): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let (req, raw) = match crate::routes::raw_request::RawRequest::split(req).await {
        Ok(x) => x,
        Err(res) => return res,
    };
    web_api::serve(app, req, move |call| api::user_index(call, user, lang, raw)).await
}

async fn enrollments_show(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| api::show(call, account, id, lang)).await
}

async fn enrollments_course_create(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| api::create(call, Some(course), None, lang)).await
}

async fn enrollments_section_create(State(app): State<AppState>, Path(section): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| api::create(call, None, Some(section), lang)).await
}

async fn enrollments_destroy(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| api::destroy(call, course, id, lang)).await
}

async fn enrollments_destroy_override(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| async move {
        if call.params.get("_method").map(str::to_ascii_lowercase).as_deref() == Some("delete") {
            api::destroy(call, course, id, lang).await
        } else {
            Err(Fallback::method_override_or_no_route(call.params.get("_method")))
        }
    })
    .await
}

async fn enrollments_accept(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| api::accept(call, course, id, lang)).await
}

async fn enrollments_reject(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| api::reject(call, course, id, lang)).await
}

async fn enrollments_reactivate(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| api::reactivate(call, course, id, lang)).await
}

async fn enrollments_last_attended(
    State(app): State<AppState>,
    Path((course, user)): Path<(String, String)>,
    req: Request,
) -> Response {
    web_api::serve_json(app, req, move |call| api::last_attended(call, course, user)).await
}

async fn enrollments_reactivate_override(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| async move {
        if call.params.get("_method").map(str::to_ascii_lowercase).as_deref() == Some("put") {
            api::reactivate(call, course, id, lang).await
        } else {
            Err(Fallback::method_override_or_no_route(call.params.get("_method")))
        }
    })
    .await
}

async fn enrollments_bulk(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| api::bulk_enrollment(call, account, lang)).await
}

async fn enrollments_bulk_temp_status(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| api::bulk_temp_status(call, lang)).await
}

async fn enrollments_show_temp_status(State(app): State<AppState>, Path(user): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| api::show_temp_status(call, user, lang)).await
}

async fn pairings_create(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve_json(app, req, move |call| pairings::create(call, account, lang)).await
}

async fn pairings_index(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| pairings::index(call, account, lang)).await
}

async fn pairings_new(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| pairings::new(call, account, lang)).await
}

async fn pairings_destroy(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| pairings::destroy(call, account, id, lang)).await
}

async fn pairings_show(
    State(app): State<AppState>,
    Path((account, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    web_api::serve(app, req, move |call| pairings::show(call, account, id, lang)).await
}

// ---------------------------------------------------------------------------
// Shared helpers for `enrollments` submodules
// ---------------------------------------------------------------------------

pub(self) async fn check_english(call: &Call, lang: Option<&str>) -> Result<(), Fallback> {
    english(call, lang).await
}

pub(self) async fn check_english_course(call: &Call, course: &CourseRow) -> Result<(), Fallback> {
    let context = crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id);
    crate::api::locale::english(&call.ctx, context).await
}

pub(self) fn unauthorized_with_no_cache(call: &Call) -> Response {
    unauthorized(call)
}

/// `CoursePace#create_publish_progress` for each pace: a `course_pace_publish`
/// progress whose publish job runs `course_pace_publish_interval` seconds out.
/// Runs after the caller's save committed, so every error is after a write.
pub(self) async fn create_publish_progresses(call: &Call, pace_ids: &[i64]) -> Result<(), Fallback> {
    create_publish_progresses_at(call.ctx.app.db.default_pool(), call.ctx.clock.now_naive(), pace_ids).await
}

/// [`create_publish_progresses`] outside a request.
pub(self) async fn create_publish_progresses_at(pool: &canvas_db::PgPool, now: chrono::NaiveDateTime, pace_ids: &[i64]) -> Result<(), Fallback> {
    if pace_ids.is_empty() {
        return Ok(());
    }
    let secs: i64 = canvas_db::settings::get(pool, "course_pace_publish_interval")
        .await
        .map_err(Fallback::after_write)?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(300);
    for &id in pace_ids {
        crate::routes::pacing::enqueue_course_pace_publish(pool, id, None, now + chrono::TimeDelta::seconds(secs), now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

pub(self) async fn local_id(call: &Call, raw: &str) -> Result<i64, Fallback> {
    if let Some(none) = crate::api::find::no_row(raw) {
        return Ok(none);
    }
    let Some(id) = GlobalId::parse(raw) else {
        // `Api.sis_parse_id`: stripped digits are the id, anything else
        // (`12abc`) the `none` relation. Named keys are resolved by the caller.
        return Ok(crate::api::find::plain_id(raw)?.unwrap_or(crate::api::find::NO_ROW));
    };
    let shard = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
    if id.shard() != 0 && id.shard() != shard {
        return Ok(id.0);
    }
    Ok(id.local())
}

pub(self) fn is_root_account(a: &AccountRow) -> bool {
    a.root_account_id.is_none_or(|r| r == 0)
}

pub(self) async fn api_find_account(
    call: &Call,
    raw: &str,
    active_only: bool,
) -> Result<Result<AccountRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let row = match raw {
        "self" => store::account_by_id(pool, call.ctx.domain_root_account.id).await?,
        "site_admin" => {
            let sa = crate::site_admin::account(&call.ctx).await?;
            store::account_by_id(pool, sa.id).await?
        }
        "default" => {
            let def = crate::site_admin::default_account(&call.ctx).await?;
            store::account_by_id(pool, def.id).await?
        }
        other => {
            if let Some(sis) = other.strip_prefix("sis_account_id:") {
                store::account_by_sis(pool, call.ctx.domain_root_account.id, sis).await?
            } else {
                let id = local_id(call, other).await?;
                store::account_by_id(pool, id).await?
            }
        }
    };
    let Some(acc) = row else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if active_only && acc.workflow_state == "deleted" {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(acc))
}

pub(self) async fn api_find_course(call: &Call, raw: &str) -> Result<Result<CourseRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = call.ctx.domain_root_account.id;
    let row = if let Some(sis) = raw.strip_prefix("sis_course_id:") {
        store::course_by_sis(pool, root, sis).await?
    } else if let Some(int_id) = raw.strip_prefix("sis_integration_id:") {
        store::course_by_integration(pool, root, int_id).await?
    } else {
        let id = local_id(call, raw).await?;
        store::course_by_id(pool, id).await?
    };
    let Some(c) = row else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    // `get_context`: `@token ? Course : Course.active`, where `@token` is an
    // InstAccess token (not ported, so never present here)
    if c.workflow_state == "deleted" {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(c))
}

pub(self) async fn api_find_course_in_root(
    call: &Call,
    root_account_id: i64,
    raw: &str,
) -> Result<Result<CourseRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let row = if let Some(sis) = raw.strip_prefix("sis_course_id:") {
        store::course_in_root_by_sis(pool, root_account_id, sis).await?
    } else if let Some(int_id) = raw.strip_prefix("sis_integration_id:") {
        store::course_in_root_by_integration(pool, root_account_id, int_id).await?
    } else {
        let id = local_id(call, raw).await?;
        store::course_in_root_by_id(pool, root_account_id, id).await?
    };
    match row {
        Some(c) => Ok(Ok(c)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}

pub(self) async fn api_find_section(call: &Call, raw: &str) -> Result<Result<SectionRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = call.ctx.domain_root_account.id;
    let row = if let Some(sis) = raw.strip_prefix("sis_section_id:") {
        store::section_by_sis(pool, root, sis).await?
    } else if let Some(int_id) = raw.strip_prefix("sis_integration_id:") {
        store::section_by_integration(pool, root, int_id).await?
    } else {
        let id = local_id(call, raw).await?;
        store::section_by_id(pool, id).await?
    };
    match row {
        Some(s) => Ok(Ok(s)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}

pub(self) async fn api_find_course_section(
    call: &Call,
    course_id: i64,
    raw: &str,
) -> Result<Result<SectionRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = call.ctx.domain_root_account.id;
    let row = if let Some(sis) = raw.strip_prefix("sis_section_id:") {
        store::course_section_by_sis(pool, course_id, root, sis).await?
    } else if let Some(int_id) = raw.strip_prefix("sis_integration_id:") {
        store::course_section_by_integration(pool, course_id, root, int_id).await?
    } else {
        let id = local_id(call, raw).await?;
        store::course_section_by_id(pool, course_id, id).await?
    };
    match row {
        Some(s) => Ok(Ok(s)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}

pub(self) async fn api_find_term(
    call: &Call,
    root_account_id: i64,
    raw: &str,
) -> Result<Result<TermRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let row = if let Some(sis) = raw.strip_prefix("sis_term_id:") {
        store::term_by_sis(pool, root_account_id, sis).await?
    } else {
        let id = local_id(call, raw).await?;
        store::term_by_id(pool, root_account_id, id).await?
    };
    match row {
        Some(t) => Ok(Ok(t)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}

pub(self) async fn api_find_user(call: &Call, raw: &str) -> Result<Result<UserRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = call.ctx.domain_root_account.id;
    let row = if raw == "self" {
        // `api_find_all` maps `self` only `if @current_user`; nobody's is no row
        let Some(login) = call.ctx.login.as_ref() else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        store::user_by_id(pool, login.user.id).await?
    } else if let Some(sis) = raw.strip_prefix("sis_user_id:") {
        store::user_by_sis(pool, root, sis).await?
    } else if let Some(login) = raw.strip_prefix("sis_login_id:") {
        store::user_by_login(pool, root, login).await?
    } else if let Some(int_id) = raw.strip_prefix("sis_integration_id:") {
        store::user_by_integration(pool, root, int_id).await?
    } else {
        let id = local_id(call, raw).await?;
        store::user_by_id(pool, id).await?
    };
    match row {
        Some(u) => Ok(Ok(u)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}

pub(self) fn format_iso8601_opt(dt: Option<NaiveDateTime>) -> Value {
    dt.map_or(Value::Null, |t| Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
}

pub(self) fn parse_iso8601(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    // Ruby `Time.parse` accepts `YYYY-MM-DDTHH:MMZ` (missing seconds) and `YYYY-MM-DD HH:MM:SS UTC`
    if let Ok(dt) = DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M%#z") {
        return Some(dt.naive_utc());
    }
    if let Some(base) = s.strip_suffix('Z') {
        for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
            if let Ok(nt) = NaiveDateTime::parse_from_str(base, fmt) {
                return Some(nt);
            }
        }
    }
    if let Some(base) = s.strip_suffix(" UTC") {
        for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
            if let Ok(nt) = NaiveDateTime::parse_from_str(base, fmt) {
                return Some(nt);
            }
        }
    }
    for fmt in ["%Y-%m-%d %H:%M:%S %z", "%Y-%m-%dT%H:%M:%S%z"] {
        if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
            return Some(dt.naive_utc());
        }
    }
    None
}

/// `CanvasSlug.generate_securish_uuid`: 40 random alphanumerics (`Enrollment#assign_uuid`).
pub(self) fn random_uuid() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut buf = [0u8; 40];
    getrandom::fill(&mut buf).expect("OS randomness");
    buf.iter().map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char).collect()
}
