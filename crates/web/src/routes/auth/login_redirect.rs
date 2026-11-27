//! `AuthenticationMethods#redirect_to_login` for an HTML GET with nobody
//! logged in: `store_location`, a warning flash, then `302 /login`.
//! `ApplicationController` runs `require_user` for every action that
//! doesn't skip it; [`serve_user`] is [`page::serve`] for those actions.

use std::future::Future;

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;

use super::session_cookie::{SessionHash, SessionVal, clean_return_to, marshal_hash};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Req};

/// [`page::serve`] for an action behind `require_user`: nobody logged in
/// is redirected to the login page before the handler runs.
pub async fn serve_user<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Response, Fallback>>,
{
    let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    page::serve(app, req, move |r| async move {
        if r.ctx.login.is_none() {
            return redirect_to_login(&r, cookie.as_deref());
        }
        handler(r).await
    })
    .await
}

pub(crate) fn redirect_to_login(req: &Req, cookie: Option<&str>) -> Result<Response, Fallback> {
    if req.ctx.login.is_some() {
        return Err(Fallback("redirect_to_login with a login"));
    }
    // `fix_ms_office_redirects` renders an empty 200 instead
    let ua = req.user_agent.as_deref().unwrap_or_default();
    if ua.contains("ms-office") || ua.contains("Word/") {
        return Err(Fallback("ms_office login redirect"));
    }
    if req.params.get("canvas_login").is_some() || req.params.get("authentication_provider").is_some() {
        return Err(Fallback("login redirect params"));
    }
    if !req.ctx.app.test_mode {
        return Err(Fallback("login redirect outside test mode"));
    }
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("login redirect without cookie key"))?;
    if req.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash) {
        return Err(Fallback("login redirect with session state"));
    }
    let now = req.ctx.clock.now().timestamp();
    let mut sess = match (req.ctx.session.as_ref(), cookie) {
        (Some(_), Some(c)) => {
            let mut h = HeaderMap::new();
            h.insert(header::COOKIE, HeaderValue::from_str(c).map_err(|_| Fallback("cookie header"))?);
            SessionHash::from_headers_with_expiry(key, &h, now, req.ctx.session_expire_after)
        }
        _ => SessionHash::default(),
    };
    let origin = req.base_url();
    let return_to = clean_return_to(&req.fullpath, &origin).ok_or(Fallback("login redirect return_to"))?;
    sess.set_str("return_to", &return_to);
    // the incoming flash is swept; only this request's warning survives
    sess.delete("flash");
    if req.path != "/" {
        let msg = "You must be logged in to access this page";
        sess.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                ("flashes", marshal_hash(vec![("warning", SessionVal::str_utf8(msg))])),
            ]),
        );
    }
    let mut res = crate::redirect::found(&format!("{origin}/login"));
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}
