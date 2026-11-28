//! Course home, index, and auxiliary HTML pages for the `courses` group:
//! - `GET /courses/{id}` (`courses#show` HTML — 538 check-suite reqs)
//! - `GET /courses` (`courses#index` HTML — 39 reqs)
//! - `GET /courses/{course_id}/confirm_action` (`courses#confirm_action` — 1 req)
//! - `GET /courses/{course_id}/users/prior` (`context#prior_users` — 1 req)
//! - `GET /courses/{course_id}/user_services` (`context#roster_user_services` — 1 req)

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::accounts_ext_rows as aedb;
use canvas_db::assignments_store as astore;
use canvas_db::courses_rows as cdb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::modules_rows as mdb;
use canvas_db::page_env_store as pedb;
use canvas_db::pages_store as pgdb;
use canvas_db::unported;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use canvas_policy::Policy;
use canvas_serializers::{Need, Rows, Unported, View};
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use minijinja::{Environment as JinjaEnv, context as jinja_ctx};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::assets;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json, course_inherited_bool,
    insert_conditional_release_js_env, insert_js_rights, insert_tutorial_js_env, section_list_json,
};
use crate::page::nav::{Crumb, TAB_ACCESSIBILITY, TAB_FILES, TAB_PEOPLE};
use crate::page::rce::{
    RceContext, RceInputs, ToolContext, external_tools_display_hashes, insert_rce_js_env,
};
use crate::page::wiki_env::{WikiDataInputs, WikiPageData, insert_js_wiki_data};
use crate::page::{self, CourseShell, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const SHOW_RIGHTS: &[&str] = &[
    "read",
    "read_as_admin",
    "manage",
    "manage_courses_publish",
    "manage_courses_conclude",
    "delete",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_files_add",
    "manage_files_edit",
    "manage_grades",
    "read_grades",
    "view_all_grades",
    "direct_share",
    "view_unpublished_items",
    "manage_announcements",
    "read_announcements",
    "moderate_forum",
    "manage_groups_add",
    "manage_groups_manage",
    "manage_groups_delete",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "manage_tags_manage",
    "use_student_view",
    "participate_as_student",
];

const MODULE_MENU_PLACEMENTS: &[&str] = &[
    "assignment_menu",
    "discussion_topic_menu",
    "file_menu",
    "module_menu",
    "quiz_menu",
    "wiki_page_menu",
    "module_index_menu",
    "module_group_menu",
    "module_index_menu_modal",
    "module_menu_modal",
];

const WIKI_POLICY_RIGHTS: &[&str] = &[
    "read",
    "view_unpublished_items",
    "create_page",
    "update_page",
    "delete_page",
    "update",
    "publish_page",
    "manage_assign_to",
];

const PAGE_POLICY_RIGHTS: &[&str] = &[
    "read",
    "update_content",
    "read_revisions",
    "create",
    "update",
    "delete",
    "manage_assign_to",
];


const PRIOR_USERS_RIGHTS: &[&str] = &[
    "manage_students",
    "allow_course_admin_actions",
    "read_prior_roster",
];

const CONFIRM_ACTION_RIGHTS: &[&str] = &[
    "manage_courses_publish",
    "manage_courses_conclude",
    "delete",
];

pub async fn course_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    if req.headers().get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest") {
        // XHR to /courses/:id returns JSON in Rails
        let app2 = app.clone();
        return crate::proxy::forward(State(app2), req).await;
    }
    let cookie_header = req
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let headers = req.headers().clone();
    page::serve(app, req, move |r| course_show_page(r, id, cookie_header, headers)).await
}

pub async fn courses_index(State(app): State<AppState>, req: Request) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, courses_index_page).await
}

pub async fn confirm_action(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| confirm_action_page(r, course_id, headers)).await
}

pub async fn prior_users(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| prior_users_page(r, course_id, headers)).await
}

pub async fn course_user_services(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| course_user_services_page(r, course_id)).await
}

fn parse_course_id(raw: &str) -> Result<i64, Fallback> {
    let Some(gid) = GlobalId::parse(raw) else {
        return Err(Fallback("non-numeric course_id"));
    };
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard course_id"));
    }
    Ok(gid.0)
}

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

/// `shared/_event_list` with `is_recent_feedback` for one course
/// (`User#recent_feedback(contexts: [course])` + `courses/_recent_feedback`,
/// `show_context: false`).
async fn recent_feedback_html(
    req: &Req,
    shell: &Shell,
    cid: i64,
    me: i64,
    now: NaiveDateTime,
) -> Result<String, Fallback> {
    let head = "<div class=\"events_list\n  recent_feedback\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Recent Feedback</h2>\n  </div>\n  <ul class=\"right-side-list events\">\n";
    let pool = req.ctx.app.db.default_pool();
    let rows = canvas_db::dashboard_rows::recent_feedback_rows(pool, me, &[cid], now - chrono::Duration::days(28), 20).await?;
    if rows.is_empty() {
        return Ok(format!("{head}    <li>\n      <small>\n          Nothing for now\n      </small>\n    </li>\n  </ul>\n</div>\n"));
    }
    let rqd = flag_enabled_on(req, shell, ContextRef::Account(shell.root.id), "restrict_quantitative_data").await?;
    for r in &rows {
        // media thumbnails, `strip_and_truncate`, `restrict_quantitative_data?` and A2 links stay in Rails
        if r.last_comment_media_id.is_some()
            || r.last_comment_text
                .as_deref()
                .is_some_and(|t| t.contains('<') || t.contains('&') || t.chars().count() > 120)
            || (rqd && Settings::parse(r.course_settings.as_deref()).truthy("restrict_quantitative_data"))
            || Settings::parse(r.assignment_settings.as_deref()).truthy("a2_enabled")
        {
            return Err(Fallback("courses#show recent feedback items"));
        }
    }
    let mut out = head.to_string();
    let mut display_count = 3usize;
    if rows.len() == display_count + 1 {
        display_count += 1;
    }
    for (idx, r) in rows.iter().enumerate() {
        let hidden = if idx >= display_count { "display: none;" } else { "" };
        let is_sub = r.assignment_type.as_deref() == Some("SubAssignment");
        let link_aid = if is_sub { r.parent_assignment_id.unwrap_or(r.assignment_id) } else { r.assignment_id };
        let base_title = r.assignment_title.as_deref().unwrap_or("");
        let title = match (is_sub, r.sub_assignment_tag.as_deref()) {
            (true, Some("reply_to_topic")) => format!("{base_title} Reply to Topic"),
            (true, Some("reply_to_entry")) => format!("{base_title} Required Replies ({})", r.required_replies.unwrap_or(1)),
            _ => base_title.to_string(),
        };
        let icon_class = if r.workflow_state != "unsubmitted" {
            "icon-check"
        } else {
            match r.submission_types.as_deref() {
                Some("online_quiz") => "icon-quiz",
                Some("discussion_topic") => "icon-discussion",
                Some("peer_review") => "icon-peer-review",
                _ => "icon-assignment",
            }
        };
        out.push_str(&format!(
            "    <li style=\"{hidden}\" class=\"event\">\n  <a\n    data-track-category=\"dashboard\"\n    data-track-label=\"recent feedback\"\n    class=\"recent_feedback_icon\" href=\"/courses/{}/assignments/{link_aid}/submissions/{me}\"\n  >\n    <i class=\"{icon_class}\"></i>\n    <div class=\"event-details\">\n      <b class=\"event-details__title recent_feedback_title\">\n        {}\n      </b>\n",
            r.course_id,
            html_escape(&title),
        ));
        if let Some(g) = crate::routes::dashboard::page_views::format_readable_grade(
            r.grade.as_deref(),
            &r.workflow_state,
            r.grading_type.as_deref(),
            r.points_possible,
        ) {
            out.push_str(&format!("          <p><strong>{}</strong></p>\n", html_escape(&g)));
        }
        if let Some(cmt) = &r.last_comment_text {
            out.push_str(&format!("        <p>\"{}\"</p>\n", html_escape(cmt)));
        }
        out.push_str("    </div>\n    <div class=\"clear\"></div>\n  </a>\n  <div class=\"clear\"></div>\n</li>\n");
    }
    if rows.len() > display_count {
        let more = rows.len() - display_count;
        let txt = if rows.len() >= 20 { format!("at least {more} more") } else { format!("{more} more") };
        out.push_str(&format!("    <li>\n      <a href=\"#\" class=\"more_link\">\n        {txt}\n        &hellip;</a>\n    </li>\n"));
    }
    out.push_str("  </ul>\n</div>\n");
    Ok(out)
}

