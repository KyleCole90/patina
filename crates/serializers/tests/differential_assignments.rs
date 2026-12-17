//! Differential gate for `assignment`, `submission`, `assignment_group`,
//! `locked_for`, and `avatar` serializers (`rust/scripts/serializers-assignments/run.sh`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use canvas_flags::{Env, Environment, Registry, Target};
use canvas_policy::coursework_facts;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::ids::AccountId;
use canvas_policy::{Features, Policy};
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentSubmission, AssignmentView};
use canvas_serializers::assignment_group::AssignmentGroupArgs;
use canvas_serializers::locked_for::locked_json;
use canvas_serializers::submission::SubmissionArgs;
use canvas_serializers::{ProjectionError, View};
use canvas_web::api::Encoding;
use serde_json::{Map, Value};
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
    now: Option<chrono::NaiveDateTime>,
    args: Value,
    json: String,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map_or(vec![], |a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
}

fn i64s(v: &Value) -> Vec<i64> {
    v.as_array()
        .map_or(vec![], |a| a.iter().filter_map(|x| x.as_i64()).collect())
}

fn need(c: &Case) -> AssignmentNeed {
    let a = &c.args;
    match c.kind.as_str() {
        "assignment" => AssignmentNeed {
            assignments: vec![a["assignment"].as_i64().unwrap()],
            submissions: a["submission_id"].as_i64().into_iter().collect(),
            viewer: c.viewer,
            include_needs_grading: !strings(&a["exclude_response_fields"]).iter().any(|x| x == "needs_grading_count"),
            include_needs_grading_by_section: a["needs_grading_count_by_section"].as_bool().unwrap_or(false),
            include_visibility: a["include_visibility"].as_bool().unwrap_or(false),
            include_score_statistics: a["include_score_statistics"].as_bool().unwrap_or(false),
            include_peer_review: a["include_peer_review"].as_bool().unwrap_or(false),
            ..AssignmentNeed::default()
        },
        "submission" => AssignmentNeed {
            assignments: vec![a["assignment"].as_i64().unwrap()],
            submissions: vec![a["submission"].as_i64().unwrap()],
            viewer: c.viewer,
            include_needs_grading: true,
            ..AssignmentNeed::default()
        },
        "assignment_group" => {
            let includes = strings(&a["includes"]);
            let subs: Vec<i64> = a["submissions"]
                .as_object()
                .map(|m| m.values().filter_map(|v| v.as_i64()).collect())
                .unwrap_or_default();
            AssignmentNeed {
                assignment_groups: vec![a["group"].as_i64().unwrap()],
                assignments: i64s(&a["assignments"]),
                submissions: subs,
                viewer: c.viewer,
                include_needs_grading: includes.iter().any(|x| x == "assignments")
                    && !strings(&a["exclude_response_fields"]).iter().any(|x| x == "needs_grading_count"),
                include_visibility: includes.iter().any(|x| x == "assignment_visibility"),
                include_score_statistics: includes.iter().any(|x| x == "score_statistics"),
                include_peer_review: includes.iter().any(|x| x == "peer_review"),
                ..AssignmentNeed::default()
            }
        }
        "locked_for" => AssignmentNeed {
            assignments: vec![a["assignment"].as_i64().unwrap()],
            viewer: c.viewer,
            ..AssignmentNeed::default()
        },
        "avatar" => {
            let uid = a["user"].as_i64().unwrap();
            AssignmentNeed {
                users: vec![uid],
                include_avatars_for_users: vec![uid],
                viewer: c.viewer,
                ..AssignmentNeed::default()
            }
        }
        k => panic!("unknown kind {k}"),
    }
}

