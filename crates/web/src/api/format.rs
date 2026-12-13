//! Rails' optional `(.:format)` route suffix. Journey matches a dynamic
//! segment with `[^/.?]+`, so `/courses/12.json` routes to id `12` with
//! format `json`, while `/courses/12.json/assignments` (a dot before the last
//! segment) or `/courses/12.a.b` matches no route at all. Axum hands the
//! whole segment to the handler, so handlers split it here.
//!
//! `/api/v1` routes split differently: `ApiRouteSet::V1`'s `ID_REGEX` keeps
//! every dot in an id but a `.json` that ends the segment ([`api_segment`],
//! [`api_id`]).

use axum::extract::Request;
use axum::http::HeaderMap;
use axum::response::Response;

use super::Fallback;

/// The format a route's last segment carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format<'a> {
    /// No suffix: `request.format` comes from the Accept header.
    None,
    /// `.html`: the same action, rendered as HTML whatever the Accept.
    Html,
    /// Any other suffix (`xml`, `json`, `csv`, or one Rails has no MIME
    /// type for): what Rails answers depends on the action.
    Other(&'a str),
}

/// A segment before the last one (`:course_id` in
/// `/courses/:course_id/assignments`): a dot in it means no route matches,
/// [`Fallback::NO_ROUTE`].
pub fn segment(raw: &str) -> Result<&str, Fallback> {
    if raw.contains('.') { Err(Fallback::NO_ROUTE) } else { Ok(raw) }
}

/// Rails' routing 404 ([`Fallback::NO_ROUTE`]) from a router-level handler
/// that found a bad segment before serving the request.
pub async fn no_route(app: &crate::AppState, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    crate::proxy::forward_parts(app, parts, body, Fallback::NO_ROUTE.0).await
}

/// The last segment of a `:id(.:format)` route, split as the router does.
/// More than one dot, or nothing on either side of it, matches no route.
pub fn split(raw: &str) -> Result<(&str, Format<'_>), Fallback> {
    match raw.split_once('.') {
        None => Ok((raw, Format::None)),
        Some((id, fmt)) if id.is_empty() || fmt.is_empty() || fmt.contains('.') => Err(Fallback::NO_ROUTE),
        // `xhtml` is `Mime::EXTENSION_LOOKUP`'s html too
        Some((id, fmt)) if mime_symbol(fmt) == "html" => Ok((id, Format::Html)),
        Some((id, fmt)) => Ok((id, Format::Other(fmt))),
    }
}

/// An `:id` segment before the last one on an `ApiRouteSet::V1` route:
/// `ID_REGEX` (`(?:[^/?.]|\.(?!json(?:\z|[/?])))+`) takes any dot but a
/// `.json` right before the `/`, which matches no route.
pub fn api_segment(raw: &str) -> Result<&str, Fallback> {
    if raw.is_empty() || raw.ends_with(".json") { Err(Fallback::NO_ROUTE) } else { Ok(raw) }
}

/// The last `:id` segment of an `ApiRouteSet::V1` route: a final `.json` is
/// the `(.:format)`, and any other dot stays in the id (`1.xml`,
/// `sis_course_id:a.b`). `1.json.json` matches no route (measured on Rails).
pub fn api_id(raw: &str) -> Result<&str, Fallback> {
    match raw.strip_suffix(".json").unwrap_or(raw) {
        id if id.is_empty() || id.ends_with(".json") => Err(Fallback::NO_ROUTE),
        id => Ok(id),
    }
}

/// [`split`] for an action whose HTML answer is ported: the id for no suffix
/// or `.html`, and `Fallback(other)` for any other format, which Rails
/// answers per action (a 406, a 400, a `MissingTemplate` 500, JSON).
/// A suffixed id that isn't numeric (`new.html`, `syllabus.html`) can name
/// a sibling route Rails matches first, so it gets `Fallback(other)` too.
pub fn html_id<'a>(raw: &'a str, other: &'static str) -> Result<&'a str, Fallback> {
    match split(raw)? {
        (id, Format::None) => Ok(id),
        (id, Format::Html) if numeric(id) => Ok(id),
        _ => Err(Fallback(other)),
    }
}

/// A plain or `shard~local` numeric id: no static route segment (`new`,
/// `syllabus`) looks like one, so a suffixed id that isn't numeric can name
/// a sibling route Rails matches first.
pub fn numeric(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit() || b == b'~')
}

