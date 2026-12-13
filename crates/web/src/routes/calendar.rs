//! Route group `calendar` (`rust/docs/route-groups.md`):
//! - `CalendarEventsApiController`
//! - `AppointmentGroupsController`
//! - `AccountCalendarsApiController`
//! - `CalendarsController#show` (`/calendar`, `/calendar2`)
//! - `AppointmentGroupsController#edit`
//! - `CalendarEventsController` HTML actions (named fallbacks)

mod account_calendars;
mod ag_web;
mod appointment_groups;
pub(crate) mod assignments_cal;
pub(crate) mod events_api;
mod events_web;
mod feed;
pub(crate) mod json;
mod pages;
mod rrule;
pub(crate) mod tz;

use std::collections::{BTreeSet, HashMap, HashSet};

use axum::Router;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self as ryaml, Value as YVal};
use canvas_db::calendar_rows::{
    self as cdb, AppointmentGroupContextRow, AppointmentGroupRow,
    AppointmentGroupSubContextRow, CalendarEventRow, CourseCalRow, EnrollmentCalRow, GroupCalRow,
    TermDatesRow, UserCalRow,
};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{CourseState, EnrollmentType, Facts, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};

use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Params};
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    Router::new()
        // CalendarEventsApiController
        .route(
            "/api/v1/calendar_events",
            ported(get(events_api::index).post(events_api::create)),
        )
        .route(
            "/api/v1/calendar_events/",
            ported(get(events_api::index).post(events_api::create)),
        )
        .route(
            "/api/v1/calendar_events.json",
            ported(get(events_api::index).post(events_api::create)),
        )
        .route(
            "/api/v1/users/{user_id}/calendar_events",
            ported(get(events_api::user_index)),
        )
        .route(
            "/api/v1/calendar_events/visible_contexts",
            ported(get(events_api::visible_contexts)),
        )
        .route(
            "/api/v1/calendar_events/save_selected_contexts",
            ported(post(events_api::save_selected_contexts)),
        )
        .route(
            "/api/v1/calendar_events/save_enabled_account_calendars",
            ported(post(events_api::save_enabled_account_calendars)),
        )
        .route(
            "/api/v1/calendar_events/{id}",
            ported(
                get(events_api::show)
                    .put(events_api::update)
                    .delete(events_api::destroy)
                    .post(events_api::method_override),
            ),
        )
        .route(
            "/api/v1/calendar_events/{id}/reservations",
            ported(post(events_api::reserve_self)),
        )
        .route(
            "/api/v1/calendar_events/{id}/reservations/{participant_id}",
            ported(post(events_api::reserve_participant)),
        )
        .route(
            "/api/v1/calendar_events/{id}/participants",
            ported(get(events_api::participants)),
        )
        .route(
            "/api/v1/courses/{course_id}/calendar_events/timetable",
            ported(
                get(events_api::get_course_timetable)
                    .post(events_api::set_course_timetable),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/calendar_events/timetable_events",
            ported(post(events_api::set_course_timetable_events)),
        )
        .route("/feeds/calendars/{feed_code}", ported(get(feed::public_feed)))
        // AppointmentGroupsController
        .route(
            "/api/v1/appointment_groups",
            ported(get(appointment_groups::index).post(appointment_groups::create)),
        )
        .route(
            "/api/v1/appointment_groups/next_appointment",
            ported(get(appointment_groups::next_appointment)),
        )
        .route(
            "/api/v1/appointment_groups/{id}",
            ported(
                get(appointment_groups::show)
                    .put(appointment_groups::update)
                    .delete(appointment_groups::destroy),
            ),
        )
        .route(
            "/api/v1/appointment_groups/{id}/users",
            ported(get(appointment_groups::users)),
        )
        .route(
            "/api/v1/appointment_groups/{id}/groups",
            ported(get(appointment_groups::groups)),
        )
        // AccountCalendarsApiController
        .route(
            "/api/v1/account_calendars",
            ported(get(account_calendars::index)),
        )
        .route(
            "/api/v1/account_calendars/{account_id}",
            ported(get(account_calendars::show).put(account_calendars::update)),
        )
        .route(
            "/api/v1/accounts/{account_id}/account_calendars",
            ported(
                get(account_calendars::all_calendars)
                    .put(account_calendars::bulk_update),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/visible_calendars_count",
            ported(get(account_calendars::visible_calendars_count)),
        )
        // HTML pages
        .route("/calendar", ported(get(pages::calendars_show)))
        .route("/calendar2", ported(get(pages::calendars_show)))
        .route("/courses/{course_id}/calendar", ported(get(pages::context_calendars_show)))
        .route("/groups/{group_id}/calendar", ported(get(pages::context_calendars_show)))
        .route(
            "/course_sections/{course_section_id}/calendar_events/{id}",
            ported(get(pages::section_calendar_event_show)),
        )
        .route("/appointment_groups", ported(get(ag_web::web_index)))
        .route("/appointment_groups/{id}", ported(get(ag_web::web_show)))
        .route(
            "/appointment_groups/{id}/edit",
            ported(get(pages::appointment_group_edit)),
        )
        .route(
            "/courses/{course_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/groups/{group_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/users/{user_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/accounts/{account_id}/calendar_events/new",
            ported(get(pages::calendar_event_new_html)),
        )
        .route(
            "/courses/{course_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/groups/{group_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/users/{user_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/accounts/{account_id}/calendar_events/{id}/edit",
            ported(get(pages::calendar_event_edit_html)),
        )
        .route(
            "/courses/{course_id}/calendar_events",
            ported(post(events_web::course_create)),
        )
        .route(
            "/courses/{course_id}/calendar_events.json",
            ported(post(events_web::course_create)),
        )
        .route(
            "/groups/{group_id}/calendar_events",
            ported(post(events_web::group_create)),
        )
        .route(
            "/groups/{group_id}/calendar_events.json",
            ported(post(events_web::group_create)),
        )
        .route(
            "/users/{user_id}/calendar_events",
            ported(post(events_web::user_create)),
        )
        .route(
            "/users/{user_id}/calendar_events.json",
            ported(post(events_web::user_create)),
        )
        .route(
            "/accounts/{account_id}/calendar_events",
            ported(post(events_web::account_create)),
        )
        .route(
            "/accounts/{account_id}/calendar_events.json",
            ported(post(events_web::account_create)),
        )
        .route(
            "/courses/{course_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::course_update)
                    .patch(events_web::course_update)
                    .delete(events_web::course_destroy),
            ),
        )
        .route(
            "/groups/{group_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::group_update)
                    .patch(events_web::group_update)
                    .delete(events_web::group_destroy),
            ),
        )
        .route(
            "/users/{user_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::user_update)
                    .patch(events_web::user_update)
                    .delete(events_web::user_destroy),
            ),
        )
        .route(
            "/accounts/{account_id}/calendar_events/{id}",
            ported(
                get(pages::calendar_event_show_html)
                    .put(events_web::account_update)
                    .patch(events_web::account_update)
                    .delete(events_web::account_destroy),
            ),
        )
}

