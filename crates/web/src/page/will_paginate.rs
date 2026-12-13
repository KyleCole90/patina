//! `will_paginate(collection)` with Canvas's
//! `WillPaginateHelper::AccessibleLinkRenderer` (inner window 4, outer
//! window 1): nothing for a single page.

use crate::api::Params;

/// The pagination `<div>` for page `current` of `total`. `href(p)` is page
/// `p`'s URL, already HTML-escaped; `style` is the `style` option, if any.
pub fn render(current: i64, total: i64, href: impl Fn(i64) -> String, style: Option<&str>) -> String {
    render_with(current, total, href, Options {
        inner_window: 4,
        class: "pagination",
        previous: "&#8592; Previous",
        next: "Next &#8594;",
        style,
    })
}

/// Renderer options from the Rails template. Labels are trusted HTML.
pub struct Options<'a> {
    pub inner_window: i64,
    pub class: &'a str,
    pub previous: &'a str,
    pub next: &'a str,
    pub style: Option<&'a str>,
}

pub fn render_with(current: i64, total: i64, href: impl Fn(i64) -> String, options: Options<'_>) -> String {
    if total <= 1 {
        return String::new();
    }
    let Options { inner_window: inner, class, previous, next, style } = options;
    let outer = 1i64;
    let (mut from, mut to) = (current - inner, current + inner);
    if to > total {
        from -= to - total;
        to = total;
    }
    if from < 1 {
        to += 1 - from;
        from = 1;
        to = to.min(total);
    }
    let mut pages: Vec<Option<i64>> = Vec::new();
    if outer + 3 < from {
        pages.extend((1..=outer + 1).map(Some));
        pages.push(None);
    } else {
        pages.extend((1..from).map(Some));
    }
    pages.extend((from..=to).map(Some));
    if total - outer - 2 > to {
        pages.push(None);
        pages.extend((total - outer..=total).map(Some));
    } else {
        pages.extend((to + 1..=total).map(Some));
    }
    // `rel_value`: "prev"/"next", plus "start" for page 1
    let rel = |p: i64| match (p == current - 1, p == current + 1, p == 1) {
        (true, _, true) => " rel=\"prev start\"",
        (true, _, false) => " rel=\"prev\"",
        (_, true, true) => " rel=\"next start\"",
        (_, true, false) => " rel=\"next\"",
        (_, _, true) => " rel=\"start\"",
        _ => "",
    };
    let mut parts = Vec::new();
    if current > 1 {
        parts.push(format!(
            "<a class=\"previous_page\" aria-label=\"Previous Page\"{} href=\"{}\">{previous}</a>",
            rel(current - 1),
            href(current - 1)
        ));
    } else {
        parts.push(format!("<span class=\"previous_page disabled\" aria-label=\"Previous Page\">{previous}</span>"));
    }
    for p in pages {
        parts.push(match p {
            None => "<span class=\"gap\">&hellip;</span>".into(),
            Some(p) if p == current => format!("<em class=\"current\" aria-label=\"Page {p}\">{p}</em>"),
            Some(p) => format!("<a{} aria-label=\"Page {p}\" href=\"{}\">{p}</a>", rel(p), href(p)),
        });
    }
    if current < total {
        parts.push(format!(
            "<a class=\"next_page\" aria-label=\"Next Page\"{} href=\"{}\">{next}</a>",
            rel(current + 1),
            href(current + 1)
        ));
    } else {
        parts.push(format!("<span class=\"next_page disabled\" aria-label=\"Next Page\">{next}</span>"));
    }
    let style = style.map(|s| format!(" style=\"{s}\"")).unwrap_or_default();
    format!("<div role=\"navigation\" aria-label=\"Pagination\" class=\"{class}\"{style}>{}</div>", parts.join(" "))
}

/// `url_for(params.merge(page: p))` for `path`: the query string's params
/// plus the route's `defaults` (`context_id`, `context_type`) and `page`,
/// keys sorted as `to_query` sorts them, `&`-joined and HTML-escaped.
pub fn href(path: &str, params: &Params, defaults: &[(&str, String)], page: i64) -> String {
    let mut exclude: Vec<&str> = defaults.iter().map(|(k, _)| *k).collect();
    exclude.push("page");
    let kept = params.to_query(&exclude);
    let top = |piece: &str| piece.split(['=', '%']).next().unwrap_or_default().to_string();
    let mut pieces: Vec<(String, String)> =
        kept.split('&').filter(|p| !p.is_empty()).map(|p| (top(p), p.to_string())).collect();
    for (k, v) in defaults {
        pieces.push((k.to_string(), format!("{k}={}", crate::api::params::cgi_escape(v))));
    }
    pieces.push(("page".into(), format!("page={page}")));
    // a stable sort keeps each key's own pieces in `to_query`'s order
    pieces.sort_by(|a, b| a.0.cmp(&b.0));
    let query: Vec<String> = pieces.into_iter().map(|(_, p)| p).collect();
    crate::redirect::html_escape(&format!("{path}?{}", query.join("&")))
}
