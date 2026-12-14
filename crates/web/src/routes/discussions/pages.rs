//! HTML pages for route group `discussions`:
//! - `AnnouncementsController#index` (`GET /courses/:course_id/announcements`, `/groups/:group_id/announcements`)
//! - `DiscussionTopicsController#index` (`GET /courses/:course_id/discussion_topics`, `/groups/:group_id/discussion_topics`)
//! - `DiscussionTopicsController#show` (`GET /courses/:course_id/discussion_topics/:id`, `/groups/:group_id/discussion_topics/:id`)
//! - `DiscussionTopicsController#new` & `#edit` (`GET .../discussion_topics/{new,:id/edit}`)
//! - `DiscussionTopicsController#insights` (`GET /courses/:course_id/discussion_topics/:id/insights`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use canvas_db::discussions_store::{self as ddb, TopicParticipantUpsert};
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::parse_local_id;
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json,
    insert_conditional_release_js_env, insert_student_context_cards_js_env, insert_tutorial_js_env,
    section_list_json,
};
use crate::page::rce::{RceContext, RceInputs, ToolContext, external_tools_display_hashes, insert_rce_js_env};
use crate::page::{self, CourseShell, Crumb, LoadOpts, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const EXTRA_RIGHTS: &[&'static str] = &[
    "read",
    "use_student_view",
    "read_forum",
    "read_announcements",
    "manage",
    "read_as_admin",
    "moderate_forum",
    "post_to_forum",
    "create_forum",
    "create_announcement",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "manage_grades",
    "view_all_grades",
    "manage_rubrics",
    "manage_outcomes",
    "manage_files_add",
    "manage_files_edit",
    "manage_files_delete",
    "manage_groups_add",
    "change_course_state",
    "participate_as_student",
    "edit_discussion_anonymity",
    "edit_discussion_options",
    "edit_discussion_views",
    "apply_default_discussion_options",
];

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn build_prefetch_script(id: &str, url: &str) -> String {
    let id_json = serde_json::to_string(id).expect("string");
    let url_json = serde_json::to_string(url)
        .expect("string")
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    format!(
        "<script>\n//<![CDATA[\n(window.prefetched_xhrs = (window.prefetched_xhrs || {{}}))[{id_json}] = fetch({url_json}, {{\"credentials\":\"same-origin\",\"headers\":{{\"Accept\":\"application/json+canvas-string-ids, application/json\",\"X-Requested-With\":\"XMLHttpRequest\"}}}})\n//]]>\n</script>\n"
    )
}

fn flag_env<'a>(req: &'a Req, shell: &Shell) -> FlagEnv<'a> {
    FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

async fn load_course_disc_policy(
    req: &Req,
    shell: &Shell,
    course_id: i64,
    topic_ids: &[i64],
    assignment_ids: &[i64],
) -> Result<canvas_policy::facts::Facts, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let gscope = GroupScope {
        users: vec![UserId(shell.user.id)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(
        pool,
        &mut facts,
        &CourseworkScope {
            discussion_topics: topic_ids.to_vec(),
            assignments: assignment_ids.to_vec(),
            ..Default::default()
        },
    )
    .await?;
    Ok(facts)
}

fn auto_discovery_link(kind: &str, href: &str, title: &str) -> String {
    let mime = if kind == "atom" {
        "application/atom+xml"
    } else {
        "application/rss+xml"
    };
    format!(
        r#"<link rel="alternate" type="{mime}" title="{}" href="{}" />"#,
        html_escape(title),
        html_escape(href),
    )
}

/// Controller state established before `render_unauthorized_action` ran.
#[derive(Default)]
pub(crate) struct CourseUnauthOpts {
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
pub(crate) async fn rce_env_for_course(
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

pub(super) async fn course_denied(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    headers: &header::HeaderMap,
    opts: CourseUnauthOpts,
) -> Result<Response, Fallback> {
    if !req.html_format {
        return Err(Fallback::unauthorized_at(page::error_pages::ErrorAt {
            page_no_cache: opts.halted_before_action,
            ..page::error_pages::ErrorAt::new("Course", ctx.course.id, opts.active_tab)
        }));
    }
    render_course_unauthorized(req, shell, ctx, headers, opts).await
}

/// `render_unauthorized_action`'s "has not started yet" message for a
/// pending enrollment's `available_at` still in the future.
pub(crate) async fn not_started_message(
    req: &Req,
    l: &str,
    start: Option<chrono::NaiveDateTime>,
) -> Result<Option<String>, Fallback> {
    let now = req.ctx.clock.now_naive();
    let Some(start) = start.filter(|date| *date > now) else { return Ok(None) };
    let zone = crate::time_parse::request_zone(&req.ctx).await?;
    let date = zone.utc_to_local(start);
    let today = zone.utc_to_local(now);
    let display = match date.date().signed_duration_since(today.date()).num_days() {
        0 => crate::i18n::t(l, "date.days.today", "Today", &[]),
        1 => crate::i18n::t(l, "date.days.tomorrow", "Tomorrow", &[]),
        _ if chrono::Datelike::iso_week(&date) == chrono::Datelike::iso_week(&today) => {
            crate::i18n::date_format(l, date, "weekday", "%a")
        }
        _ => crate::i18n::date_string(l, date, today),
    };
    Ok(Some(crate::i18n::t(
        l, "application.errors.unauthorized.not_started_yet",
        "The course you are trying to access has not started yet.  It will start %{date}.",
        &[("date", &display)],
    )))
}

/// `ApplicationController#render_unauthorized_action` (`shared/unauthorized.html.erb`)
/// for an authenticated HTML request on a `Course` context.
pub(crate) async fn render_course_unauthorized(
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
    // `unauthorized.html.erb`'s `send_broken_content!` reads the referer
    crate::page::error_pages::check_broken_link(headers)?;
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
    let content = if let Some(msg) = unavailable {
        let heading = crate::i18n::t(l, "shared.unauthorized.headings.unpublished", "Not Yet Available", &[]);
        format!(
            "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_unpublished.svg\">\n      <h1>{}</h1>\n      <p>{}</p>\n</div>",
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
            "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n{heading}\n      <p>\n{pub_line}        {no_access}\n      </p>\n</div>"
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

/// `show_student_view_button?` for a course page in `STUDENT_VIEW_PAGES`, whose tab
/// (if any) must not be hidden.
fn student_view_button(ctx: &CourseShell, tab: Option<i64>) -> Option<String> {
    (ctx.can("use_student_view") && tab.is_none_or(|t| !ctx.tab_hidden(t)))
        .then(|| format!("/courses/{}/student_view/1", ctx.course.id))
}

/// `render_unauthorized_action` on a group page. `halted` when
/// `require_context_and_read_access` stopped the request before the action ran.
pub(crate) async fn render_group_unauthorized(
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
pub(crate) async fn render_group_unauthorized_env(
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
pub(crate) fn redirect_course_tab_disabled(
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

/// `@context.all_discussion_topics.find` raising `RecordNotFound` on a topic
/// page: `rescue_action_in_public` renders `shared/errors/404_message` in the
/// context's layout (`in_layout`), with the `js_env` `rce_js_env` set first
/// (`env`). No `ErrorReport`; `clear_crumbs`; no active tab.
pub(crate) async fn topic_not_found(
    req: &Req,
    shell: &Shell,
    headers: &header::HeaderMap,
    env: Map<String, Value>,
    in_layout: impl FnOnce(Page) -> Page + Send,
) -> Result<Response, Fallback> {
    use crate::page::error_pages::{NotFound, render_not_found};
    render_not_found(req, Some(shell), headers, NotFound { layout: Some(Box::new(in_layout)), env, ..NotFound::default() }).await
}

/// [`topic_not_found`] on a course topic page. `show` is `discussion_topics#show`,
/// which `STUDENT_VIEW_PAGES` lists with no tab.
pub(crate) async fn course_topic_not_found(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    headers: &header::HeaderMap,
    show: bool,
) -> Result<Response, Fallback> {
    let env = if req.html_format { rce_env_for_course(req, shell, &ctx, ctx.course.id).await? } else { Map::new() };
    let student_view = if show { student_view_button(&ctx, None) } else { None };
    topic_not_found(req, shell, headers, env, move |mut p| {
        p.student_view_button = student_view;
        ctx.page(p)
    })
    .await
}

/// [`topic_not_found`] on a group topic page (`ctx` loaded with
/// `manage_files_add` and `manage_files_edit`).
pub(crate) async fn group_topic_not_found(
    req: &Req,
    shell: &Shell,
    ctx: page::GroupShell,
    headers: &header::HeaderMap,
) -> Result<Response, Fallback> {
    if !req.html_format {
        return topic_not_found(req, shell, headers, Map::new(), move |p| ctx.page(p)).await;
    }
    let env = rce_env_for_group(req, shell, &ctx).await?;
    topic_not_found(req, shell, headers, env, move |p| ctx.page(p)).await
}

async fn rce_env_for_group(
    req: &Req,
    shell: &Shell,
    ctx: &page::GroupShell,
) -> Result<Map<String, Value>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let account_chain = penv::account_chain_settings(pool, ctx.account_id).await?;
    let mut env = Map::new();
    let base = &shell.base_url;
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: base.split("://").nth(1).unwrap_or(base),
            has_user: true,
            context: ctx.rce_context(),
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    Ok(env)
}

/// `flash[:notice] = msg; redirect_to loc` from an HTML action.
pub(crate) fn redirect_with_notice(
    req: &Req,
    headers: &header::HeaderMap,
    loc: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    sess.flash_keep_set("notice", msg);
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(loc, true)?;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}

// ============================================================================
// AnnouncementsController#index
// ============================================================================

pub(crate) async fn course_announcements_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        course_announcements_index_inner(req, course, headers)
    })
    .await
}

pub(crate) async fn group_announcements_index(
    State(app): State<AppState>,
    Path(group): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_announcements_index_inner(req, group, headers)).await
}

const GROUP_ANN_RIGHTS: &[&'static str] = &[
    "read",
    "manage",
    "create_forum",
    "read_announcements",
    "moderate_forum",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

async fn group_announcements_index_inner(
    mut req: Req,
    raw_group: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    let group_id = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    if !req.html_format && req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = page::GroupShell::load(&req, &shell, group_id, GROUP_ANN_RIGHTS).await?;
    // for the access log, which runs after `ctx.page` takes `ctx`
    let log_root_account_id = ctx.group.root_account_id;
    if !ctx.can("read") {
        // `authorized_action` runs before any `js_env`
        return render_group_unauthorized_env(&req, &shell, ctx, &headers, Map::new(), Some("announcements"), false, false, true)
            .await;
    }
    // `tab_enabled?(TAB_ANNOUNCEMENTS)`: `Group#tabs_available` always lists it

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    if !req.html_format {
        let layout = move |p| ctx.page(Page { instui_topnav: true, ..p });
        let nf = page::error_pages::NotFound {
            layout: Some(Box::new(layout)),
            active_tab: Some("announcements"),
            ..Default::default()
        };
        return page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf).await;
    }
    let membership_uuid = ddb::user_group_membership_uuid(pool, group_id, me).await?;
    let has_membership = ctx.has_membership_row;
    let group_feed = format!("group_{}", ctx.group.uuid);
    let member_feed = membership_uuid.filter(|_| has_membership).map(|uuid| format!("group_membership_{uuid}"));
    let atom_feed_code = member_feed.clone().unwrap_or_else(|| group_feed.clone());

    let can_create = ctx.can("create_forum")
        || (ctx.can("read_announcements") && ctx.can("moderate_forum"));
    let mut env = Map::new();
    env.insert(
        "permissions".into(),
        json!({
            "create": can_create,
            "moderate": can_create,
            "manage_course_content_edit": ctx.can("manage_course_content_edit"),
            "manage_course_content_delete": ctx.can("manage_course_content_delete"),
        }),
    );
    env.insert("is_showing_announcements".into(), json!(true));
    env.insert(
        "atom_feed_url".into(),
        json!(format!("/feeds/announcements/{atom_feed_code}.atom")),
    );
    env.insert("ANNOUNCEMENTS_LOCKED".into(), json!(false));

    let fenv = flag_env(&req, &shell);
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let feed_key = if member_feed.is_some() {
        member_feed
    } else if ctx.can("manage") {
        Some(group_feed)
    } else if ctx.group.workflow_state == "available" && ctx.group.is_public.unwrap_or(false) {
        Some(format!("group_{group_id}"))
    } else {
        None
    };
    let l = shell.locale.as_str();
    let mut head_extra = String::new();
    if let Some(fk) = feed_key {
        head_extra.push_str(&auto_discovery_link(
            "atom",
            &format!("/feeds/announcements/{fk}.atom"),
            &crate::i18n::t(l, "announcements.feed_title_group", "Group Announcements Atom Feed", &[]),
        ));
        head_extra.push_str("  ");
        head_extra.push_str(&auto_discovery_link(
            "rss",
            &format!("/feeds/announcements/{fk}.rss"),
            &crate::i18n::t(l, "announcements.podcast_title_group", "Group Announcements Podcast Feed", &[]),
        ));
    }

    let group_name = ctx.group.name.clone().unwrap_or_default();
    let ann_title = crate::i18n::t(l, "titles.announcements", "Announcements", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&ann_title, &group_name])),
        js_bundles: vec!["announcements"],
        css_bundles: vec!["announcements_index"],
        env,
        crumbs: vec![Crumb::text(crate::i18n::t(
            l,
            "announcements.announcements_crumb",
            "Announcements",
            &[],
        ))],
        active_tab: Some("announcements".into()),
        context_in_env: true,
        instui_topnav: true,
        head_extra,
        content: String::new(),
        ..Page::default()
    });
    let resp = page::render(&req, &shell, page).await?;
    // logged once no Fallback can follow, so Rails doesn't log it twice
    ddb::log_asset_access(
        pool,
        me,
        "Group",
        group_id,
        log_root_account_id,
        &format!("announcements:group_{group_id}"),
        "announcements",
        "other",
        Some("announcements"),
        has_membership.then_some("GroupMembership"),
        now,
    )
    .await?;
    Ok(resp)
}

