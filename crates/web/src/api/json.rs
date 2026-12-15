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
        let refusal = super::locale::Refusal::from_json(status, &value, self);
        let mut res = (status, self.encode(value)).into_response();
        if let Some(refusal) = refusal {
            res.extensions_mut().insert(refusal);
        }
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

/// `JSON.parse` on a raw body, as Oj's json-gem mimic answers it. Nesting
/// near Ruby's stack limit answers as the code walking it would overflow.
pub(crate) fn ruby_parse(body: &[u8]) -> Result<serde_json::Value, crate::after_write::RubyError> {
    use crate::after_write::RubyError;
    match super::oj::parse(body) {
        Ok(parsed) if parsed.too_deep => {
            Err(RubyError { class: "SystemStackError", message: "stack level too deep".into() })
        }
        Ok(parsed) => Ok(parsed.value.to_json()),
        Err(e) => Err(RubyError { class: e.class, message: e.message }),
    }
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
