//! HTML pages for `calendar`:
//! - `GET /calendar`, `GET /calendar2` (`CalendarsController#show`)
//! - `GET /appointment_groups/{id}/edit` (`AppointmentGroupsController#edit`)
//! - `CalendarEventsController` HTML actions (`new`, `edit`, `show`) -> named fallbacks.

use std::collections::{BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::HeaderMap;
use axum::response::Response;
use canvas_core::yaml::Value as YVal;
use canvas_db::calendar_rows::{self as cdb, CourseCalRow};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml as RYaml;

use super::{
    ag_rights, course_concluded, course_friendly_name, course_settings, icu_ranks,
    get_enabled_account_calendar_ids, get_selected_calendar_contexts, get_user_course_nicknames,
    get_user_pref, parse_id, set_user_pref,
};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::routes::auth::login_redirect;

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// `CalendarsController#show`'s `@context`: the user, or a course or group
/// from the route (`/courses/:course_id/calendar`, `/groups/:group_id/calendar`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum CalCtx {
    User,
    Course(i64),
    Group(i64),
}

/// The course or group page shell a context calendar renders in.
enum CtxShell {
    Course(Box<page::CourseShell>),
    Group(Box<page::GroupShell>),
}

/// `GET /calendar` & `GET /calendar2` (`CalendarsController#show`).
pub async fn calendars_show(State(app): State<AppState>, req: Request) -> Response {
    login_redirect::serve_user(app, req, |req| calendars_show_page(req, None)).await
}

/// `GET /courses/:course_id/calendar` and `GET /groups/:group_id/calendar`.
pub async fn context_calendars_show(
    State(app): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    login_redirect::serve_user(app, req, move |req| calendars_show_page(req, Some((path, headers)))).await
}