pub(crate) type Outcome = Result<Response, Fallback>;

/// `Model.find(raw)`'s id ([`crate::api::find::find_id`]), or
/// [`crate::api::find::NO_ROW`] for the `RecordNotFound` of a form `find`
/// can't read (`"abc"`, `"12abc"`): the caller's lookup then misses.
pub(crate) fn parse_id(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(raw)?.unwrap_or(crate::api::find::NO_ROW))
}

/// `api_find(CourseSection, raw)` (or, with `active` = the course and its
/// active section ids, `api_find(course.active_course_sections, raw)`):
/// `None` is the `RecordNotFound`. A plain id is checked by the caller's
/// lookup ([`crate::api::find::NO_ROW`] when no row can have it).
pub(crate) async fn api_find_section(
    ctx: &crate::ctx::Ctx,
    active: Option<(i64, &[i64])>,
    raw: &str,
) -> Result<Option<i64>, Fallback> {
    use crate::api::find::SisKey;
    Ok(match crate::api::find::sis_key(raw)? {
        None => None,
        Some(SisKey::Id(id)) => match active {
            Some((_, ids)) => ids.contains(&id).then_some(id),
            None => Some(id),
        },
        Some(SisKey::Column(name, value)) => match name.as_str() {
            "sis_section_id" | "sis_integration_id" => {
                let pool = ctx.app.db.default_pool();
                let root = ctx.domain_root_account.id;
                let integration = name == "sis_integration_id";
                cdb::section_id_by_sis(pool, active.map(|a| a.0), integration, &value, root).await?
            }
            _ => None,
        },
    })
}

