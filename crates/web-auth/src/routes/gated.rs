//! Actions that stop at a check that is off by default: Ada chat, study
//! tools, Canvas Career's user experiences, and the site admin's plugin
//! settings. Each answers the global `require_user` and its refusal here;
//! past it, the action goes to Rails.

pub use canvas_web_core::routes::gated::*;
use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use canvas_db::feature_flags::ContextRef;
use canvas_policy::facts::Settings;
use serde_json::json;
use yaml_rust2::Yaml;

use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::policy_flags::enabled;
use crate::routes::auth::session_cookie::SessionHash;
use crate::routes::courses::{english, english_context, find_course};
use crate::routes::sis_jobs::require_user;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/ada_chat_popup", ported(get(ada_chat_popup)))
        .route("/api/v1/courses/{course_id}/study_assist", ported(post(study_assist)))
        .route("/api/v1/career/enabled", ported(get(career_enabled)))
        .route("/api/v1/career/experience_summary", ported(get(career_experience_summary)))
        .route("/api/v1/career/switch_experience", ported(post(career_switch_experience)))
        .route("/career/switch_experience", ported(post(career_switch_experience)))
        .route("/api/v1/career/switch_role", ported(post(career_switch_role)))
        .route(
            "/api/v1/career/user_experiences",
            ported(post(create_user_experience).delete(destroy_user_experience)),
        )
        .route(
            "/api/v1/plugins/{id}",
            ported(
                get(crate::routes::registration::plugins::api_show)
                    .put(crate::routes::registration::plugins::api_update),
            ),
        )
        .route("/plugins", ported(get(crate::routes::registration::plugins::index)))
}

/// `AdaChatPopupController#show`: `not_found` unless the root account has
/// `ada_chatbot`, else `show.html.erb` without a layout, never framed. A
/// JSON request finds no template there.
async fn ada_chat_popup(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    let xhr = crate::page::error_pages::is_xhr(&headers);
    crate::page::serve(app, req, move |mut r| async move {
        if r.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let root = ContextRef::Account(r.ctx.domain_root_account.id);
        if !enabled(&r.ctx, root, "ada_chatbot").await? {
            return Err(Fallback::NOT_FOUND);
        }
        let mut res = if r.html_format {
            axum::response::IntoResponse::into_response(axum::response::Html(include_str!(
                "../../../web/templates/gated/ada_chat_popup.html"
            )))
        } else {
            // `render layout: false` only has an HTML template. Rails
            // rescues MissingTemplate at :info, without an ErrorReport.
            r.ctx.localized = true;
            crate::page::error_pages::render_missing_template_at(&mut r, &headers, Default::default()).await?
        };
        let success = res.status().is_success();
        let h = res.headers_mut();
        h.insert("x-frame-options", axum::http::HeaderValue::from_static("DENY"));
        // `after_action :cache_buster`, which skips an XHR
        if !xhr && success {
            h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            h.insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        }
        Ok(res)
    })
    .await
}

/// `StudyAssistController#create` up to `require_study_assist_enabled`.
async fn study_assist(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        english(&call, None).await?;
        let course = match find_course(&call, &raw).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        english_context(&call, &course).await?;
        if enabled(&call.ctx, ContextRef::Course(course.id), "study_assist").await? {
            // `require_student_access`, then `require_cedar_enabled`:
            // `CedarClient.enabled?` is false
            let e = match crate::routes::polls_ai::Env::new(&call).await? {
                Ok(e) => e,
                Err(err) => return Ok(call.error(err)),
            };
            if !e.course_grants(course.id, &["participate_as_student"]).await?[0] {
                return Ok(call.error(ApiError::Unauthorized));
            }
            let body = json!({ "error": "Study tools are temporarily unavailable." });
            return Ok(call.error(ApiError::Json(StatusCode::SERVICE_UNAVAILABLE, body)));
        }
        let body = json!({ "error": "Study tools aren't enabled for this course." });
        Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, body)))
    })
    .await
}

/// `CareerExperienceController#enabled`.
async fn career_enabled(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let enabled = career_affiliated(&call).await?;
        Ok(call.json(json!({ "enabled": enabled })))
    })
    .await
}

/// `CanvasCareer::UserExperiencesController#create`, behind
/// `require_feature_flag`'s `not_found` (a `RoutingError`) for an
/// institution with no career accounts: the user's experience under the
/// domain root, created or undestroyed.
async fn create_user_experience(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let me = match career_user(&call).await? {
            Ok(me) => me,
            Err(res) => return Ok(res),
        };
        use canvas_db::users_rows as db;
        let root = call.ctx.domain_root_account.id;
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        // `first_or_initialize`, then `undestroy` or `save!`
        match db::career_experience_first(pool, me, root).await? {
            None => db::career_experience_create(pool, me, root, now).await?,
            Some((id, state)) if state == "deleted" => {
                // `undestroy`'s `save!` runs the uniqueness validation over
                // active rows; the API rescues `RecordInvalid` with a 422
                if db::career_experience_active(pool, me, root).await?.is_some() {
                    api::locale::english(&call.ctx, api::locale::Context::None).await?;
                    return Ok(api::error::record_invalid(&call, &[("user_id", "has already been taken", "taken")]));
                }
                db::career_experience_set_state(pool, id, "active", now).await?;
            }
            Some(_) => {}
        }
        Ok(call.error(ApiError::Json(StatusCode::CREATED, json!({ "workflow_state": "active" }))))
    })
    .await
}

