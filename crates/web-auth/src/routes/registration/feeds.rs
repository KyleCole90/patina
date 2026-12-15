//! `announcements#public_feed`: the Atom feed behind an enrollment's code.

use axum::extract::{Path, Request, State};
use axum::response::Response;

use super::atom::{self, Entry};
use crate::AppState;
use crate::api::{Call, Fallback};
use super::public_feeds_w16::{resolve_feed_ctx, topic_access, english_zone};
use crate::page::feed_problem::{self, Refused};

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
    let (ctx, ext) = match resolve_feed_ctx(&call, &feed_code, None, Some("announcements")).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    if ext != "rss" { ctx.require_format(ext)?; }
    if !matches!(ctx.kind, "Course" | "Group") {
        return Err(ctx.route_error("announcements", "Announcements"));
    }
    let items = fdb::latest_announcements(pool, ctx.kind, ctx.id).await?;
    let access = topic_access(&call, ctx.kind, ctx.id, ctx.user, items.iter().map(|a| a.id)).await?;
    let now = call.ctx.clock.now_naive();
    let prefix = ctx.prefix();
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let link = format!("{}/{prefix}/announcements", call.origin);
    let course_name = &ctx.name;
    let mut entries = Vec::new();
    for a in &items {
        if !access.get(&a.id).is_some_and(|a| a.visible) {
            continue;
        }
        entries.push(Entry {
            title: format!("Announcement: {}", a.title.as_deref().unwrap_or("")),
            author: if a.author_exists { a.author_name.clone() } else { Some("No Author".to_string()) },
            content: Some(a.message.clone().unwrap_or_default()),
            id: format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", zone.utc_to_local(a.created_at).format("%Y-%m-%d"), a.id),
            link: format!("http://{host}/{prefix}/discussion_topics/{}", a.id),
            published: a.created_at,
            updated: a.updated_at,
            utc: false,
        });
    }
    if ext == "rss" {
        return super::podcast::render(&call, &ctx, &zone, &host, &link, None, &entries).await.map(Ok);
    }
    let title = format!("{course_name} Announcements Feed");
    let feed = atom::Feed { title: &title, link: &link, id: None, now, zone: &zone };
    Ok(Ok(atom::response(atom::render_xml(&feed, &entries)?)))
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


    let (ctx, ext) = match resolve_feed_ctx(&call, &feed_code, Some("Group"), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    let group = ctx.group.as_ref().ok_or(Fallback::NOT_FOUND)?;
    if group.non_collaborative {
        use crate::routes::groups_collab::{GRANULAR_MANAGE_TAGS, load_context_obj};
        let parent = load_context_obj(&call, &group.context_type, group.context_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let facts = canvas_policy::enrollment_facts::load_groups(pool, &parent.scope(ctx.user)).await?;
        let env = crate::routes::graphql::flag_env(&call).await?;
        let mut flags = crate::policy_flags::PolicyFlags::new(&call.ctx.app.flags);
        let granted = flags.settle(&env, |f| {
            let p = canvas_policy::Policy::new(&facts, f, call.ctx.clock.now_naive());
            parent.grants_any(&p, ctx.user.map(canvas_policy::ids::UserId), GRANULAR_MANAGE_TAGS)
        }).await.map_err(crate::api::raised::db_err)?;
        if !granted {
            return Ok(Ok(call.enc.render(axum::http::StatusCode::UNAUTHORIZED,
                serde_json::json!({"message": "Not authorized to manage differentiation tag."}))));
        }
    }
    ctx.require_format(ext)?;
    let gname = group.name.clone().unwrap_or_default();
    let full_name = match group.parent_label.as_deref() {
        Some(lbl) => format!("{gname}: {lbl}"),
        None => format!("{gname}: "),
    };
    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let now = call.ctx.clock.now_naive();

    let mut entries: Vec<Entry> = Vec::new();

    let prefix = ctx.prefix();
    for ev in fdb::feed_calendar_events(pool, "Group", group.id).await? {
        entries.push(event_entry(ev, &prefix, &gname, &host, &zone, now, false));
    }

    let topics = fdb::group_feed_discussion_topics(pool, group.id).await?;
    let access = topic_access(&call, "Group", group.id, ctx.user, topics.iter().map(|t| t.id)).await?;
    for dt in topics {
        if !access.get(&dt.id).is_some_and(|a| a.scoped && !a.locked) {
            continue;
        }
        let author = if dt.author_exists { dt.author_name.clone() } else { Some("No Author".to_string()) };
        let label = if dt.kind.as_deref() == Some("Announcement") {
            "Announcement"
        } else {
            "Discussion"
        };
        entries.push(Entry {
            utc: false,
            updated: dt.updated_at,
            published: dt.created_at,
            author,
            content: Some(dt.message.unwrap_or_default()),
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
        for wp in fdb::feed_wiki_pages(pool, wid).await? {
            entries.push(wiki_entry(wp, &prefix, &gname, &host, &zone));
        }
    }

    entries.sort_by_key(|e| e.updated);

    let link = format!("{}/groups/{}", call.origin, group.id);
    let title = format!("{full_name} Feed");
    let feed = atom::Feed { title: &title, link: &link, id: None, now, zone: &zone };
    Ok(Ok(atom::response(atom::render_xml(&feed, &entries)?)))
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

    use crate::redirect::html_escape;

    let (user, ext) = match resolve_feed_ctx(&call, &feed_code, Some("User"), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let zone = english_zone(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    user.require_format(ext)?;
    let cps = fdb::user_feed_conversations(pool, user.id).await?;
    let mut conv_ids = Vec::with_capacity(cps.len());
    let mut course_tag_ids = BTreeSet::new();
    let mut group_tag_ids = BTreeSet::new();
    let mut tags_by_conv: HashMap<i64, (Vec<i64>, Vec<i64>)> = HashMap::new();
    for cp in &cps {
        let inferred;
        let raw_tags = if let Some(tags) = &cp.tags {
            tags.as_str()
        } else {
            use canvas_db::inbox_store as inbox;
            let Some(conv) = inbox::find_conversation(pool, cp.conversation_id).await? else { continue };
            let Some(row) = inbox::find_participant(pool, user.id, cp.conversation_id, true).await? else { continue };
            let ids = inbox::conversation_participant_user_ids(pool, cp.conversation_id).await?;
            inferred = crate::routes::inbox::serialize::infer_local_context_tags(pool, &row, &conv, &ids).await?.join(",");
            &inferred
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
    let link = format!("{}/conversations", call.origin);
    let mut entries = Vec::with_capacity(messages.len());
    for m in &messages {
        let body = m.body.as_deref().unwrap_or("");
        let add_ctx = ctx_html_by_conv
            .get(&m.conversation_id)
            .map(String::as_str)
            .unwrap_or("");
        let mut content = format!("<div>{}</div>", html_escape(body));
        if m.has_attachments {
            let ids = canvas_db::inbox_store::attachment_ids_for_message(pool, m.id).await?;
            if !ids.is_empty() {
                content.push_str("<ul>");
                for id in ids {
                    let Some(file) = canvas_db::files_store::attachment_by_id(pool, id).await? else { continue };
                    let uuid = file.uuid.unwrap_or_default();
                    let href = format!("http://{host}/files/{id}/download?download=1&download_frd=1&verifier={uuid}");
                    let name = html_escape(file.display_name.as_deref().unwrap_or_default());
                    content.push_str(&format!("<li><a href='{href}'>{name}</a></li>"));
                }
                content.push_str("</ul>");
            }
        }
        content.push_str(add_ctx);
        // ConversationMessage#to_atom stamps entries with `created_at.utc`
        entries.push(Entry {
            title: html_escape(&truncate_words_and_len(body, 8, 80)),
            author: m.author_name.clone(),
            content: Some(content),
            id: format!(
                "tag:{host},{}:/conversations/conversation_message_{}",
                zone.utc_to_local(m.created_at).format("%Y-%m-%d"),
                m.id
            ),
            link: format!("http://{host}/conversations/{}", m.conversation_id),
            published: m.created_at,
            updated: m.created_at,
            utc: true,
        });
    }
    let feed = atom::Feed { title: "Conversations Feed", link: &link, id: None, now, zone: &zone };
    Ok(Ok(atom::response(atom::render_xml(&feed, &entries)?)))
}

pub(super) fn event_entry(
    ev: canvas_db::public_feeds_rows::FeedCalEvent,
    prefix: &str,
    name: &str,
    host: &str,
    zone: &crate::routes::calendar::tz::CalTz,
    now: chrono::NaiveDateTime,
    include_context: bool,
) -> Entry {
    let suffix = if include_context { format!(", {name}") } else { String::new() };
    // `datetime_string` and the `strftime`s print in `Time.zone`
        let local = |t: chrono::NaiveDateTime| zone.utc_to_local(t);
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
        Entry {
            utc: true,
            updated: ev.updated_at,
            published: ev.created_at,
            author: Some(name.into()),
            content: Some(format!("{dt_str}<br/>{desc}")),
            id: format!(
                "tag:{host},{}:/calendar_events/calendar_event_{}_{start_part}_{end_part}",
                zone.utc_to_local(ev.created_at).format("%Y-%m-%d"),
                ev.id
            ),
            link: format!(
                "http://{host}/{prefix}/calendar?month={month}&year={year}#calendar_event_{}",
                ev.id
            ),
            title: format!("Calendar Event{suffix}: {}", ev.title.as_deref().unwrap_or("")),
        }
}

pub(super) fn wiki_entry(
    wp: canvas_db::public_feeds_rows::FeedWikiPage,
    prefix: &str,
    name: &str,
    host: &str,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Entry {
    Entry {
                utc: false,
                updated: wp.updated_at,
                published: wp.created_at,
                author: Some("Wiki Page".to_string()),
                content: Some(wp.body.unwrap_or_else(|| "no content".to_string())),
                id: format!(
                    "tag:{host},{}:/wiki_pages/wiki_page_{}_{}",
                    zone.utc_to_local(wp.created_at).format("%Y-%m-%d"),
                    wp.id,
                    zone.utc_to_local(wp.updated_at).format("%Y-%m-%d")
                ),
                link: format!("http://{host}/{prefix}/pages/{}", wp.url),
                title: format!("Wiki Page, {name}: {}", wp.title.as_deref().unwrap_or("")),
            }
}
