//! `LearnPlatformController#index_by_category` and `#filters`: without a
//! configured `learnplatform` plugin, `LearnPlatform::Api` answers `{}`.
//! The controller skips `require_user` and never loads the account.

use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::json;

use crate::AppState;
use crate::api::{self, Call, Fallback};

pub async fn products_categories(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, empty_unless_configured).await
}

pub async fn filters(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, empty_unless_configured).await
}

async fn empty_unless_configured(call: Call) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // a `plugin_settings` row may enable it with JWT credentials, and then
    // Rails calls the LearnPlatform service
    if canvas_db::outcomes_rubrics_rows::plugin_settings_by_name(pool, "learnplatform").await?.is_some() {
        return Err(Fallback("learn_platform plugin configured"));
    }
    Ok(call.json(json!({})))
}
