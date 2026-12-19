//! The part of `routes::discussions::pages` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/pages.rs.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use canvas_db::page_env_store as penv;
use serde_json::{Map, Value};
use crate::api::Fallback;
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page;
use crate::page::{CourseShell, Page, Req, Shell};

/// Controller state established before `render_unauthorized_action` ran.
#[derive(Default)]
pub struct CourseUnauthOpts {
    pub env: Map<String, Value>,
    pub active_tab: Option<&'static str>,
    pub instui_topnav: bool,
    pub halted_before_action: bool,
    /// The action never called `js_env`, so only the layout's body does
    /// (no head `CANVAS_COOKIE_CONSENT_STATE` script)
    pub js_env_from_view: bool,
}

/// Populate `before_action :rce_js_env` for a course context (used when
/// unauthorized occurs inside an action after `require_context_and_read_access`).
pub async fn rce_env_for_course(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    course_id: i64,
) -> Result<Map<String, Value>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let mut env = Map::new();
    let domain = shell
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or(&shell.base_url);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain,
            has_user: !shell.anonymous,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    Ok(env)
}

/// `render_unauthorized_action`'s "has not started yet" message for a
/// pending enrollment's `available_at` still in the future.
pub async fn not_started_message(
    req: &Req,
    l: &str,
    start: Option<impl Into<crate::time_parse::WideTime>>,
) -> Result<Option<String>, Fallback> {
    let now = req.ctx.clock.now_naive();
    let Some(start) = start.map(Into::into).filter(|date| *date > now.into()) else { return Ok(None) };
    let zone = crate::time_parse::request_zone(&req.ctx).await?;
    let date = zone.utc_to_local(start.representative);
    let today = zone.utc_to_local(now);
    let display = if let Some(naive) = start.naive() {
        let local = zone.utc_to_local(naive);
        match local.date().signed_duration_since(today.date()).num_days() {
            0 => crate::i18n::t(l, "date.days.today", "Today", &[]),
            1 => crate::i18n::t(l, "date.days.tomorrow", "Tomorrow", &[]),
            _ if chrono::Datelike::iso_week(&local) == chrono::Datelike::iso_week(&today) => {
                crate::i18n::date_format(l, local, "weekday", "%a")
            }
            _ => crate::i18n::date_string(l, local, today),
        }
    } else {
        let base = crate::i18n::date_string(l, date, today);
        let clock_year = chrono::Datelike::year(&date);
        let actual_year = start.year + i64::from(clock_year) - i64::from(chrono::Datelike::year(&start.representative));
        base.replacen(&clock_year.to_string(), &actual_year.to_string(), 1)
    };
    Ok(Some(crate::i18n::t(
        l, "application.errors.unauthorized.not_started_yet",
        "The course you are trying to access has not started yet.  It will start %{date}.",
        &[("date", &display)],
    )))
}

