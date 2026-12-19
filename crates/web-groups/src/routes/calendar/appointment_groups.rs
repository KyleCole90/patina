//! `AppointmentGroupsController` (`app/controllers/appointment_groups_controller.rb`).
//! - `GET    /api/v1/appointment_groups` (`index`)
//! - `POST   /api/v1/appointment_groups` (`create`)
//! - `GET    /api/v1/appointment_groups/next_appointment` (`next_appointment`)
//! - `GET    /api/v1/appointment_groups/{id}` (`show`)
//! - `PUT    /api/v1/appointment_groups/{id}` (`update`)
//! - `DELETE /api/v1/appointment_groups/{id}` (`destroy`)
//! - `GET    /api/v1/appointment_groups/{id}/users` (`users`)
//! - `GET    /api/v1/appointment_groups/{id}/groups` (`groups`)

use std::collections::{BTreeSet, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::calendar_rows::{
    self as cdb, AppointmentGroupRow, CalendarEventRow, NewCalendarEvent,
};
use canvas_db::groups_collab_store as gdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::group::{GroupJsonOpts, GroupNeed, GroupRows, group_json};
use canvas_serializers::{Need, Rows, View};
use crate::time_parse::WideTime;
use serde_json::{Map, Value, json};

use super::events_api::load_render_data;
use super::json::{EventJsonOpts, EventRenderData, appointment_group_json, calendar_event_json};
use super::{
    CalPerm, ContextRef, Outcome, ag_participant_type, ag_rights, icu_ranks,
    course_concluded, invalid_page, param_strings, parse_id,
    require_user, unauthorized, user_appointment_context_codes,
    user_manageable_appointment_context_codes,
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

pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, lang)).await
}

pub async fn show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, id, lang)).await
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

pub async fn next_appointment(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| next_appointment_action(call, lang)).await
}

pub async fn users(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| users_action(call, id, lang)).await
}

pub async fn groups(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| groups_action(call, id, lang)).await
}

/// `get_appointment_group`'s `@context = @group.contexts_for_user(@current_user).first`
/// (`context_codes_for_user`: the group's contexts the user can reserve in
/// or manage), which x-canvas-meta and the page view log.
async fn note_context(call: &Call, ag_id: i64, viewer_id: i64) -> Result<(), Fallback> {
    let Some(slot) = &call.ctx.page_view else { return Ok(()) };
    let pool = call.ctx.app.db.default_pool();
    let contexts = cdb::appointment_group_contexts_for_groups(pool, &[ag_id]).await?;
    if contexts.is_empty() {
        return Ok(());
    }
    let manageable = user_manageable_appointment_context_codes(call, viewer_id).await?;
    let own = user_appointment_context_codes(pool, viewer_id, true).await?;
    let mine = |code: &str| {
        own.primary.iter().chain(&manageable.full).chain(&manageable.limited).any(|c| c == code)
    };
    let course = contexts.iter().find_map(|c| {
        (c.context_type.as_deref() == Some("Course") && c.context_code.as_deref().is_some_and(mine)).then_some(c.context_id?)
    });
    if let Some(id) = course {
        slot.set_context("Course", id);
    }
    Ok(())
}

// ============================================================================
// index
// ============================================================================

