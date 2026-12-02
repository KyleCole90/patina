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
use chrono::{Datelike, Duration, NaiveDateTime, Timelike};

use super::assignments_cal::{self, FeedAssignment};
use super::events_api::user_pertinent_contexts;
use super::tz::CalTz;
use super::{
    CalPerm, ContextRef, Outcome, html_needs_ruby_rewrite, user_is_root_account_admin,
    user_manageable_appointment_context_codes, user_section_context_codes,
};
use crate::AppState;
use crate::api::{self, Call, Fallback};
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
    let (again, app2) = (parts.clone(), app.clone());
    api::serve(app, Request::from_parts(parts, body), move |call| async move {
        match feed_action(call, feed_code, lang, test_host).await {
            Err(Fallback("unauthorized feed page")) => Ok(invalid_feed_page(app2, again).await),
            other => other,
        }
    })
    .await
}

/// `shared/unauthorized_feed` (400): `get_feed_context` found no user or
/// context for the code ("The verification code is invalid.").
async fn invalid_feed_page(app: AppState, parts: axum::http::request::Parts) -> Response {
    let req = Request::from_parts(parts, axum::body::Body::empty());
    crate::page::serve(app, req, |mut req| async move {
        // the request's format is ics or atom: nothing calls js_env
        req.html_format = false;
        req.ctx.localized = true;
        let shell = match req.ctx.login {
            Some(_) => crate::page::Shell::load(&req).await?,
            None => crate::page::Shell::load_anonymous(&req).await?,
        };
        let l = shell.locale.as_str();
        let user = req.ctx.login.as_ref();
        let url = format!("{}://{}{}", req.scheme, req.host, req.fullpath);
        let esc = crate::redirect::html_escape;
        let (email_label, roles) = match user {
            Some(_) => (
                esc(&crate::i18n::before_label(
                    l,
                    &crate::i18n::t(l, "shared.errors.error_form.labels.email_optional", "Email (optional)", &[]),
                )),
                format!(
                    "\n      <input value=\"{}\" autocomplete=\"off\" type=\"hidden\" name=\"error[user_roles]\" id=\"error_user_roles\" />",
                    esc(&shell.roles().join(","))
                ),
            ),
            None => (
                esc(&crate::i18n::before_label(
                    l,
                    &crate::i18n::t(l, "shared.errors.error_form.labels.email_required", "Email (required)", &[]),
                )),
                String::new(),
            ),
        };
        let email = match user {
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?.unwrap_or_default(),
            None => String::new(),
        };
        let title = crate::i18n::t(l, "shared.unauthorized_feed.title", "Invalid Feed", &[]);
        let bad_params = esc(&crate::i18n::t(
            l,
            "shared.unauthorized_feed.bad_params",
            "The parameters for the feed you were trying to access are invalid.",
            &[],
        ));
        let problem = esc(&crate::i18n::t(
            l,
            "application.errors.invalid_verification_code",
            "The verification code is invalid.",
            &[],
        ));
        let feedback = esc(&crate::i18n::t(
            l,
            "shared.unauthorized_feed.feedback",
            "If you're pretty sure this url was supposed to work, please tell us how you got here by clicking the link below, and we'll look into it.",
            &[],
        ));
        let tell_us = esc(&crate::i18n::t(
            l,
            "shared.unauthorized_feed.links.feedback",
            "Tell us what you were looking for",
            &[],
        ));
        let send_btn = esc(&crate::i18n::t(
            l,
            "shared.errors.error_form.buttons.submit",
            "Send Comments",
            &[],
        ));
        let content = format!(
            r##"<div style="width: 410px; margin-left: auto; margin-right: auto; margin-top: 10px;">
  <h2>{title_esc}</h2>
  <p>{bad_params}
  {problem}
  </p>
  <p>{feedback}</p>
  <a href="#" style="font-size: 1.2em;" class="submit_error_link discussion-topic">{tell_us}</a>
  <form id="submit_error_form" style="display: none;" action="/error_reports" method="POST">
  <input value="404" autocomplete="off" type="hidden" name="error[category]" id="error_category" />
  <input autocomplete="off" type="hidden" name="error[id]" id="error_id" />
  <input value="{url}" autocomplete="off" type="hidden" name="error[url]" id="error_url" />
  <div style="width: 100%; margin: 0px auto;">
    <input value="" type="text" name="error[username]" id="error_username" />
    <textarea style="width: 100%; height: 100px; border: 1px solid #888;" name="error[comments]" id="error_comments">
</textarea>
      {email_label}{roles}
    <input value="{email}" style="border: 1px solid #888;" type="text" name="error[email]" id="error_email" />
  </div>
  <div class="button-container">
    <button type="submit" class="btn">{send_btn}</button>
  </div>
</form>

</div>
"##,
            title_esc = esc(&title),
            url = esc(&url),
            email = esc(&email),
        );
        let page = crate::page::Page {
            title: Some(title),
            js_bundles: vec!["error_form"],
            content,
            // unauthorized_feed renders before anything calls js_env
            js_env_from_view: true,
            ..crate::page::Page::default()
        };
        let mut res = crate::page::render(&req, &shell, page).await?;
        *res.status_mut() = axum::http::StatusCode::BAD_REQUEST;
        Ok(res)
    })
    .await
}

