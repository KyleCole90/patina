//! Write handlers for `RubricsController` and `RubricAssociationsController`:
//! - `POST   /courses/{course_id}/rubrics` & `/accounts/{account_id}/rubrics` & `/api/v1/courses/{course_id}/rubrics`
//! - `PUT    /courses/{course_id}/rubrics/{id}` & `PATCH` & `/accounts/{account_id}/rubrics/{id}` & `/api/v1/courses/{course_id}/rubrics/{id}`
//! - `DELETE /courses/{course_id}/rubrics/{id}` & `/accounts/{account_id}/rubrics/{id}` & `/api/v1/courses/{course_id}/rubrics/{id}`
//! - `POST   /courses/{course_id}/rubric_associations` & `/api/v1/courses/{course_id}/rubric_associations`

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows as db;
use canvas_db::outcomes_rubrics_writes::{
    self as writes, AssignmentForRubricRow, NewRubric, RubricAssociationFullRow,
    RubricCriterionInput, RubricFullRow, UpdateRubric, UpsertRubricAssociation,
};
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

static ITEM_ID_SEQ: AtomicU64 = AtomicU64::new(1);

// ---- Route entrypoints ----

pub async fn course_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_or_update(call, ScopeKind::Course, cid, None, false)).await
}

pub async fn account_create(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_or_update(call, ScopeKind::Account, aid, None, false)).await
}

pub async fn course_api_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_or_update(call, ScopeKind::Course, cid, None, true)).await
}

pub async fn course_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_or_update(call, ScopeKind::Course, cid, Some(id), false)
    })
    .await
}

pub async fn account_update(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_or_update(call, ScopeKind::Account, aid, Some(id), false)
    })
    .await
}

pub async fn course_api_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_or_update(call, ScopeKind::Course, cid, Some(id), true)
    })
    .await
}

pub async fn course_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Course, cid, id, false)).await
}

pub async fn account_destroy(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Account, aid, id, false)).await
}

pub async fn course_api_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| destroy(call, ScopeKind::Course, cid, id, true)).await
}

fn web_or_api_json(call: &Call, body: Value, is_api: bool) -> Response {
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

pub async fn course_method_override(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let is_json_ct = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
    api::serve_json(app, req, move |call| async move {
        if is_json_ct {
            // `Rack::MethodOverride` reads no JSON body, so the POST matches no route
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put") | Some("patch") => create_or_update(call, ScopeKind::Course, cid, Some(id), false).await,
            Some("delete") => destroy(call, ScopeKind::Course, cid, id, false).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn account_method_override(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let is_json_ct = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
    api::serve_json(app, req, move |call| async move {
        if is_json_ct {
            // `Rack::MethodOverride` reads no JSON body, so the POST matches no route
            return Err(Fallback::NO_ROUTE);
        }
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put") | Some("patch") => create_or_update(call, ScopeKind::Account, aid, Some(id), false).await,
            Some("delete") => destroy(call, ScopeKind::Account, aid, id, false).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn course_assoc_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, None, false)).await
}

pub async fn course_api_assoc_create(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, None, true)).await
}

pub async fn course_assoc_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, Some(id), false)).await
}

pub async fn course_api_assoc_update(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Course, cid, Some(id), true)).await
}

pub async fn account_assoc_create(State(app): State<AppState>, Path(aid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Account, aid, None, false)).await
}

pub async fn account_assoc_update(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_upsert(call, ScopeKind::Account, aid, Some(id), false)).await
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

pub async fn user_assoc_create(State(app): State<AppState>, Path(uid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| user_assoc_upsert(call, uid, None)).await
}

pub async fn user_assoc_update(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_assoc_upsert(call, uid, Some(id))).await
}

pub async fn user_assoc_destroy(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_assoc_destroy_inner(call, uid, id)).await
}

pub async fn user_create(State(app): State<AppState>, Path(uid): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| user_rubric_write(call, uid, None, false)).await
}

pub async fn user_update(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_rubric_write(call, uid, Some(id), false)).await
}

pub async fn user_destroy(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| user_rubric_write(call, uid, Some(id), true)).await
}

pub async fn user_method_override(
    State(app): State<AppState>,
    Path((uid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            // routed, then `require_user`
            Some("put" | "patch" | "delete") if call.ctx.login.is_none() => Err(Fallback::LOGIN_REQUIRED),
            Some("put") | Some("patch") => user_rubric_write(call, uid, Some(id), false).await,
            Some("delete") => user_rubric_write(call, uid, Some(id), true).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

// ---- Helpers ----

fn valid_bool(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => matches!(s.as_str(), "true" | "1"),
        _ => false,
    }
}

fn ruby_bool_strict_true(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(true)) => true,
        Some(Param::Str(s)) => s == "true",
        _ => false,
    }
}