/// `CanvasCareer::UserExperiencesController#destroy`: the active experience
/// soft-deleted, else a 404 of its own.
async fn destroy_user_experience(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let me = match career_user(&call).await? {
            Ok(me) => me,
            Err(res) => return Ok(res),
        };
        use canvas_db::users_rows as db;
        let pool = call.ctx.app.db.default_pool();
        let Some(id) = db::career_experience_active(pool, me, call.ctx.domain_root_account.id).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "error": "user experience not found" }),
            )));
        };
        db::career_experience_set_state(pool, id, "deleted", call.ctx.clock.now_naive()).await?;
        Ok(call.json(json!({ "workflow_state": "deleted" })))
    })
    .await
}

/// The global `require_user`, then `require_feature_flag`: the user's id,
/// or the response either refusal renders.
async fn career_user(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    if !career_affiliated(call).await? {
        return Ok(Err(call.error(ApiError::Status(StatusCode::NOT_FOUND))));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback::LOGIN_REQUIRED)?;
    Ok(Ok(me))
}

/// `ExperienceResolver.career_affiliated_institution?`:
/// `root_account.settings[:horizon_account_ids].present?`.
async fn career_affiliated(call: &Call) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let text = canvas_db::notify_store::account_settings(pool, call.ctx.domain_root_account.id).await?;
    Ok(match Settings::parse(text.as_deref()).get("horizon_account_ids") {
        None | Some(Yaml::Boolean(false)) => false,
        Some(Yaml::String(s)) => !s.trim().is_empty(),
        Some(Yaml::Array(a)) => !a.is_empty(),
        Some(Yaml::Hash(h)) => !h.is_empty(),
        Some(_) => true,
    })
}

/// `GET /api/v1/career/experience_summary` (`CareerExperienceController#experience_summary`).
async fn career_experience_summary(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let me = call.ctx.user_id().ok_or(Fallback::LOGIN_REQUIRED)?;
        let summary = career_experience(&call.ctx, &headers, me, None).await?;
        Ok(call.json(json!({
            "current_app": summary.current,
            "available_apps": summary.available,
        })))
    })
    .await
}

/// `POST /api/v1/career/switch_experience` and `POST /career/switch_experience`.
async fn career_switch_experience(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = req.uri().path().starts_with("/api/") || crate::routes::inbox::wants_json(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        if call.ctx.api {
            if let Some(res) = require_user(&call)? {
                return Ok(res);
            }
        } else if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let exp = call.params.get("experience").unwrap_or("");
        if !matches!(exp, "academic" | "career") {
            let res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "error": "invalid_experience" })));
            return Ok(if call.ctx.api { res } else { crate::routes::auth::login_redirect::cache_buster(xhr, res) });
        }
        let pool = call.ctx.app.db.default_pool();
        let key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = if call.ctx.session_cookie.is_some() {
            SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after)
        } else {
            SessionHash::from_ctx(&call.ctx)
        };
        if call.ctx.session_cookie.is_none()
            && let Some(l) = &call.ctx.login
            && matches!(l.source, crate::auth::Source::Session)
        {
            let base = crate::session_sync::global_base(pool).await?;
            let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
            sess.set_i64("user_id", gid);
        }
        sess.set_str("career_experience_preference", exp);
        let mut res = if wants_json {
            call.json(json!({ "experience": exp }))
        } else {
            let loc = if exp == "career" {
                format!("{}/career", call.origin)
            } else {
                format!("{}/", call.origin)
            };
            crate::redirect::found(&loc)
        };
        if !call.ctx.api {
            res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        }
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        Ok(res)
    })
    .await
}

/// `POST /api/v1/career/switch_role`.
async fn career_switch_role(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = req.uri().path().starts_with("/api/") || crate::routes::inbox::wants_json(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let role = call.params.get("role").unwrap_or("");
        if !matches!(role, "learner" | "learning_provider") {
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "error": "invalid_role" }))));
        }
        let pool = call.ctx.app.db.default_pool();
        let key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = if call.ctx.session_cookie.is_some() {
            SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after)
        } else {
            SessionHash::from_ctx(&call.ctx)
        };
        if call.ctx.session_cookie.is_none()
            && let Some(l) = &call.ctx.login
            && matches!(l.source, crate::auth::Source::Session)
        {
            let base = crate::session_sync::global_base(pool).await?;
            let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
            sess.set_i64("user_id", gid);
        }
        sess.set_str("canvas_career_role_preference", role);
        let mut res = if wants_json {
            call.json(json!({ "role": role }))
        } else {
            let loc = crate::redirect::back_or(&headers, &call.origin, format!("{}/", call.origin))
                .unwrap_or_else(|| format!("{}/", call.origin));
            crate::redirect::found(&loc)
        };
        if !call.ctx.api {
            res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        }
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        Ok(res)
    })
    .await
}
