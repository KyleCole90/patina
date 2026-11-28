//! Assignment & SubAssignment calendar events (`type=assignment`, `type=sub_assignment`,
//! and `GET /api/v1/calendar_events/assignment_:id`) using `canvas-serializers`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use axum::http::StatusCode;
use canvas_db::calendar_rows::{
    self as cdb, CalendarAssignmentQuery, CalendarAssignmentStub, CourseCalRow, DateFilter,
};
use canvas_db::serializer_assignment_rows as adb;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{
    AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentSubmission, AssignmentView,
};
use canvas_serializers::{Unported, View};
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::json::{fmt_date, fmt_time, opt_str};
use super::tz::CalTz;
use super::{
    CalPerm, ContextRef, Outcome, course_color, course_friendly_name, get_user_course_nicknames,
    html_needs_ruby_rewrite, invalid_page, param_strings, parse_id, unauthorized,
};
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::policy_flags::PolicyFlags;

/// Policy loader with coursework facts for assignment serialization and permissions.
pub(crate) struct CwCalPerm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
    pub site_admin: i64,
}

impl<'a> CwCalPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
    ) -> Result<CwCalPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("no site admin"))?
            .id;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = load_groups(pool, &scope).await?;
        coursework_facts::load(pool, &mut facts, cw).await?;
        Ok(CwCalPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
            site_admin,
        })
    }

    pub async fn ask<T>(&mut self, mut f: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| f(&Policy::new(facts, features, now)))
            .await?)
    }

    #[allow(dead_code)]
    pub async fn feature_enabled_account(
        &self,
        account_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let target = Target::account(&self.env, account_id).await?;
        Ok(self.env.feature_enabled(&target, flag).await?)
    }
}

async fn account_flag(env: &Env<'_>, account_id: i64, flag: &str) -> Result<bool, Fallback> {
    let target = Target::account(env, account_id).await?;
    Ok(env.feature_enabled(&target, flag).await?)
}

async fn course_flag(env: &Env<'_>, course_id: i64, flag: &str) -> Result<bool, Fallback> {
    let Some(target) =
        Target::load(env, canvas_db::feature_flags::ContextRef::Course(course_id)).await?
    else {
        return Ok(false);
    };
    Ok(env.feature_enabled(&target, flag).await?)
}

/// First `jwt_encryption_keys` entry from `config/security.yml`.
pub(crate) fn jwt_encryption_key() -> Result<&'static str, Fallback> {
    static KEY: OnceLock<Option<String>> = OnceLock::new();
    let opt = KEY.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let path = std::path::Path::new(&root).join("config/security.yml");
        let text = std::fs::read_to_string(path).ok()?;
        let mut in_keys = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("jwt_encryption_keys:") {
                in_keys = true;
                continue;
            }
            if in_keys {
                if let Some(rest) = trimmed.strip_prefix("- ") {
                    let k = rest.trim().trim_matches('\'').trim_matches('"');
                    if k.len() == 64 {
                        return Some(k.to_string());
                    }
                } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
                    in_keys = false;
                }
            }
        }
        None
    });
    opt.as_deref().ok_or(Fallback("jwt_encryption_key missing"))
}

pub(crate) fn encryption_key(call: &Call) -> Result<&str, Fallback> {
    call.ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .ok_or(Fallback("encryption_key missing"))
}

/// One expanded assignment calendar event (either base assignment or an overridden copy).
struct ExpandedAssignment {
    base_id: i64,
    effective: adb::Assignment,
    applied_overrides: Vec<adb::AssignmentOverride>,
    /// True when `overridden_for(user)` was applied (student), false for teacher/admin clones.
    is_student_override: bool,
}

/// The stubs `assignment_scope(user)` selects for `selected_contexts`, with the
/// courses they came from, or `None` when there are none.
#[allow(clippy::too_many_arguments)]
async fn visible_assignment_stubs(
    call: &Call,
    flag_env: &Env<'_>,
    target_user_id: Option<i64>,
    selected_contexts: &[ContextRef],
    public_to_auth: bool,
    date_filter: DateFilter,
    important_dates: bool,
    sub_assignment: bool,
    submission_types: &[String],
    exclude_submission_types: &[String],
) -> Result<Option<(Vec<CalendarAssignmentStub>, Vec<CourseCalRow>)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let course_ids: Vec<i64> = selected_contexts
        .iter()
        .filter_map(|c| match c {
            ContextRef::Course(id) => Some(*id),
            _ => None,
        })
        .collect();

    if course_ids.is_empty() {
        return Ok(None);
    }

    let courses_vec = cdb::courses_by_ids(pool, &course_ids).await?;

    // Determine which courses have `discussion_checkpoints` enabled (`applies_to: Account`).
    let mut checkpoint_courses: Vec<i64> = Vec::new();
    for c in &courses_vec {
        if account_flag(flag_env, c.account_id, "discussion_checkpoints").await? {
            checkpoint_courses.push(c.id);
        }
    }

    let active_course_ids: Vec<i64> = if sub_assignment {
        course_ids
            .iter()
            .copied()
            .filter(|id| checkpoint_courses.contains(id))
            .collect()
    } else {
        course_ids.clone()
    };

    if active_course_ids.is_empty() {
        return Ok(None);
    }

    // Partition courses by `view_unpublished_items` permission for `target_user_id`.
    let scope = GroupScope {
        users: target_user_id.map(UserId).into_iter().collect(),
        courses: active_course_ids.iter().copied().map(CourseId).collect(),
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(call, &scope).await?;
    let (view_unpublished, published_only): (Vec<i64>, Vec<i64>) = perm
        .ask(|p| {
            let mut vu = Vec::new();
            let mut po = Vec::new();
            for &cid in &active_course_ids {
                let can_vu = p
                    .facts
                    .courses
                    .get(&CourseId(cid))
                    .is_some_and(|c| p.grants(c, target_user_id.map(UserId), "view_unpublished_items"));
                if can_vu {
                    vu.push(cid);
                } else {
                    po.push(cid);
                }
            }
            (vu, po)
        })
        .await?;

    let mut stubs = cdb::list_calendar_assignments(
        pool,
        &CalendarAssignmentQuery {
            view_unpublished_courses: &view_unpublished,
            published_only_courses: &published_only,
            checkpoint_courses: &checkpoint_courses,
            sub_assignment,
            submission_types,
            exclude_submission_types,
            date_filter,
            important_dates,
        },
    )
    .await?;

    if stubs.is_empty() {
        return Ok(None);
    }

    // Differentiated assignments visibility filter (`assignment_context_scope` lines 1783-1807).
    if !public_to_auth {
        if let Some(uid) = target_user_id {
            if !published_only.is_empty() {
                let obs_rows = cdb::user_all_observer_enrollments(pool, uid).await?;
                let mut student_ids: Vec<i64> = vec![uid];
                let mut courses_to_not_filter: HashSet<i64> = HashSet::new();
                for (cid, assoc) in obs_rows {
                    if let Some(sid) = assoc {
                        if !student_ids.contains(&sid) {
                            student_ids.push(sid);
                        }
                    } else {
                        courses_to_not_filter.insert(cid);
                    }
                }
                let courses_to_filter: HashSet<i64> = published_only
                    .iter()
                    .copied()
                    .filter(|cid| !courses_to_not_filter.contains(cid))
                    .collect();

                if !courses_to_filter.is_empty() {
                    let check_ids: Vec<i64> = stubs
                        .iter()
                        .filter(|s| courses_to_filter.contains(&s.context_id))
                        .map(|s| s.id)
                        .collect();
                    if !check_ids.is_empty() {
                        let vis_need = AssignmentNeed {
                            assignments: check_ids.clone(),
                            users: student_ids.clone(),
                            viewer: Some(uid),
                            ..AssignmentNeed::default()
                        };
                        let vis_rows =
                            AssignmentRows::load(pool, &vis_need, domain_root, now).await?;
                        let (gscope, cw_scope) = vis_rows.policy_scopes(Some(uid), domain_root);
                        let mut gscope = gscope;
                        for &sid in &student_ids {
                            if !gscope.users.contains(&UserId(sid)) {
                                gscope.users.push(UserId(sid));
                            }
                        }
                        let mut vperm = CwCalPerm::load(call, &gscope, &cw_scope).await?;
                        let enc_key = encryption_key(call)?.to_string();
                        let jwt_key = jwt_encryption_key()?;
                        let visible_set: HashSet<i64> = vperm
                            .ask(|p| {
                                let v = View {
                                    p,
                                    rows: &vis_rows.base,
                                    viewer: Some(uid),
                                    domain_root,
                                    origin: &call.origin,
                                };
                                let av = AssignmentView {
                                    view: &v,
                                    rows: &vis_rows,
                                    encryption_key: &enc_key,
                                    jwt_key,
                                };
                                check_ids
                                    .iter()
                                    .copied()
                                    .filter(|aid| {
                                        vis_rows.assignments.get(aid).is_some_and(|a| {
                                            student_ids
                                                .iter()
                                                .any(|&sid| av.assignment_visible_to_user(a, Some(sid)))
                                        })
                                    })
                                    .collect()
                            })
                            .await?;
                        stubs.retain(|s| {
                            !courses_to_filter.contains(&s.context_id)
                                || visible_set.contains(&s.id)
                        });
                    }
                }
            }
        }
    }

    Ok(Some((stubs, courses_vec)))
}