/// The feed's owner, from `get_feed_context`.
enum Feed {
    User(i64),
    Course(i64),
}

async fn feed_action(
    call: Call,
    feed_code: String,
    lang: Option<String>,
    test_host: Option<String>,
) -> Outcome {
    let (code, atom) = match feed_code.split_once('.') {
        Some((code, "ics")) => (code, false),
        Some((code, "atom")) => (code, true),
        _ => return Err(Fallback("public calendar iCal/Atom feed")),
    };
    let pool = call.ctx.app.db.default_pool();
    let feed = match code.split_once('_') {
        _ if code.starts_with("group_membership") => {
            return Err(Fallback("public calendar group_membership feed"));
        }
        Some(("user", uuid)) => fdb::user_id_for_feed_uuid(pool, uuid).await?.map(Feed::User),
        Some(("course", uuid)) => fdb::course_id_for_uuid(pool, uuid).await?.map(Feed::Course),
        _ => return Err(Fallback("public calendar feed context type")),
    };
    // `shared/unauthorized_feed`, a 400 HTML page
    let Some(feed) = feed else {
        return Err(Fallback("unauthorized feed page"));
    };
    english(&call, lang.as_deref()).await?;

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

    let mut items = match feed {
        Feed::User(uid) => user_feed_items(&call, uid, &tz).await?,
        Feed::Course(cid) => course_feed_items(&call, cid).await?,
    };
    sort_items(pool, &mut items).await?;

    let (name, description) = match feed {
        Feed::User(uid) => {
            let name = cdb::users_by_ids(pool, &[uid]).await?.pop().and_then(|u| u.name);
            let name = name.ok_or(Fallback("calendar feed context without a name"))?;
            let desc = format!("Calendar events for the user, {name}");
            (name, desc)
        }
        Feed::Course(cid) => {
            let name = fdb::course_names(pool, &[cid]).await?.pop().and_then(|c| c.1);
            let name = name.ok_or(Fallback("calendar feed context without a name"))?;
            let desc = format!("Calendar events for the course, {name}");
            (name, desc)
        }
    };

    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    if atom {
        let ctx = match feed {
            Feed::User(uid) => format!("user_{uid}"),
            Feed::Course(cid) => format!("course_{cid}"),
        };
        let body = atom_xml(&call, &items, &name, &ctx, &host, &tz).await?;
        let mut res = body.into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/atom+xml; charset=utf-8"),
        );
        return Ok(res);
    }
    let lookups = Lookups::load(&call, &items).await?;
    let mut cal = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:icalendar-ruby".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
        "METHOD:PUBLISH".to_string(),
        fold(&format!("X-WR-CALNAME:{}", text_value(&format!("{name} Calendar (Canvas)"))))?,
        fold(&format!("X-WR-CALDESC:{}", text_value(&description)))?,
    ];
    for item in &items {
        if let Some(lines) = item_ics(&call, item, &lookups, &host, &tz).await? {
            cal.extend(lines);
        }
    }
    cal.push("END:VCALENDAR".to_string());
    let mut body = cal.join("\r\n");
    body.push_str("\r\n");

    let mut res = body.into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/calendar; charset=utf-8"),
    );
    Ok(res)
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
    fn start_at(&self) -> Option<NaiveDateTime> {
        match self {
            Item::Event { row, .. } => row.start_at,
            Item::Assignment { a, .. } => a.row.due_at,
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
    let mut keyed: Vec<(Option<NaiveDateTime>, usize, Item)> = std::mem::take(items)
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
    for w in keyed.windows(2) {
        if w[0].0.is_some() && w[0].0 == w[1].0 && w[0].2.title() == w[1].2.title() {
            return Err(Fallback("calendar feed items with equal sort keys"));
        }
    }
    *items = keyed.into_iter().map(|k| k.2).collect();
    Ok(())
}

/// The `@current_user` branch: assignments, sub-assignments, the user's calendar
/// events, and reserved slots of appointment groups the user manages.
async fn user_feed_items(call: &Call, uid: i64, tz: &CalTz) -> Result<Vec<Item>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let start = now - Duration::days(30);
    let end = now + Duration::days(366);

    let (mut contexts, _) = user_pertinent_contexts(call, uid, Some(uid), &[], None).await?;
    let mut seen = HashSet::new();
    contexts.retain(|c| seen.insert(*c));
    log_feed_access(call, uid, &contexts).await?;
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
        for a in assignments_cal::feed_assignments(call, uid, &contexts, start, end, sub, tz).await? {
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
            user: uname.ok_or(Fallback("appointment user without a name"))?,
            comments: child.comments.clone(),
            course_name: cname.ok_or(Fallback("appointment context without a name"))?,
        });
    }
    let with_children: HashSet<i64> =
        children.iter().filter_map(|c| c.parent_calendar_event_id).collect();
    for row in slots {
        if with_children.contains(&row.id) {
            let appts = appointments.remove(&row.id).unwrap_or_default();
            if appts.len() > 1 {
                // `child_events` has no ORDER BY, so the participant list order isn't fixed.
                return Err(Fallback("calendar feed slot with several appointments"));
            }
            items.push(Item::Event { row, appointments: appts });
        }
    }
    Ok(items)
}

