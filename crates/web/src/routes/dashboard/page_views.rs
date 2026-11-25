//! Dashboard HTML views & view-switching endpoints:
//! - `GET /` (`users#user_dashboard`)
//! - `GET /dashboard` (301 redirect to `/`)
//! - `GET /dashboard-sidebar` (`users#dashboard_sidebar`)
//! - `GET /dashboard/stream_items` (`users#dashboard_stream_items`)
//! - `GET/PUT /dashboard/view` (`users#dashboard_view`)
//! - `GET /api/v1/show_k5_dashboard` (`users#show_k5_dashboard`)

use std::collections::HashSet;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::dashboard_rows as db;
use canvas_db::unported;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::EnrollmentType;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{Datelike, Duration, NaiveTime};
use serde_json::{Map, Value, json};

use super::cards::map_courses_for_menu_parts;
use super::{
    Outcome, Perm, decode_prefs_hash, pref_hash_get, pref_hash_set, read_pref_map, require_user,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::{self, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

// ============================================================================
// GET /dashboard -> 301 Moved Permanently to /
// ============================================================================

pub async fn dashboard_redirect(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, dashboard_redirect_action).await
}

async fn dashboard_redirect_action(req: Req) -> Outcome {
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    if shell.flag(Owner::Root, "widget_dashboard") || shell.flag(Owner::Root, "educator_dashboard") {
        return Err(Fallback("widget or educator dashboard"));
    }
    if req.ctx.session.as_ref().is_some_and(|s| s.unported_page_state) {
        return Err(Fallback("session state"));
    }
    let _ = pool;
    let location = format!("{}/", shell.base_url);
    let mut res = (StatusCode::MOVED_PERMANENTLY, "").into_response();
    let h = res.headers_mut();
    h.insert(header::LOCATION, HeaderValue::from_str(&location).map_err(|_| Fallback("header"))?);
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(res)
}

// ============================================================================
// GET / (`users#user_dashboard`)
// ============================================================================

pub async fn user_dashboard(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, user_dashboard_action).await
}

