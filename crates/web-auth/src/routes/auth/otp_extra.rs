//! Medium-tier unregistered auth routes:
//! - `DELETE /login/otp/cancel` (`Login::OtpController#cancel_otp`)
//! - `DELETE /users/:user_id/mfa` (`Login::OtpController#destroy`)
//! - `GET    /users/self/otps` (`OneTimePasswordsController#index`)
//! - `DELETE /users/self/otps` (`OneTimePasswordsController#destroy_all`)
//! - `POST   /external_auth_observers/redirect_login` (`Login::ExternalAuthObserversController#redirect_login`)
//! - `GET    /login/oauth/callback` (`Login::OAuthController#create`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::auth_rows as db;
use canvas_policy::ids::UserId;
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError, Encoding, Fallback, Params};
use crate::ctx::Ctx;
use crate::redirect;
use crate::routes::auth::Outcome;
use crate::routes::auth::crypto::normalize_unique_id;
use crate::routes::auth::session_cookie::{
    SessionHash, SessionVal, fresh_csrf_cookie, marshal_hash,
};

fn header_str<'a>(h: &'a HeaderMap, n: &str) -> Option<&'a str> {
    h.get(n).and_then(|v| v.to_str().ok())
}

pub(super) fn is_xhr(headers: &HeaderMap) -> bool {
    header_str(headers, "x-requested-with")
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

pub(super) fn wants_json(parts: &axum::http::request::Parts) -> bool {
    parts.uri.path().ends_with(".json")
        || is_xhr(&parts.headers)
        || header_str(&parts.headers, "accept")
            .is_some_and(|a| a.contains("application/json") && !a.contains("text/html"))
}

/// `before_action :require_user` + `before_action :require_password_session`
pub(super) fn check_password_session(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    origin: &str,
) -> Option<Response> {
    if ctx.login.is_none() {
        if wants_json(parts) {
            let mut res = ApiError::Unauthenticated.render(Encoding::default());
            if !parts.uri.path().starts_with("/api/") {
                res.headers_mut().remove(header::WWW_AUTHENTICATE);
            }
            return Some(res);
        }
        let mut res = redirect::found(&format!("{origin}/login"));
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        attach_session_and_csrf(ctx, parts, &mut res, None);
        return Some(res);
    }
    if ctx
        .session
        .as_ref()
        .is_some_and(|s| s.used_remember_me_token)
    {
        let key = &ctx.app.cookie_key;
        let now_ts = ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(
            key,
            &parts.headers,
            now_ts,
            ctx.session_expire_after,
        );
        let flash = marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            (
                "flashes",
                marshal_hash(vec![(
                    "warning",
                    SessionVal::str_utf8("For security purposes, please enter your password to continue"),
                )]),
            ),
        ]);
        sess.set("flash", flash);
        let fullpath = parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or_else(|| parts.uri.path());
        sess.set_str("return_to", &format!("{origin}{fullpath}"));
        let mut res = redirect::found(&format!("{origin}/login"));
        attach_session_and_csrf(ctx, parts, &mut res, Some(sess));
        return Some(super::login_redirect::cache_buster(is_xhr(&parts.headers), res));
    }
    None
}

pub(super) fn attach_session_and_csrf(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    res: &mut Response,
    custom_sess: Option<SessionHash>,
) {
    let key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    let mut sess = custom_sess.unwrap_or_else(|| {
        SessionHash::from_headers_with_expiry(key, &parts.headers, now_ts, ctx.session_expire_after)
    });
    let sid = sess.ensure_session_id();
    if let Some(rc) = parts.extensions.get::<crate::request_context::RequestContext>() {
        rc.load_session_id(&sid);
    }
    let (_, csrf) = fresh_csrf_cookie();
    res.headers_mut().append(header::SET_COOKIE, csrf);
    res.headers_mut()
        .append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
}

pub(super) fn check_csrf_for_write(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    params: &Params,
) -> Result<(), Fallback> {
    if ctx.csrf.checked {
        let submitted = [
            params.get("authenticity_token"),
            header_str(&parts.headers, "x-csrf-token"),
        ];
        if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
            return Err(Fallback::INVALID_AUTHENTICITY);
        }
    }
    Ok(())
}