/// `request.format.symbol` for a suffix: Rails' `Mime::EXTENSION_LOOKUP`
/// (with Canvas's registered types, dumped from the test server), and ""
/// for an extension no type claims (`Mime::NullType`).
pub fn mime_symbol(ext: &str) -> &'static str {
    match ext {
        "aac" => "m4a",
        "gz" => "gzip",
        "jpe" => "jpeg",
        "jpg" => "jpeg",
        "m4v" => "mp4",
        "mp1" => "mp3",
        "mp2" => "mp3",
        "mpe" => "mpeg",
        "mpg4" => "m4a",
        "mpg" => "mpeg",
        "oga" => "ogg",
        "opus" => "ogg",
        "pjpeg" => "jpeg",
        "spx" => "ogg",
        "tif" => "tiff",
        "txt" => "text",
        "xhtml" => "html",
        "yml" => "yaml",
        _ => MIME_SAME.iter().copied().find(|s| *s == ext).unwrap_or(""),
    }
}

/// Extensions whose symbol is the extension itself.
const MIME_SAME: &[&str] = &[
    "accountlookup", "atom", "bmp", "contextexternaltools", "css", "csv", "doc", "docx",
    "fbml", "gif", "gzip", "html", "ics", "jpeg", "js", "json",
    "jsonapi", "lineitem", "lineitemcontainer", "log", "m4a", "membershipcontainer", "mp3", "mp4",
    "mpeg", "multipart_form", "ogg", "otf", "pdf", "png", "ppt", "pptx",
    "ps", "publicjwks", "resultcontainer", "rss", "rtf", "score", "svg", "text",
    "tiff", "ttf", "url_encoded_form", "vcf", "vtt", "webm", "webp", "woff2",
    "woff", "xls", "xlsx", "xml", "yaml", "zip",
];

/// `Mime::SET` in registration order (Rails' types, then Canvas's
/// `config/initializers/mime_types.rb`), dumped from the test server:
/// (symbol, string, synonyms). `fbml` is an alias `Mime::Type.lookup` skips.
pub(super) const MIME_SET: &[(&str, &str, &[&str])] = &[
    ("html", "text/html", &["application/xhtml+xml"]),
    ("text", "text/plain", &[]),
    ("js", "text/javascript", &["application/javascript", "application/x-javascript"]),
    ("css", "text/css", &[]),
    ("ics", "text/calendar", &[]),
    ("csv", "text/csv", &[]),
    ("vcf", "text/vcard", &[]),
    ("vtt", "text/vtt", &["vtt"]),
    ("png", "image/png", &[]),
    ("jpeg", "image/jpeg", &[]),
    ("gif", "image/gif", &[]),
    ("bmp", "image/bmp", &[]),
    ("tiff", "image/tiff", &[]),
    ("svg", "image/svg+xml", &[]),
    ("webp", "image/webp", &[]),
    ("mpeg", "video/mpeg", &[]),
    ("mp3", "audio/mpeg", &[]),
    ("ogg", "audio/ogg", &[]),
    ("m4a", "audio/aac", &["audio/mp4"]),
    ("webm", "video/webm", &[]),
    ("mp4", "video/mp4", &[]),
    ("otf", "font/otf", &[]),
    ("ttf", "font/ttf", &[]),
    ("woff", "font/woff", &[]),
    ("woff2", "font/woff2", &[]),
    ("xml", "application/xml", &["text/xml", "application/x-xml"]),
    ("rss", "application/rss+xml", &[]),
    ("atom", "application/atom+xml", &[]),
    ("yaml", "application/x-yaml", &["text/yaml"]),
    ("multipart_form", "multipart/form-data", &[]),
    ("url_encoded_form", "application/x-www-form-urlencoded", &[]),
    ("json", "application/json", &["text/x-json", "application/jsonrequest", "application/problem+json"]),
    ("pdf", "application/pdf", &[]),
    ("zip", "application/zip", &[]),
    ("gzip", "application/gzip", &["application/x-gzip"]),
    ("doc", "application/msword", &[]),
    ("ppt", "application/vnd.ms-powerpoint", &[]),
    ("xls", "application/vnd.ms-excel", &[]),
    ("ps", "application/postscript", &[]),
    ("rtf", "application/rtf", &[]),
    ("log", "text/plaintext", &[]),
    ("jsonapi", "application/vnd.api+json", &[]),
    ("accountlookup", "application/vnd.canvas.accountlookup+json", &[]),
    ("contextexternaltools", "application/vnd.canvas.contextexternaltools+json", &[]),
    ("lineitem", "application/vnd.ims.lis.v2.lineitem+json", &[]),
    ("lineitemcontainer", "application/vnd.ims.lis.v2.lineitemcontainer+json", &[]),
    ("publicjwks", "application/vnd.ims.lis.v2.publicjwk+json", &[]),
    ("resultcontainer", "application/vnd.ims.lis.v2.resultcontainer+json", &[]),
    ("score", "application/vnd.ims.lis.v1.score+json", &[]),
    ("membershipcontainer", "application/vnd.ims.lti-nrps.v2.membershipcontainer+json", &[]),
    ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", &[]),
    ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation", &[]),
    ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", &[]),
    ("fbml", "text/html", &[]),
];