async fn user_dashboard_action(req: Req) -> Outcome {
    // Allow clean `GET /`, `/?login_success=1` (when pseudonym present), and
    // `/?registration_success=1` (when user is not `pre_registered`).
    let mut has_reg_success = false;
    if let Some((_, qs)) = req.fullpath.split_once('?') {
        for pair in qs.split('&').filter(|s| !s.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "login_success" => {
                    if v == "1"
                        && req
                            .ctx
                            .login
                            .as_ref()
                            .and_then(|l| l.pseudonym.as_ref())
                            .is_none()
                    {
                        return Err(Fallback("dashboard query params"));
                    }
                }
                "registration_success" => {
                    has_reg_success = true;
                }
                _ => return Err(Fallback("dashboard query params")),
            }
        }
    }
    let shell = Shell::load(&req).await?;
    if shell.flag(Owner::Root, "widget_dashboard") || shell.flag(Owner::Root, "educator_dashboard") {
        return Err(Fallback("widget or educator dashboard"));
    }
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    if has_reg_success && db::user_is_pre_registered(pool, me).await? {
        return Err(Fallback("dashboard incomplete registration"));
    }
    if canvas_db::settings::get(pool, "allow_microfrontend_release_tag_override")
        .await?
        .as_deref()
        == Some("true")
    {
        return Err(Fallback("microfrontend release tag override"));
    }
    let root_id = shell.root.id;

    // Check unported dashboard state: global announcements, pending invitations, conferences,
    // observers, athena_learning_agent_button, or custom colors / high contrast.
    if unported::account_notifications(pool).await? {
        return Err(Fallback("dashboard announcements"));
    }
    let pseud_id = req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref().map(|p| p.id));
    let facts = db::dashboard_html_facts(pool, me, pseud_id).await?;
    if facts.has_pending_invitations || facts.has_active_conferences {
        return Err(Fallback("dashboard invitations or conferences"));
    }
    let roles = shell.roles();
    if roles.contains(&"observer") {
        return Err(Fallback("observer dashboard"));
    }

    // Check athena_learning_agent_button flag on root account.
    let flag_env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::account(&flag_env, root_id).await?;
    if flag_env.feature_allowed(&root_target, "athena_learning_agent_button").await? {
        return Err(Fallback("athena_learning_agent_button"));
    }
    // Check limited access for students (affects planner_enabled?)
    if flag_env.feature_enabled(&root_target, "allow_limited_access_for_students").await? {
        return Err(Fallback("allow_limited_access_for_students"));
    }

    let user_row = db::user_prefs(pool, me).await?.ok_or(Fallback("user row"))?;
    let prefs_vec = decode_prefs_hash(user_row.preferences.as_deref())?;
    let custom_colors = read_pref_map(pool, me, &prefs_vec, "custom_colors").await?;
    if !custom_colors.is_empty() && shell.flag(Owner::User, "high_contrast") {
        return Err(Fallback("high contrast custom colors"));
    }

    let root_default_view = shell
        .root_settings
        .get("default_dashboard_view")
        .and_then(|v| v.as_str());
    let pref_dashboard_view = pref_hash_get(&prefs_vec, "dashboard_view")
        .and_then(|v| v.as_str());
    let dashboard_view = pref_dashboard_view
        .or(root_default_view)
        .unwrap_or("cards");
    let effective_view = if shell.prefs.truthy("recent_activity_dashboard") && pref_dashboard_view.is_none() {
        "activity"
    } else {
        dashboard_view
    };

    let hide_overlays = match pref_hash_get(&prefs_vec, "hide_dashcard_color_overlays") {
        None | Some(Yaml::Nil) => Value::Null,
        Some(Yaml::Bool(b)) => Value::Bool(*b),
        _ => return Err(Fallback("non-bool hide_dashcard_color_overlays")),
    };

    let planner_enabled = facts.has_student_enrollment;
    let show_planner = effective_view == "planner";
    let show_recent_activity = effective_view == "activity";
    let show_cards = effective_view == "cards";

    // Build `manually_created_courses_account` (find existing or create like Rails).
    let mcc_from_settings = shell
        .root_settings
        .get("manually_created_courses_account_id")
        .and_then(|v| v.as_i64());
    let mcc_id = find_or_create_mcc_account(
        pool,
        root_id,
        shell.root.settings.as_deref(),
        mcc_from_settings,
        req.ctx.clock.now_naive(),
    )
    .await?;

    // Load policy facts for root_id + mcc_id + user's courses
    let mut courses_for_planner_json: Value = Value::Bool(false);
    let mut groups_for_planner_json: Value = Value::Bool(false);
    let mut policy_courses = Vec::new();
    let planner_courses = if planner_enabled {
        let cs = db::courses_with_primary_enrollment(pool, me, None, None).await?;
        for c in &cs {
            policy_courses.push(CourseId(c.id));
        }
        cs
    } else {
        vec![]
    };

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(root_id), AccountId(mcc_id), AccountId(shell.site_admin)],
        courses: policy_courses,
        ..GroupScope::default()
    };
    let pfacts = load_groups(pool, &scope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let now = req.ctx.clock.now_naive();

    let (can_create_sym, restrict_to_mcc, viewable_account_ids, show_create_btn, can_manage_vis) = pflags
        .settle(&flag_env, |features| {
            let p = Policy::new(&pfacts, features, now);
            let u = UserId(me);
            let root_perm = create_courses_right(&p, root_id, mcc_id, u, true, shell.fake_student());
            let mcc_perm = create_courses_right(&p, mcc_id, mcc_id, u, false, shell.fake_student());

            // alternate_account_for_course_creation
            let alt_acct = pfacts
                .account_users
                .iter()
                .find(|au| {
                    au.active
                        && au.user == u
                        && pfacts
                            .accounts
                            .get(&au.account)
                            .is_some_and(|a| a.root.unwrap_or(a.id).0 == root_id)
                        && p.grants(p.account(au.account), Some(u), "manage_courses_add")
                })
                .map(|au| au.account);
            let alt_perm = alt_acct.map(|_| "admin");
            let subacct_picker = shell.flag(Owner::Root, "create_course_subaccount_picker");
            let mcc_only = if alt_perm.is_some() {
                false
            } else {
                !(root_perm.is_some() && subacct_picker)
            };
            let can_create = root_perm.or(alt_perm).or(mcc_perm);

            let active_aus: Vec<_> = pfacts
                .account_users
                .iter()
                .filter(|au| au.active && au.user == u)
                .collect();
            let viewable = if active_aus.is_empty() {
                None
            } else {
                let ids: Vec<String> = active_aus
                    .iter()
                    .filter(|au| p.grants(p.account(au.account), Some(u), "read_course_list"))
                    .map(|au| au.account.0.to_string())
                    .collect();
                Some(ids)
            };

            let mcc_create = p.grants(p.account(AccountId(mcc_id)), Some(u), "create_courses");
            let show_btn = mcc_create || (alt_acct.is_some() && subacct_picker);
            let manage_vis = p.grants(p.account(AccountId(mcc_id)), Some(u), "manage_course_visibility");
            (can_create, mcc_only, viewable, show_btn, manage_vis)
        })
        .await?;

    if planner_enabled {
        // If user has planner courses, build STUDENT_PLANNER_COURSES (same shape as menu courses without tabs).
        if !planner_courses.is_empty() {
            let fav_set: HashSet<i64> = db::favorite_context_ids(pool, me, "Course")
                .await?
                .into_iter()
                .collect();
            let mut sorted_pc = planner_courses;
            if sorted_pc.len() > 1
                && sorted_pc
                    .iter()
                    .any(|c| !c.name.as_deref().unwrap_or("").is_ascii())
            {
                return Err(Fallback("non-ASCII planner course sort"));
            }
            sorted_pc.sort_by(|a, b| {
                a.primary_enrollment_rank
                    .cmp(&b.primary_enrollment_rank)
                    .then_with(|| {
                        super::ascii_natural_cmp(
                            a.name.as_deref().unwrap_or(""),
                            b.name.as_deref().unwrap_or(""),
                        )
                    })
            });
            let pages_origin = format!("http://{}", shell.default_host);
            let mapped = map_courses_for_menu_parts(
                &req.ctx.app,
                root_id,
                now,
                &pages_origin,
                me,
                &sorted_pc,
                &fav_set,
                false,
            )
            .await?;
            courses_for_planner_json = Value::Array(mapped);
        } else {
            courses_for_planner_json = json!([]);
        }
        // Shell::load already guarantees group_memberships is empty, so current_groups is [].
        groups_for_planner_json = json!([]);
    }

    // `check_incomplete_registration` (`ApplicationController`):
    let mut env = Map::new();
    env.insert(
        "INCOMPLETE_REGISTRATION".into(),
        if has_reg_success { Value::Bool(false) } else { Value::Null },
    );
    env.insert("USER_EMAIL".into(), json!(shell.email));
    env.insert("K5_USER".into(), json!(false));
    env.insert(
        "PREFERENCES".into(),
        json!({
            "dashboard_view": dashboard_view,
            "hide_dashcard_color_overlays": hide_overlays,
            "custom_colors": custom_colors,
        }),
    );
    env.insert("STUDENT_PLANNER_ENABLED".into(), json!(planner_enabled));
    env.insert("STUDENT_PLANNER_COURSES".into(), courses_for_planner_json);
    env.insert("STUDENT_PLANNER_GROUPS".into(), groups_for_planner_json);
    env.insert("ALLOW_ELEMENTARY_DASHBOARD".into(), json!(false));
    env.insert(
        "CREATE_COURSES_PERMISSIONS".into(),
        json!({
            "PERMISSION": can_create_sym,
            "RESTRICT_TO_MCC_ACCOUNT": restrict_to_mcc,
            "VIEWABLE_ACCOUNT_IDS": viewable_account_ids,
        }),
    );

    // `observed_users(@current_user, session)`: observer_enrollments is already checked empty;
    // when user has own active/pending enrollments, prepend `@current_user` via `user_json`.
    let observed_list = if facts.has_active_enrollment || facts.has_future_enrollment {
        let need = canvas_serializers::Need {
            users: vec![me],
            viewer: Some(me),
            ..canvas_serializers::Need::default()
        };
        let srows = canvas_serializers::Rows::load(pool, &need, root_id).await?;
        let sscope = srows.policy_scope(Some(me), root_id);
        let sfacts = load_groups(pool, &sscope).await?;
        let mut sflags = PolicyFlags::new(&req.ctx.app.flags);
        let senv = Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(root_id),
            local: req.ctx.app.test_mode,
        };
        let includes = vec!["avatar_url".to_string()];
        let excludes = vec!["pseudonym".to_string()];
        let origin = req.base_url();
        let ujson: Result<Map<String, Value>, canvas_serializers::Unported> = sflags
            .settle(&senv, |f| {
                let p = Policy::new(&sfacts, f, now);
                let view = canvas_serializers::View {
                    p: &p,
                    rows: &srows,
                    viewer: Some(me),
                    domain_root: root_id,
                    origin: &origin,
                };
                view.user_json(&canvas_serializers::user::UserArgs {
                    user: me,
                    includes: &includes,
                    course: None,
                    enrollments: None,
                    excludes: &excludes,
                })
            })
            .await?;
        Value::Array(vec![Value::Object(ujson?)])
    } else {
        json!([])
    };
    env.insert("OBSERVED_USERS_LIST".into(), observed_list);
    env.insert("CAN_ADD_OBSERVEE".into(), json!(false));

    // CSS and JS bundles (in Rails order!)
    let mut css_bundles = Vec::new();
    if planner_enabled && !facts.has_non_student_enrollment {
        css_bundles.push("react_todo_sidebar");
    }
    css_bundles.push("dashboard");
    css_bundles.push("dashboard_card");

    // View calls `js_bundle :past_global_alert` inside `shared/_dashboard_messages` AFTER `js_bundle :dashboard`.
    let js_bundles = vec!["dashboard", "past_global_alert"];

    // Atom feed auto-discovery link in <head>
    let uuid = shell.user.uuid.as_deref().unwrap_or("");
    let head_extra = format!(
        r#"<link rel="alternate" type="application/atom+xml" title="User Atom Feed (All Courses)" href="/feeds/users/user_{uuid}.atom" />"#
    );

    // Build HTML content matching `app/views/users/user_dashboard.html.erb`
    let instui_header = shell.flag(Owner::SiteAdmin, "instui_header");
    let subacct_picker = shell.flag(Owner::Root, "create_course_subaccount_picker");
    let graphql_dash = shell.flag(Owner::SiteAdmin, "dashboard_graphql_integration");

    let mut content = String::new();
    if show_planner {
        let today = now.date().and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
        let six_months_ago = subtract_months_utc(today, 6);
        let six_mo_esc = url_escape_iso(six_months_ago);
        let bod_esc = url_escape_iso(today);
        if !graphql_dash {
            content.push_str(&prefetch_xhr_tag("/api/v1/dashboard/dashboard_cards"));
        }
        content.push_str(&prefetch_xhr_tag(&format!(
            "/api/v1/planner/items?start_date={six_mo_esc}&filter=new_activity&order=asc"
        )));
        content.push_str(&prefetch_xhr_tag(&format!(
            "/api/v1/planner/items?end_date={bod_esc}&order=desc&per_page=1"
        )));
        content.push_str(&prefetch_xhr_tag(&format!(
            "/api/v1/planner/items?start_date={bod_esc}"
        )));
        content.push_str(&prefetch_xhr_tag(
            "/api/v1/users/self/missing_submissions?include%5B%5D=planner_overrides&filter%5B%5D=current_grading_period&filter%5B%5D=submittable",
        ));
    }

    content.push_str("<div id=\"dashboard\" class=\"ic-dashboard-app\">\n");
    content.push_str("  <h1 class=\"screenreader-only\">Dashboard</h1>\n");
    content.push_str("  <div id='announcementWrapper'>\n</div>\n");

    // users/_welcome
    if !facts.has_active_enrollment {
        let msg = if facts.has_future_enrollment {
            "You've enrolled in one or more courses that have not started yet. Once\nthose courses are available, you will see information about them here\nand in the navigation on the left side. In the meantime, feel free to sign up for\nmore courses or set up your profile.\n"
        } else {
            "You don't have any courses, so this page won't be very exciting for now.\nOnce you've created or signed up for courses, you'll start to see\nconversations from all of your classes.\n"
        };
        content.push_str("<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        Welcome to Canvas!\n      </h4>\n      <span class=\"notification_message\">\n        ");
        content.push_str(msg);
        content.push_str("\n      <span>\n    </div>\n  </div>\n</div>\n");
    }

    // users/_cc_prefs
    let used_cc = shell
        .user
        .features_used
        .as_deref()
        .unwrap_or("")
        .split(',')
        .any(|f| f == "cc_prefs");
    let show_cc = facts.pseudonym_login_count.is_some_and(|c| c < 10)
        && !shell.fake_student()
        && !used_cc;
    if show_cc {
        content.push_str("<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      Information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        Notifications.\n      </h4>\n      <span class=\"notification_message\">\n        Tell us how and when you would like to be notified of events in Canvas.\n      </span>\n    </div>\n    <div class=\"ic-notification__actions\">\n      <a class=\"Button Button--small Button--primary element_toggler_inst_focus_ring\" role=\"button\" href=\"/profile/communication\">Notification Preferences</a>\n    </div>\n  </div>\n</div>\n");
    }

    // dashboard_header_container
    let header_props = if instui_header {
        if show_create_btn {
            if subacct_picker {
                content.push_str("        <div id=\"create_course_modal_container\"></div>\n");
            } else {
                content.push_str(&render_new_course_form(&req.ctx.csrf.token, can_manage_vis));
            }
        }
        let props = json!({
            "startNewCourseVisible": show_create_btn,
            "viewGradesUrl": "/grades",
        })
        .to_string();
        html_escape_attr(&props)
    } else {
        "null".to_string()
    };
    content.push_str(&format!(
        "    <div id=\"dashboard_header_container\" class=\"ic-Dashboard-header\" data-props=\"{header_props}\"></div>\n"
    ));

    if planner_enabled {
        content.push_str(&format!(
            "      <div id=\"dashboard-planner\" class=\"StudentPlanner__Container\" style=\"display: {}\"></div>\n",
            if show_planner { "block" } else { "none" }
        ));
    }
    content.push_str(&format!(
        "    <div\n      id=\"dashboard-activity\"\n      class=\"ic-Dashboard-Activity\"\n      style=\"display: {}\"\n    >\n    </div>\n",
        if show_recent_activity { "block" } else { "none" }
    ));

    // shared/_dashboard_card
    if show_cards {
        if !graphql_dash {
            content.push_str(&prefetch_xhr_tag("/api/v1/dashboard/dashboard_cards"));
        }
        content.push_str(&prefetch_xhr_tag("/dashboard-sidebar"));
    }
    content.push_str(&format!(
        "<div id=\"DashboardCard_Container\" style=\"display: {}\">\n  <div class=\"ic-DashboardCard__box\">\n",
        if show_cards { "block" } else { "none" }
    ));
    for _ in 0..5 {
        content.push_str(EMPTY_CARD_SVG);
    }
    content.push_str("    <br/>\n");
    for _ in 0..5 {
        content.push_str(EMPTY_CARD_SVG);
    }
    content.push_str("  </div>\n</div>\n</div>");

    let right_side = if !show_planner {
        Some("<div class=\"placeholder\"></div>".into())
    } else {
        None
    };

    let mut body_classes = Vec::new();
    if show_planner {
        body_classes.push("dashboard-is-planner");
    }

    let page = Page {
        title: Some("Dashboard".into()),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![],
        tabs: None,
        active_tab: None,
        context_asset: Some(format!("user_{me}")),
        context_in_env: false,
        content,
        right_side,
        show_footer: true,
        context: None,
        instui_topnav: false,
        body_classes,
        head_extra,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

fn create_courses_right(
    p: &Policy,
    account_id: i64,
    mcc_id: i64,
    user: UserId,
    check_subaccounts: bool,
    fake_student: bool,
) -> Option<&'static str> {
    let acct_id = AccountId(account_id);
    if p.facts
        .account_users
        .iter()
        .any(|au| au.active && au.user == user && au.account == acct_id && p.grants(p.account(acct_id), Some(user), "manage_courses_add"))
    {
        return Some("admin");
    }
    if fake_student {
        return None;
    }
    let acct = p.account(acct_id);
    let root_id = acct.root.unwrap_or(acct.id);
    if p.facts.site_admin == root_id {
        return None;
    }
    let root = p.account(root_id);
    let active_enrs: Vec<_> = p
        .facts
        .enrollments
        .iter()
        .filter(|e| e.user == user && e.root_account == root_id && e.workflow_state == "active")
        .collect();
    let in_course_scope = |cid: CourseId| -> bool {
        let Some(c) = p.facts.courses.get(&cid) else { return false };
        if check_subaccounts && mcc_id != account_id {
            c.root_account == acct_id && c.account.0 != mcc_id
        } else {
            c.account == acct_id
        }
    };

    let teacher_right = root.settings.truthy("teachers_can_create_courses");
    let teacher_enrs: Vec<_> = active_enrs
        .iter()
        .filter(|e| matches!(e.kind, EnrollmentType::Teacher | EnrollmentType::Designer))
        .collect();
    if teacher_right
        && teacher_enrs.iter().any(|e| in_course_scope(e.course))
        && root.settings.not_false("teachers_can_create_courses_anywhere")
    {
        return Some("teacher");
    }
    if teacher_right && !teacher_enrs.is_empty() && account_id == mcc_id {
        return Some("teacher");
    }

    let student_right = root.settings.truthy("students_can_create_courses");
    let student_enrs: Vec<_> = active_enrs
        .iter()
        .filter(|e| matches!(e.kind, EnrollmentType::Student | EnrollmentType::Observer))
        .collect();
    if student_right
        && student_enrs.iter().any(|e| in_course_scope(e.course))
        && root.settings.not_false("students_can_create_courses_anywhere")
    {
        return Some("student");
    }
    if student_right && !student_enrs.is_empty() && account_id == mcc_id {
        return Some("student");
    }
    if root.settings.truthy("no_enrollments_can_create_courses") && active_enrs.is_empty() && account_id == mcc_id {
        return Some("no_enrollments");
    }
    None
}