fn run(av: &AssignmentView, c: &Case) -> Result<Value, ProjectionError> {
    let a = &c.args;
    match c.kind.as_str() {
        "assignment" => {
            let excl = strings(&a["exclude_response_fields"]);
            let sub = a["submission_id"].as_i64().map(AssignmentSubmission::One);
            let m = av.assignment_json(&AssignmentArgs {
                assignment: a["assignment"].as_i64().unwrap(),
                include_discussion_topic: a["include_discussion_topic"].as_bool().unwrap_or(true),
                include_all_dates: a["include_all_dates"].as_bool().unwrap_or(false),
                override_dates: a["override_dates"].as_bool().unwrap_or(true),
                needs_grading_count_by_section: a["needs_grading_count_by_section"].as_bool().unwrap_or(false),
                exclude_response_fields: &excl,
                include_can_edit: a["include_can_edit"].as_bool().unwrap_or(false),
                include_peer_review: a["include_peer_review"].as_bool().unwrap_or(false),
                include_grades_published: a["include_grades_published"].as_bool().unwrap_or(false),
                include_module_ids: a["include_module_ids"].as_bool().unwrap_or(false),
                include_visibility: a["include_visibility"].as_bool().unwrap_or(false),
                include_score_statistics: a["include_score_statistics"].as_bool().unwrap_or(false),
                include_overrides: a["include_overrides"].as_bool().unwrap_or(false),
                include_checkpoints: a["include_checkpoints"].as_bool().unwrap_or(false),
                include_has_rubric: a["include_has_rubric"].as_bool().unwrap_or(false),
                include_can_submit: a["include_can_submit"].as_bool().unwrap_or(false),
                include_ab_guid: a["include_ab_guid"].as_bool().unwrap_or(false),
                submission: sub,
                ..AssignmentArgs::default()
            })?;
            Ok(Value::Object(m))
        }
        "submission" => {
            let inc = strings(&a["includes"]);
            let excl = strings(&a["exclude_response_fields"]);
            let m = av.submission_json(&SubmissionArgs {
                submission: a["submission"].as_i64().unwrap(),
                assignment: a["assignment"].as_i64().unwrap(),
                includes: &inc,
                exclude_response_fields: &excl,
                anonymize_user_id: a["anonymize_user_id"].as_bool().unwrap_or(false),
                ..SubmissionArgs::default()
            })?;
            Ok(Value::Object(m))
        }
        "assignment_group" => {
            let inc = strings(&a["includes"]);
            let excl = strings(&a["exclude_response_fields"]);
            let asgs = i64s(&a["assignments"]);
            let mut subs_map: HashMap<i64, Vec<i64>> = HashMap::new();
            if let Some(obj) = a["submissions"].as_object() {
                for (k, v) in obj {
                    if let (Ok(aid), Some(sid)) = (k.parse::<i64>(), v.as_i64()) {
                        subs_map.insert(aid, vec![sid]);
                    }
                }
            }
            let m = av.assignment_group_json(&AssignmentGroupArgs {
                group: a["group"].as_i64().unwrap(),
                includes: &inc,
                override_assignment_dates: a["override_assignment_dates"].as_bool().unwrap_or(true),
                exclude_response_fields: &excl,
                stringify_json_ids: c.string_ids,
                assignments: &asgs,
                include_overrides: inc.iter().any(|x| x == "overrides"),
                include_score_statistics: inc.iter().any(|x| x == "score_statistics"),
                submissions: Some(&subs_map),
                ..AssignmentGroupArgs::default()
            })?;
            Ok(Value::Object(m))
        }
        "locked_for" => {
            let aid = a["assignment"].as_i64().unwrap();
            let row = &av.rows.assignments[&aid];
            let li = av.assignment_lock_info(row)?;
            let mut m = Map::new();
            locked_json(
                &mut m,
                li.as_ref(),
                "assignment",
                Some(row.context_id),
                av.view.origin,
                av.view.p.now(),
            )?;
            Ok(Value::Object(m))
        }
        "avatar" => {
            let uid = a["user"].as_i64().unwrap();
            let api_req = a["api_request"].as_bool().unwrap_or(true);
            let arr = av.avatars_json_for_user(uid, api_req)?;
            Ok(Value::Array(arr))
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
    let (Ok(url), Ok(path)) = (
        std::env::var("CANVAS_SERIALIZERS_ASG_DATABASE_URL"),
        std::env::var("CANVAS_SERIALIZERS_ASG_CASES"),
    ) else {
        eprintln!("CANVAS_SERIALIZERS_ASG_DATABASE_URL / _CASES not set; run rust/scripts/serializers-assignments/run.sh");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let registry = Registry::load(&[&root.join("config/feature_flags")], Environment::Ci).unwrap();
    let site_admin = canvas_db::accounts::special(&pool, "site_admin").await.unwrap().map(|a| a.id);
    let domain_root = canvas_db::accounts::special(&pool, "default").await.unwrap().unwrap().id;
    let mut files: Vec<_> = std::fs::read_dir(&path).unwrap().map(|f| f.unwrap().path()).collect();
    files.sort();
    let text: String = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let cases = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            let now = v["now"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.naive_utc());
            Case {
                kind: v["kind"].as_str().unwrap().into(),
                viewer: v["viewer"].as_i64(),
                string_ids: v["string_ids"].as_bool().unwrap(),
                now,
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
    let now = c.now.unwrap_or_else(|| chrono::Utc::now().naive_utc());
    let mut rows = AssignmentRows::load(&s.pool, &need(c), s.domain_root, now).await.unwrap();
    if tamper {
        for a in rows.assignments.values_mut() {
            a.title.get_or_insert_default().push('!');
            // Also flip unlock_at into the future so locked_for cases change!
            a.unlock_at = Some((now + chrono::TimeDelta::days(30)).into());
        }
        for sub in rows.submissions.values_mut() {
            sub.workflow_state.push('!');
        }
        for g in rows.assignment_groups.values_mut() {
            g.name.get_or_insert_default().push('!');
        }
        for e in rows.base.emails.values_mut() {
            e.push('!');
        }
    }
    let (gscope, cw_scope) = rows.policy_scopes(c.viewer, s.domain_root);
    let mut facts = load_groups(&s.pool, &gscope).await.unwrap();
    coursework_facts::load(&s.pool, &mut facts, &cw_scope).await.unwrap();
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
            let view = View {
                p: &p,
                rows: &rows.base,
                viewer: c.viewer,
                domain_root: s.domain_root,
                origin: "http://www.example.com",
            };
            let av = AssignmentView {
                view: &view,
                rows: &rows,
                encryption_key: if tamper { "tampered-key-00000000000000000000" } else { TEST_ENC_KEY },
                jwt_key: Some(TEST_JWT_KEY),
            };
            run(&av, c)
        };
        let missed: Vec<_> = flags.missed.get_mut().drain().collect();
        if missed.is_empty() {
            let enc = Encoding { string_ids: c.string_ids };
            return out.map(|v| enc.encode(v));
        }
        for (a, f) in missed {
            let t = Target::account(&env, a.0).await.unwrap();
            let v = (
                env.feature_enabled(&t, &f).await.unwrap(),
                env.feature_allowed(&t, &f).await.unwrap(),
            );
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

/// Byte equality, except `assignment_visibility`: Rails builds it with
/// `students_with_visibility.pluck(:id)` and no ORDER BY, so its order is
/// whatever plan Postgres picks and isn't stable even between Rails runs.
fn same_json(rust: &str, ruby: &str) -> bool {
    fn canon(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    match x {
                        Value::Array(a) if k == "assignment_visibility" => a.sort_by_key(|e| e.to_string()),
                        _ => canon(x),
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(canon),
            _ => {}
        }
    }
    if rust == ruby {
        return true;
    }
    let (Ok(mut a), Ok(mut b)) = (serde_json::from_str::<Value>(rust), serde_json::from_str::<Value>(ruby)) else {
        return false;
    };
    canon(&mut a);
    canon(&mut b);
    a == b
}

async fn compare(s: &Setup, tamper: bool, limit_per_kind: usize) -> BTreeMap<String, Tally> {
    let mut by_kind: BTreeMap<String, Tally> = BTreeMap::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for c in &s.cases {
        let n = seen.entry(c.kind.clone()).or_default();
        if *n >= limit_per_kind {
            continue;
        }
        *n += 1;
        let t = by_kind.entry(c.kind.clone()).or_default();
        match rebuild(s, c, tamper).await {
            Ok(body) if same_json(&body, &c.json) => t.matched += 1,
            Ok(body) => t.mismatched.push(format!(
                "viewer={:?} string_ids={} args={}\n  ruby {}\n  rust {}",
                c.viewer, c.string_ids, c.args, c.json, body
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
    let mut total_cases = 0;
    let mut total_matched = 0;
    let mut total_unported = 0;
    for (kind, t) in &by_kind {
        let unported: usize = t.unported.values().sum();
        let n = t.matched + t.mismatched.len() + unported;
        total_cases += n;
        total_matched += t.matched;
        total_unported += unported;
        println!(
            "{kind}: {n} cases, {} matched, {} mismatched, {unported} unported {:?}",
            t.matched,
            t.mismatched.len(),
            t.unported
        );
        for m in t.mismatched.iter().take(5) {
            println!("  MISMATCH {m}");
        }
        bad += t.mismatched.len();
    }
    println!("TOTAL: {total_cases} cases, {total_matched} matched, {bad} mismatched, {total_unported} unported");
    assert_eq!(bad, 0, "mismatched cases");
}

#[tokio::test]
async fn a_tampered_row_is_caught() {
    let Some(s) = setup().await else { return };
    let by_kind = compare(&s, true, 40).await;
    let caught: usize = by_kind.values().map(|t| t.mismatched.len()).sum();
    let matched: usize = by_kind.values().map(|t| t.matched).sum();
    let unported: usize = by_kind.values().map(|t| t.unported.values().sum::<usize>()).sum();
    println!("tampered: {caught} caught, {matched} still matched, {unported} unported");
    // Note: locked_for on admin viewers stays unlocked even when unlock_at is tampered, so check caught > 0 and non-admin kinds caught!
    for (kind, t) in &by_kind {
        if kind != "locked_for" {
            assert_eq!(t.matched, 0, "tampering went unnoticed in {kind}");
        }
    }
    assert!(caught > 0, "tampering went unnoticed");
}
