//! Differential gate for `module_json` and `module_item_json`
//! (`rust/scripts/serializers-modules/run.sh`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use canvas_db::modules_rows as mdb;
use canvas_flags::{Env, Environment, Registry, Target};
use canvas_policy::coursework_facts;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::modules_facts;
use canvas_policy::{Features, Policy};
use canvas_serializers::assignment::AssignmentView;
use canvas_serializers::context_module::{ModuleArgs, ModuleItemArgs, ModuleNeed, ModuleRows, ModuleView};
use canvas_serializers::context_module::ModuleError;
use canvas_serializers::{Unported, View};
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

async fn settle_flags(
    pool: &PgPool,
    registry: &Registry,
    site_admin: i64,
    domain_root: i64,
    known: &mut HashMap<(AccountId, String), (bool, bool)>,
    missed: HashSet<(AccountId, String)>,
) {
    let env = Env {
        pool,
        registry,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: true,
    };
    for (acc, flag) in missed {
        let tgt = Target::load(&env, canvas_db::feature_flags::ContextRef::Account(acc.0))
            .await
            .unwrap();
        let (en, al) = match tgt {
            Some(t) => (
                env.feature_enabled(&t, &flag).await.unwrap(),
                env.feature_allowed(&t, &flag).await.unwrap(),
            ),
            None => (false, false),
        };
        known.insert((acc, flag), (en, al));
    }
}

