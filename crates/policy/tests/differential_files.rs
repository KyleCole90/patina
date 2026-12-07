//! Differential gate for `Folder` and `Attachment` policy rules against Rails
//! in `canvas_policy_files`. Run `rust/scripts/files/policy_diff.sh` to seed,
//! record, and execute.

use std::collections::{BTreeMap, HashMap, HashSet};

use canvas_policy::facts::Facts;
use canvas_policy::files_facts::{Attachment, FilesScope, Folder, load_files};
use canvas_policy::ids::{AccountId, CourseId, UserId};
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
            .unwrap_or_else(|| panic!("record_policy.rb did not record {flag} on {account:?}"))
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

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("CANVAS_POLICY_FILES_DATABASE_URL") else {
        eprintln!("CANVAS_POLICY_FILES_DATABASE_URL not set; run rust/scripts/files/policy_diff.sh");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let all = |table: &str| {
        sqlx::query_scalar::<_, i64>(format!("SELECT id FROM public.{table}").leak())
            .fetch_all(&pool)
    };
    let scope = FilesScope {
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
        groups: all("groups").await.unwrap(),
        folders: all("folders").await.unwrap(),
        attachments: all("attachments").await.unwrap(),
    };
    let facts = load_files(&pool, &scope).await.unwrap();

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
    Some(World {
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
    })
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
        "Folder" => p.grants(&f.files.folders[&object], user, right),
        "Attachment" => p.grants(&f.files.attachments[&object], user, right),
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
async fn matches_rails() {
    let Some(w) = world().await else { return };
    for (model, rails_rights) in &w.rights {
        let rust_r: &[&str] = match model.as_str() {
            "Folder" => <Folder as Model>::rights(),
            "Attachment" => <Attachment as Model>::rights(),
            _ => unreachable!("{model}"),
        };
        let rust_set: Vec<String> = rust_r.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(rails_rights, &rust_set, "right list differs for {model}");
    }
    let tally = compare(&w, &w.facts);
    report(&tally);
    assert_eq!(tally.missed(), 0, "policy mismatches");

    let now = w.now;
    for (model, object, user, right, rails) in &w.singles {
        let p = Policy::new(&w.facts, &w.features, now);
        let user = (*user != 0).then_some(UserId(*user));
        assert_eq!(
            answer(&p, &w.facts, model, *object, user, right),
            *rails,
            "single mismatch {model}#{right} obj={object} user={user:?}"
        );
    }
}

#[tokio::test]
async fn a_flipped_lock_is_caught() {
    let Some(w) = world().await else { return };
    let mut facts = w.facts.clone();
    for f in facts.files.folders.values_mut() {
        f.locked = !f.locked;
    }
    for a in facts.files.attachments.values_mut() {
        a.locked = !a.locked;
    }
    let tally = compare(&w, &facts);
    eprintln!("negative control: {} mismatches caught", tally.missed());
    assert!(tally.missed() > 0, "flipping locked flags went unnoticed");
}
