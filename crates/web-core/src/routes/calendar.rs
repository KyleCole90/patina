//! The part of `routes::calendar` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/calendar.rs.

pub mod assignments_cal;
pub mod events_api;
pub mod json;
pub mod rrule;
pub mod tz;

use std::collections::{BTreeSet, HashMap, HashSet};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self as ryaml, Value as YVal};
use canvas_db::calendar_rows as cdb;
use canvas_db::calendar_rows::{AppointmentGroupContextRow, AppointmentGroupRow, AppointmentGroupSubContextRow, CalendarEventRow, CourseCalRow, EnrollmentCalRow, GroupCalRow, UserCalRow};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{CourseState, EnrollmentType, Facts};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{NaiveDate, NaiveDateTime};
use crate::api::{ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// `Course.require_assignment_groups(@contexts)` for `(course id, root
/// account id)` pairs: a default "Assignments" group for each course without
/// any group, whose `group_weight` change runs `update_student_grades`
/// (`recompute_student_scores`, inline outside production).
pub async fn require_assignment_groups(
    pool: &canvas_db::PgPool,
    courses: &[(i64, i64)],
    locale: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let ids: Vec<i64> = courses.iter().map(|c| c.0).collect();
    let has_any: std::collections::HashSet<i64> =
        cdb::course_ids_with_any_assignment_group(pool, &ids).await?.into_iter().collect();
    let group_name = crate::i18n::t(locale, "assignment_group.default_name", "Assignments", &[]);
    let default_asg_name = if locale == "en" { "Assignment".to_string() } else { group_name.clone() };
    let mut wrote = false;
    for &(cid, root_id) in courses.iter().filter(|c| !has_any.contains(&c.0)) {
        let after = |e: Fallback| if wrote { Fallback::after_write(e) } else { e };
        // write-safety: Rails' rerun finds the group
        canvas_db::assignments_store::ensure_default_assignment_group_named(
            pool,
            cid,
            Some(root_id),
            now,
            &group_name,
            &default_asg_name,
        )
        .await
        .map_err(|e| after(e.into()))?;
        wrote = true;
        let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, cid)
            .await
            .map_err(Fallback::after_write)?;
        // write-safety: the new group's callback; Rails' rerun finds the group
        canvas_db::grade_calculator::recompute_final_score(pool, &students, cid, now, Default::default())
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

pub fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        call.error(ApiError::Unauthorized)
    } else {
        let mut res = call.error(ApiError::Unauthenticated);
        res.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        res.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        res
    }
}

/// Policy evaluator for one calendar request (supports Course, Account, User, Group, CourseSection).
pub struct CalPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
    pub site_admin: i64,
}

impl<'a> CalPerm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<CalPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(CalPerm {
            facts: load_groups(pool, &scope).await?,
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

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn feature_enabled_account(&self, account_id: i64, flag: &str) -> Result<bool, Fallback> {
        let target = Target::account(&self.env, account_id).await?;
        Ok(self.env.feature_enabled(&target, flag).await?)
    }

    pub async fn feature_enabled_course(&self, course_id: i64, flag: &str) -> Result<bool, Fallback> {
        let Some(target) = Target::load(&self.env, canvas_db::feature_flags::ContextRef::Course(course_id)).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&target, flag).await?)
    }
}

/// Context passed to [`check_limited_access`].
#[derive(Clone, Copy, Debug)]
pub enum LimitedAccessCtx {
    /// `@context.nil?`: checks `@current_user.student_in_limited_access_account?`.
    None,
    /// `@context.is_a?(User)`: checks `@context.student_in_limited_access_account?`.
    User(i64),
    /// `@context` is Account/Course/Group/CourseSection with `context_account`: checks
    /// `context_account.limited_access_for_user?(@current_user)`.
    Account(i64),
}

/// Evaluates `User#student_in_limited_access_account?` for `user_id`.
pub async fn user_in_limited_access_account(
    ctx: &crate::ctx::Ctx,
    user_id: i64,
) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let root_target = Target::account(&env, ctx.domain_root_account.id).await?;
    if !env
        .feature_enabled(&root_target, "allow_limited_access_for_students")
        .await?
    {
        return Ok(false);
    }
    let account_ids = cdb::user_active_student_course_account_ids(pool, user_id).await?;
    if account_ids.is_empty() {
        return Ok(false);
    }
    let mut scope = GroupScope {
        accounts: account_ids.iter().copied().map(AccountId).collect(),
        ..GroupScope::default()
    };
    if let Some(sa) = site_admin {
        scope.accounts.push(AccountId(sa));
    }
    scope.accounts.push(AccountId(ctx.domain_root_account.id));
    let facts = load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&ctx.app.flags);
    let now = ctx.clock.now_naive();
    let limited = flags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            account_ids.iter().any(|&aid| {
                p.feature_enabled(p.root_of(AccountId(aid)), "allow_limited_access_for_students")
                    && facts
                        .accounts
                        .get(&AccountId(aid))
                        .is_some_and(|a| a.settings.truthy("enable_limited_access_for_students"))
            })
        })
        .await?;
    Ok(limited)
}