async fn course_announcements_index_inner(
    mut req: Req,
    raw_course: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let course_id = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    if !req.html_format && req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let ctx = CourseShell::load_k5(&req, &shell, course_id, EXTRA_RIGHTS).await?;
    if !ctx.can("read") {
        return course_denied(
            &req,
            &shell,
            ctx,
            &headers,
            CourseUnauthOpts {
                active_tab: Some("announcements"),
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    if !ctx.tab_enabled(page::nav::TAB_ANNOUNCEMENTS) {
        return redirect_course_tab_disabled(&req, &headers, &shell.base_url, course_id);
    }
    if ctx.elementary_homeroom() {
        return Ok(crate::redirect::found(&format!(
            "{}/courses/{course_id}",
            shell.base_url
        )));
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_settings = Settings::parse(course_env.settings.as_deref());
    let announcements_locked =
        course_settings.truthy("lock_all_announcements") || ctx.elementary_homeroom();

    let enr_feed = ddb::user_course_enrollment_feed(pool, course_id, me).await?;
    let course_uuid = ddb::course_feed_uuid(pool, course_id).await?;
    let mtype = enr_feed.as_ref().map(|(_, t)| t.as_str());
    if !req.html_format {
        let student_view_button = student_view_button(&ctx, Some(page::nav::TAB_ANNOUNCEMENTS));
        let shell_ref = &shell;
        let layout = move |p| ctx.page_k5_mode(shell_ref, Page { instui_topnav: true, student_view_button, ..p });
        let nf = page::error_pages::NotFound {
            layout: Some(Box::new(layout)),
            active_tab: Some("announcements"),
            ..Default::default()
        };
        return page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf).await;
    }
    let enr_feed_code = enr_feed
        .as_ref()
        .and_then(|(u, _)| u.as_deref())
        .map(|u| format!("enrollment_{u}"));
    // ActiveRecord#feed_code uses the record id when the uuid is nil.
    let course_feed_code = format!("course_{}", course_uuid.unwrap_or_else(|| course_id.to_string()));
    let atom_feed_code = enr_feed_code.as_deref().unwrap_or(&course_feed_code);

    // `can_create = @context.announcements.temp_record.grants_right?(@current_user, session, :create)`
    let can_create = ctx.can("manage_course_content_add") || ctx.can("create_announcement");
    let can_edit = ctx.can("manage_course_content_edit");
    let can_delete = ctx.can("manage_course_content_delete");

    let mut env = Map::new();
    env.insert(
        "permissions".into(),
        json!({
            "create": can_create,
            "moderate": can_create,
            "manage_course_content_edit": can_edit,
            "manage_course_content_delete": can_delete,
        }),
    );
    env.insert("is_showing_announcements".into(), json!(true));
    env.insert(
        "atom_feed_url".into(),
        json!(format!("/feeds/announcements/{atom_feed_code}.atom")),
    );
    env.insert("ANNOUNCEMENTS_LOCKED".into(), json!(announcements_locked));
    env.insert("COURSE_ID".into(), json!(course_id.to_string()));

    let fenv = flag_env(&req, &shell);
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let mut head_extra = String::new();
    let feed_key: Option<String> = if let Some(ref ec) = enr_feed_code {
        Some(ec.clone())
    } else if ctx.can("manage") {
        Some(course_feed_code)
    } else if course_env.workflow_state == "available" && course_env.is_public.unwrap_or(false) {
        Some(format!("course_{course_id}"))
    } else {
        None
    };
    let l = shell.locale.as_str();
    if let Some(fk) = feed_key {
        head_extra.push_str(&auto_discovery_link(
            "atom",
            &format!("/feeds/announcements/{fk}.atom"),
            &crate::i18n::t(l, "announcements.feed_title_course", "Course Announcements Atom Feed", &[]),
        ));
        head_extra.push_str("  ");
        head_extra.push_str(&auto_discovery_link(
            "rss",
            &format!("/feeds/announcements/{fk}.rss"),
            &crate::i18n::t(l, "announcements.podcast_title_course", "Course Announcements Podcast Feed", &[]),
        ));
    }

    let course_name = ctx.course.name.clone().unwrap_or_default();
    let ann_title = crate::i18n::t(l, "titles.announcements", "Announcements", &[]);
    let student_view_button = student_view_button(&ctx, Some(page::nav::TAB_ANNOUNCEMENTS));
    let page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(crate::i18n::join_title(l, &[&ann_title, &course_name])),
            student_view_button,
            js_bundles: vec!["announcements"],
            css_bundles: vec!["announcements_index"],
            env,
            crumbs: vec![Crumb::text(crate::i18n::t(
                l,
                "announcements.announcements_crumb",
                "Announcements",
                &[],
            ))],
            active_tab: Some("announcements".into()),
            context_in_env: true,
            instui_topnav: true,
            head_extra,
            content: String::new(),
            ..Page::default()
        },
    );
    let resp = page::render(&req, &shell, page).await?;
    // logged once no Fallback can follow, so Rails doesn't log it twice
    ddb::log_asset_access(
        pool,
        me,
        "Course",
        course_id,
        course_env.root_account_id,
        &format!("announcements:course_{course_id}"),
        "announcements",
        "other",
        Some("announcements"),
        mtype,
        now,
    )
    .await?;
    Ok(resp)
}

// ============================================================================
// DiscussionTopicsController#index
// ============================================================================

/// The web JSON route uses the same serializer but runs cache_buster
/// and does not challenge clients with the API's Bearer realm.
fn web_index_json(mut res: Response, xhr: bool) -> Response {
    res.headers_mut().remove(header::WWW_AUTHENTICATE);
    if res.status().is_success() {
        crate::routes::auth::login_redirect::cache_buster(xhr, res)
    } else {
        res
    }
}

pub(crate) async fn course_topics_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let json = !page::html_format(&parts) && parts.headers.get(header::ACCEPT)
        .and_then(|v| v.to_str().ok()).is_some_and(|accept| accept.contains("json"));
    let req = Request::from_parts(parts, body);
    if json {
        let xhr = req.headers().contains_key("x-requested-with");
        return web_index_json(super::course_topics_index(State(app), Path(course), req).await, xhr);
    }
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_topics_index_inner(req, course, headers)).await
}

pub(crate) async fn group_topics_index(
    State(app): State<AppState>,
    Path(group): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let json = !page::html_format(&parts) && parts.headers.get(header::ACCEPT)
        .and_then(|v| v.to_str().ok()).is_some_and(|accept| accept.contains("json"));
    let req = Request::from_parts(parts, body);
    if json {
        let xhr = req.headers().contains_key("x-requested-with");
        return web_index_json(super::group_topics_index(State(app), Path(group), req).await, xhr);
    }
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_topics_index_inner(req, group, headers)).await
}

const GROUP_TOPIC_RIGHTS: &[&'static str] = &[
    "read",
    "read_forum",
    "manage",
    "read_as_admin",
    "moderate_forum",
    "create_forum",
    "post_to_forum",
    "read_announcements",
    "manage_course_content_edit",
    "manage_files_add",
    "manage_files_edit",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "edit_discussion_anonymity",
    "edit_discussion_options",
    "edit_discussion_views",
    "apply_default_discussion_options",
];

