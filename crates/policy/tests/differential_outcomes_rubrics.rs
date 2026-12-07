//! Differential test for `LearningOutcome`, `Rubric`, `RubricAssociation`,
//! `LiveAssessments::Assessment`, and `LiveAssessments::Result`.
//! Build the world with `rust/scripts/policy/world_outcomes_rubrics.sh`, then export
//! `CANVAS_POLICY_OUTCOMES_RUBRICS_DATABASE_URL`.

use std::collections::{BTreeMap, HashMap, HashSet};

use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use canvas_policy::outcomes_rubrics_facts::{
    LearningOutcome, LiveAssessment, LiveAssessmentResult, OutcomesRubricsScope, Rubric,
    RubricAssociation, load as load_or,
};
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
            .unwrap_or_else(|| panic!("record_outcomes_rubrics.rb did not record {flag} on {account:?}"))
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
    let url = std::env::var("CANVAS_POLICY_OUTCOMES_RUBRICS_DATABASE_URL").expect(
        "CANVAS_POLICY_OUTCOMES_RUBRICS_DATABASE_URL; run rust/scripts/policy/world_outcomes_rubrics.sh",
    );
    let pool = PgPool::connect(&url).await.unwrap();
    let all = |table: &str| {
        sqlx::query_scalar::<_, i64>(format!("SELECT id FROM public.{table}").leak())
            .fetch_all(&pool)
    };
    let scope = Scope {
        users: all("users").await.unwrap().into_iter().map(UserId).collect(),
        accounts: all("accounts").await.unwrap().into_iter().map(AccountId).collect(),
        courses: all("courses").await.unwrap().into_iter().map(CourseId).collect(),
    };
    let mut facts = load(&pool, &scope).await.unwrap();
    let or_scope = OutcomesRubricsScope {
        learning_outcomes: all("learning_outcomes").await.unwrap(),
        rubrics: all("rubrics").await.unwrap(),
        rubric_associations: all("rubric_associations").await.unwrap(),
        live_assessments: all("live_assessments_assessments").await.unwrap(),
        live_assessment_results: all("live_assessments_results").await.unwrap(),
    };
    load_or(&pool, &mut facts, &or_scope).await.unwrap();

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

fn answer(
    p: &Policy<'_>,
    f: &Facts,
    model: &str,
    object: i64,
    user: Option<UserId>,
    right: &str,
) -> bool {
    match model {
        "LearningOutcome" => p.grants(&f.outcomes_rubrics.learning_outcomes[&object], user, right),
        "Rubric" => p.grants(&f.outcomes_rubrics.rubrics[&object], user, right),
        "RubricAssociation" => {
            p.grants(&f.outcomes_rubrics.rubric_associations[&object], user, right)
        }
        "LiveAssessments::Assessment" => {
            p.grants(&f.outcomes_rubrics.live_assessments[&object], user, right)
        }
        "LiveAssessments::Result" => {
            p.grants(&f.outcomes_rubrics.live_assessment_results[&object], user, right)
        }
        other => panic!("unexpected model {other}"),
    }
}

fn rust_rights(model: &str) -> &'static [&'static str] {
    match model {
        "LearningOutcome" => LearningOutcome::rights(),
        "Rubric" => Rubric::rights(),
        "RubricAssociation" => RubricAssociation::rights(),
        "LiveAssessments::Assessment" => LiveAssessment::rights(),
        "LiveAssessments::Result" => LiveAssessmentResult::rights(),
        other => panic!("unexpected model {other}"),
    }
}

#[tokio::test]
async fn matches_rails_outcomes_rubrics() {
    let w = world().await;
    for (model, rails_rights) in &w.rights {
        let mut ours: Vec<String> = rust_rights(model).iter().map(|s| (*s).to_string()).collect();
        ours.sort();
        assert_eq!(rails_rights, &ours, "available_rights mismatch for {model}");
    }

    let p = Policy::new(&w.facts, &w.features, w.now);
    let mut triples = 0usize;
    let mut misses: BTreeMap<(String, String, bool), (usize, (i64, i64))> = BTreeMap::new();
    for (model, obj, uid, expected) in &w.answers {
        let user = (*uid != 0).then_some(UserId(*uid));
        for right in &w.rights[model] {
            triples += 1;
            let got = answer(&p, &w.facts, model, *obj, user, right);
            let want = expected.contains(right);
            if got != want {
                let entry = misses
                    .entry((model.clone(), right.clone(), want))
                    .or_insert((0, (*obj, *uid)));
                entry.0 += 1;
            }
        }
    }
    for (model, obj, uid, right, want) in &w.singles {
        let user = (*uid != 0).then_some(UserId(*uid));
        let got = answer(&p, &w.facts, model, *obj, user, right);
        assert_eq!(got, *want, "single mismatch: {model}#{obj} user={uid} right={right}");
    }

    let missed: usize = misses.values().map(|v| v.0).sum();
    eprintln!(
        "outcomes_rubrics policy: {triples} triples, {} singles, {missed} mismatches",
        w.singles.len()
    );
    for ((m, r, want), (cnt, sample)) in &misses {
        eprintln!("  {m}.{r} want={want}: {cnt} (e.g. obj={} user={})", sample.0, sample.1);
    }
    assert_eq!(missed, 0, "mismatches against Rails");
}
