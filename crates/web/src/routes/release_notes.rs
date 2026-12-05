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
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, put};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, json};

use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::redirect;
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
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        manage_page(req, account_id)
    })
    .await
}

async fn manage_page(mut req: Req, account_id_raw: String) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    // `get_context` (`api_find(Account.active, ...)`) runs before the permission check
    let found = match crate::api::find::account_id(&req.ctx, &account_id_raw).await? {
        Some(id) => canvas_db::accounts_rows::find_account(pool, id).await?.filter(|a| a.workflow_state != "deleted"),
        None => None,
    };
    let account_id = found.ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?.id;
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("release_notes no site_admin"))?
        .id;

    // `require_site_admin_with_permission(:manage_release_notes)` runs as before_action
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        accounts: vec![AccountId(site_admin_id), AccountId(req.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
    let flag_env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin_id),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let allowed = flags
        .settle(&flag_env, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            p.grants(p.account(AccountId(site_admin_id)), me.map(UserId), "manage_release_notes")
        })
        .await?;
    if !allowed {
        return Ok(redirect::found(&format!("{}/", req.base_url())));
    }

    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    if account_id != site_admin_id {
        // the not-site-admin 404 for `self` or a padded id differs from Rails' (cache headers)
        if account_id_raw != account_id.to_string() {
            return Err(Fallback("release_notes 404 for a non-canonical account id"));
        }
        let nf_title = crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[]);
        let nf_h1 = redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]));
        let mut env = Map::new();
        env.insert("SENTRY_BOOT_MESSAGE".into(), json!("Invalid authenticity token on post"));
        let acct_shell = AccountShell::load(&req, &shell, account_id, &[]).await?;
        let mut p = acct_shell.page(Page {
            title: Some(nf_title),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            env,
            skip_translation_preload: true,
            content: format!("<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{nf_h1}</h1>\n</div>\n</div>\n"),
            ..Page::default()
        });
        p.crumbs.clear();
        p.crumb_ids.clear();
        let mut res = page::render(&req, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        return Ok(res);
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

    let account_shell = AccountShell::load_site_admin(&req, &shell, &[]).await?;
    let mut env = Map::new();
    env.insert("release_notes_langs".into(), json!(langs));
    env.insert("release_notes_envs".into(), json!(envs));

    let page = account_shell.page(Page {
        title: Some(crate::i18n::t_inferred(l, "Canvas Release Notes", &[])),
        active_tab: Some("release_notes"),
        crumbs: vec![Crumb::text(crate::i18n::t_inferred(l, "Release Notes", &[]))],
        env,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// Checks `require_site_admin_with_permission(:manage_release_notes)` for all 6 API actions,
/// then checks whether DynamoDB (`release_notes.yml` `ddb_table_name`) is configured.
async fn gate_api(call: &Call) -> Result<Option<Response>, Fallback> {
    if let Some(res) = require_site_admin_permission(call, "manage_release_notes").await? {
        return Ok(Some(res));
    }
    // Authorized site admin: DynamoDB-backed CRUD falls back to Rails if configured or unconfigured
    // (before any write occurs).
    Err(Fallback("release_notes dynamodb api"))
}

async fn index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if let Some(res) = gate_api(&call).await? {
            return Ok(res);
        }
        Err(Fallback("release_notes index"))
    })
    .await
}

async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(res) = gate_api(&call).await? {
            return Ok(res);
        }
        Err(Fallback("release_notes create"))
    })
    .await
}

async fn update(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(res) = gate_api(&call).await? {
            return Ok(res);
        }
        Err(Fallback("release_notes update"))
    })
    .await
}

async fn destroy(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if let Some(res) = gate_api(&call).await? {
            return Ok(res);
        }
        Err(Fallback("release_notes destroy"))
    })
    .await
}

async fn publish(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        if let Some(res) = gate_api(&call).await? {
            return Ok(res);
        }
        Err(Fallback("release_notes publish"))
    })
    .await
}

async fn unpublish(State(app): State<AppState>, Path(_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if let Some(res) = gate_api(&call).await? {
            return Ok(res);
        }
        Err(Fallback("release_notes unpublish"))
    })
    .await
}
