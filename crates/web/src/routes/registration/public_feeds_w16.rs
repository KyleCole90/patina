//! Batch 3 Wave 16 route-coverage ports for Atom `public_feed` (10 route-coverage.tsv rows):
//! - `GET /feeds/courses/{feed_code}` (`courses#public_feed`, bare + `.atom`)
//! - `GET /feeds/enrollments/{feed_code}` (`courses#public_feed`, bare + `.atom`)
//! - `GET /feeds/forums/{feed_code}` (`discussion_topics#public_feed`, bare + `.atom`)
//! - `GET /feeds/topics/{discussion_topic_id}/{feed_code}` (`discussion_entries#public_feed`, bare + `.atom`)
//! - `GET /feeds/users/{feed_code}` (`users#public_feed`, bare + `.atom`)
//!
//! Follows `routes/registration/feeds.rs` (`announcements#public_feed`):
//! UTC-only (non-UTC account/user time zone falls back), Atom XML with
//! `application/atom+xml; charset=utf-8`, unknown/private/unpublished feed codes
//! fall back to Rails `shared/unauthorized_feed`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use canvas_db::public_feeds_rows as fdb;
use chrono::NaiveDateTime;

use crate::AppState;
use crate::routes::calendar::tz::CalTz;
use crate::api::{Call, Fallback};
use crate::page::feed_problem::{self, Problem, Refused};

pub(crate) struct AtomEntry {
    pub title: String,
    pub author: String,
    pub content: String,
    pub id: String,
    pub link: String,
    pub published: NaiveDateTime,
    pub updated: NaiveDateTime,
}

fn xml_text(s: &str) -> Result<String, Fallback> {
    if s.chars().any(|c| (c as u32) < 0x20 && c != '\n' && c != '\t') {
        return Err(Fallback("Atom feed control character"));
    }
    Ok(s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
}

fn xml_attr(s: &str) -> Result<String, Fallback> {
    Ok(xml_text(s)?.replace('"', "&quot;"))
}

pub(crate) fn render_atom_xml(
    title: &str,
    link: &str,
    feed_id: Option<&str>,
    now: NaiveDateTime,
    entries: &[AtomEntry],
    zone: &CalTz,
) -> Result<Response, Fallback> {
    let stamp = |t: NaiveDateTime| crate::page::env_helpers::iso8601_in(zone, t);
    let id_val = feed_id.unwrap_or(link);
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
    );
    out.push_str(&format!("  <id>{}</id>\n", xml_text(id_val)?));
    out.push_str(&format!("  <link href=\"{}\" rel=\"self\"/>\n", xml_attr(link)?));
    out.push_str(&format!("  <title>{}</title>\n", xml_text(title)?));
    out.push_str(&format!("  <updated>{}</updated>\n", stamp(now)));
    for e in entries {
        out.push_str("  <entry>\n    <author>\n");
        out.push_str(&format!("      <name>{}</name>\n    </author>\n", xml_text(&e.author)?));
        out.push_str(&format!("    <content type=\"html\">{}</content>\n", xml_text(&e.content)?));
        out.push_str(&format!("    <id>{}</id>\n", xml_text(&e.id)?));
        out.push_str(&format!("    <link href=\"{}\"/>\n", xml_attr(&e.link)?));
        out.push_str(&format!("    <published>{}</published>\n", stamp(e.published)));
        out.push_str(&format!("    <title>{}</title>\n", xml_text(&e.title)?));
        out.push_str(&format!("    <updated>{}</updated>\n", stamp(e.updated)));
        out.push_str(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", stamp(e.updated)));
    }
    out.push_str(&format!("  <dc:date>{}</dc:date>\n</feed>\n", stamp(now)));
    let mut res = out.into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/atom+xml; charset=utf-8"),
    );
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    res.headers_mut().insert(
        header::PRAGMA,
        HeaderValue::from_static("no-cache"),
    );
    Ok(res)
}

/// English only; `Time.zone` from `set_time_zone`, which ran before the action.
async fn english_zone(call: &Call, lang: Option<&str>) -> Result<CalTz, Fallback> {
    crate::routes::courses::english(call, lang).await?;
    crate::time_parse::request_zone(&call.ctx).await
}

