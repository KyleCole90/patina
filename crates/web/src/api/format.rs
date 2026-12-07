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
