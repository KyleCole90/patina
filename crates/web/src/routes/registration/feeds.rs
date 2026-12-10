//! `announcements#public_feed`: the Atom feed behind an enrollment's code.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::routes::calendar::tz::CalTz;
use crate::api::{Call, Fallback};
use crate::page::feed_problem::{self, Problem, Refused};

/// `announcements#public_feed` for an `enrollment_<uuid>.atom` code: the
/// course's latest 15 published announcements the enrolled user may see.
pub(super) async fn announcements_feed(State(app): State<AppState>, Path(feed_code): Path<String>, req: Request) -> Response {
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string);
    let lang = crate::routes::courses::accept_language(&req);
    feed_problem::serve(app, req, Some("announcements"), move |call| announcements_feed_action(call, feed_code, test_host, lang)).await
}

async fn announcements_feed_action(
    call: Call,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Result<Response, Refused>, Fallback> {
    use canvas_db::public_feeds_rows as fdb;
    use canvas_policy::Policy;
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};

    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("announcements feed format"));
    };
    let Some(uuid) = code.strip_prefix("enrollment_").filter(|u| !u.is_empty()) else {
        let prefix = code.split('_').next().unwrap_or("");
        if !matches!(prefix, "group" | "course" | "account" | "user") {
            return Ok(Err(Problem::InvalidCode.into()));
        }
        return Err(Fallback("announcements feed context type"));
    };
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    // `set_time_zone` ran before the action: the session's user, else the root's
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    // `get_feed_context`: a missing enrollment or unpublished course renders
    // `shared/unauthorized_feed` with its own message
    let Some(e) = fdb::enrollment_by_uuid(pool, uuid).await? else {
        return Ok(Err(Problem::MismatchedCode.into()));
    };
    if e.course_workflow_state != "available" {
        return Ok(Err(Problem::UnpublishedCourse.into()));
    }
    let items = fdb::latest_announcements(pool, e.course_id).await?;
    if items.iter().any(|a| a.is_section_specific == Some(true)) {
        return Err(Fallback("announcements feed section specific"));
    }
    // `visible_for?(@enrollment.user)`
    let me = UserId(e.user_id);
    let facts = load_groups(pool, &GroupScope { users: vec![me], courses: vec![CourseId(e.course_id)], ..Default::default() })
        .await
        .map_err(crate::api::raised::db_err)?;
    let env = crate::routes::graphql::flag_env(&call).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&call.ctx.app.flags);
    let now = call.ctx.clock.now_naive();
    let (read, admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(e.course_id)) else {
                return (false, false);
            };
            let admin = ["manage", "read_as_admin"].iter().any(|r| p.grants(c, Some(me), r));
            (p.grants(c, Some(me), "read_announcements"), admin)
        })
        .await
        .map_err(crate::api::raised::db_err)?;

    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let stamp = |t: chrono::NaiveDateTime| crate::page::env_helpers::iso8601_in(&zone, t);
    let link = format!("{}/courses/{}/announcements", call.origin, e.course_id);
    let course_name = e.course_name.clone().ok_or(Fallback("announcements feed course without a name"))?;
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
    );
    out.push_str(&format!("  <id>{}</id>\n", xml_text(&link)?));
    out.push_str(&format!("  <link href=\"{}\" rel=\"self\"/>\n", xml_attr(&link)?));
    out.push_str(&format!("  <title>{}</title>\n", xml_text(&format!("{course_name} Announcements Feed"))?));
    out.push_str(&format!("  <updated>{}</updated>\n", stamp(now)));
    for a in &items {
        let visible = a.user_id == Some(e.user_id)
            || (read
                && (admin || (!a.lock_at.is_some_and(|t| now > t) && !a.unlock_at.is_some_and(|t| t > now))));
        if !visible {
            continue;
        }
        let author = if a.author_exists {
            a.author_name.clone().ok_or(Fallback("announcements feed author without a name"))?
        } else {
            "No Author".to_string()
        };
        let id = format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(a.created_at).format("%Y-%m-%d"), a.id);
        let href = format!("http://{host}/courses/{}/discussion_topics/{}", e.course_id, a.id);
        let title = format!("Announcement: {}", a.title.as_deref().unwrap_or(""));
        out.push_str("  <entry>\n    <author>\n");
        out.push_str(&format!("      <name>{}</name>\n    </author>\n", xml_text(&author)?));
        out.push_str(&format!("    <content type=\"html\">{}</content>\n", xml_text(a.message.as_deref().unwrap_or(""))?));
        out.push_str(&format!("    <id>{}</id>\n", xml_text(&id)?));
        out.push_str(&format!("    <link href=\"{}\"/>\n", xml_attr(&href)?));
        out.push_str(&format!("    <published>{}</published>\n", stamp(a.created_at)));
        out.push_str(&format!("    <title>{}</title>\n", xml_text(&title)?));
        out.push_str(&format!("    <updated>{}</updated>\n", stamp(a.updated_at)));
        out.push_str(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", stamp(a.updated_at)));
    }
    out.push_str(&format!("  <dc:date>{}</dc:date>\n</feed>\n", stamp(now)));
    let mut res = out.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/atom+xml; charset=utf-8"));
    // AnnouncementsController runs `cache_buster`.
    Ok(Ok(crate::routes::auth::login_redirect::no_cache(res)))
}