#[tokio::test]
async fn modules_serializers_match_rails() {
    let url = std::env::var("CANVAS_SERIALIZERS_MOD_DATABASE_URL")
        .expect("CANVAS_SERIALIZERS_MOD_DATABASE_URL; run rust/scripts/serializers-modules/run.sh");
    let cases_dir = std::env::var("CANVAS_SERIALIZERS_MOD_CASES")
        .expect("CANVAS_SERIALIZERS_MOD_CASES");
    let pool = PgPool::connect(&url).await.unwrap();
    let registry = Registry::load(&[Path::new("../../../config/feature_flags")], Environment::Test).unwrap();
    let site_admin = canvas_db::accounts::special(&pool, "site_admin")
        .await
        .unwrap()
        .unwrap()
        .id;
    let domain_root = canvas_db::accounts::special(&pool, "default")
        .await
        .unwrap()
        .unwrap()
        .id;

    let mut cases = Vec::new();
    for file in ["module.jsonl", "module_item.jsonl"] {
        let p = Path::new(&cases_dir).join(file);
        if !p.exists() {
            continue;
        }
        for line in std::fs::read_to_string(&p).unwrap().lines() {
            if line.trim().is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(line).unwrap();
            let now = chrono::NaiveDateTime::parse_from_str(
                v["now"].as_str().unwrap(),
                "%Y-%m-%dT%H:%M:%SZ",
            )
            .unwrap();
            cases.push(Case {
                kind: v["kind"].as_str().unwrap().to_string(),
                viewer: v["viewer"].as_i64(),
                string_ids: v["string_ids"].as_bool().unwrap(),
                now,
                args: v["args"].clone(),
                json: v["json"].as_str().unwrap().to_string(),
            });
        }
    }

    let mut known_flags: HashMap<(AccountId, String), (bool, bool)> = HashMap::new();
    let mut matched = 0usize;
    let mut unported: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut diffs = Vec::new();
    let mut by_kind: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();

    for c in &cases {
        let course_id = c.args["course_id"].as_i64().unwrap();
        let includes = strings(&c.args["includes"]);
        let inc_details = includes.iter().any(|s| s == "content_details");
        let inc_dur = includes.iter().any(|s| s == "estimated_durations");

        let need = match c.kind.as_str() {
            "module" => ModuleNeed {
                course_id,
                modules: vec![c.args["module_id"].as_i64().unwrap()],
                tags: vec![],
                viewer: c.viewer,
                include_content_details: inc_details,
                include_estimated_durations: inc_dur,
                load_module_tags: true,
                include_unpublished_tags: true,
                filter_da: c.viewer.is_some(),
                da_user_ids: c.viewer.into_iter().collect(),
            },
            "module_item" => ModuleNeed {
                course_id,
                modules: vec![c.args["module_id"].as_i64().unwrap()],
                tags: vec![c.args["tag_id"].as_i64().unwrap()],
                viewer: c.viewer,
                include_content_details: inc_details,
                include_estimated_durations: inc_dur,
                load_module_tags: false,
                include_unpublished_tags: true,
                filter_da: false,
                da_user_ids: vec![],
            },
            other => panic!("unknown kind {other}"),
        };

        let mrows = ModuleRows::load(&pool, &need, domain_root, c.now).await.unwrap();
        let prog = match c.args["progression_id"].as_i64() {
            Some(pid) => sqlx::query_as::<_, mdb::ProgressionRow>(
                "SELECT id, context_module_id, user_id, requirements_met, workflow_state,
                        created_at, updated_at, collapsed, current_position, completed_at,
                        current, lock_version, evaluated_at, incomplete_requirements, root_account_id
                 FROM public.context_module_progressions WHERE id = $1",
            )
            .bind(pid)
            .fetch_optional(&pool)
            .await
            .unwrap(),
            None => None,
        };

        // Load policy facts (base + coursework if assignments loaded + modules)
        let (mut gscope, cw_scope) = match &mrows.assignment_rows {
            Some(ar) => ar.policy_scopes(c.viewer, domain_root),
            None => (GroupScope::default(), Default::default()),
        };
        if let Some(u) = c.viewer {
            gscope.users.push(UserId(u));
        }
        gscope.courses.push(CourseId(course_id));
        gscope.accounts.extend([AccountId(site_admin), AccountId(domain_root)]);
        let mut facts = load_groups(&pool, &gscope).await.unwrap();
        if mrows.assignment_rows.is_some() {
            coursework_facts::load(&pool, &mut facts, &cw_scope)
                .await
                .unwrap();
        }
        let mod_ids: Vec<i64> = mrows.modules.keys().copied().collect();
        let tag_ids: Vec<i64> = mrows.tags.keys().copied().collect();
        modules_facts::load_into(&pool, &mut facts, &mod_ids, &tag_ids)
            .await
            .unwrap();

        let res = loop {
            let flags = Flags {
                registry: &registry,
                known: known_flags.clone(),
                missed: RefCell::new(HashSet::new()),
            };
            let p = Policy::new(&facts, &flags, c.now);
            let base_view = mrows.assignment_rows.as_ref().map(|ar| View {
                p: &p,
                rows: &ar.base,
                viewer: c.viewer,
                domain_root,
                origin: "http://www.example.com",
            });
            let av = mrows.assignment_rows.as_ref().zip(base_view.as_ref()).map(|(ar, v)| {
                AssignmentView {
                    view: v,
                    rows: ar,
                    encryption_key: TEST_ENC_KEY,
                    jwt_key: Some(TEST_JWT_KEY),
                }
            });
            let mv = ModuleView {
                p: &p,
                rows: &mrows,
                assignment_view: av,
                viewer: c.viewer,
                domain_root,
                origin: "http://www.example.com",
                now: c.now,
            };
            let out: Result<Value, ModuleError> = match c.kind.as_str() {
                "module" => mv
                    .module_json(&ModuleArgs {
                        module_id: c.args["module_id"].as_i64().unwrap(),
                        progression: prog.as_ref(),
                        includes: &includes,
                        can_view_published: c.args["can_view_published"].as_bool().unwrap_or(false),
                        can_have_estimated_time: c.args["can_have_estimated_time"]
                            .as_bool()
                            .unwrap_or(false),
                        can_have_requirement_count: c.args["can_have_requirement_count"]
                            .as_bool()
                            .unwrap_or(false),
                        search_term: c.args["search_term"].as_str(),
                        frame_external_urls: c.args["frame_external_urls"]
                            .as_bool()
                            .unwrap_or(false),
                        only: None,
                    })
                    .map(|opt| opt.map(Value::Object).unwrap_or(Value::Null)),
                "module_item" => mv
                    .module_item_json(&ModuleItemArgs {
                        tag_id: c.args["tag_id"].as_i64().unwrap(),
                        module_id: Some(c.args["module_id"].as_i64().unwrap()),
                        progression: prog.as_ref(),
                        includes: &includes,
                        can_view_published: c.args["can_view_published"].as_bool(),
                        can_have_estimated_time: c.args["can_have_estimated_time"]
                            .as_bool()
                            .unwrap_or(false),
                        frame_external_urls: c.args["frame_external_urls"]
                            .as_bool()
                            .unwrap_or(false),
                        only: None,
                        for_admin: false,
                    })
                    .map(Value::Object),
                _ => unreachable!(),
            };
            let missed = flags.missed.into_inner();
            if missed.is_empty() {
                break out;
            }
            settle_flags(
                &pool,
                &registry,
                site_admin,
                domain_root,
                &mut known_flags,
                missed,
            )
            .await;
        };

        let entry = by_kind.entry(c.kind.clone()).or_default();
        match res {
            Ok(val) => {
                let enc = Encoding {
                    string_ids: c.string_ids,
                };
                let got = enc.encode(val);
                if got == c.json {
                    matched += 1;
                    entry.0 += 1;
                } else {
                    entry.1 += 1;
                    diffs.push(format!(
                        "{} viewer={:?} string_ids={} args={}\n  rails: {}\n  rust:  {}",
                        c.kind, c.viewer, c.string_ids, c.args, c.json, got
                    ));
                }
            }
            Err(ModuleError::Stored(e)) => panic!("unexpected module YAML error: {e}"),
            Err(ModuleError::Unported(Unported(reason))) => {
                *unported.entry(reason).or_default() += 1;
                entry.2 += 1;
            }
        }
    }

    println!(
        "modules serializer differential: {} total, {} match, {} differ, {} unported",
        cases.len(),
        matched,
        diffs.len(),
        unported.values().sum::<usize>()
    );
    for (k, (m, d, u)) in &by_kind {
        println!("  {k}: {m} match, {d} differ, {u} unported");
    }
    for (reason, cnt) in &unported {
        println!("  Unported({reason}): {cnt}");
    }
    if !diffs.is_empty() {
        for d in diffs.iter().take(15) {
            eprintln!("DIFF:\n{d}");
        }
        panic!("{} diffs against Rails", diffs.len());
    }
}
