//! Ruby-vs-Rust byte differential for `discussion_topic_api_json`,
//! `discussion_entry_api_json`, and `external_feed_api_json`
//! (`rust/scripts/discussions/run_diff.sh`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use canvas_db::discussions_store as ddb;
use canvas_flags::{Env, Environment, Registry, Target};
use canvas_policy::coursework_facts;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::files_facts;
use canvas_policy::ids::AccountId;
use canvas_policy::{Features, Policy};
use canvas_serializers::discussion::{
    ContextKind, DiscussionNeed, DiscussionRows, DiscussionView, EntryArgs, TopicArgs,
    external_feed_api_json,
};
use canvas_serializers::{ProjectionError, View};
use canvas_web::api::Encoding;
use serde_json::Value;
use sqlx::PgPool;

const TEST_ENC_KEY: &str = "facdd3a131ddd8988b14f6e4e01039c93cfa0160";
const TEST_JWT_KEY: &str = "68ddd5576efad4bc90eed3ab0543a1112b0f51ec9425573a80a96cbc4a9e12b6";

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
    now: chrono::NaiveDateTime,
    args: Value,
    json: String,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map_or(vec![], |a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
}

fn ctx_from(a: &Value) -> ContextKind {
    match a["context_type"].as_str().unwrap_or("Course") {
        "Group" => ContextKind::Group(a["context_id"].as_i64().unwrap()),
        _ => ContextKind::Course(a["context_id"].as_i64().unwrap()),
    }
}

fn load_cases(dir: &Path) -> Vec<Case> {
    let mut out = vec![];
    for kind in ["discussion_topic", "discussion_entry", "external_feed"] {
        let path = dir.join(format!("{kind}.jsonl"));
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines().filter(|l| !l.is_empty()) {
            let v: Value = serde_json::from_str(line).expect("case json");
            let now = chrono::DateTime::parse_from_rfc3339(v["now"].as_str().unwrap())
                .unwrap()
                .naive_utc();
            out.push(Case {
                kind: v["kind"].as_str().unwrap().into(),
                viewer: v["viewer"].as_i64(),
                string_ids: v["string_ids"].as_bool().unwrap(),
                now,
                args: v["args"].clone(),
                json: v["json"].as_str().unwrap().into(),
            });
        }
    }
    out
}