async fn index_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let scope_param = call.params.get("scope");
    let manageable = scope_param == Some("manageable");
    let include_past = call.params.boolean("include_past_appointments");

    // Resolve requested context_codes (only existing contexts)
    let restrict_codes: Option<Vec<String>> = if call.params.has("context_codes") {
        let raw = param_strings(&call.params, "context_codes");
        let mut valid = Vec::new();
        for code in raw {
            if let Some(cr) = ContextRef::parse(&code)? {
                let exists = match cr {
                    ContextRef::Course(id) => !cdb::courses_by_ids(pool, &[id]).await?.is_empty(),
                    ContextRef::CourseSection(id) => {
                        !cdb::sections_by_ids(pool, &[id]).await?.is_empty()
                    }
                    _ => false,
                };
                if exists {
                    valid.push(cr.asset_string());
                }
            }
        }
        Some(valid)
    } else {
        None
    };

    let ag_ids: Vec<i64> = if let Some(ref rc) = restrict_codes {
        if rc.is_empty() {
            vec![]
        } else if manageable {
            let mg = user_manageable_appointment_context_codes(&call, viewer_id).await?;
            let full: Vec<String> = mg.full.into_iter().filter(|c| rc.contains(c)).collect();
            let limited: Vec<String> = mg.limited.into_iter().filter(|c| rc.contains(c)).collect();
            cdb::manageable_appointment_group_ids(
                pool,
                &full,
                &limited,
                &mg.secondary,
                include_past,
                now,
                None,
            )
            .await?
        } else {
            let mut sc = user_appointment_context_codes(pool, viewer_id, false).await?;
            let mut ac = user_appointment_context_codes(pool, viewer_id, true).await?;
            sc.primary.retain(|c| rc.contains(c));
            ac.primary.retain(|c| rc.contains(c));
            cdb::reservable_appointment_group_ids(
                pool,
                &sc.primary,
                &sc.secondary,
                &ac.primary,
                &ac.secondary,
                include_past,
                now,
            )
            .await?
        }
    } else if manageable {
        let mg = user_manageable_appointment_context_codes(&call, viewer_id).await?;
        cdb::manageable_appointment_group_ids(
            pool,
            &mg.full,
            &mg.limited,
            &mg.secondary,
            include_past,
            now,
            None,
        )
        .await?
    } else {
        let sc = user_appointment_context_codes(pool, viewer_id, false).await?;
        let ac = user_appointment_context_codes(pool, viewer_id, true).await?;
        cdb::reservable_appointment_group_ids(
            pool,
            &sc.primary,
            &sc.secondary,
            &ac.primary,
            &ac.secondary,
            include_past,
            now,
        )
        .await?
    };

    let Some(page) = Page::from_params(&call.params, ag_ids.len()) else {
        return Ok(invalid_page(&call));
    };
    let page_ids = page.slice(&ag_ids);
    let ag_rows = cdb::appointment_groups_by_ids(pool, page_ids).await?;
    let includes = param_strings(&call.params, "include");
    let (data, mut perm) = load_render_data(&call, &[], page_ids, Some(viewer_id), &includes).await?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let rendered: Vec<Value> = perm
        .ask(|p| {
            ag_rows
                .iter()
                .map(|ag| {
                    appointment_group_json(
                        ag,
                        &data,
                        p,
                        viewer_id,
                        domain_root,
                        origin,
                        &includes,
                        false,
                        now,
                        None,
                    )
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;

    // Note: Rails passes `api_v1_appointment_groups_url(scope: params[:scope])` to Api.paginate!
    // When `scope` is present, `base_url` already has `?scope=...`, and `Api.build_links_hash`
    // appends `&` + query_parameters (which also contains `scope=...`!). Let's match that exact URL!
    let link = ag_index_link_header(&call, &page, scope_param);
    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

fn ag_index_link_header(call: &Call, page: &Page, scope: Option<&str>) -> String {
    let mut base = format!("{}/api/v1/appointment_groups", call.origin);
    if let Some(sc) = scope.filter(|s| !s.is_empty()) {
        base.push_str("?scope=");
        base.push_str(&api::params::cgi_escape(sc));
        base.push('&');
    } else {
        base.push('?');
    }
    let query = call
        .params
        .to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let next = (page.current < page.last()).then(|| page.current + 1);
    let prev = (page.current > 1).then(|| page.current - 1);
    let rels = [
        ("next", next),
        ("last", Some(page.last())),
        ("prev", prev),
        ("current", Some(page.current)),
        ("first", Some(1)),
    ];
    let mut size = 0;
    let mut kept = Vec::new();
    for (rel, n) in rels {
        let Some(n) = n else { continue };
        let link = format!("{base}page={n}&per_page={}", page.per_page);
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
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
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    note_context(&call, ag.id, viewer_id).await?;

    let mut includes = param_strings(&call.params, "include");
    if !includes.iter().any(|s| s == "appointments") {
        includes.push("appointments".into());
    }
    let (data, mut perm) = load_render_data(&call, &[], &[ag.id], Some(viewer_id), &includes).await?;
    let ag_r = data.ag_rights.get(&ag.id);
    if !ag_r.is_some_and(|r| r.read) {
        return Ok(unauthorized(&call));
    }
    let include_past = ag_r.is_some_and(|r| r.manage);
    let now = call.ctx.clock.now_naive();
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let body = perm
        .ask(|p| {
            appointment_group_json(
                &ag,
                &data,
                p,
                viewer_id,
                domain_root,
                origin,
                &includes,
                include_past,
                now,
                None,
            )
        })
        .await??;
    Ok(call.json(body))
}

// ============================================================================
// create
// ============================================================================

/// `appointment_group_published` for a group created published, planned before
/// The group's `appointment_group_published` / `_updated` / `_deleted`
/// broadcast, planned before its writes.
/// The group's own broadcast: a plan, or `to { possible_users }` calling
/// `participating_students_by_date` on a nil sub_context (a missing section
/// or group category saved with the group), raised once the group saved.
pub(super) enum AgPublished {
    Plan(AgPlan),
    NilSubContext,
}

impl AgPublished {
    pub(super) async fn send(&self, call: &Call, ag: &AppointmentGroupRow, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
        match self {
            AgPublished::Plan(p) => p.send(call, ag, now).await,
            AgPublished::NilSubContext => Err(Fallback::after_write(crate::after_write::RubyError {
                class: "NoMethodError",
                message: "undefined method 'participating_students_by_date' for nil".into(),
            })),
        }
    }
}

pub(super) struct AgPlan {
    n: canvas_db::notify_store::Notification,
    plan: canvas_db::notify_store::Plan,
    zones: crate::notifications::Zones,
    root_account_id: i64,
    first_course_name: String,
    group_category_name: Option<String>,
    /// `contexts_for_user(uid).map(&:name).join(", ")` per recipient.
    user_courses: std::collections::HashMap<i64, String>,
    kind: AgNotice,
}

/// Which of the group's own broadcasts.
#[derive(Clone)]
enum AgNotice {
    Published,
    Updated,
    /// `appointment_group_deleted` with the `cancel_reason`.
    Deleted(Option<String>),
}

impl AgPlan {
    async fn send(&self, call: &Call, ag: &AppointmentGroupRow, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
        use canvas_db::notify_store as ns;
        let pool = call.ctx.app.db.default_pool();
        let available_slots = match ag.participants_per_appointment {
            Some(ppa) => Some(ns::available_slots_current(pool, ag.id, ppa, now, 0).await?),
            None => None,
        };
        let base = crate::notifications::base_url(&call.ctx);
        let render = |uid| {
            let subject_courses = self.user_courses.get(&uid).map(String::as_str).unwrap_or("");
            let body_courses = if self.group_category_name.is_some() {
                self.first_course_name.as_str()
            } else {
                subject_courses
            };
            let from_name = if subject_courses.is_empty() {
                self.first_course_name.as_str()
            } else {
                subject_courses
            };
            let msg = crate::notifications::AppointmentGroupMsg {
                ag_id: ag.id,
                title: ag.title.as_deref().unwrap_or(""),
                start_at: ag.start_at,
                end_at: ag.end_at,
                group_category: self.group_category_name.as_deref(),
                subject_courses,
                body_courses,
                from_name,
                available_slots,
            };
            match &self.kind {
                AgNotice::Published => crate::notifications::appointment_group_published(&base, &msg, now),
                AgNotice::Updated => crate::notifications::appointment_group_updated(&base, &msg, now),
                AgNotice::Deleted(reason) => {
                    crate::notifications::appointment_group_deleted(&base, &msg, reason.as_deref(), now)
                }
            }
        };
        let rendered = self.zones.render_by(&self.plan, render);
        crate::notifications::write_notice(pool, &self.n, &self.plan, ("AppointmentGroup", ag.id), Some(self.root_account_id), &rendered, now, |uid| {
            canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(self.zones.of(uid)), || {
                let mail = render(uid);
                let title = ag.title.as_deref().unwrap_or_default();
                let dates = crate::notifications::date_range_no_words(ag.start_at, ag.end_at, now);
                let body = match self.kind {
                    AgNotice::Published => format!("\nTime slots for \"{title}\" are now available for signup ({dates}).\n"),
                    AgNotice::Updated => format!("\nTime slots have been added to \"{title}\" and are available for signup ({dates}).\n"),
                    AgNotice::Deleted(_) => return crate::notifications::email_summary(&base, mail),
                };
                (mail.subject, mail.url, body)
            })
        }).await?;
        Ok(())
    }
}

/// Plans `appointment_group_deleted` for an existing AG by id (used when
/// deleting the last slot cascades to `appointment_group.destroy`).
pub(super) async fn plan_ag_deleted_by_id(
    call: &Call,
    ag_id: i64,
    cancel_reason: Option<String>,
) -> Result<Option<AgPublished>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let facts = canvas_db::notify_store::appointment_facts(pool, ag_id).await?;
    let subs = AgSubParts { section_ids: facts.section_ids, group_category: facts.group_category, nil_sub_context: false };
    plan_ag_notice(call, &facts.all_course_ids, subs, AgNotice::Deleted(cancel_reason)).await
}

/// The group's `kind` broadcast to `possible_users`.
async fn plan_ag_notice(call: &Call, course_ids: &[i64], subs: AgSubParts, kind: AgNotice) -> Result<Option<AgPublished>, Fallback> {
    let AgSubParts { section_ids, group_category, nil_sub_context } = subs;
    use canvas_db::notify_store as ns;
    let pool = call.ctx.app.db.default_pool();
    let name = match kind {
        AgNotice::Published => "Appointment Group Published",
        AgNotice::Updated => "Appointment Group Updated",
        AgNotice::Deleted(_) => "Appointment Group Deleted",
    };
    if !cdb::has_any_notification(pool, &[name]).await? {
        return Ok(None);
    }
    let Some(&first_course_id) = course_ids.first() else {
        return Ok(None);
    };
    // `contexts.any?(&:available?)`
    if !ns::course_any_available(pool, course_ids).await? {
        return Ok(None);
    }
    if nil_sub_context {
        return Ok(Some(AgPublished::NilSubContext));
    }
    let users = ns::ag_possible_users(pool, course_ids, &section_ids, group_category.as_ref().map(|(id, _)| *id)).await?;
    let root_account_id = ns::course_root_account_id(pool, first_course_id).await?;
    let Some((n, plan)) = crate::notifications::plan_context(pool, name, &users, root_account_id, course_ids).await? else {
        return Ok(None);
    };
    let recipients: Vec<i64> = crate::notifications::recipients(&plan).collect();
    let zones = crate::notifications::Zones::load(pool, &recipients, root_account_id).await?;
    let first_course_name = ns::names(pool, "courses", &[first_course_id]).await?.pop().unwrap_or_default();
    let mut user_courses = std::collections::HashMap::new();
    for &uid in &recipients {
        if !user_courses.contains_key(&uid) {
            user_courses.insert(uid, ns::ag_contexts_for_user(pool, course_ids, uid).await?);
        }
    }
    let group_category_name = group_category.map(|(_, n)| n);
    Ok(Some(AgPublished::Plan(AgPlan {
        n,
        plan,
        zones,
        root_account_id,
        first_course_name,
        group_category_name,
        user_courses,
        kind,
    })))
}

/// What `possible_users` reads from the group's sub_contexts.
struct AgSubParts {
    section_ids: Vec<i64>,
    group_category: Option<(i64, String)>,
    /// a row whose sub_context is gone (`sub_contexts` holds a nil)
    nil_sub_context: bool,
}

async fn ag_sub_parts(pool: &canvas_db::PgPool, subs: &[cdb::AppointmentGroupSubContextRow]) -> Result<AgSubParts, Fallback> {
    let mut section_ids = Vec::new();
    let mut gc_id = None;
    let mut nil_sub_context = false;
    for s in subs {
        match (s.sub_context_type.as_deref(), s.sub_context_id) {
            (Some("CourseSection"), Some(id)) => section_ids.push(id),
            (Some("GroupCategory"), Some(id)) if gc_id.is_none() => gc_id = Some(id),
            (None, _) | (_, None) => nil_sub_context = true,
            _ => {}
        }
    }
    let gc = match gc_id {
        Some(id) => {
            let name = canvas_db::notify_store::names(pool, "group_categories", &[id]).await?.pop().unwrap_or_default();
            Some((id, name))
        }
        None => None,
    };
    Ok(AgSubParts { section_ids, group_category: gc, nil_sub_context })
}

/// `get_appointment_group` sets @context before any changes to the group's
/// contexts. Course.where(id: ...).to_a.first uses the query's own order.
pub(super) async fn first_course(
    pool: &canvas_db::PgPool,
    data: &EventRenderData,
    id: i64,
) -> Result<Option<i64>, Fallback> {
    let ids: Vec<i64> = data.ag_common_codes.get(&id).into_iter().flatten()
        .filter_map(|code| code.strip_prefix("course_")?.parse().ok())
        .collect();
    let first = cdb::course_ids_heap_order(pool, &ids).await?.into_iter().next();
    if let Some(cid) = first {
        crate::after_write::note_context("Course", cid);
    } else {
        crate::after_write::note_no_context();
    }
    Ok(first)
}

/// Context.find_by_asset_string permits only Context::CONTEXT_TYPES.
/// A missing object stays nil for create and is compacted by contexts=.
async fn group_context(pool: &canvas_db::PgPool, code: &str) -> Result<Option<ContextRef>, Fallback> {
    let normalized;
    let code = if let Some(id) = code.strip_prefix("course_syllabus_") {
        normalized = format!("course_{id}");
        &normalized
    } else {
        code
    };
    let Some(ctx) = ContextRef::parse(code)? else { return Ok(None) };
    let exists = match ctx {
        ContextRef::Course(_) => true, // fetched in bulk below
        ContextRef::CourseSection(id) => !cdb::sections_by_ids(pool, &[id]).await?.is_empty(),
        ContextRef::Account(id) => cdb::account_cal_by_id(pool, id).await?.is_some(),
        ContextRef::User(id) => !cdb::users_by_ids(pool, &[id]).await?.is_empty(),
        ContextRef::Group(id) => !cdb::groups_by_ids(pool, &[id]).await?.is_empty(),
        ContextRef::AppointmentGroup(_) => false,
    };
    Ok(exists.then_some(ctx))
}

async fn create_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();

    let context_codes = param_strings(&call.params, "appointment_group[context_codes]");
    if context_codes.is_empty() {
        return Ok(call.error(ApiError::NotFound));
    }

    let mut contexts = Vec::new();
    let mut course_ids = Vec::new();
    for code in &context_codes {
        let ctx = group_context(pool, code).await?;
        if let Some(ContextRef::Course(cid)) = ctx {
            course_ids.push(cid);
        }
        contexts.push(ctx);
    }
    let courses = cdb::courses_by_ids(pool, &course_ids).await?;
    let term_ids: Vec<i64> = courses
        .iter()
        .map(|c| c.enrollment_term_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let terms: std::collections::HashMap<i64, _> = cdb::terms_by_ids(pool, &term_ids)
        .await?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let now = call.ctx.clock.now_naive();
    // These are two separate any? passes, in parameter order.
    for ctx in &contexts {
        let concluded = match ctx {
            None => return Err(Fallback::nil_method("concluded?")),
            Some(ContextRef::Course(cid)) => {
                let course = courses.iter().find(|c| c.id == *cid)
                    .ok_or_else(|| Fallback::nil_method("concluded?"))?;
                course_concluded(course, terms.get(&course.enrollment_term_id), now)
            }
            Some(ContextRef::CourseSection(sid)) => {
                let section = canvas_db::enrollments_store::section_by_id(pool, *sid).await?
                    .ok_or_else(|| Fallback::nil_method("concluded?"))?;
                if let Some(end) = section.end_at.filter(|_| section.restrict_enrollments_to_section_dates == Some(true)) {
                    end < now.into()
                } else {
                    let course = cdb::courses_by_ids(pool, &[section.course_id]).await?.pop()
                        .ok_or_else(|| Fallback::nil_method("concluded?"))?;
                    let term = cdb::terms_by_ids(pool, &[course.enrollment_term_id]).await?.pop();
                    course_concluded(&course, term.as_ref(), now)
                }
            }
            _ => false,
        };
        if concluded {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "cannot create an appointment group for a concluded course" }),
            )));
        }
    }
    for ctx in contexts.into_iter().flatten() {
        let ContextRef::Course(cid) = ctx else {
            return Err(Fallback::raised("NoMethodError", format!(
                "undefined method 'horizon_course?' for an instance of {}", ctx.context_type()
            )));
        };
        if courses.iter().any(|c| c.id == cid && c.horizon_course.unwrap_or(false)) {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "cannot create an appointment group for a Canvas Career course" }),
            )));
        }
    }

    let allow_observer = call.params.boolean("appointment_group[allow_observer_signup]");
    let scope = GroupScope {
        users: vec![UserId(viewer_id)],
        courses: course_ids.iter().copied().map(CourseId).collect(),
        accounts: courses.iter().map(|c| AccountId(c.account_id)).collect(),
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(&call, &scope).await?;
    let obs_flag = perm
        .feature_enabled_account(perm.site_admin, "observer_appointment_groups")
        .await?;
    if allow_observer {
        let all_allow_obs = perm
            .ask(|p| {
                obs_flag
                    && courses.iter().all(|c| {
                        p.inherited_setting(
                            AccountId(c.account_id),
                            "allow_observers_in_appointment_groups",
                            false,
                        )
                        .0
                    })
            })
            .await?;
        if !all_allow_obs {
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({ "error": "cannot allow observers to sign up for appointment groups in this course" }),
            )));
        }
    }

    // Parse sub_context_codes
    let mut sub_codes = param_strings(&call.params, "appointment_group[sub_context_codes]");
    // `(sub_context_type, sub_context_id, code)`: a missing GroupCategory or
    // CourseSection (`.where(id:).first` is nil) still saves a row with a nil
    // sub_context; the validation only checks present sub_contexts
    let mut ag_sub_rows: Vec<(Option<&'static str>, Option<i64>, String)> = Vec::new();
    if !sub_codes.is_empty() {
        if courses.len() == 1 && sub_codes.len() == 1 && sub_codes[0].starts_with("group_category_")
        {
            // `GroupCategory.where(id: $1).first`
            let gc_id = super::where_id(sub_codes[0].strip_prefix("group_category_").unwrap());
            match cdb::group_categories_by_ids(pool, &[gc_id]).await?.pop() {
                None => ag_sub_rows.push((None, None, sub_codes[0].clone())),
                Some(gc) => {
            if gc.context_type.as_deref() != Some("Course") || gc.context_id != Some(courses[0].id) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "appointment_group_sub_contexts": [{
                        "attribute": "appointment_group_sub_contexts",
                        "message": "is invalid",
                        "type": "invalid",
                    }] } }),
                )));
            }
            ag_sub_rows.push((Some("GroupCategory"), Some(gc.id), sub_codes[0].clone()));
                }
            }
        } else {
            // If a course has no selected subcontexts, add all its sections
            // (`@new_contexts.each`, in `context_codes` order)
            for &cid in &course_ids {
                let c_sec_codes: Vec<String> = cdb::course_section_ids_unordered(pool, cid)
                    .await?
                    .into_iter()
                    .map(|id| format!("course_section_{id}"))
                    .collect();
                if !sub_codes.iter().any(|sc| c_sec_codes.contains(sc)) {
                    sub_codes.extend(c_sec_codes);
                }
            }
            for sc in &sub_codes {
                if let Some(rest) = sc.strip_prefix("course_section_") {
                    let sid = super::where_id(rest); // `CourseSection.where(id: $1).first`
                    let Some(sec) = cdb::sections_by_ids(pool, &[sid]).await?.pop() else {
                        ag_sub_rows.push((None, None, sc.clone()));
                        continue;
                    };
                    if !course_ids.contains(&sec.course_id) {
                        return Ok(call.error(ApiError::Json(
                            StatusCode::BAD_REQUEST,
                            json!({ "errors": { "appointment_group_sub_contexts": [{
                                "attribute": "appointment_group_sub_contexts",
                                "message": "is invalid",
                                "type": "invalid",
                            }] } }),
                        )));
                    }
                    ag_sub_rows.push((Some("CourseSection"), Some(sec.id), sc.clone()));
                }
            }
        }
    }

    // Build transient AG & contexts for policy check (:manage)
    let visibility = call
        .params
        .get("appointment_group[participant_visibility]")
        .unwrap_or("private");
    if visibility != "private" && visibility != "protected" {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "participant_visibility": ["is not included in the list"] }),
        )));
    }
    let publish = call.params.boolean("appointment_group[publish]");
    let mut ag_row = AppointmentGroupRow {
        id: 0,
        title: call.params.get("appointment_group[title]").map(str::to_string),
        description: call
            .params
            .get("appointment_group[description]")
            .map(str::to_string),
        location_name: call
            .params
            .get("appointment_group[location_name]")
            .map(str::to_string),
        location_address: call
            .params
            .get("appointment_group[location_address]")
            .map(str::to_string),
        context_code: None,
        sub_context_code: None,
        workflow_state: if publish { "active" } else { "pending" }.into(),
        created_at: now,
        updated_at: now,
        start_at: None,
        end_at: None,
        participants_per_appointment: opt_i32(&call, "appointment_group[participants_per_appointment]"),
        max_appointments_per_participant: opt_i32(
            &call,
            "appointment_group[max_appointments_per_participant]",
        ),
        min_appointments_per_participant: Some(
            opt_i32(&call, "appointment_group[min_appointments_per_participant]").unwrap_or(0),
        ),
        participant_visibility: Some(visibility.into()),
        allow_observer_signup: allow_observer,
    };

    let tmp_ctxs: Vec<_> = courses
        .iter()
        .map(|c| cdb::AppointmentGroupContextRow {
            id: 0,
            appointment_group_id: Some(0),
            context_code: Some(format!("course_{}", c.id)),
            context_id: Some(c.id),
            context_type: Some("Course".into()),
        })
        .collect();
    let tmp_subs: Vec<_> = ag_sub_rows
        .iter()
        .map(|(st, sid, sc)| cdb::AppointmentGroupSubContextRow {
            id: 0,
            appointment_group_id: Some(0),
            sub_context_id: *sid,
            sub_context_type: st.map(str::to_string),
            sub_context_code: Some(sc.clone()),
        })
        .collect();

    let can_manage = perm
        .ask(|p| ag_rights(p, &ag_row, &tmp_ctxs, &tmp_subs, Some(UserId(viewer_id)), false).manage)
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    // Parse & validate new_appointments
    let new_slots = parse_new_appointments(&call, false).await?;
    if let Some(err_resp) = validate_appointments(&call, &[], &new_slots) {
        return Ok(err_resp);
    }

    if !new_slots.is_empty() {
        ag_row.start_at = new_slots.iter().map(|(s, _)| *s).min();
        ag_row.end_at = new_slots.iter().map(|(_, e)| *e).max();
    }

    let published = if publish {
        let cids: Vec<i64> = courses.iter().map(|c| c.id).collect();
        plan_ag_notice(&call, &cids, ag_sub_parts(pool, &tmp_subs).await?, AgNotice::Published).await?
    } else {
        None
    };
    let inserted = cdb::insert_appointment_group(pool, &ag_row, courses.first().map_or(0, |c| c.id), now).await.map_err(Fallback::after_write)?;
    for c in &courses {
        cdb::insert_appointment_group_context(
            pool,
            inserted.id,
            "Course",
            c.id,
            &format!("course_{}", c.id),
            now,
        )
        .await.map_err(Fallback::after_write)?;
    }
    for (st, sid, sc) in &ag_sub_rows {
        cdb::insert_appointment_group_sub_context(pool, inserted.id, *st, *sid, sc, now).await.map_err(Fallback::after_write)?;
    }

    let ecc = courses
        .iter()
        .map(|c| format!("course_{}", c.id))
        .collect::<Vec<_>>()
        .join(",");
    let root_acct = courses.first().map(|c| c.root_account_id);
    let ag_code = format!("appointment_group_{}", inserted.id);
    let mut created_slots: Vec<CalendarEventRow> = Vec::with_capacity(new_slots.len());
    for (s, e) in &new_slots {
        let slot = cdb::insert_calendar_event(
            pool,
            &NewCalendarEvent {
                title: inserted.title.as_deref(),
                description: inserted.description.as_deref(),
                location_name: inserted.location_name.as_deref(),
                location_address: inserted.location_address.as_deref(),
                start_at: Some(*s),
                end_at: Some(*e),
                context_id: inserted.id,
                context_type: "AppointmentGroup",
                workflow_state: "active",
                user_id: None,
                all_day: Some(false),
                all_day_date: None,
                context_code: &ag_code,
                time_zone_edited: None,
                parent_calendar_event_id: None,
                effective_context_code: Some(&ecc),
                participants_per_appointment: None,
                override_participants_per_appointment: None,
                comments: None,
                root_account_id: root_acct,
                important_dates: false,
                rrule: None,
                series_uuid: None,
                series_head: None,
                blackout_date: false,
                now,
            },
        )
        .await.map_err(Fallback::after_write)?;
        created_slots.push(slot);
    }
    // the group's after_save broadcast, once its autosaved appointments exist
    if let Some(b) = &published {
        b.send(&call, &inserted, now).await.map_err(Fallback::after_write)?;
    }

    let (data, mut perm2) =
        load_render_data(&call, &created_slots, &[inserted.id], Some(viewer_id), &[]).await.map_err(Fallback::after_write)?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    // `shard.activate do ... render json: appointment_group_json(@group) end`
    let render_shard = canvas_core::id::GlobalId(inserted.id).shard();
    let body = canvas_web_core::routes::calendar::json::render_in_shard(render_shard, perm2
        .ask(|p| {
            appointment_group_json(
                &inserted,
                &data,
                p,
                viewer_id,
                domain_root,
                origin,
                &[],
                false,
                now,
                Some(&created_slots),
            )
        })
        ).await.map_err(Fallback::after_write)?.map_err(Fallback::after_write)?;
    Ok(call.enc.render(StatusCode::CREATED, body))
}

