//! Every definition renders the `feature_json` Rails renders
//! (fixture: `rust/scripts/flags/fixture.rb defs`).

use std::path::Path;

use canvas_flags::{Environment, Registry};
use serde_json::Value;

#[test]
fn feature_json_matches_rails() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let reg = Registry::load(&[&root.join("config/feature_flags")], Environment::Ci).unwrap();
    let fixture: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/defs.json")).unwrap();
    let names: Vec<&str> = reg.all().iter().map(|d| d.feature.as_str()).collect();
    let live: Vec<&str> = fixture
        .iter()
        .filter(|d| d.get("disabled").is_none())
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, live, "definition order");
    let mut bad = Vec::new();
    for d in &fixture {
        let name = d["name"].as_str().unwrap();
        assert!(reg.exists(name), "{name}");
        let Some(def) = reg.get(name) else { continue };
        assert_eq!(def.state.as_str(), d["state"], "{name} state");
        if def.feature_json() != d["json"] {
            bad.push(format!("{name}:\n  rust  {}\n  rails {}", def.feature_json(), d["json"]));
        }
    }
    assert!(bad.is_empty(), "{} of {} differ:\n{}", bad.len(), fixture.len(), bad.join("\n"));
}
