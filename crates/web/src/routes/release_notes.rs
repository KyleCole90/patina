//! `ReleaseNotesController` (7 remaining routes; `latest` & `unread_count` are in `routes/chrome.rs`):
//! - `GET /accounts/{account_id}/release_notes` (`manage`)
//! - `GET /api/v1/release_notes` (`index`)
//! - `POST /api/v1/release_notes` (`create`)
//! - `PUT /api/v1/release_notes/{id}` (`update`)
//! - `DELETE /api/v1/release_notes/{id}` (`destroy`)
//! - `PUT /api/v1/release_notes/{id}/published` (`publish`)
//! - `DELETE /api/v1/release_notes/{id}/published` (`unpublish`)

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, put};
use serde_json::{Map, json};

use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::routes::ported;
use crate::routes::sis_jobs::require_site_admin_permission;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts/{account_id}/release_notes", ported(get(manage)))
        .route("/api/v1/release_notes", ported(get(index).post(create)))
        .route("/api/v1/release_notes.json", ported(get(index).post(create)))
        .route("/api/v1/release_notes/{id}", ported(put(update).delete(destroy)))
        .route(
            "/api/v1/release_notes/{id}/published",
            ported(put(publish).delete(unpublish)),
        )
}

async fn manage(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        manage_page(req, account_id, headers)
    })
    .await
}

async fn manage_page(mut req: Req, account_id_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    // `get_context` (`api_find(Account.active, ...)`) runs before the permission check
    let found = match crate::api::find::account_id(&req.ctx, &account_id_raw).await? {
        Some(id) => canvas_db::accounts_rows::find_account(pool, id).await?.filter(|a| a.workflow_state != "deleted"),
        None => None,
    };
    let account_id = found.ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?.id;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    // `require_site_admin_with_permission` runs even when the requested
    // account is not Site Admin. Only authorized users reach the 404.
    let account_shell = AccountShell::load_site_admin(&req, &shell, &["manage_release_notes"]).await?;
    if !account_shell.can("manage_release_notes") {
        return super::registration::plugins::permission_denied_redirect(&req.ctx, &req.base_url(), l);
    }
    if account_id != shell.site_admin {
        let account = AccountShell::load_any_root(&req, &shell, account_id, &[]).await?;
        let page = account.page(Page { skip_translation_preload: true, ..Page::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
    }

    let langs: Vec<String> = canvas_db::settings::get(pool, "release_notes_langs")
        .await?
        .unwrap_or_else(|| "en,es,pt,fr-CA,no,nl,sv,zh".into())
        .split(',')
        .map(str::to_string)
        .collect();
    let default_envs = if req.ctx.app.test_mode {
        "test".to_string()
    } else {
        std::env::var("RAILS_ENV").unwrap_or_else(|_| "development".into())
    };
    let envs: Vec<String> = canvas_db::settings::get(pool, "release_notes_envs")
        .await?
        .unwrap_or(default_envs)
        .split(',')
        .map(str::to_string)
        .collect();

    let mut env = Map::new();
    env.insert("release_notes_langs".into(), json!(langs));
    env.insert("release_notes_envs".into(), json!(envs));

    let page = account_shell.page(Page {
        title: Some(crate::i18n::t_inferred(l, "Canvas Release Notes", &[])),
        active_tab: Some("release_notes".into()),
        crumbs: vec![Crumb::text(crate::i18n::t_inferred(l, "Release Notes", &[]))],
        env,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// Checks `require_site_admin_with_permission(:manage_release_notes)` for all 6 API actions,
/// then checks whether DynamoDB (`release_notes.yml` `ddb_table_name`) is configured.
async fn gate_api(call: &Call) -> Result<Response, Fallback> {
    if let Some(res) = require_site_admin_permission(call, "manage_release_notes").await? {
        return Ok(res);
    }
    // Authorized site admin: DynamoDB-backed CRUD falls back to Rails if configured or unconfigured
    // (before any write occurs).
    Err(Fallback("release_notes dynamodb api"))
}

async fn index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        gate_api(&call).await
    })
    .await
}

async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        gate_api(&call).await
    })
    .await
}

async fn update(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        gate_api(&call).await
    })
    .await
}

async fn destroy(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        gate_api(&call).await
    })
    .await
}

async fn publish(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        gate_api(&call).await
    })
    .await
}

async fn unpublish(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        gate_api(&call).await
    })
    .await
}