/// Resolve `get_feed_context` for `enrollment_<uuid>` or `group_membership_<uuid>`.
async fn resolve_feed_ctx(
    pool: &canvas_db::PgPool,
    code: &str,
) -> Result<Result<(&'static str, i64, i64, String), Refused>, Fallback> {
    if let Some(uuid) = code.strip_prefix("enrollment_").filter(|u| !u.is_empty()) {
        let Some(e) = fdb::enrollment_by_uuid(pool, uuid).await? else {
            return Ok(Err(Problem::MismatchedCode.into()));
        };
        if e.course_workflow_state != "available" {
            return Ok(Err(Problem::UnpublishedCourse.into()));
        }
        let name = e.course_name.ok_or(Fallback("public_feed course name"))?;
        return Ok(Ok(("Course", e.course_id, e.user_id, name)));
    }
    if let Some(uuid) = code.strip_prefix("group_membership_").filter(|u| !u.is_empty()) {
        let Some(gm) = fdb::group_membership_by_uuid(pool, uuid).await? else {
            return Ok(Err(Problem::MismatchedCode.into()));
        };
        if gm.group_workflow_state != "available" {
            return Ok(Err(Problem::UnpublishedGroup.into()));
        }
        let name = gm.group_name.ok_or(Fallback("public_feed group name"))?;
        return Ok(Ok(("Group", gm.group_id, gm.user_id, name)));
    }
    let prefix = code.split('_').next().unwrap_or("");
    if !matches!(prefix, "course" | "group" | "account" | "user") {
        return Ok(Err(Problem::InvalidCode.into()));
    }
    Err(Fallback("public_feed non-enrollment/membership feed_code"))
}

