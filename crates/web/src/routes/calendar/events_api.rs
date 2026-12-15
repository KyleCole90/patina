//! `CalendarEventsApiController` (`app/controllers/calendar_events_api_controller.rb`).

use std::collections::{BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self as ryaml, Value as YVal};
use canvas_db::calendar_rows::{
    self as cdb, CalendarEventQuery, CalendarEventRow, CourseCalRow, DateFilter, NewCalendarEvent,
    SectionCalRow,
};
use canvas_db::groups_collab_store as gdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::group::{GroupNeed, GroupRows};
use canvas_serializers::{Need, Rows, View};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::assignments_cal;
use super::json::{EventJsonOpts, EventRenderData, calendar_event_json};
use super::rrule::{
    RECURRING_EVENT_LIMIT, RruleError, generate_uuid_v4, update_rrule_count,
    update_rrule_count_or_until, validate_and_expand_rrule,
};
use super::tz::CalTz;
use super::{
    CalPerm, ContextRef, LimitedAccessCtx, Outcome, ag_eligible_group, ag_eligible_user, ag_participant_type,
    ag_rights, calendar_event_grants, check_limited_access, icu_ranks,
    check_restricted_file_access, context_grants, course_concluded,
    course_friendly_name, course_is_public_for_calendar, course_section_visibility,
    get_enabled_account_calendar_ids, get_selected_calendar_contexts,
    get_user_course_nicknames, get_user_custom_colors, needs_api_user_content, invalid_page,
    param_strings, parse_api_date, parse_id, require_user, set_user_pref, unauthorized,
    user_appointment_context_codes, user_is_root_account_admin,
    user_manageable_appointment_context_codes, user_section_context_codes,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::routes::courses::{accept_language, english};

// ============================================================================
// Axum entry points
// ============================================================================

pub async fn index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, lang)).await
}

pub async fn user_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| user_index_action(call, user_id, lang)).await
}

pub async fn show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, id, lang)).await
}

pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, id, lang)).await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_action(call, id, lang)).await
}

pub async fn method_override(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase);
        match method.as_deref() {
            Some("put") | Some("patch") => update_action(call, id, lang).await,
            Some("delete") => destroy_action(call, id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

pub async fn participants(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| participants_action(call, id, lang)).await
}

pub async fn reserve_self(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| reserve_action(call, id, None, lang)).await
}

pub async fn reserve_participant(
    State(app): State<AppState>,
    Path((id, participant_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        reserve_action(call, id, Some(participant_id), lang)
    })
    .await
}

pub async fn visible_contexts(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| visible_contexts_action(call, lang)).await
}

pub async fn save_selected_contexts(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        save_selected_contexts_action(call, lang)
    })
    .await
}

pub async fn save_enabled_account_calendars(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        save_enabled_account_calendars_action(call, lang)
    })
    .await
}

pub async fn get_course_timetable(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        get_course_timetable_action(call, course_id, lang)
    })
    .await
}

pub async fn set_course_timetable(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| set_course_timetable_action(call, course_id, lang)).await
}

pub async fn set_course_timetable_events(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        set_course_timetable_events_action(call, course_id, lang)
    })
    .await
}

// ============================================================================
// Shared event/AG data preloader
// ============================================================================

/// CalendarEvent#effective_context uses the first record returned by
/// Course.where(id: ids), which can differ from the first listed id.
pub(crate) async fn first_effective_courses(
    pool: &canvas_db::PgPool,
    codes: Vec<&str>,
) -> Result<HashMap<String, i64>, Fallback> {
    let mut multi_eccs: HashMap<String, Vec<i64>> = HashMap::new();
    let mut multi_cids: BTreeSet<i64> = BTreeSet::new();
    for ecc in codes {
        if ecc.contains(',') && !multi_eccs.contains_key(ecc) {
            let cids: Vec<i64> = ecc
                .split(',')
                .filter_map(|part| match ContextRef::parse(part.trim()) {
                    Ok(Some(ContextRef::Course(id))) => Some(id),
                    _ => None,
                })
                .collect();
            if cids.len() > 1 {
                for &id in &cids {
                    multi_cids.insert(id);
                }
                multi_eccs.insert(ecc.to_string(), cids);
            }
        }
    }
    let mut first_by_code = HashMap::new();
    if !multi_cids.is_empty() {
        let heap_order = cdb::course_ids_heap_order(pool, &multi_cids.into_iter().collect::<Vec<_>>()).await?;
        for (ecc, cids) in multi_eccs {
            if let Some(&first) = heap_order.iter().find(|id| cids.contains(id)) {
                first_by_code.insert(ecc, first);
            }
        }
    }

    Ok(first_by_code)
}

