//! RSS 2.0 channels for announcements and discussion entries.
use super::atom::Entry;
use super::public_feeds_w16::FeedContext;
use crate::api::{Call, Fallback, raised};
use crate::routes::calendar::tz::CalTz;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDateTime;
use std::collections::BTreeMap;

fn xml(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn pub_date(utc: NaiveDateTime, offset: i32) -> String {
    let local = utc + chrono::Duration::seconds(i64::from(offset));
    let sign = if offset < 0 { '-' } else { '+' };
    let mins = offset.abs() / 60;
    format!("{} {sign}{:02}{:02}", local.format("%a, %d %b %Y %H:%M:%S"), mins / 60, mins % 60)
}

struct Enclosure {
    name: String,
    guid: String,
    updated: NaiveDateTime,
    url: String,
    size: i64,
    mime: String,
}

fn item(asset: &Entry, file: Enclosure) -> String {
    let title = asset.title.strip_prefix("Announcement: ").or_else(|| asset.title.strip_prefix("Discussion: ")).unwrap_or(&asset.title);
    let mut link = asset.link.clone();
    if let Some((_, id)) = asset.id.rsplit_once("/discussion_entries/discussion_entry_") {
        link.push_str(&format!("#entry-{id}"));
    }
    format!(r#"
    <item>
      <title>{}</title>
      <link>{}</link>
      <description>{}</description>
      <enclosure url="{}"
        length="{}"
        type="{}"/>
      <guid>{}/{}</guid>
      <pubDate>{}</pubDate>
    </item>"#, xml(&format!("{title}:{}", file.name)), xml(&link), xml(asset.content.as_deref().unwrap_or("")),
        xml(&file.url), file.size, xml(&file.mime), xml(&link), xml(&file.guid), pub_date(file.updated, 0))
}

pub(super) async fn render(
    call: &Call, ctx: &FeedContext, zone: &CalTz, host: &str, link: &str,
    topic: Option<&str>, entries: &[Entry],
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let prefix = ctx.prefix();
    let (title, description) = match topic {
        Some(title) => (format!("{title} Posts Podcast Feed"), format!("Any media files linked from or embedded within entries in the topic \"{title}\" will appear in this feed.")),
        None => (format!("{} Announcements Podcast Feed", ctx.name), format!("Any media files linked from or embedded within announcements in the {} \"{}\" will appear in this feed.", ctx.kind.to_ascii_lowercase(), ctx.name)),
    };
    let now = call.ctx.clock.now_naive();
    let mut channel = format!(r#"<?xml version="1.0"?>
<rss version="2.0"
  xmlns:content="http://purl.org/rss/1.0/modules/content/"
  xmlns:dc="http://purl.org/dc/elements/1.1/"
  xmlns:trackback="http://madskills.com/public/xml/rss/module/trackback/"
  xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
  <channel>
    <title>{}</title>
    <link>{}</link>
    <description>{}</description>
    <pubDate>{}</pubDate>"#, xml(&title), xml(link), xml(&description), pub_date(now, zone.offset_at_utc(now)));
    // DiscussionTopic.podcast_elements keeps the first referring message.
    let mut files = BTreeMap::new();
    let mut media = BTreeMap::new();
    let file_prefix = format!("/{prefix}/files/");
    for entry in entries {
        let body = entry.content.as_deref().unwrap_or("");
        for tail in body.split(&file_prefix).skip(1) {
            if let Some((id, _)) = tail.split_once("/download")
                && let Ok(id) = id.parse::<i64>() {
                files.entry(id).or_insert(entry);
            }
        }
        for marker in ["media_comment_", "data-media-id=\""] {
            for tail in body.split(marker).skip(1) {
                let id = tail.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').next().unwrap_or("");
                if !id.is_empty() && id != "maybe" { media.entry(id.to_string()).or_insert(entry); }
            }
        }
    }
    let ids: Vec<_> = files.keys().copied().collect();
    for file in canvas_db::files_store::attachments_by_ids(pool, &ids).await? {
        let mime = file.content_type.unwrap_or_default();
        if !(mime.contains("video") || mime.contains("audio"))
            || file.context_type.as_deref() != Some(ctx.kind) || file.context_id != Some(ctx.id)
            || file.file_state.as_deref() != Some("available") {
            continue;
        }
        if let Some(id) = file.media_entry_id { media.remove(&id); }
        let guid = file.uuid.unwrap_or_default();
        let filename = file.filename.unwrap_or_default();
        let ext = filename.rsplit_once('.').map(|(_, ext)| format!(".{ext}")).unwrap_or_default();
        channel.push_str(&item(files[&file.id], Enclosure {
            name: file.display_name.unwrap_or_default(),
            updated: file.updated_at.unwrap_or(now),
            url: format!("http://{host}/{prefix}/files/{}/download{ext}?verifier={guid}", file.id),
            guid, size: file.size.unwrap_or_default(), mime,
        }));
    }
    let ids: Vec<_> = media.keys().cloned().collect();
    for obj in canvas_db::media_objects_rows::list_media_objects_by_media_ids(pool, &ids, None, "title", false).await? {
        let Some(asset) = media.remove(&obj.media_id) else { continue };
        let media_prefix = match (obj.context_type.as_deref(), obj.context_id) {
            (Some("User"), Some(id)) => format!("users/{id}"),
            (Some(kind), Some(id)) if kind == ctx.kind && id == ctx.id => prefix.clone(),
            _ => continue,
        };
        if obj.workflow_state == "deleted" { continue; }
        let Some(data) = obj.data else { continue };
        let data = raised::yaml_as_json(&raised::yaml(&data)?)?;
        let Some(details) = data.pointer("/extensions/mp3").or_else(|| data.pointer("/extensions/mp4")) else { continue };
        let ext = details.get("extension").or_else(|| details.get("fileExt")).and_then(|v| v.as_str()).unwrap_or("");
        let size = details["size"].as_i64().or_else(|| details["size"].as_str()?.parse().ok()).unwrap_or(0);
        let kind = if obj.media_type.as_deref() == Some("audio") { "audio" } else { "video" };
        channel.push_str(&item(asset, Enclosure {
            name: obj.title.unwrap_or_default(), updated: obj.updated_at,
            url: format!("http://{host}/{media_prefix}/media_download.{ext}?type={ext}&entryId={}&redirect=1", obj.media_id),
            guid: obj.media_id, size: size.saturating_mul(1024), mime: format!("{kind}/mpeg"),
        }));
    }
    channel.push_str("\n  </channel>\n</rss>");
    let mut res = channel.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/rss+xml; charset=utf-8"));
    Ok(crate::routes::auth::login_redirect::no_cache(res))
}
