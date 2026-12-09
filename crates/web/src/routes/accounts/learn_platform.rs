//! `LearnPlatformController`: without a configured `learnplatform` plugin,
//! `LearnPlatform::Api` answers `{}` to every action. The controller skips
//! `require_user` and never loads the account.

use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::json;

use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

pub async fn products_categories(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, empty_unless_configured).await
}

pub async fn filters(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, empty_unless_configured).await
}

/// `index_by_organization`, `show` and `custom_filters`.
pub async fn other(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, empty_unless_configured).await
}

/// `index`: `params[:q][:canvas_integrated_only] = true` before the API call.
pub async fn index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        // the controller has no `require_context`: no `@context` in the report
        crate::after_write::note_no_context();
        match call.params.value("q") {
            Some(Param::Hash(_)) => {}
            None | Some(Param::Null) => return Err(Fallback::nil_method("[]=")),
            Some(Param::Str(_) | Param::List(_)) => {
                return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
            }
            Some(_) => return Err(Fallback("learn_platform index scalar q")),
        }
        empty_unless_configured(call).await
    })
    .await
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
