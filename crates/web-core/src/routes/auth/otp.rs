//! The part of `routes::auth::otp` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/otp.rs.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use crate::api::Fallback;
use crate::routes::auth::session_cookie::SessionHash;

/// The request's `respond_to` format among html and json.
pub fn format(parts: &axum::http::request::Parts) -> Result<&'static str, Fallback> {
    let last = parts.uri.path().rsplit('/').next().unwrap_or_default();
    let (_, fmt) = crate::api::format::split(last)?;
    crate::api::format::negotiate(&parts.headers, fmt, &["html", "json"]).ok_or(Fallback::UNKNOWN_FORMAT)
}

/// `ApplicationController#check_pending_otp` for a request whose session
/// waits on a one-time passcode, outside `Login::OtpController`: an XHR
/// gets a 403, anything else `destroy_session` and the login redirect. It
/// halts before `set_user_id_header` and `set_page_view`.
pub async fn pending_otp(ctx: &crate::ctx::Ctx, parts: &axum::http::request::Parts) -> Result<Response, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(ctx).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let root = canvas_flags::Target::account(&env, ctx.domain_root_account.id).await?;
    let h = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok());
    let is_json = parts.uri.path().starts_with("/api/")
        || parts.uri.path().ends_with(".json")
        || h("accept").is_some_and(|a| a.contains("application/json") && !a.contains("text/html"));
    // `if request.format.json? && @domain_root_account.feature_enabled?(:login_registration_ui_identity)`
    if is_json && env.feature_enabled(&root, "login_registration_ui_identity").await? {
        if let Some(pv) = &ctx.page_view {
            pv.disable();
        }
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(
            &locale,
            "Verification required. Please complete multi-factor authentication by entering the code sent to your device.",
            &[],
        );
        let mut res = crate::api::Encoding::default().render(StatusCode::FORBIDDEN, serde_json::json!({ "message": msg }));
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
        res.extensions_mut().insert(crate::session_sync::NoUserIdHeader);
        return Ok(res);
    }
    let xhr = h("x-requested-with").is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let now = ctx.clock.now().timestamp();
    if let Some(pv) = &ctx.page_view {
        pv.disable();
    }
    let mut res = if xhr {
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
        let msg = crate::i18n::t_inferred(&locale, "Please finish logging in", &[]);
        let mut res = (StatusCode::FORBIDDEN, msg).into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        crate::page::vary_accept(parts, &mut res);
        // the before_action halts, so `discard_flash_if_xhr` never runs:
        // the flash stays and the session isn't written
        res
    } else {
        // `destroy_session`: `@pseudonym_session.destroy` forgets a
        // remember-me cookie too
        // write-safety: runs only on the Ok(302 /login) path after all fallbacks
        let clear_remember = super::login::destroy_remember_me_cookie(pool, &parts.headers, ctx.session_writes.as_ref()).await;
        if let Some(slot) = &ctx.session_writes {
            slot.clear();
        }
        let origin = format!("{}://{}", h("x-forwarded-proto").unwrap_or("http"), crate::ctx::host_with_port(parts));
        let mut res = crate::redirect::found(&format!("{origin}/login"));
        let mut session = SessionHash::default();
        let sid = session.ensure_session_id();
        // `redirect_to` keeps the loaded flash, and `commit_flash` stores it
        // in the new session
        let mut old = SessionHash::from_headers_with_expiry(&ctx.app.cookie_key, &parts.headers, now, ctx.session_expire_after);
        old.flash_keep();
        if let Some(flash) = old.get("flash").cloned() {
            session.set("flash", flash);
        }
        res.headers_mut().append(header::SET_COOKIE, session.to_set_cookie(&ctx.app.cookie_key, now));
        if let Some(c) = clear_remember {
            res.headers_mut().append(header::SET_COOKIE, c);
        }
        if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
            rc.replace_session_id(&sid);
        }
        res
    };
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res.extensions_mut().insert(crate::session_sync::Filters::Halted);
        res.extensions_mut().insert(crate::session_sync::NoUserIdHeader);
    Ok(res)
}
