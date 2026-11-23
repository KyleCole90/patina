//! `BookmarkedCollection` + `EventStream::IndexStrategy::ActiveRecord`
//! bookmark decoding, encoding, time parsing, and `Link` headers.

use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use canvas_db::audit_rows::BookmarkCursor;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde_json::{Value, json};

use crate::api::{ApiError, Fallback, Params};

pub const PER_PAGE: i64 = 10;
pub const MAX_PER_PAGE: i64 = 100;

pub fn per_page(params: &Params) -> i64 {
    params
        .get("per_page")
        .map_or(PER_PAGE, crate::api::paginate::ruby_to_i)
        .clamp(1, MAX_PER_PAGE)
}

/// `CanvasTime.try_parse(params[name])` in UTC.
/// Empty/missing -> `Ok(None)`. Recognized timestamp -> `Ok(Some(naive_utc))`.
/// Anything else -> `Err(Fallback)` so Rails parses exotic formats.
pub fn parse_query_time(params: &Params, name: &str) -> Result<Option<NaiveDateTime>, Fallback> {
    let Some(raw) = params.get(name) else {
        return Ok(None);
    };
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    parse_utc_time(s)
        .map(Some)
        .ok_or(Fallback("unparsed start_time/end_time"))
}

/// Parses ISO-8601 / RFC3339 / Ruby `Time#to_s` / `YYYY-MM-DD` timestamps into UTC.
pub fn parse_utc_time(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc).naive_utc());
    }
    // `2026-11-23 12:34:56 UTC` or with fractional seconds
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f UTC",
        "%Y-%m-%d %H:%M:%S UTC",
        "%Y-%m-%d %H:%M:%S%.f %z",
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if fmt.contains("%z") {
            if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
                return Some(dt.with_timezone(&Utc).naive_utc());
            }
        } else if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(ndt);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0);
    }
    None
}

/// `Time.zone.at(t).to_s` in UTC: `"YYYY-MM-DD HH:MM:SS UTC"` (whole seconds).
pub fn ruby_time_to_s(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

/// `JSONToken.encode(data)`: compact JSON -> URL-safe base64 without padding.
pub fn json_token_encode(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string().as_bytes())
}

