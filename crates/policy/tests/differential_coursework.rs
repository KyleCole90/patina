//! Differential test for Assignment, Submission, DiscussionTopic, and DiscussionEntry.
//! Build the world with `rust/scripts/policy/world_coursework.sh`, then export
//! `CANVAS_POLICY_COURSEWORK_DATABASE_URL`.

use std::collections::{BTreeMap, HashMap, HashSet};

use canvas_policy::coursework_facts::{
    Assignment, CourseworkScope, DiscussionEntry, DiscussionTopic, Submission, load as load_cw,
};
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
            .unwrap_or_else(|| panic!("record_coursework.rb did not record {flag} on {account:?}"))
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
    let url = std::env::var("CANVAS_POLICY_COURSEWORK_DATABASE_URL")
        .expect("CANVAS_POLICY_COURSEWORK_DATABASE_URL; run rust/scripts/policy/world_coursework.sh");
    let pool = PgPool::connect(&url).await.unwrap();
    let all = |table: &str| {
        sqlx::query_scalar::<_, i64>(format!("SELECT id FROM public.{table}").leak())
            .fetch_all(&pool)
    };
    let scope = Scope {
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
    };
    let mut facts = load(&pool, &scope).await.unwrap();
    let cw_scope = CourseworkScope {
        assignments: all("assignments").await.unwrap(),
        submissions: all("submissions").await.unwrap(),
        discussion_topics: all("discussion_topics").await.unwrap(),
        discussion_entries: all("discussion_entries").await.unwrap(),
    };
    load_cw(&pool, &mut facts, &cw_scope).await.unwrap();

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

type MissKey = (String, String, bool);

#[derive(Default)]
struct Tally {
    triples: usize,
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
        "Assignment" => p.grants(&f.coursework.assignments[&object], user, right),
        "Submission" => p.grants(&f.coursework.submissions[&object], user, right),
        "DiscussionTopic" => p.grants(&f.coursework.discussion_topics[&object], user, right),
        "DiscussionEntry" => p.grants(&f.coursework.discussion_entries[&object], user, right),
        _ => unreachable!("{model}"),
    }
}

fn compare(w: &World, facts: &Facts) -> Tally {
    let now = w.now;
    let mut tally = Tally::default();
    for (model, object, user, granted) in &w.answers {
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
async fn matches_rails_coursework() {
    let w = world().await;
    let rust_rights = |model: &str| -> Vec<String> {
        let r: &[&str] = match model {
            "Assignment" => <Assignment as Model>::rights(),
            "Submission" => <Submission as Model>::rights(),
            "DiscussionTopic" => <DiscussionTopic as Model>::rights(),
            "DiscussionEntry" => <DiscussionEntry as Model>::rights(),
            _ => unreachable!("{model}"),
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

/// Negative control: flipping one published assignment to unpublished must
/// cause mismatches.
#[tokio::test]
async fn a_flipped_assignment_state_is_caught() {
    let w = world().await;
    let mut facts = w.facts.clone();
    let (&id, _) = facts
        .coursework
        .assignments
        .iter()
        .find(|(_, a)| a.published())
        .expect("the world has a published assignment");
    facts.coursework.assignments.get_mut(&id).unwrap().workflow_state = "unpublished".into();
    let tally = compare(&w, &facts);
    eprintln!("flipped Assignment {id} to unpublished");
    report(&tally);
    assert!(
        tally.missed() > 0,
        "flipping an assignment state changed no answer"
    );
}
