//! `Login::Shared#successful_login`, after the login's own writes
//! (`PseudonymSession#save` and the session keys it sets): the audit
//! record, the MFA hand-off to `/login/otp`, `redirect_if_wrong_account`,
//! the site admin delegated cookie, the terms flag, and the redirect.
//! Every login controller ends here: canvas, OTP, OpenID Connect, CAS,
//! SAML and LDAP.
//!
//! Rails raises from here after the writes, so every error is answered
//! (the 500 page), never handed to Rails.

use axum::http::{HeaderValue, StatusCode, header};
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthUserRow};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::Value;

use crate::api::{Fallback, json as api_json};
use crate::ctx::Ctx;
use crate::redirect;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, fresh_csrf_cookie};
use crate::routes::auth::{Outcome, eval_policy};

pub(crate) struct Success<'a> {
    pub ctx: &'a Ctx,
    pub parts: &'a axum::http::request::Parts,
    pub origin: &'a str,
    pub is_json: bool,
    /// The session after the login's writes: `pseudonym_credentials`,
    /// `pseudonym_credentials_id` and `login_aac` are set.
    pub sess: SessionHash,
    pub user: &'a AuthUserRow,
    pub pseudonym_id: i64,
    pub pseudonym_account_id: i64,
    /// `pseudonym.authentication_provider` (inferred from the login's provider).
    pub login_aac_id: i64,
    pub root_row: Option<&'a AuthAccountRow>,
    /// `otp_passed:` (true when the OTP was just verified).
    pub otp_passed: bool,
    /// Cookies the login set before this (a remember-me token).
    pub cookies: Vec<String>,
    /// `pseudonym.as_json(methods: :user_code)` for a JSON success.
    pub json_pseudonym: Value,
}

/// Every error of `inner` comes after the login's writes: a raise Rails
/// answers itself stays one, anything else is the after-write 500.
pub(crate) async fn successful_login(s: Success<'_>) -> Outcome {
    let kept = |f: &Fallback| [Fallback::RAISED, Fallback::AFTER_WRITE, Fallback::TEMPLATE_ERROR].iter().any(|k| k.0 == f.0);
    inner(s).await.map_err(|f| if kept(&f) { f } else { Fallback::after_write(f) })
}

