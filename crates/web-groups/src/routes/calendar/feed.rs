//! `CalendarEventsApiController#public_feed`: `GET /feeds/calendars/:feed_code.ics`,
//! the iCal export of a user's or a course's calendar.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use canvas_db::calendar_feed_rows as fdb;
use canvas_db::calendar_rows::{self as cdb, CalendarEventQuery, CalendarEventRow, DateFilter};
use canvas_db::serializer_assignment_rows as adb;
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::locked_for::datetime_string_event;
use chrono::{Datelike, Duration, NaiveDateTime};
use crate::time_parse::WideTime;

use super::assignments_cal::{self, FeedAssignment};
use super::events_api::user_pertinent_contexts;
use super::tz::CalTz;
use super::{
    CalPerm, ContextRef, needs_api_user_content, user_is_root_account_admin,
    user_manageable_appointment_context_codes, user_section_context_codes,
};
use crate::AppState;
use crate::api::{Call, Fallback};
use crate::routes::courses::{accept_language, english};

pub async fn public_feed(
    State(app): State<AppState>,
    Path(feed_code): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    crate::page::feed_problem::serve(app, req, None, move |call| {
        feed_action(call, feed_code, parts, lang, test_host)
    })
    .await
}

/// The feed's owner, from `get_feed_context`.
enum Feed {
    User(i64),
    Course(i64),
    GroupMembership {
        group_id: i64,
        user_id: i64,
        group_name: Option<String>,
    },
}

async fn feed_action(
    call: Call,
    feed_code: String,
    parts: axum::http::request::Parts,
    lang: Option<String>,
    test_host: Option<String>,
) -> Result<Result<Response, crate::page::feed_problem::Refused>, Fallback> {
    use crate::page::feed_problem::{Problem, Refused};
    // `calendars/:feed_code(.:format)`; `respond_to` picks ics or atom after
    // all the work below, else raises `UnknownFormat` (406)
    let (code, path_format) = crate::api::format::split(&feed_code)?;
    let format = crate::api::format::negotiate(&parts.headers, path_format, &["ics", "atom"]);
    let atom = format == Some("atom");
    let pool = call.ctx.app.db.default_pool();
    let feed = if code.starts_with("group_membership") {
        let mut parts = code.splitn(3, '_');
        let uuid = parts.nth(2).unwrap_or("");
        let gm = if uuid.is_empty() {
            None
        } else {
            canvas_db::public_feeds_rows::group_membership_by_uuid(pool, uuid).await?
        };
        let Some(gm) = gm else {
            return Ok(Err(Problem::MismatchedCode.into()));
        };
        if gm.group_workflow_state != "available" {
            return Ok(Err(Problem::UnpublishedGroup.into()));
        }
        Feed::GroupMembership {
            group_id: gm.group_id,
            user_id: gm.user_id,
            group_name: gm.group_name,
        }
    } else {
        match code.split_once('_') {
            Some(("user", uuid)) => match fdb::user_id_for_feed_uuid(pool, uuid).await? {
                Some(uid) => Feed::User(uid),
                None => {
                    return Ok(Err(Refused {
                        problem: Problem::InvalidCode,
                        anonymous: true,
                    }));
                }
            },
            Some(("course", uuid)) => match fdb::course_id_for_uuid(pool, uuid).await? {
                Some(cid) => Feed::Course(cid),
                None => return Ok(Err(Problem::InvalidCode.into())),
            },
            _ => return Ok(Err(Problem::InvalidCode.into())),
        }
    };
    english(&call, lang.as_deref()).await?;
    let (kind, id, uid) = match &feed {
        Feed::Course(id) => ("Course", *id, None),
        Feed::User(uid) => ("User", *uid, Some(*uid)),
        Feed::GroupMembership { group_id, user_id, .. } => ("Group", *group_id, Some(*user_id)),
    };
    // Pre-render before get_options can log asset access or create an
    // assignment group. A refused format still runs get_options below.
    let refused = if format.is_none() {
        use crate::page::error_pages::{ErrorAt, render_not_acceptable_at};
        let mut req = crate::page::Req::from_parts(call.ctx.clone(), &parts);
        // get_feed_context overrides @current_user for this view only.
        if let Some(uid) = uid {
            let user = canvas_db::users::find(pool, uid).await?.ok_or(Fallback::NOT_FOUND)?;
            req.ctx.login = Some(crate::auth::Login {
                user, pseudonym: None, source: crate::auth::Source::Session, real: None,
            });
        }
        let at = ErrorAt { no_badge: true, allow_k5: true, ..ErrorAt::new(kind, id, None) };
        Some(Box::pin(render_not_acceptable_at(&mut req, &parts.headers, at)).await?)
    } else {
        None
    };

    // `set_time_zone` ran before `get_feed_context`, so it saw the session's user.
    let login_tz = match call.ctx.login.as_ref() {
        Some(l) => cdb::users_by_ids(pool, &[l.user.id]).await?.pop().and_then(|u| u.time_zone),
        None => None,
    };
    let root_tz = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    let tz = CalTz::for_request(
        login_tz.as_deref(),
        root_tz.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )?;

    let (mut items, access) = match &feed {
        Feed::User(uid) => user_feed_items(&call, *uid, None, &tz, atom).await?,
        Feed::GroupMembership { group_id, user_id, .. } => {
            user_feed_items(&call, *user_id, Some(ContextRef::Group(*group_id)), &tz, atom).await?
        }
        Feed::Course(cid) => match &call.ctx.login {
            Some(login) => {
                user_feed_items(&call, login.user.id, Some(ContextRef::Course(*cid)), &tz, atom).await?
            }
            None => (course_feed_items(&call, *cid, atom).await?, None),
        },
    };
    if let Some(response) = refused {
        return Ok(Ok(response));
    }
    sort_items(pool, &mut items).await?;

    let (name, description) = match &feed {
        Feed::User(uid) => {
            let name = cdb::users_by_ids(pool, &[*uid])
                .await?
                .pop()
                .and_then(|u| u.name)
                .unwrap_or_default();
            let desc = format!("Calendar events for the user, {name}");
            (name, desc)
        }
        Feed::Course(cid) => {
            let name = fdb::course_names(pool, &[*cid])
                .await?
                .pop()
                .and_then(|c| c.1)
                .unwrap_or_default();
            let desc = format!("Calendar events for the course, {name}");
            (name, desc)
        }
        Feed::GroupMembership { group_name, .. } => {
            let name = group_name.clone().unwrap_or_default();
            let desc = format!("Calendar events for the group, {name}");
            (name, desc)
        }
    };

    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    if atom {
        let ctx = match feed {
            Feed::User(uid) => format!("user_{uid}"),
            Feed::Course(cid) => format!("course_{cid}"),
            Feed::GroupMembership { group_id, .. } => format!("group_{group_id}"),
        };
        // get_feed_context changes both @context and @current_user
        // before the Atom template can raise.
        use crate::page::error_pages::ErrorAt;
        crate::after_write::note_context(kind, id);
        crate::after_write::note_error_at(ErrorAt {
            feed_user: uid, no_badge: true, allow_k5: true, ..ErrorAt::new(kind, id, None)
        });
        let body = atom_xml(&call, &items, &name, &ctx, &host, &tz).await?;
        log_feed_access(&call, &feed, access).await?;
        let mut res = body.into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/atom+xml; charset=utf-8"),
        );
        return Ok(Ok(crate::routes::auth::login_redirect::no_cache(res)));
    }
    let lookups = Lookups::load(&call, &items).await?;
    let mut cal = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:icalendar-ruby".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
        "METHOD:PUBLISH".to_string(),
        fold(&format!("X-WR-CALNAME:{}", text_value(&format!("{name} Calendar (Canvas)")))),
        fold(&format!("X-WR-CALDESC:{}", text_value(&description))),
    ];
    for item in &items {
        if let Some(lines) = item_ics(&call, item, &lookups, &host, &tz).await? {
            cal.extend(lines);
        }
    }
    cal.push("END:VCALENDAR".to_string());
    let mut body = cal.join("\r\n");
    body.push_str("\r\n");

    log_feed_access(&call, &feed, access).await?;
    let mut res = body.into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/calendar; charset=utf-8"),
    );
    Ok(Ok(crate::routes::auth::login_redirect::no_cache(res)))
}