/// `CalendarEventsApiController#render_events_for_user` when `type` is `assignment` or `sub_assignment`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn render_assignment_events_for_user(
    call: &Call,
    target_user_id: Option<i64>,
    selected_contexts: &[ContextRef],
    public_to_auth: bool,
    date_filter: DateFilter,
    all_events: bool,
    undated: bool,
    start_date: Option<NaiveDateTime>,
    end_date: Option<NaiveDateTime>,
    important_dates: bool,
    sub_assignment: bool,
    tz: &CalTz,
    errors: &Map<String, Value>,
    base_url: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    // Check `calendar_events_api_pagination_enhancements` feature flag (off by default).
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: call.ctx.app.test_mode,
    };
    let pagination_enhancements =
        account_flag(&flag_env, domain_root, "calendar_events_api_pagination_enhancements").await?;

    let submission_types = param_strings(&call.params, "submission_types");
    let exclude_submission_types = param_strings(&call.params, "exclude_submission_types");

    let Some((mut stubs, courses_vec)) = visible_assignment_stubs(
        call,
        &flag_env,
        target_user_id,
        selected_contexts,
        public_to_auth,
        date_filter,
        important_dates,
        sub_assignment,
        &submission_types,
        &exclude_submission_types,
    )
    .await?
    else {
        return empty_paginated(call, base_url, errors);
    };
    let courses_map: HashMap<i64, CourseCalRow> =
        courses_vec.iter().cloned().map(|c| (c.id, c)).collect();

    // Standard mode: `Api.paginate(scope, self, route_url)` before `apply_assignment_overrides`.
    // Enhanced pagination mode: cap at 1000 before overrides, then `Api.jsonapi_paginate` after.
    let mut pre_link = String::new();
    let page_stubs = if pagination_enhancements {
        if stubs.len() > 1000 {
            stubs.truncate(1000);
        }
        if !errors.is_empty() {
            let res = call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": errors }),
            ));
            return Ok(res);
        }
        &stubs[..]
    } else {
        let Some(page) = Page::from_params(&call.params, stubs.len()) else {
            return Ok(invalid_page(call));
        };
        pre_link = page.link_header(base_url, &call.params);
        if !errors.is_empty() {
            let res = call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": errors }),
            ));
            return Ok(api::with_link(res, &pre_link));
        }
        let slice = page.slice(&stubs);
        if slice.is_empty() {
            return Ok(api::with_link(call.json(Value::Array(vec![])), &pre_link));
        }
        slice
    };

    let includes = param_strings(&call.params, "include");
    let excludes = param_strings(&call.params, "excludes");
    let include_submission = includes.iter().any(|s| s == "submission");

    // Collect assignment IDs (plus parent_assignment_ids for sub_assignments).
    let page_ids: Vec<i64> = page_stubs.iter().map(|s| s.id).collect();
    let mut load_asg_ids: BTreeSet<i64> = page_ids.iter().copied().collect();
    if sub_assignment {
        for s in page_stubs {
            if let Some(pid) = s.parent_assignment_id {
                load_asg_ids.insert(pid);
            }
        }
    }

    // Load user submissions for `mark_submitted_assignments` & `include[]=submission`.
    let mut submitted_set: HashSet<i64> = HashSet::new();
    let mut best_sub_by_asg: HashMap<i64, i64> = HashMap::new();
    let mut sub_ids_to_load: Vec<i64> = Vec::new();
    if let Some(uid) = target_user_id {
        let subs = cdb::user_submissions_for_assignments(pool, uid, &page_ids).await?;
        let mut by_asg: HashMap<i64, Vec<(i64, Option<NaiveDateTime>)>> = HashMap::new();
        for (sid, aid, sat, stype) in subs {
            if stype.is_some() {
                submitted_set.insert(aid);
            }
            if include_submission {
                by_asg.entry(aid).or_default().push((sid, sat));
            }
        }
        if include_submission {
            for (aid, list) in by_asg {
                // Ruby: `subs.max_by(&:submitted_at)` (note: if any nil, fallback if >1)
                if list.len() > 1 && list.iter().any(|(_, sat)| sat.is_none()) {
                    return Err(Fallback("multiple submissions with nil submitted_at"));
                }
                if let Some(&(best_id, _)) = list.iter().max_by_key(|(_, sat)| *sat) {
                    best_sub_by_asg.insert(aid, best_id);
                    sub_ids_to_load.push(best_id);
                }
            }
        }
    }

    // Check if any course has `peer_review_allocation_and_grading` enabled.
    let mut pr_courses: HashSet<i64> = HashSet::new();
    for c in &courses_vec {
        if course_flag(&flag_env, c.id, "peer_review_allocation_and_grading").await? {
            pr_courses.insert(c.id);
        }
    }

    // Preload enrollment buckets for `apply_assignment_overrides` before loading AssignmentRows
    // so observed students are included in `need.users` and `gscope.users`.
    let page_course_ids: Vec<i64> = page_stubs
        .iter()
        .map(|s| s.context_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut student_courses: HashSet<i64> = HashSet::new();
    let mut admin_courses: HashSet<i64> = HashSet::new();
    let mut observer_courses: HashMap<i64, Vec<Option<i64>>> = HashMap::new();
    let mut obs_student_ids: Vec<i64> = Vec::new();
    if let Some(uid) = target_user_id {
        for (cid, kind, assoc) in
            cdb::precache_user_course_enrollments(pool, uid, &page_course_ids).await?
        {
            match kind.as_str() {
                "ObserverEnrollment" => {
                    if let Some(sid) = assoc {
                        if !obs_student_ids.contains(&sid) {
                            obs_student_ids.push(sid);
                        }
                    }
                    observer_courses.entry(cid).or_default().push(assoc);
                }
                "StudentEnrollment" | "StudentViewEnrollment" => {
                    student_courses.insert(cid);
                }
                _ => {
                    admin_courses.insert(cid);
                }
            }
        }
    }

    let need = AssignmentNeed {
        assignments: load_asg_ids.into_iter().collect(),
        users: obs_student_ids.clone(),
        submissions: sub_ids_to_load,
        viewer: target_user_id,
        include_needs_grading: true,
        include_peer_review: !pr_courses.is_empty(),
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, domain_root, now).await?;

    // Course nicknames for target_user
    let nicknames: HashMap<i64, String> = match target_user_id {
        Some(uid) => match cdb::users_by_ids(pool, &[uid]).await?.pop() {
            Some(u) => get_user_course_nicknames(pool, &u).await?,
            None => HashMap::new(),
        },
        None => HashMap::new(),
    };

    let (mut gscope, cw_scope) = rows.policy_scopes(target_user_id, domain_root);
    for &sid in &obs_student_ids {
        if !gscope.users.contains(&UserId(sid)) {
            gscope.users.push(UserId(sid));
        }
    }
    let mut cw_perm = CwCalPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    // Step 1: Expand overrides for each assignment on the page.
    let mut expanded: Vec<ExpandedAssignment> = cw_perm
        .ask(|p| {
            expand_page_assignments(
                page_stubs,
                &rows,
                p,
                target_user_id,
                &student_courses,
                &admin_courses,
                &observer_courses,
                important_dates,
                all_events,
                undated,
                start_date,
                end_date,
                tz,
            )
        })
        .await??;

    let link = if pagination_enhancements {
        let Some(page) = Page::from_params(&call.params, expanded.len()) else {
            return Ok(invalid_page(call));
        };
        let hdr = page.link_header(base_url, &call.params);
        let start = (page.current.saturating_sub(1) as usize)
            .saturating_mul(page.per_page as usize)
            .min(expanded.len());
        let end = start.saturating_add(page.per_page as usize).min(expanded.len());
        expanded = expanded.into_iter().skip(start).take(end - start).collect();
        hdr
    } else {
        pre_link
    };

    // Pre-rewrite HTML descriptions (`api_user_content`) for expanded items when not excluded.
    let mut rewritten_descs: HashMap<i64, Result<String, &'static str>> = HashMap::new();
    if !excludes.iter().any(|e| e == "description") {
        let loc_prefix = if sub_assignment { "sub_assignment" } else { "assignment" };
        for item in &expanded {
            if rewritten_descs.contains_key(&item.effective.id) {
                continue;
            }
            if let Some(desc) = item.effective.description.as_deref() {
                if !desc.is_empty() && html_needs_ruby_rewrite(desc) {
                    let loc = format!("{loc_prefix}_{}", item.effective.id);
                    let res = super::rewrite_api_user_content(
                        call,
                        desc,
                        "Course",
                        item.effective.context_id,
                        Some(("courses", item.effective.context_id)),
                        Some(&loc),
                        target_user_id,
                        false,
                    )
                    .await
                    .map_err(|Fallback(why)| why);
                    rewritten_descs.insert(item.effective.id, res);
                }
            }
        }
    }

    // Step 2: Render each expanded item by temporarily applying its overridden row into `rows.assignments`.
    let mut rendered: Vec<Value> = Vec::with_capacity(expanded.len());
    for item in expanded {
        let orig_row = rows.assignments.get(&item.base_id).cloned();
        rows.assignments.insert(item.base_id, item.effective.clone());

        let sub_id = best_sub_by_asg.get(&item.base_id).copied();
        let user_submitted = target_user_id.map(|_| submitted_set.contains(&item.base_id));
        let course_row = courses_map.get(&item.effective.context_id);
        let pr_flag = pr_courses.contains(&item.effective.context_id);

        let val = cw_perm
            .ask(|p| {
                let v = View {
                    p,
                    rows: &rows.base,
                    viewer: target_user_id,
                    domain_root,
                    origin: &call.origin,
                };
                let av = AssignmentView {
                    view: &v,
                    rows: &rows,
                    encryption_key: &enc_key,
                    jwt_key,
                };
                if sub_assignment {
                    build_sub_assignment_event_json(
                        &av,
                        &item.effective,
                        &item.applied_overrides,
                        course_row,
                        &nicknames,
                        sub_id,
                        user_submitted,
                        &excludes,
                        &call.origin,
                        Some(&rewritten_descs),
                    )
                } else {
                    build_assignment_event_json(
                        &av,
                        &item.effective,
                        &item.applied_overrides,
                        course_row,
                        &nicknames,
                        sub_id,
                        user_submitted,
                        pr_flag,
                        &excludes,
                        &call.origin,
                        Some(&rewritten_descs),
                    )
                }
            })
            .await??;

        if let Some(orig) = orig_row {
            rows.assignments.insert(item.base_id, orig);
        }
        rendered.push(val);
    }

    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

/// `CalendarEventsApiController#show` for `id = "assignment_<id>"`.
pub(crate) async fn show_assignment_event(
    call: &Call,
    raw_id: &str,
    viewer_id: i64,
) -> Outcome {
    let rest = raw_id
        .strip_prefix("assignment_")
        .ok_or(Fallback("invalid assignment id"))?;
    let aid = parse_id(rest)?;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let Some(stub) = cdb::calendar_assignment_by_id(pool, aid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if stub.workflow_state == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }

    let courses_vec = cdb::courses_by_ids(pool, &[stub.context_id]).await?;
    let course_row = courses_vec.first();

    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: call.ctx.app.test_mode,
    };
    let pr_flag = match course_row {
        Some(c) => course_flag(&flag_env, c.id, "peer_review_allocation_and_grading").await?,
        None => false,
    };

    let need = AssignmentNeed {
        assignments: vec![aid],
        viewer: Some(viewer_id),
        include_needs_grading: true,
        include_peer_review: pr_flag,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let Some(asg) = rows.assignments.get(&aid) else {
        return Ok(call.error(ApiError::NotFound));
    };

    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer_id), domain_root);
    let mut cw_perm = CwCalPerm::load(call, &gscope, &cw_scope).await?;
    let can_read = cw_perm
        .ask(|p| {
            let Some(pa) = p.facts.coursework.assignments.get(&aid) else {
                return false;
            };
            p.grants(pa, Some(UserId(viewer_id)), "read")
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(call));
    }

    let nicknames: HashMap<i64, String> = match cdb::users_by_ids(pool, &[viewer_id]).await?.pop() {
        Some(u) => get_user_course_nicknames(pool, &u).await?,
        None => HashMap::new(),
    };
    let excludes = param_strings(&call.params, "excludes");
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let mut rewritten_descs: HashMap<i64, Result<String, &'static str>> = HashMap::new();
    if !excludes.iter().any(|e| e == "description") {
        if let Some(desc) = asg.description.as_deref() {
            if !desc.is_empty() && html_needs_ruby_rewrite(desc) {
                let loc = format!("assignment_{}", asg.id);
                let res = super::rewrite_api_user_content(
                    call,
                    desc,
                    "Course",
                    asg.context_id,
                    Some(("courses", asg.context_id)),
                    Some(&loc),
                    Some(viewer_id),
                    false,
                )
                .await
                .map_err(|Fallback(why)| why);
                rewritten_descs.insert(asg.id, res);
            }
        }
    }

    let val = cw_perm
        .ask(|p| {
            let v = View {
                p,
                rows: &rows.base,
                viewer: Some(viewer_id),
                domain_root,
                origin: &call.origin,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            build_assignment_event_json(
                &av,
                asg,
                &[],
                course_row,
                &nicknames,
                None,
                None,
                pr_flag,
                &excludes,
                &call.origin,
                Some(&rewritten_descs),
            )
        })
        .await??;

    Ok(call.json(val))
}