/// Checks `check_limited_access_for_students` before_action.
pub async fn check_limited_access(
    call: &Call,
    ctx: LimitedAccessCtx,
) -> Result<Option<Response>, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let root_target = Target::account(&env, call.ctx.domain_root_account.id).await?;
    if !env
        .feature_enabled(&root_target, "allow_limited_access_for_students")
        .await?
    {
        return Ok(None);
    }
    let limited = match ctx {
        LimitedAccessCtx::User(uid) => user_in_limited_access_account(&call.ctx, uid).await?,
        LimitedAccessCtx::None => match &call.ctx.login {
            Some(l) => user_in_limited_access_account(&call.ctx, l.user.id).await?,
            None => false,
        },
        LimitedAccessCtx::Account(aid) => match &call.ctx.login {
            Some(l) => {
                let scope = GroupScope {
                    accounts: vec![AccountId(aid)],
                    ..GroupScope::default()
                };
                let mut perm = CalPerm::load(call, &scope).await?;
                let acct_limited = perm
                    .ask(|p| {
                        p.feature_enabled(p.root_of(AccountId(aid)), "allow_limited_access_for_students")
                            && p.facts
                                .accounts
                                .get(&AccountId(aid))
                                .is_some_and(|a| a.active && a.settings.truthy("enable_limited_access_for_students"))
                    })
                    .await?;
                acct_limited
                    && cdb::user_active_student_course_account_ids(pool, l.user.id)
                        .await?
                        .contains(&aid)
            }
            None => false,
        },
    };
    if limited {
        Ok(Some(unauthorized(call)))
    } else {
        Ok(None)
    }
}

/// Checks `check_restricted_file_access_for_students` before_action (for create).
pub async fn check_restricted_file_access(
    call: &Call,
    context_root_account_id: Option<i64>,
) -> Result<Option<Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(None);
    };
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let root_id = context_root_account_id.unwrap_or(call.ctx.domain_root_account.id);
    let root_target = Target::account(&env, root_id).await?;
    if env.feature_enabled(&root_target, "restrict_student_access").await?
        && cdb::user_has_student_enrollment(pool, login.user.id).await?
    {
        return Ok(Some(unauthorized(call)));
    }
    Ok(None)
}

/// Parsed Canvas context reference (`course_123`, `user_5`, `group_9`, `account_1`, `course_section_4`, `appointment_group_7`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextRef {
    Course(i64),
    User(i64),
    Group(i64),
    Account(i64),
    CourseSection(i64),
    AppointmentGroup(i64),
}

impl ContextRef {
    pub fn parse(code: &str) -> Result<Option<ContextRef>, Fallback> {
        let parse_suffix = |prefix: &str| -> Result<Option<i64>, Fallback> {
            let Some(rest) = code.strip_prefix(prefix) else {
                return Ok(None);
            };
            if rest.is_empty() {
                return Ok(None);
            }
            // an id on another shard stays whole and matches no row, as on one shard in Rails
            Ok(GlobalId::parse(rest).map(|gid| gid.0))
        };
        if let Some(id) = parse_suffix("course_section_")? {
            return Ok(Some(ContextRef::CourseSection(id)));
        }
        if let Some(id) = parse_suffix("appointment_group_")? {
            return Ok(Some(ContextRef::AppointmentGroup(id)));
        }
        if let Some(id) = parse_suffix("course_")? {
            return Ok(Some(ContextRef::Course(id)));
        }
        if let Some(id) = parse_suffix("user_")? {
            return Ok(Some(ContextRef::User(id)));
        }
        if let Some(id) = parse_suffix("group_")? {
            return Ok(Some(ContextRef::Group(id)));
        }
        if let Some(id) = parse_suffix("account_")? {
            return Ok(Some(ContextRef::Account(id)));
        }
        Ok(None)
    }

    pub fn from_type_id(context_type: &str, context_id: i64) -> Option<ContextRef> {
        match context_type {
            "Course" => Some(ContextRef::Course(context_id)),
            "User" => Some(ContextRef::User(context_id)),
            "Group" => Some(ContextRef::Group(context_id)),
            "Account" => Some(ContextRef::Account(context_id)),
            "CourseSection" => Some(ContextRef::CourseSection(context_id)),
            "AppointmentGroup" => Some(ContextRef::AppointmentGroup(context_id)),
            _ => None,
        }
    }

    pub fn asset_string(self) -> String {
        match self {
            ContextRef::Course(id) => format!("course_{id}"),
            ContextRef::User(id) => format!("user_{id}"),
            ContextRef::Group(id) => format!("group_{id}"),
            ContextRef::Account(id) => format!("account_{id}"),
            ContextRef::CourseSection(id) => format!("course_section_{id}"),
            ContextRef::AppointmentGroup(id) => format!("appointment_group_{id}"),
        }
    }

