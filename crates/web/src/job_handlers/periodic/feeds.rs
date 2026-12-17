//! ExternalFeedAggregator promotes new RSS and Atom entries to announcements.
use super::{Call, Env, JobError};
use canvas_db::discussions_store as db;
use canvas_web_core::{canvas_http, redirect::html_escape, routes::discussions::topics};
use chrono::{DateTime, NaiveDateTime, TimeDelta};
use roxmltree::Node;
use sha2::{Digest, Sha256};

#[derive(sqlx::FromRow)]
struct Feed {
    id: i64,
    context_type: String,
    context_id: i64,
    user_id: Option<i64>,
    url: String,
    created_at: NaiveDateTime,
    verbosity: Option<String>,
    header_match: Option<String>,
}
pub(super) async fn run(env: &Env<'_>, _: &Call) -> Result<(), JobError> {
    let start = env.now();
    loop {
        let feeds: Vec<Feed> = sqlx::query_as(
            "SELECT id,context_type,context_id,user_id,url,created_at,verbosity,header_match
 FROM external_feeds WHERE consecutive_failures<5 AND refresh_at<$1 ORDER BY refresh_at,id LIMIT 1000",
        )
        .bind(start)
        .fetch_all(env.pool)
        .await?;
        if feeds.is_empty() {
            return Ok(());
        }
        for feed in feeds {
            let root: Option<i64> = sqlx::query_scalar(
                "SELECT c.root_account_id FROM courses c JOIN accounts a ON a.id=c.root_account_id
 WHERE $1='Course' AND c.id=$2 AND c.workflow_state NOT IN ('deleted','completed') AND a.workflow_state<>'deleted'
 UNION ALL SELECT g.root_account_id FROM groups g JOIN accounts a ON a.id=g.root_account_id
 LEFT JOIN courses c ON g.context_type='Course' AND c.id=g.context_id WHERE $1='Group' AND g.id=$2
 AND a.workflow_state<>'deleted' AND (g.context_type<>'Course' OR c.workflow_state NOT IN ('deleted','completed'))",
            )
            .bind(&feed.context_type)
            .bind(feed.context_id)
            .fetch_optional(env.pool)
            .await?;
            let (delay, title, failed) = if let Some(root) = root {
                match canvas_http::provider_get(&feed.url, &[], env.local).await {
                    Ok(res) if (200..300).contains(&res.status) => {
                        let title = if let Ok(text) = std::str::from_utf8(&res.body) {
                            parse(env, &feed, root, text).await?
                        } else {
                            None
                        };
                        (120, title, false)
                    }
                    _ => (30, None, true),
                }
            } else {
                (48 * 60, None, false)
            };
            let now = env.now();
            sqlx::query("UPDATE external_feeds SET refresh_at=$2,updated_at=$3,title=COALESCE($4,title),
 failures=CASE WHEN $5 THEN COALESCE(failures,0)+1 ELSE failures END,
 consecutive_failures=CASE WHEN $5 THEN consecutive_failures+1 WHEN $4 IS NOT NULL THEN 0 ELSE consecutive_failures END WHERE id=$1")
 .bind(feed.id).bind(now+TimeDelta::minutes(delay)).bind(now).bind(title).bind(failed).execute(env.pool).await?;
        }
    }
}

fn text<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.children().find(|n| n.tag_name().name() == name)?.text()
}
fn link<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.children()
        .find(|n| n.tag_name().name() == "link" && n.attribute("rel").is_none_or(|v| v == "alternate"))
        .and_then(|n| n.attribute("href").or_else(|| n.text()))
}
fn digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

