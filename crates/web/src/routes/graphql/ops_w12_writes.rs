//! Small GraphQL mutations (wave 12, graphql-writes): `SetOverrideScore`
//! (gradebook final grade override), `CreateUserInboxLabel` and
//! `DeleteUserInboxLabel` (inbox).
//!
//! Only the success paths are served; errors fall back to Rails.

use std::sync::OnceLock;

use canvas_db::grading_config_rows as gcr;
use canvas_db::graphql_w12_writes as wdb;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows as ordb;
use canvas_db::outcomes_rubrics_writes as owrites;
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::routes::outcomes_rubrics::common::{ContextObj, Perm, scope_for_context};

use super::doc::doc_hash;
use super::helpers::{data_response, parse_relay_or_legacy_id};
use super::{GqlRequest, Outcome};

const DOC_SET_OVERRIDE_SCORE: &str = r#"
mutation SetOverrideScore($input: SetOverrideScoreInput!) {
  setOverrideScore(input: $input) {
    grades {
      customGradeStatusId
      overrideScore
      __typename
    }
    __typename
  }
}
"#;

const DOC_CREATE_INBOX_LABEL: &str = r#"
mutation CreateUserInboxLabel($names: [String!]!) {
  createUserInboxLabel(input: {names: $names}) {
    errors {
      message
      __typename
    }
    inboxLabels
    __typename
  }
}
"#;

const DOC_DELETE_INBOX_LABEL: &str = r#"
mutation DeleteUserInboxLabel($names: [String!]!) {
  deleteUserInboxLabel(input: {names: $names}) {
    errors {
      message
      __typename
    }
    inboxLabels
    __typename
  }
}
"#;

struct Hashes {
    override_score: String,
    create_label: String,
    delete_label: String,
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        override_score: doc_hash(DOC_SET_OVERRIDE_SCORE),
        create_label: doc_hash(DOC_CREATE_INBOX_LABEL),
        delete_label: doc_hash(DOC_DELETE_INBOX_LABEL),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let dh = req.doc_hash.as_str();
    match req.op_name.as_str() {
        "SetOverrideScore" if dh == h.override_score => Some(set_override_score(req).await),
        "CreateUserInboxLabel" if dh == h.create_label => Some(inbox_label(req, true).await),
        "DeleteUserInboxLabel" if dh == h.delete_label => Some(inbox_label(req, false).await),
        _ => None,
    }
}

// ---- Create/DeleteUserInboxLabel ----

fn sym_key(k: &Yaml, name: &str) -> bool {
    matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == name)
}

/// `current_user.preferences[:inbox_labels] = labels; current_user.save!`
async fn inbox_label(req: &GqlRequest, create: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let names: Vec<String> = match req.variables.get("names") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or(Fallback("graphql: inbox label names"))?,
        _ => return Err(Fallback("graphql: inbox label names")),
    };
    let raw = ordb::user_preferences(pool, req.user_id).await.map_err(db_err)?;
    let mut prefs: Vec<(Yaml, Yaml)> = match raw.as_deref().filter(|s| !s.trim().is_empty()) {
        None => Vec::new(),
        Some(r) => match yaml::decode(r).map_err(|_| Fallback("graphql: user preferences yaml"))? {
            Yaml::Hash(h) => h,
            Yaml::Nil => Vec::new(),
            _ => return Err(Fallback("graphql: user preferences yaml")),
        },
    };
    let mut labels: Vec<String> = match prefs.iter().find(|(k, _)| sym_key(k, "inbox_labels")) {
        None | Some((_, Yaml::Nil)) => Vec::new(),
        Some((_, Yaml::Array(items))) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or(Fallback("graphql: inbox labels yaml"))?,
        Some(_) => return Err(Fallback("graphql: inbox labels yaml")),
    };
    for name in &names {
        let exists = labels.contains(name);
        if name.trim().is_empty() || exists == create {
            return Err(Fallback("graphql: inbox label validation error"));
        }
        if create {
            labels.push(name.clone());
        } else {
            labels.retain(|l| l != name);
        }
    }
    let value = Yaml::Array(labels.iter().cloned().map(Yaml::Str).collect());
    match prefs.iter_mut().find(|(k, _)| sym_key(k, "inbox_labels")) {
        Some((_, v)) => *v = value,
        None => prefs.push((Yaml::Symbol("inbox_labels".into()), value)),
    }
    let now = req.call.ctx.clock.now_naive();
    owrites::update_user_preferences(pool, req.user_id, &yaml::encode(&Yaml::Hash(prefs)), now)
        .await
        .map_err(db_err)?;
    let (field, typename) = if create {
        ("createUserInboxLabel", "CreateUserInboxLabelPayload")
    } else {
        ("deleteUserInboxLabel", "DeleteUserInboxLabelPayload")
    };
    let mut body = Map::new();
    body.insert("errors".into(), Value::Null);
    body.insert("inboxLabels".into(), json!(labels));
    body.insert("__typename".into(), Value::String(typename.into()));
    let mut data = Map::new();
    data.insert(field.into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}

