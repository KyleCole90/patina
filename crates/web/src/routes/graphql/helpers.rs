//! Shared GraphQL helpers matching `graphql-ruby` 2.5.23 / `CanvasSchema`:
//! - Relay Global IDs (`GraphQL::Schema::UniqueWithinType` = Base64 standard `"{Type}-{id}"`)
//! - Relay Connection cursors (`GraphQL::Schema::Base64Encoder` = Base64 urlsafe no-pad 1-based index)
//! - Connection slicing (`ArrayConnection` / `ActiveRecordRelationConnection` semantics)
//! - Execution error and mutation validation error JSON shapes
//! - ISO8601 `DateTime` formatting (`Types::DateTimeType`)

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

/// `GraphQLTuning` defaults from `lib/canvas/plugins/default_plugins.rb`.
pub const DEFAULT_PAGE_SIZE: usize = 20;
pub const DEFAULT_MAX_PAGE_SIZE: usize = 100;

/// `GraphQL::Schema::UniqueWithinType.encode(type_name, id)`.
pub fn encode_relay_id(type_name: &str, id: impl std::fmt::Display) -> String {
    STANDARD.encode(format!("{type_name}-{id}"))
}

/// `GraphQL::Schema::UniqueWithinType.decode(relay_id)`.
pub fn decode_relay_id(relay_id: &str) -> Option<(String, String)> {
    let bytes = STANDARD.decode(relay_id).ok()?;
    let decoded = String::from_utf8(bytes).ok()?;
    let (ty, id) = decoded.split_once('-')?;
    Some((ty.to_string(), id.to_string()))
}

/// `GraphQLHelpers.parse_relay_or_legacy_id(raw, expected_type)`.
/// Accepts all-ASCII-digit legacy IDs or a Relay global ID of `expected_type`.
pub fn parse_relay_or_legacy_id(raw: &str, expected_type: &str) -> Result<i64, String> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        return raw
            .parse::<i64>()
            .map_err(|_| format!("expected an id for {expected_type}"));
    }
    match decode_relay_id(raw) {
        Some((ty, id)) if ty == expected_type && !id.is_empty() => id
            .parse::<i64>()
            .map_err(|_| format!("expected an id for {expected_type}")),
        _ => Err(format!("expected an id for {expected_type}")),
    }
}

/// `GraphQL::Schema::Base64Encoder.encode((idx + 1).to_s)` (1-based index).
pub fn encode_cursor(one_based_idx: usize) -> String {
    URL_SAFE_NO_PAD.encode(one_based_idx.to_string())
}

/// Decodes a 1-based cursor produced by `graphql-ruby`'s `Base64Encoder`.
pub fn decode_cursor(cursor: &str) -> Option<usize> {
    let trimmed = cursor.trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| STANDARD.decode(cursor))
        .ok()?;
    let s = std::str::from_utf8(&bytes).ok()?;
    let n: usize = s.parse().ok()?;
    (n >= 1).then_some(n)
}

/// Result of slicing a full item list with `graphql-ruby` `ArrayConnection` semantics.
pub struct ConnectionSlice<'a, T> {
    /// `(one_based_index, &item)` pairs in order.
    pub edges: Vec<(usize, &'a T)>,
    pub has_next_page: bool,
    pub has_previous_page: bool,
    pub start_cursor: Option<String>,
    pub end_cursor: Option<String>,
}

/// Slices `items` matching `GraphQL::Pagination::ArrayConnection` with
/// `default_page_size` and `max_page_size` (Canvas `GraphQLTuning`).
pub fn paginate_connection<'a, T>(
    items: &'a [T],
    first: Option<i64>,
    after: Option<&str>,
    last: Option<i64>,
    before: Option<&str>,
    max_page_size: usize,
) -> ConnectionSlice<'a, T> {
    let total = items.len();
    // 0-based inclusive start, exclusive end within `items`.
    let mut start: usize = 0;
    let mut end: usize = total;

    let mut had_after = false;
    if let Some(a) = after.filter(|s| !s.is_empty()) {
        if let Some(pos) = decode_cursor(a) {
            had_after = true;
            start = pos.min(total);
        }
    }
    let mut had_before = false;
    if let Some(b) = before.filter(|s| !s.is_empty()) {
        if let Some(pos) = decode_cursor(b) {
            had_before = true;
            // `before` cursor is 1-based index of the item to stop BEFORE.
            end = pos.saturating_sub(1).min(total);
        }
    }
    if start > end {
        start = end;
    }

    let before_slice_start = start;
    let before_slice_end = end;

    let effective_first = first.map(|f| (f.max(0) as usize).min(max_page_size));
    let effective_last = last.map(|l| (l.max(0) as usize).min(max_page_size));

    let (page_start, page_end) = match (effective_first, effective_last) {
        (Some(f), None) => (start, (start + f).min(end)),
        (None, Some(l)) => (end.saturating_sub(l).max(start), end),
        (Some(f), Some(l)) => {
            let e = (start + f).min(end);
            (e.saturating_sub(l).max(start), e)
        }
        (None, None) => {
            // `default_page_size` applies when neither `first` nor `last` is provided.
            (start, (start + DEFAULT_PAGE_SIZE.min(max_page_size)).min(end))
        }
    };

    let has_next_page = if effective_first.is_some() || effective_last.is_none() {
        page_end < before_slice_end
    } else {
        had_before && before_slice_end < total
    };
    let has_previous_page = if effective_last.is_some() {
        page_start > before_slice_start
    } else {
        had_after && before_slice_start > 0
    };

    let edges: Vec<(usize, &'a T)> = items[page_start..page_end]
        .iter()
        .enumerate()
        .map(|(offset, item)| (page_start + offset + 1, item))
        .collect();
    let start_cursor = edges.first().map(|(idx, _)| encode_cursor(*idx));
    let end_cursor = edges.last().map(|(idx, _)| encode_cursor(*idx));

    ConnectionSlice {
        edges,
        has_next_page,
        has_previous_page,
        start_cursor,
        end_cursor,
    }
}

