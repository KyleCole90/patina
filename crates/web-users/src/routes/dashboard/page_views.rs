//! Dashboard HTML views & view-switching endpoints:
//! - `GET /` (`users#user_dashboard`)
//! - `GET /dashboard` (301 redirect to `/`)
//! - `GET /dashboard-sidebar` (`users#dashboard_sidebar`)
//! - `GET /dashboard/stream_items` (`users#dashboard_stream_items`)
//! - `GET/PUT /dashboard/view` (`users#dashboard_view`)
//! - `GET /api/v1/show_k5_dashboard` (`users#show_k5_dashboard`)

pub use canvas_web_core::routes::dashboard::page_views::*;
use std::collections::{HashMap, HashSet};

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::dashboard_rows as db;
use canvas_db::unported;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{Datelike, Duration, NaiveTime};
use serde_json::{Map, Value, json};

use super::cards::{map_courses_for_menu_parts, menu_courses};
use super::{
    Outcome, Perm, decode_prefs_hash, pref_hash_get, pref_hash_set, read_all_nicknames,
    read_pref_map, require_user, resolve_course_image,
};
use crate::AppState;
/// `ERB::Util.html_escape`.
use crate::redirect::html_escape as erb_escape;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::rce::{RceContext, RceInputs, rce_js_env_base};
use crate::page::{self, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

// ============================================================================
// GET /dashboard -> widget/educator dashboard OR 301 Moved Permanently to /
// ============================================================================

pub async fn dashboard_redirect(State(app): State<AppState>, req: Request) -> Response {
    let cookie_hdr = req
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let headers = req.headers().clone();
    page::serve(app, req, move |req| dashboard_redirect_action(req, cookie_hdr, headers)).await
}

async fn dashboard_redirect_action(mut req: Req, cookie_hdr: Option<String>, headers: axum::http::HeaderMap) -> Outcome {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `reject_student_view_student` on `users#user_dashboard`
    if shell.fake_student() {
        return crate::routes::users::reject_student_view_page(&req, &shell, &headers).await;
    }
    let pool = req.ctx.app.db.default_pool();
    let root_id = shell.root.id;
    let flag_env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::account(&flag_env, root_id).await?;
    if shell.flag(Owner::Root, "widget_dashboard")
        || shell.flag(Owner::Root, "educator_dashboard")
        || flag_env.feature_allowed(&root_target, "widget_dashboard").await?
    {
        let me = shell.user.id;
        let user_row = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
        let prefs_vec = decode_prefs_hash(user_row.preferences.as_deref())?;
        let obs = load_observed_users(pool, &req, &shell, cookie_hdr.as_deref()).await?;
        if let Some(res) = try_render_widget_or_educator_dashboard(
            &req,
            &shell,
            &flag_env,
            &root_target,
            &prefs_vec,
            &obs,
        )
        .await?
        {
            return Ok(res);
        }
    }
    // `redirect_to dashboard_url, status: :moved_permanently`; `Shell::load`
    // already sent session state a page can't render to Rails, and a
    // redirect keeps the flash
    let mut res = crate::redirect::found(&format!("{}/", shell.base_url));
    *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
    Ok(cache_buster(&headers, res))
}

/// The `cache_buster` after_action: no-store unless the request is an XHR,
/// which keeps Rails' default `Cache-Control` (`no-cache` on a redirect).
fn cache_buster(headers: &axum::http::HeaderMap, mut res: Response) -> Response {
    if crate::page::error_pages::is_xhr(headers) {
        if res.status().is_redirection() {
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        return res;
    }
    crate::routes::auth::login_redirect::no_cache(res)
}

// ============================================================================
// GET / (`users#user_dashboard`)
// ============================================================================

pub async fn user_dashboard(State(app): State<AppState>, req: Request) -> Response {
    let cookie_hdr = req
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| user_dashboard_action(req, cookie_hdr, headers)).await
}

async fn user_dashboard_action(mut req: Req, cookie_hdr: Option<String>, headers: axum::http::HeaderMap) -> Outcome {
    // user_dashboard does not whitelist query parameters. Only the
    // registration callback and load_user consult them before rendering.
    let has_reg_success = req.params.has("registration_success");
    if let Some(res) = crate::routes::users::become_user_redirect_at(
        &req.ctx,
        &req.params,
        &req.base_url(),
        &headers,
        "/",
    )
    .await?
    {
        return Ok(res);
    }
    req.ctx.localized = true;
    let shell = Shell::load_k5_observed(&req, None, cookie_hdr.as_deref()).await?;
    // `reject_student_view_student` on `users#user_dashboard`
    if shell.fake_student() {
        return crate::routes::users::reject_student_view_page(&req, &shell, &headers).await;
    }
    let k5 = shell.k5_user;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let root_id = shell.root.id;

    let user_row = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let prefs_vec = decode_prefs_hash(user_row.preferences.as_deref())?;

    let flag_env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::account(&flag_env, root_id).await?;

    let obs = load_observed_users(pool, &req, &shell, cookie_hdr.as_deref()).await?;

    // Widget / Educator Dashboard (`UsersController#user_dashboard:410-475`)
    // `should_show_widget_dashboard?` is false for `k5_user?`
    if !k5
        && (shell.flag(Owner::Root, "widget_dashboard")
            || shell.flag(Owner::Root, "educator_dashboard")
            || flag_env.feature_allowed(&root_target, "widget_dashboard").await?)
    {
        if let Some(res) = try_render_widget_or_educator_dashboard(
            &req,
            &shell,
            &flag_env,
            &root_target,
            &prefs_vec,
            &obs,
        )
        .await?
        {
            return Ok(res);
        }
    }

    let incomplete_reg = if has_reg_success {
        Value::Bool(db::user_is_pre_registered(pool, me).await?)
    } else {
        Value::Null
    };

    let root_row = canvas_db::accounts_rows::find_account(pool, req.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let announcements =
        crate::routes::accounts::notifications_for_user_and_account(&req.ctx, me, &root_row, false)
            .await?;
    let announcements_html =
        render_account_notifications_in(pool, &shell.locale, &req.host, me, &announcements, false).await?;
    let pseud_id = req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref().map(|p| p.id));
    let facts = db::dashboard_html_facts(pool, me, pseud_id).await?;
    // users#user_dashboard sets no @current_conferences, so its
    // dashboard_messages partial never lists conferences
    // @pending_invitations: an invitation the session holds joins the list
    let session_uuid = req.ctx.session.as_ref().and_then(|s| s.enrollment_uuid.as_deref());
    let mut invitations_html = String::new();
    for inv in db::dashboard_invitations_with(pool, me, session_uuid).await? {
        invitations_html.push_str(&render_dashboard_invitation_in(&shell.locale, &inv, &req.ctx.csrf));
    }
    let roles = shell.roles();
    let is_observer = roles.contains(&"observer");

    let mut custom_colors = read_pref_map(pool, me, &prefs_vec, "custom_colors").await?;
    if !custom_colors.is_empty() && shell.flag(Owner::User, "high_contrast") {
        crate::routes::users::prefs::apply_contrast_colors(&mut custom_colors);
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
        Some(v) => crate::api::raised::yaml_as_json(v)?,
    };

    let planner_enabled = (facts.has_student_enrollment || is_observer)
        && !crate::routes::calendar::user_in_limited_access_account(&req.ctx, me).await?;
    let show_planner = effective_view == "planner" || k5;
    let show_recent_activity = effective_view == "activity";
    let show_cards = effective_view == "cards";

    // Build `manually_created_courses_account` (find existing or create like Rails).
    let mcc_from_settings = shell
        .root_settings
        .get("manually_created_courses_account_id")
        .and_then(|v| v.as_i64());
    let mcc_id = find_or_create_mcc_account_in(
        pool,
        root_id,
        shell.root.settings.as_deref(),
        mcc_from_settings,
        req.ctx.clock.now_naive(),
        &shell.locale,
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

    let creation = pflags
        .settle(&flag_env, |features| {
            course_creation_permissions(&Policy::new(&pfacts, features, now), &shell, mcc_id)
        })
        .await?;
    let show_create_btn = creation.mcc_create || creation.alternate_picker;
    let can_manage_vis = creation.manage_visibility;

    if planner_enabled {
        // If user has planner courses, build STUDENT_PLANNER_COURSES (same shape as menu courses without tabs).
        if !planner_courses.is_empty() {
            let fav_set: HashSet<i64> = db::favorite_context_ids(pool, me, "Course")
                .await?
                .into_iter()
                .collect();
            let mut sorted_pc = planner_courses;
            // non-ASCII names take their ICU order from Postgres
            let icu_ranks: Option<HashMap<i64, i64>> =
                if sorted_pc.iter().any(|c| !c.name.as_deref().unwrap_or("").is_ascii()) {
                    let names: Vec<String> = sorted_pc.iter().map(|c| c.name.clone().unwrap_or_default()).collect();
                    let ranks = db::icu_numeric_ranks(pool, &names).await?;
                    Some(sorted_pc.iter().zip(ranks).map(|(c, r)| (c.id, r)).collect())
                } else {
                    None
                };
            sorted_pc.sort_by(|a, b| {
                a.primary_enrollment_rank.cmp(&b.primary_enrollment_rank).then_with(|| match &icu_ranks {
                    Some(r) => r.get(&a.id).cmp(&r.get(&b.id)),
                    None => super::ascii_natural_cmp(a.name.as_deref().unwrap_or(""), b.name.as_deref().unwrap_or("")),
                })
            });
            // `polymorphic_url`: the routes' `HostUrl.protocol` and default host
            let pages_origin = format!("{}://{}", canvas_web_core::routes::context_pages::protocol(req.ctx.app.test_mode), shell.default_host);
            let mapped = map_courses_for_menu_parts(
                &req.ctx.app,
                &shell.locale,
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
        // `map_groups_for_planner(@current_user.current_groups)`
        groups_for_planner_json = Value::Array(
            db::user_current_groups_for_planner(pool, me)
                .await?
                .into_iter()
                .map(|(id, name)| {
                    json!({ "id": id, "assetString": format!("group_{id}"), "name": name, "url": format!("/groups/{id}") })
                })
                .collect(),
        );
    }

    // `check_incomplete_registration` (`ApplicationController`):
    let mut env = Map::new();
    env.insert("INCOMPLETE_REGISTRATION".into(), incomplete_reg);
    env.insert("USER_EMAIL".into(), json!(shell.email));
    if let Some(config) = dashboard_learning_agent(&req.ctx, me, &flag_env).await? {
        env.insert("ATHENA".into(), config);
    }
    env.insert("K5_USER".into(), json!(k5));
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
    env.insert("ALLOW_ELEMENTARY_DASHBOARD".into(), json!(shell.k5_disabled_user));
    env.insert(
        "CREATE_COURSES_PERMISSIONS".into(),
        json!({
            "PERMISSION": creation.permission,
            "RESTRICT_TO_MCC_ACCOUNT": creation.restrict_to_mcc,
            "VIEWABLE_ACCOUNT_IDS": creation.viewable_account_ids,
        }),
    );

    let can_add_observee = db::user_has_active_observer_links(pool, me).await?;
    env.insert("OBSERVED_USERS_LIST".into(), Value::Array(obs.users_json.clone()));
    env.insert("CAN_ADD_OBSERVEE".into(), json!(can_add_observee));
    let cards_prefetch_obs = if is_observer { obs.selected_id } else { None };

    if k5 {
        let mut hide_grades = true;
        for config in unported::k5_active_course_tab_configs(pool, me).await? {
            let config = crate::page::context::tab_configuration(config.as_deref())?;
            let hidden = config
                .iter()
                .find(|(id, _)| *id == page::nav::TabId::Builtin(page::nav::TAB_GRADES))
                .is_some_and(|&(_, h)| h);
            hide_grades &= hidden;
        }
        // `calendar_contexts.is_a?(Array) ? calendar_contexts : []`, whatever it holds
        let contexts = match read_pref_yaml(pool, me, &prefs_vec, "selected_calendar_contexts").await? {
            Some(a @ Yaml::Array(_)) => crate::api::raised::yaml_json_utc(&a)?,
            _ => json!([]),
        };
        // `settings[:calendar_contexts_limit] || 10`: any truthy value as stored
        let root_settings = match canvas_db::accounts::layout(pool, root_id).await?.and_then(|r| r.settings) {
            Some(text) => crate::api::raised::yaml(&text)?,
            None => Yaml::Nil,
        };
        let stored = root_settings.as_hash().and_then(|h| {
            h.iter().find_map(|(k, v)| matches!(k, Yaml::Symbol(k) if k == "calendar_contexts_limit").then_some(v))
        });
        let limit = match stored {
            None | Some(Yaml::Nil | Yaml::Bool(false)) => json!(10),
            Some(v) => crate::api::raised::yaml_json_utc(v)?,
        };
        // `enabled_account_calendars.select(&:enable_as_k5_account?)`, in the
        // order Rails' unordered query returns them
        let pref_id = |v: &Yaml| match v {
            Yaml::Int(n) => Some(*n),
            Yaml::Str(s) => crate::api::find::where_id(s),
            _ => None,
        };
        let enabled_pref: Vec<i64> = match read_pref_yaml(pool, me, &prefs_vec, "enabled_account_calendars").await? {
            Some(Yaml::Array(a)) => a.iter().filter_map(pref_id).collect(),
            Some(v) => pref_id(&v).into_iter().collect(),
            None => vec![],
        };
        let cals = canvas_db::calendar_rows::enabled_account_calendars(pool, me, &enabled_pref).await?;
        let account_calendar_contexts: Vec<Value> = if cals.is_empty() {
            vec![]
        } else {
            let cal_scope = GroupScope {
                accounts: cals.iter().map(|c| AccountId(c.id)).collect(),
                ..GroupScope::default()
            };
            let cal_facts = load_groups(pool, &cal_scope).await?;
            PolicyFlags::new(&req.ctx.app.flags)
                .settle(&flag_env, |features| {
                    let p = Policy::new(&cal_facts, features, req.ctx.clock.now_naive());
                    cals.iter()
                        .filter(|c| p.inherited_setting(AccountId(c.id), "enable_as_k5_account", false).0)
                        .map(|c| json!({ "asset_string": format!("account_{}", c.id), "name": c.name }))
                        .collect()
                })
                .await?
        };
        env.insert("HIDE_K5_DASHBOARD_GRADES_TAB".into(), json!(hide_grades));
        env.insert("SELECTED_CONTEXT_CODES".into(), contexts);
        env.insert("SELECTED_CONTEXTS_LIMIT".into(), limit);
        // `Rails.cache` is a null store in the test environment
        env.insert("INITIAL_NUM_K5_CARDS".into(), json!(5));
        let todos_new_tab = flag_env
            .feature_enabled(
                &Target::existing(&flag_env, canvas_db::feature_flags::ContextRef::User(me))
                    .await?,
                "open_todos_in_new_tab",
            )
            .await?;
        env.insert("OPEN_TEACHER_TODOS_IN_NEW_TAB".into(), json!(todos_new_tab));
        env.insert("ACCOUNT_CALENDAR_CONTEXTS".into(), Value::Array(account_calendar_contexts));
    }

    // CSS and JS bundles (in Rails order!)
    let mut css_bundles = Vec::new();
    if planner_enabled && !facts.has_non_student_enrollment {
        css_bundles.push("react_todo_sidebar");
    }
    let js_bundles = if k5 {
        css_bundles.extend(["k5_common", "k5_dashboard", "dashboard_card"]);
        if !shell.k5_classic_font && !shell.flag(Owner::User, "use_dyslexic_font") && !crate::page::mobile_device(&req) {
            css_bundles.push("k5_font");
        }
        vec!["k5_dashboard", "past_global_alert"]
    } else {
        css_bundles.push("dashboard");
        css_bundles.push("dashboard_card");
        // View calls `js_bundle :past_global_alert` inside `shared/_dashboard_messages` AFTER `js_bundle :dashboard`.
        vec!["dashboard", "past_global_alert"]
    };
    let l = shell.locale.as_str();
    let title = if k5 {
        crate::i18n::t_inferred(l, "Home", &[])
    } else {
        crate::i18n::t_inferred(l, "Dashboard", &[])
    };

    // Atom feed auto-discovery link in <head>
    let uuid = shell.user.uuid.as_deref().unwrap_or("");
    let atom_title = crate::redirect::html_escape(&crate::i18n::t(
        l,
        "users.user_atom_feed",
        "User Atom Feed (All Courses)",
        &[],
    ));
    let head_extra = format!(
        r#"<link rel="alternate" type="application/atom+xml" title="{atom_title}" href="/feeds/users/user_{uuid}.atom" />"#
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
        // `Time.zone.now.at_beginning_of_day` and the week in the user's zone
        let zone = shell.zone()?;
        let local_today = zone.today(now);
        let bod_esc = url_escape_iso(zone.beginning_of_day_utc(local_today));
        let push_k5_dates = || -> Result<(String, String, String, String), Fallback> {
            use chrono::Datelike;
            let iso = |dt: chrono::NaiveDateTime| {
                dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string().replace(':', "%3A")
            };
            let last_year = iso(today - chrono::Months::new(12));
            let next_year = iso(today + chrono::Months::new(12));
            let bow = local_today - chrono::Duration::days(i64::from(local_today.weekday().num_days_from_sunday()));
            let eow = bow + chrono::Duration::days(6);
            Ok((last_year, next_year, iso(zone.beginning_of_day_utc(bow)), iso(zone.end_of_day_utc(eow))))
        };
        if !is_observer || cards_prefetch_obs == Some(me) {
            if k5 {
                let (last_year, next_year, bow, eow) = push_k5_dates()?;
                if !graphql_dash {
                    content.push_str(&prefetch_xhr_tag("/api/v1/dashboard/dashboard_cards"));
                }
                for url in [
                    format!("/api/v1/planner/items?start_date={last_year}&order=asc&per_page=1"),
                    format!("/api/v1/planner/items?end_date={next_year}&order=desc&per_page=1"),
                    format!("/api/v1/planner/items?start_date={bow}&end_date={eow}&per_page=100"),
                    "/api/v1/users/self/missing_submissions?include%5B%5D=planner_overrides&filter%5B%5D=current_grading_period&filter%5B%5D=submittable&per_page=100".into(),
                ] {
                    content.push_str(&prefetch_xhr_tag(&url));
                }
            } else {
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
        } else {
            let obs_param = cards_prefetch_obs.map(|id| id.to_string()).unwrap_or_default();
            let mut obs_cids = if let Some(oid) = obs.selected_id {
                db::observer_course_ids(pool, me, oid).await?
            } else {
                vec![]
            };
            obs_cids.sort_unstable();
            let obs_cids_qs: String = obs_cids
                .iter()
                .map(|cid| format!("course_ids%5B%5D={cid}"))
                .collect::<Vec<_>>()
                .join("&");
            if !graphql_dash {
                content.push_str(&prefetch_xhr_tag(&format!(
                    "/api/v1/dashboard/dashboard_cards?observed_user_id={obs_param}"
                )));
            }
            if k5 {
                let (last_year, next_year, bow, eow) = push_k5_dates()?;
                for url in [
                    format!("/api/v1/planner/items?start_date={last_year}&include%5B%5D=account_calendars&include%5B%5D=all_courses&order=asc&per_page=1&observed_user_id={obs_param}"),
                    format!("/api/v1/planner/items?end_date={next_year}&include%5B%5D=account_calendars&include%5B%5D=all_courses&order=desc&per_page=1&observed_user_id={obs_param}"),
                    format!("/api/v1/planner/items?start_date={bow}&end_date={eow}&include%5B%5D=account_calendars&include%5B%5D=all_courses&per_page=100&observed_user_id={obs_param}"),
                    format!("/api/v1/users/self/missing_submissions?include%5B%5D=planner_overrides&filter%5B%5D=current_grading_period&filter%5B%5D=submittable&per_page=100&observed_user_id={obs_param}&{obs_cids_qs}"),
                ] {
                    content.push_str(&prefetch_xhr_tag(&url));
                }
            } else {
                content.push_str(&prefetch_xhr_tag(&format!(
                    "/api/v1/planner/items?start_date={six_mo_esc}&include%5B%5D=account_calendars&include%5B%5D=all_courses&filter=new_activity&order=asc&observed_user_id={obs_param}"
                )));
                content.push_str(&prefetch_xhr_tag(&format!(
                    "/api/v1/planner/items?end_date={bod_esc}&include%5B%5D=account_calendars&include%5B%5D=all_courses&order=desc&per_page=1&observed_user_id={obs_param}"
                )));
                content.push_str(&prefetch_xhr_tag(&format!(
                    "/api/v1/planner/items?start_date={bod_esc}&include%5B%5D=account_calendars&include%5B%5D=all_courses&observed_user_id={obs_param}"
                )));
                content.push_str(&prefetch_xhr_tag(&format!(
                    "/api/v1/users/self/missing_submissions?include%5B%5D=planner_overrides&filter%5B%5D=current_grading_period&filter%5B%5D=submittable&observed_user_id={obs_param}&{obs_cids_qs}"
                )));
            }
        }
    }

    content.push_str("<div id=\"dashboard\" class=\"ic-dashboard-app\">\n");
    content.push_str(&format!(
        "  <h1 class=\"screenreader-only\">{}</h1>\n",
        crate::redirect::html_escape(&title)
    ));
    content.push_str(&invitations_html);
    content.push_str(&format!("  <div id='announcementWrapper'>\n{announcements_html}</div>\n"));

    let info_icon = crate::redirect::html_escape(&crate::i18n::t(
        l,
        "global_message_icons.information",
        "information",
        &[],
    ));
    // users/_welcome
    if !facts.has_active_enrollment {
        let welcome_title = crate::redirect::html_escape(&crate::i18n::t(
            l,
            "users.welcome.welcome_to_happiness",
            "Welcome to Canvas!",
            &[],
        ));
        let msg = if facts.has_future_enrollment {
            crate::i18n::t(
                l,
                "users.welcome.unpublished_courses_message",
                "You've enrolled in one or more courses that have not started yet. Once\nthose courses are available, you will see information about them here\nand in the navigation on the left side. In the meantime, feel free to sign up for\nmore courses or set up your profile.\n",
                &[],
            )
        } else {
            crate::i18n::t(
                l,
                "users.welcome.no_courses_message",
                "You don't have any courses, so this page won't be very exciting for now.\nOnce you've created or signed up for courses, you'll start to see\nconversations from all of your classes.\n",
                &[],
            )
        };
        content.push_str(&format!(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      {info_icon}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        {welcome_title}\n      </h4>\n      <span class=\"notification_message\">\n        "
        ));
        content.push_str(&crate::redirect::html_escape(&msg));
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
        && !used_cc
        && !(k5 && roles.iter().all(|r| ["user", "student"].contains(r)));
    if show_cc {
        let notif_title = crate::redirect::html_escape(&crate::i18n::t_inferred(l, "Notifications", &[]));
        let notif_msg = crate::redirect::html_escape(&crate::i18n::t_inferred(
            l,
            "Tell us how and when you would like to be notified of events in Canvas.",
            &[],
        ));
        let notif_btn = crate::redirect::html_escape(&crate::i18n::t_inferred(l, "Notification Preferences", &[]));
        content.push_str(&format!(
            "<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      {info_icon}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h4 class=\"ic-notification__title\">\n        {notif_title}.\n      </h4>\n      <span class=\"notification_message\">\n        {notif_msg}\n      </span>\n    </div>\n    <div class=\"ic-notification__actions\">\n      <a class=\"Button Button--small Button--primary element_toggler_inst_focus_ring\" role=\"button\" href=\"/profile/communication\">{notif_btn}</a>\n    </div>\n  </div>\n</div>\n"
        ));
    }

    if k5 {
        content.push_str("    <div id=\"dashboard-app-container\"></div>\n</div>");
    } else {
    // dashboard_header_container
    let header_props = if instui_header {
        if show_create_btn {
            if subacct_picker {
                content.push_str("        <div id=\"create_course_modal_container\"></div>\n");
            } else {
                content.push_str(&render_new_course_form_in(l, &req.ctx.csrf.token, can_manage_vis));
            }
        }
        let props = json!({
            "startNewCourseVisible": show_create_btn,
            "viewGradesUrl": "/grades",
        })
        .to_string();
        erb_escape(&props)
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
        "    <div\n      id=\"dashboard-activity\"\n      class=\"ic-Dashboard-Activity\"\n      style=\"display: {}\"\n    >\n      <!-- this will be populated via xhr from UsersController::dashboard_stream_items when someone selects the stream-items dashboard option -->\n    </div>\n",
        if show_recent_activity { "block" } else { "none" }
    ));

    // shared/_dashboard_card
    if show_cards {
        if is_observer && cards_prefetch_obs.is_some() {
            let obs_param = cards_prefetch_obs.unwrap();
            if !graphql_dash {
                content.push_str(&prefetch_xhr_tag(&format!(
                    "/api/v1/dashboard/dashboard_cards?observed_user_id={obs_param}"
                )));
            }
            content.push_str(&prefetch_xhr_tag(&format!(
                "/dashboard-sidebar?observed_user_id={obs_param}"
            )));
        } else {
            if !graphql_dash {
                content.push_str(&prefetch_xhr_tag("/api/v1/dashboard/dashboard_cards"));
            }
            content.push_str(&prefetch_xhr_tag("/dashboard-sidebar"));
        }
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
    }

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
        title: Some(title),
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
    let mut res = page::render(&req, &shell, page).await?;
    apply_clear_observer_cookie(&mut res, &obs);
    Ok(res)
}

struct ObservedUsersState {
    users_json: Vec<Value>,
    selected_id: Option<i64>,
    clear_cookie_name: Option<String>,
}

fn apply_clear_observer_cookie(res: &mut Response, obs: &ObservedUsersState) {
    if let Some(ref name) = obs.clear_cookie_name {
        let val = format!("{name}=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT");
        if let Ok(hv) = HeaderValue::from_str(&val) {
            res.headers_mut().append(header::SET_COOKIE, hv);
        }
    }
}

/// `ObserverEnrollmentsHelper#observed_users(@current_user, session)`.
async fn load_observed_users(
    pool: &canvas_db::PgPool,
    req: &Req,
    shell: &Shell,
    cookie_hdr: Option<&str>,
) -> Result<ObservedUsersState, Fallback> {
    let me = shell.user.id;
    let root_id = shell.root.id;
    let now = req.ctx.clock.now_naive();
    let (has_own, mut obs_rows) = db::observer_k5_users(pool, me).await?;

    if obs_rows.len() > 1 {
        // `Canvas::ICU.collation_key(sortable_name)`, then id, as dense ranks
        let names: Vec<String> = obs_rows.iter().map(|(_, n)| n.clone().unwrap_or_default()).collect();
        let ranks = crate::routes::calendar::icu_ranks(pool, &names).await?;
        let mut keyed: Vec<(usize, i64, Option<String>)> =
            obs_rows.drain(..).zip(ranks).map(|((uid, sname), r)| (r, uid, sname)).collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        obs_rows = keyed.into_iter().map(|(_, uid, sname)| (uid, sname)).collect();
    }

    let mut uids: Vec<i64> = Vec::with_capacity(obs_rows.len() + usize::from(has_own));
    if has_own {
        uids.push(me);
    }
    for (uid, _) in &obs_rows {
        if !uids.contains(uid) {
            uids.push(*uid);
        }
    }

    let cookie_name = format!("k5_observed_user_for_{me}");
    let cookie_val = cookie_value(cookie_hdr, &cookie_name);
    let selected_id = cookie_val
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| uids.contains(id))
        .or_else(|| uids.first().copied());
    let clear_cookie_name = if cookie_val.is_some() && selected_id.is_some() && selected_id == uids.first().copied() {
        Some(cookie_name)
    } else {
        None
    };

    if uids.is_empty() {
        return Ok(ObservedUsersState {
            users_json: vec![],
            selected_id: None,
            clear_cookie_name,
        });
    }

    let need = canvas_serializers::Need {
        users: uids.clone(),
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
    let users_json: Result<Vec<Value>, canvas_serializers::ProjectionError> = sflags
        .settle(&senv, |f| {
            let p = Policy::new(&sfacts, f, now);
            let view = canvas_serializers::View {
                p: &p,
                rows: &srows,
                viewer: Some(me),
                domain_root: root_id,
                origin: &origin,
            };
            let mut out = Vec::with_capacity(uids.len());
            for &uid in &uids {
                let uj = view.user_json(&canvas_serializers::user::UserArgs {
                    user: uid,
                    includes: &includes,
                    course: None,
                    enrollments: None,
                    excludes: &excludes,
                })?;
                out.push(Value::Object(uj));
            }
            Ok(out)
        })
        .await?;

    let mut users_json = users_json?;
    let zone = shell.zone()?;
    for u in &mut users_json {
        if let Value::Object(o) = u {
            crate::page::env_helpers::localize_times(o, &["created_at"], &zone);
        }
    }
    Ok(ObservedUsersState {
        users_json,
        selected_id,
        clear_cookie_name,
    })
}

/// `get_preference(key)`: the inline value, or the `user_preference_values` row when inline is `:external`.
async fn read_pref_yaml(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
    key: &str,
) -> Result<Option<Yaml>, Fallback> {
    match pref_hash_get(prefs, key) {
        None | Some(Yaml::Nil) => Ok(None),
        Some(Yaml::Symbol(s)) if s == "external" => {
            let Some(row) = db::get_pref_value(pool, user_id, key, None).await? else {
                return Ok(None);
            };
            let Some(raw) = row.value.filter(|v| !v.trim().is_empty()) else {
                return Ok(None);
            };
            match crate::api::raised::yaml(&raw)? {
                Yaml::Nil => Ok(None),
                v => Ok(Some(v)),
            }
        }
        Some(other) => Ok(Some(other.clone())),
    }
}

async fn read_pref_json_value(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
    key: &str,
) -> Result<Option<Value>, Fallback> {
    read_pref_yaml(pool, user_id, prefs, key).await?.map(|v| crate::api::raised::yaml_json(&v)).transpose()
}

fn default_educator_layout() -> Value {
    json!({
        "columns": 2,
        "widgets": [
            {
                "id": "educator-announcement-creation-widget",
                "type": "educator_announcement_creation",
                "position": { "col": 1, "row": 1, "relative": 1 },
                "title": "Announcement Creation"
            },
            {
                "id": "educator-todo-list-widget",
                "type": "educator_todo_list",
                "position": { "col": 2, "row": 1, "relative": 2 },
                "title": "Todo List"
            },
            {
                "id": "educator-content-quality-widget",
                "type": "educator_content_quality",
                "position": { "col": 1, "row": 2, "relative": 3 },
                "title": "Content Quality"
            }
        ]
    })
}

fn sanitize_educator_config(mut config: Map<String, Value>) -> Value {
    let has_layout_obj = config.get("layout").is_some_and(Value::is_object);
    if !has_layout_obj {
        config.insert("layout".into(), default_educator_layout());
    }
    if let Some(Value::Object(layout)) = config.get_mut("layout") {
        let filtered: Vec<Value> = match layout.get("widgets") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter(|w| {
                    w.as_object()
                        .and_then(|o| o.get("type"))
                        .and_then(Value::as_str)
                        .is_some_and(|t| {
                            matches!(
                                t,
                                "educator_announcement_creation"
                                    | "educator_todo_list"
                                    | "educator_content_quality"
                            )
                        })
                })
                .cloned()
                .collect(),
            _ => vec![],
        };
        layout.insert("widgets".into(), Value::Array(filtered));
    }
    Value::Object(config)
}

/// UsersController#load_dashboard_learning_agent_env. The private
/// service settings are never forwarded to the client wholesale.
async fn dashboard_learning_agent(
    ctx: &crate::ctx::Ctx,
    me: i64,
    flags: &Env<'_>,
) -> Result<Option<Value>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let roots = canvas_db::graphql_people::associated_root_accounts_for_users(pool, &[me]).await?;
    let mut allowed = false;
    for &id in roots.get(&me).into_iter().flatten() {
        let target = Target::account(flags, id).await?;
        if flags.feature_allowed(&target, "athena_learning_agent_button").await? {
            allowed = true;
            break;
        }
    }
    if !allowed {
        return Ok(None);
    }
    for id in db::dashboard_student_courses(pool, me).await? {
        let Some(course) = Target::load(flags, canvas_db::feature_flags::ContextRef::Course(id)).await? else {
            continue;
        };
        if !flags.feature_enabled(&course, "athena_learning_agent_button").await? {
            continue;
        }
        let raw = crate::dynamic_settings::find(None).tree("private")
            .get_failsafe(Some(pool), ctx.app.test_mode, "athena.yml").await;
        let settings = crate::api::raised::yaml(raw.as_deref().unwrap_or("{}"))?;
        let key = settings.get("oauth_client_id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
        let authenticated = match key {
            Some(id) => db::dashboard_agent_authenticated(pool, me, id, ctx.clock.now_naive()).await?,
            None => false,
        };
        return Ok(Some(json!({
            "authenticated": authenticated,
            "launch_domain": settings.get("launch_domain").and_then(Yaml::as_str),
            "launch_path": settings.get("launch_path").and_then(Yaml::as_str),
        })));
    }
    Ok(None)
}

/// Renders the Widget or Educator Dashboard (`UsersController#user_dashboard:410-475`)
/// when `should_show_widget_dashboard?` is true; returns `Ok(None)` otherwise.
async fn try_render_widget_or_educator_dashboard(
    req: &Req,
    shell: &Shell,
    flag_env: &Env<'_>,
    root_target: &Target,
    prefs_vec: &[(Yaml, Yaml)],
    obs: &ObservedUsersState,
) -> Result<Option<Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let wf = db::user_widget_dashboard_flags(pool, me).await?;

    let show_educator = shell.flag(Owner::Root, "educator_dashboard") && wf.is_educator;
    let show_widget = if show_educator {
        true
    } else {
        let widget_allowed = shell.flag(Owner::Root, "widget_dashboard")
            || flag_env.feature_allowed(root_target, "widget_dashboard").await?;
        // `prefers_widget_dashboard?` returns the stored value, so any
        // Ruby-truthy preference (e.g. "yes") opts in.
        let prefers_widget = !matches!(
            pref_hash_get(prefs_vec, "widget_dashboard_user_preference"),
            None | Some(Yaml::Nil | Yaml::Bool(false))
        );
        if !widget_allowed || !prefers_widget {
            false
        } else if wf.has_observer_enrollment {
            obs.selected_id.is_some_and(|id| id != me)
        } else {
            !wf.has_active_non_student && !wf.has_account_membership
        }
    };

    if !show_widget {
        return Ok(None);
    }
    let custom_colors = read_pref_map(pool, me, prefs_vec, "custom_colors").await?;
    let root_default_view = shell
        .root_settings
        .get("default_dashboard_view")
        .and_then(|v| v.as_str());
    let pref_dashboard_view = pref_hash_get(prefs_vec, "dashboard_view").and_then(|v| v.as_str());
    let dashboard_view = pref_dashboard_view.or(root_default_view).unwrap_or("cards");
    let hide_overlays = match pref_hash_get(prefs_vec, "hide_dashcard_color_overlays") {
        None | Some(Yaml::Nil) => Value::Null,
        Some(v) => crate::api::raised::yaml_as_json(v)?,
    };
    let learner_tab = match read_pref_json_value(pool, me, prefs_vec, "learner_dashboard_tab_selection").await? {
        Some(Value::String(s)) if !s.is_empty() => s,
        _ => "dashboard".to_string(),
    };
    let sa_target = Target::account(flag_env, shell.site_admin).await?;
    let unified_flag = flag_env
        .feature_enabled(&sa_target, "platform_ui_unified_widgets_dashboard")
        .await?;

    let mut env = Map::new();
    let (css_bundles, body_classes) = if show_educator {
        let raw_cfg = match read_pref_json_value(pool, me, prefs_vec, "educator_dashboard_config").await? {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        let educator_config = sanitize_educator_config(raw_cfg);
        let rce = rce_js_env_base(&RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::User,
            account_chain: None,
        })
        .await?;
        for (k, v) in rce {
            env.insert(k, v);
        }
        env.insert("RICH_CONTENT_CAN_UPLOAD_FILES".into(), json!(false));
        env.insert("RICH_CONTENT_CAN_EDIT_FILES".into(), json!(false));
        env.insert("RICH_CONTENT_FILES_TAB_DISABLED".into(), json!(true));
        env.insert("RICH_CONTENT_INST_RECORD_TAB_DISABLED".into(), json!(true));
        env.insert("RICH_CONTENT_AI_TEXT_TOOLS".into(), json!(false));
        env.insert("context_asset_string".into(), json!(format!("user_{me}")));
        env.insert(
            "PREFERENCES".into(),
            json!({
                "dashboard_view": dashboard_view,
                "hide_dashcard_color_overlays": hide_overlays,
                "custom_colors": custom_colors,
                "learner_dashboard_tab_selection": learner_tab,
                "widget_dashboard_config": educator_config,
            }),
        );
        env.insert(
            "DASHBOARD_FEATURES".into(),
            json!({
                "platform_ui_unified_widgets_dashboard": unified_flag,
                "educator_dashboard": true,
            }),
        );
        (vec!["dashboard_card", "educator_dashboard"], vec!["educator-dashboard"])
    } else {
        let observed_user = obs.selected_id.filter(|&id| id != me);
        let course_data = fetch_courses_with_grades(
            req,
            shell,
            flag_env,
            me,
            observed_user,
            prefs_vec,
            &custom_colors,
        )
        .await?;
        let widget_config = match read_pref_json_value(pool, me, prefs_vec, "widget_dashboard_config").await? {
            Some(v) if !v.is_null() => v,
            _ => json!({}),
        };
        let can_add_observee = db::user_has_active_observer_links(pool, me).await?;
        let dark_mode_pref = matches!(
            pref_hash_get(prefs_vec, "widget_dashboard_dark_mode"),
            Some(Yaml::Bool(true))
        );
        let dark_mode_flag = flag_env
            .feature_enabled(root_target, "widget_dashboard_dark_mode")
            .await?;

        env.insert(
            "PREFERENCES".into(),
            json!({
                "dashboard_view": dashboard_view,
                "hide_dashcard_color_overlays": hide_overlays,
                "custom_colors": custom_colors,
                "learner_dashboard_tab_selection": learner_tab,
                "widget_dashboard_config": widget_config,
            }),
        );
        env.insert("OBSERVED_USERS_LIST".into(), Value::Array(obs.users_json.clone()));
        env.insert("OBSERVED_USER_ID".into(), json!(observed_user));
        env.insert("CAN_ADD_OBSERVEE".into(), json!(can_add_observee));
        env.insert("SHARED_COURSE_DATA".into(), Value::Array(course_data));
        env.insert("WIDGET_DASHBOARD_DARK_MODE".into(), json!(dark_mode_pref));
        env.insert(
            "DASHBOARD_FEATURES".into(),
            json!({
                "widget_dashboard_dark_mode": dark_mode_flag,
                "platform_ui_unified_widgets_dashboard": unified_flag,
                "educator_dashboard": false,
            }),
        );
        (vec!["dashboard_card"], vec![])
    };

    let page = Page {
        title: None,
        js_bundles: vec!["widget_dashboard"],
        css_bundles,
        env,
        crumbs: vec![],
        tabs: None,
        active_tab: None,
        context_asset: None,
        context_in_env: false,
        content: String::new(),
        right_side: None,
        show_footer: false,
        context: None,
        instui_topnav: false,
        body_classes,
        ..Page::default()
    };
    let mut res = page::render(req, shell, page).await?;
    apply_clear_observer_cookie(&mut res, obs);
    Ok(Some(res))
}

/// `UsersController#fetch_courses_with_grades(observed_user = nil)`.
async fn fetch_courses_with_grades(
    req: &Req,
    shell: &Shell,
    flag_env: &Env<'_>,
    me: i64,
    observed_user: Option<i64>,
    prefs_vec: &[(Yaml, Yaml)],
    custom_colors: &Map<String, Value>,
) -> Result<Vec<Value>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let target_user = observed_user.unwrap_or(me);

    let (menu_courses, _) = menu_courses(&req.ctx, target_user, observed_user, Some(50)).await?;
    if menu_courses.is_empty() {
        return Ok(vec![]);
    }
    let menu_ids: Vec<i64> = menu_courses.iter().map(|c| c.id).collect();
    let grade_rows = db::widget_course_grade_rows(pool, target_user, &menu_ids).await?;
    let by_course: HashMap<i64, db::WidgetCourseGradeRow> = grade_rows
        .into_iter()
        .map(|r| (r.course_id, r))
        .collect();

    let obs_linked_set: Option<HashSet<i64>> = if let Some(obs_uid) = observed_user {
        Some(db::observer_course_ids(pool, me, obs_uid).await?.into_iter().collect())
    } else {
        None
    };

    let mut filtered_rows: Vec<&db::WidgetCourseGradeRow> = Vec::new();
    for mc in &menu_courses {
        let Some(row) = by_course.get(&mc.id) else {
            continue;
        };
        if matches!(row.enrollment_workflow_state.as_str(), "invited" | "creation_pending") {
            continue;
        }
        let date_in_past = if let Some(end_at) = row.section_end_at {
            end_at < now
        } else if let Some(conclude_at) = row.course_conclude_at {
            conclude_at < now
        } else {
            false
        };
        if date_in_past || row.homeroom_course {
            continue;
        }
        if let Some(ref obs_set) = obs_linked_set {
            if !obs_set.contains(&row.course_id) {
                continue;
            }
        }
        filtered_rows.push(row);
    }

    if filtered_rows.is_empty() {
        return Ok(vec![]);
    }

    let cids: Vec<CourseId> = filtered_rows.iter().map(|r| CourseId(r.course_id)).collect();
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: cids,
        accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
        ..GroupScope::default()
    };
    let pfacts = load_groups(pool, &scope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);

    let can_read_map: HashMap<i64, bool> = pflags
        .settle(flag_env, |features| {
            let p = Policy::new(&pfacts, features, now);
            let mut m = HashMap::new();
            for row in &filtered_rows {
                let Some(course) = p.facts.courses.get(&CourseId(row.course_id)) else {
                    continue;
                };
                let is_admin_viewer = p.grants(course, Some(UserId(me)), "view_all_grades")
                    || p.grants(course, Some(UserId(me)), "manage_grades");
                let c_settings = canvas_policy::facts::Settings::parse(row.course_settings.as_deref());
                let can_read = if target_user == me {
                    !c_settings.truthy("hide_final_grades") || is_admin_viewer
                } else {
                    // `observer_enrollment.user == @current_user` always satisfies `Enrollment#read_grades`.
                    true
                };
                m.insert(row.course_id, can_read);
            }
            m
        })
        .await?;

    let nicks = read_all_nicknames(pool, me, prefs_vec).await?;
    let image_origin = format!("{}://{}", crate::routes::context_pages::protocol(req.ctx.app.test_mode), shell.default_host);

    let mut items: Vec<(String, Value)> = Vec::with_capacity(filtered_rows.len());
    for row in &filtered_rows {
        let can_read = can_read_map.get(&row.course_id).copied().unwrap_or(false);
        let settings = canvas_policy::facts::Settings::parse(row.course_settings.as_deref());

        let (display_grade, grading_scheme, last_updated) = if can_read {
            let allow_override = settings.truthy("allow_final_grade_override");
            let score = if allow_override && row.override_score.is_some() {
                row.override_score
            } else {
                row.current_score
            };
            let scheme = if settings.truthy("grading_standard_enabled") && row.grading_standard_id.is_some() {
                if let Some(raw_gs) = row.grading_standard_data.as_deref() {
                    let parsed = crate::api::raised::yaml(raw_gs)?;
                    crate::api::raised::yaml_json(&parsed)?
                } else {
                    json!("percentage")
                }
            } else {
                json!("percentage")
            };
            let upd = row
                .score_updated_at
                .map(|t| Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()))
                .unwrap_or(Value::Null);
            (json!(score), scheme, upd)
        } else {
            (Value::Null, json!("percentage"), Value::Null)
        };

        let orig_name = row.course_name.as_deref().unwrap_or("");
        let display_name = nicks
            .get(&row.course_id)
            .map(String::as_str)
            .unwrap_or(orig_name);
        let asset_key = format!("course_{}", row.course_id);
        let color = custom_colors.get(&asset_key).cloned().unwrap_or(Value::Null);
        let img = resolve_course_image(pool, row.course_id, &settings, &image_origin).await?;

        let obj = json!({
            "courseId": row.course_id.to_string(),
            "courseCode": row.course_code.as_deref().unwrap_or("N/A"),
            "courseName": display_name,
            "originalName": orig_name,
            "currentGrade": display_grade,
            "gradingScheme": grading_scheme,
            "lastUpdated": last_updated,
            "courseColor": color,
            "term": row.term_name,
            "image": img,
        });
        items.push((display_name.to_lowercase(), obj));
    }

    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(items.into_iter().map(|(_, v)| v).collect())
}

fn prefetch_xhr_tag(url: &str) -> String {
    // `to_json` escapes `&`, `<` and `>`
    let url_json = serde_json::to_string(url).unwrap().replace('&', "\\u0026").replace('<', "\\u003c").replace('>', "\\u003e");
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

/// `shared/_dashboard_invitation`.
pub(crate) fn render_dashboard_invitation(inv: &db::DashboardInvitationRow, csrf: &crate::ctx::Csrf) -> Result<String, Fallback> {
    Ok(render_dashboard_invitation_in("en", inv, csrf))
}

/// `AttachmentLocationTagger.tag_url`: `location=` added to each file or
/// `media_attachments_iframe` path not preceded by a letter, digit or `:`.
fn tag_attachment_urls(html: &str, location: &str) -> String {
    use std::sync::LazyLock;
    static FILE_URL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"/(?:[A-Za-z0-9_-]+/\d+(?:~\d+)?/)?(?:files/\d+(?:~\d+)?(?:/[A-Za-z0-9_-]+)?|media_attachments_iframe/\d+(?:~\d+)?)(?:\?[^"'<>]*)?"#,
        )
        .expect("file url regex")
    });
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut at = 0;
    while let Some(m) = FILE_URL.find_at(html, at) {
        // `(?<![a-zA-Z0-9:])`
        if html[..m.start()].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == ':') {
            at = m.start() + 1;
            continue;
        }
        let (url, fragment) = match m.as_str().split_once('#') {
            Some((u, f)) => (u, Some(f)),
            None => (m.as_str(), None),
        };
        out.push_str(&html[copied..m.start()]);
        out.push_str(url);
        out.push(if url.contains('?') { '&' } else { '?' });
        out.push_str("location=");
        out.push_str(location);
        if let Some(f) = fragment {
            out.push('#');
            out.push_str(f);
        }
        copied = m.end();
        at = m.end();
    }
    out.push_str(&html[copied..]);
    out
}