pub(super) fn yaml_to_json(v: &canvas_core::yaml::Value) -> Value {
    use canvas_core::yaml::Value as Y;
    match v {
        Y::Nil => Value::Null,
        Y::Bool(b) => Value::Bool(*b),
        Y::Int(n) => Value::from(*n),
        Y::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
        Y::BigDecimal(s) | Y::Str(s) | Y::Symbol(s) => Value::String(s.clone()),
        Y::Array(items) => Value::Array(items.iter().map(yaml_to_json).collect()),
        Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) => {
            let mut m = Map::new();
            for (k, val) in pairs {
                let key = match k {
                    Y::Str(s) | Y::Symbol(s) => s.clone(),
                    Y::Int(n) => n.to_string(),
                    _ => continue,
                };
                m.insert(key, yaml_to_json(val));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

pub(super) fn yaml_setting_to_json(raw: Option<&str>, key: &str) -> Option<Value> {
    let raw = raw?;
    let doc = canvas_core::yaml::decode(raw).ok()?;
    let val = doc.get(key)?;
    Some(yaml_to_json(val))
}

/// `low_level_locked_for?` distinguishes a closed discussion (still
/// viewable) from a discussion that hasn't opened or its module blocks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TopicLock {
    Open,
    Closed,
    Future,
    Module,
}

impl TopicLock {
    pub(super) fn blocks_view(self) -> bool {
        matches!(self, Self::Module | Self::Future)
    }
}

pub(super) async fn load_topic_modules(
    req: &Req,
    facts: &mut canvas_policy::facts::Facts,
    me: i64,
) -> Result<(), Fallback> {
    let items: Vec<_> = facts.coursework.discussion_topics.values()
        .filter(|t| t.could_be_locked)
        .map(|t| ("DiscussionTopic", t.id))
        .collect();
    if !items.is_empty() {
        facts.wiki.module_locks = canvas_policy::module_lock::load_module_locks(
            req.ctx.app.db.default_pool(), &items, &[UserId(me)],
        ).await?;
    }
    Ok(())
}

pub(super) async fn topic_lock(
    req: &Req,
    shell: &Shell,
    facts: &canvas_policy::facts::Facts,
    topic_id: i64,
    deep: bool,
) -> Result<TopicLock, Fallback> {
    use canvas_policy::coursework_facts::TopicContext;
    use canvas_policy::module_lock::ModuleLockOutcome;
    let fenv = flag_env(req, shell);
    let now = req.ctx.clock.now_naive();
    let user = Some(UserId(shell.user.id));
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let mut current = Some(topic_id);
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = current.filter(|id| seen.insert(*id)) {
        let Some(t) = facts.coursework.discussion_topics.get(&id) else { break };
        let paced = match t.context {
            TopicContext::Course(cid) => facts.courses.get(&cid).is_some_and(|c| c.settings.truthy("enable_course_paces")),
            _ => false,
        };
        let (dates, module) = flags.settle(&fenv, |features| {
            let p = Policy::new(facts, features, now);
            let dates = p.topic_overridden_dates(t, user);
            let module = if t.could_be_locked {
                p.item_locked_by_module(&facts.wiki.module_locks, "DiscussionTopic", id, user, deep)
            } else {
                ModuleLockOutcome::Unlocked
            };
            (dates, module)
        }).await?;
        if !paced && dates.0.is_some_and(|u| u > now) {
            return Ok(TopicLock::Future);
        }
        if !paced && dates.1.is_some_and(|l| l < now) {
            return Ok(TopicLock::Closed);
        }
        let locked = match module {
            ModuleLockOutcome::Unlocked => false,
            ModuleLockOutcome::Locked(_) => true,
            ModuleLockOutcome::NeedsEvaluation => crate::routes::modules::progression::item_locked(
                &req.ctx, &facts.wiki.module_locks, "DiscussionTopic", id, shell.user.id, deep,
            ).await?.is_some(),
        };
        if locked {
            return Ok(TopicLock::Module);
        }
        if t.locked {
            return Ok(TopicLock::Closed);
        }
        current = t.root_topic_id;
    }
    Ok(TopicLock::Open)
}

async fn group_topics_index_inner(
    mut req: Req,
    raw_group: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    let announcements = req.params.has("only_announcements");
    let group_id = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    if !req.html_format && req.ctx.login.is_none() {
        return Err(Fallback::UNAUTHORIZED);
    }
    req.ctx.localized = true;
    let shell = if req.params.has("root_discussion_topic_id") {
        Shell::load_allow_embed(&req).await?
    } else {
        Shell::load(&req).await?
    };
    let mut ctx = page::GroupShell::load(&req, &shell, group_id, GROUP_TOPIC_RIGHTS).await?;
    // for the access log, which runs after `ctx.page` takes `ctx`
    let (log_root_account_id, log_has_membership) = (ctx.group.root_account_id, ctx.has_membership_row);
    if !ctx.can("read") {
        return render_group_unauthorized(&req, &shell, ctx, &headers, Map::new(), None, false, true).await;
    }
    let pool = req.ctx.app.db.default_pool();
    if !ctx.can(if announcements { "read_announcements" } else { "read_forum" }) {
        let env = rce_env_for_group(&req, &shell, &ctx).await?;
        return render_group_unauthorized(&req, &shell, ctx, &headers, env, None, true, false).await;
    }
    let me = shell.user.id;
    let filters = match super::topics::index_filters(&req.params, me, announcements) {
        Ok(filters) => filters,
        Err(body) if body["errors"].is_array() => {
            // SearchTermTooShortError has no public HTML rescue. Its
            // logging level suppresses the ErrorReport.
            let env = rce_env_for_group(&req, &shell, &ctx).await?;
            let layout = move |p| ctx.page(Page { instui_topnav: true, ..p });
            let nf = page::error_pages::NotFound { env, layout: Some(Box::new(layout)), ..Default::default() };
            return page::error_pages::render_unreported(
                &mut req, Some(&shell), &headers, nf, axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            ).await;
        }
        Err(body) => {
            let res = crate::api::Encoding::from_headers(&headers).render(axum::http::StatusCode::BAD_REQUEST, body);
            return Ok(crate::routes::auth::login_redirect::cache_buster(headers.contains_key("x-requested-with"), res));
        }
    };
    let now = req.ctx.clock.now_naive();

    let course_id = ctx.parent_course.as_ref().map(|c| c.id);
    if let (Some(cid), Some(root)) = (course_id, req.params.get("root_discussion_topic_id")) {
        return match super::topics::child_topic(
            &req.ctx, &req.params, &shell.base_url, cid, group_id,
            ctx.group.name.as_deref().unwrap_or_default(), root, false,
        ).await {
            Err(e) if e.0 == Fallback::NOT_FOUND.0 => group_topic_not_found(&req, &shell, ctx, &headers).await,
            other => other,
        };
    }

    // ScopedToUser: a group in a course hides children of roots the user can't see.
    let mut visible_roots: Option<Vec<i64>> = None;
    if let Some(cid) = course_id {
        let course_admin = if ctx.facts.courses.contains_key(&CourseId(cid)) {
            let fenv = flag_env(&req, &shell);
            let facts = &ctx.facts;
            PolicyFlags::new(&req.ctx.app.flags)
                .settle(&fenv, |features| {
                    let p = Policy::new(facts, features, now);
                    let c = &facts.courses[&CourseId(cid)];
                    p.grants(c, Some(UserId(me)), "manage")
                        || p.grants(c, Some(UserId(me)), "read_as_admin")
                })
                .await
                .map_err(crate::api::raised::db_err)?
        } else {
            false
        };
        let full_obs = !ddb::user_is_observing_full_course(pool, me, &[cid]).await?.is_empty();
        if !course_admin && !full_obs {
            let obs = ddb::user_observer_associated_ids(pool, me, &[cid]).await?;
            let mut uids = vec![me];
            for (_, sid) in obs {
                if !uids.contains(&sid) {
                    uids.push(sid);
                }
            }
            let mut combined: std::collections::BTreeSet<i64> =
                ddb::ungraded_discussion_topics_visible(pool, &uids, &[cid]).await?.into_iter().collect();
            combined.extend(ddb::graded_discussion_topics_visible(pool, &uids, cid).await?);
            visible_roots = Some(combined.into_iter().collect());
        }
    }
    let pagination = super::page_with_default_per_page(&req.params, usize::MAX / 4, 100).ok_or(Fallback::NOT_FOUND)?;
    let per_page = pagination.per_page;
    let (rows, total) = ddb::list_context_topics(
        pool,
        &ddb::TopicsIndexQuery {
            context_type: "Group",
            context_id: group_id,
            only_announcements: announcements,
            order_by: filters.order_by,
            pinned: filters.pinned,
            filter_unread_for: filters.filter_unread_for,
            restrict_announcement_dates_now: (announcements && !ctx.can("manage") && !ctx.can("read_as_admin")).then_some(now),
            restrict_to_ids: None,
            restrict_sections_for_user: None,
            group_course_visible_root_ids: visible_roots.as_deref().filter(|_| !announcements),
            search_pattern: filters.search_pattern.as_deref(),
            limit: per_page,
            offset: super::page_offset(&pagination),
        },
    )
    .await?;
    let ids: Vec<i64> = rows.iter().map(|t| t.id).collect();
    load_coursework(pool, &mut ctx.facts, &CourseworkScope {
        discussion_topics: ids.clone(),
        ..Default::default()
    }).await?;
    load_topic_modules(&req, &mut ctx.facts, me).await?;
    let paged = crate::api::paginate::Page { total, ..pagination };
    let link = paged.link_header(&format!("{}/api/v1/groups/{group_id}/discussion_topics", shell.base_url), &req.params);
    if !req.html_format {
        let layout = move |p| ctx.page(Page { instui_topnav: true, ..p });
        let nf = page::error_pages::NotFound { layout: Some(Box::new(layout)), ..Default::default() };
        let mut resp = page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf).await?;
        if let Ok(v) = axum::http::HeaderValue::from_str(&link) {
            resp.headers_mut().insert(header::LINK, v);
        }
        return Ok(resp);
    }
    let mut by_id = std::collections::HashMap::new();
    for (id, raw) in ddb::topics_ar_json(pool, &ids).await? {
        let v: Value = serde_json::from_str(&raw).expect("row_to_json is JSON");
        by_id.insert(id, v);
    }
    let mut open_topics = Vec::new();
    let mut locked_topics = Vec::new();
    for id in &ids {
        let Some(t) = by_id.get(id) else { continue };
        let exclude_module = req.params.has("exclude_context_module_locked_topics");
        let lock = topic_lock(&req, &shell, &ctx.facts, *id, exclude_module).await?;
        if (exclude_module && lock == TopicLock::Module)
            || filters.locked.is_some_and(|want| want != (lock != TopicLock::Open))
        {
            continue;
        }
        let entry = json!({ "discussion_topic": t });
        // A future unlock omits can_view and goes in openTopics.
        if t["locked"].as_bool() == Some(true) || lock == TopicLock::Closed {
            locked_topics.push(entry);
        } else {
            open_topics.push(entry);
        }
    }

    let fenv = flag_env(&req, &shell);
    let root_target = Target::existing(&fenv, ContextRef::Account(shell.root.id))
        .await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin))
        .await?;
    let default_disc_opts = fenv.feature_enabled(&root_target, "default_discussion_options").await?;
    let side_comment_count = if fenv.feature_enabled(&site_admin_target, "disallow_threaded_replies_manage").await? {
        ddb::side_comment_count(pool, "Group", group_id).await?
    } else {
        0
    };
    let has_side_comments = fenv.feature_enabled(&site_admin_target, "disallow_threaded_replies_fix_alert").await?
        && side_comment_count > 0;
    let account_chain = penv::account_chain_settings(pool, ctx.account_id).await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(ctx.account_id))
        .await?;
    let (disc_checkpoints, disc_anonymity, feature_flags_url) = match course_id {
        Some(cid) => {
            let ct = Target::existing(&fenv, ContextRef::Course(cid))
                .await?;
            (
                fenv.feature_enabled(&account_target, "discussion_checkpoints").await?,
                fenv.feature_enabled(&ct, "react_discussions_post").await?,
                json!(format!("/courses/{cid}/settings#tab-features")),
            )
        }
        None => (
            fenv.feature_enabled(&account_target, "discussion_checkpoints").await?,
            fenv.feature_enabled(&account_target, "react_discussions_post").await?,
            json!(format!("/accounts/{}/settings#tab-features", ctx.account_id)),
        ),
    };

    let mut env = Map::new();
    let domain = shell.base_url.split("://").nth(1).unwrap_or(&shell.base_url);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain,
            has_user: true,
            context: ctx.rce_context(),
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    env.insert("openTopics".into(), Value::Array(open_topics));
    env.insert("lockedTopics".into(), Value::Array(locked_topics));
    env.insert(
        "newTopicURL".into(),
        json!(format!("/groups/{group_id}/discussion_topics/new")),
    );
    let can_create = ctx.can("create_forum") || ctx.can("moderate_forum");
    let moderate = ctx.can("moderate_forum");
    env.insert(
        "USER_SETTINGS_URL".into(),
        json!(format!("{}/api/v1/users/{me}/settings", shell.base_url)),
    );
    env.insert("FEATURE_FLAGS_URL".into(), feature_flags_url);
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false)),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(ctx.can("manage_tags_add") || ctx.can("manage_tags_edit") || ctx.can("manage_tags_delete")),
    );
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(disc_checkpoints));
    env.insert("HAS_SIDE_COMMENT_DISCUSSIONS".into(), json!(has_side_comments));
    env.insert("AMOUNT_OF_SIDE_COMMENT_DISCUSSIONS".into(), json!(side_comment_count));
    env.insert("totalDiscussions".into(), json!(total));
    env.insert(
        "permissions".into(),
        json!({
            "create": can_create,
            "moderate": moderate,
            "change_settings": false,
            "manage_content": ctx.can("manage_course_content_edit"),
            "publish": moderate,
            "read_as_admin": ctx.can("read_as_admin"),
            "edit_discussion_anonymity": !default_disc_opts || ctx.can("edit_discussion_anonymity"),
            "edit_discussion_options": !default_disc_opts || ctx.can("edit_discussion_options"),
            "edit_discussion_views": !default_disc_opts || ctx.can("edit_discussion_views"),
            "apply_default_discussion_options": default_disc_opts && ctx.can("apply_default_discussion_options"),
        }),
    );
    env.insert("discussion_topic_menu_tools".into(), json!([]));
    env.insert(
        "student_reporting_enabled".into(),
        json!(shell.flag(Owner::Root, "discussions_reporting")),
    );
    env.insert("discussion_anonymity_enabled".into(), json!(disc_anonymity));
    env.insert("discussion_topic_index_menu_tools".into(), json!([]));
    env.insert(
        "show_additional_speed_grader_links".into(),
        json!(fenv.feature_enabled(&site_admin_target, "additional_speedgrader_links").await?),
    );
    env.insert("PER_PAGE".into(), req.params.get("per_page").map_or_else(|| json!(per_page), |raw| json!(raw)));
    if let Some(cid) = course_id {
        let cenv = penv::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
        let course_chain = penv::account_chain_settings(pool, cenv.account_id).await?;
        insert_conditional_release_js_env(
            &mut env,
            pool,
            &cenv,
            &course_chain,
            true,
            &ConditionalReleaseOpts {
                active_rules_at: Some(req.ctx.clock.now_naive()),
                can_read_or_manage_assignments: false,
            },
        )
        .await?;
    }
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let mut prefetches = String::new();
    let pages_count = (total.max(0) as usize).div_ceil(per_page as usize);
    for i in 0..pages_count {
        let url = format!(
            "/api/v1/groups/{group_id}/discussion_topics?exclude_assignment_descriptions=true&exclude_context_module_locked_topics=true&include_assignment=true&page={}&per_page={per_page}&plain_messages=true",
            i + 1
        );
        prefetches.push_str(&build_prefetch_script(
            &format!("prefetched_discussion_topic_page_{i}"),
            &url,
        ));
    }
    let l = shell.locale.as_str();
    let head_extra = auto_discovery_link(
        "atom",
        &format!("/feeds/forums/group_{}.atom", ctx.group.uuid),
        &crate::i18n::t(
            l,
            "discussion_topics.course_discussions_atom_feed_title",
            "Course Discussions Atom Feed",
            &[],
        ),
    );
    let group_name = ctx.group.name.clone().unwrap_or_default();
    let disc_title = crate::i18n::t(l, "titles.discussions", "Discussions", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&disc_title, &group_name])),
        js_bundles: vec!["discussion_topics_index"],
        css_bundles: vec!["discussions_index"],
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.discussions", "Discussions", &[]),
            format!("/groups/{group_id}/discussion_topics"),
        )],
        active_tab: Some("discussions".into()),
        context_in_env: true,
        instui_topnav: true,
        head_extra,
        prefetches,
        raw_env_keys: vec!["openTopics", "lockedTopics"],
        content: String::new(),
        ..Page::default()
    });
    let mut resp = page::render(&req, &shell, page).await?;
    // a group's index runs `Api.paginate` even for HTML, which sets `Link`
    if let Ok(v) = axum::http::HeaderValue::from_str(&link) {
        resp.headers_mut().insert(axum::http::header::LINK, v);
    }
    // logged once no Fallback can follow, so Rails doesn't log it twice
    ddb::log_asset_access(
        pool,
        me,
        "Group",
        group_id,
        log_root_account_id,
        &format!("topics:group_{group_id}"),
        "topics",
        "other",
        Some("topics"),
        log_has_membership.then_some("GroupMembership"),
        now,
    )
    .await?;
    Ok(resp)
}

