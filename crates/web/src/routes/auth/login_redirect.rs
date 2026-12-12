//! `AuthenticationMethods#redirect_to_login` for an HTML GET with nobody
//! logged in: `store_location`, a warning flash, then `302 /login`.
//! `ApplicationController` runs `require_user` for every action that
//! doesn't skip it; [`serve_user`] is [`page::serve`] for those actions.

use std::future::Future;

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;

use super::session_cookie::{SessionHash, clean_return_to};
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
    login_redirect(req, cookie, true)
}

/// `render_unauthorized_action` with nobody logged in: `store_location`,
/// then `302 /login` (no warning of its own; the flash is kept).
pub(crate) fn unauthorized_to_login(req: &Req, cookie: Option<&str>) -> Result<Response, Fallback> {
    login_redirect(req, cookie, false)
}

/// A course page whose first check is `authorized_action(@context, nil,
/// :read)` (or a right that needs it), with nobody logged in: Rails
/// redirects to the login page unless the course is readable anonymously,
/// and that public page isn't ported.
pub(crate) async fn anon_course_page(req: &Req, cookie: Option<&str>, course_id: i64) -> Result<Response, Fallback> {
    if anon_can_read_course(req, course_id).await? {
        return Err(Fallback("page without a login"));
    }
    unauthorized_to_login(req, cookie)
}

/// `@context.grants_right?(nil, :read)` for a course of the domain root
/// account (`is_public`, or `public_syllabus` rights that need it).
pub(crate) async fn anon_can_read_course(req: &Req, course_id: i64) -> Result<bool, Fallback> {
    anon_course_grants(req, course_id, "read").await
}

/// `@context.grants_right?(nil, right)` for a course of the domain root account.
pub(crate) async fn anon_course_grants(req: &Req, course_id: i64, right: &str) -> Result<bool, Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::ids::{AccountId, CourseId};
    use canvas_policy::load::{Scope, load};
    let pool = req.ctx.app.db.default_pool();
    let root = req.ctx.domain_root_account.id;
    let facts = load(pool, &Scope { users: vec![], accounts: vec![AccountId(root)], courses: vec![CourseId(course_id)] }).await?;
    let Some(course) = facts.courses.get(&CourseId(course_id)) else {
        return Err(Fallback("anonymous course page without a course"));
    };
    if course.root_account != AccountId(root) || course.state == canvas_policy::facts::CourseState::Deleted {
        return Err(Fallback("anonymous course page course state or root"));
    }
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(root),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
        .settle(&env, |flags| Policy::new(&facts, flags, now).grants(course, None, right))
        .await
        .map_err(Into::into)
}

/// `render_unauthorized_action`'s `set_no_cache_headers`.
pub(crate) fn no_cache(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// A response a `before_action` rendered: the `cache_buster` after_action
/// never ran, so Rails' default `Cache-Control: no-cache` and no Pragma.
pub(crate) fn halted_before_cache_buster(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.remove(header::PRAGMA);
    res
}

/// `ApplicationController#cache_buster`: every non-XHR web request gets
/// the no-cache headers before the action runs.
pub(crate) fn cache_buster(xhr: bool, res: Response) -> Response {
    if xhr { res } else { no_cache(res) }
}

/// Outside `/api` a `RecordNotFound` renders the HTML 404 page whatever the
/// format: a read-only action's 404 goes to Rails for it.
pub(crate) fn web_not_found(res: Response) -> Result<Response, crate::api::Fallback> {
    if res.status() == axum::http::StatusCode::NOT_FOUND {
        return Err(crate::api::Fallback("404 page outside /api"));
    }
    Ok(res)
}

/// [`cache_buster`] for an answer the action rendered: a before_action's
/// refusal (an error status here) halts the chain before the after_action.
pub(crate) fn cache_buster_after_action(xhr: bool, res: Response) -> Response {
    if res.status().as_u16() < 400 { cache_buster(xhr, res) } else { res }
}

/// `ms_office?`: the user agent has `ms-office` or matches `Word/\d+\.\d+`.
pub(crate) fn ms_office(ua: Option<&str>) -> bool {
    let Some(ua) = ua else { return false };
    if ua.contains("ms-office") {
        return true;
    }
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    ua.match_indices("Word/").any(|(i, _)| {
        let rest = &ua[i + 5..];
        let major = digits(rest);
        major > 0 && rest[major..].strip_prefix('.').is_some_and(|minor| digits(minor) > 0)
    })
}

/// `fix_ms_office_redirects`: Office follows redirects itself and loses the
/// cookies, so it gets an empty 200 (`render plain: ""`) instead.
pub(crate) fn ms_office_page(ctx: &crate::ctx::Ctx) -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    // a before_action answers: no after_actions, and a new session is never
    // written, so there is no session id to log
    res.extensions_mut().insert(crate::session_sync::Filters::Halted);
    if ctx.session_cookie.is_none()
        && let Some(rc) = &ctx.request_context
    {
        rc.forget_session_id();
    }
    res
}

fn login_redirect(req: &Req, cookie: Option<&str>, warning: bool) -> Result<Response, Fallback> {
    if req.ctx.login.is_some() {
        return Err(Fallback("redirect_to_login with a login"));
    }
    if ms_office(req.user_agent.as_deref()) {
        return Ok(ms_office_page(&req.ctx));
    }
    let key = &req.ctx.app.cookie_key;
    if req.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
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
    if let Some(return_to) = clean_return_to(&req.fullpath, &origin) {
        sess.set_str("return_to", &return_to);
    } else {
        sess.delete("return_to");
    }
    // `redirect_to` keeps the incoming flash
    if warning && req.path != "/" {
        sess.flash_keep_set("warning", "You must be logged in to access this page");
    }
    // Both filters permit authentication_provider. Only require_user
    // forwards canvas_login. Rails sorts the permitted query by key.
    let mut location = format!("{origin}/login");
    let mut separator = '?';
    for name in ["authentication_provider", "canvas_login"] {
        if name == "canvas_login" && !warning {
            continue;
        }
        if let Some(value) = req.params.value(name).and_then(crate::api::Param::text) {
            location.push_str(&format!("{separator}{name}={}", crate::api::params::cgi_escape(value)));
            separator = '&';
        }
    }
    let mut res = crate::redirect::found(&location);
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}
