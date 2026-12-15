//! `Api.paginate` over an ordinal collection: the page slice and the `Link`
//! header (`lib/api.rb` 398-530, folio's ordinal pages).

use super::params::Params;

pub const PER_PAGE: i64 = 10;
pub const MAX_PER_PAGE: i64 = 100;

/// One page of a collection of `total` items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    /// Ruby's page number is a Bignum past i64; i128 covers any page a URL
    /// carries in practice and keeps the Link header's numbers exact.
    pub current: i128,
    pub per_page: i64,
    pub total: i64,
}

impl Page {
    /// `per_page_for` and the `page` param. `None` where folio raises
    /// `InvalidPage` and Rails answers 404 (a page that isn't a positive number).
    pub fn from_params(params: &Params, total: usize) -> Option<Page> {
        let per_page = params
            .get("per_page")
            .map_or(PER_PAGE, ruby_to_i)
            .clamp(1, MAX_PER_PAGE);
        let current = match params.get("page") {
            None | Some("") => 1,
            Some(p) => {
                let n = ruby_to_i128(p);
                if n < 1 {
                    return None;
                }
                n
            }
        };
        Some(Page {
            current,
            per_page,
            total: total as i64,
        })
    }

    pub fn last(&self) -> i128 {
        i128::from(((self.total + self.per_page - 1) / self.per_page).max(1))
    }

    /// The index range of this page's items; empty past the end.
    pub fn range(&self) -> std::ops::Range<usize> {
        // `page` can be any number a client sends; saturate instead of overflowing
        let total = i128::from(self.total);
        let start = (self.current - 1).saturating_mul(i128::from(self.per_page)).min(total);
        let end = (start + i128::from(self.per_page)).min(total);
        start as usize..end as usize
    }

    pub fn slice<'a, T>(&self, items: &'a [T]) -> &'a [T] {
        &items[self.range()]
    }

    /// `Api.build_links_from_hash(build_links_hash(base_url, meta))`, joined
    /// with `,`. `base_url` is the absolute URL without a query.
    pub fn link_header(&self, base_url: &str, params: &Params) -> String {
        let kept = self.links(base_url, params);
        ["current", "next", "prev", "first", "last"]
            .iter()
            .filter_map(|r| kept.iter().find(|(k, _)| k == r))
            .map(|(r, link)| format!("<{link}>; rel=\"{r}\""))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// `Api.build_links_hash(base_url, meta)`: each rel's URL, in the
    /// priority order links are kept in until 6 KB (`next`, `last`, `prev`,
    /// `current`, `first`). `Api.jsonapi_meta` prints them in this order.
    pub fn links(&self, base_url: &str, params: &Params) -> Vec<(&'static str, String)> {
        let next = (self.current < self.last()).then(|| self.current + 1);
        let prev = (self.current > 1).then(|| self.current - 1);
        let rels = [
            ("next", next),
            ("last", Some(self.last())),
            ("prev", prev),
            ("current", Some(self.current)),
            ("first", Some(1)),
        ];
        let mut base = format!("{base_url}?");
        let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
        if !query.is_empty() {
            base.push_str(&query);
            base.push('&');
        }
        let mut size = 0;
        let mut kept = Vec::new();
        for (rel, n) in rels {
            let Some(n) = n else { continue };
            let link = format!("{base}page={n}&per_page={}", self.per_page);
            if size + link.len() > 6 * 1024 {
                break;
            }
            size += link.len();
            kept.push((rel, link));
        }
        kept
    }
}

/// `BookmarkedCollection::Collection#page_to_bookmark`: a page that matches
/// `/^\d+$/` (on any line) with `to_i > 1` raises `InvalidPage`, which
/// [`invalid_page`] answers. Any other page that isn't a decodable
/// `bookmark:` is the first page.
pub fn bookmark_page_invalid(page: &str) -> bool {
    page.split('\n').any(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit())) && ruby_to_i(page) > 1
}

/// `BookmarkedCollection::InvalidPage` (`response_status` 400, rescued at
/// `:info`: no `ErrorReport`) as `api_error_json` renders it.
pub fn invalid_page() -> super::ApiError {
    super::ApiError::Json(
        axum::http::StatusCode::BAD_REQUEST,
        serde_json::json!({
            "status": "bad_request",
            "errors": [{ "page": "Invalid page; please restart iteration and follow `next` links" }],
        }),
    )
}

