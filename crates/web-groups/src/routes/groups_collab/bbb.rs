//! `BigBlueButtonConference.send_request`: a signed GET to the BigBlueButton
//! API through `CanvasHttp` inside `Canvas.timeout_protection`, `nil`
//! unless it answers 2xx with `returncode` SUCCESS. The port makes the same
//! call; an answer Rails would parse goes to Rails (a GET, before any write).

pub use canvas_web_core::routes::groups_collab::bbb::*;

use canvas_core::yaml::RubyValue;
use serde_json::Value;

/// An `xml_to_value` result as the Ruby value saved into settings: hashes
/// keyed by symbols.
pub(super) fn xml_value_to_ruby(v: &Value) -> RubyValue {
    match v {
        Value::String(s) => RubyValue::Str(s.clone()),
        Value::Array(a) => RubyValue::Array(a.iter().map(xml_value_to_ruby).collect()),
        Value::Object(m) => RubyValue::Hash(m.iter().map(|(k, v)| (RubyValue::Symbol(k.clone()), xml_value_to_ruby(v))).collect()),
        _ => RubyValue::Nil,
    }
}