async fn eval_case(
    pool: &PgPool,
    reg: &Registry,
    domain_root: i64,
    site_admin: i64,
    c: &Case,
) -> Result<String, ProjectionError> {
    if c.kind == "external_feed" {
        let fid = c.args["external_feed"].as_i64().unwrap();
        let feed: ddb::ExternalFeedRow = sqlx::query_as(
            "SELECT id, user_id, context_id, context_type, title, url, header_match, \
                    created_at, updated_at, verbosity FROM external_feeds WHERE id = $1",
        )
        .bind(fid)
        .fetch_one(pool)
        .await
        .unwrap();
        let counts = ddb::external_feed_entries_counts(pool, &[fid]).await.unwrap();
        let cnt = counts.get(&fid).copied().unwrap_or(0);
        let val = Value::Object(external_feed_api_json(&feed, cnt));
        let enc = Encoding {
            string_ids: c.string_ids,
        };
        return Ok(enc.encode(val));
    }

    let a = &c.args;
    let ctx = ctx_from(a);
    let need = match c.kind.as_str() {
        "discussion_topic" => DiscussionNeed {
            course: match ctx {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            topics: vec![a["topic"].as_i64().unwrap()],
            viewer: c.viewer,
            include_assignment: a["include_assignment"].as_bool().unwrap_or(true),
            include_sections: a["include_sections"].as_bool().unwrap_or(false),
            include_sections_user_count: a["include_sections_user_count"].as_bool().unwrap_or(false),
            include_root_topic_fields: !strings(&a["root_topic_fields"]).is_empty(),
            batch_mode: false,
            include_context_enrollment_feed_code: true,
            ..DiscussionNeed::default()
        },
        "discussion_entry" => DiscussionNeed {
            course: match ctx {
                ContextKind::Course(id) => Some(id),
                _ => None,
            },
            group: match ctx {
                ContextKind::Group(id) => Some(id),
                _ => None,
            },
            entries: vec![a["entry"].as_i64().unwrap()],
            viewer: c.viewer,
            include_subentries: strings(&a["includes"]).iter().any(|s| s == "subentries"),
            ..DiscussionNeed::default()
        },
        k => panic!("unknown kind {k}"),
    };

    let rows = DiscussionRows::load(pool, &need, domain_root, c.now)
        .await
        .unwrap();
    let (mut gscope, cw, mut fscope) = rows.policy_scopes(c.viewer, domain_root);
    gscope
        .accounts
        .extend([AccountId(site_admin), AccountId(domain_root)]);
    let mut facts = if !fscope.attachments.is_empty() || !fscope.folders.is_empty() {
        fscope.users.extend(gscope.users.iter().copied());
        fscope.accounts.extend(gscope.accounts.iter().copied());
        fscope.courses.extend(gscope.courses.iter().copied());
        fscope.groups.extend(gscope.groups.iter().copied());
        files_facts::load_files(pool, &fscope).await.unwrap()
    } else {
        load_groups(pool, &gscope).await.unwrap()
    };
    coursework_facts::load(pool, &mut facts, &cw).await.unwrap();

    let env = Env {
        pool,
        registry: reg,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: true,
    };
    let mut flags = Flags {
        registry: reg,
        known: HashMap::new(),
        missed: RefCell::new(HashSet::new()),
    };

    let mut result = Err(ProjectionError::Missing("did not settle"));
    for _ in 0..8 {
        let p = Policy::new(&facts, &flags, c.now);
        let view = View {
            p: &p,
            rows: &rows.base,
            viewer: c.viewer,
            domain_root,
            origin: "http://www.example.com",
        };
        let dv = DiscussionView {
            view: &view,
            rows: &rows,
            encryption_key: TEST_ENC_KEY,
            jwt_key: Some(TEST_JWT_KEY),
        };
        result = match c.kind.as_str() {
            "discussion_topic" => {
                let rtf = strings(&a["root_topic_fields"]);
                let targs = TopicArgs {
                    context: Some(ctx),
                    user_can_moderate: a["user_can_moderate"].as_bool(),
                    skip_permissions: false,
                    include_assignment: a["include_assignment"].as_bool().unwrap_or(true),
                    exclude_assignment_description: a["exclude_assignment_description"]
                        .as_bool()
                        .unwrap_or(false),
                    include_all_dates: a["include_all_dates"].as_bool().unwrap_or(false),
                    override_dates: true,
                    include_overrides: a["include_overrides"].as_bool().unwrap_or(false),
                    include_sections: a["include_sections"].as_bool().unwrap_or(false),
                    include_sections_user_count: a["include_sections_user_count"]
                        .as_bool()
                        .unwrap_or(false),
                    include_context_code: a["include_context_code"].as_bool().unwrap_or(false),
                    include_usage_rights: false,
                    exclude_messages: false,
                    plain_messages: a["plain_messages"].as_bool().unwrap_or(false),
                    text_only: a["text_only"].as_bool().unwrap_or(false),
                    include_root_topic_fields: !rtf.is_empty(),
                    batch_mode: false,
                    no_avatar_fallback: false,
                    no_verifiers: false,
                };
                dv.discussion_topic_api_json(a["topic"].as_i64().unwrap(), &targs)
                    .map(Value::Object)
            }
            "discussion_entry" => {
                let inc = strings(&a["includes"]);
                let eargs = EntryArgs {
                    context: ctx,
                    include_user_name: inc.iter().any(|s| s == "user_name"),
                    include_subentries: inc.iter().any(|s| s == "subentries"),
                    include_display_user: inc.iter().any(|s| s == "display_user"),
                    include_read_state: true,
                    placeholder_host: false,
                    no_avatar_fallback: false,
                };
                dv.discussion_entry_api_json(a["entry"].as_i64().unwrap(), &eargs)
                    .map(Value::Object)
            }
            _ => unreachable!(),
        };
        let missed: Vec<_> = flags.missed.borrow_mut().drain().collect();
        if missed.is_empty() {
            break;
        }
        for (acc, f) in missed {
            let target = Target::account(&env, acc.0).await.unwrap();
            let ans = (
                env.feature_enabled(&target, &f).await.unwrap(),
                env.feature_allowed(&target, &f).await.unwrap(),
            );
            flags.known.insert((acc, f), ans);
        }
    }

    let val = result?;
    let enc = Encoding {
        string_ids: c.string_ids,
    };
    Ok(enc.encode(val))
}

#[tokio::test]
async fn matches_rails() {
    let Ok(url) = std::env::var("CANVAS_SERIALIZERS_DISC_DATABASE_URL") else {
        eprintln!("skipping: CANVAS_SERIALIZERS_DISC_DATABASE_URL not set");
        return;
    };
    let cases_dir = std::env::var("CANVAS_SERIALIZERS_DISC_CASES").expect("cases dir");
    let pool = PgPool::connect(&url).await.expect("pg connect");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let reg = Registry::load(&[&root.join("config/feature_flags")], Environment::Ci).expect("flags registry");
    let domain_root = canvas_db::accounts::special(&pool, "default")
        .await
        .unwrap()
        .unwrap()
        .id;
    let site_admin = canvas_db::accounts::special(&pool, "site_admin")
        .await
        .unwrap()
        .unwrap()
        .id;

    let cases = load_cases(Path::new(&cases_dir));
    assert!(!cases.is_empty(), "no cases loaded");

    let mut by_kind: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut unported_reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut diffs = Vec::new();

    for (idx, c) in cases.iter().enumerate() {
        let entry = by_kind.entry(c.kind.clone()).or_default();
        match eval_case(&pool, &reg, domain_root, site_admin, c).await {
            Ok(got) => {
                if got == c.json {
                    entry.0 += 1;
                } else {
                    entry.1 += 1;
                    if diffs.len() < 15 {
                        diffs.push((idx, c.kind.clone(), c.viewer, c.string_ids, c.args.clone(), c.json.clone(), got));
                    }
                }
            }
            Err(why) => {
                entry.2 += 1;
                *unported_reasons.entry(format!("{why:?}")).or_default() += 1;
            }
        }
    }

    let (mut tot_m, mut tot_d, mut tot_u) = (0, 0, 0);
    for (k, (m, d, u)) in &by_kind {
        tot_m += m;
        tot_d += d;
        tot_u += u;
        println!("{k}: {m} match, {d} differ, {u} ProjectionError");
    }
    println!("TOTAL: {tot_m} match, {tot_d} differ, {tot_u} ProjectionError");
    if !unported_reasons.is_empty() {
        println!("ProjectionError reasons: {unported_reasons:?}");
    }
    for (idx, kind, viewer, sids, args, want, got) in &diffs {
        println!("\n--- DIFF #{idx} kind={kind} viewer={viewer:?} string_ids={sids} args={args} ---");
        println!("RUBY: {want}");
        println!("RUST: {got}");
    }
    assert_eq!(tot_d, 0, "{tot_d} differential mismatches");
    assert!(tot_m > 0, "expected at least one match");
}