async fn course_topics_index_inner(
    mut req: Req,
    raw_course: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let announcements = req.params.has("only_announcements");
    let course_id = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    if !req.html_format && req.ctx.login.is_none() {
        return Err(Fallback::UNAUTHORIZED);
    }
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let ctx = CourseShell::load_k5(&req, &shell, course_id, EXTRA_RIGHTS).await?;
    if !ctx.can("read") {
        return course_denied(
            &req,
            &shell,
            ctx,
            &headers,
            CourseUnauthOpts {
                halted_before_action: true,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    if !ctx.can(if announcements { "read_announcements" } else { "read_forum" }) {
        let env = rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        return course_denied(
            &req,
            &shell,
            ctx,
            &headers,
            CourseUnauthOpts {
                env,
                instui_topnav: true,
                ..Default::default()
            },
        )
        .await;
    }

    let pool = req.ctx.app.db.default_pool();
    if !req.html_format {
        let student_view_button = student_view_button(&ctx, None);
        let layout = move |p| ctx.page(Page { instui_topnav: true, student_view_button, ..p });
        let nf = page::error_pages::NotFound { layout: Some(Box::new(layout)), ..Default::default() };
        return page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf).await;
    }
    let me = shell.user.id;
    let filters = match super::topics::index_filters(&req.params, me, announcements) {
        Ok(filters) => filters,
        Err(body) if body["errors"].is_array() => {
            // SearchTermTooShortError has no public HTML rescue. Its
            // logging level suppresses the ErrorReport.
            let env = rce_env_for_course(&req, &shell, &ctx, course_id).await?;
            let student_view_button = student_view_button(&ctx, None);
            let layout = move |p| ctx.page(Page { instui_topnav: true, student_view_button, ..p });
            let nf = page::error_pages::NotFound { env, layout: Some(Box::new(layout)), ..Default::default() };
            return page::error_pages::render_unreported(
                &mut req, Some(&shell), &headers, nf, axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            ).await;
        }
        Err(body) => {
            let res = crate::api::Encoding::from_headers(&headers).render(axum::http::StatusCode::BAD_REQUEST, body);
            return Ok(crate::routes::auth::login_redirect::cache_buster(headers.contains_key("x-requested-with"), res));
        }
    };
    let now = req.ctx.clock.now_naive();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let course_settings = Settings::parse(course_env.settings.as_deref());

    let fenv = flag_env(&req, &shell);
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course_env.account_id))
        .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(shell.root.id))
        .await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin))
        .await?;

    let default_disc_opts = fenv
        .feature_enabled(&root_target, "default_discussion_options")
        .await?;

    let enr_feed = ddb::user_course_enrollment_feed(pool, course_id, me).await?;
    let mtype = enr_feed.as_ref().map(|(_, t)| t.as_str());
    // Compute visible discussion count for `totalDiscussions` & `prefetch_xhr`
    let can_see_all = ctx.can("read_as_admin") || ctx.can("manage") || ctx.can("moderate_forum");
    let full_obs = !ddb::user_is_observing_full_course(pool, me, &[course_id])
        .await?
        .is_empty();
    let restrict_to_ids: Option<Vec<i64>> = if !can_see_all && !full_obs {
        let obs = ddb::user_observer_associated_ids(pool, me, &[course_id]).await?;
        let mut uids = vec![me];
        for (_, sid) in obs {
            if !uids.contains(&sid) {
                uids.push(sid);
            }
        }
        let ungraded = ddb::ungraded_discussion_topics_visible(pool, &uids, &[course_id]).await?;
        let graded = ddb::graded_discussion_topics_visible(pool, &uids, course_id).await?;
        let mut combined: std::collections::BTreeSet<i64> = ungraded.into_iter().collect();
        combined.extend(graded);
        combined.extend(ddb::authored_topic_ids(pool, "Course", course_id, me).await?);
        Some(combined.into_iter().collect())
    } else {
        None
    };
    let (_, total_count) = ddb::list_context_topics(
        pool,
        &ddb::TopicsIndexQuery {
            context_type: "Course",
            context_id: course_id,
            only_announcements: announcements,
            order_by: filters.order_by,
            pinned: filters.pinned,
            filter_unread_for: filters.filter_unread_for,
            restrict_announcement_dates_now: (announcements && !ctx.can("manage") && !ctx.can("read_as_admin")).then_some(now),
            restrict_to_ids: restrict_to_ids.as_deref().filter(|_| !announcements),
            restrict_sections_for_user: (!can_see_all && !full_obs).then_some(me),
            group_course_visible_root_ids: None,
            search_pattern: filters.search_pattern.as_deref(),
            limit: 1,
            offset: 0,
        },
    )
    .await?;
    let total_discussions = total_count.max(0) as usize;
    let per_page: usize = req
        .params
        .get("per_page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(100);
    let pages_count = if total_discussions == 0 {
        0
    } else {
        total_discussions.div_ceil(per_page.max(1))
    };
    let mut prefetches = String::new();
    for i in 0..pages_count {
        let url = format!(
            "/api/v1/courses/{course_id}/discussion_topics?exclude_assignment_descriptions=true&exclude_context_module_locked_topics=true&include%5B%5D=sections_user_count&include%5B%5D=sections&include_assignment=true&page={}&per_page={per_page}&plain_messages=true",
            i + 1
        );
        prefetches.push_str(&build_prefetch_script(
            &format!("prefetched_discussion_topic_page_{i}"),
            &url,
        ));
    }

    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_edit")
        || ctx.can("manage_tags_delete");
    let disc_checkpoints = fenv
        .feature_enabled(&account_target, "discussion_checkpoints")
        .await?;
    let disallow_manage = fenv
        .feature_enabled(&site_admin_target, "disallow_threaded_replies_manage")
        .await?;
    let side_comment_count = if disallow_manage {
        ddb::side_comment_count(pool, "Course", course_id).await?
    } else {
        0
    };
    let has_side_comments = fenv
        .feature_enabled(&site_admin_target, "disallow_threaded_replies_fix_alert")
        .await?
        && side_comment_count > 0;

    let allow_student_topics = course_settings.not_false("allow_student_discussion_topics");
    let can_create_topic = ctx.can("manage_course_content_add")
        || ctx.can("moderate_forum")
        || (allow_student_topics && ctx.can("create_forum"));
    let user_can_moderate = ctx.can("moderate_forum");
    let can_change_settings = ctx.can("manage") || ctx.can("change_course_state");

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let topic_menu_tools = external_tools_display_hashes(
        pool,
        &shell.base_url,
        "discussion_topic_menu",
        tool_ctx,
        &account_ids,
        &[],
        can_right,
    )
    .await?;
    let index_menu_tools = external_tools_display_hashes(
        pool,
        &shell.base_url,
        "discussion_topic_index_menu",
        tool_ctx,
        &account_ids,
        &[],
        can_right,
    )
    .await?;

    let student_reporting = shell.flag(Owner::Root, "discussions_reporting");
    let disc_anonymity = fenv
        .feature_enabled(&course_target, "react_discussions_post")
        .await?;
    let show_sg_links = fenv
        .feature_enabled(&site_admin_target, "additional_speedgrader_links")
        .await?;

    let term_id = ddb::course_enrollment_term_id(pool, course_id).await?;
    let has_grading_periods = ddb::course_has_grading_periods(pool, course_id, term_id).await?;
    let vis_sec_ids = ddb::course_visible_section_ids(pool, course_id, me).await?;
    let all_sections = penv::active_course_sections(pool, course_id).await?;
    let filtered_sections: Vec<_> = match vis_sec_ids {
        None => all_sections,
        Some(allowed) => all_sections
            .into_iter()
            .filter(|s| allowed.contains(&s.id))
            .collect(),
    };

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
            has_user: true,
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
    env.insert("SECTION_LIST".into(), section_list_json(&filtered_sections, true));
    env.insert(
        "USER_SETTINGS_URL".into(),
        json!(format!("{}/api/v1/users/{me}/settings", shell.base_url)),
    );
    env.insert(
        "FEATURE_FLAGS_URL".into(),
        json!(format!("/courses/{course_id}/settings#tab-features")),
    );
    env.insert("ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(), json!(assign_to_tags));
    env.insert("CAN_MANAGE_DIFFERENTIATION_TAGS".into(), json!(can_manage_tags));
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(disc_checkpoints));
    env.insert("HAS_SIDE_COMMENT_DISCUSSIONS".into(), json!(has_side_comments));
    env.insert("AMOUNT_OF_SIDE_COMMENT_DISCUSSIONS".into(), json!(side_comment_count));
    env.insert("totalDiscussions".into(), json!(total_discussions));
    env.insert(
        "permissions".into(),
        json!({
            "create": can_create_topic,
            "moderate": user_can_moderate,
            "change_settings": can_change_settings,
            "manage_content": ctx.can("manage_course_content_edit"),
            "publish": user_can_moderate,
            "read_as_admin": ctx.can("read_as_admin"),
            "edit_discussion_anonymity": !default_disc_opts || ctx.can("edit_discussion_anonymity"),
            "edit_discussion_options": !default_disc_opts || ctx.can("edit_discussion_options"),
            "edit_discussion_views": !default_disc_opts || ctx.can("edit_discussion_views"),
            "apply_default_discussion_options": default_disc_opts && ctx.can("apply_default_discussion_options"),
        }),
    );
    env.insert("discussion_topic_menu_tools".into(), Value::Array(topic_menu_tools));
    env.insert("student_reporting_enabled".into(), json!(student_reporting));
    env.insert("discussion_anonymity_enabled".into(), json!(disc_anonymity));
    env.insert(
        "discussion_topic_index_menu_tools".into(),
        Value::Array(index_menu_tools),
    );
    env.insert("show_additional_speed_grader_links".into(), json!(show_sg_links));
    env.insert("PER_PAGE".into(), req.params.get("per_page").map_or_else(|| json!(per_page), |raw| json!(raw)));
    env.insert("COURSE_ID".into(), json!(course_id.to_string()));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_grading_periods));

    let can_read_or_manage_asg = ctx.can("read")
        || ctx.can("manage_assignments_add")
        || ctx.can("manage_assignments_edit")
        || ctx.can("manage_assignments_delete");
    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts {
            active_rules_at: Some(req.ctx.clock.now_naive()),
            can_read_or_manage_assignments: can_read_or_manage_asg,
        },
    )
    .await?;
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    if can_change_settings {
        env.insert(
            "SETTINGS_URL".into(),
            json!(format!("/api/v1/courses/{course_id}/settings")),
        );
    }
    if default_disc_opts && can_change_settings {
        let defaults = yaml_setting_to_json(course_env.settings.as_deref(), "default_discussion_settings")
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| json!({}));
        env.insert(
            "COURSE_DISCUSSION_SETTINGS".into(),
            json!({
                "use_default": course_settings.truthy("use_default_discussion_settings"),
                "defaults": defaults,
            }),
        );
    }

    let course_uuid = ddb::course_feed_uuid(pool, course_id)
        .await?
        .unwrap_or_else(|| course_id.to_string());
    let l = shell.locale.as_str();
    let head_extra = auto_discovery_link(
        "atom",
        &format!("/feeds/forums/course_{course_uuid}.atom"),
        &crate::i18n::t(
            l,
            "discussion_topics.course_discussions_atom_feed_title",
            "Course Discussions Atom Feed",
            &[],
        ),
    );

    let course_name = ctx.course.name.clone().unwrap_or_default();
    let disc_title = crate::i18n::t(l, "titles.discussions", "Discussions", &[]);
    let student_view_button = student_view_button(&ctx, Some(page::nav::TAB_DISCUSSIONS));
    let page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(crate::i18n::join_title(l, &[&disc_title, &course_name])),
            student_view_button,
            js_bundles: vec!["discussion_topics_index"],
            css_bundles: vec!["discussions_index"],
            env,
            crumbs: vec![Crumb::link(
                crate::i18n::t(l, "crumbs.discussions", "Discussions", &[]),
                format!("/courses/{course_id}/discussion_topics"),
            )],
            active_tab: Some("discussions".into()),
            context_in_env: true,
            instui_topnav: true,
            head_extra,
            prefetches,
            content: String::new(),
            ..Page::default()
        },
    );
    let resp = page::render(&req, &shell, page).await?;
    // logged once no Fallback can follow, so Rails doesn't log it twice
    ddb::log_asset_access(
        pool,
        me,
        "Course",
        course_id,
        course_env.root_account_id,
        &format!("topics:course_{course_id}"),
        "topics",
        "other",
        Some("topics"),
        mtype,
        now,
    )
    .await?;
    Ok(resp)
}