fn iso8601(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

async fn flag_enabled_on(
    req: &Req,
    shell: &Shell,
    ctx_ref: ContextRef,
    name: &str,
) -> Result<bool, Fallback> {
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let target = FlagTarget::load(&fenv, ctx_ref)
        .await
        .map_err(|_| Fallback("feature flag target load"))?
        .ok_or(Fallback("feature flag target missing"))?;
    fenv.feature_enabled(&target, name)
        .await
        .map_err(|_| Fallback("feature flag lookup"))
}

// ============================================================================
// GET /courses/:id (`courses#show` HTML — 538 reqs)
// ============================================================================

async fn course_show_page(
    req: Req,
    raw_id: String,
    cookie_header: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    if raw_id.contains('.') {
        return Err(Fallback("courses#show format suffix"));
    }
    let cid = parse_course_id(&raw_id)?;
    let has_reg_success = req.params.get("registration_success").is_some();
    // `embed` only changes the K-5 dashboard (`in_mobile_webview?` has no
    // callers); `invitation` and `verification` are read in `check_invitation`
    if req.params.get("view").is_some_and(|v| v != "feed") {
        return Err(Fallback("courses#show non-feed view param"));
    }

    let for_reload = req.params.get("for_reload").is_some();
    let shell = Shell::load_k5_observed_nicknames_embed(&req, Some(cid), cookie_header.as_deref()).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = cdb::course_by_id(pool, cid).await? else {
        if shell.k5_user {
            return Err(Fallback("k5 user"));
        }
        return Err(Fallback("course not found"));
    };
    if !course.horizon_course {
        let acct_chain = pedb::account_chain_settings(pool, course.account_id).await?;
        if account_inherited_bool(&acct_chain, "enable_as_k5_account", false) {
            // the K-5 dashboard hides its headers under `embed`
            if req.params.get("embed").is_some() {
                return Err(Fallback("courses#show k5 embed"));
            }
            if for_reload {
                return Err(Fallback("courses#show k5 for_reload notice"));
            }
            if course.homeroom_course {
                return crate::routes::k5_subject::course_show_k5_homeroom(
                    req, shell, cid, course,
                )
                .await;
            }
            return crate::routes::k5_subject::course_show_k5_subject(
                req,
                shell,
                cid,
                course,
                cookie_header,
            )
            .await;
        }
    }
    if shell.facts.observation_links.iter().any(|&(o, _)| o == shell.me()) {
        return Err(Fallback("observer links"));
    }
    if shell.k5_user {
        return Err(Fallback("k5 user"));
    }
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    if unported::account_notifications(pool).await? {
        return Err(Fallback("courses#show global announcements"));
    }
    if course.workflow_state == "created" {
        return Err(Fallback("courses#show claim created course"));
    }
    if course.horizon_course || course.homeroom_course {
        return Err(Fallback("horizon or homeroom course"));
    }
    if flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course.account_id),
        "canvas_for_elementary",
    )
    .await?
    {
        return Err(Fallback("courses#show k5 subject course"));
    }
    if course.license.as_deref().is_some_and(|l| !l.is_empty() && l != "private") {
        return Err(Fallback("courses#show public license banner"));
    }
    if course.self_enrollment.unwrap_or(false) {
        return Err(Fallback("courses#show self enrollment option"));
    }

    let invite = check_invitation(&req, &course, cookie_header.as_deref()).await?;
    if invite.is_some() && for_reload {
        return Err(Fallback("courses#show invitation with for_reload"));
    }

    let ctx = CourseShell::load(&req, &shell, cid, SHOW_RIGHTS).await?;
    let can_read = ctx.can("read");
    let can_read_as_admin = ctx.can("read_as_admin");
    if !can_read && can_read_as_admin {
        return Ok(crate::redirect::found(&format!("/courses/{cid}/settings")));
    }
    if !can_read {
        // `render :description` for an indexed course; `?invitation=` sets
        // `@unauthorized_message`
        if (course.indexed.unwrap_or(false) && course.workflow_state == "available") || req.params.get("invitation").is_some() {
            return Err(Fallback("courses#show not authorized"));
        }
        if invite.is_some() {
            return Err(Fallback("courses#show not authorized after an invitation"));
        }
        // `flash[:notice] = nil`, then `authorized_action(@context, @current_user, :read)`
        let public = course.is_public.unwrap_or(false).then(|| course.name.clone().unwrap_or_default());
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            Box::new(move |mut p| {
                p.flash_cleared.push("notice");
                ctx.page(p)
            }),
            public.as_deref(),
            None,
            false,
        )
        .await;
    }

    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    // Determine `@course_home_view`
    let default_view = course
        .default_view
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("modules");
    let front_page_title = cdb::course_wiki_front_page_title(pool, cid).await?;
    let mut home_view = if req.params.get("view") == Some("feed") {
        "feed"
    } else {
        default_view
    };
    if home_view == "wiki" && front_page_title.is_none() {
        home_view = "modules";
    }

    let (is_modules_v2, is_modules_classic, is_wiki_home, is_syllabus_home, is_assignments_home) =
        if home_view == "modules" {
            let use_rewrite = if can_read_as_admin {
                flag_enabled_on(
                    &req,
                    &shell,
                    ContextRef::Account(course.root_account_id),
                    "modules_page_rewrite",
                )
                .await?
            } else {
                flag_enabled_on(
                    &req,
                    &shell,
                    ContextRef::Course(cid),
                    "modules_page_rewrite_student_view",
                )
                .await?
            };
            if use_rewrite {
                (true, false, false, false, false)
            } else {
                (false, true, false, false, false)
            }
        } else if home_view == "wiki" {
            (false, false, true, false, false)
        } else if home_view == "syllabus" {
            (false, false, false, true, false)
        } else if home_view == "assignments" {
            (false, false, false, false, true)
        } else if home_view == "feed" {
            (false, false, false, false, false)
        } else {
            return Err(Fallback("courses#show non-feed home view"));
        };
    let is_modules_home = is_modules_v2 || is_modules_classic;
    let is_non_feed = is_modules_home || is_wiki_home || is_syllabus_home || is_assignments_home;

    if flag_enabled_on(
        &req,
        &shell,
        ContextRef::Account(course.account_id),
        "intelligent_insights_modernisation",
    )
    .await?
    {
        return Err(Fallback("courses#show intelligent_insights_modernisation"));
    }
    if !is_non_feed && cdb::course_has_web_conferences(pool, cid).await? {
        return Err(Fallback("courses#show web conferences"));
    }
    let acct_chain_top = pedb::account_chain_settings(pool, course.account_id).await?;
    let allow_diff_tags_top =
        account_inherited_bool(&acct_chain_top, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags_top = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");
    let display_tag_converter = !allow_diff_tags_top
        && can_manage_tags_top
        && cdb::course_has_tag_overrides(pool, cid).await?;
    let active_tag_conversion_job = if display_tag_converter {
        cdb::has_active_course_progress(pool, cid, "convert_tag_overrides_to_adhoc_overrides")
            .await?
    } else {
        false
    };

    let enrollment = cdb::first_course_enrollment_for_user(pool, cid, me).await?;
    let is_observer_enrolled = enrollment
        .as_ref()
        .is_some_and(|e| e.r#type == "ObserverEnrollment");
    let is_student = cdb::user_is_student_in_course(pool, cid, me).await?;
    // `@context.user_is_student?(@current_user)` (course ENV, Recent Feedback,
    // web export) and `participate_as_student` (`@is_student` on the modules
    // home, `IS_STUDENT`); both are false for an invited or concluded student
    let user_is_student = course.workflow_state == "available" && cdb::course_user_is_active_student(pool, cid, me).await?;
    let is_instructor = cdb::course_user_is_instructor(pool, cid, me).await? || can_read_as_admin;
    let observed_rows = if is_observer_enrolled {
        let has_obs_cookie = cookie_header
            .as_deref()
            .is_some_and(|c| c.contains(&format!("k5_observed_user_for_{me}=")));
        if has_obs_cookie || is_student || is_instructor || avatars_service_enabled(shell.root.allowed_services.as_deref()) {
            return Err(Fallback("courses#show observer enrollment"));
        }
        let rows = cdb::course_observed_users_for_observer(pool, cid, me).await?;
        if rows.len() != 1 {
            return Err(Fallback("courses#show observer enrollment"));
        }
        rows
    } else {
        vec![]
    };
    let is_published = course.workflow_state == "available";
    let enrollment_is_student = enrollment
        .as_ref()
        .is_some_and(|e| matches!(e.r#type.as_str(), "StudentEnrollment" | "StudentViewEnrollment"));

    let facts = cdb::course_home_facts(pool, cid, course.account_id, me, now).await?;
    if facts.has_pending_enrollment && !invite.as_ref().is_some_and(|i| i.banner.is_some()) {
        return Err(Fallback("courses#show pending enrollment invitation"));
    }
    // the feed's stream items render below (`shared/_recent_activity`)
    let feed_has_items = !is_non_feed && facts.has_stream_items;
    if feed_has_items && (facts.has_course_groups_any || course.workflow_state == "completed") {
        // `@contexts += groups`, or a concluded course the stream skips
        return Err(Fallback("courses#show stream items with groups or concluded"));
    }
    if facts.has_sub_nav_tools {
        return Err(Fallback("courses#show course_home_sub_navigation tools"));
    }
    // `courses/_to_do_list` (`show_legacy_todo_list`) and Coming Up for a
    // non-student, through the dashboard's renderer with `contexts: [@context]`
    let shows_coming_up = !enrollment_is_student && !is_syllabus_home && !is_assignments_home;
    let todo_coming_up = if !enrollment_is_student
        && (facts.has_todo_items || (facts.has_upcoming_events && !is_syllabus_home && !is_assignments_home))
    {
        if is_assignments_home && !ctx.can("participate_as_student") && facts.has_upcoming_events {
            return Err(Fallback("courses#show upcoming assignments list"));
        }
        // the shared needs-grading count limits a section-limited grader to its
        // sections; Rails' to-do list counts every section
        if facts.has_todo_items && cdb::course_user_section_limited(pool, cid, me).await? {
            return Err(Fallback("courses#show section-limited grader to do"));
        }
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: crate::api::Params::from_query(""),
            enc: crate::api::Encoding::default(),
            origin: req.base_url(),
        };
        let cids: Vec<i64> = canvas_db::dashboard_rows::participating_course_ids(pool, me)
            .await?
            .into_iter()
            .filter(|&c| c == cid)
            .collect();
        Some(
            crate::routes::dashboard::page_views::teacher_todo_and_coming_up(
                &call,
                me,
                shell.root.id,
                &cids,
                now,
                now + chrono::Duration::days(7),
                crate::routes::dashboard::page_views::TodoScope::Course(cid),
            )
            .await?,
        )
    } else {
        None
    };

    let course_name = course.name.clone().unwrap_or_default();
    let course_code = course.course_code.clone().unwrap_or_else(|| course_name.clone());
    let nickname = cdb::course_nickname_for_user(pool, me, cid).await?;
    let display_name = nickname.as_deref().unwrap_or(&course_name);
    let display_short = nickname.as_deref().unwrap_or(&course_code);

    let email = cdb::user_primary_email(pool, me).await?;
    let user_groups = cdb::course_user_groups(pool, cid, me).await?;
    let stream_html = if feed_has_items {
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: crate::api::Params::from_query(""),
            enc: crate::api::Encoding::default(),
            origin: req.base_url(),
        };
        let heading = format!("Recent Activity in {}", html_escape(display_short));
        let (html, count) = crate::routes::dashboard::page_views::recent_activity_html(
            &call,
            me,
            me,
            None,
            Some(("Course", cid)),
            &heading,
        )
        .await?;
        (count > 0).then_some(html)
    } else {
        None
    };
    let notifications_enabled = if enrollment.is_some() {
        cdb::course_notifications_enabled_for_user(pool, cid, me).await?
    } else {
        true
    };

    // Build ENV
    let mut env = Map::new();
    let user_created = shell.user.created_at;
    let user_sortable = cdb::user_sortable_name(pool, me)
        .await?
        .unwrap_or_else(|| shell.user.name.clone().unwrap_or_default());
    let observed_list = if is_observer_enrolled {
        let list: Vec<Value> = observed_rows
            .iter()
            .map(|(uid, name, short_name, sortable_name, created_at)| {
                let n = name.as_deref().unwrap_or("");
                json!({
                    "id": uid.to_string(),
                    "name": n,
                    "created_at": iso8601(*created_at),
                    "sortable_name": sortable_name.as_deref().unwrap_or(n),
                    "short_name": short_name.as_deref().unwrap_or(n),
                })
            })
            .collect();
        Value::Array(list)
    } else if cdb::course_user_has_own_current_enrollment(pool, cid, me).await? {
        json!([{
            "id": me.to_string(),
            "name": shell.user.name.as_deref().unwrap_or(""),
            "created_at": iso8601(user_created),
            "sortable_name": user_sortable,
            "short_name": shell.user.short_name(),
        }])
    } else {
        json!([])
    };
    let can_add_observee = shell.root_settings.get("self_registration").is_some_and(|v| {
        matches!(v.as_str(), Some("all" | "observer"))
    });
    env.insert(
        "OBSERVER_OPTIONS".into(),
        json!({
            "OBSERVED_USERS_LIST": observed_list,
            "CAN_ADD_OBSERVEE": can_add_observee,
        }),
    );
    let incomplete_reg = if has_reg_success {
        let pre = req
            .ctx
            .login
            .as_ref()
            .is_some_and(|l| l.user.workflow_state == "pre_registered");
        json!(pre)
    } else {
        Value::Null
    };
    env.insert("INCOMPLETE_REGISTRATION".into(), incomplete_reg);
    env.insert("USER_EMAIL".into(), json!(email));
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let base_url = req.base_url();
    env.insert(
        "COURSE".into(),
        json!({
            "id": cid.to_string(),
            "long_name": format!("{course_name} - {course_code}"),
            "pages_url": format!("{base_url}/courses/{cid}/pages"),
            "is_student": user_is_student,
            "is_instructor": is_instructor,
            "is_published": is_published,
            "front_page_title": front_page_title,
            "default_view": default_view,
        }),
    );

    let show_announcements = course.show_announcements_on_home_page.unwrap_or(false)
        && ctx.can("read_announcements");
    if show_announcements {
        env.insert("SHOW_ANNOUNCEMENTS".into(), json!(true));
        env.insert(
            "ANNOUNCEMENT_LIMIT".into(),
            json!(course.home_page_announcement_limit.unwrap_or(5)),
        );
    }
    if active_tag_conversion_job {
        env.insert("ACTIVE_TAG_CONVERSION_JOB".into(), json!(true));
    }

    // Populate `set_js_rights [:wiki, :page]` + `set_js_wiki_data(course_home: true)` when `home_view == "wiki"`
    if is_wiki_home {
        let Some(wid) = course.wiki_id else {
            return Err(Fallback("courses#show wiki missing wiki_id"));
        };
        let Some(wiki) = pgdb::find_wiki(pool, wid).await? else {
            return Err(Fallback("courses#show wiki row missing"));
        };
        let Some(fp_url) = wiki.get_front_page_url() else {
            return Err(Fallback("courses#show wiki front_page_url missing"));
        };
        let perm_links = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(shell.site_admin),
            "permanent_page_links",
        )
        .await?;
        // `Wiki#front_page` -> `find_page`, which reads `wiki_page_lookups` under permanent_page_links
        let Some(pg) = crate::routes::pages::find_wiki_page(pool, wid, fp_url, perm_links).await? else {
            return Err(Fallback("courses#show wiki front_page row missing"));
        };
        if pg.workflow_state == "deleted" {
            return Err(Fallback("courses#show wiki front_page deleted"));
        }
        if pgdb::course_has_master_course(pool, cid).await? {
            return Err(Fallback("courses#show wiki master course"));
        }
        let block_ed = flag_enabled_on(&req, &shell, ContextRef::Course(cid), "block_editor").await?;
        let block_content_ed =
            flag_enabled_on(&req, &shell, ContextRef::Course(cid), "block_content_editor").await?;
        if block_ed || block_content_ed {
            return Err(Fallback("courses#show wiki block editor"));
        }
        // `api_user_content(wiki_page.body, ...)` through the pages port
        let has_brand_overrides = canvas_db::pages_store::account_has_brand_config(pool, course.root_account_id).await?;
        let page_body = crate::routes::pages::json::resolve_page_body(
            &crate::user_content::Req { ctx: &req.ctx, origin: &base_url, no_verifiers: false },
            "Course",
            cid,
            pg.id,
            Some(me),
            has_brand_overrides,
            pg.body.as_deref(),
        )
        .await?;

        let wscope = WikiScope {
            users: vec![UserId(me)],
            accounts: vec![
                AccountId(shell.site_admin),
                AccountId(shell.root.id),
                AccountId(course.account_id),
                AccountId(course.root_account_id),
            ],
            courses: vec![CourseId(cid)],
            wikis: vec![wid],
            wiki_pages: vec![pg.id],
            ..Default::default()
        };
        let wfacts = load_wiki(pool, &wscope).await?;
        let need = Need {
            course: Some(cid),
            users: pg.user_id.into_iter().collect(),
            ..Need::default()
        };
        let srows = Rows::load(pool, &need, shell.root.id).await?;
        let cdn_origin = req.cdn_host.as_deref().map(|h| format!("{}://{h}", req.scheme));

        let (wiki_rights, page_rights, page_json_res): (
            Vec<(&'static str, bool)>,
            Vec<(&'static str, bool)>,
            Result<Value, Fallback>,
        ) = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |fl| {
                let p = Policy::new(&wfacts, fl, now);
                let w = p.wiki(wid);
                let wr: Vec<(&'static str, bool)> = WIKI_POLICY_RIGHTS
                    .iter()
                    .map(|&r| (r, p.grants(w, Some(UserId(me)), r)))
                    .collect();
                let wp = p.wiki_page(pg.id);
                let pr: Vec<(&'static str, bool)> = PAGE_POLICY_RIGHTS
                    .iter()
                    .map(|&r| (r, p.grants(wp, Some(UserId(me)), r)))
                    .collect();
                let is_locked = p.wiki_page_locked_for(wp, Some(UserId(me)), true);
                if is_locked {
                    return (wr, pr, Err(Fallback("courses#show wiki locked front page")));
                }
                let eff_url = pg.url.as_deref().unwrap_or("");
                let mut h = Map::new();
                h.insert("url".into(), Value::String(eff_url.to_string()));
                h.insert("title".into(), json!(pg.title));
                h.insert("created_at".into(), Value::String(iso8601(pg.created_at)));
                h.insert(
                    "editing_roles".into(),
                    Value::String(
                        pg.editing_roles
                            .as_deref()
                            .unwrap_or("teachers")
                            .to_string(),
                    ),
                );
                h.insert("page_id".into(), json!(pg.id));
                if let Some(uid) = pg.user_id {
                    if srows.users.contains_key(&uid) {
                        let view = View {
                            p: &p,
                            rows: &srows,
                            viewer: Some(me),
                            domain_root: shell.root.id,
                            origin: &base_url,
                        };
                        match view.user_display_json(uid, Some(cid), &[]) {
                            Ok(mut ud) => {
                                if let Some(ref cdn) = cdn_origin {
                                    let default_local =
                                        format!("{base_url}/images/messages/avatar-50.png");
                                    if ud.get("avatar_image_url").and_then(Value::as_str)
                                        == Some(default_local.as_str())
                                    {
                                        ud.insert(
                                            "avatar_image_url".into(),
                                            Value::String(format!(
                                                "{cdn}/images/messages/avatar-50.png"
                                            )),
                                        );
                                    }
                                }
                                h.insert("last_edited_by".into(), Value::Object(ud));
                            }
                            Err(Unported(why)) => return (wr, pr, Err(Fallback(why))),
                        }
                    }
                }
                let published = pg.workflow_state == "active";
                h.insert("published".into(), json!(published));
                h.insert("hide_from_students".into(), json!(!published));
                h.insert("front_page".into(), json!(true));
                h.insert(
                    "html_url".into(),
                    Value::String(format!("{base_url}/courses/{cid}/pages/{eff_url}")),
                );
                h.insert("todo_date".into(), pg.todo_date.map(iso8601).map_or(Value::Null, Value::String));
                h.insert("publish_at".into(), pg.publish_at.map(iso8601).map_or(Value::Null, Value::String));
                h.insert("updated_at".into(), pg.revised_at.map(iso8601).map_or(Value::Null, Value::String));
                h.insert("locked_for_user".into(), json!(false));
                h.insert("body".into(), json!(page_body));
                (wr, pr, Ok(Value::Object(h)))
            })
            .await?;
        let page_json = page_json_res?;
        let latest_revision = pedb::wiki_page_max_version(pool, pg.id).await?;

        insert_js_rights(&mut env, "WIKI_RIGHTS", &wiki_rights);
        insert_js_rights(&mut env, "PAGE_RIGHTS", &page_rights);
        insert_js_wiki_data(
            &mut env,
            &WikiDataInputs {
                course_id: cid,
                course_name: &course_name,
                default_wiki_editing_roles: course.default_wiki_editing_roles.as_deref(),
                can_read_course: true,
                course_home: true,
                page: Some(WikiPageData {
                    page_json,
                    effective_url: pg.url.as_deref().unwrap_or(""),
                    latest_revision,
                }),
            },
        );
    }

    // Populate `load_modules` + Modules V2 or Classic Empty Modules ENV when `home_view == "modules"`
    let mut classic_modules_html: Option<String> = None;
    let mut classic_instui_header = false;
    let mut classic_can_add_or_edit = false;
    let mut classic_kb_nav: Option<String> = None;
    // Non-empty classic modules: render `load_modules` + `_content_next`
    // with the modules index renderer (`course_home: true`).
    let mut delegated = false;
    if is_modules_classic
        && !mdb::course_modules(pool, cid, can_read_as_admin).await?.is_empty()
    {
        let m: crate::routes::modules::progression::CourseHomeModules =
            crate::routes::modules::progression::course_home_classic(&req, &shell, cid).await?;
        env.extend(m.env);
        classic_modules_html = Some(m.content);
        classic_instui_header = m.instui_header;
        classic_can_add_or_edit = m.can_add_or_edit;
        classic_kb_nav = m.keyboard_navigation;
        delegated = true;
    }
    if is_modules_home && !delegated {
        let course_env = pedb::course_env(pool, cid)
            .await?
            .ok_or(Fallback("courses#show modules course_env"))?;
        let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
        let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
        if astore::course_has_grading_periods(pool, cid, Some(course.enrollment_term_id)).await? {
            return Err(Fallback("courses#show modules grading_periods"));
        }
        let allow_web_export = account_inherited_bool(&account_chain, "enable_offline_web_export", false)
            && course_inherited_bool(
                course.settings.as_deref(),
                &account_chain,
                "enable_offline_web_export",
                false,
            )
            && (user_is_student || can_read_as_admin);
        if allow_web_export {
            return Err(Fallback("courses#show modules web_zip_export"));
        }
        for &placement in MODULE_MENU_PLACEMENTS {
            if !pedb::active_tools_with_placement(pool, "Course", cid, &account_ids, placement)
                .await?
                .is_empty()
            {
                return Err(Fallback("courses#show modules menu_tools"));
            }
        }
        let rqd = account_inherited_bool(&account_chain, "restrict_quantitative_data", false)
            || course_inherited_bool(
                course.settings.as_deref(),
                &account_chain,
                "restrict_quantitative_data",
                false,
            );
        if rqd {
            return Err(Fallback("courses#show modules restrict_quantitative_data"));
        }
        // Selective release only changes `module_items_visible_to(user).count`,
        // which this page reads against the pagination threshold below
        let selective_release =
            !can_read_as_admin && mdb::course_has_selective_release_overrides(pool, cid).await?;
        let modules = mdb::course_modules(pool, cid, can_read_as_admin).await?;
        let mod_ids: Vec<i64> = modules.iter().map(|m| m.id).collect();
        // Match context_modules#index V2 student test-mode 500ms collapse debounce guard
        if is_modules_v2 && !can_read_as_admin && req.ctx.app.test_mode && !mod_ids.is_empty() {
            let existing_progs = mdb::progressions_for_user(pool, me, &mod_ids).await?;
            if !existing_progs.is_empty() {
                return Err(Fallback("courses#show modules V2 student reload 500ms debounce"));
            }
        }
        let mod_id_set: HashSet<i64> = mod_ids.iter().copied().collect();
        let all_tags = mdb::course_context_module_tags(pool, cid, true).await?;
        let visible_tags: Vec<_> = all_tags
            .iter()
            .filter(|t| {
                t.context_module_id.is_some_and(|mid| mod_id_set.contains(&mid))
                    && (can_read_as_admin || t.workflow_state == "active")
            })
            .collect();
        let can_add = ctx.can("manage_course_content_add");
        let can_edit = ctx.can("manage_course_content_edit");
        let can_delete = ctx.can("manage_course_content_delete");
        let can_view = can_add || can_edit || can_delete;
        let can_view_grades = ctx.can("view_all_grades");
        if can_view
            && all_tags
                .iter()
                .any(|t| t.content_type.as_deref() == Some("Attachment"))
        {
            return Err(Fallback("courses#show modules attachment details"));
        }
        let module_file_details = if can_view { json!({}) } else { Value::Null };

        let assign_to_tags =
            account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
        let can_manage_tags = (ctx.can("manage_tags_add")
            || ctx.can("manage_tags_manage")
            || ctx.can("manage_tags_delete"))
            && assign_to_tags;
        let peer_review_alloc = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Course(cid),
            "peer_review_allocation_and_grading",
        )
        .await?;
        let quizzes_next = flag_enabled_on(&req, &shell, ContextRef::Course(cid), "quizzes_next").await?;
        let new_quizzes_enabled = quizzes_next
            && cdb::course_has_quiz_lti_tool(pool, cid, &account_ids).await?;
        let new_quizzes_by_default = new_quizzes_enabled
            && flag_enabled_on(&req, &shell, ContextRef::Course(cid), "new_quizzes_by_default").await?;
        let new_sis_integrations = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(course.root_account_id),
            "new_sis_integrations",
        )
        .await?;
        let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
        let sis_due_date_flag =
            account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
        let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;
        let sis_default_grade_export =
            account_inherited_bool(&account_chain, "sis_default_grade_export", false);
        let default_post_to_sis = sis_default_grade_export && !due_date_required;
        let post_to_sis = sis_syncing && new_sis_integrations;
        let publish_final_grade = aedb::find_plugin_setting(pool, "grade_export")
            .await
            .map_err(|_| Fallback("grade_export plugin lookup"))?
            .is_some_and(|r| !r.disabled.unwrap_or(false));
        let discussion_checkpoints = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(course.account_id),
            "discussion_checkpoints",
        )
        .await?;
        let usage_rights_required = course_inherited_bool(
            course.settings.as_deref(),
            &account_chain,
            "usage_rights_required",
            false,
        );
        let bp = pedb::course_blueprint_status(pool, cid).await?;
        let is_master_course = matches!(bp, pedb::BlueprintStatus::Master);
        let is_child_course = matches!(bp, pedb::BlueprintStatus::Child);
        let hide_blueprint_lock_for_children = !ctx.can("participate_as_student")
            && is_child_course
            && flag_enabled_on(
                &req,
                &shell,
                ContextRef::Account(course.account_id),
                "modules_page_hide_blueprint_lock_icon_for_children",
            )
            .await?;
        let feature_student_mod_sel = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(course.account_id),
            "modules_student_module_selection",
        )
        .await?;
        let feature_teacher_mod_sel = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(course.account_id),
            "modules_teacher_module_selection",
        )
        .await?;
        let seamless_ext_url = flag_enabled_on(
            &req,
            &shell,
            ContextRef::Account(shell.site_admin),
            "module_external_url_seamless_redirect",
        )
        .await?;
        let module_perf_threshold: i64 = canvas_db::settings::get(pool, "module_perf_threshold")
            .await?
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(100);
        let module_perf_page_size: i64 = canvas_db::settings::get(pool, "module_perf_page_size")
            .await?
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(10);
        let tags_count = visible_tags.len() as i64;
        if selective_release && tags_count > module_perf_threshold {
            return Err(Fallback("courses#show modules selective release paginated"));
        }
        let modules_are_paginated = tags_count > module_perf_threshold;
        let page_size = if modules_are_paginated {
            module_perf_page_size
        } else {
            module_perf_threshold
        };

        env.insert("course_id".into(), json!(cid));
        env.insert("CONTEXT_IS_AVAILABLE".into(), json!(is_published));
        env.insert("CONTEXT_URL_ROOT".into(), json!(format!("/courses/{cid}")));
        env.insert(
            "FILES_CONTEXTS".into(),
            json!([{ "asset_string": format!("course_{cid}") }]),
        );
        env.insert("MODULE_FILE_DETAILS".into(), module_file_details);
        env.insert(
            "MODULE_FILE_PERMISSIONS".into(),
            json!({
                "usage_rights_required": usage_rights_required,
                "manage_files_edit": ctx.can("manage_files_edit"),
            }),
        );
        env.insert(
            "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
            json!(assign_to_tags),
        );
        env.insert(
            "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
            json!(can_manage_tags),
        );
        env.insert(
            "PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(),
            json!(peer_review_alloc),
        );
        env.insert(
            "MODULE_TOOLS".into(),
            json!({
                "module_index_menu": [],
                "module_group_menu": [],
                "module_menu": [],
                "module_index_menu_modal": [],
                "module_menu_modal": [],
            }),
        );
        env.insert("DEFAULT_POST_TO_SIS".into(), json!(default_post_to_sis));
        env.insert("PUBLISH_FINAL_GRADE".into(), json!(publish_final_grade));
        env.insert("restrict_quantitative_data".into(), json!(false));
        env.insert("NEW_QUIZZES_ENABLED".into(), json!(new_quizzes_enabled));
        env.insert("NEW_QUIZZES_BY_DEFAULT".into(), json!(new_quizzes_by_default));
        if is_master_course || is_child_course {
            env.insert(
                "MASTER_COURSE_SETTINGS".into(),
                json!({
                    "IS_MASTER_COURSE": is_master_course,
                    "IS_CHILD_COURSE": is_child_course,
                    "MASTER_COURSE_DATA_URL": format!(
                        "/courses/{cid}/modules/items/master_course_info"
                    ),
                }),
            );
        }
        if hide_blueprint_lock_for_children {
            env.insert("HIDE_BLUEPRINT_LOCK_ICON_FOR_CHILDREN".into(), json!(true));
        }
        let mut mod_features = Map::new();
        if can_edit && (feature_student_mod_sel || feature_teacher_mod_sel) {
            if feature_student_mod_sel {
                mod_features.insert("STUDENT_MODULE_SELECTION".into(), json!(true));
            }
            if feature_teacher_mod_sel {
                mod_features.insert("TEACHER_MODULE_SELECTION".into(), json!(true));
            }
        }
        if seamless_ext_url {
            mod_features.insert("SEAMLESS_EXTERNAL_URL_REDIRECT".into(), json!(true));
        }
        if is_modules_v2 {
            mod_features.insert("PAGE_SIZE".into(), json!(page_size));
            mod_features.insert("MODULES_ARE_PAGINATED".into(), json!(modules_are_paginated));
        }
        env.insert("MODULE_FEATURES".into(), Value::Object(mod_features));

        let cs = Settings::parse(course.settings.as_deref());
        let default_due_time = cs
            .word("default_due_time")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                account_chain.iter().find_map(|a| {
                    Settings::parse(a.settings.as_deref())
                        .word("default_due_time")
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
            });
        if let Some(ddt) = default_due_time {
            env.insert("DEFAULT_DUE_TIME".into(), json!(ddt));
        }

        let sections = pedb::active_course_sections(pool, cid).await?;
        env.insert("HAS_GRADING_PERIODS".into(), json!(false));
        env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
        env.insert("POST_TO_SIS".into(), json!(post_to_sis));
        env.insert("SECTION_LIST".into(), section_list_json(&sections, false));
        env.insert(
            "DUE_DATE_REQUIRED_FOR_ACCOUNT".into(),
            json!(due_date_required),
        );
        env.insert(
            "DISCUSSION_CHECKPOINTS_ENABLED".into(),
            json!(discussion_checkpoints),
        );

        let can_read_or_manage_assignments = ctx.can("read")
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
                include_active_rules: true,
                can_read_or_manage_assignments,
            },
        )
        .await?;

        let large_roster_default =
            account_inherited_bool(&account_chain, "large_course_rosters", false);
        let large_roster = course_inherited_bool(
            course.settings.as_deref(),
            &account_chain,
            "large_roster",
            large_roster_default,
        );
        let allows_speed_grader = !large_roster;
        let can_manage_speed_grader =
            allows_speed_grader && (ctx.can("manage_grades") || can_view_grades);
        if is_modules_v2 {
            env.insert(
                "CONTEXT_MODULES_HEADER_PROPS".into(),
                json!({
                    "title": "Modules",
                    "viewProgress": {
                        "label": "View Progress",
                        "url": format!("/courses/{cid}/modules/progressions"),
                        "visible": can_view_grades,
                    },
                    "publishMenu": {
                        "courseId": cid,
                        "runningProgressId": Value::Null,
                        "disabled": modules.is_empty(),
                        "visible": can_edit,
                    },
                    "addModule": {
                        "label": "Add Module",
                        "visible": can_add,
                    },
                    "moreMenu": {
                        "label": "Modules Settings",
                        "menuTools": {
                            "items": [],
                            "visible": false,
                        },
                        "exportCourseContent": {
                            "label": "Export Course Content",
                            "url": format!("/courses/{cid}/start_offline_web_export"),
                            "visible": serde_json::Value::Null,
                        },
                    },
                    "lastExport": {
                        "label": "Last Export: ",
                        "url": format!("/courses/{cid}/offline_web_exports"),
                        "date": Value::Null,
                        "visible": false,
                    },
                }),
            );
            env.insert(
                "MODULES_PERMISSIONS".into(),
                json!({
                    "canAdd": can_add,
                    "canEdit": can_edit,
                    "canDelete": can_delete,
                    "canView": can_view,
                    "canViewUnpublished": can_read_as_admin,
                    "canDirectShare": ctx.can("direct_share"),
                    "readAsAdmin": can_read_as_admin,
                    "canManageSpeedGrader": can_manage_speed_grader,
                }),
            );
            let observed_student_val = if is_observer_enrolled {
                if let Some((ouid, oname, _, _, _)) = observed_rows.first() {
                    let active_obs = cdb::observed_enrollments_in_course(pool, cid, &[*ouid]).await?;
                    if !active_obs.is_empty() {
                        json!({
                            "id": ouid.to_string(),
                            "name": oname.as_deref().unwrap_or(""),
                        })
                    } else {
                        Value::Null
                    }
                } else {
                    Value::Null
                }
            } else {
                Value::Null
            };
            env.insert(
                "MODULES_OBSERVER_INFO".into(),
                json!({
                    "isObserver": is_observer_enrolled,
                    "observedStudent": observed_student_val,
                    "courseName": course_name,
                }),
            );
        } else {
            if cdb::course_active_module_batch_progress_id(pool, cid)
                .await?
                .is_some()
            {
                return Err(Fallback("courses#show modules batch progress"));
            }
            let modules_perf_flag = flag_enabled_on(
                &req,
                &shell,
                ContextRef::Account(course.account_id),
                "modules_perf",
            )
            .await?;
            let modules_perf_active = modules_perf_flag && (0 > module_perf_threshold);
            env.insert(
                "CONTEXT_MODULE_ASSIGNMENT_INFO_URL".into(),
                json!(format!("/courses/{cid}/modules/items/assignment_info")),
            );
            env.insert(
                "CONTEXT_MODULE_ESTIMATED_DURATION_INFO_URL".into(),
                json!(format!("/courses/{cid}/modules/items/estimated_duration_info")),
            );
            env.insert("COLLAPSED_MODULES".into(), json!([]));
            env.insert("IS_STUDENT".into(), json!(ctx.can("participate_as_student")));
            env.insert("COURSE_ID".into(), json!(cid));
            env.insert("PUBLISH_MENU_PROGRESS_ID".into(), Value::Null);
            env.insert("NO_MODULE_PROGRESSIONS".into(), json!(large_roster));
            env.insert("FEATURE_MODULES_PERF".into(), json!(modules_perf_active));
            env.insert("EXPANDED_MODULES".into(), json!([]));

            let instui_header = shell.flag(Owner::SiteAdmin, "instui_header");
            let additional_speedgrader_links = flag_enabled_on(
                &req,
                &shell,
                ContextRef::Account(shell.site_admin),
                "additional_speedgrader_links",
            )
            .await?;
            let prefers_no_kb = flag_enabled_on(
                &req,
                &shell,
                ContextRef::User(me),
                "disable_keyboard_shortcuts",
            )
            .await?;
            classic_instui_header = instui_header;
            classic_can_add_or_edit = can_add || can_edit;
            if !prefers_no_kb {
                classic_kb_nav = Some(MODULES_KEYBOARD_NAV_HTML.to_string());
            }

            let (wiki_pages, folders, quizzes, asg_groups, asgs, discussions, default_new_tab) =
                if classic_can_add_or_edit {
                    let wp = cdb::course_dialog_wiki_pages(pool, cid).await?;
                    let fl = cdb::course_dialog_folders(pool, cid).await?;
                    let qz = cdb::course_dialog_quizzes(pool, cid).await?;
                    let ag = cdb::course_dialog_assignment_groups(pool, cid).await?;
                    let asg = cdb::course_dialog_assignments(pool, cid).await?;
                    let dt = cdb::course_dialog_discussions(pool, cid).await?;
                    let dnt = cdb::user_pref_bool(pool, me, "module_links_default_new_tab").await?;
                    (wp, fl, qz, ag, asg, dt, dnt)
                } else {
                    (vec![], vec![], vec![], vec![], vec![], vec![], false)
                };
            let abs_ctx_url = format!("/courses/{cid}");
            let csrf_token = if req.ctx.csrf.protect {
                let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
                getrandom::fill(&mut pad).expect("OS randomness");
                Some(canvas_core::csrf::mask(&req.ctx.csrf.token, pad))
            } else {
                None
            };
            let img_url = |name: &str| -> String {
                page::assets::get()
                    .ok()
                    .and_then(|a| a.url_for(&format!("images/{name}")))
                    .unwrap_or_else(|| format!("/images/{name}"))
            };
            let img_min_score = img_url("flagged_question_dim.png");
            let img_must_view = img_url("preview_dim.png");
            let img_text_entry = img_url("text_entry_dim.png");
            let img_blank = img_url("blank.png");
            classic_modules_html = Some(render_classic_empty_modules_html(&ClassicEmptyModulesArgs {
                cid,
                course_name: &course_name,
                abs_ctx_url: &abs_ctx_url,
                base_url: &base_url,
                me,
                is_student: ctx.can("participate_as_student"),
                can_add,
                can_edit,
                can_delete,
                can_view,
                can_view_grades,
                can_direct_share: ctx.can("direct_share"),
                can_manage_speed_grader,
                can_add_assignments: ctx.can("manage_assignments_add"),
                instui_header,
                additional_speedgrader_links,
                peer_review_alloc,
                feature_teacher_mod_sel,
                modules_perf_active,
                csrf_token: csrf_token.as_deref(),
                img_min_score: &img_min_score,
                img_must_view: &img_must_view,
                img_text_entry: &img_text_entry,
                img_blank: &img_blank,
                default_new_tab,
                wiki_pages: &wiki_pages,
                folders: &folders,
                quizzes: &quizzes,
                asg_groups: &asg_groups,
                asgs: &asgs,
                discussions: &discussions,
            }));
        }
    }

    // Populate `syllabus` or `assignments` home view ENV / HTML / prefetches
    let mut syllabus_html: Option<String> = None;
    let mut syllabus_right_html: Option<String> = None;
    let mut prefetches = String::new();
    if is_syllabus_home {
        let body = course.syllabus_body.as_deref();
        if body.is_some_and(|b| !syllabus_body_is_plain(b)) {
            return Err(Fallback("courses#show syllabus rich body"));
        }
        let summary = Settings::parse(course.settings.as_deref())
            .get("syllabus_course_summary")
            .map_or(true, |v| {
                !matches!(v, yaml_rust2::Yaml::Boolean(false))
                    && !matches!(v, yaml_rust2::Yaml::String(s) if s == "false" || s == "0")
            });
        let weighted = course.group_weighting_scheme.as_deref() == Some("percent");
        let groups = if summary {
            if astore::course_has_grading_periods(pool, cid, Some(course.enrollment_term_id)).await? {
                return Err(Fallback("courses#show syllabus grading periods"));
            }
            let g = astore::syllabus_assignment_groups(pool, cid).await?;
            if weighted && g.windows(2).any(|w| w[0].0 == w[1].0) {
                return Err(Fallback("courses#show syllabus group tie"));
            }
            g
        } else {
            vec![]
        };
        if flag_enabled_on(&req, &shell, ContextRef::Account(course.root_account_id), "immersive_reader_wiki_pages").await?
            || flag_enabled_on(&req, &shell, ContextRef::User(me), "user_immersive_reader_wiki_pages").await?
        {
            return Err(Fallback("courses#show syllabus immersive reader"));
        }
        let versioning = flag_enabled_on(&req, &shell, ContextRef::Account(course.account_id), "syllabus_versioning").await?;
        let files_tab_enabled = ctx.tab_enabled(TAB_FILES);
        insert_rce_js_env(
            &mut env,
            &RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &req.host,
                has_user: true,
                context: RceContext::Course {
                    account_id: course.account_id,
                    can_upload_files: ctx.can("manage_files_add"),
                    can_edit_files: ctx.can("manage_files_edit"),
                    read_as_admin: can_read_as_admin,
                    files_tab_enabled,
                },
                account_chain: Some(&acct_chain_top),
            },
        )
        .await?;
        env.insert("CAN_READ".into(), json!(true));
        env.insert("SYLLABUS_BODY".into(), json!(body.unwrap_or("")));

        let today = now.date();
        let weeks = mini_calendar_weeks(today);
        let (month_name, year) = (SYL_MONTH_NAMES[today.month0() as usize], today.year());
        let mut tally = 0.0;
        let groups_ctx: Vec<Value> = groups
            .iter()
            .map(|(_, name, w)| {
                tally += w.unwrap_or(0.0);
                json!({
                    "name": name.clone().unwrap_or_else(|| "Group".into()),
                    "weight_display": w.map_or_else(|| "none".to_string(), syl_percentage),
                })
            })
            .collect();
        let can_edit_syl = ctx.can("manage_course_content_edit");
        let can_manage_content_syl = ctx.can("manage_course_content_add")
            || can_edit_syl
            || ctx.can("manage_course_content_delete");
        let help_text_html = "<p>The syllabus page shows a table-oriented view of the course schedule, and the basics of\ncourse grading.  You can add any other comments, notes, or thoughts you have about the course\nstructure, course policies or anything else.</p>\n\n<p>To add some comments, click the &quot;Edit&quot; link at the top.</p>";
        let tpl = syllabus_templates();
        let s_content = tpl
            .get_template("syllabus.html")
            .and_then(|t| {
                t.render(jinja_ctx! {
                    header_content => display_name,
                    show_summary => summary,
                    can_edit => can_edit_syl,
                    syllabus_versioning => versioning,
                    course_id => cid,
                    syllabus_body_html => body.unwrap_or(""),
                    show_help_text => can_manage_content_syl && body.is_none_or(|b| b.trim().is_empty()),
                    help_text_html,
                    csrf_input => syllabus_csrf_input(&req),
                    description_label => "Syllabus Description",
                    show_summary_checkbox => true,
                    syllabus_course_summary => summary,
                    submit_btn_text => "Update Syllabus",
                })
            })
            .map_err(|_| Fallback("courses#show syllabus template"))?;
        let s_right = tpl
            .get_template("syllabus_right_side.html")
            .and_then(|t| {
                t.render(jinja_ctx! {
                    syllabus_course_summary => summary,
                    mini_calendar => !course.horizon_course,
                    month_name,
                    year_number => year,
                    month_number => today.month(),
                    day_names => SYL_DAY_NAMES,
                    weeks,
                    weighted,
                    groups => groups_ctx,
                    total_weight_display => syl_percentage(tally),
                })
            })
            .map_err(|_| Fallback("courses#show syllabus right template"))?;
        syllabus_html = Some(s_content);
        syllabus_right_html = Some(s_right);

        let a = assets::get().map_err(Fallback)?;
        let entries = a.entries();
        for url in a.scripts_for("syllabus") {
            if !entries.contains(&url) {
                prefetches.push_str(&format!(
                    "<link rel=\"preload\" href=\"{}\" as=\"script\" type=\"text/javascript\">\n",
                    crate::redirect::html_escape(&url)
                ));
            }
        }
        prefetches.push_str("<script>\n//<![CDATA[\n(window.deferredBundles || (window.deferredBundles = [])).push('syllabus');\n//]]>\n</script>");
    } else if is_assignments_home {
        if astore::course_has_grading_periods(pool, cid, Some(course.enrollment_term_id)).await? {
            return Err(Fallback("courses#show assignments grading periods"));
        }
        let course_env = pedb::course_env(pool, cid)
            .await?
            .ok_or(Fallback("courses#show assignments course_env"))?;
        let account_ids: Vec<i64> = acct_chain_top.iter().map(|a| a.id).collect();
        let root_settings = acct_chain_top
            .first()
            .map(|a| Settings::parse(a.settings.as_deref()))
            .unwrap_or_else(|| Settings::parse(None));

        let post_grades_flag = flag_enabled_on(&req, &shell, ContextRef::Course(cid), "post_grades").await?;
        let post_to_sis = post_grades_flag
            || astore::has_post_grades_lti_tool(pool, cid, &account_ids).await?;
        let discussion_checkpoints =
            flag_enabled_on(&req, &shell, ContextRef::Account(course.account_id), "discussion_checkpoints").await?;
        let peer_review_a2 = ctx.can("participate_as_student")
            && flag_enabled_on(&req, &shell, ContextRef::Course(cid), "assignments_2_student").await?;
        let peer_review_alloc =
            flag_enabled_on(&req, &shell, ContextRef::Course(cid), "peer_review_allocation_and_grading").await?;
        let newquizzes_on_quiz_page =
            flag_enabled_on(&req, &shell, ContextRef::Account(course.root_account_id), "newquizzes_on_quiz_page").await?;
        let show_additional_sg =
            flag_enabled_on(&req, &shell, ContextRef::Account(shell.site_admin), "additional_speedgrader_links").await?;
        let quizzes_next = flag_enabled_on(&req, &shell, ContextRef::Course(cid), "quizzes_next").await?;
        let quiz_lti_enabled = !newquizzes_on_quiz_page
            && quizzes_next
            && astore::has_quiz_lti_tool(pool, cid, &account_ids).await?;

        let all_assignment_ids = astore::course_all_assignment_ids(pool, cid).await?;
        let mut by_assignment_id = Map::new();
        if !all_assignment_ids.is_empty() {
            let gscope = GroupScope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
                courses: vec![CourseId(cid)],
                ..Default::default()
            };
            let mut cw_facts = load_groups(pool, &gscope).await?;
            load_coursework(
                pool,
                &mut cw_facts,
                &CourseworkScope {
                    assignments: all_assignment_ids.clone(),
                    ..Default::default()
                },
            )
            .await?;
            by_assignment_id = PolicyFlags::new(&req.ctx.app.flags)
                .settle(&fenv, |features| {
                    let p = Policy::new(&cw_facts, features, now);
                    let mut map = Map::new();
                    for &aid in &all_assignment_ids {
                        if let Some(a) = cw_facts.coursework.assignments.get(&aid) {
                            let mut m = Map::new();
                            m.insert("update".into(), json!(p.grants(a, Some(UserId(me)), "update")));
                            m.insert("delete".into(), json!(p.grants(a, Some(UserId(me)), "delete")));
                            m.insert("manage_assign_to".into(), json!(p.grants(a, Some(UserId(me)), "manage_assign_to")));
                            map.insert(aid.to_string(), Value::Object(m));
                        }
                    }
                    map
                })
                .await?;
        }
        let mut permissions = Map::new();
        permissions.insert("manage_assignments_add".into(), json!(ctx.can("manage_assignments_add")));
        permissions.insert("manage_assignments_edit".into(), json!(ctx.can("manage_assignments_edit")));
        permissions.insert("manage_assignments_delete".into(), json!(ctx.can("manage_assignments_delete")));
        permissions.insert("manage_grades".into(), json!(ctx.can("manage_grades")));
        permissions.insert("read_grades".into(), json!(ctx.can("read_grades")));
        permissions.insert("manage".into(), json!(ctx.can("manage_assignments_edit")));
        permissions.insert("moderate_forum".into(), json!(ctx.can("moderate_forum")));
        permissions.insert("manage_course".into(), json!(ctx.can("manage")));
        permissions.insert("by_assignment_id".into(), Value::Object(by_assignment_id));

        let (has_been_observer, observed_student_ids) = astore::observer_info(pool, cid, me).await?;
        let can_manage_asg = ctx.can("manage_assignments_edit");
        let prefetch_url = build_asg_groups_prefetch_url(
            &shell.base_url,
            cid,
            discussion_checkpoints,
            can_manage_asg,
            has_been_observer,
            peer_review_a2,
            peer_review_alloc,
        );
        prefetches = build_asg_prefetch_script("assignment_groups_url", &prefetch_url);

        let tool_ctx = ToolContext::Course(cid);
        let can_right = |r: &str| ctx.try_can(r);
        let assignment_menu_tools = external_tools_display_hashes(
            pool, &shell.base_url, "assignment_menu", tool_ctx, &account_ids, &[], can_right,
        ).await?;
        let assignment_index_menu_tools = external_tools_display_hashes(
            pool, &shell.base_url, "assignment_index_menu", tool_ctx, &account_ids, &[], can_right,
        ).await?;
        let assignment_group_menu_tools = external_tools_display_hashes(
            pool, &shell.base_url, "assignment_group_menu", tool_ctx, &account_ids, &[], can_right,
        ).await?;
        let discussion_topic_menu_tools = external_tools_display_hashes(
            pool, &shell.base_url, "discussion_topic_menu", tool_ctx, &account_ids, &[], can_right,
        ).await?;
        let quiz_menu_tools = external_tools_display_hashes(
            pool, &shell.base_url, "quiz_menu", tool_ctx, &account_ids, &[], can_right,
        ).await?;

        let apply_weights = course.group_weighting_scheme.as_deref() == Some("percent");
        env.insert("COURSE_ID".into(), json!(cid.to_string()));
        env.insert(
            "URLS".into(),
            json!({
                "new_assignment_url": format!("{}/courses/{cid}/assignments/new", shell.base_url),
                "new_quiz_url": format!("/courses/{cid}/quizzes/new"),
                "course_url": format!("{}/api/v1/courses/{cid}", shell.base_url),
                "sort_url": format!("{}/courses/{cid}/assignment_groups/reorder", shell.base_url),
                "assignment_sort_base_url": format!("{}/courses/{cid}/assignment_groups", shell.base_url),
                "context_modules_url": format!("/api/v1/courses/{cid}/modules"),
                "course_student_submissions_url": format!("{}/api/v1/courses/{cid}/students/submissions", shell.base_url),
            }),
        );
        env.insert("POST_TO_SIS".into(), json!(post_to_sis));
        env.insert("PERMISSIONS".into(), Value::Object(permissions));
        env.insert("HAS_GRADING_PERIODS".into(), json!(false));
        env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
        env.insert("assignment_menu_tools".into(), Value::Array(assignment_menu_tools));
        env.insert("assignment_index_menu_tools".into(), Value::Array(assignment_index_menu_tools));
        env.insert("assignment_group_menu_tools".into(), Value::Array(assignment_group_menu_tools));
        env.insert("discussion_topic_menu_tools".into(), Value::Array(discussion_topic_menu_tools));
        env.insert("quiz_menu_tools".into(), Value::Array(quiz_menu_tools));
        env.insert("current_user_has_been_observer_in_this_course".into(), json!(has_been_observer));
        env.insert("observed_student_ids".into(), json!(observed_student_ids));
        env.insert("apply_assignment_group_weights".into(), json!(apply_weights));
        env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(discussion_checkpoints));

        let can_read_or_manage_asg = ctx.can("read")
            || ctx.can("manage_assignments_add")
            || ctx.can("manage_assignments_edit")
            || ctx.can("manage_assignments_delete");
        insert_conditional_release_js_env(
            &mut env,
            pool,
            &course_env,
            &acct_chain_top,
            true,
            &ConditionalReleaseOpts {
                include_active_rules: true,
                can_read_or_manage_assignments: can_read_or_manage_asg,
            },
        )
        .await?;

        let sis_name = root_settings
            .get("sis_name")
            .and_then(|v| match v {
                yaml_rust2::Yaml::String(s) if !s.is_empty() => Some(s.as_str()),
                _ => None,
            })
            .unwrap_or("SIS");
        let large_roster_default = account_inherited_bool(&acct_chain_top, "large_course_rosters", false);
        let large_roster = course_inherited_bool(
            course.settings.as_deref(),
            &acct_chain_top,
            "large_roster",
            large_roster_default,
        );
        let show_speed_grader = !large_roster && (ctx.can("manage_grades") || ctx.can("view_all_grades"));
        env.insert("SIS_NAME".into(), json!(sis_name));
        env.insert("SHOW_SPEED_GRADER_LINK".into(), json!(show_speed_grader));
        env.insert("QUIZ_LTI_ENABLED".into(), json!(quiz_lti_enabled));
        env.insert("PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(), json!(peer_review_alloc));
        env.insert(
            "FLAGS".into(),
            json!({
                "newquizzes_on_quiz_page": newquizzes_on_quiz_page,
                "show_additional_speed_grader_link": show_additional_sg,
            }),
        );
        env.insert("COURSE_HOME".into(), json!(true));
        let _ = cdb::log_course_asset_access(
            pool,
            me,
            cid,
            course.root_account_id,
            &format!("assignments:course_{cid}"),
            "assignments",
            "other",
            enrollment.as_ref().map(|e| e.r#type.as_str()),
            Some(&course_name),
            now,
        )
        .await;
    }

    // Log AssetUserAccess (`home:course_{cid}`)
    let _ = cdb::log_course_asset_access(
        pool,
        me,
        cid,
        course.root_account_id,
        &format!("home:course_{cid}"),
        "home",
        "other",
        enrollment.as_ref().map(|e| e.r#type.as_str()),
        Some(&course_name),
        now,
    )
    .await;

    // Determine show_cc_prefs? and show_welcome_message?
    let pseud_id = req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref().map(|p| p.id));
    let login_count = match pseud_id {
        Some(pid) => cdb::pseudonym_login_count(pool, pid).await?,
        None => 10,
    };
    let used_cc = shell
        .user
        .features_used
        .as_deref()
        .unwrap_or("")
        .split(',')
        .any(|f| f == "cc_prefs");
    let show_cc_prefs = pseud_id.is_some() && login_count < 10 && !used_cc;
    let show_welcome = !facts.has_user_active_enrollment;

    // Build `#content`
    let mut content = if is_wiki_home || is_syllabus_home {
        String::new()
    } else {
        format!(
            "<h1 class='screenreader-only'>{}</h1>\n",
            html_escape(display_name)
        )
    };
    if let Some(banner) = invite.as_ref().and_then(|i| i.banner.as_deref()) {
        content.push_str(banner);
    }
    if course.show_announcements_on_home_page.unwrap_or(false) {
        content.push_str("<div id=\"announcements_on_home_page\"></div>\n");
    }
    let tag_conv_div = if display_tag_converter {
        "<div id=\"differentiation-tag-converter-message-root\"></div>\n"
    } else {
        ""
    };
    if is_wiki_home {
        content.push_str(&format!("<div id=\"course_home_content\">\n{tag_conv_div}<div id=\"wiki_page_show\"></div>\n</div>\n<div id=\"wizard_box\"></div>"));
    } else if is_modules_v2 || is_assignments_home {
        content.push_str(&format!("<div id=\"course_home_content\">\n{tag_conv_div}</div>\n<div id=\"wizard_box\"></div>"));
    } else if let Some(syl_html) = syllabus_html {
        content.push_str(&format!("<div id=\"course_home_content\">\n{tag_conv_div}{syl_html}\n</div>\n<div id=\"wizard_box\"></div>"));
    } else if let Some(cm_html) = classic_modules_html {
        content.push_str(&format!("<div id=\"course_home_content\">\n{tag_conv_div}"));
        content.push_str(&cm_html);
        content.push_str("\n</div>\n<div id=\"wizard_box\"></div>");
    } else {
        content.push_str(&format!("<div id=\"course_home_content\">\n{tag_conv_div}<div id='announcementWrapper'>\n</div>\n"));
        if show_welcome {
            let msg = if facts.has_user_future_enrollment {
                "You've enrolled in one or more courses that have not started yet. Once\nthose courses are available, you will see information about them here\nand in the navigation on the left side. In the meantime, feel free to sign up for\nmore courses or set up your profile."
            } else {
                "You don't have any courses, so this page won't be very exciting for now.\nOnce you've created or signed up for courses, you'll start to see\nconversations from all of your classes."
            };
            content.push_str(&format!(
                "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        Welcome to Canvas!\n      </h4>\n      <span class=\"notification_message\">\n        {msg}\n      <span>\n    </div>\n  </div>\n</div>\n"
            ));
        }
        if show_cc_prefs {
            content.push_str(
                "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        Notifications.\n      </h4>\n      <span class=\"notification_message\">\n        Tell us how and when you would like to be notified of events in Canvas.\n      </span>\n    </div>\n    <div class=\"ic-notification__actions\">\n      <a class=\"Button Button--small Button--primary element_toggler_inst_focus_ring\" role=\"button\" href=\"/profile/communication\">Notification Preferences</a>\n    </div>\n  </div>\n</div>\n",
            );
        }
        if let Some(h) = &stream_html {
            content.push_str(h);
        } else {
            let instui_nav = shell.flag(Owner::Root, "instui_nav");
            let esc_short = html_escape(display_short);
            if instui_nav {
                content.push_str(&format!(
                    "<div class=\"page_header_container\">\n  <h1 class=\"page_header\">\n    Recent Activity in {esc_short}\n  </h1>\n</div>\n"
                ));
            } else {
                content.push_str(&format!(
                    "<div class=\"page_header_container\">\n    <h2 class=\"recent-activity-header\">\n        Recent Activity in {esc_short}\n    </h2>\n</div>\n"
                ));
            }
            content.push_str("<ul class=\"recent_activity unstyled_list\">\n</ul>\n");
            if !show_welcome {
                content.push_str(
                    "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <div class=\"ic-notification__title no_recent_messages\">\n        No Recent Messages\n      </div>\n      <span class=\"notification_message\">\n      You don&#39;t have any messages to show in your stream yet.  Once you\nbegin participating in your courses you&#39;ll see this stream fill up\nwith messages from discussions, grading updates, private messages between\nyou and other users, etc.\n      </span>\n    </div>\n  </div>\n</div>\n",
                );
            }
        }
        content.push_str("</div>\n<div id=\"wizard_box\"></div>");
    }

    // Build `#right-side` (`courses/_course_show_secondary` + `shared/_event_list`)
    let can_manage = ctx.can("manage");
    let can_publish = ctx.can("manage_courses_publish");
    let can_content_add = ctx.can("manage_course_content_add");
    let can_content_any = can_content_add
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");
    let can_create_ann = ctx.can("read_announcements") && ctx.can("moderate_forum");
    let unpublished = matches!(course.workflow_state.as_str(), "created" | "claimed");
    let unpublishable = !facts.has_unpublish_blocker;
    let show_course_wizard = can_manage && !shell.flag(Owner::Root, "new_user_tutorial");
    let a11y_scan_enabled = ctx.tab_enabled(TAB_ACCESSIBILITY);

    let mut right = String::from("<div id=\"course_show_secondary\">\n");
    if can_publish && (unpublished || unpublishable) {
        right.push_str(
            "    <div id=\"course_status\">\n      <h3>\n        Course Status\n      </h3>\n      <div class=\"course_publish_button\" id=\"course_publish_button\"></div>\n    </div>\n",
        );
    }
    if can_content_add {
        right.push_str(&format!(
            "  <a id=\"import_existing_content_btn\" class=\"btn button-sidebar-wide\" href=\"/courses/{cid}/content_migrations\">\n    <i class=\"icon-import\"></i>\n    Import Existing Content\n  </a>\n"
        ));
    }
    if can_manage || can_create_ann || is_non_feed {
        right.push_str("  <div class=\"course-options\">\n");
        if can_content_any {
            right.push_str("    <div id=\"choose_home_page\"></div>\n    <div id=\"choose_home_page_not_modules\"></div>\n");
        }
        if is_non_feed {
            right.push_str(&format!(
                "    <a id=\"view_course_stream_btn\" class=\"btn button-sidebar-wide\" href=\"/courses/{cid}?view=feed\">\n      <i class=\"icon-stats\"></i>\n      View Course Stream\n    </a>\n"
            ));
        }
        if show_course_wizard {
            let nav_empty = course
                .tab_configuration
                .as_deref()
                .is_none_or(|s| s.trim().is_empty() || s.trim() == "--- []");
            let wizard_json = json!({
                "COURSE_WIZARD": {
                    "just_saved": Value::Null,
                    "checklist_states": {
                        "import_step": !facts.has_attachments,
                        "assignment_step": !facts.has_assignments,
                        "add_student_step": !facts.has_students,
                        "navigation_step": nav_empty,
                        "home_page_step": true,
                        "calendar_event_step": !facts.has_calendar_events,
                        "add_ta_step": !facts.has_tas,
                        "publish_step": is_published,
                    },
                    "urls": {
                        "content_import": format!("/courses/{cid}/content_migrations"),
                        "add_assignments": format!("/courses/{cid}/assignments?wizard=1"),
                        "add_students": format!("/courses/{cid}/users"),
                        "add_files": format!("/courses/{cid}/files?wizard=1"),
                        "select_navigation": format!("/courses/{cid}/details"),
                        "course_calendar": format!("/calendar?course_id={cid}"),
                        "add_tas": format!("/courses/{cid}/users"),
                        "publish_course": format!("/courses/{cid}"),
                    },
                    "permissions": {
                        "can_change_course_publish_state": can_publish,
                    },
                }
            });
            let auto_open = if unpublished { "auto_open" } else { "" };
            right.push_str(&format!(
                "    <script>\n      Object.assign(\n        ENV,\n        {wizard_json}\n        )\n      </script>\n      <a id=\"course_setup_checklist_btn\" href=\"#\" class=\"btn button-sidebar-wide wizard_popup_link  {auto_open}\">\n        <i class=\"icon-question\"></i> Course Setup Checklist\n      </a>\n"
            ));
        }
        if a11y_scan_enabled {
            right.push_str(&format!(
                "        <a id=\"course_check_accessibility_btn\" href=\"/courses/{cid}/accessibility\" class=\"btn button-sidebar-wide accessibility_link\">\n          <i class=\"icon-a11y\"></i> Check Accessibility\n        </a>\n"
            ));
        }
        if can_create_ann {
            right.push_str(&format!(
                "      <a class=\"btn button-sidebar-wide\" href=\"/courses/{cid}/discussion_topics/new?is_announcement=true\"><i class=\"icon-announcement\"></i> New Announcement\n      </a>\n"
            ));
        }
        right.push_str("    </div>\n");
    }
    if enrollment_is_student {
        right.push_str(&format!(
            "    <a class=\"btn button-sidebar-wide\" href=\"{base_url}/calendar?include_contexts=course_{cid}\">\n      <i class=\"icon-calendar-day\"></i>\n      View Course Calendar\n    </a>\n"
        ));
    }
    if enrollment.is_some() {
        let icon = if notifications_enabled { "unmuted" } else { "muted" };
        right.push_str(&format!(
            "    <a id=\"view_course_notifications_btn\" class=\"btn button-sidebar-wide\" href=\"/courses/{cid}?view=notifications\">\n      <i class=\"icon-{icon}\"></i>\n      View Course Notifications\n    </a>\n"
        ));
    }
    if enrollment_is_student {
        right.push_str("        <div class=\"todo-list Sidebar__TodoListContainer\"></div>\n");
    } else if let Some(t) = &todo_coming_up {
        right.push_str(&t.todo);
    }
    if !user_groups.is_empty() {
        right.push_str("  <h2>Course Groups</h2>\n  <ul class=\"unstyled_list group_list\">\n");
        for (gid, gname) in &user_groups {
            right.push_str(&format!(
                "      <li><a href=\"/groups/{gid}\">{}</a></li>\n",
                html_escape(gname)
            ));
        }
        right.push_str("  </ul>\n");
    }
    right.push_str("  </div>\n");

    if is_assignments_home {
        if !ctx.can("participate_as_student") {
            right.push_str(&format!(
                "<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Upcoming Assignments</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{base_url}/calendar?include_contexts=course_{cid}'\n      >\n        View Calendar\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for now\n      </small>\n    </li>\n  </ul>\n</div>\n"
            ));
        }
    } else if let Some(sr) = syllabus_right_html {
        right.push_str(&sr);
    } else if let Some(t) = todo_coming_up.as_ref().filter(|_| shows_coming_up) {
        right.push_str(&t.coming_up);
    } else if !enrollment_is_student {
        right.push_str(&format!(
            "<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Coming Up</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{base_url}/calendar?include_contexts=course_{cid}'\n      >\n        View Calendar\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for the next week\n      </small>\n    </li>\n  </ul>\n</div>\n"
        ));
    }
    if user_is_student {
        right.push_str(&recent_feedback_html(&req, &shell, cid, me, now).await?);
    }

    // Atom feed `<link>` in `<head>`
    let feed_code = if let Some(ref e) = enrollment {
        Some(format!("enrollment_{}", e.uuid))
    } else if is_published {
        cdb::course_uuid(pool, cid)
            .await?
            .map(|u| format!("course_{u}"))
    } else {
        None
    };
    let head_extra = match feed_code {
        Some(fc) => format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Course Atom Feed\" href=\"/feeds/courses/{fc}.atom\" />"
        ),
        None => String::new(),
    };

    let mut css_bundles = vec!["dashboard"];
    if enrollment_is_student {
        css_bundles.push("react_todo_sidebar");
    }
    if is_wiki_home {
        css_bundles.push("wiki_page");
        css_bundles.push("tinymce");
    } else if is_modules_v2 {
        css_bundles.push("content_next");
        css_bundles.push("context_modules2");
        css_bundles.push("context_modules_v2");
    } else if is_modules_classic {
        css_bundles.push("content_next");
        css_bundles.push("context_modules2");
    } else if is_assignments_home {
        css_bundles.push("new_assignments");
    } else if is_syllabus_home {
        css_bundles.push("syllabus");
        css_bundles.push("tinymce");
    }
    css_bundles.push("course_show");
    css_bundles.push("course_show_secondary");
    if show_course_wizard {
        css_bundles.push("course_wizard");
    }
    if is_modules_classic {
        css_bundles.push("react_files");
        css_bundles.push("context_modules");
        if classic_can_add_or_edit {
            css_bundles.push("select_content_dialog");
        }
    }

    let mut js_bundles = if is_wiki_home {
        vec!["wiki_page_show", "course", "course_show", "course_show_secondary"]
    } else if is_modules_v2 {
        vec!["context_modules_v2", "course", "course_show", "course_show_secondary"]
    } else if is_modules_classic {
        vec!["context_modules", "course", "course_show", "course_show_secondary"]
    } else if is_assignments_home {
        vec!["assignment_index", "course", "course_show", "course_show_secondary"]
    } else if is_syllabus_home {
        vec!["course", "course_show", "course_show_secondary"]
    } else {
        vec!["dashboard", "course", "course_show", "course_show_secondary"]
    };
    if show_course_wizard {
        js_bundles.push("course_wizard");
    }
    if course.show_announcements_on_home_page.unwrap_or(false) {
        js_bundles.push("announcements_on_home_page");
    }
    if is_modules_classic {
        js_bundles.push("module_student_view_peer_reviews");
        js_bundles.push("module_dnd");
        if !classic_instui_header {
            js_bundles.push("context_modules_publish_menu");
        }
        js_bundles.push("context_modules_publish_icon");
        if classic_can_add_or_edit {
            js_bundles.push("select_content_dialog");
        }
    }
    if !is_non_feed {
        js_bundles.push("past_global_alert");
    }

    let student_view_button = ctx
        .can("use_student_view")
        .then(|| format!("/courses/{cid}/student_view/1"));

    let mut page = ctx.page(Page {
        title: Some(display_name.to_string()),
        js_bundles,
        css_bundles,
        env,
        body_classes: if is_assignments_home {
            vec!["with_item_groups"]
        } else {
            vec![]
        },
        crumbs: if is_modules_home {
            vec![Crumb::text("Modules")]
        } else if is_assignments_home {
            vec![Crumb::text("Assignments")]
        } else if is_syllabus_home {
            vec![Crumb::text("Syllabus")]
        } else {
            vec![]
        },
        active_tab: Some(if is_syllabus_home { "syllabus" } else { "home" }),
        content,
        right_side: Some(right),
        prefetches,
        head_extra,
        keyboard_navigation: classic_kb_nav,
        padless: is_wiki_home,
        student_view_button,
        flash_now: if for_reload {
            vec![("notice", "Course was successfully updated.".to_string())]
        } else if let Some(notice) = invite.as_ref().and_then(|i| i.notice.clone()) {
            vec![notice]
        } else {
            vec![]
        },
        ..Page::default()
    });
    let crumb_href = format!("{base_url}/courses/{cid}");
    if let Some(first) = page.crumbs.first_mut() {
        first.name = display_short.to_string();
        first.url = Some(crumb_href);
    }
    page.crumb_ids = vec![Some(format!("crumb_course_{cid}"))];
    let mut res = page::render(&req, &shell, page).await?;
    if let Some(i) = invite {
        // `flash_notices` deletes the notice it renders, so the flash ends empty
        res.headers_mut().append(axum::http::header::SET_COOKIE, i.cookie);
        res.extensions_mut().insert(page::FlashSwept);
    }
    Ok(res)
}