/// libxml's text escaping; control characters it writes as references are refused.
fn xml_text(s: &str) -> Result<String, Fallback> {
    if s.chars().any(|c| (c as u32) < 0x20 && c != '\n' && c != '\t') {
        return Err(Fallback("Atom feed control character"));
    }
    Ok(s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
}

fn xml_attr(s: &str) -> Result<String, Fallback> {
    Ok(xml_text(s)?.replace('"', "&quot;"))
}

fn test_host_from(app: &AppState, req: &Request) -> Option<String> {
    req.headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string)
}

fn to_sentence(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        n => format!("{}, and {}", items[..n - 1].join(", "), items[n - 1]),
    }
}

fn truncate_words_and_len(text: &str, max_words: usize, max_length: usize) -> String {
    let words: Vec<&str> = text.split(' ').take(max_words).collect();
    let truncated = words.join(" ");
    if truncated.chars().count() <= max_length {
        return truncated;
    }
    let keep = max_length.saturating_sub(3);
    let mut out: String = truncated.chars().take(keep).collect();
    out.push_str("...");
    out
}

/// `groups#public_feed` (`GET /feeds/groups/:feed_code[.:format]`).
pub(super) async fn groups_feed(
    State(app): State<AppState>,
    Path(feed_code): Path<String>,
    req: Request,
) -> Response {
    let test_host = test_host_from(&app, &req);
    let lang = crate::routes::courses::accept_language(&req);
    feed_problem::serve(app, req, None, move |call| {
        groups_feed_action(call, feed_code, test_host, lang)
    })
    .await
}