// ============================================================================
// update
// ============================================================================

async fn update_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();

    let id = parse_id(&raw_id)?;
    let Some(mut ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let (data, _perm) = load_render_data(&call, &[], &[ag.id], Some(viewer_id), &[]).await?;
    first_course(pool, &data, ag.id).await?;
    let orig_ag = ag.clone();
    let ag_r = data.ag_rights.get(&ag.id);
    if !ag_r.is_some_and(|r| r.update) {
        return Ok(unauthorized(&call));
    }

    // `params.require(:appointment_group)` once get_contexts and the publish
    // flag took their keys out
    if let Some(Param::Hash(h)) = call.params.value("appointment_group") {
        let rest = h.iter().any(|(k, _)| k != "context_codes" && k != "publish");
        if !rest && call.params.get("appointment_group[publish]") != Some("1") {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": "appointment_group is missing" }] }),
            )));
        }
    }

    // `contexts=` and `sub_context_codes=` (update_contexts_and_sub_contexts):
    // a saved group only gains contexts, and only sections of courses it
    // doesn't have yet would be new sub contexts
    let old_ctxs = data.ag_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    let old_subs = data.ag_sub_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    let old_codes: Vec<&str> = old_ctxs.iter().filter_map(|c| c.context_code.as_deref()).collect();
    let group_category_only =
        old_subs.len() == 1 && old_subs[0].sub_context_type.as_deref() == Some("GroupCategory");
    let mut additions = Vec::new();
    if !group_category_only {
        for code in param_strings(&call.params, "appointment_group[context_codes]") {
            let Some(ctx) = group_context(pool, &code).await? else { continue };
            if !matches!(ctx, ContextRef::Course(_) | ContextRef::CourseSection(_)) {
                return Err(Fallback::raised("ActiveRecord::AssociationTypeMismatch", format!(
                    "one of Course, CourseSection expected, got {}", ctx.context_type()
                )));
            }
            if !old_codes.contains(&ctx.asset_string().as_str()) && !additions.contains(&ctx) {
                additions.push(ctx);
            }
        }
    }
    let course_ids: Vec<_> = additions.iter().filter_map(|ctx| match ctx {
        ContextRef::Course(cid) => Some(*cid),
        _ => None,
    }).collect();
    let new_course_ids: Vec<_> = cdb::courses_by_ids(pool, &course_ids).await?
        .into_iter().map(|c| c.id).collect();
    additions.retain(|ctx| !matches!(ctx, ContextRef::Course(id) if !new_course_ids.contains(id)));
    let old_course_ids: Vec<i64> = old_ctxs
        .iter()
        .filter(|c| c.context_type.as_deref() == Some("Course"))
        .filter_map(|c| c.context_id)
        .collect();
    let all_course_ids: Vec<i64> = old_course_ids
        .iter()
        .chain(new_course_ids.iter())
        .copied()
        .collect();
    let sub_codes = param_strings(&call.params, "appointment_group[sub_context_codes]");
    let mut new_sub_rows: Vec<(Option<&'static str>, Option<i64>, String)> = Vec::new();
    if !sub_codes.is_empty() {
        let old_sections: HashSet<String> = cdb::all_sections_for_courses(pool, &old_course_ids)
            .await?
            .iter()
            .map(|s| format!("course_section_{}", s.id))
            .collect();
        let existing_sub_codes: HashSet<&str> = old_subs
            .iter()
            .filter_map(|s| s.sub_context_code.as_deref())
            .collect();
        for sc in &sub_codes {
            if existing_sub_codes.contains(sc.as_str()) || old_sections.contains(sc) {
                continue;
            }
            if let Some(rest) = sc.strip_prefix("course_section_") {
                let sid = super::where_id(rest); // `CourseSection.where(id: $1).first`
                let Some(sec) = cdb::sections_by_ids(pool, &[sid]).await?.pop() else {
                    if !new_sub_rows.iter().any(|(_, _, code)| code == sc) {
                        new_sub_rows.push((None, None, sc.clone()));
                    }
                    continue;
                };
                if !all_course_ids.contains(&sec.course_id) {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "errors": { "appointment_group_sub_contexts": [{
                            "attribute": "appointment_group_sub_contexts",
                            "message": "is invalid",
                            "type": "invalid",
                        }] } }),
                    )));
                }
                if !new_sub_rows.iter().any(|(_, _, code)| code == sc) {
                    new_sub_rows.push((Some("CourseSection"), Some(sec.id), sc.clone()));
                }
            }
        }
    }

    let publish = call.params.get("appointment_group[publish]") == Some("1");
    if publish && ag.workflow_state == "pending" {
        ag.workflow_state = "active".into();
    }
    if let Some(v) = call.params.value("appointment_group[title]") {
        ag.title = v.text().map(str::to_string);
    }
    if let Some(v) = call.params.value("appointment_group[description]") {
        ag.description = match v {
            Param::Null => None,
            _ => v.text().map(str::to_string),
        };
    }
    if let Some(v) = call.params.value("appointment_group[location_name]") {
        ag.location_name = match v {
            Param::Null => None,
            _ => v.text().map(str::to_string),
        };
    }
    if let Some(v) = call.params.value("appointment_group[location_address]") {
        ag.location_address = match v {
            Param::Null => None,
            _ => v.text().map(str::to_string),
        };
    }
    if call.params.has("appointment_group[participants_per_appointment]") {
        ag.participants_per_appointment =
            opt_i32(&call, "appointment_group[participants_per_appointment]");
    }
    if call.params.has("appointment_group[max_appointments_per_participant]") {
        ag.max_appointments_per_participant =
            opt_i32(&call, "appointment_group[max_appointments_per_participant]");
    }
    if call.params.has("appointment_group[min_appointments_per_participant]") {
        ag.min_appointments_per_participant =
            opt_i32(&call, "appointment_group[min_appointments_per_participant]");
    }
    if let Some(vis) = call.params.get("appointment_group[participant_visibility]") {
        if vis != "private" && vis != "protected" {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "participant_visibility": ["is not included in the list"] }),
            )));
        }
        ag.participant_visibility = Some(vis.into());
    }
    if call.params.has("appointment_group[allow_observer_signup]") {
        ag.allow_observer_signup = call.params.boolean("appointment_group[allow_observer_signup]");
    }

    let existing_appts = data
        .ag_appointments
        .get(&ag.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let new_slots = parse_new_appointments(&call, !existing_appts.is_empty()).await?;
    if let Some(err_resp) = validate_appointments(&call, existing_appts, &new_slots) {
        return Ok(err_resp);
    }

    // The group's own broadcast (its slots and reservations don't broadcast
    // here): `appointment_group_updated` when an active group gets
    // `new_appointments`, else `publish!`'s `appointment_group_published`
    let was_pending = data.ags.get(&ag.id).is_some_and(|a| a.workflow_state == "pending");
    let notice = if publish && was_pending {
        Some(AgNotice::Published)
    } else if ag.workflow_state == "active" && call.params.value("appointment_group[new_appointments]").is_some() {
        Some(AgNotice::Updated)
    } else {
        None
    };
    let notice = match notice {
        Some(kind) => {
            let mut ids: Vec<i64> = old_ctxs.iter().filter(|c| c.context_type.as_deref() == Some("Course")).filter_map(|c| c.context_id).collect();
            ids.extend(new_course_ids.iter().copied());
            let subs = data.ag_sub_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
            let mut parts = ag_sub_parts(pool, subs).await?;
            for (st, sid, _) in &new_sub_rows {
                match (*st, *sid) {
                    (Some("CourseSection"), Some(sid)) if !parts.section_ids.contains(&sid) => parts.section_ids.push(sid),
                    (None, _) => parts.nil_sub_context = true,
                    _ => {}
                }
            }
            plan_ag_notice(&call, &ids, parts, kind).await?
        }
        None => None,
    };
    let now = call.ctx.clock.now_naive();
    let ag_ctxs = old_ctxs;
    for ctx in &additions {
        cdb::insert_appointment_group_context(pool, ag.id, ctx.context_type(), ctx.id(), &ctx.asset_string(), now)
            .await.map_err(Fallback::after_write)?;
    }
    for (st, sid, sc) in &new_sub_rows {
        cdb::insert_appointment_group_sub_context(pool, ag.id, *st, *sid, sc, now).await.map_err(Fallback::after_write)?;
    }
    let ecc = old_codes
        .iter()
        .map(|c| c.to_string())
        .chain(additions.iter().map(|ctx| ctx.asset_string()))
        .collect::<Vec<_>>()
        .join(",");
    let root_acct = ag_ctxs
        .first()
        .and_then(|c| c.context_id)
        .and_then(|cid| data.courses.get(&cid))
        .map(|c| c.root_account_id);
    let ag_code = format!("appointment_group_{}", ag.id);

    let mut created_slots = Vec::new();
    for (s, e) in &new_slots {
        let slot = cdb::insert_calendar_event(
            pool,
            &NewCalendarEvent {
                title: ag.title.as_deref(),
                description: ag.description.as_deref(),
                location_name: ag.location_name.as_deref(),
                location_address: ag.location_address.as_deref(),
                start_at: Some(*s),
                end_at: Some(*e),
                context_id: ag.id,
                context_type: "AppointmentGroup",
                workflow_state: "active",
                user_id: None,
                all_day: Some(false),
                all_day_date: None,
                context_code: &ag_code,
                time_zone_edited: None,
                parent_calendar_event_id: None,
                effective_context_code: (!ecc.is_empty()).then_some(ecc.as_str()),
                participants_per_appointment: None,
                override_participants_per_appointment: None,
                comments: None,
                root_account_id: root_acct,
                important_dates: false,
                rrule: None,
                series_uuid: None,
                series_head: None,
                blackout_date: false,
                now,
            },
        )
        .await.map_err(Fallback::after_write)?;
        created_slots.push(slot);
    }

    let all_starts = existing_appts
        .iter()
        .filter_map(|a| a.start_at)
        .chain(new_slots.iter().map(|(s, _)| *s));
    let all_ends = existing_appts
        .iter()
        .filter_map(|a| a.end_at)
        .chain(new_slots.iter().map(|(_, e)| *e));
    ag.start_at = all_starts.min();
    ag.end_at = all_ends.max();

    let ag_changed = ag.workflow_state != orig_ag.workflow_state
        || ag.title != orig_ag.title
        || ag.description != orig_ag.description
        || ag.location_name != orig_ag.location_name
        || ag.location_address != orig_ag.location_address
        || ag.participants_per_appointment != orig_ag.participants_per_appointment
        || ag.max_appointments_per_participant != orig_ag.max_appointments_per_participant
        || ag.min_appointments_per_participant != orig_ag.min_appointments_per_participant
        || ag.participant_visibility != orig_ag.participant_visibility
        || ag.allow_observer_signup != orig_ag.allow_observer_signup
        || ag.start_at != orig_ag.start_at
        || ag.end_at != orig_ag.end_at;
    let updated = if ag_changed {
        cdb::update_appointment_group(pool, &ag, now).await?
    } else {
        ag
    };
    // update_appointments: a context change rewrites every slot's root account and contexts
    if additions.is_empty() {
        cdb::sync_appointment_group_events(pool, &updated, None, None).await.map_err(Fallback::after_write)?;
    } else {
        cdb::sync_appointment_group_events(pool, &updated, root_acct, Some(&ecc)).await.map_err(Fallback::after_write)?;
    }
    if let Some(b) = &notice {
        b.send(&call, &updated, now).await.map_err(Fallback::after_write)?;
    }

    // The update and its callbacks commit before the controller's publish!.
    if publish && !was_pending {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "Workflow::NoTransitionAllowed",
            message: format!("There is no event publish defined for the {} state", updated.workflow_state),
        }));
    }

    let (data2, mut perm2) =
        load_render_data(&call, &created_slots, &[updated.id], Some(viewer_id), &[]).await.map_err(Fallback::after_write)?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let body = perm2
        .ask(|p| {
            appointment_group_json(
                &updated,
                &data2,
                p,
                viewer_id,
                domain_root,
                origin,
                &[],
                false,
                now,
                Some(&created_slots),
            )
        })
        .await.map_err(Fallback::after_write)?.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