/// `Mime::ALL`'s string.
const ALL: &str = "*/*";

/// `Mime::Type.lookup(string)`'s symbol: `LOOKUP` by the exact string, else
/// by the string before its first `;`; `None` for an unregistered type
/// (`Type.new(string)`, which `formats` drops). `*/*` reads as itself.
fn mime_lookup(string: &str) -> Option<&'static str> {
    let find = |s: &str| {
        MIME_SET
            .iter()
            .filter(|(sym, ..)| *sym != "fbml")
            .find(|(_, st, syn)| *st == s || syn.contains(&s))
            .map(|(sym, ..)| *sym)
    };
    if string == ALL {
        return Some(ALL);
    }
    find(string).or_else(|| find(string.split(';').next().unwrap_or("").trim_end()))
}

/// `parse_trailing_star`: `text/*` or `application/*` (only the start of the
/// header matters) is every type in `Mime::SET` whose string or a synonym
/// contains `text` or `application` (`Type#match?`), in `SET` order.
fn trailing_star(header: &str) -> Option<Vec<&'static str>> {
    let kind = ["text", "application"].into_iter().find(|k| {
        header.strip_prefix(k).is_some_and(|rest| rest.starts_with("/*"))
    })?;
    Some(
        MIME_SET
            .iter()
            .filter(|(_, st, syn)| st.contains(kind) || syn.iter().any(|s| s.contains(kind)))
            .map(|(_, st, _)| *st)
            .collect(),
    )
}

/// `PARAMETER_SEPARATOR_REGEXP = /;\s*q="?/`: where the q-parameter starts,
/// and the end of the separator.
fn q_separator(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    (0..b.len()).filter(|&i| b[i] == b';').find_map(|i| {
        let mut j = i + 1;
        while j < b.len() && (b[j] as char).is_ascii_whitespace() {
            j += 1;
        }
        (b.get(j) == Some(&b'q') && b.get(j + 1) == Some(&b'=')).then(|| {
            let end = if b.get(j + 2) == Some(&b'"') { j + 3 } else { j + 2 };
            (i, end)
        })
    })
}

/// `String#to_f`: the leading decimal number, 0.0 for none.
pub(crate) fn ruby_to_f(s: &str) -> f64 {
    let s = s.trim_start();
    let mut end = 0;
    let b = s.as_bytes();
    if matches!(b.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let digits = |from: usize| (from..b.len()).take_while(|&i| b[i].is_ascii_digit()).count();
    let int = digits(end);
    end += int;
    if b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end += 1 + digits(end + 1);
    }
    if int == 0 && !s[..end].contains(|c: char| c.is_ascii_digit()) {
        return 0.0;
    }
    s[..end].parse().unwrap_or(0.0)
}

