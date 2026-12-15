//! The part of `routes::calendar::events_api` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/calendar/events_api.rs.

use std::collections::{BTreeSet, HashMap, HashSet};
use canvas_db::calendar_rows as cdb;
use canvas_db::calendar_rows::CalendarEventRow;
use canvas_db::groups_collab_store as gdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::group::{GroupNeed, GroupRows};
use canvas_serializers::{Need, Rows};
use super::json::EventRenderData;
use super::{CalPerm, ContextRef, ag_eligible_group, ag_eligible_user, ag_participant_type, ag_rights, get_user_course_nicknames, needs_api_user_content, user_appointment_context_codes, user_manageable_appointment_context_codes};
use crate::api::{Call, Fallback};

// ============================================================================
// Shared event/AG data preloader
// ============================================================================

/// CalendarEvent#effective_context uses the first record returned by
/// Course.where(id: ids), which can differ from the first listed id.
pub async fn first_effective_courses(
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
pub async fn load_render_data<'a>(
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