/// Runs a `Login::OtpController` action (which skips `check_pending_otp`!).
pub(super) async fn run_otp_action<F, Fut>(app: AppState, req: Request, handler: F) -> Response
where
    F: FnOnce(Ctx, axum::http::request::Parts, Params, String) -> Fut,
    Fut: std::future::Future<Output = Outcome>,
{
    use axum::body::{Body, to_bytes};
    use axum::response::IntoResponse;
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 1 << 20).await else {
        return crate::proxy::forward_parts(&app, parts, Body::empty(), "body too large").await;
    };
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(crate::ctx::CtxError::Unsupported(why)) => {
            return crate::proxy::forward_parts(&app, parts, Body::from(bytes), why).await;
        }
        Err(e) => return e.into_response(),
    };
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    if !bytes.is_empty() {
        let ct = header_str(&parts.headers, "content-type").unwrap_or("");
        if ct.starts_with("application/x-www-form-urlencoded") {
            params = params.with_form(&bytes);
        } else if ct.starts_with("application/json")
            && let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes)
        {
            params = params.with_json(map);
        }
    }
    let scheme = header_str(&parts.headers, "x-forwarded-proto").unwrap_or("http");
    let host = header_str(&parts.headers, "host").unwrap_or("localhost");
    let origin = format!("{scheme}://{host}");
    match handler(ctx, parts.clone(), params, origin).await {
        Ok(res) => res,
        Err(f) if f.0 == Fallback::INVALID_AUTHENTICITY.0 => {
            crate::page::error_pages::invalid_authenticity(app, parts, bytes).await
        }
        Err(f) => crate::proxy::forward_parts(&app, parts, Body::from(bytes), f.0).await,
    }
}

/// `DELETE /login/otp/cancel` (`Login::OtpController#cancel_otp`).
pub async fn cancel_otp(State(app): State<AppState>, req: Request) -> Response {
    run_otp_action(app, req, |ctx, parts, params, origin| async move {
        check_csrf_for_write(&ctx, &parts, &params)?;
        if let Some(res) = check_password_session(&ctx, &parts, &origin) {
            return Ok(res);
        }
        let key = &ctx.app.cookie_key;
        let now_ts = ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(
            key,
            &parts.headers,
            now_ts,
            ctx.session_expire_after,
        );
        sess.delete("pending_otp");
        sess.delete("pending_otp_secret_key");
        sess.delete("pending_otp_communication_channel_id");
        let mut res = Encoding::default().render(
            StatusCode::OK,
            json!({ "message": "Multi-factor authentication process has been cancelled." }),
        );
        attach_session_and_csrf(&ctx, &parts, &mut res, Some(sess));
        Ok(super::login_redirect::cache_buster(is_xhr(&parts.headers), res))
    })
    .await
}

/// `DELETE /users/:user_id/mfa` (`Login::OtpController#destroy`).
pub async fn destroy_mfa(
    State(app): State<AppState>,
    Path(raw_user_id): Path<String>,
    req: Request,
) -> Response {
    run_otp_action(app, req, move |ctx, parts, params, origin| async move {
        check_csrf_for_write(&ctx, &parts, &params)?;
        if let Some(res) = check_password_session(&ctx, &parts, &origin) {
            return Ok(res);
        }
        let login = ctx.login.as_ref().unwrap();
        let pool = ctx.app.db.default_pool();
        let target_id = if raw_user_id == "self" {
            login.user.id
        } else {
            let Some(id) = crate::api::find::find_id(&raw_user_id)? else {
                return Err(Fallback::NOT_FOUND);
            };
            if db::find_user(pool, id)
                .await
                .map_err(api::raised::db_err)?
                .is_none()
            {
                return Err(Fallback::NOT_FOUND);
            }
            id
        };
        let allowed = super::eval_policy(&ctx, &[login.user.id, target_id], &[], |p| {
            p.facts
                .users
                .get(&UserId(target_id))
                .is_some_and(|u| p.grants(u, Some(UserId(login.user.id)), "reset_mfa"))
        })
        .await?;
        if !allowed {
            if wants_json(&parts) {
                let res = ApiError::Unauthorized.render(Encoding::default());
                return Ok(super::login_redirect::cache_buster(is_xhr(&parts.headers), res));
            }
            let page_req = crate::page::Req::from_parts(ctx.clone(), &parts);
            let shell = crate::page::Shell::load(&page_req).await?;
            let res = crate::routes::groups_collab::pages::render_unauthorized_no_context(
                &page_req,
                &shell,
                &parts.headers,
            )
            .await?;
            return Ok(res);
        }
        let now = ctx.clock.now_naive();
        db::clear_user_mfa(pool, target_id, now)
            .await
            .map_err(Fallback::after_write)?;
        db::delete_one_time_passwords(pool, target_id)
            .await
            .map_err(Fallback::after_write)?;
        let mut res = Encoding::default().render(StatusCode::OK, json!({}));
        attach_session_and_csrf(&ctx, &parts, &mut res, None);
        Ok(super::login_redirect::cache_buster(is_xhr(&parts.headers), res))
    })
    .await
}

