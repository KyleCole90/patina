//! Wave 16 fuc-tail ports for `users`:
//! - `POST /api/v1/users/:id/clear_cache` (`users#clear_cache`)
//! - `DELETE /api/v1/users/:id` (`users#destroy`)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::users_destroy_rows as ddb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

use super::{Outcome, Perm, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

pub async fn clear_cache(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| clear_cache_action(call, id)).await
}

pub async fn destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| destroy_action(call, id)).await
}

/// `api_find(User, params[:id])`, then
/// `authorized_action(@domain_root_account, @current_user, :manage_site_settings)`.
async fn find_and_authorize(call: &Call, raw: &str) -> Result<Result<i64, Response>, Fallback> {
    let me = match require_user(call).await? {
        Ok(u) => u,
        Err(res) => return Ok(Err(res)),
    };
    let target = super::api_find_user(&call.ctx, raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::users_rows::find_user(pool, target).await?.is_none() {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    let root = call.ctx.domain_root_account.id;
    let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(root)], ..Default::default() };
    let mut perm = Perm::load(call, &scope).await?;
    let ok = perm
        .ask(|p| p.grants(p.account(AccountId(root)), Some(UserId(me)), "manage_site_settings"))
        .await?;
    if !ok {
        return Ok(Err(unauthorized(call)));
    }
    Ok(Ok(target))
}

async fn clear_cache_action(call: Call, raw: String) -> Outcome {
    let target = match find_and_authorize(&call, &raw).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let fake = crate::auth::is_fake_student(pool, target).await?;
    let mut tx = pool.begin().await?;
    canvas_db::enrollments_store::touch_user(&mut tx, target, now).await?;
    let gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, target, fake, now).await?;
    tx.commit().await?;
    super::sync_new_roots(&call, target, gained).await?;
    Ok(call.json(json!({ "status": "ok" })))
}

async fn destroy_action(call: Call, raw: String) -> Outcome {
    let target = match find_and_authorize(&call, &raw).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    // `remove_from_root_account(:all)`: logins, account admin rows,
    // channels and filters, student enrollments and group memberships;
    // observers, eportfolios and enrollment callbacks with further side
    // effects are left to Rails before the first write
    // write-safety: reads the scope; writes nothing
    let scope = ddb::destroy_scope(pool, target).await?;
    if scope.cascades {
        if let Some(reason) = canvas_db::fuc_tail3_rows::user_destroy_unported(pool, target).await? {
            return Err(Fallback(reason));
        }
    }
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    if scope.cascades {
        canvas_db::fuc_tail3_rows::delete_user_enrollments_and_memberships(&mut tx, target, now).await?;
    }
    for p in &scope.pseudonyms {
        let raw = crate::routes::auth::crypto::random_bytes::<15>();
        let token = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, raw);
        canvas_db::accounts_ext_rows::delete_pseudonym_for_removal(&mut tx, p.0, &token, now).await?;
    }
    canvas_db::accounts_ext_rows::retire_user_channels(&mut tx, target, now).await?;
    ddb::delete_all_user_associations(&mut tx, target).await?;
    ddb::mark_user_deleted(&mut tx, target, now).await?;
    ddb::delete_gradebook_filters(&mut tx, target).await?;
    tx.commit().await?;

    if canvas_db::settings::get(pool, "pseudonym_auditor_killswitch").await?.as_deref() != Some("true") {
        let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".to_string());
        let pid = std::process::id().to_string();
        for p in &scope.pseudonyms {
            canvas_db::auth_rows::insert_pseudonym_audit(
                pool, p.0, p.1, 0, "deleted", &hostname, &pid, &crate::page::uuid_v4(), None, now,
            )
            .await?;
        }
    }
    for (au, root) in &scope.account_users {
        ddb::soft_delete_account_user_unattributed(pool, *au, target, *root, &crate::page::uuid_v4(), now).await?;
    }
    Ok(call.json(json!({ "deleted": true, "status": "ok" })))
}