// ============================================================================
// GET /courses (`courses#index` HTML — 39 reqs)
// ============================================================================

fn course_index_bucket(e: &cdb::CourseIndexEnrollmentRow, now: NaiveDateTime) -> &'static str {
    if e.workflow_state == "completed" || e.course_workflow_state == "completed" {
        return "past";
    }
    let (start, end) = if e.restrict_enrollments_to_course_dates.unwrap_or(false) {
        (e.start_at.or(e.course_start_at), e.end_at.or(e.course_conclude_at))
    } else {
        (e.start_at.or(e.term_start_at), e.end_at.or(e.term_end_at))
    };
    if let Some(end_dt) = end && now > end_dt {
        return "past";
    }
    if let Some(start_dt) = start && now < start_dt {
        return "future";
    }
    "current"
}

fn readable_role_name(e: &cdb::CourseIndexEnrollmentRow) -> String {
    if let Some(rn) = e.role_name.as_deref() {
        match rn {
            "StudentEnrollment" => return "Student".into(),
            "TeacherEnrollment" => return "Teacher".into(),
            "TaEnrollment" => return "TA".into(),
            "DesignerEnrollment" => return "Designer".into(),
            "ObserverEnrollment" => return "Observer".into(),
            other => return other.to_string(),
        }
    }
    match e.r#type.as_str() {
        "StudentEnrollment" => "Student".into(),
        "TeacherEnrollment" => "Teacher".into(),
        "TaEnrollment" => "TA".into(),
        "DesignerEnrollment" => "Designer".into(),
        "ObserverEnrollment" => "Observer".into(),
        other => other.to_string(),
    }
}

