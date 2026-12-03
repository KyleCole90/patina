//! `require_quiz` raising `RecordNotFound` on the classic quiz pages.

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::{Map, json};

use crate::api::Fallback;
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, CourseShell, Page, Req, Shell};
use crate::routes::auth::session_cookie::SessionHash;

/// The action whose `require_quiz` raised: which `before_action`s ran first
/// and what the layout reads from `params[:controller]`/`params[:action]`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Before {
    /// a `QuizzesController` action without `rce_js_env`
    Plain,
    /// `quizzes#show` (and `take`, routed to it): `rce_js_env`, and
    /// `STUDENT_VIEW_PAGES` lists it
    Show,
    /// `quizzes#edit`: `rce_js_env`, and the legacy math handling
    Edit,
    /// `QuizSubmissionsController` and `QuizSubmissionEventsController`: no active tab
    NoTab,
}

/// `@context.quizzes.find(id)` missing, or a quiz id `find` can't cast: `rescue_action_in_public`
/// renders `shared/errors/404_message` in the course layout, after the `before_action`s that
/// ran first.
pub(super) async fn quiz_not_found(
    req: &Req,
    shell: &Shell,
    course_id: i64,
    headers: &HeaderMap,
    before: Before,
) -> Result<Response, Fallback> {
    let hv = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok());
    // `send_broken_content!` reads the referer
    if hv(header::REFERER).is_some() {
        return Err(Fallback("quizzes 404 error page referer"));
    }
    if req.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
        return Err(Fallback("quizzes 404 error page session state"));
    }
    let accept = hv(header::ACCEPT).unwrap_or("*/*");
    if headers.contains_key("x-requested-with") || !(accept.contains("text/html") || accept.starts_with("*/*")) {
        return Err(Fallback("quizzes 404 error page format"));
    }
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("404 page without a cookie key"))?;
    let rce = matches!(before, Before::Show | Before::Edit);
    let rights: &[&'static str] = if rce { &["manage_files_add", "manage_files_edit", "use_student_view"] } else { &[] };
    let ctx = CourseShell::load_any_root(req, shell, course_id, rights).await?;
    let mut env = Map::new();
    let student_view_button =
        (before == Before::Show && ctx.can("use_student_view")).then(|| format!("/courses/{course_id}/student_view/1"));
    if rce {
        env = Box::pin(course_rce_env(req, shell, &ctx)).await?;
    }
    let now_ts = req.ctx.clock.now().timestamp();
    let mut sess = match req.ctx.session {
        Some(_) => SessionHash::from_headers_with_expiry(key, headers, now_ts, req.ctx.session_expire_after),
        None => SessionHash::default(),
    };
    env.insert("SENTRY_BOOT_MESSAGE".into(), json!("Invalid authenticity token on post"));
    let mut p = ctx.page(Page {
        title: Some("Page Not Found".into()),
        js_bundles: vec!["not_found_index"],
        css_bundles: vec!["not_found_index"],
        env,
        active_tab: (before != Before::NoTab).then_some("quizzes"),
        legacy_math: before == Before::Edit,
        student_view_button,
        content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>\n".into(),
        ..Page::default()
    });
    // `clear_crumbs`
    p.crumbs.clear();
    p.crumb_ids.clear();
    p.context_crumbs = 0;
    let mut res = page::render(req, shell, p).await?;
    *res.status_mut() = StatusCode::NOT_FOUND;
    sess.delete("flash");
    let h = res.headers_mut();
    // the rescue renders outside the action's caching headers
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.remove(header::PRAGMA);
    h.append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    Ok(res)
}

/// A quiz id `ActiveRecord` casts to nil (no leading digits): `find` raises.
/// `"12abc"` casts to 12, so it isn't one.
pub(super) fn uncastable_id(raw: &str) -> bool {
    !raw.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+')
}