/// One entry of `@events`.
enum Item {
    Event {
        row: CalendarEventRow,
        /// `user_events` matching this event (`appointments` whose `parent_id` is it).
        appointments: Vec<Appointment>,
    },
    Assignment {
        a: FeedAssignment,
        is_sub: bool,
    },
}

struct Appointment {
    user: String,
    comments: Option<String>,
    course_name: String,
}

impl Item {
    fn start_at(&self) -> Option<WideTime> {
        match self {
            Item::Event { row, .. } => row.start_at,
            Item::Assignment { a, .. } => a.row.due_at.map(Into::into),
        }
    }

    fn title(&self) -> &str {
        match self {
            Item::Event { row, .. } => row.title.as_deref().unwrap_or(""),
            Item::Assignment { a, .. } => a.row.title.as_deref().unwrap_or(""),
        }
    }
}

/// `@events.sort_by { |e| [e.start_at || CanvasSort::Last, Canvas::ICU.collation_key(e.title)] }`.
/// Ruby's sort isn't stable, so two dated items with equal keys have no fixed order.
async fn sort_items(pool: &canvas_db::PgPool, items: &mut Vec<Item>) -> Result<(), Fallback> {
    let titles: Vec<String> = items.iter().map(|i| i.title().to_string()).collect();
    let order = canvas_db::courses_rows::icu_sort_order(pool, &titles).await?;
    let mut rank = vec![0usize; items.len()];
    for (r, &i) in order.iter().enumerate() {
        rank[i] = r;
    }
    let mut keyed: Vec<(Option<WideTime>, usize, Item)> = std::mem::take(items)
        .into_iter()
        .enumerate()
        .map(|(i, item)| (item.start_at(), rank[i], item))
        .collect();
    keyed.sort_by(|a, b| match (a.0, b.0) {
        (Some(x), Some(y)) => x.cmp(&y).then(a.1.cmp(&b.1)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.1.cmp(&b.1),
    });
    *items = keyed.into_iter().map(|k| k.2).collect();
    Ok(())
}

/// The `@current_user` branch: assignments, sub-assignments, the user's calendar
/// events, and reserved slots of appointment groups the user manages.
/// When `scoped` is `Some(ctx)` (e.g. `group_membership_<uuid>`), `@contexts` is
/// just `[ctx]` instead of `user_pertinent_contexts`.
async fn user_feed_items(
    call: &Call,
    uid: i64,
    scoped: Option<ContextRef>,
    tz: &CalTz,
    atom: bool,
) -> Result<(Vec<Item>, Option<(i64, ContextRef)>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let start = now - Duration::days(30);
    let end = now + Duration::days(366);

    let mut contexts = match scoped {
        Some(ctx) => vec![ctx],
        None => user_pertinent_contexts(call, uid, Some(uid), &[], None).await?.0,
    };
    let mut seen = HashSet::new();
    contexts.retain(|c| seen.insert(*c));
    // `get_options` -> `get_all_pertinent_contexts`
    let course_ids: Vec<i64> =
        contexts.iter().filter_map(|c| if let ContextRef::Course(id) = c { Some(*id) } else { None }).collect();
    let courses: Vec<(i64, i64)> = cdb::courses_by_ids(pool, &course_ids)
        .await?
        .into_iter()
        .map(|c| (c.id, c.root_account_id))
        .collect();
    let courses: Vec<(i64, i64)> =
        course_ids.iter().filter_map(|id| courses.iter().find(|c| c.0 == *id).copied()).collect();
    super::require_assignment_groups(pool, &courses, "en", now).await?;
    let context_codes: Vec<String> = contexts.iter().map(|c| c.asset_string()).collect();

    let scope = GroupScope {
        users: vec![UserId(uid)],
        ..GroupScope::default()
    };
    let mut perm = CalPerm::load(call, &scope).await?;
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let is_admin = perm.ask(|p| user_is_root_account_admin(p, UserId(uid), domain_root)).await?;
    let section_codes = user_section_context_codes(call, uid, &context_codes, is_admin, false).await?;

    let mut items = Vec::new();
    for sub in [false, true] {
        for a in assignments_cal::feed_assignments(call, uid, &contexts, start, end, sub, tz, atom).await? {
            items.push(Item::Assignment { a, is_sub: sub });
        }
    }

    let user_asset = format!("user_{uid}");
    let events = cdb::list_calendar_events(
        pool,
        &CalendarEventQuery {
            user_asset: Some(&user_asset),
            context_codes: &context_codes,
            section_codes: &section_codes,
            date_filter: DateFilter::Between(start, end),
            important_dates: false,
            blackout_date: false,
        },
    )
    .await?;
    let ids: Vec<i64> = events.iter().map(|e| e.id).collect();
    let parents: HashSet<i64> = cdb::calendar_events_by_parent_ids(pool, &ids)
        .await?
        .into_iter()
        .filter_map(|c| c.parent_calendar_event_id)
        .collect();
    for row in events {
        if !parents.contains(&row.id) {
            items.push(Item::Event { row, appointments: vec![] });
        }
    }

    // Reserved slots in appointment groups this user can manage.
    let mg = user_manageable_appointment_context_codes(call, uid).await?;
    let ag_ids = cdb::manageable_appointment_group_ids(
        pool,
        &mg.full,
        &mg.limited,
        &mg.secondary,
        true,
        now,
        Some((start, end)),
    )
    .await?;
    let ag_codes: Vec<String> = ag_ids.iter().map(|id| format!("appointment_group_{id}")).collect();
    let slots = cdb::list_calendar_events(
        pool,
        &CalendarEventQuery {
            user_asset: Some(&user_asset),
            context_codes: &ag_codes,
            section_codes: &[],
            date_filter: DateFilter::Between(start, end),
            important_dates: false,
            blackout_date: false,
        },
    )
    .await?;
    let slot_ids: Vec<i64> = slots.iter().map(|e| e.id).collect();
    let children = cdb::calendar_events_by_parent_ids(pool, &slot_ids).await?;
    let mut appointments: HashMap<i64, Vec<Appointment>> = HashMap::new();
    for child in &children {
        let Some(parent) = child.parent_calendar_event_id else { continue };
        let Some(code) = child.effective_context_code.as_deref() else { continue };
        let Some(ctx) = contexts.iter().copied().find(|c| {
            matches!(c, ContextRef::Course(_) | ContextRef::Group(_)) && c.asset_string() == code
        }) else {
            continue;
        };
        let Some(user_id) = child.user_id else { continue };
        let (ctype, cid, cname) = match ctx {
            ContextRef::Course(id) => {
                ("Course", id, fdb::course_names(pool, &[id]).await?.pop().and_then(|c| c.1))
            }
            ContextRef::Group(id) => {
                ("Group", id, cdb::groups_by_ids(pool, &[id]).await?.pop().and_then(|g| g.name))
            }
            _ => continue,
        };
        let Some((_, uname)) = fdb::context_user_names(pool, ctype, cid, &[user_id]).await?.pop()
        else {
            continue;
        };
        appointments.entry(parent).or_default().push(Appointment {
            user: uname.unwrap_or_default(),
            comments: child.comments.clone(),
            course_name: cname.unwrap_or_default(),
        });
    }
    let with_children: HashSet<i64> =
        children.iter().filter_map(|c| c.parent_calendar_event_id).collect();
    for row in slots {
        if with_children.contains(&row.id) {
            let appts = appointments.remove(&row.id).unwrap_or_default();
            items.push(Item::Event { row, appointments: appts });
        }
    }
    Ok((items, contexts.last().map(|&ctx| (uid, ctx))))
}

/// `log_asset_access(["calendar_feed", context], "calendar", "other", context: @context)`
/// for each context: the last one wins (`overwrite: true`), logged once against the user.
async fn log_feed_access(call: &Call, feed: &Feed, access: Option<(i64, ContextRef)>) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some((uid, ctx)) = access else {
        return Ok(());
    };
    let root_account_id = match ctx {
        ContextRef::User(_) => 0,
        ContextRef::Course(id) => {
            cdb::courses_by_ids(pool, &[id]).await?.pop().map_or(0, |c| c.root_account_id)
        }
        ContextRef::Group(id) => {
            cdb::groups_by_ids(pool, &[id]).await?.pop().map_or(0, |g| g.root_account_id)
        }
        ContextRef::Account(id) => {
            cdb::account_cal_by_id(pool, id)
                .await?
                .map_or(0, |a| if a.root_account_id == 0 { a.id } else { a.root_account_id })
        }
        _ => 0,
    };
    let code = format!("calendar_feed:{}", ctx.asset_string());
    if let Feed::Course(cid) = feed {
        use canvas_db::calendar_web_rows::{context_membership_type, log_asset_access_view};
        let membership = context_membership_type(pool, "Course", *cid, uid).await?;
        log_asset_access_view(
            pool, uid, "Course", *cid, root_account_id, &code, "calendar", "other",
            membership.as_deref(), None, call.ctx.clock.now_naive(),
        ).await?;
        return Ok(());
    }
    fdb::log_user_asset_access(pool, uid, &code, root_account_id, call.ctx.clock.now_naive())
        .await?;
    Ok(())
}