/// `Mime::Type.parse(accept)` as type strings (registered or not, before
/// `formats` drops the unregistered ones), with `AcceptList.sort!`'s q
/// ordering and its `text/xml` and `+xml` reshuffles.
fn mime_parse(accept: &str) -> Vec<String> {
    if !accept.contains(',') {
        let head = match q_separator(accept) {
            Some((i, _)) => accept[..i].trim(),
            None => accept,
        };
        if head.trim().is_empty() {
            return vec![];
        }
        return match trailing_star(head) {
            Some(list) => list.into_iter().map(str::to_string).collect(),
            None => vec![head.to_string()],
        };
    }
    // (index, name, q * 100)
    let mut list: Vec<(usize, String, i64)> = Vec::new();
    // `ACCEPT_HEADER_REGEXP = /[^,\s"](?:[^,"]|"[^"]*")*/`
    let b = accept.as_bytes();
    let mut i = 0;
    let mut pieces: Vec<&str> = Vec::new();
    while i < b.len() {
        if b[i] == b',' || b[i] == b'"' || (b[i] as char).is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < b.len() && b[i] != b',' {
            if b[i] == b'"' {
                match accept[i + 1..].find('"') {
                    Some(close) => i += close + 2,
                    None => break,
                }
            } else {
                i += 1;
            }
        }
        pieces.push(&accept[start..i]);
    }
    for header in pieces {
        let (params, q) = match q_separator(header) {
            Some((at, end)) => (&header[..at], Some(&header[end..])),
            None => (header, None),
        };
        let params = params.trim();
        if params.is_empty() {
            continue;
        }
        let names: Vec<String> = match trailing_star(params) {
            Some(list) => list.into_iter().map(str::to_string).collect(),
            None => vec![params.to_string()],
        };
        for name in names {
            // `q ||= 0.0 if name == "*/*"`; `((q || 1.0).to_f * 100).to_i`
            let qv = match q {
                Some(q) => ruby_to_f(q.split(';').next().unwrap_or(q)),
                None if name == ALL => 0.0,
                None => 1.0,
            };
            let index = list.len();
            list.push((index, name, (qv * 100.0) as i64));
        }
    }
    list.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    let pos = |list: &[(usize, String, i64)], n: &str| list.iter().position(|x| x.1 == n);
    let (text_xml, mut app_xml) = (pos(&list, "text/xml"), pos(&list, "application/xml"));
    match (text_xml, app_xml) {
        (Some(mut t), Some(mut a)) => {
            list[a].2 = list[t].2.max(list[a].2);
            if a > t {
                list.swap(a, t);
                std::mem::swap(&mut a, &mut t);
            }
            list.remove(t);
            app_xml = Some(a);
        }
        (Some(t), None) => list[t].1 = "application/xml".to_string(),
        _ => {}
    }
    if let Some(mut a) = app_xml {
        let q = list[a].2;
        let mut idx = a;
        while idx < list.len() {
            if list[idx].2 < q {
                break;
            }
            if list[idx].1.ends_with("+xml") {
                list.swap(a, idx);
                a = idx;
            }
            idx += 1;
        }
    }
    list.into_iter().map(|x| x.1).collect()
}