    pub fn context_type(self) -> &'static str {
        match self {
            ContextRef::Course(_) => "Course",
            ContextRef::User(_) => "User",
            ContextRef::Group(_) => "Group",
            ContextRef::Account(_) => "Account",
            ContextRef::CourseSection(_) => "CourseSection",
            ContextRef::AppointmentGroup(_) => "AppointmentGroup",
        }
    }

    pub fn id(self) -> i64 {
        match self {
            ContextRef::Course(id)
            | ContextRef::User(id)
            | ContextRef::Group(id)
            | ContextRef::Account(id)
            | ContextRef::CourseSection(id)
            | ContextRef::AppointmentGroup(id) => id,
        }
    }
}

pub fn course_friendly_name(c: &CourseCalRow) -> Option<String> {
    let raw = c.settings.as_deref()?;
    let y = ryaml::decode(raw).ok()?;
    let val = y.get("friendly_name")?.as_str()?;
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

pub fn course_color(c: &CourseCalRow) -> Option<String> {
    let raw = c.settings.as_deref()?;
    let y = ryaml::decode(raw).ok()?;
    y.get("course_color").and_then(YVal::as_str).map(str::to_string)
}

/// Reads a single-value user preference (`User#get_preference(key)`).
pub async fn get_user_pref(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
    key: &str,
) -> Result<Option<YVal>, Fallback> {
    let root = match user.preferences.as_deref() {
        Some(raw) if !raw.trim().is_empty() => crate::api::raised::yaml(raw)?,
        _ => return Ok(None),
    };
    let Some(val) = root.get(key) else {
        return Ok(None);
    };
    if matches!(val, YVal::Symbol(s) if s == "external") {
        let Some(ext_raw) = cdb::user_preference_value(pool, user.id, key).await? else {
            return Ok(None);
        };
        if ext_raw.trim().is_empty() {
            return Ok(None);
        }
        let decoded = crate::api::raised::yaml(&ext_raw)?;
        return Ok(Some(decoded));
    }
    Ok(Some(val.clone()))
}

/// Reads all course nicknames for `user` (`course_id -> nickname`).
pub async fn get_user_course_nicknames(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
) -> Result<HashMap<i64, String>, Fallback> {
    let mut map = HashMap::new();
    let root = match user.preferences.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match ryaml::decode(raw) {
            Ok(v) => v,
            Err(_) => return Ok(map),
        },
        _ => return Ok(map),
    };
    let Some(val) = root.get("course_nicknames") else {
        return Ok(map);
    };
    if matches!(val, YVal::Symbol(s) if s == "external") {
        let rows = cdb::user_preference_sub_values(pool, user.id, "course_nicknames").await?;
        for (sub_key, raw_val) in rows {
            // sub_key is JSON-serialized course_id (e.g. "123" or "\"123\"")
            let cleaned = sub_key.trim().trim_matches('"');
            if let Ok(cid) = cleaned.parse::<i64>() {
                if let Some(rv) = raw_val {
                    if let Ok(YVal::Str(nick)) = ryaml::decode(&rv) {
                        if !nick.is_empty() {
                            map.insert(cid, nick);
                        }
                    }
                }
            }
        }
    } else if let Some(entries) = val.as_hash() {
        for (k, v) in entries {
            let cid = match k {
                YVal::Int(n) => Some(*n),
                YVal::Str(s) => s.parse().ok(),
                _ => None,
            };
            if let (Some(cid), Some(nick)) = (cid, v.as_str()) {
                if !nick.is_empty() {
                    map.insert(cid, nick.to_string());
                }
            }
        }
    }
    Ok(map)
}

/// Reads `user.get_preference(:enabled_account_calendars)` as `Vec<i64>`.
/// Rails passes it to `where(id:)`, so a scalar id (as `set_preference(key, id)`
/// stores it) matches like a one-element array.
pub async fn get_enabled_account_calendar_ids(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
) -> Result<Vec<i64>, Fallback> {
    let Some(val) = get_user_pref(pool, user, "enabled_account_calendars").await? else {
        return Ok(vec![]);
    };
    let id = |v: YVal| match v {
        YVal::Int(n) => Some(n),
        YVal::Str(s) => s.parse().ok(),
        _ => None,
    };
    match val {
        YVal::Array(items) => Ok(items.into_iter().filter_map(id).collect()),
        v => Ok(id(v).into_iter().collect()),
    }
}

/// `User#appointment_context_codes(include_observers:)`.
pub struct ApptCodes {
    pub primary: Vec<String>,
    pub secondary: Vec<String>,
}

