//! Rails' `redirect_to` response: 302, a `Location` header, and the small
//! HTML body ActionDispatch writes. Use this instead of formatting the body
//! by hand: Rails escapes the URL in the body (`ERB::Util.unwrapped_html_escape`),
//! and an unescaped user-influenced URL there is an XSS.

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
    let body = format!(
        "<html><body>You are being <a href=\"{}\">redirected</a>.</body></html>",
        html_escape(location)
    );
    let mut res = (StatusCode::FOUND, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::LOCATION, loc);
    res
}

#[cfg(test)]
mod tests {
    #[test]
    fn escapes_the_body_like_rails() {
        let res = super::found("/x?a=1&b=\"><script>");
        assert_eq!(res.status(), 302);
        assert_eq!(super::html_escape("a&b<\"'>"), "a&amp;b&lt;&quot;&#39;&gt;");
    }
}