/// `log_asset_access(["calendar_feed", context], "calendar", "other", context: @context)`
/// for each context: the last one wins (`overwrite: true`), logged once against the user.
async fn log_feed_access(call: &Call, uid: i64, contexts: &[ContextRef]) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let last = |pred: fn(&ContextRef) -> bool| contexts.iter().filter(|c| pred(c)).count();
    let accounts = last(|c| matches!(c, ContextRef::Account(_)));
    let groups = last(|c| matches!(c, ContextRef::Group(_)));
    let courses = last(|c| matches!(c, ContextRef::Course(_)));
    // Courses, groups and accounts come back from SQL without ORDER BY.
    let ambiguous = if accounts > 0 {
        accounts > 1
    } else if groups > 0 {
        groups > 1
    } else {
        courses > 1
    };
    if ambiguous {
        return Err(Fallback("calendar feed asset access context order"));
    }
    let Some(&ctx) = contexts.last() else {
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
        _ => return Err(Fallback("calendar feed asset access context")),
    };
    let code = format!("calendar_feed:{}", ctx.asset_string());
    fdb::log_user_asset_access(pool, uid, &code, root_account_id, call.ctx.clock.now_naive())
        .await?;
    Ok(())
}

/// The no-user branch: the course's active assignments (checkpointed ones replaced
/// by their sub-assignments) and its active calendar events, undated ones included.
async fn course_feed_items(call: &Call, course_id: i64) -> Result<Vec<Item>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let asgs = fdb::course_active_assignment_ids(pool, course_id).await?;
    let course = cdb::courses_by_ids(pool, &[course_id])
        .await?
        .pop()
        .ok_or(Fallback("calendar feed course row"))?;
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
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
    let mut rows: HashMap<i64, adb::Assignment> = adb::assignments(pool, &[subs.clone(), plain.clone()].concat())
        .await?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();
    let take = |rows: &mut HashMap<i64, adb::Assignment>, id: i64| {
        rows.remove(&id).ok_or(Fallback("calendar feed assignment row"))
    };
    for id in subs {
        let row = take(&mut rows, id)?;
        items.push(Item::Assignment {
            a: FeedAssignment { row, applied_overrides: vec![], include_description: false, locked: None },
            is_sub: true,
        });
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
        let row = take(&mut rows, id)?;
        items.push(Item::Assignment {
            a: FeedAssignment { row, applied_overrides: vec![], include_description: false, locked: None },
            is_sub: false,
        });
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
    /// `reply_to_entry_required_count` of each parent assignment's topic.
    required_replies: HashMap<i64, Option<i32>>,
}

