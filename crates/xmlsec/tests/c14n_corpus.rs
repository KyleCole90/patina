//! Canonical forms from Nokogiri (libxml2) for every element of a few
//! documents, inclusive and exclusive, with and without comments.

use canvas_xmlsec::c14n::{Method, NodeSet, canonicalize};
use serde_json::Value;

#[test]
fn matches_libxml2() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/c14n_cases.json")).unwrap();
    let mut failed = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let xml = c["doc"].as_str().unwrap();
        let doc = canvas_xmlsec::parse(xml).unwrap();
        let idx = c["index"].as_i64().unwrap();
        let apex = if idx < 0 {
            doc.root()
        } else {
            doc.descendants().filter(|n| n.is_element()).nth(idx as usize).unwrap()
        };
        let prefixes: Vec<String> = c["prefixes"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect();
        let method = if c["mode"] == "c14n" { Method::Inclusive } else { Method::Exclusive(prefixes) };
        let out = canonicalize(&NodeSet { apex, exclude: None, comments: c["comments"].as_bool().unwrap() }, &method);
        let out = String::from_utf8(out).unwrap();
        if out != c["out"].as_str().unwrap() {
            failed.push(format!("case {i} (idx {idx} {:?} comments {}):\n  want {:?}\n  got  {:?}", c["mode"], c["comments"], c["out"].as_str().unwrap(), out));
        }
    }
    assert!(failed.is_empty(), "{} of {} differ:\n{}", failed.len(), cases.len(), failed.join("\n"));
}
