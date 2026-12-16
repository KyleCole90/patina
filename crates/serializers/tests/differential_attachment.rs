//! Byte-for-byte differential gate for `attachment_json` and `folder_json`
//! (`rust/scripts/files/serializer_diff.sh`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use canvas_flags::{Env, Environment, Registry, Target};
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::AccountId;
use canvas_policy::{Features, Policy};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json, folder_json,
};
use canvas_serializers::ProjectionError;
use canvas_web::api::Encoding;
use serde_json::Value;
use sqlx::PgPool;

struct Flags<'r> {
    registry: &'r Registry,
    known: HashMap<(AccountId, String), (bool, bool)>,
    missed: RefCell<HashSet<(AccountId, String)>>,
}

impl Flags<'_> {
    fn get(&self, a: AccountId, f: &str) -> (bool, bool) {
        let key = (a, f.to_string());
        self.known.get(&key).copied().unwrap_or_else(|| {
            self.missed.borrow_mut().insert(key);
            (false, false)
        })
    }
}

impl Features for Flags<'_> {
    fn enabled(&self, a: AccountId, f: &str) -> bool {
        self.get(a, f).0
    }
    fn allowed(&self, a: AccountId, f: &str) -> bool {
        self.get(a, f).1
    }
    fn exists(&self, f: &str) -> bool {
        self.registry.exists(f)
    }
}

struct Case {
    kind: String,
    viewer: Option<i64>,
    string_ids: bool,
    args: Value,
    json: String,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map_or(vec![], |a| {
        a.iter().map(|s| s.as_str().unwrap().to_string()).collect()
    })
}

struct Setup {
    pool: PgPool,
    registry: Registry,
    site_admin: Option<i64>,
    domain_root: i64,
    cases: Vec<Case>,
}

async fn setup() -> Option<Setup> {
    let (Ok(url), Ok(path)) = (
        std::env::var("CANVAS_FILES_SERIALIZERS_DATABASE_URL"),
        std::env::var("CANVAS_FILES_SERIALIZERS_CASES"),
    ) else {
        eprintln!("CANVAS_FILES_SERIALIZERS_* not set; run rust/scripts/files/serializer_diff.sh");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let registry = Registry::load(&[&root.join("config/feature_flags")], Environment::Ci).unwrap();
    let site_admin = canvas_db::accounts::special(&pool, "site_admin")
        .await
        .unwrap()
        .map(|a| a.id);
    let domain_root = canvas_db::accounts::special(&pool, "default")
        .await
        .unwrap()
        .unwrap()
        .id;
    let text = std::fs::read_to_string(&path).unwrap();
    let cases = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            Case {
                kind: v["kind"].as_str().unwrap().into(),
                viewer: v["viewer"].as_i64(),
                string_ids: v["string_ids"].as_bool().unwrap(),
                args: v["args"].clone(),
                json: v["json"].as_str().unwrap().into(),
            }
        })
        .collect();
    Some(Setup {
        pool,
        registry,
        site_admin,
        domain_root,
        cases,
    })
}