/// Loads all supporting rows, permissions, and serializer rows for rendering a list
/// of `CalendarEventRow`s and/or `AppointmentGroupRow`s in one batched pass.
pub(crate) async fn load_render_data<'a>(
    call: &'a Call,
    events: &[CalendarEventRow],
    extra_ag_ids: &[i64],
    viewer: Option<i64>,
    includes: &[String],
) -> Result<(EventRenderData, CalPerm<'a>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut data = EventRenderData {
        now: call.ctx.clock.now_naive(),
        ..EventRenderData::default()
    };
    // 1. Load parent events and child events for all top-level events
    let event_ids: Vec<i64> = events.iter().map(|e| e.id).collect();
    let parent_ids: Vec<i64> = events
        .iter()
        .filter_map(|e| e.parent_calendar_event_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    for pe in cdb::calendar_events_by_ids(pool, &parent_ids).await? {
        data.parent_events.insert(pe.id, pe);
    }

    let mut all_events: Vec<CalendarEventRow> = events.to_vec();
    all_events.extend(data.parent_events.values().cloned());

    // Collect AG IDs from events, parent events, and extra_ag_ids
    let mut ag_ids: BTreeSet<i64> = extra_ag_ids.iter().copied().collect();
    for e in &all_events {
        if e.context_type == "AppointmentGroup" {
            ag_ids.insert(e.context_id);
        }
    }
    let ag_id_vec: Vec<i64> = ag_ids.iter().copied().collect();
    for ag in cdb::appointment_groups_by_ids(pool, &ag_id_vec).await? {
        data.ags.insert(ag.id, ag);
    }
    for agc in cdb::appointment_group_contexts_for_groups(pool, &ag_id_vec).await? {
        if let Some(aid) = agc.appointment_group_id {
            data.ag_contexts.entry(aid).or_default().push(agc);
        }
    }
    for sc in cdb::appointment_group_sub_contexts_for_groups(pool, &ag_id_vec).await? {
        if let Some(aid) = sc.appointment_group_id {
            data.ag_sub_contexts.entry(aid).or_default().push(sc);
        }
    }

    // Load appointments for every referenced AG
    let ag_appts = cdb::appointment_group_appointments(pool, &ag_id_vec).await?;
    let mut child_parent_ids: BTreeSet<i64> = event_ids.iter().copied().collect();
    for a in &ag_appts {
        child_parent_ids.insert(a.id);
        data.ag_appointments
            .entry(a.context_id)
            .or_default()
            .push(a.clone());
    }
    let child_parent_vec: Vec<i64> = child_parent_ids.into_iter().collect();
    let children = cdb::calendar_events_by_parent_ids(pool, &child_parent_vec).await?;
    let appt_to_ag: HashMap<i64, i64> = ag_appts.iter().map(|a| (a.id, a.context_id)).collect();
    for c in children {
        if let Some(pid) = c.parent_calendar_event_id {
            if let Some(&ag_id) = appt_to_ag.get(&pid) {
                data.ag_all_reservations
                    .entry(ag_id)
                    .or_default()
                    .push(c.clone());
            }
            all_events.push(c.clone());
            data.child_events.entry(pid).or_default().push(c);
        }
    }
    all_events.extend(ag_appts);

    // 2. Collect all context IDs referenced by events, child events, effective_context_code, and AG contexts
    let mut course_ids = BTreeSet::new();
    let mut section_ids = BTreeSet::new();
    let mut group_ids = BTreeSet::new();
    let mut account_ids = BTreeSet::new();
    let mut user_ids = BTreeSet::new();
    if let Some(v) = viewer {
        user_ids.insert(v);
    }

    let mut add_ctx = |ctx: ContextRef| match ctx {
        ContextRef::Course(id) => {
            course_ids.insert(id);
        }
        ContextRef::CourseSection(id) => {
            section_ids.insert(id);
        }
        ContextRef::Group(id) => {
            group_ids.insert(id);
        }
        ContextRef::Account(id) => {
            account_ids.insert(id);
        }
        ContextRef::User(id) => {
            user_ids.insert(id);
        }
        ContextRef::AppointmentGroup(_) => {}
    };

    // A moved event can still reference the original conference context.
    // Load that context for the conference's own read policy.
    if includes.iter().any(|i| i == "web_conference") {
        let ids: Vec<i64> = all_events.iter().filter_map(|e| e.web_conference_id).collect();
        if !ids.is_empty() {
            data.conferences = crate::routes::groups_collab::collab_conf::calendar_event_conferences_json(call, &ids).await?;
            for conf in data.conferences.values() {
                if let (Some(kind), Some(id)) = (conf["context_type"].as_str(), conf["context_id"].as_i64())
                    && let Some(ctx) = ContextRef::from_type_id(kind, id)
                {
                    add_ctx(ctx);
                }
            }
        }
    }

    for e in &all_events {
        if let Some(ctx) = ContextRef::from_type_id(&e.context_type, e.context_id) {
            add_ctx(ctx);
        }
        if let Some(ecc) = e.effective_context_code.as_deref() {
            for part in ecc.split(',') {
                if let Ok(Some(ctx)) = ContextRef::parse(part.trim()) {
                    add_ctx(ctx);
                }
            }
        }
    }
    for ctxs in data.ag_contexts.values() {
        for agc in ctxs {
            if let (Some(ct), Some(cid)) = (agc.context_type.as_deref(), agc.context_id) {
                if let Some(ctx) = ContextRef::from_type_id(ct, cid) {
                    add_ctx(ctx);
                }
            }
        }
    }

    // Load sections first (they reference course_id)
    let sec_vec: Vec<i64> = section_ids.iter().copied().collect();
    for s in cdb::sections_by_ids(pool, &sec_vec).await? {
        course_ids.insert(s.course_id);
        data.sections.insert(s.id, s);
    }

    // Load groups (they may reference Course/Account)
    let grp_vec: Vec<i64> = group_ids.iter().copied().collect();
    for g in cdb::groups_by_ids(pool, &grp_vec).await? {
        if g.context_type == "Course" {
            course_ids.insert(g.context_id);
        } else if g.context_type == "Account" {
            account_ids.insert(g.context_id);
        }
        data.groups.insert(g.id, g);
    }

    let crs_vec: Vec<i64> = course_ids.iter().copied().collect();
    for c in cdb::courses_by_ids(pool, &crs_vec).await? {
        account_ids.insert(c.account_id);
        account_ids.insert(c.root_account_id);
        data.courses.insert(c.id, c);
    }

    let codes = all_events.iter().filter_map(|e| e.effective_context_code.as_deref()).collect();
    data.effective_course_first = first_effective_courses(pool, codes).await?;

    let acct_vec: Vec<i64> = account_ids.iter().copied().collect();
    for a in cdb::account_cals_by_ids(pool, &acct_vec).await? {
        data.accounts.insert(a.id, a);
    }

    let usr_vec: Vec<i64> = user_ids.iter().copied().collect();
    for u in cdb::users_by_ids(pool, &usr_vec).await? {
        data.users.insert(u.id, u);
    }

    // Course nicknames for viewer
    if let Some(vid) = viewer {
        if let Some(u) = data.users.get(&vid) {
            data.course_nicknames = get_user_course_nicknames(pool, u).await?;
        }
    }

    // Load serializer Rows (and GroupRows) if we may render user_json / group_json for appointment participants
    let needs_participants = includes.iter().any(|i| i == "participants")
        || (!data.ags.is_empty() && includes.iter().any(|i| i == "child_events"));
    let mut ser_user_ids: Vec<i64> = Vec::new();
    let mut ser_group_ids: Vec<i64> = Vec::new();
    if needs_participants {
        for e in &all_events {
            if e.context_type == "User" {
                ser_user_ids.push(e.context_id);
            } else if e.context_type == "Group" {
                ser_group_ids.push(e.context_id);
            }
        }
        ser_user_ids.sort_unstable();
        ser_user_ids.dedup();
        ser_group_ids.sort_unstable();
        ser_group_ids.dedup();

        let ag_course_ids: Vec<i64> = data
            .ag_contexts
            .values()
            .flatten()
            .filter(|c| c.context_type.as_deref() == Some("Course"))
            .filter_map(|c| c.context_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let ser_course = ag_course_ids.first().copied();

        if !ser_group_ids.is_empty() {
            let full_groups = gdb::groups_by_ids(pool, &ser_group_ids).await?;
            let gneed = GroupNeed {
                groups: full_groups,
                include_users: true,
                viewer,
                context_course: ser_course,
                ..GroupNeed::default()
            };
            data.group_rows = Box::new(GroupRows::load(pool, &gneed).await?);
        }

        if !ser_user_ids.is_empty() || !ser_group_ids.is_empty() {
            let mut need = Need {
                course: ser_course,
                users: ser_user_ids.clone(),
                course_json: ag_course_ids.clone(),
                ..Need::default()
            };
            if !ser_group_ids.is_empty() {
                let gr = &data.group_rows;
                let g_ser = gr.serializer_need(ser_course);
                need.users.extend(g_ser.users);
                need.enrollments.extend(g_ser.enrollments);
                need.sections.extend(g_ser.sections);
                need.course_json.extend(g_ser.course_json);
                need.account_json.extend(g_ser.account_json);
                if need.course.is_none() {
                    need.course = g_ser.course;
                }
            }
            data.ser_rows =
                Box::new(Rows::load(pool, &need, call.ctx.domain_root_account.id).await?);
        }
    }

    // 3. Build Policy scope covering all referenced objects
    let mut scope = GroupScope {
        users: user_ids.into_iter().map(UserId).collect(),
        accounts: account_ids.into_iter().map(AccountId).collect(),
        courses: course_ids.into_iter().map(CourseId).collect(),
        course_sections: section_ids.into_iter().collect(),
        groups: group_ids.into_iter().collect(),
        ..GroupScope::default()
    };
    if !ser_group_ids.is_empty() {
        let gr = &data.group_rows;
        let gscope = gr.policy_scope(viewer, call.ctx.domain_root_account.id);
        scope.users.extend(gscope.users);
        scope.accounts.extend(gscope.accounts);
        scope.courses.extend(gscope.courses);
        scope.groups.extend(gscope.groups);
        scope.enrollments.extend(gscope.enrollments);
        scope.course_sections.extend(gscope.course_sections);
    }
    if !ser_user_ids.is_empty() || !ser_group_ids.is_empty() {
        let sr = &data.ser_rows;
        let ser_scope = sr.policy_scope(viewer, call.ctx.domain_root_account.id);
        scope.users.extend(ser_scope.users);
        scope.accounts.extend(ser_scope.accounts);
        scope.courses.extend(ser_scope.courses);
        scope.enrollments.extend(ser_scope.enrollments);
        scope.course_sections.extend(ser_scope.course_sections);
    }
    let mut perm = CalPerm::load(call, &scope).await?;
    data.observer_ag_flag = perm
        .feature_enabled_account(perm.site_admin, "observer_appointment_groups")
        .await?;

    // 4. Compute AG participant eligibility, common context codes, and AG rights
    if !data.ags.is_empty() {
        // Precompute `common_ag_context_codes` for any multi-context AG event users
        let mut ag_event_users: BTreeSet<(i64, i64)> = BTreeSet::new();
        for ev in events {
            if ev.effective_context_code.as_deref().is_some_and(|s| s.contains(',')) {
                let ag_id_opt = ev
                    .parent_calendar_event_id
                    .and_then(|pid| data.parent_events.get(&pid))
                    .filter(|pe| pe.context_type == "AppointmentGroup")
                    .map(|pe| pe.context_id)
                    .or_else(|| (ev.context_type == "AppointmentGroup").then_some(ev.context_id));
                if let Some(aid) = ag_id_opt {
                    if let Some(uid) = ev.user_id {
                        ag_event_users.insert((aid, uid));
                    } else if let Some(ch) = data.child_events.get(&ev.id) {
                        let uniq: HashSet<Option<i64>> = ch
                            .iter()
                            .map(|c| (c.context_type == "User").then_some(c.context_id).or(c.user_id))
                            .collect();
                        if uniq.len() == 1 {
                            if let Some(uid) = uniq.into_iter().next().flatten() {
                                ag_event_users.insert((aid, uid));
                            }
                        }
                    }
                }
            }
        }
        for (aid, euid) in ag_event_users {
            let ag_ctxs = data.ag_contexts.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
            let e_all = user_appointment_context_codes(pool, euid, true).await?;
            let e_mg = user_manageable_appointment_context_codes(call, euid).await?;
            let mut e_codes: Vec<String> = e_all.primary;
            for c in e_mg.full.into_iter().chain(e_mg.limited.into_iter()) {
                if !e_codes.contains(&c) {
                    e_codes.push(c);
                }
            }
            let common: Vec<String> = ag_ctxs
                .iter()
                .filter_map(|c| c.context_code.clone())
                .filter(|c| e_codes.contains(c))
                .collect();
            data.ag_event_user_codes.insert((aid, euid), common);
        }
        if let Some(vid) = viewer {
            let student_codes = user_appointment_context_codes(pool, vid, false).await?;
            let all_codes = user_appointment_context_codes(pool, vid, true).await?;
            let mg_codes = user_manageable_appointment_context_codes(call, vid).await?;
            let user_groups = cdb::user_current_groups(pool, vid, None, None).await?;

            let mut user_all_codes: Vec<String> = all_codes.primary.clone();
            for c in mg_codes.full.iter().chain(mg_codes.limited.iter()) {
                if !user_all_codes.contains(c) {
                    user_all_codes.push(c.clone());
                }
            }

            // `contexts_for_user`: `Course.where(id: course_ids)`, in heap order
            let course_of = |code: &str| code.strip_prefix("course_").and_then(|id| id.parse::<i64>().ok());
            let ag_course_ids: Vec<i64> =
                data.ag_contexts.values().flatten().filter_map(|c| c.context_code.as_deref().and_then(course_of)).collect();
            let heap = cdb::course_ids_heap_order(pool, &ag_course_ids).await?;
            let heap_rank = |code: &String| course_of(code).and_then(|id| heap.iter().position(|h| *h == id)).unwrap_or(usize::MAX);

            let mut elig_map: HashMap<i64, bool> = HashMap::new();
            for (ag_id, ag) in &data.ags {
                let ag_ctxs = data.ag_contexts.get(ag_id).map(Vec::as_slice).unwrap_or(&[]);
                let ag_subs = data
                    .ag_sub_contexts
                    .get(ag_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut common: Vec<String> = ag_ctxs
                    .iter()
                    .filter_map(|c| c.context_code.clone())
                    .filter(|c| user_all_codes.contains(c))
                    .collect();
                common.sort_by_key(|c| heap_rank(c));
                data.ag_common_codes.insert(*ag_id, common);

                let ptype = ag_participant_type(ag_subs);
                if ptype == "User" {
                    let codes = if ag.allow_observer_signup {
                        &all_codes
                    } else {
                        &student_codes
                    };
                    let ok = ag_eligible_user(ag, ag_ctxs, ag_subs, codes);
                    if ok {
                        data.ag_participant.insert(*ag_id, ContextRef::User(vid));
                    }
                    elig_map.insert(*ag_id, ok);
                } else {
                    let cat_id = ag_subs
                        .iter()
                        .find(|s| s.sub_context_type.as_deref() == Some("GroupCategory"))
                        .and_then(|s| s.sub_context_id);
                    let found = cat_id.and_then(|cid| {
                        user_groups
                            .iter()
                            .find(|g| g.group_category_id == Some(cid) && ag_eligible_group(ag_ctxs, ag_subs, g))
                    });
                    if let Some(g) = found {
                        data.ag_participant.insert(*ag_id, ContextRef::Group(g.id));
                        elig_map.insert(*ag_id, true);
                    } else {
                        elig_map.insert(*ag_id, false);
                    }
                }
            }

            let computed_rights: HashMap<i64, super::AgRights> = perm
                .ask(|p| {
                    data.ags
                        .iter()
                        .map(|(&ag_id, ag)| {
                            let ag_ctxs = data.ag_contexts.get(&ag_id).map(Vec::as_slice).unwrap_or(&[]);
                            let ag_subs = data.ag_sub_contexts.get(&ag_id).map(Vec::as_slice).unwrap_or(&[]);
                            let elig = elig_map.get(&ag_id).copied().unwrap_or(false);
                            (ag_id, ag_rights(p, ag, ag_ctxs, ag_subs, Some(UserId(vid)), elig))
                        })
                        .collect()
                })
                .await?;
            data.ag_rights = computed_rights;
        }
    }

    // 5. Pre-rewrite HTML descriptions (`api_user_content`) for all loaded events.
    for ev in &all_events {
        if data.rewritten_descriptions.contains_key(&ev.id) {
            continue;
        }
        let Some(desc) = ev.description.as_deref() else {
            continue;
        };
        if !needs_api_user_content(call, desc) {
            continue;
        }
        let (eff_ct, eff_cid): (&str, i64) = if ev.context_type == "CourseSection" {
            match data.sections.get(&ev.context_id) {
                Some(sec) => ("Course", sec.course_id),
                None => ("CourseSection", ev.context_id),
            }
        } else {
            (ev.context_type.as_str(), ev.context_id)
        };
        let media_ctx: Option<(&str, i64)> = match eff_ct {
            "Course" => Some(("courses", eff_cid)),
            "User" => Some(("users", eff_cid)),
            "Account" => Some(("accounts", eff_cid)),
            "Group" => data.groups.get(&eff_cid).and_then(|g| {
                (g.context_type == "Course").then_some(("courses", g.context_id))
            }),
            _ => None,
        };
        let loc = format!("calendar_event_{}", ev.id);
        let res = super::rewrite_api_user_content(
            call,
            desc,
            eff_ct,
            eff_cid,
            media_ctx,
            Some(&loc),
            viewer,
            false,
        )
        .await;
        data.rewritten_descriptions.insert(ev.id, res);
    }

    Ok((data, perm))
}

// ============================================================================
// index & user_index
// ============================================================================

async fn index_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = check_limited_access(&call, LimitedAccessCtx::None).await? {
        return Ok(res);
    }
    let user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let base_url = format!("{}/api/v1/calendar_events", call.origin);
    render_events_for_user(&call, user_id, None, &base_url).await
}

async fn user_index_action(call: Call, raw_user_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    // `api_find(User, params[:user_id])` (`self` is the viewer, SIS ids too)
    let observee_id = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(viewer_id), &raw_user_id)
        .await?
        .unwrap_or(crate::api::find::NO_ROW);
    let Some(_obs_row) = cdb::users_by_ids(pool, &[observee_id]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };

    // require_user_or_observer
    let scope = GroupScope {
        users: vec![UserId(viewer_id), UserId(observee_id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let can_read_observee = perm
        .ask(|p| {
            p.facts
                .users
                .get(&UserId(observee_id))
                .is_some_and(|u| p.grants(u, Some(UserId(viewer_id)), "read"))
        })
        .await?;

    let observed_course_ids = if can_read_observee {
        None
    } else {
        let cids = cdb::observed_course_ids(pool, viewer_id, observee_id).await?;
        if cids.is_empty() {
            return Ok(unauthorized(&call));
        }
        Some(cids)
    };

    // `api_v1_user_calendar_events_url`: the request's own `user_id`, escaped
    let base_url = format!(
        "{}/api/v1/users/{}/calendar_events",
        call.origin,
        crate::routes::pages::json::escape_url_segment(&raw_user_id)
    );
    render_events_for_user(&call, Some(observee_id), observed_course_ids.as_deref(), &base_url)
        .await
}

/// `get_all_pertinent_contexts(include_groups:, include_accounts:, only_contexts: codes,
/// include_contexts: codes)` for `uid`, whose enabled account calendars are `viewer_id`'s.
/// Returns the contexts in Rails' order and whether a public course was let in.
pub(crate) async fn user_pertinent_contexts(
    call: &Call,
    uid: i64,
    viewer_id: Option<i64>,
    codes: &[String],
    observed_course_ids: Option<&[i64]>,
) -> Result<(Vec<ContextRef>, bool), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut allowed_contexts: Vec<ContextRef> = Vec::new();
    let mut public_to_auth = false;
    allowed_contexts.push(ContextRef::User(uid));

    // Parse requested context codes by type for `only_contexts`
    let mut only_courses: Vec<i64> = Vec::new();
    let mut only_groups: Vec<i64> = Vec::new();
    let mut parsed_req: Vec<ContextRef> = Vec::new();
    for c in codes {
        if let Some(cr) = ContextRef::parse(c)? {
            parsed_req.push(cr);
            match cr {
                ContextRef::Course(id) => only_courses.push(id),
                ContextRef::Group(id) => only_groups.push(id),
                _ => {}
            }
        }
    }

    // Pertinent courses
    let courses = if !codes.is_empty() {
        if only_courses.is_empty() {
            vec![]
        } else {
            cdb::user_pertinent_courses(pool, uid, Some(&only_courses), observed_course_ids)
                .await?
        }
    } else {
        cdb::user_pertinent_courses(pool, uid, None, observed_course_ids).await?
    };
    for c in &courses {
        allowed_contexts.push(ContextRef::Course(c.id));
    }

    // Pertinent groups (filtered by visible_groups_for_user)
    let groups = if !codes.is_empty() {
        if only_groups.is_empty() {
            vec![]
        } else {
            cdb::user_current_groups(pool, uid, Some(&only_groups), observed_course_ids).await?
        }
    } else {
        cdb::user_current_groups(pool, uid, None, observed_course_ids).await?
    };
    if !groups.is_empty() {
        let currentish = cdb::user_currentish_enrollments(pool, uid).await?;
        for g in &groups {
            if g.context_type != "Course"
                || currentish.iter().any(|e| {
                    e.course_id == g.context_id
                        && !matches!(e.workflow_state.as_str(), "inactive" | "completed")
                        && (e.course_workflow_state == "available"
                            || matches!(
                                e.kind.as_str(),
                                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                            ))
                })
            {
                allowed_contexts.push(ContextRef::Group(g.id));
            }
        }
    }

    // Enabled account calendars for current_user
    if let Some(vid) = viewer_id {
        if let Some(vrow) = cdb::users_by_ids(pool, &[vid]).await?.pop() {
            let all_ac = cdb::user_all_account_calendars(pool, vid).await?;
            if !all_ac.is_empty() {
                let enabled_ids: HashSet<i64> = get_enabled_account_calendar_ids(pool, &vrow)
                    .await?
                    .into_iter()
                    .collect();
                for a in &all_ac {
                    if enabled_ids.contains(&a.id)
                        || a.account_calendar_subscription_type == "auto"
                    {
                        allowed_contexts.push(ContextRef::Account(a.id));
                    }
                }
            }
        }
    }

    // `include_contexts`: any requested context not yet in allowed_contexts where current_user grants :read
    let mut missing_check: Vec<ContextRef> = Vec::new();
    for &cr in &parsed_req {
        if !allowed_contexts.contains(&cr) && !matches!(cr, ContextRef::AppointmentGroup(_)) {
            missing_check.push(cr);
        }
    }
    if !missing_check.is_empty() {
        let mut scope = GroupScope {
            users: viewer_id.map(UserId).into_iter().collect(),
            ..GroupScope::default()
        };
        let mut check_course_ids = Vec::new();
        let mut check_account_ids = Vec::new();
        for &cr in &missing_check {
            match cr {
                ContextRef::Course(id) => {
                    scope.courses.push(CourseId(id));
                    check_course_ids.push(id);
                }
                ContextRef::Account(id) => {
                    scope.accounts.push(AccountId(id));
                    check_account_ids.push(id);
                }
                ContextRef::User(id) => scope.users.push(UserId(id)),
                ContextRef::Group(id) => scope.groups.push(id),
                ContextRef::CourseSection(id) => scope.course_sections.push(id),
                ContextRef::AppointmentGroup(_) => {}
            }
        }
        let mut perm = CalPerm::load(call, &scope).await?;
        let read_ok: HashSet<ContextRef> = perm
            .ask(|p| {
                missing_check
                    .iter()
                    .copied()
                    .filter(|&cr| context_grants(p, cr, viewer_id.map(UserId), "read", None))
                    .collect()
            })
            .await?;
        for cr in &missing_check {
            if read_ok.contains(cr) {
                allowed_contexts.push(*cr);
            }
        }
        // Also check public courses & visible associated accounts
        if !check_course_ids.is_empty() {
            for c in cdb::courses_by_ids(pool, &check_course_ids).await? {
                let cr = ContextRef::Course(c.id);
                if !allowed_contexts.contains(&cr) && course_is_public_for_calendar(&c, true) {
                    public_to_auth = true;
                    allowed_contexts.push(cr);
                }
            }
        }
        for aid in check_account_ids {
            let cr = ContextRef::Account(aid);
            if !allowed_contexts.contains(&cr)
                && cdb::user_has_visible_associated_account(pool, uid, aid).await?
            {
                allowed_contexts.push(cr);
            }
        }
    }
    Ok((allowed_contexts, public_to_auth))
}

async fn render_events_for_user(
    call: &Call,
    target_user_id: Option<i64>,
    observed_course_ids: Option<&[i64]>,
    base_url: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let viewer_id = call.ctx.login.as_ref().map(|l| l.user.id);

    // Resolve request timezone (`current_user.time_zone || root_account.default_time_zone || UTC`)
    let viewer_user = match viewer_id {
        Some(uid) => cdb::users_by_ids(pool, &[uid]).await?.pop(),
        None => None,
    };
    let root_acct = cdb::account_cal_by_id(pool, call.ctx.domain_root_account.id).await?;
    let root_tz_row = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let tz = CalTz::for_request(
        viewer_user.as_ref().and_then(|u| u.time_zone.as_deref()),
        root_tz_row.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )?;

    // 1. Parse requested context_codes (respecting calendar_contexts_limit)
    let root_settings = Settings::parse(root_acct.as_ref().and_then(|a| a.settings.as_deref()));
    let context_limit: usize = root_settings
        .get("calendar_contexts_limit")
        .and_then(|v| v.as_i64())
        .filter(|&n| n > 0)
        .map_or(10, |n| n as usize);

    let req_codes_opt = {
        let list = call.params.list("context_codes");
        if !list.is_empty() {
            Some(list.into_iter().map(str::to_string).collect::<Vec<_>>())
        } else if call.params.has("context_codes") {
            Some(param_strings(&call.params, "context_codes"))
        } else {
            None
        }
    };
    let ag_count = req_codes_opt
        .as_ref()
        .map_or(0, |v| v.iter().filter(|c| c.starts_with("appointment_group_")).count());

    let mut codes: Vec<String> = match req_codes_opt {
        Some(list) => list.into_iter().take(context_limit + ag_count).collect(),
        None => match target_user_id {
            Some(uid) => vec![format!("user_{uid}")],
            None => vec![],
        },
    };
    if let Some(ag_ids_str) = call.params.get("appointment_group_ids").filter(|s| !s.is_empty()) {
        for part in ag_ids_str.split(',') {
            codes.push(format!("appointment_group_{part}"));
        }
    }

    // 2. Parse options & validate dates
    let all_events = call.params.boolean("all_events");
    let undated = call.params.boolean("undated");
    let important_dates = call.params.boolean("important_dates");
    let blackout_date = call.params.boolean("blackout_date");
    let now = call.ctx.clock.now_naive();

    let mut errors = Map::new();
    let (start_date, end_date) = if !all_events && !undated {
        let mut s_dt: Option<NaiveDateTime> = None;
        if let Some(raw) = call.params.get("start_date").filter(|s| !s.trim().is_empty()) {
            if let Some(d) = parse_api_date(raw) {
                s_dt = Some(tz.beginning_of_day_utc(d));
            } else if let Some(dt) = tz.parse_iso8601(raw) {
                s_dt = Some(dt);
            } else {
                errors.insert(
                    "start_date".into(),
                    json!("Invalid date or invalid datetime for start_date"),
                );
            }
        }
        let mut e_dt: Option<NaiveDateTime> = None;
        if let Some(raw) = call.params.get("end_date").filter(|s| !s.trim().is_empty()) {
            if let Some(d) = parse_api_date(raw) {
                e_dt = Some(tz.end_of_day_utc(d));
            } else if let Some(dt) = tz.parse_iso8601(raw) {
                e_dt = Some(dt);
            } else {
                errors.insert(
                    "end_date".into(),
                    json!("Invalid date or invalid datetime for end_date"),
                );
            }
        }
        let today = tz.today(now);
        let s = s_dt.unwrap_or_else(|| tz.beginning_of_day_utc(today));
        let mut e = e_dt.unwrap_or_else(|| tz.end_of_day_utc(today));
        if e < s {
            e = tz.end_of_day_utc(tz.utc_to_local(s).date());
        }
        (Some(s), Some(e))
    } else {
        (None, None)
    };

    let event_type = match call.params.get("type") {
        Some("assignment") => "assignment",
        Some("sub_assignment") => "sub_assignment",
        _ => "event",
    };

    // 3. Resolve authorized contexts for `target_user_id` + `codes`
    let mut allowed_contexts: Vec<ContextRef> = Vec::new();
    let mut public_to_auth = false;

    if let Some(uid) = target_user_id {
        (allowed_contexts, public_to_auth) =
            user_pertinent_contexts(call, uid, viewer_id, &codes, observed_course_ids).await?;
    } else if !codes.is_empty() {
        // Anonymous request with explicit context_codes: only public courses allowed
        let mut cids = Vec::new();
        for c in &codes {
            if let Some(ContextRef::Course(id)) = ContextRef::parse(c)? {
                cids.push(id);
            }
        }
        for c in cdb::courses_by_ids(pool, &cids).await? {
            if course_is_public_for_calendar(&c, false) {
                allowed_contexts.push(ContextRef::Course(c.id));
            }
        }
    } else {
        // No user and no context_codes -> Rails calls `redirect_to_login` (302 / 401)
        return Ok(call.error(ApiError::Unauthenticated));
    }

    // Filter to requested codes if codes present
    let mut selected_contexts: Vec<ContextRef> = if !codes.is_empty() {
        let code_set: HashSet<&str> = codes.iter().map(String::as_str).collect();
        allowed_contexts
            .into_iter()
            .filter(|c| code_set.contains(c.asset_string().as_str()))
            .collect()
    } else {
        allowed_contexts
    };
    // Deduplicate preserving order
    let mut seen_ctx = HashSet::new();
    selected_contexts.retain(|c| seen_ctx.insert(*c));

    // Include reservable & manageable appointment groups (for type == :event && start_date && user)
    if event_type == "event" && start_date.is_some() && target_user_id.is_some() {
        let uid = target_user_id.unwrap();
        let req_ag_ids: Vec<i64> = codes
            .iter()
            .filter_map(|c| {
                c.strip_prefix("appointment_group_")
                    .and_then(|r| r.parse::<i64>().ok())
            })
            .collect();
        if !req_ag_ids.is_empty() {
            let sc = user_appointment_context_codes(pool, uid, false).await?;
            let ac = user_appointment_context_codes(pool, uid, true).await?;
            let reservable: HashSet<i64> = cdb::reservable_appointment_group_ids(
                pool,
                &sc.primary,
                &sc.secondary,
                &ac.primary,
                &ac.secondary,
                true,
                now,
            )
            .await?
            .into_iter()
            .collect();
            for aid in req_ag_ids {
                if reservable.contains(&aid) {
                    let cr = ContextRef::AppointmentGroup(aid);
                    if seen_ctx.insert(cr) {
                        selected_contexts.push(cr);
                    }
                }
            }
        }
        // Manageable appointment groups intersecting [start_date, end_date]
        let mg = user_manageable_appointment_context_codes(call, uid).await?;
        let mut mg_full = mg.full;
        let mut mg_limited = mg.limited;
        if !codes.is_empty() {
            mg_full.retain(|c| codes.contains(c));
            mg_limited.retain(|c| codes.contains(c));
        }
        let mg_ags = cdb::manageable_appointment_group_ids(
            pool,
            &mg_full,
            &mg_limited,
            &mg.secondary,
            true,
            now,
            Some((start_date.unwrap(), end_date.unwrap())),
        )
        .await?;
        for aid in mg_ags {
            let cr = ContextRef::AppointmentGroup(aid);
            if seen_ctx.insert(cr) {
                selected_contexts.push(cr);
            }
        }
    }

    let context_codes: Vec<String> = selected_contexts.iter().map(|c| c.asset_string()).collect();

    // Authorization check: every requested code must be in `context_codes`!
    if !codes.is_empty() {
        let selected_set: HashSet<&str> = context_codes.iter().map(String::as_str).collect();
        for c in &codes {
            if !selected_set.contains(c.as_str()) {
                return Ok(unauthorized(call));
            }
        }
    }

    // 4. Dispatch by `type` (Rails runs Api.paginate before checking @errors!)
    let date_filter = if all_events {
        DateFilter::All
    } else if undated {
        DateFilter::Undated
    } else {
        DateFilter::Between(start_date.unwrap(), end_date.unwrap())
    };
    if event_type == "assignment" || event_type == "sub_assignment" {
        let sub_assignment = event_type == "sub_assignment";
        return assignments_cal::render_assignment_events_for_user(
            call,
            target_user_id,
            &selected_contexts,
            public_to_auth,
            date_filter,
            all_events,
            undated,
            start_date,
            end_date,
            important_dates,
            sub_assignment,
            &tz,
            &errors,
            base_url,
        )
        .await;
    }

    // type == "event"
    let section_codes = if let Some(uid) = target_user_id {
        let scope = GroupScope {
            users: vec![UserId(uid)],
            ..GroupScope::default()
        };
        let mut perm = CalPerm::load(call, &scope).await?;
        let is_admin = perm
            .ask(|p| {
                user_is_root_account_admin(
                    p,
                    UserId(uid),
                    AccountId(call.ctx.domain_root_account.id),
                )
            })
            .await?;
        user_section_context_codes(call, uid, &context_codes, is_admin, false).await?
    } else {
        vec![]
    };

    let user_asset = target_user_id
        .filter(|_| !public_to_auth)
        .map(|uid| format!("user_{uid}"));
    let all_rows = cdb::list_calendar_events(
        pool,
        &CalendarEventQuery {
            user_asset: user_asset.as_deref(),
            context_codes: &context_codes,
            section_codes: &section_codes,
            date_filter,
            important_dates,
            blackout_date,
        },
    )
    .await?;

    let Some(page) = Page::from_params(&call.params, all_rows.len()) else {
        return Ok(invalid_page(call));
    };
    let link = page.link_header(base_url, &call.params);
    if !errors.is_empty() {
        let res = call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": errors }),
        ));
        return Ok(api::with_link(res, &link));
    }
    let slice = page.slice(&all_rows);
    let includes = compute_includes(call, None);
    let excludes = param_strings(&call.params, "excludes");

    let (data, mut perm) = load_render_data(call, slice, &[], target_user_id, &includes).await?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let user_json_context = target_user_id.map(ContextRef::User);
    let rendered: Vec<Value> = perm
        .ask(|p| {
            slice
                .iter()
                .map(|ev| {
                    calendar_event_json(
                        ev,
                        &data,
                        p,
                        target_user_id,
                        domain_root,
                        origin,
                        &EventJsonOpts {
                            includes: &includes,
                            excludes: &excludes,
                            user_json_context,
                            ..EventJsonOpts::default()
                        },
                    )
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;

    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

fn compute_includes(call: &Call, extra: Option<&[&str]>) -> Vec<String> {
    let mut list = match extra {
        Some(keys) => keys.iter().map(|s| (*s).to_string()).collect(),
        None => param_strings(&call.params, "include"),
    };
    if !list.iter().any(|s| s == "child_events") {
        list.push("child_events".into());
    }
    let excludes = param_strings(&call.params, "excludes");
    list.retain(|k| !excludes.contains(k));
    let mut seen = HashSet::new();
    list.retain(|k| seen.insert(k.clone()));
    list
}

// ============================================================================
// show
// ============================================================================

async fn show_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access(&call, LimitedAccessCtx::None).await? {
        return Ok(res);
    }
    if raw_id.starts_with("assignment_") {
        return assignments_cal::show_assignment_event(&call, &raw_id, viewer_id, "read").await;
    }
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(event) = cdb::calendar_event_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `includes + [:web_conference]`: a Symbol, which `include.include?("web_conference")` never matches
    let includes = compute_includes(&call, None);
    let excludes = param_strings(&call.params, "excludes");
    let (data, mut perm) =
        load_render_data(&call, &[event.clone()], &[], Some(viewer_id), &includes).await?;
    let can_read = perm
        .ask(|p| {
            let parent = event
                .parent_calendar_event_id
                .and_then(|pid| data.parent_events.get(&pid));
            let ag_id = if let Some(pe) = parent {
                (pe.context_type == "AppointmentGroup").then_some(pe.context_id)
            } else {
                (event.context_type == "AppointmentGroup").then_some(event.context_id)
            };
            let ag_r = ag_id.and_then(|aid| data.ag_rights.get(&aid));
            let has_children = data.child_events.get(&event.id).is_some_and(|v| !v.is_empty());
            calendar_event_grants(p, &event, parent, has_children, Some(UserId(viewer_id)), "read", ag_r)
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let json = perm
        .ask(|p| {
            calendar_event_json(
                &event,
                &data,
                p,
                Some(viewer_id),
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: &includes,
                    excludes: &excludes,
                    ..EventJsonOpts::default()
                },
            )
        })
        .await??;
    Ok(call.json(json))
}

// ============================================================================
// create
// ============================================================================

const CONF_KEY: &str = "calendar_event[web_conference]";

/// The conference every event of one create shares: each event's save points
/// at it and runs `sync_conference` (a new event's title and start count as
/// changed). `before` keeps the invitees the first sync saw, which the
/// response's cached association shows.
struct ConfSync {
    id: i64,
    loaded: Option<crate::routes::groups_collab::conf_writes::Plugin>,
    /// the object's context when this request moved it
    moved_to: Option<crate::routes::groups_collab::conf_writes::EventCtx>,
    /// the object's `users` when authorizing it loaded them (then each
    /// participant added after), else `None`
    users: Option<Vec<i64>>,
    synced: bool,
    built: bool,
    before: Option<Vec<i64>>,
}

impl ConfSync {
    fn patch_json(&self, body: &mut Value) {
        crate::routes::groups_collab::conf_writes::patch_event_conference_json(
            body, self.built, self.before.as_deref().unwrap_or_default(), self.moved_to, self.users.as_deref(),
        );
    }


    /// A new event's sync: its title and start count as changed.
    async fn sync(&mut self, call: &Call, row: &CalendarEventRow) -> Result<(), Fallback> {
        let title = row.title.clone().unwrap_or_default();
        let start = row.start_at.is_some().then_some(row.start_at);
        self.sync_changes(call, Some(&title), start).await
    }

    async fn sync_changes(
        &mut self,
        call: &Call,
        title: Option<&str>,
        start: Option<Option<NaiveDateTime>>,
    ) -> Result<(), Fallback> {
        use crate::routes::groups_collab::conf_writes as cw;
        if !self.synced && self.users.is_some() {
            self.users = Some(cw::participant_ids(call, self.id).await.map_err(Fallback::after_write)?);
        }
        self.synced = true;
        let before = cw::sync_event_conference_in(call, self.id, self.loaded, self.moved_to, title, start)
            .await
            .map_err(Fallback::after_write)?;
        self.before.get_or_insert(before);
        if let Some(users) = self.users.as_mut() {
            for u in cw::participant_ids(call, self.id).await.map_err(Fallback::after_write)? {
                if !users.contains(&u) {
                    users.push(u);
                }
            }
        }
        Ok(())
    }

    /// `replace_child_events`' `cache_child_event_ranges!` reloads the parent:
    /// its own sync sees no saved changes and the conference as its row loads,
    /// and the response its invitees then.
    async fn reload(&mut self, call: &Call) -> Result<(), Fallback> {
        let (_, loaded) = crate::routes::groups_collab::conf_writes::attached_conference(call, self.id)
            .await
            .map_err(Fallback::after_write)?;
        self.loaded = loaded;
        self.moved_to = None;
        self.users = None;
        self.built = false;
        self.before = None;
        Ok(())
    }

    /// Points `row` at the conference and syncs it.
    async fn attach(&mut self, call: &Call, mut row: CalendarEventRow) -> Result<CalendarEventRow, Fallback> {
        cdb::set_calendar_event_web_conference(call.ctx.app.db.default_pool(), row.id, Some(self.id)).await?;
        row.web_conference_id = Some(self.id);
        self.sync(call, &row).await?;
        Ok(row)
    }
}

/// An event save's errors: the autosaved conference's (`web_conference.*`),
/// the event's own, then `validate_conference_visibility`'s.
pub(super) fn merge_conference_errors(
    conference: &[(&'static str, &'static str, &'static str)],
    event: Map<String, Value>,
    visibility: Option<&'static str>,
) -> Value {
    let mut out = match crate::api::error::record_errors(conference) {
        Value::Object(mut m) => match m.remove("errors") {
            Some(Value::Object(e)) => e,
            _ => Map::new(),
        },
        _ => Map::new(),
    };
    out.extend(event);
    if let Some(msg) = visibility {
        out.insert(
            "web_conference_id".into(),
            json!([{ "attribute": "web_conference_id", "message": msg, "type": msg }]),
        );
    }
    json!({ "errors": Value::Object(out) })
}

/// True when `calendar_event[web_conference]` carries non-empty conference params.
/// Rails `calendar_event_params` permits `web_conference: strong_anything` (a Hash) and
/// `find_or_initialize_conference` returns `nil` when blank or non-Hash (e.g. `""` sent
/// by the Calendar UI when no web conference is attached).
pub(super) fn has_nonempty_web_conference(params: &crate::api::Params) -> bool {
    match params.value("calendar_event[web_conference]") {
        None | Some(crate::api::Param::Null) => false,
        Some(crate::api::Param::Str(s)) if s.trim().is_empty() => false,
        Some(crate::api::Param::Hash(h)) => h.iter().any(|(_, v)| match v {
            crate::api::Param::Null => false,
            crate::api::Param::Str(s) => !s.trim().is_empty(),
            _ => true,
        }),
        Some(_) => true,
    }
}

#[derive(Clone, Debug)]
pub(super) struct ChildEventSpec {
    context_code: String,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
}

/// Plan before the parent is saved, then run each child's attachment
/// and notification callbacks exactly once using its persisted id.
pub(super) struct ChildCallbacks {
    attachments: HashMap<i64, crate::user_content::Associations>,
    created: HashMap<String, NewEventBroadcast>,
    changed: HashMap<i64, DateChangedBroadcast>,
}

impl ChildCallbacks {
    pub(super) async fn plan(
        call: &Call,
        viewer_id: i64,
        specs: &[ChildEventSpec],
        child_sections: &HashMap<String, SectionCalRow>,
        existing_children: &[CalendarEventRow],
        description: Option<&str>,
        root_account_id: Option<i64>,
    ) -> Result<Self, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let mut attachments = HashMap::new();
        let mut child_new_broadcasts = HashMap::new();
        let mut child_date_broadcasts = HashMap::new();
        let has_dc = !existing_children.is_empty() && !specs.is_empty() && cdb::has_any_notification(pool, &["Event Date Changed"]).await?;
        for sp in specs {
            let Some(sec) = child_sections.get(&sp.context_code) else { continue };
            let child = existing_children.iter().find(|c| c.context_code.as_ref() == Some(&sp.context_code));
            // after_update has already copied the description to existing
            // children with update_all, without running attachment callbacks.
            if child.is_none() && description.is_some() {
                let associations = super::plan_event_associations(
                    call, description, None, ("CourseSection", sec.id), root_account_id,
                ).await?;
                if !associations.is_empty() {
                    attachments.insert(sec.id, associations);
                }
            }
            if let Some(ch) = child {
                if has_dc && (sp.start_at != ch.start_at || sp.end_at != ch.end_at) {
                    if let Some(b) = plan_date_changed_for_event(call, ch, Some(viewer_id)).await? {
                        child_date_broadcasts.insert(ch.id, b);
                    }
                }
            } else {
                if let Some(b) = plan_new_event_for_ctx(call, ContextRef::CourseSection(sec.id), viewer_id).await? {
                    child_new_broadcasts.insert(sp.context_code.clone(), b);
                }
            }
        }
        Ok(Self { attachments, created: child_new_broadcasts, changed: child_date_broadcasts })
    }

    pub(super) async fn apply(
        &self,
        call: &Call,
        inserted_children: &[CalendarEventRow],
        updated_children: &[CalendarEventRow],
    ) -> Result<(), Fallback> {
        for ch in inserted_children.iter().chain(updated_children) {
            if let Some(plan) = self.attachments.get(&ch.context_id) {
                plan.apply(&crate::user_content::Req::from(call), ch.id).await.map_err(Fallback::after_write)?;
            }
        }
        for ch in updated_children {
            if let Some(b) = self.changed.get(&ch.id) {
                b.send(&call.ctx).await.map_err(Fallback::after_write)?;
            }
        }
        for ch in inserted_children {
            if let Some(code) = ch.context_code.as_deref() {
                if let Some(b) = self.created.get(code) {
                    b.send(call, ch, call.ctx.clock.now_naive()).await.map_err(Fallback::after_write)?;
                }
            }
        }
        Ok(())
    }
}

/// Parses `calendar_event[child_event_data]` and `calendar_event[remove_child_events]`
/// matching `CalendarEvent#validates_each :child_event_data`.
/// Returns `Ok(None)` when child events should not be modified, `Ok(Some(specs))` otherwise.
pub(super) fn parse_child_event_specs(
    params: &crate::api::Params,
    req_tz: &CalTz,
    now: NaiveDateTime,
    existing: &[CalendarEventRow],
) -> Result<Option<Vec<ChildEventSpec>>, Fallback> {
    let raw = params.value("calendar_event[child_event_data]");
    let remove = params.boolean("calendar_event[remove_child_events]");
    let items: Vec<&Param> = match raw {
        None | Some(Param::Null) => {
            if remove {
                return Ok(Some(Vec::new()));
            }
            return Ok(None);
        }
        Some(Param::Hash(h)) => h.values().collect(),
        Some(Param::List(l)) => l.iter().collect(),
        Some(other) => return Err(Fallback::no_method_on("values", other)),
    };
    let mut specs = Vec::with_capacity(items.len());
    for item in items {
        let Param::Hash(_) = item else {
            return Err(Fallback::no_method_on("[]", item));
        };
        let context_code = item
            .get("context_code")
            .and_then(Param::text)
            .unwrap_or("")
            .to_string();
        let start = item.get("start_at").and_then(Param::text);
        let end = item.get("end_at").and_then(Param::text);
        // Only the unchanged-event validation uses raising Time.zone.parse,
        // and it short circuits before checking the end if the start changed.
        if let Some(child) = existing.iter().find(|c| c.context_code.as_ref() == Some(&context_code)) {
            if let Some(raw) = start {
                if crate::time_parse::zone_parse(req_tz, raw, now)? == child.start_at {
                    if let Some(raw) = end {
                        crate::time_parse::zone_parse(req_tz, raw, now)?;
                    }
                }
            }
        }
        let start_at = start.and_then(|s| crate::time_parse::ar_cast(req_tz, s, now));
        let end_at = end.and_then(|s| crate::time_parse::ar_cast(req_tz, s, now));
        specs.push(ChildEventSpec {
            context_code,
            start_at,
            end_at,
        });
    }
    Ok(Some(specs))
}

fn active_model_error_entry(attr: &str, err_type: &str, message: &str) -> Value {
    json!([{
        "attribute": attr,
        "type": err_type,
        "message": message,
    }])
}

/// Validates `child_event_data` entries against `CalendarEvent#validates_each :child_event_data`.
pub(super) async fn validate_child_event_specs(
    call: &Call,
    pool: &canvas_db::PgPool,
    viewer_id: i64,
    parent_ctx: ContextRef,
    existing_children: &[CalendarEventRow],
    specs: &[ChildEventSpec],
) -> Result<Result<HashMap<String, SectionCalRow>, Map<String, Value>>, Fallback> {
    let mut errors = Map::new();
    let mut seen_codes: HashSet<&str> = HashSet::with_capacity(specs.len());
    for s in specs {
        if !seen_codes.insert(s.context_code.as_str()) {
            let msg = "Duplicate child event contexts";
            errors.insert(
                "child_event_data".into(),
                active_model_error_entry("child_event_data", msg, msg),
            );
            return Ok(Err(errors));
        }
    }
    let mut sec_ids: Vec<i64> = Vec::new();
    for s in specs {
        if let Ok(Some(ContextRef::CourseSection(sid))) = ContextRef::parse(&s.context_code) {
            sec_ids.push(sid);
        }
    }
    let sections = cdb::sections_by_ids(pool, &sec_ids).await?;
    let mut sections_by_code: HashMap<String, SectionCalRow> = HashMap::new();
    let mut course_ids: BTreeSet<CourseId> = BTreeSet::new();
    let mut loaded_sec_ids: Vec<i64> = Vec::new();
    for sec in sections {
        course_ids.insert(CourseId(sec.course_id));
        loaded_sec_ids.push(sec.id);
        sections_by_code.insert(format!("course_section_{}", sec.id), sec);
    }
    let mut perm = if !loaded_sec_ids.is_empty() {
        let scope = GroupScope {
            users: vec![UserId(viewer_id)],
            courses: course_ids.into_iter().collect(),
            course_sections: loaded_sec_ids,
            ..GroupScope::default()
        };
        Some(CalPerm::load(call, &scope).await?)
    } else {
        None
    };

    for s in specs {
        let Some(sec) = sections_by_code.get(&s.context_code) else {
            let msg = "Invalid child event context";
            errors.insert(
                "child_event_data".into(),
                active_model_error_entry("child_event_data", msg, msg),
            );
            return Ok(Err(errors));
        };
        // Only CourseSection implements `parent_event_context` (returns `course`).
        let parent_matches = parent_ctx == ContextRef::Course(sec.course_id);
        if !parent_matches {
            let msg = "Invalid child event context";
            errors.insert(
                "child_event_data".into(),
                active_model_error_entry("child_event_data", msg, msg),
            );
            return Ok(Err(errors));
        }
        let existing = existing_children
            .iter()
            .find(|c| c.context_type == "CourseSection" && c.context_id == sec.id);
        let unchanged = existing
            .is_some_and(|c| c.start_at == s.start_at && c.end_at == s.end_at);
        let can_manage = if let Some(ref mut p) = perm {
            p.ask(|pol| {
                context_grants(
                    pol,
                    ContextRef::CourseSection(sec.id),
                    Some(UserId(viewer_id)),
                    "manage_calendar",
                    None,
                )
            })
            .await?
        } else {
            false
        };
        if !(can_manage || unchanged) {
            let msg = "Invalid child event context";
            errors.insert(
                "child_event_data".into(),
                active_model_error_entry("child_event_data", msg, msg),
            );
            return Ok(Err(errors));
        }
    }
    Ok(Ok(sections_by_code))
}

/// Ports `CalendarEvent#replace_child_events` and reloads `parent` after `cache_child_event_ranges!`.
/// Returns `(reloaded_parent, inserted_children, updated_children)` in iteration order.
pub(super) async fn replace_child_events(
    pool: &canvas_db::PgPool,
    parent: &CalendarEventRow,
    viewer_id: i64,
    req_tz: &CalTz,
    specs: &[ChildEventSpec],
    sections_by_code: &HashMap<String, SectionCalRow>,
    now: NaiveDateTime,
) -> Result<(CalendarEventRow, Vec<CalendarEventRow>, Vec<CalendarEventRow>), Fallback> {
    let existing = cdb::calendar_events_by_parent_ids(pool, &[parent.id]).await?;
    let mut current_by_code: HashMap<String, Vec<CalendarEventRow>> = HashMap::new();
    for ch in existing {
        let code = ch.context_code.clone().unwrap_or_default();
        current_by_code.entry(code).or_default().push(ch);
    }
    let mut inserted = Vec::new();
    let mut updated_rows = Vec::new();

    for spec in specs {
        if let Some(mut list) = current_by_code.remove(&spec.context_code) {
            let mut ch = list.remove(0);
            if !list.is_empty() {
                current_by_code.insert(spec.context_code.clone(), list);
            }
            let dates_changed = spec.start_at != ch.start_at || spec.end_at != ch.end_at;
            let child_tz = CalTz::edited_in(ch.time_zone_edited.as_deref(), req_tz);
            ch.start_at = spec.start_at;
            ch.end_at = spec.end_at;
            if dates_changed {
                let (s, e, ad, add) =
                    apply_date_defaults(ch.start_at, ch.end_at, None, true, &child_tz);
                ch.start_at = s;
                ch.end_at = e;
                ch.all_day = ad;
                if ad == Some(true) {
                    ch.all_day_date = add;
                }
            }
            // `populate_with_parent_event`
            ch.effective_context_code = parent.context_code.clone();
            ch.title = parent.title.clone();
            ch.description = parent.description.clone();
            ch.location_name = parent.location_name.clone();
            ch.location_address = parent.location_address.clone();
            ch.important_dates = parent.important_dates;
            if ch.workflow_state == "locked" {
                ch.start_at = parent.start_at;
                ch.end_at = parent.end_at;
            }
            if ch.user_id.is_none() {
                ch.user_id = Some(viewer_id);
            }
            let saved = cdb::update_calendar_event_row(pool, &ch, now).await?;
            updated_rows.push(saved);
        } else if let Some(sec) = sections_by_code.get(&spec.context_code) {
            let (s, e, ad, add) =
                apply_date_defaults(spec.start_at, spec.end_at, None, true, req_tz);
            let saved = cdb::insert_calendar_event(
                pool,
                &NewCalendarEvent {
                    title: parent.title.as_deref(),
                    description: parent.description.as_deref(),
                    location_name: parent.location_name.as_deref(),
                    location_address: parent.location_address.as_deref(),
                    start_at: s,
                    end_at: e,
                    context_id: sec.id,
                    context_type: "CourseSection",
                    workflow_state: "active",
                    user_id: Some(viewer_id),
                    all_day: ad,
                    all_day_date: add,
                    context_code: &spec.context_code,
                    time_zone_edited: None,
                    parent_calendar_event_id: Some(parent.id),
                    effective_context_code: parent.context_code.as_deref(),
                    participants_per_appointment: None,
                    override_participants_per_appointment: None,
                    comments: None,
                    root_account_id: Some(sec.root_account_id),
                    important_dates: parent.important_dates,
                    rrule: None,
                    series_uuid: None,
                    series_head: None,
                    blackout_date: false,
                    now,
                },
            )
            .await?;
            inserted.push(saved);
        }
    }

    for leftover in current_by_code.into_values().flatten() {
        cdb::soft_delete_calendar_event(pool, leftover.id, now).await?;
    }
    cdb::cache_child_event_ranges(pool, parent.id).await?;
    let reloaded = cdb::calendar_event_by_id(pool, parent.id)
        .await?
        .unwrap_or_else(|| parent.clone());
    Ok((reloaded, inserted, updated_rows))
}

/// Rails looks up the nested conference and assigns its attributes
/// before it checks whether the viewer can create the calendar event.
pub(crate) async fn find_event_conference(
    call: &Call,
) -> Result<Option<canvas_db::groups_collab_store::WebConferenceRow>, Fallback> {
    find_conference_param(call, "calendar_event[web_conference]").await
}

/// [`find_event_conference`] for the conference hash under `key`.
pub(crate) async fn find_conference_param(
    call: &Call,
    key: &str,
) -> Result<Option<canvas_db::groups_collab_store::WebConferenceRow>, Fallback> {
    let Some(Param::Hash(fields)) = call.params.value(key) else {
        return Ok(None);
    };
    if let Some(raw) = fields.get("id").filter(|v| !matches!(v, Param::Null | Param::Bool(false))) {
        let id = api::find::find_id(&raw.ruby_to_s())?.ok_or(Fallback::NOT_FOUND)?;
        let row = cdb::web_conferences_by_ids(call.ctx.app.db.default_pool(), &[id]).await?
            .pop().ok_or(Fallback::NOT_FOUND)?;
        return Ok(Some(row));
    }
    if let Some(other) = fields.get("user_settings").filter(|v| !matches!(v, Param::Hash(_))) {
        if let Some(code) = call.params.get("calendar_event[context_code]") {
            if let Some(ctx) = ContextRef::parse(code)? {
                crate::after_write::note_context(ctx.context_type(), ctx.id());
            }
        }
        return Err(Fallback::no_method_on("symbolize_keys", other));
    }
    Ok(None)
}

async fn create_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();

    let Some(code) = call.params.get("calendar_event[context_code]") else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(ctx) = ContextRef::parse(code)? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // Load and validate context exists
    let (ctx_root_account_id, limited_ctx) = match ctx {
        ContextRef::Course(cid) => {
            let Some(c) = cdb::courses_by_ids(pool, &[cid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            if c.workflow_state == "deleted" {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "cannot create event for deleted course" }),
                )));
            }
            (Some(c.root_account_id), LimitedAccessCtx::Account(c.account_id))
        }
        ContextRef::User(uid) => {
            let Some(_u) = cdb::users_by_ids(pool, &[uid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            (Some(0), LimitedAccessCtx::User(uid))
        }
        ContextRef::Group(gid) => {
            let Some(g) = cdb::groups_by_ids(pool, &[gid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            let acct_id = if g.context_type == "Course" {
                cdb::courses_by_ids(pool, &[g.context_id])
                    .await?
                    .pop()
                    .map_or(g.root_account_id, |c| c.account_id)
            } else if g.context_type == "Account" {
                g.context_id
            } else {
                g.root_account_id
            };
            (Some(g.root_account_id), LimitedAccessCtx::Account(acct_id))
        }
        ContextRef::Account(aid) => {
            let Some(a) = cdb::account_cal_by_id(pool, aid).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            (Some(a.root_account_id), LimitedAccessCtx::Account(a.id))
        }
        ContextRef::CourseSection(sid) => {
            let Some(s) = cdb::sections_by_ids(pool, &[sid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            let acct_id = cdb::courses_by_ids(pool, &[s.course_id])
                .await?
                .pop()
                .map_or(s.root_account_id, |c| c.account_id);
            (Some(s.root_account_id), LimitedAccessCtx::Account(acct_id))
        }
        ContextRef::AppointmentGroup(_) => {
            // `Context.find_by_asset_string` only knows `Context::CONTEXT_TYPES`
            return Ok(call.error(ApiError::NotFound));
        }
    };

    if let Some(res) = check_limited_access(&call, limited_ctx).await? {
        return Ok(res);
    }
    if let Some(res) = check_restricted_file_access(&call, ctx_root_account_id.filter(|&id| id > 0)).await? {
        return Ok(res);
    }

    let user_row = cdb::users_by_ids(pool, &[viewer_id]).await?.pop();
    let root_tz = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let req_tz = CalTz::for_request(
        user_row.as_ref().and_then(|u| u.time_zone.as_deref()),
        root_tz.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )?;
    let child_specs = parse_child_event_specs(&call.params, &req_tz, call.ctx.clock.now_naive(), &[])?;
    let tz_edited_raw = call
        .params
        .get("calendar_event[time_zone_edited]")
        .map(str::to_string);
    let edited_tz = CalTz::edited_in(tz_edited_raw.as_deref(), &req_tz);
    let rrule_param = call
        .params
        .get("calendar_event[rrule]")
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);

    let description = match call.params.get("calendar_event[description]") {
        Some(d) if !d.is_empty() => Some(super::sanitize_incoming_html(&call, d).await?),
        other => other.map(str::to_string),
    };

    // Authorize :create on event context
    let mut scope = GroupScope {
        users: vec![UserId(viewer_id)],
        ..GroupScope::default()
    };
    match ctx {
        ContextRef::Course(id) => scope.courses.push(CourseId(id)),
        ContextRef::Account(id) => scope.accounts.push(AccountId(id)),
        ContextRef::User(id) => scope.users.push(UserId(id)),
        ContextRef::Group(id) => scope.groups.push(id),
        ContextRef::CourseSection(id) => scope.course_sections.push(id),
        ContextRef::AppointmentGroup(_) => {}
    }
    let mut perm = CalPerm::load(&call, &scope).await?;
    let can_create = perm
        .ask(|p| {
            let right = if matches!(ctx, ContextRef::Account(_)) {
                "manage_account_calendar_events"
            } else {
                "manage_calendar"
            };
            context_grants(p, ctx, Some(UserId(viewer_id)), right, None)
        })
        .await?;
    // `find_or_initialize_conference` runs before the event's authorization
    let conf_ctx = if has_nonempty_web_conference(&call.params) {
        // `get_calendar_context` set `@context` (the error report's)
        crate::after_write::note_context(ctx.context_type(), ctx.id());
        let ec = crate::routes::groups_collab::conf_writes::event_ctx(&call, ctx.context_type(), ctx.id()).await?;
        let present = |k: &str| call.params.get(k).is_some_and(|v| !v.trim().is_empty());
        let dates = present("calendar_event[start_at]") || present("calendar_event[end_at]");
        crate::routes::groups_collab::conf_writes::event_conference_pre_auth(&call, ec, CONF_KEY, dates, true).await?;
        Some(ec)
    } else {
        None
    };
    if !can_create {
        find_event_conference(&call).await?;
        return Ok(unauthorized(&call));
    }

    // `LinkedAttachmentHandler` runs for each saved event.
    let associations = super::plan_event_associations(
        &call,
        description.as_deref(),
        None,
        (ctx.context_type(), ctx.id()),
        ctx_root_account_id,
    )
    .await?;
    super::check_description_renders(&call, description.as_deref(), ctx.context_type(), ctx.id()).await?;

    // Duplicate options
    let dup_count = call
        .params
        .get("calendar_event[duplicate][count]")
        .map(super::ruby_to_i_underscores)
        .unwrap_or(0);
    if dup_count > 200 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "only a maximum of 200 events can be created" }),
        )));
    }

    let raw_title = call.params.get("calendar_event[title]").map(str::to_string);
    let location_name = call
        .params
        .get("calendar_event[location_name]")
        .map(str::to_string);
    let location_address = call
        .params
        .get("calendar_event[location_address]")
        .map(str::to_string);
    let comments = call
        .params
        .get("calendar_event[comments]")
        .map(str::to_string);
    let tz_edited = tz_edited_raw;
    let important_dates = call.params.boolean("calendar_event[important_dates]");
    let blackout_date = call.params.boolean("calendar_event[blackout_date]");
    let explicit_all_day = call
        .params
        .has("calendar_event[all_day]")
        .then(|| call.params.boolean("calendar_event[all_day]"));

    // Parse start_at / end_at in request timezone
    let parse_opt_ts = |key: &str| -> Result<Option<NaiveDateTime>, Fallback> {
        match call.params.get(key) {
            None | Some("") => Ok(None),
            Some(s) => Ok(crate::time_parse::ar_cast(&req_tz, s, call.ctx.clock.now_naive())),
        }
    };
    let base_start = parse_opt_ts("calendar_event[start_at]")?;
    let base_end = parse_opt_ts("calendar_event[end_at]")?;

    // Validation lengths (matching ActiveRecord validations)
    let mut val_errors = Map::new();
    if let Some(t) = raw_title.as_deref() {
        if t.chars().count() > 255 {
            val_errors.insert(
                "title".into(),
                active_model_error_entry("title", "too_long", "is too long (maximum is 255 characters)"),
            );
        }
    }
    if let Some(c) = comments.as_deref() {
        if c.chars().count() > 255 {
            val_errors.insert(
                "comments".into(),
                active_model_error_entry("comments", "too_long", "is too long (maximum is 255 characters)"),
            );
        }
    }
    let child_sections = if let Some(ref specs) = child_specs {
        if rrule_param.is_some() && !specs.is_empty() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "recurring events cannot have child events" }),
            )));
        }
        match validate_child_event_specs(&call, pool, viewer_id, ctx, &[], specs).await? {
            Ok(map) => map,
            Err(errs) => {
                for (k, v) in errs {
                    val_errors.insert(k, v);
                }
                HashMap::new()
            }
        }
    } else {
        HashMap::new()
    };
    // `find_or_initialize_conference`, then (for every event built)
    // `authorize_user_for_conference`, before the saves that validate event
    // and conference together
    // `create_event_series` passes the found conference object back through
    // `find_or_initialize_conference`, which drops it (no `merge`): no series
    // event gets one
    let conf_ctx = conf_ctx.filter(|_| rrule_param.is_none());
    let conference = match conf_ctx {
        Some(ec) => {
            use crate::routes::groups_collab::conf_writes::{self as cw, EventConference};
            match cw::prepare_event_conference(&call, ec, CONF_KEY, base_start, base_end, None, None).await? {
                EventConference::Detach => None,
                EventConference::Respond(res) => return Ok(res),
                EventConference::Invalid(errors) => {
                    // the autosaved conference's errors come before the event's own
                    return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, merge_conference_errors(&errors, val_errors, None))));
                }
                EventConference::Plan(plan) => {
                    if let Some(msg) = plan.visibility_error {
                        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, merge_conference_errors(&[], val_errors, Some(msg)))));
                    }
                    cw::event_conference_precheck(&call, ec).await?;
                    Some(plan)
                }
            }
        }
        None => None,
    };
    if !val_errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(val_errors) }),
        )));
    }

    // Plan broadcasts before any DB writes: if non-empty `child_specs` are
    // present, the parent is `hidden?` and each child section event broadcasts;
    // otherwise the parent (or series head) broadcasts `new_event_created`.
    let has_children = child_specs.as_ref().is_some_and(|s| !s.is_empty());
    let new_event = if has_children {
        None
    } else {
        plan_new_event_created(&call, ctx, viewer_id).await?
    };
    let child_callbacks = ChildCallbacks::plan(
        &call, viewer_id, child_specs.as_deref().unwrap_or_default(), &child_sections,
        &[], description.as_deref(), ctx_root_account_id,
    ).await?;

    let now = call.ctx.clock.now_naive();
    let context_code = ctx.asset_string();
    let mut created: Vec<CalendarEventRow>;
    let mut conference_syncs = Vec::new();

    if let Some(ref rr_str) = rrule_param {
        // `create_event_series`: expand RRULE in `edited_tz` (which matches
        // `params_for_create[:time_zone_edited] || @current_user.time_zone || "UTC"`).
        // `RRule::Rule.new(dtstart: nil)` floors `nil.to_i`: the epoch; and
        // `duration` needs both ends (`first_end_at - first_start_at if first_start_at && first_end_at`)
        let first_start = base_start.unwrap_or_default();
        let duration = match (base_start, base_end) {
            (Some(s), Some(e)) => e - s,
            _ => Duration::zero(),
        };
        // `tzid: time_zone_edited || @current_user.time_zone&.tzinfo&.name || "UTC"`
        let user_zone = CalTz::known_or_utc(user_row.as_ref().and_then(|u| u.time_zone.as_deref()));
        let tzid = tz_edited.as_deref().unwrap_or(&user_zone.iana);
        let dtstarts = match validate_and_expand_rrule(rr_str, first_start, tzid, RECURRING_EVENT_LIMIT, now) {
            Ok(list) => list,
            Err(RruleError::BadRequest(msg)) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": msg }),
                )));
            }
            Err(e) => {
                // `get_calendar_context` set `@context`
                crate::after_write::note_context(ctx.context_type(), ctx.id());
                return Err(e.into());
            }
        };
        if dtstarts.is_empty() {
            crate::after_write::note_context(ctx.context_type(), ctx.id());
            return Err(Fallback::nil_method("[]="));
        }
        let series_uuid = generate_uuid_v4();
        let title_str = raw_title
            .clone()
            .unwrap_or_else(|| format!("{} Event", ctx.context_type()));
        // `create_event_series` calls `get_all_pertinent_contexts` -> `Course.require_assignment_groups`
        // and sets `@context_enrollment` -> `update_last_activity_at`.
        if let ContextRef::Course(cid) = ctx {
            if cdb::course_ids_with_any_assignment_group(pool, &[cid]).await?.is_empty() {
                cdb::create_default_assignment_group(
                    pool,
                    cid,
                    ctx_root_account_id.unwrap_or(call.ctx.domain_root_account.id),
                    now,
                )
                .await?;
                let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, cid)
                    .await
                    .map_err(Fallback::after_write)?;
                canvas_db::grade_calculator::recompute_final_score(pool, &students, cid, now, Default::default())
                    .await
                    .map_err(Fallback::after_write)?;
            }
            if let Some(enr) = canvas_db::recent_activity::find_context_enrollment(pool, cid, viewer_id)
                .await
                .map_err(Fallback::after_write)?
            {
                let _ = canvas_db::recent_activity::record(pool, &enr, now).await;
            }
        }
        created = Vec::with_capacity(dtstarts.len());
        for (i, dts) in dtstarts.into_iter().enumerate() {
            let s0 = Some(dts);
            let e0 = Some(dts + duration);
            let (start_at, end_at, all_day, all_day_date) =
                apply_date_defaults(s0, e0, explicit_all_day, true, &edited_tz);
            let row = cdb::insert_calendar_event(
                pool,
                &NewCalendarEvent {
                    title: Some(&title_str),
                    description: description.as_deref(),
                    location_name: location_name.as_deref(),
                    location_address: location_address.as_deref(),
                    start_at,
                    end_at,
                    context_id: ctx.id(),
                    context_type: ctx.context_type(),
                    workflow_state: "active",
                    user_id: Some(viewer_id),
                    all_day,
                    all_day_date,
                    context_code: &context_code,
                    time_zone_edited: tz_edited.as_deref(),
                    parent_calendar_event_id: None,
                    effective_context_code: None,
                    participants_per_appointment: None,
                    override_participants_per_appointment: None,
                    comments: comments.as_deref(),
                    root_account_id: ctx_root_account_id,
                    important_dates,
                    rrule: Some(rr_str.as_str()),
                    series_uuid: Some(&series_uuid),
                    series_head: (i == 0).then_some(true),
                    blackout_date,
                    now,
                },
            )
            .await?;
            // `broadcast_notifications` runs in the event's after_save: only the
            // series head (`!series_tail?`) broadcasts `new_event_created`.
            if i == 0 {
                if let Some(b) = &new_event {
                    b.send(&call, &row, now).await.map_err(Fallback::after_write)?;
                }
            }
            associations.apply(&crate::user_content::Req::from(&call), row.id).await?;
            created.push(row);
        }
    } else {
        // write-safety-reset: the series branch above is the other arm
        let dup_interval = call
            .params
            .get("calendar_event[duplicate][interval]")
            .map(super::ruby_to_i_underscores)
            .unwrap_or(1);
        let dup_append = call
            .params
            .boolean("calendar_event[duplicate][append_iterator]");
        let dup_freq = call
            .params
            .get("calendar_event[duplicate][frequency]")
            .unwrap_or("weekly");

        let total_count = if dup_count > 0 { dup_count + 1 } else { 1 };
        if dup_count > 0 {
            // `create_event_and_duplicates` -> `duplicate` calls `get_all_pertinent_contexts`
            // -> `Course.require_assignment_groups` and sets `@context_enrollment` -> `update_last_activity_at`.
            if let ContextRef::Course(cid) = ctx {
                if cdb::course_ids_with_any_assignment_group(pool, &[cid]).await?.is_empty() {
                    cdb::create_default_assignment_group(
                        pool,
                        cid,
                        ctx_root_account_id.unwrap_or(call.ctx.domain_root_account.id),
                        now,
                    )
                    .await?;
                    let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, cid)
                        .await
                        .map_err(Fallback::after_write)?;
                    canvas_db::grade_calculator::recompute_final_score(pool, &students, cid, now, Default::default())
                        .await
                        .map_err(Fallback::after_write)?;
                }
                if let Some(enr) = canvas_db::recent_activity::find_context_enrollment(pool, cid, viewer_id)
                    .await
                    .map_err(Fallback::after_write)?
                {
                    let _ = canvas_db::recent_activity::record(pool, &enr, now).await;
                }
            }
        }
        created = Vec::with_capacity(total_count as usize);

        let shift_dup = |t: NaiveDateTime, steps: i64| -> NaiveDateTime {
            if steps == 0 {
                return t;
            }
            match dup_freq {
                "monthly" => {
                    let local = req_tz.utc_to_local(t);
                    let shifted = if steps > 0 {
                        local
                            .checked_add_months(chrono::Months::new(steps as u32))
                            .unwrap_or(local)
                    } else {
                        local
                            .checked_sub_months(chrono::Months::new(steps.unsigned_abs() as u32))
                            .unwrap_or(local)
                    };
                    req_tz.local_to_utc(shifted)
                }
                "daily" => t + Duration::days(steps),
                _ => t + Duration::weeks(steps),
            }
        };

        for i in 0..total_count {
            let steps = if dup_count > 0 { dup_interval * i } else { 0 };
            let title_str = if dup_count > 0 && dup_append {
                format!("{} {}", raw_title.as_deref().unwrap_or(""), i + 1)
            } else {
                raw_title
                    .clone()
                    .unwrap_or_else(|| format!("{} Event", ctx.context_type()))
            };
            let s0 = base_start.map(|t| shift_dup(t, steps));
            let e0 = base_end.map(|t| shift_dup(t, steps));
            let (start_at, end_at, all_day, all_day_date) =
                apply_date_defaults(s0, e0, explicit_all_day, true, &edited_tz);

            let mut conf_sync = None;
            if let Some(plan) = &conference {
                let id = crate::routes::groups_collab::conf_writes::save_event_conference_at(&call, plan, (dup_count > 0).then_some(start_at)).await.map_err(Fallback::after_write)?;
                conf_sync = Some(ConfSync {
                    id,
                    loaded: plan.loaded(),
                    moved_to: plan.moved_to(),
                    users: Some(Vec::new()),
                    synced: false,
                    built: plan.is_new(),
                    before: None,
                });
            }
            let mut row = cdb::insert_calendar_event(
                pool,
                &NewCalendarEvent {
                    title: Some(&title_str),
                    description: description.as_deref(),
                    location_name: location_name.as_deref(),
                    location_address: location_address.as_deref(),
                    start_at,
                    end_at,
                    context_id: ctx.id(),
                    context_type: ctx.context_type(),
                    workflow_state: "active",
                    user_id: Some(viewer_id),
                    all_day,
                    all_day_date,
                    context_code: &context_code,
                    time_zone_edited: tz_edited.as_deref(),
                    parent_calendar_event_id: None,
                    effective_context_code: None,
                    participants_per_appointment: None,
                    override_participants_per_appointment: None,
                    comments: comments.as_deref(),
                    root_account_id: ctx_root_account_id,
                    important_dates,
                    rrule: None,
                    series_uuid: None,
                    series_head: None,
                    blackout_date,
                    now,
                },
            )
            .await?;
            if let Some(cs) = conf_sync.as_mut() {
                cdb::set_calendar_event_web_conference(pool, row.id, Some(cs.id)).await?;
                row.web_conference_id = Some(cs.id);
                // children (`replace_child_events`) save before the parent's `sync_conference`
                if !child_specs.as_ref().is_some_and(|c| !c.is_empty()) {
                    cs.sync(&call, &row).await?;
                }
            }
            // A preceding copy may have created the recipients' default
            // notification policies. Use their persisted IDs for later copies.
            let refreshed;
            let broadcast = if i > 0 && new_event.is_some() {
                refreshed = plan_new_event_created(&call, ctx, viewer_id).await.map_err(Fallback::after_write)?;
                &refreshed
            } else {
                &new_event
            };
            if let Some(b) = broadcast {
                b.send(&call, &row, now).await.map_err(Fallback::after_write)?;
            }
            associations.apply(&crate::user_content::Req::from(&call), row.id).await?;
            if let Some(ref specs) = child_specs {
                let shifted: Vec<ChildEventSpec> = if steps == 0 {
                    specs.clone()
                } else {
                    specs
                        .iter()
                        .map(|sp| ChildEventSpec {
                            context_code: sp.context_code.clone(),
                            start_at: sp.start_at.map(|t| shift_dup(t, steps)),
                            end_at: sp.end_at.map(|t| shift_dup(t, steps)),
                        })
                        .collect()
                };
                let (reloaded, inserted_children, _) = replace_child_events(
                    pool,
                    &row,
                    viewer_id,
                    &req_tz,
                    &shifted,
                    &child_sections,
                    now,
                )
                .await.map_err(Fallback::after_write)?;
                row = reloaded;
                // each child copies the parent's `web_conference` and syncs it
                // after it saves, then the parent's own `sync_conference`
                if let Some(cs) = conf_sync.as_mut() {
                    for child in &inserted_children {
                        cdb::set_calendar_event_web_conference(pool, child.id, Some(cs.id)).await?;
                        cs.sync(&call, child).await?;
                    }
                    cs.reload(&call).await?;
                    cs.sync_changes(&call, None, None).await?;
                }
                child_callbacks.apply(&call, &inserted_children, &[]).await?;
            }
            if let Some(sync) = conf_sync {
                conference_syncs.push(sync);
            }
            created.push(row);
        }
    }
    cdb::touch_context(pool, ctx.context_type(), ctx.id(), now).await?;

    let original = created.remove(0);
    let includes = compute_includes(&call, Some(&["web_conference", "series_natural_language"]));
    let excludes = param_strings(&call.params, "excludes");
    let mut all_for_render = vec![original.clone()];
    all_for_render.extend(created.iter().cloned());
    let (data, mut perm) =
        load_render_data(&call, &all_for_render, &[], Some(viewer_id), &includes).await.map_err(Fallback::after_write)?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let body = perm
        .ask(|p| {
            calendar_event_json(
                &original,
                &data,
                p,
                Some(viewer_id),
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: &includes,
                    excludes: &excludes,
                    duplicates: Some(&created),
                    ..EventJsonOpts::default()
                },
            )
        })
        .await??;
    let mut body = body;
    for (i, sync) in conference_syncs.iter().enumerate() {
        let event = if i == 0 { &mut body } else { &mut body["duplicates"][i - 1]["calendar_event"] };
        sync.patch_json(event);
    }
    Ok(call.enc.render(StatusCode::CREATED, body))
}