fn generate_otp_code(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).expect("OS randomness");
    bytes.into_iter().map(|b| (b'0' + (b % 10)) as char).collect()
}

async fn ensure_otps(
    pool: &canvas_db::PgPool,
    user_id: i64,
    regenerate: bool,
    now: chrono::NaiveDateTime,
) -> Result<Vec<db::OneTimePasswordRow>, Fallback> {
    let existing = db::list_one_time_passwords(pool, user_id)
        .await
        .map_err(api::raised::db_err)?;
    if !regenerate && !existing.is_empty() {
        return Ok(existing);
    }
    let count: usize = canvas_db::settings::get(pool, "one_time_password_count")
        .await
        .map_err(api::raised::db_err)?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(10);
    let len: usize = canvas_db::settings::get(pool, "one_time_password_length")
        .await
        .map_err(api::raised::db_err)?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(8);
    db::delete_one_time_passwords(pool, user_id)
        .await
        .map_err(Fallback::after_write)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let code = generate_otp_code(len);
        let row = db::insert_one_time_password(pool, user_id, &code, now)
            .await
            .map_err(Fallback::after_write)?;
        out.push(row);
    }
    Ok(out)
}

async fn check_otps_access(
    ctx: &Ctx,
    parts: &axum::http::request::Parts,
    origin: &str,
) -> Result<Option<Response>, Fallback> {
    if let Some(res) = check_password_session(ctx, parts, origin) {
        return Ok(Some(res));
    }
    let login = ctx.login.as_ref().unwrap();
    let pool = ctx.app.db.default_pool();
    let user = db::find_user(pool, login.user.id)
        .await
        .map_err(api::raised::db_err)?;
    let has_otp = user
        .as_ref()
        .and_then(|u| u.otp_secret_key_enc.as_deref())
        .is_some_and(|s| !s.is_empty());
    if login.real.is_some() || !has_otp {
        if wants_json(parts) {
            let res = ApiError::Unauthorized.render(Encoding::default());
            return Ok(Some(super::login_redirect::cache_buster(
                is_xhr(&parts.headers),
                res,
            )));
        }
        let page_req = crate::page::Req::from_parts(ctx.clone(), parts);
        let shell = crate::page::Shell::load(&page_req).await?;
        let mut res = crate::routes::groups_collab::pages::render_unauthorized_no_context(
            &page_req,
            &shell,
            &parts.headers,
        )
        .await?;
        res.headers_mut().remove(header::PRAGMA);
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return Ok(Some(res));
    }
    Ok(None)
}

