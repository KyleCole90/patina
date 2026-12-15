//! Batch 3 Wave 16 route-coverage ports for Atom `public_feed` (10 route-coverage.tsv rows):
//! - `GET /feeds/courses/{feed_code}` (`courses#public_feed`, bare + `.atom`)
//! - `GET /feeds/enrollments/{feed_code}` (`courses#public_feed`, bare + `.atom`)
//! - `GET /feeds/forums/{feed_code}` (`discussion_topics#public_feed`, bare + `.atom`)
//! - `GET /feeds/topics/{discussion_topic_id}/{feed_code}` (`discussion_entries#public_feed`, bare + `.atom`)
//! - `GET /feeds/users/{feed_code}` (`users#public_feed`, bare + `.atom`)
//!
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use canvas_db::public_feeds_rows as fdb;
use chrono::NaiveDateTime;

use crate::AppState;
use crate::routes::calendar::tz::CalTz;
use crate::api::{Call, Fallback};
use crate::page::feed_problem::{self, Problem, Refused};

use super::atom::Entry as AtomEntry;

pub(crate) fn render_atom_xml(
    title: &str,
    link: &str,
    feed_id: Option<&str>,
    now: NaiveDateTime,
    entries: &[AtomEntry],
    zone: &CalTz,
) -> Result<Response, Fallback> {
    let feed = super::atom::Feed { title, link, id: feed_id, now, zone };
    Ok(super::atom::response(super::atom::render_xml(&feed, entries)?))
}

/// English only; `Time.zone` from `set_time_zone`, which ran before the action.
pub(super) async fn english_zone(call: &Call, lang: Option<&str>) -> Result<CalTz, Fallback> {
    crate::routes::courses::english(call, lang).await?;
    crate::time_parse::request_zone(&call.ctx).await
}

/// ApplicationController#get_feed_context runs before respond_to and may replace
/// @current_user. Keep the viewer on the error page even for a refused context.
pub(super) struct FeedContext {
    pub kind: &'static str,
    pub id: i64,
    pub user: Option<i64>,
    pub name: String,
    pub group: Option<fdb::FeedGroup>,
}

impl FeedContext {
    pub fn prefix(&self) -> String {
        format!("{}s/{}", self.kind.to_ascii_lowercase(), self.id)
    }

    pub fn require_format(&self, ext: &str) -> Result<(), Fallback> {
        if ext == "atom" { Ok(()) } else { Err(Fallback::UNKNOWN_FORMAT) }
    }

    pub fn route_error(&self, action: &str, controller: &str) -> Fallback {
        Fallback::raised("NoMethodError", format!(
            "undefined method '{}_{action}_url' for an instance of {controller}Controller",
            self.kind.to_ascii_lowercase()
        ))
    }
}