fn prefetch_xhr_tag(url: &str) -> String {
    let url_json = serde_json::to_string(url).unwrap();
    format!(
        "<script>\n//<![CDATA[\n(window.prefetched_xhrs = (window.prefetched_xhrs || {{}}))[{url_json}] = fetch({url_json}, {{\"credentials\":\"same-origin\",\"headers\":{{\"Accept\":\"application/json+canvas-string-ids, application/json\",\"X-Requested-With\":\"XMLHttpRequest\"}}}})\n//]]>\n</script>\n"
    )
}

fn subtract_months_utc(dt: chrono::NaiveDateTime, months: u32) -> chrono::NaiveDateTime {
    let mut y = dt.year();
    let mut m = dt.month() as i32 - months as i32;
    while m <= 0 {
        m += 12;
        y -= 1;
    }
    let last_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 28,
    };
    let d = dt.day().min(last_day);
    chrono::NaiveDate::from_ymd_opt(y, m as u32, d)
        .unwrap()
        .and_time(dt.time())
}

fn url_escape_iso(dt: chrono::NaiveDateTime) -> String {
    let iso = dt.format("%Y-%m-%dT%H:%M:%S.000Z").to_string();
    iso.replace(':', "%3A")
}

fn html_escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Renders `app/views/shared/_new_course_form.html.erb`.
fn render_new_course_form(csrf_raw: &canvas_core::csrf::Raw, can_manage_vis: bool) -> String {
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut pad).expect("OS randomness");
    let masked = canvas_core::csrf::mask(csrf_raw, pad);
    let tok = html_escape_attr(&masked);
    let vis_checkbox = if can_manage_vis {
        r#"        <label class="checkbox" for="course_is_public">
          <input name="course[is_public]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" name="course[is_public]" id="course_is_public" />
          Make course publicly visible <div>student data will remain private</div>
        </label>
"#
    } else {
        ""
    };
    format!(
        r#"<form id="new_course_form" class="bootstrap-form form-horizontal" data-turn-into-dialog="{{&quot;responsive&quot;:true,&quot;width&quot;:500,&quot;resizable&quot;:false}}" title="Start a New Course" style="display:none;" action="/courses" accept-charset="UTF-8" method="post"><input type="hidden" name="authenticity_token" value="{tok}" autocomplete="off" />

  <div class="control-group">
    <label class="control-label" for="course_name">Course Name</label>
    <div class="controls">
      <input placeholder="Course Name" class="input-xlarge" maxlength="255" size="255" type="text" name="course[name]" id="course_name" />
    </div>
  </div>
  <div id="course_code_wrapper" class="control-group" style="display:none">
    <label class="control-label" for="course_course_code">Short Name</label>
    <div class="controls">
      <input placeholder="Course-101" class="input-small" maxlength="255" size="255" type="text" name="course[course_code]" id="course_course_code" />
      <div>This will be displayed in places with little space</div>
    </div>
  </div>

  <div class="control-group">
    <label class="control-label" for="course_license">Content License</label>
    <div class="controls">
      <select name="course[license]" id="course_license" class="input-xlarge">
        <option value="private">Private (Copyrighted)</option>
<option value="public_domain">Public Domain</option>
        <optgroup label="Creative Commons Licenses"><option value="cc_by">CC Attribution</option>
<option value="cc_by_sa">CC Attribution Share Alike</option>
<option value="cc_by_nc">CC Attribution Non-Commercial</option>
<option value="cc_by_nc_sa">CC Attribution Non-Commercial Share Alike</option>
<option value="cc_by_nd">CC Attribution No Derivatives</option>
<option value="cc_by_nc_nd">CC Attribution Non-Commercial No Derivatives</option></optgroup>
      </select>
    </div>
  </div>

  <div class="control-group">
    <div class="controls">
{vis_checkbox}    </div>
  </div>
  <input type="hidden" name="enroll_me" value="true">

  <div class="button-container">
    <button type="button"
            data-text-while-loading="Cancel"
            class="btn dialog_closer">Cancel</button>
    <button class="btn btn-primary"
            data-text-while-loading="Creating course..."
            type="submit">Create course</button>
  </div>
</form>
"#
    )
}

