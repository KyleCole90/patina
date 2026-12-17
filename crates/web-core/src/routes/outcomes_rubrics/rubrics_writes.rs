//! The part of `routes::outcomes_rubrics::rubrics_writes` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics/rubrics_writes.rs.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows as db;
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_db::outcomes_rubrics_writes::{AssignmentForRubricRow, NewRubric, RubricAssociationFullRow, RubricFullRow, UpdateRubric, UpsertRubricAssociation};
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::{OutcomesRubricsScope, load as load_or};
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, Outcome, OutcomeCriterion, Perm, ScopeKind, iso8601_utc, json_number_f64,
    load_context, not_found_in, opt_i64, opt_str, parse_id, require_user, scope_for_context, unauthorized,
    unauthorized_in,
};
use super::rubrics_api::decode_rubric_data;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub static ITEM_ID_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn web_or_api_json(call: &Call, body: Value, is_api: bool) -> Response {
    let mut res = call.json(body);
    if !is_api {
        res.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        res.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
    }
    res
}

pub async fn assignment_assoc_create(
    State(app): State<AppState>,
    Path((cid, _asgn_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, None, false)).await
}

pub async fn assignment_assoc_update(
    State(app): State<AppState>,
    Path((cid, _asgn_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        let id = call.params.get("id").filter(|s| !s.is_empty()).map(str::to_string);
        assoc_upsert(call, ScopeKind::Course, cid, id, false)
    })
    .await
}

pub async fn assignment_assoc_destroy(
    State(app): State<AppState>,
    Path((cid, _asgn_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let id = call.params.get("id").unwrap_or_default().to_string();
        assoc_destroy(call, ScopeKind::Course, cid, id).await
    })
    .await
}

// ---- Helpers ----

pub fn valid_bool(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => matches!(s.as_str(), "true" | "1"),
        _ => false,
    }
}

pub fn ruby_bool_strict_true(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(true)) => true,
        Some(Param::Str(s)) => s == "true",
        _ => false,
    }
}

pub fn opt_param_bool(p: Option<&Param>) -> Option<bool> {
    match p {
        None | Some(Param::Null) => None,
        Some(Param::Bool(b)) => Some(*b),
        Some(Param::Str(s)) | Some(Param::Num(s)) => {
            if s.is_empty() {
                None
            } else {
                Some(!matches!(
                    s.to_ascii_lowercase().as_str(),
                    "0" | "f" | "false" | "off" | "no" | "n"
                ))
            }
        }
        _ => None,
    }
}

pub fn ruby_to_f(p: Option<&Param>) -> f64 {
    p.and_then(Param::text)
        .map(str::trim)
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0)
}

pub fn ruby_to_i_key(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let end = trimmed
        .char_indices()
        .take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')))
        .last()
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    trimmed[..end].parse::<i64>().unwrap_or(0)
}

pub struct IdGen {
    pub prefix: i64,
    pub used: HashSet<String>,
}

impl IdGen {
    pub fn new(prefix: i64) -> Self {
        Self {
            prefix,
            used: HashSet::new(),
        }
    }