pub(super) async fn resolve_feed_ctx<'a>(
    call: &Call,
    feed_code: &'a str,
    only: Option<&str>,
    tab: Option<&'static str>,
) -> Result<Result<(FeedContext, &'a str), Refused>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (code, ext) = feed_code.rsplit_once('.').unwrap_or((feed_code, ""));
    let (kind, uuid) = if let Some(uuid) = code.strip_prefix("group_membership_") {
        ("group_membership", uuid)
    } else {
        code.split_once('_').unwrap_or((code, ""))
    };
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let ctx = match kind {
        "enrollment" => {
            let Some(e) = fdb::enrollment_by_uuid(pool, uuid).await? else {
                return Ok(Err(Problem::MismatchedCode.into()));
            };
            if e.course_workflow_state != "available" {
                return Ok(Err(Problem::UnpublishedCourse.into()));
            }
            FeedContext { kind: "Course", id: e.course_id, user: Some(e.user_id), name: e.course_name.unwrap_or_default(), group: None }
        }
        "group_membership" | "group" | "groups" => {
            let (g, user) = if kind == "group_membership" {
                let Some((g, user)) = fdb::group_by_membership_uuid(pool, uuid).await? else {
                    return Ok(Err(Problem::MismatchedCode.into()));
                };
                if g.workflow_state != "available" {
                    return Ok(Err(Problem::UnpublishedGroup.into()));
                }
                (g, Some(user))
            } else {
                let Some(g) = fdb::group_by_uuid(pool, uuid).await? else {
                    return Ok(Err(Problem::InvalidCode.into()));
                };
                (g, viewer)
            };
            FeedContext { kind: "Group", id: g.id, name: g.name.clone().unwrap_or_default(), user, group: Some(g) }
        }
        "course" | "courses" | "account" | "accounts" => {
            let course = kind.starts_with("course");
            let Some((id, name)) = fdb::feed_context_by_uuid(pool, course, uuid).await? else {
                return Ok(Err(Problem::InvalidCode.into()));
            };
            FeedContext { kind: if course { "Course" } else { "Account" }, id, name: name.unwrap_or_default(), user: viewer, group: None }
        }
        "user" | "users" => {
            let Some(id) = canvas_db::calendar_feed_rows::user_id_for_feed_uuid(pool, uuid).await? else {
                return Ok(Err(Refused { problem: Problem::InvalidCode, anonymous: true }));
            };
            let user = canvas_db::users::find(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
            FeedContext { kind: "User", id, name: user.name.unwrap_or_default(), user: Some(id), group: None }
        }
        _ => return Ok(Err(Problem::InvalidCode.into())),
    };
    let mut at = crate::page::error_pages::ErrorAt::new(ctx.kind, ctx.id, tab);
    crate::after_write::note_context(ctx.kind, ctx.id);
    at.feed_user = ctx.user;
    at.no_badge = true;
    crate::after_write::note_error_at(at);
    if only.is_some_and(|k| k != ctx.kind) {
        return Ok(Err(Problem::InvalidParameters.into()));
    }
    Ok(Ok((ctx, ext)))
}

#[derive(Default)]
pub(super) struct TopicAccess {
    pub visible: bool,
    pub scoped: bool,
    pub read: bool,
    pub admin: bool,
    pub locked: bool,
}

/// Load the same topic, assignment and section facts as the discussion API.
pub(super) async fn topic_access(
    call: &Call,
    kind: &str,
    id: i64,
    user: Option<i64>,
    topics: impl Iterator<Item = i64>,
) -> Result<std::collections::HashMap<i64, TopicAccess>, Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::coursework_facts::{self, CourseworkScope};
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};
    let pool = call.ctx.app.db.default_pool();
    let me = user.map(UserId);
    let mut scope = GroupScope { users: me.into_iter().collect(), ..Default::default() };
    if kind == "Course" {
        scope.courses.push(CourseId(id));
    } else {
        scope.groups.push(id);
    }
    let ids: Vec<_> = topics.collect();
    if ids.is_empty() { return Ok(Default::default()); }
    let mut facts = load_groups(pool, &scope).await?;
    coursework_facts::load(pool, &mut facts, &CourseworkScope {
        discussion_topics: ids.clone(), ..Default::default()
    }).await?;
    let env = crate::routes::graphql::flag_env(call).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&call.ctx.app.flags);
    flags.settle(&env, |f| {
        let p = Policy::new(&facts, f, call.ctx.clock.now_naive());
        let read = if kind == "Course" {
            facts.courses.get(&CourseId(id)).is_some_and(|c| p.grants(c, me, "read"))
        } else {
            facts.group_facts.groups.get(&id).is_some_and(|g| p.grants(g, me, "read"))
        };
        ids.iter().filter_map(|id| {
            let dt = facts.coursework.discussion_topics.get(id)?;
            Some((*id, TopicAccess {
                visible: p.topic_visible(dt, me),
                scoped: p.topic_visible_to_user(dt, me),
                read: read && p.grants(dt, me, "read"),
                admin: p.grants(dt, me, "read_as_admin"),
                locked: p.topic_locked_for(dt, me, true),
            }))
        }).collect()
    }).await.map_err(crate::api::raised::db_err)
}

/// `GET /feeds/forums/{feed_code}` (`discussion_topics#public_feed`).
pub async fn forums_feed(
    State(app): State<AppState>,
    Path(feed_code): Path<String>,
    req: Request,
) -> Response {
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string);
    let lang = crate::routes::courses::accept_language(&req);
    feed_problem::serve(app, req, None, move |call| forums_feed_action(call, feed_code, test_host, lang)).await
}

