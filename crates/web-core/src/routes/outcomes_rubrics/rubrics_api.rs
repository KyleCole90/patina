//! The part of `routes::outcomes_rubrics::rubrics_api` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics/rubrics_api.rs.

use canvas_core::yaml::Value as Yaml;
use serde_json::Value;
use crate::api::Fallback;

pub fn yaml_to_json(v: &Yaml) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

pub fn decode_rubric_data(raw: Option<&str>) -> Result<Value, Fallback> {
    match raw.filter(|s| !s.trim().is_empty()) {
        None => Ok(Value::Array(vec![])),
        Some(s) => {
            let doc = crate::api::raised::yaml(s)?;
            yaml_to_json(&doc)
        }
    }
}