async fn rebuild(s: &Setup, c: &Case, tamper: bool) -> Result<String, ProjectionError> {
    let now = chrono::Utc::now().naive_utc();
    let a = &c.args;
    let includes = strings(&a["includes"]);
    let only = strings(&a["only"]);
    let need = match c.kind.as_str() {
        "attachment" => AttachmentNeed {
            attachments: vec![a["attachment"].as_i64().unwrap()],
            folders: vec![],
            include_users: includes.iter().any(|i| i == "user"),
            include_canvadoc_id: includes.iter().any(|i| i == "canvadoc_document_id"),
            can_view_hidden: None,
            now: Some(now),
        },
        "folder" => AttachmentNeed {
            attachments: vec![],
            folders: vec![a["folder"].as_i64().unwrap()],
            include_users: false,
            include_canvadoc_id: false,
            can_view_hidden: a["can_view_hidden"].as_bool(),
            now: Some(now),
        },
        k => panic!("unknown kind {k}"),
    };

    let mut arows = AttachmentRows::load(&s.pool, &need, s.domain_root)
        .await
        .unwrap();
    if tamper {
        for att in arows.attachments.values_mut() {
            att.display_name = Some("TAMPERED".into());
        }
        for fol in arows.folders.values_mut() {
            fol.name = Some("TAMPERED".into());
        }
    }

    let mut scope = arows.policy_scope(c.viewer, s.domain_root);
    if let Some(sa) = s.site_admin {
        scope.accounts.push(AccountId(sa));
    }
    let facts = load_files(&s.pool, &scope).await.unwrap();
    let env = Env {
        pool: &s.pool,
        registry: &s.registry,
        site_admin_id: s.site_admin,
        domain_root_account_id: Some(s.domain_root),
        local: true,
    };
    let mut flags = Flags {
        registry: &s.registry,
        known: HashMap::new(),
        missed: RefCell::default(),
    };
    for _ in 0..8 {
        let out = {
            let p = Policy::new(&facts, &flags, now);
            match c.kind.as_str() {
                "attachment" => attachment_json(
                    &p,
                    &arows,
                    c.viewer,
                    s.domain_root,
                    "http://www.example.com",
                    a["attachment"].as_i64().unwrap(),
                    &AttachmentUrlOpts {
                        verifier: a["verifier"].as_str(),
                        location: a["location"].as_str(),
                    },
                    &AttachmentOpts {
                        includes: &includes,
                        only: &only,
                        skip_permission_checks: a["skip_permission_checks"]
                            .as_bool()
                            .unwrap_or(false),
                        can_view_hidden_files: a["can_view_hidden_files"].as_bool(),
                        omit_verifier_in_app: a["omit_verifier_in_app"].as_bool().unwrap_or(false),
                        in_app: false,
                        ..AttachmentOpts::default()
                    },
                ),
                "folder" => Ok(folder_json(
                    &p,
                    &arows,
                    c.viewer,
                    "http://www.example.com",
                    a["folder"].as_i64().unwrap(),
                    a["can_view_hidden"].as_bool(),
                )),
                k => unreachable!("{k}"),
            }
        };
        let missed: Vec<_> = flags.missed.get_mut().drain().collect();
        if missed.is_empty() {
            let enc = Encoding {
                string_ids: c.string_ids,
            };
            return out.map(|m| enc.encode(Value::Object(m)));
        }
        for (acc, f) in missed {
            let t = Target::account(&env, acc.0).await.unwrap();
            let v = (
                env.feature_enabled(&t, &f).await.unwrap(),
                env.feature_allowed(&t, &f).await.unwrap(),
            );
            flags.known.insert((acc, f), v);
        }
    }
    panic!("flags did not settle");
}

#[derive(Default)]
struct Tally {
    matched: usize,
    unported: BTreeMap<String, usize>,
    mismatched: Vec<String>,
}

async fn compare(s: &Setup, tamper: bool, limit: usize) -> BTreeMap<String, Tally> {
    let mut by_kind: BTreeMap<String, Tally> = BTreeMap::new();
    for c in s.cases.iter().take(limit) {
        let t = by_kind.entry(c.kind.clone()).or_default();
        match rebuild(s, c, tamper).await {
            Ok(body) if body == c.json => t.matched += 1,
            Ok(body) => t.mismatched.push(format!(
                "viewer={} args={}\n  ruby {}\n  rust {}",
                c.viewer.unwrap_or(0),
                c.args,
                c.json,
                body
            )),
            Err(why) => *t.unported.entry(format!("{why:?}")).or_default() += 1,
        }
    }
    by_kind
}

#[tokio::test]
async fn matches_ruby_byte_for_byte() {
    let Some(s) = setup().await else { return };
    let by_kind = compare(&s, false, usize::MAX).await;
    let mut bad = 0;
    for (kind, t) in &by_kind {
        let unported: usize = t.unported.values().sum();
        println!(
            "{kind}: {} cases, {} matched, {} mismatched, {unported} unported {:?}",
            t.matched + t.mismatched.len() + unported,
            t.matched,
            t.mismatched.len(),
            t.unported
        );
        for m in t.mismatched.iter().take(5) {
            println!("  MISMATCH {m}");
        }
        bad += t.mismatched.len();
    }
    assert_eq!(bad, 0, "mismatched serializer cases");
}

#[tokio::test]
async fn a_tampered_attachment_is_caught() {
    let Some(s) = setup().await else { return };
    let by_kind = compare(&s, true, 100).await;
    let caught: usize = by_kind.values().map(|t| t.mismatched.len()).sum();
    let matched: usize = by_kind.values().map(|t| t.matched).sum();
    println!("tampered: {caught} caught, {matched} still matched");
    assert!(caught > 0 && matched == 0, "tampering went unnoticed");
}