async fn groups_feed_action(
    call: Call,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Result<Response, Refused>, Fallback> {
    use canvas_db::public_feeds_rows as fdb;
    use chrono::NaiveDateTime;

    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("groups feed format"));
    };
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    // `set_time_zone` ran before the action: the session's user, else the root's
    let zone = crate::time_parse::request_zone(&call.ctx).await?;

    let group = if let Some(uuid) = code.strip_prefix("group_membership_").filter(|u| !u.is_empty()) {
        let Some((g, _uid)) = fdb::group_by_membership_uuid(pool, uuid).await? else {
            return Ok(Err(Problem::MismatchedCode.into()));
        };
        if g.workflow_state != "available" {
            return Ok(Err(Problem::UnpublishedGroup.into()));
        }
        g
    } else if let Some(uuid) = code.strip_prefix("group_").filter(|u| !u.is_empty()) {
        let Some(g) = fdb::group_by_uuid(pool, uuid).await? else {
            return Ok(Err(Problem::InvalidCode.into()));
        };
        g
    } else {
        let prefix = code.split('_').next().unwrap_or("");
        if !matches!(prefix, "enrollment" | "course" | "account" | "user") {
            return Ok(Err(Problem::InvalidCode.into()));
        }
        return Err(Fallback("groups feed invalid context type"));
    };

    if group.non_collaborative {
        return Err(Fallback("groups feed non_collaborative tag"));
    }

    let gname = group.name.clone().unwrap_or_default();
    let full_name = match group.parent_label.as_deref() {
        Some(lbl) => format!("{gname}: {lbl}"),
        None => format!("{gname}: "),
    };
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let now = call.ctx.clock.now_naive();
    let stamp = |t: NaiveDateTime| crate::page::env_helpers::iso8601_in(&zone, t);

    struct AtomEntry {
        /// `CalendarEvent#to_atom` passes `.utc` times: `Z` in any zone.
        utc: bool,
        updated_at: NaiveDateTime,
        published: NaiveDateTime,
        author: String,
        content: String,
        id: String,
        link: String,
        title: String,
    }

    let mut entries: Vec<AtomEntry> = Vec::new();

    for ev in fdb::group_feed_calendar_events(pool, group.id).await? {
        // `datetime_string` and the `strftime`s print in `Time.zone`
        let local = |t: NaiveDateTime| zone.utc_to_local(t);
        let dt_str = ev
            .start_at
            .map(|s| canvas_serializers::locked_for::datetime_string_event(local(s), local(now)))
            .unwrap_or_default();
        let desc = ev.description.as_deref().unwrap_or("");
        let start_part = ev
            .start_at
            .map(|s| local(s).format("%Y-%m-%d-%H-%M").to_string())
            .unwrap_or_else(|| "none".to_string());
        let end_part = ev
            .end_at
            .map(|e| local(e).format("%Y-%m-%d-%H-%M").to_string())
            .unwrap_or_default();
        let month = ev.start_at.map(|s| local(s).format("%m").to_string()).unwrap_or_default();
        let year = ev.start_at.map(|s| local(s).format("%Y").to_string()).unwrap_or_default();
        entries.push(AtomEntry {
            utc: true,
            updated_at: ev.updated_at,
            published: ev.created_at,
            author: gname.clone(),
            content: format!("{dt_str}<br/>{desc}"),
            id: format!(
                "tag:{host},{}:/calendar_events/calendar_event_{}_{start_part}_{end_part}",
                zone.utc_to_local(ev.created_at).format("%Y-%m-%d"),
                ev.id
            ),
            link: format!(
                "http://{host}/groups/{}/calendar?month={month}&year={year}#calendar_event_{}",
                group.id, ev.id
            ),
            title: format!("Calendar Event: {}", ev.title.as_deref().unwrap_or("")),
        });
    }

    for dt in fdb::group_feed_discussion_topics(pool, group.id).await? {
        if dt.root_topic_id.is_some()
            || dt.locked == Some(true)
            || dt.lock_at.is_some()
            || dt.unlock_at.is_some()
            || dt.delayed_post_at.is_some()
        {
            return Err(Fallback("groups feed locked or differentiated topic"));
        }
        let author = if dt.author_exists {
            dt.author_name.clone().ok_or(Fallback("groups feed topic author without name"))?
        } else {
            "No Author".to_string()
        };
        let label = if dt.kind.as_deref() == Some("Announcement") {
            "Announcement"
        } else {
            "Discussion"
        };
        entries.push(AtomEntry {
            utc: false,
            updated_at: dt.updated_at,
            published: dt.created_at,
            author,
            content: dt.message.unwrap_or_default(),
            id: format!(
                "tag:{host},{}:/discussion_topics/discussion_topic_{}",
                zone.utc_to_local(dt.created_at).format("%Y-%m-%d"),
                dt.id
            ),
            link: format!("http://{host}/groups/{}/discussion_topics/{}", group.id, dt.id),
            title: format!("{label}: {}", dt.title.as_deref().unwrap_or("")),
        });
    }

    if let Some(wid) = group.wiki_id {
        for wp in fdb::group_feed_wiki_pages(pool, wid).await? {
            entries.push(AtomEntry {
                utc: false,
                updated_at: wp.updated_at,
                published: wp.created_at,
                author: "Wiki Page".to_string(),
                content: wp.body.unwrap_or_else(|| "no content".to_string()),
                id: format!(
                    "tag:{host},{}:/wiki_pages/wiki_page_{}_{}",
                    zone.utc_to_local(wp.created_at).format("%Y-%m-%d"),
                    wp.id,
                    zone.utc_to_local(wp.updated_at).format("%Y-%m-%d")
                ),
                link: format!("http://{host}/groups/{}/pages/{}", group.id, wp.url),
                title: format!("Wiki Page, {gname}: {}", wp.title.as_deref().unwrap_or("")),
            });
        }
    }

    entries.sort_by_key(|e| e.updated_at);

    let link = format!("{}/groups/{}", call.origin, group.id);
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
    );
    out.push_str(&format!("  <id>{}</id>\n", xml_text(&link)?));
    out.push_str(&format!("  <link href=\"{}\" rel=\"self\"/>\n", xml_attr(&link)?));
    out.push_str(&format!("  <title>{}</title>\n", xml_text(&format!("{full_name} Feed"))?));
    out.push_str(&format!("  <updated>{}</updated>\n", stamp(now)));
    for e in &entries {
        out.push_str("  <entry>\n    <author>\n");
        out.push_str(&format!("      <name>{}</name>\n    </author>\n", xml_text(&e.author)?));
        out.push_str(&format!("    <content type=\"html\">{}</content>\n", xml_text(&e.content)?));
        out.push_str(&format!("    <id>{}</id>\n", xml_text(&e.id)?));
        out.push_str(&format!("    <link href=\"{}\"/>\n", xml_attr(&e.link)?));
        let st = |t| if e.utc { crate::page::env_helpers::iso8601_in(&CalTz::utc(), t) } else { stamp(t) };
        out.push_str(&format!("    <published>{}</published>\n", st(e.published)));
        out.push_str(&format!("    <title>{}</title>\n", xml_text(&e.title)?));
        out.push_str(&format!("    <updated>{}</updated>\n", st(e.updated_at)));
        out.push_str(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", st(e.updated_at)));
    }
    out.push_str(&format!("  <dc:date>{}</dc:date>\n</feed>\n", stamp(now)));

    let mut res = out.into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/atom+xml; charset=utf-8"),
    );
    Ok(Ok(crate::routes::auth::login_redirect::no_cache(res)))
}