/// Expands `page_stubs` via `apply_assignment_overrides` (`CalendarEventsApiController#apply_assignment_overrides`).
#[allow(clippy::too_many_arguments)]
fn expand_page_assignments(
    page_stubs: &[CalendarAssignmentStub],
    rows: &AssignmentRows,
    p: &Policy,
    target_user_id: Option<i64>,
    student_courses: &HashSet<i64>,
    admin_courses: &HashSet<i64>,
    observer_courses: &HashMap<i64, Vec<Option<i64>>>,
    important_dates: bool,
    all_events: bool,
    undated: bool,
    start_date: Option<NaiveDateTime>,
    end_date: Option<NaiveDateTime>,
    tz: &CalTz,
) -> Result<Vec<ExpandedAssignment>, Fallback> {
    let mut out = Vec::with_capacity(page_stubs.len());

    for stub in page_stubs {
        let Some(base) = rows.assignments.get(&stub.id) else {
            continue;
        };
        let active_ovs: Vec<&adb::AssignmentOverride> = rows
            .overrides
            .iter()
            .filter(|o| o.assignment_id == Some(base.id) && o.workflow_state == "active")
            .collect();

        if let Some(uid) = target_user_id {
            if student_courses.contains(&base.context_id) {
                // Student path: `assignment.overridden_for(user)` + `infer_all_day(Time.zone)`
                let applied = student_overrides_for_assignment(base, &active_ovs, rows, p, uid);
                let mut eff = apply_overrides_to_assignment(base, &applied);
                // `infer_all_day(Time.zone)` (AbstractAssignment#infer_all_day)
                if eff.due_at != base.due_at {
                    if let Some(due) = eff.due_at {
                        let local = tz.utc_to_local(due);
                        eff.all_day = local.hour() == 23 && local.minute() == 59;
                        eff.all_day_date = Some(local.date());
                    } else {
                        eff.all_day = false;
                        eff.all_day_date = None;
                    }
                }
                if !(important_dates && eff.important_dates && eff.due_at.is_none()) {
                    out.push(ExpandedAssignment {
                        base_id: base.id,
                        effective: eff,
                        applied_overrides: applied.into_iter().cloned().collect(),
                        is_student_override: true,
                    });
                }
                continue;
            }
        }

        // Non-student path (teacher / admin / observer / anonymous): `all_dates_visible_to(user)`
        if let Some(obs_assocs) = observer_courses.get(&base.context_id) {
            let obs_sids: Vec<i64> = obs_assocs.iter().flatten().copied().collect();
            if !obs_sids.is_empty() && !admin_courses.contains(&base.context_id) {
                // `DatesOverridable#observed_student_due_dates`: union of each observed student's
                // `all_dates_visible_to(student)` (overrides + base if !only_visible_to_overrides && empty).
                let mut seen_ov_ids: HashSet<i64> = HashSet::new();
                let mut obs_ovs: Vec<&adb::AssignmentOverride> = Vec::new();
                let mut show_base_for_obs = false;
                for &sid in &obs_sids {
                    let s_ovs = student_overrides_for_assignment(base, &active_ovs, rows, p, sid);
                    if s_ovs.is_empty() && !base.only_visible_to_overrides {
                        show_base_for_obs = true;
                    }
                    for ov in s_ovs {
                        if seen_ov_ids.insert(ov.id) {
                            obs_ovs.push(ov);
                        }
                    }
                }
                if obs_ovs.is_empty() && !show_base_for_obs {
                    out.push(ExpandedAssignment {
                        base_id: base.id,
                        effective: base.clone(),
                        applied_overrides: vec![],
                        is_student_override: false,
                    });
                    continue;
                }
                let mut produced = 0usize;
                for ov in &obs_ovs {
                    let eff = apply_overrides_to_assignment(base, &[*ov]);
                    out.push(ExpandedAssignment {
                        base_id: base.id,
                        effective: eff,
                        applied_overrides: vec![(*ov).clone()],
                        is_student_override: false,
                    });
                    produced += 1;
                }
                if show_base_for_obs {
                    let section_ov_count = obs_ovs
                        .iter()
                        .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
                        .count() as i64;
                    let active_sec_count = rows
                        .active_section_counts
                        .get(&base.context_id)
                        .copied()
                        .unwrap_or(0);
                    let all_sections_overridden =
                        section_ov_count > 0 && section_ov_count == active_sec_count;
                    if !all_sections_overridden || produced == 0 {
                        out.push(ExpandedAssignment {
                            base_id: base.id,
                            effective: base.clone(),
                            applied_overrides: vec![],
                            is_student_override: false,
                        });
                    }
                }
                continue;
            }
            if !active_ovs.is_empty() && !admin_courses.contains(&base.context_id) {
                // An observer following no one: `overrides_for(observer)` (adhoc, section
                // and course overrides that reach the observer's own enrollments); with
                // none, the base dates
                let Some(uid) = target_user_id else {
                    return Err(Fallback("observer assignment overrides in calendar"));
                };
                let my_sections: HashSet<i64> = p
                    .facts
                    .coursework
                    .cw_enrollments
                    .iter()
                    .filter(|e| {
                        e.course_id == CourseId(base.context_id)
                            && e.user_id == UserId(uid)
                            && e.workflow_state != "deleted"
                            && matches!(
                                e.kind,
                                canvas_policy::facts::EnrollmentType::Student
                                    | canvas_policy::facts::EnrollmentType::StudentView
                                    | canvas_policy::facts::EnrollmentType::Observer
                            )
                    })
                    .map(|e| e.course_section_id)
                    .collect();
                let mut applied: Vec<&adb::AssignmentOverride> = Vec::new();
                for o in &active_ovs {
                    let hit = match o.set_type.as_deref() {
                        Some("ADHOC") => rows.override_students.get(&o.id).is_some_and(|sids| sids.contains(&uid)),
                        Some("CourseSection") => o.set_id.is_some_and(|sid| my_sections.contains(&sid)),
                        Some("Course") => true,
                        Some("Noop") => false,
                        // `group_overrides` takes an unordered `.first` group; tags depend on the account
                        _ => return Err(Fallback("observer assignment overrides in calendar")),
                    };
                    if hit {
                        applied.push(o);
                    }
                }
                if applied.is_empty() {
                    out.push(ExpandedAssignment {
                        base_id: base.id,
                        effective: base.clone(),
                        applied_overrides: vec![],
                        is_student_override: false,
                    });
                }
                for ov in applied {
                    out.push(ExpandedAssignment {
                        base_id: base.id,
                        effective: apply_overrides_to_assignment(base, &[ov]),
                        applied_overrides: vec![ov.clone()],
                        is_student_override: false,
                    });
                }
                continue;
            }
        }

        let visible_ovs: Vec<&adb::AssignmentOverride> = match target_user_id {
            None => active_ovs.clone(),
            Some(uid) => {
                let is_course_admin = p
                    .facts
                    .courses
                    .get(&CourseId(base.context_id))
                    .is_some_and(|c| p.grants(c, Some(UserId(uid)), "read_as_admin"));
                if is_course_admin || admin_courses.contains(&base.context_id) {
                    let visible_users = visible_course_users(p, base.context_id, uid);
                    active_ovs
                        .iter()
                        .copied()
                        .filter(|o| {
                            if o.set_type.as_deref() == Some("Noop") {
                                return false;
                            }
                            if o.set_type.as_deref() == Some("ADHOC") {
                                return rows.override_students.get(&o.id).is_some_and(|sids| {
                                    sids.iter().any(|sid| match &visible_users {
                                        None => true,
                                        Some(set) => set.contains(sid),
                                    })
                                });
                            }
                            true
                        })
                        .collect()
                } else {
                    // Unassociated observer or non-enrolled user: all active overrides
                    active_ovs
                        .iter()
                        .copied()
                        .filter(|o| o.set_type.as_deref() != Some("Noop"))
                        .collect()
                }
            }
        };

        let show_base = !base.only_visible_to_overrides;
        if visible_ovs.is_empty() && !show_base {
            // `dates_list.empty?` -> Rails pushes base assignment
            out.push(ExpandedAssignment {
                base_id: base.id,
                effective: base.clone(),
                applied_overrides: vec![],
                is_student_override: false,
            });
            continue;
        }

        let mut produced_for_this = 0usize;
        for ov in &visible_ovs {
            let eff = apply_overrides_to_assignment(base, &[*ov]);
            out.push(ExpandedAssignment {
                base_id: base.id,
                effective: eff,
                applied_overrides: vec![(*ov).clone()],
                is_student_override: false,
            });
            produced_for_this += 1;
        }

        if show_base {
            let section_ov_count = visible_ovs
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
                .count() as i64;
            let active_sec_count = rows
                .active_section_counts
                .get(&base.context_id)
                .copied()
                .unwrap_or(0);
            let all_sections_overridden =
                section_ov_count > 0 && section_ov_count == active_sec_count;
            let is_observer = observer_courses.contains_key(&base.context_id);
            if !all_sections_overridden || (produced_for_this == 0 && is_observer) {
                out.push(ExpandedAssignment {
                    base_id: base.id,
                    effective: base.clone(),
                    applied_overrides: vec![],
                    is_student_override: false,
                });
            }
        }
    }

    // Filter out overridden items whose due_at falls outside [start_date, end_date].
    if !all_events && !undated {
        if let (Some(s), Some(e)) = (start_date, end_date) {
            out.retain(|item| match item.effective.due_at {
                Some(due) => due >= s && due <= e,
                None => true,
            });
        }
    }

    Ok(out)
}

