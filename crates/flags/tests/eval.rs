//! Differential check against Rails: `feature_enabled?` and
//! `lookup_feature_flag&.state` for every context and feature in a random
//! fixture. Needs the live data the fixture describes, so it runs only from
//! `rust/scripts/flags/differential.sh` (FLAGS_FIXTURE and DATABASE_URL set).

use std::path::Path;

use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Environment, Lookup, Registry, Target};
use serde_json::Value;

#[tokio::test]
async fn matches_rails_answers() {
    let Ok(path) = std::env::var("FLAGS_FIXTURE") else {
        eprintln!("FLAGS_FIXTURE not set; skipping");
        return;
    };
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pool = canvas_db::PgPool::connect(&std::env::var("DATABASE_URL").unwrap())
        .await
        .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let registry = Registry::load(&[&root.join("config/feature_flags")], Environment::Ci).unwrap();
    let env = Env {
        pool: &pool,
        registry: &registry,
        site_admin_id: fixture["site_admin_id"].as_i64(),
        domain_root_account_id: None,
        local: true,
    };
    let mut targets = Vec::new();
    for c in fixture["contexts"].as_array().unwrap() {
        let id = c[1].as_i64().unwrap();
        let ctx = match c[0].as_str().unwrap() {
            "Account" => ContextRef::Account(id),
            "Course" => ContextRef::Course(id),
            _ => ContextRef::User(id),
        };
        targets.push(Target::load(&env, ctx).await.unwrap().expect("fixture context exists"));
    }
    let answers = fixture["answers"].as_array().unwrap();
    let (mut matched, mut bad) = (0, Vec::new());
    for a in answers {
        let t = &targets[a[0].as_u64().unwrap() as usize];
        let feature = a[1].as_str().unwrap();
        let enabled = env.feature_enabled(t, feature).await;
        let state = env.lookup(t, feature, Lookup::default()).await;
        let got = match (enabled, state) {
            (Ok(e), Ok(s)) => serde_json::json!([e, s.map(|s| s.state().to_string())]),
            (e, s) => serde_json::json!(["error", format!("{e:?} {s:?}")]),
        };
        if got[0] == a[2] && got[1] == a[3] {
            matched += 1;
        } else {
            bad.push(format!("{:?} {feature}: rust {got} rails [{}, {}]", t.context, a[2], a[3]));
        }
    }
    let enabled = answers.iter().filter(|a| a[2] == true).count();
    println!(
        "seed {} flags {}: {matched}/{} match ({enabled} enabled in Rails)",
        fixture["seed"], fixture["flags"], answers.len()
    );
    assert!(bad.is_empty(), "{} mismatches:\n{}", bad.len(), bad.join("\n"));
}