// ============================================================================
// destroy
// ============================================================================

async fn destroy_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let id = parse_id(&raw_id)?;
    let Some(mut ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let (data, mut perm) = load_render_data(&call, &[], &[ag.id], Some(viewer_id), &[]).await?;
    first_course(pool, &data, ag.id).await?;
    if !data.ag_rights.get(&ag.id).is_some_and(|r| r.delete) {
        return Ok(unauthorized(&call));
    }

    // `appointment_group_deleted` when it was active, then each slot's
    // reservations' `appointment_deleted_for_user` (the slots' `cancel_reason`
    // is nil), rendered once the group is deleted
    let cancel_reason = call.params.get("cancel_reason").map(str::to_string);
    let notice = if ag.workflow_state == "active" {
        let ids: Vec<i64> = data
            .ag_contexts
            .get(&ag.id)
            .into_iter()
            .flatten()
            .filter(|c| c.context_type.as_deref() == Some("Course"))
            .filter_map(|c| c.context_id)
            .collect();
        let subs = data.ag_sub_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
        plan_ag_notice(&call, &ids, ag_sub_parts(pool, subs).await?, AgNotice::Deleted(cancel_reason)).await?
    } else {
        None
    };
    let mut reservations = Vec::new();
    for a in data.ag_appointments.get(&ag.id).into_iter().flatten() {
        for c in data.child_events.get(&a.id).into_iter().flatten() {
            if let Some(b) = super::events_api::plan_reservation_delete(&call, c, ag.id, false, viewer_id, None).await? {
                reservations.push((b, c.id));
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    ag.workflow_state = "deleted".into();
    let deleted = cdb::update_appointment_group(pool, &ag, now).await.map_err(Fallback::after_write)?;
    if let Some(appts) = data.ag_appointments.get(&ag.id) {
        for a in appts {
            // `a.updating_user = updating_user`; children get it too
            cdb::fill_calendar_event_user(pool, a.id, viewer_id).await.map_err(Fallback::after_write)?;
            cdb::soft_delete_calendar_event(pool, a.id, now).await.map_err(Fallback::after_write)?;
            if let Some(children) = data.child_events.get(&a.id) {
                for c in children {
                    cdb::fill_calendar_event_user(pool, c.id, viewer_id).await.map_err(Fallback::after_write)?;
                    cdb::soft_delete_calendar_event(pool, c.id, now).await.map_err(Fallback::after_write)?;
                }
            }
        }
    }
    if let Some(b) = notice {
        b.send(&call, &deleted, now).await.map_err(Fallback::after_write)?;
    }
    for (b, event_id) in reservations {
        b.send(&call, event_id, now).await.map_err(Fallback::after_write)?;
    }

    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let body = perm
        .ask(|p| {
            appointment_group_json(
                &deleted,
                &data,
                p,
                viewer_id,
                domain_root,
                origin,
                &[],
                false,
                now,
                None,
            )
        })
        .await.map_err(Fallback::after_write)?.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

// ============================================================================
// next_appointment
// ============================================================================

async fn next_appointment_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let sc = user_appointment_context_codes(pool, viewer_id, false).await?;
    let ac = user_appointment_context_codes(pool, viewer_id, true).await?;
    let mut ag_ids = cdb::reservable_appointment_group_ids(
        pool,
        &sc.primary,
        &sc.secondary,
        &ac.primary,
        &ac.secondary,
        false,
        now,
    )
    .await?;

    let req_ids = param_strings(&call.params, "appointment_group_ids");
    if !req_ids.is_empty() {
        let filter: HashSet<i64> = req_ids
            .iter()
            .map(|s| api::paginate::ruby_to_i(s))
            .collect();
        ag_ids.retain(|id| filter.contains(id));
    }

    if ag_ids.is_empty() {
        return Ok(call.json(Value::Array(vec![])));
    }

    let inc = vec!["child_events".to_string()];
    let (data, mut perm) = load_render_data(&call, &[], &ag_ids, Some(viewer_id), &inc).await?;
    let mut candidates: Vec<CalendarEventRow> = Vec::new();
    for ag_id in &ag_ids {
        let Some(ag) = data.ags.get(ag_id) else { continue };
        let appts = data.ag_appointments.get(ag_id).map(Vec::as_slice).unwrap_or(&[]);
        for appt in appts {
            if !appt.start_at.is_some_and(|s| s > now.into()) {
                continue;
            }
            let children = data.child_events.get(&appt.id).map(Vec::as_slice).unwrap_or(&[]);
            let user_reserved = children
                .iter()
                .any(|c| c.context_type == "User" && c.context_id == viewer_id);
            if user_reserved {
                continue;
            }
            let limit = if appt.override_participants_per_appointment.unwrap_or(false) {
                appt.participants_per_appointment
            } else {
                ag.participants_per_appointment
            };
            if let Some(lim) = limit {
                if children.len() as i32 >= lim {
                    continue;
                }
            }
            candidates.push(appt.clone());
            break;
        }
    }

    candidates.sort_by_key(|e| e.start_at);
    let Some(first) = candidates.into_iter().next() else {
        return Ok(call.json(Value::Array(vec![])));
    };
    let inc = vec!["child_events".to_string()];
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let rendered = perm
        .ask(|p| {
            calendar_event_json(
                &first,
                &data,
                p,
                Some(viewer_id),
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: &inc,
                    excludes: &[],
                    ..EventJsonOpts::default()
                },
            )
        })
        .await??;
    Ok(call.json(Value::Array(vec![rendered])))
}

// ============================================================================
// users & groups
// ============================================================================

async fn users_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    note_context(&call, ag.id, viewer_id).await?;
    let (data, _perm) = load_render_data(&call, &[], &[ag.id], Some(viewer_id), &[]).await?;
    if !data.ag_rights.get(&ag.id).is_some_and(|r| r.read) {
        return Ok(unauthorized(&call));
    }
    let ag_ctxs = data.ag_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    let ag_subs = data.ag_sub_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    if ag_participant_type(ag_subs) != "User" {
        return Ok(call.json(Value::Array(vec![])));
    }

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
    let mut student_ids = cdb::participating_student_ids(
        pool,
        &course_ids,
        (!sec_ids.is_empty()).then_some(sec_ids.as_slice()),
    )
    .await?;
    let registered_ids: HashSet<i64> = data
        .ag_all_reservations
        .get(&ag.id)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|r| r.context_type == "User")
        .map(|r| r.context_id)
        .collect();

    match call.params.get("registration_status") {
        Some("registered") => student_ids.retain(|uid| registered_ids.contains(uid)),
        Some("unregistered") => student_ids.retain(|uid| !registered_ids.contains(uid)),
        _ => {}
    }

    // Load users and sort by (ICU(sortable_name), id)
    let user_rows = cdb::users_by_ids(pool, &student_ids).await?;
    // Filter out fake_student (normalize_recipients filters out test students)
    let kept_users: Vec<_> = user_rows
        .iter()
        .filter(|u| {
            let prefs = canvas_policy::facts::Settings::parse(u.preferences.as_deref());
            !prefs.truthy("fake_student")
        })
        .collect();
    let names: Vec<String> = kept_users
        .iter()
        .map(|u| u.sortable_name.as_deref().unwrap_or("").to_string())
        .collect();
    let ranks = icu_ranks(pool, &names).await?;
    let mut keyed: Vec<(usize, i64)> = ranks
        .into_iter()
        .zip(kept_users.iter().map(|u| u.id))
        .collect();
    // A single context is passed to AddressBook.valid_context? even when
    // the list of participants is empty. Several contexts skip filtering.
    let context_code = match call.params.value("context_code") {
        Some(Param::List(list)) if list.len() == 1 => list.first(),
        Some(Param::List(_) | Param::Null) | None => None,
        value => value,
    };
    // `normalize_recipients(recipients:, current_user:)` runs with or
    // without a context code.
    {
        let code = match context_code {
            Some(code) => match code.text() {
                Some(code) => Some(code),
                None => {
                    first_course(pool, &data, ag.id).await?;
                    crate::after_write::note_team("vice");
                    return Err(Fallback::no_method_on("=~", code));
                }
            },
            None => None,
        };
        use crate::routes::inbox::address_book::AddressBook;
        use crate::routes::inbox::conversations::normalize_recipients;
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut ab = AddressBook::load(&call, viewer_id, &[], &[]).await?;
        let raw: Vec<String> = keyed.iter().map(|(_, id)| id.to_string()).collect();
        let kept: HashSet<i64> =
            match normalize_recipients(&call, pool, &mut ab, viewer_id, &raw, code, None, false, false, site_admin)
                .await?
            {
                Ok(users) => users.iter().map(|u| u.id).collect(),
                // AddressBook.load_context calls find, which raises
                // RecordNotFound before the conversations controller rescue.
                Err(_) => return Ok(call.error(ApiError::NotFound)),
            };
        keyed.retain(|(_, id)| kept.contains(id));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let sorted_ids: Vec<i64> = keyed.into_iter().map(|(_, uid)| uid).collect();

    let Some(page) = Page::from_params(&call.params, sorted_ids.len()) else {
        return Ok(invalid_page(&call));
    };
    let slice = page.slice(&sorted_ids);
    let first_course = data
        .ag_common_codes
        .get(&ag.id)
        .and_then(|codes| codes.first())
        .and_then(|c| c.strip_prefix("course_").and_then(|s| s.parse::<i64>().ok()));
    let need = Need {
        course: first_course,
        users: slice.to_vec(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut uperm = CalPerm::load(
        &call,
        &rows.policy_scope(Some(viewer_id), call.ctx.domain_root_account.id),
    )
    .await?;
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
                    v.user_json(&canvas_serializers::user::UserArgs {
                        user: uid,
                        includes: &[],
                        course: first_course,
                        enrollments: None,
                        excludes: &[],
                    })
                    .map(Value::Object)
                    .map_err(Fallback::from)
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;

    let base = format!("{}/api/v1/appointment_groups/{}/users", call.origin, canvas_core::id::GlobalId(id).to_param());
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

async fn groups_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let viewer_id = match require_user(&call)? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    note_context(&call, ag.id, viewer_id).await?;
    let (data, _perm) = load_render_data(&call, &[], &[ag.id], Some(viewer_id), &[]).await?;
    if !data.ag_rights.get(&ag.id).is_some_and(|r| r.read) {
        return Ok(unauthorized(&call));
    }
    let ag_subs = data.ag_sub_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    if ag_participant_type(ag_subs) != "Group" {
        return Ok(call.json(Value::Array(vec![])));
    }
    let cat_ids: Vec<i64> = ag_subs
        .iter()
        .filter(|s| s.sub_context_type.as_deref() == Some("GroupCategory"))
        .filter_map(|s| s.sub_context_id)
        .collect();
    // `possible_participants` sorts by `[Canvas::ICU.collation_key(name), id]`
    // (`collation_key(nil)` is nil: all-nil names sort by id; Ruby raises
    // ArgumentError when comparing nil with a sort key string).
    let raw_groups = cdb::groups_in_categories(pool, &cat_ids).await?;
    let has_nil = raw_groups.iter().any(|g| g.name.is_none());
    let has_named = raw_groups.iter().any(|g| g.name.is_some());
    if has_nil && has_named {
        return Err(Fallback::raised(
            "ArgumentError",
            "comparison of Array with Array failed".into(),
        ));
    }
    let groups: Vec<_> = if has_nil {
        let mut g = raw_groups;
        g.sort_by_key(|x| x.id);
        g
    } else {
        let names: Vec<String> = raw_groups
            .iter()
            .map(|g| g.name.as_deref().unwrap_or("").to_string())
            .collect();
        let ranks = icu_ranks(pool, &names).await?;
        let mut keyed: Vec<(usize, _)> = ranks.into_iter().zip(raw_groups).collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
        keyed.into_iter().map(|(_, g)| g).collect()
    };
    let registered_ids: HashSet<i64> = data
        .ag_all_reservations
        .get(&ag.id)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|r| r.context_type == "Group")
        .map(|r| r.context_id)
        .collect();
    let filtered: Vec<_> = match call.params.get("registration_status") {
        Some("registered") => groups
            .into_iter()
            .filter(|g| registered_ids.contains(&g.id))
            .collect(),
        Some("unregistered") => groups
            .into_iter()
            .filter(|g| !registered_ids.contains(&g.id))
            .collect(),
        _ => groups,
    };
    let Some(page) = Page::from_params(&call.params, filtered.len()) else {
        return Ok(invalid_page(&call));
    };
    let slice = page.slice(&filtered);
    let base = format!("{}/api/v1/appointment_groups/{id}/groups", call.origin);
    let link = page.link_header(&base, &call.params);
    if slice.is_empty() {
        return Ok(api::with_link(call.json(Value::Array(vec![])), &link));
    }

    let gids: Vec<i64> = slice.iter().map(|g| g.id).collect();
    let full_groups = gdb::groups_by_ids(pool, &gids).await?;
    let first_course = data
        .ag_common_codes
        .get(&ag.id)
        .and_then(|codes| codes.first())
        .and_then(|c| c.strip_prefix("course_").and_then(|s| s.parse::<i64>().ok()));
    let gneed = GroupNeed {
        groups: full_groups,
        viewer: Some(viewer_id),
        context_course: first_course,
        ..GroupNeed::default()
    };
    let gr = GroupRows::load(pool, &gneed).await?;
    let ser_need = gr.serializer_need(first_course);
    let ser_rows = Rows::load(pool, &ser_need, call.ctx.domain_root_account.id).await?;
    let mut scope = gr.policy_scope(Some(viewer_id), call.ctx.domain_root_account.id);
    let ser_scope = ser_rows.policy_scope(Some(viewer_id), call.ctx.domain_root_account.id);
    scope.users.extend(ser_scope.users);
    scope.accounts.extend(ser_scope.accounts);
    scope.courses.extend(ser_scope.courses);
    scope.enrollments.extend(ser_scope.enrollments);
    scope.course_sections.extend(ser_scope.course_sections);
    let mut gperm = CalPerm::load(&call, &scope).await?;
    let domain_root = call.ctx.domain_root_account.id;
    let origin = &call.origin;
    let now = call.ctx.clock.now_naive();
    let rendered: Vec<Value> = gperm
        .ask(|p| {
            let v = View {
                p,
                rows: &ser_rows,
                viewer: Some(viewer_id),
                domain_root,
                origin,
            };
            slice
                .iter()
                .map(|g| {
                    group_json(
                        &v,
                        &gr,
                        g.id,
                        &GroupJsonOpts {
                            includes: &[],
                            include_inactive_users: false,
                            now,
                            context_course: first_course,
                        },
                    )
                    .map(Value::Object)
                    .map_err(Fallback::from)
                })
                .collect::<Result<Vec<_>, Fallback>>()
        })
        .await??;

    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

// ============================================================================
// Helpers
// ============================================================================

fn opt_i32(call: &Call, key: &str) -> Option<i32> {
    let raw = call.params.get(key)?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.parse().ok()
}

/// `new_appointments=`: each pair builds an appointment, whose `start_at`/`end_at`
/// cast in `Time.zone`.
async fn parse_new_appointments(call: &Call, has_existing: bool) -> Result<Vec<(WideTime, WideTime)>, Fallback> {
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let Some(param) = call.params.value("appointment_group[new_appointments]") else {
        return Ok(vec![]);
    };
    let pairs: Vec<&Param> = match param {
        Param::List(items) => items.iter().collect(),
        Param::Hash(map) => map.values().collect(),
        _ => return Ok(vec![]),
    };
    let mut out = Vec::new();
    for item in pairs {
        let Param::List(pair) = item else { continue };
        let (Some(s_raw), Some(e_raw)) = (
            pair.first().and_then(Param::text),
            pair.get(1).and_then(Param::text),
        ) else {
            continue;
        };
        let cast = |raw| crate::time_parse::wide_ar_cast(&zone, raw, now);
        out.push((cast(s_raw), cast(e_raw)));
    }
    // validates_each sorts by start_at first and only then compares end_at.
    let nil_starts = out.iter().filter(|(start, _)| start.is_none()).count();
    if nil_starts > 0 && (has_existing || nil_starts != out.len()) {
        let first_nil = !has_existing && out[0].0.is_none();
        let (lhs, rhs) = if first_nil { ("nil", "ActiveSupport::TimeWithZone") }
                         else { ("ActiveSupport::TimeWithZone", "nil") };
        return Err(Fallback::raised("ArgumentError", format!("comparison of {lhs} with {rhs} failed")));
    }
    out.into_iter().map(|(start, end)| {
        let end = end.ok_or_else(|| Fallback::nil_method("<"))?;
        let start = start.ok_or_else(|| Fallback::raised(
            "ArgumentError", "comparison of ActiveSupport::TimeWithZone with nil failed".into(),
        ))?;
        Ok((start, end))
    }).collect()
}

fn validate_appointments(
    call: &Call,
    existing: &[CalendarEventRow],
    new_slots: &[(WideTime, WideTime)],
) -> Option<Response> {
    if new_slots.is_empty() {
        return None;
    }
    let mut all: Vec<(WideTime, WideTime)> = existing
        .iter()
        .filter_map(|e| Some((e.start_at?, e.end_at?)))
        .chain(new_slots.iter().copied())
        .collect();
    all.sort_by_key(|(s, _)| *s);
    let mut errs: Vec<&'static str> = Vec::new();
    let mut prev_end: Option<WideTime> = None;
    for (s, e) in all {
        if e < s {
            errs.push("Appointment end time precedes start time");
        }
        if let Some(pe) = prev_end {
            if s < pe {
                errs.push("Appointments overlap");
            }
        }
        prev_end = Some(e);
    }
    if errs.is_empty() {
        return None;
    }
    let mut obj = Map::new();
    obj.insert("appointments".into(), json!(errs));
    Some(call.error(ApiError::Json(StatusCode::BAD_REQUEST, Value::Object(obj))))
}
