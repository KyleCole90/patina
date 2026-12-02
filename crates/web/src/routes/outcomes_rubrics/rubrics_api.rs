//! `RubricsApiController` (`app/controllers/rubrics_api_controller.rb`).
//! - `GET  /api/v1/{courses,accounts}/{id}/rubrics`
//! - `GET  /api/v1/{courses,accounts}/{id}/rubrics/{rubric_id}`
//! - `GET  /api/v1/{courses,accounts}/{id}/rubrics/{rubric_id}/used_locations`
//! - `GET  /api/v1/{courses,accounts}/{id}/rubrics/upload/{import_id}`
//! - `POST /api/v1/{courses,accounts}/{id}/rubrics/download_rubrics`

use std::collections::BTreeMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows::{
    self as db, RubricAssessmentRow, RubricAssociationRow, RubricRow,
};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, Perm, ScopeKind, iso8601_utc, json_number_f64, load_context, opt_i64, opt_str,
    parse_id, ruby_array, scope_for_context, serialize_user_json, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

const VALID_ASSESSMENT_SCOPES: &[&str] = &["assessments", "graded_assessments", "peer_assessments"];
const VALID_ASSOCIATION_SCOPES: &[&str] = &[
    "associations",
    "assignment_associations",
    "course_associations",
    "account_associations",
];

pub async fn course_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index(call, ScopeKind::Course, id)).await
}

pub async fn account_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index(call, ScopeKind::Account, id)).await
}

pub async fn course_show(
    State(app): State<AppState>,
    Path((ctx_id, rubric_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Course, ctx_id, rubric_id)).await
}

pub async fn account_show(
    State(app): State<AppState>,
    Path((ctx_id, rubric_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Account, ctx_id, rubric_id)).await
}

pub async fn course_used_locations(
    State(app): State<AppState>,
    Path((ctx_id, rubric_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        used_locations(call, ScopeKind::Course, ctx_id, rubric_id)
    })
    .await
}

pub async fn account_used_locations(
    State(app): State<AppState>,
    Path((ctx_id, rubric_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        used_locations(call, ScopeKind::Account, ctx_id, rubric_id)
    })
    .await
}

pub async fn course_upload_status(
    State(app): State<AppState>,
    Path((ctx_id, import_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        upload_status(call, ScopeKind::Course, ctx_id, import_id)
    })
    .await
}

pub async fn account_upload_status(
    State(app): State<AppState>,
    Path((ctx_id, import_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        upload_status(call, ScopeKind::Account, ctx_id, import_id)
    })
    .await
}

pub async fn course_download_rubrics(
    State(app): State<AppState>,
    Path(ctx_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        download_rubrics(call, ScopeKind::Course, ctx_id)
    })
    .await
}

pub async fn account_download_rubrics(
    State(app): State<AppState>,
    Path(ctx_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        download_rubrics(call, ScopeKind::Account, ctx_id)
    })
    .await
}

fn yaml_to_json(v: &Yaml) -> Result<Value, Fallback> {
    match v {
        Yaml::Nil => Ok(Value::Null),
        Yaml::Bool(b) => Ok(json!(b)),
        Yaml::Int(n) => Ok(json!(n)),
        Yaml::Float(f) => Ok(json_number_f64(*f)),
        Yaml::BigDecimal(s) => {
            let f = yaml::parse_bigdecimal(s).map_err(|_| Fallback("BigDecimal in rubric YAML"))?;
            Ok(json_number_f64(f))
        }
        Yaml::Str(s) | Yaml::Symbol(s) => Ok(Value::String(s.clone())),
        Yaml::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(yaml_to_json(item)?);
            }
            Ok(Value::Array(out))
        }
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let key = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    _ => return Err(Fallback("non-string key in rubric YAML")),
                };
                m.insert(key, yaml_to_json(val)?);
            }
            Ok(Value::Object(m))
        }
        _ => Err(Fallback("unsupported YAML tag in rubric data")),
    }
}

