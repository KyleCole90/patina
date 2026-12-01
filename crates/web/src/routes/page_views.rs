//! `page_views#update`: the page's interaction seconds. The action renders
//! `{ok: true}`; `add_interaction_seconds` (in `page_view::layer`) does the
//! update after it.

use axum::Router;
use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::put;
use serde_json::json;

use super::ported;
use crate::AppState;
use crate::api::{self, Fallback};

pub fn routes() -> Router<AppState> {
    Router::new().route("/page_views/{id}", ported(put(update).post(update_post)))
}

async fn update(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |c| async move { Ok(c.json(json!({ "ok": true }))) }).await
}

/// `navigator.sendBeacon`'s POST with `_method=PUT` (`Rack::MethodOverride`).
async fn update_post(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |c| async move {
        if !c.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("put")) {
            return Err(Fallback("page_views POST without _method=put"));
        }
        if let Some(slot) = &c.ctx.page_view {
            slot.method_override_put();
        }
        Ok(c.json(json!({ "ok": true })))
    })
    .await
}