/// `conversations#public_feed` (`GET /feeds/conversations/:feed_code[.:format]`).
pub(super) async fn conversations_feed(
    State(app): State<AppState>,
    Path(feed_code): Path<String>,
    req: Request,
) -> Response {
    let test_host = test_host_from(&app, &req);
    let lang = crate::routes::courses::accept_language(&req);
    feed_problem::serve(app, req, None, move |call| {
        conversations_feed_action(call, feed_code, test_host, lang)
    })
    .await
}

async fn conversations_feed_action(
    call: Call,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Result<Response, Refused>, Fallback> {
    use std::collections::{BTreeSet, HashMap};

    use canvas_db::public_feeds_rows as fdb;
    use chrono::NaiveDateTime;

    use crate::redirect::html_escape;

    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("conversations feed format"));
    };
    let Some(uuid) = code.strip_prefix("user_").filter(|u| !u.is_empty()) else {
        let prefix = code.split('_').next().unwrap_or("");
        if !matches!(prefix, "enrollment" | "group" | "course" | "account") {
            return Ok(Err(Refused { problem: Problem::InvalidCode, anonymous: true }));
        }
        return Err(Fallback("conversations feed context type"));
    };
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    // `set_time_zone` ran before the action: the session's user, else the root's
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let Some(user) = fdb::user_by_uuid(pool, uuid).await? else {
        // `find_user_from_uuid` found nobody: `@current_user` is nil
        if canvas_db::calendar_feed_rows::user_id_for_feed_uuid(pool, uuid).await?.is_none() {
            return Ok(Err(Refused { problem: Problem::InvalidCode, anonymous: true }));
        }
        return Err(Fallback("conversations feed deleted or merged user"));
    };

    let cps = fdb::user_feed_conversations(pool, user.id).await?;
    let mut conv_ids = Vec::with_capacity(cps.len());
    let mut course_tag_ids = BTreeSet::new();
    let mut group_tag_ids = BTreeSet::new();
    let mut tags_by_conv: HashMap<i64, (Vec<i64>, Vec<i64>)> = HashMap::new();
    for cp in &cps {
        let Some(raw_tags) = cp.tags.as_deref() else {
            return Err(Fallback("conversations feed null tags infer_tags"));
        };
        conv_ids.push(cp.conversation_id);
        let mut cids = Vec::new();
        let mut gids = Vec::new();
        for tok in raw_tags.split(',') {
            let t = tok.trim();
            if let Some(rest) = t.strip_prefix("course_")
                && let Ok(id) = rest.parse::<i64>()
                && !cids.contains(&id)
            {
                cids.push(id);
                course_tag_ids.insert(id);
            } else if let Some(rest) = t.strip_prefix("group_")
                && let Ok(id) = rest.parse::<i64>()
                && !gids.contains(&id)
            {
                gids.push(id);
                group_tag_ids.insert(id);
            }
        }
        tags_by_conv.insert(cp.conversation_id, (cids, gids));
    }

    let messages = fdb::user_feed_conversation_messages(pool, user.id, &conv_ids).await?;
    if messages.iter().any(|m| m.has_attachments) {
        return Err(Fallback("conversations feed attachments"));
    }
    let others_rows = fdb::conversation_other_participant_names(pool, user.id, &conv_ids).await?;
    let mut others_by_conv: HashMap<i64, Vec<String>> = HashMap::new();
    for (cid, name) in others_rows {
        others_by_conv
            .entry(cid)
            .or_default()
            .push(name.unwrap_or_default());
    }

    let all_cids: Vec<i64> = course_tag_ids.into_iter().collect();
    let all_gids: Vec<i64> = group_tag_ids.into_iter().collect();
    let (course_names_vec, group_names_vec) =
        fdb::user_feed_context_names(pool, user.id, &all_cids, &all_gids).await?;
    let course_names: HashMap<i64, String> = course_names_vec.into_iter().collect();
    let group_names: HashMap<i64, String> = group_names_vec.into_iter().collect();

    let mut ctx_html_by_conv: HashMap<i64, String> = HashMap::new();
    for &cid in &conv_ids {
        let audience = others_by_conv.get(&cid).map(Vec::as_slice).unwrap_or(&[]);
        let mut ctx_names = Vec::new();
        if !audience.is_empty()
            && let Some((cids, gids)) = tags_by_conv.get(&cid)
        {
            for id in cids {
                if let Some(n) = course_names.get(id).filter(|s| !s.is_empty()) {
                    ctx_names.push(n.clone());
                }
            }
            for id in gids {
                if let Some(n) = group_names.get(id).filter(|s| !s.is_empty()) {
                    ctx_names.push(n.clone());
                }
            }
        }
        let mut h = String::from("<hr /><div>From a conversation with ");
        if audience.len() <= 2 {
            h.push_str(&html_escape(&to_sentence(audience)));
        } else {
            let rem = audience.len() - 2;
            let others_s = if rem == 1 {
                "and 1 other".to_string()
            } else {
                format!("and {rem} others")
            };
            h.push_str(&html_escape(&audience[..2].join(", ")));
            h.push(' ');
            h.push_str(&html_escape(&others_s));
        }
        if !ctx_names.is_empty() {
            h.push_str(&format!(" ({})", html_escape(&to_sentence(&ctx_names))));
        }
        h.push_str("</div>");
        ctx_html_by_conv.insert(cid, h);
    }

    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let now = call.ctx.clock.now_naive();
    let stamp = |t: NaiveDateTime| crate::page::env_helpers::iso8601_in(&zone, t);
    // ConversationMessage#to_atom stamps entries with `created_at.utc`.
    let utc = |t: NaiveDateTime| crate::page::env_helpers::iso8601_in(&CalTz::utc(), t);
    let link = format!("{}/conversations", call.origin);

    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
    );
    out.push_str(&format!("  <id>{}</id>\n", xml_text(&link)?));
    out.push_str(&format!("  <link href=\"{}\" rel=\"self\"/>\n", xml_attr(&link)?));
    out.push_str("  <title>Conversations Feed</title>\n");
    out.push_str(&format!("  <updated>{}</updated>\n", stamp(now)));
    for m in &messages {
        let body = m.body.as_deref().unwrap_or("");
        let title_raw = html_escape(&truncate_words_and_len(body, 8, 80));
        let author = m
            .author_name
            .as_deref()
            .ok_or(Fallback("conversations feed missing author"))?;
        let add_ctx = ctx_html_by_conv
            .get(&m.conversation_id)
            .map(String::as_str)
            .unwrap_or("");
        let content = format!("<div>{}</div>{add_ctx}", html_escape(body));
        let id = format!(
            "tag:{host},{}:/conversations/conversation_message_{}",
            zone.utc_to_local(m.created_at).format("%Y-%m-%d"),
            m.id
        );
        let href = format!("http://{host}/conversations/{}", m.conversation_id);
        out.push_str("  <entry>\n    <author>\n");
        out.push_str(&format!("      <name>{}</name>\n    </author>\n", xml_text(author)?));
        out.push_str(&format!("    <content type=\"html\">{}</content>\n", xml_text(&content)?));
        out.push_str(&format!("    <id>{}</id>\n", xml_text(&id)?));
        out.push_str(&format!("    <link href=\"{}\"/>\n", xml_attr(&href)?));
        out.push_str(&format!("    <published>{}</published>\n", utc(m.created_at)));
        out.push_str(&format!("    <title>{}</title>\n", xml_text(&title_raw)?));
        out.push_str(&format!("    <updated>{}</updated>\n", utc(m.created_at)));
        out.push_str(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", utc(m.created_at)));
    }
    out.push_str(&format!("  <dc:date>{}</dc:date>\n</feed>\n", stamp(now)));

    let mut res = out.into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/atom+xml; charset=utf-8"),
    );
    Ok(Ok(crate::routes::auth::login_redirect::no_cache(res)))
}