/// Returns `None` if all users in the course are visible to `uid`, or `Some(set)` of visible user IDs
/// when `uid` has `limit_privileges_to_course_section`.
fn visible_course_users(p: &Policy, course_id: i64, uid: i64) -> Option<HashSet<i64>> {
    let cw = &p.facts.coursework;
    let viewer_enrs: Vec<_> = cw
        .cw_enrollments
        .iter()
        .filter(|e| {
            e.course_id == CourseId(course_id)
                && e.user_id == UserId(uid)
                && !matches!(
                    e.workflow_state.as_str(),
                    "deleted" | "rejected" | "inactive" | "completed"
                )
        })
        .collect();
    if viewer_enrs.is_empty()
        || viewer_enrs.iter().any(|e| !e.limit_privileges_to_course_section)
    {
        return None;
    }
    let allowed_sections: HashSet<i64> = viewer_enrs.iter().map(|e| e.course_section_id).collect();
    let users: HashSet<i64> = cw
        .cw_enrollments
        .iter()
        .filter(|e| {
            e.course_id == CourseId(course_id)
                && allowed_sections.contains(&e.course_section_id)
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected")
        })
        .map(|e| e.user_id.0)
        .collect();
    Some(users)
}

/// Returns active overrides applying to student `uid` on `base`, in Canvas priority order:
/// ADHOC -> Group -> CourseSection -> Course, truncated before any `unassign_item` override.
fn student_overrides_for_assignment<'a>(
    base: &adb::Assignment,
    active_ovs: &[&'a adb::AssignmentOverride],
    rows: &AssignmentRows,
    p: &Policy,
    uid: i64,
) -> Vec<&'a adb::AssignmentOverride> {
    if active_ovs.is_empty() {
        return vec![];
    }
    let mut ordered: Vec<&'a adb::AssignmentOverride> = Vec::new();

    // 1. ADHOC
    for &o in active_ovs {
        if o.set_type.as_deref() == Some("ADHOC")
            && rows
                .override_students
                .get(&o.id)
                .is_some_and(|sids| sids.contains(&uid))
        {
            ordered.push(o);
        }
    }
    // 2. Group
    if let Some(cat_id) = base.group_category_id {
        if let Some(&(gid, _)) = rows.user_category_groups.get(&(uid, cat_id)) {
            for &o in active_ovs {
                if o.set_type.as_deref() == Some("Group") && o.set_id == Some(gid) {
                    ordered.push(o);
                }
            }
        }
    }
    // 3. CourseSection
    let user_sections: HashSet<i64> = p
        .facts
        .coursework
        .cw_enrollments
        .iter()
        .filter(|e| {
            e.course_id == CourseId(base.context_id)
                && e.user_id == UserId(uid)
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        })
        .map(|e| e.course_section_id)
        .collect();
    for &o in active_ovs {
        if o.set_type.as_deref() == Some("CourseSection")
            && o.set_id.is_some_and(|sid| user_sections.contains(&sid))
        {
            ordered.push(o);
        }
    }
    // 4. Course ("Everyone")
    for &o in active_ovs {
        if o.set_type.as_deref() == Some("Course") && o.set_id == Some(base.context_id) {
            ordered.push(o);
        }
    }

    if let Some(pos) = ordered.iter().position(|o| o.unassign_item) {
        ordered.truncate(pos);
    }
    ordered
}

