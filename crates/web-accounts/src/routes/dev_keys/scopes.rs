//! `TokenScopes`, which Rails derives from its route table at boot, read
//! from `scopes.json` (`rust/scripts/dev-keys/gen-scopes.sh` writes it), and
//! the `serialize :scopes` YAML column.

pub use canvas_web_core::routes::dev_keys::scopes::*;

use serde_json::Value;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_column() {
        // as Rails stored sa3's scopes
        let text = "---\n- url:GET|/api/v1/accounts/:account_id/scopes\n";
        let scopes = parse(Some(text)).unwrap();
        assert_eq!(scopes, ["url:GET|/api/v1/accounts/:account_id/scopes"]);
        assert_eq!(dump(&scopes), Some(Some(text.to_string())));
        assert_eq!(dump(&[]), Some(None));
        assert_eq!(dump(&["/auth/userinfo".into()]), Some(Some("---\n- \"/auth/userinfo\"\n".into())));
        assert!(parse(None).unwrap().is_empty());
        assert!(known("url:GET|/api/v1/accounts/:account_id/scopes") && !known("nope"));
    }

    #[test]
    fn groups_in_first_seen_order() {
        let Value::Object(g) = named(true) else { panic!() };
        let total: usize = g.values().map(|v| v.as_array().unwrap().len()).sum();
        assert_eq!(total, DATA.named.len());
        assert_eq!(g["OAuth 2"][0]["scope"], "/auth/userinfo");
    }
}