async fn forums_feed_action(
    call: Call,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Result<Response, Refused>, Fallback> {
    let (ctx, ext) = match resolve_feed_ctx(&call, &feed_code, None, None).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    if !matches!(ctx.kind, "Course" | "Group") {
        // polymorphic_url is evaluated before respond_to chooses Atom.
        if let Some(mut at) = crate::after_write::take_error_at() {
            at.before_format = true;
            crate::after_write::note_error_at(at);
        }
        return Err(ctx.route_error("discussion_topics", "DiscussionTopics"));
    }
    ctx.require_format(ext)?;
    let now = call.ctx.clock.now_naive();
    let prefix = ctx.prefix();
    let (ctx_type, ctx_id, ctx_name) = (ctx.kind, ctx.id, &ctx.name);
    let link = format!("{}/{prefix}/discussion_topics", call.origin);
    let topics = fdb::context_feed_topics(pool, ctx_type, ctx_id, false).await?;
    let access = topic_access(&call, ctx_type, ctx_id, ctx.user, topics.iter().map(|t| t.id)).await?;
    let entries_rows = fdb::context_feed_entries(pool, ctx_type, ctx_id, None).await?;
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let mut items: Vec<AtomEntry> = Vec::new();
    for t in &topics {
        if !access.get(&t.id).is_some_and(|a| a.visible) {
            continue;
        }
        let author = if t.author_exists {
            t.author_name.clone()
        } else {
            Some("No Author".to_string())
        };
        let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
        items.push(AtomEntry {
            title: format!("{kind_label}: {}", t.title.as_deref().unwrap_or("")),
            author,
            content: Some(t.message.clone().unwrap_or_default()),
            id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
            link: format!("http://{host}/{prefix}/discussion_topics/{}", t.id),
            published: t.created_at,
            updated: t.updated_at,
            utc: false,
        });
    }
    for e in &entries_rows {
        let author = if e.author_exists {
            e.author_name.clone()
        } else {
            Some("No Author".to_string())
        };
        let base_title = e.topic_title.as_deref().unwrap_or("");
        let title = if e.parent_id.is_some() {
            format!("Re: {base_title}")
        } else {
            base_title.to_string()
        };
        items.push(AtomEntry {
            title,
            author,
            content: e.message.clone(),
            id: format!("tag:{host},{}:/discussion_entries/discussion_entry_{}", zone.utc_to_local(e.created_at).format("%Y-%m-%d"), e.id),
            link: format!("http://{host}/{prefix}/discussion_topics/{}", e.discussion_topic_id),
            published: e.created_at,
            updated: e.updated_at,
            utc: false,
        });
    }
    items.sort_by_key(|it| it.updated);
    render_atom_xml(&format!("{ctx_name} Discussion Feed"), &link, None, now, &items, &zone).map(Ok)
}

/// `GET /feeds/topics/{discussion_topic_id}/{feed_code}` (`discussion_entries#public_feed`).
pub async fn topic_entries_feed(
    State(app): State<AppState>,
    Path((topic_raw, feed_code)): Path<(String, String)>,
    req: Request,
) -> Response {
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string);
    let lang = crate::routes::courses::accept_language(&req);
    feed_problem::serve(app, req, None, move |call| {
        topic_entries_feed_action(call, topic_raw, feed_code, test_host, lang)
    })
    .await
}