/// Matches `AssignmentOverrideApplicator.assignment_with_overrides` date merging
/// (most lenient among equal-priority or first-priority override).
fn apply_overrides_to_assignment(
    base: &adb::Assignment,
    overrides: &[&adb::AssignmentOverride],
) -> adb::Assignment {
    let mut eff = base.clone();
    if overrides.is_empty() {
        return eff;
    }
    // Due date: first priority tier with `due_at_overridden`
    if let Some(ov) = overrides.iter().find(|o| o.due_at_overridden) {
        eff.due_at = ov.due_at;
        eff.all_day = ov.all_day.unwrap_or(false);
        eff.all_day_date = ov.all_day_date;
    }
    if let Some(ov) = overrides.iter().find(|o| o.unlock_at_overridden) {
        eff.unlock_at = ov.unlock_at;
    }
    if let Some(ov) = overrides.iter().find(|o| o.lock_at_overridden) {
        eff.lock_at = ov.lock_at;
    }
    eff
}

/// Inserts `"user_submitted"` right before `"is_quiz_assignment"` to match
/// `lib/api/v1/assignment.rb:201-205` key order verbatim (since `omit_from_final_grade`
/// and `hide_in_gradebook` are already in the base `api_json` hash).
fn insert_user_submitted(map: Map<String, Value>, user_submitted: bool) -> Map<String, Value> {
    let mut out = Map::with_capacity(map.len() + 1);
    let mut inserted = false;
    for (k, v) in map {
        if !inserted && k == "is_quiz_assignment" {
            out.insert("user_submitted".into(), Value::Bool(user_submitted));
            inserted = true;
        }
        out.insert(k, v);
    }
    if !inserted {
        out.insert("user_submitted".into(), Value::Bool(user_submitted));
    }
    out
}