/// `UsersController#oauth` checks the plugin and the root's service
/// settings before starting authorization. Only Drive has an OAuth flow.
pub async fn oauth(State(app): State<AppState>, req: Request) -> Response {
    use axum::response::IntoResponse;
    use crate::routes::auth::login_redirect;
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    login_redirect::serve_user(app, req, move |r| async move {
        let name = match r.params.value("service") {
            Some(api::Param::Str(name)) => name.as_str(),
            Some(p) => return Err(Fallback::no_method_on("to_sym", p)),
            None => return Err(Fallback::nil_method("to_sym")),
        };
        if super::profile_settings::service_available(&r.ctx, name).await? {
            if name == "google_drive" {
                return Err(Fallback("users#oauth google_drive plugin enabled"));
            }
            // No template or explicit response for the other services.
            if !xhr && r.html_format {
                return Err(Fallback::UNKNOWN_FORMAT);
            }
            let mut res = axum::http::StatusCode::NO_CONTENT.into_response();
            super::profile_api::sync_fresh_session_ctx(&r.ctx, &mut res).await?;
            return Ok(login_redirect::cache_buster(xhr, res));
        }
        let me = r.ctx.login.as_ref().map(|l| l.user.id).expect("serve_user requires a login");
        let locale = crate::api::locale::infer(&r.ctx, crate::api::locale::Context::Account(r.ctx.domain_root_account.id)).await?;
        let msg = crate::i18n::t(&locale, "users.service_not_enabled", "That service has not been enabled", &[]);
        let res = crate::redirect::found(&format!("{}/about/{me}", r.base_url()));
        let res = crate::routes::auth::session_cookie::with_flash(&r.ctx, res, "error", &msg);
        Ok(login_redirect::cache_buster(xhr, res))
    }).await
}

/// `GET /oauth_success` (`users#oauth_success`, skips `require_user`).
pub async fn oauth_success(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let host_hdr = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let https = req
        .headers()
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        == Some("https");
    let raw_query = req.uri().query().map(str::to_string);
    api::serve(app, req, move |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let me = call.ctx.user_id();
        let default_port = if https { ":443" } else { ":80" };
        let req_host = host_hdr.strip_suffix(default_port).unwrap_or(&host_hdr);
        let fallback_url = match me {
            Some(uid) => format!("{}/about/{uid}", call.origin),
            None => format!("{}/", call.origin),
        };
        let oauth_request = if let Some(tok) = call.params.get("oauth_token") {
            canvas_db::users_rows::find_oauth_request(pool, tok, call.params.get("service")).await?
        } else if call.params.get("code").is_some()
            && call.params.get("state").is_some()
            && call.params.get("service") == Some("google_drive")
        {
            return Err(Fallback("users#oauth_success google_drive callback"));
        } else {
            None
        };

        let locale = super::profile_api::effective_locale(&call).await?;
        let res = match oauth_request {
            Some(ref r)
                if r.original_host_with_port.as_deref() == Some(req_host) && r.user_id == me =>
            {
                let target = r
                    .return_url
                    .as_deref()
                    .and_then(|u| crate::routes::auth::session_cookie::clean_return_to(u, &call.origin))
                    .unwrap_or(fallback_url);
                let mut res = crate::redirect::found(&target);
                // logged-in fresh session (e.g. X-Canvas-Test-Pseudonym) writes user_id
                if call.ctx.session_cookie.is_none()
                    && let Some(l) = &call.ctx.login
                    && matches!(l.source, crate::auth::Source::Session)
                {
                    let base = crate::session_sync::global_base(pool).await?;
                    let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
                    let mut sess = crate::routes::auth::session_cookie::SessionHash::from_ctx(&call.ctx);
                    sess.set_i64("user_id", gid);
                    res.headers_mut().append(
                        axum::http::header::SET_COOKIE,
                        sess.to_set_cookie(&call.ctx.app.cookie_key, call.ctx.clock.now().timestamp()),
                    );
                }
                res
            }
            Some(ref r) if r.original_host_with_port.as_deref() != Some(req_host) => {
                let target_host = r.original_host_with_port.as_deref().unwrap_or(req_host);
                let scheme = if https { "https" } else { "http" };
                let loc = match raw_query.as_deref().filter(|q| !q.is_empty()) {
                    Some(q) => format!("{scheme}://{target_host}/oauth_success?{q}"),
                    None => format!("{scheme}://{target_host}/oauth_success"),
                };
                let res = crate::redirect::found(&loc);
                if call.ctx.session_cookie.is_none() && call.ctx.login.is_none() {
                    if let Some(rc) = &call.ctx.request_context {
                        rc.forget_session_id();
                    }
                }
                res
            }
            _ => {
                let msg = crate::i18n::t(
                    &locale,
                    "users.oauth_fail",
                    "OAuth Request failed. Couldn't find valid request",
                    &[],
                );
                let res = crate::redirect::found(&fallback_url);
                crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg)
            }
        };
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    })
    .await
}

