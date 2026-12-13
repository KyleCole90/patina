//! `render json:` for the API: `json_cast` (string ids), then
//! `ActiveSupport::JSON.encode` with HTML-entity escaping
//! (`application_controller.rb` `render`, `config/initializers/json.rb`).

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;

pub const CONTENT_TYPE: &str = "application/json; charset=utf-8";

/// How this request wants JSON written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Encoding {
    /// `Accept` includes `application/json+canvas-string-ids` (`stringify_json_ids?`).
    pub string_ids: bool,
}

impl Encoding {
    pub fn from_headers(headers: &HeaderMap) -> Encoding {
        Encoding {
            string_ids: headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.contains("application/json+canvas-string-ids")),
        }
    }

    /// The body as Rails writes it.
    pub fn encode(self, mut value: Value) -> String {
        if self.string_ids {
            stringify_ids(&mut value);
        }
        escape_html_entities(&value.to_string())
    }

    pub fn render(self, status: StatusCode, value: Value) -> Response {
        let mut res = (status, self.encode(value)).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT_TYPE));
        res
    }
}

/// `StringifyIds.recursively_stringify_ids`: integers under `id`/`*_id` keys
/// and in arrays under `ids`/`*_ids` keys become strings, at any depth.
pub fn stringify_ids(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                let k = key.to_ascii_lowercase();
                if k == "id" || k.ends_with("_id") {
                    if v.is_i64() || v.is_u64() {
                        *v = Value::String(v.to_string());
                    }
                } else if k == "ids" || k.ends_with("_ids") {
                    if let Value::Array(items) = v {
                        for item in items.iter_mut().filter(|i| i.is_i64() || i.is_u64()) {
                            *item = Value::String(item.to_string());
                        }
                    }
                }
                if v.is_object() || v.is_array() {
                    stringify_ids(v);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(stringify_ids),
        _ => {}
    }
}

/// `escape_html_entities_in_json`: `<`, `>`, `&`, U+2028 and U+2029 become
/// `\uXXXX`. None of them is JSON syntax, so escaping the encoded text is
/// the same as escaping each string.
pub(crate) fn escape_html_entities(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// A time as API JSON writes it: UTC, whole seconds (`time_precision = 0`).
pub fn time(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn date(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// JSON.parse on the raw body (independent of ActionDispatch parameters).
/// Oj's compatibility parser supplies the cause recorded by Rails for
/// malformed request bodies. EOF points at the final byte already read.
/// How deeply `body`'s arrays and objects nest, strings skipped.
pub(crate) fn nesting(body: &[u8]) -> usize {
    let (mut depth, mut max, mut in_str, mut escaped) = (0usize, 0, false, false);
    for &b in body {
        if in_str {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'[' | b'{' => {
                depth += 1;
                max = max.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

pub(crate) fn ruby_parse(body: &[u8]) -> Result<serde_json::Value, crate::after_write::RubyError> {
    serde_json::from_slice(body).map_err(|err| {
        let json_error = |message| crate::after_write::RubyError { class: "JSON::ParserError", message };
        if body.is_empty() {
            return json_error("An empty string is not a valid JSON string.".into());
        }
        let text = String::from_utf8_lossy(body);
        let line = err.line();
        let mut col = err.column().max(1);
        let trimmed = text.trim_start();
        let mut after = "";
        let (what, code) = if err.to_string().starts_with("trailing characters") {
            col = text.lines().nth(line.saturating_sub(1)).unwrap_or_default().get(..col-1)
                .unwrap_or_default().trim_end().len() + 1;
            ("unexpected characters after the JSON document", 870)
        } else if !trimmed.starts_with(['{', '[', '"', '-']) && !trimmed.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            col = 1;
            ("Empty input", 1239)
        } else if err.to_string().starts_with("key must be a string") {
            ("unexpected character", 931)
        } else {
            if trimmed.starts_with('[') {
                after = "[0]";
            } else if let Some((prefix, _)) = text.rsplit_once(':') {
                after = prefix.trim_end().trim_end_matches('"').rsplit('"').next().unwrap_or_default();
            }
            if trimmed.ends_with('}') && trimmed.trim_end_matches('}').trim_end().ends_with(':') {
                ("expected hash value, not a hash close", 810)
            } else {
                ("unexpected character", 863)
            }
        };
        json_error(format!("{what} (after {after}) at line {line}, column {col} [parse.c:{code}] in '{text}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_like_active_support() {
        // from `ActiveSupport::JSON.encode` in the test env
        let v = json!({"a": "</a> & \u{2028} / é \u{1} \" \t", "f": 1.0, "n": null});
        assert_eq!(
            Encoding::default().encode(v),
            r#"{"a":"\u003c/a\u003e \u0026 \u2028 / é \u0001 \" \t","f":1.0,"n":null}"#
        );
        let t = DateTime::parse_from_rfc3339("2025-01-02T03:04:05.6Z").unwrap();
        assert_eq!(time(t.with_timezone(&Utc)), "2025-01-02T03:04:05Z");
    }

    #[test]
    fn stringifies_ids_like_rails() {
        // `StringifyIds.recursively_stringify_ids` on the same hash
        let v = json!({"id": 1, "x_ids": [1, 2], "nested": [{"user_id": 3}], "identity": 4, "ID": 5});
        let enc = Encoding { string_ids: true };
        assert_eq!(
            enc.encode(v),
            r#"{"id":"1","x_ids":["1","2"],"nested":[{"user_id":"3"}],"identity":4,"ID":"5"}"#
        );
    }
}

/// Canvas's Oj float encoding (16 significant digits, with the
/// shortest decimal representation for some rounding boundaries).
pub(crate) fn oj_round(d: f64) -> f64 {
    if !d.is_finite() || d.fract() == 0.0 {
        return d;
    }
    let sci = format!("{d:.15e}");
    let Some((mant, exp)) = sci.split_once('e') else {
        return d;
    };
    let exp: i32 = exp.parse().unwrap_or(0);
    let g = if !(-4..16).contains(&exp) {
        let m = mant.trim_end_matches('0').trim_end_matches('.');
        format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    } else {
        let fixed = format!("{d:.*}", (15 - exp) as usize);
        fixed.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    if g.len() >= 17 && (g.ends_with("0001") || g.ends_with("9999")) {
        return d;
    }
    sci.parse().unwrap_or(d)
}
