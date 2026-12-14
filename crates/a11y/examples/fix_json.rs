//! Differential-test driver for fixes: reads `[{"name", "html", "rule",
//! "path", "value", "element_only"}]` on stdin; writes each case's
//! `run_fix` outcome and `preview_element` result.

use std::io::Read;

use canvas_a11y::fix::{self, Failure};
use serde_json::{Value, json};

fn failure(f: Failure) -> Value {
    match f {
        Failure::Raised(class, message) => json!({"raised": class, "message": message}),
        Failure::Unsupported(u) => json!({"unsupported": u.0}),
    }
}

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).expect("stdin");
    let cases: Vec<Value> = serde_json::from_str(&input).expect("json input");
    let out: Vec<Value> = cases
        .iter()
        .map(|c| {
            let s = |k: &str| c[k].as_str().unwrap_or("");
            let fixed = match fix::run_fix(s("html"), s("rule"), s("path"), c["value"].as_str(), c["element_only"] == json!(true)) {
                Ok(o) => {
                    let mut m = serde_json::Map::new();
                    m.insert("content".into(), json!(o.content));
                    m.insert("path".into(), json!(o.path));
                    m.insert("error".into(), json!(o.error));
                    m.extend(o.metadata);
                    Value::Object(m)
                }
                Err(f) => failure(f),
            };
            let preview = match fix::preview_element(s("html"), s("rule"), s("path")) {
                Ok(Some((html, meta))) => json!({"content": html, "metadata": meta}),
                Ok(None) => json!({"not_found": true}),
                Err(f) => failure(f),
            };
            json!({"name": c["name"], "fix": fixed, "preview": preview})
        })
        .collect();
    println!("{}", serde_json::to_string(&out).expect("json output"));
}