/// Applies `CalendarEvent#populate_missing_dates` and `populate_all_day_flag` in `edited_tz`.
pub(crate) fn apply_date_defaults(
    raw_start: Option<NaiveDateTime>,
    raw_end: Option<NaiveDateTime>,
    explicit_all_day: Option<bool>,
    dates_changed: bool,
    edited_tz: &CalTz,
) -> (Option<NaiveDateTime>, Option<NaiveDateTime>, Option<bool>, Option<NaiveDate>) {
    let mut start = raw_start.or(raw_end);
    let mut end = raw_end.or(start);
    if let (Some(s), Some(e)) = (start, end) {
        if e < s {
            end = Some(s);
        }
    }
    let mut all_day: Option<bool> = explicit_all_day;
    let mut all_day_date: Option<NaiveDate> = None;

    if explicit_all_day == Some(true) {
        start = start.map(|t| edited_tz.beginning_of_day_utc(edited_tz.utc_to_local(t).date()));
        end = end.map(|t| edited_tz.beginning_of_day_utc(edited_tz.utc_to_local(t).date()));
    } else if dates_changed {
        let is_midnight = start.is_some()
            && start == end
            && start.is_some_and(|t| {
                let loc = edited_tz.utc_to_local(t);
                loc.hour() == 0 && loc.minute() == 0
            });
        // `self.start_at && ...` is nil without a start, and a nil that stays nil isn't a change
        all_day = if start.is_some() { Some(is_midnight) } else { explicit_all_day };
    }

    if all_day == Some(true) {
        start = start.map(|t| edited_tz.beginning_of_day_utc(edited_tz.utc_to_local(t).date()));
        end = end.map(|t| edited_tz.beginning_of_day_utc(edited_tz.utc_to_local(t).date()));
        all_day_date = start.map(|t| edited_tz.utc_to_local(t).date());
    }
    (start, end, all_day, all_day_date)
}