async fn parse(env: &Env<'_>, f: &Feed, root: i64, body: &str) -> Result<Option<String>, JobError> {
    let Ok(doc) = roxmltree::Document::parse(body) else {
        return Ok(None);
    };
    let feed = doc.root_element();
    let atom = feed.tag_name().name() == "feed";
    let Some(channel) = (if atom {
        Some(feed)
    } else {
        feed.children().find(|n| n.tag_name().name() == "channel")
    }) else {
        return Ok(None);
    };
    let source = text(channel, "title").unwrap_or_default();
    for item in feed
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == if atom { "entry" } else { "item" })
    {
        let title = text(item, "title").unwrap_or_default();
        let url = link(item);
        let posted = text(item, if atom { "published" } else { "pubDate" })
            .or_else(|| text(item, "date"))
            .and_then(|v| {
                DateTime::parse_from_rfc2822(v)
                    .or_else(|_| DateTime::parse_from_rfc3339(v))
                    .ok()
            })
            .map(|v| v.naive_utc());
        let uuid = match text(item, if atom { "id" } else { "guid" }) {
            Some(v) if !atom && v.chars().count() > 255 => digest(v),
            Some(v) => v.to_owned(),
            None => {
                if let Some(t) = posted {
                    digest(&format!("{title}{}", t.date()))
                } else {
                    continue;
                }
            }
        };
        let entry: Option<(i64, Option<i64>, Option<String>)> = sqlx::query_as(
            "SELECT id,asset_id,message FROM external_feed_entries
 WHERE external_feed_id=$1 AND (uuid=$2 OR url IS NOT DISTINCT FROM $3) ORDER BY (uuid=$2) DESC NULLS LAST,id LIMIT 1",
        )
        .bind(f.id)
        .bind(&uuid)
        .bind(url)
        .fetch_optional(env.pool)
        .await?;
        if entry.is_none()
            && (f
                .header_match
                .as_ref()
                .is_some_and(|v| !title.to_lowercase().contains(&v.to_lowercase()))
                || posted.is_some_and(|t| t < f.created_at))
        {
            continue;
        }
        let desc = text(item, if atom { "content" } else { "description" }).unwrap_or(title);
        let desc = match f.verbosity.as_deref() {
            Some("link_only") => String::new(),
            Some("truncate") if desc.chars().count() > 250 => format!(
                "{}...",
                canvas_a11y::sanitize::strip_tags(desc)
                    .chars()
                    .take(247)
                    .collect::<String>()
            ),
            _ => desc.to_owned(),
        };
        let raw = format!(
            "<a href='{}'>Original article</a><br/><br/>{desc}",
            html_escape(url.unwrap_or_default())
        );
        let Ok(mut message) = canvas_a11y::sanitize::clean_canvas(&raw) else {
            continue;
        };
        let now = env.now();
        let id = if let Some((id, asset, old)) = entry {
            if let Some(old) = old.filter(|s| !s.trim().is_empty()) {
                message = old
            }
            sqlx::query("UPDATE external_feed_entries SET title=$2,url=$3,message=$4,updated_at=$5 WHERE id=$1 AND (title,url,message) IS DISTINCT FROM ($2,$3,$4)").bind(id).bind(title).bind(url).bind(&message).bind(now).execute(env.pool).await?;
            if asset.is_some() {
                continue;
            }
            id
        } else {
            sqlx::query_scalar("INSERT INTO external_feed_entries(external_feed_id,user_id,title,message,source_name,source_url,posted_at,workflow_state,url,uuid,created_at,updated_at)
 VALUES($1,$2,$3,$4,$5,$6,$7,'active',$8,$9,$10,$10) RETURNING id")
 .bind(f.id).bind(f.user_id).bind(title).bind(&message).bind(source).bind(link(channel)).bind(posted).bind(url).bind(uuid).bind(now).fetch_one(env.pool).await?
        };
        let Some(user_id) = f.user_id else { continue };
        let position = db::max_announcement_position(env.pool, &f.context_type, f.context_id).await? + 1;
        let topic = db::insert_discussion_topic(
            env.pool,
            &db::CreateTopicInput {
                context_type: &f.context_type,
                context_id: f.context_id,
                root_account_id: root,
                user_id,
                title,
                message: Some(&message),
                workflow_state: "active",
                discussion_type: "threaded",
                delayed_post_at: None,
                lock_at: None,
                todo_date: None,
                podcast_enabled: false,
                podcast_has_student_posts: false,
                require_initial_post: false,
                pinned: false,
                position: Some(position),
                locked: false,
                allow_rating: false,
                only_graders_can_rate: false,
                sort_by_rating: false,
                sort_order: "desc",
                sort_order_locked: false,
                expanded: false,
                expanded_locked: false,
                anonymous_state: None,
                is_section_specific: false,
                section_ids: &[],
                group_category_id: None,
                is_announcement: true,
                announcement_participant_ids: &[],
                now,
            },
        )
        .await?;
        sqlx::query("UPDATE discussion_topics SET external_feed_id=$1 WHERE id=$2")
            .bind(f.id)
            .bind(topic)
            .execute(env.pool)
            .await?;
        sqlx::query(
            "UPDATE external_feed_entries SET asset_type='DiscussionTopic',asset_id=$2,updated_at=$3 WHERE id=$1",
        )
        .bind(id)
        .bind(topic)
        .bind(now)
        .execute(env.pool)
        .await?;
        if f.context_type == "Course" {
            topics::enqueue_observer_alerts(env.pool, f.context_id, topic, now)
                .await
                .map_err(|e| JobError::new(e.0))?;
        }
    }
    Ok(Some(source.to_owned()))
}