fn sortable_th(
    table: &str,
    col: &str,
    label: &str,
    css: &str,
    params: &crate::api::Params,
) -> String {
    let sort_param = format!("{table}_sort");
    let order_param = format!("{table}_order");
    let current_sort = params.get(&sort_param);
    let current_order = params.get(&order_param);
    let sort_ord = if current_sort == Some(col) {
        current_order
    } else {
        None
    };
    let aria_sort = match sort_ord {
        Some("asc") => Some("ascending"),
        Some("desc") => Some("descending"),
        _ => None,
    };
    let aria = format!(
        "{label} column, sorted {}, click to sort",
        aria_sort.unwrap_or("none")
    );
    let next_order = if current_sort == Some(col) {
        if current_order == Some("desc") {
            "asc"
        } else {
            "desc"
        }
    } else {
        "asc"
    };
    let icon = if current_sort == Some(col) || (col == "published" && current_sort.is_none()) {
        if current_order == Some("desc") {
            "icon-mini-arrow-down"
        } else {
            "icon-mini-arrow-up"
        }
    } else {
        "icon-mini-arrow-double"
    };
    let icon_cls = if current_sort == Some(col) {
        format!("course-list-sort-icon sorted {icon}")
    } else {
        format!("course-list-sort-icon {icon}")
    };
    let mut qp: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for k in ["cc_sort", "cc_order", "pc_sort", "pc_order", "fc_sort", "fc_order"] {
        if let Some(v) = params.get(k) {
            qp.insert(k.to_string(), v.to_string());
        }
    }
    qp.insert(sort_param, col.to_string());
    qp.insert(order_param, next_order.to_string());
    qp.insert("focus".to_string(), table.to_string());
    let qs = qp
        .into_iter()
        .map(|(k, v)| format!("{k}={}", html_escape(&v)))
        .collect::<Vec<_>>()
        .join("&amp;");
    let aria_attr = aria_sort
        .map(|a| format!(" aria-sort=\"{a}\""))
        .unwrap_or_default();
    format!(
        "<th scope=\"col\" class=\"{css}\"{aria_attr}><a id=\"{table}_{col}\" aria-label=\"{aria}\" href=\"/courses?{qs}\">{label} <i class=\"{icon_cls}\"></i></a></th>"
    )
}