async fn topic_entries_feed_action(
    call: Call,
    topic_raw: String,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Result<Response, Refused>, Fallback> {
    let (ctx, ext) = match resolve_feed_ctx(&call, &feed_code, None, None).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    let (ctx_type, ctx_id) = (ctx.kind, ctx.id);
    let Some(topic_id) = crate::api::find::find_id(&topic_raw)? else {
        return Err(Fallback::NOT_FOUND);
    };
    let topics = fdb::context_feed_topics(pool, ctx_type, ctx_id, true).await?;
    let Some(t) = topics.into_iter().find(|t| t.id == topic_id) else {
        return Err(Fallback::NOT_FOUND);
    };
    if ext == "rss" && t.podcast_enabled != Some(true) {
        return Ok(Err(Problem::PodcastsDisabled.into()));
    }
    let access = topic_access(&call, ctx_type, ctx_id, ctx.user, [t.id].into_iter()).await?
        .remove(&t.id).unwrap_or_default();
    if !access.read {
        // `render_unauthorized_action` on `.atom` format renders 401 text/plain "Unauthorized"
        let mut res = (
            axum::http::StatusCode::UNAUTHORIZED,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "Unauthorized",
        )
            .into_response();
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        return Ok(Ok(res));
    }
    if ext != "rss" { ctx.require_format(ext)?; }
    let now = call.ctx.clock.now_naive();
    let mut entries_rows = fdb::context_feed_entries(pool, ctx_type, ctx_id, Some(topic_id)).await?;
    if access.locked || ctx.user.is_none() || (t.require_initial_post == Some(true) && !access.admin
        && !entries_rows.iter().any(|e| e.user_id == ctx.user)) {
        entries_rows.clear();
    }
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let prefix = if ctx_type == "Course" {
        format!("courses/{ctx_id}")
    } else {
        format!("groups/{ctx_id}")
    };
    let t_author = if t.author_exists {
        t.author_name.clone()
    } else {
        Some("No Author".to_string())
    };
    let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
    let mut items = vec![AtomEntry {
        title: format!("{kind_label}: {}", t.title.as_deref().unwrap_or("")),
        author: t_author,
        content: Some(t.message.clone().unwrap_or_default()),
        id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
        link: format!("http://{host}/{prefix}/discussion_topics/{}", t.id),
        published: t.created_at,
        updated: t.updated_at,
        utc: false,
    }];
    if ext == "rss" && ctx_type == "Course" && t.podcast_has_student_posts != Some(true) {
        entries_rows.retain(|e| e.course_admin);
    }
    let mut reply_items: Vec<AtomEntry> = Vec::with_capacity(entries_rows.len());
    for e in &entries_rows {
        let author = if e.author_exists {
            e.author_name.clone()
        } else {
            Some("No Author".to_string())
        };
        let base_title = e.topic_title.as_deref().unwrap_or("");
        let title = if e.parent_id.is_some() {
            format!("Re: {base_title}")
        } else {
            base_title.to_string()
        };
        reply_items.push(AtomEntry {
            title,
            author,
            content: e.message.clone(),
            id: format!("tag:{host},{}:/discussion_entries/discussion_entry_{}", zone.utc_to_local(e.created_at).format("%Y-%m-%d"), e.id),
            link: format!("http://{host}/{prefix}/discussion_topics/{}", e.discussion_topic_id),
            published: e.created_at,
            updated: e.updated_at,
            utc: false,
        });
    }
    reply_items.sort_by_key(|it| it.updated);
    items.extend(reply_items);
    let link = format!("{}/{prefix}/discussion_topics/{}", call.origin, t.id);
    if ext == "rss" {
        return super::podcast::render(&call, &ctx, &zone, &host, &link, Some(t.title.as_deref().unwrap_or("")), &items).await.map(Ok);
    }
    render_atom_xml(&format!("{} Posts Feed", t.title.as_deref().unwrap_or("")), &link, None, now, &items, &zone).map(Ok)
}

/// `GET /feeds/courses/{feed_code}` & `/feeds/enrollments/{feed_code}` (`courses#public_feed`).
pub async fn courses_feed(
    State(app): State<AppState>,
    Path(feed_code): Path<String>,
    req: Request,
) -> Response {
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string);
    let lang = crate::routes::courses::accept_language(&req);
    feed_problem::serve(app, req, None, move |call| courses_feed_action(call, feed_code, test_host, lang)).await
}

