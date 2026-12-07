//! Differential gate for ContextModule and ContentTag policy rules against
//! Rails in canvas_policy_modules. Build the world with
//! `rust/scripts/policy/world_modules.sh`, then export
//! `CANVAS_POLICY_MODULES_DATABASE_URL`.

use std::collections::{BTreeMap, HashMap, HashSet};

use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::modules_facts::{ContentTag, ContextModule, ModulesScope, load_modules};
use canvas_policy::{Features, Model, Policy};
use sqlx::PgPool;

struct Recorded {
    flags: HashMap<(AccountId, String), (bool, bool)>,
    known: HashSet<String>,
}

impl Recorded {
    fn get(&self, account: AccountId, flag: &str) -> (bool, bool) {
        *self
            .flags
            .get(&(account, flag.to_string()))
            .unwrap_or_else(|| panic!("record_modules.rb did not record {flag} on {account:?}"))
    }
}

impl Features for Recorded {
    fn enabled(&self, account: AccountId, flag: &str) -> bool {
        self.get(account, flag).0
    }
    fn allowed(&self, account: AccountId, flag: &str) -> bool {
        self.get(account, flag).1
    }
    fn exists(&self, flag: &str) -> bool {
        self.known.contains(flag)
    }
}

struct World {
    facts: Facts,
    features: Recorded,
    answers: Vec<(String, i64, i64, HashSet<String>)>,
    rights: BTreeMap<String, Vec<String>>,
    singles: Vec<(String, i64, i64, String, bool)>,
    /// The instant Rails was frozen at while recording (`policy_clock`,
    /// written by rust/scripts/policy/frozen.rb).
    now: chrono::NaiveDateTime,
}

async fn world() -> World {
    let url = std::env::var("CANVAS_POLICY_MODULES_DATABASE_URL")
        .expect("CANVAS_POLICY_MODULES_DATABASE_URL; run rust/scripts/policy/world_modules.sh");
    let pool = PgPool::connect(&url).await.unwrap();
    let all = |table: &str| {
        sqlx::query_scalar::<_, i64>(format!("SELECT id FROM public.{table}").leak())
            .fetch_all(&pool)
    };
    let scope = ModulesScope {
        users: all("users").await.unwrap().into_iter().map(UserId).collect(),
        accounts: all("accounts")
            .await
            .unwrap()
            .into_iter()
            .map(AccountId)
            .collect(),
        courses: all("courses")
            .await
            .unwrap()
            .into_iter()
            .map(CourseId)
            .collect(),
        context_modules: all("context_modules").await.unwrap(),
        content_tags: all("content_tags").await.unwrap(),
    };
    let facts = load_modules(&pool, &scope).await.unwrap();

    let frows: Vec<(i64, String, bool, bool, bool)> = sqlx::query_as(
        "SELECT account_id, flag, enabled, allowed, known FROM public.policy_features",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut flags = HashMap::new();
    let mut known = HashSet::new();
    for (a, f, e, al, k) in frows {
        flags.insert((AccountId(a), f.clone()), (e, al));
        if k {
            known.insert(f);
        }
    }

    let rrows: Vec<(String, String)> =
        sqlx::query_as("SELECT model, \"right\" FROM public.policy_rights ORDER BY model, \"right\"")
            .fetch_all(&pool)
            .await
            .unwrap();
    let mut rights: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (m, r) in rrows {
        rights.entry(m).or_default().push(r);
    }

    let arows: Vec<(String, i64, i64, Vec<String>)> = sqlx::query_as(
        "SELECT model, object_id, user_id, granted FROM public.policy_answers ORDER BY model, object_id, user_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let answers = arows
        .into_iter()
        .map(|(m, o, u, g)| (m, o, u, g.into_iter().collect()))
        .collect();

    let singles: Vec<(String, i64, i64, String, bool)> = sqlx::query_as(
        "SELECT model, object_id, user_id, \"right\", granted FROM public.policy_single",
    )
    .fetch_all(&pool)
    .await
    .unwrap();

    World {
        facts,
        features: Recorded { flags, known },
        answers,
        rights,
        singles,
        now: sqlx::query_scalar("SELECT now FROM public.policy_clock")
            .fetch_one(&pool)
            .await
            .expect("no policy_clock: rebuild the world (rust/scripts/policy/frozen.rb)"),
    }
}

fn check(p: &Policy<'_>, model: &str, id: i64, user: Option<UserId>) -> HashSet<String> {
    match model {
        "ContextModule" => p
            .check_policy(p.context_module(id), user)
            .into_iter()
            .map(String::from)
            .collect(),
        "ContentTag" => p
            .check_policy(p.content_tag(id), user)
            .into_iter()
            .map(String::from)
            .collect(),
        other => panic!("unexpected model {other}"),
    }
}

fn grants(p: &Policy<'_>, model: &str, id: i64, user: Option<UserId>, right: &str) -> bool {
    match model {
        "ContextModule" => p.grants(p.context_module(id), user, right),
        "ContentTag" => p.grants(p.content_tag(id), user, right),
        other => panic!("unexpected model {other}"),
    }
}

#[tokio::test]
async fn matches_rails() {
    let w = world().await;
    let p = Policy::new(&w.facts, &w.features, w.now);

    assert_eq!(
        ContextModule::rights()
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>(),
        w.rights["ContextModule"]
    );
    assert_eq!(
        ContentTag::rights()
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>(),
        w.rights["ContentTag"]
    );

    let mut mismatches = Vec::new();
    let mut triples = 0usize;
    for (model, id, uid, expected) in &w.answers {
        let user = (*uid != 0).then_some(UserId(*uid));
        let got = check(&p, model, *id, user);
        triples += w.rights[model].len();
        if &got != expected {
            let extra: Vec<_> = got.difference(expected).collect();
            let missing: Vec<_> = expected.difference(&got).collect();
            mismatches.push(format!(
                "{model}#{id} user={uid}: extra={extra:?} missing={missing:?}"
            ));
        }
    }
    for (model, id, uid, right, expected) in &w.singles {
        let user = (*uid != 0).then_some(UserId(*uid));
        let got = grants(&p, model, *id, user, right);
        if got != *expected {
            mismatches.push(format!(
                "single {model}#{id} user={uid} right={right}: got={got} expected={expected}"
            ));
        }
    }

    println!(
        "checked {} pairs ({} triples) + {} singles, {} mismatches",
        w.answers.len(),
        triples,
        w.singles.len(),
        mismatches.len()
    );
    if !mismatches.is_empty() {
        for m in mismatches.iter().take(30) {
            eprintln!("  MISMATCH: {m}");
        }
        panic!("{} mismatches against Rails", mismatches.len());
    }
}
