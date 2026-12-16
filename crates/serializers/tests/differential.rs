//! Differential gate: every case Ruby recorded (rust/scripts/serializers/run.sh)
//! is rebuilt in Rust from the same DB and must match byte for byte. A case
//! Rust declines (`ProjectionError`) is counted, not compared.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use canvas_flags::{Env, Environment, Registry, Target};
use canvas_policy::Features;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::ids::AccountId;
use canvas_serializers::course::CourseArgs;
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, ProjectionError, View};
use canvas_web::api::Encoding;
use serde_json::Value;
use sqlx::PgPool;

/// Flags loaded on demand: answer, note what was missed, load, ask again.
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
    v.as_array().map_or(vec![], |a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
}

fn need(c: &Case) -> Need {
    let a = &c.args;
    let id = |k: &str| a[k].as_i64();
    match c.kind.as_str() {
        "user" => Need {
            course: id("course"),
            users: vec![id("user").unwrap()],
            enrollments: a["enrollments"].as_array().map_or(vec![], |l| l.iter().map(|e| e.as_i64().unwrap()).collect()),
            observed: strings(&a["includes"]).iter().any(|i| i == "observed_users"),
            ..Need::default()
        },
        "user_display" => Need { course: id("course"), users: vec![id("user").unwrap()], ..Need::default() },
        "section" => Need { sections: vec![id("section").unwrap()], section_counts: true, ..Need::default() },
        "course" | "course_wide" => Need {
            course_json: vec![id("course").unwrap()],
            enrollments: ids(&a["enrollments"]).unwrap_or_default(),
            viewer: c.viewer,
            ..Need::default()
        },
        "account" => Need { account_json: vec![id("account").unwrap()], ..Need::default() },
        k => panic!("unknown kind {k}"),
    }
}

fn ids(v: &Value) -> Option<Vec<i64>> {
    v.as_array().map(|l| l.iter().map(|e| e.as_i64().unwrap()).collect())
}

fn run(v: &View, c: &Case) -> Result<serde_json::Map<String, Value>, ProjectionError> {
    let a = &c.args;
    match c.kind.as_str() {
        "user" => {
            let enrollments: Option<Vec<i64>> =
                a["enrollments"].as_array().map(|l| l.iter().map(|e| e.as_i64().unwrap()).collect());
            let (includes, excludes) = (strings(&a["includes"]), strings(&a["excludes"]));
            v.user_json(&UserArgs {
                user: a["user"].as_i64().unwrap(),
                includes: &includes,
                course: a["course"].as_i64(),
                enrollments: enrollments.as_deref(),
                excludes: &excludes,
            })
        }
        "user_display" => v.user_display_json(a["user"].as_i64().unwrap(), a["course"].as_i64(), &strings(&a["includes"])),
        "section" => v.section_json(a["section"].as_i64().unwrap(), &strings(&a["includes"])),
        "course" | "course_wide" => {
            let enrollments = ids(&a["enrollments"]);
            v.course_json(&CourseArgs {
                course: a["course"].as_i64().unwrap(),
                includes: &strings(&a["includes"]),
                enrollments: enrollments.as_deref(),
                prefer_friendly_name: a["prefer_friendly_name"].as_bool().unwrap(),
            })
        }
        "account" => {
            v.account_json(a["account"].as_i64().unwrap(), &strings(&a["includes"]), a["read_only"].as_bool().unwrap())
        }
        k => panic!("unknown kind {k}"),
    }
}

struct Setup {
    pool: PgPool,
    registry: Registry,
    site_admin: Option<i64>,
    domain_root: i64,
    cases: Vec<Case>,
}

async fn setup() -> Option<Setup> {
    let (Ok(url), Ok(path)) = (std::env::var("CANVAS_SERIALIZERS_DATABASE_URL"), std::env::var("CANVAS_SERIALIZERS_CASES"))
    else {
        eprintln!("CANVAS_SERIALIZERS_DATABASE_URL / _CASES not set; run rust/scripts/serializers/run.sh");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let registry = Registry::load(&[&root.join("config/feature_flags")], Environment::Test).unwrap();
    let site_admin = canvas_db::accounts::special(&pool, "site_admin").await.unwrap().map(|a| a.id);
    let domain_root = canvas_db::accounts::special(&pool, "default").await.unwrap().unwrap().id;
    let mut files: Vec<_> = std::fs::read_dir(&path).unwrap().map(|f| f.unwrap().path()).collect();
    files.sort();
    let text: String = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let cases = text
        .lines()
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
    Some(Setup { pool, registry, site_admin, domain_root, cases })
}

/// Rust's body for the case, or why it declined.
async fn rebuild(s: &Setup, c: &Case, tamper: bool) -> Result<String, ProjectionError> {
    let mut rows = Rows::load(&s.pool, &need(c), s.domain_root).await.unwrap();
    if tamper {
        for u in rows.users.values_mut() {
            u.created_at += chrono::TimeDelta::seconds(1);
        }
        for e in rows.sections.values_mut() {
            e.name.push('!');
        }
        for c in rows.course_details.values_mut() {
            c.created_at += chrono::TimeDelta::seconds(1);
        }
        for a in rows.account_details.values_mut() {
            a.uuid.get_or_insert_default().push('!');
        }
    }
    let facts = load_groups(&s.pool, &rows.policy_scope(c.viewer, s.domain_root)).await.unwrap();
    let env = Env {
        pool: &s.pool,
        registry: &s.registry,
        site_admin_id: s.site_admin,
        domain_root_account_id: Some(s.domain_root),
        local: true,
    };
    let mut flags = Flags { registry: &s.registry, known: HashMap::new(), missed: RefCell::default() };
    let now = chrono::Utc::now().naive_utc();
    for _ in 0..8 {
        let out = {
            let p = Policy::new(&facts, &flags, now);
            let view = View { p: &p, rows: &rows, viewer: c.viewer, domain_root: s.domain_root, origin: "http://www.example.com" };
            run(&view, c)
        };
        let missed: Vec<_> = flags.missed.get_mut().drain().collect();
        if missed.is_empty() {
            let enc = Encoding { string_ids: c.string_ids };
            return out.map(|m| enc.encode(Value::Object(m)));
        }
        for (a, f) in missed {
            let t = Target::account(&env, a.0).await.unwrap();
            let v = (env.feature_enabled(&t, &f).await.unwrap(), env.feature_allowed(&t, &f).await.unwrap());
            flags.known.insert((a, f), v);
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
            Ok(body) => t.mismatched.push(format!("{} {}\n  ruby {}\n  rust {}", c.viewer.unwrap_or(0), c.args, c.json, body)),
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
            println!("  MISMATCH viewer {m}");
        }
        bad += t.mismatched.len();
    }
    assert_eq!(bad, 0, "mismatched cases");
}

/// The negative control: with one column changed after loading, the same
/// cases must stop matching.
#[tokio::test]
async fn a_tampered_row_is_caught() {
    let Some(s) = setup().await else { return };
    let by_kind = compare(&s, true, 200).await;
    let caught: usize = by_kind.values().map(|t| t.mismatched.len()).sum();
    let matched: usize = by_kind.values().map(|t| t.matched).sum();
    println!("tampered: {caught} caught, {matched} still matched");
    assert!(caught > 0 && matched == 0, "tampering went unnoticed");
}
