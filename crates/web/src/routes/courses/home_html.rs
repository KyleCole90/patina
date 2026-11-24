//! Course home, index, and auxiliary HTML pages for the `courses` group:
//! - `GET /courses/{id}` (`courses#show` HTML — 538 check-suite reqs)
//! - `GET /courses` (`courses#index` HTML — 39 reqs)
//! - `GET /courses/{course_id}/confirm_action` (`courses#confirm_action` — 1 req)
//! - `GET /courses/{course_id}/users/prior` (`context#prior_users` — 1 req)
//! - `GET /courses/{course_id}/user_services` (`context#roster_user_services` — 1 req)

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::courses_rows as cdb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::unported;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::Policy;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::insert_tutorial_js_env;
use crate::page::nav::{Crumb, TAB_ACCESSIBILITY, TAB_PEOPLE};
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
    "manage_announcements",
    "read_announcements",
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
    page::serve(app, req, move |r| course_show_page(r, id)).await
}

pub async fn courses_index(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, courses_index_page).await
}

pub async fn confirm_action(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| confirm_action_page(r, course_id)).await
}

pub async fn prior_users(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| prior_users_page(r, course_id)).await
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

async fn course_show_page(req: Req, raw_id: String) -> Result<Response, Fallback> {
    if raw_id.contains('.') {
        return Err(Fallback("courses#show format suffix"));
    }
    let cid = parse_course_id(&raw_id)?;
    if req.params.get("invitation").is_some()
        || req.params.get("verification").is_some()
        || req.params.get("for_reload").is_some()
        || req.params.get("registration_success").is_some()
        || req.params.get("embed").is_some()
    {
        return Err(Fallback("courses#show special query param"));
    }
    if req.params.get("view").is_some_and(|v| v != "feed") {
        return Err(Fallback("courses#show non-feed view param"));
    }

    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view masquerade bar"));
    }
    let pool = req.ctx.app.db.default_pool();
    if unported::account_notifications(pool).await? {
        return Err(Fallback("courses#show global announcements"));
    }
    let Some(course) = cdb::course_by_id(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    if course.workflow_state == "created" {
        return Err(Fallback("courses#show claim created course"));
    }
    if course.horizon_course || course.homeroom_course {
        return Err(Fallback("horizon or homeroom course"));
    }
    if course.license.as_deref().is_some_and(|l| !l.is_empty() && l != "private") {
        return Err(Fallback("courses#show public license banner"));
    }
    if course.self_enrollment.unwrap_or(false) {
        return Err(Fallback("courses#show self enrollment option"));
    }

    let ctx = CourseShell::load(&req, &shell, cid, SHOW_RIGHTS).await?;
    let can_read = ctx.can("read");
    let can_read_as_admin = ctx.can("read_as_admin");
    if !can_read && can_read_as_admin {
        return Ok(crate::redirect::found(&format!("/courses/{cid}/settings")));
    }
    if !can_read {
        return Err(Fallback("courses#show not authorized"));
    }

    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    // Determine `@course_home_view`
    let default_view = course
        .default_view
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("modules");
    let home_view = if req.params.get("view") == Some("feed") {
        "feed"
    } else {
        default_view
    };

    // For now serve `feed` view directly in Rust; hand off inline wiki/modules/assignments/syllabus
    // views to Rails so every complex view renders identically.
    if home_view != "feed" {
        return Err(Fallback("courses#show non-feed home view"));
    }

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
    if cdb::course_has_web_conferences(pool, cid).await? {
        return Err(Fallback("courses#show web conferences"));
    }
    if cdb::course_has_tag_overrides(pool, cid).await? {
        return Err(Fallback("courses#show differentiation tag converter"));
    }

    let facts = cdb::course_home_facts(pool, cid, course.account_id, me, now).await?;
    if facts.has_pending_enrollment
        || facts.has_stream_items
        || facts.has_sub_nav_tools
        || facts.has_recent_feedback
        || facts.has_upcoming_events
        || facts.has_todo_items
    {
        return Err(Fallback("courses#show dynamic stream/events/todos/tools"));
    }

    let enrollment = cdb::first_course_enrollment_for_user(pool, cid, me).await?;
    let is_observer_enrolled = enrollment
        .as_ref()
        .is_some_and(|e| e.r#type == "ObserverEnrollment");
    if is_observer_enrolled {
        return Err(Fallback("courses#show observer enrollment"));
    }
    let is_student = cdb::user_is_student_in_course(pool, cid, me).await?;
    let is_instructor = cdb::course_user_is_instructor(pool, cid, me).await? || can_read_as_admin;
    let is_published = course.workflow_state == "available";
    let enrollment_is_student = enrollment
        .as_ref()
        .is_some_and(|e| matches!(e.r#type.as_str(), "StudentEnrollment" | "StudentViewEnrollment"));

    let course_name = course.name.clone().unwrap_or_default();
    let course_code = course.course_code.clone().unwrap_or_else(|| course_name.clone());
    let nickname = cdb::course_nickname_for_user(pool, me, cid).await?;
    let display_name = nickname.as_deref().unwrap_or(&course_name);
    let display_short = nickname.as_deref().unwrap_or(&course_code);
    let front_page_title = cdb::course_wiki_front_page_title(pool, cid).await?;

    let email = cdb::user_primary_email(pool, me).await?;
    let user_groups = cdb::course_user_groups(pool, cid, me).await?;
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
    let observed_list = json!([{
        "id": me.to_string(),
        "name": shell.user.name.as_deref().unwrap_or(""),
        "created_at": iso8601(user_created),
        "sortable_name": user_sortable,
        "short_name": shell.user.short_name(),
    }]);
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
    env.insert("INCOMPLETE_REGISTRATION".into(), Value::Null);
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
            "is_student": is_student,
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
    let mut content = format!(
        "<h1 class='screenreader-only'>{}</h1>\n",
        html_escape(display_name)
    );
    if course.show_announcements_on_home_page.unwrap_or(false) {
        content.push_str("<div id=\"announcements_on_home_page\"></div>\n");
    }
    content.push_str("<div id=\"course_home_content\">\n<div id='announcementWrapper'>\n</div>\n");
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
    content.push_str("</div>\n<div id=\"wizard_box\"></div>");

    // Build `#right-side` (`courses/_course_show_secondary` + `shared/_event_list`)
    let can_manage = ctx.can("manage");
    let can_publish = ctx.can("manage_courses_publish");
    let can_content_add = ctx.can("manage_course_content_add");
    let can_content_any = can_content_add
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");
    let can_create_ann = ctx.can("manage_announcements");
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
    if can_manage || can_create_ann {
        right.push_str("  <div class=\"course-options\">\n");
        if can_content_any {
            right.push_str("    <div id=\"choose_home_page\"></div>\n    <div id=\"choose_home_page_not_modules\"></div>\n");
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

    if !enrollment_is_student {
        right.push_str(&format!(
            "<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Coming Up</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{base_url}/calendar?include_contexts=course_{cid}'\n      >\n        View Calendar\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for the next week\n      </small>\n    </li>\n  </ul>\n</div>\n"
        ));
    }
    if is_student {
        right.push_str(
            "<div class=\"events_list\n  recent_feedback\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Recent Feedback</h2>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for now\n      </small>\n    </li>\n  </ul>\n</div>\n",
        );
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
    css_bundles.push("course_show");
    css_bundles.push("course_show_secondary");
    if show_course_wizard {
        css_bundles.push("course_wizard");
    }

    let mut js_bundles = vec!["dashboard", "course", "course_show", "course_show_secondary"];
    if show_course_wizard {
        js_bundles.push("course_wizard");
    }
    if course.show_announcements_on_home_page.unwrap_or(false) {
        js_bundles.push("announcements_on_home_page");
    }
    js_bundles.push("past_global_alert");

    let student_view_button = ctx
        .can("use_student_view")
        .then(|| format!("/courses/{cid}/student_view/1"));

    let mut page = ctx.page(Page {
        title: Some(display_name.to_string()),
        js_bundles,
        css_bundles,
        env,
        active_tab: Some("home"),
        content,
        right_side: Some(right),
        head_extra,
        student_view_button,
        ..Page::default()
    });
    let crumb_href = format!("{base_url}/courses/{cid}");
    if let Some(first) = page.crumbs.first_mut() {
        first.name = display_short.to_string();
        first.url = Some(crumb_href.clone());
    }
    let res = page::render(&req, &shell, page).await?;
    let (parts, body) = res.into_parts();
    let bytes = axum::body::to_bytes(body, 16 * 1024 * 1024)
        .await
        .map_err(|_| Fallback("courses#show body read"))?;
    let html = String::from_utf8(bytes.to_vec())
        .map_err(|_| Fallback("courses#show body utf8"))?;
    let needle = "<li aria-current=\"page\"><a href=\"";
    let repl = format!("<li aria-current=\"page\" id=\"crumb_course_{cid}\"><a href=\"");
    let html = html.replacen(needle, &repl, 1);
    let mut parts = parts;
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    Ok(Response::from_parts(parts, axum::body::Body::from(html)))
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

fn sortable_th(table: &str, col: &str, label: &str, css: &str) -> String {
    let aria = format!("{label} column, sorted none, click to sort");
    let icon = if col == "published" {
        "icon-mini-arrow-up"
    } else {
        "icon-mini-arrow-double"
    };
    format!(
        "<th scope=\"col\" class=\"{css}\"><a id=\"{table}_{col}\" aria-label=\"{aria}\" href=\"/courses?{table}_order=asc&amp;{table}_sort={col}&amp;focus={table}\">{label} <i class=\"course-list-sort-icon {icon}\"></i></a></th>"
    )
}

async fn courses_index_page(req: Req) -> Result<Response, Fallback> {
    if req.fullpath.contains('?') {
        return Err(Fallback("courses#index sort query params"));
    }
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    if shell.root_settings.truthy("enable_course_catalog") {
        return Err(Fallback("courses#index course catalog link"));
    }
    if cdb::user_has_visible_groups(pool, me).await? {
        return Err(Fallback("courses#index visible groups table"));
    }

    // Check create_courses permissions on root account + MCC account
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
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
    let (can_create_root, is_acct_user) = pflags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let can_c = p.grants(&facts.accounts[&AccountId(shell.root.id)], Some(UserId(me)), "create_courses");
            let acct_u = facts.account_users.iter().any(|au| au.active && au.user == UserId(me));
            (can_c, acct_u)
        })
        .await?;
    if can_create_root || is_acct_user {
        return Err(Fallback("courses#index create course button / admin permissions"));
    }

    let enrolls = cdb::user_enrollments_for_courses_index(pool, me).await?;
    if enrolls.iter().any(|e| {
        e.workflow_state == "invited" || e.homeroom_course || e.horizon_course
    }) {
        return Err(Fallback("courses#index invited or k5/horizon enrollment"));
    }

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
    let sort_bucket = |rows: &mut Vec<&cdb::CourseIndexEnrollmentRow>, is_past: bool| {
        rows.sort_by(|a, b| {
            let a_pub = if a.course_workflow_state == "available" { 0 } else { 1 };
            let b_pub = if b.course_workflow_state == "available" { 0 } else { 1 };
            let a_act = if is_past { 0 } else if a.workflow_state == "active" { 1 } else { 0 };
            let b_act = if is_past { 0 } else if b.workflow_state == "active" { 1 } else { 0 };
            let a_name = a.course_name.as_deref().unwrap_or("").to_lowercase();
            let b_name = b.course_name.as_deref().unwrap_or("").to_lowercase();
            (a_pub, a_act, a_name, a.course_id).cmp(&(b_pub, b_act, b_name, b.course_id))
        });
    };
    sort_bucket(&mut current, false);
    sort_bucket(&mut past, true);
    sort_bucket(&mut future, false);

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
                if !(is_past && !is_fav) {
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

    let render_table = |id: &str, prefix: &str, rows: &[&cdb::CourseIndexEnrollmentRow], is_current: bool, is_past: bool| -> String {
        let show_star = is_current || (is_past && rows.iter().any(|e| fav_ids.contains(&e.course_id)));
        let mut t = format!(
            "<div class=\"table-overflow-container\">\n<table id=\"{id}\" class=\"ic-Table ic-Table--bordered course-list-table\">\n<thead><tr>"
        );
        if show_star {
            t.push_str(&sortable_th(prefix, "favorite", "Favorite", "course-list-star-column course-list-column-header course-list-no-left-border"));
        }
        t.push_str(&sortable_th(prefix, "course", "Course", "course-list-course-title-column course-list-column-header course-list-no-left-border"));
        t.push_str(&sortable_th(prefix, "nickname", "Nickname", "course-list-nickname-column course-list-column-header course-list-no-left-border"));
        t.push_str(&sortable_th(prefix, "term", "Term", "course-list-term-column course-list-column-header course-list-no-left-border"));
        t.push_str(&sortable_th(prefix, "enrolled_as", "Enrolled as", "course-list-enrolled-as-column course-list-column-header course-list-no-left-border"));
        t.push_str(&sortable_th(prefix, "published", "Published", "course-list-published-column course-list-column-header course-list-no-left-border"));
        t.push_str("</tr></thead>\n<tbody>\n");
        t.push_str(&render_rows(rows, is_current, is_past, show_star));
        t.push_str("</tbody></table></div>\n");
        t
    };

    let mut content = String::from(
        "<div class=\"header-bar\">\n  <h1>All Courses</h1>\n</div>\n<div class=\"ic-Action-header content--hasMarginTop\">\n  <div class=\"ic-Action-header__Secondary\">\n  </div>\n</div>\n",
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

    let mut env = Map::new();
    env.insert(
        "CREATE_COURSES_PERMISSIONS".into(),
        json!({
            "PERMISSION": Value::Null,
            "RESTRICT_TO_MCC_ACCOUNT": true,
            "VIEWABLE_ACCOUNT_IDS": Value::Null,
        }),
    );

    let head_extra = match cdb::user_feed_uuid(pool, me).await? {
        Some(u) => format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Course Announcements Atom Feed\" href=\"/feeds/users/user_{u}.atom\" />"
        ),
        None => String::new(),
    };

    let page = Page {
        title: Some("Courses".into()),
        js_bundles: vec!["course_list", "courses"],
        css_bundles: vec!["context_list", "course_list"],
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

async fn confirm_action_page(req: Req, raw_course: String) -> Result<Response, Fallback> {
    let cid = parse_course_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view masquerade bar"));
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
        return Err(Fallback("confirm_action not authorized"));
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

async fn prior_users_page(req: Req, raw_course: String) -> Result<Response, Fallback> {
    let cid = parse_course_id(&raw_course)?;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view masquerade bar"));
    }
    let ctx = CourseShell::load(&req, &shell, cid, PRIOR_USERS_RIGHTS).await?;
    if !ctx.can("manage_students")
        || !ctx.can("allow_course_admin_actions")
        || !ctx.can("read_prior_roster")
    {
        return Err(Fallback("prior_users not authorized"));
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
        return Err(Fallback("student view masquerade bar"));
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
