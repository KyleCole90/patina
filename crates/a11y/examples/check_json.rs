//! Differential-test driver: reads `[{"name", "html"}]` on stdin, writes
//! `[{"name", "issues"}]` or `[{"name", "unsupported"}]` on stdout.

use std::io::Read;

use serde_json::{Value, json};

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).expect("stdin");
    let cases: Vec<Value> = serde_json::from_str(&input).expect("json input");
    let out: Vec<Value> = cases
        .iter()
        .map(|c| {
            let name = &c["name"];
            match canvas_a11y::check_content(c["html"].as_str().expect("html string")) {
                Ok(issues) => json!({"name": name, "issues": issues.into_iter().map(|i| json!({
                    "rule_id": i.rule_id, "element": i.element, "path": i.path, "form": i.form,
                })).collect::<Vec<_>>()}),
                Err(u) => json!({"name": name, "unsupported": u.0}),
            }
        })
        .collect();
    println!("{}", serde_json::to_string(&out).expect("json output"));
}