// ============================================================================
// update
// ============================================================================

/// `new_event_created` for a created course event, planned before its writes:
/// every saved event (duplicates too) broadcasts to the same recipients.
pub(super) struct NewEventBroadcast {
    n: canvas_db::notify_store::Notification,
    plan: canvas_db::notify_store::Plan,
    zones: crate::notifications::Zones,
    root_account_id: Option<i64>,
    ctx: BroadcastCtx,
}

impl NewEventBroadcast {
    pub(super) async fn send(&self, call: &Call, row: &cdb::CalendarEventRow, now: NaiveDateTime) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let base = crate::notifications::base_url(&call.ctx);
        // `<% if asset.series_uuid %>`: the line is there, blank when the
        // helper rescues to nil
        let rrule_nl = row
            .series_uuid
            .as_ref()
            .map(|_| row.rrule.as_deref().and_then(super::json::rrule_to_natural_language).unwrap_or_default());
        let rendered = self.zones.render(&self.plan, || {
            let mut r = crate::notifications::new_event_created_with_rrule(
                &base,
                &self.ctx.path,
                &self.ctx.name,
                row.id,
                row.title.as_deref().unwrap_or(""),
                row.start_at,
                row.end_at,
                rrule_nl.as_deref(),
                now,
            );
            r.from_name = Some(self.ctx.from_name.clone());
            r
        });
        canvas_db::notify_store::write(pool, &self.n, &self.plan, "CalendarEvent", row.id, self.root_account_id, &rendered, now)
            .await?;
        Ok(())
    }
}

/// The context an event broadcast is about: its path, name, `from_name`, and
/// `participants(include_observers: true)`.
pub(super) struct BroadcastCtx {
    path: String,
    name: String,
    from_name: String,
    root_account_id: Option<i64>,
    participants: Vec<i64>,
}

/// `context.available?` and `participants(include_observers: true)` for a
/// course, group, course section, or user event; `Ok(None)` when the context
/// isn't available or doesn't broadcast.
async fn broadcast_ctx(call: &Call, ctx: ContextRef) -> Result<Option<BroadcastCtx>, Fallback> {
    use canvas_db::notify_store as ns;
    let pool = call.ctx.app.db.default_pool();
    match ctx {
        ContextRef::Course(course_id) => {
            if !ns::course_available(pool, course_id).await? {
                return Ok(None);
            }
            let name = ns::names(pool, "courses", &[course_id]).await?.pop().unwrap_or_default();
            Ok(Some(BroadcastCtx {
                path: format!("/courses/{course_id}"),
                from_name: name.clone(),
                name,
                root_account_id: Some(ns::course_root_account_id(pool, course_id).await?),
                participants: ns::course_participants_with_observers_by_date(pool, course_id).await?,
            }))
        }
        ContextRef::Group(group_id) => {
            let Some(g) = ns::group_facts(pool, group_id).await? else { return Ok(None) };
            if !g.available {
                return Ok(None);
            }
            Ok(Some(BroadcastCtx {
                path: format!("/groups/{group_id}"),
                participants: ns::group_participants_with_observers(pool, group_id, g.course_id).await?,
                from_name: g.name.clone(),
                name: g.name,
                root_account_id: Some(g.root_account_id),
            }))
        }
        ContextRef::CourseSection(section_id) => {
            let Some(s) = ns::section_facts(pool, section_id).await? else { return Ok(None) };
            if !s.available {
                return Ok(None);
            }
            // `CourseSection` is not `is_a_context?`, so `Message#infer_from_name`
            // falls through to `outgoing_email_default_name_for_messages`.
            let from_name = crate::notifications::outgoing_email_default_name(pool, s.root_account_id).await?;
            Ok(Some(BroadcastCtx {
                path: format!("/course_sections/{section_id}"),
                participants: ns::section_participants_with_observers_by_date(pool, section_id, s.course_id).await?,
                name: s.name,
                from_name,
                root_account_id: Some(s.root_account_id),
            }))
        }
        ContextRef::User(user_id) => {
            let name = ns::names(pool, "users", &[user_id]).await?.pop().unwrap_or_default();
            Ok(Some(BroadcastCtx {
                path: format!("/users/{user_id}"),
                from_name: name.clone(),
                name,
                root_account_id: None,
                participants: vec![user_id],
            }))
        }
        ContextRef::Account(_) | ContextRef::AppointmentGroup(_) => Ok(None),
    }
}

/// Plans `new_event_created` for a single context `ctx` without inspecting
/// `calendar_event[child_event_data]` (used directly for child section events).
async fn plan_new_event_for_ctx(call: &Call, ctx: ContextRef, viewer: i64) -> Result<Option<NewEventBroadcast>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match ctx {
        ContextRef::Account(_) | ContextRef::AppointmentGroup(_) => return Ok(None),
        // `participants` is `[context]`, and the creator is removed
        ContextRef::User(uid) if uid == viewer => return Ok(None),
        _ => {}
    }
    if !cdb::has_any_notification(pool, &["New Event Created"]).await? {
        return Ok(None);
    }
    let Some(mut bc) = broadcast_ctx(call, ctx).await? else { return Ok(None) };
    bc.participants.retain(|u| *u != viewer);
    let root_account_id = bc.root_account_id;
    let Some((n, plan)) = crate::notifications::plan(pool, "New Event Created", &bc.participants, root_account_id.unwrap_or(0)).await? else {
        return Ok(None);
    };
    let recipients: Vec<i64> = plan.deliveries.iter().map(|d| d.user_id).collect();
    let zones = crate::notifications::Zones::load(pool, &recipients, root_account_id.unwrap_or(0)).await?;
    Ok(Some(NewEventBroadcast { n, plan, zones, root_account_id, ctx: bc }))
}

/// `CalendarEvent`'s `new_event_created` policy for `create`: to
/// `participants(include_observers: true) - [@updating_user]` while the
/// context is available.
pub(super) async fn plan_new_event_created(call: &Call, ctx: ContextRef, viewer: i64) -> Result<Option<NewEventBroadcast>, Fallback> {
    plan_new_event_for_ctx(call, ctx, viewer).await
}

/// `event_date_changed` for an update, planned before its writes: the event
/// whose save broadcasts (the series head under `which=all`, else the event
/// itself; none under `which=one` in a series unless converting to single).
pub(crate) struct DateChangedBroadcast {
    n: canvas_db::notify_store::Notification,
    plan: canvas_db::notify_store::Plan,
    zones: crate::notifications::Zones,
    root_account_id: Option<i64>,
    ctx: BroadcastCtx,
    head_id: i64,
    old: (Option<chrono::NaiveDateTime>, Option<chrono::NaiveDateTime>),
}

impl DateChangedBroadcast {
    /// Sends once the update has saved, when the head's dates moved.
    pub(crate) async fn send(&self, ctx: &crate::ctx::Ctx) -> Result<(), Fallback> {
        let pool = ctx.app.db.default_pool();
        let now = ctx.clock.now_naive();
        let Some(head) = cdb::calendar_event_by_id(pool, self.head_id).await? else { return Ok(()) };
        if (head.start_at, head.end_at) == self.old || head.workflow_state != "active" {
            return Ok(());
        }
        let base = crate::notifications::base_url(ctx);
        let rendered = self.zones.render(&self.plan, || {
            let mut r = crate::notifications::event_date_changed(
                &base,
                &self.ctx.path,
                &self.ctx.name,
                head.id,
                head.title.as_deref().unwrap_or(""),
                head.start_at,
                head.end_at,
                now,
            );
            r.from_name = Some(self.ctx.from_name.clone());
            r
        });
        canvas_db::notify_store::write(pool, &self.n, &self.plan, "CalendarEvent", head.id, self.root_account_id, &rendered, now)
            .await?;
        Ok(())
    }
}

/// Conference saves leave `@updating_user` unset, so the person who
/// changed the conference also receives the event notification.
pub(crate) async fn plan_date_changed_for_event(
    call: &Call,
    event: &cdb::CalendarEventRow,
    updating_user: Option<i64>,
) -> Result<Option<DateChangedBroadcast>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if event.workflow_state != "active" {
        return Ok(None);
    }
    let ctx = match event.context_type.as_str() {
        "Course" => ContextRef::Course(event.context_id),
        "Group" => ContextRef::Group(event.context_id),
        "CourseSection" => ContextRef::CourseSection(event.context_id),
        "User" if Some(event.context_id) != updating_user => ContextRef::User(event.context_id),
        _ => return Ok(None),
    };
    let Some(mut bc) = broadcast_ctx(call, ctx).await? else { return Ok(None) };
    bc.participants.retain(|u| Some(*u) != updating_user);
    let root_account_id = bc.root_account_id;
    let Some((n, plan)) = crate::notifications::plan(pool, "Event Date Changed", &bc.participants, root_account_id.unwrap_or(0)).await? else {
        return Ok(None);
    };
    let recipients: Vec<i64> = plan.deliveries.iter().map(|d| d.user_id).collect();
    let zones = crate::notifications::Zones::load(pool, &recipients, root_account_id.unwrap_or(0)).await?;
    Ok(Some(DateChangedBroadcast {
        n,
        plan,
        zones,
        root_account_id,
        ctx: bc,
        head_id: event.id,
        old: (event.start_at, event.end_at),
    }))
}

pub(super) async fn plan_event_date_changed(call: &Call, raw_id: &str) -> Result<Option<DateChangedBroadcast>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let dates = ["start_at", "end_at", "all_day", "rrule"].iter().any(|k| call.params.has(&format!("calendar_event[{k}]")));
    if !dates || !cdb::has_any_notification(pool, &["Event Date Changed"]).await? {
        return Ok(None);
    }
    let Some(viewer) = call.ctx.login.as_ref().map(|l| l.user.id) else { return Ok(None) };
    let Ok(id) = parse_id(raw_id) else { return Ok(None) };
    let Some(event) = cdb::calendar_event_by_id(pool, id).await? else { return Ok(None) };
    // `!appointment_group && !account`; a user's own event has no one else to tell
    if matches!(event.context_type.as_str(), "AppointmentGroup" | "Account")
        || (event.context_type == "User" && event.context_id == viewer)
    {
        return Ok(None);
    }
    let change_to_single = event.series_uuid.is_some()
        && call.params.has("calendar_event[rrule]")
        && call.params.get("calendar_event[rrule]").map(str::trim).unwrap_or("").is_empty();
    let head = match (&event.series_uuid, call.params.get("which").unwrap_or("one")) {
        (None, _) => event.clone(),
        (Some(_), _) if change_to_single => event.clone(),
        (Some(_), "one") => return Ok(None),
        // `update_all` lands on the series head; none, no broadcast
        (Some(uuid), "all") => {
            let head = match canvas_db::notify_store::series_head_id(pool, uuid).await? {
                Some(h) => cdb::calendar_event_by_id(pool, h).await?,
                None => None,
            };
            let Some(head) = head else { return Ok(None) };
            head
        }
        // `which=following`: the target event heads the series it updates
        // (a new series when it wasn't the head and its dates moved or rrule changed)
        (Some(_), "following") => event.clone(),
        // an invalid `which` is refused before any save
        _ => return Ok(None),
    };
    // `changed_in_state(:active, ...)`, `!hidden?`, `context.available?`
    if head.workflow_state != "active" || !cdb::calendar_events_by_parent_ids(pool, &[head.id]).await?.is_empty() {
        return Ok(None);
    }
    plan_date_changed_for_event(call, &head, Some(viewer)).await
}

async fn update_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    let pending = plan_event_date_changed(&call, &raw_id).await?;
    let ctx = call.ctx.clone();
    let res = update_action_inner(call, raw_id, lang).await?;
    if let Some(b) = pending {
        if res.status() == StatusCode::OK {
            b.send(&ctx).await?;
        }
    }
    Ok(res)
}

/// Context.find_by_asset_string for calendar moves. Personal calendars
/// use zero here, as CalendarEvent resolves their account separately.
async fn event_context_root(pool: &canvas_db::PgPool, ctx: ContextRef) -> Result<Option<i64>, Fallback> {
    Ok(match ctx {
        ContextRef::Course(id) => cdb::courses_by_ids(pool, &[id]).await?.pop().map(|c| c.root_account_id),
        ContextRef::User(id) => cdb::users_by_ids(pool, &[id]).await?.pop().map(|_| 0),
        ContextRef::Group(id) => cdb::groups_by_ids(pool, &[id]).await?.pop().map(|g| g.root_account_id),
        ContextRef::Account(id) => cdb::account_cal_by_id(pool, id).await?.map(|a| a.root_account_id),
        ContextRef::CourseSection(id) => cdb::sections_by_ids(pool, &[id]).await?.pop().map(|s| s.root_account_id),
        ContextRef::AppointmentGroup(_) => None,
    })
}

async fn update_action_inner(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access(&call, LimitedAccessCtx::None).await? {
        return Ok(res);
    }
    if let Some(rest) = raw_id.strip_prefix("assignment_") {
        // update: `@event.update(due_at: params[:calendar_event][:start_at])`
        let aid = parse_id(rest)?;
        let pool = call.ctx.app.db.default_pool();
        let Some(stub) = cdb::calendar_assignment_by_id(pool, aid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        // Assignment.find uses Assignment's STI scope, excluding SubAssignment.
        if stub.parent_assignment_id.is_some() {
            return Ok(call.error(ApiError::NotFound));
        }
        // render once first: falling back after the write would make Rails write again
        let preview = assignments_cal::show_assignment_event(&call, &raw_id, viewer_id, "update").await?;
        if !preview.status().is_success() {
            return Ok(preview);
        }
        if let Some(code) = call.params.get("calendar_event[context_code]") {
            let Some(ctx) = ContextRef::parse(code)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            if ctx != ContextRef::Course(stub.context_id) {
                if event_context_root(pool, ctx).await?.is_none() {
                    return Ok(call.error(ApiError::NotFound));
                }
                // The shared move guard calls a CalendarEvent method on the Assignment.
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'parent_calendar_event_id' for an instance of Assignment".into(),
                ));
            }
        }
        let due = call.params.get("calendar_event[start_at]").unwrap_or("");
        let sub = Call {
            ctx: call.ctx.clone(),
            params: crate::api::Params::from_query(&format!(
                "assignment%5Bdue_at%5D={}",
                crate::api::params::cgi_escape(due)
            )),
            enc: call.enc,
            origin: call.origin.clone(),
        };
        let res = crate::routes::assignments::api_crud::update_for_calendar(sub, stub.context_id, aid).await?;
        if !res.status().is_success() {
            return Ok(res);
        }
        return assignments_cal::show_assignment_event(&call, &raw_id, viewer_id, "read")
            .await
            .map_err(Fallback::after_write);
    }
    // write-safety-reset: the assignment branch above returns
    let pool = call.ctx.app.db.default_pool();

    let id = parse_id(&raw_id)?;
    let Some(mut event) = cdb::calendar_event_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `web_conference` params, or an event whose conference `sync_conference` saves
    // the calendar UI sends a blank `web_conference` (and its own context code
    // and an empty rrule) with every edit
    let conference_param = call.params.value("calendar_event[web_conference]").is_some()
        && (has_nonempty_web_conference(&call.params) || event.web_conference_id.is_some());
    let orig_event = event.clone();
    let (orig_title, orig_start) = (event.title.clone(), event.start_at);
    let sanitized_desc: Option<Option<String>> = match call.params.value("calendar_event[description]") {
        None => None,
        Some(Param::Null) => Some(None),
        Some(v) => match v.text() {
            None => Some(None),
            Some(d) if d.is_empty() => Some(Some(String::new())),
            Some(d) => Some(Some(super::sanitize_incoming_html(&call, d).await?)),
        },
    };
    let user_row = cdb::users_by_ids(pool, &[viewer_id]).await?.pop();
    let root_tz = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let req_tz = CalTz::for_request(
        user_row.as_ref().and_then(|u| u.time_zone.as_deref()),
        root_tz.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )?;
    let tz_edited_val = call
        .params
        .get("calendar_event[time_zone_edited]")
        .map(str::to_string)
        .or_else(|| event.time_zone_edited.clone());
    let edited_tz = CalTz::edited_in(tz_edited_val.as_deref(), &req_tz);

    let includes = compute_includes(&call, Some(&["web_conference"]));
    let (data, mut perm) =
        load_render_data(&call, &[event.clone()], &[], Some(viewer_id), &includes).await?;
    let can_update = perm
        .ask(|p| {
            let parent = event
                .parent_calendar_event_id
                .and_then(|pid| data.parent_events.get(&pid));
            let has_children = data.child_events.get(&event.id).is_some_and(|v| !v.is_empty());
            let ag_r = if event.context_type == "AppointmentGroup" {
                data.ag_rights.get(&event.context_id)
            } else {
                None
            };
            calendar_event_grants(p, &event, parent, has_children, Some(UserId(viewer_id)), "update", ag_r)
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    let orig_ctx = ContextRef::from_type_id(&event.context_type, event.context_id);
    let mut moved_ctx: Option<(ContextRef, Option<i64>)> = None;

    // Moving context_code (runs before series dispatch in Rails)
    if let Some(raw_cc) = call.params.value("calendar_event[context_code]") {
        if !matches!(raw_cc, Param::Null) {
            let new_code = raw_cc.text().unwrap_or("");
            let Some(new_ctx) = ContextRef::parse(new_code)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let Some(root) = event_context_root(pool, new_ctx).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let new_root = Some(root);
            let moving = orig_ctx != Some(new_ctx);
            if moving {
                if event.context_type == "AppointmentGroup" {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Cannot move Scheduler appointments between calendars" }),
                    )));
                }
                let has_children = data.child_events.get(&event.id).is_some_and(|v| !v.is_empty());
                if event.parent_calendar_event_id.is_some()
                    || has_children
                    || event.effective_context_code.as_deref().is_some_and(|s| !s.is_empty())
                {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Cannot move events with section-specific times between calendars" }),
                    )));
                }
            }
            let mut move_scope = GroupScope {
                users: vec![UserId(viewer_id)],
                ..GroupScope::default()
            };
            match new_ctx {
                ContextRef::Course(id) => move_scope.courses.push(CourseId(id)),
                ContextRef::Account(id) => move_scope.accounts.push(AccountId(id)),
                ContextRef::User(id) => move_scope.users.push(UserId(id)),
                ContextRef::Group(id) => move_scope.groups.push(id),
                ContextRef::CourseSection(id) => move_scope.course_sections.push(id),
                ContextRef::AppointmentGroup(_) => {}
            }
            let mut mperm = CalPerm::load(&call, &move_scope).await?;
            let can_create_dest = mperm
                .ask(|p| {
                    let right = if matches!(new_ctx, ContextRef::Account(_)) {
                        "manage_account_calendar_events"
                    } else {
                        "manage_calendar"
                    };
                    context_grants(p, new_ctx, Some(UserId(viewer_id)), right, None)
                })
                .await?;
            if !can_create_dest {
                return Ok(unauthorized(&call));
            }
            if moving {
                event.context_type = new_ctx.context_type().into();
                event.context_id = new_ctx.id();
                event.context_code = Some(new_ctx.asset_string());
                moved_ctx = Some((new_ctx, new_root));
            }
        }
    }

    if event.context_type == "AppointmentGroup" {
        // `data.ags` has every appointment group row, deleted ones too: no
        // row means `context` is nil
        let ag = data.ags.get(&event.context_id).ok_or_else(|| Fallback::nil_method("grants_right?"))?;
        if let Some(v) = call.params.value("calendar_event[participants_per_appointment]") {
            let limit = match v {
                Param::Null => None,
                _ => match crate::api::raised::ar_integer(v) {
                    None => None,
                    Some(n) => Some(crate::api::raised::int4(n).map_err(crate::api::raised::before_write)?),
                },
            };
            // participants_per_appointment=: the group's own limit clears an
            // override, compared before casting, so a form string never matches
            let raw_matches = match v {
                Param::Null => ag.participants_per_appointment.is_none(),
                Param::Num(_) => limit == ag.participants_per_appointment,
                _ => false,
            };
            if raw_matches && event.override_participants_per_appointment == Some(true) {
                event.override_participants_per_appointment = Some(false);
                event.participants_per_appointment = None;
            } else {
                event.participants_per_appointment = limit;
                event.override_participants_per_appointment = Some(true);
            }
        }
        // populate_appointment_group_defaults
        let codes: Vec<&str> = data
            .ag_contexts
            .get(&ag.id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter_map(|c| c.context_code.as_deref())
            .collect();
        event.effective_context_code = Some(codes.join(","));
    }

    // `find_or_initialize_conference(@event.context, ...)` and
    // `authorize_user_for_conference`, in the (moved) event's context
    use crate::routes::groups_collab::conf_writes::{self as cw, EventConference};
    let mut conference_errors: Option<(Vec<(&'static str, &'static str, &'static str)>, Option<&'static str>)> = None;
    let conference: Option<EventConference> = if conference_param {
        let parse = |name: &str| -> Result<Option<NaiveDateTime>, Fallback> {
            match call.params.get(name).filter(|s| !s.is_empty()) {
                None => Ok(None),
                Some(s) => Ok(crate::time_parse::ar_cast(&req_tz, s, call.ctx.clock.now_naive())),
            }
        };
        let (s0, e0) = (parse("calendar_event[start_at]")?, parse("calendar_event[end_at]")?);
        let ec = cw::event_ctx(&call, &event.context_type, event.context_id).await?;
        match cw::prepare_event_conference(&call, ec, CONF_KEY, s0, e0, orig_event.web_conference_id, Some(raw_id.as_str())).await? {
            EventConference::Respond(res) => return Ok(res),
            EventConference::Invalid(errors) => {
                conference_errors = Some((errors, None));
                None
            }
            EventConference::Plan(plan) if plan.visibility_error.is_some() => {
                conference_errors = Some((Vec::new(), plan.visibility_error));
                None
            }
            other => Some(other),
        }
    } else {
        None
    };
    // a child event's `populate_with_parent_event` (before_save, after the
    // conference's autosave) assigns the parent's conference
    let parent_conf: Option<Option<i64>> = event
        .parent_calendar_event_id
        .map(|pid| data.parent_events.get(&pid).and_then(|p| p.web_conference_id));
    // the conference `sync_conference` saves: its context and loaded class
    let attached = match parent_conf {
        Some(Some(id)) => Some(cw::attached_conference(&call, id).await?),
        Some(None) => None,
        None => match &conference {
            Some(EventConference::Plan(plan)) => Some((plan.conference_ctx(), plan.loaded())),
            Some(_) => None,
            None => match event.web_conference_id {
                Some(id) => Some(cw::attached_conference(&call, id).await?),
                None => None,
            },
        },
    };
    if let Some((ec, _)) = attached {
        cw::event_conference_precheck(&call, ec).await?;
    }

    let remove_child_events = call.params.boolean("calendar_event[remove_child_events]");
    let child_specs = parse_child_event_specs(
        &call.params, &req_tz, call.ctx.clock.now_naive(),
        data.child_events.get(&event.id).map(Vec::as_slice).unwrap_or_default(),
    )?;

    // Series update branch (`update_from_series` & single-to-series conversion)
    let param_rrule_present = call.params.has("calendar_event[rrule]");
    let param_rrule_nonempty = call
        .params
        .get("calendar_event[rrule]")
        .is_some_and(|s| !s.trim().is_empty());
    let associations = match &sanitized_desc {
        Some(Some(d)) if event.description.as_deref() != Some(d.as_str()) => Some(
            super::plan_event_associations(
                &call,
                Some(d),
                Some(event.id),
                (event.context_type.as_str(), event.context_id),
                event.root_account_id,
            )
            .await?,
        ),
        _ => None,
    };
    if let Some(Some(d)) = &sanitized_desc {
        super::check_description_renders(&call, Some(d), &event.context_type, event.context_id).await?;
    }

    if event.series_uuid.is_some() || param_rrule_nonempty {
        if child_specs.as_ref().is_some_and(|v| !v.is_empty()) {
            let converting = event.series_uuid.is_none();
            let which = if converting {
                "all"
            } else {
                call.params.get("which").unwrap_or("one")
            };
            if which != "one" || converting {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "recurring events cannot have child events" }),
                )));
            }
        }
        return update_series_event(
            &call,
            event,
            viewer_id,
            &req_tz,
            &CalTz::known_or_utc(user_row.as_ref().and_then(|u| u.time_zone.as_deref())),
            &edited_tz,
            param_rrule_present,
            moved_ctx,
            orig_ctx,
            remove_child_events,
            child_specs,
            data.child_events.get(&id).map(Vec::as_slice).unwrap_or_default(),
            match &conference {
                Some(EventConference::Plan(plan)) => Some(SeriesConference::Attach(plan)),
                Some(EventConference::Detach) => Some(SeriesConference::Detach),
                _ => None,
            },
            conference_errors.is_some(),
            sanitized_desc.as_ref(),
        )
        .await;
    }

    apply_mutable_non_date_fields(&call, &mut event, sanitized_desc.as_ref());

    let old_start = event.start_at;
    let old_end = event.end_at;
    if let Some(v) = call.params.value("calendar_event[start_at]") {
        event.start_at = v.text().and_then(|s| crate::time_parse::ar_cast(&req_tz, s, call.ctx.clock.now_naive()));
    }
    if let Some(v) = call.params.value("calendar_event[end_at]") {
        event.end_at = v.text().and_then(|s| crate::time_parse::ar_cast(&req_tz, s, call.ctx.clock.now_naive()));
    }
    let dates_changed = event.start_at != old_start || event.end_at != old_end;
    let explicit_all_day = call
        .params
        .has("calendar_event[all_day]")
        .then(|| call.params.boolean("calendar_event[all_day]"));
    let all_day_changed = explicit_all_day.is_some_and(|b| Some(b) != event.all_day);

    if dates_changed || all_day_changed || remove_child_events {
        let eff_all_day = if all_day_changed {
            explicit_all_day
        } else {
            None
        };
        let (s, e, ad, add) = apply_date_defaults(
            event.start_at,
            event.end_at,
            eff_all_day,
            dates_changed || remove_child_events,
            &edited_tz,
        );
        event.start_at = s;
        event.end_at = e;
        event.all_day = ad;
        if ad == Some(true) {
            event.all_day_date = add;
        }
    }

    let mut val_errors = Map::new();
    if let Some(t) = event.title.as_deref() {
        if t.chars().count() > 255 {
            val_errors.insert(
                "title".into(),
                active_model_error_entry("title", "too_long", "is too long (maximum is 255 characters)"),
            );
        }
    }
    if let Some(c) = event.comments.as_deref() {
        if c.chars().count() > 255 {
            val_errors.insert(
                "comments".into(),
                active_model_error_entry("comments", "too_long", "is too long (maximum is 255 characters)"),
            );
        }
    }
    let child_sections = if let Some(ref specs) = child_specs {
        let Some(parent_ctx) = ContextRef::from_type_id(&event.context_type, event.context_id) else {
            return Err(super::context_type_error(&event.context_type));
        };
        let existing_children = data
            .child_events
            .get(&event.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        match validate_child_event_specs(
            &call,
            pool,
            viewer_id,
            parent_ctx,
            existing_children,
            specs,
        )
        .await?
        {
            Ok(map) => map,
            Err(errs) => {
                for (k, v) in errs {
                    val_errors.insert(k, v);
                }
                HashMap::new()
            }
        }
    } else {
        HashMap::new()
    };
    if let Some((errors, visibility)) = conference_errors {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, merge_conference_errors(&errors, val_errors, visibility))));
    }
    if !val_errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(val_errors) }),
        )));
    }

    let child_callbacks = ChildCallbacks::plan(
        &call, viewer_id, child_specs.as_deref().unwrap_or_default(), &child_sections,
        data.child_events.get(&event.id).map(Vec::as_slice).unwrap_or_default(),
        event.description.as_deref(), event.root_account_id,
    ).await?;

    if event.context_type != "User" {
        event.user_id = Some(viewer_id);
    }
    let now = call.ctx.clock.now_naive();
    // before_save :populate_appointment_group_defaults restores the
    // group's title and location after validation. Description is editable.
    if event.context_type == "AppointmentGroup" {
        event.title.clone_from(&orig_event.title);
        event.location_name.clone_from(&orig_event.location_name);
        event.location_address.clone_from(&orig_event.location_address);
    }
    let mut updated = if event != orig_event {
        cdb::update_calendar_event_row(pool, &event, now).await?
    } else {
        event.clone()
    };
    // the autosave and the assignment of `web_conference`, then the after_saves:
    // `replace_child_events` (each child copies the conference and syncs it),
    // the event's own `sync_conference`, `sync_child_events`
    // `users_loaded`: authorizing the param's conference loaded its `users`
    let (fk, built, moved_to, users_loaded) = match &conference {
        Some(EventConference::Detach) => (None, false, None, false),
        Some(EventConference::Plan(plan)) => {
            let conf_id = cw::save_event_conference(&call, plan).await.map_err(Fallback::after_write)?;
            (Some(conf_id), plan.is_new(), plan.moved_to(), true)
        }
        _ => (updated.web_conference_id, false, None, false),
    };
    let (fk, built, moved_to, users_loaded) = match parent_conf {
        Some(parent) => (parent, false, None, false),
        None => (fk, built, moved_to, users_loaded),
    };
    if fk != orig_event.web_conference_id {
        cdb::set_calendar_event_web_conference(pool, updated.id, fk).await.map_err(Fallback::after_write)?;
    }
    updated.web_conference_id = fk;
    let mut conf_sync = match (fk, attached) {
        (Some(id), Some((_, loaded))) => {
            Some(ConfSync { id, loaded, moved_to, users: users_loaded.then(Vec::new), synced: false, built, before: None })
        }
        _ => None,
    };
    if let Some(a) = &associations {
        a.apply(&crate::user_content::Req::from(&call), event.id).await?;
    }
    // `after_update :sync_child_events` runs before the after_saves
    cdb::sync_child_events_from_parent(pool, &updated).await.map_err(Fallback::after_write)?;
    let mut parent_reloaded = false;
    if let Some(ref specs) = child_specs {
        let prior: HashMap<i64, CalendarEventRow> = cdb::calendar_events_by_parent_ids(pool, &[updated.id])
            .await
            .map_err(Fallback::after_write)?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();
        let (reloaded, inserted_children, updated_children) = replace_child_events(
            pool,
            &updated,
            viewer_id,
            &req_tz,
            specs,
            &child_sections,
            now,
        )
        .await.map_err(Fallback::after_write)?;
        updated = reloaded;
        if let Some(cs) = conf_sync.as_mut() {
            for child in updated_children.iter().chain(&inserted_children) {
                let before = prior.get(&child.id);
                if before.and_then(|b| b.web_conference_id) != Some(cs.id) {
                    cdb::set_calendar_event_web_conference(pool, child.id, Some(cs.id)).await?;
                }
                let title = child.title.clone().unwrap_or_default();
                let title_change = before.is_none_or(|b| b.title != child.title).then_some(title.as_str());
                let start_change = before.is_none_or(|b| b.start_at != child.start_at).then_some(child.start_at);
                cs.sync_changes(&call, title_change, start_change).await?;
                // an updated child's `sync_parent_event` reloads the parent
                if before.is_some_and(|b| b.start_at != child.start_at || b.end_at != child.end_at) {
                    cs.reload(&call).await?;
                }
            }
            if !updated_children.is_empty() || !inserted_children.is_empty() {
                cs.reload(&call).await?;
                parent_reloaded = true;
            }
        }
        child_callbacks.apply(&call, &inserted_children, &updated_children).await?;
    }
    if let Some(cs) = conf_sync.as_mut() {
        let title = updated.title.clone().unwrap_or_default();
        let title_change = (updated.title != orig_title && !parent_reloaded).then_some(title.as_str());
        let start_change = (updated.start_at != orig_start && !parent_reloaded).then_some(updated.start_at);
        cs.sync_changes(&call, title_change, start_change).await?;
    }
    if let Some(pid) = updated.parent_calendar_event_id {
        if dates_changed {
            cdb::cache_child_event_ranges(pool, pid).await?;
        }
    }
    cdb::touch_context(pool, &updated.context_type, updated.context_id, now).await?;

    let excludes = param_strings(&call.params, "excludes");
    let (data, mut perm) =
        load_render_data(&call, &[updated.clone()], &[], Some(viewer_id), &includes).await.map_err(Fallback::after_write)?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let body = perm
        .ask(|p| {
            calendar_event_json(
                &updated,
                &data,
                p,
                Some(viewer_id),
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: &includes,
                    excludes: &excludes,
                    ..EventJsonOpts::default()
                },
            )
        })
        .await??;
    let mut body = body;
    if let Some(cs) = &conf_sync {
        cs.patch_json(&mut body);
    }
    Ok(call.json(body))
}

