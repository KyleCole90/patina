//! `require_quiz` raising `RecordNotFound` on the classic quiz pages.

use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::Map;

use crate::api::Fallback;
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::error_pages::{NotFound, render_not_found};
use crate::page::{self, CourseShell, Page, Req, Shell};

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
    let rce = matches!(before, Before::Show | Before::Edit);
    let rights: &[&'static str] = if rce { &["manage_files_add", "manage_files_edit", "use_student_view"] } else { &[] };
    let ctx = CourseShell::load_any_root(req, shell, course_id, rights).await?;
    let student_view_button =
        (before == Before::Show && ctx.can("use_student_view")).then(|| format!("/courses/{course_id}/student_view/1"));
    let env = if rce { Box::pin(course_rce_env(req, shell, &ctx)).await? } else { Map::new() };
    let nf = NotFound {
        layout: Some(Box::new(move |p| {
            ctx.page(Page { legacy_math: before == Before::Edit, student_view_button, ..p })
        })),
        active_tab: (before != Before::NoTab).then_some("quizzes"),
        env,
    };
    render_not_found(req, Some(shell), headers, nf).await
}

/// A quiz id `ActiveRecord` casts to nil (no leading digits): `find` raises.
/// `"12abc"` casts to 12, so it isn't one.
pub(super) fn uncastable_id(raw: &str) -> bool {
    !raw.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+')
}

/// `api_find(Course.active, params[:course_id])` for a quiz page: the id of an
/// active course, `None` when `find` raises (no such row, a deleted course, or an
/// id with no leading digits).
pub(super) async fn find_active_course(req: &Req, raw: &str, _label: &'static str) -> Result<Option<i64>, Fallback> {
    let Some(id) = crate::api::find::course_id_in(&req.ctx, raw).await? else {
        return Ok(None);
    };
    let pool = req.ctx.app.db.default_pool();
    let course = canvas_db::nav_tabs::course(pool, id).await?;
    Ok(course.filter(|c| c.workflow_state != "deleted").map(|c| c.id))
}

/// `require_context` raising `RecordNotFound` with no `@context`: the 404 page in the plain
/// layout. Logged in only (`require_user` runs first on these actions).
pub(super) async fn course_not_found(req: &Req, headers: &HeaderMap, before: Before) -> Result<Response, Fallback> {
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let nf = NotFound {
        layout: Some(Box::new(move |p| Page { legacy_math: before == Before::Edit, ..p })),
        ..NotFound::default()
    };
    render_not_found(req, None, headers, nf).await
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
            has_user: !shell.anonymous,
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

/// `AbstractController::ActionNotFound` on `QuestionBanksController` (which
/// overrides `use_new_math_equation_handling? => false`, i.e. `legacy_math: true`).
pub(super) async fn question_banks_action_not_found(
    axum::extract::State(app): axum::extract::State<crate::AppState>,
    req: axum::extract::Request,
) -> Response {
    use axum::http::{HeaderValue, StatusCode, header};
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    if xhr || req.headers().contains_key(header::AUTHORIZATION) {
        return super::super::chrome::action_not_found_route(
            axum::extract::State(app),
            req,
        )
        .await;
    }
    let (mut parts, _) = req.into_parts();
    let ext = parts
        .uri
        .path()
        .rsplit('/')
        .next()
        .and_then(|seg| seg.rsplit_once('.'))
        .map(|(_, e)| e.to_string());
    let keep_accept = parts.method == axum::http::Method::GET && ext.as_deref() == Some("json");
    parts.headers.remove(header::CONTENT_TYPE);
    parts.headers.remove(header::CONTENT_LENGTH);
    if !keep_accept {
        parts
            .headers
            .insert(header::ACCEPT, HeaderValue::from_static("text/html"));
    }
    let req = axum::extract::Request::from_parts(parts, axum::body::Body::empty());
    page::serve(app, req, move |mut r| async move {
        r.ctx.localized = true;
        let mut shell = if r.ctx.login.is_some() {
            page::Shell::load(&r).await?
        } else {
            page::Shell::load_anonymous(&r).await?
        };
        shell.fullpath = match shell.fullpath.split_once('?') {
            Some((_, q)) => format!("/404?{q}"),
            None => "/404".into(),
        };
        let l = shell.locale.as_str();
        let title = crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[]);
        let heading = crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]);
        let mut p = page::Page {
            title: Some(title),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            content: format!(
                "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{}</h1>\n</div>\n</div>",
                crate::page::nav::esc(&heading)
            ),
            skip_translation_preload: true,
            js_env_from_view: false,
            legacy_math: true,
            ..Default::default()
        };
        p.env.insert(
            "SENTRY_BOOT_MESSAGE".into(),
            serde_json::json!("Invalid authenticity token on post"),
        );
        let mut res = page::render(&r, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        Ok(res)
    })
    .await
}