    pub fn unique(&mut self, candidate: Option<&str>) -> String {
        let mut id = candidate.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        loop {
            match id {
                Some(ref s) if !self.used.contains(s) => {
                    self.used.insert(s.clone());
                    return s.clone();
                }
                _ => {
                    let seq = ITEM_ID_SEQ.fetch_add(1, Ordering::Relaxed);
                    let t = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.subsec_nanos() as u64)
                        .unwrap_or(0);
                    let n = (t.wrapping_add(seq.wrapping_mul(2654435761))) % 10_000;
                    id = Some(format!("{}_{}", self.prefix, n));
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct RatingSpec {
    pub description: String,
    pub long_description: String,
    pub points: f64,
    pub criterion_id: String,
    pub id: String,
}

#[derive(Clone, Debug)]
pub struct CriterionSpec {
    pub description: String,
    pub long_description: String,
    pub points: f64,
    pub id: String,
    pub criterion_use_range: bool,
    pub learning_outcome_id: Option<i64>,
    pub mastery_points: Option<f64>,
    pub ignore_for_scoring: Option<bool>,
    pub generated: bool,
    pub ratings: Vec<RatingSpec>,
}

pub struct GeneratedCriteria {
    pub criteria: Vec<CriterionSpec>,
    pub points_possible: f64,
    pub title: String,
}

pub async fn generate_criteria(
    pool: &canvas_db::PgPool,
    rubric_param: &Param,
    ctx: &ContextObj,
    id_prefix: i64,
) -> Result<GeneratedCriteria, Fallback> {
    let title = rubric_param
        .get("title")
        .and_then(Param::text)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} Rubric", ctx.name()));

    let mut id_gen = IdGen::new(id_prefix);
    let mut indexed: Vec<(i64, CriterionSpec)> = Vec::new();

    let raw_criteria: Vec<(i64, &Param)> = match rubric_param.get("criteria") {
        Some(Param::Hash(map)) => map
            .iter()
            .map(|(k, v)| (ruby_to_i_key(k), v))
            .collect(),
        Some(Param::List(list)) => list
            .iter()
            .enumerate()
            .map(|(i, v)| (i as i64, v))
            .collect(),
        _ => Vec::new(),
    };

    for (idx, cparam) in raw_criteria {
        let description = cparam
            .get("description")
            .and_then(Param::text)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("No Description")
            .to_string();

        let lo_raw = cparam
            .get("learning_outcome_id")
            .and_then(Param::text)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let cid = id_gen.unique(cparam.get("id").and_then(Param::text));
        let criterion_use_range = ruby_bool_strict_true(cparam.get("criterion_use_range"));

        let (long_description, learning_outcome_id, mastery_points, ignore_for_scoring, generated) =
            if let Some(lo_str) = lo_raw {
                let lo_id = parse_id(lo_str)?;
                let outcome = db::find_active_outcome(pool, lo_id).await?;
                match outcome {
                    Some(o) => {
                        let oc = OutcomeCriterion::from_yaml(o.data.as_deref())?;
                        let mp = cparam
                            .get("mastery_points")
                            .and_then(Param::text)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .and_then(|s| s.parse::<f64>().ok())
                            .or(oc.mastery_points);
                        (
                            o.description.unwrap_or_default(),
                            Some(o.id),
                            mp,
                            Some(valid_bool(cparam.get("ignore_for_scoring"))),
                            false,
                        )
                    }
                    None => (String::new(), None, None, None, false),
                }
            } else {
                let raw_ld = cparam
                    .get("long_description")
                    .and_then(Param::text)
                    .unwrap_or("")
                    .trim();
                let formatted = crate::html_text::format_message(raw_ld);
                (
                    formatted,
                    None,
                    None,
                    None,
                    valid_bool(cparam.get("generated")),
                )
            };

        let raw_ratings: Vec<&Param> = match cparam.get("ratings") {
            Some(Param::Hash(map)) => map.values().collect(),
            Some(Param::List(list)) => list.iter().collect(),
            _ => Vec::new(),
        };
        let mut ratings: Vec<RatingSpec> = raw_ratings
            .into_iter()
            .map(|rparam| {
                let rdesc = rparam
                    .get("description")
                    .and_then(Param::text)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("No Description")
                    .to_string();
                let rld = rparam
                    .get("long_description")
                    .and_then(Param::text)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let rpts = ruby_to_f(rparam.get("points"));
                let rid = id_gen.unique(rparam.get("id").and_then(Param::text));
                RatingSpec {
                    description: rdesc,
                    long_description: rld,
                    points: rpts,
                    criterion_id: cid.clone(),
                    id: rid,
                }
            })
            .collect();

        ratings.sort_by(|a, b| {
            (-a.points)
                .total_cmp(&(-b.points))
                .then_with(|| a.description.cmp(&b.description))
        });

        let points = ratings
            .iter()
            .map(|r| r.points)
            .fold(None::<f64>, |acc, p| Some(acc.map_or(p, |m| m.max(p))))
            .unwrap_or(0.0);

        indexed.push((
            idx,
            CriterionSpec {
                description,
                long_description,
                points,
                id: cid,
                criterion_use_range,
                learning_outcome_id,
                mastery_points,
                ignore_for_scoring,
                generated,
                ratings,
            },
        ));
    }

    indexed.sort_by_key(|(idx, _)| *idx);
    let criteria: Vec<CriterionSpec> = indexed.into_iter().map(|(_, c)| c).collect();
    let total: f64 = criteria
        .iter()
        .filter(|c| !c.ignore_for_scoring.unwrap_or(false))
        .map(|c| c.points)
        .sum();
    let points_possible = (total * 10_000.0).round() / 10_000.0;

    Ok(GeneratedCriteria {
        criteria,
        points_possible,
        title,
    })
}

/// `RubricAssociation#assert_uniqueness` (and each destroyed association's
/// `after_destroy :update_rubric`), run after the grading association `keep_id` is saved.
pub async fn replace_other_grading_associations(
    perm: &Perm<'_>,
    pool: &canvas_db::PgPool,
    others: &[(i64, i64)],
    keep_rubric_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let mut rubric_ids: Vec<i64> = Vec::new();
    for &(id, rid) in others {
        let students = writes::destroy_rubric_association_permanently(pool, id, now)
            .await
            .map_err(Fallback::after_write)?;
        if !students.is_empty()
            && perm
                .site_admin_feature_enabled("outcomes_rollup_propagation")
                .await
                .map_err(Fallback::after_write)?
        {
            for (course_id, student_id) in students {
                super::callbacks::enqueue_student_rollups(pool, course_id, &[student_id], now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        if rid != keep_rubric_id && !rubric_ids.contains(&rid) {
            rubric_ids.push(rid);
        }
    }
    for rid in rubric_ids {
        writes::update_rubric_association_count(pool, rid, now).await.map_err(Fallback::after_write)?;
        writes::destroy_rubric_if_unused(pool, rid, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// Before-save sees the previous assignment association, even on a
/// soft deletion. Capture it before replacing the row.
pub struct SaveAudit {
    pub assignment: i64,
    pub previous: Option<i64>,
}

impl SaveAudit {
    pub async fn capture(pool: &canvas_db::PgPool, target: &AssocTarget, new: bool) -> Result<Option<Self>,Fallback> {
        let Some(a) = target.assignment().filter(|a| new && (a.anonymous_grading || a.moderated_grading)) else {return Ok(None)};
        let previous = writes::assignment_active_grading_rubric_id(pool,a.id).await?;
        Ok(Some(Self{assignment:a.id,previous}))
    }

    pub async fn insert(
        self,
        pool: &canvas_db::PgPool,
        user: i64,
        rubric: i64,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        let (event, payload) = match self.previous {
            Some(id) => ("rubric_updated", json!({"id":[id,rubric]})),
            None => ("rubric_created", json!({"id":rubric})),
        };
        writes::insert_rubric_audit_event(pool, self.assignment, user, event, &payload.to_string(), now)
            .await
            .map_err(Fallback::after_write)
    }

    pub async fn destroy(
        pool: &canvas_db::PgPool,
        assignment: i64,
        user: i64,
        rubric: i64,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        let previous = writes::assignment_active_grading_rubric_id(pool, assignment)
            .await
            .map_err(Fallback::after_write)?;
        writes::insert_rubric_audit_event(
            pool,
            assignment,
            user,
            "rubric_deleted",
            &json!({"id":rubric}).to_string(),
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        Self { assignment, previous }.insert(pool, user, rubric, now).await
    }
}

pub fn criteria_to_yaml(criteria: &[CriterionSpec]) -> String {
    let items: Vec<Yaml> = criteria
        .iter()
        .map(|c| {
            let mut entries = vec![
                (Yaml::Symbol("description".into()), Yaml::Str(c.description.clone())),
                (Yaml::Symbol("points".into()), Yaml::Float(c.points)),
                (Yaml::Symbol("id".into()), Yaml::Str(c.id.clone())),
                (
                    Yaml::Symbol("criterion_use_range".into()),
                    Yaml::Bool(c.criterion_use_range),
                ),
            ];
            if let Some(lo_id) = c.learning_outcome_id {
                entries.push((Yaml::Symbol("learning_outcome_id".into()), Yaml::Int(lo_id)));
                entries.push((
                    Yaml::Symbol("mastery_points".into()),
                    match c.mastery_points {
                        Some(mp) => Yaml::Float(mp),
                        None => Yaml::Nil,
                    },
                ));
                entries.push((
                    Yaml::Symbol("ignore_for_scoring".into()),
                    Yaml::Bool(c.ignore_for_scoring.unwrap_or(false)),
                ));
            }
            // `Rubric#update_criteria` assigns it after `criterion_use_range`
            // for an outcome criterion, else right after `description`.
            let pos = if c.learning_outcome_id.is_some() { 4 } else { 1 };
            entries.insert(
                pos,
                (
                    Yaml::Symbol("long_description".into()),
                    Yaml::Str(c.long_description.clone()),
                ),
            );
            entries.push((Yaml::Symbol("generated".into()), Yaml::Bool(c.generated)));
            let r_yaml: Vec<Yaml> = c
                .ratings
                .iter()
                .map(|r| {
                    Yaml::Hash(vec![
                        (Yaml::Symbol("description".into()), Yaml::Str(r.description.clone())),
                        (
                            Yaml::Symbol("long_description".into()),
                            Yaml::Str(r.long_description.clone()),
                        ),
                        (Yaml::Symbol("points".into()), Yaml::Float(r.points)),
                        (
                            Yaml::Symbol("criterion_id".into()),
                            Yaml::Str(r.criterion_id.clone()),
                        ),
                        (Yaml::Symbol("id".into()), Yaml::Str(r.id.clone())),
                    ])
                })
                .collect();
            entries.push((Yaml::Symbol("ratings".into()), Yaml::Array(r_yaml)));
            Yaml::Hash(entries)
        })
        .collect();
    yaml::encode(&Yaml::Array(items))
}

#[derive(Clone, Debug)]
pub enum AssocTarget {
    Course(i64, String),
    Account(i64, String),
    Assignment(AssignmentForRubricRow),
}

impl AssocTarget {
    pub fn pair(&self) -> (&'static str, i64) {
        match self {
            AssocTarget::Course(id, _) => ("Course", *id),
            AssocTarget::Account(id, _) => ("Account", *id),
            AssocTarget::Assignment(a) => ("Assignment", a.id),
        }
    }

    pub fn title(&self) -> Option<&str> {
        match self {
            AssocTarget::Course(_, n) => Some(n.as_str()),
            AssocTarget::Account(_, n) => Some(n.as_str()),
            AssocTarget::Assignment(a) => a.title.as_deref(),
        }
    }

    pub fn assignment(&self) -> Option<&AssignmentForRubricRow> {
        match self {
            AssocTarget::Assignment(a) => Some(a),
            _ => None,
        }
    }
}

pub async fn load_assoc_target(
    pool: &canvas_db::PgPool,
    ctx: &ContextObj,
    a_type: Option<&str>,
    a_id: Option<&str>,
) -> Result<Option<AssocTarget>, Fallback> {
    let (Some(at), Some(aid_raw)) = (a_type, a_id.filter(|s| !s.trim().is_empty())) else {
        return Ok(None);
    };
    let Ok(aid) = parse_id(aid_raw) else {
        return Ok(None);
    };
    if let Some((ct, cid)) = ctx.context_pair() {
        if at == ct && aid == cid {
            return Ok(Some(match ct {
                "Course" => AssocTarget::Course(cid, ctx.name().to_string()),
                _ => AssocTarget::Account(cid, ctx.name().to_string()),
            }));
        }
    }
    match at {
        "Course" => Ok(db::find_course(pool, aid)
            .await?
            .map(|c| AssocTarget::Course(c.id, c.name.unwrap_or_default()))),
        "Account" => Ok(db::find_account(pool, aid)
            .await?
            .map(|a| AssocTarget::Account(a.id, a.name.unwrap_or_default()))),
        "Assignment" => Ok(writes::find_assignment_for_rubric(pool, aid)
            .await?
            .map(AssocTarget::Assignment)),
        _ => Ok(None),
    }
}

pub async fn assoc_target_grants(
    perm: &mut Perm<'_>,
    target: &AssocTarget,
    me: Option<UserId>,
    right: &str,
) -> Result<bool, Fallback> {
    match target {
        AssocTarget::Course(id, _) => {
            let cid = CourseId(*id);
            perm.ask(|p| p.grants(&p.facts.courses[&cid], me, right)).await
        }
        AssocTarget::Account(id, _) => {
            let aid = AccountId(*id);
            perm.ask(|p| p.grants(p.account(aid), me, right)).await
        }
        AssocTarget::Assignment(a) => {
            let aid = a.id;
            perm.ask(|p| {
                p.facts
                    .coursework
                    .assignments
                    .get(&aid)
                    .is_some_and(|asgn| p.grants(asgn, me, right))
            })
            .await
        }
    }
}

pub async fn rubric_permissions_json(
    perm: &mut Perm<'_>,
    rubric_id: i64,
    me: Option<UserId>,
) -> Result<Value, Fallback> {
    const RIGHTS: &[&str] = &[
        "read",
        "create",
        "delete_associations",
        "update",
        "delete",
        "archive",
        "unarchive",
    ];
    let mut m = Map::new();
    for &r in RIGHTS {
        let allowed = perm
            .ask(|p| {
                p.facts
                    .outcomes_rubrics
                    .rubrics
                    .get(&rubric_id)
                    .is_some_and(|obj| p.grants(obj, me, r))
            })
            .await?;
        m.insert(r.into(), json!(allowed));
    }
    Ok(Value::Object(m))
}

pub async fn assoc_permissions_json(
    perm: &mut Perm<'_>,
    assoc_id: i64,
    me: Option<UserId>,
) -> Result<Value, Fallback> {
    const RIGHTS: &[&str] = &[
        "update",
        "delete",
        "manage",
        "submit",
        "view_rubric_assessments",
    ];
    let mut m = Map::new();
    for &r in RIGHTS {
        let allowed = perm
            .ask(|p| {
                p.facts
                    .outcomes_rubrics
                    .rubric_associations
                    .get(&assoc_id)
                    .is_some_and(|obj| p.grants(obj, me, r))
            })
            .await?;
        m.insert(r.into(), json!(allowed));
    }
    Ok(Value::Object(m))
}

pub fn rubric_full_json(
    r: &RubricFullRow,
    include_criteria: bool,
    permissions: Option<Value>,
) -> Result<Value, Fallback> {
    let data = decode_rubric_data(r.data.as_deref())?;
    let mut m = Map::new();
    m.insert("id".into(), json!(r.id));
    m.insert("user_id".into(), opt_i64(r.user_id));
    m.insert("rubric_id".into(), opt_i64(r.rubric_id));
    m.insert("context_id".into(), json!(r.context_id));
    m.insert("context_type".into(), Value::String(r.context_type.clone()));
    m.insert("data".into(), data.clone());
    m.insert(
        "points_possible".into(),
        r.points_possible.map(json_number_f64).unwrap_or(Value::Null),
    );
    m.insert("title".into(), opt_str(r.title.clone()));
    m.insert("description".into(), opt_str(r.description.clone()));
    m.insert("created_at".into(), Value::String(iso8601_utc(r.created_at)));
    m.insert("updated_at".into(), Value::String(iso8601_utc(r.updated_at)));
    m.insert("reusable".into(), r.reusable.map(|b| json!(b)).unwrap_or(Value::Null));
    m.insert("public".into(), r.public.map(|b| json!(b)).unwrap_or(Value::Null));
    m.insert("read_only".into(), r.read_only.map(|b| json!(b)).unwrap_or(Value::Null));
    m.insert(
        "association_count".into(),
        r.association_count.map(|n| json!(n)).unwrap_or(Value::Null),
    );
    m.insert(
        "free_form_criterion_comments".into(),
        r.free_form_criterion_comments
            .map(|b| json!(b))
            .unwrap_or(Value::Null),
    );
    m.insert("context_code".into(), opt_str(r.context_code.clone()));
    m.insert("migration_id".into(), opt_str(r.migration_id.clone()));
    m.insert(
        "hide_score_total".into(),
        r.hide_score_total.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert("workflow_state".into(), Value::String(r.workflow_state.clone()));
    m.insert("root_account_id".into(), opt_i64(r.root_account_id.map(|v| canvas_core::id::GlobalId(v).stored_on(r.id))));
    m.insert("hide_points".into(), json!(r.hide_points));
    m.insert("rating_order".into(), Value::String(r.rating_order.clone()));
    m.insert("button_display".into(), Value::String(r.button_display.clone()));
    m.insert("rubric_imports_id".into(), opt_i64(r.rubric_imports_id));
    if include_criteria {
        m.insert("criteria".into(), data);
    }
    if let Some(perms) = permissions {
        m.insert("permissions".into(), perms);
    }
    Ok(Value::Object(m))
}

/// `include: [:assessment_requests]` in the association's `as_json`.
pub async fn with_assessment_requests(
    pool: &canvas_db::PgPool,
    mut json: Value,
    assoc_id: i64,
) -> Result<Value, Fallback> {
    let t = |d: chrono::NaiveDateTime| d.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let reqs: Vec<Value> = writes::assessment_requests_for_association(pool, assoc_id)
        .await?
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "rubric_assessment_id": r.rubric_assessment_id,
                "user_id": r.user_id,
                "asset_id": r.asset_id,
                "asset_type": r.asset_type,
                "assessor_asset_id": r.assessor_asset_id,
                "assessor_asset_type": r.assessor_asset_type,
                "workflow_state": r.workflow_state,
                "created_at": t(r.created_at),
                "updated_at": t(r.updated_at),
                "uuid": r.uuid,
                "rubric_association_id": r.rubric_association_id,
                "assessor_id": r.assessor_id,
                "peer_review_sub_assignment_id": r.peer_review_sub_assignment_id,
            })
        })
        .collect();
    if let Value::Object(m) = &mut json {
        if m.contains_key("assessment_requests") {
            m.insert("assessment_requests".into(), Value::Array(reqs));
        }
    }
    Ok(json)
}

pub fn rubric_association_full_json(
    ra: &RubricAssociationFullRow,
    permissions: Option<Value>,
    skip_updating_points_possible: Option<bool>,
    association_count: Option<i64>,
    include_rubric_assessments: bool,
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(ra.id));
    m.insert("rubric_id".into(), json!(ra.rubric_id));
    m.insert("association_id".into(), json!(ra.association_id));
    m.insert(
        "association_type".into(),
        Value::String(ra.association_type.clone()),
    );
    m.insert(
        "use_for_grading".into(),
        ra.use_for_grading.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert("created_at".into(), Value::String(iso8601_utc(ra.created_at)));
    m.insert("updated_at".into(), Value::String(iso8601_utc(ra.updated_at)));
    m.insert("title".into(), opt_str(ra.title.clone()));
    m.insert("summary_data".into(), opt_str(ra.summary_data.clone()));
    m.insert("purpose".into(), Value::String(ra.purpose.clone()));
    m.insert("url".into(), opt_str(ra.url.clone()));
    m.insert("context_id".into(), json!(ra.context_id));
    m.insert("context_type".into(), Value::String(ra.context_type.clone()));
    m.insert(
        "hide_score_total".into(),
        ra.hide_score_total.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert("bookmarked".into(), ra.bookmarked.map(|b| json!(b)).unwrap_or(Value::Null));
    m.insert("context_code".into(), opt_str(ra.context_code.clone()));
    m.insert(
        "hide_points".into(),
        ra.hide_points.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert(
        "hide_outcome_results".into(),
        ra.hide_outcome_results.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert("root_account_id".into(), opt_i64(ra.root_account_id.map(|v| canvas_core::id::GlobalId(v).stored_on(ra.id))));
    m.insert("workflow_state".into(), Value::String(ra.workflow_state.clone()));
    if include_rubric_assessments {
        m.insert("rubric_assessments".into(), Value::Array(vec![]));
    }
    m.insert("assessment_requests".into(), Value::Array(vec![]));
    if let Some(perms) = permissions {
        m.insert("permissions".into(), perms);
    }
    if let Some(skip) = skip_updating_points_possible {
        m.insert("skip_updating_points_possible".into(), json!(skip));
    }
    if let Some(cnt) = association_count {
        m.insert("association_count".into(), json!(cnt));
    }
    Value::Object(m)
}

pub async fn deduplicate_title(
    pool: &canvas_db::PgPool,
    ct: &str,
    cid: i64,
    base_title: &str,
    exclude_id: Option<i64>,
) -> Result<String, Fallback> {
    let mut title = base_title.to_string();
    let mut cnt = 0usize;
    while writes::rubric_title_exists(pool, ct, cid, &title, exclude_id).await? {
        cnt += 1;
        title = format!("{base_title} ({cnt})");
    }
    Ok(title)
}

pub fn validate_criteria_and_fields(
    criteria: &[CriterionSpec],
    assessed_outcome_ids: &[i64],
    title: &str,
    button_display: &str,
    rating_order: &str,
) -> Vec<String> {
    let mut errs = Vec::new();
    if title.trim().is_empty() {
        errs.push("Title can't be blank".into());
    }
    if title.chars().count() > 255 {
        errs.push("Title is too long (maximum is 255 characters)".into());
    }
    if !matches!(button_display, "numeric" | "emoji" | "letter" | "points") {
        errs.push("Button display is not included in the list".into());
    }
    if !matches!(rating_order, "ascending" | "descending") {
        errs.push("Rating order is not included in the list".into());
    }
    let mut seen_outcomes = HashSet::new();
    let mut dup_outcome = false;
    for c in criteria {
        if let Some(oid) = c.learning_outcome_id {
            if !seen_outcomes.insert(oid) {
                dup_outcome = true;
            }
        }
    }
    if dup_outcome {
        errs.push("This rubric has Outcomes aligned more than once".into());
    }
    if assessed_outcome_ids.iter().any(|oid| !seen_outcomes.contains(oid)) {
        errs.push("This rubric removes criterions that have learning outcome results".into());
    }
    errs
}

// ---- RubricsController#create and #update ----

/// Rubric#update_criteria, shared by the rubric and association controllers.
pub async fn save_criteria(
    call: &Call,
    ctx: &ContextObj,
    cur: &RubricFullRow,
    rparam: &Param,
    ra_param: Option<&Param>,
    user_id: Option<i64>,
    creating_new: bool,
) -> Result<Result<(RubricFullRow, Vec<CriterionSpec>, Vec<i64>), Vec<String>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (ct, cid) = ctx.context_pair().unwrap();
    let root_account_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let id_prefix = cur.rubric_id.unwrap_or(cur.id);
    let generated = generate_criteria(pool, rparam, ctx, id_prefix)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let free_form = match rparam.get("free_form_criterion_comments") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => cur.free_form_criterion_comments,
        Some(p) => Some(p.text() == Some("1")),
    };
    let assoc_hide_total = ra_param.and_then(|p| opt_param_bool(p.get("hide_score_total")));
    let req_hide_total = opt_param_bool(rparam.get("hide_score_total")).or(assoc_hide_total);
    let hide_score_total = if cur.hide_score_total.is_none() || cur.association_count.unwrap_or(0) < 2 {
        req_hide_total
    } else {
        cur.hide_score_total
    };
    let hide_points = opt_param_bool(rparam.get("hide_points")).unwrap_or(false);
    let button_display = rparam
        .get("button_display")
        .and_then(Param::text)
        .unwrap_or(&cur.button_display)
        .to_string();
    let rating_order = rparam
        .get("rating_order")
        .and_then(Param::text)
        .unwrap_or(&cur.rating_order)
        .to_string();
    let workflow_state = rparam
        .get("workflow_state")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cur.workflow_state)
        .to_string();

    let assessed_ids = writes::rubric_assessed_outcome_ids(pool, cur.id).await?;
    let final_title = deduplicate_title(pool, ct, cid, &generated.title, Some(cur.id)).await?;
    let errs = validate_criteria_and_fields(
        &generated.criteria,
        &assessed_ids,
        &final_title,
        &button_display,
        &rating_order,
    );
    if !errs.is_empty() {
        return Ok(Err(errs));
    }

    let data_yaml = criteria_to_yaml(&generated.criteria);
    let final_rubric = writes::update_rubric(
        pool,
        &UpdateRubric {
            user_id,
            creating: creating_new,
            id: cur.id,
            title: &final_title,
            data: &data_yaml,
            points_possible: Some(generated.points_possible),
            free_form_criterion_comments: free_form,
            hide_score_total,
            hide_points,
            rating_order: &rating_order,
            button_display: &button_display,
            workflow_state: &workflow_state,
            now,
        },
    )
    .await
    .map_err(Fallback::after_write)?;

    // after_save :update_alignments
    let outcome_ids: Vec<i64> = if final_rubric.workflow_state == "deleted" {
        vec![]
    } else {
        let mut ids: Vec<i64> = generated
            .criteria
            .iter()
            .filter_map(|c| c.learning_outcome_id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    writes::sync_content_outcome_alignments(
        pool,
        "Rubric",
        final_rubric.id,
        ct,
        cid,
        root_account_id,
        &outcome_ids,
        now,
    )
    .await?;

    Ok(Ok((final_rubric, generated.criteria, outcome_ids)))
}

// ---- RubricsController#destroy ----

pub async fn destroy(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_rubric_id: String,
    is_api: bool,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));

    let rubric_id = parse_id(&raw_rubric_id)?;
    let Some(assoc) =
        writes::find_active_rubric_association_for_rubric_in_context(pool, rubric_id, ct, cid)
            .await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(rubric) = writes::find_rubric_full(pool, assoc.rubric_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = Perm::load(
        &call,
        scope_for_context(&ctx, me),
        &OutcomesRubricsScope {
            rubrics: vec![rubric.id],
            ..OutcomesRubricsScope::default()
        },
    )
    .await?;
    let can_del_assoc = perm
        .ask(|p| {
            p.facts
                .outcomes_rubrics
                .rubrics
                .get(&rubric.id)
                .is_some_and(|r| p.grants(r, me, "delete_associations"))
        })
        .await?;
    let can_manage = perm.context_grants(&ctx, me, "manage_rubrics").await?;
    if !can_del_assoc || !can_manage {
        // `render_unauthorized_action`: the 401 page (or login) off the API
        return if is_api { Ok(unauthorized(&call)) } else { Err(unauthorized_in(&ctx, Some("rubrics"))) };
    }

    let now = call.ctx.clock.now_naive();
    // `destroy_for(@context, current_user:)`: only a course destroys its
    // associations one by one with an `updating_user`, so only it records
    // `record_deletion_audit_event`
    if let (true, Some(UserId(me_id))) = (ct == "Course", me) {
        for aid in writes::rubric_auditable_assignments_in_context(pool, rubric.id, ct, cid).await? {
            SaveAudit::destroy(pool, aid, me_id, rubric.id, now).await?;
        }
    }
    let updated = writes::destroy_rubric_for_context(pool, rubric.id, ct, cid, now).await?;
    let body = json!({ "rubric": rubric_full_json(&updated, false, None)? });
    Ok(web_or_api_json(&call, body, is_api))
}

// ---- RubricAssociationsController#create / #update ----

pub async fn assoc_upsert(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_id: Option<String>,
    is_api: bool,
) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let root_account_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));

    let ra_param = call.params.value("rubric_association");
    // `@association = @context.rubric_associations.find_by(id: params[:id])`
    let id_param = raw_id
        .as_deref()
        .or_else(|| call.params.get("id"))
        .filter(|s| !s.trim().is_empty());
    let existing_assoc = if let Some(raw) = id_param {
        if let Ok(aid) = parse_id(raw) {
            writes::find_rubric_association_in_context(pool, ct, cid, aid)
                .await?
                .filter(|a| a.workflow_state == "active")
        } else {
            None
        }
    } else {
        None
    };

    let mut assoc_target = load_assoc_target(
        pool,
        &ctx,
        ra_param.and_then(|p| p.get("association_type")).and_then(Param::text),
        ra_param.and_then(|p| p.get("association_id")).and_then(Param::text),
    )
    .await?;
    // Rails: `@association_object = nil unless @association_object && @association_object.try(:context) == @context`
    if let Some(ref target) = assoc_target {
        let same_ctx = match target {
            AssocTarget::Assignment(a) => a.context_type == ct && a.context_id == cid,
            AssocTarget::Course(_, _) | AssocTarget::Account(_, _) => false,
        };
        if !same_ctx {
            assoc_target = None;
        }
    }

    // Load `@rubric = @association ? @association.rubric : Rubric.find(rubric_id)` BEFORE auth
    // (Rails runs `Rubric.find(rubric_id)` before `can_manage_rubrics_or_association_object?`).
    let mut rubric = if let Some(ref ex) = existing_assoc {
        let Some(r) = writes::find_rubric_full(pool, ex.rubric_id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        r
    } else {
        let raw_rubric_id = ra_param
            .and_then(|p| p.get("rubric_id"))
            .and_then(Param::text)
            .filter(|s| !s.trim().is_empty());
        let Some(rid_str) = raw_rubric_id else {
            return Err(not_found_in(&ctx, None));
        };
        let rubric_id = parse_id(rid_str)?;
        let Some(r) = writes::find_rubric_full(pool, rubric_id).await? else {
            return Err(not_found_in(&ctx, None));
        };
        r
    };

    let mut gscope = scope_for_context(&ctx, me);
    let mut cw_scope = CourseworkScope::default();
    if let Some(AssocTarget::Assignment(ref a)) = assoc_target {
        gscope.courses.push(CourseId(a.context_id));
        cw_scope.assignments.push(a.id);
    }
    let mut perm = Perm::load(&call, gscope, &OutcomesRubricsScope::default()).await?;
    if !cw_scope.assignments.is_empty() {
        load_coursework(pool, &mut perm.facts, &cw_scope).await?;
    }

    // `can_manage_rubrics_or_association_object?(@association, @association_object)`
    // + `can_update_association?(@association)`
    let can_manage = perm.context_grants(&ctx, me, "manage_rubrics").await?;
    let can_update_obj = match assoc_target {
        Some(ref t) => assoc_target_grants(&mut perm, t, me, "update").await?,
        None => false,
    };
    let authorized = if existing_assoc.is_some() {
        // `authorized_action(@association, @current_user, :update)` == `context.grants_right?(:manage_rubrics)`
        can_manage
    } else {
        can_manage || can_update_obj
    };
    if !authorized {
        // `render_unauthorized_action`: the 401 page (or login) off the API
        return if is_api { Ok(unauthorized(&call)) } else { Err(unauthorized_in(&ctx, None)) };
    }

    load_or(
        pool,
        &mut perm.facts,
        &OutcomesRubricsScope {
            rubrics: vec![rubric.id],
            ..OutcomesRubricsScope::default()
        },
    )
    .await?;

    let copy = rubric.context_type == "Course" && (ct != "Course" || rubric.context_id != cid);
    let inline = call.params.value("rubric");
    let edit = inline.is_some()
        && (copy
            || perm
                .ask(|p| {
                    p.facts
                        .outcomes_rubrics
                        .rubrics
                        .get(&rubric.id)
                        .is_some_and(|obj| p.grants(obj, me, "update"))
                })
                .await?);

    // Resolve `association_params[:association_object]`: existing's target first, else request's.
    let final_target = if let Some(ref ex) = existing_assoc {
        let ex_id_str = ex.association_id.to_string();
        load_assoc_target(pool, &ctx, Some(ex.association_type.as_str()), Some(&ex_id_str))
            .await?
            .or(assoc_target)
    } else {
        assoc_target
    };
    if final_target.is_none() && !copy && !(inline.is_some() && edit) {
        // nothing saved yet: Rails' 500 page, rendered by whichever server can
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics")));
        return Err(Fallback::raised("RuntimeError", "association required".into()));
    }
    if copy {
        let now = call.ctx.clock.now_naive();
        let title = deduplicate_title(pool, ct, cid, rubric.title.as_deref().unwrap_or_default(), None).await?;
        let mut data = rubric.data.clone();
        let mut points = rubric.points_possible;
        let mut outcome_ids = Vec::new();
        if let Some(raw) = data.as_deref().filter(|v| !v.is_empty()) {
            if let Yaml::Array(mut criteria) = crate::api::raised::yaml(raw)? {
                outcome_ids = criteria
                    .iter()
                    .filter_map(|c| c.get("learning_outcome_id").and_then(Yaml::as_i64))
                    .collect();
                if perm
                    .account_feature_enabled(root_account_id, "account_level_mastery_scales")
                    .await?
                {
                    if let Some(scale) = super::common::resolved_outcome_proficiency(&call, &perm, &ctx).await? {
                        let mut ids = IdGen::new(rubric.id);
                        let original = criteria.clone();
                        for criterion in &mut criteria {
                            super::callbacks::apply_mastery_scale(criterion, &scale, &mut ids);
                        }
                        if original != criteria {
                            points = Some(
                                criteria
                                    .iter()
                                    .filter(|c| c.get("ignore_for_scoring").and_then(Yaml::as_bool) != Some(true))
                                    .filter_map(|c| c.get("points").and_then(Yaml::as_f64))
                                    .sum(),
                            );
                            data = Some(yaml::encode(&Yaml::Array(criteria)));
                        }
                    }
                }
            }
        }
        let context_code = format!("{}_{cid}", ct.to_ascii_lowercase());
        let parent_id = ra_param
            .and_then(|ra| ra.get("rubric_id"))
            .and_then(Param::text)
            .and_then(|s| s.parse().ok());
        rubric = writes::copy_rubric(
            pool,
            rubric.id,
            &NewRubric {
                user_id: me.map(|u| u.0),
                rubric_id: parent_id,
                context_id: cid,
                context_type: ct,
                context_code: &context_code,
                root_account_id,
                title: &title,
                data: data.as_deref(),
                points_possible: points,
                free_form_criterion_comments: rubric.free_form_criterion_comments,
                hide_score_total: rubric.hide_score_total,
                hide_points: rubric.hide_points,
                rating_order: &rubric.rating_order,
                button_display: &rubric.button_display,
                workflow_state: &rubric.workflow_state,
                now,
            },
            !edit,
        )
        .await
        .map_err(Fallback::after_write)?;
        writes::sync_content_outcome_alignments(pool, "Rubric", rubric.id, ct, cid, root_account_id, &outcome_ids, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(params) = inline.filter(|_| edit) {
        if let Ok((updated, _, _)) = save_criteria(&call, &ctx, &rubric, params, None, rubric.user_id, copy)
            .await
            .map_err(Fallback::after_write)?
        {
            rubric = updated;
        }
    }
    let Some(ref target) = final_target else {
        return Err(crate::after_write::page_exception(
            crate::after_write::RubyError {
                class: "RuntimeError",
                message: "association required".into(),
            },
            crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics")),
        ));
    };

    let enhanced_assign = if ct == "Course" {
        perm.site_admin_feature_enabled("enhanced_rubrics_assignments")
            .await?
            && perm.course_feature_enabled(cid, "enhanced_rubrics").await?
    } else {
        perm.site_admin_feature_enabled("enhanced_rubrics_assignments")
            .await?
            && perm.account_feature_enabled(cid, "enhanced_rubrics").await?
    };

    let (atype, aid) = target.pair();
    let param_purpose = ra_param
        .and_then(|p| p.get("purpose"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty());
    let purpose: &str = match (&existing_assoc, param_purpose) {
        (_, Some(p)) => p,
        (Some(ex), None) => ex.purpose.as_str(),
        (None, None) => "unknown",
    };

    let mut use_for_grading = opt_param_bool(ra_param.and_then(|p| p.get("use_for_grading")));
    let mut hide_score_total = opt_param_bool(ra_param.and_then(|p| p.get("hide_score_total")));
    let mut hide_points = if enhanced_assign {
        opt_param_bool(ra_param.and_then(|p| p.get("hide_points")))
    } else {
        None
    };
    let hide_outcome_results = if enhanced_assign {
        opt_param_bool(ra_param.and_then(|p| p.get("hide_outcome_results")))
    } else {
        None
    };
    if enhanced_assign
        && ra_param
            .and_then(|p| p.get("hide_points"))
            .and_then(Param::text)
            == Some("1")
    {
        hide_points = Some(true);
        use_for_grading = Some(false);
        hide_score_total = Some(false);
    }
    let bookmarked_param = opt_param_bool(ra_param.and_then(|p| p.get("bookmarked")));

    let matched = if let Some(ref ex) = existing_assoc {
        Some(ex.clone())
    } else if purpose == "grading" {
        writes::find_existing_rubric_association(pool, rubric.id, atype, aid, true).await?
    } else {
        None
    };

    let final_use_for_grading = use_for_grading
        .or_else(|| matched.as_ref().and_then(|m| m.use_for_grading))
        .unwrap_or(false);
    let final_hide_score_total =
        hide_score_total.or_else(|| matched.as_ref().and_then(|m| m.hide_score_total));
    let final_hide_points = hide_points
        .or_else(|| matched.as_ref().and_then(|m| m.hide_points))
        .unwrap_or(false);
    let final_hide_outcome_results = hide_outcome_results
        .or_else(|| matched.as_ref().and_then(|m| m.hide_outcome_results))
        .unwrap_or(false);
    let bookmarked = if purpose == "bookmark" {
        Some(true)
    } else {
        bookmarked_param
            .or_else(|| matched.as_ref().and_then(|m| m.bookmarked))
            .or(Some(true))
    };

    let replaced = if purpose == "grading" {
        writes::other_grading_rubric_associations(pool, atype, aid, matched.as_ref().map(|m| m.id)).await?
    } else {
        vec![]
    };

    let now = call.ctx.clock.now_naive();
    let context_code = format!("{}_{cid}", ct.to_ascii_lowercase());
    let assoc_title = ra_param
        .and_then(|p| p.get("title"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| matched.as_ref().and_then(|m| m.title.clone()))
        .or_else(|| target.title().map(str::to_string));
    let assoc_url = ra_param
        .and_then(|p| p.get("url"))
        .and_then(Param::text)
        .map(str::to_string)
        .or_else(|| matched.as_ref().and_then(|m| m.url.clone()));

    // Auditable assignment save audit event (`record_save_audit_event`) fires when creating a
    // new association via `RubricAssociation.generate` -> `associate_with(..., current_user:)`.
    let is_new_assoc = matched.is_none();
    let audit = SaveAudit::capture(pool, &target, is_new_assoc).await?;
    let saved_assoc = writes::upsert_rubric_association(
        pool,
        &UpsertRubricAssociation {
            existing_id: matched.as_ref().map(|m| m.id),
            rubric_id: rubric.id,
            association_type: atype,
            association_id: aid,
            context_type: ct,
            context_id: cid,
            context_code: &context_code,
            root_account_id,
            purpose,
            title: assoc_title.as_deref(),
            url: assoc_url.as_deref(),
            use_for_grading: Some(final_use_for_grading),
            hide_score_total: final_hide_score_total,
            hide_points: Some(final_hide_points),
            hide_outcome_results: Some(final_hide_outcome_results),
            bookmarked,
            now,
        },
    )
    .await?;

    if let (Some(event), Some(UserId(uid))) = (audit, me) {
        event.insert(pool, uid, rubric.id, now).await?;
    }
    replace_other_grading_associations(&perm, pool, &replaced, rubric.id, now).await?;

    let mut final_rubric = rubric;
    if let Some(asgn) = target.assignment() {
        let new_pts = if final_use_for_grading {
            final_rubric
                .points_possible
                .filter(|&p| asgn.points_possible != Some(p))
        } else {
            None
        };
        if is_new_assoc || new_pts.is_some() {
            writes::update_assignment_points_and_touch(pool, asgn.id, new_pts, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        let outcome_ids = writes::rubric_aligned_outcome_ids(pool, final_rubric.id).await?;
        writes::sync_content_outcome_alignments(
            pool,
            "Assignment",
            asgn.id,
            ct,
            cid,
            root_account_id,
            &outcome_ids,
            now,
        )
        .await?;
        if is_new_assoc {
            writes::link_unlinked_assessment_requests(pool, asgn.id, saved_assoc.id, now).await?;
        }
    }

    if is_new_assoc {
        let (acnt, ro) = writes::update_rubric_association_count(pool, final_rubric.id, now).await?;
        final_rubric.association_count = Some(acnt);
        final_rubric.read_only = Some(ro);
        final_rubric.updated_at = now;
    }
    let total_assoc_count = writes::rubric_active_association_count(pool, final_rubric.id).await?;

    // Reload policy facts for permissions
    load_or(
        pool,
        &mut perm.facts,
        &OutcomesRubricsScope {
            rubrics: vec![final_rubric.id],
            rubric_associations: vec![saved_assoc.id],
            ..OutcomesRubricsScope::default()
        },
    )
    .await?;

    let r_perms = rubric_permissions_json(&mut perm, final_rubric.id, me).await?;
    let a_perms = assoc_permissions_json(&mut perm, saved_assoc.id, me).await?;

    let body = json!({
        "rubric": rubric_full_json(&final_rubric, true, Some(r_perms))?,
        "rubric_association": with_assessment_requests(
            pool,
            rubric_association_full_json(
                &saved_assoc,
                Some(a_perms),
                None,
                Some(total_assoc_count),
                true,
            ),
            saved_assoc.id,
        )
        .await?,
    });
    Ok(web_or_api_json(&call, body, is_api))
}

/// Explicit rubric removal runs the assignment update as a separate save.
pub struct AssociationDestroy {
    pub assoc_id: i64,
    pub rubric_id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub assignment: Option<writes::RaDestroyAssignment>,
    /// `assert_uniqueness`: the other grading associations it replaces
    pub replaced: Vec<(i64, i64)>,
    /// `update_assignment_points`: the rubric's points when they differ
    pub points: Option<f64>,
}

impl AssociationDestroy {
    /// `RubricAssociation#destroy`'s callbacks, resolved before the save.
    pub async fn plan(
        pool: &canvas_db::PgPool,
        assoc: &writes::RubricAssociationFullRow,
        rubric: &writes::RubricFullRow,
    ) -> Result<Self, Fallback> {
        let asgn = if assoc.association_type == "Assignment" {
            writes::ra_destroy_assignment(pool, assoc.association_id).await?
        } else {
            None
        };
        let points = asgn.as_ref().and_then(|a| {
            rubric.points_possible.filter(|p| assoc.use_for_grading == Some(true) && a.points_possible != Some(*p))
        });
        let replaced = if assoc.purpose == "grading" {
            writes::other_grading_rubric_associations(pool, &assoc.association_type, assoc.association_id, Some(assoc.id))
                .await?
        } else {
            vec![]
        };
        Ok(Self {
            assoc_id: assoc.id, rubric_id: rubric.id,
            context_type: assoc.context_type.clone(), context_id: assoc.context_id,
            assignment: asgn, replaced, points,
        })
    }

    pub async fn apply(self, call: &Call, root: i64) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
        let Self { assoc_id, rubric_id, context_type, context_id: cid, assignment: asgn, replaced, points } = self;
        let ct = context_type.as_str();
        // Auditable assignment deletion audit event (`before_destroy :record_deletion_audit_event`)
        // plus `before_save :record_save_audit_event` inside `SoftDeletable#destroy`'s `save!`.
        let is_auditable = asgn
            .as_ref()
            .is_some_and(|a| a.anonymous_grading == Some(true) || a.moderated_grading == Some(true));
        if let (true, Some(a), Some(uid)) = (is_auditable, &asgn, me_id) {
            SaveAudit::destroy(pool, a.id, uid, rubric_id, now).await?;
        }
        writes::ra_soft_delete(pool, assoc_id, now).await?;
        if !replaced.is_empty() {
            let perm = Perm::load(call, canvas_policy::enrollment_facts::GroupScope::default(), &OutcomesRubricsScope::default())
                .await
                .map_err(Fallback::after_write)?;
            replace_other_grading_associations(&perm, pool, &replaced, rubric_id, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        if let Some(a) = &asgn {
            // `update_alignments` (deleted: no outcomes) and `touch_association`
            writes::sync_content_outcome_alignments(pool, "Assignment", a.id, ct, cid, root, &[], now).await?;
            writes::update_assignment_points_and_touch(pool, a.id, points, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        writes::update_rubric_association_count(pool, rubric_id, now).await?;
        let count = writes::ra_active_grading_count_in_context(pool, rubric_id, ct, cid).await?;
        if !writes::ra_active_bookmark_exists(pool, rubric_id).await? && count == 0 {
            if let Some(uid) = me_id {
                let extra_auditable =
                    writes::rubric_auditable_assignment_ids_in_context(pool, rubric_id, ct, cid).await?;
                for extra_aid in extra_auditable {
                    SaveAudit::destroy(pool, extra_aid, uid, rubric_id, now).await?;
                }
            }
            writes::destroy_rubric_for_context(pool, rubric_id, ct, cid, now).await?;
        }
        Ok(())
    }
}

pub async fn assoc_destroy(call: Call, scope: ScopeKind, raw_ctx_id: String, raw_id: String) -> Outcome {
    require_user(&call)?;
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    // `@context.rubric_associations.find(params[:id])`
    // (`rubric_associations` is the context's active ones)
    let not_found = |_: &Call| Err(not_found_in(&ctx, None));
    // `find(nil)` raises `RecordNotFound` too
    let id = if raw_id.is_empty() { 0 } else { parse_id(&raw_id)? };
    let Some(assoc) = writes::find_rubric_association_in_context(pool, ct, cid, id)
        .await?
        .filter(|a| a.workflow_state == "active")
    else {
        return not_found(&call);
    };
    let Some(rubric) = writes::find_rubric_full(pool, assoc.rubric_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    // `authorized_action(@association, :delete)`: the context's manage_rubrics
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_rubrics").await? {
        return Err(unauthorized_in(&ctx, None));
    }
    let root = ctx.root_account_id(call.ctx.domain_root_account.id);
    AssociationDestroy::plan(pool, &assoc, &rubric).await?.apply(&call, root).await?;
    let row = writes::find_rubric_association_in_context(pool, ct, cid, assoc.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let Value::Object(mut all) = rubric_association_full_json(&row, None, None, None, false) else {
        unreachable!("an object")
    };
    all.shift_remove("assessment_requests");
    // ActiveRecord's attribute set lists the scope's `where` attributes, then
    // the ones the save wrote, ahead of the rest
    let mut lead = vec!["context_id", "workflow_state"];
    if row.purpose == "bookmark" {
        lead.push("bookmarked");
    }
    lead.extend(["rubric_id", "id"]);
    let mut attrs = Map::new();
    for k in &lead {
        if let Some(v) = all.shift_remove(*k) {
            attrs.insert(k.to_string(), v);
        }
    }
    attrs.extend(all);
    Ok(call.json(json!({ "rubric_association": attrs })))
}