const EMPTY_CARD_SVG: &str = r#"      <div class="ic-DashboardCard">
        <svg xmlns="http://www.w3.org/2000/svg" class="ic-DashboardCard__placeholder-svg" version="1.1" x="0" y="0" viewBox="-1087 618 260 254" xml:space="preserve">
          <title>Empty Card</title>
          <g class="ic-DashboardCard__placeholder-animates">
            <path d="M-1087 618h260v126h-260V618z"/>
            <rect x="-1062" y="759.5" class="st0" width="184" height="16"/>
            <rect x="-1062" y="785.5" class="st0" width="106" height="9"/>
            <circle cx="-1054" cy="842.5" r="8"/>
            <circle cx="-989" cy="842.5" r="8"/>
            <circle cx="-924" cy="842.5" r="8"/>
            <circle cx="-859" cy="842.5" r="8"/>
          </g>
        </svg>
      </div>
"#;

// ============================================================================
// GET /dashboard-sidebar (`users#dashboard_sidebar`)
// ============================================================================

pub async fn dashboard_sidebar(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, dashboard_sidebar_action).await
}

async fn dashboard_sidebar_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let (target_user, obs_course_ids): (i64, Option<Vec<i64>>) =
        if let Some(obs_raw) = call.params.get("observed_user_id").filter(|s| !s.is_empty()) {
            let obs_id = super::parse_local_id(obs_raw)?;
            if db::user_prefs(pool, obs_id).await?.is_none() {
                return Err(Fallback("dashboard_sidebar observed_user not found HTML"));
            }
            if obs_id != me {
                let cids = db::observer_course_ids(pool, me, obs_id).await?;
                if cids.is_empty() {
                    return Err(Fallback("dashboard_sidebar unauthorized HTML"));
                }
                (obs_id, Some(cids))
            } else {
                (me, None)
            }
        } else {
            (me, None)
        };
    let root_id = call.ctx.domain_root_account.id;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    if canvas_db::accounts::any_brand_config(pool).await? {
        return Err(Fallback("dashboard_sidebar brand config"));
    }

    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(root_id),
        local: call.ctx.app.test_mode,
    };
    let sa_target = match site_admin {
        Some(id) => Some(Target::account(&flag_env, id).await?),
        None => None,
    };
    let root_target = Target::account(&flag_env, root_id).await?;
    let render_both = match &sa_target {
        Some(t) => flag_env.feature_enabled(t, "render_both_to_do_lists").await?,
        None => false,
    };
    let instui_header = match &sa_target {
        Some(t) => flag_env.feature_enabled(t, "instui_header").await?,
        None => false,
    };
    let subacct_picker = flag_env
        .feature_enabled(&root_target, "create_course_subaccount_picker")
        .await?;
    if flag_env
        .feature_enabled(&root_target, "allow_limited_access_for_students")
        .await?
    {
        return Err(Fallback("dashboard_sidebar limited access"));
    }

    let pseud_id = if target_user == me {
        call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref().map(|p| p.id))
    } else {
        None
    };
    let facts = db::dashboard_html_facts(pool, target_user, pseud_id).await?;
    let planner_enabled = facts.has_student_enrollment;
    let render_student_todo = if render_both {
        facts.has_student_enrollment
    } else {
        !facts.has_non_student_enrollment
    };
    let render_teacher_todo = if render_both {
        facts.has_non_student_enrollment
    } else {
        !(planner_enabled && render_student_todo)
    };

    // If teacher todo list / coming up is rendered, check if any upcoming events or todo items exist.
    if render_teacher_todo {
        let cids = match obs_course_ids {
            Some(ref cids) => cids.clone(),
            None => db::participating_course_ids(pool, target_user).await?,
        };
        let now = call.ctx.clock.now_naive();
        if db::has_any_upcoming_or_todo_for_sidebar(pool, target_user, &cids, now, now + Duration::days(7)).await? {
            return Err(Fallback("dashboard_sidebar teacher todo/coming up items"));
        }
    }

    // If student has recent feedback, fallback to Rails' shared/_event_list partial.
    if facts.has_active_student_enrollment {
        let scids = match obs_course_ids {
            Some(ref cids) => cids.clone(),
            None => db::participating_student_course_ids(pool, target_user).await?,
        };
        let since = call.ctx.clock.now_naive() - Duration::days(28);
        if db::has_recent_feedback(pool, target_user, &scids, since).await? {
            return Err(Fallback("dashboard_sidebar recent feedback items"));
        }
    }

    // If !instui_header, check if Start a New Course button is visible.
    let mut show_create_btn = false;
    let mut can_manage_vis = false;
    if !instui_header {
        let root_layout = canvas_db::accounts::layout(pool, root_id)
            .await?
            .ok_or(Fallback("root account row"))?;
        let root_settings = canvas_policy::facts::Settings::parse(root_layout.settings.as_deref());
        let mcc_from_settings = root_settings
            .get("manually_created_courses_account_id")
            .and_then(|v| v.as_i64());
        let mcc_id = find_or_create_mcc_account(
            pool,
            root_id,
            root_layout.settings.as_deref(),
            mcc_from_settings,
            call.ctx.clock.now_naive(),
        )
        .await?;
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root_id), AccountId(mcc_id)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let (btn, vis) = perm
            .ask(|p| {
                let u = Some(UserId(me));
                let mcc_create = p.grants(p.account(AccountId(mcc_id)), u, "create_courses");
                let alt = p.facts.account_users.iter().any(|au| {
                    au.active
                        && au.user == UserId(me)
                        && p.facts
                            .accounts
                            .get(&au.account)
                            .is_some_and(|a| a.root.unwrap_or(a.id).0 == root_id)
                        && p.grants(p.account(au.account), u, "manage_courses_add")
                });
                let manage_vis = p.grants(p.account(AccountId(mcc_id)), u, "manage_course_visibility");
                (mcc_create || (alt && subacct_picker), manage_vis)
            })
            .await?;
        show_create_btn = btn;
        can_manage_vis = vis;
    }

    let mut html = String::new();
    if planner_enabled && render_student_todo {
        html.push_str("\n  <div class=\"Sidebar__TodoListContainer\"></div>\n");
    }
    if render_teacher_todo {
        let cal_url = format!("{}/calendar", call.origin);
        html.push_str(&format!(
            "\n<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Coming Up</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{cal_url}'\n      >\n        View Calendar\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for the next week\n      </small>\n    </li>\n  </ul>\n</div>\n"
        ));
    }
    if facts.has_active_student_enrollment {
        html.push_str("\n<div class=\"events_list\n  recent_feedback\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Recent Feedback</h2>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for now\n      </small>\n    </li>\n  </ul>\n</div>\n");
    }
    if !instui_header {
        html.push_str("\n\n<div>\n\n");
        if show_create_btn {
            html.push_str("    <button type=\"button\"\n            id=\"start_new_course\"\n            class=\"element_toggler element_toggler_inst_focus_ring btn button-sidebar-wide\"\n            aria-controls=\"new_course_form\">Start a New Course</button>\n");
            if subacct_picker {
                html.push_str("      <div id=\"create_course_modal_container\"></div>\n");
            } else {
                html.push_str(&render_new_course_form(&call.ctx.csrf.token, can_manage_vis));
            }
        }
        html.push_str("  <a href=\"/grades\" class=\"Button button-sidebar-wide element_toggler_inst_focus_ring\">\n  View Grades\n  </a>\n</div>\n");
    }

    let mut res = (StatusCode::OK, html).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(res)
}