pub(super) fn decode_rubric_data(raw: Option<&str>) -> Result<Value, Fallback> {
    match raw.filter(|s| !s.trim().is_empty()) {
        None => Ok(Value::Array(vec![])),
        Some(s) => {
            let doc = yaml::decode(s).map_err(|_| Fallback("rubric data YAML decode"))?;
            yaml_to_json(&doc)
        }
    }
}

fn rubric_association_json(ra: &RubricAssociationRow) -> Value {
    // Match API_ALLOWED_RUBRIC_ASSOCIATION_OUTPUT_FIELDS column order in rubric_associations table
    let mut m = Map::new();
    m.insert("id".into(), json!(ra.id));
    m.insert("rubric_id".into(), opt_i64(ra.rubric_id));
    m.insert("association_type".into(), opt_str(ra.association_type.clone()));
    m.insert("association_id".into(), opt_i64(ra.association_id));
    m.insert(
        "use_for_grading".into(),
        ra.use_for_grading.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert("summary_data".into(), opt_str(ra.summary_data.clone()));
    m.insert("purpose".into(), opt_str(ra.purpose.clone()));
    m.insert(
        "hide_score_total".into(),
        ra.hide_score_total.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert(
        "hide_points".into(),
        ra.hide_points.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert(
        "hide_outcome_results".into(),
        ra.hide_outcome_results.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    Value::Object(m)
}

fn rubric_assoc_full_json(raw: &str, hide_points: Option<bool>) -> Result<Value, Fallback> {
    let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(raw) else {
        return Err(Fallback("rubric_assessment_json style=full assoc row json"));
    };
    for key in ["created_at", "updated_at"] {
        if let Some(Value::String(s)) = m.get(key) {
            let t = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                .map_err(|_| Fallback("rubric_assessment_json style=full assoc timestamp"))?;
            m.insert(key.into(), json!(api::json::time(t.and_utc())));
        }
    }
    if let Some(Value::String(s)) = m.get("summary_data") {
        m.insert("summary_data".into(), decode_rubric_data(Some(s))?);
    }
    m.insert(
        "hide_points".into(),
        hide_points.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    Ok(Value::Object(m))
}

fn rubric_assessment_json(
    ra: &RubricAssessmentRow,
    style: Option<&str>,
    assoc_json_map: &std::collections::HashMap<i64, Value>,
) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(ra.id));
    m.insert("rubric_id".into(), json!(ra.rubric_id));
    m.insert("rubric_association_id".into(), json!(ra.rubric_association_id));
    let rounded_score = ra.score.map(|s| (s * 10000.0).round() / 10000.0);
    m.insert(
        "score".into(),
        rounded_score.map(json_number_f64).unwrap_or(Value::Null),
    );
    m.insert("artifact_type".into(), opt_str(ra.artifact_type.clone()));
    m.insert("artifact_id".into(), opt_i64(ra.artifact_id));
    m.insert(
        "artifact_attempt".into(),
        ra.artifact_attempt.map(|n| json!(n)).unwrap_or(Value::Null),
    );
    m.insert("assessment_type".into(), opt_str(ra.assessment_type.clone()));
    m.insert("assessor_id".into(), json!(ra.assessor_id));
    if style == Some("full") {
        m.insert("data".into(), decode_rubric_data(ra.data.as_deref())?);
        if let Some(aj) = assoc_json_map.get(&ra.rubric_association_id) {
            m.insert("rubric_association".into(), aj.clone());
        }
    }
    if style == Some("comments_only") {
        let data = decode_rubric_data(ra.data.as_deref())?;
        let comments: Vec<Value> = match data {
            Value::Array(items) => items
                .into_iter()
                .map(|item| item.get("comments").cloned().unwrap_or(Value::Null))
                .collect(),
            _ => vec![],
        };
        m.insert("comments".into(), Value::Array(comments));
    }
    Ok(Value::Object(m))
}

pub(super) fn rubric_json_simple(r: &RubricRow) -> Result<Value, Fallback> {
    let empty = std::collections::HashMap::new();
    rubric_json(r, None, None, None, &empty)
}

fn rubric_json(
    r: &RubricRow,
    assessments: Option<&[RubricAssessmentRow]>,
    associations: Option<&[RubricAssociationRow]>,
    style: Option<&str>,
    assoc_json_map: &std::collections::HashMap<i64, Value>,
) -> Result<Value, Fallback> {
    let data = decode_rubric_data(r.data.as_deref())?;
    let mut m = Map::new();
    // Match `Api::V1::Rubric::API_ALLOWED_RUBRIC_OUTPUT_FIELDS` order
    m.insert("id".into(), json!(r.id));
    m.insert("title".into(), opt_str(r.title.clone()));
    m.insert("context_id".into(), opt_i64(r.context_id));
    m.insert("context_type".into(), opt_str(r.context_type.clone()));
    m.insert(
        "points_possible".into(),
        r.points_possible.map(json_number_f64).unwrap_or(Value::Null),
    );
    m.insert("reusable".into(), r.reusable.map(|b| json!(b)).unwrap_or(Value::Null));
    m.insert("public".into(), r.public.map(|b| json!(b)).unwrap_or(Value::Null));
    m.insert("read_only".into(), r.read_only.map(|b| json!(b)).unwrap_or(Value::Null));
    m.insert(
        "free_form_criterion_comments".into(),
        r.free_form_criterion_comments
            .map(|b| json!(b))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "hide_score_total".into(),
        r.hide_score_total.map(|b| json!(b)).unwrap_or(Value::Null),
    );
    m.insert("data".into(), data.clone());
    m.insert("rating_order".into(), opt_str(r.rating_order.clone()));
    m.insert("button_display".into(), opt_str(r.button_display.clone()));
    if style == Some("full") {
        m.insert("criteria".into(), data);
    }
    if let Some(ass) = assessments {
        let mut out = Vec::with_capacity(ass.len());
        for a in ass {
            out.push(rubric_assessment_json(a, style, assoc_json_map)?);
        }
        m.insert("assessments".into(), Value::Array(out));
    }
    if let Some(assocs) = associations {
        let out: Vec<Value> = assocs.iter().map(rubric_association_json).collect();
        m.insert("associations".into(), Value::Array(out));
    }
    Ok(Value::Object(m))
}

fn push_ctx_err(errs: &mut Map<String, Value>, key: &str, msg: String) {
    let entry = json!({
        "attribute": key,
        "message": msg,
        "type": msg,
    });
    match errs.get_mut(key).and_then(Value::as_array_mut) {
        Some(arr) => arr.push(entry),
        None => {
            errs.insert(key.into(), Value::Array(vec![entry]));
        }
    }
}

fn validate_args(call: &Call) -> Result<Option<Value>, Fallback> {
    let mut errs = Map::new();
    let style = call.params.get("style");
    if let Some(s) = style {
        if !matches!(s, "full" | "comments_only") {
            push_ctx_err(
                &mut errs,
                "style",
                "invalid style requested. Must be one of the following: full, comments_only".into(),
            );
        }
    }
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let invalid_inc = includes.iter().any(|i| {
        !VALID_ASSESSMENT_SCOPES.contains(&i.as_str())
            && !VALID_ASSOCIATION_SCOPES.contains(&i.as_str())
    });
    if invalid_inc {
        let all = [VALID_ASSESSMENT_SCOPES, VALID_ASSOCIATION_SCOPES].concat();
        push_ctx_err(
            &mut errs,
            "include",
            format!(
                "invalid include value requested. Must be one of the following: {}",
                all.join(", ")
            ),
        );
    } else {
        let assoc_matches: Vec<&str> = includes
            .iter()
            .map(String::as_str)
            .filter(|i| VALID_ASSOCIATION_SCOPES.contains(i))
            .collect();
        if assoc_matches.len() > 1 {
            push_ctx_err(
                &mut errs,
                "include",
                format!(
                    "cannot list multiple association includes. Multiple given: {}",
                    assoc_matches.join(", ")
                ),
            );
        }
        let assess_matches: Vec<&str> = includes
            .iter()
            .map(String::as_str)
            .filter(|i| VALID_ASSESSMENT_SCOPES.contains(i))
            .collect();
        if assess_matches.len() > 1 {
            push_ctx_err(
                &mut errs,
                "include",
                format!(
                    "cannot list multiple assessment includes. Multiple given: {}",
                    assess_matches.join(", ")
                ),
            );
        }
        if style.is_some() && assess_matches.len() != 1 {
            push_ctx_err(
                &mut errs,
                "style",
                "invalid parameters. Style parameter passed without requesting assessments".into(),
            );
        }
    }
    if errs.is_empty() {
        Ok(None)
    } else {
        Ok(Some(json!({ "errors": Value::Object(errs) })))
    }
}

async fn index(call: Call, scope: ScopeKind, raw_ctx_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_rubrics").await? {
        return Ok(unauthorized(&call));
    }

    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let all = db::list_context_rubrics(pool, ct, cid).await?;
    let Some(page) = Page::from_params(&call.params, all.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let base_url = format!("{}/api/v1/{}/rubrics", call.origin, ctx.api_segment());
    let link = page.link_header(&base_url, &call.params);
    let empty_assocs = std::collections::HashMap::new();
    let mut out = Vec::new();
    for r in page.slice(&all) {
        out.push(rubric_json(r, None, None, None, &empty_assocs)?);
    }
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn show(call: Call, scope: ScopeKind, raw_ctx_id: String, raw_rubric_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let validation_errs = validate_args(&call)?;
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_rubrics").await? {
        return Ok(unauthorized(&call));
    }

    let rubric_id = parse_id(&raw_rubric_id)?;
    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let Some(rubric) = db::find_bookmarked_rubric(pool, ct, cid, rubric_id).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Rubric not found" }),
        )));
    };
    if rubric.workflow_state == "deleted" {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Rubric not found" }),
        )));
    }
    if let Some(errs) = validation_errs {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, errs)));
    }

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let assess_scope = includes
        .iter()
        .map(String::as_str)
        .find(|i| VALID_ASSESSMENT_SCOPES.contains(i));
    let assoc_scope = includes
        .iter()
        .map(String::as_str)
        .find(|i| VALID_ASSOCIATION_SCOPES.contains(i));

    let assessments = match assess_scope {
        None => None,
        Some(s) => {
            let course_ctx = (ct == "Course").then_some(cid);
            let atype = match s {
                "graded_assessments" => Some("grading"),
                "peer_assessments" => Some("peer_review"),
                _ => None,
            };
            Some(db::rubric_assessments_for_rubric(pool, rubric.id, course_ctx, atype).await?)
        }
    };
    let associations = match assoc_scope {
        None => None,
        Some(s) => {
            let atype = match s {
                "assignment_associations" => Some("Assignment"),
                "course_associations" => Some("Course"),
                "account_associations" => Some("Account"),
                _ => None,
            };
            Some(db::rubric_associations_for_rubric(pool, rubric.id, atype).await?)
        }
    };

    let style = call.params.get("style");
    let mut assoc_json_map = std::collections::HashMap::new();
    if style == Some("full") {
        if let Some(ref ass_list) = assessments {
            if !ass_list.is_empty() {
                if perm
                    .account_feature_enabled(
                        ctx.root_account_id(call.ctx.domain_root_account.id),
                        "restrict_quantitative_data",
                    )
                    .await?
                {
                    return Err(Fallback(
                        "rubric_assessment_json style=full with restrict_quantitative_data",
                    ));
                }
                let mut assoc_ids: Vec<i64> =
                    ass_list.iter().map(|a| a.rubric_association_id).collect();
                assoc_ids.sort_unstable();
                assoc_ids.dedup();
                for (aid, hp, raw) in
                    db::active_rubric_associations_json_by_ids(pool, &assoc_ids).await?
                {
                    assoc_json_map.insert(aid, rubric_assoc_full_json(&raw, hp)?);
                }
            }
        }
    }

    let body = rubric_json(
        &rubric,
        assessments.as_deref(),
        associations.as_deref(),
        style,
        &assoc_json_map,
    )?;
    Ok(call.json(body))
}