/// `shared/_account_notification` for each of `list` with the partial's
/// strings in `locale`; `for_display` is `@for_display`, which drops the
/// close button.
pub(crate) async fn render_account_notifications_in(
    pool: &canvas_db::PgPool,
    locale: &str,
    host_with_port: &str,
    me: i64,
    list: &[canvas_db::accounts_ext_rows::AccountNotificationRow],
    for_display: bool,
) -> Result<String, Fallback> {
    let l = locale;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let mut out = String::new();
    for n in list {
        // `notification_icon_type`, `notification_icon_classname`, `notification_container_classname`
        let icon_type = match n.icon.as_deref() {
            Some("help") => "warning",
            Some("people" | "file" | "group") => "information",
            Some("calendar_icon") => "calendar",
            Some(other) => other,
            None => "warning",
        };
        let icon_class = match icon_type {
            "information" => "icon-info".to_string(),
            "calendar" => "icon-calendar-month".to_string(),
            "question" => "icon-question".to_string(),
            _ => "icon-warning".to_string(),
        };
        let container = match icon_type {
            "error" => "danger",
            "question" | "calendar" | "information" => "info",
            _ => "alert",
        };
        // `accessible_message_icon_text`
        let icon_text = match icon_type {
            "information" | "error" | "question" | "calendar" | "announcement" | "invitation" => icon_type,
            _ => "warning",
        };
        let icon_text = erb_escape(&crate::i18n::t(l, &format!("global_message_icons.{icon_text}"), icon_text, &[]));
        let message = match n.message.as_deref() {
            None => String::new(),
            Some(m) => {
                let mut m = m.to_string();
                for (open, close) in [("{{", "}}"), ("{{", "%7D%7D"), ("%7B%7B", "}}"), ("%7B%7B", "%7D%7D")] {
                    m = m.replace(&format!("{open}ACCOUNT_DOMAIN{close}"), host_with_port);
                }
                for (open, close) in [("{{", "}}"), ("{{", "%7D%7D"), ("%7B%7B", "}}"), ("%7B%7B", "%7D%7D")] {
                    m = m.replace(&format!("{open}CANVAS_USER_ID{close}"), &me.to_string());
                }
                // `user_content(..., safe_html: true, location: notification.asset_string)`
                tag_attachment_urls(&m, &format!("account_notification_{}", n.id))
            }
        };
        let from = if Some(n.account_id) == site_admin {
            crate::i18n::t_wrapped(l, "", "This is an announcement from *Canvas Administration*", &[], &["<b>\\1</b>"])
        } else {
            let name = canvas_db::accounts_rows::find_account(pool, n.account_id)
                .await?
                .and_then(|a| a.name)
                .unwrap_or_default();
            crate::i18n::t_wrapped(l, "", "This is an announcement from *%{name}*", &[("name", &name)], &["<b>\\1</b>"])
        };
        let actions = if for_display {
            String::new()
        } else {
            let close = erb_escape(&crate::i18n::t(l, "shared.account_notification.close", "close", &[]));
            format!("    <div class=\"ic-notification__actions\">\n      <a href=\"#\" class=\"Button Button--icon-action\" onClick='showGlobalAlert()' data-url=\"/dashboard/account_notifications/{}\" data-remove=\".ic-notification\" title=\"{close}\" role=\"button\">\n        <i class=\"icon-x\"></i>\n        <span class=\"screenreader-only\">{close}</span>\n      </a>\n    </div>\n    <script>\n      function showGlobalAlert() {{\n        const event = new Event('globalAlertShouldRender')\n        document.dispatchEvent(event)\n      }}\n    </script>\n", n.id)
        };
        out.push_str(&format!(
            "\n<div class=\"ic-notification ic-notification--admin-created ic-notification--{container} account_notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"{icon_class}\"></i>\n    <span class=\"screenreader-only\">\n      {icon_text}\n    </span>\n  </div>\n\n<div class=\"notification_account_content\">\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <h2 class=\"ic-notification__title\">\n        {}\n      </h2>\n      <span class=\"notification_message\">\n      {message}\n      </span>\n    </div>\n{actions}  </div>\n  <span class=\"notification_account_content_text\">\n      {from}\n  </span>\n</div>\n\n</div>\n",
            erb_escape(n.subject.as_deref().unwrap_or("")),
        ));
    }
    Ok(out)
}

