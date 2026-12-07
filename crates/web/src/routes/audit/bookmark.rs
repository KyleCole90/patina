//! `BookmarkedCollection` + `EventStream::IndexStrategy::ActiveRecord`
//! bookmark decoding, encoding, time parsing, and `Link` headers.

use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use canvas_db::audit_rows::BookmarkCursor;
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use crate::api::{ApiError, Fallback, Params};
use crate::routes::calendar::tz::CalTz;
use crate::time_parse::Invalid;

pub const PER_PAGE: i64 = 10;
pub const MAX_PER_PAGE: i64 = 100;

pub fn per_page(params: &Params) -> i64 {
    params
        .get("per_page")
        .map_or(PER_PAGE, crate::api::paginate::ruby_to_i)
        .clamp(1, MAX_PER_PAGE)
}

/// `CanvasTime.try_parse(params[name])` in the request's `Time.zone`.
pub async fn parse_query_time(ctx: &crate::ctx::Ctx, params: &Params, name: &str) -> Result<Option<NaiveDateTime>, Fallback> {
    crate::time_parse::param_try_parse(ctx, params.get(name)).await
}

/// The zone and clock of a request: `Bookmarker` prints and parses its
/// timestamps in `Time.zone`.
pub struct Zone {
    pub tz: CalTz,
    pub now: NaiveDateTime,
}

impl Zone {
    pub async fn of(ctx: &crate::ctx::Ctx) -> Result<Zone, Fallback> {
        Ok(Zone { tz: crate::time_parse::request_zone(ctx).await?, now: ctx.clock.now_naive() })
    }

    /// `created_at.to_s` (`TimeWithZone#to_s`).
    pub fn to_s(&self, t: NaiveDateTime) -> String {
        crate::time_parse::twz_to_s(&self.tz, t)
    }

    /// `Time.zone.parse(s)`, where `Bookmarker#validate` rescues any error.
    fn parse(&self, s: &str) -> Result<Option<NaiveDateTime>, Fallback> {
        match crate::time_parse::zone_parse(&self.tz, s, self.now) {
            Ok(t) => Ok(t),
            Err(Invalid::Raised(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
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
    pub fn from_params(params: &Params, zone: &Zone) -> Result<Result<SimplePage, ApiError>, Fallback> {
        let per_page = per_page(params);
        let raw = match parse_raw_page(params) {
            Ok(r) => r,
            Err(e) => return Ok(Err(e)),
        };
        let (cursor, current_page) = match raw {
            RawPage::First => (None, "first".to_string()),
            RawPage::Decoded(val) => match validate_leaf_bookmark(&val, zone)? {
                Some(cursor) => (Some(cursor), format!("bookmark:{}", json_token_encode(&val))),
                None => (None, "first".to_string()),
            },
        };
        Ok(Ok(SimplePage { cursor, current_page, per_page }))
    }

    pub fn next_page(zone: &Zone, created_at: NaiveDateTime, id: i64) -> String {
        let val = json!([zone.to_s(created_at), id]);
        format!("bookmark:{}", json_token_encode(&val))
    }
}

/// `EventStream::IndexStrategy::ActiveRecord::Bookmarker#validate` and the
/// pager's `Time.zone.parse` of a leaf bookmark.
pub fn validate_leaf_bookmark(val: &Value, zone: &Zone) -> Result<Option<BookmarkCursor>, Fallback> {
    Ok(match val {
        Value::Array(arr) if arr.len() == 2 => {
            let (Some(ts), Some(id)) = (arr[0].as_str(), arr[1].as_i64()) else { return Ok(None) };
            zone.parse(ts)?.map(|created_at| BookmarkCursor::TimeAndId { created_at, id, include: false })
        }
        Value::String(ts) => zone.parse(ts)?.map(|created_at| BookmarkCursor::TimeOnly { created_at }),
        _ => None,
    })
}

/// Decoded `CompositeCollection` bookmark at depth 1: `[label, leaf_bookmark]`.
pub struct MergedPage {
    pub label: Option<Value>,
    pub leaf: Option<BookmarkCursor>,
    pub current_page: String,
    pub per_page: i64,
}

impl MergedPage {
    pub fn from_params(params: &Params, zone: &Zone) -> Result<Result<MergedPage, ApiError>, Fallback> {
        let per_page = per_page(params);
        let raw = match parse_raw_page(params) {
            Ok(r) => r,
            Err(e) => return Ok(Err(e)),
        };
        let (label, leaf, current_page) = match raw {
            RawPage::First => (None, None, "first".to_string()),
            RawPage::Decoded(val) => {
                // `CompositeCollection#validate`: array of size depth + 1 = 2,
                // where bookmark = val[1] is non-nil.
                match val.as_array() {
                    Some(arr) if arr.len() == 2 && !arr[1].is_null() => {
                        let leaf = validate_leaf_bookmark(&arr[1], zone)?;
                        let cp = format!("bookmark:{}", json_token_encode(&val));
                        (Some(arr[0].clone()), leaf, cp)
                    }
                    _ => (None, None, "first".to_string()),
                }
            }
        };
        Ok(Ok(MergedPage { label, leaf, current_page, per_page }))
    }

    pub fn next_page(zone: &Zone, label: Value, created_at: NaiveDateTime, id: i64) -> String {
        let val = json!([label, [zone.to_s(created_at), id]]);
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
    use chrono::NaiveDate;

    #[test]
    fn encodes_and_decodes_bookmarks() {
        let t = NaiveDate::from_ymd_opt(2026, 11, 23)
            .unwrap()
            .and_hms_opt(12, 34, 56)
            .unwrap();
        let utc = Zone { tz: CalTz::utc(), now: t };
        let page = SimplePage::next_page(&utc, t, 42);
        assert!(page.starts_with("bookmark:"));
        let raw = json_token_decode(page.strip_prefix("bookmark:").unwrap()).unwrap();
        assert_eq!(raw, json!(["2026-11-23 12:34:56 UTC", 42]));
        let merged = MergedPage::next_page(&utc, json!("public"), t, 42);
        let raw_m = json_token_decode(merged.strip_prefix("bookmark:").unwrap()).unwrap();
        assert_eq!(raw_m, json!(["public", ["2026-11-23 12:34:56 UTC", 42]]));
        let kol = Zone { tz: CalTz::resolve(Some("Asia/Kolkata")).unwrap(), now: t };
        assert_eq!(kol.to_s(t), "2026-11-23 18:04:56 +0530");
        let back = validate_leaf_bookmark(&json!([kol.to_s(t), 42]), &kol).unwrap();
        assert!(matches!(back, Some(BookmarkCursor::TimeAndId { created_at, id: 42, .. }) if created_at == t));
    }

    #[test]
    fn rejects_ordinal_pages_above_one() {
        assert!(parse_raw_page(&Params::from_query("page=2")).is_err());
        assert!(parse_raw_page(&Params::from_query("page=1")).is_ok());
        assert!(parse_raw_page(&Params::from_query("page=first")).is_ok());
        assert!(parse_raw_page(&Params::from_query("page=abc")).is_ok());
    }
}