/// MimeNegotiation#formats before an action chooses a response type.
pub(crate) fn request_formats(headers: &HeaderMap, path: Format<'_>) -> Vec<&'static str> {
    match path {
        Format::Html => vec!["html"],
        Format::Other(ext) => match mime_symbol(ext) {
            "" => vec![],
            sym => vec![sym],
        },
        Format::None => {
            let xhr = headers
                .get("x-requested-with")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
            match negotiated_accept(headers).filter(|a| !a.trim().is_empty()) {
                Some(accept) => {
                    let mut seen: Vec<&'static str> = Vec::new();
                    for name in mime_parse(accept) {
                        if let Some(sym) = mime_lookup(&name) {
                            if !seen.contains(&sym) {
                                seen.push(sym);
                            }
                        }
                    }
                    seen
                }
                None if xhr => vec!["js"],
                None => vec!["html"],
            }
        }
    }
}

/// `respond_to` choosing among `order` (Mime symbols, in the order the
/// action declares them): `request.formats` (the path's `format`, else a
/// valid `Accept`, else `js` for an XHR, else `html`) and `negotiate_mime`.
/// `None` is `ActionController::UnknownFormat`.
pub fn negotiate(headers: &HeaderMap, path: Format<'_>, order: &[&'static str]) -> Option<&'static str> {
    let formats = request_formats(headers, path);
    for priority in formats {
        if priority == ALL {
            return order.first().copied();
        }
        if let Some(hit) = order.iter().find(|o| **o == priority) {
            return Some(hit);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_the_router() {
        assert_eq!(split("12").unwrap(), ("12", Format::None));
        assert_eq!(split("12.html").unwrap(), ("12", Format::Html));
        assert_eq!(split("12.xml").unwrap(), ("12", Format::Other("xml")));
        assert_eq!(split("12.json").unwrap(), ("12", Format::Other("json")));
        assert_eq!(split("12.xhtml").unwrap(), ("12", Format::Html));
        assert_eq!(split("sis_course_id:abc.foo").unwrap(), ("sis_course_id:abc", Format::Other("foo")));
        for bad in ["12.", ".json", "12.a.b", "."] {
            assert_eq!(split(bad).unwrap_err().0, Fallback::NO_ROUTE.0, "{bad}");
        }
        assert_eq!(segment("12").unwrap(), "12");
        assert_eq!(segment("12.html").unwrap_err().0, Fallback::NO_ROUTE.0);
        assert_eq!(html_id("12.html", "x").unwrap(), "12");
        assert_eq!(html_id("12.xml", "x").unwrap_err().0, "x");
        assert_eq!(html_id("12.x.y", "x").unwrap_err().0, Fallback::NO_ROUTE.0);
        assert_eq!(html_id("new.html", "x").unwrap_err().0, "x");
        assert_eq!(html_id("new", "x").unwrap(), "new");
        assert_eq!(mime_symbol("xml"), "xml");
        assert_eq!(mime_symbol("txt"), "text");
        assert_eq!(mime_symbol("foo"), "");
    }

    #[test]
    fn negotiates_like_respond_to() {
        let h = |accept: Option<&str>, xhr: bool| {
            let mut m = HeaderMap::new();
            if let Some(a) = accept {
                m.insert(axum::http::header::ACCEPT, a.parse().unwrap());
            }
            if xhr {
                m.insert("x-requested-with", "XMLHttpRequest".parse().unwrap());
            }
            m
        };
        let o = &["ics", "atom"];
        let n = |accept, xhr| negotiate(&h(accept, xhr), Format::None, o);
        assert_eq!(n(Some("*/*"), false), Some("ics"));
        assert_eq!(n(None, false), None);
        assert_eq!(n(None, true), None);
        assert_eq!(n(Some("text/html,application/xhtml+xml,*/*;q=0.8"), false), None);
        assert_eq!(n(Some("application/atom+xml"), false), Some("atom"));
        assert_eq!(n(Some("text/calendar; charset=utf-8"), false), Some("ics"));
        assert_eq!(n(Some("application/json"), false), None);
        assert_eq!(n(Some("text/html, application/atom+xml"), false), Some("atom"));
        assert_eq!(n(Some("text/calendar;q=0.5, application/atom+xml"), false), Some("atom"));
        assert_eq!(n(Some("application/xml, text/calendar, application/atom+xml"), false), Some("atom"));
        assert_eq!(n(Some("text/*"), false), Some("ics"));
        assert_eq!(n(Some("application/*"), false), Some("atom"));
        assert_eq!(n(Some("application/*, text/calendar"), false), Some("atom"));
        assert_eq!(n(Some("application/json, */*"), false), None);
        assert_eq!(n(Some("application/json, text/plain"), false), None);
        assert_eq!(n(Some("text/xml, text/calendar"), false), Some("ics"));
        assert_eq!(n(Some("image/*, */*;q=0.1"), false), None);
        assert_eq!(n(Some("*/*;q=0.5, application/atom+xml;q=0.4"), false), Some("ics"));
        assert_eq!(negotiate(&h(None, false), Format::Other("ics"), o), Some("ics"));
        assert_eq!(negotiate(&h(None, false), Format::Other("ICS"), o), None);
        assert_eq!(negotiate(&h(Some("*/*"), false), Format::Other("json"), o), None);
        assert_eq!(negotiate(&h(Some("*/*"), false), Format::Html, o), None);
    }

    #[test]
    fn splits_like_api_route_set() {
        for (raw, id) in [("1", "1"), ("1.json", "1"), ("1.xml", "1.xml"), ("1.", "1."), ("sis_course_id:a.b.json", "sis_course_id:a.b")] {
            assert_eq!(api_id(raw).unwrap(), id, "{raw}");
        }
        for bad in [".json", "1.json.json"] {
            assert_eq!(api_id(bad).unwrap_err().0, Fallback::NO_ROUTE.0, "{bad}");
        }
        for ok in ["1", "1.xml", "1.json.x", "1."] {
            assert_eq!(api_segment(ok).unwrap(), ok);
        }
        for bad in ["1.json", "1.json.json", ".json"] {
            assert_eq!(api_segment(bad).unwrap_err().0, Fallback::NO_ROUTE.0, "{bad}");
        }
    }
}

/// `BROWSER_LIKE_ACCEPTS = /,\s*\*\/\*|\*\/\*\s*,/`: `*/*` beside
/// another type.
pub fn browser_like_accept(accept: &str) -> bool {
    let b = accept.as_bytes();
    accept.match_indices("*/*").any(|(i, _)| {
        let before = b[..i].iter().rev().find(|c| !c.is_ascii_whitespace());
        let after = b[i + 3..].iter().find(|c| !c.is_ascii_whitespace());
        before == Some(&b',') || after == Some(&b',')
    })
}

/// The `Accept` Rails negotiates a format with (`MimeNegotiation#formats`,
/// `valid_accept_header`): an XHR's, or one that isn't browser-like. A
/// browser's `Accept` is ignored, so the format comes from the path's
/// extension, else HTML.
pub fn negotiated_accept(headers: &HeaderMap) -> Option<&str> {
    let accept = headers.get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok())?;
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    (xhr || !browser_like_accept(accept)).then_some(accept)
}