// ============================================================================
// GET /dashboard/stream_items (`users#dashboard_stream_items`)
// ============================================================================

pub async fn dashboard_stream_items(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, dashboard_stream_items_action).await
}

async fn dashboard_stream_items_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if call.params.get("observed_user_id").is_some() {
        return Err(Fallback("dashboard_stream_items observed_user_id"));
    }
    let pool = call.ctx.app.db.default_pool();
    if db::has_visible_stream_items(pool, me, None, None).await? {
        return Err(Fallback("dashboard_stream_items non-empty partial"));
    }
    let root_id = call.ctx.domain_root_account.id;
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root_id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::account(&fenv, root_id).await?;
    let instui_nav = fenv.feature_enabled(&target, "instui_nav").await?;
    let facts = db::dashboard_html_facts(pool, me, None).await?;
    let mut html = if instui_nav {
        "<div class=\"page_header_container\">\n    <h1 class=\"page_header\">\n        Recent Activity\n    </h1>\n</div>\n\n<ul class=\"recent_activity unstyled_list\">\n</ul>\n\n".to_string()
    } else {
        "<div class=\"page_header_container\">\n    <h2 class=\"recent-activity-header\">\n        Recent Activity\n    </h2>\n</div>\n\n<ul class=\"recent_activity unstyled_list\">\n</ul>\n\n".to_string()
    };
    if facts.has_active_enrollment {
        html.push_str("<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <div class=\"ic-notification__title no_recent_messages\">\n        No Recent Messages\n      </div>\n      <span class=\"notification_message\">\n      You don&#39;t have any messages to show in your stream yet.  Once you\nbegin participating in your courses you&#39;ll see this stream fill up\nwith messages from discussions, grading updates, private messages between\nyou and other users, etc.\n\n      </span>\n    </div>\n  </div>\n</div>\n");
    }
    let mut res = (StatusCode::OK, html).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(res)
}