// ============================================================================
// DiscussionTopicsController#show
// ============================================================================

pub(crate) async fn course_topic_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_topic_show_inner(req, course, id, headers)).await
}

pub(crate) async fn course_topic_show_extras(
    State(app): State<AppState>,
    Path((course, id, extras)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    // `discussion_topics/:id/*extras`: a dot in `:id` matches no route
    if crate::api::format::segment(&course).is_err() || crate::api::format::segment(&id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    let id = match extras.rsplit_once('.') {
        Some((_, format)) if !format.contains('/') => format!("{id}.{format}"),
        _ => id,
    };
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_topic_show_inner(req, course, id, headers)).await
}

pub(crate) async fn group_topic_show(
    State(app): State<AppState>,
    Path((group, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        super::group_show::group_topic_show_inner(req, group, id, headers)
    })
    .await
}

pub(crate) async fn group_topic_show_extras(
    State(app): State<AppState>,
    Path((group, id, extras)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    // `discussion_topics/:id/*extras`: a dot in `:id` matches no route
    if crate::api::format::segment(&group).is_err() || crate::api::format::segment(&id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    let id = match extras.rsplit_once('.') {
        Some((_, format)) if !format.contains('/') => format!("{id}.{format}"),
        _ => id,
    };
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        super::group_show::group_topic_show_inner(req, group, id, headers)
    })
    .await
}

/// `DiscussionTopicsController#show` for a logged-in user who can't read the
/// topic: `flash[:error]` and a redirect to the topic list.
/// `discussion_topics/:id(.:format)`: the id, and whether its suffix names a
/// format `show`'s `respond_to { format.html }` has no block for (Rails' 406).
/// A suffixed id that isn't numeric can name a sibling route.
pub(super) fn show_id(raw: &str, html: bool) -> Result<(String, bool), Fallback> {
    use crate::api::format::{Format, split};
    let (id, format) = split(raw)?;
    let non_html = match format {
        Format::None => !html,
        Format::Html => false,
        Format::Other(_) => true,
    };
    Ok((id.to_string(), non_html))
}

fn unreadable_topic_redirect(
    req: &Req,
    headers: &header::HeaderMap,
    base_url: &str,
    course_id: i64,
    announcement: bool,
) -> Result<Response, Fallback> {
    let list = if announcement { "announcements" } else { "discussion_topics" };
    let mut res = crate::routes::modules::redirect_302(&format!("{base_url}/courses/{course_id}/{list}"), true)?;
    flash_unreadable(req, headers, &mut res, announcement);
    Ok(res)
}

pub(super) fn unreadable_message(announcement: bool) -> &'static str {
    if announcement {
        "You do not have access to the requested announcement."
    } else {
        "You do not have access to the requested discussion."
    }
}

pub(super) fn flash_unreadable(req: &Req, headers: &header::HeaderMap, res: &mut Response, announcement: bool) {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &req.ctx.app.cookie_key;
    let msg = unreadable_message(announcement);
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    sess.flash_keep_set("error", msg);
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(page::FlashSwept);
}

/// A private course redirects before the topic lookup. In a public
/// course the action checks the topic and its redirects before authorization.
async fn anonymous_topic_show(
    req: &Req,
    headers: &header::HeaderMap,
    course_id: i64,
    topic_id: i64,
) -> Result<Response, Fallback> {
    use crate::routes::auth::login_redirect as anon;
    let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    if !anon::anon_can_read_course(req, course_id).await? {
        return anon::unauthorized_to_login(req, cookie);
    }
    let pool = req.ctx.app.db.default_pool();
    let opts = LoadOpts { k5: true, horizon: true, ..LoadOpts::default() };
    let Some(topic) = ddb::find_topic(pool, "Course", course_id, topic_id, false).await? else {
        let shell = Shell::load_anonymous(req).await?;
        let ctx = CourseShell::load_opts(req, &shell, course_id, EXTRA_RIGHTS, opts).await?;
        return course_topic_not_found(req, &shell, ctx, headers, true).await;
    };
    let origin = format!("{}://{}", req.scheme, req.host);
    if !topic.is_announcement() && canvas_db::discussions_anon::course_horizon_column(pool, course_id).await? {
        let shell = Shell::load_anonymous(req).await?;
        let ctx = CourseShell::load_opts(req, &shell, course_id, EXTRA_RIGHTS, opts).await?;
        if ctx.horizon_course() {
            return Ok(crate::redirect::found(&format!("{origin}/courses/{course_id}/modules")));
        }
    }
    if topic.workflow_state == "deleted" {
        let list = format!("{origin}/courses/{course_id}/discussion_topics");
        return redirect_with_notice(req, headers, &list, "That topic has been deleted");
    }
    // groups_and_group_topics filters memberships on the current user,
    // so an anonymous visitor cannot take the one-group redirect.
    let right = if topic.is_announcement() { "read_announcements" } else { "read_forum" };
    if anon::anon_course_grants(req, course_id, right).await? {
        return Err(Fallback("page without a login"));
    }
    anon::unauthorized_to_login(req, cookie).map(anon::no_cache)
}

