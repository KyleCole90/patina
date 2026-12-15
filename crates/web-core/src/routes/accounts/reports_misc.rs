//! The part of `routes::accounts::reports_misc` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts/reports_misc.rs.

use axum::http::header;
use axum::response::Response;
use crate::api::Call;

/// `flash[key] = msg` written into the session cookie on an API answer.
pub fn add_flash_cookie(call: &Call, headers: &axum::http::HeaderMap, res: &mut Response, key: &str, msg: &str) {
    use crate::routes::auth::session_cookie::SessionHash;
    let cookie_key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, headers, now_ts);
    // `redirect_to` keeps the loaded flash; a render discards it
    if res.status().is_redirection() {
        sess.flash_keep_set(key, msg);
    } else {
        sess.flash_set(key, msg);
    }
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
}