pub async fn user_appointment_context_codes(
    pool: &canvas_db::PgPool,
    user_id: i64,
    include_observers: bool,
) -> Result<ApptCodes, Fallback> {
    let enrollments = cdb::user_currentish_enrollments(pool, user_id).await?;
    let mut primary = Vec::new();
    let mut secondary = Vec::new();
    for e in &enrollments {
        let is_student = e.kind == "StudentEnrollment" || e.kind == "StudentViewEnrollment";
        let is_observer = e.kind == "ObserverEnrollment";
        let is_active = e.workflow_state == "active";
        if (is_student || (include_observers && is_observer)) && is_active {
            primary.push(format!("course_{}", e.course_id));
            secondary.push(format!("course_section_{}", e.course_section_id));
        }
    }
    for cat_id in cdb::user_groups_categories(pool, user_id).await? {
        secondary.push(format!("group_category_{cat_id}"));
    }
    Ok(ApptCodes { primary, secondary })
}

/// `User#manageable_appointment_context_codes`.
pub struct ManageableApptCodes {
    pub full: Vec<String>,
    pub limited: Vec<String>,
    pub secondary: Vec<String>,
}

pub async fn user_manageable_appointment_context_codes(
    call: &Call,
    user_id: i64,
) -> Result<ManageableApptCodes, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let enrollments = cdb::user_currentish_enrollments(pool, user_id).await?;
    if enrollments.is_empty() {
        return Ok(ManageableApptCodes {
            full: vec![],
            limited: vec![],
            secondary: vec![],
        });
    }
    let course_ids: Vec<CourseId> = enrollments
        .iter()
        .map(|e| CourseId(e.course_id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: course_ids,
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(call, &scope).await?;
    let allowed_ids: HashSet<i64> = perm
        .ask(|p| {
            let mut set = HashSet::new();
            for e in &enrollments {
                if enrollment_allows_manage_calendar(p, e) {
                    set.insert(e.id);
                }
            }
            set
        })
        .await?;

    let mut full: Vec<String> = Vec::new();
    let mut limited: Vec<String> = Vec::new();
    let mut limited_sections: HashMap<i64, Vec<String>> = HashMap::new();
    for e in &enrollments {
        if !allowed_ids.contains(&e.id) {
            continue;
        }
        let code = format!("course_{}", e.course_id);
        if full.contains(&code) {
            continue;
        }
        if e.limit_privileges_to_course_section {
            if !limited.contains(&code) {
                limited.push(code);
            }
            limited_sections
                .entry(e.course_id)
                .or_default()
                .push(format!("course_section_{}", e.course_section_id));
        } else {
            limited.retain(|c| c != &code);
            limited_sections.remove(&e.course_id);
            full.push(code);
        }
    }
    let secondary = limited_sections.into_values().flatten().collect();
    Ok(ManageableApptCodes {
        full,
        limited,
        secondary,
    })
}

/// Evaluates `PermissionsHelper#manageable_enrollments_by_permission(:manage_calendar)` for one enrollment.
pub fn enrollment_allows_manage_calendar(p: &Policy, e: &EnrollmentCalRow) -> bool {
    let Some(c) = p.facts.courses.get(&CourseId(e.course_id)) else {
        return false;
    };
    let perm_def = canvas_policy::registry::get("manage_calendar").expect("manage_calendar perm");
    // 1. Account admin role allows manage_calendar in course's account chain
    let chain = p.chain_with_site_admin(c.account);
    let admin_allows = p.facts.account_users.iter().any(|au| {
        au.active
            && au.user == UserId(e.user_id)
            && chain.contains(&au.account)
            && p.account(au.account).active
            && p.role_allows(
                canvas_policy::PermContext::Course(c.id),
                perm_def,
                au.role,
                Some(au.account),
            )
    });
    if admin_allows {
        return true;
    }
    // 2. Enrollment role allows manage_calendar (checking concluded / future state)
    let state = e.date_state.as_deref().unwrap_or("active");
    if state == "completed" {
        // manage_calendar does not apply to concluded
        return false;
    }
    if state != "active" && perm_def.restrict_future_enrollments {
        return false;
    }
    p.role_allows(
        canvas_policy::PermContext::Course(c.id),
        perm_def,
        canvas_policy::ids::RoleId(e.role_id),
        None,
    )
}

/// `Course#course_section_visibility(user, include_concluded:)` & `User#section_context_codes`.
pub async fn user_section_context_codes(
    call: &Call,
    user_id: i64,
    context_codes: &[String],
    skip_visibility_filter: bool,
    include_concluded: bool,
) -> Result<Vec<String>, Fallback> {
    let course_ids: Vec<i64> = context_codes
        .iter()
        .filter_map(|c| c.strip_prefix("course_").and_then(|s| s.parse::<i64>().ok()))
        .collect();
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let mut section_ids: Vec<i64> = Vec::new();
    let mut full_course_ids: Vec<i64> = Vec::new();

    if skip_visibility_filter {
        full_course_ids = course_ids;
    } else {
        let scope = GroupScope {
            users: vec![UserId(user_id)],
            courses: course_ids.iter().copied().map(CourseId).collect(),
            ..GroupScope::default()
        };
        let mut perm = CalPerm::load(call, &scope).await?;
        let vis_results: Vec<(i64, Option<Vec<i64>>)> = perm
            .ask(|p| {
                course_ids
                    .iter()
                    .filter_map(|&cid| {
                        let c = p.facts.courses.get(&CourseId(cid))?;
                        let vis = course_section_visibility(p, c, UserId(user_id), include_concluded);
                        Some((cid, vis))
                    })
                    .collect()
            })
            .await?;
        for (cid, vis) in vis_results {
            match vis {
                None => full_course_ids.push(cid),
                Some(ids) => section_ids.extend(ids),
            }
        }
    }
    if !full_course_ids.is_empty() {
        let secs = cdb::active_sections_for_courses(pool, &full_course_ids).await?;
        section_ids.extend(secs.into_iter().map(|s| s.id));
    }
    Ok(section_ids
        .into_iter()
        .map(|id| format!("course_section_{id}"))
        .collect())
}

/// `Course#course_section_visibility`: returns `None` for `:all`, or `Some(section_ids)`.
pub fn course_section_visibility(
    p: &Policy,
    c: &canvas_policy::facts::Course,
    user: UserId,
    include_concluded: bool,
) -> Option<Vec<i64>> {
    let visibilities: Vec<&canvas_policy::enrollment_facts::Enrollment> = p
        .facts
        .group_facts
        .course_enrollments
        .get(&c.id)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .map(|id| &p.facts.group_facts.enrollments[id])
        .filter(|e| {
            e.user == user
                && !matches!(
                    e.workflow_state.as_str(),
                    "deleted" | "rejected" | "inactive"
                )
                && (include_concluded || e.workflow_state != "completed")
                && (!e.is_temporary || e.active_by_date())
        })
        .collect();

    let has_read_roster = p.grants(c, Some(user), "read_roster");
    let limited_to_section =
        !visibilities.is_empty() && visibilities.iter().all(|e| e.limit_privileges_to_course_section);
    let has_admin = if limited_to_section || !has_read_roster {
        [
            "read_as_admin",
            "view_all_grades",
            "manage_grades",
            "manage_students",
            "allow_course_admin_actions",
        ]
        .iter()
        .any(|r| p.grants(c, Some(user), r))
    } else {
        false
    };
    let is_restricted = !has_read_roster && !has_admin;
    let is_sections = limited_to_section && has_admin;
    let all_student_or_obs = !visibilities.is_empty()
        && visibilities.iter().all(|e| {
            matches!(
                e.kind,
                EnrollmentType::Student | EnrollmentType::StudentView | EnrollmentType::Observer
            )
        });

    if is_restricted || is_sections || all_student_or_obs {
        let mut ids: Vec<i64> = visibilities.iter().map(|e| e.course_section).collect();
        ids.sort_unstable();
        Some(ids)
    } else {
        None
    }
}

/// `AppointmentGroup#eligible_participant?` for a User or Group.
pub fn ag_eligible_user(
    ag: &AppointmentGroupRow,
    ag_contexts: &[AppointmentGroupContextRow],
    ag_sub_contexts: &[AppointmentGroupSubContextRow],
    user_codes: &ApptCodes,
) -> bool {
    if ag_participant_type(ag_sub_contexts) != "User" {
        return false;
    }
    let _ = ag;
    let primary_match = ag_contexts.iter().any(|agc| {
        agc.context_code
            .as_deref()
            .is_some_and(|c| user_codes.primary.iter().any(|uc| uc == c))
    });
    if !primary_match {
        return false;
    }
    if ag_sub_contexts.is_empty() {
        return true;
    }
    ag_sub_contexts.iter().any(|sc| {
        sc.sub_context_code
            .as_deref()
            .is_some_and(|c| user_codes.secondary.iter().any(|uc| uc == c))
    })
}

pub fn ag_eligible_group(
    ag_contexts: &[AppointmentGroupContextRow],
    ag_sub_contexts: &[AppointmentGroupSubContextRow],
    group: &GroupCalRow,
) -> bool {
    if ag_participant_type(ag_sub_contexts) != "Group" {
        return false;
    }
    let ctx_str = format!(
        "{}_{}",
        match group.context_type.as_str() {
            "Course" => "course",
            "Account" => "account",
            other => other,
        },
        group.context_id
    );
    let primary_match = ag_contexts
        .iter()
        .any(|agc| agc.context_code.as_deref() == Some(ctx_str.as_str()));
    if !primary_match {
        return false;
    }
    let Some(cat_id) = group.group_category_id else {
        return false;
    };
    let cat_str = format!("group_category_{cat_id}");
    ag_sub_contexts
        .iter()
        .any(|sc| sc.sub_context_code.as_deref() == Some(cat_str.as_str()))
}

pub fn ag_participant_type(sub_contexts: &[AppointmentGroupSubContextRow]) -> &'static str {
    if sub_contexts
        .iter()
        .any(|sc| sc.sub_context_type.as_deref() == Some("GroupCategory"))
    {
        "Group"
    } else {
        "User"
    }
}