async fn course_topic_show_inner(
    mut req: Req,
    raw_course: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let (raw_id, non_html) = show_id(&raw_id, req.html_format)?;
    let is_mobile_embed = req.params.get("embed") == Some("true");
    let course_id = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let topic_id = parse_local_id(&raw_id)?;
    req.html_format = !non_html;
    if non_html && req.ctx.login.is_none() {
        return Err(Fallback::UNAUTHORIZED);
    }
    // `require_context_and_read_access` runs before the topic lookup
    if req.ctx.login.is_none() {
        req.ctx.localized = true;
        return anonymous_topic_show(&req, &headers, course_id, topic_id).await;
    }
    req.ctx.localized = true;
    let shell = if is_mobile_embed {
        Shell::load_allow_embed(&req).await?
    } else {
        Shell::load_k5(&req).await?
    };
    let opts = LoadOpts { k5: true, horizon: true, ..LoadOpts::default() };
    let ctx = CourseShell::load_opts(&req, &shell, course_id, EXTRA_RIGHTS, opts).await?;
    if non_html {
        // the 406 comes after the read-state writes: nothing it can't render may follow them
        crate::page::error_pages::not_acceptable_unported(&req, &headers, Some(&shell))?;
    }
    if !ctx.can("read") {
        return course_denied(
            &req,
            &shell,
            ctx,
            &headers,
            CourseUnauthOpts {
                halted_before_action: true,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let Some(topic) = ddb::find_topic(pool, "Course", course_id, topic_id, false).await? else {
        return course_topic_not_found(&req, &shell, ctx, &headers, true).await;
    };
    // `show`: a horizon course sends non-announcements to its modules
    if ctx.horizon_course() && !topic.is_announcement() {
        return Ok(crate::redirect::found(&format!("{}/courses/{course_id}/modules", shell.base_url)));
    }
    if topic.workflow_state == "deleted" {
        let loc = format!("{}/courses/{course_id}/discussion_topics", shell.base_url);
        return redirect_with_notice(&req, &headers, &loc, "That topic has been deleted");
    }

    let fenv = flag_env(&req, &shell);
    let mut facts = load_course_disc_policy(
        &req,
        &shell,
        course_id,
        &[topic.id],
        &topic.assignment_id.into_iter().collect::<Vec<_>>(),
    )
    .await?;
    load_topic_modules(&req, &mut facts, me).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let (
        can_read,
        can_update_topic,
        can_attach_topic,
        can_update_asg,
        can_manage_rubrics,
        can_reply,
        topic_admin,
    ) = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let u = Some(UserId(me));
            let dt = &facts.coursework.discussion_topics[&topic.id];
            let asg = topic
                .assignment_id
                .and_then(|aid| facts.coursework.assignments.get(&aid));
            (
                // `@topic.grants_right?(:read) && @topic.visible_for?(@current_user)`
                p.grants(dt, u, "read") && p.topic_visible(dt, u),
                p.grants(dt, u, "update"),
                p.grants(dt, u, "attach"),
                asg.is_some_and(|a| p.grants(a, u, "update")),
                asg.is_some_and(|a| p.grants(a, u, "update")),
                p.grants(dt, u, "reply"),
                p.grants(dt, u, "read_as_admin"),
            )
        })
        .await?;
    let preferred_mod_item_id = req
        .params
        .get("module_item_id")
        .and_then(|s| s.parse::<i64>().ok());
    let sequence_tag = ddb::find_topic_module_tag(
        pool,
        topic.id,
        topic.root_topic_id,
        topic.assignment_id,
        preferred_mod_item_id,
    )
    .await?;

    // Group discussion redirect check (`DiscussionTopicsController#show` lines 849-857).
    // Runs before the unauthorized redirect in Rails, and redirects non-updaters
    // who have exactly one child group topic.
    if let (Some(gc_id), None) = (topic.group_category_id, topic.root_topic_id) {
        if !can_update_topic {
            let child_topics = ddb::user_group_child_topics_for_redirect(
                pool,
                topic.id,
                gc_id,
                topic.assignment_id,
                me,
                ctx.can("read_as_admin"),
            )
            .await?;
            if child_topics.len() == 1 {
                let group_id = child_topics[0].1;
                let mut qs = format!("root_discussion_topic_id={}", topic.id);
                if let Some(raw_q) = req.fullpath.split_once('?').map(|(_, q)| q) {
                    if !raw_q.is_empty() {
                        qs.push('&');
                        qs.push_str(raw_q);
                    }
                }
                let loc = format!("{}/groups/{group_id}/discussion_topics?{qs}", shell.base_url);
                return Ok(crate::redirect::found(&loc));
            }
        }
    }

    // `DiscussionTopic#visible_for?` announcement date checks (non-author, non-manager).
    let ann_hidden_by_date = topic.is_announcement()
        && topic.user_id != Some(me)
        && !ctx.can("manage")
        && !ctx.can("read_as_admin")
        && (topic.lock_at.is_some_and(|t| now > t) || topic.unlock_at.is_some_and(|t| t > now));
    let readable = can_read && !ann_hidden_by_date;
    if !readable && !non_html {
        let enrollment = ddb::user_course_enrollment_feed(pool, course_id, me).await?;
        ddb::log_asset_access(
            pool, me, "Course", course_id, topic.root_account_id, &format!("discussion_topic_{}", topic.id),
            "topics", "topics", topic.title.as_deref(), enrollment.as_ref().map(|(_, t)| t.as_str()), now,
        ).await?;
        return unreadable_topic_redirect(&req, &headers, &shell.base_url, course_id, topic.is_announcement()).map_err(Fallback::after_write);
    }

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let course_settings = Settings::parse(course_env.settings.as_deref());

    let lock = topic_lock(&req, &shell, &facts, topic.id, !topic_admin).await?;
    let locked_blocks_read_state = !readable || (!topic_admin && lock.blocks_view());

    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course_env.account_id))
        .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(shell.root.id))
        .await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin))
        .await?;

    let enhanced_rubrics = fenv.feature_enabled(&course_target, "enhanced_rubrics").await?;
    let lti_ap_disc = fenv
        .feature_enabled(&root_target, "lti_asset_processor_discussions")
        .await?;
    // `asset_processor_eula_js_env_for_discussion`
    let mut eula_launch_urls = None;
    if let Some(aid) = topic.assignment_id {
        if lti_ap_disc && can_reply && ctx.can("participate_as_student") {
            eula_launch_urls = Some(if fenv.feature_enabled(&root_target, "lti_asset_processor").await? {
                crate::routes::lti::eula_launch_urls(pool, &shell.default_host, me, aid).await?
            } else {
                json!([])
            });
        }
    }

    let unfiled_folder_id = if readable {
        Some(canvas_db::files_store::get_or_create_unfiled_folder(pool, "User", me, 0, now).await?.id)
    } else {
        None
    };

    // Side effects matching Rails `#show`:
    // 1. `@topic.change_read_state("read", @current_user)` (unless `@locked` with `!can_view`)
    let existing_part = ddb::topic_participants_for_user(pool, &[topic.id], me)
        .await?
        .into_iter()
        .next();
    let cur_state = existing_part
        .as_ref()
        .map(|p| p.workflow_state.as_str())
        .unwrap_or("unread");
    if !locked_blocks_read_state {
        // `change_read_state` runs `context_module_action(:read)` before its early return
        super::module_action::topic_module_action(
            &req.ctx,
            course_id,
            me,
            &topic,
            super::module_action::ModuleAction::Read,
        )
        .await?;
    }
    if cur_state != "read" && !locked_blocks_read_state {
        // a stream item's `asset_type` is the base class, for announcements too
        ddb::update_stream_item_read_state(pool, "DiscussionTopic", topic.id, me, "read").await?;
        let default_unread = ddb::subentry_counts_by_topic(pool, &[topic.id])
            .await?
            .into_iter()
            .next()
            .map(|(_, c)| c as i32)
            .unwrap_or(0);
        // write-safety: marks the topic read (offset 0); Rails' rerun finds it read
        ddb::upsert_topic_participant(
            pool,
            &TopicParticipantUpsert {
                topic_id: topic.id,
                user_id: me,
                root_account_id: topic.root_account_id,
                default_unread_count: default_unread,
                default_subscribed: topic.user_id == Some(me) && !topic.is_announcement(),
                summary_enabled: topic.summary_enabled,
                new_state: Some("read"),
                offset: 0,
                new_count: topic.is_announcement().then_some(0),
                subscribed: None,
                now,
            },
        )
        .await?;
    }

    if non_html {
        // `respond_to { format.html }` raises before `log_page_view` records the access
        let topic_title = topic.title.clone().unwrap_or_default();
        let title = crate::i18n::join_title(&shell.locale, &[&crate::i18n::t(&shell.locale, "titles.topic", "Topic", &[]), &topic_title]);
        let active_tab = if topic.is_announcement() { "announcements" } else { "discussions" };
        let student_view_button = student_view_button(&ctx, None);
        let shell_ref = &shell;
        let announcement = topic.is_announcement();
        let layout = move |p: Page| {
            let mut p = ctx.page_k5_mode(shell_ref, Page { title: Some(title), student_view_button, instui_topnav: true, ..p });
            if readable {
                p.js_bundles.insert(0, "discussion_topics_post");
                p.css_bundles = vec!["discussions_index", "learning_outcomes", "enhanced_rubrics"];
            } else {
                p.flash_now.push(("error", super::pages::unreadable_message(announcement).to_owned()));
            }
            p
        };
        let nf = crate::page::error_pages::NotFound { layout: Some(Box::new(layout)), active_tab: Some(active_tab), ..Default::default() };
        let mut response = crate::page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf)
            .await.map_err(|f| Fallback::after_write(f.0))?;
        if !readable {
            super::pages::flash_unreadable(&req, &headers, &mut response, topic.is_announcement());
        }
        return Ok(response);
    }

    // 2. `log_asset_access(@topic, "topics", "topics")`
    let enr_feed = ddb::user_course_enrollment_feed(pool, course_id, me).await?;
    let mtype = enr_feed.as_ref().map(|(_, t)| t.as_str());
    // `asset_string` names the base class: an Announcement is a discussion_topic
    let topic_asset_str = format!("discussion_topic_{}", topic.id);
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
            has_user: true,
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
    if ctx.can("manage") {
        insert_student_context_cards_js_env(
            &mut env,
            pool,
            &shell.base_url,
            ToolContext::Course(course_id),
            &account_ids,
            |r| ctx.try_can(r),
            ctx.analytics_2,
        )
        .await?;
    }

    let term_id = ddb::course_enrollment_term_id(pool, course_id).await?;
    let has_grading_periods = ddb::course_has_grading_periods(pool, course_id, term_id).await?;
    let vis_sec_ids = ddb::course_visible_section_ids(pool, course_id, me).await?;
    let all_sections = penv::active_course_sections(pool, course_id).await?;
    let filtered_sections: Vec<_> = match vis_sec_ids {
        None => all_sections,
        Some(allowed) => all_sections
            .into_iter()
            .filter(|s| allowed.contains(&s.id))
            .collect(),
    };

    let mut current_page: i64 = 0;
    let mut deep_link_val: Option<Value> = None;
    if let Some(raw_eid) = req.params.get("entry_id") {
        if let Ok(eid) = raw_eid.parse::<i64>() {
            if let Some((entry, top_created_at)) =
                ddb::find_entry_for_deep_link(pool, topic.id, eid).await?
            {
                deep_link_val = Some(json!({
                    "root_entry_id": entry.root_entry_id,
                    "parent_id": entry.parent_id,
                    "entry_id": entry.id,
                }));
                let sort_order = if topic.sort_order_locked {
                    topic.sort_order.as_str()
                } else {
                    match existing_part.as_ref().map(|p| p.sort_order.as_str()) {
                        Some("inherit") => topic.sort_order.as_str(),
                        Some(other) => other,
                        None => "asc",
                    }
                };
                let count_before = ddb::count_root_entries_before(
                    pool,
                    topic.id,
                    top_created_at,
                    sort_order == "desc",
                )
                .await?;
                current_page = count_before / 20;
            }
        }
    }

    env.insert("SECTION_LIST".into(), section_list_json(&filtered_sections, true));
    env.insert("per_page".into(), json!(20));
    env.insert("split_screen_view_initial_page_size".into(), json!(5));
    env.insert("current_page".into(), json!(current_page));
    env.insert(
        "context_rubric_associations_url".into(),
        json!(format!("/courses/{course_id}/rubric_associations")),
    );
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_grading_periods));
    if let Some(dl) = deep_link_val {
        env.insert("discussions_deep_link".into(), dl);
    }

    if let Some((asset_type, asset_id)) = sequence_tag {
        env.insert(
            "SEQUENCE".into(),
            json!({
                "ASSET_TYPE": if asset_type == "Assignment" { "Assignment" } else { "Discussion" },
                "ASSET_ID": asset_id,
                "COURSE_ID": course_id,
            }),
        );
    }

    // SpeedGrader URL template if graded discussion
    let asg_meta = match topic.assignment_id {
        Some(aid) => ddb::topic_assignment_meta(pool, aid).await?,
        None => None,
    };
    if let (Some(aid), Some((asg_ctx_id, _, _, _))) = (topic.assignment_id, &asg_meta) {
        if ddb::course_allows_speed_grader(pool, course_id).await?
            && (ctx.can("manage_grades") || ctx.can("view_all_grades"))
        {
            env.insert(
                "SPEEDGRADER_URL_TEMPLATE".into(),
                json!(format!(
                    "/courses/{asg_ctx_id}/gradebook/speed_grader?assignment_id={aid}&student_id=%3Astudent_id"
                )),
            );
        }
    }

    let allow_student_att = course_settings.not_false("allow_student_forum_attachments");
    let available_for = topic.published() && lock == TopicLock::Open;
    let can_attach_entries = can_attach_topic
        || (allow_student_att && ctx.can("post_to_forum") && available_for);
    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_edit")
        || ctx.can("manage_tags_delete");
    let topic_menu_tools = external_tools_display_hashes(
        pool,
        &shell.base_url,
        "discussion_topic_menu",
        ToolContext::Course(course_id),
        &account_ids,
        &[],
        |r| ctx.try_can(r),
    )
    .await?;

    let disc_grading_view = fenv
        .feature_enabled(&site_admin_target, "discussion_grading_view")
        .await?;
    let disc_ver_hist = fenv
        .feature_enabled(&site_admin_target, "discussion_entry_version_history")
        .await?;
    let disc_pin_post = fenv.feature_enabled(&course_target, "discussion_pin_post").await?;
    let restore_entry = fenv
        .feature_enabled(&course_target, "restore_discussion_entry")
        .await?;
    let apollo_caching = fenv
        .feature_enabled(&site_admin_target, "apollo_caching")
        .await?;
    let disc_checkpoints = fenv
        .feature_enabled(&account_target, "discussion_checkpoints")
        .await?;
    let is_instructor = ctx.can("read_as_admin")
        || ddb::user_is_course_instructor(pool, course_id, me).await?;
    let user_can_summarize = !topic.is_announcement()
        && is_instructor
        && fenv.feature_enabled(&course_target, "discussion_summary").await?;
    let user_can_insights = !topic.is_announcement()
        && is_instructor
        && fenv.feature_enabled(&course_target, "discussion_insights").await?;

    let user_uuid = shell.user.uuid.as_deref().unwrap_or("");
    let raw_key = format!("{user_uuid}vyfW=;[p-0?:{{P_=HUpgraqe;njalkhpvoiulkimmaqewg");
    // Ruby `Base64.encode64` wraps at 60 chars and appends trailing `\n`
    let b64 = base64::engine::general_purpose::STANDARD.encode(raw_key.as_bytes());
    let mut cache_key = String::with_capacity(b64.len() + 4);
    for chunk in b64.as_bytes().chunks(60) {
        cache_key.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        cache_key.push('\n');
    }

    let summary_enabled = existing_part
        .as_ref()
        .map(|p| p.summary_enabled)
        .unwrap_or(topic.summary_enabled);
    let has_sub_asgs = asg_meta.as_ref().is_some_and(|m| m.1);

    let mut edit_url = format!("/courses/{course_id}/discussion_topics/{}/edit", topic.id);
    if req.params.get("embed") == Some("true") {
        edit_url.push_str("?embed=true");
    }
    env.insert("course_id".into(), json!(raw_course));
    env.insert("context_type".into(), json!(topic.context_type));
    env.insert("context_id".into(), json!(course_id));
    env.insert("EDIT_URL".into(), json!(edit_url));
    env.insert(
        "INSIGHTS_URL".into(),
        json!(format!("/courses/{course_id}/discussion_topics/{}/insights", topic.id)),
    );
    env.insert(
        "PEER_REVIEWS_URL".into(),
        match (topic.assignment_id, &asg_meta) {
            (Some(aid), Some((asg_ctx_id, _, _, _))) => {
                json!(format!("/courses/{asg_ctx_id}/assignments/{aid}/peer_reviews"))
            }
            _ => Value::Null,
        },
    );
    env.insert("ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(), json!(assign_to_tags));
    env.insert("CAN_MANAGE_DIFFERENTIATION_TAGS".into(), json!(can_manage_tags));
    env.insert("discussion_topic_id".into(), json!(topic.id));
    env.insert(
        "manual_mark_as_read".into(),
        json!(shell.prefs.truthy("manual_mark_as_read")),
    );
    env.insert("discussion_topic_menu_tools".into(), Value::Array(topic_menu_tools));
    env.insert("rce_mentions_in_discussions".into(), json!(!topic.anonymous()));
    env.insert("discussion_grading_view".into(), json!(disc_grading_view));
    env.insert("discussion_entry_version_history".into(), json!(disc_ver_hist));
    env.insert("discussion_translation_available".into(), json!(false));
    env.insert("discussion_translation_feedback".into(), json!(false));
    env.insert("ai_translation_improvements".into(), json!(true));
    env.insert("cedar_translation".into(), json!(true));
    env.insert("discussion_translation_languages".into(), json!([]));
    env.insert("discussion_anonymity_enabled".into(), json!(true));
    env.insert("user_can_summarize".into(), json!(user_can_summarize));
    env.insert("user_can_access_insights".into(), json!(user_can_insights));
    env.insert("discussion_pin_post".into(), json!(disc_pin_post));
    env.insert("discussion_summary_enabled".into(), json!(summary_enabled));
    env.insert("should_show_deeply_nested_alert".into(), json!(true));
    env.insert("can_attach_entries".into(), json!(can_attach_entries));
    env.insert(
        "DISCUSSION".into(),
        json!({
            "GRADED_RUBRICS_URL": match (topic.assignment_id, &asg_meta) {
                (Some(aid), Some((asg_ctx_id, _, _, _))) => {
                    json!(format!("/courses/{asg_ctx_id}/assignments/{aid}/rubric"))
                }
                _ => Value::Null,
            },
            "CONTEXT_RUBRICS_URL": if can_update_asg {
                format!("/courses/{course_id}/rubrics")
            } else {
                String::new()
            },
            "ATTACHMENTS_FOLDER_ID": unfiled_folder_id,
            "ASSIGNMENT": topic.assignment_id.map(|aid| format!("assignment_{aid}")),
            "preferences": {
                "discussions_splitscreen_view": shell.prefs.truthy("discussions_splitscreen_view"),
            },
        }),
    );
    env.insert("apollo_caching".into(), json!(apollo_caching));
    env.insert("discussion_cache_key".into(), json!(cache_key));
    env.insert(
        "checkpointed_discussion_without_feature_flag".into(),
        if topic.assignment_id.is_some() {
            json!(has_sub_asgs && !disc_checkpoints)
        } else {
            Value::Null
        },
    );
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(disc_checkpoints));
    env.insert("DISCUSSION_DEFAULT_EXPAND_ENABLED".into(), json!(true));
    env.insert("DISCUSSION_DEFAULT_SORT_ENABLED".into(), json!(true));
    env.insert("restore_discussion_entry".into(), json!(restore_entry));
    env.insert("enhanced_rubrics_enabled".into(), json!(enhanced_rubrics));
    env.insert("PERMISSIONS".into(), json!({ "manage_rubrics": can_manage_rubrics }));
    if let Some(urls) = eula_launch_urls {
        env.insert("ASSET_PROCESSOR_EULA_LAUNCH_URLS".into(), urls);
    }
    // `enhanced_rubrics_assignments_js_env(@topic.assignment)` returns early
    // unless `Rubric.enhanced_rubrics_assignments_enabled?(@context)`
    let rubrics_env = enhanced_rubrics && fenv.feature_enabled(&site_admin_target, "enhanced_rubrics_assignments").await?;
    if let (true, Some(aid)) = (rubrics_env, topic.assignment_id) {
        crate::routes::quizzes::show_page::insert_enhanced_rubrics_env(&req, &shell, &ctx, &fenv, &course_env, aid, &mut env).await?;
    }

    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts {
            active_rules_at: None,
            can_read_or_manage_assignments: false,
        },
    )
    .await?;

    let mut head_extra = String::new();
    let enr_feed_code = enr_feed
        .as_ref()
        .and_then(|(u, _)| u.as_deref())
        .map(|u| format!("enrollment_{u}"));
    let rss_feed_code = match enr_feed_code {
        Some(c) => Some(c),
        None if course_env.workflow_state == "available" => {
            let uuid = ddb::course_feed_uuid(pool, course_id).await?.unwrap_or_else(|| course_id.to_string());
            Some(format!("course_{uuid}"))
        }
        None => None,
    };
    let l = shell.locale.as_str();
    if let Some(fc) = rss_feed_code {
        head_extra.push_str(&auto_discovery_link(
            "atom",
            &format!("/feeds/topics/{}/{fc}.atom", topic.id),
            &crate::i18n::t(l, "discussion_topics.discussion_atom_feed_title", "Discussion Atom Feed", &[]),
        ));
        if topic.podcast_enabled {
            head_extra.push('\n');
            head_extra.push_str(&auto_discovery_link(
                "rss",
                &format!("/feeds/topics/{}/{fc}.rss", topic.id),
                &crate::i18n::t(l, "discussion_topics.discussion_podcast_feed_title", "Discussion Podcast Feed", &[]),
            ));
        }
    }

    let topic_title = topic.title.clone().unwrap_or_default();
    let (active_tab, section_crumb) = if topic.is_announcement() {
        (
            "announcements",
            Crumb::link(
                crate::i18n::t(l, "crumbs.announcements", "Announcements", &[]),
                format!("/courses/{course_id}/announcements"),
            ),
        )
    } else {
        (
            "discussions",
            Crumb::link(
                crate::i18n::t(l, "crumbs.discussions", "Discussions", &[]),
                format!("/courses/{course_id}/discussion_topics"),
            ),
        )
    };
    let topic_crumb = Crumb::link(
        topic_title.clone(),
        format!("/courses/{course_id}/discussion_topics/{}", topic.id),
    );

    let topic_prefix = crate::i18n::t(l, "titles.topic", "Topic", &[]);
    let student_view_button = student_view_button(&ctx, None);
    let page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(crate::i18n::join_title(l, &[&topic_prefix, &topic_title])),
            student_view_button,
            js_bundles: vec!["discussion_topics_post"],
            css_bundles: vec!["discussions_index", "learning_outcomes", "enhanced_rubrics"],
            body_classes: if is_mobile_embed {
                vec!["mobile-embed"]
            } else {
                vec![]
            },
            mobile_embed: is_mobile_embed,
            env,
            crumbs: vec![section_crumb, topic_crumb],
            active_tab: Some(active_tab.into()),
            context_in_env: true,
            instui_topnav: true,
            head_extra,
            content: String::new(),
            ..Page::default()
        },
    );
    let resp = page::render(&req, &shell, page).await?;
    // logged once no Fallback can follow, so Rails doesn't log it twice
    ddb::log_asset_access(
        pool,
        me,
        "Course",
        course_id,
        course_env.root_account_id,
        &topic_asset_str,
        "topics",
        "topics",
        topic.title.as_deref(),
        mtype,
        now,
    )
    .await?;
    Ok(resp)
}