// ============================================================================
// PUT /dashboard/view (`users#dashboard_view`)
// ============================================================================

pub async fn dashboard_view(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, dashboard_view_action).await
}

async fn dashboard_view_action(call: Call) -> Outcome {
    // Non-API web route: requires a session user (not Bearer token); if unauthenticated,
    // fall back to Rails so it redirects to login.
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback("dashboard_view unauthenticated web redirect"));
    };
    if !matches!(login.source, crate::auth::Source::Session) {
        return Err(Fallback("dashboard_view non-api bearer auth"));
    }
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let user = db::user_prefs(pool, me).await?.ok_or(Fallback("user row"))?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;

    let val = call.params.get("dashboard_view").map(str::to_string);
    let Some(view) = val.filter(|v| matches!(v.as_str(), "activity" | "cards" | "planner")) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Invalid Dashboard View Option" }),
        )));
    };
    pref_hash_set(&mut prefs, "dashboard_view", Yaml::Str(view));
    db::update_user_preferences(
        pool,
        me,
        &yaml::encode(&Yaml::Hash(prefs)),
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({})))
}

// ============================================================================
// GET /api/v1/show_k5_dashboard (`users#show_k5_dashboard`)
// ============================================================================

pub async fn show_k5_dashboard(State(app): State<AppState>, req: Request) -> Response {
    let cookie_hdr = req
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    api::serve(app, req, move |call| show_k5_dashboard_action(call, cookie_hdr)).await
}