// write-safety-answered: `successful_login` maps every error
async fn inner(s: Success<'_>) -> Outcome {
    let Success { ctx, parts, origin, is_json, mut sess, user, pseudonym_id, pseudonym_account_id, login_aac_id, root_row, otp_passed, cookies, json_pseudonym } = s;
    let pool = ctx.app.db.default_pool();
    let cookie_key = &ctx.app.cookie_key;
    let now_dt = ctx.clock.now();
    let now_ts = now_dt.timestamp();

    // `Auditors::Authentication.record(pseudonym, "login")`
    let req_id = parts
        .headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(crate::routes::auth::crypto::random_uuid);
    let _ = db::insert_authentication_audit(
        pool,
        &crate::routes::auth::crypto::random_uuid(),
        pseudonym_account_id,
        "login",
        pseudonym_id,
        &req_id,
        user.id,
        now_dt.naive_utc(),
    )
    .await;

    let otp_passed = otp_passed || {
        let peer = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|c| c.0.ip());
        let ip = crate::remote_ip::remote_ip(&parts.headers, peer).map(|ip| ip.to_string());
        let cookie = crate::routes::auth::session_cookie::cookie_raw(&parts.headers, "canvas_otp_remember_me")
            .and_then(|c| canvas_core::cookie::rack_unescape(&c));
        super::login::otp_remember_me_valid(pool, &ctx.app.encryption_keys, user.id, cookie.as_deref(), ip.as_deref(), now_dt).await?
    };
    let pending_otp = !otp_passed && super::login::mfa_required_at_login(
        pool,
        user,
        login_aac_id,
        ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|p| p.id),
    )
    .await?;

    let is_xhr = parts
        .headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let user_gid = crate::session_sync::global_base(pool).await.ok().map(|b| b + user.id);
    let finish = |mut res: axum::response::Response, sess: &mut SessionHash, extra: &[String]| {
        if let Some(gid) = user_gid {
            res.headers_mut().insert("x-canvas-user-id", HeaderValue::from(gid));
        }
        for c in cookies.iter().chain(extra) {
            if let Ok(v) = c.parse() {
                res.headers_mut().append(header::SET_COOKIE, v);
            }
        }
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
        // `reset_authenticity_token!`
        res.headers_mut().append(header::SET_COOKIE, fresh_csrf_cookie().1);
        res
    };
    let redirect_to = |url: &str| {
        let mut r = redirect::found(url);
        if !is_xhr {
            r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        }
        r
    };
    let render_json = |body: Value| {
        let mut r = api_json::Encoding::from_headers(&parts.headers).render(StatusCode::OK, body);
        // `cache_buster`
        if !is_xhr {
            r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        }
        r
    };

    if pending_otp {
        // the next page is the OTP prompt
        sess.set("pending_otp", SessionVal::Bool(true));
        let res = if is_json { render_json(serde_json::json!({ "otp_required": true })) } else { redirect_to(&format!("{origin}/login/otp")) };
        return Ok(finish(res, &mut sess, &[]));
    }
    sess.delete("shown_instfs_pixel");

    // `redirect_if_wrong_account`: a pseudonym of another root account
    // either goes home, or logs in here with a notice
    if pseudonym_account_id != ctx.domain_root_account.id {
        let root = ctx.domain_root_account.id;
        let return_to = sess.get("return_to").and_then(SessionVal::as_str);
        let oauth2_blank = match sess.get("oauth2") {
            None | Some(SessionVal::Nil) => true,
            Some(SessionVal::Hash(e, _)) => e.is_empty(),
            Some(SessionVal::Str(b, _)) => b.iter().all(u8::is_ascii_whitespace),
            Some(_) => false,
        };
        let go_home = return_to.as_deref().is_none_or(|r| r.trim().is_empty() || r == "/")
            && oauth2_blank
            && !db::has_user_account_association(pool, root, user.id).await.map_err(crate::api::raised::db_err)?
            && !eval_policy(ctx, &[user.id], &[root], |p| p.grants(p.account(AccountId(root)), Some(UserId(user.id)), "read")).await?;
        if go_home {
            // `dashboard_url(host: HostUrl.context_host(..), cross_domain_login: request.host_with_port)`
            let host = crate::routes::modules::default_host(ctx).unwrap_or_else(|| "localhost".into());
            let scheme = origin.split("://").next().unwrap_or("http");
            let here: String = form_urlencoded::byte_serialize(origin.split("://").nth(1).unwrap_or_default().as_bytes()).collect();
            let home = format!("{scheme}://{host}/?cross_domain_login={here}");
            let res = if is_json { render_json(serde_json::json!({ "location": home })) } else { redirect_to(&home) };
            return Ok(finish(res, &mut sess, &[]));
        }
        let home = db::find_account(pool, pseudonym_account_id).await.map_err(crate::api::raised::db_err)?;
        let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
        let here_name = root_row.and_then(|r| r.name.clone()).unwrap_or_default();
        let home_name = home.and_then(|a| a.name).unwrap_or_default();
        let notice = crate::i18n::t_inferred(
            &locale,
            "You are logged in at %{institution1} using your credentials from %{institution2}",
            &[("institution1", &here_name), ("institution2", &home_name)],
        );
        sess.flash_keep_set("notice", &notice);
    }

    // `Account.site_admin.delegated_authentication?`: its first active
    // provider isn't canvas or ldap
    let mut extra = Vec::new();
    let site_admin = crate::site_admin::id(ctx).await?;
    if pseudonym_account_id == site_admin
        && canvas_db::auth_login_rows::first_active_auth_provider_type(pool, site_admin)
            .await
            .map_err(crate::api::raised::db_err)?
            .is_some_and(|t| t != "canvas" && t != "ldap")
    {
        let domain = super::login::remember_me_cookie_domain().map(|d| format!("; domain={d}")).unwrap_or_default();
        let secure = if crate::session::options().secure { "; secure" } else { "" };
        extra.push(format!("canvas_sa_delegated=1{domain}; path=/{secure}; httponly"));
    }
    if super::login::check_require_acceptance_of_terms(pool, ctx.domain_root_account.id, root_row, user).await? {
        sess.set("require_terms", SessionVal::Bool(true));
    }

    let redirect_target = if let Some(oauth2_val) = sess.get("oauth2").cloned() {
        super::oauth2::confirmation_redirect_after_login(ctx, &mut sess, &oauth2_val, user.id, origin).await?
    } else if let Some(confirm) = sess.delete("confirm").and_then(|v| v.as_str()) {
        let enrollment = sess.delete("enrollment").and_then(|v| v.as_str());
        let expected_uid = sess.delete("expected_user_id").and_then(|v| v.as_i64());
        let mut q = vec![("login_success".to_string(), "1".to_string())];
        if let Some(enr) = enrollment {
            q.push(("enrollment".to_string(), enr));
        }
        if expected_uid == Some(user.id) {
            q.push(("confirm".to_string(), "1".to_string()));
        }
        let qs: String = form_urlencoded::Serializer::new(String::new()).extend_pairs(q).finish();
        format!("/register/{confirm}?{qs}")
    } else {
        // `redirect_back_or_default` redirects to `session[:return_to]` as stored;
        // `set_return_to_from_provider` may store another host with a session token
        match sess.delete("return_to").and_then(|v| v.as_str()) {
            Some(rt) => absolute_redirect(&rt, origin),
            None => format!("{origin}/?login_success=1"),
        }
    };
    let res = if is_json {
        let mut body = serde_json::Map::new();
        body.insert("pseudonym".into(), json_pseudonym);
        body.insert("location".into(), Value::String(redirect_target));
        render_json(Value::Object(body))
    } else {
        redirect_to(&redirect_target)
    };
    Ok(finish(res, &mut sess, &extra))
}

/// `redirect_to(String)`: a URL with a scheme or `//` stays as is; anything
/// else gets the request's protocol and host.
fn absolute_redirect(url: &str, origin: &str) -> String {
    let scheme_len = url.find(':').filter(|&i| {
        url.as_bytes()[0].is_ascii_alphabetic()
            && url[..i].bytes().all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c))
    });
    if scheme_len.is_some() || url.starts_with("//") { url.to_string() } else { format!("{origin}{url}") }
}
