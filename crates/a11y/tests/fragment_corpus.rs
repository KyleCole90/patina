//! `Nokogiri::HTML5.fragment(html).to_html` parity for the parse and
//! serialize `api_user_content` and `process_incoming` run: every case in
//! fixtures/fragment_corpus.json (built by scripts/html-b/fragment_corpus.rb
//! from Rails) must match byte for byte, or be refused as `<select>` input
//! (Gumbo's old select content model) or as over the depth limit.

use canvas_a11y::user_content::fragment_to_html;
use serde_json::Value;

#[test]
fn rails_corpus() {
    let path = format!("{}/tests/fixtures/fragment_corpus.json", env!("CARGO_MANIFEST_DIR"));
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut bad = Vec::new();
    let mut refused = 0;
    for case in &cases {
        let input = case["in"].as_str().unwrap();
        let got = fragment_to_html(input);
        let ok = match (&case["out"], &got) {
            (Value::String(want), Ok(got)) => want == got,
            (_, Err(e)) if matches!(e.0, "select-element" | "fragment-too-deep") => {
                refused += 1;
                true
            }
            _ => false,
        };
        if !ok {
            bad.push(format!("in:   {input:?}\n  want: {}\n  got:  {got:?}", case["out"]));
        }
    }
    for b in bad.iter().take(if std::env::var_os("CORPUS_VERBOSE").is_some() { usize::MAX } else { 20 }) {
        eprintln!("{b}");
    }
    eprintln!("{} cases, {refused} refused", cases.len());
    assert!(bad.is_empty(), "{} of {} mismatches", bad.len(), cases.len());
}