/// Formats a UTC `NaiveDateTime` like `Types::DateTimeType.coerce_result` (`time.iso8601`).
pub fn iso8601_utc(dt: NaiveDateTime) -> String {
    dt.and_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn opt_iso8601_utc(dt: Option<NaiveDateTime>) -> Value {
    match dt {
        Some(t) => Value::String(iso8601_utc(t)),
        None => Value::Null,
    }
}

/// Wraps a `data` object in `{"data": ...}`.
pub fn data_response(data: Map<String, Value>) -> Value {
    let mut root = Map::new();
    root.insert("data".into(), Value::Object(data));
    Value::Object(root)
}

/// Formats a `graphql-ruby` top-level execution error with `data`.
pub fn execution_error_response(
    message: &str,
    line: usize,
    column: usize,
    path: &[&str],
    data: Map<String, Value>,
) -> Value {
    let mut root = Map::new();
    let mut err = Map::new();
    err.insert("message".into(), Value::String(message.to_string()));
    err.insert(
        "locations".into(),
        json!([{ "line": line, "column": column }]),
    );
    err.insert(
        "path".into(),
        Value::Array(path.iter().map(|s| Value::String((*s).to_string())).collect()),
    );
    root.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    root.insert("data".into(), Value::Object(data));
    Value::Object(root)
}

/// Helper to read a string variable (also accepting JSON integers coerced to GraphQL `ID`).
pub fn var_id(vars: &Map<String, Value>, key: &str) -> Option<String> {
    match vars.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn var_str<'a>(vars: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    vars.get(key).and_then(|v| v.as_str())
}

pub fn var_i64(vars: &Map<String, Value>, key: &str) -> Option<i64> {
    vars.get(key).and_then(|v| v.as_i64())
}

#[allow(dead_code)]
pub fn var_bool(vars: &Map<String, Value>, key: &str) -> Option<bool> {
    vars.get(key).and_then(|v| v.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_ids_match_graphql_ruby() {
        assert_eq!(encode_relay_id("Course", 123), "Q291cnNlLTEyMw==");
        assert_eq!(encode_relay_id("Module", 456), "TW9kdWxlLTQ1Ng==");
        assert_eq!(encode_relay_id("ModuleItem", 789), "TW9kdWxlSXRlbS03ODk=");
        assert_eq!(
            decode_relay_id("Q291cnNlLTEyMw=="),
            Some(("Course".into(), "123".into()))
        );
        assert_eq!(parse_relay_or_legacy_id("123", "Course"), Ok(123));
        assert_eq!(
            parse_relay_or_legacy_id("Q291cnNlLTEyMw==", "Course"),
            Ok(123)
        );
        assert!(parse_relay_or_legacy_id("TW9kdWxlLTQ1Ng==", "Course").is_err());
    }

    #[test]
    fn cursors_and_pagination_match_graphql_ruby() {
        assert_eq!(encode_cursor(1), "MQ");
        assert_eq!(encode_cursor(2), "Mg");
        assert_eq!(encode_cursor(3), "Mw");
        assert_eq!(decode_cursor("MQ"), Some(1));
        assert_eq!(decode_cursor("Mg"), Some(2));

        let items = vec![10, 20, 30];
        let p = paginate_connection(&items, Some(2), None, None, None, 100);
        assert_eq!(p.edges, vec![(1, &10), (2, &20)]);
        assert!(p.has_next_page);
        assert!(!p.has_previous_page);
        assert_eq!(p.start_cursor.as_deref(), Some("MQ"));
        assert_eq!(p.end_cursor.as_deref(), Some("Mg"));

        let p2 = paginate_connection(&items, Some(2), Some("Mg"), None, None, 100);
        assert_eq!(p2.edges, vec![(3, &30)]);
        assert!(!p2.has_next_page);
        assert!(p2.has_previous_page);
        assert_eq!(p2.start_cursor.as_deref(), Some("Mw"));
        assert_eq!(p2.end_cursor.as_deref(), Some("Mw"));

        let p0 = paginate_connection(&items, Some(0), None, None, None, 100);
        assert!(p0.edges.is_empty());
        assert!(p0.has_next_page);
        assert_eq!(p0.end_cursor, None);
    }
}
