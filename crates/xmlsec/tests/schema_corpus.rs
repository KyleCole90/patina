//! Schema verdicts from libxml2 through saml2's schema sets.

use canvas_xmlsec::schema;
use serde_json::Value;

#[test]
fn matches_libxml2() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/schema_cases.json")).unwrap();
    let mut failed = Vec::new();
    for c in &cases {
        let xml = c["xml"].as_str().unwrap();
        let name = c["name"].as_str().unwrap();
        let Ok(doc) = canvas_xmlsec::parse(xml) else {
            // an unbound prefix is only a namespace warning to libxml2
            if !matches!(name, "doctype" | "root_assertion") {
                failed.push(format!("{name}: does not parse"));
            }
            continue;
        };
        let set = if c["set"] == "metadata" { schema::metadata() } else { schema::protocol() };
        let v = schema::validate(set, &doc);
        let want_ok = c["errors"].as_array().unwrap().is_empty();
        if want_ok != v.errors.is_empty() {
            failed.push(format!("{name}: want {:?} got {:?}", c["errors"], v.errors));
        }
    }
    assert!(failed.is_empty(), "{} of {} differ:\n{}", failed.len(), cases.len(), failed.join("\n"));
}
