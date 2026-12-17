//! GraphiQL's `IntrospectionQuery`. `CanvasSchema` hides nothing by user,
//! context or feature flag, so every logged-in caller gets the same answer:
//! `introspection/response.json`, generated from a Rails test server by
//! `rust/scripts/graphql-introspection/regen.sh`. Other meta-field documents are
//! resolved by `exec::meta`.
//!
//! `introspection/inputs.sha256` records the hash of `app/graphql/**/*.rb`
//! the answer was generated from; `tests::inputs_hash_matches` fails once the
//! Ruby schema changes, until the answer is regenerated.

use std::sync::OnceLock;

use serde_json::Value;

use super::{GqlRequest, Outcome, doc};

const QUERY: &str = include_str!("introspection/query.graphql");
const RESPONSE: &str = include_str!("introspection/response.json");

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    static HASH: OnceLock<String> = OnceLock::new();
    if req.op_name != "IntrospectionQuery" || req.doc_hash != *HASH.get_or_init(|| doc::doc_hash(QUERY)) {
        return None;
    }
    Some(resolver!(introspection))
}

async fn introspection(req: &GqlRequest) -> Outcome {
    Ok(req.call.json(schema().clone()))
}

/// The whole schema, as the introspection answer.
pub(super) fn schema() -> &'static Value {
    static BODY: OnceLock<Value> = OnceLock::new();
    BODY.get_or_init(|| serde_json::from_str(RESPONSE).expect("introspection/response.json"))
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};

    fn rb_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                rb_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rb") {
                out.push(p);
            }
        }
    }

    /// Same as `rust/scripts/graphql-introspection/inputs_hash.py`.
    #[test]
    fn inputs_hash_matches() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut files = vec![];
        rb_files(&root.join("app/graphql"), &mut files);
        let mut rel: Vec<String> =
            files.iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().into_owned()).collect();
        rel.sort();
        let mut h = Sha256::new();
        for p in &rel {
            h.update(p.as_bytes());
            h.update(b"\n");
            h.update(std::fs::read(root.join(p)).unwrap());
            h.update(b"\n");
        }
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let stored = include_str!("introspection/inputs.sha256").trim();
        assert_eq!(
            got, stored,
            "app/graphql changed since the stored IntrospectionQuery answer; run \
             SLOT=n rust/scripts/graphql-introspection/regen.sh against a Rails test server"
        );
    }

    #[test]
    fn response_parses() {
        let v: serde_json::Value = serde_json::from_str(super::RESPONSE).unwrap();
        assert!(v["data"]["__schema"]["types"].as_array().is_some_and(|t| !t.is_empty()));
    }
}