/// Applies non-date mutable params from `calendar_event[...]` onto `ev`.
fn apply_mutable_non_date_fields(
    call: &Call,
    ev: &mut CalendarEventRow,
    sanitized_desc: Option<&Option<String>>,
) {
    if let Some(v) = call.params.value("calendar_event[title]") {
        ev.title = match v {
            Param::Null => None,
            _ => v.text().map(str::to_string),
        };
    }
    if let Some(desc) = sanitized_desc {
        ev.description = desc.clone();
    }
    if let Some(v) = call.params.value("calendar_event[location_name]") {
        ev.location_name = match v {
            Param::Null => None,
            _ => v.text().map(str::to_string),
        };
    }
    if let Some(v) = call.params.value("calendar_event[location_address]") {
        ev.location_address = match v {
            Param::Null => None,
            _ => v.text().map(str::to_string),
        };
    }
    if let Some(v) = call.params.value("calendar_event[comments]") {
        ev.comments = match v {
            Param::Null => None,
            _ => v.text().map(str::to_string),
        };
    }
    if call.params.has("calendar_event[important_dates]") {
        ev.important_dates = call.params.boolean("calendar_event[important_dates]");
    }
    if call.params.has("calendar_event[blackout_date]") {
        ev.blackout_date = call.params.boolean("calendar_event[blackout_date]");
    }
    if let Some(tz) = call.params.get("calendar_event[time_zone_edited]") {
        ev.time_zone_edited = Some(tz.to_string());
    }
}

/// Apply a single occurrence's autosave and after_save callbacks.
#[derive(Clone, Copy)]
enum SeriesConference<'a> {
    Attach(&'a crate::routes::groups_collab::conf_writes::ConferencePlan),
    Detach,
}

async fn sync_series_conference(
    call: &Call,
    old: &CalendarEventRow,
    saved: &mut CalendarEventRow,
    conference: Option<SeriesConference<'_>>,
) -> Result<Option<ConfSync>, Fallback> {
    use crate::routes::groups_collab::conf_writes as cw;
    let (fk, loaded, built, moved_to) = match conference {
        Some(SeriesConference::Attach(plan)) => (
            Some(cw::save_event_conference(call, plan).await?), plan.loaded(), plan.is_new(), plan.moved_to(),
        ),
        Some(SeriesConference::Detach) => (None, None, false, None),
        _ => match old.web_conference_id {
            None => return Ok(None),
            Some(id) => (Some(id), cw::attached_conference(call, id).await.map_err(Fallback::after_write)?.1, false, None),
        },
    };
    if old.web_conference_id != fk {
        cdb::set_calendar_event_web_conference(call.ctx.app.db.default_pool(), saved.id, fk).await?;
        saved.web_conference_id = fk;
    }
    let Some(id) = fk else { return Ok(None) };
    let mut sync = ConfSync {
        id, loaded, moved_to, users: conference.is_some().then(Vec::new), synced: false, built, before: None,
    };
    let title = (saved.title != old.title).then(|| saved.title.as_deref().unwrap_or_default());
    let start = (saved.start_at != old.start_at).then_some(saved.start_at);
    sync.sync_changes(call, title, start).await?;
    Ok(Some(sync))
}

