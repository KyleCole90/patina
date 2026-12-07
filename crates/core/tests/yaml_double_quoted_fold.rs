//! Long double-quoted scalars fold the way libyaml folds them. Fixture:
//! `{"in", "out"}` pairs from `YAML.dump({"html_body" => in})` under Psych.

use canvas_core::yaml::{Value, encode};

#[test]
fn folds_like_psych() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("fixtures/yaml_double_quoted_fold.json")).unwrap();
    for c in cases {
        let input = c["in"].as_str().unwrap();
        let doc = Value::Hash(vec![(Value::Str("html_body".into()), Value::Str(input.into()))]);
        assert_eq!(encode(&doc), c["out"].as_str().unwrap(), "input {input:?}");
    }
}