/// The no-user branch: the course's active assignments (checkpointed ones replaced
/// by their sub-assignments) and its active calendar events, undated ones included.
async fn course_feed_items(call: &Call, course_id: i64, atom: bool) -> Result<Vec<Item>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let course = cdb::courses_by_ids(pool, &[course_id])
        .await?
        .pop()
        .ok_or(Fallback::NOT_FOUND)?;
    // `get_all_pertinent_contexts`: `@contexts = [@context]`
    super::require_assignment_groups(pool, &[(course.id, course.root_account_id)], "en", call.ctx.clock.now_naive())
        .await?;
    let asgs = fdb::course_active_assignment_ids(pool, course_id).await?;
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::account(&env, course.account_id).await?;
    let checkpoints = env.feature_enabled(&target, "discussion_checkpoints").await?;

    let mut plain: Vec<i64> = asgs.iter().map(|a| a.0).collect();
    let mut subs = Vec::new();
    if checkpoints && !asgs.is_empty() {
        let parents: Vec<i64> = asgs.iter().filter(|a| a.1).map(|a| a.0).collect();
        plain.retain(|id| !parents.contains(id));
        if !parents.is_empty() {
            subs = fdb::active_sub_assignment_ids(pool, &parents).await?;
        }
    }

    let mut items = Vec::new();
    let ids = [subs.as_slice(), plain.as_slice()].concat();
    let mut rows = if atom && !ids.is_empty() {
        assignments_cal::course_atom_assignments(call, &ids).await?
    } else {
        adb::assignments(pool, &ids).await?.into_iter().map(|row| (row.id, FeedAssignment {
            row, applied_overrides: vec![], include_description: false, locked: false,
        })).collect()
    };
    for id in subs {
        if let Some(a) = rows.remove(&id) {
            items.push(Item::Assignment { a, is_sub: true });
        }
    }
    let codes = vec![format!("course_{course_id}")];
    for row in cdb::list_calendar_events(
        pool,
        &CalendarEventQuery {
            user_asset: None,
            context_codes: &codes,
            section_codes: &[],
            date_filter: DateFilter::All,
            important_dates: false,
            blackout_date: false,
        },
    )
    .await?
    {
        items.push(Item::Event { row, appointments: vec![] });
    }
    for id in plain {
        if let Some(a) = rows.remove(&id) {
            items.push(Item::Assignment { a, is_sub: false });
        }
    }
    Ok(items)
}

