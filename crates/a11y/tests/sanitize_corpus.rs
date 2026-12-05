//! `CanvasSanitize` parity: every case in fixtures/sanitize_corpus.json
//! (built by scripts/html-content/sanitize_corpus.rb from Rails) must come
//! out of `clean_canvas` and `clean_default` byte for byte, or be refused
//! with a reason the port names as different (`<select>` parsing).

use canvas_a11y::sanitize::{clean_canvas, clean_default};
use serde_json::Value;

#[test]
fn rails_corpus() {
    let path = format!("{}/tests/fixtures/sanitize_corpus.json", env!("CARGO_MANIFEST_DIR"));
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut bad = Vec::new();
    let mut refused = 0;
    for case in &cases {
        let input = case["in"].as_str().unwrap();
        for (key, f) in [("canvas", clean_canvas as fn(&str) -> _), ("default", clean_default)] {
            let got = f(input);
            let ok = match (&case[key], &got) {
                (Value::String(want), Ok(got)) => want == got,
                (Value::Object(_), Err(_)) => true,
                (Value::String(_), Err(e)) if e.0 == "select-element" => {
                    refused += 1;
                    true
                }
                _ => false,
            };
            if !ok {
                bad.push(format!("[{key}] in:   {input:?}\n  want: {}\n  got:  {got:?}", case[key]));
            }
        }
    }
    if std::env::var_os("CORPUS_VERBOSE").is_some() {
        for b in &bad {
            eprintln!("{b}");
        }
    }
    eprintln!("{} cases, {refused} refused as select-element", cases.len() * 2);
    assert!(bad.is_empty(), "{} of {} mismatches", bad.len(), cases.len() * 2);
}