/// `Api::V1::CalendarEvent#assignment_event_json`.
/// Shared with `dashboard/activity.rs` (`upcoming_events`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_assignment_event_json(
    av: &AssignmentView<'_>,
    a: &adb::Assignment,
    applied_overrides: &[adb::AssignmentOverride],
    course_row: Option<&CourseCalRow>,
    nicknames: &HashMap<i64, String>,
    submission_id: Option<i64>,
    user_submitted: Option<bool>,
    peer_review_alloc_flag: bool,
    excludes: &[String],
    origin: &str,
    rewritten_descs: Option<&HashMap<i64, Result<String, &'static str>>>,
) -> Result<Value, Fallback> {
    let exclude_desc = excludes.iter().any(|e| e == "description");
    let exclude_asg = excludes.iter().any(|e| e == "assignment");

    let desc_val: Option<String> = if exclude_desc {
        None
    } else if let Some(res) = rewritten_descs.and_then(|m| m.get(&a.id)) {
        match res {
            Ok(s) => Some(s.clone()),
            Err(why) => return Err(Fallback(why)),
        }
    } else if let Some(desc) = a.description.as_deref() {
        if !desc.is_empty() && html_needs_ruby_rewrite(desc) {
            return Err(Fallback("api_user_content HTML rewrite"));
        }
        Some(desc.to_string())
    } else {
        None
    };

    // `api_json(assignment, user, session, only: %w[created_at updated_at title all_day all_day_date workflow_state submission_types (description)])`
    // Exact key order matches `only:` list!
    let mut h = Map::new();
    h.insert("created_at".into(), fmt_time(a.created_at));
    h.insert("updated_at".into(), fmt_time(a.updated_at));
    h.insert("title".into(), opt_str(&a.title));
    h.insert("all_day".into(), Value::Bool(a.all_day));
    h.insert("all_day_date".into(), fmt_date(a.all_day_date));
    h.insert("workflow_state".into(), Value::String(a.workflow_state.clone()));
    h.insert("submission_types".into(), opt_str(&a.submission_types));
    if !exclude_desc {
        h.insert("description".into(), opt_str(&desc_val));
    }

    let synth_id = format!("assignment_{}", a.id);
    h.insert("id".into(), Value::String(synth_id.clone()));
    h.insert("type".into(), Value::String("assignment".into()));

    if exclude_asg {
        h.insert(
            "html_url".into(),
            Value::String(format!("{origin}/courses/{}/assignments/{}", a.context_id, a.id)),
        );
    } else {
        let mut aj = av
            .assignment_json(&AssignmentArgs {
                assignment: a.id,
                include_discussion_topic: true,
                override_dates: false,
                submission: submission_id.map(AssignmentSubmission::One),
                ..AssignmentArgs::default()
            })
            .map_err(|Unported(why)| Fallback(why))?;
        if let Some(us) = user_submitted {
            aj = insert_user_submitted(aj, us);
        }
        if !exclude_desc && aj.get("locked_for_user") == Some(&Value::Bool(true)) {
            h.insert("description".into(), Value::Null);
        }
        let html_url = aj.get("html_url").cloned();
        if a.peer_reviews && peer_review_alloc_flag {
            let pr_enabled = av.rows.peer_review_subs.contains_key(&a.id);
            aj.insert(
                "peer_review_sub_assignment_enabled".into(),
                Value::Bool(pr_enabled),
            );
        }
        h.insert("assignment".into(), Value::Object(aj));
        if let Some(u) = html_url {
            h.insert("html_url".into(), u);
        }
    }

    h.insert("context_code".into(), Value::String(format!("course_{}", a.context_id)));
    let context_name = course_row.and_then(|c| {
        course_friendly_name(c)
            .or_else(|| nicknames.get(&c.id).cloned())
            .or_else(|| c.name.clone())
    });
    h.insert("context_name".into(), opt_str(&context_name));
    let color = course_row.and_then(course_color);
    h.insert("context_color".into(), opt_str(&color));

    let due_val = fmt_time(a.due_at);
    h.insert("end_at".into(), due_val.clone());
    h.insert("start_at".into(), due_val);
    h.insert(
        "url".into(),
        Value::String(format!("{origin}/api/v1/calendar_events/{synth_id}")),
    );

    if !applied_overrides.is_empty() {
        let mut ov_objs: Vec<Map<String, Value>> = Vec::with_capacity(applied_overrides.len());
        for o in applied_overrides {
            ov_objs.push(
                av.assignment_override_json(o)
                    .map_err(|Unported(why)| Fallback(why))?,
            );
        }
        let filtered: Vec<Value> = if ov_objs.len() > 1 {
            ov_objs
                .into_iter()
                .filter(|m| m.get("context_module_id").is_none_or(Value::is_null))
                .map(Value::Object)
                .collect()
        } else {
            ov_objs.into_iter().map(Value::Object).collect()
        };
        h.insert("assignment_overrides".into(), Value::Array(filtered));
    }

    h.insert("important_dates".into(), Value::Bool(a.important_dates));
    Ok(Value::Object(h))
}