/// Course, group and section rows the items' URLs and summaries need.
#[derive(Default)]
struct Lookups {
    /// `(name, course_code)`.
    courses: HashMap<i64, (Option<String>, Option<String>)>,
    /// Group id to its course id, when the group belongs to a course.
    group_courses: HashMap<i64, Option<i64>>,
    /// Groups, sections, users and appointment groups that exist.
    exists: HashSet<ContextRef>,
    effective: HashMap<String, ContextRef>,
    /// `reply_to_entry_required_count` of each parent assignment's topic.
    required_replies: HashMap<i64, Option<i32>>,
}

impl Lookups {
    async fn load(call: &Call, items: &[Item]) -> Result<Lookups, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let mut refs: HashSet<ContextRef> = HashSet::new();
        let mut parents = Vec::new();
        let mut codes = HashMap::new();
        for item in items {
            match item {
                Item::Event { row, .. } => {
                    refs.insert(event_context(row)?);
                    if let Some(code) = row.effective_context_code.as_deref() {
                        if !codes.contains_key(code) {
                            let mut contexts = Vec::new();
                            for part in code.split(',') {
                                if let Some(c) = ContextRef::parse(part)? {
                                    refs.insert(c);
                                    contexts.push(c);
                                }
                            }
                            codes.insert(code.to_owned(), contexts);
                        }
                    }
                }
                Item::Assignment { a, is_sub } => {
                    refs.insert(ContextRef::Course(a.row.context_id));
                    if *is_sub {
                        parents.extend(a.row.parent_assignment_id);
                    }
                }
            }
        }
        let mut out = Lookups::default();
        let mut course_ids = Vec::new();
        let mut group_ids = Vec::new();
        let mut section_ids = Vec::new();
        let mut user_ids = Vec::new();
        let mut account_ids = Vec::new();
        for r in &refs {
            match *r {
                ContextRef::Course(id) => course_ids.push(id),
                ContextRef::Group(id) => group_ids.push(id),
                ContextRef::CourseSection(id) => section_ids.push(id),
                ContextRef::User(id) => user_ids.push(id),
                ContextRef::Account(id) => account_ids.push(id),
                ContextRef::AppointmentGroup(_) => {
                    out.exists.insert(*r);
                }
            }
        }
        for a in cdb::account_cals_by_ids(pool, &account_ids).await? {
            out.exists.insert(ContextRef::Account(a.id));
        }
        for g in cdb::groups_by_ids(pool, &group_ids).await? {
            out.exists.insert(ContextRef::Group(g.id));
            let course = (g.context_type == "Course").then_some(g.context_id);
            out.group_courses.insert(g.id, course);
            course_ids.extend(course);
        }
        for s in cdb::sections_by_ids(pool, &section_ids).await? {
            out.exists.insert(ContextRef::CourseSection(s.id));
        }
        for u in cdb::users_by_ids(pool, &user_ids).await? {
            out.exists.insert(ContextRef::User(u.id));
        }
        for (id, name, code) in fdb::course_names(pool, &course_ids).await? {
            out.exists.insert(ContextRef::Course(id));
            out.courses.insert(id, (name, code));
        }
        // CalendarEvent#effective_context takes the first result of
        // find_all_by_asset_string. Multi-course appointment codes are a
        // single unordered Course.where(id: ids), not the first listed id.
        for (code, contexts) in codes {
            let first = contexts.iter().copied().find(|c| out.exists.contains(c));
            if let Some(mut context) = first {
                if matches!(context, ContextRef::Course(_)) && contexts.len() > 1 {
                    let ids: Vec<_> = contexts.iter().filter_map(|c| match c {
                        ContextRef::Course(id) => Some(*id),
                        _ => None,
                    }).collect();
                    if let Some(&id) = cdb::course_ids_heap_order(pool, &ids).await?.first() {
                        context = ContextRef::Course(id);
                    }
                }
                out.effective.insert(code, context);
            }
        }
        out.required_replies =
            fdb::reply_to_entry_required_counts(pool, &parents).await?.into_iter().collect();
        Ok(out)
    }

    fn course_code(&self, id: i64) -> &str {
        self.courses
            .get(&id)
            .and_then(|c| c.1.as_deref())
            .unwrap_or("")
    }
}