fn course_concluded(
    workflow_state: &str,
    conclude_at: Option<NaiveDateTime>,
    restrict: Option<bool>,
    term_end_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> bool {
    if workflow_state == "completed" {
        return true;
    }
    if restrict.unwrap_or(false) {
        if let Some(end) = conclude_at {
            return end <= now;
        }
    }
    if conclude_at.is_none() {
        if let Some(tend) = term_end_at {
            return tend <= now;
        }
    }
    false
}

async fn used_locations(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_rubric_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_rubrics").await? {
        return Ok(unauthorized(&call));
    }

    let rubric_id = parse_id(&raw_rubric_id)?;
    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let Some(rubric) = db::find_bookmarked_rubric(pool, ct, cid, rubric_id).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Rubric not found" }),
        )));
    };
    if rubric.workflow_state == "deleted" {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Rubric not found" }),
        )));
    }

    let rows = db::rubric_used_locations(pool, rubric.id).await?;
    // Default per_page for used_locations is 100
    let mut page_params = call.params.clone();
    let per_page = call
        .params
        .get("per_page")
        .map_or(100, api::paginate::ruby_to_i)
        .clamp(1, 100);
    let current = match call.params.get("page") {
        None | Some("") => 1i128,
        Some(p) => {
            let n = api::paginate::ruby_to_i(p) as i128;
            if n < 1 {
                return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
            }
            n
        }
    };
    let page = Page {
        current,
        per_page,
        total: rows.len() as i64,
    };
    let _ = &mut page_params;
    let base_url = format!(
        "/api/v1/{}/rubrics/{}/used_locations",
        ctx.api_segment(),
        rubric.id
    );
    let link = page
        .link_header(&base_url, &call.params)
        .replace("?", "?include_host=true&");

    let now = call.ctx.clock.now_naive();
    let mut grouped: BTreeMap<(String, i64), (bool, Vec<Value>)> = BTreeMap::new();
    let mut order: Vec<(String, i64)> = Vec::new();
    for row in page.slice(&rows) {
        let cname = row.course_name.clone().unwrap_or_default();
        let key = (cname.clone(), row.course_id);
        if !grouped.contains_key(&key) {
            order.push(key.clone());
            let concluded = course_concluded(
                &row.course_workflow_state,
                row.course_conclude_at,
                row.course_restrict_dates,
                row.term_end_at,
                now,
            );
            grouped.insert(key.clone(), (concluded, Vec::new()));
        }
        grouped.get_mut(&key).unwrap().1.push(json!({
            "id": row.assignment_id,
            "title": row.assignment_title,
        }));
    }

    let out: Vec<Value> = order
        .into_iter()
        .map(|key| {
            let (concluded, assignments) = grouped.remove(&key).unwrap();
            let mut m = Map::new();
            m.insert("id".into(), json!(key.1));
            m.insert("name".into(), Value::String(key.0));
            m.insert("concluded?".into(), json!(concluded));
            m.insert("assignments".into(), Value::Array(assignments));
            Value::Object(m)
        })
        .collect();

    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn upload_status(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_import_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_rubrics").await? {
        return Ok(unauthorized(&call));
    }

    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let import_id = if raw_import_id == "latest" {
        None
    } else {
        Some(parse_id(&raw_import_id)?)
    };
    let Some(import) = db::find_rubric_import(pool, ct, cid, import_id).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "ActiveRecord::RecordNotFound" }),
        )));
    };

    let error_data: Value = match &import.error_data_text {
        Some(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        None => Value::Null,
    };

    let mut m = Map::new();
    m.insert("id".into(), json!(import.id));
    m.insert("root_account_id".into(), json!(import.root_account_id));
    m.insert("workflow_state".into(), Value::String(import.workflow_state));
    m.insert("user_id".into(), opt_i64(import.user_id));
    m.insert("attachment_id".into(), opt_i64(import.attachment_id));
    m.insert("progress".into(), json!(import.progress));
    m.insert("error_count".into(), json!(import.error_count));
    m.insert("error_data".into(), error_data);
    m.insert("created_at".into(), Value::String(iso8601_utc(import.created_at)));
    m.insert("updated_at".into(), Value::String(iso8601_utc(import.updated_at)));
    m.insert("account_id".into(), opt_i64(import.account_id));
    m.insert("course_id".into(), opt_i64(import.course_id));

    if let Some(uid) = import.user_id {
        // Notice Ruby: `user_json(import.user, import.user, session)` — viewer is `import.user`!
        let user = serialize_user_json(&call, uid, Some(uid), None, &[], &[]).await?;
        m.insert("user".into(), user);
    }
    if let Some(aid) = import.attachment_id {
        if let Some(att) = db::find_attachment_meta(pool, aid).await? {
            m.insert(
                "attachment".into(),
                json!({
                    "id": att.id,
                    "filename": att.filename,
                    "size": att.size,
                }),
            );
        }
    }

    Ok(call.json(Value::Object(m)))
}