async fn courses_index_page(req: Req) -> Result<Response, Fallback> {
    if let Some((_, qs)) = req.fullpath.split_once('?') {
        for pair in qs.split('&').filter(|s| !s.is_empty()) {
            let key = pair.split('=').next().unwrap_or("");
            if !matches!(
                key,
                "cc_sort" | "cc_order" | "pc_sort" | "pc_order" | "fc_sort" | "fc_order" | "focus"
            ) {
                return Err(Fallback("courses#index sort query params"));
            }
        }
    }
    for k in ["cc_sort", "pc_sort", "fc_sort"] {
        if req.params.get(k) == Some("accessibility") {
            return Err(Fallback("courses#index sort accessibility"));
        }
    }
    // `set_k5_mode(require_k5_theme: true)` and the K-5 titles are ported
    let shell = Shell::load_k5_nicknames(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    if shell.root_settings.truthy("enable_course_catalog") {
        return Err(Fallback("courses#index course catalog link"));
    }
    let visible_groups = cdb::user_visible_groups(pool, me).await?;

    // Check create_courses permissions on root account + MCC account
    let mcc_from_settings = shell
        .root_settings
        .get("manually_created_courses_account_id")
        .and_then(|v| v.as_i64());
    let mcc_id = crate::routes::dashboard::page_views::find_or_create_mcc_account(
        pool,
        shell.root.id,
        shell.root.settings.as_deref(),
        mcc_from_settings,
        now,
    )
    .await?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.root.id), AccountId(mcc_id), AccountId(shell.site_admin)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let subacct_picker = shell.flag(Owner::Root, "create_course_subaccount_picker");
    let (can_create_sym, restrict_to_mcc, show_create_btn, is_acct_user) = pflags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let u = UserId(me);
            let acct_u = facts.account_users.iter().any(|au| au.active && au.user == u);
            let root_perm = crate::routes::dashboard::page_views::create_courses_right(
                &p,
                shell.root.id,
                mcc_id,
                u,
                true,
                shell.fake_student(),
            );
            let mcc_perm = crate::routes::dashboard::page_views::create_courses_right(
                &p,
                mcc_id,
                mcc_id,
                u,
                false,
                shell.fake_student(),
            );
            let mcc_only = !(root_perm.is_some() && subacct_picker);
            let can_create = root_perm.or(mcc_perm);
            let show_btn = p.grants(p.account(AccountId(mcc_id)), Some(u), "create_courses");
            (can_create, mcc_only, show_btn, acct_u)
        })
        .await?;
    if is_acct_user || (show_create_btn && !(shell.k5_user || subacct_picker)) {
        return Err(Fallback("courses#index create course button / admin permissions"));
    }

    let mut enrolls = cdb::user_enrollments_for_courses_index(pool, me).await?;
    if enrolls.iter().any(|e| e.workflow_state == "invited" || e.horizon_course) {
        return Err(Fallback("courses#index invited or k5/horizon enrollment"));
    }
    // `Course#elementary_enabled?` per listed course
    let mut elementary = HashSet::new();
    for e in &enrolls {
        let course = cdb::course_by_id(pool, e.course_id).await?.ok_or(Fallback("course row"))?;
        let chain = cdb::account_chain(pool, course.account_id).await?;
        if super::settings::resolve_inherited_bool(&chain, "enable_as_k5_account", false)?.0 {
            elementary.insert(e.course_id);
        }
    }
    let roles = shell.roles();
    // `load_enrollments_for_index`: students drop `elementary_homeroom_course?`
    if roles.iter().all(|r| matches!(*r, "student" | "user")) {
        enrolls.retain(|e| !(e.homeroom_course && elementary.contains(&e.course_id)));
    }
    let teacher_role = roles.contains(&"teacher");
    // `Enrollment#allows_favoriting?`
    let allows_favoriting = |e: &cdb::CourseIndexEnrollmentRow| {
        !elementary.contains(&e.course_id)
            || matches!(e.r#type.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment")
            || teacher_role
    };

    let fav_ids = cdb::user_favorite_course_ids(pool, me).await?;
    let nicknames: HashMap<String, String> = cdb::user_course_nicknames(pool, me)
        .await?
        .into_iter()
        .collect();
    let custom_colors: HashMap<String, String> = match shell.user.preferences.as_deref() {
        Some(raw) => match yaml::decode(raw) {
            Ok(YamlVal::Hash(entries)) | Ok(YamlVal::HashWithIndifferentAccess(entries)) => {
                let mut map = HashMap::new();
                for (k, v) in entries {
                    let is_cc = matches!(&k, YamlVal::Symbol(s) | YamlVal::Str(s) if s == "custom_colors");
                    if is_cc {
                        if let YamlVal::Hash(ce) | YamlVal::HashWithIndifferentAccess(ce) = v {
                            for (ck, cv) in ce {
                                if let (YamlVal::Str(ks) | YamlVal::Symbol(ks), YamlVal::Str(vs)) = (ck, cv) {
                                    map.insert(ks, vs);
                                }
                            }
                        }
                    }
                }
                map
            }
            _ => HashMap::new(),
        },
        None => HashMap::new(),
    };

    let mut current = Vec::new();
    let mut past = Vec::new();
    let mut future = Vec::new();
    for e in &enrolls {
        match course_index_bucket(e, now) {
            "past" => past.push(e),
            "future" => future.push(e),
            _ => current.push(e),
        }
    }
    let sort_bucket = |rows: &mut Vec<&cdb::CourseIndexEnrollmentRow>, prefix: &str, is_past: bool| {
        let sort_col = req.params.get(&format!("{prefix}_sort"));
        let sort_ord = req.params.get(&format!("{prefix}_order"));
        match sort_col {
            Some("favorite") => {
                rows.sort_by_key(|e| if fav_ids.contains(&e.course_id) { 0 } else { 1 });
            }
            Some("course") => {
                rows.sort_by(|a, b| {
                    a.course_name
                        .as_deref()
                        .unwrap_or("")
                        .cmp(b.course_name.as_deref().unwrap_or(""))
                });
            }
            Some("nickname") => {
                rows.sort_by(|a, b| {
                    let an = nicknames.get(&a.course_id.to_string()).map(String::as_str);
                    let bn = nicknames.get(&b.course_id.to_string()).map(String::as_str);
                    (an.is_none(), an.unwrap_or("")).cmp(&(bn.is_none(), bn.unwrap_or("")))
                });
            }
            Some("term") => {
                rows.sort_by(|a, b| {
                    (
                        a.is_default_term,
                        a.term_name.as_deref().unwrap_or(""),
                    )
                        .cmp(&(
                            b.is_default_term,
                            b.term_name.as_deref().unwrap_or(""),
                        ))
                });
            }
            Some("enrolled_as") => {
                rows.sort_by(|a, b| readable_role_name(a).cmp(&readable_role_name(b)));
            }
            _ => {
                rows.sort_by(|a, b| {
                    let a_pub = if a.course_workflow_state == "available" { 0 } else { 1 };
                    let b_pub = if b.course_workflow_state == "available" { 0 } else { 1 };
                    let a_act = if is_past { 0 } else if a.workflow_state == "active" { 1 } else { 0 };
                    let b_act = if is_past { 0 } else if b.workflow_state == "active" { 1 } else { 0 };
                    let a_name = a.course_name.as_deref().unwrap_or("").to_lowercase();
                    let b_name = b.course_name.as_deref().unwrap_or("").to_lowercase();
                    (a_pub, a_act, a_name, a.course_id).cmp(&(b_pub, b_act, b_name, b.course_id))
                });
            }
        }
        if sort_ord == Some("desc") {
            rows.reverse();
        }
    };
    sort_bucket(&mut current, "cc", false);
    sort_bucket(&mut past, "pc", true);
    sort_bucket(&mut future, "fc", false);

    let base_url = req.base_url();
    let render_rows = |rows: &[&cdb::CourseIndexEnrollmentRow], is_current: bool, is_past: bool, show_star: bool| -> String {
        let mut out = String::new();
        for e in rows {
            let unpub = matches!(e.course_workflow_state.as_str(), "created" | "claimed");
            let unpub_row = unpub && is_current;
            let is_admin_enr = matches!(
                e.r#type.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
            );
            // `_current_enrollment.html.erb`: state_based_on_date in
            // active/invited/accepted/completed; past rows are :completed.
            let show_link = (!unpub || is_admin_enr) && e.workflow_state != "inactive";
            let cname = html_escape(e.course_name.as_deref().unwrap_or(""));
            let row_cls = if unpub_row { "course-list-unpublished-course-row" } else { "" };
            out.push_str(&format!("<tr class=\"course-list-table-row {row_cls}\">\n"));
            if show_star {
                out.push_str("  <td class=\"course-list-star-column\">\n");
                let is_fav = fav_ids.contains(&e.course_id);
                if allows_favoriting(e) && !(is_past && !is_fav) {
                    let fav_past = is_past && is_fav;
                    let tooltip = if !show_link {
                        format!("{cname} cannot be added to the courses menu unless the course is active.")
                    } else if fav_past {
                        format!("{cname} is in the courses menu.")
                    } else if is_fav {
                        format!("Click to remove {cname} from the courses menu.")
                    } else {
                        format!("Click to add {cname} to the courses menu.")
                    };
                    let cls = format!(
                        "{} {} {}",
                        if is_fav { "course-list-favorite-course" } else { "" },
                        if !show_link || fav_past { "course-list-not-favoritable disabled" } else { "" },
                        if show_link && !is_past { "course-list-favoritable" } else { "" },
                    );
                    let fav_url = if show_link && !is_past {
                        format!(" data-favorite-url={base_url}/api/v1/users/self/favorites/courses/{}", e.course_id)
                    } else {
                        String::new()
                    };
                    let icon = if is_fav { "icon-star" } else { "icon-star-light" };
                    out.push_str(&format!(
                        "    <span class=\"{cls}\" data-tooltip=\"bottom\" title=\"{tooltip}\" role=\"button\" tabindex=\"0\" data-course-name=\"{cname}\" data-course-id=\"{}\"{fav_url}><i class=\"course-list-favorite-icon {icon}\"></i><span id=\"course_list_screenreader_message_{}\" class=\"screenreader-only\">{tooltip}</span></span>\n",
                        e.course_id, e.course_id
                    ));
                }
                out.push_str("  </td>\n");
            }
            let title_cls = if show_star { "course-list-no-left-border" } else { "course-list-not-favoritable" };
            out.push_str(&format!("  <td class=\"course-list-course-title-column {title_cls}\">\n"));
            if let Some(color) = custom_colors.get(&format!("course_{}", e.course_id)) {
                out.push_str(&format!(
                    "    <span aria-hidden=\"true\" class=\"course-color-block\" style=\"color: {};\" ></span>\n",
                    html_escape(color)
                ));
            }
            if show_link {
                out.push_str(&format!(
                    "    <a href=\"/courses/{}\" title=\"{cname}\"><span class=\"name\">{cname}</span></a>\n",
                    e.course_id
                ));
            } else {
                out.push_str(&format!("    <span class=\"name\">{cname}</span>\n"));
            }
            out.push_str("  </td>\n");
            let nick = nicknames
                .get(&e.course_id.to_string())
                .map(|s| html_escape(s))
                .unwrap_or_default();
            out.push_str(&format!(
                "  <td class=\"course-list-no-left-border course-list-nickname-column\">{nick}</td>\n"
            ));
            let tname = html_escape(e.term_name.as_deref().unwrap_or("Default Term"));
            if e.is_default_term {
                out.push_str(&format!(
                    "  <td class=\"course-list-no-left-border course-list-term-column\"><span class=\"screenreader-only\">{tname}</span></td>\n"
                ));
            } else {
                out.push_str(&format!(
                    "  <td class=\"course-list-no-left-border course-list-term-column\">{tname}</td>\n"
                ));
            }
            let role = html_escape(&readable_role_name(e));
            out.push_str(&format!(
                "  <td class=\"course-list-no-left-border course-list-enrolled-as-column\">{role}</td>\n"
            ));
            if unpub {
                let tip = "This course has not been published. Students should contact the course instructor for access.";
                let ucls = if unpub_row { "course-list-unpublished-course" } else { "" };
                out.push_str(&format!(
                    "  <td class=\"course-list-no-left-border course-list-published-column \"><span class=\"{ucls}\" data-tooltip title=\"{tip}\">No</span><span class=\"screenreader-only\">{tip}</span></td>\n"
                ));
            } else {
                let tip = "This course has been published.";
                out.push_str(&format!(
                    "  <td class=\"course-list-no-left-border course-list-published-column \"><span data-tooltip title=\"{tip}\">Yes</span><span class=\"screenreader-only\">{tip}</span></td>\n"
                ));
            }
            out.push_str("</tr>\n");
        }
        out
    };

    let course_label = if shell.k5_user { "Subject" } else { "Course" };
    let render_table = |id: &str, prefix: &str, rows: &[&cdb::CourseIndexEnrollmentRow], is_current: bool, is_past: bool| -> String {
        let show_star = rows.iter().any(|e| allows_favoriting(e));
        let mut t = format!(
            "<div class=\"table-overflow-container\">\n<table id=\"{id}\" class=\"ic-Table ic-Table--bordered course-list-table\">\n<thead><tr>"
        );
        if show_star {
            t.push_str(&sortable_th(prefix, "favorite", "Favorite", "course-list-star-column course-list-column-header course-list-no-left-border", &req.params));
        }
        t.push_str(&sortable_th(prefix, "course", course_label, "course-list-course-title-column course-list-column-header course-list-no-left-border", &req.params));
        t.push_str(&sortable_th(prefix, "nickname", "Nickname", "course-list-nickname-column course-list-column-header course-list-no-left-border", &req.params));
        t.push_str(&sortable_th(prefix, "term", "Term", "course-list-term-column course-list-column-header course-list-no-left-border", &req.params));
        t.push_str(&sortable_th(prefix, "enrolled_as", "Enrolled as", "course-list-enrolled-as-column course-list-column-header course-list-no-left-border", &req.params));
        t.push_str(&sortable_th(prefix, "published", "Published", "course-list-published-column course-list-column-header course-list-no-left-border", &req.params));
        t.push_str("</tr></thead>\n<tbody>\n");
        t.push_str(&render_rows(rows, is_current, is_past, show_star));
        t.push_str("</tbody></table></div>\n");
        t
    };

    let (all_title, title, add_course_aria_label) = if shell.k5_user {
        ("All Subjects", "Subjects", "Add a Subject")
    } else {
        ("All Courses", "Courses", "Add a Course")
    };
    let create_btn_html = if show_create_btn {
        format!(
            "    <button type=\"button\" id=\"start_new_course\" class=\"Button element_toggler\" aria-controls=\"new_course_form\" aria-label=\"{add_course_aria_label}\"><i class=\"icon-plus\"></i> {course_label}</button>\n    <div id=\"create_subject_modal_container\"></div>\n"
        )
    } else {
        String::new()
    };
    let mut content = format!(
        "<div class=\"header-bar\">\n  <h1>{all_title}</h1>\n</div>\n<div class=\"ic-Action-header content--hasMarginTop\">\n  <div class=\"ic-Action-header__Secondary\">\n{create_btn_html}  </div>\n</div>\n",
    );
    if current.is_empty() {
        content.push_str("You are not enrolled in any courses.\n");
    } else {
        content.push_str(&render_table("my_courses_table", "cc", &current, true, false));
    }
    if !past.is_empty() {
        content.push_str("<div class=\"content--hasMarginTop\">\n  <h2>Past Enrollments</h2>\n</div>\n");
        content.push_str(&render_table("past_enrollments_table", "pc", &past, false, true));
    }
    if !future.is_empty() {
        content.push_str("<div class=\"content--hasMarginTop\">\n  <h2>Future Enrollments</h2>\n</div>\n");
        content.push_str(&render_table("future_enrollments_table", "fc", &future, false, false));
    }
    if !visible_groups.is_empty() {
        content.push_str("  <div class=\"content--hasMarginTop\">\n    <h2>My Groups</h2>\n  </div>\n  <table\n    id=\"my_groups_table\"\n    class=\"ic-Table ic-Table--bordered course-list-table\"\n  >\n    <thead>\n      <tr>\n        <th scope=\"col\" class=\"course-list-group-column\">Group</th>\n        <th\n          scope=\"col\"\n          class=\"course-list-course-title-column course-list-no-left-border\"\n        >Course</th>\n        <th scope=\"col\" class=\"course-list-term-column course-list-no-left-border\">Term</th>\n      </tr>\n    </thead>\n    <tbody>\n");
        for (gid, name, ctx_name, term) in &visible_groups {
            let name = html_escape(name.as_deref().unwrap_or_default());
            content.push_str(&format!(
                "        <tr>\n          <td>\n            <a href=/groups/{gid}>\n              <span class=\"name\" title=\"{name}\">\n                {name}\n              </span>\n            </a>\n          </td>\n          <td class=\"course-list-no-left-border\">\n            <span class=\"name\">{}</span>\n          </td>\n          <td class=\"course-list-no-left-border\">\n{}          </td>\n        </tr>\n",
                html_escape(ctx_name.as_deref().unwrap_or_default()),
                term.as_deref().map(|t| format!("              {}\n", html_escape(t))).unwrap_or_default(),
            ));
        }
        content.push_str("    </tbody>\n  </table>\n");
    }

    let mut env = Map::new();
    env.insert(
        "CREATE_COURSES_PERMISSIONS".into(),
        json!({
            "PERMISSION": can_create_sym,
            "RESTRICT_TO_MCC_ACCOUNT": restrict_to_mcc,
            "VIEWABLE_ACCOUNT_IDS": Value::Null,
        }),
    );

    let head_extra = match cdb::user_feed_uuid(pool, me).await? {
        Some(u) => format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Course Announcements Atom Feed\" href=\"/feeds/users/user_{u}.atom\" />"
        ),
        None => String::new(),
    };

    let mut css_bundles = vec!["context_list", "course_list"];
    if shell.k5_user {
        css_bundles.push("k5_theme");
        // `mobile_device?` is false: the shell hands mobile requests to Rails
        if !shell.k5_classic_font && !shell.flag(Owner::User, "use_dyslexic_font") {
            css_bundles.push("k5_font");
        }
    }
    let page = Page {
        title: Some(title.into()),
        js_bundles: vec!["course_list", "courses"],
        css_bundles,
        env,
        content,
        right_side: Some(String::new()),
        head_extra,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

// ============================================================================
// GET /courses/:course_id/confirm_action (`courses#confirm_action`, 1 req)
// ============================================================================

async fn confirm_action_page(req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let cid = parse_course_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    let ctx = CourseShell::load(&req, &shell, cid, CONFIRM_ACTION_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = cdb::course_by_id(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    let default_ev = if matches!(course.workflow_state.as_str(), "claimed" | "created" | "completed") {
        "delete"
    } else {
        "conclude"
    };
    let event = req.params.get("event").filter(|s| !s.is_empty()).unwrap_or(default_ev);
    let perm_name = match event {
        "offer" | "claim" => "manage_courses_publish",
        "conclude" | "complete" => "manage_courses_conclude",
        "delete" | "undelete" => "delete",
        _ => return Err(Fallback("confirm_action unknown event")),
    };
    if !ctx.can(perm_name) {
        // `render_unauthorized_action`
        let public = course.is_public.unwrap_or(false).then(|| course.name.clone().unwrap_or_default());
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req, &shell, &headers, Box::new(move |p| ctx.page(p)), public.as_deref(), None, false,
        )
        .await;
    }

    let base_url = req.base_url();
    let content = if event == "delete" {
        format!(
            "<div style=\"margin: 10px auto; width: 600px;\">\n  <h1>Confirm Course Deletion</h1>\n  Are you sure you want to delete this course? Once it is deleted, students and teachers will no longer have access to it. If you just want to remove it from the course drop-down menu, you should <a href=\"/courses/{cid}/confirm_action?event=conclude\">conclude the course instead</a>.\n  If you do not have permission to conclude the course, you can <a href=\"{base_url}/courses/{cid}/settings\">change the course end date</a>, or ask your administrator to conclude the course. \n  <form action=\"/courses/{cid}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"delete\" autocomplete=\"off\" />\n    <input type=\"hidden\" name=\"event\" value=\"delete\"/>\n    <div class=\"form-actions\">\n      <a href=\"{base_url}/courses/{cid}/settings\" class=\"btn\">Cancel</a>\n      <button class=\"btn btn-danger\" type=\"submit\">Delete Course</button>\n    </div>\n  </form>\n</div>"
        )
    } else {
        format!(
            "<div style=\"margin: 10px auto; width: 600px;\">\n  <h1>Confirm Conclude Course</h1>\n  <p>Warning: Concluding the course will archive all course content and prevent you from modifying grades.</p>\n  <form action=\"/courses/{cid}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"delete\" autocomplete=\"off\" />\n    <input type=\"hidden\" name=\"event\" value=\"conclude\"/>\n    <div class=\"form-actions\">\n      <a href=\"{base_url}/courses/{cid}/settings\" class=\"btn\">Cancel</a>\n      <button class=\"btn btn-primary\" type=\"submit\">Conclude Course</button>\n    </div>\n  </form>\n</div>"
        )
    };
    let page = ctx.page(Page {
        title: Some("Confirm Action".into()),
        crumbs: vec![Crumb::text("Confirmation")],
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// GET /courses/:course_id/users/prior (`context#prior_users`, 1 req)
// ============================================================================

async fn prior_users_page(req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let cid = parse_course_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    let ctx = CourseShell::load(&req, &shell, cid, PRIOR_USERS_RIGHTS).await?;
    // `authorized_action` with a list grants on any of them
    if !(ctx.can("manage_students") || ctx.can("allow_course_admin_actions") || ctx.can("read_prior_roster")) {
        let pool = req.ctx.app.db.default_pool();
        let course = cdb::course_by_id(pool, cid).await?.ok_or(Fallback("course not found"))?;
        let public = course.is_public.unwrap_or(false).then(|| course.name.clone().unwrap_or_default());
        // `page_has_instui_topnav`
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req, &shell, &headers, Box::new(move |p| ctx.page(p)), public.as_deref(), None, true,
        )
        .await;
    }
    let pool = req.ctx.app.db.default_pool();
    if cdb::course_prior_users_count(pool, cid).await? > 0 {
        return Err(Fallback("prior_users non-empty list"));
    }

    let content = concat!(
        "<h1>Prior Users</h1>\n",
        "<table id=\"users\">\n",
        "  <thead>\n",
        "    <tr>\n",
        "      <th scope=\"col\">Name</th>\n",
        "      <th scope=\"col\">Type</th>\n",
        "      <th scope=\"col\">Total</th>\n",
        "    </tr>\n",
        "  </thead>\n",
        "  <tbody>\n",
        "  </tbody>\n",
        "</table>",
    )
    .to_string();
    let right = format!(
        "<a href=\"/courses/{cid}/users\" class=\"btn button-sidebar-wide\">\n  <i class=\"icon-arrow-left\"></i>\n  Back to People\n</a>"
    );
    let page = ctx.page(Page {
        title: Some("Prior Users".into()),
        js_bundles: vec!["context_prior_users"],
        css_bundles: vec!["prior_users"],
        crumbs: vec![
            Crumb::link("People", format!("/courses/{cid}/users")),
            Crumb::text("Prior Users"),
        ],
        active_tab: Some("people"),
        instui_topnav: true,
        content,
        right_side: Some(right),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// GET /courses/:course_id/user_services (`context#roster_user_services`, 1 req)
// ============================================================================

async fn course_user_services_page(req: Req, raw_course: String) -> Result<Response, Fallback> {
    let cid = parse_course_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    let ctx = CourseShell::load(&req, &shell, cid, &["read_roster"]).await?;
    if !ctx.can("read_roster") {
        return Err(Fallback("roster_user_services not authorized"));
    }
    let pool = req.ctx.app.db.default_pool();
    if cdb::course_has_user_services(pool, cid, shell.user.id).await? {
        return Err(Fallback("roster_user_services non-empty"));
    }

    let right = format!(
        "<div class=\"rs-margin-bottom\">\n  <a class=\"btn button-sidebar-wide\" href=\"/courses/{cid}/users\"><i class=\"icon-arrow-left\"></i> Back to Roster</a>\n</div>\n<h2>Service Types</h2>\n<div>\n  <ul class=\"service_types\">\n  </ul>\n</div>"
    );
    let content = concat!(
        "<style>\n",
        ".service_types { font-size: 1.2em; font-weight: bold; }\n",
        ".service_types li { line-height: 2.2em; }\n",
        ".service_types li img { vertical-align: middle; }\n",
        ".user_list { padding-left: 30px; margin-top: 10px; margin-bottom: 20px; }\n",
        ".user_list li { font-size: 1.1em; line-height: 1.5em; }\n",
        ".service_count { font-size: 0.8em; color: #888; }\n",
        ".user_list .current_user { font-weight: bold; }\n",
        ".service_type { margin-bottom: 0; }\n",
        ".short_description { padding-left: 30px; font-size: 0.8em; max-width: 500px; }\n",
        ".service_type img { vertical-align: middle; padding-right: 5px; }\n",
        "</style>\n",
        "<h1>Registered Services</h1>\n",
        "<a href=\"/profile/settings\" class=\"profile_url\" style=\"display: none;\">&nbsp;</a>\n",
        "<p>If other members choose, they can let you see which outside services they've linked to their Canvas account.  This can make it easier to coordinate group projects and also link up outside of class.</p>\n",
        "<p>You haven't linked your user profile to any external services.  You can link your Canvas account to services like X.com.</p>\n",
        "<p><a href=\"/profile/settings#registered_web_services\" class=\"btn btn-primary\"><i class=\"icon-link\"></i> Link web services to my account</a></p>",
    )
    .to_string();
    let _ = (Settings::default(), TAB_PEOPLE);
    let page = ctx.page(Page {
        title: Some("Registered Services".into()),
        crumbs: vec![
            Crumb::link("People", format!("/courses/{cid}/users")),
            Crumb::link("Registered Services", format!("/courses/{cid}/user_services")),
        ],
        active_tab: Some("people"),
        instui_topnav: true,
        content,
        right_side: Some(right),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// Classic empty-modules home view HTML renderer (`_content_next.html.erb`, @modules = [])
// ============================================================================

#[allow(dead_code)]
struct ClassicEmptyModulesArgs<'a> {
    cid: i64,
    course_name: &'a str,
    abs_ctx_url: &'a str,
    base_url: &'a str,
    me: i64,
    is_student: bool,
    can_add: bool,
    can_edit: bool,
    can_delete: bool,
    can_view: bool,
    can_view_grades: bool,
    can_direct_share: bool,
    can_manage_speed_grader: bool,
    can_add_assignments: bool,
    instui_header: bool,
    additional_speedgrader_links: bool,
    peer_review_alloc: bool,
    feature_teacher_mod_sel: bool,
    modules_perf_active: bool,
    csrf_token: Option<&'a str>,
    img_min_score: &'a str,
    img_must_view: &'a str,
    img_text_entry: &'a str,
    img_blank: &'a str,
    default_new_tab: bool,
    wiki_pages: &'a [(i64, String)],
    folders: &'a [(i64, String, Option<i64>)],
    quizzes: &'a [(i64, String, String)],
    asg_groups: &'a [(i64, String)],
    asgs: &'a [(i64, String, i64)],
    discussions: &'a [(i64, String)],
}

#[allow(dead_code)]
const MODULES_KEYBOARD_NAV_HTML: &str = r#"<ul class="navigation_list" tabindex="-1">
<li><span class="keycode">Up</span><span class="colon">:</span><span class="description">Previous Module/Item</span></li>
<li><span class="keycode">Down</span><span class="colon">:</span><span class="description">Next Module/Item</span></li>
<li><span class="keycode">Space</span><span class="colon">:</span><span class="description">Move Module/Item</span></li>
<li><span class="keycode">j</span><span class="colon">:</span><span class="description">Previous Module/Item</span></li>
<li><span class="keycode">k</span><span class="colon">:</span><span class="description">Next Module/Item</span></li>
<li><span class="keycode">e</span><span class="colon">:</span><span class="description">Edit Module/Item</span></li>
<li><span class="keycode">d</span><span class="colon">:</span><span class="description">Delete Current Module/Item</span></li>
<li><span class="keycode">i</span><span class="colon">:</span><span class="description">Increase Indent</span></li>
<li><span class="keycode">o</span><span class="colon">:</span><span class="description">Decrease Indent</span></li>
<li><span class="keycode">n</span><span class="colon">:</span><span class="description">New Module</span></li>
</ul>"#;

#[allow(dead_code)]
fn render_classic_empty_modules_html(a: &ClassicEmptyModulesArgs<'_>) -> String {
    let mut html = String::with_capacity(12_288);
    let cid = a.cid;
    let abs_ctx_url = a.abs_ctx_url;

    if a.can_edit {
        html.push_str(
            r##"<div tabindex="0" class="drag_and_drop_warning screenreader-only">Warning: For improved accessibility in reordering Modules (or Module items), please use the Move To Dialog option found in the menu.</div>"##,
        );
    }

    if a.instui_header {
        let header_props = json!({
            "title": "Modules",
            "viewProgress": {
                "label": "View Progress",
                "url": format!("/courses/{cid}/modules/progressions"),
                "visible": a.can_view_grades,
            },
            "publishMenu": {
                "courseId": cid,
                "runningProgressId": Value::Null,
                "disabled": true,
                "visible": a.can_edit,
            },
            "addModule": {
                "label": "Add Module",
                "visible": a.can_add,
            },
            "moreMenu": {
                "label": "Modules Settings",
                "menuTools": { "items": [], "visible": false },
                "exportCourseContent": {
                    "label": "Export Course Content",
                    "url": format!("{abs_ctx_url}/start_offline_web_export"),
                    "visible": serde_json::Value::Null,
                },
            },
            "lastExport": {
                "label": "Last Export: ",
                "url": format!("{abs_ctx_url}/offline_web_exports"),
                "date": Value::Null,
                "visible": false,
            },
        });
        let props_json = serde_json::to_string(&header_props).unwrap_or_else(|_| "{}".into());
        html.push_str(&format!(
            "<div id=\"context-modules-header-root\" data-props='{}'></div>\n",
            props_json.replace('\'', "&#39;")
        ));
    } else {
        html.push_str(&format!(
            r##"<div class="screenreader-only">{}</div><h2 class="context-modules-title screenreader-only">Course Modules</h2>"##,
            html_escape(a.course_name)
        ));
        html.push_str(r##"<div class="header-bar"><div class="header-bar-right header-bar__module-layout"><div class="header-bar-right__buttons">"##);
        html.push_str(&format!(
            r##"<button class="btn" id="expand_collapse_all" aria-expanded="false" data-expand="false" data-url="{abs_ctx_url}/collapse_all_modules" aria-label="Collapse All Modules">Collapse All</button>"##
        ));
        if a.can_view_grades {
            html.push_str(&format!(
                r##"<a class="btn module_progressions_link" href="/courses/{cid}/modules/progressions">View Progress</a>"##
            ));
        }
        if a.can_edit {
            html.push_str(&format!(
                r##"<div id="context-modules-publish-menu" data-course-id="{cid}" data-progress-id="" style="display: inline-block;" data-disabled="true"></div>"##
            ));
        }
        if a.can_add {
            html.push_str(
                r##"<button class="btn btn-primary add_module_link"><i class="icon-plus" role="presentation"></i><span class="screenreader-only">Add</span> Module</button>"##,
            );
        }
        html.push_str("</div></div></div>\n");
    }

    html.push_str(
        r##"<div id="external-tool-mount-point"></div><div id="direct-share-mount-point"></div><div id="differentiated-modules-mount-point"></div><div id="vdd_tooltip_mount"></div>"##,
    );
    html.push_str(r##"<div class="item-group-container" id="context_modules_sortable_container"><div class="module-selector-container">"##);
    if a.can_edit && a.feature_teacher_mod_sel {
        html.push_str(
            r##"<div class="module-selector" id="teacher_module_view_selection"><label for="show_teacher_only_module_id">Teachers View</label><select id="show_teacher_only_module_id" class="module-select" aria-describedby="show_teacher_only_module_id_description"><option value="0" selected=selected>All Modules</option></select><span class="description" id="show_teacher_only_module_id_description">Selected module will be visible to teachers</span></div>"##,
        );
    }
    html.push_str("</div>");

    html.push_str(r##"<div id="no_context_modules_message" style="display:none;">"##);
    if a.can_add {
        html.push_str(r##"<div id="modules_homepage_user_create"></div>"##);
    } else {
        html.push_str("<p>No modules have been defined for this course.</p>");
    }
    html.push_str("</div>");
    html.push_str(&format!(
        r##"<div id="context_modules" aria-label="Course Modules" class="ig-list {}"></div></div>"##,
        if a.can_add || a.can_edit { "editable" } else { "" }
    ));

    // Blank context_module_next template
    html.push_str(&format!(
        r##"<div class="item-group-condensed context_module {} " aria-label="" data-workflow-state="{{{{ workflow_state }}}}" data-module-url="{abs_ctx_url}/modules/{{{{ id }}}}" data-module-id="{{{{ id }}}}" id="context_module_blank" style="display: none;"><a id="module_"></a><div class="ig-header header" id=""><span class="sortable-handle reorder_module_link" title="Drag to reorder modules" style="display: none;"><i aria-hidden="true" class="icon-drag-handle"></i></span><h2 class='screenreader-only'>&nbsp;</h2><span role="button" tabindex="0" href="{abs_ctx_url}/modules/{{{{ id }}}}/collapse" class="ig-header-title collapse_module_link ellipsis" aria-controls="context_module_content_" aria-expanded="true" aria-label="&nbsp; toggle module visibility" title="&nbsp;"><i class="icon-mini-arrow-down"></i><span class="name">&nbsp;</span></span><span role="button" tabindex="0" href="{abs_ctx_url}/modules/{{{{ id }}}}/collapse" class="ig-header-title expand_module_link ellipsis" aria-controls="context_module_content_" aria-expanded="false" aria-label="&nbsp; toggle module visibility" title="&nbsp;"><i class="icon-mini-arrow-right"></i><span class="name ellipsis">&nbsp;</span></span><div class="prerequisites"><div class="prerequisites_message" title='Prerequisites: ' style="display: none;">Prerequisites: </div></div><div class="module_header_items"><div class="ig-header-admin"><div class="requirements_message" data-requirement-type=""></div>"##,
        if a.can_add { "editable_context_module" } else { "" }
    ));
    if a.can_edit {
        html.push_str(r##"<div data-course-id="" data-module-id="" data-published="false" class="module-publish-icon"></div>"##);
    }
    if a.can_add {
        html.push_str(&format!(
            r##"<button aria-label="Add Content to module" rel="{abs_ctx_url}/modules/{{{{ id }}}}/items" class="add_module_item_link Button--icon-action"><i class="icon-plus"></i><span class="screenreader-only">Add Content to module</span></button>"##
        ));
    }
    if a.can_view || a.can_direct_share {
        html.push_str(r##"<button class="Button--icon-action al-trigger" aria-label="Manage module" aria-haspopup="false"><i class="icon-more" aria-hidden="true"></i></button><ul class="al-options">"##);
        if a.can_edit {
            html.push_str(&format!(
                r##"<li role="presentation"><a href="{abs_ctx_url}/modules/{{{{ id }}}}" class="icon-edit edit_module_link" title="Edit">Edit</a></li><li role="presentation" class="move-contents-container" style="display:none;"><a href="#{{{{ id }}}}" class="move_module_contents_link icon-move-down" title="Move module contents">Move Contents...</a></li><li role="presentation"><a href="#{{{{ id }}}}" class="move_module_link icon-updown" title="Move this module">Move Module...</a></li><li role="presentation"><a href="#{{{{ id }}}}" class="assign_module_link icon-permissions" title="Assign this module">Assign To...</a></li>"##
            ));
        }
        if a.can_delete {
            html.push_str(&format!(
                r##"<li role="presentation"><a href="{abs_ctx_url}/modules/{{{{ id }}}}" class="delete_module_link icon-trash" title="Delete this module">Delete</a></li>"##
            ));
        }
        if a.can_add {
            html.push_str(&format!(
                r##"<li role="presentation" class="duplicate_module_menu_item"><a href="/api/v1{abs_ctx_url}/modules/{{{{ id }}}}/duplicate" class="duplicate_module_link icon-copy-course" aria-label="Duplicate module" title="Duplicate this module">Duplicate</a></li>"##
            ));
        }
        if a.can_direct_share {
            html.push_str(r##"<li role="presentation"><a href="#" class="module_send_to icon-user" aria-label="Send this module to another user..." title="Send this module to another user...">Send To...</a></li><li role="presentation"><a href="#" class="module_copy_to icon-duplicate" aria-label="Copy this module to a course..." title="Copy this module to a course...">Copy To...</a></li>"##);
        }
        html.push_str("</ul>");
    }
    html.push_str(r##"<span style="display: none;"><span class="name"></span><span class="id"></span><span class="publish_final_grade">&nbsp;</span><span class="require_sequential_progress"></span></span></div>"##);
    if a.can_edit {
        html.push_str(r##"<div class="view_assign"></div>"##);
    }
    html.push_str(r##"</div></div><div class="content" id="context_module_content_">"##);
    if !a.modules_perf_active {
        html.push_str(&format!(
            r##"<ul class="ig-list items context_module_items {}"></ul>"##,
            if a.can_view { "manageable" } else { "" }
        ));
    }
    html.push_str(r##"<div class='module_dnd' data-context-module-id=""></div><div class="footer"><div class="progression_container"><a href="#" class="progression_details_link" title="See Student Progress for this Module" style="display: none;"><span class="progression_started"><span class="progression_started_count">0</span> In Progress</span> <span class="progression_complete"><span class="progression_complete_count">0</span> Complete</span></a><div class="unlock_details" style="display: none;"><div class="unlock_at" style="display: none;">&nbsp;</div>Will unlock <span class="displayed_unlock_at">&nbsp;</span></div></div><!-- progression_container --></div><!-- footer --></div></div>"##);

    // Blank module_item_next template
    html.push_str(&format!(
        r##"<li id="context_module_item_blank" style="display: none;" class="context_module_item{} indent_0 _requirement"><div class="ig-row  {} no-estimated-duration"><div aria-hidden="true" class="ig-handle"><span class="draggable-handle move_item_link" title="Drag to reorder or move item to another module"><i class="icon-drag-handle" aria-hidden="true"></i></span></div><span class="type_icon" title="" role="none"><span class="screenreader-only"></span><span class="ig-type-icon" aria-hidden="true"><i class="icon-document"></i><i class="icon-paperclip"></i><i class="icon-discussion"></i><i class="icon-assignment"></i><i class="icon-quiz"></i><i class="icon-quiz icon-Solid"></i><i class="icon-link"></i><img id="mc_icon" src="/images/icons/mc-assignment-unpub-v2.svg" alt="Mastery Connect" style="display: none; width: 1rem; height: 1rem;"/></span></span><div class="ig-info"><div class="module-item-title"><span class="item_name"><a title="" class="ig-title title item_link" href="{abs_ctx_url}/modules/items/{{{{ id }}}}" aria-describedby="module-item-{{{{ id }}}}-details"></a><span title="" class="title locked_title"></span><span class="points_possible" style="display: none;">&nbsp;</span><span class="requirement" style="display: none;">&nbsp;</span><span class="completion_requirement" style="display: none;">&nbsp;</span><span class="position" style="display: none;"></span><span class="url" style="display: none;"></span><span class="new_tab" style="display: none;">{}</span><span class="estimated_duration_minutes" style="display: none;"></span><span class="can_set_estimated_duration" style="display: none;"></span></span></div><div class="module_item_icons nobr"><!-- dead code? --><span class="criterion "><span class="min_score" style="display: none;">&nbsp;</span><span class="min_percentage" style="display: none;">&nbsp;</span><span class="criterion_type" style="display: none;">&nbsp;</span></span><!-- /dead code --><span class="type" style="display: none;">&nbsp;</span><span class="id" style="display: none;">&nbsp;</span><span class="graded" style="display: none;">0</span></div><div id="module-item-{{{{ id }}}}-details" class="ig-details"><div id="module-item-{{{{ id }}}}-due-date" class="due_date_display ig-details__item"></div>"##,
        if a.is_student { " student-view" } else { "" },
        if a.is_student { "student-view" } else { "" },
        if a.can_view { "0" } else { "" },
    ));
    if !a.is_student {
        html.push_str(r##"<div id="module-item-{{ id }}-points" class="points_possible_display ig-details__item"></div>"##);
        if a.peer_review_alloc {
            html.push_str(r##"<div class="peer-review-info-container" id="module_teacher_peer_review_info_{{ content_id }}_{{ context_module_id }}" style="display: none;"></div>"##);
        }
    }
    html.push_str(r##"<div id="module-item-{{ id }}-requirement" class="requirement-description ig-details__item"><span class="completion_requirement"><span class="requirement_type min_score_requirement"><span class="unfulfilled">Score at least <span class="min_score">&nbsp;</span><span class="screenreader-only">Must score at least <span class="min_score">&nbsp;</span> to complete this module item</span></span><span class="fulfilled">Scored at least <span class="min_score">&nbsp;</span><span class="screenreader-only">Module item has been completed by scoring at least <span class="min_score">&nbsp;</span></span></span></span><span class="requirement_type min_percentage_requirement"><span class="unfulfilled">Score at least <span class="min_percentage">&nbsp;</span>%<span class="screenreader-only">Must score at least <span class="min_percentage">&nbsp;</span>% to complete this module item</span></span><span class="fulfilled">Scored at least <span class="min_percentage">&nbsp;</span>%<span class="screenreader-only">Module item has been completed by scoring at least <span class="min_percentage">&nbsp;</span>%</span></span></span><span class="requirement_type must_view_requirement"><span class="unfulfilled">View<span class="screenreader-only">Must view in order to complete this module item</span></span><span class="fulfilled">Viewed<span class="screenreader-only">Module item has been viewed and is complete</span></span></span><span class="requirement_type must_mark_done_requirement"><span class="unfulfilled">Mark done<span class="screenreader-only">Must mark this module item done in order to complete</span></span><span class="fulfilled">Marked done<span class="screenreader-only">Module item marked as done and is complete</span></span></span><span class="requirement_type must_contribute_requirement"><span class="unfulfilled">Contribute<span class="screenreader-only">Must contribute to this module item to complete it</span></span><span class="fulfilled">Contributed<span class="screenreader-only">Contributed to this module item and is complete</span></span></span><span class="requirement_type must_submit_requirement"><span class="unfulfilled">Submit<span class="screenreader-only">Must submit this module item to complete it</span></span><span class="fulfilled">Submitted<span class="screenreader-only">Module item submitted and is complete</span></span></span></span></div><!-- requirement description end --><div class="estimated_duration_display ig-details__item"></div><div class="mc_objectives ig-details__item"></div></div></div>"##);
    if !a.can_view {
        html.push_str(r##"<div class="module-item-status-icon"></div>"##);
    }
    html.push_str(r##"<div class="ig-admin"><span data-module-item-id="" data-module-type="" data-content-id="" class="lock-icon"></span><span data-module-item-name="" data-module-type="" data-content-id="" data-id="" data-course-id="" data-module-id="" data-module-item-id="" data-assignment-id="" data-is-cyoeable="" data-published="" data-publishable="true" data-unpublishable="true" data-publish-at="" data-publish-title="" title="" data-tooltip class="publish-icon unpublished"><i class="icon-unpublished"></i></span><div class="inline-block cog-menu-container"><a class="al-trigger al-trigger-gray" role="button" tabindex="0"><i class="icon-more" aria-hidden="true"></i><span class="screenreader-only">Manage item</span></a><ul class="al-options">"##);
    if a.additional_speedgrader_links {
        html.push_str(&format!(
            r##"<li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="edit_item_link edit_link" title="Edit item details"><i class='icon-edit'></i> Edit</a></li>"##
        ));
        if a.can_manage_speed_grader {
            html.push_str(&format!(
                r##"<li id="speed-grader-container-blank" role='presentation' class="speed-grader-link-container hidden"><a href="{abs_ctx_url}/gradebook/speed_grader?assignment_id={{{{ assignment_id }}}}" target="_blank" rel="noopener" title="SpeedGrader"><i class='icon-speed-grader'></i> SpeedGrader</a></li>"##
            ));
        }
        html.push_str(&format!(
            r##"<li class="assign-to-option hidden" role="presentation"><a class="module-item-assign-to-link" href="#{{{{ id }}}}" title="Assign this module"><span class="assign-to-link-resources" translate="no" data-item-id="" data-item-name="" data-item-type="" data-item-context-id="" data-item-content-id="" data-item-has-assignment="" data-item-has-assignment-checkpoint=""></span><i class='icon-permissions'></i> Assign To...</a></li><li class="dupe-option" role="presentation"><a href="/api/v1{abs_ctx_url}/modules/items/{{{{ id }}}}/duplicate" class="duplicate_item_link" title="Duplicate Item"><i class='icon-copy-course'></i> Duplicate</a></li><li role="presentation"><a href="#{{{{ id }}}}" aria-label="Move this item" class="move_module_item_link" title="Move this item"><i class='icon-updown'></i> Move to...</a></li><li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="outdent_item_link" title="Decrease indent"><i class='icon-arrow-left'></i> Decrease indent</a></li><li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="indent_item_link" title="Increase indent"><i class='icon-arrow-right'></i> Increase indent</a></li>"##
        ));
        if a.can_direct_share {
            html.push_str(r##"<li role="presentation"><a href="#" class="module_item_send_to" data-content-id="" data-content-type="" title="Send this module item to another user..." aria-label="Send this module item to another user..."><i class='icon-user'></i> Send To...</a></li><li role="presentation"><a href="#" class="module_item_copy_to" data-select-id="" data-select-class="" title="Copy this module item to a course..." aria-label="Copy this module item to a course..."><i class='icon-duplicate'></i> Copy To...</a></li>"##);
        }
        html.push_str(&format!(
            r##"<li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="delete_item_link delete_link" title="Remove this item from the module"><i class="icon-trash"></i> Remove</a></li>"##
        ));
    } else {
        html.push_str(&format!(
            r##"<li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="edit_item_link edit_link" title="Edit item details"><i class='icon-edit'></i> Edit</a></li><li role="presentation"><a href="#{{{{ id }}}}" aria-label="Move this item" class="move_module_item_link icon-updown" title="Move this item">Move to...</a></li><li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="outdent_item_link" title="Decrease indent"><i class='icon-arrow-left'></i> Decrease indent</a></li><li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="indent_item_link" title="Increase indent"><i class='icon-arrow-right'></i> Increase indent</a></li><li class="dupe-option" role="presentation"><a href="/api/v1{abs_ctx_url}/modules/items/{{{{ id }}}}/duplicate" class="duplicate_item_link" title="Duplicate Item"><i class='icon-copy-course'></i> Duplicate</a></li><li role="presentation"><a href="{abs_ctx_url}/modules/items/{{{{ id }}}}" class="delete_item_link delete_link" title="Remove this item from the module"><i class="icon-trash"></i> Remove</a></li>"##
        ));
        if a.can_direct_share {
            html.push_str(r##"<li role="presentation"><a href="#" class="module_item_send_to" data-content-id="" data-content-type="" title="Send this module item to another user..." aria-label="Send this module item to another user..."><i class='icon-user'></i> Send To...</a></li><li role="presentation"><a href="#" class="module_item_copy_to" data-select-id="" data-select-class="" title="Copy this module item to a course..." aria-label="Copy this module item to a course..."><i class='icon-duplicate'></i> Copy To...</a></li>"##);
        }
    }
    html.push_str("</ul></div></div></div></li>");

    // Select content dialog + edit item dialog + add prerequisite dialog
    if a.can_add || a.can_edit {
        let checked_nt = if a.default_new_tab { "checked" } else { "" };
        html.push_str(&format!(
            r##"<div id="select_context_content_dialog" style="display: none;"><div style="margin-bottom: 5px; "><a href="{abs_ctx_url}/external_tools/%7B%7B%20id%20%7D%7D/resource_selection" id="select_content_resource_selection_url" style="display: none;">&nbsp;</a>Add <select style="margin-bottom: 0px" id="add_module_item_select" aria-label="Select the type of content to add."><option value="assignment">Assignment</option><option value="quiz">Quiz</option><option value="attachment">File</option><option value="wiki_page">Page</option><option value="discussion_topic">Discussion</option><option value="context_module_sub_header" class="context_module_content">Text Header</option><option value="external_url" class="context_module_content">External URL</option><option value="context_external_tool" class="context_module_content">External Tool</option></select> to <span class="holder_name">module</span></div>"##
        ));
        html.push_str(r##"<div id="context_module_sub_headers_select" class="module_item_option"><div style="font-size: 0.8em;">Type the text you'd like to add as a <span class="holder_type">module</span> sub-header</div><table><tr><td><label for="sub_header_title">Header:</label></td><td><input type="text" name="title" id="sub_header_title" style="width: 200px;"/></td></tr></table></div>"##);
        html.push_str(&format!(
            r##"<div id="external_urls_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-link"></i>Enter a URL and page name to add a link to any website URL to this <span class="holder_type">module</span>.</div><table><tr><td><label for="content_tag_create_url">URL:</label></td><td><input type="text" name="url" id="content_tag_create_url" style="width: 200px;"/><div id="content_tag_services"></div></td></tr><tr class='select_item_name'><td><label for="content_tag_create_title">Page Name:</label></td><td><input type="text" name="title" id="content_tag_create_title" style="width: 120px;"/></td></tr><tr><td colspan="2"><input type="checkbox" name="new_tab" id="external_url_create_new_tab" {checked_nt} /><label for="external_url_create_new_tab">Load in a new tab</label></td></tr></table></div>"##
        ));
        html.push_str(&format!(
            r##"<div id="context_external_tools_select" class="module_item_option"><div style="font-size: 0.8em;" role="alert"><i class="icon-link"></i>Select a tool from the list below, or enter a URL for an external tool you already know is configured with Basic LTI to add a link to it to this <span class="holder_type">module</span>.</div><a href="/api/v1{abs_ctx_url}/lti_apps/launch_definitions?per_page=100&amp;placements%5B%5D=link_selection&amp;placements%5B%5D=resource_selection" class="external_tools_url" style="display: none;">&nbsp;</a><input type="hidden" name="custom_params" id="external_tool_create_custom_params" /><input type="hidden" name="assignment_id" id="external_tool_create_assignment_id" /><input type="hidden" name="iframe_width" id="external_tool_create_iframe_width"/><input type="hidden" name="iframe_height" id="external_tool_create_iframe_height"/><input type="hidden" name="line_item" id="external_tool_create_line_item"/><input type="hidden" name="description" id="external_tool_create_description"/><input type="hidden" name="available" id="external_tool_create_available"/><input type="hidden" name="submission" id="external_tool_create_submission"/><input type="hidden" id="external_tool_create_preserve_existing_assignment_name" /><table><tr><td colspan="2"><ul class="tools" style="max-height: 250px; overflow: auto;"><li class="message" style="margin: 10px 0;">Loading...</li><li class="tool" style="display: none;"><a href="#" class="name"></a><div class="description"></div></li></ul></td></tr><tr><td><label for="external_tool_create_url">URL:</label></td><td><input type="text" name="url" id="external_tool_create_url" style="width: 200px;"/><div class="domain_message" style="font-size: 0.8em; display: none;">to use this tool the domain must match <span class="domain">&nbsp;</span></div></td></tr><tr class='select_item_name'><td><label for="external_tool_create_title">Page Name:</label></td><td><input type="text" name="title" id="external_tool_create_title" style="width: 120px;"/></td></tr><tr><td colspan="2"><input type="checkbox" name="new_tab" id="external_tool_create_new_tab" {checked_nt} /><label for="external_tool_create_new_tab">Load in a new tab</label></td></tr></table></div>"##
        ));
        html.push_str(r##"<div id="wiki_pages_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-document"></i>Select the page you want to associate with this <span class="holder_type">module</span>, or add a new page by selecting "Create Page".</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="Select the page you want to associate, or add a new page by selecting &quot;Create Page&quot;." multiple><option value="new">[ Create Page ]</option>"##);
        for (id, title) in a.wiki_pages {
            html.push_str(&format!(r##"<option value="{id}">{}</option>"##, html_escape(title)));
        }
        html.push_str(&format!(
            r##"</select></div><div class="new" style="margin-top: 5px;">Page Name:<input type="text" name="wiki_page[title]" class="item_title" aria-label="Page Name:"/><a href="{}/api/v1{abs_ctx_url}/pages" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##,
            a.base_url
        ));
        html.push_str(&format!(
            r##"<div id="attachments_select" class="module_item_option"><div style="font-size: 0.8em;" id="file_select_label"><i class="icon-paperclip" aria-hidden="true"></i>Select the files you want to associate with this <span class="holder_type">module</span>, or add files by selecting "Create File(s)".</div><div style="margin-top: 5px;"><div id="module_item_select_file"></div></div><div class="new" style="margin-top: 5px;"><table><tr><td>Files:</td><td style="width:100%;"><div id="module_attachment_upload_form"></div><div id="module_attachment_upload_progress" style="display: none"></div></td></tr><tr><td><a href="{abs_ctx_url}/files.text" style="display: none;" class="add_item_url">&nbsp;</a>Folder:</td><td><select name="attachment[folder_id]" id="attachment_folder_id">"##
        ));
        let mut sub_by_parent: HashMap<i64, Vec<&(i64, String, Option<i64>)>> = HashMap::new();
        for f in a.folders {
            if let Some(pid) = f.2 {
                sub_by_parent.entry(pid).or_default().push(f);
            }
        }
        for f in a.folders.iter().filter(|f| f.2.is_none()) {
            html.push_str(&format!(r##"<option value="{}">{}</option>"##, f.0, html_escape(&f.1)));
            if let Some(children) = sub_by_parent.get(&f.0) {
                for ch in children {
                    html.push_str(&format!(
                        r##"<option value="{}">&nbsp;&nbsp;&nbsp;- {}</option>"##,
                        ch.0,
                        html_escape(&ch.1)
                    ));
                }
            }
        }
        html.push_str("</select></td></tr></table></div></div>");
        let has_classic = a.quizzes.iter().any(|(_, _, t)| t == "quiz");
        let has_lti = a.quizzes.iter().any(|(_, _, t)| t == "assignment");
        let both_q = has_classic && has_lti;
        html.push_str(r##"<div id="quizs_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-quiz"></i>Select the quiz you want to associate with this <span class="holder_type">module</span>, or add a new one by selecting "Create Quiz".</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="Select the quiz you want to associate, or add a new one by selecting &quot;Create Quiz&quot;." multiple>"##);
        if a.can_add_assignments {
            html.push_str(r##"<option value="new">[ Create Quiz ]</option>"##);
        }
        for (id, title, qtype) in a.quizzes {
            let lbl = if both_q && qtype == "quiz" {
                format!("{title} (classic)")
            } else {
                title.clone()
            };
            html.push_str(&format!(
                r##"<option value="{qtype}_{id}">{}</option>"##,
                html_escape(&lbl)
            ));
        }
        html.push_str(r##"</select></div><div class="new" style="margin-top: 5px;"><input type="hidden" name="quiz[quiz_type]" value="assignment" /><table><tr><td>Quiz Name:</td><td><input type="text" name="quiz[title]" class="item_title" aria-label="Quiz Name:"/></td></tr><tr><td>Group:</td><td><select name="quiz[assignment_group_id]" aria-label="Group:">"##);
        if a.asg_groups.is_empty() {
            html.push_str(r##"<option value="">Assignments</option>"##);
        } else {
            for (gid, gname) in a.asg_groups {
                html.push_str(&format!(r##"<option value="{gid}">{}</option>"##, html_escape(gname)));
            }
        }
        html.push_str(&format!(
            r##"</select></td></tr></table><a href="{abs_ctx_url}/quizzes" style="display: none;" class="add_item_url">&nbsp;</a><a href="{abs_ctx_url}/assignments" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##
        ));
        let mut asgs_by_group: HashMap<i64, Vec<&(i64, String, i64)>> = HashMap::new();
        for asg in a.asgs {
            asgs_by_group.entry(asg.2).or_default().push(asg);
        }
        html.push_str(r##"<div id="assignments_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-assignment"></i>Select the assignment you want to associate with this <span class="holder_type">module</span>, or add an assignment by selecting "Create Assignment".</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="Select the assignment you want to associate, or add an assignment by selecting &quot;Create Assignment&quot;." multiple>"##);
        if a.can_add_assignments {
            html.push_str(r##"<option value="new">[ Create Assignment ]</option>"##);
        }
        for (gid, gname) in a.asg_groups {
            html.push_str(&format!(r##"<optgroup label="{}">"##, html_escape(gname)));
            if let Some(list) = asgs_by_group.get(gid) {
                for (aid, atitle, _) in list.iter().take(500) {
                    html.push_str(&format!(r##"<option value="{aid}">{}</option>"##, html_escape(atitle)));
                }
            }
            html.push_str("</optgroup>");
        }
        html.push_str(&format!(
            r##"</select></div><div class="new" style="margin-top: 5px;">Assignment Name:<input type="text" name="assignment[title]" class="item_title" style="margin-bottom: 5px;" aria-label="Assignment Name:"/><a href="{abs_ctx_url}/assignments" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##
        ));
        html.push_str(r##"<div id="discussion_topics_select" class="module_item_option"><div style="font-size: 0.8em;"><i class="icon-discussion"></i>Select the topic you want to associate with this <span class="holder_type">module</span>, or add a topic by selecting "Create Topic".</div><div style="margin-top: 5px;"><select class="module_item_select mathjax_ignore" aria-label="Select the topic you want to associate, or add a topic by selecting &quot;Create Topic&quot;." multiple><option value="new">[ Create Topic ]</option>"##);
        for (did, dtitle) in a.discussions {
            html.push_str(&format!(r##"<option value="{did}">{}</option>"##, html_escape(dtitle)));
        }
        html.push_str(&format!(
            r##"</select></div><div class="new" style="margin-top: 5px;">Topic Name:<input type="text" name="title" class="item_title" aria-label="Topic Name:" /><input type="hidden" name="published" value="false"/><a href="/api/v1{abs_ctx_url}/discussion_topics" style="display: none;" class="add_item_url">&nbsp;</a></div></div>"##
        ));
        html.push_str(r##"<div class="context_module_content">Indentation:<select name="content_tag[indent]" id="content_tag_indent" aria-label="Indentation:"><option value="0">Don't Indent</option><option value="1">Indent 1 Level</option><option value="2">Indent 2 levels</option><option value="3">Indent 3 levels</option></select></div><div class="button-container"><button type="button" class="cancel_button btn">Cancel</button><button type="button" class="add_item_button btn btn-primary">Add Item</button></div></div>"##);

        let csrf_input = match a.csrf_token {
            Some(tok) => format!(
                r##"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"##,
                html_escape(tok)
            ),
            None => String::new(),
        };
        html.push_str(&format!(
            r##"<div id="edit_item_dialog" style="display: none;"><form id="edit_item_form" style="margin: 20px 10px;" action="" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="put" autocomplete="off" />{csrf_input}<p tabindex="0"> </p><table class="formtable"><tr><td><label for="content_tag_title">Title:</label></td><td><input style="width: 200px;" type="text" name="content_tag[title]" id="content_tag_title" /></td></tr><tr class="external external_url"><td><label for="content_tag_url">URL:</label></td><td><input style="width: 200px;" type="text" name="content_tag[url]" id="content_tag_url" /></td></tr><tr><td><label for="content_tag_indent_select">Indent:</label></td><td><select name="content_tag[indent]" id="content_tag_indent_select"><option value="0">Don't Indent</option><option value="1">Indent 1 Level</option><option value="2">Indent 2 Levels</option><option value="3">Indent 3 Levels</option></select></td></tr><tr class="external"><td colspan="2"><input name="content_tag[new_tab]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" name="content_tag[new_tab]" id="content_tag_new_tab" /><label for="content_tag_new_tab">Load in a new tab</label></td></tr><tr><td colspan="2"><div class="button-container"><button type="button" class="btn cancel_button">Cancel</button><button type="submit" class="btn btn-primary">Update</button></div></td></tr></table></form><form><table></table></form></div>"##
        ));
        html.push_str(r##"<div id="add_prerequisite_dialog" style="display: none;"><h3>Add Prerequisite to <span class="name">&nbsp;</span></h3><p style="display: none;">Select the type of prerequisite.  Students cannot see a module until all prerequisites are satisfied.<div><label class="screenreader-only" for="prerequisite_type_select">Select type of prerequisite</label><select id="prerequisite_type_select" class="type" style="display: none;"><option value="module">Another Module</option></select></div></p><p class="module_details">Modules are shown in sequential order, so only modules that are above <span class="name">&nbsp;</span> can be set as prerequisites.<div><label class="screenreader-only" for="prerequisite_module_select">Select prerequite module</label><select id="prerequisite_module_select" class="module_id"></select></div></p></div>"##);
    }

    // Hidden module list + criterion templates + current_user_progression_list
    html.push_str(&format!(
        r##"<div style="display: none;"><a href="{abs_ctx_url}/modules/progressions" class="progression_list_url">&nbsp;</a><select id="module_list" aria-label="Select prerequisite module"><option value="">[ Select Module ]</option></select><div id="display_criterion_blank" class="criterion pull-left" style="display: none;"><span class="id" style="display: none;">&nbsp;</span><span class="type" style="display: none;">&nbsp;</span><span class="name">module</span><span><a href="#" class="delete_prerequisite_link" title="Remove this prerequisite">&#215;</a></span></div><div id="completion_criterion_option" class="completion_criterion_option"><span style="padding: 0 4px;"><select class="id assignment_picker" tabindex="0" aria-label="Requirement subject"></select></span> <span style="padding: 0 4px;"><select class="type assignment_requirement_picker" tabindex="0" aria-label="Requirement"><option class="any" value="must_view">view the item</option><option class="assignment wiki_page" value="must_mark_done">mark as done</option><option class="wiki_page discussion_topic" value="must_contribute">contribute to the page</option><option class="assignment quiz graded" value="must_submit">submit the assignment</option><option class="assignment quiz graded" value="min_score">score at least</option></select></span><span class="min_score_box" style="display: none;" tabindex="0"><label class="screenreader-only" for="criterion_min_score">Minimum Score</label><input id="criterion_min_score" type="text" class="min_score" style="width: 30px; margin-right: 5px;"/><span class="points_possible_parent">/ <span class="points_possible">&nbsp;</span></span></span></div><img id="criterion_image_min_score" class="image not_blank" alt="minimum score" title="Students must get at least a {{{{ min_score }}}} on this item before the module is considered complete" src="{}" /><img id="criterion_image_must_view" class="image not_blank" alt="must view" title="Students must view this item before the module is considered complete" src="{}" /><img id="criterion_image_must_submit" class="image not_blank" alt="must submit" title="Students must submit this assignment before the module is considered complete" src="{}" /><img id="criterion_image_must_contribute" class="image not_blank" alt="must contribute" title="Students must contribute to this item before the module is considered complete" src="{}" /><img id="criterion_image_blank" class="image" alt="" src="{}" /></div><div id="current_user_progression_list" class="user_{}" style="display: none;"><div class="progression progression_blank"><div class="context_module_id">&nbsp;</div><div class="workflow_state">&nbsp;</div><div class="requirements_met">&nbsp;</div><div class="current_position">&nbsp;</div><div class="collapsed">&nbsp;</div></div></div>"##,
        a.img_min_score,
        a.img_must_view,
        a.img_text_entry,
        a.img_text_entry,
        a.img_blank,
        a.me
    ));

    html
}

const SYL_MONTH_NAMES: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];
const SYL_DAY_NAMES: [&str; 7] = [
    "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
];

fn syllabus_templates() -> &'static JinjaEnv<'static> {
    static ENV: OnceLock<JinjaEnv<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = JinjaEnv::new();
        e.add_template(
            "syllabus.html",
            include_str!("../../../templates/assignments/syllabus.html"),
        )
        .expect("syllabus.html template");
        e.add_template(
            "syllabus_right_side.html",
            include_str!("../../../templates/assignments/syllabus_right_side.html"),
        )
        .expect("syllabus_right_side.html template");
        e
    })
}

fn syllabus_body_is_plain(b: &str) -> bool {
    let mut rest = b;
    if b.contains('&') {
        return false;
    }
    while let Some(i) = rest.find('<') {
        let Some(j) = rest[i..].find('>') else {
            return false;
        };
        let tag = &rest[i + 1..i + j];
        if !matches!(tag, "p" | "/p" | "strong" | "/strong" | "em" | "/em" | "br") {
            return false;
        }
        rest = &rest[i + j + 1..];
    }
    !rest.contains('>')
}

fn syl_percentage(x: f64) -> String {
    let s = format!("{x:.5}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

fn syllabus_csrf_input(req: &Req) -> String {
    if !req.ctx.csrf.protect {
        return String::new();
    }
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut pad).expect("OS randomness");
    let tok = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
    format!(
        "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
        crate::redirect::html_escape(&tok)
    )
}

fn mini_calendar_weeks(today: NaiveDate) -> Vec<Vec<Value>> {
    let first = today.with_day(1).expect("day 1");
    let last_prev = first.pred_opt().expect("prev day");
    let mut day =
        last_prev - chrono::Duration::days(i64::from(last_prev.weekday().num_days_from_sunday()));
    let cur = first.month();
    // Match Rails `_mini_calendar.html.erb`: `(cur + 1) % 12` (so in Nov, Dec days get previous_month).
    let next_m = (cur + 1) % 12;
    let mut weeks = vec![];
    for _ in 0..6 {
        let mut week = vec![];
        for _ in 0..7 {
            let month_class = if day.month() == cur {
                "current_month".to_string()
            } else if day.month() == next_m {
                "other_month next_month".to_string()
            } else {
                "other_month previous_month".to_string()
            };
            let today_class = if day == today { " today" } else { "" };
            week.push(json!({
                "id": day.format("mini_day_%Y_%m_%d").to_string(),
                "class_attr": format!("mini_calendar_day day {month_class}{today_class} {}", day.format("date_%m_%d_%Y")),
                "sr_date": day.format("%e %B %Y").to_string(),
                "day": day.day(),
            }));
            day = day.succ_opt().expect("next day");
        }
        weeks.push(week);
    }
    weeks
}

fn build_asg_groups_prefetch_url(
    base_url: &str,
    course_id: i64,
    checkpoints: bool,
    manage: bool,
    observer: bool,
    peer_reviews_a2: bool,
    peer_review_alloc: bool,
) -> String {
    let mut includes = vec!["assignments", "discussion_topic"];
    if checkpoints {
        includes.push("checkpoints");
    }
    if manage || observer {
        includes.push("all_dates");
    }
    if manage {
        includes.push("module_ids");
    }
    if peer_reviews_a2 {
        includes.push("assessment_requests");
    }
    if peer_review_alloc {
        includes.push("peer_review");
    }
    let mut parts = vec![
        "exclude_assignment_submission_types%5B%5D=wiki_page".to_string(),
        "exclude_response_fields%5B%5D=description".to_string(),
        "exclude_response_fields%5B%5D=rubric".to_string(),
    ];
    for inc in includes {
        parts.push(format!("include%5B%5D={inc}"));
    }
    parts.push(format!("override_assignment_dates={}", !manage));
    parts.push("per_page=50".to_string());
    format!(
        "{base_url}/api/v1/courses/{course_id}/assignment_groups?{}",
        parts.join("&")
    )
}

fn build_asg_prefetch_script(id: &str, url: &str) -> String {
    let id_json = serde_json::to_string(id).expect("string");
    let url_json = serde_json::to_string(url)
        .expect("string")
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let opts_json = r#"{"credentials":"same-origin","headers":{"Accept":"application/json+canvas-string-ids, application/json","X-Requested-With":"XMLHttpRequest"}}"#;
    format!(
        "<script>\n//<![CDATA[\n(window.prefetched_xhrs = (window.prefetched_xhrs || {{}}))[{id_json}] = fetch({url_json}, {opts_json})\n//]]>\n</script>"
    )
}

fn avatars_service_enabled(allowed_services: Option<&str>) -> bool {
    let mut on = false;
    for (i, switch) in allowed_services
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        let (flag, name) = match switch.as_bytes()[0] {
            b'+' | b'-' => (&switch[..1], &switch[1..]),
            _ => ("", switch),
        };
        if i == 0 && flag.is_empty() {
            on = false;
        }
        if name == "avatars" {
            on = flag != "-";
        }
    }
    on
}

/// What `check_enrollment` leaves for show: the flash notice it rendered
/// and the session it wrote.
struct Invite {
    notice: Option<(&'static str, String)>,
    cookie: axum::http::HeaderValue,
    /// `shared/_dashboard_invitation` under previews
    banner: Option<String>,
}

/// `check_enrollment` on show with the user's own pending invitation:
/// without previews, `enrollment_invitation` with `accept=1` accepts it and
/// show renders on as a member. A preview renders the page for the invited
/// user with the invitation banner and `check_for_readonly_enrollment_state`'s
/// `html_notice`.
async fn check_invitation(req: &Req, course: &cdb::CourseFull, cookie_header: Option<&str>) -> Result<Option<Invite>, Fallback> {
    use super::invitation;
    if req.ctx.login.is_none() {
        if req.params.get("verification").is_some() {
            return Err(Fallback("courses#show verification logged out"));
        }
        return Ok(None);
    }
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("invitation without a cookie key"))?;
    let now_ts = req.ctx.clock.now().timestamp();
    let mut hdrs = axum::http::HeaderMap::new();
    if let Some(c) = cookie_header.and_then(|c| axum::http::HeaderValue::from_str(c).ok()) {
        hdrs.insert(axum::http::header::COOKIE, c);
    }
    let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers_with_expiry(key, &hdrs, now_ts, req.ctx.session_expire_after);
    // `claim_course`: a matching `verification` stores the course uuid; the
    // claim itself needs a `created` course, which goes to Rails
    let claim = req.params.get("verification").is_some_and(|v| course.uuid.as_deref() == Some(v));
    if claim {
        sess.set_str("claim_course_uuid", course.uuid.as_deref().unwrap_or_default());
    }
    // a cookie written only for the claim: the stored flash renders on this page
    let claim_only = |mut sess: crate::routes::auth::session_cookie::SessionHash| {
        sess.delete("flash");
        Invite { notice: None, cookie: sess.to_set_cookie(key, now_ts), banner: None }
    };
    if let Some(accepted) = sess.get_str("accepted_enrollment_uuid") {
        // the show after an accept: `check_enrollment` clears the invitation
        // keys when the enrollment is in this course
        let pool = req.ctx.app.db.default_pool();
        let Some(state) = cdb::course_enrollment_state_by_uuid(pool, course.id, &accepted).await? else {
            return Ok(claim.then(|| claim_only(sess)));
        };
        if state == "invited" {
            return Err(Fallback("courses#show accepted invitation still invited"));
        }
        if sess.get_str("enrollment_uuid").as_deref() == Some(accepted.as_str()) {
            sess.delete("enrollment_uuid");
            sess.set_str("permissions_key", &crate::routes::courses::settings::random_uuid());
        }
        sess.delete("accepted_enrollment_uuid");
        sess.delete("enrollment_uuid_course_id");
        // the stored flash renders on this page and is discarded
        sess.delete("flash");
        return Ok(Some(Invite { notice: None, cookie: sess.to_set_cookie(key, now_ts), banner: None }));
    }
    let Some(p) = invitation::pending(&req.ctx, course, req.params.get("invitation"), &sess).await? else {
        return Ok(claim.then(|| claim_only(sess)));
    };
    if sess.get("flash").is_some() {
        return Err(Fallback("courses#show invitation with a stored flash"));
    }
    invitation::store_in_session(&mut sess, course.id, &p.enrollment);
    if p.previews {
        // `flash[:notice]` is set, but `check_for_readonly_enrollment_state`'s
        // `html_notice` is the one `flash_notices` renders (and deletes), so the
        // notice stays in the session for the next page
        if !sess.flash_keep_set("notice", invitation::PREVIEW_NOTICE) {
            return Err(Fallback("courses#show invitation preview flash"));
        }
        let pool = req.ctx.app.db.default_pool();
        let row = canvas_db::dashboard_rows::dashboard_invitations(pool, req.ctx.login.as_ref().map(|l| l.user.id).unwrap_or_default())
            .await?
            .into_iter()
            .find(|r| r.uuid.as_deref() == Some(p.enrollment.uuid.as_str()))
            .ok_or(Fallback("invitation banner row"))?;
        let mut banner = crate::routes::dashboard::page_views::render_dashboard_invitation(&row)?;
        // `form_tag` adds the token while forgery protection is on
        if req.ctx.csrf.protect {
            let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
            getrandom::fill(&mut pad).map_err(|_| Fallback("csrf pad"))?;
            let token = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
            let utf8 = r#"<input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />"#;
            banner = banner.replacen(
                utf8,
                &format!(r#"{utf8}<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, html_escape(&token)),
                1,
            );
        }
        let accept_url = format!("{}/courses/{}/enrollment_invitation?accept=true", req.base_url(), course.id);
        let html = format!(
            "You&#39;ll need to <a data-method=\"POST\" data-url=\"{}\" href=\"#\">accept the enrollment invitation</a> before you can fully participate in this course.",
            html_escape(&accept_url)
        );
        return Ok(Some(Invite { notice: Some(("html_notice", html)), cookie: sess.to_set_cookie(key, now_ts), banner: Some(banner) }));
    }
    invitation::transition(&req.ctx, course, p.enrollment.id, "active").await?;
    sess.set_str("accepted_enrollment_uuid", &p.enrollment.uuid);
    Ok(Some(Invite { notice: Some(("notice", invitation::accepted_notice(course))), cookie: sess.to_set_cookie(key, now_ts), banner: None }))
}
