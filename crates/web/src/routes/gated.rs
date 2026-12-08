//! Actions that stop at a check that is off by default: Ada chat, study
//! tools, Canvas Career's user experiences, and the site admin's plugin
//! settings. Each answers the global `require_user` and its refusal here;
//! past it, the action goes to Rails.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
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
use crate::routes::courses::{english, english_context, find_course};
use crate::routes::sis_jobs::require_user;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/ada_chat_popup", ported(get(ada_chat_popup)))
        .route("/api/v1/courses/{course_id}/study_assist", ported(post(study_assist)))
        .route("/api/v1/career/enabled", ported(get(career_enabled)))
        .route("/api/v1/career/user_experiences", ported(post(user_experiences).delete(user_experiences)))
        .route("/api/v1/plugins/{id}", ported(get(plugin_api).put(plugin_api)))
        .route("/plugins", ported(get(plugins_index)))
}

/// `PluginsController`'s `require_setting_site_admin` on the API.
async fn plugin_api(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(res) = crate::routes::sis_jobs::require_site_admin_permission(&call, "manage_site_settings").await? {
            return Ok(res);
        }
        Err(Fallback("plugins API for a site admin"))
    })
    .await
}

/// `PluginsController#index` up to `require_setting_site_admin`: anyone
/// else logged in is sent home with the permission flash.
async fn plugins_index(State(app): State<AppState>, req: Request) -> Response {
    crate::page::serve(app, req, |mut req| async move {
        if req.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        req.ctx.localized = true;
        let shell = crate::page::Shell::load(&req).await?;
        let admin = crate::page::AccountShell::load_site_admin(&req, &shell, &["manage_site_settings"]).await?;
        if admin.can("manage_site_settings") {
            return Err(Fallback("plugins index for a site admin"));
        }
        let msg = crate::i18n::t(&shell.locale, "application.errors.permission_denied", "You don't have permission to access that page", &[]);
        crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &format!("{}/", req.base_url()), "error", &msg, false)
    })
    .await
}

/// `AdaChatPopupController#show`: `not_found` unless the root account has
/// `ada_chatbot`.
async fn ada_chat_popup(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let root = ContextRef::Account(call.ctx.domain_root_account.id);
        if enabled(&call.ctx, root, "ada_chatbot").await? {
            return Err(Fallback("ada_chat_popup with ada_chatbot on"));
        }
        Err(Fallback::NOT_FOUND)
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
            return Err(Fallback("study_assist with the flag on"));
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

/// `CanvasCareer::UserExperiencesController`: `require_feature_flag`'s
/// `not_found` (a `RoutingError`) for an institution with no career accounts.
async fn user_experiences(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        if career_affiliated(&call).await? {
            return Err(Fallback("career user experiences at a career institution"));
        }
        Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)))
    })
    .await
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