/// Evaluates `AppointmentGroup#set_policy` for a user.
pub struct AgRights {
    pub read: bool,
    pub reserve: bool,
    pub manage: bool,
    pub read_appointment_participants: bool,
    pub create: bool,
    pub update: bool,
    pub delete: bool,
}

pub fn ag_rights(
    p: &Policy,
    ag: &AppointmentGroupRow,
    ag_contexts: &[AppointmentGroupContextRow],
    ag_sub_contexts: &[AppointmentGroupSubContextRow],
    user: Option<UserId>,
    has_eligible_participant: bool,
) -> AgRights {
    let can_reserve = user.is_some() && ag.workflow_state == "active" && has_eligible_participant;

    let can_manage = if user.is_none() || ag.workflow_state == "deleted" {
        false
    } else {
        let course_ids: Vec<CourseId> = ag_contexts
            .iter()
            .filter(|agc| agc.context_type.as_deref() == Some("Course"))
            .filter_map(|agc| agc.context_id.map(CourseId))
            .collect();
        let active_any_manage = course_ids.iter().any(|cid| {
            p.facts
                .courses
                .get(cid)
                .is_some_and(|c| c.state != CourseState::Deleted && p.grants(c, user, "manage_calendar"))
        });
        if !active_any_manage {
            false
        } else {
            let mut ok = false;
            if !ag_sub_contexts.is_empty()
                && ag_sub_contexts[0].sub_context_type.as_deref() == Some("CourseSection")
            {
                let sub_ids: Vec<i64> = ag_sub_contexts.iter().filter_map(|s| s.sub_context_id).collect();
                let mut visible_sec_ids: HashSet<i64> = HashSet::new();
                for cid in &course_ids {
                    if let Some(enrs) = p.facts.group_facts.course_enrollments.get(cid) {
                        for eid in enrs {
                            let e = &p.facts.group_facts.enrollments[eid];
                            if Some(e.user) == user
                                && !matches!(
                                    e.workflow_state.as_str(),
                                    "deleted" | "rejected" | "inactive"
                                )
                                && (!e.is_temporary || e.active_by_date())
                            {
                                visible_sec_ids.insert(e.course_section);
                            }
                        }
                    }
                }
                if sub_ids.iter().all(|id| visible_sec_ids.contains(id)) {
                    ok = true;
                }
            }
            if !ok {
                ok = course_ids.iter().any(|cid| {
                    p.facts
                        .courses
                        .get(cid)
                        .is_some_and(|c| course_visibility_is_full(p, c, user))
                });
            }
            ok
        }
    };

    let read_participants = can_manage
        || (ag.participant_visibility.as_deref() == Some("protected") && can_reserve);
    AgRights {
        read: can_reserve || can_manage,
        reserve: can_reserve,
        manage: can_manage,
        read_appointment_participants: read_participants,
        create: can_manage,
        update: can_manage,
        delete: can_manage,
    }
}

