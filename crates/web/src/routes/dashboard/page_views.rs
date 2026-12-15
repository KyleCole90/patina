//! Dashboard HTML views & view-switching endpoints:
//! - `GET /` (`users#user_dashboard`)
//! - `GET /dashboard` (301 redirect to `/`)
//! - `GET /dashboard-sidebar` (`users#dashboard_sidebar`)
//! - `GET /dashboard/stream_items` (`users#dashboard_stream_items`)
//! - `GET/PUT /dashboard/view` (`users#dashboard_view`)
//! - `GET /api/v1/show_k5_dashboard` (`users#show_k5_dashboard`)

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
use canvas_policy::facts::EnrollmentType;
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
            let pages_origin = format!("http://{}", shell.default_host);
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
    let users_json: Result<Vec<Value>, canvas_serializers::Unported> = sflags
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
    let image_origin = format!("http://{}", shell.default_host);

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

pub(crate) struct CourseCreationPermissions {
    pub permission: Option<&'static str>,
    pub restrict_to_mcc: bool,
    pub viewable_account_ids: Option<Vec<String>>,
    pub mcc_create: bool,
    pub alternate_picker: bool,
    pub manage_visibility: bool,
}

/// User#create_courses_permissions and the two course creation controls
/// shared by the dashboard and the course index. Load the user, root,
/// manually created courses account and site admin into the policy.
pub(crate) fn course_creation_permissions(p: &Policy, shell: &Shell, mcc_id: i64) -> CourseCreationPermissions {
    let root_id = shell.root.id;
    let u = UserId(shell.user.id);
    let root_perm = create_courses_right(p, root_id, mcc_id, u, true, shell.fake_student());
    let mcc_perm = create_courses_right(p, mcc_id, mcc_id, u, false, shell.fake_student());

    // alternate_account_for_course_creation
    let alt_acct = p.facts
        .account_users
        .iter()
        .find(|au| {
            au.active
                && au.user == u
                && p.facts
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

    let active_aus: Vec<_> = p.facts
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
    CourseCreationPermissions {
        permission: can_create,
        restrict_to_mcc: mcc_only,
        viewable_account_ids: viewable,
        mcc_create,
        alternate_picker: alt_acct.is_some() && subacct_picker,
        manage_visibility: p.grants(p.account(AccountId(mcc_id)), Some(u), "manage_course_visibility"),
    }
}

pub(crate) fn create_courses_right(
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
        // `Enrollment.active` is every enrollment not deleted
        .filter(|e| e.user == user && e.root_account == root_id && e.workflow_state != "deleted")
        .collect();
    let in_course_scope = |cid: CourseId| -> bool {
        let Some(c) = p.facts.courses.get(&cid) else { return false };
        if check_subaccounts && mcc_id != account_id {
            c.root_account == acct_id && c.account.0 != mcc_id
        } else {
            c.account == acct_id
        }
    };

    let has_active_k5 = p.active_k5_enrollments(user);
    let teacher_right = root.settings.truthy("teachers_can_create_courses");
    let teacher_enrs: Vec<_> = active_enrs
        .iter()
        .filter(|e| matches!(e.kind, EnrollmentType::Teacher | EnrollmentType::Designer))
        .collect();
    if teacher_right
        && teacher_enrs.iter().any(|e| in_course_scope(e.course))
        && (root.settings.not_false("teachers_can_create_courses_anywhere") || has_active_k5)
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
        && (root.settings.not_false("students_can_create_courses_anywhere") || has_active_k5)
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

/// `shared/_dashboard_invitation` with its strings in `locale`.
pub(crate) fn render_dashboard_invitation_in(l: &str, inv: &db::DashboardInvitationRow, csrf: &crate::ctx::Csrf) -> String {
    let c_settings = canvas_policy::facts::Settings::parse(inv.course_settings.as_deref());
    let ra_settings = canvas_policy::facts::Settings::parse(inv.role_account_settings.as_deref());
    let is_horizon = match ra_settings.get("horizon_account") {
        Some(yaml_rust2::Yaml::Hash(h)) => h
            .get(&yaml_rust2::Yaml::String("value".into()))
            .or_else(|| h.get(&yaml_rust2::Yaml::String(":value".into())))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        Some(yaml_rust2::Yaml::Boolean(b)) => *b,
        _ => false,
    };
    let uuid = inv.uuid.as_deref().unwrap_or("");
    // Enrollment#long_name with Course#friendly_name (alt_name)
    let course_name = c_settings
        .str("alt_name")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| inv.course_name.clone())
        .unwrap_or_else(|| "Course".into());
    let long_name = match inv.section_name.as_deref() {
        Some(sec) if sec != course_name => format!("{course_name}, {sec}"),
        _ => course_name,
    };
    // Role#label: `EnrollmentTypes.labels`, with the CanvasCareer overrides
    // when the role's account is a horizon account
    let t = |key: &str, default: &str| crate::i18n::t(l, key, default, &[]);
    let role = if inv.role_workflow_state == "built_in" {
        match (inv.role_name.as_str(), is_horizon) {
            ("StudentEnrollment", true) => t("enrollment.roles.learner", "Learner"),
            ("StudentEnrollment", false) => t("roles.student", "Student"),
            ("TeacherEnrollment", true) => t("enrollment.roles.instructor", "Instructor"),
            ("TeacherEnrollment", false) => t("roles.teacher", "Teacher"),
            ("TaEnrollment", true) => t("enrollment.roles.facilitator", "Facilitator"),
            ("TaEnrollment", false) => t("roles.ta", "TA"),
            ("DesignerEnrollment", _) => t("roles.designer", "Designer"),
            ("ObserverEnrollment", _) => t("roles.observer", "Observer"),
            (other, _) => other.to_string(),
        }
    } else {
        inv.role_name.clone()
    };
    let cid = inv.course_id;
    let uuid_attr = erb_escape(uuid);
    let link = format!("/courses/{cid}?invitation={uuid}");
    let message = crate::i18n::mt_title(
        l,
        "shared.dashboard_invitation.invitation_text",
        "You have been invited to join [%{course}](%{link_to_course}) with the following user role: %{role_name}",
        &[("course", &long_name), ("link_to_course", &link), ("role_name", &role)],
    );
    // `form_tag` adds the token while forgery protection is on
    let token = if csrf.protect {
        let t = crate::session::masked_csrf_token(&csrf.token);
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, erb_escape(&t))
    } else {
        String::new()
    };
    let icon = erb_escape(&t("global_message_icons.invitation", "invitation"));
    let decline = erb_escape(&t("shared.dashboard_invitation.buttons.decline", "Decline"));
    let accept = erb_escape(&t("shared.dashboard_invitation.buttons.accept", "Accept"));
    format!(
        r#"<div class="ic-notification ic-notification--success">
  <div class="ic-notification__icon" role="presentation">
    <i class="icon-invitation"></i>
    <span class="screenreader-only">
      {icon}
    </span>
  </div>
  <div class="ic-notification__content">
    <div class="ic-notification__message notification_message">
      {message}
    </div>
    <div class="ic-notification__actions">
      <form action="/courses/{cid}/enrollment_invitation" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{token}
        <input type="hidden" name="invitation" value="{uuid_attr}" />
        <button type="submit" name="reject" class="Button Button--small">{decline}</button>
        <button type="submit" name="accept" class="Button Button--small Button--success">{accept}</button>
</form>    </div>
  </div>
</div>
"#
    )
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


/// `shared/_new_course_form` as `/dashboard-sidebar` (`layout: false`) renders it:
/// `form_for`'s own attribute order, the `utf8` enforcer instead of the token, and
/// the explanation's parentheses.
pub(crate) fn render_sidebar_new_course_form(csrf_raw: &canvas_core::csrf::Raw, can_manage_vis: bool) -> String {
    render_sidebar_new_course_form_in("en", csrf_raw, can_manage_vis)
}

/// [`render_sidebar_new_course_form`] with its strings in `l`.
pub(crate) fn render_sidebar_new_course_form_in(l: &str, csrf_raw: &canvas_core::csrf::Raw, can_manage_vis: bool) -> String {
    let html = new_course_form(l, csrf_raw, can_manage_vis, true);
    let start = html.find("<input type=\"hidden\" name=\"authenticity_token\"").expect("token input");
    let end = start + html[start..].find("/>").expect("token input end") + 2;
    let html = format!(
        "{}<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{}",
        &html[..start],
        &html[end..]
    );
    html.replacen(
        "<form id=\"new_course_form\" class=\"bootstrap-form form-horizontal\"",
        "<form class=\"bootstrap-form form-horizontal\" id=\"new_course_form\"",
        1,
    )
}

/// Renders `app/views/shared/_new_course_form.html.erb` with its strings in `l`.
pub(crate) fn render_new_course_form_in(l: &str, csrf_raw: &canvas_core::csrf::Raw, can_manage_vis: bool) -> String {
    new_course_form(l, csrf_raw, can_manage_vis, false)
}

/// The form; `parens` keeps the explanation's parentheses, which the
/// dashboard page drops and the sidebar keeps.
fn new_course_form(l: &str, csrf_raw: &canvas_core::csrf::Raw, can_manage_vis: bool, parens: bool) -> String {
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut pad).expect("OS randomness");
    let masked = canvas_core::csrf::mask(csrf_raw, pad);
    let tok = erb_escape(&masked);
    let t = |key: &str, default: &str| erb_escape(&crate::i18n::t(l, &format!("shared.new_course_form.{key}"), default, &[]));
    let cc = |key: &str, default: &str| erb_escape(&crate::i18n::t(l, &format!("cc.{key}"), default, &[]));
    let vis_checkbox = if can_manage_vis {
        let explanation = crate::i18n::t_wrapped(
            l,
            "shared.new_course_form.course_is_public_explanation",
            "Make course publicly visible *(student data will remain private)*",
            &[],
            &["\u{E210}\\1\u{E211}"],
        );
        // the wrapped run, between the markers
        let explanation = match (explanation.find('\u{E210}'), explanation.find('\u{E211}')) {
            (Some(a), Some(b)) if a < b => {
                let run = &explanation[a + '\u{E210}'.len_utf8()..b];
                let run = if parens { run } else { run.strip_prefix('(').and_then(|r| r.strip_suffix(')')).unwrap_or(run) };
                format!("{}<div>{run}</div>{}", &explanation[..a], &explanation[b + '\u{E211}'.len_utf8()..])
            }
            _ => explanation,
        };
        format!(
            r#"        <label class="checkbox" for="course_is_public">
          <input name="course[is_public]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1" name="course[is_public]" id="course_is_public" />
          {explanation}
        </label>
"#
        )
    } else {
        String::new()
    };
    let start = t("start_a_new_course", "Start a New Course");
    let name_label = t("labels.name", "Course Name");
    let name_placeholder = t("new_course_name_placeholder", "Course Name");
    let code_label = t("labels.course_code", "Short Name");
    let code_placeholder = t("sample_course_code", "Course-101");
    let code_explanation = t("course_cose_explanation", "This will be displayed in places with little space");
    let license_label = t("labels.license", "Content License");
    let cc_group = erb_escape(&crate::i18n::t_inferred(l, "Creative Commons Licenses", &[]));
    let cancel = t("cancel", "Cancel");
    let creating = t("creating_course", "Creating course...");
    let create = t("create_course", "Create course");
    let (private, public_domain) = (cc("private", "Private (Copyrighted)"), cc("public_domain", "Public Domain"));
    let (by, by_sa, by_nc) = (cc("by", "CC Attribution"), cc("by_sa", "CC Attribution Share Alike"), cc("by_nc", "CC Attribution Non-Commercial"));
    let by_nc_sa = cc("by_nc_sa", "CC Attribution Non-Commercial Share Alike");
    let by_nd = cc("by_nd", "CC Attribution No Derivatives");
    let by_nc_nd = cc("by_nc_nd", "CC Attribution Non-Commercial No Derivatives");
    format!(
        r#"<form id="new_course_form" class="bootstrap-form form-horizontal" data-turn-into-dialog="{{&quot;responsive&quot;:true,&quot;width&quot;:500,&quot;resizable&quot;:false}}" title="{start}" style="display:none;" action="/courses" accept-charset="UTF-8" method="post"><input type="hidden" name="authenticity_token" value="{tok}" autocomplete="off" />

  <div class="control-group">
    <label class="control-label" for="course_name">{name_label}</label>
    <div class="controls">
      <input placeholder="{name_placeholder}" class="input-xlarge" maxlength="255" size="255" type="text" name="course[name]" id="course_name" />
    </div>
  </div>
  <div id="course_code_wrapper" class="control-group" style="display:none">
    <label class="control-label" for="course_course_code">{code_label}</label>
    <div class="controls">
      <input placeholder="{code_placeholder}" class="input-small" maxlength="255" size="255" type="text" name="course[course_code]" id="course_course_code" />
      <div>{code_explanation}</div>
    </div>
  </div>

  <div class="control-group">
    <label class="control-label" for="course_license">{license_label}</label>
    <div class="controls">
      <select name="course[license]" id="course_license" class="input-xlarge">
        <option value="private">{private}</option>
<option value="public_domain">{public_domain}</option>
        <optgroup label="{cc_group}"><option value="cc_by">{by}</option>
<option value="cc_by_sa">{by_sa}</option>
<option value="cc_by_nc">{by_nc}</option>
<option value="cc_by_nc_sa">{by_nc_sa}</option>
<option value="cc_by_nd">{by_nd}</option>
<option value="cc_by_nc_nd">{by_nc_nd}</option></optgroup>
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
            data-text-while-loading="{cancel}"
            class="btn dialog_closer">{cancel}</button>
    <button class="btn btn-primary"
            data-text-while-loading="{creating}"
            type="submit">{create}</button>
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
    // the sidebar's partials render in English only
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::None).await?;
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
            format!(
                "\n<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Coming Up</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{cal_url}'\n      >\n        View Calendar\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for the next week\n      </small>\n    </li>\n  </ul>\n</div>\n"
            )
        };
        if !has_any {
            Some(empty_upcoming())
        } else {
            let parts = teacher_todo_and_coming_up(&call, me, root_id, &cids, now, end_at, TodoScope::Dashboard { render_both, has_student_enrollment: facts.has_student_enrollment }).await?;
            let upcoming = if prepare_upcoming { parts.coming_up } else { empty_upcoming() };
            Some(format!("{}{}", parts.todo, upcoming))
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
        if rows.is_empty() {
            Some("\n<div class=\"events_list\n  recent_feedback\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Recent Feedback</h2>\n  </div>\n  <ul class=\"right-side-list events\">\n    <li>\n      <small>\n          Nothing for now\n      </small>\n    </li>\n  </ul>\n</div>\n".to_string())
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
            let mut out = String::from(
                "\n<div class=\"events_list\n  recent_feedback\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>Recent Feedback</h2>\n  </div>\n  <ul class=\"right-side-list events\">\n",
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
                let more_txt = if rows.len() >= 20 {
                    format!("at least {more} more in the past two weeks")
                } else {
                    format!("{more} more in the past two weeks")
                };
                out.push_str(&format!(
                    "    <li>\n      <a href=\"#\" class=\"more_link\">\n        {more_txt}\n        &hellip;</a>\n    </li>\n"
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
    if let Some(tt_html) = teacher_todo_and_coming_up_html {
        html.push_str(&tt_html);
    }
    if let Some(rf_html) = recent_feedback_html {
        html.push_str(&rf_html);
    }
    if !instui_header {
        html.push_str("\n\n<div>\n\n");
        if show_create_btn {
            html.push_str("    <button type=\"button\"\n            id=\"start_new_course\"\n            class=\"element_toggler element_toggler_inst_focus_ring btn button-sidebar-wide\"\n            aria-controls=\"new_course_form\">Start a New Course</button>\n");
            if subacct_picker {
                html.push_str("      <div id=\"create_course_modal_container\"></div>\n");
            } else {
                html.push_str(&render_sidebar_new_course_form(&call.ctx.csrf.token, can_manage_vis));
            }
        }
        html.push_str("  <a href=\"/grades\" class=\"Button button-sidebar-wide element_toggler_inst_focus_ring\">\n  View Grades\n  </a>\n</div>\n");
    }
    if let Some(logo) = sidebar_logo {
        // `image_tag`: a bare name is an image asset
        let src = if logo.starts_with("http://") || logo.starts_with("https://") || logo.starts_with('/') {
            logo
        } else {
            crate::page::assets::get().map_err(Fallback)?.path_to_asset(&format!("images/{logo}"))
        };
        let block = format!(
            "<div class=\"ic-sidebar-logo\">\n  <img class=\"ic-sidebar-logo__image\" alt=\"Canvas by Instructure\" src=\"{}\" />\n</div>\n",
            erb_escape(&src)
        );
        // after the template's leading blank line, which each part above opens with
        match html.strip_prefix('\n') {
            Some(rest) => html = format!("\n{block}{rest}"),
            None => html = format!("\n{block}{html}"),
        }
    }

    let mut res = (StatusCode::OK, html).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(cache_buster(&parts.headers, res))
}

fn fmt_score_num(n: f64) -> String {
    let rounded = (n * 100.0).round() / 100.0;
    if (rounded.fract()).abs() < 1e-9 {
        format!("{}", rounded as i64)
    } else {
        let s = format!("{rounded:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

pub(crate) fn format_readable_grade(
    grade: Option<&str>,
    workflow_state: &str,
    grading_type: Option<&str>,
    points_possible: Option<f64>,
) -> Option<String> {
    let g = grade?;
    if workflow_state != "graded" {
        return None;
    }
    let gt = grading_type.unwrap_or("points");
    if gt == "points" {
        if let (Ok(num), Some(pp)) = (g.parse::<f64>(), points_possible) {
            return Some(format!("{} out of {}", fmt_score_num(num), fmt_score_num(pp)));
        }
    }
    if gt == "pass_fail" {
        return match g {
            "complete" => Some("Complete".to_string()),
            "incomplete" => Some("Incomplete".to_string()),
            _ => Some(g.to_string()),
        };
    }
    if gt == "percent" {
        if let Ok(num) = g.trim_end_matches('%').parse::<f64>() {
            return Some(format!("{}%", fmt_score_num(num)));
        }
    }
    if gt == "letter_grade" {
        return Some(g.replace('-', "\u{2212}"));
    }
    Some(g.to_string())
}

// ============================================================================
// GET /dashboard/stream_items (`users#dashboard_stream_items`)
// ============================================================================

/// Rails checks the stream item's saved topic attributes against live
/// section memberships, overrides and context permissions.
async fn invisible_stream_topics(
    pool: &canvas_db::PgPool,
    fenv: &Env<'_>,
    call: &Call,
    user: i64,
    site_admin: i64,
    snapshots: &HashMap<i64, TopicSnapshot>,
    now: chrono::NaiveDateTime,
) -> Result<HashSet<i64>, Fallback> {
    let topic_ids: Vec<i64> = snapshots.keys().copied().collect();
    let topics = canvas_db::discussions_store::topics_by_ids(pool, &topic_ids).await?;
    let scope = GroupScope {
        users: vec![UserId(user)],
        accounts: vec![AccountId(call.ctx.domain_root_account.id), AccountId(site_admin)],
        courses: topics.iter().filter(|t| t.context_type == "Course").map(|t| CourseId(t.context_id)).collect(),
        groups: topics.iter().filter(|t| t.context_type == "Group").map(|t| t.context_id).collect(),
        ..GroupScope::default()
    };
    let mut facts = load_groups(pool, &scope).await?;
    let cw = canvas_policy::coursework_facts::CourseworkScope {
        assignments: snapshots.values().filter_map(|s| s.assignment_id).collect(),
        discussion_topics: topic_ids.clone(),
        ..Default::default()
    };
    canvas_policy::coursework_facts::load(pool, &mut facts, &cw).await?;
    for (id, snapshot) in snapshots {
        if let Some(dt) = facts.coursework.discussion_topics.get_mut(id) {
            snapshot.apply(dt);
        }
    }
    let hidden = PolicyFlags::new(&call.ctx.app.flags)
        .settle(fenv, |features| {
            let p = Policy::new(&facts, features, now);
            topic_ids.iter().copied().filter(|id| {
                p.facts.coursework.discussion_topics.get(id)
                    .is_none_or(|dt| !p.topic_visible(dt, Some(UserId(user))))
            }).collect()
        }).await?;
    Ok(hidden)
}

/// The stream item's copy of a topic's attributes (`StreamItem#data`),
/// which `visible_for?` reads instead of the live row.
struct TopicSnapshot {
    workflow_state: Option<String>,
    is_section_specific: bool,
    only_visible_to_overrides: bool,
    user_id: Option<i64>,
    assignment_id: Option<i64>,
    times: [Option<chrono::NaiveDateTime>; 3],
}

impl TopicSnapshot {
    fn of(yv: &Yaml) -> Self {
        let t = |k: &str| yv.get(k).and_then(yaml_time_to_naive);
        TopicSnapshot {
            workflow_state: yv.get("workflow_state").and_then(|v| v.as_str()).map(str::to_string),
            is_section_specific: yv.get("is_section_specific").and_then(|v| v.as_bool()).unwrap_or(false),
            only_visible_to_overrides: yv.get("only_visible_to_overrides").and_then(|v| v.as_bool()).unwrap_or(false),
            user_id: yv.get("user_id").and_then(|v| v.as_i64()),
            assignment_id: yv.get("assignment_id").and_then(|v| v.as_i64()),
            times: [t("delayed_post_at"), t("unlock_at"), t("lock_at")],
        }
    }

    fn apply(&self, dt: &mut canvas_policy::coursework_facts::DiscussionTopic) {
        if let Some(state) = &self.workflow_state {
            dt.workflow_state.clone_from(state);
        }
        dt.is_section_specific = self.is_section_specific;
        dt.only_visible_to_overrides = self.only_visible_to_overrides;
        dt.user_id = self.user_id.map(UserId);
        dt.assignment_id = self.assignment_id;
        [dt.delayed_post_at, dt.unlock_at, dt.lock_at] = self.times;
    }
}

/// `shared/_recent_activity` down to its `</ul>`: the user's stream items
/// (in `context` when given), categorized under `heading` (HTML-safe).
/// StreamItemsHelper checks the viewer against the submission before
/// deciding separately whether to reveal the name of the reviewee.
async fn stream_assessment(
    call: &Call,
    flags: &Env<'_>,
    viewer: i64,
    data: &Yaml,
) -> Result<Option<(String, String)>, Fallback> {
    use crate::routes::calendar::assignments_cal::CwCalPerm;
    use canvas_policy::coursework_facts::CourseworkScope;

    let asset = data.get("asset_id").and_then(Yaml::as_i64)
        .ok_or_else(|| Fallback::nil_method("grants_right?"))?;
    let assessor = data.get("assessor_asset_id").and_then(Yaml::as_i64);
    let review = db::stream_review(call.ctx.app.db.default_pool(), asset, assessor)
        .await?.ok_or_else(|| Fallback::nil_method("grants_right?"))?;
    let course = CourseId(review.course_id);
    let scope = GroupScope {
        courses: vec![course],
        users: vec![UserId(viewer), UserId(review.user_id)],
        ..Default::default()
    };
    let coursework = CourseworkScope {
        assignments: vec![review.assignment_id],
        submissions: vec![asset],
        ..Default::default()
    };
    let mut perm = CwCalPerm::load(call, &scope, &coursework).await?;
    let anonymous = review.anonymous == Some(true);
    let Some(show_name) = perm.ask(|p| {
        let user = Some(UserId(viewer));
        let submission = p.facts.coursework.submissions.get(&asset)?;
        if !p.grants(submission, user, "read") {
            return None;
        }
        Some(!anonymous || data.get("user_id").and_then(Yaml::as_i64) == Some(viewer)
            || p.grants(p.facts.courses.get(&course)?, user, "view_all_grades"))
    }).await? else {
        return Ok(None);
    };
    let target = Target::load(flags, canvas_db::feature_flags::ContextRef::Course(review.course_id)).await?;
    let assignment_page = match target {
        Some(t) => flags.feature_enabled(&t, "assignments_2_student").await?,
        None => false,
    } || review.unsubmitted.ok_or_else(|| Fallback::nil_method("unsubmitted?"))?;
    let path = match (anonymous, review.anonymous_id.as_deref(), assignment_page) {
        (true, Some(id), _) => super::planner::peer_review_path(
            review.course_id, review.assignment_id, review.user_id, assignment_page, Some(id),
        ),
        // `anonymous_asset_id: nil` drops out of the query
        (true, None, true) => format!("/courses/{}/assignments/{}", review.course_id, review.assignment_id),
        (true, None, false) => {
            return Err(view_raise(format!(
                "No route matches {{action: \"show\", anonymous_id: nil, assignment_id: {}, controller: \"anonymous_submissions\", course_id: {}}}, possible unmatched constraints: [:anonymous_id]",
                review.assignment_id, review.course_id
            )));
        }
        (false, ..) => super::planner::peer_review_path(
            review.course_id, review.assignment_id, review.user_id, assignment_page, None,
        ),
    };
    let title = review.title.unwrap_or_default();
    let name = if show_name { review.user_name.unwrap_or_default() } else { "Anonymous User".into() };
    Ok(Some((path, format!("{title} for {name}"))))
}

/// Returns the HTML and the item count. Also used by `courses#show` (feed).
pub(crate) async fn recent_activity_html(
    call: &Call,
    me: i64,
    target_user: i64,
    obs_course_ids: Option<&[i64]>,
    context: Option<(&str, i64)>,
    heading: &str,
) -> Result<(String, usize), Fallback> {
    recent_activity_list(call, me, target_user, obs_course_ids, context, Some(heading)).await
}

/// Groups supply their own header, which also contains action buttons.
pub(crate) async fn recent_activity_list(
    call: &Call,
    me: i64,
    target_user: i64,
    obs_course_ids: Option<&[i64]>,
    context: Option<(&str, i64)>,
    heading: Option<&str>,
) -> Result<(String, usize), Fallback> {
    recent_activity_list_in("en", call, me, target_user, obs_course_ids, context, heading).await
}

pub(crate) async fn recent_activity_list_in(
    locale: &str,
    call: &Call,
    me: i64,
    target_user: i64,
    obs_course_ids: Option<&[i64]>,
    context: Option<(&str, i64)>,
    heading: Option<&str>,
) -> Result<(String, usize), Fallback> {
    recent_activity_with_groups(locale, call, me, target_user, obs_course_ids, context, &[], heading).await
}

pub(crate) async fn recent_activity_with_groups(
    locale: &str,
    call: &Call,
    me: i64,
    target_user: i64,
    obs_course_ids: Option<&[i64]>,
    context: Option<(&str, i64)>,
    groups: &[i64],
    heading: Option<&str>,
) -> Result<(String, usize), Fallback> {
    use crate::i18n::{t, t_count_wrapped, t_inferred};
    let pool = call.ctx.app.db.default_pool();
    let is_observing = target_user != me;
    let root_id = call.ctx.domain_root_account.id;
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root_id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::account(&fenv, root_id).await?;
    let instui_nav = fenv.feature_enabled(&target, "instui_nav").await?;

    let limit: i64 = canvas_db::settings::get(pool, "recent_stream_item_limit")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100);

    let (_, raw_rows) = db::visible_stream_items_with_groups(
        pool,
        target_user,
        context,
        groups,
        obs_course_ids,
        None,
        None,
        None,
        limit,
        0,
    )
    .await?;

    // `recent_stream_items`, before `stale?`: `preload(stream_item: :context)`
    // loads each class, then a course item asks its context `concluded?`
    let present = || raw_rows.iter().filter(|r| r.stream_item_id.is_some() && r.data.is_some());
    for r in present() {
        if let Err(e) = super::activity::context_table(r.context_type.as_deref().unwrap_or("")) {
            crate::after_write::clear_after_stale();
            return Err(e);
        }
    }
    for r in present().filter(|r| r.asset_type.as_deref() != Some("Submission")) {
        if r.context_type.as_deref() == Some("Course")
            && !match r.context_id {
                Some(cid) => db::context_row_exists(pool, "courses", cid).await?,
                None => false,
            }
        {
            crate::after_write::clear_after_stale();
            return Err(Fallback::nil_method("concluded?"));
        }
    }

    let participating_cids: HashSet<i64> = db::participating_course_ids(pool, target_user)
        .await?
        .into_iter()
        .collect();

    let now = call.ctx.clock.now_naive();
    let user_zone = crate::time_parse::request_zone(&call.ctx).await?;
    let ids = |kind: &str| raw_rows.iter()
        .filter(|r| r.context_type.as_deref() == Some(kind))
        .filter_map(|r| r.context_id).collect::<Vec<_>>();
    let group_courses: HashMap<_, _> = canvas_db::calendar_rows::groups_by_ids(pool, &ids("Group")).await?
        .into_iter().filter(|g| g.context_type == "Course").map(|g| (g.id, g.context_id)).collect();
    let mut ref_cids = ids("Course");
    ref_cids.extend(group_courses.values().copied());
    let courses = canvas_db::calendar_rows::courses_by_ids(pool, &ref_cids).await?;
    let mut zones = HashMap::new();
    let mut hidden_courses = HashSet::new();
    let mut horizon = Vec::new();
    for course in courses {
        if matches!(course.workflow_state.as_str(), "completed" | "deleted") {
            hidden_courses.insert(course.id);
        }
        if context.is_none() && course.horizon_course == Some(true) {
            horizon.push(CourseId(course.id));
        }
        zones.insert(course.id, crate::time_parse::course_zone(
            pool, course.time_zone.as_deref(), course.root_account_id,
        ).await?);
    }
    if !horizon.is_empty() {
        let scope = GroupScope {
            users: vec![UserId(target_user)], courses: horizon.clone(), ..Default::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        let denied: Vec<_> = perm.ask(|p| horizon.iter().filter_map(|id| {
            let course = p.facts.courses.get(id)?;
            (!p.grants(course, Some(UserId(target_user)), "read_as_admin")).then_some(id.0)
        }).collect()).await?;
        hidden_courses.extend(denied);
    }

    struct StreamPresenter {
        stream_item_id: i64,
        course_id: Option<i64>,
        /// the announcement or discussion topic, checked with `visible_for?`
        topic_id: Option<i64>,
        updated_at: chrono::NaiveDateTime,
        unread: bool,
        path: String,
        ctx_name: String,
        ctx_linked_to: Option<String>,
        summary: String,
    }
    let mut categorized: HashMap<&'static str, Vec<StreamPresenter>> = HashMap::new();
    let mut topic_ids_to_check: Vec<i64> = Vec::new();
    let mut topic_snapshots: HashMap<i64, TopicSnapshot> = HashMap::new();

    for r in &raw_rows {
        // `next if si.blank?`: the join found no stream item (whose data is NOT NULL)
        let (Some(si_id), Some(raw_yaml)) = (r.stream_item_id, r.data.as_deref()) else { continue };
        let at = r.asset_type.as_deref().unwrap_or("");
        if at == "Submission" {
            continue;
        }
        if is_observing && at == "Conversation" {
            continue;
        }
        let course_id = match (r.context_type.as_deref(), r.context_id) {
            (Some("Course"), Some(cid)) => {
                if !participating_cids.contains(&cid) || hidden_courses.contains(&cid) {
                    continue;
                }
                Some(cid)
            }
            (Some("Group"), Some(gid)) => group_courses.get(&gid).copied(),
            _ => None,
        };
        let yv = crate::api::raised::yaml(raw_yaml)?;
        let data_type = yv.get("type").and_then(|v| v.as_str()).unwrap_or(at);
        let category: &'static str = if data_type == "Message" {
            match yv.get("notification_name").and_then(|v| v.as_str()) {
                Some("Assignment Created" | "Assignment Changed" | "Assignment Due Date Changed") => {
                    "Assignment"
                }
                _ => continue,
            }
        } else {
            match data_type {
                "Announcement" => "Announcement",
                "DiscussionTopic" => "DiscussionTopic",
                "Conversation" => "Conversation",
                "DiscussionEntry" => "DiscussionEntry",
                "AssessmentRequest" => "AssessmentRequest",
                _ => continue,
            }
        };
        if category == "Conversation" {
            // categorize_stream_items: skip when the user has no participant,
            // no last message, or wrote the last message
            let Some(conv_id) = r.asset_id else { continue };
            let Some((cp_state, Some(last_at))) =
                db::stream_conversation_participant(pool, target_user, conv_id).await?
            else {
                continue;
            };
            let Some((author_id, body, author_name)) =
                db::stream_conversation_last_message(pool, target_user, conv_id).await?
            else {
                continue;
            };
            if author_id == Some(target_user) {
                continue;
            }
            // `extract_context`: `last_author.id`
            let author_id = author_id.ok_or_else(|| view_raise("undefined method 'id' for nil".into()))?;
            categorized.entry("Conversation").or_default().push(StreamPresenter {
                stream_item_id: si_id,
                course_id,
                topic_id: None,
                updated_at: last_at,
                unread: cp_state.as_deref() == Some("unread"),
                path: format!("/conversations/{conv_id}"),
                ctx_name: author_name.unwrap_or_default(),
                ctx_linked_to: Some(format!("/users/{author_id}")),
                summary: crate::routes::inbox::serialize::truncate_text(body.as_deref().unwrap_or(""), 250),
            });
            continue;
        }
        // `extract_path`: `polymorphic_path([item.context_type.underscore, ..],
        // "#{..}_id": Shard.short_id_for(item.context_id), id: ..)`; a peer
        // review's path doesn't use the stream item's context
        let (ctx_plural, ctx_key) = if category == "AssessmentRequest" {
            ("", String::new())
        } else {
            stream_item_context_route(r.context_type.as_deref(), category)?
        };
        let unread = r.instance_workflow_state.as_deref() == Some("unread");
        let updated_at = yv
            .get("updated_at")
            .and_then(yaml_time_to_naive)
            .or(r.updated_at)
            .unwrap_or(now);
        let ctx_short_name = yv
            .get("context_short_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (path, ctx_linked_to, summary) = match category {
            "AssessmentRequest" => {
                let Some((path, summary)) = stream_assessment(call, &fenv, target_user, &yv).await?
                else { continue };
                (path, None, summary)
            }
            "Announcement" => {
                let (ctx_id, aid) = show_route(&ctx_key, "announcements", r.context_id, r.asset_id)?;
                topic_ids_to_check.push(aid);
                topic_snapshots.insert(aid, TopicSnapshot::of(&yv));
                (
                    format!("/{ctx_plural}/{ctx_id}/announcements/{aid}"),
                    Some(format!("/{ctx_plural}/{ctx_id}/announcements")),
                    yv.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                )
            }
            "DiscussionTopic" => {
                let (ctx_id, aid) = show_route(&ctx_key, "discussion_topics", r.context_id, r.asset_id)?;
                topic_ids_to_check.push(aid);
                topic_snapshots.insert(aid, TopicSnapshot::of(&yv));
                (
                    format!("/{ctx_plural}/{ctx_id}/discussion_topics/{aid}"),
                    Some(format!("/{ctx_plural}/{ctx_id}/discussion_topics")),
                    yv.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                )
            }
            "DiscussionEntry" => {
                let (ctx_id, topic) =
                    show_route(&ctx_key, "discussion_topics", r.context_id, yv.get("discussion_topic_id").and_then(Yaml::as_i64))?;
                let entry = yv.get("id").and_then(Yaml::as_i64).or(r.asset_id).ok_or(Fallback::NOT_FOUND)?;
                let uid = yv.get("user_id").and_then(Yaml::as_i64).ok_or_else(|| view_raise("undefined method 'short_name' for nil".into()))?;
                let (_, user) = db::user_short_names(pool, &[uid]).await?.pop()
                    .ok_or_else(|| view_raise("undefined method 'short_name' for nil".into()))?;
                let title = yv.get("title").and_then(Yaml::as_str).unwrap_or("");
                (
                    format!("/{ctx_plural}/{ctx_id}/discussion_topics/{topic}?entry_id={entry}"),
                    Some(format!("/{ctx_plural}/{ctx_id}/discussion_entries")),
                    t_inferred(locale, "%{user_name} mentioned you in %{title}.", &[("user_name", &user), ("title", title)]),
                )
            }
            "Assignment" => {
                let (ctx_id, target_aid) =
                    show_route(&ctx_key, "assignments", r.context_id, yv.get("context_id").and_then(|v| v.as_i64()))?;
                (
                    format!("/{ctx_plural}/{ctx_id}/assignments/{target_aid}"),
                    Some(format!("/{ctx_plural}/{ctx_id}/assignments")),
                    yv.get("subject").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                )
            }
            _ => unreachable!(),
        };
        categorized.entry(category).or_default().push(StreamPresenter {
            stream_item_id: si_id,
            course_id,
            topic_id: matches!(category, "Announcement" | "DiscussionTopic").then_some(r.asset_id).flatten(),
            updated_at,
            unread,
            path,
            ctx_name: ctx_short_name,
            ctx_linked_to,
            summary,
        });
    }

    // The partial appends mentions to the list of discussion topics.
    if let Some(entries) = categorized.remove("DiscussionEntry") {
        categorized.entry("DiscussionTopic").or_default().extend(entries);
    }
    if !topic_ids_to_check.is_empty() {
        let hidden =
            invisible_stream_topics(pool, &fenv, &call, target_user, site_admin, &topic_snapshots, now).await?;
        for items in categorized.values_mut() {
            items.retain(|i| i.topic_id.is_none_or(|t| !hidden.contains(&t)));
        }
    }

    let mut html = match heading {
        None => String::new(),
        Some(heading) if instui_nav => format!("<div class=\"page_header_container\">\n    <h1 class=\"page_header\">\n        {heading}\n    </h1>\n</div>\n\n"),
        Some(heading) => format!("<div class=\"page_header_container\">\n    <h2 class=\"recent-activity-header\">\n        {heading}\n    </h2>\n</div>\n\n"),
    };

    html.push_str("<ul class=\"recent_activity unstyled_list\">\n");

    let mut total_items = 0usize;
    for &(cat, cat_class, icon_class, details_label, a11y_label) in &[
        ("Announcement", "announcement", "icon-announcement", "Announcement Details", "Visit Course Announcements"),
        ("Conversation", "conversation", "icon-message", "Conversation Details", "Visit Conversations"),
        ("Assignment", "assignment", "icon-assignment", "Assignment Details", "Visit Course Assignments"),
        ("DiscussionTopic", "discussion_topic", "icon-discussion", "Discussion Details", "Visit Course Discussions"),
        ("AssessmentRequest", "assessment_request", "icon-peer-review", "Peer Review Details", "Visit Course Peer Reviews"),
    ] {
        let Some(items) = categorized.get(cat).filter(|v| !v.is_empty()) else {
            continue;
        };
        total_items += items.len();
        let count = items.len();
        let (key, one, other) = match cat {
            "Announcement" => ("announcement", "*1* Announcement", "*%{count}* Announcements"),
            "Conversation" => ("conversation", "*1* Conversation Message", "*%{count}* Conversation Messages"),
            "Assignment" => ("assignment", "*1* Assignment Notification", "*%{count}* Assignment Notifications"),
            "DiscussionTopic" => ("discussion", "*1* Discussion", "*%{count}* Discussions"),
            _ => ("peer_review", "*1* Peer Review", "*%{count}* Peer Reviews"),
        };
        let cat_title = t_count_wrapped(locale, &format!("helpers.dashboard_helper.x_new_in_{key}s"),
            one, other, count as i64, &[], &[r#"<b class="count">\1</b>"#]);
        let details_label = erb_escape(&t(locale, &format!("helpers.dashboard_helper.{key}_details"), details_label, &[]));
        let a11y_label = erb_escape(&t(locale, &format!("helpers.dashboard_helper.{key}_label"), a11y_label, &[]));
        let unread_column = erb_escape(&t(locale, "shared.recent_activity.unread_column", "Unread", &[]));
        let message_column = erb_escape(&t(locale, "shared.recent_activity.message_column", "Message", &[]));
        let date_column = erb_escape(&t(locale, "shared.recent_activity.date_column", "Date", &[]));
        let unread = erb_escape(&t(locale, "shared.recent_activity_item.unread", "Unread", &[]));
        let unread_count = items.iter().filter(|i| i.unread).count();
        let unread_html = if unread_count > 0 {
            let sr = t_count_wrapped(locale, "shared.recent_activity.unread_count_badge", "1 *unread item*",
                "%{count} *unread items*", unread_count as i64, &[], &[r"<span>\1</span>"]);
            format!(
                "\n              <strong class=\"unread-count\">\n                <span aria-hidden=\"true\">{unread_count}</span>\n                <span class=\"screenreader-only\">{sr}\n                </span>\n              </strong>"
            )
        } else {
            String::new()
        };

        // activity_category_links
        let mut uniq_ctxs: Vec<(&str, Option<&str>)> = Vec::new();
        for it in items {
            let pair = (it.ctx_name.as_str(), it.ctx_linked_to.as_deref());
            if !uniq_ctxs.contains(&pair) {
                uniq_ctxs.push(pair);
            }
        }
        let mut link_parts: Vec<String> = Vec::new();
        let show_ctxs = if uniq_ctxs.len() > 4 { &uniq_ctxs[..4] } else { &uniq_ctxs[..] };
        for &(cname, url) in show_ctxs {
            if let Some(u) = url.filter(|_| cat != "Conversation") {
                link_parts.push(format!(
                    "<a href=\"{}\" aria-label=\"{a11y_label} for {}\">{}</a>",
                    erb_escape(u),
                    erb_escape(cname),
                    erb_escape(cname),
                ));
            } else {
                link_parts.push(erb_escape(cname));
            }
        }
        if uniq_ctxs.len() > 4 {
            link_parts.push(erb_escape(&t(locale, "helpers.dashboard_helper.x_more", "%{x} more...",
                &[("x", &(uniq_ctxs.len() - 4).to_string())])));
        }
        let parts: Vec<_> = link_parts.iter().map(String::as_str).collect();
        let links_sentence = crate::routes::assignments::pages::to_sentence(locale, &parts, false).unwrap_or_default();

        html.push_str(&format!(
            "    <li class=\"stream-category stream-{cat_class}\" data-category=\"{cat}\">\n      <div class=\"stream_header\">\n        <div class=\"image-block\">\n          <div class=image-block-image>\n            <i class=\"{icon_class}\"></i>\n          </div>\n          <div class=image-block-content>\n            <div class=title>\n              {cat_title}\n            </div>{unread_html}\n            <div class=\"links\">\n              {links_sentence}\n            </div>\n          </div>\n        </div>\n        <div class=header-right-side>\n          <a href=\"#\" role=\"button\" class=\"toggle-details\" aria-controls=\"details_container\"></a>\n        </div>\n      </div>\n\n      <div class='details_container'>\n        <table id=\"{cat_class}-details\" class=\"stream-details\">\n          <caption class=\"screenreader-only\">{details_label}</caption>\n          <thead class=\"screenreader-only\">\n            <tr>\n              <th scope=\"col\">{unread_column}</th>\n              <th scope=\"col\">{message_column}</th>\n              <th scope=\"col\">{date_column}</th>\n              <th scope=\"col\"></th>\n            </tr>\n          </thead>\n          <tbody>\n"
        ));

        for it in items {
            let unread_td = if it.unread {
                format!("\n      <div class=\"unread\">\n        <span class=\"screenreader-only\">{unread}</span>\n      </div>\n    ")
            } else {
                "\n  ".to_owned()
            };
            let format_time = |zone| {
                canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(zone), || {
                    crate::i18n::datetime_string_event(locale, it.updated_at, now)
                })
            };
            let dt_str = format_time(&user_zone);
            let tooltip = it.course_id.and_then(|cid| zones.get(&cid))
                .map(format_time).filter(|course| *course != dt_str)
                .map(|course| format!("Local: {}<br>Course: {}", erb_escape(&dt_str), erb_escape(&course)))
                .unwrap_or_else(|| erb_escape(&dt_str));
            let close_label = t_inferred(locale, "Ignore %{item}", &[("item", &it.summary)]);
            let ignore_url = format!("{}/dashboard/ignore_stream_item/{}", call.origin, it.stream_item_id);
            html.push_str(&format!(
                "<tr>\n  <td>{unread_td}</td>\n  <td>\n    <a href=\"{}\" class=\"content_summary\">\n      <span class=\"fake-link\">{}</span>\n      <strong></strong>\n      {}\n    </a>\n  </td>\n  <td class=\"date\">\n    <span data-html-tooltip-title=\"{}\" data-tooltip=\"top\">{}</span>\n  </td>\n  <td class=\"remove\">\n    <a class=\"close ignore-item\" href=\"#\" data-url=\"{}\" data-remove='tr' title=\"{}\" aria-label=\"{}\" role=\"button\">\n      <i class=\"icon-x\" aria-hidden=\"true\"></i>\n    </a>\n  </td>\n</tr>\n",
                erb_escape(&it.path),
                erb_escape(&it.ctx_name),
                erb_escape(&it.summary),
                tooltip,
                erb_escape(&dt_str),
                erb_escape(&ignore_url),
                erb_escape(&close_label),
                erb_escape(&close_label),
            ));
        }

        html.push_str("          </tbody>\n        </table>\n      </div>\n    </li>\n");
    }

    html.push_str("</ul>\n\n");
    Ok((html, total_items))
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
    // `_recent_activity` renders in English only
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::None).await?;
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
    let (mut html, total_items) =
        recent_activity_html(&call, me, target_user, obs_course_ids.as_deref(), None, "Recent Activity").await?;
    if total_items == 0 {
        let facts = db::dashboard_html_facts(pool, target_user, None).await?;
        if facts.has_active_enrollment {
            html.push_str("<div class=\"ic-notification\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-info\"></i>\n    <span class=\"screenreader-only\">\n      information\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message\">\n      <div class=\"ic-notification__title no_recent_messages\">\n        No Recent Messages\n      </div>\n      <span class=\"notification_message\">\n      You don&#39;t have any messages to show in your stream yet.  Once you\nbegin participating in your courses you&#39;ll see this stream fill up\nwith messages from discussions, grading updates, private messages between\nyou and other users, etc.\n\n      </span>\n    </div>\n  </div>\n</div>\n");
        }
    }
    let mut res = (StatusCode::OK, html).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(res)
}

fn yaml_time_to_naive(v: &Yaml) -> Option<chrono::NaiveDateTime> {
    match v {
        Yaml::Time(t) | Yaml::DateTime(t) => {
            let naive = chrono::NaiveDate::from_ymd_opt(t.year, u32::from(t.month), u32::from(t.day))?
                .and_hms_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec))?;
            if t.utc || t.utc_offset == 0 {
                Some(naive)
            } else {
                Some(naive - Duration::seconds(i64::from(t.utc_offset)))
            }
        }
        Yaml::Object { ivars, .. } => ivars.iter().find_map(|(k, v)| match k {
            Yaml::Str(s) | Yaml::Symbol(s) if s == "utc" || s == "time" => yaml_time_to_naive(v),
            _ => None,
        }),
        _ => None,
    }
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

/// What an ERB partial's raise becomes (`ActionView::Template::Error`).
fn view_raise(message: String) -> Fallback {
    Fallback::raised("ActionView::Template::Error", format!("{message} caused by {message}"))
}

/// The anonymous view class a missing route helper names. Rails prints the
/// process's own address here, which no other process can match.
const ANONYMOUS_VIEW: &str = "#<Class:0x0000000000000000>";

/// `polymorphic_path([context_type, category], ..)` for a stream item: the
/// path segment and id key of the routes Rails has (courses for every
/// category; groups for topics, entries and announcements; accounts for
/// announcements), raising as the partial does otherwise.
fn stream_item_context_route(ctx_type: Option<&str>, category: &str) -> Result<(&'static str, String), Fallback> {
    let Some(ct) = ctx_type else {
        return Err(view_raise("undefined method 'underscore' for nil".into()));
    };
    let plural = match (ct, category) {
        ("Course", _) => Some("courses"),
        ("Group", "Announcement" | "DiscussionTopic" | "DiscussionEntry") => Some("groups"),
        ("Account", "Announcement") => Some("accounts"),
        _ => None,
    };
    let prefix = crate::inflector::underscore(ct);
    let Some(plural) = plural else {
        let route = match category {
            "Announcement" => "announcement",
            "Assignment" => "assignment",
            _ => "discussion_topic",
        };
        return Err(view_raise(format!("undefined method '{prefix}_{route}_path' for an instance of {ANONYMOUS_VIEW}")));
    };
    Ok((plural, format!("{prefix}_id")))
}

/// The context and record ids of a `show` route, raising the
/// `UrlGenerationError` the partial's `polymorphic_path` does when
/// `Shard.short_id_for` gave nil.
fn show_route(ctx_key: &str, controller: &str, ctx_id: Option<i64>, id: Option<i64>) -> Result<(i64, i64), Fallback> {
    if let (Some(c), Some(i)) = (ctx_id, id) {
        return Ok((c, i));
    }
    let show = |v: Option<i64>| v.map_or("nil".to_string(), |v| v.to_string());
    let missing: Vec<String> =
        [(ctx_key, ctx_id), ("id", id)].iter().filter(|(_, v)| v.is_none()).map(|(k, _)| format!(":{k}")).collect();
    Err(view_raise(format!(
        "No route matches {{action: \"show\", controller: \"{controller}\", {ctx_key}: {}, id: {}}}, possible unmatched constraints: [{}]",
        show(ctx_id),
        show(id),
        missing.join(", "),
    )))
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

pub(crate) async fn find_or_create_mcc_account(
    pool: &canvas_db::PgPool,
    root_id: i64,
    root_settings_raw: Option<&str>,
    from_settings: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    find_or_create_mcc_account_in(pool, root_id, root_settings_raw, from_settings, now, "en").await
}

pub(crate) async fn find_or_create_mcc_account_in(
    pool: &canvas_db::PgPool,
    root_id: i64,
    root_settings_raw: Option<&str>,
    from_settings: Option<i64>,
    now: chrono::NaiveDateTime,
    locale: &str,
) -> Result<i64, Fallback> {
    let name = crate::i18n::t(locale, "account.manually_created_courses", "Manually-Created Courses", &[]);
    if let Some(id) = db::find_mcc_account_id_named(pool, root_id, from_settings, &name).await? {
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
    // write-safety: find-or-create MCC account; Rails' rerun finds it
    let mcc_id = db::create_mcc_account_named(pool, root_id, &uuid, &lti_guid, now, &name).await?;
    // write-safety: find-or-create MCC account; Rails' rerun finds it
    crate::routes::accounts::invalidate_inherited_caches_on_create(pool, mcc_id, now).await.map_err(Fallback::after_write)?;
    let mut settings = decode_prefs_hash(root_settings_raw)?;
    pref_hash_set(
        &mut settings,
        "manually_created_courses_account_id",
        Yaml::Int(mcc_id),
    );
    // write-safety: find-or-create MCC account; Rails' rerun finds it
    db::update_account_settings(pool, root_id, &yaml::encode(&Yaml::Hash(settings)), now).await?;
    Ok(mcc_id)
}


/// Which page renders `courses/_to_do_list` and the Coming Up `shared/_event_list`.
#[derive(Clone, Copy)]
pub(crate) enum TodoScope {
    /// `dashboard_sidebar`: `contexts: nil`, the user's own context codes, and
    /// the "Teacher To Do" heading under `render_both_to_do_lists`.
    Dashboard { render_both: bool, has_student_enrollment: bool },
    /// The course home: `contexts: [@context]` (no context names), Coming Up
    /// over `course_N`, and the calendar link for the course.
    Course(i64),
}

/// Stands in for a context name the course home doesn't show (`show_context`
/// false); its wrapping lines are removed after rendering.
const NO_CONTEXT: &str = "\u{1}no-context\u{1}";

/// `presenter.needs_reviewing` items of `courses/_to_do_list` (at most one,
/// so none is hidden).
async fn render_reviews(
    call: &Call,
    me: i64,
    root_id: i64,
    reviews: &[db::TodoPeerReviewRow],
    short_names: &HashMap<i64, String>,
    show_context: bool,
    event_string: &impl Fn(chrono::NaiveDateTime) -> String,
) -> Result<String, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut out = String::new();
    for r in reviews {
        // `student_peer_review_url`
        let a2 = r.assessor_workflow_state == "unsubmitted" || {
            let env = Env {
                pool,
                registry: &call.ctx.app.flags,
                site_admin_id: canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
                domain_root_account_id: Some(root_id),
                local: call.ctx.app.test_mode,
            };
            match Target::load(&env, canvas_db::feature_flags::ContextRef::Course(r.course_id)).await? {
                Some(t) => env.feature_enabled(&t, "assignments_2_student").await?,
                None => false,
            }
        };
        let anonymous = r.anonymous_peer_reviews == Some(true);
        let path = match (anonymous, r.asset_anonymous_id.as_deref(), a2) {
            (true, Some(id), _) => super::planner::peer_review_path(r.course_id, r.assignment_id, r.user_id, a2, Some(id)),
            (true, None, true) => format!("/courses/{}/assignments/{}", r.course_id, r.assignment_id),
            (true, None, false) => {
                return Err(view_raise(format!(
                    "No route matches {{action: \"show\", anonymous_id: nil, assignment_id: {}, controller: \"anonymous_submissions\", course_id: {}}}, possible unmatched constraints: [:anonymous_id]",
                    r.assignment_id, r.course_id
                )));
            }
            (false, ..) => super::planner::peer_review_path(r.course_id, r.assignment_id, r.user_id, a2, None),
        };
        // `submission_author_name_for(ar, "#{t("user")}: ")`: `can_read_assessment_user_name?`
        let named = !anonymous || r.user_id == me || {
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: vec![CourseId(r.course_id)],
                accounts: vec![AccountId(root_id)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            perm.ask(|p| {
                p.facts
                    .courses
                    .get(&CourseId(r.course_id))
                    .is_some_and(|c| p.grants(c, Some(UserId(me)), "view_all_grades"))
            })
            .await?
        };
        let author = if named {
            let root = canvas_db::accounts::layout(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
            let allowed = canvas_policy::facts::Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");
            let base = r.reviewee_short_name.as_deref().or(r.reviewee_name.as_deref()).unwrap_or("");
            // `User#pronouns`, translated defaults
            let pronouns = r.reviewee_pronouns.as_deref().filter(|p| allowed && !p.is_empty()).map(|p| match p {
                "she_her" => "She/Her",
                "he_him" => "He/Him",
                "they_them" => "They/Them",
                other => other,
            });
            match pronouns {
                Some(p) => format!("user: {base} ({p})"),
                None => format!("user: {base}"),
            }
        } else {
            "user: Anonymous User".to_string()
        };
        let title = r.title.as_deref().unwrap_or("");
        let pts_html = match r.points_possible {
            Some(pp) => {
                let pts = if (pp - 1.0).abs() < 1e-9 { "1 point".to_string() } else { format!("{} points", fmt_score_num(pp)) };
                format!("{pts}\n                    &bullet;\n                  ")
            }
            None => String::new(),
        };
        let due = r.peer_reviews_due_at.map_or_else(|| "No Due Date".to_string(), event_string);
        let ignore_href = format!("{}/api/v1/users/self/todo/assessment_request_{}/reviewing?permanent=1", call.origin, r.id);
        out.push_str(&format!(
            "          <li class=\"todo\" style=\"\">\n            <a\n              class=\"item\"\n              href=\"{path}\"\n              data-track-category=\"dashboard\"\n              data-track-label=\"todo needs reviewing\"\n              title=\"{}\"\n            >\n              <i class=\"icon-peer-review\"></i>\n              <div class=\"todo-details\">\n                <b class=\"todo-details__title\">Peer Review for {}</b>\n                  <p class=\"todo-details__context\">\n                    {}\n                  </p>\n                <p>\n                  {pts_html}{}\n                </p>\n              </div>\n            </a>\n            <button type=\"button\" class=\"Button Button--icon-action disable_item_link disable-todo-item-link\"\n   title=\"Ignore this assignment\"\n   href=\"#\"\n   data-api-href=\"{ignore_href}\"\n   data-flash-message=\"\"\n>\n  <i class=\"icon-x\" style=\"margin-top:6px\"></i>\n  <span class=\"screenreader-only\">{}</span>\n</button>\n          </li>\n",
            erb_escape(&author),
            erb_escape(title),
            ctx_arg(show_context, short_names.get(&r.course_id).map(String::as_str).unwrap_or("")),
            erb_escape(&due),
            erb_escape(&format!("Ignore {title}")),
        ));
    }
    Ok(out)
}

fn ctx_arg(show_context: bool, name: &str) -> String {
    if show_context { erb_escape(name) } else { NO_CONTEXT.to_string() }
}

fn drop_context_lines(html: String) -> String {
    html.replace(&format!("                  <p class=\"todo-details__context\">\n                    {NO_CONTEXT}\n                  </p>\n"), "")
        .replace(&format!("        <p>{NO_CONTEXT}</p>\n"), "")
}

/// The to-do list and the Coming Up list, which the course home places apart.
pub(crate) struct TodoComingUp {
    pub todo: String,
    pub coming_up: String,
}

/// `courses/_to_do_list` (`ToDoListPresenter`) and the Coming Up
/// `shared/_event_list` over `User#upcoming_events` for a teacher. `cids`:
/// the courses the to-do list is drawn from.
pub(crate) async fn teacher_todo_and_coming_up(
    call: &Call,
    me: i64,
    root_id: i64,
    cids: &[i64],
    now: chrono::NaiveDateTime,
    end_at: chrono::NaiveDateTime,
    scope: TodoScope,
) -> Result<TodoComingUp, Fallback> {
    teacher_todo_and_coming_up_in("en", None, call, me, root_id, cids, now, end_at, scope).await
}

pub(crate) async fn teacher_todo_and_coming_up_in(
    locale: &str,
    assignments: Option<&[(i64, chrono::NaiveDateTime)]>,
    call: &Call,
    me: i64,
    root_id: i64,
    cids: &[i64],
    now: chrono::NaiveDateTime,
    end_at: chrono::NaiveDateTime,
    scope: TodoScope,
) -> Result<TodoComingUp, Fallback> {
    use crate::i18n::{t, t_inferred, t_count_inferred};
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(root_id),
        local: call.ctx.app.test_mode,
    };
    // `set_time_zone`: dates print in the user's zone, else the root account's
    let me_row = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let root_layout_tz = canvas_db::accounts::layout(pool, root_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let zone = crate::routes::calendar::tz::CalTz::for_request(
        me_row.time_zone.as_deref(),
        root_layout_tz.default_time_zone.as_deref(),
    )?;
    let event_string = |dt: chrono::NaiveDateTime| {
        crate::i18n::datetime_string_event(locale, zone.utc_to_local(dt), zone.utc_to_local(now))
    };
    let me_prefs = decode_prefs_hash(me_row.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, me, &me_prefs).await?;

    let show_context = matches!(scope, TodoScope::Dashboard { .. });
    // `contexts: [@context]` narrows every list to the course
    let (uc_cids, uc_gids) = match scope {
        TodoScope::Course(cid) => (vec![cid], vec![]),
        TodoScope::Dashboard { .. } => db::user_cached_context_ids(pool, me).await?,
    };
    let mut student_cids = db::participating_student_course_ids(pool, me).await?;
    if let TodoScope::Course(cid) = scope {
        student_cids.retain(|&c| c == cid);
    }
    let quizzes = db::ungraded_quiz_todos(pool, me, &student_cids, now, now + Duration::days(7), now, 100).await?;
    let mut pr_cids: Vec<i64> = Vec::new();
    if db::has_active_peer_review_sub_assignments(pool, &cids).await?
        || db::has_active_peer_review_sub_assignments(pool, &uc_cids).await?
    {
        let mut all: Vec<i64> = cids.iter().chain(&uc_cids).chain(&student_cids).copied().collect();
        all.sort_unstable();
        all.dedup();
        for cid in all {
            let on = match Target::load(&flag_env, canvas_db::feature_flags::ContextRef::Course(cid)).await? {
                Some(t) => flag_env.feature_enabled(&t, "peer_review_allocation_and_grading").await?,
                None => false,
            };
            if on {
                pr_cids.push(cid);
            }
        }
    }
    let in_pr = |list: &[i64]| -> Vec<i64> { list.iter().copied().filter(|c| pr_cids.contains(c)).collect() };
    // `needs_reviewing`: published assignments only, taken without an ORDER BY
    let reviews = db::todo_peer_reviews(
        pool,
        me,
        &student_cids,
        &in_pr(&student_cids),
        now - Duration::days(14),
        now + Duration::days(14),
    )
    .await?;
    let prsa_submitting = db::peer_review_submission_todos(
        pool,
        me,
        &in_pr(&student_cids),
        now - Duration::days(14),
        now + Duration::days(14),
        100,
    )
    .await?;
    // Compute manage_grades course IDs for To Do list
    let mg_scope = GroupScope {
        users: vec![UserId(me)],
        courses: cids.iter().copied().map(CourseId).collect(),
        accounts: vec![AccountId(root_id)],
        ..GroupScope::default()
    };
    let mut mg_perm = Perm::load(&call, &mg_scope).await?;
    let grading_cids: Vec<i64> = mg_perm
        .ask(|p| {
            cids.iter()
                .copied()
                .filter(|&cid| {
                    p.facts
                        .courses
                        .get(&CourseId(cid))
                        .is_some_and(|c| p.grants(c, Some(UserId(me)), "manage_grades"))
                })
                .collect()
        })
        .await?;

    // `course_ids_for_todo_lists(:select_final_grade)`
    let moderate_cids: Vec<i64> = mg_perm
        .ask(|p| {
            cids.iter()
                .copied()
                .filter(|&cid| {
                    p.facts
                        .courses
                        .get(&CourseId(cid))
                        .is_some_and(|c| p.grants(c, Some(UserId(me)), "select_final_grade"))
                })
                .collect()
        })
        .await?;

    // Check checkpointed courses
    let mut cp_cids: Vec<i64> = Vec::new();
    let cinfo = db::course_basic_info(pool, &cids).await?;
    let mut acct_cp: HashMap<i64, bool> = HashMap::new();
    for &(cid, ..) in &cinfo {
        let Some(aid) = mg_perm.facts.courses.get(&CourseId(cid)).map(|c| c.account.0) else {
            continue;
        };
        let on = if let Some(&v) = acct_cp.get(&aid) {
            v
        } else {
            let t = Target::account(&flag_env, aid).await?;
            let v = flag_env.feature_enabled(&t, "discussion_checkpoints").await?;
            acct_cp.insert(aid, v);
            v
        };
        if on {
            cp_cids.push(cid);
        }
    }
    // Checkpoints: sub-assignments needing grading or submitting in checkpoint
    // courses, and upcoming ones in the user's checkpoint context codes.
    let (sub_g, sub_s) = if cp_cids.is_empty() {
        (vec![], vec![])
    } else {
        (
            db::todo_assignments_needing_grading(pool, me, &grading_cids, &cp_cids, true).await?,
            db::todo_assignments_needing_submitting(pool, me, &student_cids, &cp_cids, true, now - Duration::days(28), end_at, now).await?,
        )
    };
    let mut uc_cp_cids: Vec<i64> = Vec::new();
    for &(cid, _, _, aid, _, _) in &db::course_basic_info(pool, &uc_cids).await? {
        let on = if let Some(&v) = acct_cp.get(&aid) {
            v
        } else {
            let t = Target::account(&flag_env, aid).await?;
            let v = flag_env.feature_enabled(&t, "discussion_checkpoints").await?;
            acct_cp.insert(aid, v);
            v
        };
        if on {
            uc_cp_cids.push(cid);
        }
    }
    let sub_u = db::upcoming_assignment_ids(pool, &uc_cp_cids, now, end_at, "SubAssignment").await?;

    let mut grading_rows = db::todo_assignments_needing_grading(pool, me, &grading_cids, &cp_cids, false).await?;
    grading_rows.extend(sub_g);
    grading_rows.extend(db::peer_review_grading_todos(pool, me, &in_pr(&grading_cids)).await?);
    let mut submitting_rows = db::todo_assignments_needing_submitting(
        pool,
        me,
        &student_cids,
        &cp_cids,
        false,
        now - Duration::days(28),
        end_at,
        now,
    )
    .await?;
    submitting_rows.extend(sub_s);
    submitting_rows.extend(prsa_submitting);

    // Upcoming calendar events + assignments (next 7 days)
    // `setup_context_lookups([course])` on the course home; `cached_context_codes` on the dashboard
    let mut context_codes: Vec<String> = match scope {
        TodoScope::Course(_) => vec![],
        TodoScope::Dashboard { .. } => vec![format!("user_{me}")],
    };
    context_codes.extend(uc_cids.iter().map(|id| format!("course_{id}")));
    context_codes.extend(uc_gids.iter().map(|id| format!("group_{id}")));
    let section_codes =
        crate::routes::calendar::user_section_context_codes(&call, me, &context_codes, false, false).await?;
    let user_asset = format!("user_{me}");
    let mut cal_events = canvas_db::calendar_rows::list_calendar_events(
        pool,
        &canvas_db::calendar_rows::CalendarEventQuery {
            user_asset: Some(&user_asset),
            context_codes: &context_codes,
            section_codes: &section_codes,
            date_filter: canvas_db::calendar_rows::DateFilter::Between(now, end_at),
            important_dates: false,
            blackout_date: false,
        },
    )
    .await?;
    if !cal_events.is_empty() {
        let ev_ids: Vec<i64> = cal_events.iter().map(|e| e.id).collect();
        let children = canvas_db::calendar_rows::calendar_events_by_parent_ids(pool, &ev_ids).await?;
        let with_children: HashSet<i64> = children
            .into_iter()
            .filter_map(|c| c.parent_calendar_event_id)
            .collect();
        cal_events.retain(|e| e.context_type == "AppointmentGroup" || !with_children.contains(&e.id));
    }
    cal_events.truncate(20);
    let mut upcoming_asg_ids = db::upcoming_assignment_ids(pool, &uc_cids, now, end_at, "Assignment").await?;
    upcoming_asg_ids.extend(sub_u);
    upcoming_asg_ids.extend(
        db::upcoming_assignment_ids(pool, &in_pr(&uc_cids), now, end_at, "PeerReviewSubAssignment").await?,
    );
    // `select_available_assignments`: only courses with an `active_by_date`
    // enrollment (the dashboard's cached contexts already are)
    if let TodoScope::Course(cid) = scope {
        if !db::course_user_has_active_by_date_enrollment(pool, cid, me).await? {
            upcoming_asg_ids.clear();
        }
    }

    let assignment_dates: HashMap<_, _> = assignments.unwrap_or_default().iter().copied().collect();
    if let Some(items) = assignments {
        cal_events.clear();
        upcoming_asg_ids = items.iter().map(|(id, _)| *id).collect();
    }

    // Load AssignmentRows for all referenced assignments (grading, submitting, upcoming)
    let moderation_rows = db::todo_assignments_needing_moderation(pool, me, &moderate_cids, &cp_cids).await?;
    let mut all_asg_ids: Vec<i64> = Vec::new();
    for r in grading_rows.iter().chain(&moderation_rows) {
        all_asg_ids.push(r.id);
    }
    for r in &submitting_rows {
        all_asg_ids.push(r.id);
    }
    for &aid in &upcoming_asg_ids {
        all_asg_ids.push(aid);
    }
    all_asg_ids.sort_unstable();
    all_asg_ids.dedup();

    // Check if any assignment has moderated_grading (needs_moderation)
    let arows_opt = if all_asg_ids.is_empty() {
        None
    } else {
        let need = canvas_serializers::assignment::AssignmentNeed {
            assignments: all_asg_ids.clone(),
            viewer: Some(me),
            include_needs_grading: true,
            ..canvas_serializers::assignment::AssignmentNeed::default()
        };
        let rows = canvas_serializers::assignment::AssignmentRows::load(pool, &need, root_id, now).await?;
        Some(rows)
    };

    // `parent_assignment.discussion_topic.reply_to_entry_required_count` per checkpoint
    let sub_parents: Vec<i64> = arows_opt
        .iter()
        .flat_map(|ar| ar.assignments.values())
        .filter(|a| a.kind == "SubAssignment")
        .filter_map(|a| a.parent_assignment_id)
        .collect();
    let required_replies: HashMap<i64, Option<i32>> =
        canvas_db::calendar_feed_rows::reply_to_entry_required_counts(pool, &sub_parents)
            .await?
            .into_iter()
            .collect();
    // `Grade %{assignment} Reply to Topic`-style titles; `None` for a plain assignment
    // (`courses/_recent_event` defaults a missing count to 1; the to-do list doesn't)
    let checkpoint_suffix = |a: &canvas_db::serializer_assignment_rows::Assignment, default_one: bool| -> Result<Option<String>, Fallback> {
        if a.kind != "SubAssignment" {
            return Ok(None);
        }
        match a.sub_assignment_tag.as_deref() {
            Some("reply_to_topic") => Ok(Some(" Reply to Topic".to_string())),
            tag if default_one || tag == Some("reply_to_entry") => {
                let n = a
                    .parent_assignment_id
                    .and_then(|p| required_replies.get(&p).copied().flatten())
                    .or(default_one.then_some(1))
                    .ok_or_else(|| Fallback::nil_method("reply_to_entry_required_count"))?;
                Ok(Some(format!(" Required Replies ({n})")))
            }
            _ => Ok(None),
        }
    };

    let open_in_new_tab = match Target::load(
        &flag_env,
        canvas_db::feature_flags::ContextRef::User(me),
    )
    .await?
    {
        Some(ut) => flag_env.feature_enabled(&ut, "open_todos_in_new_tab").await?,
        None => false,
    };

    // Filter submitting_rows by DA visibility + compute per-assignment metadata via AssignmentView
    let mut grading_counts: HashMap<i64, i64> = HashMap::new();
    let mut asg_due_label: HashMap<i64, String> = HashMap::new();
    let mut upcoming_asg_list: Vec<(i64, chrono::NaiveDateTime, String, i64, Option<f64>, Option<String>)> = Vec::new();
    let mut course_short_names: HashMap<i64, String> = HashMap::new();
    let mut all_sn_cids: Vec<i64> = cids.to_vec();
    all_sn_cids.extend(uc_cids.iter().copied());
    all_sn_cids.extend(quizzes.iter().map(|q| q.context_id));
    all_sn_cids.extend(reviews.iter().map(|r| r.course_id));
    all_sn_cids.sort_unstable();
    all_sn_cids.dedup();
    for (cid, name, _, code, _, _) in db::course_sidebar_info(pool, &all_sn_cids).await? {
        let sn = nicks
            .get(&cid)
            .map(String::as_str)
            .or(code.as_deref())
            .or(name.as_deref())
            .unwrap_or("")
            .to_string();
        course_short_names.insert(cid, sn);
    }

    if let Some(ref arows) = arows_opt {
        let (gscope, cw_scope) = arows.policy_scopes(Some(me), root_id);
        let mut cw_perm = crate::routes::calendar::assignments_cal::CwCalPerm::load(&call, &gscope, &cw_scope).await?;
        let enc_key = crate::routes::calendar::assignments_cal::encryption_key(&call)?.to_string();
        let jwt_key = crate::routes::calendar::assignments_cal::jwt_encryption_key()?;
        let (vis_sub, g_cnts, due_lbls, up_asgs) = cw_perm
            .ask(|p| {
                let v = canvas_serializers::View {
                    p,
                    rows: &arows.base,
                    viewer: Some(me),
                    domain_root: root_id,
                    origin: &call.origin,
                };
                let av = canvas_serializers::assignment::AssignmentView {
                    view: &v,
                    rows: arows,
                    encryption_key: &enc_key,
                    jwt_key,
                };
                let mut vis: HashSet<i64> = HashSet::new();
                for r in &submitting_rows {
                    if let Some(a) = arows.assignments.get(&r.id) {
                        if av.assignment_visible_to_user(a, Some(me)) {
                            vis.insert(r.id);
                        }
                    }
                }
                let mut gcnt: HashMap<i64, i64> = HashMap::new();
                let mut dlbl: HashMap<i64, String> = HashMap::new();
                for &aid in &all_asg_ids {
                    if let Some(a) = arows.assignments.get(&aid) {
                        if let Some(c) = arows.needs_grading_counts.get(&aid) {
                            gcnt.insert(aid, *c);
                        }
                        let has_ovs = arows
                            .overrides
                            .iter()
                            .any(|o| o.assignment_id == Some(aid) && o.workflow_state == "active");
                        // `due_at(assignment, @current_user)`
                        let due = if has_ovs {
                            match av.due_at_label_date(a).map_err(Fallback::from)? {
                                canvas_serializers::assignment::DueAtLabel::Multiple => {
                                    dlbl.insert(aid, "Multiple Due Dates".to_string());
                                    continue;
                                }
                                canvas_serializers::assignment::DueAtLabel::Single(d) => d,
                            }
                        } else {
                            a.due_at
                        };
                        let lbl = match due {
                            Some(dt) => event_string(dt),
                            None => "No Due Date".to_string(),
                        };
                        dlbl.insert(aid, lbl);
                    }
                }
                let mut ulist = Vec::new();
                for &aid in &upcoming_asg_ids {
                    let Some(a) = arows.assignments.get(&aid) else { continue };
                    // Rails checks no visibility here, only `overridden_for(user)` dates;
                    // an observer's come from the observed students' overrides
                    let observer = p.facts.coursework.cw_enrollments.iter().any(|e| {
                        e.course_id == CourseId(a.context_id)
                            && e.user_id == UserId(me)
                            && e.kind == canvas_policy::facts::EnrollmentType::Observer
                            && e.workflow_state != "deleted"
                    });
                    if !observer && !av.assignment_visible_to_user(a, Some(me)) {
                        continue;
                    }
                    let due = match assignment_dates.get(&aid) {
                        Some(date) => Some(*date),
                        None => super::activity::upcoming_due(&av, a, me, now, end_at)?,
                    };
                    let Some(due) = due else {
                        continue;
                    };
                    ulist.push((
                        a.id,
                        due,
                        a.title.clone().unwrap_or_default(),
                        a.context_id,
                        a.points_possible,
                        a.submission_types.clone(),
                    ));
                }
                Ok::<_, Fallback>((vis, gcnt, dlbl, ulist))
            })
            .await??;
        submitting_rows.retain(|r| vis_sub.contains(&r.id));
        grading_counts = g_cnts;
        // `assignments_arr.reject { |a| counts[a.global_id] == 0 }`
        grading_rows.retain(|r| grading_counts.get(&r.id).copied().unwrap_or(0) > 0);
        asg_due_label = due_lbls;
        upcoming_asg_list = up_asgs;
    }

    // Sort grading & submitting matching `ToDoListPresenter`
    grading_rows.sort_by_key(|r| r.due_at.or(r.updated_at));
    // The presenter inserts quizzes between assignments and checkpoints. Keep
    // the two id spaces separate even when an assignment has the same id.
    #[derive(Clone, Copy)]
    enum Submitting<'a> {
        Assignment(&'a db::TodoAssignmentRow),
        Quiz(&'a db::UngradedQuizTodoRow),
    }
    let mut submitting: Vec<_> = submitting_rows.iter()
        .filter(|r| r.kind == "Assignment").map(Submitting::Assignment)
        .chain(quizzes.iter().map(Submitting::Quiz))
        .chain(submitting_rows.iter().filter(|r| r.kind != "Assignment").map(Submitting::Assignment))
        .collect();
    submitting.sort_by_key(|item| match item {
        Submitting::Assignment(r) => r.cached_due_date.or(r.due_at).or(r.updated_at),
        Submitting::Quiz(q) => Some(q.user_due_date),
    });

    // Render `courses/_to_do_list.html.erb`
    let mut out = String::new();
    let visible_limit = 5usize;
    if !grading_rows.is_empty() || !moderation_rows.is_empty() || !submitting.is_empty() || !reviews.is_empty() {
        let heading = if matches!(scope, TodoScope::Dashboard { render_both: true, has_student_enrollment: true }) {
            t_inferred(locale, "Teacher To Do", &[])
        } else {
            t(locale, "courses.to_do_list.headings.to_do", "To Do", &[])
        };
        out.push_str(&format!(
            "\n      <h2 class=\"todo-list-header\" tabindex=\"-1\">\n          {heading}\n      </h2>\n      <ul class=\"right-side-list to-do-list\">\n"
        ));
        // the label reads `assignment.needs_grading_count` (`manual_count`, every
        // section) while the badge is the viewer's (section-filtered) count
        let mut full_counts: HashMap<i64, i64> = HashMap::new();
        let mut by_course: HashMap<i64, Vec<i64>> = HashMap::new();
        for r in &grading_rows {
            by_course.entry(r.context_id).or_default().push(r.id);
        }
        for (cid, ids) in &by_course {
            for (aid, n) in canvas_db::serializer_assignment_rows::needs_grading_counts(pool, *cid, ids, None).await? {
                full_counts.insert(aid, n);
            }
        }
        for (i, r) in grading_rows.iter().enumerate() {
            let hidden_style = if i >= visible_limit { "display: none;" } else { "" };
            let target_attr = if open_in_new_tab { "target=\"_blank\"" } else { "" };
            let cnt = grading_counts.get(&r.id).copied().unwrap_or(0);
            let total = full_counts.get(&r.id).copied().unwrap_or(cnt);
            let badge = if cnt > 999 { "999+".to_string() } else { cnt.to_string() };
            let sr_label = if cnt > 999 {
                t_inferred(locale, "More than 999 submissions need grading", &[])
            } else {
                t_count_inferred(locale, "1 submission needs grading", "%{count} submissions need grading", total, &[])
            };
            let a_opt = arows_opt.as_ref().and_then(|ar| ar.assignments.get(&r.id));
            let title = a_opt.and_then(|a| a.title.as_deref()).unwrap_or("");
            let ctx_sn = nicks
                .get(&r.context_id)
                .map(String::as_str)
                .or(r.course_short_name.as_deref())
                .or(r.course_name.as_deref())
                .unwrap_or("");
            let due_lbl = asg_due_label.get(&r.id).map(String::as_str).unwrap_or("No Due Date");
            let pts_html = if let Some(pp) = a_opt.and_then(|a| a.points_possible) {
                let pts_txt = if (pp - 1.0).abs() < 1e-9 {
                    "1 point".to_string()
                } else {
                    format!("{} points", fmt_score_num(pp))
                };
                format!("{pts_txt}\n                    &bullet;\n                  ")
            } else {
                String::new()
            };
            let suffix = match a_opt {
                Some(a) => checkpoint_suffix(a, false)?,
                None => None,
            };
            let (grade_aid, asset) = match (&suffix, r.parent_assignment_id) {
                _ if r.kind == "PeerReviewSubAssignment" => (r.id, format!("peer_review_sub_assignment_{}", r.id)),
                (Some(_), Some(pid)) => (pid, format!("sub_assignment_{}", r.id)),
                (Some(_), None) => return Err(Fallback::nil_method("id")),
                (None, _) => (r.id, format!("assignment_{}", r.id)),
            };
            let href = format!("/courses/{}/gradebook/speed_grader?assignment_id={grade_aid}", r.context_id);
            let ignore_href = format!("{}/api/v1/users/self/todo/{asset}/grading", call.origin);
            let sr_ignore = t_inferred(locale, "Ignore %{item} until new submission", &[("item", title)]);
            let ignore = erb_escape(&t_inferred(locale, "Ignore until new submission", &[]));
            let flash = erb_escape(&t_inferred(locale, "This item will reappear when a new submission is made.", &[]));
            let grade_title = t_inferred(locale, "Grade %{assignment}", &[("assignment", title)]);
            out.push_str(&format!(
                "          <li class=\"todo\" style=\"{hidden_style}\">\n            <a\n              class=\"item\"\n              href=\"{href}\"\n              {target_attr}\n              data-track-category=\"dashboard\"\n              data-track-label=\"todo needs grading\"\n            >\n              <div class=\"todo-badge-wrapper\">\n                <div class=\"todo-badge\">\n                  <span aria-hidden=\"true\">{badge}</span>\n                  <span class=\"screenreader-only\">{sr_label}</span>\n                </div>\n              </div>\n              <div class=\"todo-details\">\n                  <b class=\"todo-details__title\">{}</b>\n                  <p class=\"todo-details__context\">\n                    {}\n                  </p>\n                <p>\n                  {pts_html}{}\n                </p>\n              </div>\n            </a>\n            <button type=\"button\" class=\"Button Button--icon-action disable_item_link disable-todo-item-link\"\n   title=\"{ignore}\"\n   href=\"#\"\n   data-api-href=\"{ignore_href}\"\n   data-flash-message=\"{flash}\"\n>\n  <i class=\"icon-x\" style=\"margin-top:6px\"></i>\n  <span class=\"screenreader-only\">{}</span>\n</button>\n          </li>\n",
                erb_escape(&format!("{grade_title}{}", suffix.as_deref().unwrap_or(""))),
                ctx_arg(show_context, ctx_sn),
                erb_escape(due_lbl),
                erb_escape(&sr_ignore),
            ));
        }
        for (i, r) in moderation_rows.iter().enumerate() {
            let hidden_style = if i >= visible_limit { "display: none;" } else { "" };
            let a_opt = arows_opt.as_ref().and_then(|ar| ar.assignments.get(&r.id));
            let st = a_opt.and_then(|a| a.submission_types.as_deref()).unwrap_or("");
            let (icon_aria, icon_class) = match st {
                "online_quiz" => ("Quiz", "icon-quiz"),
                "discussion_topic" => ("Discussion", "icon-discussion"),
                "peer_review" => ("Peer Review", "icon-peer-review"),
                _ => ("Assignment", "icon-assignment"),
            };
            let title = a_opt.and_then(|a| a.title.as_deref()).unwrap_or("");
            let ctx_sn = nicks
                .get(&r.context_id)
                .map(String::as_str)
                .or(r.course_short_name.as_deref())
                .or(r.course_name.as_deref())
                .unwrap_or("");
            let due_lbl = asg_due_label.get(&r.id).map(String::as_str).unwrap_or("No Due Date");
            let pts_html = if let Some(pp) = a_opt.and_then(|a| a.points_possible) {
                let pts_txt = if (pp - 1.0).abs() < 1e-9 {
                    "1 point".to_string()
                } else {
                    format!("{} points", fmt_score_num(pp))
                };
                format!("{pts_txt}\n                    &bullet;\n                  ")
            } else {
                String::new()
            };
            let href = format!("/courses/{}/assignments/{}/moderate", r.context_id, r.id);
            let ignore_href = format!("{}/api/v1/users/self/todo/assignment_{}/moderation", call.origin, r.id);
            let sr_ignore = format!("Ignore {title} until new mark");
            out.push_str(&format!(
                "          <li class=\"todo\" style=\"{hidden_style}\">\n            <a\n            class=\"item\"\n            href=\"{href}\"\n            data-track-category=\"dashboard\"\n            data-track-label=\"todo needs moderation\"\n            >\n              <i class=\"{icon_class}\" aria-label=\"{icon_aria}\"></i>\n              <div class=\"todo-details\">\n                <b class=\"todo-details__title\">Moderate {}</b>\n                  <p class=\"todo-details__context\">\n                    {}\n                  </p>\n                <p>\n                  {pts_html}{}\n                </p>\n              </div>\n            </a>\n            <button type=\"button\" class=\"Button Button--icon-action disable_item_link disable-todo-item-link\"\n   title=\"Ignore until new mark\"\n   href=\"#\"\n   data-api-href=\"{ignore_href}\"\n   data-flash-message=\"This item will reappear when there are new grades to moderate.\"\n>\n  <i class=\"icon-x\" style=\"margin-top:6px\"></i>\n  <span class=\"screenreader-only\">{}</span>\n</button>\n          </li>\n",
                erb_escape(title),
                ctx_arg(show_context, ctx_sn),
                erb_escape(due_lbl),
                erb_escape(&sr_ignore),
            ));
        }
        for (i, item) in submitting.iter().copied().enumerate() {
            let (a_opt, quiz) = match item {
                Submitting::Quiz(q) => (None, Some(q)),
                Submitting::Assignment(r) => (arows_opt.as_ref().and_then(|rows| rows.assignments.get(&r.id)), None),
            };
            let hidden_style = if i >= visible_limit { "display: none;" } else { "" };
            let st = if quiz.is_some() { "online_quiz" } else { a_opt.and_then(|a| a.submission_types.as_deref()).unwrap_or("") };
            let (icon_aria, icon_class) = match st {
                "online_quiz" => ("Quiz", "icon-quiz"),
                "discussion_topic" => ("Discussion", "icon-discussion"),
                "peer_review" => ("Peer Review", "icon-peer-review"),
                _ => ("Assignment", "icon-assignment"),
            };
            let title = quiz.and_then(|q| q.title.as_deref()).or_else(|| a_opt.and_then(|a| a.title.as_deref())).unwrap_or("");
            let action_str = if st == "online_quiz" {
                format!("Take {title}")
            } else if a_opt.is_some_and(|a| a.grading_type.as_deref() != Some("not_graded"))
                && !matches!(st, "" | "none" | "not_graded" | "on_paper" | "wiki_page")
            {
                format!("Turn in {title}")
            } else {
                format!("Complete {title}")
            };
            let (ctx_sn, due_lbl, href, asset) = match item {
                Submitting::Quiz(q) =>
                (
                    course_short_names.get(&q.context_id).map(String::as_str).unwrap_or(""),
                    event_string(q.user_due_date),
                    format!("/courses/{}/quizzes/{}#submit", q.context_id, q.id),
                    format!("quizzes:quiz_{}", q.id),
                ),
                Submitting::Assignment(r) => {
                let (page_path, asset) = match r.kind.as_str() {
                    "PeerReviewSubAssignment" => (
                        format!("{}/peer_reviews", r.parent_assignment_id.ok_or_else(|| Fallback::nil_method("id"))?),
                        format!("peer_review_sub_assignment_{}", r.id),
                    ),
                    "SubAssignment" => (
                        format!("{}#submit", r.parent_assignment_id.ok_or_else(|| Fallback::nil_method("id"))?),
                        format!("sub_assignment_{}", r.id),
                    ),
                    _ => (format!("{}#submit", r.id), format!("assignment_{}", r.id)),
                };
                (
                    nicks.get(&r.context_id).map(String::as_str).or(r.course_short_name.as_deref()).or(r.course_name.as_deref()).unwrap_or(""),
                    asg_due_label.get(&r.id).cloned().unwrap_or_else(|| "No Due Date".into()),
                    format!("/courses/{}/assignments/{page_path}", r.context_id),
                    asset,
                )
                }
            };
            let pts_html = if let Some(pp) = quiz.and_then(|q| q.points_possible).or_else(|| a_opt.and_then(|a| a.points_possible)) {
                let pts_txt = if (pp - 1.0).abs() < 1e-9 {
                    "1 point".to_string()
                } else {
                    format!("{} points", fmt_score_num(pp))
                };
                format!("{pts_txt}\n                    &bullet;\n                  ")
            } else {
                String::new()
            };
            let suffix = match a_opt {
                Some(a) => checkpoint_suffix(a, false)?,
                None => None,
            };
            let action_str = format!("{action_str}{}", suffix.as_deref().unwrap_or(""));
            let ignore_href = format!("{}/api/v1/users/self/todo/{asset}/submitting?permanent=1", call.origin);
            let sr_ignore = format!("Ignore {title}");
            out.push_str(&format!(
                "          <li class=\"todo\" style=\"{hidden_style}\">\n            <a\n              class=\"item\"\n              href=\"{href}\"\n              data-track-category=\"dashboard\"\n              data-track-label=\"todo needs submitting\"\n            >\n              <i class=\"{icon_class}\" aria-label=\"{icon_aria}\"></i>\n              <div class=\"todo-details\">\n                  <b  class=\"todo-details__title\">{}</b>\n                  <p class=\"todo-details__context\">\n                    {}\n                  </p>\n                <p>\n                  {pts_html}{}\n                </p>\n              </div>\n            </a>\n            <button type=\"button\" class=\"Button Button--icon-action disable_item_link disable-todo-item-link\"\n   title=\"Ignore this assignment\"\n   href=\"#\"\n   data-api-href=\"{ignore_href}\"\n   data-flash-message=\"\"\n>\n  <i class=\"icon-x\" style=\"margin-top:6px\"></i>\n  <span class=\"screenreader-only\">{}</span>\n</button>\n          </li>\n",
                erb_escape(&action_str),
                ctx_arg(show_context, ctx_sn),
                erb_escape(&due_lbl),
                erb_escape(&sr_ignore),
            ));
        }
        out.push_str(&render_reviews(&call, me, root_id, &reviews, &course_short_names, show_context, &event_string).await?);
        let hidden_count = grading_rows.len().saturating_sub(visible_limit)
            + moderation_rows.len().saturating_sub(visible_limit)
            + submitting.len().saturating_sub(visible_limit)
            + reviews.len().saturating_sub(visible_limit);
        if hidden_count > 0 {
            out.push_str(&format!(
                "          <li>\n          <a href=\"#\" class=\"more_link\">\n            {hidden_count} more...\n          </a>\n          </li>\n"
            ));
        }
        out.push_str("      </ul>\n");
    }

    let todo = std::mem::take(&mut out);

    // Render Coming Up (`shared/_event_list` + `courses/_recent_event`)
    enum UpcomingItem {
        Cal {
            id: i64,
            start_at: chrono::NaiveDateTime,
            title: String,
            ctx_name: String,
        },
        Asg {
            id: i64,
            due_at: chrono::NaiveDateTime,
            title: String,
            course_id: i64,
            ctx_name: String,
            points_possible: Option<f64>,
            submission_types: Option<String>,
            due_label: String,
            /// `readable_grade(submission)` unless the assignment is muted
            grade: Option<String>,
        },
    }
    let mut up_items: Vec<UpcomingItem> = Vec::new();
    let up_ids: Vec<i64> = upcoming_asg_list.iter().map(|u| u.0).collect();
    let my_grades: HashMap<i64, (Option<String>, String)> =
        db::user_submission_grades(pool, me, &up_ids)
            .await?
            .into_iter()
            .map(|(aid, g, ws)| (aid, (g, ws)))
            .collect();
    let mut group_names_cache: HashMap<i64, String> = HashMap::new();
    let ev_gids: Vec<i64> = cal_events
        .iter()
        .filter(|e| e.context_type == "Group")
        .map(|e| e.context_id)
        .collect();
    if !ev_gids.is_empty() {
        for (gid, gname) in db::group_names(pool, &ev_gids).await? {
            group_names_cache.insert(gid, gname.unwrap_or_default());
        }
    }
    for ev in &cal_events {
        let Some(sa) = ev.start_at else { continue };
        // _recent_event uses effective_context for appointment and section
        // events, whose owner need not be the course shown on the calendar.
        let course = ev.effective_context_code.as_deref()
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.strip_prefix("course_"))
            .and_then(|s| s.parse::<i64>().ok())
            .and_then(|id| course_short_names.get(&id));
        let cname = match ev.context_type.as_str() {
            _ if course.is_some() => course.cloned().unwrap_or_default(),
            "Course" => course_short_names.get(&ev.context_id).cloned().unwrap_or_default(),
            "User" => canvas_db::users::profile(pool, me)
                .await?
                .map(|p| p.short_name().to_string())
                .unwrap_or_default(),
            "Group" => group_names_cache.get(&ev.context_id).cloned().unwrap_or_default(),
            "CourseSection" => canvas_db::calendar_rows::sections_by_ids(pool, &[ev.context_id]).await?
                .into_iter().next().ok_or_else(|| Fallback::nil_method("short_name"))?.name,
            _ => return Err(Fallback::nil_method("short_name")),
        };
        up_items.push(UpcomingItem::Cal {
            id: ev.id,
            start_at: sa,
            title: ev.title.clone().unwrap_or_default(),
            ctx_name: cname,
        });
    }
    for (aid, due, title, cid, pp, st) in upcoming_asg_list {
        let cname = course_short_names.get(&cid).cloned().unwrap_or_default();
        // a checkpoint links to its parent and names its checkpoint
        let (link_id, title) = match arows_opt.as_ref().and_then(|ar| ar.assignments.get(&aid)) {
            // `recent_event_url` links a peer review sub-assignment to its parent
            Some(a) if a.kind == "PeerReviewSubAssignment" => (
                a.parent_assignment_id
                    .ok_or_else(|| Fallback::nil_method("id"))?,
                title,
            ),
            Some(a) => match checkpoint_suffix(a, true)? {
                Some(sfx) => (
                    a.parent_assignment_id
                        .ok_or_else(|| Fallback::nil_method("id"))?,
                    format!("{title}{sfx}"),
                ),
                None => (aid, title),
            },
            None => (aid, title),
        };
        let due_label = asg_due_label
            .get(&aid)
            .cloned()
            .unwrap_or_else(|| event_string(due));
        let grade = match (my_grades.get(&aid), arows_opt.as_ref().and_then(|ar| ar.assignments.get(&aid))) {
            (Some((g, ws)), Some(a)) if !a.muted => {
                format_readable_grade(g.as_deref(), ws, a.grading_type.as_deref(), pp)
            }
            _ => None,
        };
        up_items.push(UpcomingItem::Asg {
            grade,
            id: link_id,
            due_at: due,
            title,
            course_id: cid,
            ctx_name: cname,
            points_possible: pp,
            submission_types: st,
            due_label,
        });
    }
    up_items.sort_by(|a, b| {
        let ka = match a {
            UpcomingItem::Cal { start_at, title, .. } => (*start_at, title.to_lowercase()),
            UpcomingItem::Asg { due_at, title, .. } => (*due_at, title.to_lowercase()),
        };
        let kb = match b {
            UpcomingItem::Cal { start_at, title, .. } => (*start_at, title.to_lowercase()),
            UpcomingItem::Asg { due_at, title, .. } => (*due_at, title.to_lowercase()),
        };
        ka.cmp(&kb)
    });
    if assignments.is_none() { up_items.truncate(20); }

    let cal_url = match scope {
        TodoScope::Course(cid) => format!("{}/calendar?include_contexts=course_{cid}", call.origin),
        TodoScope::Dashboard { .. } => format!("{}/calendar", call.origin),
    };
    let heading = if assignments.is_some() {
        t(locale, "assignments.assignments_list_right_side.titles.upcoming_assignments", "Upcoming Assignments", &[])
    } else {
        t_inferred(locale, "Coming Up", &[])
    };
    let calendar = erb_escape(&t(locale, "shared.event_list.links.view_calendar", "View Calendar", &[]));
    out.push_str(&format!(
        "\n<div class=\"events_list\n  coming_up\"\n>\n  <div class=\"h2 shared-space\">\n    <h2>{heading}</h2>\n      <a\n        class='event-list-view-calendar icon-calendar-day standalone-icon element_toggler_inst_focus_ring'\n        href='{cal_url}'\n      >\n        {calendar}\n      </a>\n  </div>\n  <ul class=\"right-side-list events\">\n"
    ));
    if up_items.is_empty() {
        let empty = if assignments.is_some() {
            t(locale, "shared.event_list.nothing_for_now", "Nothing for now", &[])
        } else {
            t(locale, "shared.event_list.nothing_one_week", "Nothing for the next week", &[])
        };
        out.push_str(&format!("    <li>\n      <small>\n          {empty}\n      </small>\n    </li>\n"));
    } else {
        let mut display_count = 3usize;
        if up_items.len() == display_count + 1 {
            display_count += 1;
        }
        for (i, item) in up_items.iter().enumerate() {
            let hidden_style = if i >= display_count { "display: none;" } else { "" };
            match item {
                UpcomingItem::Cal { start_at, title, ctx_name, .. } => {
                    let href = format!(
                        "{}/calendar?month={}&amp;year={}",
                        call.origin,
                        zone.utc_to_local(*start_at).month(),
                        zone.utc_to_local(*start_at).year()
                    );
                    let dt_str = event_string(*start_at);
                    out.push_str(&format!(
                        "    <li style=\"{hidden_style}\" class=\"event\">\n  <a\n    data-track-category=\"dashboard\"\n    data-track-label=\"recent event\"\n    href=\"{href}\"\n  >\n    <i class=\"icon-calendar-day\" aria-label=\"Event\"></i>\n    <div class=\"event-details\">\n      <b class=\"event-details__title\">{}</b>\n        <p>{}</p>\n      <p>\n          {}\n      </p>\n    </div>\n  </a>\n</li>\n",
                        erb_escape(title),
                        ctx_arg(show_context || assignments.is_some(), ctx_name),
                        erb_escape(&dt_str),
                    ));
                }
                UpcomingItem::Asg { id, title, course_id, ctx_name, points_possible, submission_types, due_label, grade, .. } => {
                    let href = format!("/courses/{course_id}/assignments/{id}");
                    let (icon_aria, icon_class) = match submission_types.as_deref() {
                        Some("online_quiz") => ("Quiz", "icon-quiz"),
                        Some("discussion_topic") => ("Discussion", "icon-discussion"),
                        Some("peer_review") => ("Peer Review", "icon-peer-review"),
                        _ => ("Assignment", "icon-assignment"),
                    };
                    let pts_html = if let Some(g) = grade {
                        format!("{}\n            &bullet;\n          ", erb_escape(g))
                    } else if let Some(pp) = points_possible {
                        let pts_txt = if (*pp - 1.0).abs() < 1e-9 {
                            "1 point".to_string()
                        } else {
                            format!("{} points", fmt_score_num(*pp))
                        };
                        format!("{pts_txt}\n            &bullet;\n          ")
                    } else {
                        String::new()
                    };
                    out.push_str(&format!(
                        "    <li style=\"{hidden_style}\" class=\"event\">\n  <a\n    data-track-category=\"dashboard\"\n    data-track-label=\"recent event\"\n    href=\"{href}\"\n  >\n    <i class=\"{icon_class}\" aria-label=\"{icon_aria}\"></i>\n    <div class=\"event-details\">\n      <b class=\"event-details__title\">{}</b>\n        <p>{}</p>\n      <p>\n          {pts_html}{}\n      </p>\n    </div>\n  </a>\n</li>\n",
                        erb_escape(title),
                        ctx_arg(show_context || assignments.is_some(), ctx_name),
                        erb_escape(due_label),
                    ));
                }
            }
        }
        if up_items.len() > display_count {
            let more = up_items.len() - display_count;
            let more_txt = if up_items.len() >= 20 {
                format!("at least {more} more in the next week")
            } else {
                format!("{more} more in the next week")
            };
            out.push_str(&format!(
                "    <li>\n      <a href=\"#\" class=\"more_link\">\n        {more_txt}\n        &hellip;</a>\n    </li>\n"
            ));
        }
    }
    out.push_str("  </ul>\n</div>\n");
    Ok(TodoComingUp { todo: drop_context_lines(todo), coming_up: drop_context_lines(out) })
}
/// courses/_recent_feedback, shared by dashboard and course home.
pub(crate) async fn feedback_item(
    pool: &canvas_db::PgPool,
    r: &db::RecentFeedbackRow,
    target_user: i64,
    now: chrono::NaiveDateTime,
    a2_flag: bool,
    rqd: bool,
    viewer_is_student: bool,
    short_ctx: Option<&str>,
    hidden_attr: &str,
    locale: &str,
) -> Result<String, Fallback> {
    let mut out = String::new();
    let is_sub = r.assignment_type.as_deref() == Some("SubAssignment");
    let link_aid = if is_sub {
        r.parent_assignment_id.unwrap_or(r.assignment_id)
    } else {
        r.assignment_id
    };
    // `context_assignment_url` for `a2_enabled?`, else the submission
    let url = if a2_flag && !r.a2_excluded {
        format!("/courses/{}/assignments/{}", r.course_id, link_aid)
    } else {
        format!("/courses/{}/assignments/{}/submissions/{}", r.course_id, link_aid, target_user)
    };
    let base_title = r.assignment_title.as_deref().unwrap_or("");
    let title = if is_sub {
        match r.sub_assignment_tag.as_deref() {
            Some("reply_to_topic") => format!("{base_title} Reply to Topic"),
            Some("reply_to_entry") => {
                format!("{base_title} Required Replies ({})", r.required_replies.unwrap_or(1))
            }
            _ => String::new(),
        }
    } else {
        base_title.to_string()
    };
    let icon_class = if viewer_is_student && r.workflow_state != "unsubmitted" {
        "icon-check"
    } else {
        match r.submission_types.as_deref() {
            Some("online_quiz") => "icon-quiz",
            Some("discussion_topic") => "icon-discussion",
            Some("peer_review") => "icon-peer-review",
            _ => "icon-assignment",
        }
    };
    let grade_str = if locale == "en" {
        format_readable_grade(r.grade.as_deref(), &r.workflow_state, r.grading_type.as_deref(), r.points_possible)
    } else {
        r.grade.as_deref().filter(|_| r.workflow_state == "graded").map(|g| {
            use crate::routes::assignments::pages::format_i18n_grade_in;
            let grade = format_i18n_grade_in(locale, g, r.grading_type.as_deref());
            if r.grading_type.as_deref() == Some("points") && let Some(pp) = r.points_possible {
                let points = format_i18n_grade_in(locale, &fmt_score_num(pp), Some("points"));
                crate::i18n::t_inferred(locale, "%{score} out of %{points_possible}", &[("score", &grade), ("points_possible", &points)])
            } else {
                grade
            }
        })
    };
    out.push_str(&format!(
        "    <li style=\"{hidden_attr}\" class=\"event\">\n  <a\n    data-track-category=\"dashboard\"\n    data-track-label=\"recent feedback\"\n    class=\"recent_feedback_icon\" href=\"{url}\"\n  >\n    <i class=\"{icon_class}\"></i>\n    <div class=\"event-details\">\n"
    ));
    // `comment.media_comment?`: a Kaltura thumbnail, through a
    // `CanvasKaltura::ClientV3.new` that raises on a nil config
    if let (Some(_), Some(media_id), Some(_)) =
        (&r.last_comment_text, &r.last_comment_media_id, &r.last_comment_media_type)
    {
        let config = crate::routes::files::kaltura_config(pool).await?.ok_or_else(|| {
            Fallback::raised(
                "ActionView::Template::Error",
                "undefined method '[]' for nil caused by undefined method '[]' for nil".into(),
            )
        })?;
        let src = config.thumbnail_url(media_id, 50, 35, "F3F4F5", 2)?;
        out.push_str(&format!(
            "        <img src=\"{}\" style=\"max-width: 50px; max-height: 35px; float: {}; padding-{}: 3px;\" alt=\"\"/>\n",
            erb_escape(&src), crate::i18n::direction(locale, "right"), crate::i18n::direction(locale, "left")
        ));
    }
    out.push_str(&format!(
        "      <b class=\"event-details__title recent_feedback_title\">\n        {}\n      </b>\n",
        erb_escape(&title),
    ));
    if let Some(short_ctx) = short_ctx {
        out.push_str(&format!("        <p class=\"event-details__context\">\n          {}\n        </p>\n", erb_escape(short_ctx)));
    }
    if let Some(g) = grade_str {
        let preserve_grade = matches!(r.grading_type.as_deref(), Some("letter_grade" | "pass_fail"));
        let shown = if rqd && !preserve_grade {
            let (Some(g_asg), Some(g_course)) = (
                canvas_db::submissions_grading::load_grading_assignment(pool, r.assignment_id).await?,
                canvas_db::submissions_grading::load_grading_course(pool, r.course_id).await?,
            ) else {
                return Err(Fallback::NOT_FOUND);
            };
            let gs = canvas_db::submissions_grading::resolve_grading_standard_or_default(pool, &g_asg, &g_course, now).await?;
            crate::routes::assignments::pages::forced_letter_grade(r.score, Some(&g), r.points_possible, &gs)?
        } else {
            g
        };
        out.push_str(&format!("          <p><strong>{}</strong></p>\n", erb_escape(&shown)));
    }
    // `HtmlTextHelper.strip_and_truncate(comment.comment, max_length: 120)`
    if let Some(ref cmt) = r.last_comment_text {
        let text = crate::routes::inbox::serialize::truncate_text(
            &crate::routes::discussions::llm_summary::strip_tags(cmt),
            120,
        );
        out.push_str(&format!("        <p>\"{}\"</p>\n", erb_escape(&text)));
    }
    out.push_str("    </div>\n    <div class=\"clear\"></div>\n  </a>\n  <div class=\"clear\"></div>\n</li>\n");
    Ok(out)
}
