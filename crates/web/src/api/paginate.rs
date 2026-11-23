//! `Api.paginate` over an ordinal collection: the page slice and the `Link`
//! header (`lib/api.rb` 398-530, folio's ordinal pages).

use super::params::Params;

pub const PER_PAGE: i64 = 10;
pub const MAX_PER_PAGE: i64 = 100;

/// One page of a collection of `total` items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub current: i64,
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
                let n = ruby_to_i(p);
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

    pub fn last(&self) -> i64 {
        ((self.total + self.per_page - 1) / self.per_page).max(1)
    }

    /// The index range of this page's items; empty past the end.
    pub fn range(&self) -> std::ops::Range<usize> {
        let start = ((self.current - 1) * self.per_page).min(self.total);
        let end = (start + self.per_page).min(self.total);
        start as usize..end as usize
    }

    pub fn slice<'a, T>(&self, items: &'a [T]) -> &'a [T] {
        &items[self.range()]
    }

    /// `Api.build_links_from_hash(build_links_hash(base_url, meta))`, joined
    /// with `,`. `base_url` is the absolute URL without a query.
    pub fn link_header(&self, base_url: &str, params: &Params) -> String {
        let next = (self.current < self.last()).then_some(self.current + 1);
        let prev = (self.current > 1).then_some(self.current - 1);
        let rels = [
            ("current", Some(self.current)),
            ("next", next),
            ("prev", prev),
            ("first", Some(1)),
            ("last", Some(self.last())),
        ];
        let mut base = format!("{base_url}?");
        let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
        if !query.is_empty() {
            base.push_str(&query);
            base.push('&');
        }
        // links go in priority order until 6 KB, then print in rels order
        let mut size = 0;
        let mut kept = Vec::new();
        for want in ["next", "last", "prev", "current", "first"] {
            let Some((_, Some(n))) = rels.iter().find(|(r, _)| *r == want) else {
                continue;
            };
            let link = format!("{base}page={n}&per_page={}", self.per_page);
            if size + link.len() > 6 * 1024 {
                break;
            }
            size += link.len();
            kept.push((want, link));
        }
        rels.iter()
            .filter_map(|(r, _)| kept.iter().find(|(k, _)| k == r))
            .map(|(r, link)| format!("<{link}>; rel=\"{r}\""))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// `String#to_i`: leading digits after optional whitespace and sign, else 0.
pub fn ruby_to_i(s: &str) -> i64 {
    let s = s.trim_start();
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'-') => (-1, &s[1..]),
        Some(b'+') => (1, &s[1..]),
        _ => (1, s),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().map_or(0, |n| sign * n)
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
    }
}