fn event_context(row: &CalendarEventRow) -> Result<ContextRef, Fallback> {
    Ok(match row.context_type.as_str() {
        "Course" => ContextRef::Course(row.context_id),
        "User" => ContextRef::User(row.context_id),
        "Group" => ContextRef::Group(row.context_id),
        "Account" => ContextRef::Account(row.context_id),
        "CourseSection" => ContextRef::CourseSection(row.context_id),
        "AppointmentGroup" => ContextRef::AppointmentGroup(row.context_id),
        other => return Err(super::context_type_error(other)),
    })
}

fn table_for(ctx: ContextRef) -> (&'static str, i64) {
    match ctx {
        ContextRef::Course(id) => ("Course", id),
        ContextRef::User(id) => ("User", id),
        ContextRef::Group(id) => ("Group", id),
        ContextRef::Account(id) => ("Account", id),
        ContextRef::CourseSection(id) => ("CourseSection", id),
        ContextRef::AppointmentGroup(id) => ("AppointmentGroup", id),
    }
}

/// `CalendarEvent::IcalEvent#to_ics(in_own_calendar: false)` as VEVENT lines,
/// or `None` for an undated item.
async fn item_ics(
    call: &Call,
    item: &Item,
    lk: &Lookups,
    host: &str,
    tz: &CalTz,
) -> Result<Option<Vec<String>>, Fallback> {
    let Some(start_at) = item.start_at() else {
        return Ok(None);
    };
    let (end_at, all_day, all_day_date, updated_at, raw_desc, include_desc) = match item {
        Item::Event { row, .. } => (
            row.end_at,
            row.all_day.unwrap_or(false),
            row.all_day_date,
            Some(row.updated_at),
            row.description.as_deref(),
            true,
        ),
        Item::Assignment { a, .. } => (
            a.row.due_at.map(Into::into),
            a.row.all_day,
            a.row.all_day_date.map(Into::into),
            a.row.updated_at,
            a.row.description.as_deref(),
            a.include_description,
        ),
    };

    // `api_user_content(description, @event.context, nil, location: asset_string)`
    let (asset, context) = match item {
        Item::Event { row, .. } => (format!("calendar_event_{}", row.id), event_context(row)?),
        Item::Assignment { a, is_sub } => (
            format!("{}_{}", if *is_sub { "sub_assignment" } else { "assignment" }, a.row.id),
            ContextRef::Course(a.row.context_id),
        ),
    };
    let mut description: Option<String> = None;
    let mut alt_desc: Option<String> = None;
    if let (Some(desc), true) = (raw_desc, include_desc) {
        let html = if needs_api_user_content(call, desc) {
            let (ctype, cid) = table_for(context);
            let media_ctx = match context {
                ContextRef::Course(id) => Some(("courses", id)),
                ContextRef::User(id) => Some(("users", id)),
                _ => None,
            };
            super::rewrite_api_user_content_at(
                call,
                &format!("http://{host}"),
                desc,
                ctype,
                cid,
                media_ctx,
                Some(&asset),
                None,
                false,
            )
                .await?
        } else {
            desc.to_string()
        };
        let mut text = canvas_a11y::html_text::calendar_text(&html)
            .map_err(|_| Fallback::raised("SystemStackError", "stack level too deep".into()))?;
        // Nokogiri strips control bytes from the parsed text, but the
        // X-ALT-DESC field retains the original HTML.
        text.retain(|c| c >= ' ' || matches!(c, '\t' | '\n' | '\r'));
        description = Some(text_new(&text));
        alt_desc = Some(text_new(&html));
    }

    // Each assignment to `event.summary` goes through `Values::Text.new`.
    let title = match item {
        Item::Event { row, .. } => row.title.clone().unwrap_or_default(),
        Item::Assignment { a, is_sub: true } => title_with_required_replies(&a.row, lk),
        Item::Assignment { a, .. } => a.row.title.clone().unwrap_or_default(),
    };
    let mut summary = text_new(&title);

    let location = match item {
        Item::Event { row, .. } => {
            let parts: Vec<&str> = [row.location_name.as_deref(), row.location_address.as_deref()]
                .into_iter()
                .flatten()
                .filter(|s| !s.chars().all(char::is_whitespace))
                .collect();
            Some(text_new(&parts.join(", ")))
        }
        Item::Assignment { .. } => None,
    };

    if let Item::Event { appointments, .. } = item {
        if let Some(first) = appointments.first() {
            let mut d = match description.take() {
                None => text_new(&format!("{}\n\n", first.course_name)),
                Some(d) => format!("{d}\n\n{}\n\n", first.course_name),
            };
            d.push_str("Participants: ");
            for appt in appointments {
                d.push('\n');
                d.push_str(&appt.user);
            }
            let comments: Vec<&str> =
                appointments.iter().map(|a| a.comments.as_deref().unwrap_or("")).collect();
            d.push_str("\n\n");
            d.push_str(&comments.join(",\n"));
            description = Some(d);
        }
    }

    let (tag_and_id, uid_tag, uid_id, event_ctx) = match item {
        Item::Event { row, .. } => {
            let eff = row.effective_context_code.as_ref()
                .and_then(|code| lk.effective.get(code)).copied().unwrap_or(event_context(row)?);
            (
                format!("calendar_event_{}", row.id),
                "calendar-event",
                row.id,
                eff,
            )
        }
        Item::Assignment { a, is_sub: true } => (
            // `"assignment_#{parent_assignment_id}"`
            format!("assignment_{}", a.row.parent_assignment_id.map(|id| id.to_string()).unwrap_or_default()),
            "sub-assignment",
            a.row.id,
            ContextRef::Course(a.row.context_id),
        ),
        Item::Assignment { a, is_sub: false } => (
            format!("assignment_{}", a.row.id),
            "assignment",
            a.row.id,
            ContextRef::Course(a.row.context_id),
        ),
    };
    let local = tz.utc_to_local(start_at.representative);
    let url = format!(
        "https://{host}/calendar?include_contexts={}&month={:02}&year={}#{tag_and_id}",
        event_ctx.asset_string(),
        local.month(),
        start_at.with_clock(local).year
    );
    let mut uid = format!("event-{uid_tag}-{uid_id}");

    if let Item::Assignment { a, .. } = item {
        for ov in &a.applied_overrides {
            if !ov.due_at_overridden {
                continue;
            }
            uid = format!("event-assignment-override-{}", ov.id);
            summary = text_new(&format!("{title} ({})", ov.title));
        }
    }

    // `associated_course`
    let course = match item {
        Item::Event { .. } => match event_ctx {
            ContextRef::Course(id) => Some(id),
            ContextRef::Group(id) => lk.group_courses.get(&id).copied().flatten(),
            _ => None,
        },
        Item::Assignment { a, .. } => Some(a.row.context_id),
    };
    if let Some(cid) = course {
        summary = text_new(&format!("{summary} [{}]", lk.course_code(cid)));
    }

    let mut lines = vec!["BEGIN:VEVENT".to_string()];
    if let Some(u) = updated_at {
        lines.push(format!("DTSTAMP:{}", ical_time(u)));
    }
    lines.push(fold(&format!("UID:{}", text_value(&uid))));
    match (all_day, all_day_date) {
        (true, Some(d)) => {
            lines.push(format!(
                "DTSTART;VALUE=DATE;VALUE=DATE:{}{:04}{:02}{:02}",
                if d.year() < 0 { "-" } else { "" }, d.year().unsigned_abs(), d.month(), d.day()
            ));
        }
        _ => {
            lines.push(format!("DTSTART:{}", ical_time(start_at)));
            if let Some(e) = end_at {
                lines.push(format!("DTEND:{}", ical_time(e)));
            }
        }
    }
    lines.push("CLASS:PUBLIC".to_string());
    if let Some(d) = &description {
        lines.push(fold(&format!("DESCRIPTION:{}", text_value(d))));
    }
    if let Some(l) = &location {
        lines.push(fold(&format!("LOCATION:{}", text_value(l))));
    }
    lines.push("SEQUENCE:0".to_string());
    lines.push(fold(&format!("SUMMARY:{}", text_value(&summary))));
    lines.push(fold(&format!("URL;VALUE=URI:{url}")));
    if let Some(h) = &alt_desc {
        lines.push(fold(&format!("X-ALT-DESC;FMTTYPE=text/html:{}", text_value(h))));
    }
    lines.push("END:VEVENT".to_string());
    Ok(Some(lines))
}