// ============================================================================
// DiscussionTopicsController#insights, #new, #edit
// ============================================================================

pub(crate) async fn course_topic_insights(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        course_topic_insights_inner(req, course, id, headers)
    })
    .await
}

async fn course_topic_insights_inner(
    mut req: Req,
    raw_course: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let course_id = crate::api::find::course_id_in(&req.ctx, &raw_course).await?.ok_or(Fallback::NOT_FOUND)?;
    let topic_id = parse_local_id(&raw_id)?;
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let ctx = CourseShell::load_k5(&req, &shell, course_id, EXTRA_RIGHTS).await?;
    if !ctx.can("read") {
        return course_denied(
            &req,
            &shell,
            ctx,
            &headers,
            CourseUnauthOpts {
                halted_before_action: true,
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    // `all_discussion_topics.find` finds deleted topics too
    let Some(topic) = ddb::find_topic(pool, "Course", course_id, topic_id, false).await? else {
        return course_topic_not_found(&req, &shell, ctx, &headers, false).await;
    };
    let fenv = flag_env(&req, &shell);
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let is_instructor =
        ctx.can("read_as_admin") || ddb::user_is_course_instructor(pool, course_id, me).await?;
    let allowed = !topic.is_announcement()
        && is_instructor
        && fenv.feature_enabled(&course_target, "discussion_insights").await?;
    if !allowed {
        let env = rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        return course_denied(
            &req,
            &shell,
            ctx,
            &headers,
            CourseUnauthOpts {
                env,
                ..Default::default()
            },
        )
        .await;
    }

    let survey_link = canvas_db::settings::get(pool, "discussion_ai_survey_link")
        .await?
        .unwrap_or_else(|| {
            "https://docs.google.com/forms/d/e/1FAIpQLSf6YbHitSwTemk5v1qf8lCFdgVdQvIHXQ16zhzo05qbrqctfA/viewform"
                .into()
        });
    let asg_meta = match topic.assignment_id {
        Some(aid) => ddb::topic_assignment_meta(pool, aid).await?,
        None => None,
    };
    let speedgrader_url = match (topic.assignment_id, &asg_meta) {
        (Some(aid), Some((asg_ctx_id, _, _, _)))
            if ddb::course_allows_speed_grader(pool, course_id).await?
                && (ctx.can("manage_grades") || ctx.can("view_all_grades")) =>
        {
            json!(format!(
                "{}/courses/{asg_ctx_id}/gradebook/speed_grader?assignment_id={aid}&student_id=%3Astudent_id",
                shell.base_url
            ))
        }
        _ => Value::Null,
    };

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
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
            has_user: true,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: None,
        },
    )
    .await?;
    env.insert("course_id".into(), json!(raw_course));
    env.insert("context_type".into(), json!(topic.context_type));
    env.insert("context_id".into(), json!(course_id));
    env.insert("discussion_topic_id".into(), json!(topic.id));
    env.insert(
        "INSIGHTS_URL".into(),
        json!(format!("/courses/{course_id}/discussion_topics/{}/insights", topic.id)),
    );
    env.insert("discussion_ai_survey_link".into(), json!(survey_link));
    env.insert("SPEEDGRADER_URL_TEMPLATE".into(), speedgrader_url);

    let l = shell.locale.as_str();
    let topic_title = topic.title.clone().unwrap_or_default();
    let page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(crate::i18n::join_title(l, &["Discussion Insights", &topic_title])),
            js_bundles: vec!["discussion_topic_insights"],
            css_bundles: vec![],
            env,
            crumbs: vec![
                Crumb::link(
                    crate::i18n::t(l, "crumbs.discussions", "Discussions", &[]),
                    format!("/courses/{course_id}/discussion_topics"),
                ),
                Crumb::link(
                    topic_title,
                    format!("/courses/{course_id}/discussion_topics/{}", topic.id),
                ),
                Crumb::text(crate::i18n::t(
                    l,
                    "discussion_topics.insights_crumb",
                    "Discussion Insights",
                    &[],
                )),
            ],
            active_tab: Some("discussions".into()),
            context_in_env: true,
            content: "<div id='discussion-insights-container'/>".into(),
            ..Page::default()
        },
    );
    page::render(&req, &shell, page).await
}

