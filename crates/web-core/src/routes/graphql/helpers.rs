//! The part of `routes::graphql::helpers` other areas use; the rest is in
//! rust/crates/web-graphql/src/routes/graphql/helpers.rs.

use base64::Engine as _;
use chrono::NaiveDateTime;
use serde_json::Value;

tokio::task_local! {
    /// The request's `Time.zone` (`set_time_zone`), which every time a
    /// resolver loads is in.
    pub static TIME_ZONE: crate::routes::calendar::tz::CalTz;
}

/// `Types::DateTimeType.coerce_input`: a date or offset-less time is local
/// to the request. Variable validation runs before the request zone is set.
pub fn date_time_input(value: Option<&Value>) -> Option<NaiveDateTime> {
    let raw = value?.as_str()?;
    TIME_ZONE
        .try_with(|zone| crate::time_parse::zone_iso8601(zone, raw))
        .unwrap_or_else(|_| crate::time_parse::zone_iso8601(&crate::routes::calendar::tz::CalTz::utc(), raw))
}

/// A UTC `NaiveDateTime` as `Types::DateTimeType.coerce_result`
/// (`time.iso8601`) prints it: in `Time.zone`, `Z` only for UTC (and
/// outside a request).
pub fn iso8601(dt: impl Into<crate::time_parse::WideTime>) -> String {
    let dt = dt.into();
    TIME_ZONE
        .try_with(|zone| crate::time_parse::wide_oj_time(zone, dt))
        .unwrap_or_else(|_| dt.utc_iso())
}

pub fn opt_iso8601(dt: Option<impl Into<crate::time_parse::WideTime>>) -> Value {
    match dt {
        Some(t) => Value::String(iso8601(t)),
        None => Value::Null,
    }
}

/// A list variable's items. graphql-ruby's `ensure_array` takes one value
/// as a list of one; null is no list.
pub fn list_items(v: Option<&Value>) -> &[Value] {
    match v {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        Some(v) => std::slice::from_ref(v),
    }
}
