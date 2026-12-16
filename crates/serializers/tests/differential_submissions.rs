//! Byte-differential gate for extended submission serializers (`submissions_ext`):
//! `full_submission_json` (comments, html comments, has_postable_comments, attachments,
//! rubric_assessment, full_rubric_assessment, submission_history, read_state),
//! `assessment_request_json`, and `anonymous_user_display_json`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use canvas_db::submissions_rows as sdb;
use canvas_flags::{Env, Environment, Registry, Target};
use canvas_policy::coursework_facts;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::AccountId;
use canvas_policy::{Features, Policy};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submission::SubmissionArgs;
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, anonymous_user_display_json, assessment_request_json,
    full_submission_json,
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

fn load_cases(dir: &Path) -> Vec<Case> {
    let text = std::fs::read_to_string(dir.join("cases.jsonl")).expect("read cases.jsonl");
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let v: Value = serde_json::from_str(l).expect("parse case json");
            let now = chrono::DateTime::parse_from_rfc3339(v["now"].as_str().unwrap())
                .unwrap()
                .naive_utc();
            Case {
                kind: v["kind"].as_str().unwrap().to_string(),
                viewer: v["viewer"].as_i64(),
                string_ids: v["string_ids"].as_bool().unwrap_or(false),
                now,
                args: v["args"].clone(),
                json: v["json"].as_str().unwrap().to_string(),
            }
        })
        .collect()
}

async fn run_case(
    pool: &PgPool,
    reg: &Registry,
    site_admin: i64,
    domain_root: i64,
    c: &Case,
    tamper: bool,
) -> Result<String, ProjectionError> {
    let asg_id = c.args["assignment"].as_i64().unwrap();
    let sub_id = c.args["submission"].as_i64().unwrap();
    let includes = strings(&c.args["includes"]);

    // First load submission + extra rows to discover extra users (comment authors, assessors, etc.)
    let base_need = AssignmentNeed {
        assignments: vec![asg_id],
        submissions: vec![sub_id],
        viewer: c.viewer,
        include_needs_grading: true,
        ..AssignmentNeed::default()
    };
    let tmp_rows = AssignmentRows::load(pool, &base_need, domain_root, c.now)
        .await
        .unwrap();

    let extras_need = SubmissionExtrasNeed {
        submissions: vec![sub_id],
        assignments: vec![asg_id],
        include_comments: true,
        include_attachments: true,
        include_canvadoc_id: includes.iter().any(|s| s == "canvadoc_document_id"),
        include_rubric_assessment: includes.iter().any(|s| s == "rubric_assessment"),
        include_full_rubric_assessment: includes.iter().any(|s| s == "full_rubric_assessment"),
        include_history: includes.iter().any(|s| s == "submission_history"),
        include_read_state: includes.iter().any(|s| s == "read_state"),
        include_anonymous_identities: c.kind == "anonymous_user_display",
        viewer: c.viewer,
        ..SubmissionExtrasNeed::default()
    };
    let mut extras = SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root)
        .await
        .unwrap();

    let mut extra_users = extras.extra_user_ids.clone();
    let mut ar_row = None;
    if c.kind == "assessment_request" {
        let ar_id = c.args["assessment_request"].as_i64().unwrap();
        let all = sdb::assessment_requests_for_assignment(pool, asg_id, Some(sub_id), None)
            .await
            .unwrap();
        let found = all.into_iter().find(|r| r.id == ar_id).unwrap();
        extra_users.push(found.user_id);
        extra_users.push(found.assessor_id);
        ar_row = Some(found);
    }

    let mut final_need = base_need;
    final_need.users.extend(extra_users);
    let mut rows = AssignmentRows::load(pool, &final_need, domain_root, c.now)
        .await
        .unwrap();

    if tamper {
        for cs in extras.comments_by_submission.values_mut() {
            for cm in cs {
                cm.comment = Some("TAMPERED".into());
            }
        }
        if let Some(s) = rows.submissions.get_mut(&sub_id) {
            s.grade = Some("TAMPERED".into());
        }
        for map in extras.anonymous_student_numbers.values_mut() {
            for v in map.values_mut() {
                *v += 99;
            }
        }
        if let Some(ref mut ar) = ar_row {
            ar.workflow_state = "tampered".into();
        }
    }

    let (mut gscope, cw_scope) = rows.policy_scopes(c.viewer, domain_root);
    gscope.accounts.push(AccountId(site_admin));
    let fscope = extras.files_scope(c.viewer, domain_root);
    let mut facts = load_groups(pool, &gscope).await.unwrap();
    coursework_facts::load(pool, &mut facts, &cw_scope).await.unwrap();
    facts.files = load_files(pool, &fscope).await.unwrap().files;

    let env = Env {
        pool,
        registry: reg,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: true,
    };
    let mut known: HashMap<(AccountId, String), (bool, bool)> = HashMap::new();
    let json_map = loop {
        let flags = Flags {
            registry: reg,
            known: known.clone(),
            missed: RefCell::new(HashSet::new()),
        };
        let p = Policy::new(&facts, &flags, c.now);
        let view = View {
            p: &p,
            rows: &rows.base,
            viewer: c.viewer,
            domain_root,
            origin: "http://www.example.com",
        };
        let av = AssignmentView {
            view: &view,
            rows: &rows,
            encryption_key: TEST_ENC_KEY,
            jwt_key: Some(TEST_JWT_KEY),
        };
        let res = match c.kind.as_str() {
            "submission" => full_submission_json(
                &av,
                &extras,
                &SubmissionArgs {
                    submission: sub_id,
                    assignment: asg_id,
                    includes: &includes,
                    response_fields: None,
                    exclude_response_fields: &[],
                    anonymize_user_id: false,
                },
            )
            .map(|(m, _)| m),
            "assessment_request" => assessment_request_json(
                &av,
                &extras,
                ar_row.as_ref().unwrap(),
                &rows.submissions[&sub_id],
                &rows.assignments[&asg_id],
                &includes,
            ),
            "anonymous_user_display" => {
                let s = &rows.submissions[&sub_id];
                anonymous_user_display_json(&extras, asg_id, s.user_id, s.anonymous_id.as_deref())
            }
            other => panic!("unknown kind {other}"),
        };
        let missed: Vec<_> = flags.missed.into_inner().into_iter().collect();
        if missed.is_empty() {
            break res?;
        }
        for (aid, fname) in missed {
            let t = Target::account(&env, aid.0).await.unwrap();
            let ev = (
                env.feature_enabled(&t, &fname).await.unwrap(),
                env.feature_allowed(&t, &fname).await.unwrap(),
            );
            known.insert((aid, fname), ev);
        }
    };

    let enc = Encoding {
        string_ids: c.string_ids,
    };
    Ok(enc.encode(Value::Object(json_map)))
}

