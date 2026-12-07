//! The gate for crate policy: every `rights_status` answer Rails recorded for
//! the seeded world in canvas_policy_test must match. Build the world with
//! rust/scripts/policy/world.sh, then export the URL it prints.

use std::collections::{BTreeMap, HashMap, HashSet};

use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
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
            .unwrap_or_else(|| panic!("record.rb did not record {flag} on {account:?}"))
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
    /// `(model, object, user)` -> rights Rails granted; user 0 is nil.
    answers: Vec<(String, i64, i64, HashSet<String>)>,
    rights: BTreeMap<String, Vec<String>>,
    singles: Vec<(String, i64, i64, String, bool)>,
    /// The instant Rails was frozen at while recording (`policy_clock`,
    /// written by rust/scripts/policy/frozen.rb).
    now: chrono::NaiveDateTime,
}

async fn world() -> World {
    let url = std::env::var("CANVAS_POLICY_TEST_DATABASE_URL")
        .expect("CANVAS_POLICY_TEST_DATABASE_URL; run rust/scripts/policy/world.sh");
    let pool = PgPool::connect(&url).await.unwrap();
    let all = |table: &str| {
        sqlx::query_scalar::<_, i64>(format!("SELECT id FROM public.{table}").leak())
            .fetch_all(&pool)
    };
    let scope = Scope {
        users: all("users")
            .await
            .unwrap()
            .into_iter()
            .map(UserId)
            .collect(),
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
    };
    let facts = load(&pool, &scope).await.unwrap();

    let flags: Vec<(i64, String, bool, bool, bool)> = sqlx::query_as(
        "SELECT account_id, flag, enabled, allowed, known FROM public.policy_features",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let features = Recorded {
        known: flags.iter().filter(|f| f.4).map(|f| f.1.clone()).collect(),
        flags: flags
            .into_iter()
            .map(|(a, f, e, al, _)| ((AccountId(a), f), (e, al)))
            .collect(),
    };
    let answers: Vec<(String, i64, i64, Vec<String>)> = sqlx::query_as(
        "SELECT model, object_id, user_id, granted FROM public.policy_answers ORDER BY 1, 2, 3",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut rights = BTreeMap::<String, Vec<String>>::new();
    let rows: Vec<(String, String)> =
        sqlx::query_as(r#"SELECT model, "right" FROM public.policy_rights ORDER BY 1, 2"#)
            .fetch_all(&pool)
            .await
            .unwrap();
    for (model, right) in rows {
        rights.entry(model).or_default().push(right);
    }
    let singles = sqlx::query_as(
        r#"SELECT model, object_id, user_id, "right", granted FROM public.policy_single"#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    World {
        facts,
        features,
        answers: answers
            .into_iter()
            .map(|(m, o, u, g)| (m, o, u, g.into_iter().collect()))
            .collect(),
        rights,
        singles,
        now: sqlx::query_scalar("SELECT now FROM public.policy_clock")
            .fetch_one(&pool)
            .await
            .expect("no policy_clock: rebuild the world (rust/scripts/policy/frozen.rb)"),
    }
}

/// `(model, right, rails answer)`
type MissKey = (String, String, bool);

#[derive(Default)]
struct Tally {
    triples: usize,
    /// `(model, right, rails answer)` -> mismatch count and an example pair.
    misses: BTreeMap<MissKey, (usize, (i64, i64))>,
}

impl Tally {
    fn missed(&self) -> usize {
        self.misses.values().map(|m| m.0).sum()
    }
}

fn answer(
    p: &Policy<'_>,
    f: &Facts,
    model: &str,
    object: i64,
    user: Option<UserId>,
    right: &str,
) -> bool {
    match model {
        "Account" => p.grants(&f.accounts[&AccountId(object)], user, right),
        "Course" => p.grants(&f.courses[&CourseId(object)], user, right),
        "User" => p.grants(&f.users[&UserId(object)], user, right),
        _ => unreachable!("{model}"),
    }
}

fn compare(w: &World, facts: &Facts) -> Tally {
    let now = w.now;
    let mut tally = Tally::default();
    for (model, object, user, granted) in &w.answers {
        // one Policy per (object, user), as one request would have
        let p = Policy::new(facts, &w.features, now);
        let user = (*user != 0).then_some(UserId(*user));
        for right in &w.rights[model] {
            let rails = granted.contains(right);
            tally.triples += 1;
            if answer(&p, facts, model, *object, user, right) != rails {
                let e = tally
                    .misses
                    .entry((model.clone(), right.clone(), rails))
                    .or_insert((0, (*object, user.map_or(0, |u| u.0))));
                e.0 += 1;
            }
        }
    }
    tally
}

fn report(t: &Tally) {
    let missed = t.missed();
    eprintln!(
        "{} triples, {} mismatches, match rate {:.4}%",
        t.triples,
        missed,
        100.0 * (t.triples - missed) as f64 / t.triples as f64
    );
    for ((model, right, rails), (n, (object, user))) in &t.misses {
        eprintln!("  {model}#{right}: {n} (Rails {rails}), e.g. object {object} user {user}");
    }
}

#[tokio::test]
async fn matches_rails() {
    let w = world().await;
    let rust_rights = |model: &str| -> Vec<String> {
        let r: &[&str] = match model {
            "Account" => <canvas_policy::facts::Account as Model>::rights(),
            "Course" => <canvas_policy::facts::Course as Model>::rights(),
            _ => <canvas_policy::facts::User as Model>::rights(),
        };
        r.iter().map(|s| s.to_string()).collect()
    };
    for (model, rights) in &w.rights {
        let mut rails = rights.clone();
        rails.sort();
        assert_eq!(
            rust_rights(model),
            rails,
            "{model}: Rust rule tables name different rights than Rails' policy"
        );
    }

    let tally = compare(&w, &w.facts);
    report(&tally);

    let now = w.now;
    let single_misses: Vec<_> = w
        .singles
        .iter()
        .filter(|(m, o, u, r, g)| {
            let p = Policy::new(&w.facts, &w.features, now);
            answer(&p, &w.facts, m, *o, (*u != 0).then_some(UserId(*u)), r) != *g
        })
        .collect();
    eprintln!(
        "{} grants_right? singles, {} mismatches",
        w.singles.len(),
        single_misses.len()
    );
    assert!(tally.triples >= 20_000);
    assert_eq!(tally.missed(), 0, "Rust disagrees with Rails");
    assert!(single_misses.is_empty(), "{single_misses:?}");
}

/// The gate can fail: flipping one override an admin depends on must show
/// up as mismatches.
#[tokio::test]
async fn a_flipped_override_is_caught() {
    let w = world().await;
    let mut facts = w.facts.clone();
    let key = facts
        .overrides
        .keys()
        .filter(|(account, role, perm)| {
            perm == "read_roster"
                && facts
                    .account_users
                    .iter()
                    .any(|au| au.active && au.account == *account && au.role == *role)
        })
        .min()
        .cloned()
        .expect("the world has a read_roster override on an admin's own account and role");
    let row = facts.overrides.get_mut(&key).unwrap();
    row.enabled = !row.enabled;
    let tally = compare(&w, &facts);
    eprintln!(
        "flipped {key:?} to enabled={}",
        facts.overrides[&key].enabled
    );
    report(&tally);
    assert!(tally.missed() > 0, "flipping an override changed no answer");
}