/// `CalendarEventsApiController#update_from_series` & `change_to_series_event`.
#[allow(clippy::too_many_arguments)]
async fn update_series_event(
    call: &Call,
    mut target_event: CalendarEventRow,
    viewer_id: i64,
    req_tz: &CalTz,
    user_tz: &CalTz,
    edited_tz: &CalTz,
    param_rrule_present: bool,
    moved_ctx: Option<(ContextRef, Option<i64>)>,
    orig_ctx: Option<ContextRef>,
    remove_child_events: bool,
    child_specs: Option<Vec<ChildEventSpec>>,
    existing: &[CalendarEventRow],
    conference: Option<SeriesConference<'_>>,
    invalid_conference: bool,
    sanitized_desc: Option<&Option<String>>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let converting_single_to_series = target_event.series_uuid.is_none();
    let which: &str = if converting_single_to_series {
        "all"
    } else {
        call.params.get("which").unwrap_or("one")
    };
    if !matches!(which, "one" | "all" | "following") {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": format!("Invalid parameter which='{which}'") }),
        )));
    }

    let now_for_cast = call.ctx.clock.now_naive();
    let param_start: Option<NaiveDateTime> = match call.params.value("calendar_event[start_at]") {
        None | Some(Param::Null) => None,
        Some(v) => v.text().and_then(|s| crate::time_parse::ar_cast(req_tz, s, now_for_cast)),
    };
    let param_end: Option<NaiveDateTime> = match call.params.value("calendar_event[end_at]") {
        None | Some(Param::Null) => None,
        Some(v) => v.text().and_then(|s| crate::time_parse::ar_cast(req_tz, s, now_for_cast)),
    };

    if converting_single_to_series {
        target_event.series_uuid = Some(generate_uuid_v4());
        target_event.series_head = Some(true);
        if let Some(s) = param_start {
            target_event.start_at = Some(s);
        }
        if let Some(e) = param_end {
            target_event.end_at = Some(e);
        }
    }

    let param_rrule_val: Option<String> = if param_rrule_present {
        match call.params.value("calendar_event[rrule]") {
            Some(Param::Null) | None => None,
            Some(v) => v.text().filter(|s| !s.trim().is_empty()).map(str::to_string),
        }
    } else {
        target_event.rrule.clone()
    };

    let rrule_changed = param_rrule_val != target_event.rrule;
    let change_to_single_event =
        rrule_changed && param_rrule_present && param_rrule_val.is_none();
    // `params_for_update[:start_at] ||= target_event.start_at.iso8601` (and
    // `end_at`): an undated event raises unless the param is given
    let given = |k: &str| !matches!(call.params.value(k), None | Some(Param::Null));
    if target_event.start_at.is_none() && !given("calendar_event[start_at]")
        || target_event.end_at.is_none() && !given("calendar_event[end_at]")
    {
        return Err(Fallback::nil_method("iso8601"));
    }
    let eff_start = param_start.or(target_event.start_at).ok_or_else(|| Fallback::nil_method("iso8601"))?;
    let eff_end = param_end
        .or(target_event.end_at)
        .unwrap_or(eff_start);

    if which == "one" && param_rrule_val.is_some() && rrule_changed {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "You may not update one event with a new schedule." }),
        )));
    }

    let mut all_date_change_ok = false;
    if which == "all" && target_event.start_at.is_some_and(|s| eff_start.date() != s.date()) {
        if target_event.series_head.unwrap_or(false) {
            all_date_change_ok = true;
        } else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "You may not change the start date when changing all events in the series" }),
            )));
        }
    }

    let explicit_all_day = call
        .params
        .has("calendar_event[all_day]")
        .then(|| call.params.boolean("calendar_event[all_day]"));
    let includes = compute_includes(call, Some(&["web_conference", "series_natural_language"]));
    let excludes = param_strings(&call.params, "excludes");
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;

    // `which == "one" && !change_to_single_event`: update single row and return single object!
    if which == "one" && !change_to_single_event {
        if target_event.workflow_state == "locked" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "You may not update a locked event" }),
            )));
        }
        if invalid_conference {
            return Err(Fallback::raised("NameError", "undefined local variable or method 'bad_request' for an instance of CalendarEventsApiController".into()));
        }
        let original = target_event.clone();
        let old_desc_target_event = target_event.description.clone();
        apply_mutable_non_date_fields(call, &mut target_event, sanitized_desc);
        let dates_changed = Some(eff_start) != target_event.start_at || Some(eff_end) != target_event.end_at;
        let all_day_changed = explicit_all_day.is_some_and(|b| Some(b) != target_event.all_day);
        target_event.start_at = Some(eff_start);
        target_event.end_at = Some(eff_end);
        if dates_changed || all_day_changed || remove_child_events {
            let (s, e, ad, add) = apply_date_defaults(
                target_event.start_at,
                target_event.end_at,
                if all_day_changed { explicit_all_day } else { None },
                dates_changed || remove_child_events,
                edited_tz,
            );
            target_event.start_at = s;
            target_event.end_at = e;
            target_event.all_day = ad;
            if ad == Some(true) {
                target_event.all_day_date = add;
            }
        }
        if target_event.context_type != "User" {
            target_event.user_id = Some(viewer_id);
        }
        let sections = if let Some(specs) = child_specs {
            let ctx = ContextRef::from_type_id(&target_event.context_type, target_event.context_id)
                .ok_or(Fallback::NOT_FOUND)?;
            match super::events_web::SectionEvents::from_specs(
                call, viewer_id, ctx, existing, &target_event, specs,
            ).await? {
                Ok(plan) => plan,
                // update_from_series passes status: bad_request without
                // a leading colon when this one event fails validation.
                Err(_) => return Err(Fallback::raised(
                    "NameError",
                    "undefined local variable or method 'bad_request' for an instance of CalendarEventsApiController".into(),
                )),
            }
        } else {
            None
        };
        let mut updated = cdb::update_calendar_event_row(pool, &target_event, now).await?;
        let sync = sync_series_conference(call, &original, &mut updated, conference).await.map_err(Fallback::after_write)?;
        sync_event_associations(call, updated.id, old_desc_target_event.as_deref(), &updated, false).await.map_err(Fallback::after_write)?;
        if !existing.is_empty() {
            cdb::sync_child_events_from_parent(pool, &updated).await.map_err(Fallback::after_write)?;
        }
        let updated = match sections {
            Some(plan) => plan.apply(call, &updated, viewer_id, req_tz).await.map_err(Fallback::after_write)?,
            None => updated,
        };
        cdb::touch_context(pool, &updated.context_type, updated.context_id, now).await?;
        let (data, mut perm) =
            load_render_data(call, &[updated.clone()], &[], Some(viewer_id), &includes).await.map_err(Fallback::after_write)?;
        let body = perm
            .ask(|p| {
                calendar_event_json(
                    &updated,
                    &data,
                    p,
                    Some(viewer_id),
                    domain_root,
                    origin,
                    &EventJsonOpts {
                        includes: &includes,
                        excludes: &excludes,
                        ..EventJsonOpts::default()
                    },
                )
            })
            .await??;
        let mut body = body;
        if let Some(sync) = sync {
            sync.patch_json(&mut body);
        }
        return Ok(call.json(body));
    }

    // Load all events in the series (`for_update: true`)
    let target_uuid = target_event.series_uuid.clone().unwrap();
    let all_db_events = if converting_single_to_series {
        vec![]
    } else {
        cdb::calendar_events_in_series(pool, &target_uuid, true, None).await?
    };
    let adjusted_all: Vec<CalendarEventRow> = if all_db_events.is_empty() {
        vec![target_event.clone()]
    } else {
        all_db_events.clone()
    };
    let mut events: Vec<CalendarEventRow> = if which == "following" {
        let anchor = target_event.start_at;
        adjusted_all
            .iter()
            .filter(|e| e.start_at >= anchor)
            .cloned()
            .collect()
    } else {
        adjusted_all.clone()
    };

    // `tz = @current_user.time_zone || UTC`, not `Time.zone`
    let target_local_start = user_tz.utc_to_local(eff_start);
    let target_local_end = user_tz.utc_to_local(eff_end);
    let (first_start_at, first_end_at, date_time_changed) =
        if which == "all" && !all_date_change_ok {
            let e0 = &events[0];
            let s0_date = user_tz.utc_to_local(e0.start_at.unwrap_or(eff_start)).date();
            let e0_date = user_tz.utc_to_local(e0.end_at.unwrap_or(eff_end)).date();
            let fs = user_tz.local_to_utc(s0_date.and_time(target_local_start.time()));
            let fe = user_tz.local_to_utc(e0_date.and_time(target_local_end.time()));
            (fs, fe, false)
        } else {
            let changed =
                Some(eff_start) != target_event.start_at || Some(eff_end) != target_event.end_at;
            (eff_start, eff_end, changed)
        };
    let duration = first_end_at - first_start_at;

    let update_limit = if rrule_changed {
        RECURRING_EVENT_LIMIT
    } else {
        events.len()
    };
    let dtstart_list: Vec<NaiveDateTime> = if let Some(ref rr_str) = param_rrule_val {
        match validate_and_expand_rrule(rr_str, first_start_at, &user_tz.iana, update_limit, now) {
            Ok(list) => list,
            Err(RruleError::BadRequest(msg)) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": msg }),
                )));
            }
            Err(e) => return Err(e.into()),
        }
    } else {
        vec![]
    };

    let mut new_rrule = param_rrule_val.clone();
    let mut new_series_uuid = target_uuid.clone();
    let mut new_series_head = false;
    let mut front_half_events: Vec<CalendarEventRow> = Vec::new();
    let mut front_half_rrule: Option<String> = None;

    if (all_db_events.len() > events.len() && date_time_changed) || rrule_changed {
        if all_db_events.len() > events.len() {
            if !rrule_changed {
                if let Some(ref rr) = param_rrule_val {
                    new_rrule = Some(update_rrule_count(rr, events.len()));
                }
            }
            new_series_uuid = generate_uuid_v4();
            new_series_head = true;
            let affected_ids: HashSet<i64> = events.iter().map(|e| e.id).collect();
            front_half_events = all_db_events
                .iter()
                .filter(|e| !affected_ids.contains(&e.id))
                .cloned()
                .collect();
            if let Some(orig_rrule) = all_db_events.first().and_then(|e| e.rrule.as_deref()) {
                front_half_rrule = Some(update_rrule_count_or_until(
                    orig_rrule,
                    front_half_events.len(),
                ));
            }
        }
    }

    // If any event in the series lives in a different context from target_event's original context,
    // verify the viewer can update it (matching Rails' per-event grants_any_right?(:update) check).
    let other_ctx_events: Vec<CalendarEventRow> = events
        .iter()
        .filter(|e| ContextRef::from_type_id(&e.context_type, e.context_id) != orig_ctx)
        .cloned()
        .collect();
    if !other_ctx_events.is_empty() {
        let (edata, mut eperm) =
            load_render_data(call, &other_ctx_events, &[], Some(viewer_id), &[]).await?;
        let all_ok = eperm
            .ask(|p| {
                other_ctx_events.iter().all(|ev| {
                    let parent = ev
                        .parent_calendar_event_id
                        .and_then(|pid| edata.parent_events.get(&pid));
                    let has_children = edata.child_events.get(&ev.id).is_some_and(|v| !v.is_empty());
                    calendar_event_grants(p, ev, parent, has_children, Some(UserId(viewer_id)), "update", None)
                })
            })
            .await?;
        if !all_ok {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "Failed updating an event in the series, update not saved" }),
            )));
        }
    }

    // Truncate excess events if updated RRULE produces fewer events
    if param_rrule_val.is_some() && events.len() > dtstart_list.len() {
        for excess in events.drain(dtstart_list.len()..) {
            cdb::soft_delete_calendar_event(pool, excess.id, now).await?;
        }
    }
    if new_series_head && !events.is_empty() {
        events[0].series_head = Some(true);
    }

    let mut syncs = HashMap::new();
    let mut updated_events: Vec<CalendarEventRow> = Vec::with_capacity(dtstart_list.len().max(1));
    if change_to_single_event {
        let mut single = target_event.clone();
        let old_desc_single = single.description.clone();
        apply_mutable_non_date_fields(call, &mut single, sanitized_desc);
        let dates_changed = Some(eff_start) != single.start_at || Some(eff_end) != single.end_at;
        let all_day_changed = explicit_all_day.is_some_and(|b| Some(b) != single.all_day);
        single.start_at = Some(eff_start);
        single.end_at = Some(eff_end);
        single.series_head = Some(false);
        single.series_uuid = None;
        single.rrule = None;
        if dates_changed || all_day_changed || remove_child_events {
            let (s, e, ad, add) = apply_date_defaults(
                single.start_at,
                single.end_at,
                if all_day_changed { explicit_all_day } else { None },
                dates_changed || remove_child_events,
                edited_tz,
            );
            single.start_at = s;
            single.end_at = e;
            single.all_day = ad;
            if ad == Some(true) {
                single.all_day_date = add;
            }
        }
        if single.context_type != "User" {
            single.user_id = Some(viewer_id);
        }
        let mut saved = cdb::update_calendar_event_row(pool, &single, now).await?;
        if let Some(sync) = sync_series_conference(call, &target_event, &mut saved, conference).await.map_err(Fallback::after_write)? {
            syncs.insert(saved.id, sync);
        }
        sync_event_associations(call, saved.id, old_desc_single.as_deref(), &saved, false).await.map_err(Fallback::after_write)?;
        for other in &events {
            if other.id != saved.id {
                cdb::soft_delete_calendar_event(pool, other.id, now).await?;
            }
        }
        updated_events.push(saved);
    } else {
        for (i, dts) in dtstart_list.into_iter().enumerate() {
            let s0 = Some(dts);
            let e0 = Some(dts + duration);
            if let Some(mut ev) = events.get(i).cloned() {
                let old_desc_ev = ev.description.clone();
                apply_mutable_non_date_fields(call, &mut ev, sanitized_desc);
                if let Some((new_ctx, _)) = moved_ctx {
                    ev.context_type = new_ctx.context_type().into();
                    ev.context_id = new_ctx.id();
                    ev.context_code = Some(new_ctx.asset_string());
                }
                ev.rrule = new_rrule.clone();
                ev.series_uuid = Some(new_series_uuid.clone());
                let dates_changed = s0 != ev.start_at || e0 != ev.end_at;
                let all_day_changed = explicit_all_day.is_some_and(|b| Some(b) != ev.all_day);
                ev.start_at = s0;
                ev.end_at = e0;
                if dates_changed || all_day_changed || remove_child_events {
                    let (s, e, ad, add) = apply_date_defaults(
                        s0,
                        e0,
                        if all_day_changed { explicit_all_day } else { None },
                        dates_changed || remove_child_events,
                        edited_tz,
                    );
                    ev.start_at = s;
                    ev.end_at = e;
                    ev.all_day = ad;
                    if ad == Some(true) {
                        ev.all_day_date = add;
                    }
                }
                if ev.context_type != "User" {
                    ev.user_id = Some(viewer_id);
                }
                let mut saved = cdb::update_calendar_event_row(pool, &ev, now).await?;
                // set_series_params receives a WebConference object, not
                // a hash. find_or_initialize_conference returns nil.
                let replacement = call.params.has(CONF_KEY).then_some(SeriesConference::Detach);
                if let Some(sync) = sync_series_conference(call, &events[i], &mut saved, replacement).await.map_err(Fallback::after_write)? {
                    syncs.insert(saved.id, sync);
                }
                sync_event_associations(call, saved.id, old_desc_ev.as_deref(), &saved, false).await.map_err(Fallback::after_write)?;
                updated_events.push(saved);
            } else {
                // `target_event.context.calendar_events.build(params_for_update)`:
                // built from `params_for_update` only (default title, no `updating_user=`).
                let (ctx_type, ctx_id, ctx_root) = match moved_ctx {
                    Some((nc, nr)) => (nc.context_type().to_string(), nc.id(), nr),
                    None => (
                        target_event.context_type.clone(),
                        target_event.context_id,
                        target_event.root_account_id,
                    ),
                };
                let ctx_code = ContextRef::from_type_id(&ctx_type, ctx_id)
                    .map(|c| c.asset_string())
                    .unwrap_or_default();
                let param_title: Option<String> = match call.params.value("calendar_event[title]") {
                    Some(Param::Null) | None => None,
                    Some(v) => v.text().map(str::to_string),
                };
                let title_str = param_title
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| format!("{ctx_type} Event"));
                let param_desc: Option<&str> = sanitized_desc.and_then(|d| d.as_deref());
                let param_loc_name = call.params.get("calendar_event[location_name]");
                let param_loc_addr = call.params.get("calendar_event[location_address]");
                let param_comments = call.params.get("calendar_event[comments]");
                let param_tz_edited = call.params.get("calendar_event[time_zone_edited]");
                let param_imp = call.params.boolean("calendar_event[important_dates]");
                let param_blackout = call.params.boolean("calendar_event[blackout_date]");
                let (s, e, ad, add) = apply_date_defaults(
                    s0,
                    e0,
                    explicit_all_day,
                    true,
                    edited_tz,
                );
                let inserted = cdb::insert_calendar_event(
                    pool,
                    &NewCalendarEvent {
                        title: Some(&title_str),
                        description: param_desc,
                        location_name: param_loc_name,
                        location_address: param_loc_addr,
                        start_at: s,
                        end_at: e,
                        context_id: ctx_id,
                        context_type: &ctx_type,
                        workflow_state: "active",
                        user_id: None,
                        all_day: ad,
                        all_day_date: add,
                        context_code: &ctx_code,
                        time_zone_edited: param_tz_edited,
                        parent_calendar_event_id: None,
                        effective_context_code: None,
                        participants_per_appointment: None,
                        override_participants_per_appointment: None,
                        comments: param_comments,
                        root_account_id: ctx_root,
                        important_dates: param_imp,
                        rrule: new_rrule.as_deref(),
                        series_uuid: Some(&new_series_uuid),
                        series_head: None,
                        blackout_date: param_blackout,
                        now,
                    },
                )
                .await?;
                sync_event_associations(call, inserted.id, None, &inserted, true).await.map_err(Fallback::after_write)?;
                updated_events.push(inserted);
            }
        }
    }

    // Update front half events' rrule when series was split
    let mut updated_front: Vec<CalendarEventRow> = Vec::with_capacity(front_half_events.len());
    if let Some(ref frr) = front_half_rrule {
        for fe in &front_half_events {
            let saved = cdb::update_calendar_event_rrule(pool, fe.id, frr, viewer_id, now).await?;
            updated_front.push(saved);
        }
    }

    cdb::touch_context(pool, &target_event.context_type, target_event.context_id, now).await?;

    let mut all_out = updated_front;
    all_out.extend(updated_events);
    let (data, mut perm) =
        load_render_data(call, &all_out, &[], Some(viewer_id), &includes).await.map_err(Fallback::after_write)?;
    let mut rendered: Vec<Value> = perm
        .ask(|p| {
            all_out
                .iter()
                .map(|ev| {
                    calendar_event_json(
                        ev,
                        &data,
                        p,
                        Some(viewer_id),
                        domain_root,
                        origin,
                        &EventJsonOpts {
                            includes: &includes,
                            excludes: &excludes,
                            ..EventJsonOpts::default()
                        },
                    )
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;
    for (ev, body) in all_out.iter().zip(&mut rendered) {
        if let Some(sync) = syncs.get(&ev.id) {
            sync.patch_json(body);
        }
    }
    Ok(call.json(Value::Array(rendered)))
}

// ============================================================================
// destroy
// ============================================================================

/// A deleted reservation's broadcast, planned before the delete and sent after
/// the writes commit (Rails broadcasts after the transaction, so the message
/// counts the open slots then).
pub(super) struct ReservationBroadcast {
    root_account_id: Option<i64>,
    /// `appointment_canceled_by_user` (when the participant cancels), then
    /// `appointment_deleted_for_user`, in policy order.
    parts: Vec<(canvas_db::notify_store::Notification, canvas_db::notify_store::Plan, bool)>,
    /// The message inputs, when anyone gets one.
    msg: Option<CanceledMsg>,
}

struct CanceledMsg {
    zones: crate::notifications::Zones,
    ag_id: i64,
    ppa: Option<i32>,
    ag_active: bool,
    /// Who can read the reservation (the instructors) among the recipients.
    readers: Vec<i64>,
    title: String,
    start_at: Option<chrono::NaiveDateTime>,
    updating_user: String,
    attendee: String,
    group_attendees: Option<String>,
    first_course_name: String,
    /// `contexts_for_user(uid)` per recipient.
    user_courses: HashMap<i64, String>,
    cancel_reason: Option<String>,
}

impl ReservationBroadcast {
    pub(super) async fn send(self, call: &Call, event_id: i64, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
        use canvas_db::notify_store as ns;
        let pool = call.ctx.app.db.default_pool();
        let base = crate::notifications::base_url(&call.ctx);
        for (n, plan, canceled) in &self.parts {
            let rendered = match &self.msg {
                None => Vec::new(),
                Some(m) => {
                    let slots = match m.ppa {
                        Some(ppa) if *canceled => Some(ns::available_slots_current(pool, m.ag_id, ppa, now, 0).await?),
                        _ => None,
                    };
                    m.zones.render_by(plan, |uid| {
                        let uc = m.user_courses.get(&uid).map(String::as_str).unwrap_or("");
                        let body_courses = if m.group_attendees.is_some() {
                            m.first_course_name.as_str()
                        } else {
                            uc
                        };
                        let msg = crate::notifications::ReservationMsg {
                            ag_id: m.ag_id,
                            title: &m.title,
                            start_at: m.start_at,
                            attendee: &m.attendee,
                            group_attendees: m.group_attendees.as_deref(),
                            subject_courses: uc,
                            body_courses,
                            available_slots: slots,
                            updating_user: &m.updating_user,
                            cancel_reason: m.cancel_reason.as_deref(),
                        };
                        if *canceled {
                            let can_read = m.readers.contains(&uid);
                            crate::notifications::appointment_canceled_by_user(&base, &msg, can_read, now)
                        } else {
                            crate::notifications::appointment_deleted_for_user(&base, &msg, m.ag_active, now)
                        }
                    })
                }
            };
            ns::write(pool, n, plan, "CalendarEvent", event_id, self.root_account_id, &rendered, now).await?;
        }
        Ok(())
    }
}

/// Instructors from `instructors` who grant `:read` on the reservation event
/// (`parent_event.grants_right?(user, :manage)` or `context.grants_right?(user, :read)`).
async fn ag_reservation_readers(
    call: &Call,
    ag_id: i64,
    ag_active: bool,
    participant: ContextRef,
    instructors: &[i64],
) -> Result<Vec<i64>, Fallback> {
    if !ag_active || instructors.is_empty() {
        return Ok(Vec::new());
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(ag_row) = cdb::appointment_group_by_id(pool, ag_id).await? else {
        return Ok(Vec::new());
    };
    let ag_ctxs = cdb::appointment_group_contexts_for_groups(pool, &[ag_id]).await?;
    let ag_subs = cdb::appointment_group_sub_contexts_for_groups(pool, &[ag_id]).await?;
    let mut course_ids: Vec<CourseId> = ag_ctxs
        .iter()
        .filter(|c| c.context_type.as_deref() == Some("Course"))
        .filter_map(|c| c.context_id.map(CourseId))
        .collect();
    course_ids.sort_unstable();
    course_ids.dedup();
    let sec_ids: Vec<i64> = ag_subs
        .iter()
        .filter(|s| s.sub_context_type.as_deref() == Some("CourseSection"))
        .filter_map(|s| s.sub_context_id)
        .collect();
    let mut users: Vec<UserId> = instructors.iter().copied().map(UserId).collect();
    let mut groups = Vec::new();
    match participant {
        ContextRef::Group(gid) => groups.push(gid),
        ContextRef::User(uid) => users.push(UserId(uid)),
        _ => {}
    }
    users.sort_unstable();
    users.dedup();
    let scope = GroupScope {
        users,
        courses: course_ids,
        course_sections: sec_ids,
        groups,
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(call, &scope).await?;
    let out = perm
        .ask(|p| {
            instructors
                .iter()
                .copied()
                .filter(|&uid| {
                    ag_rights(p, &ag_row, &ag_ctxs, &ag_subs, Some(UserId(uid)), false).manage
                        || context_grants(p, participant, Some(UserId(uid)), "read", None)
                })
                .collect::<Vec<i64>>()
        })
        .await?;
    Ok(out)
}

/// `CalendarEvent`'s policy for a deleted reservation by `updating_user`:
/// `appointment_canceled_by_user` to the instructors and observers when the
/// participant cancels, and `appointment_deleted_for_user` to the participant
/// and observers but `updating_user`. `ag_active` is the group's state as the
/// messages render.
pub(super) async fn plan_reservation_delete(
    call: &Call,
    event: &cdb::CalendarEventRow,
    ag_id: i64,
    ag_active: bool,
    updating_user: i64,
    cancel_reason: Option<&str>,
) -> Result<Option<ReservationBroadcast>, Fallback> {
    use canvas_db::notify_store as ns;
    let pool = call.ctx.app.db.default_pool();
    let names = ["Appointment Canceled By User", "Appointment Deleted For User"];
    if !cdb::has_any_notification(pool, &names).await? {
        return Ok(None);
    }
    let facts = ns::appointment_facts(pool, ag_id).await?;
    let is_group = event.context_type == "Group";
    let (canceled_by_user, mut for_user, by_user_observers, attendee_name, group_attendees) = if is_group {
        let group_id = event.context_id;
        let Some(g) = ns::group_facts(pool, group_id).await? else { return Ok(None) };
        let canceled_by_user = match &facts.group_category {
            Some((gc_id, _)) => ns::user_group_in_category(pool, updating_user, *gc_id).await? == Some(group_id),
            None => false,
        };
        let for_user = ns::group_participants_with_observers(pool, group_id, g.course_id).await?;
        let by_user_obs = ns::observing_students_in_course(pool, &[updating_user], &facts.course_ids).await?;
        let member_names = ns::group_member_names(pool, group_id).await?;
        (canceled_by_user, for_user, by_user_obs, g.name, Some(crate::notifications::to_sentence(&member_names)))
    } else if event.context_type == "User" {
        let participant = event.context_id;
        let canceled_by_user = participant == updating_user;
        let observers = ns::observing_students_in_course(pool, &[participant], &facts.course_ids).await?;
        let mut for_user = vec![participant];
        for_user.extend(observers.iter().copied());
        let name = ns::names(pool, "users", &[participant]).await?.pop().unwrap_or_default();
        (canceled_by_user, for_user, observers, name, None)
    } else {
        return Ok(None);
    };
    let root_account_id = match facts.all_course_ids.first() {
        Some(&c) => Some(ns::course_root_account_id(pool, c).await?),
        None => None,
    };
    let mut parts = Vec::new();
    let instructors = ns::ag_instructor_ids(pool, &facts.all_course_ids, &facts.section_ids, is_group).await?;
    if canceled_by_user {
        let mut users = instructors.clone();
        users.extend(by_user_observers);
        if let Some((n, plan)) = crate::notifications::plan(pool, names[0], &users, root_account_id.unwrap_or(0)).await? {
            parts.push((n, plan, true));
        }
    }
    for_user.retain(|u| *u != updating_user);
    if let Some((n, plan)) = crate::notifications::plan(pool, names[1], &for_user, root_account_id.unwrap_or(0)).await? {
        parts.push((n, plan, false));
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let recipients: Vec<i64> = parts.iter().flat_map(|(_, p, _)| p.deliveries.iter().map(|d| d.user_id)).collect();
    if recipients.is_empty() {
        return Ok(Some(ReservationBroadcast { root_account_id, parts, msg: None }));
    }
    let participant_ctx = if is_group {
        ContextRef::Group(event.context_id)
    } else {
        ContextRef::User(event.context_id)
    };
    let readers = ag_reservation_readers(call, ag_id, ag_active, participant_ctx, &instructors).await?;
    let zones = crate::notifications::Zones::load(pool, &recipients, root_account_id.unwrap_or(0)).await?;
    let first_course_name = match facts.all_course_ids.first() {
        Some(&c) => ns::names(pool, "courses", &[c]).await?.pop().unwrap_or_default(),
        None => String::new(),
    };
    let mut user_courses = HashMap::new();
    for &uid in &recipients {
        if !user_courses.contains_key(&uid) {
            user_courses.insert(uid, ns::ag_contexts_for_user(pool, &facts.all_course_ids, uid).await?);
        }
    }
    let msg = CanceledMsg {
        ag_id,
        ppa: facts.participants_per_appointment,
        ag_active,
        readers,
        title: event.title.clone().unwrap_or_default(),
        start_at: event.start_at,
        updating_user: ns::names(pool, "users", &[updating_user]).await?.pop().unwrap_or_default(),
        attendee: attendee_name,
        group_attendees,
        first_course_name,
        user_courses,
        cancel_reason: cancel_reason.map(str::to_string),
        zones,
    };
    Ok(Some(ReservationBroadcast { root_account_id, parts, msg: Some(msg) }))
}

/// CalendarEvent#destroy also removes section events or reservations and
/// updates the parent of the last child. Only CalendarEventsApiController
/// sets updating_user and deletes an appointment group with no slots left.
pub(super) async fn delete_event_tree(
    pool: &canvas_db::PgPool,
    event: &CalendarEventRow,
    children: &[CalendarEventRow],
    parent: Option<&CalendarEventRow>,
    ag_id: Option<i64>,
    updating_user: Option<i64>,
    now: NaiveDateTime,
) -> Result<(CalendarEventRow, Option<cdb::AppointmentGroupRow>), Fallback> {
    // `updating_user = @current_user` on the event and each child (`user ||= user`)
    if let Some(viewer) = updating_user {
        cdb::fill_calendar_event_user(pool, event.id, viewer).await?;
    }
    let deleted = cdb::soft_delete_calendar_event(pool, event.id, now).await?;
    for ch in children {
        // destroy assigns the parent's updating_user to each child even
        // when the web controller left it nil.
        cdb::fill_calendar_event_user(pool, ch.id, updating_user).await?;
        cdb::soft_delete_calendar_event(pool, ch.id, now).await?;
    }
    let mut deleted_ag_row = None;
    if let Some(aid) = ag_id {
        if event.context_type == "AppointmentGroup" {
            cdb::update_appointment_group_cached_dates(pool, aid, now).await?;
        }
        let rem_appts = cdb::appointment_group_appointments(pool, &[aid]).await?;
        if updating_user.is_some() && rem_appts.is_empty() {
            if let Some(mut ag_row) = cdb::appointment_group_by_id(pool, aid).await? {
                ag_row.workflow_state = "deleted".into();
                deleted_ag_row = Some(cdb::update_appointment_group(pool, &ag_row, now).await?);
            }
        }
    }
    if let Some(pe) = parent {
        let rem_children = cdb::calendar_events_by_parent_ids(pool, &[pe.id]).await?;
        if rem_children.is_empty() {
            let next_state = if pe.workflow_state == "locked" {
                "active"
            } else {
                "deleted"
            };
            cdb::set_calendar_event_workflow_state(pool, pe.id, next_state, now).await?;
            // the slot's save touches its context, the group
            cdb::touch_context(pool, &pe.context_type, pe.context_id, now).await?;
        }
    }
    cdb::touch_context(pool, &event.context_type, event.context_id, now).await?;
    Ok((deleted, deleted_ag_row))
}

async fn destroy_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();

    // `get_event` without `search_assignments`: an `assignment_` id isn't found
    if raw_id.starts_with("assignment_") {
        return Ok(call.error(ApiError::NotFound));
    }
    let id = parse_id(&raw_id)?;
    let Some(event) = cdb::calendar_event_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    if let Some(series_uuid) = event.series_uuid.clone() {
        let which = call.params.get("which").unwrap_or("one");
        if !matches!(which, "one" | "all" | "following") {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": format!("Invalid parameter which='{which}'") }),
            )));
        }
        return destroy_series_event(&call, event, series_uuid, which, viewer_id).await;
    }

    let includes = compute_includes(&call, None);
    let (data, mut perm) =
        load_render_data(&call, &[event.clone()], &[], Some(viewer_id), &includes).await?;
    let parent = event
        .parent_calendar_event_id
        .and_then(|pid| data.parent_events.get(&pid));
    let ag_id = if let Some(pe) = parent {
        (pe.context_type == "AppointmentGroup").then_some(pe.context_id)
    } else {
        (event.context_type == "AppointmentGroup").then_some(event.context_id)
    };
    let ag_r = ag_id.and_then(|aid| data.ag_rights.get(&aid));

    let can_delete = perm
        .ask(|p| {
            let has_children = data.child_events.get(&event.id).is_some_and(|v| !v.is_empty());
            calendar_event_grants(p, &event, parent, has_children, Some(UserId(viewer_id)), "delete", ag_r)
        })
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    // check_for_past_signup(@event.parent_event)
    let now = call.ctx.clock.now_naive();
    if let Some(pe) = parent {
        if pe.context_type == "AppointmentGroup"
            && pe.end_at.is_some_and(|e| e < now)
            && !ag_r.is_some_and(|r| r.manage)
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({ "message": "Cannot create or change reservation for past appointment" }),
            )));
        }
    }

    let cancel_reason = call.params.get("cancel_reason");
    let (broadcast, mut slot_child_broadcasts, ag_deleted_broadcast) = match (parent, ag_id) {
        (Some(_), Some(aid)) => {
            let ag_active = cdb::appointment_group_by_id(pool, aid).await?.is_some_and(|g| g.workflow_state == "active");
            let b = plan_reservation_delete(&call, &event, aid, ag_active, viewer_id, cancel_reason).await?;
            (b, Vec::new(), None)
        }
        (None, Some(aid)) if event.context_type == "AppointmentGroup" => {
            let ag_active = cdb::appointment_group_by_id(pool, aid).await?.is_some_and(|g| g.workflow_state == "active");
            let mut cbs = Vec::new();
            if let Some(children) = data.child_events.get(&event.id) {
                let mut ordered: Vec<&cdb::CalendarEventRow> = children.iter().collect();
                ordered.sort_by_key(|c| c.id);
                for ch in ordered {
                    if let Some(b) = plan_reservation_delete(&call, ch, aid, ag_active, viewer_id, cancel_reason).await? {
                        cbs.push((ch.id, b));
                    }
                }
            }
            let appts = cdb::appointment_group_appointments(pool, &[aid]).await?;
            let is_last_slot = appts.iter().all(|a| a.id == event.id);
            let ag_del = if ag_active && is_last_slot {
                super::appointment_groups::plan_ag_deleted_by_id(&call, aid, None).await?
            } else {
                None
            };
            (None, cbs, ag_del)
        }
        _ => (None, Vec::new(), None),
    };

    let children = data.child_events.get(&event.id).map(Vec::as_slice).unwrap_or_default();
    let (deleted, deleted_ag_row) =
        delete_event_tree(pool, &event, children, parent, ag_id, Some(viewer_id), now).await?;
    if let Some(b) = broadcast {
        b.send(&call, event.id, now).await.map_err(Fallback::after_write)?;
    }
    for (ch_id, b) in slot_child_broadcasts.drain(..) {
        b.send(&call, ch_id, now).await.map_err(Fallback::after_write)?;
    }
    if let (Some(b), Some(ag_row)) = (ag_deleted_broadcast, deleted_ag_row.as_ref()) {
        b.send(&call, ag_row, now).await.map_err(Fallback::after_write)?;
    }

    let excludes = param_strings(&call.params, "excludes");
    let (data2, mut perm2) =
        load_render_data(&call, &[deleted.clone()], &[], Some(viewer_id), &includes).await.map_err(Fallback::after_write)?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let body = perm2
        .ask(|p| {
            calendar_event_json(
                &deleted,
                &data2,
                p,
                Some(viewer_id),
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: &includes,
                    excludes: &excludes,
                    ..EventJsonOpts::default()
                },
            )
        })
        .await??;
    Ok(call.json(body))
}