/// `Api::V1::CalendarEvent#sub_assignment_event_json`.
#[allow(clippy::too_many_arguments)]
fn build_sub_assignment_event_json(
    av: &AssignmentView<'_>,
    sub_a: &adb::Assignment,
    applied_overrides: &[adb::AssignmentOverride],
    course_row: Option<&CourseCalRow>,
    nicknames: &HashMap<i64, String>,
    submission_id: Option<i64>,
    user_submitted: Option<bool>,
    excludes: &[String],
    origin: &str,
    rewritten_descs: Option<&HashMap<i64, Result<String, &'static str>>>,
) -> Result<Value, Fallback> {
    let parent_id = sub_a
        .parent_assignment_id
        .ok_or(Fallback("sub_assignment missing parent_assignment_id"))?;
    let parent = av
        .rows
        .assignments
        .get(&parent_id)
        .ok_or(Fallback("sub_assignment parent not loaded"))?;

    let exclude_desc = excludes.iter().any(|e| e == "description");
    let desc_val: Option<String> = if exclude_desc {
        None
    } else if let Some(res) = rewritten_descs.and_then(|m| m.get(&sub_a.id)) {
        match res {
            Ok(s) => Some(s.clone()),
            Err(why) => return Err(Fallback(why)),
        }
    } else if let Some(desc) = sub_a.description.as_deref() {
        if !desc.is_empty() && html_needs_ruby_rewrite(desc) {
            return Err(Fallback("api_user_content HTML rewrite"));
        }
        Some(desc.to_string())
    } else {
        None
    };

    let parent_hash = av
        .assignment_json(&AssignmentArgs {
            assignment: parent.id,
            include_discussion_topic: true,
            override_dates: false,
            submission: submission_id.map(AssignmentSubmission::One),
            ..AssignmentArgs::default()
        })
        .map_err(|Unported(why)| Fallback(why))?;

    let mut sub_hash = av
        .assignment_json(&AssignmentArgs {
            assignment: sub_a.id,
            include_discussion_topic: true,
            override_dates: false,
            submission: submission_id.map(AssignmentSubmission::One),
            ..AssignmentArgs::default()
        })
        .map_err(|Unported(why)| Fallback(why))?;
    if let Some(us) = user_submitted {
        sub_hash = insert_user_submitted(sub_hash, us);
    }

    // `SubAssignment#title_with_required_replies`
    let base_title = sub_a.title.clone().unwrap_or_default();
    let title = match sub_a.sub_assignment_tag.as_deref() {
        Some("reply_to_topic") => format!("{base_title} Reply to Topic"),
        Some("reply_to_entry") => {
            let required_replies = parent_hash
                .get("discussion_topic")
                .and_then(|dt| dt.get("reply_to_entry_required_count"))
                .and_then(Value::as_i64)
                .unwrap_or(1);
            format!("{base_title} Required Replies ({required_replies})")
        }
        _ => base_title,
    };

    let mut h = Map::new();
    h.insert("created_at".into(), fmt_time(sub_a.created_at));
    h.insert("updated_at".into(), fmt_time(sub_a.updated_at));
    h.insert("title".into(), Value::String(title.clone()));
    h.insert("all_day".into(), Value::Bool(sub_a.all_day));
    h.insert("all_day_date".into(), fmt_date(sub_a.all_day_date));
    h.insert("workflow_state".into(), Value::String(sub_a.workflow_state.clone()));
    h.insert("submission_types".into(), opt_str(&sub_a.submission_types));
    if !exclude_desc {
        h.insert("description".into(), opt_str(&desc_val));
    }

    h.insert("id".into(), Value::String(format!("sub_assignment_{}", sub_a.id)));
    h.insert("type".into(), Value::String("sub_assignment".into()));

    let html_url = format!("{origin}/courses/{}/assignments/{}", parent.context_id, parent.id);
    sub_hash.insert("name".into(), Value::String(title));
    sub_hash.insert("sub_assignment_tag".into(), opt_str(&sub_a.sub_assignment_tag));
    sub_hash.insert("parent_assignment_id".into(), json!(parent.id));
    sub_hash.insert(
        "discussion_topic".into(),
        parent_hash.get("discussion_topic").cloned().unwrap_or(Value::Null),
    );
    sub_hash.insert("html_url".into(), Value::String(html_url.clone()));
    sub_hash.insert(
        "submissions_download_url".into(),
        parent_hash
            .get("submissions_download_url")
            .cloned()
            .unwrap_or(Value::Null),
    );
    h.insert("sub_assignment".into(), Value::Object(sub_hash));
    h.insert("html_url".into(), Value::String(html_url));
    h.insert(
        "url".into(),
        Value::String(format!("{origin}/api/v1/calendar_events/assignment_{}", parent.id)),
    );

    h.insert(
        "context_code".into(),
        Value::String(format!("course_{}", sub_a.context_id)),
    );
    let context_name = course_row.and_then(|c| {
        course_friendly_name(c)
            .or_else(|| nicknames.get(&c.id).cloned())
            .or_else(|| c.name.clone())
    });
    h.insert("context_name".into(), opt_str(&context_name));
    let color = course_row.and_then(course_color);
    h.insert("context_color".into(), opt_str(&color));

    let due_val = fmt_time(sub_a.due_at);
    h.insert("end_at".into(), due_val.clone());
    h.insert("start_at".into(), due_val);

    if !applied_overrides.is_empty() {
        let mut ovs = Vec::with_capacity(applied_overrides.len());
        for o in applied_overrides {
            ovs.push(Value::Object(
                av.assignment_override_json(o)
                    .map_err(|Unported(why)| Fallback(why))?,
            ));
        }
        h.insert("sub_assignment_overrides".into(), Value::Array(ovs));
    }
    h.insert("important_dates".into(), Value::Bool(sub_a.important_dates));
    Ok(Value::Object(h))
}

