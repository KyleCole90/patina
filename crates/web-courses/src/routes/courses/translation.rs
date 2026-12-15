//! `TranslationController`:
//! - `POST /courses/:course_id/translate` (`translation#translate`)
//! - `POST /courses/:course_id/translate/feedback` (`translation#translation_feedback`)
//! - `POST /courses/:course_id/translate/paragraph` (`translation#translate_paragraph`)
//!
//! In Canvas, `Translation.available?` delegates to `CedarClient.enabled?`, which
//! returns `false`, so every action refuses via `render_unauthorized_action` after
//! running its `before_action` filters (`require_context` / `require_user`).

use axum::extract::{Path, Request, State};
use axum::response::Response;

use super::{Outcome, find_course_full, web_refuse_at, web_require_user};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::error_pages::ErrorAt;

/// `POST /courses/:course_id/translate` (`translation#translate`, skips CSRF).
pub async fn translate(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json_no_csrf(app, req, move |call| {
        translate_action(call, course_id, wants_json, false)
    })
    .await
}

/// `POST /courses/:course_id/translate/feedback` (`translation#translation_feedback`, skips CSRF).
pub async fn translation_feedback(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json_no_csrf(app, req, move |call| {
        translate_action(call, course_id, wants_json, true)
    })
    .await
}

/// `POST /courses/:course_id/translate/paragraph` (`translation#translate_paragraph`, CSRF checked).
pub async fn translate_paragraph(
    State(app): State<AppState>,
    Path(_course_id): Path<String>,
    req: Request,
) -> Response {
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        if wants_json && call.ctx.login.is_none() {
            let mut res = crate::routes::files::web_refuse(&call, true, Default::default())?;
            super::w16_b2::apply_cache_buster(&mut res, false);
            return Ok(res);
        }
        web_refuse_at(
            &call,
            wants_json,
            ErrorAt {
                no_context: true,
                js_env_from_view: true,
                page_no_cache: true,
                ..ErrorAt::default()
            },
        )
    })
    .await
}

async fn translate_action(
    call: Call,
    raw_course: String,
    wants_json: bool,
    needs_user: bool,
) -> Outcome {
    // `before_action :require_context` runs before `:require_user`.
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    if needs_user {
        let Some(login) = call.ctx.login.as_ref() else {
            return web_require_user(&call, wants_json);
        };
        if login.pseudonym.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
    } else if call.ctx.login.is_none() {
        if wants_json {
            let mut res = crate::routes::files::web_refuse(&call, true, Default::default())?;
            super::w16_b2::apply_cache_buster(&mut res, false);
            return Ok(res);
        }
        return crate::routes::modules::redirect_302(&format!("{}/login", call.origin), true);
    }
    web_refuse_at(&call, wants_json, ErrorAt::new("Course", course.id, None))
}