/// `GET /users/self/otps` (`OneTimePasswordsController#index`).
pub async fn otps_index(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, |ctx, parts, _params, origin| async move {
        if let Some(res) = check_otps_access(&ctx, &parts, &origin).await? {
            return Ok(res);
        }
        let login = ctx.login.as_ref().unwrap();
        let pool = ctx.app.db.default_pool();
        let page_req = crate::page::Req::from_parts(ctx.clone(), &parts);
        let shell = crate::page::Shell::load(&page_req).await?;
        // write-safety: all fallible reads/shell loads happened before ensure_otps
        let otps = ensure_otps(pool, login.user.id, false, ctx.clock.now_naive()).await?;
        let l = shell.locale.as_str();
        let title = crate::i18n::t_inferred(l, "Multi-factor Authentication Backup Codes", &[]);
        let headline = crate::page::nav::esc(&crate::i18n::t_inferred(
            l,
            "Canvas Multi-factor Authentication Backup Codes",
            &[],
        ));
        let desc = crate::page::nav::esc(&crate::i18n::t_inferred(
            l,
            "These backup codes can be used if your multi-factor authentication device is unavailable. Please print them out and keep them in a safe location, like your wallet.",
            &[],
        ));
        let regen = crate::page::nav::esc(&crate::i18n::t_inferred(l, "Regenerate", &[]));
        let half = otps.len() / 2;
        let mut cols = String::new();
        for slice in [&otps[..half], &otps[half..]] {
            cols.push_str("        <div class=\"span6\">\n");
            for otp in slice {
                let cls = if otp.used { " class='used_otp'" } else { "" };
                cols.push_str(&format!(
                    "            <li{cls}>{}</li>\n",
                    crate::page::nav::esc(&otp.code)
                ));
            }
            cols.push_str("        </div>\n");
        }
        let content = format!(
            "<div id=\"modal-box\" class=\"ic-Login-confirmation\">\n  <div class=\"ic-Login-confirmation__content\">\n    <h2 class=\"ic-Login-confirmation__headline\">{headline}</h2>\n\n    <p>{desc}</p>\n    <ul class=\"unstyled row-fluid text-center\">\n{cols}    </ul>\n    <a href=\"/users/self/otps\" class=\"btn\" data-method=\"delete\" id=\"regenerate_backup_codes_link\">{regen}</a>\n  </div>\n</div>\n"
        );
        let page = crate::page::Page {
            title: Some(title),
            css_bundles: vec!["otp_login"],
            no_headers: true,
            body_classes: vec!["full-width", "modal", "body--login-confirmation"],
            meta_tags: r#"<meta name="viewport" id="vp" content="initial-scale=1.0,user-scalable=yes,width=device-width">"#.into(),
            content,
            js_env_from_view: true,
            ..crate::page::Page::default()
        };
        let mut res = crate::page::render(&page_req, &shell, page)
            .await
            .map_err(Fallback::after_write)?;
        attach_session_and_csrf(&ctx, &parts, &mut res, None);
        Ok(super::login_redirect::cache_buster(is_xhr(&parts.headers), res))
    })
    .await
}

/// `DELETE /users/self/otps` (`OneTimePasswordsController#destroy_all`).
pub async fn otps_destroy_all(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, |ctx, parts, params, origin| async move {
        check_csrf_for_write(&ctx, &parts, &params)?;
        if let Some(res) = check_otps_access(&ctx, &parts, &origin).await? {
            return Ok(res);
        }
        let login = ctx.login.as_ref().unwrap();
        let pool = ctx.app.db.default_pool();
        let _ = ensure_otps(pool, login.user.id, true, ctx.clock.now_naive()).await?;
        let mut res = redirect::found(&format!("{origin}/users/self/otps"));
        attach_session_and_csrf(&ctx, &parts, &mut res, None);
        Ok(super::login_redirect::cache_buster(is_xhr(&parts.headers), res))
    })
    .await
}