/// `ApplicationController#render_unauthorized_action` (`shared/unauthorized.html.erb`)
/// for an authenticated HTML request on a `Course` context.
pub async fn render_course_unauthorized(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    headers: &header::HeaderMap,
    opts: CourseUnauthOpts,
) -> Result<Response, Fallback> {
    use crate::routes::auth::{login_redirect, session_cookie::{SessionHash, SessionVal, clean_return_to}};
    if login_redirect::ms_office(req.user_agent.as_deref()) {
        let mut res = login_redirect::ms_office_page(&req.ctx);
        // respond_to has already selected HTML.
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        return Ok(if opts.halted_before_action { res } else {
            login_redirect::cache_buster(headers.contains_key("x-requested-with"), res)
        });
    }
    let key = &req.ctx.app.cookie_key;
    let pool = req.ctx.app.db.default_pool();
    let course_id = ctx.course.id;
    let cenv = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    let enrollment = canvas_db::recent_activity::find_context_enrollment(pool, course_id, shell.user.id).await?;
    let l = shell.locale.as_str();
    let unavailable = if let Some(enrollment) = enrollment {
        if cenv.workflow_state == "claimed" {
            Some(crate::i18n::t(
                l, "application.errors.unauthorized.unpublished",
                "This course has not been published by the instructor yet.", &[],
            ))
        } else {
            let state = canvas_db::enrollments_store::enrollment_states_for_display(pool, &[enrollment.id]).await?.pop();
            let start = state.and_then(|(_, state, until)| {
                until.filter(|_| matches!(state.as_str(), "pending_active" | "pending_invited"))
            });
            not_started_message(req, l, start).await?
        }
    } else {
        None
    };
    let link = if unavailable.is_none() {
        crate::page::broken_links::prepare(req, shell, headers, true).await
    } else { None };
    let banner = crate::page::broken_links::banner(&link, &shell.locale);
    let content = if let Some(msg) = unavailable {
        let heading = crate::i18n::t(l, "shared.unauthorized.headings.unpublished", "Not Yet Available", &[]);
        format!(
            "\n<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_unpublished.svg\">\n      <h1>{}</h1>\n      <p>{}</p>\n</div>\n",
            page::nav::esc(&heading),
            page::nav::esc(&msg),
        )
    } else {
        let access_denied = page::nav::esc(&crate::i18n::t_inferred(l, "Access Denied", &[]));
        let heading = if req.params.has("embedded") {
            format!("        <h3>{access_denied}</h3>")
        } else {
            format!("        <h1>{access_denied}</h1>")
        };
        let pub_line = if cenv.is_public.unwrap_or(false) {
            let name = page::nav::esc(cenv.name.as_deref().unwrap_or(""));
            let line = crate::i18n::t_wrapped(
                l,
                "shared.unauthorized.public_course",
                "This page is part of the content for the course, **%{course}**.",
                &[("course", &name)],
                &["<em>\\1</em>", "<strong>\\1</strong>"],
            );
            format!("          {line}\n")
        } else {
            String::new()
        };
        let no_access = page::nav::esc(&crate::i18n::t_inferred(
            l,
            "You don't have access to view this resource.",
            &[],
        ));
        format!(
            "\n<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n{heading}\n      <p>\n{pub_line}        {no_access}\n      </p>\n{banner}</div>\n"
        )
    };

    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let origin = format!("{}://{}", req.scheme, req.host);
    if let Some(return_to) = clean_return_to(&req.fullpath, &origin) {
        sess.set_str("return_to", &return_to);
    } else {
        sess.set("return_to", SessionVal::Nil);
    }
    sess.delete("flash");
    let set_cookie = sess.to_set_cookie(key, now);

    let mut body_classes = Vec::with_capacity(2);
    if req.params.has("embedded") {
        body_classes.push("embedded");
    }
    body_classes.push("full-width");
    let unauth_title = crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]);
    let mut page = ctx.page_k5_mode(
        shell,
        Page {
            title: Some(format!("  {unauth_title}\n")),
            env: opts.env,
            body_classes,
            active_tab: opts.active_tab.map(Into::into),
            context_in_env: true,
            instui_topnav: opts.instui_topnav,
            js_env_from_view: opts.js_env_from_view,
            content,
            ..Page::default()
        },
    );
    page.tabs = None;
    page.crumbs.clear();
    page.crumb_ids.clear();
    page.term_subtitle = None;
    page.k5_subject_header = None;

    let mut res = page::render(req, shell, page).await?;
    crate::page::broken_links::defer(req, &mut res, link);
    *res.status_mut() = StatusCode::UNAUTHORIZED;
    if opts.halted_before_action {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        res.headers_mut().remove(header::PRAGMA);
        // a halted chain skips `after_action :set_response_headers`, so only
        // the render callback's `add_csp_for_root` part of the CSP remains
        let frame = format!("frame-ancestors 'self' {};", shell.default_host);
        let csp = res.headers().get(header::CONTENT_SECURITY_POLICY).and_then(|v| v.to_str().ok());
        if let Some(rest) = csp.and_then(|v| v.strip_suffix(frame.as_str())).map(str::to_owned) {
            if rest.is_empty() {
                res.headers_mut().remove(header::CONTENT_SECURITY_POLICY);
            } else {
                // a prefix of a value `to_str` accepted is a valid value too
                if let Ok(v) = HeaderValue::from_str(&rest) {
                    res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
                }
            }
        }
    }
    res.headers_mut().append(header::SET_COOKIE, set_cookie);
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}

/// `render_unauthorized_action` on a group page. `halted` when
/// `require_context_and_read_access` stopped the request before the action ran.
pub async fn render_group_unauthorized(
    req: &Req,
    shell: &Shell,
    ctx: page::GroupShell,
    headers: &header::HeaderMap,
    env: Map<String, Value>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
    halted: bool,
) -> Result<Response, Fallback> {
    render_group_unauthorized_env(req, shell, ctx, headers, env, active_tab, instui_topnav, halted, halted).await
}

/// [`render_group_unauthorized`] where `js_env_from_view` says whether the
/// action had called `js_env` (no head `CANVAS_COOKIE_CONSENT_STATE` script
/// when it hadn't).
#[allow(clippy::too_many_arguments)]
pub async fn render_group_unauthorized_env(
    req: &Req,
    shell: &Shell,
    ctx: page::GroupShell,
    headers: &header::HeaderMap,
    env: Map<String, Value>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
    halted: bool,
    js_env_from_view: bool,
) -> Result<Response, Fallback> {
    if !req.html_format {
        return Err(Fallback::unauthorized_at(page::error_pages::ErrorAt {
            page_no_cache: halted,
            ..page::error_pages::ErrorAt::new("Group", ctx.group.id, active_tab)
        }));
    }
    let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
    let wrap = Box::new(move |mut p: Page| {
        p.env = env;
        p.js_env_from_view = js_env_from_view;
        ctx.page(p)
    });
    let mut res = crate::routes::groups_collab::pages::render_unauthorized_page(
        req,
        shell,
        headers,
        wrap,
        public.as_deref(),
        active_tab,
        instui_topnav,
    )
    .await?;
    if halted {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        res.headers_mut().remove(header::PRAGMA);
    }
    Ok(res)
}

/// `ApplicationController#render_tab_disabled` for an HTML request on a `Course`.
pub fn redirect_course_tab_disabled(
    req: &Req,
    headers: &header::HeaderMap,
    base_url: &str,
    course_id: i64,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    sess.flash_keep_set("notice", "That page has been disabled for this course");
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(&format!("{base_url}/courses/{course_id}"), true)?;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}