fn value_to_bool(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => matches!(
            s.to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "t" | "on" | "1"
        ),
        _ => false,
    }
}

fn opt_param_bool(p: Option<&Param>) -> Option<bool> {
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

fn ruby_to_f(p: Option<&Param>) -> f64 {
    p.and_then(Param::text)
        .map(str::trim)
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0)
}

fn ruby_to_i_key(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let end = trimmed
        .char_indices()
        .take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')))
        .last()
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    trimmed[..end].parse::<i64>().unwrap_or(0)
}

pub(super) struct IdGen {
    prefix: i64,
    used: HashSet<String>,
}

impl IdGen {
    pub(super) fn new(prefix: i64) -> Self {
        Self {
            prefix,
            used: HashSet::new(),
        }
    }

    pub(super) fn unique(&mut self, candidate: Option<&str>) -> String {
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
struct RatingSpec {
    description: String,
    long_description: String,
    points: f64,
    criterion_id: String,
    id: String,
}

#[derive(Clone, Debug)]
struct CriterionSpec {
    description: String,
    long_description: String,
    points: f64,
    id: String,
    criterion_use_range: bool,
    learning_outcome_id: Option<i64>,
    mastery_points: Option<f64>,
    ignore_for_scoring: Option<bool>,
    generated: bool,
    ratings: Vec<RatingSpec>,
}

struct GeneratedCriteria {
    criteria: Vec<CriterionSpec>,
    points_possible: f64,
    title: String,
}

async fn generate_criteria(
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
pub(crate) async fn replace_other_grading_associations(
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
struct SaveAudit {
    assignment: i64,
    previous: Option<i64>,
}

impl SaveAudit {
    async fn capture(pool: &canvas_db::PgPool, target: &AssocTarget, new: bool) -> Result<Option<Self>,Fallback> {
        let Some(a) = target.assignment().filter(|a| new && (a.anonymous_grading || a.moderated_grading)) else {return Ok(None)};
        let previous = writes::assignment_active_grading_rubric_id(pool,a.id).await?;
        Ok(Some(Self{assignment:a.id,previous}))
    }

    async fn insert(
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

    async fn destroy(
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

/// `Rubric#will_change_with_update?(params)`.
async fn will_change_with_update(
    pool: &canvas_db::PgPool,
    r: &RubricFullRow,
    rparam: &Param,
    ctx: &ContextObj,
) -> Result<bool, Fallback> {
    if let Some(ff) = rparam.get("free_form_criterion_comments").filter(|p| !matches!(p, Param::Null)) {
        if r.free_form_criterion_comments.unwrap_or(false) != (ff.text() == Some("1")) {
            return Ok(true);
        }
    }
    let generated = generate_criteria(pool, rparam, ctx, r.rubric_id.unwrap_or(r.id)).await?;
    if Some(generated.title.as_str()) != r.title.as_deref() || Some(generated.points_possible) != r.points_possible {
        return Ok(true);
    }
    let parse = |raw: &str| crate::api::raised::yaml(raw);
    let new = normalize_criteria(&parse(&criteria_to_yaml(&generated.criteria))?)?;
    let old = match r.data.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(d) => normalize_criteria(&parse(d)?)?,
        None => Norm::Nil,
    };
    Ok(new != old)
}

/// A criteria tree as `Rubric.normalize` compares it (Ruby `==`: `5 == 5.0`).
#[derive(Debug, PartialEq)]
enum Norm {
    Nil,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Norm>),
    Map(std::collections::BTreeMap<String, Norm>),
    /// A symbol, date, time or object: the generated side has none, so it
    /// only ever equals itself.
    Other(Yaml),
}

fn is_blank(v: &Yaml) -> bool {
    match v {
        Yaml::Nil | Yaml::Bool(false) => true,
        Yaml::Str(s) => s.trim().is_empty(),
        Yaml::Array(a) => a.is_empty(),
        Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => h.is_empty(),
        _ => false,
    }
}

/// `Rubric.normalize`: `compact_blank`, drop `title` equal to `description`,
/// and `long_description` with `\r\n` as `\n`.
fn normalize_criteria(v: &Yaml) -> Result<Norm, Fallback> {
    Ok(match v {
        Yaml::Nil => Norm::Nil,
        Yaml::Bool(b) => Norm::Bool(*b),
        Yaml::Int(n) => Norm::Num(*n as f64),
        Yaml::Float(f) => Norm::Num(*f),
        Yaml::Str(s) => Norm::Str(s.clone()),
        Yaml::Array(a) => Norm::Arr(a.iter().map(normalize_criteria).collect::<Result<_, _>>()?),
        Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => {
            let mut m = std::collections::BTreeMap::new();
            for (k, val) in h {
                let key = crate::api::raised::yaml_key(k)?;
                if is_blank(val) {
                    continue;
                }
                let n = match (key.as_str(), val) {
                    ("long_description", Yaml::Str(s)) => Norm::Str(s.replace("\r\n", "\n")),
                    _ => normalize_criteria(val)?,
                };
                m.insert(key, n);
            }
            if m.get("title").is_some() && m.get("title") == m.get("description") {
                m.remove("title");
            }
            Norm::Map(m)
        }
        Yaml::BigDecimal(_) => v.as_f64().map_or_else(|| Norm::Other(v.clone()), Norm::Num),
        other => Norm::Other(other.clone()),
    })
}

fn criteria_to_yaml(criteria: &[CriterionSpec]) -> String {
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
            let pos = if c.learning_outcome_id.is_some() {
                entries.len()
            } else {
                1
            };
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
pub(super) enum AssocTarget {
    Course(i64, String),
    Account(i64, String),
    Assignment(AssignmentForRubricRow),
}

impl AssocTarget {
    pub(super) fn pair(&self) -> (&'static str, i64) {
        match self {
            AssocTarget::Course(id, _) => ("Course", *id),
            AssocTarget::Account(id, _) => ("Account", *id),
            AssocTarget::Assignment(a) => ("Assignment", a.id),
        }
    }

    fn title(&self) -> Option<&str> {
        match self {
            AssocTarget::Course(_, n) => Some(n.as_str()),
            AssocTarget::Account(_, n) => Some(n.as_str()),
            AssocTarget::Assignment(a) => a.title.as_deref(),
        }
    }

    fn assignment(&self) -> Option<&AssignmentForRubricRow> {
        match self {
            AssocTarget::Assignment(a) => Some(a),
            _ => None,
        }
    }
}

pub(super) async fn load_assoc_target(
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

/// RubricsController#can_manage_rubrics_or_association_object?
pub(super) async fn association_access<'a>(
    call: &'a Call,
    ctx: &ContextObj,
    me: Option<UserId>,
    assoc_target: Option<&AssocTarget>,
) -> Result<(Perm<'a>, bool), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // Build policy scope covering context + association object
    let mut gscope = scope_for_context(ctx, me);
    let mut cw_scope = CourseworkScope::default();
    if let Some(target) = assoc_target {
        match target {
            AssocTarget::Course(id, _) => gscope.courses.push(CourseId(*id)),
            AssocTarget::Account(id, _) => gscope.accounts.push(AccountId(*id)),
            AssocTarget::Assignment(a) => {
                gscope.courses.push(CourseId(a.context_id));
                cw_scope.assignments.push(a.id);
            }
        }
    }
    let mut perm = Perm::load(call, gscope, &OutcomesRubricsScope::default()).await?;
    if !cw_scope.assignments.is_empty() {
        load_coursework(pool, &mut perm.facts, &cw_scope).await?;
    }

    // can_manage_rubrics_or_association_object?(@association_object)
    let can_manage_ctx = perm.context_grants(ctx, me, "manage_rubrics").await?;
    let authorized = match assoc_target {
        Some(target) => {
            assoc_target_grants(&mut perm, target, me, "update").await?
                || (assoc_target_grants(&mut perm, target, me, "read").await? && can_manage_ctx)
        }
        None => can_manage_ctx,
    };
    Ok((perm, authorized))
}

async fn assoc_target_grants(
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

async fn rubric_permissions_json(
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

async fn assoc_permissions_json(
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

fn rubric_full_json(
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
    m.insert("root_account_id".into(), opt_i64(r.root_account_id));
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
async fn with_assessment_requests(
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

fn rubric_association_full_json(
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
    m.insert("root_account_id".into(), opt_i64(ra.root_account_id));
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

async fn deduplicate_title(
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

fn validate_criteria_and_fields(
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
async fn save_criteria(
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

async fn create_or_update(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_rubric_id: Option<String>,
    is_api: bool,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().unwrap();
    let root_account_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));

    let ra_param = call.params.value("rubric_association");
    let mut assoc_target = load_assoc_target(
        pool,
        &ctx,
        ra_param.and_then(|p| p.get("association_type")).and_then(Param::text),
        ra_param.and_then(|p| p.get("association_id")).and_then(Param::text),
    )
    .await?;

    let (mut perm, authorized) = association_access(&call, &ctx, me, assoc_target.as_ref()).await?;
    if !authorized {
        // `render_unauthorized_action`: the 401 page (or login) off the API
        return if is_api { Ok(unauthorized(&call)) } else { Err(unauthorized_in(&ctx, Some("rubrics"))) };
    }
    let Some(login) = &call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let user_id = login.user.id;

    // Look up optional @association by params[:rubric_association_id]
    let mut existing_assoc: Option<RubricAssociationFullRow> = None;
    if let Some(raw_ra_id) = call
        .params
        .get("rubric_association_id")
        .filter(|s| !s.trim().is_empty())
    {
        if let Ok(ra_id) = parse_id(raw_ra_id) {
            existing_assoc = writes::find_rubric_association_in_context(pool, ct, cid, ra_id).await?;
        }
    }
    if assoc_target.is_none() {
        if let Some(ref ea) = existing_assoc {
            assoc_target = load_assoc_target(
                pool,
                &ctx,
                Some(&ea.association_type),
                Some(&ea.association_id.to_string()),
            )
            .await?;
        }
    }
    // Look up existing @rubric
    let parsed_id = match raw_rubric_id.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(parse_id(s)?),
        None => None,
    };
    let mut existing_rubric: Option<RubricFullRow> = None;
    if let Some(rid) = parsed_id {
        if let Some(ref ea) = existing_assoc {
            if let Some(r) = writes::find_rubric_full(pool, ea.rubric_id).await? {
                if ea.rubric_id == rid
                    || r.migration_id.as_deref() == Some(&format!("cloned_from_{rid}"))
                {
                    existing_rubric = Some(r);
                }
            }
        }
        if existing_rubric.is_none() {
            existing_rubric = writes::find_rubric_in_context(pool, ct, cid, rid).await?;
        }
    }
    if let (Some(ea), Some(er)) = (&existing_assoc, &existing_rubric) {
        if ea.rubric_id != er.id {
            existing_assoc = None;
        }
    } else if existing_rubric.is_none() {
        existing_assoc = None;
    }

    // Load policy rows for existing rubric / association if present
    let mut or_scope = OutcomesRubricsScope::default();
    if let Some(ref r) = existing_rubric {
        or_scope.rubrics.push(r.id);
    }
    if let Some(ref a) = existing_assoc {
        or_scope.rubric_associations.push(a.id);
    }
    if !or_scope.rubrics.is_empty() || !or_scope.rubric_associations.is_empty() {
        load_or(pool, &mut perm.facts, &or_scope).await?;
    }

    // Decide whether to build a brand new rubric or update existing
    let rubric_param = call.params.value("rubric");
    // `Rubric#generate_criteria` hands `criteria_via_llm` to RubricLLMService
    // when `Rubric.ai_rubrics_enabled?(context)`
    let via_llm = rubric_param.is_some_and(|p| value_to_bool(p.get("criteria_via_llm")))
        && ct == "Course"
        && perm.course_feature_enabled(cid, "enhanced_rubrics").await?
        && perm.course_feature_enabled(cid, "ai_rubrics").await?;
    const LLM_NEEDS_ASSIGNMENT: &str = "LLM generation is only available for rubrics associated with an Assignment";
    if let (true, Some(r), Some(rparam)) = (via_llm, &existing_rubric, rubric_param) {
        // `will_change_with_update?` runs first for a found rubric: unless the
        // free-form flag changes, its `generate_criteria(params)` has no
        // association object
        let ff_changes = rparam
            .get("free_form_criterion_comments")
            .filter(|p| !matches!(p, Param::Null))
            .is_some_and(|ff| r.free_form_criterion_comments.unwrap_or(false) != (ff.text() == Some("1")));
        if !ff_changes {
            return Err(crate::after_write::page_exception(
                crate::after_write::RubyError { class: "RuntimeError", message: LLM_NEEDS_ASSIGNMENT.into() },
                crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics")),
            ));
        }
    }
    let mut creating_new = existing_rubric.is_none();
    let mut original_rubric_id: Option<i64> = None;
    if let Some(r) = existing_rubric.clone() {
        let can_update_r = perm
            .ask(|p| {
                p.facts
                    .outcomes_rubrics
                    .rubrics
                    .get(&r.id)
                    .is_some_and(|obj| p.grants(obj, me, "update"))
            })
            .await?;
        let diff_account_ctx =
            r.context_type == "Account" && (r.context_type != ct || r.context_id != cid);
        if !can_update_r || diff_account_ctx {
            // will_change_with_update? uses params ||= {}.
            let empty = Param::Hash(Default::default());
            let rparam = rubric_param.unwrap_or(&empty);
            if will_change_with_update(pool, &r, rparam, &ctx).await? {
                // `@context.rubrics.build` with `rubric_id = original_rubric_id`
                original_rubric_id = Some(r.id);
                existing_rubric = None;
                creating_new = true;
            }
        }
    }

    let is_update = raw_rubric_id.is_some();
    let skip_points_update = call
        .params
        .get("skip_updating_points_possible")
        .is_some_and(|s| s.to_ascii_lowercase().contains("true"));
    let now = call.ctx.clock.now_naive();
    let context_code = format!("{}_{}", ct.to_ascii_lowercase(), cid);

    let can_update_target = if creating_new {
        perm.context_grants_any(&ctx, me, &["manage_assignments_edit", "manage_rubrics"])
            .await?
    } else if let Some(ref r) = existing_rubric {
        let rid = r.id;
        let r_ok = perm
            .ask(|p| {
                p.facts
                    .outcomes_rubrics
                    .rubrics
                    .get(&rid)
                    .is_some_and(|obj| p.grants(obj, me, "update"))
            })
            .await?;
        let a_ok = match existing_assoc {
            Some(ref a) => {
                let aid = a.id;
                perm.ask(|p| {
                    p.facts
                        .outcomes_rubrics
                        .rubric_associations
                        .get(&aid)
                        .is_some_and(|obj| p.grants(obj, me, "update"))
                })
                .await?
            }
            None => false,
        };
        r_ok || a_ok
    } else {
        false
    };

    let mut final_rubric: RubricFullRow;
    let mut final_assoc: Option<RubricAssociationFullRow> = existing_assoc.clone();
    let mut generated_specs: Option<Vec<CriterionSpec>> = None;

    if let (Some(rparam), true) = (rubric_param, can_update_target) {
        if creating_new && via_llm {
            // `update_with_association`: the free-form flag, then the shell's
            // `without_versioning(&:save)` with no title; under test,
            // `populate_rubric_title` names it for the course
            let ff = rparam
                .get("free_form_criterion_comments")
                .filter(|p| !matches!(p, Param::Null))
                .map(|p| p.text() == Some("1"));
            let (course_locale, course_account): (Option<String>, i64) =
                writes::course_locale_and_account(pool, cid).await.map_err(crate::api::raised::db_err)?;
            let locale = crate::api::locale::infer(
                &call.ctx,
                crate::api::locale::Context::Course(course_locale.as_deref(), course_account),
            )
            .await?;
            let test_title = crate::i18n::t(&locale, "rubric.context_name_rubric", "%{course_name} Rubric", &[("course_name", ctx.name())]);
            let deduped = deduplicate_title(pool, ct, cid, &test_title, None).await?;
            let shell = writes::insert_rubric(
                pool,
                &NewRubric {
                    user_id: Some(user_id),
                    rubric_id: original_rubric_id,
                    context_id: cid,
                    context_type: ct,
                    context_code: &context_code,
                    root_account_id,
                    title: &deduped,
                    data: None,
                    points_possible: None,
                    free_form_criterion_comments: ff,
                    hide_score_total: None,
                    hide_points: false,
                    rating_order: "descending",
                    button_display: "numeric",
                    workflow_state: "active",
                    now,
                },
            )
            .await?;
            if !call.ctx.app.test_mode {
                writes::clear_rubric_title(pool, shell.id).await.map_err(Fallback::after_write)?;
            }
            existing_rubric = Some(shell);
        } else if creating_new {
            // Insert initial shell row so we have an ID for `unique_item_id` (matches `without_versioning(&:save)`).
            let init_title = rparam
                .get("title")
                .and_then(Param::text)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{} Rubric", ctx.name()));
            let deduped = deduplicate_title(pool, ct, cid, &init_title, None).await?;
            let shell = writes::insert_rubric(
                pool,
                &NewRubric {
                    user_id: Some(user_id),
                    rubric_id: original_rubric_id,
                    context_id: cid,
                    context_type: ct,
                    context_code: &context_code,
                    root_account_id,
                    title: &deduped,
                    data: None,
                    points_possible: None,
                    free_form_criterion_comments: None,
                    hide_score_total: None,
                    hide_points: false,
                    rating_order: "descending",
                    button_display: "numeric",
                    workflow_state: "active",
                    now,
                },
            )
            .await?;
            existing_rubric = Some(shell);
        }
        if via_llm {
            // `RubricLLMService#generate_criteria_via_llm`, after a new
            // rubric's shell save; OSS `CedarClient` has no `.conversation`
            let err = if assoc_target.as_ref().and_then(AssocTarget::assignment).is_some() {
                crate::after_write::RubyError {
                    class: "NoMethodError",
                    message: "undefined method 'conversation' for class CedarClient".into(),
                }
            } else {
                crate::after_write::RubyError { class: "RuntimeError", message: LLM_NEEDS_ASSIGNMENT.into() }
            };
            return Err(crate::after_write::page_exception(err, crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics"))));
        }
        let cur = existing_rubric.as_ref().unwrap();
        let (saved, criteria, outcome_ids) = match save_criteria(&call, &ctx, cur, rparam, ra_param, Some(user_id), creating_new)
            .await
            .map_err(Fallback::after_write)?
        {
            Ok(saved) => saved,
            Err(errs) => return Ok(call.json(json!({ "error": true, "messages": errs }))),
        };
        final_rubric = saved;

        // Generate/update RubricAssociation if association_object or url present
        let assoc_url = ra_param
            .and_then(|p| p.get("url"))
            .and_then(Param::text)
            .map(str::to_string);
        if assoc_target.is_some() || assoc_url.is_some() {
            let Some(ref target) = assoc_target else {
                return Err(crate::after_write::page_exception(
                    crate::after_write::RubyError {
                        class: "RuntimeError",
                        message: "association required".into(),
                    },
                    crate::page::error_pages::ErrorAt::new(ct, cid, Some("rubrics")),
                ));
            };
            let (atype, aid) = target.pair();
            let mut purpose = ra_param
                .and_then(|p| p.get("purpose"))
                .and_then(Param::text)
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown")
                .to_string();
            let mut hide_pts = opt_param_bool(ra_param.and_then(|p| p.get("hide_points")));
            let mut use_for_grading = opt_param_bool(ra_param.and_then(|p| p.get("use_for_grading")));
            let mut hide_total = opt_param_bool(ra_param.and_then(|p| p.get("hide_score_total")));
            let hide_outcome_results =
                opt_param_bool(ra_param.and_then(|p| p.get("hide_outcome_results")));
            let bookmarked_param = opt_param_bool(ra_param.and_then(|p| p.get("bookmarked")));
            if ra_param.and_then(|p| p.get("hide_points")).and_then(Param::text) == Some("1") {
                hide_pts = Some(true);
                use_for_grading = Some(false);
                hide_total = Some(false);
            }

            // Locate existing association
            let matched = match &existing_assoc {
                Some(ea) if ea.association_type == atype && ea.association_id == aid => {
                    Some(ea.clone())
                }
                _ => {
                    if purpose == "grading" {
                        writes::find_existing_rubric_association(
                            pool,
                            final_rubric.id,
                            atype,
                            aid,
                            true,
                        )
                        .await?
                    } else if is_update {
                        writes::find_existing_rubric_association(
                            pool,
                            final_rubric.id,
                            atype,
                            aid,
                            false,
                        )
                        .await?
                    } else {
                        None
                    }
                }
            };

            if purpose == "unknown" {
                if let Some(ref m) = matched {
                    purpose = m.purpose.clone();
                }
            }

            let replaced = if purpose == "grading" {
                writes::other_grading_rubric_associations(pool, atype, aid, matched.as_ref().map(|m| m.id))
                    .await
                    .map_err(crate::api::Fallback::after_write)?
            } else {
                vec![]
            };

            let assoc_title = ra_param
                .and_then(|p| p.get("title"))
                .and_then(Param::text)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| matched.as_ref().and_then(|m| m.title.clone()))
                .or_else(|| target.title().map(str::to_string));

            let is_new_assoc = matched.is_none();
            let bookmarked = if purpose == "bookmark" {
                Some(true)
            } else {
                bookmarked_param
                    .or_else(|| matched.as_ref().and_then(|m| m.bookmarked))
                    .or(Some(true))
            };
            let final_use_for_grading = use_for_grading
                .or_else(|| matched.as_ref().and_then(|m| m.use_for_grading))
                .unwrap_or(false);
            let final_hide_points = hide_pts
                .or_else(|| matched.as_ref().and_then(|m| m.hide_points))
                .unwrap_or(false);
            let final_hide_outcome_results = hide_outcome_results
                .or_else(|| matched.as_ref().and_then(|m| m.hide_outcome_results))
                .unwrap_or(false);
            let final_hide_total =
                hide_total.or_else(|| matched.as_ref().and_then(|m| m.hide_score_total));

            let audit = SaveAudit::capture(pool, target, is_new_assoc)
                .await
                .map_err(Fallback::after_write)?;
            let saved_assoc = writes::upsert_rubric_association(
                pool,
                &UpsertRubricAssociation {
                    existing_id: matched.as_ref().map(|m| m.id),
                    rubric_id: final_rubric.id,
                    association_type: atype,
                    association_id: aid,
                    context_type: ct,
                    context_id: cid,
                    context_code: &context_code,
                    root_account_id,
                    purpose: &purpose,
                    title: assoc_title.as_deref(),
                    url: assoc_url.as_deref().or_else(|| matched.as_ref().and_then(|m| m.url.as_deref())),
                    use_for_grading: Some(final_use_for_grading),
                    hide_score_total: final_hide_total,
                    hide_points: Some(final_hide_points),
                    hide_outcome_results: Some(final_hide_outcome_results),
                    bookmarked,
                    now,
                },
            )
            .await?;
            if let Some(event) = audit {
                event.insert(pool, user_id, final_rubric.id, now).await?;
            }
            replace_other_grading_associations(&perm, pool, &replaced, final_rubric.id, now).await?;

            // Update assignment points_possible + touch + alignments + link assessment_requests
            if let Some(asgn) = target.assignment() {
                let new_pts = if final_use_for_grading && !skip_points_update {
                    final_rubric.points_possible.filter(|&p| asgn.points_possible != Some(p))
                } else {
                    None
                };
                if new_pts.is_some()
                    || matched
                        .as_ref()
                        .is_none_or(|old| old.updated_at != saved_assoc.updated_at)
                {
                    writes::update_assignment_points_and_touch(pool, asgn.id, new_pts, now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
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
                    writes::link_unlinked_assessment_requests(pool, asgn.id, saved_assoc.id, now)
                        .await?;
                }
            }

            let (acnt, ro) =
                writes::update_rubric_association_count(pool, final_rubric.id, now).await?;
            // An existing association moved onto another rubric (a clone) updates
            // the count on a different in-memory rubric; Rails renders the stale one.
            if !matched.as_ref().is_some_and(|m| m.rubric_id != final_rubric.id) {
                final_rubric.association_count = Some(acnt);
                final_rubric.read_only = Some(ro);
            }
            final_assoc = Some(saved_assoc);
        }

        generated_specs = Some(criteria);
    } else if let Some(r) = existing_rubric {
        final_rubric = r;
    } else {
        // Brand new rubric with no params[:rubric]
        let default_title = format!("{} Rubric", ctx.name());
        let deduped = deduplicate_title(pool, ct, cid, &default_title, None).await?;
        final_rubric = writes::insert_rubric(
            pool,
            &NewRubric {
                user_id: Some(user_id),
                rubric_id: None,
                context_id: cid,
                context_type: ct,
                context_code: &context_code,
                root_account_id,
                title: &deduped,
                data: None,
                points_possible: None,
                free_form_criterion_comments: None,
                hide_score_total: None,
                hide_points: false,
                rating_order: "descending",
                button_display: "numeric",
                workflow_state: "active",
                now,
            },
        )
        .await?;
    }

    // @rubric.reconcile_criteria_models(@current_user) when enhanced_rubrics is enabled
    let enhanced = match &ctx {
        ContextObj::Course(c) => perm.course_feature_enabled(c.id, "enhanced_rubrics").await?,
        ContextObj::Account(a) => perm.account_feature_enabled(a.id, "enhanced_rubrics").await?,
        ContextObj::Global => false,
    };
    if enhanced {
        if let Some(ref specs) = generated_specs {
            if !specs.is_empty() {
                let inputs: Vec<RubricCriterionInput> = specs
                    .iter()
                    .enumerate()
                    .map(|(i, c)| RubricCriterionInput {
                        order: (i + 1) as i32,
                        description: c.description.clone(),
                        long_description: c.long_description.clone(),
                        points: c.points,
                        learning_outcome_id: c.learning_outcome_id,
                        mastery_points: c.mastery_points,
                        ignore_for_scoring: c.ignore_for_scoring.unwrap_or(false),
                        criterion_use_range: c.criterion_use_range,
                    })
                    .collect();
                writes::reconcile_rubric_criteria(
                    pool,
                    final_rubric.id,
                    root_account_id,
                    user_id,
                    &inputs,
                    now,
                )
                .await?;
            }
        }
    }

    // Reload policy facts for final rubric & association to compute exact permissions
    let mut final_or_scope = OutcomesRubricsScope {
        rubrics: vec![final_rubric.id],
        ..OutcomesRubricsScope::default()
    };
    if let Some(ref a) = final_assoc {
        final_or_scope.rubric_associations.push(a.id);
    }
    load_or(pool, &mut perm.facts, &final_or_scope).await?;

    let r_perms = rubric_permissions_json(&mut perm, final_rubric.id, me).await?;
    let mut res = Map::new();
    res.insert(
        "rubric".into(),
        rubric_full_json(&final_rubric, true, Some(r_perms))?,
    );
    if let Some(ref a) = final_assoc {
        let a_perms = assoc_permissions_json(&mut perm, a.id, me).await?;
        res.insert(
            "rubric_association".into(),
            with_assessment_requests(
                pool,
                rubric_association_full_json(a, Some(a_perms), Some(skip_points_update), None, false),
                a.id,
            )
            .await?,
        );
    }
    Ok(web_or_api_json(&call, Value::Object(res), is_api))
}

// ---- RubricsController#destroy ----

async fn destroy(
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

async fn assoc_upsert(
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

// ---- RubricAssociationsController#destroy ----

pub async fn course_assoc_destroy(
    State(app): State<AppState>,
    Path((cid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_destroy(call, ScopeKind::Course, cid, id)).await
}

pub async fn account_assoc_destroy(
    State(app): State<AppState>,
    Path((aid, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| assoc_destroy(call, ScopeKind::Account, aid, id)).await
}

/// Shared callbacks for an explicit rubric removal and the implicit removal
/// inside Assignment#destroy. Resolve all policy-dependent work before saving.
pub(crate) struct AssociationDestroy {
    assoc_id: i64,
    rubric_id: i64,
    context_type: String,
    context_id: i64,
    assignment: Option<writes::RaDestroyAssignment>,
    /// `assert_uniqueness`: the other grading associations it replaces
    replaced: Vec<(i64, i64)>,
    /// `update_assignment_points`: the rubric's points when they differ
    points: Option<f64>,
}

impl AssociationDestroy {
    /// For Assignment#destroy (quiz deletion). Rails folds the rubric's
    /// points into the assignment's own destroy save there (one version,
    /// no submission touch), which that caller doesn't model yet.
    pub(crate) async fn prepare(
        pool: &canvas_db::PgPool,
        assoc: &writes::RubricAssociationFullRow,
        rubric: &writes::RubricFullRow,
    ) -> Result<Self, Fallback> {
        let plan = Self::plan(pool, assoc, rubric).await?;
        if plan.points.is_some() {
            return Err(Fallback("rubric_association destroy updates assignment points"));
        }
        if !plan.replaced.is_empty() {
            return Err(Fallback("rubric_association destroy assert_uniqueness"));
        }
        Ok(plan)
    }

    /// `RubricAssociation#destroy`'s callbacks, resolved before the save.
    pub(crate) async fn plan(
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

    pub(crate) async fn apply(self, call: &Call, root: i64) -> Result<(), Fallback> {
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

async fn assoc_destroy(call: Call, scope: ScopeKind, raw_ctx_id: String, raw_id: String) -> Outcome {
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

// ---- User-context `RubricAssociationsController` & `RubricsController` writes ----
// `User` policy never grants `:manage_rubrics`, so authenticated writes against a
// valid User context return 403 Unauthorized after resolving the target record.

async fn resolve_user_ctx_id(call: &Call, raw_uid: &str) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let uid = if raw_uid == "self" {
        match call.ctx.login.as_ref() {
            Some(l) => l.user.id,
            None => return Ok(None),
        }
    } else {
        match parse_id(raw_uid) {
            Ok(id) => id,
            Err(_) => return Ok(None),
        }
    };
    if writes::user_exists_by_id(pool, uid).await? {
        Ok(Some(uid))
    } else {
        Ok(None)
    }
}

/// `RecordNotFound` after `require_context` found user `uid`.
fn user_nf(uid: i64) -> Fallback {
    Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("User", uid, None))
}

async fn user_assoc_upsert(call: Call, raw_uid: String, raw_id: Option<String>) -> Outcome {
    require_user(&call)?;
    let Some(uid) = resolve_user_ctx_id(&call, &raw_uid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let pool = call.ctx.app.db.default_pool();
    let existing = if let Some(raw) = raw_id.as_deref().filter(|s| !s.is_empty()) {
        if let Ok(aid) = parse_id(raw) {
            writes::find_rubric_association_in_context(pool, "User", uid, aid)
                .await?
                .filter(|a| a.workflow_state == "active")
        } else {
            None
        }
    } else {
        None
    };
    if existing.is_none() {
        let ra_param = call.params.value("rubric_association");
        let rid = ra_param
            .and_then(|p| p.get("rubric_id"))
            .and_then(Param::text)
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| parse_id(s).ok());
        let Some(rid) = rid else {
            return Err(user_nf(uid));
        };
        if writes::find_rubric_full(pool, rid).await?.is_none() {
            return Err(user_nf(uid));
        }
    }
    Ok(unauthorized(&call))
}

async fn user_assoc_destroy_inner(call: Call, raw_uid: String, raw_id: String) -> Outcome {
    require_user(&call)?;
    let Some(uid) = resolve_user_ctx_id(&call, &raw_uid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Ok(aid) = parse_id(&raw_id) else {
        return Err(user_nf(uid));
    };
    let pool = call.ctx.app.db.default_pool();
    let exists = writes::find_rubric_association_in_context(pool, "User", uid, aid)
        .await?
        .is_some_and(|a| a.workflow_state == "active");
    if !exists {
        return Err(user_nf(uid));
    }
    Ok(unauthorized(&call))
}

async fn user_rubric_write(
    call: Call,
    raw_uid: String,
    raw_id: Option<String>,
    is_destroy: bool,
) -> Outcome {
    require_user(&call)?;
    let Some(uid) = resolve_user_ctx_id(&call, &raw_uid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if is_destroy {
        let Some(rid) = raw_id.as_deref().and_then(|s| parse_id(s).ok()) else {
            return Err(Fallback::nil_method("rubric"));
        };
        let pool = call.ctx.app.db.default_pool();
        if writes::find_active_assoc_for_rubric_destroy(pool, rid, "User", uid)
            .await?
            .is_none()
        {
            return Err(Fallback::nil_method("rubric"));
        }
    }
    Ok(unauthorized(&call))
}