/// `where(id: raw).first` / `find_by(id: raw)`'s id
/// ([`crate::api::find::where_id`]: `"12abc"` is 12), or
/// [`crate::api::find::NO_ROW`] when no row can match.
pub(crate) fn where_id(raw: &str) -> i64 {
    crate::api::find::where_id(raw).unwrap_or(crate::api::find::NO_ROW)
}

/// `Course.require_assignment_groups(@contexts)` for `(course id, root
/// account id)` pairs: a default "Assignments" group for each course without
/// any group, whose `group_weight` change runs `update_student_grades`
/// (`recompute_student_scores`, inline outside production).
pub(crate) async fn require_assignment_groups(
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

/// Checks if multiple shards exist in DB; falls back if so.
pub(crate) async fn ensure_single_shard(call: &Call) -> Result<(), Fallback> {
    if cdb::multiple_shards(call.ctx.app.db.default_pool()).await? {
        return Err(Fallback("multi-shard environment"));
    }
    Ok(())
}

/// `require_user` before_action.
pub(crate) fn require_user(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Err(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(l) => Ok(Ok(l.user.id)),
    }
}

pub(crate) fn unauthorized(call: &Call) -> Response {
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
pub(crate) struct CalPerm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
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
pub(crate) enum LimitedAccessCtx {
    /// `@context.nil?`: checks `@current_user.student_in_limited_access_account?`.
    None,
    /// `@context.is_a?(User)`: checks `@context.student_in_limited_access_account?`.
    User(i64),
    /// `@context` is Account/Course/Group/CourseSection with `context_account`: checks
    /// `context_account.limited_access_for_user?(@current_user)`.
    Account(i64),
}

/// Evaluates `User#student_in_limited_access_account?` for `user_id`.
pub(crate) async fn user_in_limited_access_account(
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
pub(crate) async fn check_limited_access(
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
pub(crate) async fn check_restricted_file_access(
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
pub(crate) enum ContextRef {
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

/// Checks if a `CourseCalRow` is concluded (`Course#concluded?`).
pub(crate) fn course_concluded(
    c: &CourseCalRow,
    term: Option<&TermDatesRow>,
    now: NaiveDateTime,
) -> bool {
    if c.workflow_state == "completed" {
        return true;
    }
    if c.restrict_enrollments_to_course_dates.unwrap_or(false) {
        c.conclude_at.is_some_and(|t| t < now)
    } else {
        term.and_then(|t| t.end_at).is_some_and(|t| t < now)
    }
}

/// Course settings helpers (`friendly_name`, `course_color`, `public_syllabus`, etc.).
pub(crate) fn course_settings(c: &CourseCalRow) -> Settings {
    Settings::parse(c.settings.as_deref())
}

pub(crate) fn course_friendly_name(c: &CourseCalRow) -> Option<String> {
    let raw = c.settings.as_deref()?;
    let y = ryaml::decode(raw).ok()?;
    let val = y.get("friendly_name")?.as_str()?;
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

pub(crate) fn course_color(c: &CourseCalRow) -> Option<String> {
    let raw = c.settings.as_deref()?;
    let y = ryaml::decode(raw).ok()?;
    y.get("course_color").and_then(YVal::as_str).map(str::to_string)
}

pub(crate) fn course_is_public_for_calendar(c: &CourseCalRow, has_user: bool) -> bool {
    let s = course_settings(c);
    let is_public = c.is_public.unwrap_or(false);
    let is_public_to_auth = s.truthy("is_public_to_auth_users");
    let public_syllabus = s.truthy("public_syllabus");
    let public_syllabus_to_auth = match s.get("public_syllabus_to_auth") {
        Some(_) => s.truthy("public_syllabus_to_auth"),
        None => is_public_to_auth,
    };
    is_public
        || public_syllabus
        || (has_user && (public_syllabus_to_auth || is_public_to_auth))
}

/// Reads a single-value user preference (`User#get_preference(key)`).
pub(crate) async fn get_user_pref(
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
pub(crate) async fn get_user_course_nicknames(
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

/// Writes `User#set_preference(key, value)` (no sub_key), matching `UserPreferenceValue::UserMethods#set_preference`.
pub(crate) async fn set_user_pref(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
    key: &str,
    value: YVal,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let is_present = match &value {
        YVal::Nil => false,
        YVal::Bool(b) => *b,
        YVal::Str(s) => !s.trim().is_empty(),
        YVal::Array(a) => !a.is_empty(),
        YVal::Hash(h) | YVal::HashWithIndifferentAccess(h) => !h.is_empty(),
        _ => true,
    };

    let mut entries: Vec<(YVal, YVal)> = match user.preferences.as_deref() {
        Some(raw) if !raw.trim().is_empty() => match crate::api::raised::yaml(raw)? {
            YVal::Hash(e) | YVal::HashWithIndifferentAccess(e) => e,
            YVal::Nil => vec![],
            _ => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method '[]=' for non-Hash preferences".to_string(),
                ));
            }
        },
        _ => vec![],
    };

    let new_pref_val = if is_present {
        let encoded_ext = ryaml::encode(&value);
        cdb::upsert_user_preference_value(pool, user.id, key, &encoded_ext).await?;
        YVal::Symbol("external".into())
    } else {
        value
    };

    let mut replaced = false;
    for (k, v) in &mut entries {
        if matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key) {
            *v = new_pref_val.clone();
            replaced = true;
            break;
        }
    }
    if !replaced {
        entries.push((YVal::Symbol(key.into()), new_pref_val));
    }
    let encoded_prefs = ryaml::encode(&YVal::Hash(entries));
    cdb::update_user_preferences_column(pool, user.id, &encoded_prefs, now).await?;
    Ok(())
}

/// Reads `user.get_preference(:selected_calendar_contexts)` as `Option<Vec<String>>`.
pub(crate) async fn get_selected_calendar_contexts(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
) -> Result<Option<Vec<String>>, Fallback> {
    let Some(val) = get_user_pref(pool, user, "selected_calendar_contexts").await? else {
        return Ok(None);
    };
    match val {
        YVal::Nil => Ok(None),
        YVal::Array(items) => Ok(Some(
            items
                .into_iter()
                .filter_map(|v| match v {
                    YVal::Str(s) => Some(s),
                    YVal::Int(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
        )),
        YVal::Str(s) => Ok(Some(if s.is_empty() { vec![] } else { vec![s] })),
        _ => Ok(None),
    }
}

/// Reads `user.get_preference(:enabled_account_calendars)` as `Vec<i64>`.
/// Rails passes it to `where(id:)`, so a scalar id (as `set_preference(key, id)`
/// stores it) matches like a one-element array.
pub(crate) async fn get_enabled_account_calendar_ids(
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

/// Reads `user.custom_colors` (returns fallback if user prefers high contrast with custom colors).
pub(crate) async fn get_user_custom_colors(
    pool: &canvas_db::PgPool,
    user: &UserCalRow,
    high_contrast: bool,
) -> Result<HashMap<String, String>, Fallback> {
    let Some(val) = get_user_pref(pool, user, "custom_colors").await? else {
        return Ok(HashMap::new());
    };
    let mut map = HashMap::new();
    if let Some(entries) = val.as_hash() {
        for (k, v) in entries {
            if let (Some(ks), Some(vs)) = (
                match k {
                    YVal::Str(s) | YVal::Symbol(s) => Some(s.as_str()),
                    _ => None,
                },
                v.as_str(),
            ) {
                map.insert(ks.to_string(), vs.to_string());
            }
        }
    }
    if high_contrast {
        for color in map.values_mut() {
            if let Some(darkened) = apply_high_contrast(color) {
                *color = darkened;
            }
        }
    }
    Ok(map)
}

/// `User#apply_contrast` for one hex color against `"ffffff"` (`WCAGColorContrast.ratio >= 4.5`).
fn apply_high_contrast(raw: &str) -> Option<String> {
    fn wcag_white_ratio(hex_no_hash: &str) -> Option<f64> {
        if !matches!(hex_no_hash.len(), 3 | 6) || !hex_no_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        // The gem doubles a 3-digit color as a string: "abc" reads as "abcabc".
        let rgb = if hex_no_hash.len() == 3 {
            hex_no_hash.repeat(2)
        } else {
            hex_no_hash.to_string()
        };
        let chan = |i: usize| {
            let c = u8::from_str_radix(&rgb[i..i + 2], 16).ok()? as f64 / 255.0;
            Some(if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })
        };
        let lum = 0.2126 * chan(0)? + 0.7152 * chan(2)? + 0.0722 * chan(4)?;
        Some(1.05 / (lum + 0.05))
    }

    let mut color = raw.to_string();
    loop {
        let stripped: String = color.chars().filter(|&c| c != '#').collect();
        if wcag_white_ratio(&stripped)? >= 4.5 {
            return Some(color);
        }
        if color.len() == 4 {
            let expanded: String = stripped.chars().flat_map(|c| [c, c]).collect();
            color = format!("#{expanded}");
        }
        let hex = color.strip_prefix('#')?;
        if hex.len() != 6 {
            return None;
        }
        let mut out = String::with_capacity(7);
        out.push('#');
        for i in [0, 2, 4] {
            let v = u8::from_str_radix(&hex[i..i + 2], 16).ok()?;
            let d = (f64::from(v) * 0.85).round().clamp(0.0, 255.0) as u8;
            out.push_str(&format!("{d:02x}"));
        }
        color = out;
    }
}

/// `User#appointment_context_codes(include_observers:)`.
pub(crate) struct ApptCodes {
    pub primary: Vec<String>,
    pub secondary: Vec<String>,
}

pub(crate) async fn user_appointment_context_codes(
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
pub(crate) struct ManageableApptCodes {
    pub full: Vec<String>,
    pub limited: Vec<String>,
    pub secondary: Vec<String>,
}

pub(crate) async fn user_manageable_appointment_context_codes(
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
fn enrollment_allows_manage_calendar(p: &Policy, e: &EnrollmentCalRow) -> bool {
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
pub(crate) async fn user_section_context_codes(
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
pub(crate) fn course_section_visibility(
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

/// Checks `user.roles(@domain_root_account).include?("admin")`.
pub(crate) fn user_is_root_account_admin(p: &Policy, user: UserId, domain_root: AccountId) -> bool {
    let chain = [domain_root, p.site_admin()];
    p.facts.account_users.iter().any(|au| {
        au.active && au.user == user && {
            let a = p.account(au.account);
            chain.contains(&au.account) || a.root.is_some_and(|r| chain.contains(&r))
        }
    })
}

/// `AppointmentGroup#eligible_participant?` for a User or Group.
pub(crate) fn ag_eligible_user(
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

pub(crate) fn ag_eligible_group(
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

pub(crate) fn ag_participant_type(sub_contexts: &[AppointmentGroupSubContextRow]) -> &'static str {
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
pub(crate) struct AgRights {
    pub read: bool,
    pub reserve: bool,
    pub manage: bool,
    pub read_appointment_participants: bool,
    pub create: bool,
    pub update: bool,
    pub delete: bool,
}

pub(crate) fn ag_rights(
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

fn course_visibility_is_full(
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
pub(crate) fn context_grants(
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
pub(crate) fn calendar_event_grants(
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
pub(crate) fn parse_api_date(raw: &str) -> Option<NaiveDate> {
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

/// Parses `Api::ISO8601_REGEX` (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)?`) in UTC.
pub(crate) fn parse_api_iso8601(raw: &str) -> Option<NaiveDateTime> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&Utc).naive_utc());
    }
    // Without timezone suffix -> treat as UTC (Time.zone in test env is UTC)
    if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(ndt);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") {
        return Some(ndt);
    }
    None
}

/// Parses a `start_at`/`end_at` parameter on writes (ISO8601 or YYYY-MM-DD or space-separated UTC).
pub(crate) fn parse_write_timestamp(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(dt) = parse_api_iso8601(s) {
        return Some(dt);
    }
    if let Some(d) = parse_api_date(s) {
        return d.and_hms_opt(0, 0, 0);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(ndt);
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S UTC") {
        return Some(ndt);
    }
    None
}

pub(crate) fn beginning_of_day(d: NaiveDate) -> NaiveDateTime {
    d.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap())
}

pub(crate) fn end_of_day(d: NaiveDate) -> NaiveDateTime {
    d.and_time(NaiveTime::from_hms_nano_opt(23, 59, 59, 999_999_000).unwrap())
}

/// True when `api_user_content(html)` might differ from `html` for this
/// request: outside a session login it can add the brand's mobile CSS/JS.
pub(crate) fn needs_api_user_content(call: &Call, html: &str) -> bool {
    let in_app = call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, crate::auth::Source::Session));
    !html.is_empty() && (!in_app || html_needs_ruby_rewrite(html))
}

/// `record.context` on a polymorphic `context_type` no Canvas code writes:
/// Rails raises on a name it has no constant for.
pub(crate) fn context_type_error(t: &str) -> Fallback {
    Fallback::raised("NameError", format!("uninitialized constant {t}"))
}

/// A description outside its caller's `api_user_content` pre-pass. Each
/// pre-pass rewrites every row its caller renders whose text
/// [`needs_api_user_content`] (which holds wherever
/// [`html_needs_ruby_rewrite`] does), so the text is already what Rails shows.
pub(crate) fn not_rewritten(desc: &str) -> String {
    if html_needs_ruby_rewrite(desc) {
        tracing::error!("a description missed its api_user_content pre-pass");
    }
    desc.to_string()
}

/// True when `html` might be altered by `CanvasSanitize` or `api_user_content`:
/// markup, characters Nokogiri's serializer escapes or the parser drops, and
/// links the rewriter touches (a `/courses/:id` URL loses its trailing slash).
pub(crate) fn html_needs_ruby_rewrite(html: &str) -> bool {
    html.contains(['<', '&', '>', '\u{a0}', '\r', '\0'])
        || html.contains("/courses/")
        || html.contains("$CANVAS")
        || html.contains("{{")
        || html.contains("http://")
        || html.contains("https://")
        || html.contains("/files/")
}

/// Sanitize incoming HTML for `process_incoming_html_content` + `CanvasSanitize::SANITIZE`.
pub(crate) async fn sanitize_incoming_html(call: &Call, raw: &str) -> Result<String, Fallback> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    let req = crate::user_content::Req::from(call);
    let html = crate::user_content::process_incoming(&req, raw).await?;
    crate::user_content::sanitize(&html)
}

/// The response's `api_user_content(description)`, run before an event write
/// so a fallback can't follow it.
pub(crate) async fn check_description_renders(
    call: &Call,
    description: Option<&str>,
    ctx_type: &str,
    ctx_id: i64,
) -> Result<(), Fallback> {
    let Some(d) = description.filter(|d| !d.trim().is_empty()) else {
        return Ok(());
    };
    let media_ctx = match ctx_type {
        "Course" => Some(("courses", ctx_id)),
        "User" => Some(("users", ctx_id)),
        "Account" => Some(("accounts", ctx_id)),
        _ => None,
    };
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    rewrite_api_user_content(call, d, ctx_type, ctx_id, media_ctx, Some("calendar_event_0"), viewer, false)
        .await
        .map(|_| ())
}

/// `LinkedAttachmentHandler` for a calendar event's `description`.
pub(crate) async fn plan_event_associations(
    call: &Call,
    description: Option<&str>,
    event_id: Option<i64>,
    context: (&str, i64),
    root_account_id: Option<i64>,
) -> Result<crate::user_content::Associations, Fallback> {
    let owner = crate::user_content::Owner {
        class: "CalendarEvent",
        id: event_id,
        context: Some(context),
        root_account_id,
        concern: None,
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    crate::user_content::plan_associations(&crate::user_content::Req::from(call), description, &owner, me).await
}

/// `Api#api_user_content` for `calendar` and `dashboard` JSON responses
/// (the shared port in `crate::user_content`).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn rewrite_api_user_content(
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

/// [`rewrite_api_user_content`] with absolute URLs on `origin` instead of the
/// request's, as models do (`HostUrl`) when they render without a request.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn rewrite_api_user_content_at(
    call: &Call,
    origin: &str,
    html: &str,
    ctx_type: &str,
    ctx_id: i64,
    media_ctx: Option<(&str, i64)>,
    location: Option<&str>,
    viewer: Option<i64>,
    is_public: bool,
) -> Result<String, Fallback> {
    let req = crate::user_content::Req {
        ctx: &call.ctx,
        origin,
        no_verifiers: call.params.get("no_verifiers").is_some(),
    };
    let c = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx,
        location,
        viewer,
        is_public,
    };
    crate::user_content::rewrite_in(&req, html, &c).await
}

/// Ruby `String#to_i`: parses leading signed base-10 digits, ignoring single `_` between digits.
pub(crate) fn ruby_to_i_underscores(raw: &str) -> i64 {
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

/// `Array(params[name])` (scalar or list).
pub(crate) fn param_strings(params: &Params, name: &str) -> Vec<String> {
    let list = params.list(name);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    match params.get(name) {
        Some(s) => vec![s.to_string()],
        None => vec![],
    }
}

/// `Api.paginate` invalid page response (`404` status).
pub(crate) fn invalid_page(call: &Call) -> Response {
    call.error(ApiError::Status(StatusCode::NOT_FOUND))
}

/// Checks if a user has a non-UTC time zone set (which affects date boundaries / all_day).
pub(crate) fn user_has_non_utc_tz(user: Option<&UserCalRow>, root_tz: Option<&str>) -> bool {
    if let Some(u) = user {
        if let Some(tz) = u.time_zone.as_deref() {
            if !tz.is_empty() && tz != "UTC" && tz != "Etc/UTC" {
                return true;
            }
        }
    }
    if let Some(tz) = root_tz {
        if !tz.is_empty() && tz != "UTC" && tz != "Etc/UTC" {
            return true;
        }
    }
    false
}

/// `Canvas::ICU.collation_key(s)` under the root collator (ICU 70); `None`
/// for a discontiguous contraction the port doesn't model.
pub(crate) fn collation_key(s: &str) -> Option<Vec<u8>> {
    canvas_core::icu_collation::collation_key(s)
}

/// Dense ICU root-collation (`und-u-kn-true`) ranks for `keys`. Uses the
/// in-memory table when all keys fit, falling back to Postgres
/// `COLLATE public."und-u-kn-true"` otherwise. Equal strings get equal ranks
/// so secondary tie-breakers (e.g. `id`) match Ruby `sort_by`.
pub(crate) async fn icu_ranks(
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
pub(crate) fn collate_by<T>(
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