fn csv_escape_opt(field: Option<&str>) -> String {
    match field {
        None => String::new(),
        Some("") => "\"\"".to_string(),
        Some(s) => {
            if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        }
    }
}

fn csv_row(fields: &[Option<String>]) -> String {
    let mut line = fields
        .iter()
        .map(|f| csv_escape_opt(f.as_deref()))
        .collect::<Vec<_>>()
        .join(",");
    line.push('\n');
    line
}

fn value_to_csv_cell(v: Option<&Value>) -> Option<String> {
    match v {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(other) => Some(other.to_string()),
    }
}

async fn download_rubrics(call: Call, scope: ScopeKind, raw_ctx_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    let rights: &[&str] = match ctx.context_pair() {
        Some(("Account", _)) => &["manage_rubrics"],
        _ => &["read_rubrics", "manage_rubrics"],
    };
    if !perm.context_grants_any(&ctx, me, rights).await? {
        return Ok(unauthorized(&call));
    }

    let raw_ids = ruby_array(&call.params, "rubric_ids").unwrap_or_default();
    if raw_ids.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "No rubric IDs provided" }),
        )));
    }
    let mut ids = Vec::with_capacity(raw_ids.len());
    for s in &raw_ids {
        ids.push(parse_id(s)?);
    }

    let (ct, cid) = ctx.context_pair().unwrap();
    let pool = call.ctx.app.db.default_pool();
    let rubrics = db::rubrics_for_context_by_ids(pool, ct, cid, &ids).await?;
    if rubrics.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "error": "No rubrics found" }),
        )));
    }

    let mut parsed: Vec<(&RubricRow, Vec<Value>)> = Vec::with_capacity(rubrics.len());
    let mut max_ratings = 0usize;
    for r in &rubrics {
        let data = decode_rubric_data(r.data.as_deref())?;
        let criteria = match data {
            Value::Array(a) => a,
            _ => vec![],
        };
        for c in &criteria {
            if let Some(Value::Array(rs)) = c.get("ratings") {
                max_ratings = max_ratings.max(rs.len());
            }
        }
        parsed.push((r, criteria));
    }

    let mut headers: Vec<Option<String>> = vec![
        Some("Rubric Name".to_string()),
        Some("Criteria Name".to_string()),
        Some("Criteria Description".to_string()),
        Some("Criteria Enable Range".to_string()),
    ];
    for _ in 0..max_ratings {
        headers.push(Some("Rating Name".to_string()));
        headers.push(Some("Rating Description".to_string()));
        headers.push(Some("Rating Points".to_string()));
    }
    let mut csv = csv_row(&headers);
    for (r, criteria) in parsed {
        let rname = r.title.clone();
        for c in criteria {
            let mut row: Vec<Option<String>> = vec![
                rname.clone(),
                value_to_csv_cell(c.get("description")),
                value_to_csv_cell(c.get("long_description")),
                value_to_csv_cell(c.get("criterion_use_range")),
            ];
            if let Some(Value::Array(rs)) = c.get("ratings") {
                for rating in rs {
                    row.push(value_to_csv_cell(rating.get("description")));
                    row.push(value_to_csv_cell(rating.get("long_description")));
                    row.push(value_to_csv_cell(rating.get("points")));
                }
            }
            csv.push_str(&csv_row(&row));
        }
    }

    let mut res = (StatusCode::OK, csv).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static(
            "attachment; filename=\"rubrics_export.csv\"; filename*=UTF-8''rubrics_export.csv",
        ),
    );
    Ok(res)
}