/// `POST /external_auth_observers/redirect_login` (`Login::ExternalAuthObserversController#redirect_login`).
pub async fn external_auth_observer_redirect_login(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    super::login::run_web(app, req, |ctx, parts, params, _origin| async move {
        check_csrf_for_write(&ctx, &parts, &params)?;
        let pool = ctx.app.db.default_pool();
        let ps_uid = match params.value("pseudonym") {
            None | Some(api::Param::Null) => return Err(Fallback::nil_method("[]")),
            Some(api::Param::Hash(h)) => h.get("unique_id").and_then(|v| match v {
                api::Param::Str(s) => Some(s.as_str()),
                _ => None,
            }),
            Some(other) => return Err(Fallback::no_method_on("[]", other)),
        };
        let ps_norm = ps_uid.map(normalize_unique_id).transpose()?;
        if let Some(norm) = ps_norm
            && db::exists_active_pseudonym_by_unique_id(pool, ctx.domain_root_account.id, &norm)
                .await
                .map_err(api::raised::db_err)?
        {
            let locale = api::locale::infer(&ctx, api::locale::Context::None).await?;
            let msg = crate::i18n::t_inferred(&locale, "Email already in use", &[]);
            let mut res = Encoding::default().render(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": { "input_name": "pseudonym[unique_id]", "message": msg } }),
            );
            attach_session_and_csrf(&ctx, &parts, &mut res, None);
            return Ok(super::login_redirect::cache_buster(is_xhr(&parts.headers), res));
        }
        let obs_uid = match params.value("observee") {
            None | Some(api::Param::Null) => return Err(Fallback::nil_method("[]")),
            Some(api::Param::Hash(h)) => h.get("unique_id").and_then(|v| match v {
                api::Param::Str(s) => Some(s.as_str()),
                _ => None,
            }),
            Some(other) => return Err(Fallback::no_method_on("[]", other)),
        };
        let obs_exists = match obs_uid.map(normalize_unique_id).transpose()? {
            Some(norm) => db::exists_active_pseudonym_by_unique_id(pool, ctx.domain_root_account.id, &norm)
                .await
                .map_err(api::raised::db_err)?,
            None => false,
        };
        if !obs_exists {
            let locale = api::locale::infer(&ctx, api::locale::Context::None).await?;
            let msg = crate::i18n::t_inferred(&locale, "Username could not be found", &[]);
            let mut res = Encoding::default().render(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": { "input_name": "observee[unique_id]", "message": msg } }),
            );
            attach_session_and_csrf(&ctx, &parts, &mut res, None);
            return Ok(super::login_redirect::cache_buster(is_xhr(&parts.headers), res));
        }
        // the valid case stores `ActionController::Parameters` in
        // `session[:parent_registration]`, which can't be marshaled: the
        // session's commit raises outside the controller, so ShowExceptions
        // answers with a GET of /500 and no session cookies
        let mut dispatch = parts.clone();
        dispatch.extensions.insert(crate::api::error_report::OriginalRequestPath(parts.uri.path().into()));
        dispatch.method = axum::http::Method::GET;
        dispatch.uri = axum::http::Uri::from_static("/500");
        let mut res = crate::page::error_pages::exception_page(
            ctx.app.clone(), dispatch, axum::body::Bytes::new(), "TypeError", "can't dump IO".into(), "", &[],
        )
        .await;
        res.headers_mut().remove(axum::http::header::SET_COOKIE);
        res.extensions_mut().insert(crate::proxy::RoutingError);
        Ok(res)
    })
    .await
}

/// `GET /login/oauth/callback` (`Login::OAuthController#create`).
pub async fn oauth1_callback(State(app): State<AppState>, req: Request) -> Response {
    super::login::run_web(app, req, |ctx, _parts, params, _origin| async move {
        let pool = ctx.app.db.default_pool();
        let Some(raw_id) = params.get("id") else {
            return Err(Fallback::NOT_FOUND);
        };
        let Some(id) = crate::api::find::find_id(raw_id)? else {
            return Err(Fallback::NOT_FOUND);
        };
        let Some(ap) = db::find_active_auth_provider_by_id(pool, ctx.domain_root_account.id, id)
            .await
            .map_err(api::raised::db_err)?
        else {
            return Err(Fallback::NOT_FOUND);
        };
        // `find_sti_class`: no type Rails loads is an `AuthenticationProvider::OAuth`,
        // and a row of a type it can't load raises before the class check
        const STI: &[&str] = &[
            "cas", "ldap", "saml", "apple", "clever", "facebook", "google", "microsoft", "saml_idp_discovery",
            "canvas", "github", "linkedin", "openid_connect",
        ];
        match ap.auth_type.as_deref().filter(|t| !t.is_empty()) {
            None => Err(Fallback::NOT_FOUND),
            Some(t) if STI.contains(&t) => Err(Fallback::NOT_FOUND),
            Some(t) => Err(Fallback::raised(
                "ActiveRecord::SubclassNotFound",
                format!(
                    "The single-table inheritance mechanism failed to locate the subclass: '{t}'. This error is raised \
                     because the column 'auth_type' is reserved for storing the class in case of inheritance. Please \
                     rename this column if you didn't intend it to be used for storing the inheritance class or \
                     overwrite AuthenticationProvider.inheritance_column to use another column for that information. \
                     If you wish to disable single-table inheritance for AuthenticationProvider set \
                     AuthenticationProvider.inheritance_column to nil"
                ),
            )),
        }
    })
    .await
}