/// Policy check for `forums_feed`, `topic_entries_feed`, `courses_feed`:
/// returns `(can_read_context, can_read_forum, is_admin)`.
async fn feed_ctx_perms(
    call: &Call,
    ctx_type: &str,
    ctx_id: i64,
    user_id: i64,
) -> Result<(bool, bool, bool), Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};
    let pool = call.ctx.app.db.default_pool();
    let me = UserId(user_id);
    let mut scope = GroupScope { users: vec![me], ..Default::default() };
    if ctx_type == "Course" {
        scope.courses.push(CourseId(ctx_id));
    } else {
        scope.groups.push(ctx_id);
    }
    let facts = load_groups(pool, &scope)
        .await
        .map_err(crate::api::raised::db_err)?;
    let env = crate::routes::graphql::flag_env(call).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&call.ctx.app.flags);
    let now = call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            if ctx_type == "Course" {
                let Some(c) = facts.courses.get(&CourseId(ctx_id)) else {
                    return (false, false, false);
                };
                let admin = ["manage", "read_as_admin"].iter().any(|r| p.grants(c, Some(me), r));
                (p.grants(c, Some(me), "read"), p.grants(c, Some(me), "read_forum"), admin)
            } else {
                let Some(g) = facts.group_facts.groups.get(&ctx_id) else {
                    return (false, false, false);
                };
                let admin = ["manage", "read_as_admin"].iter().any(|r| p.grants(g, Some(me), r));
                (p.grants(g, Some(me), "read"), p.grants(g, Some(me), "read_forum"), admin)
            }
        })
        .await
        .map_err(crate::api::raised::db_err)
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
    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("forums feed non-atom format"));
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    let (ctx_type, ctx_id, user_id, ctx_name) = match resolve_feed_ctx(pool, code).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let (can_read, can_read_forum, is_admin) = feed_ctx_perms(&call, ctx_type, ctx_id, user_id).await?;
    let now = call.ctx.clock.now_naive();
    let prefix = if ctx_type == "Course" {
        format!("courses/{ctx_id}")
    } else {
        format!("groups/{ctx_id}")
    };
    let link = format!("{}/{prefix}/discussion_topics", call.origin);
    if !can_read || !can_read_forum {
        return render_atom_xml(&format!("{ctx_name} Discussion Feed"), &link, None, now, &[], &zone).map(Ok);
    }
    let topics = fdb::context_feed_topics(pool, ctx_type, ctx_id, !is_admin).await?;
    if topics.iter().any(|t| t.is_section_specific == Some(true) || t.assignment_id.is_some()) {
        return Err(Fallback("forums feed section/assignment topic"));
    }
    let entries_rows = fdb::context_feed_entries(pool, ctx_type, ctx_id, None).await?;
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let mut items: Vec<AtomEntry> = Vec::new();
    for t in &topics {
        if t.lock_at.is_some_and(|d| now > d) || t.unlock_at.is_some_and(|d| d > now) {
            continue;
        }
        let author = if t.author_exists {
            t.author_name.clone().ok_or(Fallback("forums feed author name"))?
        } else {
            "No Author".to_string()
        };
        let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
        items.push(AtomEntry {
            title: format!("{kind_label}: {}", t.title.as_deref().unwrap_or("")),
            author,
            content: t.message.clone().unwrap_or_default(),
            id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
            link: format!("http://{host}/{prefix}/discussion_topics/{}", t.id),
            published: t.created_at,
            updated: t.updated_at,
        });
    }
    for e in &entries_rows {
        let author = if e.author_exists {
            e.author_name.clone().ok_or(Fallback("forums feed entry author"))?
        } else {
            "No Author".to_string()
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
            content: e.message.clone().unwrap_or_default(),
            id: format!("tag:{host},{}:/discussion_entries/discussion_entry_{}", zone.utc_to_local(e.created_at).format("%Y-%m-%d"), e.id),
            link: format!("http://{host}/{prefix}/discussion_topics/{}", e.discussion_topic_id),
            published: e.created_at,
            updated: e.updated_at,
        });
    }
    items.sort_by_key(|it| it.updated);
    let _ = user_id;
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
    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("topic_entries feed non-atom format"));
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    let (ctx_type, ctx_id, user_id, _ctx_name) = match resolve_feed_ctx(pool, code).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    // `@context.discussion_topics.active.find(params[:discussion_topic_id])` runs before `authorized_action`;
    // `get_feed_context` sets `@current_user = @enrollment.user` so the 404 page renders as that user.
    let not_found_err = || {
        if call.ctx.login.as_ref().map(|l| l.user.id) == Some(user_id) {
            Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(ctx_type, ctx_id, None))
        } else {
            Fallback("topic_entries feed topic not found")
        }
    };
    let Some(topic_id) = crate::api::find::find_id(&topic_raw)? else {
        return Err(not_found_err());
    };
    let topics = fdb::context_feed_topics(pool, ctx_type, ctx_id, true).await?;
    let Some(t) = topics.into_iter().find(|t| t.id == topic_id) else {
        return Err(not_found_err());
    };
    let (can_read, can_read_forum, is_admin) = feed_ctx_perms(&call, ctx_type, ctx_id, user_id).await?;
    if !can_read || !can_read_forum {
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
    if t.require_initial_post == Some(true) || t.is_section_specific == Some(true) || t.assignment_id.is_some() {
        return Err(Fallback("topic_entries feed gated topic"));
    }
    let now = call.ctx.clock.now_naive();
    let locked = !is_admin && (t.lock_at.is_some_and(|d| now > d) || t.unlock_at.is_some_and(|d| d > now));
    let entries_rows = if locked {
        vec![]
    } else {
        fdb::context_feed_entries(pool, ctx_type, ctx_id, Some(topic_id)).await?
    };
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let prefix = if ctx_type == "Course" {
        format!("courses/{ctx_id}")
    } else {
        format!("groups/{ctx_id}")
    };
    let t_author = if t.author_exists {
        t.author_name.clone().ok_or(Fallback("topic_entries feed author"))?
    } else {
        "No Author".to_string()
    };
    let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
    let mut items = vec![AtomEntry {
        title: format!("{kind_label}: {}", t.title.as_deref().unwrap_or("")),
        author: t_author,
        content: t.message.clone().unwrap_or_default(),
        id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
        link: format!("http://{host}/{prefix}/discussion_topics/{}", t.id),
        published: t.created_at,
        updated: t.updated_at,
    }];
    let mut reply_items: Vec<AtomEntry> = Vec::with_capacity(entries_rows.len());
    for e in &entries_rows {
        let author = if e.author_exists {
            e.author_name.clone().ok_or(Fallback("topic_entries entry author"))?
        } else {
            "No Author".to_string()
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
            content: e.message.clone().unwrap_or_default(),
            id: format!("tag:{host},{}:/discussion_entries/discussion_entry_{}", zone.utc_to_local(e.created_at).format("%Y-%m-%d"), e.id),
            link: format!("http://{host}/{prefix}/discussion_topics/{}", e.discussion_topic_id),
            published: e.created_at,
            updated: e.updated_at,
        });
    }
    reply_items.sort_by_key(|it| it.updated);
    items.extend(reply_items);
    let _ = user_id;
    let link = format!("{}/{prefix}/discussion_topics/{}", call.origin, t.id);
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
    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("courses feed non-atom format"));
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    let (ctx_type, course_id, user_id, course_name) = match resolve_feed_ctx(pool, code).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    // `get_feed_context(only: [:course])` refuses with the group as
    // `@context`, so the page carries the group's navigation
    if ctx_type != "Course" {
        return Err(Fallback("courses feed non-course context"));
    }
    let (_can_read, _, is_admin) = feed_ctx_perms(&call, "Course", course_id, user_id).await?;
    let now = call.ctx.clock.now_naive();
    let link = format!("{}/courses/{course_id}", call.origin);
    let topics = fdb::context_feed_topics(pool, "Course", course_id, true).await?;
    if topics.iter().any(|t| t.is_section_specific == Some(true) || t.assignment_id.is_some()) {
        return Err(Fallback("courses feed section/assignment topic"));
    }
    // Check if course has published assignments, active calendar events, or published wiki pages
    // (if any exist, fall back for full datetime_string/direct_link formatting; otherwise render topics).
    if fdb::course_has_non_topic_feed_items(pool, course_id, None).await? {
        return Err(Fallback("courses feed non-topic items"));
    }
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let mut items = Vec::new();
    for t in &topics {
        if !is_admin && (t.lock_at.is_some_and(|d| now > d) || t.unlock_at.is_some_and(|d| d > now)) {
            continue;
        }
        let author = if t.author_exists {
            t.author_name.clone().ok_or(Fallback("courses feed author"))?
        } else {
            "No Author".to_string()
        };
        let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
        items.push(AtomEntry {
            title: format!("{kind_label}: {}", t.title.as_deref().unwrap_or("")),
            author,
            content: t.message.clone().unwrap_or_default(),
            id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
            link: format!("http://{host}/courses/{course_id}/discussion_topics/{}", t.id),
            published: t.created_at,
            updated: t.updated_at,
        });
    }
    items.sort_by_key(|it| it.updated);
    let _ = user_id;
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
    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("users feed non-atom format"));
    };
    let Some(uuid) = code.strip_prefix("user_").filter(|u| !u.is_empty()) else {
        let prefix = code.split('_').next().unwrap_or("");
        if !matches!(prefix, "enrollment" | "group" | "course" | "account") {
            return Ok(Err(Refused { problem: Problem::InvalidCode, anonymous: true }));
        }
        return Err(Fallback("users feed non-user code"));
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    // `find_user_from_uuid`: nobody leaves `@current_user` nil
    if canvas_db::calendar_feed_rows::user_id_for_feed_uuid(pool, uuid).await?.is_none() {
        return Ok(Err(Refused { problem: Problem::InvalidCode, anonymous: true }));
    }
    let Some(user) = fdb::user_by_feed_uuid(pool, uuid).await? else {
        return Err(Fallback("users feed merged user"));
    };
    let user_name = user.name.ok_or(Fallback("users feed missing name"))?;
    let courses = fdb::user_feed_courses(pool, user.id).await?;
    let now = call.ctx.clock.now_naive();
    let cutoff = now - chrono::Duration::days(7);
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let mut items = Vec::new();
    for (course_id, course_name) in &courses {
        if fdb::course_has_non_topic_feed_items(pool, *course_id, Some(cutoff)).await? {
            return Err(Fallback("users feed non-topic items"));
        }
        let mut topics = fdb::context_feed_topics(pool, "Course", *course_id, true).await?;
        // The `discussion_topics` association order; RSS::Maker keeps insertion order.
        // Postgres sorts NULL positions first under DESC.
        topics.sort_by(|a, b| {
            let pos = |p: Option<i32>| p.map_or(i64::MAX, i64::from);
            pos(b.position).cmp(&pos(a.position)).then(b.created_at.cmp(&a.created_at))
        });
        for t in topics.into_iter().filter(|t| t.updated_at > cutoff) {
            if t.is_section_specific == Some(true) || t.assignment_id.is_some() {
                return Err(Fallback("users feed section/assignment topic"));
            }
            if t.lock_at.is_some_and(|d| now > d) || t.unlock_at.is_some_and(|d| d > now) {
                continue;
            }
            let author = if t.author_exists {
                t.author_name.clone().ok_or(Fallback("users feed author"))?
            } else {
                "No Author".to_string()
            };
            let kind_label = if t.is_announcement { "Announcement" } else { "Discussion" };
            items.push(AtomEntry {
                title: format!("{kind_label} and {course_name}: {}", t.title.as_deref().unwrap_or("")),
                author,
                content: t.message.clone().unwrap_or_default(),
                id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(t.created_at).format("%Y-%m-%d"), t.id),
                link: format!("http://{host}/courses/{course_id}/discussion_topics/{}", t.id),
                published: t.created_at,
                updated: t.updated_at,
            });
        }
    }
    let link = format!("{}/", call.origin);
    let id = format!("{}/about/{}", call.origin, user.id);
    render_atom_xml(&format!("{user_name} Feed"), &link, Some(&id), now, &items, &zone).map(Ok)
}

