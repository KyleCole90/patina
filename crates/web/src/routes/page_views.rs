//! `page_views#update`: the page's interaction seconds. The action renders
//! `{ok: true}`; `add_interaction_seconds` (in `page_view::layer`) does the
//! update after it.

use axum::Router;
use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::put;
use serde_json::json;

use super::grading_content::serve_web;
use super::ported;
use crate::AppState;
use crate::api::Fallback;

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/page_views/{id}",
        ported(put(update).patch(update).post(update_post)),
    )
}

async fn update(State(app): State<AppState>, req: Request) -> Response {
    serve_web(app, req, true, |c| async move { Ok(c.json(json!({ "ok": true }))) }).await
}

/// `navigator.sendBeacon`'s POST with `_method=PUT` or `PATCH` (`Rack::MethodOverride`).
async fn update_post(State(app): State<AppState>, req: Request) -> Response {
    serve_web(app, req, true, |c| async move {
        let method = c.params.get("_method").map(str::to_ascii_lowercase);
        match method.as_deref() {
            Some("put") => {
                if let Some(slot) = &c.ctx.page_view {
                    slot.method_override_put();
                }
            }
            Some("patch") => {}
            _ => return Err(Fallback("page_views POST without _method=put|patch")),
        }
        Ok(c.json(json!({ "ok": true })))
    })
    .await
}