async fn calendars_show_page(
    mut req: Req,
    path: Option<(HashMap<String, String>, HeaderMap)>,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let cal_ctx = match path.as_ref() {
        None => CalCtx::User,
        Some((p, headers)) => match (p.get("course_id"), p.get("group_id")) {
            (Some(raw), _) => {
                match crate::routes::courses::page_course_id(&req, raw, headers, None).await? {
                    Ok(id) => CalCtx::Course(id),
                    Err(not_found) => return Ok(not_found),
                }
            }
            // `get_context`: `api_find(Group.active, params[:group_id])`
            (None, Some(raw)) => CalCtx::Group(crate::api::find::group_id(&req.ctx, raw).await?.unwrap_or(crate::api::find::NO_ROW)),
            (None, None) => unreachable!("context calendar routes capture a context id"),
        },
    };

    let flag_env = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    // before_action :check_limited_access_for_students
    if super::user_in_limited_access_account(&req.ctx, me).await? {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            no_context: true,
            page_no_cache: true,
            ..Default::default()
        }));
    }

    // `ActiveRecord::Base.parse_asset_string_list(params[:only_contexts])`
    let only_contexts: Option<(Vec<i64>, Vec<i64>)> = req
        .params
        .get("only_contexts")
        .filter(|s| !s.trim().is_empty())
        .map(|raw| {
            let mut cids = Vec::new();
            let mut gids = Vec::new();
            for part in raw.split(',') {
                let p = part.trim();
                if let Some(rest) = p.strip_prefix("course_") {
                    if let Ok(id) = rest.parse::<i64>() {
                        cids.push(id);
                    }
                } else if let Some(rest) = p.strip_prefix("group_") {
                    if let Ok(id) = rest.parse::<i64>() {
                        gids.push(id);
                    }
                }
            }
            (cids, gids)
        });

    // `add_conference_types_to_js_env`: the plugin types (BigBlueButton, Wimba)
    let conference_plugins = crate::routes::groups_collab::collab_conf_html::plugin_conference_types_json(
        &canvas_db::groups_collab_store::enabled_conference_plugins(pool, &req.ctx.app.encryption_keys).await?,
    );

    let Some(user_row) = cdb::users_by_ids(pool, &[me]).await?.pop() else {
        return Err(Fallback::NOT_FOUND);
    };
    // `Shell::load` gives every user a uuid (it answers for one without)
    let uuid = shell.user.uuid.as_deref().unwrap_or_default();
    let base_url = req.base_url();
    // `get_context`: the course or group page shell
    let ctx_shell = match cal_ctx {
        CalCtx::User => None,
        CalCtx::Course(id) => Some(CtxShell::Course(Box::new(page::CourseShell::load(&req, &shell, id, &[]).await?))),
        CalCtx::Group(id) => Some(CtxShell::Group(Box::new(page::GroupShell::load(&req, &shell, id, &[]).await?))),
    };
    let feed_code = match cal_ctx {
        CalCtx::User => format!("user_{uuid}"),
        CalCtx::Course(id) => cdb::context_feed_code(pool, "Course", id, me).await?.ok_or(Fallback::NOT_FOUND)?,
        CalCtx::Group(id) => cdb::context_feed_code(pool, "Group", id, me).await?.ok_or(Fallback::NOT_FOUND)?,
    };
    let feed_url = format!("{base_url}/feeds/calendars/{feed_code}");

    // Account calendars
    let all_acct_cals = cdb::user_all_account_calendars(pool, me).await?;
    let show_account_calendars = !all_acct_cals.is_empty();

    // Parse include_contexts (strip course_section_*)
    let include_contexts_list: Option<Vec<String>> = req.params.get("include_contexts").and_then(|s| {
        let filtered: Vec<String> = s
            .split(',')
            .filter(|c| !c.starts_with("course_section_"))
            .map(str::to_string)
            .collect();
        if filtered.is_empty() || filtered.iter().all(|c| c.is_empty()) {
            None
        } else {
            Some(filtered)
        }
    });

    // Pertinent courses (favorites first, ICU/ASCII sorted by name)
    // `@contexts = [@context]`; only a user context adds its courses, groups and
    // account calendars
    let raw_courses = match cal_ctx {
        CalCtx::User => match &only_contexts {
            Some((cids, _)) if cids.is_empty() => Vec::new(),
            Some((cids, _)) => cdb::user_pertinent_courses(pool, me, Some(cids.as_slice()), None).await?,
            None => cdb::user_pertinent_courses(pool, me, None, None).await?,
        },
        CalCtx::Course(id) => cdb::courses_by_ids(pool, &[id]).await?,
        CalCtx::Group(_) => Vec::new(),
    };
    let fav_ids: HashSet<i64> = cdb::user_favorite_course_ids(pool, me)
        .await?
        .into_iter()
        .collect();
    let course_names: Vec<String> = raw_courses
        .iter()
        .map(|c| c.name.as_deref().unwrap_or("").to_string())
        .collect();
    let course_ranks = icu_ranks(pool, &course_names).await?;
    let mut keyed_courses: Vec<(u8, usize, CourseCalRow)> = course_ranks
        .into_iter()
        .zip(raw_courses)
        .map(|(r, c)| {
            let fav = if fav_ids.contains(&c.id) { 0 } else { 1 };
            (fav, r, c)
        })
        .collect();
    keyed_courses.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut courses: Vec<CourseCalRow> = keyed_courses.into_iter().map(|(_, _, c)| c).collect();

    // Pertinent groups: `current_groups` through `filter_visible_groups_for_user`
    let mut groups = match cal_ctx {
        CalCtx::User => match &only_contexts {
            Some((_, gids)) if gids.is_empty() => Vec::new(),
            Some((_, gids)) => cdb::user_current_groups(pool, me, Some(gids.as_slice()), None).await?,
            None => cdb::user_current_groups(pool, me, None, None).await?,
        },
        CalCtx::Course(_) => Vec::new(),
        CalCtx::Group(id) => cdb::groups_by_ids(pool, &[id]).await?,
    };
    if cal_ctx == CalCtx::User && !groups.is_empty() {
        let currentish = cdb::user_currentish_enrollments(pool, me).await?;
        groups.retain(|g| {
            g.context_type != "Course"
                || currentish.iter().any(|e| {
                    e.course_id == g.context_id
                        && !matches!(e.workflow_state.as_str(), "inactive" | "completed")
                        && (e.course_workflow_state == "available"
                            || matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"))
                })
        });
    }

    // Enabled account calendars (`User#enabled_account_calendars`: enabled pref OR auto-subscribe)
    let enabled_accts = if show_account_calendars && cal_ctx == CalCtx::User {
        let enabled_ids: HashSet<i64> = get_enabled_account_calendar_ids(pool, &user_row)
            .await?
            .into_iter()
            .collect();
        all_acct_cals
            .iter()
            .filter(|a| {
                enabled_ids.contains(&a.id) || a.account_calendar_subscription_type == "auto"
            })
            .cloned()
            .collect::<Vec<_>>()
    } else {
        vec![]
    };

    // Contexts already loaded by membership or subscription stay first.
    let mut loaded_assets: HashSet<String> = HashSet::new();
    if cal_ctx == CalCtx::User {
        loaded_assets.insert(format!("user_{me}"));
    }
    for c in &courses {
        loaded_assets.insert(format!("course_{}", c.id));
    }
    for g in &groups {
        loaded_assets.insert(format!("group_{}", g.id));
    }
    for a in &enabled_accts {
        loaded_assets.insert(format!("account_{}", a.id));
    }
    // Context.find_by_asset_string accepts courses (including syllabus links),
    // groups, users and accounts. The controller already removed sections.
    use super::ContextRef as Extra;
    let pertinent_courses = courses.len();
    let pertinent_groups = groups.len();
    let mut extras = Vec::new();
    let mut extra_course_ids = Vec::new();
    let mut extra_group_ids = Vec::new();
    let mut extra_user_ids = Vec::new();
    let mut extra_account_ids = Vec::new();
    for code in include_contexts_list.iter().flatten() {
        let code = code.replacen("course_syllabus_", "course_", 1);
        let Some(ctx) = Extra::parse(&code)? else { continue };
        if !loaded_assets.insert(ctx.asset_string()) {
            continue;
        }
        match ctx {
            Extra::Course(id) => extra_course_ids.push(id),
            Extra::Group(id) => extra_group_ids.push(id),
            Extra::User(id) => extra_user_ids.push(id),
            Extra::Account(id) => extra_account_ids.push(id),
            _ => continue,
        }
        extras.push(ctx);
    }
    courses.extend(cdb::courses_by_ids(pool, &extra_course_ids).await?);
    groups.extend(cdb::groups_by_ids(pool, &extra_group_ids).await?);
    let extra_accounts = cdb::account_cals_by_ids(pool, &extra_account_ids).await?;
    let extra_users = cdb::users_by_ids(pool, &extra_user_ids).await?;

    // Preferences
    let account_calendar_events_seen: Value =
        match get_user_pref(pool, &user_row, "account_calendar_events_seen").await? {
            None | Some(YVal::Nil) => Value::Null,
            Some(v) => crate::api::raised::yaml_as_json(&v)?,
        };
    let viewed_auto_sub: Vec<i64> =
        match get_user_pref(pool, &user_row, "viewed_auto_subscribed_account_calendars").await? {
            Some(YVal::Array(arr)) => arr
                .into_iter()
                .filter_map(|v| match v {
                    YVal::Int(n) => Some(n),
                    YVal::Str(s) => s.parse().ok(),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        };
    let viewed_auto_set: HashSet<i64> = viewed_auto_sub.iter().copied().collect();

    let selected_contexts: Value = if let Some(inc) = include_contexts_list {
        json!(inc)
    } else {
        let mut unseen_auto: Vec<String> = Vec::new();
        for a in &all_acct_cals {
            if a.account_calendar_subscription_type == "auto" {
                let gid = canvas_db::shards::global_id(shell.shard, a.id);
                if !viewed_auto_set.contains(&gid) && !viewed_auto_set.contains(&a.id) {
                    unseen_auto.push(format!("account_{}", a.id));
                }
            }
        }
        match get_selected_calendar_contexts(pool, &user_row).await? {
            None => Value::Null,
            Some(mut current) => {
                if !unseen_auto.is_empty() {
                    let mut seen: HashSet<String> = current.iter().cloned().collect();
                    for u in unseen_auto {
                        if seen.insert(u.clone()) {
                            current.push(u);
                        }
                    }
                    let yval = YVal::Array(current.iter().cloned().map(YVal::Str).collect());
                    set_user_pref(pool, &user_row, "selected_calendar_contexts", yval, now).await?;
                }
                json!(current)
            }
        }
    };

    // Optional event_id param
    let (mut active_event_id, mut view_start): (Value, Value) = (Value::Null, Value::Null);
    if let Some(raw_eid) = req.params.get("event_id") {
        // `params[:event_id] =~ Api::ID_REGEX && CalendarEvent.where(id:).first`
        let id_regex = (1..=19).contains(&raw_eid.len()) && raw_eid.bytes().all(|b| b.is_ascii_digit());
        if let Some(eid) = id_regex.then(|| super::where_id(raw_eid)) {
            if let Some(ev) = cdb::calendar_event_by_id(pool, eid).await? {
                if let Some(sa) = ev.start_at {
                    let tz = super::tz::CalTz::resolve(Some(&shell.time_zone))?;
                    active_event_id = json!(ev.id);
                    view_start = json!(sa.with_clock(tz.utc_to_local(sa.representative)).civil_date().to_string());
                }
            }
        }
    }

    // Batch-load course data
    let course_ids: Vec<i64> = courses.iter().map(|c| c.id).collect();
    let term_ids: Vec<i64> = courses
        .iter()
        .map(|c| c.enrollment_term_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let terms: HashMap<i64, _> = cdb::terms_by_ids(pool, &term_ids)
        .await?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let all_secs = cdb::active_sections_in_association_order(pool, &course_ids).await?;
    let all_sec_ids: Vec<i64> = all_secs.iter().map(|s| s.id).collect();
    let mut secs_by_course: HashMap<i64, Vec<_>> = HashMap::new();
    for s in all_secs {
        secs_by_course.entry(s.course_id).or_default().push(s);
    }
    let mut gcs_by_course: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    for (cid, id, name) in cdb::active_group_categories_for_courses(pool, &course_ids).await? {
        gcs_by_course.entry(cid).or_default().push((id, name));
    }
    let first_enr_type: HashMap<i64, String> =
        cdb::user_first_enrollment_type_by_course(pool, me, &course_ids)
            .await?
            .into_iter()
            .collect();
    let nicknames = get_user_course_nicknames(pool, &user_row).await?;
    let has_student_enrollment = cdb::user_has_student_enrollment(pool, me).await?;

    // Load policy facts for all contexts
    let mut acct_ids: Vec<AccountId> = vec![AccountId(shell.site_admin), AccountId(shell.root.id)];
    for c in &courses {
        acct_ids.push(AccountId(c.account_id));
    }
    for a in enabled_accts.iter().chain(&extra_accounts) {
        acct_ids.push(AccountId(a.id));
    }
    let scope = GroupScope {
        users: std::iter::once(UserId(me)).chain(extra_users.iter().map(|u| UserId(u.id))).collect(),
        accounts: acct_ids,
        courses: course_ids.iter().copied().map(CourseId).collect(),
        course_sections: all_sec_ids,
        groups: groups.iter().map(|g| g.id).collect(),
        ..GroupScope::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);

    // `@contexts << context if context.grants_right?(@current_user, session, :read)`:
    // an `include_contexts` course the user can't read isn't one of `@contexts`
    let unreadable: HashSet<i64> = if extra_course_ids.is_empty() {
        HashSet::new()
    } else {
        flags
            .settle(&flag_env, |features| {
                let p = Policy::new(&facts, features, now);
                extra_course_ids
                    .iter()
                    .copied()
                    .filter(|id| !p.facts.courses.get(&CourseId(*id)).is_some_and(|pc| p.grants(pc, Some(UserId(me)), "read")))
                    .collect()
            })
            .await?
    };

    // Match Rails `get_all_pertinent_contexts` -> `Course.require_assignment_groups(@contexts)`:
    // ensure every pertinent course has at least one assignment group (creating default
    // "Assignments" if none exist yet), so the calendar assignment form has a group ID.
    let context_course_ids: Vec<i64> = course_ids.iter().copied().filter(|id| !unreadable.contains(id)).collect();
    let pertinent: Vec<(i64, i64)> = courses
        .iter()
        .filter(|c| context_course_ids.contains(&c.id))
        .map(|c| (c.id, c.root_account_id))
        .collect();
    super::require_assignment_groups(pool, &pertinent, shell.locale.as_str(), now).await?;
    let mut ags_by_course: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    for (cid, id, name) in cdb::active_assignment_groups_for_courses(pool, &course_ids).await? {
        ags_by_course.entry(cid).or_default().push((id, name));
    }

    // Feature flags checked by CalendarsController#show
    let sa_target = Target::account(&flag_env, shell.site_admin).await?;
    let observer_ag_flag = flag_env
        .feature_enabled(&sa_target, "observer_appointment_groups")
        .await?;

    let mut acct_cp_cache: HashMap<i64, bool> = HashMap::new();
    let mut acct_sis_int_cache: HashMap<i64, bool> = HashMap::new();
    let mut course_post_grades: HashMap<i64, bool> = HashMap::new();
    // `any_course_with_checkpoints_enabled?(@contexts)`
    for c in courses.iter().filter(|c| !unreadable.contains(&c.id)) {
        if !acct_cp_cache.contains_key(&c.account_id) {
            let t = Target::account(&flag_env, c.account_id).await?;
            acct_cp_cache.insert(
                c.account_id,
                flag_env.feature_enabled(&t, "discussion_checkpoints").await?,
            );
            acct_sis_int_cache.insert(
                c.account_id,
                flag_env.feature_enabled(&t, "new_sis_integrations").await?,
            );
        }
        course_post_grades.insert(
            c.id,
            crate::page::context::sis_grade_export_enabled(&req, &shell, Some(c.id), c.account_id).await?,
        );
    }
    let show_checkpoints = acct_cp_cache.values().any(|&v| v);

    let max_group_conv_size: i64 = canvas_db::settings::get(pool, "max_group_conversation_size")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100);
    let visible_contexts_limit: Value = match shell.root_settings.get("calendar_contexts_limit") {
        Some(RYaml::Integer(n)) => json!(n),
        Some(RYaml::String(s)) if !s.is_empty() => json!(s),
        _ => json!(10),
    };
    let show_scheduler = shell.root_settings.truthy("show_scheduler");

    // Evaluate all contexts JSON + @manage_contexts + @hash
    let (contexts_json, manage_contexts, last_course_sis_hash, conference_contexts): (
        Vec<Value>,
        Vec<String>,
        Option<Map<String, Value>>,
        Vec<String>,
    ) = flags
        .settle(&flag_env, |features| {
            let p = Policy::new(&facts, features, now);
            let u = Some(UserId(me));
            let mut ctxs_out: Vec<Value> = Vec::with_capacity(1 + courses.len() + enabled_accts.len());
            let mut manage_out: Vec<String> = Vec::new();
            let mut sis_hash: Option<Map<String, Value>> = None;
            // `calendar_contexts` granting `:create_conferences` (a user never does)
            let mut conf_out: Vec<String> = Vec::new();

            enum Entry<'e> {
                User(&'e cdb::UserCalRow),
                Course(&'e CourseCalRow),
                Group(&'e cdb::GroupCalRow),
                Account(&'e cdb::AccountCalRow),
            }
            // Memberships and subscriptions precede readable extras in URL order.
            let entries = (cal_ctx == CalCtx::User).then_some(Entry::User(&user_row)).into_iter()
                .chain(courses[..pertinent_courses].iter().map(Entry::Course))
                .chain(groups[..pertinent_groups].iter().map(Entry::Group))
                .chain(enabled_accts.iter().map(Entry::Account))
                .chain(extras.iter().filter_map(|&ctx| match ctx {
                    Extra::Course(id) if !unreadable.contains(&id) =>
                        courses[pertinent_courses..].iter().find(|c| c.id == id).map(Entry::Course),
                    Extra::Group(id) if p.facts.group_facts.groups.get(&id).is_some_and(|g| p.grants(g, u, "read")) =>
                        groups[pertinent_groups..].iter().find(|g| g.id == id).map(Entry::Group),
                    Extra::Account(id) if p.facts.accounts.get(&AccountId(id)).is_some_and(|a| p.grants(a, u, "read")) =>
                        extra_accounts.iter().find(|a| a.id == id).map(Entry::Account),
                    Extra::User(id) if p.facts.users.get(&UserId(id)).is_some_and(|user| p.grants(user, u, "read")) =>
                        extra_users.iter().find(|user| user.id == id).map(Entry::User),
                    _ => None,
                }));
            for entry in entries {
              match entry {
              Entry::User(user_row) => {
                let uid = user_row.id;
                let pu = &p.facts.users[&UserId(uid)];
                let u_asset = format!("user_{uid}");
                if p.grants(pu, u, "manage_calendar") {
                    manage_out.push(u_asset.clone());
                }
                let u_info = json!({
                    "name": user_row.name,
                    "asset_string": u_asset,
                    "id": uid,
                    "type": "user",
                    "url": if uid == me { format!("{}/about/{uid}", shell.base_url) } else { format!("/users/{uid}") },
                    "create_calendar_event_url": format!("/users/{uid}/calendar_events"),
                    "create_assignment_url": "",
                    "create_appointment_group_url": "",
                    "new_calendar_event_url": format!("/users/{uid}/calendar_events/new"),
                    "new_assignment_url": "",
                    "calendar_event_url": format!("/users/{uid}/calendar_events/%7B%7B%20id%20%7D%7D"),
                    "assignment_url": "",
                    "assignment_override_url": "",
                    "appointment_group_url": "",
                    "can_create_calendar_events": p.grants(pu, u, "manage_calendar"),
                    "can_create_assignments": false,
                    "assignment_groups": [],
                    "can_create_appointment_groups": false,
                    "user_is_student": false,
                    "can_update_todo_date": p.grants(pu, u, "manage_course_content_edit"),
                    "can_update_discussion_topic": false,
                    "can_update_wiki_page": false,
                    "concluded": false,
                    "k5_course": false,
                    "k5_account": false,
                    "course_pacing_enabled": false,
                    "user_is_observer": false,
                    "default_due_time": false,
                    "can_view_context": p.grants(pu, u, "read"),
                    "allow_observers_in_appointment_groups": false,
                    "default_allow_observer_signup": false,
                });
                ctxs_out.push(u_info);
              }
              Entry::Course(c) => {
                let pc = &p.facts.courses[&CourseId(c.id)];
                let c_asset = format!("course_{}", c.id);
                let can_manage_cal = p.grants(pc, u, "manage_calendar");
                if can_manage_cal {
                    manage_out.push(c_asset.clone());
                }

                // ag_permission
                let mut ag_all_sections = false;
                let mut ag_sec_ids: HashSet<i64> = HashSet::new();
                let ag_perm_val: Value = if can_manage_cal && !c.horizon_course.unwrap_or(false) {
                    let fake_ag = cdb::AppointmentGroupRow {
                        id: 0,
                        title: None,
                        description: None,
                        location_name: None,
                        location_address: None,
                        participants_per_appointment: None,
                        min_appointments_per_participant: None,
                        max_appointments_per_participant: None,
                        participant_visibility: None,
                        workflow_state: "active".into(),
                        context_code: None,
                        sub_context_code: None,
                        start_at: None,
                        end_at: None,
                        created_at: now,
                        updated_at: now,
                        allow_observer_signup: false,
                    };
                    let fake_ctx = vec![cdb::AppointmentGroupContextRow {
                        id: 0,
                        appointment_group_id: Some(0),
                        context_id: Some(c.id),
                        context_type: Some("Course".into()),
                        context_code: Some(c_asset.clone()),
                    }];
                    if ag_rights(&p, &fake_ag, &fake_ctx, &[], u, false).create {
                        ag_all_sections = true;
                        json!({ "all_sections": true })
                    } else {
                        // Section-level fallback: check user's visible sections with manage_calendar
                        let mut sec_ids: Vec<i64> = Vec::new();
                        if let Some(enrs) = p.facts.group_facts.course_enrollments.get(&CourseId(c.id)) {
                            let mut seen_s = HashSet::new();
                            for eid in enrs {
                                let e = &p.facts.group_facts.enrollments[eid];
                                if e.user == UserId(me)
                                    && !matches!(
                                        e.workflow_state.as_str(),
                                        "deleted" | "rejected" | "inactive"
                                    )
                                    && (!e.is_temporary || e.active_by_date())
                                    && seen_s.insert(e.course_section)
                                {
                                    if let Some(sec) =
                                        p.facts.group_facts.course_sections.get(&e.course_section)
                                    {
                                        if p.grants(sec, u, "manage_calendar") {
                                            sec_ids.push(e.course_section);
                                            ag_sec_ids.insert(e.course_section);
                                        }
                                    }
                                }
                            }
                        }
                        if sec_ids.is_empty() {
                            Value::Bool(false)
                        } else {
                            json!({ "all_sections": false, "section_ids": sec_ids })
                        }
                    }
                } else {
                    Value::Bool(false)
                };

                let c_settings = course_settings(c);
                let elem_enabled = p
                    .inherited_setting(AccountId(c.account_id), "enable_as_k5_account", false)
                    .0;
                let display_name = elem_enabled
                    .then(|| c_settings.str("alt_name").filter(|s| !s.is_empty()).map(str::to_string))
                    .flatten()
                    .or_else(|| course_friendly_name(c))
                    .or_else(|| nicknames.get(&c.id).cloned())
                    .or_else(|| c.name.clone());
                let allow_obs = observer_ag_flag
                    && p.inherited_setting(
                        AccountId(c.account_id),
                        "allow_observers_in_appointment_groups",
                        false,
                    )
                    .0;
                let default_obs_signup = p
                    .inherited_setting(
                        AccountId(c.account_id),
                        "default_allow_observer_signup",
                        false,
                    )
                    .0;
                let default_due_time = resolve_default_due_time(&p, c.account_id, &c_settings);
                let user_is_obs: Value = match first_enr_type.get(&c.id) {
                    Some(t) => Value::Bool(t == "ObserverEnrollment"),
                    None => Value::Null,
                };
                let term = terms.get(&c.enrollment_term_id);
                let conclude_at = if c.restrict_enrollments_to_course_dates.unwrap_or(false) {
                    c.conclude_at
                } else {
                    term.and_then(|t| t.end_at)
                };
                let ag_groups: Vec<Value> = ags_by_course
                    .get(&c.id)
                    .map(|v| v.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect())
                    .unwrap_or_default();

                if p.grants(pc, u, "create_conferences") {
                    conf_out.push(c_asset.clone());
                }
                let mut info = Map::new();
                info.insert("name".into(), json!(display_name));
                info.insert("asset_string".into(), json!(c_asset));
                info.insert("id".into(), json!(c.id));
                info.insert("type".into(), json!("course"));
                info.insert("url".into(), json!(format!("/courses/{}", c.id)));
                info.insert(
                    "create_calendar_event_url".into(),
                    json!(format!("/courses/{}/calendar_events", c.id)),
                );
                info.insert(
                    "create_assignment_url".into(),
                    json!(format!("/api/v1/courses/{}/assignments", c.id)),
                );
                info.insert(
                    "create_appointment_group_url".into(),
                    json!(format!("{base_url}/api/v1/appointment_groups")),
                );
                info.insert(
                    "new_calendar_event_url".into(),
                    json!(format!("/courses/{}/calendar_events/new", c.id)),
                );
                info.insert(
                    "new_assignment_url".into(),
                    json!(format!("/courses/{}/assignments/new", c.id)),
                );
                info.insert(
                    "calendar_event_url".into(),
                    json!(format!("/courses/{}/calendar_events/%7B%7B%20id%20%7D%7D", c.id)),
                );
                info.insert(
                    "assignment_url".into(),
                    json!(format!("/api/v1/courses/{}/assignments/%7B%7B%20id%20%7D%7D", c.id)),
                );
                info.insert(
                    "assignment_override_url".into(),
                    json!(format!(
                        "{base_url}/api/v1/courses/{}/assignments/%7B%7B%20assignment_id%20%7D%7D/overrides/%7B%7B%20id%20%7D%7D",
                        c.id
                    )),
                );
                info.insert(
                    "appointment_group_url".into(),
                    json!(format!("{base_url}/api/v1/appointment_groups?id=%7B%7B+id+%7D%7D")),
                );
                info.insert("can_create_calendar_events".into(), json!(can_manage_cal));
                info.insert(
                    "can_create_assignments".into(),
                    json!(p.grants(pc, u, "manage_assignments_add")),
                );
                info.insert("assignment_groups".into(), Value::Array(ag_groups));
                info.insert("can_create_appointment_groups".into(), ag_perm_val.clone());
                info.insert(
                    "user_is_student".into(),
                    json!(p.grants(pc, u, "participate_as_student")),
                );
                info.insert(
                    "can_update_todo_date".into(),
                    json!(p.grants(pc, u, "manage_course_content_edit")),
                );
                info.insert(
                    "can_update_discussion_topic".into(),
                    json!(p.grants(pc, u, "moderate_forum")),
                );
                info.insert("can_update_wiki_page".into(), json!(p.grants(pc, u, "update")));
                info.insert("concluded".into(), json!(course_concluded(c, term, now)));
                info.insert("k5_course".into(), json!(elem_enabled));
                info.insert("k5_account".into(), json!(false));
                info.insert(
                    "course_pacing_enabled".into(),
                    json!(c_settings.truthy("enable_course_paces")),
                );
                info.insert("user_is_observer".into(), user_is_obs);
                info.insert("default_due_time".into(), default_due_time);
                info.insert("can_view_context".into(), json!(p.grants(pc, u, "read")));
                info.insert("allow_observers_in_appointment_groups".into(), json!(allow_obs));
                info.insert("default_allow_observer_signup".into(), json!(default_obs_signup));
                info.insert(
                    "course_conclude_at".into(),
                    match conclude_at {
                        Some(dt) => json!(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
                        None => Value::Null,
                    },
                );

                // course_sections
                let has_ag_perm = !matches!(ag_perm_val, Value::Bool(false));
                let c_secs: Vec<Value> = secs_by_course
                    .get(&c.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                    .iter()
                    .map(|s| {
                        let mut sh = Map::new();
                        sh.insert("id".into(), json!(s.id));
                        sh.insert("asset_string".into(), json!(format!("course_section_{}", s.id)));
                        sh.insert("name".into(), json!(s.name));
                        if has_ag_perm {
                            sh.insert(
                                "can_create_ag".into(),
                                json!(ag_all_sections || ag_sec_ids.contains(&s.id)),
                            );
                        }
                        Value::Object(sh)
                    })
                    .collect();
                info.insert("course_sections".into(), Value::Array(c_secs));

                // group_categories when ag_permission[:all_sections]
                if ag_all_sections {
                    let gcs: Vec<Value> = gcs_by_course
                        .get(&c.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                        .iter()
                        .map(|(id, name)| {
                            json!({
                                "id": id,
                                "asset_string": format!("group_category_{id}"),
                                "name": name,
                            })
                        })
                        .collect();
                    info.insert("group_categories".into(), Value::Array(gcs));
                }

                // @hash (overwritten per course, matching CalendarsController#show:129-135)
                let post_to_sis = course_post_grades.get(&c.id).copied().unwrap_or(false);
                let sis_int = acct_sis_int_cache.get(&c.account_id).copied().unwrap_or(false);
                let sis_sync = p
                    .inherited_setting(AccountId(c.account_id), "sis_syncing", false)
                    .0;
                let sis_name_len = p
                    .inherited_setting(AccountId(c.account_id), "sis_assignment_name_length", false)
                    .0;
                let sis_due = p
                    .inherited_setting(
                        AccountId(c.account_id),
                        "sis_require_assignment_due_date",
                        false,
                    )
                    .0;
                let max_name_len = resolve_inherited_i64(
                    &p,
                    AccountId(c.account_id),
                    "sis_assignment_name_length_input",
                );
                let root_sis_name = p
                    .facts
                    .accounts
                    .get(&AccountId(c.root_account_id))
                    .and_then(|a| a.settings.get("sis_name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("SIS")
                    .to_string();

                let mut sh = Map::new();
                sh.insert("POST_TO_SIS".into(), json!(post_to_sis));
                sh.insert("SIS_NAME".into(), json!(root_sis_name));
                sh.insert(
                    "MAX_NAME_LENGTH_REQUIRED_FOR_ACCOUNT".into(),
                    json!(sis_sync && sis_name_len && sis_int),
                );
                sh.insert("MAX_NAME_LENGTH".into(), json!(max_name_len));
                sh.insert(
                    "DUE_DATE_REQUIRED_FOR_ACCOUNT".into(),
                    json!(sis_sync && sis_due && sis_int),
                );
                sis_hash = Some(sh);

                ctxs_out.push(Value::Object(info));
              }

              // `Group` has calendar events but no assignments or appointment groups
              Entry::Group(g) => {
                let Some(pg) = p.facts.group_facts.groups.get(&g.id) else {
                    continue;
                };
                let g_asset = format!("group_{}", g.id);
                if p.grants(pg, u, "create_conferences") {
                    conf_out.push(g_asset.clone());
                }
                let can_manage_cal = p.grants(pg, u, "manage_calendar");
                if can_manage_cal {
                    manage_out.push(g_asset.clone());
                }
                ctxs_out.push(json!({
                    "name": g.name,
                    "asset_string": g_asset,
                    "id": g.id,
                    "type": "group",
                    "url": format!("/groups/{}", g.id),
                    "create_calendar_event_url": format!("/groups/{}/calendar_events", g.id),
                    "create_assignment_url": "",
                    "create_appointment_group_url": "",
                    "new_calendar_event_url": format!("/groups/{}/calendar_events/new", g.id),
                    "new_assignment_url": "",
                    "calendar_event_url": format!("/groups/{}/calendar_events/%7B%7B%20id%20%7D%7D", g.id),
                    "assignment_url": "",
                    "assignment_override_url": "",
                    "appointment_group_url": "",
                    "can_create_calendar_events": can_manage_cal,
                    "can_create_assignments": false,
                    "assignment_groups": [],
                    "can_create_appointment_groups": false,
                    "user_is_student": p.grants(pg, u, "participate_as_student"),
                    "can_update_todo_date": p.grants(pg, u, "manage_course_content_edit"),
                    "can_update_discussion_topic": p.grants(pg, u, "moderate_forum"),
                    "can_update_wiki_page": p.grants(pg, u, "update"),
                    "concluded": false,
                    "k5_course": false,
                    "k5_account": false,
                    "course_pacing_enabled": false,
                    "user_is_observer": false,
                    "default_due_time": false,
                    "can_view_context": p.grants(pg, u, "read"),
                    "allow_observers_in_appointment_groups": false,
                    "default_allow_observer_signup": false,
                }));
              }

              Entry::Account(a) => {
                let pa = &p.facts.accounts[&AccountId(a.id)];
                let a_asset = format!("account_{}", a.id);
                if p.grants(pa, u, "create_conferences") {
                    conf_out.push(a_asset.clone());
                }
                let can_manage_cal = p.grants(pa, u, "manage_calendar");
                if can_manage_cal {
                    manage_out.push(a_asset.clone());
                }
                let k5_acct = p
                    .inherited_setting(AccountId(a.id), "enable_as_k5_account", false)
                    .0;
                let gid = canvas_db::shards::global_id(shell.shard, a.id);
                let info = json!({
                    "name": a.name,
                    "asset_string": a_asset,
                    "id": a.id,
                    "type": "account",
                    "url": format!("/accounts/{}", a.id),
                    "create_calendar_event_url": format!("/accounts/{}/calendar_events", a.id),
                    "create_assignment_url": "",
                    "create_appointment_group_url": "",
                    "new_calendar_event_url": format!("/accounts/{}/calendar_events/new", a.id),
                    "new_assignment_url": "",
                    "calendar_event_url": format!("/accounts/{}/calendar_events/%7B%7B%20id%20%7D%7D", a.id),
                    "assignment_url": "",
                    "assignment_override_url": "",
                    "appointment_group_url": "",
                    "can_create_calendar_events": can_manage_cal,
                    "can_create_assignments": false,
                    "assignment_groups": [],
                    "can_create_appointment_groups": false,
                    "user_is_student": false,
                    "can_update_todo_date": p.grants(pa, u, "manage_course_content_edit"),
                    "can_update_discussion_topic": p.grants(pa, u, "moderate_forum"),
                    "can_update_wiki_page": p.grants(pa, u, "update"),
                    "concluded": false,
                    "k5_course": false,
                    "k5_account": k5_acct,
                    "course_pacing_enabled": false,
                    "user_is_observer": false,
                    "default_due_time": false,
                    "can_view_context": p.grants(pa, u, "read"),
                    "allow_observers_in_appointment_groups": false,
                    "default_allow_observer_signup": false,
                    "auto_subscribe": a.account_calendar_subscription_type == "auto",
                    "viewed_auto_subscribed_account_calendars": viewed_auto_set.contains(&gid) || viewed_auto_set.contains(&a.id),
                });
                ctxs_out.push(info);
              }
              }
            }

            // `(@contexts + [@domain_root_account]).uniq`
            let root_asset = format!("account_{}", shell.root.id);
            let root_listed = ctxs_out.iter().any(|c| c["asset_string"] == json!(root_asset));
            if !root_listed && p.grants(&p.facts.accounts[&AccountId(shell.root.id)], u, "create_conferences") {
                conf_out.push(root_asset);
            }

            (ctxs_out, manage_out, sis_hash, conf_out)
        })
        .await?;

    // Persist viewed_auto_subscribed_account_calendars (CalendarsController#show:146)
    let auto_sub_gids: Vec<YVal> = enabled_accts
        .iter()
        .filter(|a| a.account_calendar_subscription_type == "auto")
        .map(|a| YVal::Int(canvas_db::shards::global_id(shell.shard, a.id)))
        .collect();
    set_user_pref(
        pool,
        &user_row,
        "viewed_auto_subscribed_account_calendars",
        YVal::Array(auto_sub_gids),
        now,
    )
    .await?;

    let mut js_env = Map::new();
    if let Some(sh) = last_course_sis_hash {
        for (k, v) in sh {
            js_env.insert(k, v);
        }
    }
    let conference_types = crate::routes::groups_collab::before::conference_types_for_contexts(
        &req.ctx,
        &shell.locale,
        &conference_plugins,
        &conference_contexts,
    )
    .await?;
    js_env.insert("conferences".into(), json!({ "conference_types": conference_types }));
    js_env.insert(
        "CALENDAR".into(),
        json!({
            "CONTEXTS": contexts_json,
            "MANAGE_CONTEXTS": manage_contexts,
            "SELECTED_CONTEXTS": selected_contexts,
            "ACTIVE_EVENT": active_event_id,
            "VIEW_START": view_start,
            "CAL2_ONLY": true,
            "SHOW_SCHEDULER": show_scheduler,
            "MAX_GROUP_CONVERSATION_SIZE": max_group_conv_size,
            "VISIBLE_CONTEXTS_LIMIT": visible_contexts_limit,
            "ACCOUNT_CALENDAR_EVENTS_SEEN": account_calendar_events_seen,
            "SHOW_CHECKPOINTS": show_checkpoints,
        }),
    );
    js_env.insert("STUDENT_PLANNER_ENABLED".into(), json!(has_student_enrollment));
    // `current_context` comes with the first `js_env` call (the base keys)
    let current_context = json!({
        "id": me.to_string(),
        "name": user_row.name,
        "type": "User",
        "url": format!("{}/about/{me}", shell.base_url),
    });
    if cal_ctx == CalCtx::User && shell.user.time_zone.as_deref().is_some_and(|s| !s.is_empty()) {
        js_env.insert("CONTEXT_TIMEZONE".into(), json!(shell.time_zone));
    }

    let l = shell.locale.as_str();
    let escaped_feed = html_escape(&feed_url);
    let feed_title = html_escape(&crate::i18n::t(l, "calendars.feed_title", "Course Calendar Atom Feed", &[]));
    let mut head_extra = format!(
        r#"<link rel="alternate" type="application/atom+xml" title="{feed_title}" href="{escaped_feed}.atom" />"#
    );
    if l != "en" && req.html_format {
        let locales = crate::i18n::js_locales(l);
        if let Ok(a) = crate::page::assets::get()
            && let Some(file) = a.url_for_tag(&req.scheme, &format!("javascripts/translations/{}.json", locales[0]))
        {
            head_extra.push_str(&format!(
                "\n  <link rel=\"preload\" href=\"{file}\" as=\"fetch\" type=\"application/json\" crossorigin=\"anonymous\">"
            ));
        }
    }

    let other_cals_html = if show_account_calendars {
        let new_pill = if matches!(account_calendar_events_seen, Value::Null | Value::Bool(false)) {
            format!(
                "\n          <div class=\"new-feature-pill\">{}</div>",
                html_escape(&crate::i18n::t_inferred(l, "New", &[]))
            )
        } else {
            String::new()
        };
        let other_aria = html_escape(&crate::i18n::t_inferred(l, "Other Calendars toggle list visibility", &[]));
        let other_label = html_escape(&crate::i18n::t(l, "calendars.show.other_calendars", "Other Calendars", &[]));
        format!(
            r#"
    <div id="select-other-calendars-component" class="rs-section"></div>
    <div class="rs-section">
      <div id="other-calendars-section-header">
        <h2 tabindex="-1" id="other-calendar-actions-row">
          <span role="button" id="other-calendars-toggle-button"   class="element_toggler" aria-controls="other-calendars-list-holder"   aria-expanded="true"
            aria-label="{other_aria}" tabindex="0">
            <i class="icon-mini-arrow-down auto_rotate"></i> {other_label}
          </span>{new_pill}
        </h2>
        <div id="manage-accounts-btn" ></div>
      </div>
      <div id="other-calendars-list-holder" class="editable-list-holder"></div>
    </div>"#
        )
    } else {
        String::new()
    };

    let cals_aria = html_escape(&crate::i18n::t_inferred(l, "Calendars toggle list visibility", &[]));
    let cals_label = html_escape(&crate::i18n::t(l, "calendars.show.calendars", "Calendars", &[]));
    let undated_aria = html_escape(&crate::i18n::t_inferred(l, "Undated items toggle list visibility", &[]));
    let undated_label = html_escape(&crate::i18n::t(l, "calendars.show.undated_items", "Undated", &[]));
    let cal_feed = html_escape(&crate::i18n::t(l, "calendars.show.calendar_feed", "Calendar Feed", &[]));
    let right_side = format!(
        r##"
  <div class="rs-section hidden-phone">
    <div id="minical"></div>
  </div>
  <div id="select-course-component" class="rs-section"></div>
  <div class="rs-section">
    <h2 tabindex="-1">
      <span role="button" id="calendar-toggle-button"   class="element_toggler" aria-controls="calendar-list-holder"   aria-expanded="true"
          aria-label="{cals_aria}" tabindex="0">
          <i class="icon-mini-arrow-down auto_rotate"></i> {cals_label}
      </span>
    </h2>
    <div id="calendar-list-holder"></div>
  </div>{other_cals_html}
  <div class="rs-section" id="undated-events-section">
    <h2 tabindex="-1">
      <span href="#" role="button" id="undated-events-button" class="element_toggler" aria-controls="undated-events" aria-expanded="false"
          aria-label="{undated_aria}" tabindex="0">
        <i class="icon-mini-arrow-right auto_rotate"></i> {undated_label}
      </span>
    </h2>
    <div id="undated-events"></div>
  </div>
  <div class="rs-section" id="calendar-feed">
    <button id="calendar-feed-button" class="Button Button--link" data-dialog-opts='{{"resizable":false, "width": 400}}'>
      <i class="icon-calendar-days"></i> {cal_feed}
    </button>
  </div>
"##
    );

    let h1 = html_escape(&crate::i18n::t(l, "calendars.show.page_title_header", "Calendar", &[]));
    let feed_dialog = html_escape(&crate::i18n::t(l, "calendars.show.feed_dialog_title", "Calendar Feed", &[]));
    let feed_instr = html_escape(&crate::i18n::t(
        l,
        "calendars.show.calendar_feed_instructions",
        "Copy the link below and paste it into any calendar app that takes iCal feeds (Google Calendar, iCal, Outlook, etc.)",
        &[],
    ));
    let feed_url_lbl = html_escape(&crate::i18n::t_inferred(l, "Calendar Feed Url", &[]));
    let click_view = html_escape(&crate::i18n::t_inferred(l, "Click to view Calendar Feed", &[]));
    let content = format!(
        r#"<h1 class="screenreader-only">{h1}</h1>

<div style="display: none" id="calendar_feed_box" title="{feed_dialog}">
  <p id="calendar-feed-message">
    {feed_instr}
  </p>
  <p id="calendar-feed-box-lower">
    <label for="calendar-feed-url-input" class="screenreader-only">{feed_url_lbl}</label>
    <input id="calendar-feed-url-input" value="{escaped_feed}.ics"><br>
    <a href="{escaped_feed}.ics">{click_view}</a>
  </p>
</div>

<div id="calendar_header"></div>
<div id="calendar-app" role="tabpanel" class="inline-calendar-event-titles"></div>
<div id="calendar-drag-and-drop-container"></div>
"#
    );

    // Note: Shell::load guards k12/horizon; double-check root k12 if needed.
    let _ = Owner::Root;
    let page = Page {
        title: Some("Calendar".into()),
        js_bundles: vec!["calendar"],
        css_bundles: vec!["calendar2", "agenda_view"],
        env: js_env,
        user_current_context: (cal_ctx == CalCtx::User).then_some(current_context),
        body_classes: vec!["full-width", "no-page-block"],
        crumbs: vec![],
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        content,
        right_side: Some(right_side),
        head_extra,
        skip_translation_preload: true,
        ..Page::default()
    };
    // the view's `crumbs.clear`
    let clear_crumbs = |mut p: Page| {
        p.crumbs.clear();
        p.crumb_ids.clear();
        p.context_crumbs = 0;
        p
    };
    let page = match ctx_shell {
        None => page,
        Some(CtxShell::Course(c)) => clear_crumbs(c.page(page)),
        Some(CtxShell::Group(g)) => clear_crumbs(g.page(page)),
    };
    page::render(&req, &shell, page).await
}

fn resolve_default_due_time(p: &Policy, account_id: i64, course_settings: &Settings) -> Value {
    if let Some(v) = course_settings.get("default_due_time") {
        if let Some(s) = v.as_str() {
            return Value::String(s.to_string());
        }
    }
    let mut cur = Some(AccountId(account_id));
    while let Some(aid) = cur {
        let Some(acc) = p.facts.accounts.get(&aid) else {
            break;
        };
        if let Some(RYaml::Hash(h)) = acc.settings.get("default_due_time") {
            let v = h
                .get(&RYaml::String("value".into()))
                .or_else(|| h.get(&RYaml::String(":value".into())));
            if let Some(s) = v.and_then(|x| x.as_str()) {
                return Value::String(s.to_string());
            }
        }
        cur = acc.parent;
    }
    Value::Null
}

fn resolve_inherited_i64(p: &Policy, account_id: AccountId, key: &str) -> i64 {
    let mut cur = Some(account_id);
    while let Some(aid) = cur {
        let Some(acc) = p.facts.accounts.get(&aid) else {
            break;
        };
        if let Some(val) = acc.settings.get(key) {
            match val {
                RYaml::Hash(h) => {
                    let v = h
                        .get(&RYaml::String("value".into()))
                        .or_else(|| h.get(&RYaml::String(":value".into())));
                    if let Some(v) = v {
                        match v {
                            RYaml::Integer(n) => return *n,
                            RYaml::String(s) => return s.trim().parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
                RYaml::Integer(n) => return *n,
                RYaml::String(s) => return s.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        cur = acc.parent;
    }
    0
}

/// `GET /appointment_groups/:id/edit` (`AppointmentGroupsController#edit`).
pub async fn appointment_group_edit(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    login_redirect::serve_user(app, req, move |req| appointment_group_edit_page(req, headers, raw_id)).await
}

async fn appointment_group_edit_page(mut req: Req, headers: HeaderMap, raw_id: String) -> Result<Response, Fallback> {
    let id = parse_id(&raw_id)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    // `get_appointment_group`'s `AppointmentGroup.find`, before any context
    let Some(ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return page::error_pages::not_found_page(&req, &headers, None).await;
    };
    let ag_ctxs = cdb::appointment_group_contexts_for_groups(pool, &[ag.id]).await?;
    let ag_subs = cdb::appointment_group_sub_contexts_for_groups(pool, &[ag.id]).await?;
    let course_ids: Vec<CourseId> = ag_ctxs
        .iter()
        .filter(|c| c.context_type.as_deref() == Some("Course"))
        .filter_map(|c| c.context_id.map(CourseId))
        .collect();

    let scope = GroupScope {
        users: vec![UserId(shell.user.id)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        courses: course_ids,
        ..GroupScope::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let now = req.ctx.clock.now_naive();
    let allowed = flags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            ag_rights(&p, &ag, &ag_ctxs, &ag_subs, Some(UserId(shell.user.id)), false).update
        })
        .await?;
    // get_appointment_group sets @context even for a denied edit. Only
    // courses visible to this user take part in contexts_for_user.
    let call = crate::api::Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        origin: req.base_url(),
        enc: crate::api::Encoding::default(),
    };
    let mut codes = super::user_appointment_context_codes(pool, shell.user.id, true).await?.primary;
    let manageable = super::user_manageable_appointment_context_codes(&call, shell.user.id).await?;
    codes.extend(manageable.full);
    codes.extend(manageable.limited);
    let ids: Vec<_> = ag_ctxs.iter()
        .filter(|c| c.context_code.as_ref().is_some_and(|code| codes.contains(code)))
        .filter_map(|c| c.context_id)
        .collect();
    let course = cdb::course_ids_heap_order(pool, &ids).await?.first().copied();
    if !allowed {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            ctx: course.map(|id| ("Course", id)),
            no_context: course.is_none(),
            no_badge: true,
            js_env_from_view: true,
            ..Default::default()
        }));
    }

    let mut js_env = Map::new();
    js_env.insert("APPOINTMENT_GROUP_ID".into(), json!(ag.id));
    js_env.insert(
        "CALENDAR".into(),
        json!({ "MAX_GROUP_CONVERSATION_SIZE": 100 }),
    );
    let title = crate::i18n::t_inferred(
        shell.locale.as_str(),
        "Edit %{title}",
        &[("title", ag.title.as_deref().unwrap_or(""))],
    );
    let page = Page {
        title: Some(title),
        js_bundles: vec!["calendar_appointment_group_edit"],
        css_bundles: vec!["calendar_appointment_group_edit"],
        env: js_env,
        ..Page::default()
    };
    let page = if let Some(id) = course {
        let opts = page::LoadOpts { any_root: true, k5: true, horizon: true, defer_badge: true, ..Default::default() };
        let ctx = page::CourseShell::load_opts(&req, &shell, id, &[], opts).await?;
        // This controller sets @context directly, without get_context's crumb.
        let mut page = ctx.page(page);
        page.context_in_env = true;
        page.crumbs.clear();
        page.context_crumbs = 0;
        page
    } else {
        page
    };
    page::render(&req, &shell, page).await
}

pub async fn calendar_event_new_html(
    State(app): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    login_redirect::serve_user(app, req, move |req| calendar_event_form_page(req, headers, path, false, None)).await
}

pub async fn calendar_event_edit_html(
    State(app): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    login_redirect::serve_user(app, req, move |req| calendar_event_form_page(req, headers, path, true, None)).await
}

/// Keep an explicit return URL only when it mentions the calendar.
fn calendar_return_to(raw: &str, base: &str) -> Option<String> {
    if !raw.contains("calendar") {
        return None;
    }
    crate::routes::auth::session_cookie::clean_return_to(raw, base)
}

async fn event_permissions(
    req: &Req,
    shell: &Shell,
    event: &cdb::CalendarEventRow,
) -> Result<super::events_web::EventPermissions, Fallback> {
    let call = crate::api::Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        origin: req.base_url(),
        enc: crate::api::Encoding::default(),
    };
    super::events_web::compute_permissions(&call, event, shell.user.id).await
}

async fn edit_title(
    req: &Req,
    shell: &Shell,
    id: i64,
) -> Result<Result<Option<String>, Refused>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let Some(event) = cdb::calendar_event_by_id(pool, id).await? else {
        return Ok(Err(Refused::NotFound));
    };
    if event_permissions(req, shell, &event).await?.update_content {
        Ok(Ok(event.title))
    } else {
        Ok(Err(Refused::Unauthorized))
    }
}

/// New and edit permit a top-level conference, authorize it and discard
/// the unsaved object. Its validation errors only matter on a save.
async fn authorize_form_conference(
    req: &Req,
    context: crate::routes::groups_collab::conf_writes::EventCtx,
    title: Result<Option<String>, Refused>,
    edit: bool,
) -> Result<Result<Option<String>, Refused>, Fallback> {
    use crate::routes::groups_collab::conf_writes as cw;
    if !req.params.has("web_conference") || matches!(title, Err(Refused::NotFound)) {
        return Ok(title);
    }
    let call = crate::api::Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        origin: req.base_url(),
        enc: crate::api::Encoding::default(),
    };
    let key = "web_conference";
    // #new builds the conference before checking the event's :create.
    if !edit && title.is_err() {
        cw::event_conference_pre_auth(&call, context, key, false, false).await?;
        return Ok(title);
    }
    let result = cw::prepare_event_conference(&call, context, key, None, None, None, None).await;
    match result {
        Ok(cw::EventConference::Respond(_)) => Ok(Err(Refused::Unauthorized)),
        Err(e) if e.0 == Fallback::NOT_FOUND.0 => Ok(Err(Refused::NotFound)),
        Err(e) => Err(e),
        Ok(_) => Ok(title),
    }
}

/// `calendar_events#new` and `#edit` both render `new.html.erb`.
pub(super) async fn calendar_event_form_page(
    mut req: Req,
    headers: HeaderMap,
    path: HashMap<String, String>,
    edit: bool,
    invalid: Option<&cdb::CalendarEventRow>,
) -> Result<Response, Fallback> {
    let event_id = match path.get("id") {
        Some(raw) if edit => Some(parse_id(raw)?),
        _ => None,
    };
    use crate::routes::groups_collab::conf_writes::EventCtx;
    let return_to = req.params.get("return_to")
        .and_then(|raw| calendar_return_to(raw, &req.base_url()));
    // CalendarEventsController has no K5Mode: a K-5 user gets the classic
    // page, with only the layout's own `k5_user?` changes.
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let l = shell.locale.as_str();
    let cal_events_crumb = crate::i18n::t(l, "crumbs.calendar_events", "Calendar Events", &[]);
    let new_event_crumb = crate::i18n::t(l, "calendar_events.crumbs.new", "New Calendar Event", &[]);
    let new_event_title = crate::i18n::t(l, "calendar_events.new.page_title", "New Calendar Event", &[]);
    let pool = req.ctx.app.db.default_pool();
    // `add_conference_types_to_js_env([@context])`: the plugin types, and
    // each branch adds its context's LTI types when it grants `:create_conferences`
    let plugin_types = crate::routes::groups_collab::collab_conf_html::plugin_conference_types_json(
        &canvas_db::groups_collab_store::enabled_conference_plugins(pool, &req.ctx.app.encryption_keys).await?,
    );
    let conference_types = |asset: Option<String>| {
        let (ctx, locale, plugin_types) = (&req.ctx, shell.locale.clone(), &plugin_types);
        async move {
            let contexts: Vec<String> = asset.into_iter().collect();
            crate::routes::groups_collab::before::conference_types_for_contexts(ctx, &locale, plugin_types, &contexts).await
        }
    };

    if let Some(raw_user) = path.get("user_id") {
        // `get_context`: `api_find(User.active, params[:user_id])`
        let uid = crate::api::find::user_id(pool, req.ctx.domain_root_account.id, Some(shell.user.id), raw_user)
            .await?
            .unwrap_or(crate::api::find::NO_ROW);
        let target_user = cdb::users_by_ids(pool, &[uid])
            .await?
            .pop()
            .filter(|u| u.workflow_state != "deleted")
            .ok_or(Fallback::NOT_FOUND)?;
        let mut user_ids = vec![UserId(shell.user.id)];
        if uid != shell.user.id {
            user_ids.push(UserId(uid));
        }
        let scope = GroupScope {
            users: user_ids,
            accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
            ..GroupScope::default()
        };
        let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
        let flag_env = canvas_flags::Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let mut flags = PolicyFlags::new(&req.ctx.app.flags);
        let now = req.ctx.clock.now_naive();
        let (can_manage_cal, can_read_user, can_upload_files, can_edit_files) = flags
            .settle(&flag_env, |features| {
                let p = Policy::new(&facts, features, now);
                let pu = &p.facts.users[&UserId(uid)];
                let me = Some(UserId(shell.user.id));
                (
                    p.grants(pu, me, "manage_calendar"),
                    p.grants(pu, me, "read"),
                    p.grants(pu, me, "manage_files_add"),
                    p.grants(pu, me, "manage_files_edit"),
                )
            })
            .await?;
        let title = match event_id {
            None if !can_manage_cal => Err(Refused::Unauthorized),
            None => Ok(invalid.map_or_else(|| req.params.get("title").map(str::to_string), |ev| ev.title.clone())),
            Some(id) => edit_title(&req, &shell, id).await?,
        };
        let title = authorize_form_conference(&req, EventCtx::User, title, edit).await?;
        let mut env = Map::new();
        page::rce::insert_rce_js_env(
            &mut env,
            &page::rce::RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: page::rce::RceContext::User,
                account_chain: None,
            },
        )
        .await?;
        env.insert("RICH_CONTENT_CAN_UPLOAD_FILES".into(), json!(can_upload_files));
        env.insert("RICH_CONTENT_CAN_EDIT_FILES".into(), json!(can_edit_files));
        let title = match title {
            Ok(t) => t,
            Err(why) => {
                // the layout's `current_context`, when the viewer can read the user
                // (Rails' probes: `/about` for oneself, `/users` for another)
                let url = if uid == shell.user.id { "about" } else { "users" };
                let current_context = (uid == shell.user.id || can_read_user).then(|| {
                    json!({
                        "id": uid.to_string(),
                        "name": target_user.name,
                        "type": "User",
                        "url": format!("{}/{url}/{uid}", shell.base_url),
                    })
                });
                // the layout lists a user `@context`'s top navigation tools
                // when it has a `current_context`; another user's are those
                // of `User#account`
                if current_context.is_none() && shell.lists_top_navigation_tools() {
                    let account = cdb::user_pseudonym_account_id(pool, uid).await?;
                    page::context::insert_other_user_top_navigation_tools(&req, &shell, account, &mut env).await?;
                }
                let wrap = Box::new(move |mut p: Page| {
                    p.user_current_context = current_context;
                    p.context_features = Some([false, false]);
                    p.context_asset = Some(format!("user_{uid}"));
                    p.context_in_env = true;
                    p
                });
                return form_refused(&req, &shell, &headers, why, event_id.is_some(), env, wrap, None).await;
            }
        };
        if invalid.is_some() {
            // create renders :new without the new/edit before actions.
            env.clear();
        } else {
            env.insert("conferences".into(), json!({ "conference_types": conference_types(None).await? }));
        }
        let base = &shell.base_url;
        let asset = format!("user_{uid}");
        env.insert(
            "CALENDAR_EVENT".into(),
            json!({
                "id": event_id,
                "context_code": asset,
                "return_to_url": return_to
                    .unwrap_or_else(|| format!("{base}/calendar?include_contexts=user_{uid}")),
            }),
        );
        env.insert("CALENDAR".into(), json!({}));
        env.insert("K5_ACCOUNT".into(), json!(false));
        let short_name = target_user
            .short_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(target_user.name.as_deref())
            .unwrap_or("")
            .to_string();
        let user_crumb = if can_read_user {
            page::nav::Crumb::link(short_name, format!("{base}/about/{uid}"))
        } else {
            page::nav::Crumb::text(short_name)
        };
        let mut crumbs = vec![
            user_crumb,
            page::nav::Crumb::link(
                cal_events_crumb.clone(),
                format!("{base}/calendar?include_contexts=user_{uid}"),
            ),
        ];
        if invalid.is_some() {
            crumbs.truncate(1);
        } else if event_id.is_none() {
            crumbs.push(page::nav::Crumb::link(
                new_event_crumb.clone(),
                format!("/users/{uid}/calendar_events/new"),
            ));
        }
        if can_read_user {
            env.insert(
                "current_context".into(),
                json!({
                    "id": uid,
                    "name": target_user.name,
                    "type": "User",
                    "url": format!("{base}/about/{uid}"),
                }),
            );
        }
        let page = Page {
            title: Some(title.unwrap_or(new_event_title)),
            js_env_from_view: invalid.is_some(),
            js_bundles: vec!["edit_calendar_event"],
            css_bundles: vec!["tinymce", "edit_calendar_event_full"],
            env,
            extra_features: vec![
                ("canvas_k6_theme", json!(false)),
                ("lti_asset_processor_course", json!(false)),
            ],
            crumbs,
            context_asset: Some(format!("user_{uid}")),
            context_in_env: true,
            ..Page::default()
        };
        return page::render(&req, &shell, page).await;
    }

    if let Some(raw_group) = path.get("group_id") {
        let gid = crate::api::find::group_id(&req.ctx, raw_group).await?.unwrap_or(crate::api::find::NO_ROW);
        let ctx = page::GroupShell::load(
            &req,
            &shell,
            gid,
            &["manage_calendar", "manage_files_add", "manage_files_edit", "create_conferences"],
        )
        .await?;
        let title = match event_id {
            None if !ctx.can("manage_calendar") => Err(Refused::Unauthorized),
            None => Ok(invalid.map_or_else(|| req.params.get("title").map(str::to_string), |ev| ev.title.clone())),
            Some(id) => edit_title(&req, &shell, id).await?,
        };
        let title = authorize_form_conference(&req, EventCtx::Group(gid), title, edit).await?;
        let account_chain = canvas_db::page_env_store::account_chain_settings(pool, ctx.account_id).await?;
        let mut env = Map::new();
        page::rce::insert_rce_js_env(
            &mut env,
            &page::rce::RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: ctx.rce_context(),
                account_chain: Some(&account_chain),
            },
        )
        .await?;
        let title = match title {
            Ok(t) => t,
            Err(why) => {
                let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
                // `new` adds the conference types before its authorization
                if event_id.is_none() {
                    env.insert("conferences".into(), json!({ "conference_types": conference_types(ctx.can("create_conferences").then(|| format!("group_{gid}"))).await? }));
                }
                let wrap = Box::new(move |p| ctx.page(p));
                return form_refused(&req, &shell, &headers, why, event_id.is_some(), env, wrap, public).await;
            }
        };
        if invalid.is_some() {
            // create renders :new without the new/edit before actions.
            env.clear();
        } else {
            env.insert("conferences".into(), json!({ "conference_types": conference_types(ctx.can("create_conferences").then(|| format!("group_{gid}"))).await? }));
        }
        let base = &shell.base_url;
        env.insert(
            "CALENDAR_EVENT".into(),
            json!({
                "id": event_id,
                "context_code": format!("group_{gid}"),
                "return_to_url": return_to
                    .unwrap_or_else(|| format!("{base}/calendar?include_contexts=group_{gid}")),
            }),
        );
        env.insert("CALENDAR".into(), json!({}));
        env.insert("K5_ACCOUNT".into(), json!(false));
        let mut crumbs = vec![page::nav::Crumb::link(
            cal_events_crumb.clone(),
            format!("{base}/calendar?include_contexts=group_{gid}"),
        )];
        if invalid.is_some() {
            crumbs.clear();
        } else if event_id.is_none() {
            crumbs.push(page::nav::Crumb::link(
                new_event_crumb.clone(),
                format!("/groups/{gid}/calendar_events/new"),
            ));
        }
        let page = ctx.page(Page {
            title: Some(title.unwrap_or(new_event_title)),
            js_env_from_view: invalid.is_some(),
            js_bundles: vec!["edit_calendar_event"],
            css_bundles: vec!["tinymce", "edit_calendar_event_full"],
            env,
            crumbs,
            ..Page::default()
        });
        return page::render(&req, &shell, page).await;
    }

    if let Some(raw_account) = path.get("account_id") {
        let aid = page::account_id_param(&req, raw_account).await?;
        let ctx = page::AccountShell::load(
            &req,
            &shell,
            aid,
            &["manage_account_calendar_events", "manage_files_add", "manage_files_edit", "create_conferences"],
        )
        .await?;
        // an account's events: `:create` and `:update_content` need
        // `manage_account_calendar_events`
        let manages = ctx.can("manage_account_calendar_events");
        let title = match event_id {
            None if !manages => Err(Refused::Unauthorized),
            None => Ok(invalid.map_or_else(|| req.params.get("title").map(str::to_string), |ev| ev.title.clone())),
            Some(id) => edit_title(&req, &shell, id).await?,
        };
        let title = authorize_form_conference(&req, EventCtx::Other("Account"), title, edit).await?;
        let account_chain = canvas_db::page_env_store::account_chain_settings(pool, aid).await?;
        let k5_account = Settings::parse(
            account_chain
                .iter()
                .find(|a| a.id == aid)
                .and_then(|a| a.settings.as_deref()),
        )
        .truthy("enable_as_k5_account");
        let mut env = Map::new();
        page::rce::insert_rce_js_env(
            &mut env,
            &page::rce::RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: page::rce::RceContext::Account {
                    account_id: aid,
                    can_upload_files: ctx.can("manage_files_add"),
                    can_edit_files: ctx.can("manage_files_edit"),
                },
                account_chain: Some(&account_chain),
            },
        )
        .await?;
        let title = match title {
            Ok(t) => t,
            Err(why) => {
                // `new` adds the conference types before its authorization
                if event_id.is_none() {
                    env.insert("conferences".into(), json!({ "conference_types": conference_types(ctx.can("create_conferences").then(|| format!("account_{aid}"))).await? }));
                }
                let wrap = Box::new(move |p| ctx.page(p));
                return form_refused(&req, &shell, &headers, why, event_id.is_some(), env, wrap, None).await;
            }
        };
        if invalid.is_some() {
            // create renders :new without the new/edit before actions.
            env.clear();
        } else {
            env.insert("conferences".into(), json!({ "conference_types": conference_types(ctx.can("create_conferences").then(|| format!("account_{aid}"))).await? }));
        }
        let base = &shell.base_url;
        env.insert(
            "CALENDAR_EVENT".into(),
            json!({
                "id": event_id,
                "context_code": format!("account_{aid}"),
                "return_to_url": return_to
                    .unwrap_or_else(|| format!("{base}/calendar?include_contexts=account_{aid}")),
            }),
        );
        env.insert("CALENDAR".into(), json!({}));
        env.insert("K5_ACCOUNT".into(), json!(k5_account));
        let mut crumbs = vec![page::nav::Crumb::link(
            cal_events_crumb.clone(),
            format!("{base}/calendar?include_contexts=account_{aid}"),
        )];
        if invalid.is_some() {
            crumbs.clear();
        } else if event_id.is_none() {
            crumbs.push(page::nav::Crumb::link(
                new_event_crumb.clone(),
                format!("/accounts/{aid}/calendar_events/new"),
            ));
        }
        let page = ctx.page(Page {
            title: Some(title.unwrap_or(new_event_title)),
            js_env_from_view: invalid.is_some(),
            js_bundles: vec!["edit_calendar_event"],
            css_bundles: vec!["tinymce", "edit_calendar_event_full"],
            env,
            crumbs,
            ..Page::default()
        });
        return page::render(&req, &shell, page).await;
    }

    let raw_course = path
        .get("course_id")
        .expect("form routes capture a context id");
    let cid = match crate::routes::courses::page_course_id(&req, raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };
    // the course's zone reaches the page only as `ENV.CONTEXT_TIMEZONE`
    let ctx = page::CourseShell::load_opts(
        &req,
        &shell,
        cid,
        &["manage_calendar", "manage_files_add", "manage_files_edit", "read_as_admin", "create_conferences"],
        page::LoadOpts { k5: true, ..Default::default() },
    )
    .await?;
    let title = match event_id {
        // authorized_action(@event, :create): context :manage_calendar
        None if !ctx.can("manage_calendar") => Err(Refused::Unauthorized),
        None => Ok(invalid.map_or_else(|| req.params.get("title").map(str::to_string), |ev| ev.title.clone())),
        // `CalendarEvent.find`, then :update_content: not locked or deleted,
        // and the event's own context :manage_calendar. The page itself only
        // reads the URL's course.
        Some(id) => edit_title(&req, &shell, id).await?,
    };
    let title = authorize_form_conference(&req, EventCtx::Course(cid), title, edit).await?;
    let account_chain = canvas_db::page_env_store::account_chain_settings(pool, ctx.course.account_id).await?;
    let mut env = Map::new();
    page::rce::insert_rce_js_env(
        &mut env,
        &page::rce::RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: page::rce::RceContext::Course {
                account_id: ctx.course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    let title = match title {
        Ok(t) => t,
        Err(why) => {
            let course = cdb::courses_by_ids(pool, &[cid]).await?.pop();
            let public = course.filter(|c| c.is_public == Some(true)).map(|c| c.name.unwrap_or_default());
            // `new` adds the conference types before its authorization
            if event_id.is_none() {
                env.insert("conferences".into(), json!({ "conference_types": conference_types(ctx.can("create_conferences").then(|| format!("course_{cid}"))).await? }));
            }
            let wrap = Box::new(move |p| ctx.page(p));
            return form_refused(&req, &shell, &headers, why, event_id.is_some(), env, wrap, public).await;
        }
    };
    if invalid.is_some() {
        // create renders :new without the new/edit before actions.
        env.clear();
    } else {
        env.insert("conferences".into(), json!({ "conference_types": conference_types(ctx.can("create_conferences").then(|| format!("course_{cid}"))).await? }));
    }
    let base = &shell.base_url;
    env.insert(
        "CALENDAR_EVENT".into(),
        json!({
            "id": event_id,
            "context_code": format!("course_{cid}"),
            "return_to_url": return_to
                .unwrap_or_else(|| format!("{base}/calendar?include_contexts=course_{cid}")),
            "sections_url": format!("/api/v1/courses/{cid}/sections"),
        }),
    );
    env.insert("CALENDAR".into(), json!({}));
    env.insert("K5_ACCOUNT".into(), json!(false));
    let mut crumbs = vec![page::nav::Crumb::link(
        cal_events_crumb,
        format!("{base}/calendar?include_contexts=course_{cid}"),
    )];
    if invalid.is_some() {
        crumbs.clear();
    } else if event_id.is_none() {
        crumbs.push(page::nav::Crumb::link(
            new_event_crumb,
            format!("/courses/{cid}/calendar_events/new"),
        ));
    }
    // the layout's own `elementary_subject_course?` header (no K5Mode here)
    let k5_subject_header = ctx.elementary_subject().then(|| (cid, ctx.k5_display_name().to_string()));
    let mut page = ctx.page(Page {
        title: Some(title.unwrap_or(new_event_title)),
        js_env_from_view: invalid.is_some(),
        js_bundles: vec!["edit_calendar_event"],
        css_bundles: vec!["tinymce", "edit_calendar_event_full"],
        env,
        crumbs,
        ..Page::default()
    });
    page.k5_subject_header = k5_subject_header;
    page::render(&req, &shell, page).await
}

/// Why `calendar_events#new`/`#edit` didn't render the form.
enum Refused {
    /// `CalendarEvent.find` raised `RecordNotFound`
    NotFound,
    /// `authorized_action` refused
    Unauthorized,
}

/// The page `calendar_events#new`/`#edit` answer when they refuse, after
/// `require_context` and `rce_js_env` (`env`): the 404 page in the
/// context's layout, or the 401 page. `#new` refuses after
/// `add_conference_types_to_js_env` too. `wrap` adds the context.
#[allow(clippy::too_many_arguments)]
async fn form_refused(
    req: &Req,
    shell: &Shell,
    headers: &HeaderMap,
    why: Refused,
    edit: bool,
    mut env: Map<String, Value>,
    wrap: Box<dyn FnOnce(Page) -> Page + Send>,
    public_name: Option<String>,
) -> Result<Response, Fallback> {
    if !edit {
        env.entry("conferences").or_insert_with(|| json!({ "conference_types": [] }));
    }
    match why {
        Refused::NotFound => {
            let p = wrap(Page { env, ..Page::default() });
            page::error_pages::not_found_in_context(req, shell, headers, p).await
        }
        Refused::Unauthorized => {
            let wrap = Box::new(move |mut p: Page| {
                p.env.extend(env);
                wrap(p)
            });
            crate::routes::groups_collab::pages::render_unauthorized_page(
                req,
                shell,
                headers,
                wrap,
                public_name.as_deref(),
                None,
                false,
            )
            .await
        }
    }
}

pub async fn calendar_event_show_html(
    State(app): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let wants_json = req.uri().path().ends_with(".json")
        || req
            .headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"))
        || xhr;
    if wants_json {
        let headers = req.headers().clone();
        return crate::api::serve(app, req, move |call| {
            calendar_event_show_json(call, path, xhr, headers)
        })
        .await;
    }
    let headers = req.headers().clone();
    login_redirect::serve_user(app, req, move |req| calendar_event_show_page(req, headers, path)).await
}

async fn calendar_event_show_json(
    call: crate::api::Call,
    path: HashMap<String, String>,
    xhr: bool,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        let res = call.error(crate::api::ApiError::Unauthenticated);
        return Ok(if xhr { res } else { login_redirect::no_cache(res) });
    };
    let viewer_id = login.user.id;
    let raw_id = path.get("id").expect("show routes capture id");
    let id = parse_id(raw_id.strip_suffix(".json").unwrap_or(raw_id))?;
    let pool = call.ctx.app.db.default_pool();
    let (ctx_type, ctx_id) = if let Some(r) = path.get("course_id") {
        // `get_context`: `api_find(...)` of each context
        ("Course", crate::api::find::course_id(&call, r).await?.unwrap_or(crate::api::find::NO_ROW))
    } else if let Some(r) = path.get("group_id") {
        ("Group", crate::api::find::group_id(&call.ctx, r).await?.unwrap_or(crate::api::find::NO_ROW))
    } else if let Some(r) = path.get("user_id") {
        let root = call.ctx.domain_root_account.id;
        ("User", crate::api::find::user_id(pool, root, Some(viewer_id), r).await?.unwrap_or(crate::api::find::NO_ROW))
    } else if let Some(r) = path.get("account_id") {
        ("Account", crate::api::find::account_id(&call.ctx, r).await?.unwrap_or(crate::api::find::NO_ROW))
    } else {
        unreachable!("show routes capture a context id");
    };
    let ev = match cdb::calendar_event_by_id(pool, id).await? {
        Some(ev) => ev,
        None => {
            return Err(Fallback::not_found_at(
                crate::page::error_pages::ErrorAt::new(ctx_type, ctx_id, None),
            ));
        }
    };
    if ev.workflow_state == "deleted" {
        let asset = super::ContextRef::from_type_id(ctx_type, ctx_id).ok_or(Fallback::NOT_FOUND)?;
        let location = format!("{}/calendar?include_contexts={}", call.origin, asset.asset_string());
        return crate::routes::groups_collab::before::flash_redirect_with(
            &call.ctx.app.cookie_key, call.ctx.clock.now().timestamp(), &headers,
            &location, "notice", "This event has been deleted", !xhr,
        );
    }
    let perms = super::events_web::compute_permissions(&call, &ev, viewer_id).await?;
    if !perms.read {
        let res = crate::routes::courses::unauthorized(&call);
        return Ok(if xhr { res } else { crate::routes::auth::login_redirect::no_cache(res) });
    }
    if call.params.get("calendar") == Some("1") {
        let asset = perms.effective.ok_or(Fallback::NOT_FOUND)?.asset_string();
        let res = crate::redirect::found(&format!("{}/calendar?event_id={id}&include_contexts={asset}", call.origin));
        return Ok(if xhr { res } else { login_redirect::no_cache(res) });
    }
    let now = call.ctx.clock.now_naive();
    let mem_type = canvas_db::calendar_web_rows::context_membership_type(pool, ctx_type, ctx_id, viewer_id).await?;
    let _ = canvas_db::calendar_web_rows::log_asset_access_view(
        pool,
        viewer_id,
        ctx_type,
        ctx_id,
        call.ctx.domain_root_account.id,
        &format!("calendar_event_{id}"),
        "calendar",
        "calendar",
        mem_type.as_deref(),
        super::events_web::access_title(&ev, ctx_type, ctx_id),
        now,
    )
    .await;
    let (cloned_item_id, migration_id) = canvas_db::calendar_web_rows::calendar_event_extra_cols(pool, ev.id).await?;
    let res = call.json(super::events_web::cal_event_as_json(
        &ev,
        cloned_item_id,
        migration_id.as_deref(),
        Some(perms),
    ));
    Ok(if xhr { res } else { crate::routes::auth::login_redirect::no_cache(res) })
}

/// `GET /course_sections/:course_section_id/calendar_events/:id`: with a
/// section context `calendar_events#show` always redirects to the calendar
/// once the event is readable. Only plain course events are handled here.
pub async fn section_calendar_event_show(
    State(app): State<AppState>,
    Path((section, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| async move {
        // `get_context`: `api_find(CourseSection, params[:course_section_id])`
        let section = super::api_find_section(&req.ctx, None, &section).await?.unwrap_or(crate::api::find::NO_ROW);
        let id = parse_id(&id)?;
        let pool = req.ctx.app.db.default_pool();
        let Some(sec) = cdb::sections_by_ids(pool, &[section]).await?.pop() else {
            return Err(Fallback::NOT_FOUND);
        };
        let shell = Shell::load_k5(&req).await?;
        let Some(ev) = cdb::calendar_event_by_id(pool, id).await? else {
            let ctx = page::CourseShell::load_k5(&req, &shell, sec.course_id, &["read", "read_as_admin"]).await?;
            let current = (ctx.can("read") || ctx.can("read_as_admin")).then(|| {
                json!({
                    "id": sec.id.to_string(),
                    "name": sec.name,
                    "type": "CourseSection",
                    "url": format!("{}/courses/{}/sections/{id}", shell.base_url, sec.course_id),
                })
            });
            let mut env = serde_json::Map::new();
            if let Some(cc) = current {
                env.insert("current_context".into(), cc);
            }
            return page::error_pages::not_found_in_context(
                &req,
                &shell,
                &headers,
                Page {
                    env,
                    context_asset: Some(format!("course_section_{section}")),
                    context_in_env: true,
                    ..Page::default()
                },
            )
            .await;
        };
        if ev.workflow_state == "deleted" {
            let location = format!("{}/calendar?include_contexts=course_section_{section}", shell.base_url);
            return crate::routes::groups_collab::before::flash_redirect(
                &req, &headers, &location, "notice", "This event has been deleted",
            );
        }
        let perms = event_permissions(&req, &shell, &ev).await?;
        if !perms.read {
            let sec_asset = format!("course_section_{section}");
            return crate::routes::groups_collab::pages::render_unauthorized_page(
                &req,
                &shell,
                &headers,
                Box::new(move |p| Page {
                    context_asset: Some(sec_asset.clone()),
                    context_in_env: true,
                    js_env_from_view: true,
                    ..p
                }),
                None,
                None,
                false,
            )
            .await;
        }
        let asset = perms.effective.ok_or(Fallback::NOT_FOUND)?.asset_string();
        let res = crate::redirect::found(&format!("{}/calendar?event_id={id}&include_contexts={asset}", shell.base_url));
        Ok(crate::routes::auth::login_redirect::no_cache(res))
    })
    .await
}

/// `calendar_events#show` HTML for a plain event of a course, group, user, or account.
async fn calendar_event_show_page(req: Req, headers: HeaderMap, path: HashMap<String, String>) -> Result<Response, Fallback> {
    let raw_id = path.get("id").expect("show routes capture id");
    let id = parse_id(raw_id.strip_suffix(".json").unwrap_or(raw_id))?;
    let shell = Shell::load_k5(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    // `require_context`, then `CalendarEvent.find`: a course's 404 pages
    let course_id = match path.get("course_id") {
        Some(raw) => match crate::routes::courses::page_course_id(&req, raw, &headers, None).await? {
            Ok(id) => Some(id),
            Err(not_found) => return Ok(not_found),
        },
        None => None,
    };
    let ev = match (cdb::calendar_event_by_id(pool, id).await?, course_id) {
        (Some(ev), _) => ev,
        (None, Some(cid)) => {
            let ctx = page::CourseShell::load_k5(&req, &shell, cid, &[]).await?;
            return page::error_pages::not_found_in_context(&req, &shell, &headers, ctx.page(Page::default())).await;
        }
        (None, None) => {
            if let Some(raw_group) = path.get("group_id") {
                let gid = crate::api::find::group_id(&req.ctx, raw_group).await?.unwrap_or(crate::api::find::NO_ROW);
                let ctx = page::GroupShell::load(&req, &shell, gid, &[]).await?;
                return page::error_pages::not_found_in_context(&req, &shell, &headers, ctx.page(Page::default())).await;
            } else if let Some(raw_account) = path.get("account_id") {
                let aid = page::account_id_param(&req, raw_account).await?;
                let ctx = page::AccountShell::load(&req, &shell, aid, &[]).await?;
                return page::error_pages::not_found_in_context(&req, &shell, &headers, ctx.page(Page::default())).await;
            } else if let Some(raw_user) = path.get("user_id") {
                let uid = crate::api::find::user_id(pool, req.ctx.domain_root_account.id, Some(shell.user.id), raw_user).await?.unwrap_or(crate::api::find::NO_ROW);
                return Err(Fallback::not_found_at(
                    crate::page::error_pages::ErrorAt::new("User", uid, None),
                ));
            }
            return Err(Fallback::NOT_FOUND);
        }
    };
    if ev.workflow_state == "deleted" {
        // `flash[:notice] = ...; redirect_to calendar_url_for(@context)`, before
        // any rights check; `require_context` already found the context
        let asset = if let Some(cid) = course_id {
            Some(format!("course_{cid}"))
        } else if let Some(raw_group) = path.get("group_id") {
            let gid = crate::api::find::group_id(&req.ctx, raw_group).await?.unwrap_or(crate::api::find::NO_ROW);
            page::GroupShell::load(&req, &shell, gid, &[]).await?;
            Some(format!("group_{gid}"))
        } else if let Some(raw_account) = path.get("account_id") {
            let aid = page::account_id_param(&req, raw_account).await?;
            page::AccountShell::load(&req, &shell, aid, &[]).await?;
            Some(format!("account_{aid}"))
        } else if let Some(user) = path.get("user_id") {
            let uid = crate::api::find::user_id(pool, req.ctx.domain_root_account.id, Some(shell.user.id), user).await?.unwrap_or(crate::api::find::NO_ROW);
            if cdb::users_by_ids(pool, &[uid]).await?.is_empty() {
                return Err(Fallback::NOT_FOUND);
            }
            Some(format!("user_{uid}"))
        } else {
            None
        };
        if let Some(asset) = asset {
            let msg = crate::i18n::t(&shell.locale, "calendar_events.notices.deleted", "This event has been deleted", &[]);
            let location = format!("{}/calendar?include_contexts={asset}", shell.base_url);
            return crate::routes::groups_collab::before::flash_redirect(&req, &headers, &location, "notice", &msg);
        }
    }
    let perms = event_permissions(&req, &shell, &ev).await?;

    enum ShowCtx {
        Course(page::CourseShell),
        Group(page::GroupShell),
        Account(page::AccountShell),
        User { uid: i64, name: Option<String>, short_name: String, can_read: bool, can_manage: bool },
    }

    let (show_ctx, ctx_type, ctx_id, asset, url_prefix, can_manage, root_account_id) =
        if let Some(cid) = course_id {
            let ctx = page::CourseShell::load_k5(&req, &shell, cid, &["read", "manage_calendar"]).await?;
            if !perms.read {
                let course = cdb::courses_by_ids(pool, &[cid]).await?.pop();
                let public = course.filter(|c| c.is_public == Some(true)).map(|c| c.name.unwrap_or_default());
                return crate::routes::groups_collab::pages::render_unauthorized_page(
                    &req,
                    &shell,
                    &headers,
                    // no `before_action` called `js_env`: no head `CANVAS_COOKIE_CONSENT_STATE` script
                    Box::new(move |p| ctx.page(Page { js_env_from_view: true, ..p })),
                    public.as_deref(),
                    None,
                    false,
                )
                .await;
            }
            let can_m = perms.update;
            let root = ctx.course.root_account_id;
            (ShowCtx::Course(ctx), "Course", cid, format!("course_{cid}"), format!("/courses/{cid}"), can_m, root)
        } else if let Some(raw_group) = path.get("group_id") {
            let gid = crate::api::find::group_id(&req.ctx, raw_group).await?.unwrap_or(crate::api::find::NO_ROW);
            let ctx = page::GroupShell::load(&req, &shell, gid, &["read", "manage_calendar"]).await?;
            if !perms.read {
                return crate::routes::groups_collab::pages::render_unauthorized_page(
                    &req,
                    &shell,
                    &headers,
                    Box::new(move |p| ctx.page(Page { js_env_from_view: true, ..p })),
                    None,
                    None,
                    false,
                )
                .await;
            }
            let can_m = perms.update;
            let root = ctx.group.root_account_id;
            (ShowCtx::Group(ctx), "Group", gid, format!("group_{gid}"), format!("/groups/{gid}"), can_m, root)
        } else if let Some(raw_account) = path.get("account_id") {
            let aid = page::account_id_param(&req, raw_account).await?;
            let ctx = page::AccountShell::load(&req, &shell, aid, &["read", "manage_calendar"]).await?;
            if !perms.read {
                return crate::routes::groups_collab::pages::render_unauthorized_page(
                    &req,
                    &shell,
                    &headers,
                    Box::new(move |p| ctx.page(Page { js_env_from_view: true, ..p })),
                    None,
                    None,
                    false,
                )
                .await;
            }
            let can_m = perms.update;
            let root = ctx.account.root_account_id.filter(|id| *id != 0).unwrap_or(aid);
            (ShowCtx::Account(ctx), "Account", aid, format!("account_{aid}"), format!("/accounts/{aid}"), can_m, root)
        } else if let Some(raw_user) = path.get("user_id") {
            let uid = crate::api::find::user_id(pool, req.ctx.domain_root_account.id, Some(shell.user.id), raw_user).await?.unwrap_or(crate::api::find::NO_ROW);
            let target_user = cdb::users_by_ids(pool, &[uid])
                .await?
                .pop()
                .filter(|u| u.workflow_state != "deleted")
                .ok_or(Fallback::NOT_FOUND)?;
            let mut user_ids = vec![UserId(shell.user.id)];
            if uid != shell.user.id {
                user_ids.push(UserId(uid));
            }
            let scope = GroupScope {
                users: user_ids,
                accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
                ..GroupScope::default()
            };
            let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
            let flag_env = canvas_flags::Env {
                pool,
                registry: &req.ctx.app.flags,
                site_admin_id: Some(shell.site_admin),
                domain_root_account_id: Some(shell.root.id),
                local: req.ctx.app.test_mode,
            };
            let mut flags = PolicyFlags::new(&req.ctx.app.flags);
            let now = req.ctx.clock.now_naive();
            let (can_read_user, can_manage_cal) = flags
                .settle(&flag_env, |features| {
                    let p = Policy::new(&facts, features, now);
                    let pu = &p.facts.users[&UserId(uid)];
                    let me = Some(UserId(shell.user.id));
                    (p.grants(pu, me, "read"), p.grants(pu, me, "manage_calendar"))
                })
                .await?;
            let short_name = target_user
                .short_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(target_user.name.as_deref())
                .unwrap_or("")
                .to_string();
            if !perms.read {
                return crate::routes::groups_collab::pages::render_unauthorized_in_user(
                    &req,
                    &shell,
                    &headers,
                    uid,
                    &short_name,
                    None,
                )
                .await;
            }
            (
                ShowCtx::User { uid, name: target_user.name, short_name, can_read: can_read_user, can_manage: can_manage_cal },
                "User",
                uid,
                format!("user_{uid}"),
                format!("/users/{uid}"),
                perms.update,
                shell.root.id,
            )
        } else {
            unreachable!("show routes capture a context id");
        };

    let base = &shell.base_url;
    let cal_url = format!("{base}/calendar?include_contexts={asset}");
    if req.params.get("calendar") == Some("1") {
        let effective = perms.effective.ok_or(Fallback::NOT_FOUND)?.asset_string();
        let res = crate::redirect::found(&format!(
            "{base}/calendar?event_id={id}&include_contexts={effective}"
        ));
        return Ok(login_redirect::no_cache(res));
    }
    // return_to_calendar(event:) for the back link; the edit link passes it on
    let return_to = req.params.get("return_to");
    let back_url = return_to.and_then(|raw| calendar_return_to(raw, base)).unwrap_or_else(|| cal_url.clone());
    if matches!(req.params.value("return_to"), Some(crate::api::Param::Hash(_))) {
        // The template builds its edit URL with an unpermitted parameters hash.
        return Err(Fallback::raised(
            "ActionView::Template::Error",
            "unable to convert unpermitted parameters to hash caused by unable to convert unpermitted parameters to hash".into(),
        ));
    }
    let edit_query = if req.params.has("return_to") {
        let keys = req.params.tree_json();
        let exclude: Vec<_> = keys.keys().map(String::as_str).filter(|k| *k != "return_to").collect();
        format!("?{}", req.params.to_query(&exclude))
    } else {
        String::new()
    };
    // `user_content(calendar_event.description)` in the event's route context
    let desc_html = match ev.description.as_deref() {
        None | Some("") => "No Content".to_string(),
        Some(d) if d.contains(['<', '&', '>']) => {
            let ureq = crate::user_content::Req {
                ctx: &req.ctx,
                origin: &shell.base_url,
                no_verifiers: req.params.get("no_verifiers").is_some(),
            };
            let c = crate::user_content::Content {
                ctx_type,
                ctx_id,
                media_ctx: None,
                location: None,
                viewer: Some(shell.user.id),
                is_public: false,
            };
            crate::user_content::rewrite_html(&ureq, d, &c).await?
        }
        Some(d) => html_escape(d),
    };
    let tz = super::tz::CalTz::resolve(Some(&shell.time_zone))?;
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let membership_type = canvas_db::calendar_web_rows::context_membership_type(pool, ctx_type, ctx_id, me).await?;
    let _ = canvas_db::calendar_web_rows::log_asset_access_view(
        pool,
        me,
        ctx_type,
        ctx_id,
        root_account_id,
        &format!("calendar_event_{id}"),
        "calendar",
        "calendar",
        membership_type.as_deref(),
        super::events_web::access_title(&ev, ctx_type, ctx_id),
        now,
    )
    .await;
    let long_date = |d: canvas_db::civil_date::CivilDate| {
        let month = chrono::Month::try_from(d.month() as u8).expect("valid month");
        format!("{} {}, {}", &month.name()[..3], d.day(), d.year())
    };
    let tiny = |utc: crate::time_parse::WideTime| {
        let t = tz.utc_to_local(utc.representative);
        let f = if chrono::Timelike::minute(&t) == 0 { "%l%P" } else { "%l:%M%P" };
        t.format(f).to_string().trim().to_string()
    };
    let hidden = |h: bool| if h { "display: none;" } else { "" };
    let all_day = ev.all_day.unwrap_or(false);
    let ranged = ev.end_at.is_some() && ev.end_at != ev.start_at;
    let start_date = ev.start_at.map(|s| long_date(s.with_clock(tz.utc_to_local(s.representative)).civil_date())).unwrap_or_default();
    let title = ev.title.clone().unwrap_or_default();
    let course_id_div = if ctx_type == "Course" { ctx_id.to_string() } else { String::new() };
    let content = format!(
        r#"<div id="full_calendar_event_holder">
  <div class="calendar_event" id="full_calendar_event">
    <div style="float: right; text-align: right; font-size: 0.8em;">
      <div class="date_text" style="{dt_hidden}">
        <span class="start_at_date_string" title="{start_date}">{start_date}</span>
        <span class="non_all_day" style="{ad_hidden}">
          <span class="from_string" style="{nr}"> from </span>
          <span class="at_string" style="{r}"> at </span>
          <span class="start_at_time_string">{start_time}</span>
          <span class="to_string" style="{nr}"> to </span>
          <span class="end_at_time_string" style="{nr}">{end_time}</span>
        </span>
        <div style="display: none;">
          <span class="all_day">{all_day}</span>
          <span class="all_day_date">{all_day_date}</span>
        </div>
      </div>
    </div>
    <h2 class="title">
      {title_h}
    </h2>

    <div class="description user_content">{desc}</div>
    <div class="course_id" style="display: none;">{course_id_div}</div>
  </div>
</div>
"#,
        dt_hidden = hidden(ev.start_at.is_none()),
        ad_hidden = hidden(all_day),
        nr = hidden(ranged),
        r = hidden(!ranged),
        start_time = ev.start_at.map(tiny).unwrap_or_default(),
        end_time = ev.end_at.map(tiny).unwrap_or_default(),
        all_day_date = ev.all_day_date.map(long_date).unwrap_or_default(),
        title_h = html_escape(&title),
        desc = desc_html,
    );
    let mut right = format!(
        r#"<a class="base_calendar_url" href="{base}/calendar" style="display: none;">&nbsp;</a>
  <div id="sidebar_content">
    <ul class="page-action-list">
      <li><a class="return_url calendar_url" href="{cal}"><i class="icon-arrow-left" aria-hidden='true'></i> Back to Calendar</a></li>
"#,
        cal = html_escape(&back_url),
    );
    if can_manage {
        right.push_str(&format!(
            r#"        <li>
          <a href="{url_prefix}/calendar_events/{id}/edit{edit_query}">
            <i class="icon-edit" aria-hidden='true'></i> Edit Calendar Event
</a>        </li>
          <li><a href="{url_prefix}/calendar_events/{id}" class="delete_event_link" data-method="delete" rel="nofollow" data-confirm="Are you sure you want to delete this event?">
            <i class="icon-trash" aria-hidden='true'></i>  Delete the Event</a>
          </li>
"#
        ));
    }
    right.push_str("    </ul>\n  </div>\n");
    let page = match show_ctx {
        ShowCtx::Course(ctx) => ctx.page(Page {
            crumbs: vec![
                page::nav::Crumb::link("Calendar Events", cal_url.clone()),
                page::nav::Crumb::link(title, format!("{url_prefix}/calendar_events/{id}")),
            ],
            content,
            right_side: Some(right),
            js_env_from_view: true,
            ..Page::default()
        }),
        ShowCtx::Group(ctx) => ctx.page(Page {
            crumbs: vec![
                page::nav::Crumb::link("Calendar Events", cal_url.clone()),
                page::nav::Crumb::link(title, format!("{url_prefix}/calendar_events/{id}")),
            ],
            content,
            right_side: Some(right),
            js_env_from_view: true,
            ..Page::default()
        }),
        ShowCtx::Account(ctx) => ctx.page(Page {
            crumbs: vec![
                page::nav::Crumb::link("Calendar Events", cal_url.clone()),
                page::nav::Crumb::link(title, format!("{url_prefix}/calendar_events/{id}")),
            ],
            content,
            right_side: Some(right),
            js_env_from_view: true,
            ..Page::default()
        }),
        ShowCtx::User { uid, name, short_name, can_read, can_manage: _ } => {
            let mut env = Map::new();
            let user_crumb = if can_read {
                page::nav::Crumb::link(short_name, format!("{base}/about/{uid}"))
            } else {
                page::nav::Crumb::text(short_name)
            };
            if can_read {
                env.insert(
                    "current_context".into(),
                    json!({
                        "id": uid,
                        "name": name,
                        "type": "User",
                        "url": format!("{base}/about/{uid}"),
                    }),
                );
            }
            Page {
                env,
                extra_features: vec![
                    ("canvas_k6_theme", json!(false)),
                    ("lti_asset_processor_course", json!(false)),
                ],
                crumbs: vec![
                    user_crumb,
                    page::nav::Crumb::link("Calendar Events", cal_url.clone()),
                    page::nav::Crumb::link(title, format!("{url_prefix}/calendar_events/{id}")),
                ],
                context_asset: Some(asset),
                context_in_env: true,
                content,
                right_side: Some(right),
                js_env_from_view: true,
                ..Page::default()
            }
        }
    };
    page::render(&req, &shell, page).await
}