#[tokio::test]
async fn matches_rails_and_catches_tampering() {
    let Ok(url) = std::env::var("CANVAS_SUBMISSIONS_SER_DATABASE_URL") else {
        eprintln!("skipping differential_submissions (CANVAS_SUBMISSIONS_SER_DATABASE_URL unset)");
        return;
    };
    let cases_dir = std::env::var("CANVAS_SUBMISSIONS_SER_CASES").expect("CASES env");
    let pool = PgPool::connect(&url).await.expect("connect db");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let reg = Registry::load(&[&root.join("config/feature_flags")], Environment::Ci).unwrap();
    let site_admin = canvas_db::accounts::special(&pool, "site_admin").await.unwrap().unwrap().id;
    let domain_root = canvas_db::accounts::special(&pool, "default").await.unwrap().unwrap().id;

    let cases = load_cases(Path::new(&cases_dir));
    let mut by_kind: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut diffs = Vec::new();
    let mut unported_reasons: BTreeMap<String, usize> = BTreeMap::new();

    for (i, c) in cases.iter().enumerate() {
        let entry = by_kind.entry(c.kind.clone()).or_default();
        match run_case(&pool, &reg, site_admin, domain_root, c, false).await {
            Ok(got) => {
                if got == c.json {
                    entry.0 += 1;
                } else {
                    entry.1 += 1;
                    if diffs.len() < 10 {
                        diffs.push(format!(
                            "case #{i} kind={} viewer={:?} str={} args={}\n  RAILS: {}\n  RUST : {}",
                            c.kind, c.viewer, c.string_ids, c.args, c.json, got
                        ));
                    }
                }
            }
            Err(why) => {
                entry.2 += 1;
                *unported_reasons.entry(format!("{why:?}")).or_default() += 1;
            }
        }
    }

    let mut total_m = 0;
    let mut total_d = 0;
    let mut total_u = 0;
    for (k, (m, d, u)) in &by_kind {
        println!("{k}: {m} match, {d} differ, {u} unported");
        total_m += m;
        total_d += d;
        total_u += u;
    }
    println!("TOTAL: {total_m} match, {total_d} differ, {total_u} unported");
    if !unported_reasons.is_empty() {
        println!("ProjectionError reasons: {unported_reasons:?}");
    }
    for d in &diffs {
        eprintln!("{d}");
    }
    assert_eq!(total_d, 0, "{total_d} serializer diffs");
    assert!(total_m > 0, "expected matched cases");

    // Negative control: tampered rows must be caught
    let mut caught = 0;
    for c in cases.iter().take(20) {
        if let Ok(got) = run_case(&pool, &reg, site_admin, domain_root, c, true).await {
            if got != c.json {
                caught += 1;
            }
        }
    }
    println!("Negative control: {caught}/20 tampered cases caught");
    assert!(caught >= 15, "negative control caught too few: {caught}");
}