pub(crate) async fn group_topic_insights(
    State(app): State<AppState>,
    Path((group, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        group_topic_insights_inner(req, group, id, headers)
    })
    .await
}

async fn group_topic_insights_inner(
    mut req: Req,
    raw_group: String,
    raw_id: String,
    headers: header::HeaderMap,
) -> Result<Response, Fallback> {
    let group_id = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let topic_id = parse_local_id(&raw_id)?;
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = crate::page::GroupShell::load(&req, &shell, group_id, &["read", "manage_files_add", "manage_files_edit"]).await?;
    if !ctx.can("read") {
        return render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            Map::new(),
            None,
            false,
            true,
        )
        .await;
    }
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    // `all_discussion_topics.find` finds deleted topics too
    let Some(topic) = ddb::find_topic(pool, "Group", group_id, topic_id, false).await? else {
        return group_topic_not_found(&req, &shell, ctx, &headers).await;
    };
    let parent_course_id = ctx.parent_course.as_ref().map(|c| c.id);
    let allowed = if topic.is_announcement() {
        false
    } else if let Some(cid) = parent_course_id {
        let fenv = flag_env(&req, &shell);
        let course_target = Target::existing(&fenv, ContextRef::Course(cid))
            .await?;
        if !fenv.feature_enabled(&course_target, "discussion_insights").await? {
            false
        } else {
            let course_shell = CourseShell::load(&req, &shell, cid, &["read_as_admin", "manage_grades", "view_all_grades"]).await?;
            course_shell.can("read_as_admin") || ddb::user_is_course_instructor(pool, cid, me).await?
        }
    } else {
        false
    };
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
            has_user: true,
            context: RceContext::Group {
                account_id: Some(ctx.group.account_id),
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
            },
            account_chain: None,
        },
    )
    .await?;
    if !allowed {
        return render_group_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            env,
            None,
            false,
            false,
        )
        .await;
    }

    let cid = parent_course_id.unwrap();
    let course_shell = CourseShell::load(&req, &shell, cid, &["manage_grades", "view_all_grades"]).await?;
    let survey_link = canvas_db::settings::get(pool, "discussion_ai_survey_link")
        .await?
        .unwrap_or_else(|| {
            "https://docs.google.com/forms/d/e/1FAIpQLSf6YbHitSwTemk5v1qf8lCFdgVdQvIHXQ16zhzo05qbrqctfA/viewform"
                .into()
        });
    let asg_meta = match topic.assignment_id {
        Some(aid) => ddb::topic_assignment_meta(pool, aid).await?,
        None => None,
    };
    let speedgrader_url = match (topic.assignment_id, &asg_meta) {
        (Some(aid), Some((asg_ctx_id, _, _, _)))
            if ddb::course_allows_speed_grader(pool, cid).await?
                && (course_shell.can("manage_grades") || course_shell.can("view_all_grades")) =>
        {
            json!(format!(
                "{}/courses/{asg_ctx_id}/gradebook/speed_grader?assignment_id={aid}&student_id=%3Astudent_id",
                shell.base_url
            ))
        }
        _ => Value::Null,
    };
    env.insert("course_id".into(), json!(cid.to_string()));
    env.insert("context_type".into(), json!(topic.context_type));
    env.insert("context_id".into(), json!(group_id.to_string()));
    env.insert("discussion_topic_id".into(), json!(topic.id.to_string()));
    env.insert(
        "INSIGHTS_URL".into(),
        json!(format!("/groups/{group_id}/discussion_topics/{}/insights", topic.id)),
    );
    env.insert("discussion_ai_survey_link".into(), json!(survey_link));
    env.insert("SPEEDGRADER_URL_TEMPLATE".into(), speedgrader_url);

    let l = shell.locale.as_str();
    let topic_title = topic.title.clone().unwrap_or_default();
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &["Discussion Insights", &topic_title])),
        js_bundles: vec!["discussion_topic_insights"],
        css_bundles: vec![],
        env,
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.discussions", "Discussions", &[]),
                format!("/groups/{group_id}/discussion_topics"),
            ),
            Crumb::link(
                topic_title,
                format!("/groups/{group_id}/discussion_topics/{}", topic.id),
            ),
            Crumb::text(crate::i18n::t(
                l,
                "discussion_topics.insights_crumb",
                "Discussion Insights",
                &[],
            )),
        ],
        active_tab: Some("discussions".into()),
        context_in_env: true,
        content: "<div id='discussion-insights-container'/>".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

pub(super) async fn render_editor(
    req: &Req,
    shell: &Shell,
    page: Page,
    headers: &header::HeaderMap,
) -> Result<Response, Fallback> {
    let mut response = page::render(req, shell, page).await?;
    // cache_buster skips XHR, leaving cache control to Rack::ETag.
    if headers.get("x-requested-with").is_some_and(|h| h.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest")) {
        response.headers_mut().remove(header::CACHE_CONTROL);
        response.headers_mut().remove(header::PRAGMA);
    }
    Ok(response)
}

pub(crate) async fn course_topics_new(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        super::edit_page::course_topic_edit_or_new_inner(req, course, None, headers)
    })
    .await
}

pub(crate) async fn group_topics_new(
    State(app): State<AppState>,
    Path(group): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        super::group_edit::group_topic_edit_or_new_inner(req, group, None, headers)
    })
    .await
}

pub(crate) async fn course_topic_edit(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        super::edit_page::course_topic_edit_or_new_inner(req, course, Some(id), headers)
    })
    .await
}

pub(crate) async fn group_topic_edit(
    State(app): State<AppState>,
    Path((group, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        super::group_edit::group_topic_edit_or_new_inner(req, group, Some(id), headers)
    })
    .await
}