/// `SubAssignment#title_with_required_replies`.
fn title_with_required_replies(row: &adb::Assignment, lk: &Lookups) -> String {
    let title = row.title.clone().unwrap_or_default();
    match row.sub_assignment_tag.as_deref() {
        Some("reply_to_topic") => format!("{title} Reply to Topic"),
        Some("reply_to_entry") => {
            let n = row
                .parent_assignment_id
                .and_then(|p| lk.required_replies.get(&p).copied().flatten())
                .unwrap_or(1);
            format!("{title} Required Replies ({n})")
        }
        _ => title,
    }
}

/// `Icalendar::Values::DateTime.new(t.utc.change(sec: 0), "tzid" => "UTC")`.
fn ical_time(t: impl Into<WideTime>) -> String {
    let t = t.into();
    format!("{}{}", t.iso_year(), t.representative.format("%m%dT%H%M00Z"))
}

/// `Icalendar::Values::Text.new(value)`: it unescapes iCal escapes in the input.
fn text_new(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

/// `Icalendar::Values::Text#value_ical`.
fn text_value(s: &str) -> String {
    let s = s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,");
    s.replace("\r\n", "\\n").replace('\n', "\\n")
}

/// `Icalendar::Component#ical_fold`: lines over 75 octets split between
/// graphemes (`/\P{M}\p{M}*/`), continuation lines indented by one space.
fn fold(line: &str) -> String {
    use std::sync::LazyLock;
    static GRAPHEME: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\P{M}\p{M}*").unwrap());
    if line.len() <= 75 {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + line.len() / 70 * 3);
    let mut bytes = 0;
    for g in GRAPHEME.find_iter(line) {
        if bytes + g.len() > 75 {
            out.push_str("\r\n ");
            bytes = 1;
        }
        out.push_str(g.as_str());
        bytes += g.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_like_icalendar_ruby() {
        let line = "URL;VALUE=URI:https://localhost/calendar?include_contexts=course_16625&month=11&year=2026#calendar_event_534";
        assert_eq!(
            fold(line),
            "URL;VALUE=URI:https://localhost/calendar?include_contexts=course_16625&mont\r\n h=11&year=2026#calendar_event_534"
        );
        assert_eq!(text_value("a, b; c\\d\ne"), "a\\, b\\; c\\\\d\\ne");
        assert_eq!(text_new("x\\ny"), "x\ny");
    }
}

/// `AtomFeedHelper.render_xml(title:, link: calendar_url_for(@context), entries: @events)`
/// with `exclude_description: locked_for?(@current_user)`, as Nokogiri reserializes it.
async fn atom_xml(
    call: &Call,
    items: &[Item],
    name: &str,
    ctx: &str,
    host: &str,
    tz: &CalTz,
) -> Result<String, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let lookups = Lookups::load(call, items).await?;
    let local_now = tz.utc_to_local(now);
    let link = format!("{}/calendar?include_contexts={ctx}", call.origin);
    let stamp = |t: NaiveDateTime| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let local = |t: NaiveDateTime| tz.utc_to_local(t);

    let mut names: HashMap<ContextRef, String> = HashMap::new();
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
    );
    out.push_str(&format!("  <id>{}</id>\n", xml_text(&link)));
    out.push_str(&format!("  <link href=\"{}\" rel=\"self\"/>\n", xml_attr(&link)));
    out.push_str(&format!("  <title>{}</title>\n", xml_text(&format!("{name} Calendar Feed"))));
    out.push_str(&format!("  <updated>{}</updated>\n", stamp(now)));

    // In recovery mode libxml drops text entity references after the
    // first invalid XML character. Attributes are parsed independently.
    let mut recovering = false;
    let mut entry_text = |s: &str| {
        let mut escaped = String::new();
        for part in s.split_inclusive(|c| !xml_char(c)) {
            if recovering {
                escaped.push_str(&xml_text(&part.replace(['<', '>', '&'], "")));
            } else {
                escaped.push_str(&xml_text(part));
            }
            recovering |= part.ends_with(|c| !xml_char(c));
        }
        escaped
    };
    for item in items {
        let (author, content, id, href, published, title, updated) = match item {
            Item::Event { row, .. } => {
                let ctx = event_context(row)?;
                let (prefix, ctx_name) = match ctx {
                    ContextRef::Course(id) => (format!("courses/{id}"), fdb::course_names(pool, &[id]).await?.pop().and_then(|c| c.1)),
                    ContextRef::User(id) => (format!("users/{id}"), cdb::users_by_ids(pool, &[id]).await?.pop().and_then(|u| u.name)),
                    ContextRef::Group(id) => (format!("groups/{id}"), cdb::groups_by_ids(pool, &[id]).await?.pop().and_then(|g| g.name)),
                    ContextRef::CourseSection(id) => (format!("coursesections/{id}"), cdb::sections_by_ids(pool, &[id]).await?.pop().map(|s| s.name)),
                    ContextRef::Account(id) => (format!("accounts/{id}"), cdb::account_cal_by_id(pool, id).await?.and_then(|a| a.name)),
                    // `AppointmentGroup#name` doesn't exist: Rails answers 500
                    ContextRef::AppointmentGroup(_) => {
                        return Err(Fallback::raised(
                            "NoMethodError",
                            "undefined method 'name' for an instance of AppointmentGroup".into(),
                        ));
                    }
                };
                let ctx_name = match names.get(&ctx) {
                    Some(n) => n.clone(),
                    None => {
                        let n = ctx_name.unwrap_or_default();
                        names.insert(ctx, n.clone());
                        n
                    }
                };
                let wall = |t: WideTime| t.with_clock(local(t.representative));
                let start = row.start_at.map(wall);
                let fmt = |t: Option<WideTime>, f: &str| t.map(|t| {
                    t.representative.format(&f.replace("%Y", &t.iso_year())).to_string()
                });
                let when = start.map(|s| datetime_string_event(s, local_now)).unwrap_or_default();
                let content = format!("{when}<br/>{}", row.description.as_deref().unwrap_or(""));
                let href = format!(
                    "http://{host}/{prefix}/calendar?month={}&year={}#calendar_event_{}",
                    fmt(start, "%m").unwrap_or_default(),
                    fmt(start, "%Y").unwrap_or_default(),
                    row.id
                );
                let id = format!(
                    "tag:{host},{}:/calendar_events/calendar_event_{}_{}_{}",
                    local(row.created_at).format("%Y-%m-%d"),
                    row.id,
                    fmt(start, "%Y-%m-%d-%H-%M").unwrap_or_else(|| "none".into()),
                    fmt(row.end_at.map(wall), "%Y-%m-%d-%H-%M").unwrap_or_default()
                );
                let title = format!("Calendar Event: {}", row.title.as_deref().unwrap_or(""));
                (ctx_name, content, id, href, row.created_at, title, row.updated_at)
            }
            Item::Assignment { a, is_sub } => {
                let r = &a.row;
                let locked = a.locked;
                let author = fdb::course_names(pool, &[r.context_id])
                    .await?
                    .pop()
                    .and_then(|c| c.1)
                    .unwrap_or_default();
                let due = r.due_at.map(|d| d.with_clock(local(d.representative)));
                let mut content = format!(
                    "Due: {}",
                    due.map(|d| datetime_string_event(d, local_now).replacen(" at ", " by ", 1)).unwrap_or_default()
                );
                if !locked {
                    let d = r.description.as_deref().unwrap_or("");
                    content.push_str(&format!("<br/>{d}<br/><br/>\n        <div>\n          {d}\n        </div>\n      "));
                }
                let created = r.created_at.ok_or_else(|| Fallback::nil_method("utc"))?;
                let updated = r.updated_at.ok_or_else(|| Fallback::nil_method("utc"))?;
                let (kind, link_id, title) = if *is_sub {
                    let mut title = title_with_required_replies(r, &lookups);
                    for ov in &a.applied_overrides {
                        if ov.due_at_overridden && !ov.title.trim().is_empty() {
                            title.push_str(&format!(" ({})", ov.title));
                        }
                    }
                    ("sub_assignment", r.parent_assignment_id, title)
                } else {
                    ("assignment", Some(r.id), r.title.clone().unwrap_or_default())
                };
                let id = format!(
                    "tag:{host},{}:/{kind}s/{kind}_{}_{}",
                    local(created).format("%Y-%m-%d"),
                    r.id,
                    due.map_or_else(|| "none".into(), |d| format!("{}-{}", d.iso_year(), d.representative.format("%m-%d-%H-%M")))
                );
                let link_id = link_id.map(|v| v.to_string()).unwrap_or_default();
                let href = format!("http://{host}/courses/{}/assignments/{link_id}", r.context_id);
                let title = format!("Assignment: {title}");
                (author, content, id, href, created, title, updated)
            }
        };
        out.push_str("  <entry>\n    <author>\n");
        out.push_str(&format!("      <name>{}</name>\n    </author>\n", entry_text(&author)));
        out.push_str(&format!("    <content type=\"html\">{}</content>\n", entry_text(&content)));
        out.push_str(&format!("    <id>{}</id>\n", entry_text(&id)));
        out.push_str(&format!("    <link href=\"{}\"/>\n", xml_attr(&href)));
        out.push_str(&format!("    <published>{}</published>\n", stamp(published)));
        out.push_str(&format!("    <title>{}</title>\n", entry_text(&title)));
        out.push_str(&format!("    <updated>{}</updated>\n", stamp(updated)));
        out.push_str(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", stamp(updated)));
    }
    out.push_str(&format!("  <dc:date>{}</dc:date>\n</feed>\n", stamp(now)));
    Ok(out)
}

/// Nokogiri reparses the RSS maker's XML, normalizing newlines and
/// dropping characters forbidden by XML 1.0 before serializing again.
fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))
}

fn xml_text(s: &str) -> String {
    let mut text = s.replace("\r\n", "\n").replace('\r', "\n");
    text.retain(|c| matches!(c, '\t' | '\n') || (c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}')));
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn xml_attr(s: &str) -> String {
    xml_text(s).replace('"', "&quot;")
}