async fn courses_feed_action(
    call: Call,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Result<Response, Refused>, Fallback> {
    let (ctx, ext) = match resolve_feed_ctx(&call, &feed_code, Some("Course"), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    ctx.require_format(ext)?;
    let (course_id, course_name) = (ctx.id, &ctx.name);
    let now = call.ctx.clock.now_naive();
    let link = format!("{}/courses/{course_id}", call.origin);
    let topics = fdb::context_feed_topics(pool, "Course", course_id, true).await?;
    let access = topic_access(&call, "Course", course_id, ctx.user, topics.iter().map(|t| t.id)).await?;
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let (mut items, wiki, filtered) = course_items(&call, course_id, course_name, ctx.user, None, &host, &zone).await?;
    for t in &topics {
        if !access.get(&t.id).is_some_and(|a| (!filtered || a.scoped) && !a.locked) {
            continue;
        }
        let author = if t.author_exists {
            t.author_name.clone()
        } else {
            Some("No Author".to_string())
        };
        let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
        items.push(AtomEntry {
            title: format!("{kind_label}: {}", t.title.as_deref().unwrap_or("")),
            author,
            content: Some(t.message.clone().unwrap_or_default()),
            id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
            link: format!("http://{host}/courses/{course_id}/discussion_topics/{}", t.id),
            published: t.created_at,
            updated: t.updated_at,
            utc: false,
        });
    }
    items.extend(wiki);
    items.sort_by_key(|it| it.updated);
    render_atom_xml(&format!("{course_name} Feed"), &link, None, now, &items, &zone).map(Ok)
}

/// `GET /feeds/users/{feed_code}` (`users#public_feed`).
pub async fn users_feed(
    State(app): State<AppState>,
    Path(feed_code): Path<String>,
    req: Request,
) -> Response {
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string);
    let lang = crate::routes::courses::accept_language(&req);
    feed_problem::serve(app, req, None, move |call| users_feed_action(call, feed_code, test_host, lang)).await
}

async fn users_feed_action(
    call: Call,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Result<Response, Refused>, Fallback> {
    let (user, ext) = match resolve_feed_ctx(&call, &feed_code, Some("User"), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    user.require_format(ext)?;
    let user_name = &user.name;
    let courses = fdb::user_feed_courses(pool, user.id).await?;
    let now = call.ctx.clock.now_naive();
    let cutoff = now - chrono::Duration::days(7);
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let mut items = Vec::new();
    for (course_id, course_name) in &courses {
        let (first, wiki, filtered) = course_items(&call, *course_id, course_name, user.user, Some(user_name), &host, &zone).await?;
        items.extend(first);
        let mut topics = fdb::context_feed_topics(pool, "Course", *course_id, true).await?;
        let access = topic_access(&call, "Course", *course_id, user.user, topics.iter().map(|t| t.id)).await?;
        if filtered {
            let ids: Vec<_> = topics.iter().filter(|t| t.updated_at > cutoff && access.get(&t.id).is_some_and(|a| a.scoped))
                .map(|t| t.id).collect();
            let order: std::collections::HashMap<_, _> = fdb::student_topic_order(pool, &ids).await?
                .into_iter().enumerate().map(|(i, id)| (id, i)).collect();
            topics.sort_by_key(|t| order.get(&t.id).copied());
        } else {
            // Course#discussion_topics orders NULL positions first under DESC.
            topics.sort_by(|a, b| {
                let pos = |p: Option<i32>| p.map_or(i64::MAX, i64::from);
                pos(b.position).cmp(&pos(a.position)).then(b.created_at.cmp(&a.created_at))
            });
        }
        for t in topics.into_iter().filter(|t| t.updated_at > cutoff) {
            if !access.get(&t.id).is_some_and(|a| (!filtered || a.scoped) && !a.locked) {
                continue;
            }
            let author = if t.author_exists {
                t.author_name.clone()
            } else {
                Some("No Author".to_string())
            };
            let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
            items.push(AtomEntry {
                title: format!("{kind_label} and {course_name}: {}", t.title.as_deref().unwrap_or("")),
                author,
                content: Some(t.message.clone().unwrap_or_default()),
                id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
                link: format!("http://{host}/courses/{course_id}/discussion_topics/{}", t.id),
                published: t.created_at,
                updated: t.updated_at,
                utc: false,
            });
        }
        items.extend(wiki);
    }
    let link = format!("{}/", call.origin);
    let id = format!("{}/about/{}", call.origin, user.id);
    render_atom_xml(&format!("{user_name} Feed"), &link, Some(&id), now, &items, &zone).map(Ok)
}

/// The two public feeds append assignments, events, topics and pages in that
/// order. The course action sorts them by update time afterwards.
async fn course_items(
    call: &Call,
    course_id: i64,
    name: &str,
    user: Option<i64>,
    user_name: Option<&str>,
    host: &str,
    zone: &CalTz,
) -> Result<(Vec<AtomEntry>, Vec<AtomEntry>, bool), Fallback> {
    use canvas_db::pages_store as pages;
    use canvas_policy::coursework_facts::{self, CourseworkScope};
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let recent = |updated| user_name.is_none() || updated > now - chrono::Duration::days(7);
    let prefix = format!("courses/{course_id}");
    let me = user.map(UserId);
    let course = CourseId(course_id);
    let mut facts = load_groups(pool, &GroupScope {
        courses: vec![course], users: me.into_iter().collect(), ..Default::default()
    }).await?;
    let assignments = fdb::feed_assignments(pool, course_id).await?;
    coursework_facts::load(pool, &mut facts, &CourseworkScope {
        assignments: assignments.iter().map(|a| a.id).collect(), ..Default::default()
    }).await?;
    let env = crate::routes::graphql::flag_env(call).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&call.ctx.app.flags);
    let (filtered, visible) = flags.settle(&env, |f| {
        let p = canvas_policy::Policy::new(&facts, f, now);
        let filtered = facts.courses.get(&course).is_none_or(|c| p.filter_differentiated(me, c));
        let visible: std::collections::HashSet<_> = facts.coursework.assignments.values()
            .filter(|a| p.assignment_visible_to_user(a, me)).map(|a| a.id).collect();
        (filtered, visible)
    }).await.map_err(crate::api::raised::db_err)?;
    let mut items = Vec::new();
    let local = |t| zone.utc_to_local(t);
    for a in assignments {
        if !recent(a.updated_at) || (filtered && !visible.contains(&a.id)) { continue; }
        let suffix = if user_name.is_some() { format!(", {name}") } else { String::new() };
        let due = a.due_at.map(|t| canvas_serializers::locked_for::datetime_string_event(local(t), local(now))
            .replace(" at ", " by ")).unwrap_or_default();
        let stamp = a.due_at.map(|t| local(t).format("%Y-%m-%d-%H-%M").to_string()).unwrap_or_else(|| "none".into());
        let desc = a.description.unwrap_or_default();
        items.push(AtomEntry {
            title: format!("Assignment{suffix}: {}", a.title.unwrap_or_default()),
            author: Some(name.into()),
            content: Some(format!("Due: {due}<br/>{desc}<br/><br/>\n        <div>\n          {desc}\n        </div>\n      ")),
            id: format!("tag:{host},{}:/assignments/assignment_{}_{stamp}", local(a.created_at).format("%Y-%m-%d"), a.id),
            link: format!("http://{host}/{prefix}/assignments/{}", a.id),
            published: a.created_at, updated: a.updated_at, utc: true,
        });
    }
    for ev in fdb::feed_calendar_events(pool, "Course", course_id).await? {
        if recent(ev.updated_at) {
            items.push(super::feeds::event_entry(ev, &prefix, name, host, zone, now, user_name.is_some()));
        }
    }
    let mut wiki = Vec::new();
    if let Some(wid) = pages::find_course(pool, course_id).await?.and_then(|c| c.wiki_id) {
        let mut visible_pages = None;
        for wp in fdb::feed_wiki_pages(pool, wid).await? {
            if !recent(wp.updated_at) { continue; }
            if filtered && !pages::wiki_page_visible_to_everyone(pool, wp.id, wp.only_visible_to_overrides, wp.assignment_id).await? {
                let Some(uid) = user else { continue };
                if visible_pages.is_none() {
                    let mut users = pages::observed_student_ids(pool, course_id, uid).await?;
                    users.push(uid);
                    visible_pages = Some(pages::visible_wiki_page_ids_for_students(pool, course_id, &users).await?);
                }
                if !visible_pages.as_ref().is_some_and(|ids| ids.contains(&wp.id)) { continue; }
            }
            wiki.push(super::feeds::wiki_entry(wp, &prefix, user_name.unwrap_or(name), host, zone));
        }
    }
    Ok((items, wiki, filtered))
}
