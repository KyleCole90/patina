//! Wave 16 fuc-tail ports for `users`:
//! - `POST /api/v1/users/:id/clear_cache` (`users#clear_cache`)
//! - `DELETE /api/v1/users/:id` (`users#destroy`)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::users_destroy_rows as ddb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

use super::{Outcome, Perm, parse_user_param, require_user, unauthorized};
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
    let target = parse_user_param(raw, me)?;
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
    let mut tx = pool.begin().await?;
    // `clear_caches`: `clear_cache_key` (Redis) and `touch`
    canvas_db::enrollments_store::touch_user(&mut tx, target, now).await?;
    if !canvas_db::courses_rows::update_account_associations(&mut tx, &[target]).await? {
        let _ = tx.rollback().await;
        return Err(Fallback("users#clear_cache account associations"));
    }
    tx.commit().await?;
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
        let mut raw = [0u8; 15];
        getrandom::fill(&mut raw).map_err(|_| Fallback("random token"))?;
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

/// `GET /oauth` (`users#oauth`). Only `google_drive` with its plugin off is
/// ported: `feature_and_service_enabled?` is false, so the flash error and a
/// redirect to the profile.
pub async fn oauth(State(app): State<AppState>, req: Request) -> Response {
    let cookie = req.headers().get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| async move {
        if r.params.get("service") != Some("google_drive") {
            return Err(Fallback("users#oauth service other than google_drive"));
        }
        let pool = r.ctx.app.db.default_pool();
        if canvas_db::gradebook_rows::plugin_setting_enabled(pool, "google_drive").await? {
            return Err(Fallback("users#oauth google_drive plugin enabled"));
        }
        let me = r.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback("users#oauth login"))?;
        let mut res = crate::redirect::found(&format!("{}/about/{me}", r.base_url()));
        flash_error(&r, cookie.as_deref(), &mut res, "That service has not been enabled")?;
        Ok(crate::routes::auth::login_redirect::no_cache(res))
    })
    .await
}

/// `flash[:error] = msg` on a redirect: the session cookie with the new flash.
fn flash_error(r: &crate::page::Req, cookie: Option<&str>, res: &mut Response, msg: &str) -> Result<(), Fallback> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    use axum::http::{HeaderMap, HeaderValue, header};
    let key = r.ctx.app.cookie_key.as_ref().ok_or(Fallback("flash without cookie key"))?;
    if r.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash) {
        return Err(Fallback("flash with session state"));
    }
    let now = r.ctx.clock.now().timestamp();
    let mut h = HeaderMap::new();
    if let Some(c) = cookie {
        h.insert(header::COOKIE, HeaderValue::from_str(c).map_err(|_| Fallback("cookie header"))?);
    }
    let mut sess = SessionHash::from_headers_with_expiry(key, &h, now, r.ctx.session_expire_after);
    let flash = marshal_hash(vec![
        ("discard", SessionVal::Array(Vec::new())),
        (
            "flashes",
            marshal_hash(vec![("error", SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8))]),
        ),
    ]);
    sess.set("flash", flash);
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(())
}
