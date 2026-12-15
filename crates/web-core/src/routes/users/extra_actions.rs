//! The part of `routes::users::extra_actions` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/extra_actions.rs.

use axum::http::{HeaderMap, header};
use axum::response::Response;
use canvas_db::users_rows as db;
use crate::api::{Call, Fallback};
use crate::routes::auth::session_cookie::SessionHash;

/// `load_user`'s `become_user_id`: a user who may act as the target goes to
/// the act-as page, with `session[:masquerade_return_to]` set to this page.
/// `None` when Rails carries on with the action.
pub async fn become_user_redirect(
    call: &Call,
    headers: &HeaderMap,
    path: &str,
) -> Result<Option<Response>, Fallback> {
    become_user_redirect_at(&call.ctx, &call.params, &call.origin, headers, path).await
}

/// [`become_user_redirect`] from a request's parts.
pub async fn become_user_redirect_at(
    ctx: &crate::ctx::Ctx,
    params: &crate::api::Params,
    origin: &str,
    headers: &HeaderMap,
    path: &str,
) -> Result<Option<Response>, Fallback> {
    let Some(raw) = params.get("become_user_id") else {
        return Ok(None);
    };
    let Some(login) = ctx.login.as_ref() else {
        return Ok(None);
    };
    // `User.where(id: params[:become_user_id]).first`: empty string casts to nil,
    // non-empty strings cast via Ruby/AR integer conversion (`to_i`).
    if raw.is_empty() {
        return Ok(None);
    }
    let target_id = crate::api::paginate::ruby_to_i(raw);
    let pool = ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(None);
    }
    let key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    let mut sh = SessionHash::from_headers(key, headers, now_ts);
    // `session[:become_user_id].to_i`
    let current = ctx
        .session
        .as_ref()
        .and_then(|s| s.become_user_id.as_deref())
        .map_or(0, crate::api::paginate::ruby_to_i);
    if target_id == current {
        return Ok(None);
    }
    let masquerader = login
        .real
        .as_ref()
        .map(|r| r.user.id)
        .unwrap_or(login.user.id);
    if !crate::auth::can_masquerade(ctx, target_id, masquerader).await? {
        return Ok(None);
    }
    let q = params.to_query(&["become_user_id", "become_teacher", "become_student", "me"]);
    let return_to = if q.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{q}")
    };
    sh.set_str("masquerade_return_to", &return_to);
    let mut res = crate::redirect::found(&format!("{}/users/{target_id}/masquerade", origin));
    res.headers_mut()
        .append(header::SET_COOKIE, sh.to_set_cookie(key, now_ts));
    Ok(Some(res))
}