pub fn course_visibility_is_full(
    p: &Policy,
    c: &canvas_policy::facts::Course,
    user: Option<UserId>,
) -> bool {
    let Some(u) = user else {
        return false;
    };
    let visibilities: Vec<&canvas_policy::enrollment_facts::Enrollment> = p
        .facts
        .group_facts
        .course_enrollments
        .get(&c.id)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .map(|id| &p.facts.group_facts.enrollments[id])
        .filter(|e| {
            e.user == u
                && !matches!(
                    e.workflow_state.as_str(),
                    "deleted" | "rejected" | "inactive"
                )
                && (!e.is_temporary || e.active_by_date())
        })
        .collect();
    let limited = !visibilities.is_empty()
        && visibilities.iter().all(|e| e.limit_privileges_to_course_section);
    if limited {
        return false;
    }
    [
        "read_as_admin",
        "view_all_grades",
        "manage_grades",
        "manage_students",
        "allow_course_admin_actions",
    ]
    .iter()
    .any(|r| p.grants(c, user, r))
}

/// Evaluates `CalendarEvent#grants_right?(user, right)`.
pub fn context_grants(
    p: &Policy,
    ctx: ContextRef,
    user: Option<UserId>,
    right: &str,
    ag_rights_opt: Option<&AgRights>,
) -> bool {
    match ctx {
        ContextRef::Course(id) => p
            .facts
            .courses
            .get(&CourseId(id))
            .is_some_and(|c| p.grants(c, user, right)),
        ContextRef::Account(id) => p
            .facts
            .accounts
            .get(&AccountId(id))
            .is_some_and(|a| p.grants(a, user, right)),
        ContextRef::User(id) => p
            .facts
            .users
            .get(&UserId(id))
            .is_some_and(|u| p.grants(u, user, right)),
        ContextRef::Group(id) => p
            .facts
            .group_facts
            .groups
            .get(&id)
            .is_some_and(|g| p.grants(g, user, right)),
        ContextRef::CourseSection(id) => p
            .facts
            .group_facts
            .course_sections
            .get(&id)
            .is_some_and(|s| p.grants(s, user, right)),
        ContextRef::AppointmentGroup(_) => match ag_rights_opt {
            Some(r) => match right {
                "read" => r.read,
                "reserve" => r.reserve,
                "manage" | "manage_calendar" => r.manage,
                "read_appointment_participants" => r.read_appointment_participants,
                "create" => r.create,
                "update" => r.update,
                "delete" => r.delete,
                _ => false,
            },
            None => false,
        },
    }
}