/// Renders `app/views/shared/_new_course_form.html.erb` with its strings in `l`.
pub(crate) fn render_new_course_form_in(l: &str, csrf_raw: &canvas_core::csrf::Raw, can_manage_vis: bool) -> String {
    new_course_form(l, csrf_raw, can_manage_vis, false)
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
    let (parts, body) = req.into_parts();
    let (again, app2) = (parts.clone(), app.clone());
    api::serve(app, Request::from_parts(parts, body), move |call| dashboard_sidebar_action(call, app2, again)).await
}

async fn dashboard_sidebar_action(call: Call, app: AppState, parts: axum::http::request::Parts) -> Outcome {
    if call.ctx.login.is_none() {
        // redirect_to_login's plain-text answer to an XHR
        if crate::page::error_pages::is_xhr(&parts.headers) {
            return Ok((StatusCode::UNAUTHORIZED, "Unauthenticated").into_response());
        }
        return Ok(super::login_page(app, parts).await);
    }
    let l = crate::api::locale::select(&call.ctx, crate::api::locale::Context::None).await?;
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let (target_user, obs_course_ids): (i64, Option<Vec<i64>>) =
        if let Some(obs_raw) = call.params.get("observed_user_id").filter(|s| !s.trim().is_empty()) {
            let obs_id = super::api_find_user(&call, obs_raw).await?;
            if db::user_prefs(pool, obs_id).await?.is_none() {
                return Err(Fallback::NOT_FOUND);
            }
            if obs_id != me {
                let cids = db::observer_course_ids(pool, me, obs_id).await?;
                if cids.is_empty() {
                    return Ok(super::unauthorized_page(app, parts).await);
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
    // `brand_variable("ic-brand-right-sidebar-logo")`: `active_brand_config`
    // for the current user's account, none for a high-contrast user
    let sidebar_logo = {
        let high_contrast = match Target::load(&flag_env, canvas_db::feature_flags::ContextRef::User(me)).await? {
            Some(t) => flag_env.feature_enabled(&t, "high_contrast").await?,
            None => false,
        };
        let k12 = flag_env.feature_enabled(&root_target, "k12").await?;
        let account = crate::page::brand::viewer_account(&call.ctx).await?;
        let site_admin_id = crate::site_admin::id(&call.ctx).await?;
        let theme = crate::page::brand::resolve(&call.ctx, account, site_admin_id, high_contrast, k12).await?;
        theme.active.as_ref().and_then(|b| b.value("ic-brand-right-sidebar-logo")).map(str::to_string)
    };

    let pseud_id = if target_user == me {
        call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref().map(|p| p.id))
    } else {
        None
    };
    let facts = db::dashboard_html_facts(pool, target_user, pseud_id).await?;
    // ApplicationHelper#planner_enabled? checks the signed-in user,
    // including when the sidebar is for an observed student.
    let me_student = if target_user == me {
        facts.has_student_enrollment
    } else {
        canvas_db::courses_rows::user_has_student_enrollment(pool, me).await?
    };
    let planner_enabled = (me_student
        || crate::routes::chrome::user_roles(pool, me, root_id, site_admin).await?.contains(&"observer"))
        && !crate::routes::calendar::user_in_limited_access_account(&call.ctx, me).await?;
    let render_student_todo = if render_both {
        facts.has_student_enrollment
    } else {
        !facts.has_non_student_enrollment
    };
    let translate = |key, default| erb_escape(&crate::i18n::t(l, key, default, &[]));
    let render_teacher_todo = if render_both {
        facts.has_non_student_enrollment
    } else {
        !(planner_enabled && render_student_todo)
    };

    // Teacher To Do + Coming Up (`courses/_to_do_list` + `shared/_event_list` + `courses/_recent_event`).
    let teacher_todo_and_coming_up_html: Option<String> = if render_teacher_todo {
        let now = call.ctx.clock.now_naive();
        let end_at = now + Duration::days(7);
        // UsersController only prepares upcoming events for non-students
        // and mixed enrollments viewing their own sidebar. Limited access
        // can expose the teacher list to a student without upcoming events.
        let cids = db::participating_course_ids(pool, me).await?;
        let prepare_upcoming = target_user == me
            && (!facts.has_student_enrollment || facts.has_non_student_enrollment);
        let has_any = db::has_any_upcoming_or_todo_for_sidebar(pool, me, &cids, now, end_at).await?;
        let empty_upcoming = || {
            let cal_url = format!("{}/calendar", call.origin);
            let heading = translate("users.dashboard_sidebar.coming_up", "Coming Up");
            let view = translate("shared.event_list.links.view_calendar", "View Calendar");
            let empty = translate("shared.event_list.nothing_one_week", "Nothing for the next week");
            format!(
                "\n<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>{heading}</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{cal_url}'\n      >\n        {view}\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          {empty}\n      </small>\n    </li>\n  </ul>\n</div>\n"
            )
        };
        // two indented `<%= render %>` lines: the to-do list, then the event list
        if !has_any {
            Some(format!("  \n  {}\n", empty_upcoming()))
        } else {
            let parts = teacher_todo_and_coming_up_in(l, None, &call, me, root_id, &cids, now, end_at, TodoScope::Dashboard { render_both, has_student_enrollment: facts.has_student_enrollment }).await?;
            let upcoming = if prepare_upcoming { parts.coming_up } else { empty_upcoming() };
            Some(format!("  {}\n  {}\n", parts.todo, upcoming))
        }
    } else {
        None
    };

    // Recent feedback items (`User#recent_feedback` -> `shared/_event_list` + `courses/_recent_feedback`).
    let recent_feedback_html: Option<String> = if facts.has_active_student_enrollment {
        let scids = match obs_course_ids {
            Some(ref cids) => cids.clone(),
            None => db::participating_student_course_ids(pool, target_user).await?,
        };
        let since = call.ctx.clock.now_naive() - Duration::days(28);
        let rows = db::recent_feedback_rows(pool, target_user, &scids, since, 20).await?;
        let heading = translate("users.dashboard_sidebar.recent_feedback", "Recent Feedback");
        if rows.is_empty() {
            let empty = translate("shared.event_list.nothing_for_now", "Nothing for now");
            Some(format!("\n<div class=\"events_list\n  recent_feedback\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>{heading}</h2>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          {empty}\n      </small>\n    </li>\n  </ul>\n</div>\n"))
        } else {
            let me_row = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
            let me_prefs = decode_prefs_hash(me_row.preferences.as_deref())?;
            let nicks = read_all_nicknames(pool, me, &me_prefs).await?;
            // `icon_data`'s check mark needs `participate_as_student` for the viewer;
            // without observing, the rows come from the viewer's own student courses
            let viewer_student_cids: Option<HashSet<i64>> = match obs_course_ids {
                None => None,
                Some(_) => {
                    let mut cids: Vec<i64> = rows.iter().map(|r| r.course_id).collect();
                    cids.sort_unstable();
                    cids.dedup();
                    let scope = GroupScope {
                        users: vec![UserId(me)],
                        courses: cids.iter().copied().map(CourseId).collect(),
                        ..GroupScope::default()
                    };
                    let mut perm = Perm::load(&call, &scope).await?;
                    Some(
                        perm.ask(|p| {
                            cids.iter()
                                .copied()
                                .filter(|c| {
                                    p.facts
                                        .courses
                                        .get(&CourseId(*c))
                                        .is_some_and(|course| p.grants(course, Some(UserId(me)), "participate_as_student"))
                                })
                                .collect()
                        })
                        .await?,
                    )
                }
            };
            let mut out = format!(
                "\n<div class=\"events_list\n  recent_feedback\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>{heading}</h2>\n  </div>\n  <ul class=\"right-side-list events\">\n",
            );
            let now = call.ctx.clock.now_naive();
            // per course: (`a2_enabled?`'s course flag, `restrict_quantitative_data?(@current_user)`)
            let mut course_flags: HashMap<i64, (bool, bool)> = HashMap::new();
            let mut display_count = 3usize;
            if rows.len() == display_count + 1 {
                display_count += 1;
            }
            for (idx, r) in rows.iter().enumerate() {
                let hidden_attr = if idx >= display_count { "display: none;" } else { "" };
                let (a2_flag, rqd) = match course_flags.get(&r.course_id) {
                    Some(&f) => f,
                    None => {
                        let a2 = match Target::load(&flag_env, canvas_db::feature_flags::ContextRef::Course(r.course_id)).await? {
                            Some(t) => flag_env.feature_enabled(&t, "assignments_2_student").await?,
                            None => false,
                        };
                        let rqd = crate::routes::gradebook::pages::restrict_quantitative_data(
                            pool,
                            &flag_env,
                            &call.ctx.app.flags,
                            &canvas_policy::facts::Settings::parse(r.course_settings.as_deref()),
                            r.course_root_account_id,
                            r.course_account_id,
                            me,
                            now,
                        )
                        .await?;
                        course_flags.insert(r.course_id, (a2, rqd));
                        (a2, rqd)
                    }
                };
                let short_ctx = nicks
                    .get(&r.course_id)
                    .map(String::as_str)
                    .or(r.course_code.as_deref())
                    .or(r.course_name.as_deref())
                    .unwrap_or("");
                let viewer_is_student = viewer_student_cids.as_ref().is_none_or(|s| s.contains(&r.course_id));
                out.push_str(&feedback_item(pool, r, target_user, now, a2_flag, rqd, viewer_is_student, Some(short_ctx), hidden_attr, "en").await?);
            }
            if rows.len() > display_count {
                let more = rows.len() - display_count;
                let (key, default) = if rows.len() >= 20 {
                    ("shared.event_list.at_least_more_events_two_weeks", "at least %{count_of_events} more in the past two weeks")
                } else {
                    ("shared.event_list.more_events_two_weeks", "%{count_of_events} more in the past two weeks")
                };
                let more_txt = erb_escape(&crate::i18n::t(l, key, default, &[("count_of_events", &more.to_string())]));
                out.push_str(&format!(
                    "    <li>\n      <a href=\"#\" class=\"more_link\">\n            {more_txt}\n        &hellip;</a>\n    </li>\n"
                ));
            }
            out.push_str("  </ul>\n</div>\n");
            Some(out)
        }
    } else {
        None
    };

    // If !instui_header, check if Start a New Course button is visible.
    let mut show_create_btn = false;
    let mut can_manage_vis = false;
    if !instui_header {
        let root_layout = canvas_db::accounts::layout(pool, root_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let root_settings = canvas_policy::facts::Settings::parse(root_layout.settings.as_deref());
        let mcc_from_settings = root_settings
            .get("manually_created_courses_account_id")
            .and_then(|v| v.as_i64());
        let mcc_id = find_or_create_mcc_account_in(
            pool,
            root_id,
            root_layout.settings.as_deref(),
            mcc_from_settings,
            call.ctx.clock.now_naive(),
            l,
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

    // the template's leading blank line
    let mut html = String::from("\n");
    if planner_enabled && render_student_todo {
        html.push_str("  <div class=\"Sidebar__TodoListContainer\"></div>\n");
    }
    if let Some(tt_html) = teacher_todo_and_coming_up_html {
        html.push_str(&tt_html);
    }
    if let Some(rf_html) = recent_feedback_html {
        html.push_str(&rf_html);
        html.push('\n');
    }
    html.push('\n');
    if !instui_header {
        html.push_str("<div>\n");
        if show_create_btn {
            let start = translate("users.dashboard_sidebar.start_new_course", "Start a New Course");
            html.push_str(&format!("    <button type=\"button\"\n            id=\"start_new_course\"\n            class=\"element_toggler element_toggler_inst_focus_ring btn button-sidebar-wide\"\n            aria-controls=\"new_course_form\">{start}</button>\n"));
            if subacct_picker {
                html.push_str("      <div id=\"create_course_modal_container\"></div>\n");
            } else {
                // `      <%= render :partial => 'shared/new_course_form' %>`, whose first line is blank
                html.push_str("      \n");
                html.push_str(&render_sidebar_new_course_form_in(l, &call.ctx.csrf.token, can_manage_vis));
            }
        }
        let grades = erb_escape(&crate::i18n::t_inferred(l, "View Grades", &[]));
        html.push_str(&format!("\n  <a href=\"/grades\" class=\"Button button-sidebar-wide element_toggler_inst_focus_ring\">\n  {grades}\n  </a>\n</div>\n"));
    }
    if let Some(logo) = sidebar_logo {
        // `image_tag`: a bare name is an image asset
        let src = if logo.starts_with("http://") || logo.starts_with("https://") || logo.starts_with('/') {
            logo
        } else {
            crate::page::assets::get().map_err(Fallback)?.tag_path(parts.headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).unwrap_or("http"), &format!("images/{logo}"))
        };
        let block = format!(
            "<div class=\"ic-sidebar-logo\">\n  <img class=\"ic-sidebar-logo__image\" alt=\"Canvas by Instructure\" src=\"{}\" />\n</div>\n",
            erb_escape(&src)
        );
        // after the template's leading blank line
        html.insert_str(1, &block);
    }

    let mut res = (StatusCode::OK, html).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(cache_buster(&parts.headers, res))
}

pub async fn dashboard_stream_items(State(app): State<AppState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let (again, app2) = (parts.clone(), app.clone());
    api::serve(app, Request::from_parts(parts, body), move |call| dashboard_stream_items_action(call, app2, again)).await
}

async fn dashboard_stream_items_action(call: Call, app: AppState, parts: axum::http::request::Parts) -> Outcome {
    if call.ctx.login.is_none() {
        // redirect_to_login uses its plain-text response for the stream XHR.
        if crate::page::error_pages::is_xhr(&parts.headers) {
            if call.ctx.session.is_none() && let Some(rc) = &call.ctx.request_context {
                rc.forget_session_id();
            }
            return Ok((StatusCode::UNAUTHORIZED, "Unauthenticated").into_response());
        }
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let l = crate::api::locale::select(&call.ctx, crate::api::locale::Context::None).await?;
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let (target_user, obs_course_ids): (i64, Option<Vec<i64>>) =
        if let Some(obs_raw) = call.params.get("observed_user_id").filter(|s| !s.trim().is_empty()) {
            let obs_id = super::api_find_user(&call, obs_raw).await?;
            if db::user_prefs(pool, obs_id).await?.is_none() {
                return Err(Fallback::NOT_FOUND);
            }
            if obs_id != me {
                let cids = db::observer_course_ids(pool, me, obs_id).await?;
                if cids.is_empty() {
                    return Ok(super::unauthorized_page(app, parts).await);
                }
                (obs_id, Some(cids))
            } else {
                (me, None)
            }
        } else {
            (me, None)
        };
    // `stale?(etag: @stream_items)` comes before the partial that can raise
    crate::after_write::note_after_stale();
    let translate = |key, default| erb_escape(&crate::i18n::t(l, key, default, &[]));
    let heading = translate("shared.recent_activity.recent_activity", "Recent Activity");
    let (mut html, total_items) =
        recent_activity_list_in(l, &call, me, target_user, obs_course_ids.as_deref(), None, Some(&heading)).await?;
    if total_items == 0 {
        let facts = db::dashboard_html_facts(pool, target_user, None).await?;
        if facts.has_active_enrollment {
            let icon = translate("global_message_icons.information", "information");
            let title = translate("shared.no_recent_activity.no_recent_messages", "No Recent Messages");
            let message = translate("shared.no_recent_activity.empty_stream_message",
                "You don't have any messages to show in your stream yet.  Once you\nbegin participating in your courses you'll see this stream fill up\nwith messages from discussions, grading updates, private messages between\nyou and other users, etc.\n");
            html.push_str(&format!("<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      {icon}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <div class=\"ic-notification__title no_recent_messages\">\n        {title}\n      </div>\n      <span class=\"notification_message\">\n      {message}\n      </span>\n    </div>\n  </div>\n</div>\n"));
        }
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
    // Non-API web route: only a session satisfies require_user.
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    if !matches!(login.source, crate::auth::Source::Session) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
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

    let state = observed_dashboard(&call, me, cookie_hdr.as_deref()).await?;
    let res = call.json(json!({
        "show_k5_dashboard": state.show,
        "use_classic_font": state.classic,
    }));
    Ok(state.apply_cookie(res))
}

pub(crate) struct ObservedDashboard {
    pub show: bool,
    pub classic: bool,
    delete_obs_cookie: Option<String>,
}

impl ObservedDashboard {
    pub fn apply_cookie(&self, mut res: Response) -> Response {
        if let Some(cname) = &self.delete_obs_cookie {
            if let Ok(hv) = HeaderValue::from_str(&format!(
                "{cname}=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT"
            )) {
                res.headers_mut().append(header::SET_COOKIE, hv);
            }
        }
        res
    }
}

/// `observed_users` selects the user for the K5 checks and expires the
/// picker cookie when that selection is the default.
pub(crate) async fn observed_dashboard(
    call: &Call,
    me: i64,
    cookie_hdr: Option<&str>,
) -> Result<ObservedDashboard, Fallback> {
    let pool = call.ctx.app.db.default_pool();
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
        crate::routes::calendar::collate_by(
            &mut observed,
            |o| o.1.as_deref().unwrap_or(""),
            |a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)),
            false,
            "K5 observer ICU sort key",
        )?;
        let mut user_ids: Vec<i64> = Vec::with_capacity(observed.len() + usize::from(has_own));
        if has_own {
            user_ids.push(me);
        }
        user_ids.extend(observed.into_iter().map(|(id, _)| id));
        let cookie_name = format!("k5_observed_user_for_{me}");
        let cookie_val = cookie_value(cookie_hdr, &cookie_name);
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

    let finish = |show, classic| Ok(ObservedDashboard { show, classic, delete_obs_cookie });

    if (is_admin || is_teacher) && !currently_observing {
        let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
        let prefs = decode_prefs_hash(user.preferences.as_deref())?;
        let disabled = pref_hash_get(&prefs, "elementary_dashboard_disabled").is_some_and(|v| {
            !matches!(v, Yaml::Nil | Yaml::Bool(false))
        });
        if disabled {
            return finish(false, false);
        }
    }

    let (k5, classic) = crate::page::k5_account_lists(pool).await?;
    let k5_ids: HashSet<i64> = k5.into_iter().collect();
    let mut classic_ids: HashSet<i64> = classic.into_iter().collect();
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
