//! The part of `routes::pages::api_handlers` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/pages/api_handlers.rs.

use canvas_db::pages_store as db;
use serde_json::{Value, json};
use super::json::opt_time;
use super::PageContext;
use crate::api::Fallback;

pub const MAX_TITLE_LEN: usize = 255;

pub fn horizon(ctx: &PageContext) -> bool {
    ctx.course().is_some_and(|c| c.horizon_course)
}

/// `hash["estimated_duration"]` for a horizon course page, last in `wiki_page_json`.
pub async fn insert_estimated_duration(pool: &canvas_db::PgPool, ctx: &PageContext, page_json: &mut Value, page_id: i64) -> Result<(), Fallback> {
    if !horizon(ctx) {
        return Ok(());
    }
    if let (Some(obj), Some((id, secs, created, updated))) =
        (page_json.as_object_mut(), db::wiki_page_estimated_duration(pool, page_id).await?)
    {
        obj.insert(
            "estimated_duration".into(),
            json!({ "id": id, "duration": secs, "created_at": opt_time(Some(created)), "updated_at": opt_time(Some(updated)) }),
        );
    }
    Ok(())
}

/// `WikiPage#ensure_unique_title`. A duplicate title ending in -digits fails validation.
pub async fn unique_page_title(
    conn: &mut canvas_db::PgConnection,
    context_type: &str,
    context_id: i64,
    title: String,
    exclude: Option<i64>,
) -> Result<Option<String>, canvas_db::Error> {
    if !db::existing_title_match(conn, context_type, context_id, &title, exclude).await? {
        return Ok(Some(title));
    }
    if ends_with_dash_digits(&title) {
        return Ok(None);
    }
    let mut n = 2u32;
    loop {
        let suffix = format!("-{n}");
        let prefix: String = title.chars().take(MAX_TITLE_LEN.saturating_sub(suffix.len())).collect();
        let candidate = format!("{prefix}{suffix}");
        if !db::existing_title_match(conn, context_type, context_id, &candidate, exclude).await? {
            return Ok(Some(candidate));
        }
        n += 1;
    }
}

pub fn ends_with_dash_digits(s: &str) -> bool {
    let Some(pos) = s.rfind('-') else {
        return false;
    };
    let tail = &s[pos + 1..];
    !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())
}
