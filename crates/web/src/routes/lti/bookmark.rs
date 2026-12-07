//! `Api.paginate` over a `BookmarkedCollection.wrap(SimpleBookmarker, scope)`:
//! the `page` param, the bookmark tokens (`JSONToken`) and the `Link` header.

use chrono::NaiveDateTime;
use serde_json::Value;

use crate::api::{Fallback, Params};

/// Where a page starts.
pub(crate) enum Bookmark {
    First,
    /// After this bookmark (the previous page's last row), not including it.
    After(Vec<Value>),
}

/// `Api.per_page_for(self, default:)`.
pub(crate) fn per_page_for(params: &Params, default: i64) -> i64 {
    params.get("per_page").map_or(default, crate::api::paginate::ruby_to_i).clamp(1, crate::api::paginate::MAX_PER_PAGE)
}

/// `Collection#page_to_bookmark(params[:page])`: `first` or none is the
/// first page; a `bookmark:` token decodes (a bad one is the first page,
/// which the caller also gets when the decoded value fails `validate`); a
/// number past 1 raises `InvalidPage` (404).
pub(crate) fn page(params: &Params) -> Result<Bookmark, Fallback> {
    let Some(raw) = params.get("page") else {
        return Ok(Bookmark::First);
    };
    if let Some(tok) = raw.strip_prefix("bookmark:") {
        // `JSONToken.decode` raising is rescued into the first page, and a
        // scalar fails `validate`
        return Ok(match crate::api::paginate::json_token_decode(tok) {
            Some(Value::Array(a)) => Bookmark::After(a),
            _ => Bookmark::First,
        });
    }
    if !raw.is_empty() && raw.bytes().all(|c| c.is_ascii_digit()) && crate::api::paginate::ruby_to_i(raw) > 1 {
        return Err(Fallback::INVALID_PAGE);
    }
    Ok(Bookmark::First)
}

/// A bookmarked integer column (`TYPE_MAP[:integer]`).
pub(crate) fn int(v: &Value) -> Option<i64> {
    v.as_i64().filter(|_| v.is_i64() || v.is_u64())
}

/// A bookmarked datetime string, as the token carries it
/// (`Time#utc.iso8601(6)`). Other strings `Time.parse` might take fall back.
pub(crate) fn time(s: &str) -> Option<NaiveDateTime> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.naive_utc())
}

/// `format_dates`: `Time#utc.iso8601(6)`.
pub(crate) fn format_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

/// `Api.paginate`'s `Link` header for a bookmarked page (see
/// [`crate::api::paginate::bookmark_link_header`]).
pub(crate) fn link_header(params: &Params, base_url: &str, per_page: i64, current: Option<&Value>, next: Option<&Value>) -> String {
    let token = |b: &Value| format!("bookmark:{}", crate::api::paginate::json_token_encode(b));
    crate::api::paginate::bookmark_link_header(params, base_url, per_page, current.map(token).as_deref(), next.map(token).as_deref())
}