fn empty_paginated(call: &Call, base_url: &str, errors: &Map<String, Value>) -> Outcome {
    let Some(page) = Page::from_params(&call.params, 0) else {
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
    Ok(api::with_link(call.json(Value::Array(vec![])), &link))
}

/// One assignment (or sub-assignment) a calendar feed lists, after
/// `apply_assignment_overrides`.
pub(crate) struct FeedAssignment {
    pub row: adb::Assignment,
    pub applied_overrides: Vec<adb::AssignmentOverride>,
    /// `include_description?(user)`: the user can see the description.
    pub include_description: bool,
    /// `locked_for?(user)` without `check_policies`, when it's known: the
    /// policy-checked lock for a student, who can't `read_as_admin`.
    pub locked: Option<bool>,
}

/// `public_feed`'s `assignment_scope(user[, sub_assignment: true])` capped at 1000,
/// then `apply_assignment_overrides`, for the feed's user.
pub(crate) async fn feed_assignments(
    call: &Call,
    uid: i64,
    selected_contexts: &[ContextRef],
    start: NaiveDateTime,
    end: NaiveDateTime,
    sub_assignment: bool,
    tz: &CalTz,
) -> Result<Vec<FeedAssignment>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: call.ctx.app.test_mode,
    };
    let Some((stubs, _)) = visible_assignment_stubs(
        call,
        &flag_env,
        Some(uid),
        selected_contexts,
        false,
        DateFilter::Between(start, end),
        false,
        sub_assignment,
        &[],
        &[],
    )
    .await?
    else {
        return Ok(vec![]);
    };
    if stubs.len() > 1000 {
        return Err(Fallback("calendar feed over 1000 assignments"));
    }

    let course_ids: Vec<i64> = stubs
        .iter()
        .map(|s| s.context_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut student_courses: HashSet<i64> = HashSet::new();
    let mut admin_courses: HashSet<i64> = HashSet::new();
    let mut observer_courses: HashMap<i64, Vec<Option<i64>>> = HashMap::new();
    let mut obs_student_ids: Vec<i64> = Vec::new();
    for (cid, kind, assoc) in cdb::precache_user_course_enrollments(pool, uid, &course_ids).await? {
        match kind.as_str() {
            "ObserverEnrollment" => {
                if let Some(sid) = assoc {
                    if !obs_student_ids.contains(&sid) {
                        obs_student_ids.push(sid);
                    }
                }
                observer_courses.entry(cid).or_default().push(assoc);
            }
            "StudentEnrollment" | "StudentViewEnrollment" => {
                student_courses.insert(cid);
            }
            _ => {
                admin_courses.insert(cid);
            }
        }
    }

    let mut ids: BTreeSet<i64> = stubs.iter().map(|s| s.id).collect();
    ids.extend(stubs.iter().filter_map(|s| s.parent_assignment_id));
    let need = AssignmentNeed {
        assignments: ids.into_iter().collect(),
        users: obs_student_ids.clone(),
        viewer: Some(uid),
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(uid), domain_root);
    for &sid in &obs_student_ids {
        if !gscope.users.contains(&UserId(sid)) {
            gscope.users.push(UserId(sid));
        }
    }
    let mut cw_perm = CwCalPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let expanded = cw_perm
        .ask(|p| {
            expand_page_assignments(
                &stubs,
                &rows,
                p,
                Some(uid),
                &student_courses,
                &admin_courses,
                &observer_courses,
                false,
                false,
                false,
                Some(start),
                Some(end),
                tz,
            )
        })
        .await??;

    let mut out = Vec::with_capacity(expanded.len());
    for item in expanded {
        let orig = rows.assignments.insert(item.base_id, item.effective.clone());
        let lock_info = cw_perm
            .ask(|p| {
                let v = View {
                    p,
                    rows: &rows.base,
                    viewer: Some(uid),
                    domain_root,
                    origin: &call.origin,
                };
                let av = AssignmentView {
                    view: &v,
                    rows: &rows,
                    encryption_key: &enc_key,
                    jwt_key,
                };
                av.assignment_lock_info(&item.effective)
            })
            .await?
            .map_err(|Unported(why)| Fallback(why))?;
        if let Some(orig) = orig {
            rows.assignments.insert(item.base_id, orig);
        }
        out.push(FeedAssignment {
            row: item.effective,
            applied_overrides: item.applied_overrides,
            include_description: lock_info.as_ref().is_none_or(|li| li.can_view_description()),
            locked: item.is_student_override.then_some(lock_info.is_some()),
        });
    }
    Ok(out)
}