/// `JSONToken.decode(token)`, or `None` where it raises (Rails rescues that
/// into no bookmark). `{"_binary": ..}` objects stay as they are.
pub fn json_token_decode(token: &str) -> Option<serde_json::Value> {
    let b64 = token.replace('-', "+").replace('_', "/");
    let bytes = canvas_core::security::ruby_decode64(&b64);
    serde_json::from_slice(&bytes).ok()
}

/// `JSONToken.encode(value)` for a value without binary strings: Rails'
/// JSON, then URL-safe base64 without padding.
pub fn json_token_encode(value: &serde_json::Value) -> String {
    use base64::Engine as _;
    let json = super::json::escape_html_entities(&value.to_string());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
}

/// `Api.paginate`'s `Link` header for a bookmarked collection: `current`
/// (the page token, `first` on the first page), `next` while there are more
/// rows, `first`, and `last` = current when there is no next page.
/// `current` and `next` are `bookmark:..` page tokens.
pub fn bookmark_link_header(
    params: &Params,
    base_url: &str,
    per_page: i64,
    current: Option<&str>,
    next: Option<&str>,
) -> String {
    let current = current.unwrap_or("first");
    let mut base = format!("{base_url}?");
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    // `LINK_PRIORITY`: next, last, prev, current, first
    let rels = [("next", next), ("last", next.is_none().then_some(current)), ("current", Some(current)), ("first", Some("first"))];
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

/// `String#to_i`: leading digits after optional whitespace and sign, else 0.
/// Saturates where Ruby would grow a Bignum.
pub fn ruby_to_i(s: &str) -> i64 {
    ruby_to_i128(s).clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

/// [`ruby_to_i`] past i64, saturating at i128 (a Bignum to Ruby).
pub fn ruby_to_i128(s: &str) -> i128 {
    let s = s.trim_start();
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'-') => (-1, &s[1..]),
        Some(b'+') => (1, &s[1..]),
        _ => (1, s),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return 0;
    }
    digits.parse::<i128>().map_or(if sign < 0 { i128::MIN } else { i128::MAX }, |n| sign * n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_like_api_paginate() {
        let params = Params::from_query("hide_inherited_enabled=true&per_page=50&page=2");
        let page = Page::from_params(&params, 120).unwrap();
        assert_eq!(page.range(), 50..100);
        let base = "http://www.example.com/api/v1/accounts/2/features";
        let q = "hide_inherited_enabled=true&page=";
        assert_eq!(
            page.link_header(base, &params),
            format!(
                "<{base}?{q}2&per_page=50>; rel=\"current\",<{base}?{q}3&per_page=50>; rel=\"next\",\
                 <{base}?{q}1&per_page=50>; rel=\"prev\",<{base}?{q}1&per_page=50>; rel=\"first\",\
                 <{base}?{q}3&per_page=50>; rel=\"last\""
            )
        );
        let empty = Page::from_params(&Params::from_query(""), 0).unwrap();
        assert_eq!(empty.last(), 1);
        assert!(Page::from_params(&Params::from_query("page=0"), 5).is_none());
        assert_eq!(Page::from_params(&Params::from_query("per_page=500"), 5).unwrap().per_page, 100);
        assert!(Page::from_params(&Params::from_query("page=-1"), 5).is_none());
        // past the end, however far: an empty page with prev, first and last links
        // as Rails answers: page=99999999999999999999999 on 25 items
        let huge = "99999999999999999999999";
        let p = Page::from_params(&Params::from_query(&format!("page={huge}")), 25).unwrap();
        assert_eq!(p.range(), 25..25);
        assert_eq!(
            p.link_header("http://x/f", &Params::from_query("")),
            format!("<http://x/f?page={huge}&per_page=10>; rel=\"current\",\
                     <http://x/f?page=99999999999999999999998&per_page=10>; rel=\"prev\",\
                     <http://x/f?page=1&per_page=10>; rel=\"first\",\
                     <http://x/f?page=3&per_page=10>; rel=\"last\"")
        );
        let max = Page::from_params(&Params::from_query(&format!("page={}", i64::MAX)), 25).unwrap();
        assert_eq!(max.range(), 25..25);
    }
}