impl Lookups {
    async fn load(call: &Call, items: &[Item]) -> Result<Lookups, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let mut refs: HashSet<ContextRef> = HashSet::new();
        let mut parents = Vec::new();
        for item in items {
            match item {
                Item::Event { row, .. } => {
                    refs.insert(event_context(row)?);
                    if let Some(code) = row.effective_context_code.as_deref() {
                        if let Some(c) = ContextRef::parse(code)? {
                            refs.insert(c);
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
        for r in &refs {
            match *r {
                ContextRef::Course(id) => course_ids.push(id),
                ContextRef::Group(id) => group_ids.push(id),
                ContextRef::CourseSection(id) => section_ids.push(id),
                ContextRef::User(id) => user_ids.push(id),
                ContextRef::AppointmentGroup(_) => {
                    out.exists.insert(*r);
                }
                ContextRef::Account(_) => return Err(Fallback("calendar feed account event")),
            }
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
        out.required_replies =
            fdb::reply_to_entry_required_counts(pool, &parents).await?.into_iter().collect();
        Ok(out)
    }

    fn course_code(&self, id: i64) -> Result<&str, Fallback> {
        self.courses
            .get(&id)
            .and_then(|c| c.1.as_deref())
            .ok_or(Fallback("calendar feed course without a course_code"))
    }
}

fn event_context(row: &CalendarEventRow) -> Result<ContextRef, Fallback> {
    Ok(match row.context_type.as_str() {
        "Course" => ContextRef::Course(row.context_id),
        "User" => ContextRef::User(row.context_id),
        "Group" => ContextRef::Group(row.context_id),
        "CourseSection" => ContextRef::CourseSection(row.context_id),
        "AppointmentGroup" => ContextRef::AppointmentGroup(row.context_id),
        _ => return Err(Fallback("unknown event context_type")),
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
            a.row.due_at,
            a.row.all_day,
            a.row.all_day_date,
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
        let html = if !desc.is_empty() && html_needs_ruby_rewrite(desc) {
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
        let text = canvas_a11y::html_text::html_to_text(&html).map_err(|e| Fallback(e.0))?;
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
            let eff = match row.effective_context_code.as_deref() {
                Some(code) if code.contains(',') => {
                    return Err(Fallback("calendar feed event with several contexts"));
                }
                Some(code) => match ContextRef::parse(code)? {
                    Some(c) if lk.exists.contains(&c) => c,
                    _ => return Err(Fallback("calendar feed effective context not found")),
                },
                None => event_context(row)?,
            };
            (
                format!("calendar_event_{}", row.id),
                "calendar-event",
                row.id,
                eff,
            )
        }
        Item::Assignment { a, is_sub: true } => (
            format!(
                "assignment_{}",
                a.row.parent_assignment_id.ok_or(Fallback("sub_assignment missing parent_assignment_id"))?
            ),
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
    let local = tz.utc_to_local(start_at);
    let url = format!(
        "https://{host}/calendar?include_contexts={}&month={:02}&year={}#{tag_and_id}",
        event_ctx.asset_string(),
        local.month(),
        local.year()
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
            ContextRef::AppointmentGroup(_) => {
                return Err(Fallback("calendar feed appointment group effective context"));
            }
            _ => None,
        },
        Item::Assignment { a, .. } => Some(a.row.context_id),
    };
    if let Some(cid) = course {
        summary = text_new(&format!("{summary} [{}]", lk.course_code(cid)?));
    }

    let mut lines = vec!["BEGIN:VEVENT".to_string()];
    if let Some(u) = updated_at {
        lines.push(format!("DTSTAMP:{}", ical_time(u)));
    }
    lines.push(fold(&format!("UID:{}", text_value(&uid)))?);
    match (all_day, all_day_date) {
        (true, Some(d)) => {
            lines.push(format!("DTSTART;VALUE=DATE;VALUE=DATE:{}", d.format("%Y%m%d")));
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
        lines.push(fold(&format!("DESCRIPTION:{}", text_value(d)))?);
    }
    if let Some(l) = &location {
        lines.push(fold(&format!("LOCATION:{}", text_value(l)))?);
    }
    lines.push("SEQUENCE:0".to_string());
    lines.push(fold(&format!("SUMMARY:{}", text_value(&summary)))?);
    lines.push(fold(&format!("URL;VALUE=URI:{url}"))?);
    if let Some(h) = &alt_desc {
        lines.push(fold(&format!("X-ALT-DESC;FMTTYPE=text/html:{}", text_value(h)))?);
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
fn ical_time(t: NaiveDateTime) -> String {
    let t = t.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(t);
    t.format("%Y%m%dT%H%M%SZ").to_string()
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
fn fold(line: &str) -> Result<String, Fallback> {
    if line.len() <= 75 {
        return Ok(line.to_string());
    }
    let mut graphemes: Vec<&str> = Vec::new();
    let mut start = 0;
    for (i, c) in line.char_indices().skip(1) {
        if is_mark(c)? {
            continue;
        }
        graphemes.push(&line[start..i]);
        start = i;
    }
    graphemes.push(&line[start..]);
    let mut out = String::with_capacity(line.len() + line.len() / 70 * 3);
    let mut bytes = 0;
    for g in graphemes {
        if bytes + g.len() > 75 {
            out.push_str("\r\n ");
            bytes = 1;
        }
        out.push_str(g);
        bytes += g.len();
    }
    Ok(out)
}

/// Unicode `\p{M}` for the combining-mark blocks; scripts whose marks this
/// doesn't list are refused.
fn is_mark(c: char) -> Result<bool, Fallback> {
    let u = c as u32;
    if matches!(u, 0x300..=0x36F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
    {
        return Ok(true);
    }
    if (0x483..0x2000).contains(&u) || (0x3099..=0x309A).contains(&u) || (0xA66F..0xABFF).contains(&u) {
        return Err(Fallback("calendar feed folding a line with combining marks"));
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_like_icalendar_ruby() {
        let line = "URL;VALUE=URI:https://localhost/calendar?include_contexts=course_16625&month=11&year=2026#calendar_event_534";
        assert_eq!(
            fold(line).unwrap(),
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
    let local_now = tz.utc_to_local(now);
    let link = format!("{}/calendar?include_contexts={ctx}", call.origin);
    let stamp = |t: NaiveDateTime| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let local = |t: NaiveDateTime| tz.utc_to_local(t);

    let mut names: HashMap<ContextRef, String> = HashMap::new();
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
    );
    out.push_str(&format!("  <id>{}</id>\n", xml_text(&link)?));
    out.push_str(&format!("  <link href=\"{}\" rel=\"self\"/>\n", xml_attr(&link)?));
    out.push_str(&format!("  <title>{}</title>\n", xml_text(&format!("{name} Calendar Feed"))?));
    out.push_str(&format!("  <updated>{}</updated>\n", stamp(now)));

    for item in items {
        let (author, content, id, href, published, title, updated) = match item {
            Item::Event { row, .. } => {
                let ctx = event_context(row)?;
                let (prefix, ctx_name) = match ctx {
                    ContextRef::Course(id) => (format!("courses/{id}"), fdb::course_names(pool, &[id]).await?.pop().and_then(|c| c.1)),
                    ContextRef::User(id) => (format!("users/{id}"), cdb::users_by_ids(pool, &[id]).await?.pop().and_then(|u| u.name)),
                    ContextRef::Group(id) => (format!("groups/{id}"), cdb::groups_by_ids(pool, &[id]).await?.pop().and_then(|g| g.name)),
                    ContextRef::CourseSection(id) => (format!("coursesections/{id}"), cdb::sections_by_ids(pool, &[id]).await?.pop().map(|s| s.name)),
                    // `AppointmentGroup#name` doesn't exist: Rails answers 500
                    _ => return Err(Fallback("calendar Atom feed appointment group event")),
                };
                let ctx_name = match names.get(&ctx) {
                    Some(n) => n.clone(),
                    None => {
                        let n = ctx_name.ok_or(Fallback("calendar feed context without a name"))?;
                        names.insert(ctx, n.clone());
                        n
                    }
                };
                let start = row.start_at.map(local);
                let fmt = |t: Option<NaiveDateTime>, f: &str| t.map(|t| t.format(f).to_string());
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
                    fmt(row.end_at.map(local), "%Y-%m-%d-%H-%M").unwrap_or_default()
                );
                let title = format!("Calendar Event: {}", row.title.as_deref().unwrap_or(""));
                (ctx_name, content, id, href, row.created_at, title, row.updated_at)
            }
            Item::Assignment { is_sub: true, .. } => {
                return Err(Fallback("calendar Atom feed sub_assignment"));
            }
            Item::Assignment { a, .. } => {
                let r = &a.row;
                let locked = match a.locked {
                    Some(l) => l,
                    None => {
                        let types = r.submission_types.as_deref().unwrap_or("");
                        if r.could_be_locked
                            || r.unlock_at.is_some_and(|t| t > now)
                            || r.lock_at.is_some_and(|t| t < now)
                            || ["online_quiz", "discussion_topic", "wiki_page", "external_tool"]
                                .iter()
                                .any(|t| types.split(',').any(|x| x == *t))
                        {
                            return Err(Fallback("calendar Atom feed lock without a student"));
                        }
                        false
                    }
                };
                let course = fdb::course_names(pool, &[r.context_id]).await?.pop().and_then(|c| c.1);
                let author = course.ok_or(Fallback("calendar feed context without a name"))?;
                let due = r.due_at.map(local);
                let mut content = format!(
                    "Due: {}",
                    due.map(|d| datetime_string_event(d, local_now).replacen(" at ", " by ", 1)).unwrap_or_default()
                );
                if !locked {
                    let d = r.description.as_deref().unwrap_or("");
                    content.push_str(&format!("<br/>{d}<br/><br/>\n        <div>\n          {d}\n        </div>\n      "));
                }
                let created = r.created_at.ok_or(Fallback("assignment without created_at"))?;
                let updated = r.updated_at.ok_or(Fallback("assignment without updated_at"))?;
                let id = format!(
                    "tag:{host},{}:/assignments/assignment_{}_{}",
                    local(created).format("%Y-%m-%d"),
                    r.id,
                    due.map_or_else(|| "none".into(), |d| d.format("%Y-%m-%d-%H-%M").to_string())
                );
                let href = format!("http://{host}/courses/{}/assignments/{}", r.context_id, r.id);
                let title = format!("Assignment: {}", r.title.as_deref().unwrap_or(""));
                (author, content, id, href, created, title, updated)
            }
        };
        out.push_str("  <entry>\n    <author>\n");
        out.push_str(&format!("      <name>{}</name>\n    </author>\n", xml_text(&author)?));
        out.push_str(&format!("    <content type=\"html\">{}</content>\n", xml_text(&content)?));
        out.push_str(&format!("    <id>{}</id>\n", xml_text(&id)?));
        out.push_str(&format!("    <link href=\"{}\"/>\n", xml_attr(&href)?));
        out.push_str(&format!("    <published>{}</published>\n", stamp(published)));
        out.push_str(&format!("    <title>{}</title>\n", xml_text(&title)?));
        out.push_str(&format!("    <updated>{}</updated>\n", stamp(updated)));
        out.push_str(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", stamp(updated)));
    }
    out.push_str(&format!("  <dc:date>{}</dc:date>\n</feed>\n", stamp(now)));
    Ok(out)
}

/// libxml's text escaping; control characters it writes as references are refused.
fn xml_text(s: &str) -> Result<String, Fallback> {
    if s.chars().any(|c| (c as u32) < 0x20 && c != '\n' && c != '\t') {
        return Err(Fallback("calendar Atom feed control character"));
    }
    Ok(s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
}

fn xml_attr(s: &str) -> Result<String, Fallback> {
    Ok(xml_text(s)?.replace('"', "&quot;"))
}