/// `api_find(Course.active, params[:course_id])` for a quiz page: the id of an
/// active course, `None` when `find` raises (no such row, a deleted course, or an
/// id with no leading digits). A prefixed id (`sis_course_id:`) still goes to Rails.
pub(super) async fn find_active_course(req: &Req, raw: &str, label: &'static str) -> Result<Option<i64>, Fallback> {
    let Some(id) = super::common::parse_id(raw)? else {
        if uncastable_id(raw) && !raw.contains(':') {
            return Ok(None);
        }
        return Err(Fallback(label));
    };
    let pool = req.ctx.app.db.default_pool();
    let course = canvas_db::nav_tabs::course(pool, id).await?;
    Ok(course.filter(|c| c.workflow_state != "deleted").map(|c| c.id))
}

/// `require_context` raising `RecordNotFound` with no `@context`: the 404 page in the plain
/// layout. Logged in only (`require_user` runs first on these actions).
pub(super) async fn course_not_found(req: &Req, headers: &HeaderMap, before: Before) -> Result<Response, Fallback> {
    if req.ctx.login.is_none() {
        return Err(Fallback("page without a login"));
    }
    let hv = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok());
    if hv(header::REFERER).is_some() {
        return Err(Fallback("quizzes 404 error page referer"));
    }
    if req.ctx.session.as_ref().is_some_and(|s| s.page_state_besides_flash || s.require_terms) {
        return Err(Fallback("quizzes 404 error page session state"));
    }
    let accept = hv(header::ACCEPT).unwrap_or("*/*");
    if headers.contains_key("x-requested-with") || !(accept.contains("text/html") || accept.starts_with("*/*")) {
        return Err(Fallback("quizzes 404 error page format"));
    }
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("404 page without a cookie key"))?;
    let shell = Shell::load(req).await?;
    let mut p = Page {
        title: Some("Page Not Found".into()),
        js_bundles: vec!["not_found_index"],
        css_bundles: vec!["not_found_index"],
        content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>\n".into(),
        legacy_math: before == Before::Edit,
        ..Page::default()
    };
    p.env.insert("SENTRY_BOOT_MESSAGE".into(), json!("Invalid authenticity token on post"));
    let now_ts = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now_ts, req.ctx.session_expire_after);
    let mut res = page::render(req, &shell, p).await?;
    *res.status_mut() = StatusCode::NOT_FOUND;
    sess.delete("flash");
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.remove(header::PRAGMA);
    h.append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    Ok(res)
}

/// `authorized_action` refusing a quiz page: `render_unauthorized_action`'s 401 page in the
/// course layout, with the `js_env` the `before_action`s set (`env`). `public_name` is the
/// course name when the course is public.
pub(super) async fn quiz_unauthorized(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    headers: &HeaderMap,
    public_name: Option<String>,
    env: Map<String, serde_json::Value>,
) -> Result<Response, Fallback> {
    quiz_unauthorized_on(req, shell, ctx, headers, public_name, env, Some("quizzes")).await
}

/// [`quiz_unauthorized`] for a controller that sets no active tab (or another one).
pub(super) async fn quiz_unauthorized_on(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    headers: &HeaderMap,
    public_name: Option<String>,
    env: Map<String, serde_json::Value>,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    Box::pin(crate::routes::groups_collab::pages::render_unauthorized_page(
        req,
        shell,
        headers,
        Box::new(move |mut p| {
            // no `before_action` called `js_env`: no head `CANVAS_COOKIE_CONSENT_STATE` script
            p.js_env_from_view = env.is_empty();
            p.env.extend(env);
            ctx.page(p)
        }),
        public_name.as_deref(),
        active_tab,
        false,
    ))
    .await
}

/// `before_action :rce_js_env` in a course (`ctx` loaded with `manage_files_add` and
/// `manage_files_edit`).
pub(super) async fn course_rce_env(req: &Req, shell: &Shell, ctx: &CourseShell) -> Result<Map<String, serde_json::Value>, Fallback> {
    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool: req.ctx.app.db.default_pool(),
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::Course {
                account_id: ctx.course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: None,
        },
    )
    .await?;
    Ok(env)
}