/// `CalendarEventsApiController#destroy_from_series`.
async fn destroy_series_event(
    call: &Call,
    target_event: CalendarEventRow,
    series_uuid: String,
    which: &str,
    viewer_id: i64,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let events: Vec<CalendarEventRow> = match which {
        "one" => vec![target_event.clone()],
        "all" => cdb::calendar_events_in_series(pool, &series_uuid, false, None).await?,
        "following" => {
            cdb::calendar_events_in_series(pool, &series_uuid, false, target_event.start_at).await?
        }
        _ => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": format!("Invalid parameter which='{which}'") }),
            )));
        }
    };
    if events.is_empty() {
        return Ok(call.json(Value::Array(vec![])));
    }

    let includes = compute_includes(call, Some(&["web_conference", "series_natural_language"]));
    let excludes = param_strings(&call.params, "excludes");
    let (data, mut perm) =
        load_render_data(call, &events, &[], Some(viewer_id), &includes).await?;
    for ev in &events {
        let parent = ev
            .parent_calendar_event_id
            .and_then(|pid| data.parent_events.get(&pid));
        let ag_id = if let Some(pe) = parent {
            (pe.context_type == "AppointmentGroup").then_some(pe.context_id)
        } else {
            (ev.context_type == "AppointmentGroup").then_some(ev.context_id)
        };
        let ag_r = ag_id.and_then(|aid| data.ag_rights.get(&aid));
        let can_del = perm
            .ask(|p| {
                let has_children = data.child_events.get(&ev.id).is_some_and(|v| !v.is_empty());
                calendar_event_grants(p, ev, parent, has_children, Some(UserId(viewer_id)), "delete", ag_r)
            })
            .await?;
        if !can_del {
            return Ok(unauthorized(call));
        }
        if let Some(pe) = parent {
            if pe.context_type == "AppointmentGroup"
                && pe.end_at.is_some_and(|e| e < now)
                && !ag_r.is_some_and(|r| r.manage)
            {
                return Ok(call.error(ApiError::Json(
                    StatusCode::FORBIDDEN,
                    json!({ "message": "Cannot create or change reservation for past appointment" }),
                )));
            }
        }
    }

    let mut deleted_events = Vec::with_capacity(events.len());
    for ev in &events {
        let deleted = cdb::soft_delete_calendar_event(pool, ev.id, now).await?;
        if let Some(children) = data.child_events.get(&ev.id) {
            for ch in children {
                cdb::soft_delete_calendar_event(pool, ch.id, now).await?;
            }
        }
        deleted_events.push(deleted);
    }

    let mut front_half_updated = Vec::new();
    if which == "following" {
        let remaining = cdb::calendar_events_in_series(pool, &series_uuid, false, None).await?;
        let deleted_ids: HashSet<i64> = deleted_events.iter().map(|e| e.id).collect();
        let front_half: Vec<CalendarEventRow> = remaining
            .into_iter()
            .filter(|e| !deleted_ids.contains(&e.id))
            .collect();
        if !front_half.is_empty() {
            if let Some(orig_rrule) = target_event.rrule.as_deref() {
                let new_rr = update_rrule_count_or_until(orig_rrule, front_half.len());
                for fe in &front_half {
                    let saved = cdb::update_calendar_event_rrule(pool, fe.id, &new_rr, viewer_id, now).await?;
                    front_half_updated.push(saved);
                }
            }
        }
    }

    cdb::touch_context(pool, &target_event.context_type, target_event.context_id, now).await?;

    let mut all_out = deleted_events;
    all_out.extend(front_half_updated);
    let (data2, mut perm2) =
        load_render_data(call, &all_out, &[], Some(viewer_id), &includes).await.map_err(Fallback::after_write)?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let rendered: Vec<Value> = perm2
        .ask(|p| {
            all_out
                .iter()
                .map(|ev| {
                    calendar_event_json(
                        ev,
                        &data2,
                        p,
                        Some(viewer_id),
                        domain_root,
                        origin,
                        &EventJsonOpts {
                            includes: &includes,
                            excludes: &excludes,
                            ..EventJsonOpts::default()
                        },
                    )
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;
    Ok(call.json(Value::Array(rendered)))
}

// ============================================================================
// participants
// ============================================================================

async fn participants_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(event) = cdb::calendar_event_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let (data, mut perm) =
        load_render_data(&call, &[event.clone()], &[], Some(viewer_id), &[]).await?;
    let parent = event
        .parent_calendar_event_id
        .and_then(|pid| data.parent_events.get(&pid));
    let ag_id = if let Some(pe) = parent {
        (pe.context_type == "AppointmentGroup").then_some(pe.context_id)
    } else {
        (event.context_type == "AppointmentGroup").then_some(event.context_id)
    };
    let ag_r = ag_id.and_then(|aid| data.ag_rights.get(&aid));

    let allowed = perm
        .ask(|p| {
            let has_children = data.child_events.get(&event.id).is_some_and(|v| !v.is_empty());
            calendar_event_grants(
                p,
                &event,
                parent,
                has_children,
                Some(UserId(viewer_id)),
                "read_child_events",
                ag_r,
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    if ag_id.is_none() {
        return Ok(call.json(Value::Array(vec![])));
    }

    let participant_ids = cdb::calendar_event_participant_ids(pool, event.id).await?;
    let Some(page) = Page::from_params(&call.params, participant_ids.len()) else {
        return Ok(invalid_page(&call));
    };
    let slice = page.slice(&participant_ids);
    let need = Need {
        users: slice.to_vec(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut uperm = CalPerm::load(&call, &rows.policy_scope(Some(viewer_id), call.ctx.domain_root_account.id)).await?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let rendered: Vec<Value> = uperm
        .ask(|p| {
            let v = View {
                p,
                rows: &rows,
                viewer: Some(viewer_id),
                domain_root,
                origin,
            };
            slice
                .iter()
                .map(|&uid| {
                    v.user_display_json(uid, None, &[])
                        .map(Value::Object)
                        .map_err(Fallback::from)
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;
    let base = format!("{}/api/v1/calendar_events/{raw_id}/participants", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

// ============================================================================
// reserve
// ============================================================================

/// `appointment_reserved_by_user` (a participant reserving for themselves, to
/// the instructors) and `appointment_reserved_for_user` (to the participant,
/// unless they reserved), planned before the reservation's writes.
struct ReservedBroadcast {
    items: Vec<(canvas_db::notify_store::Notification, canvas_db::notify_store::Plan, bool)>,
    zones: crate::notifications::Zones,
    root_account_id: Option<i64>,
    ag_id: i64,
    ppa: Option<i32>,
    /// Who can read the reservation (the instructors) among the recipients.
    readers: Vec<i64>,
    title: String,
    start_at: Option<chrono::NaiveDateTime>,
    attendee: String,
    group_attendees: Option<String>,
    updating_user: String,
    first_course_name: String,
    user_courses: HashMap<i64, String>,
}

impl ReservedBroadcast {
    async fn send(self, call: &Call, reservation_id: i64, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
        use canvas_db::notify_store as ns;
        let pool = call.ctx.app.db.default_pool();
        let slots = match self.ppa {
            Some(ppa) => Some(ns::available_slots_current(pool, self.ag_id, ppa, now, 0).await?),
            None => None,
        };
        let base = crate::notifications::base_url(&call.ctx);
        for (n, plan, by_user) in &self.items {
            let rendered =
                self.zones.render_by(plan, |uid| {
                    let can_read = self.readers.contains(&uid);
                    let uc = self.user_courses.get(&uid).map(String::as_str).unwrap_or("");
                    let body_courses = if self.group_attendees.is_some() {
                        self.first_course_name.as_str()
                    } else {
                        uc
                    };
                    let msg = crate::notifications::ReservationMsg {
                        ag_id: self.ag_id,
                        title: &self.title,
                        start_at: self.start_at,
                        attendee: &self.attendee,
                        group_attendees: self.group_attendees.as_deref(),
                        subject_courses: uc,
                        body_courses,
                        available_slots: slots,
                        updating_user: &self.updating_user,
                        cancel_reason: None,
                    };
                    crate::notifications::appointment_reserved(&base, &msg, reservation_id, *by_user, can_read, now)
                });
            ns::write(pool, n, plan, "CalendarEvent", reservation_id, self.root_account_id, &rendered, now).await?;
        }
        Ok(())
    }
}

async fn plan_reserved(
    call: &Call,
    slot: &cdb::CalendarEventRow,
    ag_id: i64,
    participant: ContextRef,
    viewer: i64,
) -> Result<Option<ReservedBroadcast>, Fallback> {
    use canvas_db::notify_store as ns;
    let pool = call.ctx.app.db.default_pool();
    let names = ["Appointment Reserved By User", "Appointment Reserved For User"];
    if !cdb::has_any_notification(pool, &names).await? {
        return Ok(None);
    }
    let facts = ns::appointment_facts(pool, ag_id).await?;
    let is_group = matches!(participant, ContextRef::Group(_));
    let (reserved_by_user, mut for_user, by_user_observers, attendee_name, group_attendees) = match participant {
        ContextRef::User(student) => {
            let observers = ns::observing_students_in_course(pool, &[student], &facts.course_ids).await?;
            let mut for_user = vec![student];
            for_user.extend(observers.iter().copied());
            let name = ns::names(pool, "users", &[student]).await?.pop().unwrap_or_default();
            (student == viewer, for_user, observers, name, None)
        }
        ContextRef::Group(group_id) => {
            let Some(g) = ns::group_facts(pool, group_id).await? else { return Ok(None) };
            let by_user = match &facts.group_category {
                Some((gc_id, _)) => ns::user_group_in_category(pool, viewer, *gc_id).await? == Some(group_id),
                None => false,
            };
            let for_user = ns::group_participants_with_observers(pool, group_id, g.course_id).await?;
            let by_user_obs = ns::observing_students_in_course(pool, &[viewer], &facts.course_ids).await?;
            let member_names = ns::group_member_names(pool, group_id).await?;
            (by_user, for_user, by_user_obs, g.name, Some(crate::notifications::to_sentence(&member_names)))
        }
        _ => return Ok(None),
    };
    let root_account_id = match facts.all_course_ids.first() {
        Some(&c) => Some(ns::course_root_account_id(pool, c).await?),
        None => None,
    };
    let mut items = Vec::new();
    let mut recipients = Vec::new();
    let mut lists: Vec<(&str, Vec<i64>, bool)> = Vec::new();
    let instructors = ns::ag_instructor_ids(pool, &facts.all_course_ids, &facts.section_ids, is_group).await?;
    if reserved_by_user {
        // `appointment_reserved_by_user` to the instructors and observers
        let mut by_user = instructors.clone();
        by_user.extend(by_user_observers);
        lists.push((names[0], by_user, true));
    }
    // `appointment_reserved_for_user`: `participants(include_observers: true) - [@updating_user]`
    for_user.retain(|u| *u != viewer);
    if !for_user.is_empty() {
        lists.push((names[1], for_user, false));
    }
    for (name, users, by_user) in lists {
        if let Some((n, plan)) = crate::notifications::plan(pool, name, &users, root_account_id.unwrap_or(0)).await? {
            recipients.extend(plan.deliveries.iter().map(|d| d.user_id));
            items.push((n, plan, by_user));
        }
    }
    if items.is_empty() {
        return Ok(None);
    }
    let readers = ag_reservation_readers(call, ag_id, true, participant, &instructors).await?;
    let zones = crate::notifications::Zones::load(pool, &recipients, root_account_id.unwrap_or(0)).await?;
    let first_course_name = match facts.all_course_ids.first() {
        Some(&c) => ns::names(pool, "courses", &[c]).await?.pop().unwrap_or_default(),
        None => String::new(),
    };
    let mut user_courses = HashMap::new();
    for &uid in &recipients {
        if !user_courses.contains_key(&uid) {
            user_courses.insert(uid, ns::ag_contexts_for_user(pool, &facts.all_course_ids, uid).await?);
        }
    }
    Ok(Some(ReservedBroadcast {
        items,
        zones,
        root_account_id,
        ag_id,
        ppa: facts.participants_per_appointment,
        readers,
        title: slot.title.clone().unwrap_or_default(),
        start_at: slot.start_at,
        attendee: attendee_name,
        group_attendees,
        updating_user: ns::names(pool, "users", &[viewer]).await?.pop().unwrap_or_default(),
        first_course_name,
        user_courses,
    }))
}

async fn reserve_action(
    call: Call,
    raw_id: String,
    raw_participant_id: Option<String>,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let id = parse_id(&raw_id)?;
    let Some(event) = cdb::calendar_event_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if event.context_type != "AppointmentGroup" {
        return Ok(unauthorized(&call));
    }

    let (mut data, mut perm) =
        load_render_data(&call, &[event.clone()], &[event.context_id], Some(viewer_id), &[]).await?;
    // the error bodies render existing reservations, whose parents are the
    // group's slots
    let slots: Vec<CalendarEventRow> = data.ag_appointments.get(&event.context_id).into_iter().flatten().cloned().collect();
    for slot in slots.into_iter().chain([event.clone()]) {
        data.parent_events.entry(slot.id).or_insert(slot);
    }
    let ag = data
        .ags
        .get(&event.context_id)
        // `grants_right?(user, :reserve)` asks the nil `context` first
        .ok_or_else(|| Fallback::nil_method("grants_right?"))?;
    let ag_ctxs = data.ag_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    let ag_subs = data.ag_sub_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    let ag_r = data.ag_rights.get(&ag.id);

    let can_reserve = perm
        .ask(|p| {
            calendar_event_grants(p, &event, None, false, Some(UserId(viewer_id)), "reserve", ag_r)
        })
        .await?;
    if !can_reserve {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    if event.end_at.is_some_and(|e| e < now) && !ag_r.is_some_and(|r| r.manage) {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "message": "Cannot create or change reservation for past appointment" }),
        )));
    }

    let group_type = ag_participant_type(ag_subs) == "Group";
    let category_ids: Vec<i64> = ag_subs
        .iter()
        .filter(|s| s.sub_context_type.as_deref() == Some("GroupCategory"))
        .filter_map(|s| s.sub_context_id)
        .collect();

    let param_pid = match raw_participant_id
        .as_deref()
        .or_else(|| call.params.get("participant_id"))
    {
        // `Shard.relative_id_for(params[:participant_id], ...)`: nil (as if
        // absent) when Switchman can't read it
        Some(raw) => crate::api::find::integral_id_for(raw),
        None => None,
    };

    enum ParticipantTarget {
        User(i64),
        Group(i64),
    }

    let manages = ag_r.is_some_and(|r| r.manage);
    let target: Option<ParticipantTarget> = if let (Some(pid), true) = (param_pid, manages) {
        // Admin reserving on behalf of a possible participant
        if group_type {
            let groups = cdb::groups_in_categories(pool, &category_ids).await?;
            groups.iter().any(|g| g.id == pid).then_some(ParticipantTarget::Group(pid))
        } else {
            let course_ids: Vec<i64> = ag_ctxs
                .iter()
                .filter(|c| c.context_type.as_deref() == Some("Course"))
                .filter_map(|c| c.context_id)
                .collect();
            let sec_ids: Vec<i64> = ag_subs
                .iter()
                .filter(|s| s.sub_context_type.as_deref() == Some("CourseSection"))
                .filter_map(|s| s.sub_context_id)
                .collect();
            let students = cdb::participating_student_ids(
                pool,
                &course_ids,
                (!sec_ids.is_empty()).then_some(sec_ids.as_slice()),
            )
            .await?;
            students.contains(&pid).then_some(ParticipantTarget::User(pid))
        }
    } else if group_type {
        // `participant_for`: the user's first current group in the first category
        let Some(&cat) = category_ids.first() else {
            return Err(Fallback::nil_method("id"));
        };
        let mine: Vec<i64> = cdb::user_current_groups(pool, viewer_id, None, None)
            .await?
            .into_iter()
            .filter(|g| g.group_category_id == Some(cat))
            .map(|g| g.id)
            .collect();
        mine.first()
            .filter(|gid| param_pid.is_none_or(|pid| pid == **gid))
            .map(|gid| ParticipantTarget::Group(*gid))
    } else {
        match data.ag_participant.get(&ag.id) {
            Some(ContextRef::User(uid)) if param_pid.is_none_or(|pid| pid == *uid) => Some(ParticipantTarget::User(*uid)),
            _ => None,
        }
    };

    let render_res_err = |msg: &str, existing: &[CalendarEventRow], data: &EventRenderData, p: &canvas_policy::Policy| -> Result<Response, Fallback> {
        let mut rlist = Vec::with_capacity(existing.len());
        let inc = vec!["child_events".to_string()];
        for r in existing {
            rlist.push(calendar_event_json(
                r,
                data,
                p,
                Some(viewer_id),
                call.ctx.domain_root_account.id,
                &call.origin,
                &EventJsonOpts {
                    includes: &inc,
                    excludes: &[],
                    appointment_group_id: Some(ag.id),
                    ..EventJsonOpts::default()
                },
            )?);
        }
        Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!([{
                "attribute": "reservation",
                "type": "calendar_event",
                "message": msg,
                "reservations": rlist
            }]),
        )))
    };

    let Some(participant) = target else {
        let res = perm.ask(|p| render_res_err("invalid participant", &[], &data, p)).await??;
        return Ok(res);
    };
    let (p_type, participant_id, p_code_str) = match participant {
        ParticipantTarget::Group(gid) => ("Group", gid, format!("group_{gid}")),
        ParticipantTarget::User(uid) => ("User", uid, format!("user_{uid}")),
    };
    let existing_res: Vec<CalendarEventRow> = data
        .ag_all_reservations
        .get(&ag.id)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|r| r.context_code.as_deref() == Some(p_code_str.as_str()))
        .cloned()
        .collect();

    let eligible = if p_type == "Group" {
        let group = cdb::groups_by_ids(pool, &[participant_id]).await?.pop();
        group.is_some_and(|g| ag_eligible_group(ag_ctxs, ag_subs, &g))
    } else {
        let p_codes = user_appointment_context_codes(pool, participant_id, ag.allow_observer_signup).await?;
        ag_eligible_user(ag, ag_ctxs, ag_subs, &p_codes)
    };
    if !eligible {
        let res = perm
            .ask(|p| render_res_err("ineligible participant", &existing_res, &data, p))
            .await??;
        return Ok(res);
    }

    let participant_ctx = match participant {
        ParticipantTarget::Group(gid) => ContextRef::Group(gid),
        ParticipantTarget::User(uid) => ContextRef::User(uid),
    };
    let reserved = plan_reserved(&call, &event, ag.id, participant_ctx, viewer_id).await?;
    let cancel_existing = call.params.boolean("cancel_existing");
    let mut canceled_broadcasts = Vec::new();
    let mut active_res = existing_res.clone();
    if cancel_existing {
        for r in &existing_res {
            if r.end_at.is_some_and(|e| e < now) {
                let res = perm
                    .ask(|p| render_res_err("cannot cancel past reservation", &existing_res, &data, p))
                    .await??;
                return Ok(res);
            }
        }
        // `reservation.updating_user = user; reservation.destroy`, broadcast once the
        // whole reservation commits
        for r in &existing_res {
            if let Some(b) = plan_reservation_delete(&call, r, ag.id, ag.workflow_state == "active", viewer_id, None).await? {
                canceled_broadcasts.push((b, r.id));
            }
        }
        for r in &existing_res {
            cdb::fill_calendar_event_user(pool, r.id, viewer_id).await?;
            cdb::soft_delete_calendar_event(pool, r.id, now).await?;
            if let Some(pid) = r.parent_calendar_event_id {
                let rem = cdb::calendar_events_by_parent_ids(pool, &[pid]).await?;
                if rem.is_empty() {
                    cdb::set_calendar_event_workflow_state(pool, pid, "active", now).await?;
                    cdb::touch_context(pool, "AppointmentGroup", ag.id, now).await?;
                }
            }
        }
        active_res.clear();
    }

    if let Some(max_p) = ag.max_appointments_per_participant {
        if active_res.len() as i32 >= max_p {
            let res = perm
                .ask(|p| render_res_err("participant has met per-participant limit", &active_res, &data, p))
                .await??;
            return Ok(res);
        }
    }

    let slot_children = cdb::calendar_events_by_parent_ids(pool, &[event.id]).await?;
    let slot_limit = if event.override_participants_per_appointment.unwrap_or(false) {
        event.participants_per_appointment
    } else {
        ag.participants_per_appointment
    };
    if let Some(lim) = slot_limit {
        if slot_children.len() as i32 >= lim {
            let res = perm
                .ask(|p| render_res_err("all slots filled", &active_res, &data, p))
                .await??;
            return Ok(res);
        }
    }
    if slot_children
        .iter()
        .any(|c| c.context_type == p_type && c.context_id == participant_id)
    {
        let res = perm
            .ask(|p| render_res_err("participant has already reserved this appointment", &active_res, &data, p))
            .await??;
        return Ok(res);
    }

    let comments = call.params.get("comments");
    let ecc = ag_ctxs
        .iter()
        .filter_map(|c| c.context_code.as_deref())
        .collect::<Vec<_>>()
        .join(",");
    let res_row = cdb::insert_calendar_event(
        pool,
        &NewCalendarEvent {
            title: event.title.as_deref(),
            description: event.description.as_deref(),
            location_name: event.location_name.as_deref(),
            location_address: event.location_address.as_deref(),
            start_at: event.start_at,
            end_at: event.end_at,
            context_id: participant_id,
            context_type: p_type,
            workflow_state: "locked",
            user_id: Some(viewer_id),
            // `populate_all_day_flag` runs before `populate_with_parent_event`
            // copies the times, so a reservation's flag stays nil
            all_day: None,
            all_day_date: None,
            context_code: &p_code_str,
            time_zone_edited: event.time_zone_edited.as_deref(),
            parent_calendar_event_id: Some(event.id),
            // populate_with_parent_event: only user appointments get the group's contexts
            effective_context_code: (p_type == "User" && !ecc.is_empty()).then_some(ecc.as_str()),
            participants_per_appointment: None,
            override_participants_per_appointment: None,
            comments,
            root_account_id: event.root_account_id,
            important_dates: event.important_dates,
            rrule: None,
            series_uuid: None,
            series_head: None,
            blackout_date: false,
            now,
        },
    )
    .await?;

    if event.workflow_state == "active" {
        cdb::set_calendar_event_workflow_state(pool, event.id, "locked", now).await?;
        cdb::touch_context(pool, &event.context_type, event.context_id, now).await?;
    }
    for (b, rid) in canceled_broadcasts {
        b.send(&call, rid, now).await.map_err(Fallback::after_write)?;
    }
    if let Some(b) = reserved {
        b.send(&call, res_row.id, now).await.map_err(Fallback::after_write)?;
    }

    let includes = vec!["child_events".to_string()];
    let (data2, mut perm2) =
        load_render_data(&call, &[res_row.clone()], &[ag.id], Some(viewer_id), &includes).await.map_err(Fallback::after_write)?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let body = perm2
        .ask(|p| {
            calendar_event_json(
                &res_row,
                &data2,
                p,
                Some(viewer_id),
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: &includes,
                    excludes: &[],
                    ..EventJsonOpts::default()
                },
            )
        })
        .await??;
    Ok(call.json(body))
}

// ============================================================================
// visible_contexts, save_selected_contexts, save_enabled_account_calendars, timetable
// ============================================================================

async fn visible_contexts_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = cdb::users_by_ids(pool, &[user_id]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };

    let selected: HashSet<String> = get_selected_calendar_contexts(pool, &user)
        .await?
        .unwrap_or_default()
        .into_iter()
        .collect();
    let nicknames = get_user_course_nicknames(pool, &user).await?;

    // Check high_contrast flag on user for custom_colors
    let base_perm = CalPerm::load(
        &call,
        &GroupScope {
            users: vec![UserId(user_id)],
            ..GroupScope::default()
        },
    )
    .await?;
    let hc_target = canvas_flags::Target::load(
        &base_perm.env,
        canvas_db::feature_flags::ContextRef::User(user_id),
    )
    .await?;
    let high_contrast = match hc_target {
        Some(t) => base_perm.env.feature_enabled(&t, "high_contrast").await?,
        None => false,
    };
    let custom_colors = get_user_custom_colors(pool, &user, high_contrast).await?;
    let observer_ag_flag = base_perm
        .feature_enabled_account(base_perm.site_admin, "observer_appointment_groups")
        .await?;

    // Pertinent courses (favorites first, sorted by name)
    let courses = cdb::user_pertinent_courses(pool, user_id, None, None).await?;
    let fav_ids: HashSet<i64> = cdb::user_favorite_course_ids(pool, user_id)
        .await?
        .into_iter()
        .collect();
    let names: Vec<String> = courses
        .iter()
        .map(|c| c.name.as_deref().unwrap_or("").to_string())
        .collect();
    let ranks = icu_ranks(pool, &names).await?;
    let mut keyed_courses: Vec<(u8, usize, CourseCalRow)> = ranks
        .into_iter()
        .zip(courses)
        .map(|(r, c)| {
            let fav = if fav_ids.contains(&c.id) { 0 } else { 1 };
            (fav, r, c)
        })
        .collect();
    keyed_courses.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let courses: Vec<CourseCalRow> = keyed_courses.into_iter().map(|(_, _, c)| c).collect();

    // Pertinent groups
    let raw_groups = cdb::user_current_groups(pool, user_id, None, None).await?;
    let currentish = cdb::user_currentish_enrollments(pool, user_id).await?;
    let groups: Vec<_> = raw_groups
        .into_iter()
        .filter(|g| {
            g.context_type != "Course"
                || currentish.iter().any(|e| {
                    e.course_id == g.context_id
                        && !matches!(e.workflow_state.as_str(), "inactive" | "completed")
                        && (e.course_workflow_state == "available"
                            || matches!(
                                e.kind.as_str(),
                                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                            ))
                })
        })
        .collect();

    // Load terms & sections & accounts for courses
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
    let course_ids: Vec<i64> = courses.iter().map(|c| c.id).collect();
    let all_secs = cdb::active_sections_for_courses(pool, &course_ids).await?;
    let all_sec_ids: Vec<i64> = all_secs.iter().map(|s| s.id).collect();
    let mut secs_by_course: HashMap<i64, Vec<_>> = HashMap::new();
    for s in all_secs {
        secs_by_course.entry(s.course_id).or_default().push(s);
    }

    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: course_ids.iter().copied().map(CourseId).collect(),
        course_sections: all_sec_ids,
        groups: groups.iter().map(|g| g.id).collect(),
        accounts: courses.iter().map(|c| AccountId(c.account_id)).collect(),
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let now = call.ctx.clock.now_naive();

    let contexts_json: Vec<Value> = perm
        .ask(|p| {
            let mut out = Vec::new();
            // 1. User itself
            let u_asset = format!("user_{user_id}");
            out.push(json!({
                "id": user_id.to_string(),
                "name": user.name,
                "asset_string": u_asset,
                "color": custom_colors.get(&u_asset),
                "selected": selected.contains(&u_asset),
                "allow_observers_in_appointment_groups": false,
                "can_create_appointment_groups": false,
            }));

            // 2. Courses (non-concluded)
            for c in &courses {
                if course_concluded(c, terms.get(&c.enrollment_term_id), now) {
                    continue;
                }
                let asset = format!("course_{}", c.id);
                let name = course_friendly_name(c)
                    .or_else(|| nicknames.get(&c.id).cloned())
                    .or_else(|| c.name.clone());
                let allow_obs = observer_ag_flag
                    && p.inherited_setting(
                        AccountId(c.account_id),
                        "allow_observers_in_appointment_groups",
                        false,
                    )
                    .0;
                let pc = &p.facts.courses[&CourseId(c.id)];
                let can_create_ag = p.grants(pc, Some(UserId(user_id)), "manage_calendar");

                let vis = course_section_visibility(p, pc, UserId(user_id), true);
                let c_secs = secs_by_course.get(&c.id).map(Vec::as_slice).unwrap_or(&[]);
                let sections: Vec<Value> = c_secs
                    .iter()
                    .filter(|s| match &vis {
                        None => true,
                        Some(ids) => ids.contains(&s.id),
                    })
                    .map(|s| {
                        let s_asset = format!("course_section_{}", s.id);
                        let s_can = p
                            .facts
                            .group_facts
                            .course_sections
                            .get(&s.id)
                            .is_some_and(|ps| p.grants(ps, Some(UserId(user_id)), "manage_calendar"));
                        json!({
                            "id": s.id.to_string(),
                            "name": s.name,
                            "asset_string": s_asset,
                            "selected": selected.contains(&s_asset),
                            "can_create_appointment_groups": s_can,
                        })
                    })
                    .collect();

                out.push(json!({
                    "id": c.id.to_string(),
                    "name": name,
                    "asset_string": asset,
                    "color": custom_colors.get(&asset),
                    "selected": selected.contains(&asset),
                    "allow_observers_in_appointment_groups": allow_obs,
                    "can_create_appointment_groups": can_create_ag,
                    "sections": sections,
                }));
            }

            // 3. Groups
            for g in &groups {
                let asset = format!("group_{}", g.id);
                out.push(json!({
                    "id": g.id.to_string(),
                    "name": g.name,
                    "asset_string": asset,
                    "color": custom_colors.get(&asset),
                    "selected": selected.contains(&asset),
                    "allow_observers_in_appointment_groups": false,
                    "can_create_appointment_groups": false,
                }));
            }
            out
        })
        .await?;

    Ok(call.json(json!({ "contexts": contexts_json })))
}

async fn save_selected_contexts_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = cdb::users_by_ids(pool, &[user_id]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };

    let val = match call.params.value("selected_contexts") {
        None | Some(Param::Null) => YVal::Nil,
        Some(Param::List(items)) => YVal::Array(
            items
                .iter()
                .filter_map(|p| p.text().map(|s| YVal::Str(s.to_string())))
                .collect(),
        ),
        Some(p) => match p.text() {
            Some(s) => YVal::Str(s.to_string()),
            None => YVal::Nil,
        },
    };
    set_user_pref(
        pool,
        &user,
        "selected_calendar_contexts",
        val,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({ "status": "ok" })))
}

async fn save_enabled_account_calendars_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    if call.params.has("mark_feature_as_seen") {
        let Some(user) = cdb::users_by_ids(pool, &[user_id]).await?.pop() else {
            return Ok(call.error(ApiError::NotFound));
        };
        let seen = call.params.boolean("mark_feature_as_seen");
        set_user_pref(pool, &user, "account_calendar_events_seen", YVal::Bool(seen), now).await?;
    }
    if call.params.has("enabled_account_calendars") {
        let Some(user) = cdb::users_by_ids(pool, &[user_id]).await?.pop() else {
            return Ok(call.error(ApiError::NotFound));
        };
        let val = match call.params.value("enabled_account_calendars") {
            None | Some(Param::Null) => YVal::Nil,
            Some(Param::List(items)) => YVal::Array(
                items
                    .iter()
                    .filter_map(|p| p.text().map(|s| YVal::Str(s.to_string())))
                    .collect(),
            ),
            Some(p) => match p.text() {
                Some(s) => YVal::Str(s.to_string()),
                None => YVal::Nil,
            },
        };
        set_user_pref(pool, &user, "enabled_account_calendars", val, now).await?;
    }
    Ok(call.json(json!({ "status": "ok" })))
}

async fn get_course_timetable_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // `get_context`: `api_find(Course.active, params[:course_id])`
    let course_id = crate::api::find::course_id(&call, &raw_course_id).await?.unwrap_or(crate::api::find::NO_ROW);
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = cdb::courses_by_ids(pool, &[course_id]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if course.workflow_state == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }

    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course_id)],
                Some(UserId(user_id)),
                "manage_calendar",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let json_val = match course.settings.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let y = crate::api::raised::yaml(raw)?;
            match y.get("timetable_data") {
                Some(td) => crate::api::raised::yaml_json_utc(td)?,
                None => json!({}),
            }
        }
        _ => json!({}),
    };
    Ok(call.json(json_val))
}

