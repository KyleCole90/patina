//! `Api.paginate` over a `BookmarkedCollection.wrap(SimpleBookmarker, scope)`:
//! the `page` param, the bookmark tokens (`JSONToken`) and the `Link` header.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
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
        if !tok.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b'=') {
            return Err(Fallback("bookmark token Base64.decode64 leniency"));
        }
        let Ok(bytes) = URL_SAFE_NO_PAD.decode(tok.trim_end_matches('=')) else {
            return Err(Fallback("bookmark token Base64.decode64 leniency"));
        };
        return match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Array(a)) => Ok(Bookmark::After(a)),
            // `JSON.parse` raises (rescued: the first page) or a scalar fails `validate`
            Ok(_) => Ok(Bookmark::First),
            Err(_) => Err(Fallback("bookmark token that isn't JSON")),
        };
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

fn token(b: &Value) -> String {
    format!("bookmark:{}", URL_SAFE_NO_PAD.encode(b.to_string().as_bytes()))
}

/// `Api.paginate`'s `Link` header for a bookmarked page: `current` (the
/// bookmark the page started after, or `first`), `next` when there are more
/// rows, `first`, and `last` = current when there is no next page.
pub(crate) fn link_header(params: &Params, base_url: &str, per_page: i64, current: Option<&Value>, next: Option<&Value>) -> String {
    let current = current.map_or_else(|| "first".to_string(), token);
    let next = next.map(token);
    let mut base = format!("{base_url}?");
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    // `LINK_PRIORITY`: next, last, prev, current, first
    let rels: [(&str, Option<&str>); 4] = [
        ("next", next.as_deref()),
        ("last", next.is_none().then_some(current.as_str())),
        ("current", Some(current.as_str())),
        ("first", Some("first")),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, tok) in rels {
        let Some(tok) = tok else { continue };
        let link = format!("{base}page={tok}&per_page={per_page}");
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}
