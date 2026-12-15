//! `params[:developer_key]` (form or JSON body), `developer_key_params`'s
//! permit list, and what assigning it does to a `DeveloperKey` before save:
//! the attribute casts and setters, `before_validation` and `before_save`
//! callbacks, and the validations.

pub use canvas_web_core::routes::dev_keys::input::*;

use crate::api::{Call, Param};

/// `params[:developer_key]`.
pub enum Submitted {
    /// The key isn't there.
    Missing,
    /// A value that isn't a hash.
    Other(Param),
    /// A hash: its `event`, whether it had any key, and the permitted pairs.
    Hash { event: Option<Param>, empty: bool, attrs: Vec<(String, Param)> },
}

const STRINGS: &[&str] = &[
    "email", "icon_url", "name", "notes", "redirect_uri", "unified_tool_id", "vendor_code",
    "client_credentials_audience",
];
const BOOLS: &[&str] = &["auto_expire_tokens", "visible", "test_cluster_only", "require_scopes", "allow_includes"];

fn permitted(attr: &str) -> bool {
    STRINGS.contains(&attr) || BOOLS.contains(&attr) || attr == "redirect_uris" || attr == "scopes"
}

pub fn read(call: &Call) -> Submitted {
    let map = match call.params.value("developer_key") {
        None => return Submitted::Missing,
        Some(Param::Hash(map)) => map,
        Some(other) => return Submitted::Other(other.clone()),
    };
    let mut event = None;
    let mut attrs = Vec::new();
    for (k, v) in map {
        if k == "event" {
            event = Some(v.clone());
            continue;
        }
        if !permitted(k) {
            continue;
        }
        // `permit`: `redirect_uris` takes a scalar or an array of scalars,
        // `scopes` only an array, the rest only scalars; anything else is dropped
        let list_ok = k == "redirect_uris" || k == "scopes";
        match v {
            Param::Hash(_) => continue,
            Param::List(items) if !list_ok || items.iter().any(|i| matches!(i, Param::Hash(_) | Param::List(_))) => continue,
            Param::List(_) => {}
            _ if k == "scopes" => continue,
            _ => {}
        }
        attrs.push((k.clone(), v.clone()));
    }
    Submitted::Hash { event, empty: map.is_empty(), attrs }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_or_rewrites_urls_like_rails() {
        for good in ["http://example.com", "https://b/", "http://a:8080/x?y=1#z", "custom-app://cb"] {
            let mut v = good.to_string();
            assert!(normalize_url(&mut v) && v == good, "{good}");
        }
        let mut v = "example.com".to_string();
        assert!(normalize_url(&mut v) && v == "http://example.com");
        for bad in ["http://", "http://a b", "/images/x.png", "http://é.com"] {
            assert!(!normalize_url(&mut bad.to_string()), "{bad}");
        }
    }
}