/// `CalendarEvent#set_policy` rights evaluation.
pub fn calendar_event_grants(
    p: &Policy,
    event: &CalendarEventRow,
    parent_event: Option<&CalendarEventRow>,
    has_child_events: bool,
    user: Option<UserId>,
    right: &str,
    ag_rights_opt: Option<&AgRights>,
) -> bool {
    let Some(ctx) = ContextRef::from_type_id(&event.context_type, event.context_id) else {
        return false;
    };
    let is_ag = event.context_type == "AppointmentGroup"
        || parent_event.is_some_and(|pe| pe.context_type == "AppointmentGroup");
    let is_account = event.context_type == "Account";
    let hidden = !is_ag && has_child_events;
    let locked = event.workflow_state == "locked";
    let deleted = event.workflow_state == "deleted";

    let manage_perm = if is_account {
        "manage_account_calendar_events"
    } else {
        "manage_calendar"
    };
    let ctx_manage = context_grants(p, ctx, user, manage_perm, ag_rights_opt);

    match right {
        "read" => {
            if context_grants(p, ctx, user, "read", ag_rights_opt) {
                return true;
            }
            if is_ag && parent_event.is_some() && ag_rights_opt.is_some_and(|r| r.manage) {
                return true;
            }
            ctx_manage
        }
        "read_child_events" => {
            if is_ag {
                ag_rights_opt.is_some_and(|r| r.read_appointment_participants)
            } else {
                !hidden || context_grants(p, ctx, user, "manage_calendar", ag_rights_opt)
            }
        }
        "manage" => is_ag && ag_rights_opt.is_some_and(|r| r.manage),
        "reserve" => {
            is_ag && ag_rights_opt.is_some_and(|r| r.manage || r.reserve)
        }
        "create" => ctx_manage,
        "update" | "update_content" => {
            (!locked || event.context_type == "AppointmentGroup") && !deleted && ctx_manage
        }
        "delete" => {
            if is_ag && parent_event.is_some() && ag_rights_opt.is_some_and(|r| r.manage) {
                return true;
            }
            !deleted && ctx_manage
        }
        _ => false,
    }
}

/// Parses `Api::DATE_REGEX` (`YYYY[- /.]MM[- /.]DD`) into `NaiveDate`.
pub fn parse_api_date(raw: &str) -> Option<NaiveDate> {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 {
        return None;
    }
    let sep1 = bytes[4];
    let sep2 = bytes[7];
    if !matches!(sep1, b'-' | b' ' | b'/' | b'.') || !matches!(sep2, b'-' | b' ' | b'/' | b'.') {
        return None;
    }
    let y: i32 = raw[0..4].parse().ok()?;
    let m: u32 = raw[5..7].parse().ok()?;
    let d: u32 = raw[8..10].parse().ok()?;
    NaiveDate::from_ymd_opt(y, m, d)
}

/// True when `api_user_content(html)` might differ from `html` for this
/// request: outside a session login it can add the brand's mobile CSS/JS.
pub fn needs_api_user_content(call: &Call, html: &str) -> bool {
    let in_app = call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, crate::auth::Source::Session));
    !html.is_empty() && (!in_app || html_needs_ruby_rewrite(html))
}

/// `record.context` on a polymorphic `context_type` no Canvas code writes:
/// Rails raises on a name it has no constant for.
pub fn context_type_error(t: &str) -> Fallback {
    Fallback::raised("NameError", format!("uninitialized constant {t}"))
}

/// A description outside its caller's `api_user_content` pre-pass. Each
/// pre-pass rewrites every row its caller renders whose text
/// [`needs_api_user_content`] (which holds wherever
/// [`html_needs_ruby_rewrite`] does), so the text is already what Rails shows.
pub fn not_rewritten(desc: &str) -> String {
    if html_needs_ruby_rewrite(desc) {
        tracing::error!("a description missed its api_user_content pre-pass");
    }
    desc.to_string()
}