/// `JSONToken.decode(token)`: URL-safe base64 (tolerant of padding) -> JSON.
pub fn json_token_decode(token: &str) -> Option<Value> {
    let mut std = token.replace('-', "+").replace('_', "/");
    let rem = std.len() % 4;
    if rem != 0 {
        for _ in 0..(4 - rem) {
            std.push('=');
        }
    }
    let bytes = STANDARD.decode(std.as_bytes()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// `BookmarkedCollection::InvalidPage` rendered by `ApplicationController#api_error_json`.
pub fn invalid_page_error() -> ApiError {
    ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({
            "status": "bad_request",
            "errors": [{"page": "Invalid page; please restart iteration and follow `next` links"}]
        }),
    )
}

/// Raw decoded `page` param before bookmarker validation.
pub enum RawPage {
    First,
    Decoded(Value),
}

/// `BookmarkedCollection::Collection#page_to_bookmark`.
pub fn parse_raw_page(params: &Params) -> Result<RawPage, ApiError> {
    let Some(page) = params.get("page") else {
        return Ok(RawPage::First);
    };
    if page == "first" {
        return Ok(RawPage::First);
    }
    if let Some(rest) = page.strip_prefix("bookmark:") {
        return Ok(match json_token_decode(rest) {
            Some(v) => RawPage::Decoded(v),
            None => RawPage::First,
        });
    }
    if !page.is_empty() && page.bytes().all(|b| b.is_ascii_digit()) {
        if page.parse::<u128>().is_ok_and(|n| n > 1) {
            return Err(invalid_page_error());
        }
    }
    Ok(RawPage::First)
}

/// Simple `EventStream::IndexStrategy::ActiveRecord::Bookmarker` state.
pub struct SimplePage {
    pub cursor: Option<BookmarkCursor>,
    pub current_page: String,
    pub per_page: i64,
}

impl SimplePage {
    pub fn from_params(params: &Params) -> Result<SimplePage, ApiError> {
        let per_page = per_page(params);
        let raw = parse_raw_page(params)?;
        let (cursor, current_page) = match raw {
            RawPage::First => (None, "first".to_string()),
            RawPage::Decoded(val) => match validate_leaf_bookmark(&val) {
                Some(cursor) => (Some(cursor), format!("bookmark:{}", json_token_encode(&val))),
                None => (None, "first".to_string()),
            },
        };
        Ok(SimplePage { cursor, current_page, per_page })
    }

    pub fn next_page(created_at: NaiveDateTime, id: i64) -> String {
        let val = json!([ruby_time_to_s(created_at), id]);
        format!("bookmark:{}", json_token_encode(&val))
    }
}

/// Validates a leaf `EventStream::IndexStrategy::ActiveRecord::Bookmarker` value.
pub fn validate_leaf_bookmark(val: &Value) -> Option<BookmarkCursor> {
    match val {
        Value::Array(arr) if arr.len() == 2 => {
            let ts = arr[0].as_str()?;
            let created_at = parse_utc_time(ts)?;
            let id = arr[1].as_i64()?;
            Some(BookmarkCursor::TimeAndId { created_at, id, include: false })
        }
        Value::String(ts) => {
            let created_at = parse_utc_time(ts)?;
            Some(BookmarkCursor::TimeOnly { created_at })
        }
        _ => None,
    }
}

/// Decoded `CompositeCollection` bookmark at depth 1: `[label, leaf_bookmark]`.
pub struct MergedPage {
    pub label: Option<Value>,
    pub leaf: Option<BookmarkCursor>,
    pub current_page: String,
    pub per_page: i64,
}

impl MergedPage {
    pub fn from_params(params: &Params) -> Result<MergedPage, ApiError> {
        let per_page = per_page(params);
        let raw = parse_raw_page(params)?;
        let (label, leaf, current_page) = match raw {
            RawPage::First => (None, None, "first".to_string()),
            RawPage::Decoded(val) => {
                // `CompositeCollection#validate`: array of size depth + 1 = 2,
                // where bookmark = val[1] is non-nil.
                match val.as_array() {
                    Some(arr) if arr.len() == 2 && !arr[1].is_null() => {
                        let leaf = validate_leaf_bookmark(&arr[1]);
                        let cp = format!("bookmark:{}", json_token_encode(&val));
                        (Some(arr[0].clone()), leaf, cp)
                    }
                    _ => (None, None, "first".to_string()),
                }
            }
        };
        Ok(MergedPage { label, leaf, current_page, per_page })
    }

    pub fn next_page(label: Value, created_at: NaiveDateTime, id: i64) -> String {
        let val = json!([label, [ruby_time_to_s(created_at), id]]);
        format!("bookmark:{}", json_token_encode(&val))
    }
}

/// `Api.build_links_from_hash(Api.build_links_hash(base_url, meta))` for a
/// `BookmarkedCollection` (no `prev`; `last` equals `current` when `next` is `None`).
pub fn link_header(
    origin: &str,
    path: &str,
    params: &Params,
    per_page: i64,
    current_page: &str,
    next_page: Option<&str>,
) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    let mut base = format!("{origin}{path}{sep}");
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let last_page = next_page.is_none().then_some(current_page);
    let rels = [
        ("next", next_page),
        ("last", last_page),
        ("current", Some(current_page)),
        ("first", Some("first")),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, val) in rels {
        let Some(v) = val else { continue };
        let link = format!("{base}page={v}&per_page={per_page}");
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_bookmarks() {
        let t = NaiveDate::from_ymd_opt(2026, 11, 23)
            .unwrap()
            .and_hms_opt(12, 34, 56)
            .unwrap();
        let page = SimplePage::next_page(t, 42);
        assert!(page.starts_with("bookmark:"));
        let raw = json_token_decode(page.strip_prefix("bookmark:").unwrap()).unwrap();
        assert_eq!(raw, json!(["2026-11-23 12:34:56 UTC", 42]));
        let merged = MergedPage::next_page(json!("public"), t, 42);
        let raw_m = json_token_decode(merged.strip_prefix("bookmark:").unwrap()).unwrap();
        assert_eq!(raw_m, json!(["public", ["2026-11-23 12:34:56 UTC", 42]]));
    }

    #[test]
    fn rejects_ordinal_pages_above_one() {
        assert!(parse_raw_page(&Params::from_query("page=2")).is_err());
        assert!(parse_raw_page(&Params::from_query("page=1")).is_ok());
        assert!(parse_raw_page(&Params::from_query("page=first")).is_ok());
        assert!(parse_raw_page(&Params::from_query("page=abc")).is_ok());
    }
}