fn db_err<E>(_: E) -> Fallback {
    Fallback("graphql: small mutation db error")
}

fn parse_id(raw: Option<&Value>, ty: &str) -> Result<Option<i64>, Fallback> {
    let s = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(_) => return Err(Fallback("graphql: SetOverrideScore bad id")),
    };
    parse_relay_or_legacy_id(&s, ty)
        .map(Some)
        .map_err(|_| Fallback("graphql: SetOverrideScore bad id"))
}

async fn set_override_score(req: &GqlRequest) -> Outcome {
    let input = req
        .variables
        .get("input")
        .and_then(Value::as_object)
        .ok_or(Fallback("graphql: SetOverrideScore missing input"))?;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let enrollment_id = parse_id(input.get("enrollmentId"), "Enrollment")?
        .ok_or(Fallback("graphql: SetOverrideScore bad id"))?;
    let grading_period_id = parse_id(input.get("gradingPeriodId"), "GradingPeriod")?;
    let override_score = match input.get("overrideScore") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(n.as_f64().ok_or(Fallback("graphql: SetOverrideScore score"))?),
        Some(_) => return Err(Fallback("graphql: SetOverrideScore score")),
    };

    let requested = wdb::active_enrollment(pool, enrollment_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: SetOverrideScore not found"))?;
    if requested.enrollment_type != "StudentEnrollment" {
        return Err(Fallback("graphql: SetOverrideScore non-student enrollment"));
    }
    let course = ordb::find_course(pool, requested.course_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: SetOverrideScore not found"))?;
    let (account_id, root_account_id, grading_standard_id) =
        wdb::course_grading_facts(pool, course.id)
            .await
            .map_err(db_err)?
            .ok_or(Fallback("graphql: SetOverrideScore not found"))?;
    // `Course#score_to_grade` (override_grade in the audit record): the
    // default scheme for `grading_standard_id = 0`, nil with no scheme.
    let default_scheme = match grading_standard_id {
        Some(0) => true,
        None if !wdb::account_chain_has_grading_standard(pool, account_id)
            .await
            .map_err(db_err)? =>
        {
            false
        }
        _ => return Err(Fallback("graphql: SetOverrideScore custom grading scheme")),
    };
    let to_grade = |score: Option<f64>| -> Option<String> {
        let scheme: Vec<(String, f64)> = gcr::DEFAULT_GRADING_SCHEME
            .iter()
            .map(|(n, v)| ((*n).to_string(), *v))
            .collect();
        score.filter(|_| default_scheme).and_then(|s| gcr::score_to_grade(&scheme, false, 1.0, s))
    };
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm =
        Perm::load(&req.call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_grades").await? {
        return Err(Fallback("graphql: SetOverrideScore not found"));
    }

    let ids = wdb::active_student_enrollment_ids(pool, requested.course_id, requested.user_id)
        .await
        .map_err(db_err)?;
    // Load every score first: a missing one raises before any write in Rails
    // only for the enrollments before it, so refuse up front.
    let mut scores = Vec::with_capacity(ids.len());
    for id in &ids {
        let score = wdb::find_score(pool, *id, grading_period_id)
            .await
            .map_err(db_err)?
            .ok_or(Fallback("graphql: SetOverrideScore score not found"))?;
        if score.root_account_id.is_none() {
            return Err(Fallback("graphql: SetOverrideScore score root account"));
        }
        scores.push((*id, score));
    }
    let mut result = Value::Null;
    for (id, score) in &scores {
        if score.override_score != override_score {
            wdb::set_override_score(pool, score.id, override_score, now).await.map_err(db_err)?;
            if *id == requested.id {
                let created_at = chrono::DateTime::from_timestamp(now.and_utc().timestamp(), 0)
                    .map(|d| d.naive_utc())
                    .unwrap_or(now);
                wdb::insert_override_grade_change(
                    pool,
                    account_id,
                    root_account_id,
                    requested.course_id,
                    requested.user_id,
                    req.user_id,
                    score.override_score,
                    override_score,
                    score.grading_period_id,
                    created_at,
                    to_grade(override_score).as_deref(),
                    to_grade(score.override_score).as_deref(),
                )
                .await
                .map_err(db_err)?;
            }
        }
        if *id == requested.id {
            result = json!({
                "customGradeStatusId": score.custom_grade_status_id.map(|v| v.to_string()),
                "overrideScore": override_score,
                "__typename": "Grades",
            });
        }
    }
    let mut body = Map::new();
    body.insert("grades".into(), result);
    body.insert("__typename".into(), Value::String("SetOverrideScorePayload".into()));
    let mut data = Map::new();
    data.insert("setOverrideScore".into(), Value::Object(body));
    Ok(req.call.json(data_response(data)))
}