async fn set_course_timetable_events_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
) -> Outcome {
    use canvas_jobs::ruby::{
        PerformableMethod, RubyJob, RubyOptions, RubyValue, enqueue as enqueue_ruby,
        naive_utc_to_yaml_time, shard_id_from_default,
    };

    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // `get_context`: `api_find(Course.active, params[:course_id])`
    let course_id = crate::api::find::course_id(&call, &raw_course_id).await?.unwrap_or(crate::api::find::NO_ROW);
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = cdb::courses_by_ids(pool, &[course_id]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if course.workflow_state == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }

    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course_id)],
                Some(UserId(user_id)),
                "manage_calendar",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let section_id: Option<i64> = if let Some(raw_sid) = call.params.get("course_section_id") {
        let secs: Vec<i64> = cdb::active_sections_for_courses(pool, &[course_id]).await?.iter().map(|s| s.id).collect();
        let Some(sid) = super::api_find_section(&call.ctx, Some((course_id, &secs)), raw_sid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        Some(sid)
    } else {
        None
    };

    let event_items: Vec<&crate::api::Param> = match call.params.value("events") {
        Some(crate::api::Param::List(items)) => items.iter().collect(),
        Some(other @ crate::api::Param::Hash(map)) => {
            // Rack indexed hash: {"0" => {...}, "1" => {...}}
            let mut indexed: Vec<(usize, &crate::api::Param)> = Vec::new();
            for (k, v) in map {
                let Ok(idx) = k.parse::<usize>() else {
                    return Err(Fallback::no_method_on("map", other));
                };
                indexed.push((idx, v));
            }
            indexed.sort_by_key(|(i, _)| *i);
            indexed.into_iter().map(|(_, v)| v).collect()
        }
        None | Some(crate::api::Param::Null) => return Err(Fallback::nil_method("map")),
        Some(other) => return Err(Fallback::no_method_on("map", other)),
    };

    let ctx_asset = match section_id {
        Some(sid) => format!("course_section_{sid}"),
        None => format!("course_{course_id}"),
    };

    let mut parsed_events: Vec<RubyValue> = Vec::with_capacity(event_items.len());
    let mut codes: HashSet<String> = HashSet::with_capacity(event_items.len());
    let mut errors: Vec<&'static str> = Vec::new();
    let mut missing_dates = false;

    // `CanvasTime.try_parse(hash[key])` in `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let parse_dt = |p: Option<&crate::api::Param>| -> Result<Option<NaiveDateTime>, Fallback> {
        match p.and_then(crate::api::Param::text) {
            Some(s) => Ok(crate::time_parse::try_parse(&zone, s, now)?),
            None => Ok(None),
        }
    };
    // `Time.zone`, the one TimeZone object every value's `zone` aliases
    let mut zone_seen = false;
    let mut twz = |t: NaiveDateTime| {
        let zone_value = if std::mem::replace(&mut zone_seen, true) {
            RubyValue::Alias(1)
        } else {
            RubyValue::Anchor(1, Box::new(RubyValue::Object {
                class: "ActiveSupport::TimeZone".into(),
                ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str(zone.iana.clone()))],
            }))
        };
        RubyValue::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (RubyValue::Str("utc".into()), RubyValue::Time(naive_utc_to_yaml_time(t))),
                (RubyValue::Str("zone".into()), zone_value),
                (RubyValue::Str("time".into()), RubyValue::Time(naive_utc_to_yaml_time(zone.utc_to_local(t)))),
            ],
        }
    };

    for item in event_items {
        let crate::api::Param::Hash(m) = item else {
            return Err(Fallback::no_method_on("to_unsafe_h", item));
        };
        let start_dt = parse_dt(m.get("start_at"))?;
        let end_dt = parse_dt(m.get("end_at"))?;
        let (Some(sdt), Some(edt)) = (start_dt, end_dt) else {
            missing_dates = true;
            continue;
        };
        // `params[:events].map(&:to_unsafe_h)`: every key in order, the
        // dates as TimeWithZone, then `hash[:code] ||= ...`
        let mut h = Vec::with_capacity(m.len() + 1);
        for (k, v) in m.iter() {
            let value = match k.as_str() {
                "start_at" => twz(sdt),
                "end_at" => twz(edt),
                _ => crate::routes::migrations::param_to_ruby_value(v),
            };
            h.push((RubyValue::Str(k.clone()), value));
        }
        let code = match m.get("code").filter(|v| !matches!(v, crate::api::Param::Null)) {
            Some(v) => crate::api::Param::text(v).unwrap_or_default().to_string(),
            None => {
                let c = format!("{ctx_asset}_{}-{}", sdt.and_utc().timestamp(), edt.and_utc().timestamp());
                h.push((RubyValue::Str("code".into()), RubyValue::Str(c.clone())));
                c
            }
        };
        codes.insert(code);
        parsed_events.push(RubyValue::HashWithIndifferentAccess(h));
    }

    if missing_dates {
        errors.push("start_at and end_at are required");
    }
    if !missing_dates && codes.len() != parsed_events.len() {
        errors.push("events (or codes) are not unique");
    }
    if !errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": errors }),
        )));
    }

    let course_ref = RubyValue::ActiveRecord {
        class: "Course".into(),
        id: course_id,
    };
    let section_ref = match section_id {
        Some(sid) => RubyValue::ActiveRecord {
            class: "CourseSection".into(),
            id: sid,
        },
        None => RubyValue::Nil,
    };
    let event_ctx_ref = match section_id {
        Some(sid) => RubyValue::ActiveRecord {
            class: "CourseSection".into(),
            id: sid,
        },
        None => course_ref.clone(),
    };
    let ivars = vec![
        (RubyValue::Str("course".into()), course_ref),
        (RubyValue::Str("course_section".into()), section_ref),
        (RubyValue::Str("event_context".into()), event_ctx_ref),
    ];
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_object(
            "Courses::TimetableEventBuilder",
            ivars,
            "create_or_update_events",
        )
        .arg(RubyValue::Array(parsed_events))
        .sender(canvas_jobs::ruby::Sender::Other),
    );
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let opts = RubyOptions {
        shard_id: shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    let now = call.ctx.clock.now_naive();
    let mut conn = pool.acquire().await.map_err(crate::api::raised::db_err)?;
    enqueue_ruby(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(call.json(json!({ "status": "ok" })))
}

/// `LinkedAttachmentHandler` after one event of a series is saved: only when
/// its description changed (or it's new).
async fn sync_event_associations(
    call: &Call,
    id: i64,
    old_description: Option<&str>,
    row: &CalendarEventRow,
    inserted: bool,
) -> Result<(), Fallback> {
    if !inserted && old_description == row.description.as_deref() {
        return Ok(());
    }
    let a = super::plan_event_associations(
        call,
        row.description.as_deref(),
        (!inserted).then_some(id),
        (row.context_type.as_str(), row.context_id),
        row.root_account_id,
    )
    .await?;
    a.apply(&crate::user_content::Req::from(call), id).await
}

/// `CalendarEventsApiController#set_course_timetable` with `Courses::TimetableEventBuilder`.
async fn set_course_timetable_action(call: Call, raw_course_id: String, lang: Option<String>) -> Outcome {
    use crate::api::Param;
    use crate::after_write::RubyError;
    use canvas_jobs::ruby::{
        PerformableMethod, RubyJob, RubyOptions, RubyValue, enqueue as enqueue_ruby, naive_utc_to_yaml_time,
        shard_id_from_default,
    };

    english(&call, lang.as_deref()).await?;
    let user_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // `get_context`: `api_find(Course.active, params[:course_id])`
    let course_id = crate::api::find::course_id(&call, &raw_course_id).await?.unwrap_or(crate::api::find::NO_ROW);
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = cdb::courses_by_ids(pool, &[course_id]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if course.workflow_state == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: vec![CourseId(course_id)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(user_id)), "manage_calendar"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // `Time.zone` (the request's) holds the stored defaults; the course's zone builds events
    let req_tz = crate::time_parse::request_zone(&call.ctx).await?;
    let root_layout = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let root_tz = crate::time_parse::account_zone(root_layout.as_ref().and_then(|r| r.default_time_zone.as_deref()));
    // `course.time_zone`: its own if `TimeZone[]` knows it, else the root's
    let course_tz = course.time_zone.as_deref().and_then(crate::time_parse::known_zone).unwrap_or(root_tz);
    let now = call.ctx.clock.now_naive();

    let timetables = match call.params.value("timetables") {
        Some(crate::api::Param::Hash(h)) => h,
        None | Some(crate::api::Param::Null) => return Err(Fallback::nil_method("to_unsafe_h")),
        Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
    };
    let sections = cdb::timetable_sections(pool, course_id).await?;
    let term = cdb::terms_by_ids(pool, &[course.enrollment_term_id]).await?.pop();

    const WEEKDAYS: [(&str, &str); 14] = [
        ("sunday", "Sun"), ("monday", "Mon"), ("tuesday", "Tue"), ("wednesday", "Wed"), ("thursday", "Thu"),
        ("friday", "Fri"), ("saturday", "Sat"), ("su", "Sun"), ("m", "Mon"), ("t", "Tue"), ("w", "Wed"),
        ("th", "Thu"), ("f", "Fri"), ("s", "Sat"),
    ];
    const WDAY: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const ALLOWED: [&str; 6] = ["weekdays", "course_start_at", "course_end_at", "start_time", "end_time", "location_name"];

    // `params[:timetables].to_unsafe_h` keeps JSON types in course settings.
    fn stored(value: &Param) -> RubyValue {
        match value {
            Param::Str(s) => RubyValue::Str(s.clone()),
            Param::Null => RubyValue::Nil,
            Param::Bool(v) => RubyValue::Bool(*v),
            Param::Num(n) => n.parse().map(RubyValue::Int)
                .unwrap_or_else(|_| RubyValue::Float(n.parse().unwrap_or_default())),
            Param::List(items) => RubyValue::Array(items.iter().map(stored).collect()),
            Param::Hash(h) => RubyValue::HashWithIndifferentAccess(
                h.iter().map(|(k, v)| (RubyValue::Str(k.clone()), stored(v))).collect(),
            ),
        }
    }
    fn class(value: &Param) -> &'static str {
        match value {
            Param::Str(_) => "String",
            Param::Null => "nil",
            Param::Bool(true) => "true",
            Param::Bool(false) => "false",
            Param::Num(n) if n.contains(['.', 'e', 'E']) => "Float",
            Param::Num(_) => "Integer",
            Param::List(_) => "Array",
            Param::Hash(_) => "ActiveSupport::HashWithIndifferentAccess",
        }
    }
    fn truthy(v: &&Param) -> bool {
        !matches!(v, Param::Null | Param::Bool(false))
    }

    struct Timetable {
        fields: Vec<(String, Param)>,
        weekdays: Vec<usize>,
        start: String,
        end: String,
        location: Option<RubyValue>,
        // Only default dates are TimeWithZone values. Explicit dates keep
        // their input type through validation, serialization and generation.
        defaults: [Option<(NaiveDateTime, String)>; 2],
    }
    const DATE_KEYS: [&str; 2] = ["course_start_at", "course_end_at"];
    struct Builder {
        key: String,
        section: Option<i64>,
        timetables: Vec<Timetable>,
    }

    // `process_and_validate_timetables` per section, answering 400 on the first errors
    let mut builders: Vec<Builder> = Vec::new();
    for (key, val) in timetables {
        let crate::api::Param::List(items) = val else {
            return match val {
                crate::api::Param::Hash(_) => Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'slice!' for an instance of Array".into(),
                )),
                _ => Err(Fallback::no_method_on("each", val)),
            };
        };
        let section = if key == "all" {
            None
        } else {
            let ids: Vec<i64> = sections.iter().map(|s| s.0).collect();
            let id = super::api_find_section(&call.ctx, Some((course_id, &ids)), key).await?;
            let found = sections.iter().find(|s| Some(s.0) == id);
            match found {
                Some(s) => Some(s.clone()),
                None => return Ok(call.error(ApiError::NotFound)),
            }
        };
        let mut errors: Vec<&'static str> = Vec::new();
        let mut parsed = Vec::new();
        for item in items {
            let crate::api::Param::Hash(h) = item else {
                return match item {
                    crate::api::Param::Str(_) | crate::api::Param::List(_) => Err(Fallback::raised(
                        "ArgumentError",
                        "wrong number of arguments (given 6, expected 1..2)".into(),
                    )),
                    _ => Err(Fallback::no_method_on("slice!", item)),
                };
            };
            parsed.push(h);
        }
        for (key, error) in [("start_time", "invalid start time(s)"), ("end_time", "invalid end time(s)")] {
            for h in &parsed {
                let valid = match h.get(key).filter(truthy) {
                    Some(Param::Str(t)) => matches!(crate::time_parse::zone_parse(&req_tz, t, now), Ok(Some(_))),
                    None => false,
                    Some(v) => return Err(Fallback::raised("TypeError",
                        format!("no implicit conversion of {} into String", class(v)))),
                };
                if !valid {
                    errors.push(error);
                    break;
                }
            }
        }
        // the same attribute read is the same object: `course.start_at` twice is one
        let pick = |own: Option<NaiveDateTime>, own_key: String, c: Option<NaiveDateTime>, c_key: &str, t: Option<NaiveDateTime>, t_key: &str| {
            own.map(|v| (v, own_key))
                .or(c.map(|v| (v, c_key.to_string())))
                .or(t.map(|v| (v, t_key.to_string())))
        };
        let sid = section.as_ref().map_or(0, |s| s.0);
        let start_pick = pick(section.as_ref().and_then(|s| s.2), format!("section{sid}.start"), course.start_at, "course.start",
            term.as_ref().and_then(|t| t.start_at), "term.start");
        let end_pick = pick(section.as_ref().and_then(|s| s.3), format!("section{sid}.end"), course.conclude_at, "course.end",
            term.as_ref().and_then(|t| t.end_at), "term.end");
        let mut missing = [false; 2];
        let mut out = Vec::new();
        for h in parsed {
            // HashWithIndifferentAccess#slice! rebuilds in argument order.
            let mut fields: Vec<_> = ALLOWED.iter().filter_map(|&key| {
                h.get(key).map(|v| (key.to_string(), v.clone()))
            }).collect();
            let mut defaults = [start_pick.clone(), end_pick.clone()];
            for (i, key) in DATE_KEYS.iter().enumerate() {
                if h.get(*key).filter(truthy).is_some() {
                    defaults[i] = None;
                } else if defaults[i].is_none() {
                    missing[i] = true;
                } else if !h.contains_key(*key) {
                    fields.push((key.to_string(), Param::Null));
                }
            }
            let raw_wd = match h.get("weekdays") {
                Some(Param::Str(raw)) => raw,
                Some(Param::List(_)) => return Err(Fallback::raised("NoMethodError",
                    "undefined method 'strip' for an instance of Array".into())),
                Some(v) => return Err(Fallback::no_method_on("split", v)),
                None => return Err(Fallback::nil_method("split")),
            };
            let names: Vec<String> = raw_wd.trim_end_matches(',')
                .split_terminator(',')
                .map(|w| {
                    let w = w.trim().to_lowercase();
                    WEEKDAYS.iter().find(|(k, _)| *k == w).map(|(_, v)| v.to_string()).unwrap_or_else(|| {
                        let mut c = w.chars();
                        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
                    })
                })
                .collect();
            let idxs: Option<Vec<usize>> = names.iter().map(|n| WDAY.iter().position(|d| d == n)).collect();
            let wd_value = match &idxs {
                Some(_) => names.join(","),
                None => {
                    errors.push("weekdays are not valid");
                    String::new()
                }
            };
            if let Some(slot) = fields.iter_mut().find(|(f, _)| f == "weekdays") {
                slot.1 = Param::Str(wd_value);
            }
            if let (Some(start), Some(end), Some(weekdays)) = (
                h.get("start_time").and_then(Param::text), h.get("end_time").and_then(Param::text), idxs,
            ) {
                out.push(Timetable {
                    fields, weekdays, start: start.into(), end: end.into(),
                    location: h.get("location_name").filter(truthy).map(stored), defaults,
                });
            }
        }
        if missing[0] {
            errors.push("no start date found");
        }
        if missing[1] {
            errors.push("no end date found");
        }
        if !errors.is_empty() {
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": errors }))));
        }
        builders.push(Builder { key: key.clone(), section: section.map(|s| s.0), timetables: out });
    }

    // `@context.timetable_data = timetable_data; @context.save!`
    // the defaults are `TimeWithZone`s in `Time.zone`. Psych anchors an object
    // it meets twice: `Time.zone` itself, and a default read from the same
    // attribute. Anchors are numbered in the order of their first repeat.
    let occurrences: Vec<&str> =
        builders.iter().flat_map(|b| &b.timetables).flat_map(|t| {
            t.fields.iter().filter_map(|(k, _)| {
                let i = DATE_KEYS.iter().position(|key| *key == k)?;
                t.defaults[i].as_ref().map(|(_, src)| src.as_str())
            })
        }).collect();
    let mut anchors: HashMap<String, u32> = HashMap::new();
    {
        let mut seen: HashSet<String> = HashSet::new();
        let mut visit = |k: &str, anchors: &mut HashMap<String, u32>| {
            if !seen.insert(k.to_string()) {
                let n = anchors.len() as u32 + 1;
                anchors.entry(k.to_string()).or_insert(n);
                return false;
            }
            true
        };
        for k in &occurrences {
            if visit(k, &mut anchors) {
                visit("zone", &mut anchors);
            }
        }
    }
    let mut emitted: HashSet<String> = HashSet::new();
    let mut twz = |t: NaiveDateTime, src: &str| -> RubyValue {
        let wrap = |k: &str, v: RubyValue| match anchors.get(k) {
            Some(&n) => RubyValue::Anchor(n, Box::new(v)),
            None => v,
        };
        if !emitted.insert(src.to_string()) {
            return RubyValue::Alias(anchors[src]);
        }
        let zone = if emitted.insert("zone".into()) {
            wrap("zone", RubyValue::Object {
                class: "ActiveSupport::TimeZone".into(),
                ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str(req_tz.iana.clone()))],
            })
        } else {
            RubyValue::Alias(anchors["zone"])
        };
        wrap(src, RubyValue::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (RubyValue::Str("utc".into()), RubyValue::Time(naive_utc_to_yaml_time(t))),
                (RubyValue::Str("zone".into()), zone),
                (RubyValue::Str("time".into()), RubyValue::Time(naive_utc_to_yaml_time(req_tz.utc_to_local(t)))),
            ],
        })
    };
    let mut data: Vec<(RubyValue, RubyValue)> = Vec::new();
    for b in &builders {
        let mut list = Vec::new();
        for t in &b.timetables {
            let h = t.fields.iter().map(|(k, v)| {
                let date = DATE_KEYS.iter().position(|key| *key == k)
                    .and_then(|i| t.defaults[i].as_ref());
                let value = match date {
                    Some((time, src)) => twz(*time, src),
                    None => stored(v),
                };
                (RubyValue::Str(k.clone()), value)
            }).collect();
            list.push(RubyValue::HashWithIndifferentAccess(h));
        }
        data.push((RubyValue::Str(b.key.clone()), RubyValue::Array(list)));
    }
    let settings = match course.settings.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => match crate::api::raised::yaml(raw)? {
            YVal::Hash(h) => h,
            _ => vec![],
        },
        None => vec![],
    };
    let mut settings: Vec<(RubyValue, RubyValue)> =
        settings.into_iter().map(|(k, v)| (RubyValue::from(k), RubyValue::from(v))).collect();
    let key = RubyValue::Symbol("timetable_data".into());
    let value = RubyValue::HashWithIndifferentAccess(data);
    match settings.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = value,
        None => settings.push((key, value)),
    }

    // Rails saves before generating events, then enqueues each section
    // immediately. An error leaves that save and any earlier jobs intact.
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let opts = RubyOptions {
        shard_id: shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    cdb::update_course_settings(pool, course_id, &ryaml::encode_ruby(&RubyValue::Hash(settings)), now).await?;
    crate::after_write::note_context("Course", course_id);
    let fail = |class, message: String| Fallback::after_write(RubyError { class, message });
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    for b in &builders {
        let ctx_asset = match b.section {
            Some(sid) => format!("course_section_{sid}"),
            None => format!("course_{course_id}"),
        };
        let mut events: Vec<RubyValue> = Vec::new();
        let mut zone_emitted = false;
        let mut location_anchor = 1;
        let mut codes: HashSet<String> = HashSet::new();
        for t in &b.timetables {
            let first_event = events.len();
            for &wday in &t.weekdays {
                let explicit = |key| t.fields.iter().find(|(k, _)| k == key).map(|(_, v)| v);
                let course_start = match &t.defaults[0] {
                    Some((start, _)) => *start,
                    None => match explicit("course_start_at") {
                        Some(Param::Str(s)) if s.trim().is_empty() =>
                            return Err(fail("NoMethodError", "undefined method 'wday' for nil".into())),
                        Some(Param::Str(s)) => crate::time_parse::zone_parse(&req_tz, s, now)
                            .map_err(Fallback::after_write)?
                            .ok_or_else(|| fail("Date::Error", "invalid date".into()))?,
                        Some(other) => {
                            let receiver = if matches!(other, Param::Bool(_)) {
                                class(other).to_string()
                            } else {
                                format!("an instance of {}", class(other))
                            };
                            return Err(fail("NoMethodError", format!("undefined method 'to_date' for {receiver}")));
                        }
                        None => unreachable!("validated start date"),
                    },
                };
                let mut date = req_tz.utc_to_local(course_start).date();
                let cur = date.weekday().num_days_from_sunday() as i64;
                let mut offset = wday as i64 - cur;
                if offset < 0 {
                    offset += 7;
                }
                date += Duration::days(offset);
                let course_end = match &t.defaults[1] {
                    Some((end, _)) => *end,
                    None => {
                        let end = explicit("course_end_at").expect("validated end date");
                        if let Param::Num(n) = end {
                            // Date compares a numeric value as a Julian day.
                            if f64::from(date.num_days_from_ce()) + 1721424.5 >= n.parse().unwrap_or(0.0) {
                                continue;
                            }
                            return Err(fail("ArgumentError",
                                format!("comparison of ActiveSupport::TimeWithZone with {} failed", class(end))));
                        }
                        return Err(fail("ArgumentError", format!("comparison of Date with {} failed", class(end))));
                    }
                };
                while date.and_hms_opt(0, 0, 0).expect("midnight") < course_end {
                    let at = |time: &str| crate::time_parse::zone_parse(&course_tz, &format!("{date} {time}"), now)
                        .map_err(Fallback::after_write);
                    let (start, end) = (at(&t.start)?, at(&t.end)?);
                    let start = start.ok_or_else(|| fail("NoMethodError", "undefined method '>' for nil".into()))?;
                    if start > course_start && end.ok_or_else(|| fail("NoMethodError", "undefined method '<' for nil".into()))? < course_end {
                        let end = end.expect("end compared above");
                        let code = format!("{ctx_asset}_{}-{}", start.and_utc().timestamp(), end.and_utc().timestamp());
                        codes.insert(code.clone());
                        // `TimeWithZone`s in the course's zone, which they all share
                        let mut ev_twz = |t: NaiveDateTime| {
                            let zone = if events.is_empty() && !zone_emitted {
                                zone_emitted = true;
                                RubyValue::Anchor(1, Box::new(RubyValue::Object {
                                    class: "ActiveSupport::TimeZone".into(),
                                    ivars: vec![(RubyValue::Str("name".into()), RubyValue::Str(course_tz.iana.clone()))],
                                }))
                            } else {
                                RubyValue::Alias(1)
                            };
                            RubyValue::Object {
                                class: "ActiveSupport::TimeWithZone".into(),
                                ivars: vec![
                                    (RubyValue::Str("utc".into()), RubyValue::Time(naive_utc_to_yaml_time(t))),
                                    (RubyValue::Str("zone".into()), zone),
                                    (RubyValue::Str("time".into()), RubyValue::Time(naive_utc_to_yaml_time(course_tz.utc_to_local(t)))),
                                ],
                            }
                        };
                        let start_v = ev_twz(start);
                        let end_v = ev_twz(end);
                        let mut h = vec![
                            (RubyValue::Symbol("start_at".into()), start_v),
                            (RubyValue::Symbol("end_at".into()), end_v),
                        ];
                        if let Some(loc) = &t.location {
                            // All occurrences of a timetable reference the same
                            // location object. Psych aliases containers only.
                            let value = if events.len() == first_event
                                || !matches!(loc, RubyValue::Array(_) | RubyValue::HashWithIndifferentAccess(_))
                            {
                                loc.clone()
                            } else {
                                if events.len() == first_event + 1 {
                                    location_anchor += 1;
                                    if let RubyValue::Hash(first) = &mut events[first_event] {
                                        first[2].1 = RubyValue::Anchor(location_anchor, Box::new(loc.clone()));
                                    }
                                }
                                RubyValue::Alias(location_anchor)
                            };
                            h.push((RubyValue::Symbol("location_name".into()), value));
                        }
                        h.push((RubyValue::Symbol("code".into()), RubyValue::Str(code)));
                        events.push(RubyValue::Hash(h));
                    }
                    date += Duration::days(7);
                }
            }
        }
        if codes.len() != events.len() {
            return Err(fail("RuntimeError", "error creating timetable events events (or codes) are not unique".into()));
        }
        let section_id = b.section;
        let course_ref = RubyValue::ActiveRecord { class: "Course".into(), id: course_id };
        let section_ref = match section_id {
            Some(sid) => RubyValue::ActiveRecord { class: "CourseSection".into(), id: sid },
            None => RubyValue::Nil,
        };
        let event_ctx_ref = match section_id {
            Some(sid) => RubyValue::ActiveRecord { class: "CourseSection".into(), id: sid },
            None => course_ref.clone(),
        };
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_object(
                "Courses::TimetableEventBuilder",
                vec![
                    (RubyValue::Str("course".into()), course_ref),
                    (RubyValue::Str("course_section".into()), section_ref),
                    (RubyValue::Str("event_context".into()), event_ctx_ref),
                ],
                "create_or_update_events",
            )
            .arg(RubyValue::Array(events))
            .sender(canvas_jobs::ruby::Sender::Other),
        );
        enqueue_ruby(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    }
    drop(conn);

    // delete timetable events for sections missing here
    let updated: HashSet<i64> = builders.iter().filter_map(|b| b.section).collect();
    let ignored: Vec<i64> = sections.iter().map(|s| s.0).filter(|id| !updated.contains(id)).collect();
    cdb::soft_delete_section_timetable_events(pool, &ignored, now).await.map_err(Fallback::after_write)?;
    Ok(call.json(json!({ "status": "ok" })))
}