/// True when `html` might be altered by `CanvasSanitize` or `api_user_content`:
/// markup, characters Nokogiri's serializer escapes or the parser drops, and
/// links the rewriter touches (a `/courses/:id` URL loses its trailing slash).
pub fn html_needs_ruby_rewrite(html: &str) -> bool {
    html.contains(['<', '&', '>', '\u{a0}', '\r', '\0'])
        || html.contains("/courses/")
        || html.contains("$CANVAS")
        || html.contains("{{")
        || html.contains("http://")
        || html.contains("https://")
        || html.contains("/files/")
}

/// `Api#api_user_content` for `calendar` and `dashboard` JSON responses
/// (the shared port in `crate::user_content`).
#[allow(clippy::too_many_arguments)]
pub async fn rewrite_api_user_content(
    call: &Call,
    html: &str,
    ctx_type: &str,
    ctx_id: i64,
    media_ctx: Option<(&str, i64)>,
    location: Option<&str>,
    viewer: Option<i64>,
    is_public: bool,
) -> Result<String, Fallback> {
    let c = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx,
        location,
        viewer,
        is_public,
    };
    crate::user_content::rewrite(call, html, &c).await
}

/// Ruby `String#to_i`: parses leading signed base-10 digits, ignoring single `_` between digits.
pub fn ruby_to_i_underscores(raw: &str) -> i64 {
    let s = raw.trim_start();
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (false, r)
    } else {
        (false, s)
    };
    let mut digits = String::new();
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            digits.push(b as char);
        } else if b == b'_' && !digits.is_empty() && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
        {
            // Ruby allows underscores between digits
        } else {
            break;
        }
        i += 1;
    }
    let val = digits.parse::<i64>().unwrap_or(if digits.is_empty() { 0 } else { i64::MAX });
    if neg { val.saturating_neg() } else { val }
}

/// `Canvas::ICU.collation_key(s)` under the root collator (ICU 70); `None`
/// for a discontiguous contraction the port doesn't model.
pub fn collation_key(s: &str) -> Option<Vec<u8>> {
    canvas_core::icu_collation::collation_key(s)
}

/// Dense ICU root-collation (`und-u-kn-true`) ranks for `keys`. Uses the
/// in-memory table when all keys fit, falling back to Postgres
/// `COLLATE public."und-u-kn-true"` otherwise. Equal strings get equal ranks
/// so secondary tie-breakers (e.g. `id`) match Ruby `sort_by`.
pub async fn icu_ranks(
    pool: &canvas_db::PgPool,
    keys: &[String],
) -> Result<Vec<usize>, Fallback> {
    if keys.len() <= 1 {
        return Ok(vec![0; keys.len()]);
    }
    if let Some(byte_keys) = keys
        .iter()
        .map(|s| collation_key(s))
        .collect::<Option<Vec<_>>>()
    {
        let mut idx: Vec<usize> = (0..keys.len()).collect();
        idx.sort_by(|&a, &b| byte_keys[a].cmp(&byte_keys[b]));
        let mut ranks = vec![0usize; keys.len()];
        let mut r = 0usize;
        for w in idx.windows(2) {
            if byte_keys[w[0]] != byte_keys[w[1]] {
                r += 1;
            }
            ranks[w[1]] = r;
        }
        return Ok(ranks);
    }
    let order = canvas_db::inbox_store::icu_sort_order(pool, keys).await?;
    let mut ranks = vec![0usize; keys.len()];
    let mut r = 0usize;
    for w in order.windows(2) {
        if keys[w[0]] != keys[w[1]] {
            r += 1;
        }
        ranks[w[1]] = r;
    }
    Ok(ranks)
}

/// Sorts `v` by the ICU sort key of `text`, then `tie`. `desc` reverses the
/// whole order. (`_why` and the `Result` predate the infallible key.)
pub fn collate_by<T>(
    v: &mut Vec<T>,
    text: impl Fn(&T) -> &str,
    tie: impl Fn(&T, &T) -> std::cmp::Ordering,
    desc: bool,
    _why: &'static str,
) -> Result<(), Fallback> {
    let keys: Vec<Vec<u8>> = v.iter().map(|t| canvas_core::icu_collation::sort_key(text(t))).collect();
    let mut idx: Vec<usize> = (0..v.len()).collect();
    idx.sort_by(|&i, &j| {
        let c = keys[i].cmp(&keys[j]).then_with(|| tie(&v[i], &v[j]));
        if desc { c.reverse() } else { c }
    });
    let mut slots: Vec<Option<T>> = v.drain(..).map(Some).collect();
    v.extend(idx.into_iter().filter_map(|i| slots[i].take()));
    Ok(())
}
