//! Rails' `redirect_to` response: 302, a `Location` header and, in Rails 8
//! (actionpack 8.0.5 `redirecting.rb`: `self.response_body = ""`), an empty
//! body. Use this instead of building redirects by hand: the old Rails body
//! (`You are being <a href=...>`) is gone, and formatting it with an
//! unescaped URL was an XSS.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

/// `ERB::Util.unwrapped_html_escape`: `& < > " '`.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `redirect_to location` (302). A location that isn't a valid header value
/// is a bug in the caller, so it gets a 500 rather than a body with no
/// `Location`.
pub fn found(location: &str) -> Response {
    let Ok(loc) = HeaderValue::from_str(location) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut res = (StatusCode::FOUND, "").into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::LOCATION, loc);
    res
}

/// `redirect_back_or_to(fallback)`'s target: the `Referer` (other hosts
/// allowed, as Canvas leaves `raise_on_open_redirects` off), else
/// `fallback`. A relative referer gets the request's origin, as
/// `redirect_to` gives a String; `None` for an empty one or a header that
/// isn't text, which the port doesn't model.
pub fn back_or(headers: &axum::http::HeaderMap, origin: &str, fallback: String) -> Option<String> {
    match headers.get(header::REFERER) {
        None => Some(fallback),
        Some(v) => {
            let r = v.to_str().ok().filter(|r| !r.is_empty())?;
            Some(location(origin, r))
        }
    }
}

/// `redirect_to` a String: one with a scheme (or `//`) as is, anything
/// else appended to `request.protocol + request.host_with_port`.
pub fn location(origin: &str, url: &str) -> String {
    let b = url.as_bytes();
    let scheme_len = b.iter().take_while(|c| c.is_ascii_alphanumeric() || b"+-.".contains(c)).count();
    let has_scheme = b.first().is_some_and(u8::is_ascii_alphabetic) && b.get(scheme_len) == Some(&b':');
    if has_scheme || url.starts_with("//") { url.to_string() } else { format!("{origin}{url}") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn redirects_with_an_empty_body_like_rails_8() {
        let res = super::found("/x?a=1&b=\"><script>");
        assert_eq!(res.status(), 302);
        assert_eq!(res.headers()["location"], "/x?a=1&b=\"><script>");
        assert_eq!(super::html_escape("a&b<\"'>"), "a&amp;b&lt;&quot;&#39;&gt;");
    }
}
