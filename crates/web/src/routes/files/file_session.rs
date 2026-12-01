//! `GET /file_session/clear` (`LoginController#clear_file_session`): the
//! login page's image on the files host drops the file access grant from
//! the session after a logout.

use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;

use crate::AppState;
use crate::api::{self, Fallback};
use crate::routes::auth::session_cookie::{SessionHash, clean_return_to};

pub(super) async fn clear_file_session(State(app): State<AppState>, mut req: Request) -> Response {
    // `load_user`'s `invalidate_session` is ported below
    req.extensions_mut().insert(crate::ctx::AllowVoidedSession);
    let headers = req.headers().clone();
    let fullpath = req.uri().path_and_query().map_or("/", |p| p.as_str()).to_string();
    api::serve(app, req, move |call| async move {
        // `load_user` destroys a session it finds void (logged out since,
        // suspended); with the test header standing in for the login record,
        // the cookie still carries the refresh time Rails checks
        let test_login = call.ctx.app.test_mode && headers.contains_key("x-canvas-test-pseudonym");
        let stale = test_login
            || call.ctx.session.as_ref().is_some_and(|s| s.credentials.is_some() || s.persistence_token.is_some());
        let voided = call.ctx.voided_session;
        if voided && crate::routes::auth::session_cookie::has_remember_me_cookie(&headers) {
            // `PseudonymSession#destroy` also clears the remember-me cookie
            return Err(Fallback("file_session voided session with remember me"));
        }
        if stale && call.ctx.login.is_none() && !voided {
            return Err(Fallback("file_session invalidated session"));
        }
        if call.ctx.login.as_ref().is_some_and(|l| l.real.is_some() || !matches!(l.source, crate::Source::Session)) {
            return Err(Fallback("file_session masquerade or token"));
        }
        if call.ctx.api || !call.ctx.app.test_mode {
            return Err(Fallback("file_session outside test mode"));
        }
        let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("session without a cookie key"))?;
        let now = call.ctx.clock.now().timestamp();
        let (mut session, mut res) = if voided {
            // `invalidate_session`: `destroy_session` (a fresh session), then
            // `redirect_to_login` for a login controller action other than `new`
            let mut session = SessionHash::default();
            let return_to = clean_return_to(&fullpath, &call.origin).ok_or(Fallback("login redirect return_to"))?;
            session.set_str("return_to", &return_to);
            if !session.flash_keep_set("warning", "You must be logged in to access this page") {
                return Err(Fallback("login redirect flash shape"));
            }
            (session, crate::redirect::found(&format!("{}/login", call.origin)))
        } else {
            let mut session = SessionHash::from_headers_with_expiry(key, &headers, now, call.ctx.session_expire_after);
            session.delete("file_access_user_id");
            session.delete("file_access_expiration");
            session.set_str("permissions_key", &crate::file_store::generate_uuid_v4_like());
            // the flash this request loaded is swept
            session.delete("flash");
            let mut res = Response::new(axum::body::Body::from("ok"));
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
            (session, res)
        };
        let sid = session.ensure_session_id();
        let h = res.headers_mut();
        let xhr = headers.get("x-requested-with").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
        if voided {
            // halted in `load_user`, before `set_pre_response_headers`
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        } else {
            if !xhr {
                h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
                h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            }
            // `set_response_headers`
            let host = call.ctx.test_host.clone().unwrap_or_else(|| "localhost".into());
            let csp = HeaderValue::from_str(&format!("frame-ancestors 'self' {host};")).map_err(|_| Fallback("header value"))?;
            h.insert(header::CONTENT_SECURITY_POLICY, csp);
        }
        // the headers Rails puts on every response
        for (k, v) in [
            ("x-content-type-options", "nosniff"),
            ("x-xss-protection", "1; mode=block"),
            ("referrer-policy", "no-referrer-when-downgrade"),
            ("x-download-options", "noopen"),
            ("x-permitted-cross-domain-policies", "none"),
        ] {
            h.insert(k, HeaderValue::from_static(v));
        }
        if let Some(l) = call.ctx.login.as_ref().filter(|_| !voided) {
            let shard = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
            h.insert("x-canvas-user-id", HeaderValue::from(shard * 10_000_000_000_000 + l.user.id));
        }
        h.append(header::SET_COOKIE, session.to_set_cookie(key, now));
        let log = HeaderValue::from_str(&format!("log_session_id={sid}; path=/; httponly")).map_err(|_| Fallback("session cookie"))?;
        h.append(header::SET_COOKIE, log);
        let masked = canvas_core::csrf::mask(&call.ctx.csrf.token, crate::routes::auth::crypto::random_bytes::<{ canvas_core::csrf::TOKEN_LEN }>());
        let cookie: String = form_urlencoded::byte_serialize(masked.as_bytes()).collect();
        h.append(header::SET_COOKIE, HeaderValue::from_str(&format!("_csrf_token={cookie}; path=/")).map_err(|_| Fallback("csrf cookie"))?);
        Ok(res)
    })
    .await
}
