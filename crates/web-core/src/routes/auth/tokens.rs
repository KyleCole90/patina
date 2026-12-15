//! The part of `routes::auth::tokens` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/tokens.rs.

use canvas_core::yaml::{self, Value as Yaml};

pub fn parse_yaml_string_array(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    if raw.trim().is_empty() {
        return Vec::new();
    }
    match yaml::decode(raw) {
        Ok(Yaml::Array(items)) => items
            .into_iter()
            .filter_map(|v| match v {
                Yaml::Str(s) => Some(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}