fn cookie_value<'a>(cookie_hdr: Option<&'a str>, name: &str) -> Option<&'a str> {
    let hdr = cookie_hdr?;
    for part in hdr.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix(name) {
            if let Some(val) = rest.strip_prefix('=') {
                return Some(val);
            }
        }
    }
    None
}

async fn show_k5_dashboard_action(call: Call, cookie_hdr: Option<String>) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    if !canvas_db::accounts::any_k5(pool).await? {
        return Ok(call.json(json!({ "show_k5_dashboard": false, "use_classic_font": false })));
    }
    if canvas_db::calendar_rows::multiple_shards(pool).await? {
        return Err(Fallback("K5 multi-shard"));
    }

    let domain_root = call.ctx.domain_root_account.id;
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let (types, is_admin, _) =
        canvas_db::chrome_counts::user_roles_facts(pool, me, domain_root, site_admin).await?;
    let is_observer = types.iter().any(|t| t == "ObserverEnrollment");
    let mut selected_observed_user: Option<i64> = None;
    let mut delete_obs_cookie: Option<String> = None;
    if is_observer {
        let (has_own, mut observed) = db::observer_k5_users(pool, me).await?;
        if observed.len() > 1
            && observed
                .iter()
                .any(|(_, sn)| !sn.as_deref().unwrap_or("").is_ascii())
        {
            return Err(Fallback("K5 observer non-ASCII sort"));
        }
        observed.sort_by(|a, b| {
            let sa = a.1.as_deref().unwrap_or("");
            let sb = b.1.as_deref().unwrap_or("");
            sa.to_ascii_lowercase()
                .cmp(&sb.to_ascii_lowercase())
                .then_with(|| sa.cmp(sb))
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut user_ids: Vec<i64> = Vec::with_capacity(observed.len() + usize::from(has_own));
        if has_own {
            user_ids.push(me);
        }
        user_ids.extend(observed.into_iter().map(|(id, _)| id));
        let cookie_name = format!("k5_observed_user_for_{me}");
        let cookie_val = cookie_value(cookie_hdr.as_deref(), &cookie_name);
        selected_observed_user = cookie_val
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|id| user_ids.contains(id))
            .or_else(|| user_ids.first().copied());
        if selected_observed_user == user_ids.first().copied() {
            delete_obs_cookie = Some(cookie_name);
        }
    }

    let currently_observing = is_observer
        && selected_observed_user.is_some_and(|obs_id| obs_id != me);
    let is_teacher = types.iter().any(|t| {
        matches!(
            t.as_str(),
            "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
        )
    });

    let finish = |show_k5: bool, use_classic: bool| -> Outcome {
        let mut res = call.json(json!({
            "show_k5_dashboard": show_k5,
            "use_classic_font": use_classic,
        }));
        if let Some(cname) = &delete_obs_cookie {
            if let Ok(hv) = HeaderValue::from_str(&format!(
                "{cname}=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT"
            )) {
                res.headers_mut().append(header::SET_COOKIE, hv);
            }
        }
        Ok(res)
    };

    if (is_admin || is_teacher) && !currently_observing {
        let user = db::user_prefs(pool, me).await?.ok_or(Fallback("user row"))?;
        let prefs = decode_prefs_hash(user.preferences.as_deref())?;
        let disabled = pref_hash_get(&prefs, "elementary_dashboard_disabled").is_some_and(|v| {
            !matches!(v, Yaml::Nil | Yaml::Bool(false))
        });
        if disabled {
            return finish(false, false);
        }
    }

    let raw_settings_list = db::k5_root_account_settings(pool).await?;
    let mut k5_ids: HashSet<i64> = HashSet::new();
    let mut classic_ids: HashSet<i64> = HashSet::new();
    for raw in &raw_settings_list {
        let parsed = decode_prefs_hash(Some(raw))?;
        if let Some(Yaml::Array(arr)) = pref_hash_get(&parsed, "k5_accounts") {
            for v in arr {
                if let Yaml::Int(id) = v {
                    k5_ids.insert(*id);
                }
            }
        }
        if let Some(Yaml::Array(arr)) = pref_hash_get(&parsed, "k5_classic_font_accounts") {
            for v in arr {
                if let Yaml::Int(id) = v {
                    classic_ids.insert(*id);
                }
            }
        }
    }
    classic_ids.retain(|id| k5_ids.contains(id));

    if k5_ids.is_empty() {
        return finish(false, false);
    }
    let assoc_ids = if currently_observing {
        let obs_id = selected_observed_user.unwrap();
        match db::observer_k5_course_account_ids(pool, me, obs_id).await? {
            Some(ids) => ids,
            None => db::user_k5_associated_account_ids(pool, obs_id).await?,
        }
    } else {
        db::user_k5_associated_account_ids(pool, me).await?
    };
    let show_k5 = assoc_ids.iter().any(|id| k5_ids.contains(id));
    let use_classic = show_k5 && assoc_ids.iter().any(|id| classic_ids.contains(id));
    finish(show_k5, use_classic)
}

async fn find_or_create_mcc_account(
    pool: &canvas_db::PgPool,
    root_id: i64,
    root_settings_raw: Option<&str>,
    from_settings: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    if let Some(id) = db::find_mcc_account_id(pool, root_id, from_settings).await? {
        return Ok(id);
    }
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut rand_bytes = [0u8; 40];
    getrandom::fill(&mut rand_bytes).expect("OS randomness");
    let uuid: String = rand_bytes
        .iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect();
    let lti_guid = format!("{uuid}:canvas-lms");
    let mcc_id = db::create_mcc_account(pool, root_id, &uuid, &lti_guid, now).await?;
    let mut settings = decode_prefs_hash(root_settings_raw)?;
    pref_hash_set(
        &mut settings,
        "manually_created_courses_account_id",
        Yaml::Int(mcc_id),
    );
    db::update_account_settings(pool, root_id, &yaml::encode(&Yaml::Hash(settings)), now).await?;
    Ok(mcc_id)
}
