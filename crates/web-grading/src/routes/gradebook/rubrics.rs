//! `GET /courses/{course_id}/grading_rubrics` (`gradebooks#grading_rubrics`).
//! Both `optimized_grading_rubrics` branches render the same JSON. Without
//! `context_code` it lists `Context#rubric_contexts`; with one it renders
//! `Context.sorted_rubrics` as `as_json(methods: [:context_name],
//! include: :rubric)`.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::PgPool;
use canvas_db::gradebook_rubrics_rows as db;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{Outcome, Perms, load_course, unauthorized};
use crate::AppState;
use crate::api::{self, Call, Fallback};

pub async fn grading_rubrics(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle(call, course_id)).await
}

/// One bookmarked active association: `(rubric_id, context_type, context_id)`.
type Assoc = (i64, String, i64);

async fn handle(call: Call, raw_course_id: String) -> Outcome {
    // Rails renders its HTML 404 page here.
    let Ok(course) = load_course(&call, &raw_course_id).await? else {
        return Err(match &call.ctx.login {
            // the hoisted `require_user`
            None => Fallback::LOGIN_REQUIRED,
            Some(_) => Fallback::NOT_FOUND,
        });
    };
    let mut perms = Perms::load(&call, &course).await?;
    let uid = call.ctx.login.as_ref().map(|l| l.user.id);
    if !perms
        .grants_course_any(course.id, uid, &["read_rubrics", "manage_rubrics"])
        .await?
    {
        return Ok(unauthorized(&call));
    }
    // The optimized branch renders the same JSON, except it paginates
    // (and filters by `search_term`) under `grading_rubrics_pagination`.
    let paged = call
        .params
        .get("page")
        .is_some_and(|v| !v.trim().is_empty())
        || call
            .params
            .get("per_page")
            .is_some_and(|v| !v.trim().is_empty());
    let paginate_optimized = paged
        && call.params.get("context_code").is_some()
        && perms.site_admin_flag("optimized_grading_rubrics").await?
        && perms.account_flag(course.root_account_id, "grading_rubrics_pagination").await?;
    let pool = call.ctx.app.db.default_pool();
    let contexts = rubric_contexts(pool, course.id, course.account_id, uid).await?;
    let no_store = |mut res: Response| -> Response {
        let h = res.headers_mut();
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        res
    };
    let Some(code) = call.params.get("context_code").map(str::to_string) else {
        return Ok(no_store(call.json(Value::Array(contexts))));
    };
    let found = contexts.iter().any(|c| c["context_code"] == code.as_str());
    let (ctype, cid) = if found {
        parse_code(&code).unwrap_or_else(|| ("Course".to_string(), course.id))
    } else {
        ("Course".to_string(), course.id)
    };
    let mut data = sorted_rubrics(pool, &ctype, cid).await?;
    if paginate_optimized {
        if let Value::Array(mut items) = data {
            if let Some(term) = call.params.get("search_term").map(str::trim).filter(|s| !s.is_empty()) {
                let needle = term.to_ascii_lowercase();
                items.retain(|it| {
                    it.get("rubric_association")
                        .and_then(|ra| ra.get("rubric"))
                        .and_then(|r| r.get("title"))
                        .and_then(Value::as_str)
                        .is_some_and(|t| t.to_ascii_lowercase().contains(&needle))
                });
            }
            let page = api::paginate::Page::from_params(&call.params, items.len())
                .ok_or(Fallback::INVALID_PAGE)?;
            let mut slice = Value::Array(page.slice(&items).to_vec());
            api::json::stringify_ids(&mut slice);
            let base = format!("{}/courses/{}/grading_rubrics", call.origin, course.id);
            let link = page.link_header(&base, &call.params);
            return Ok(no_store(api::with_link(call.json(slice), &link)));
        }
    }
    api::json::stringify_ids(&mut data);
    Ok(no_store(call.json(data)))
}

fn parse_code(code: &str) -> Option<(String, i64)> {
    let (t, id) = code.rsplit_once('_')?;
    let ty = match t {
        "course" => "Course",
        "account" => "Account",
        _ => return None,
    };
    Some((ty.to_string(), id.parse().ok()?))
}

fn asset(ctype: &str, cid: i64) -> String {
    format!("{}_{cid}", ctype.to_ascii_lowercase())
}

/// `Context#rubric_contexts_legacy(user)`.
async fn rubric_contexts(
    pool: &PgPool,
    course_id: i64,
    account_id: i64,
    user_id: Option<i64>,
) -> Result<Vec<Value>, Fallback> {
    let mut course_ids = vec![course_id];
    if let Some(uid) = user_id {
        // `participating_instructor_course_with_concluded_ids`
        let ids = db::instructor_course_ids_with_concluded(pool, uid).await?;
        for id in ids {
            if !course_ids.contains(&id) {
                course_ids.push(id);
            }
        }
    }
    let mut codes: Vec<String> = course_ids.iter().map(|id| format!("course_{id}")).collect();
    let chain = db::account_and_ancestor_ids(pool, account_id).await?;
    codes.extend(chain.iter().map(|id| format!("account_{id}")));

    let rows: Vec<Assoc> = db::bookmarked_associations(pool, &codes).await?;
    // uniq by [rubric_id, context], then group by context.
    let mut seen = std::collections::HashSet::new();
    let mut order: Vec<(String, i64)> = Vec::new();
    let mut counts: HashMap<(String, i64), i64> = HashMap::new();
    for (rid, ctype, cid) in rows {
        if !seen.insert((rid, ctype.clone(), cid)) {
            continue;
        }
        let key = (ctype, cid);
        if !counts.contains_key(&key) {
            order.push(key.clone());
        }
        *counts.entry(key).or_default() += 1;
    }
    let mut out = Vec::with_capacity(order.len());
    let mut names = Vec::with_capacity(order.len());
    for key in &order {
        let name = context_name(pool, &key.0, key.1).await?;
        names.push(name.clone());
        out.push(json!({
            "rubrics": counts[key],
            "context_code": asset(&key.0, key.1),
            "name": name,
        }));
    }
    let sorted = collate(pool, &names).await?;
    Ok(sorted.into_iter().map(|i| out[i].clone()).collect())
}

/// `context.short_name`: a course's `course_code`, an account's `name`.
async fn context_name(pool: &PgPool, ctype: &str, cid: i64) -> Result<Option<String>, Fallback> {
    let row = db::context_short_name(pool, ctype, cid).await?;
    row.ok_or_else(|| Fallback::nil_method("short_name"))
}

/// `Canvas::ICU.collate_by` (numeric ICU root collation; nil sorts last).
async fn collate(pool: &PgPool, keys: &[Option<String>]) -> Result<Vec<usize>, Fallback> {
    if keys.len() <= 1 {
        return Ok((0..keys.len()).collect());
    }
    Ok(db::icu_numeric_order(pool, keys).await?)
}

/// `Context.sorted_rubrics_legacy(context)` mapped through the controller's
/// `as_json` with shard-aware context codes.
async fn sorted_rubrics(pool: &PgPool, ctype: &str, cid: i64) -> Result<Value, Fallback> {
    let all_rows = db::bookmarked_association_records(pool, &asset(ctype, cid)).await?;
    let mut seen = std::collections::HashSet::new();
    let rows: Vec<_> = all_rows.into_iter().filter(|r| seen.insert(r.0)).collect();
    let titles: Vec<Option<String>> = rows.iter().map(|r| r.5.clone()).collect();
    let order = collate(pool, &titles).await?;
    let mut out = Vec::with_capacity(rows.len());
    for i in order {
        let (_, ra_json, r_json, r_ctype, r_cid, _) = &rows[i];
        let mut ra = record(ra_json, "summary_data")?;
        let mut rubric = record(r_json, "data")?;
        let ra_ctype = ra["context_type"].as_str().unwrap_or_default().to_string();
        let ra_cid = ra["context_id"].as_i64().unwrap_or_default();
        let name = context_name(pool, &ra_ctype, ra_cid).await?;
        ra.insert("context_name".into(), json!(name));
        ra.insert("context_code".into(), json!(asset(&ra_ctype, ra_cid)));
        rubric.insert("context_code".into(), json!(asset(r_ctype, *r_cid)));
        ra.insert("rubric".into(), Value::Object(rubric));
        out.push(json!({ "rubric_association": Value::Object(ra) }));
    }
    Ok(Value::Array(out))
}

/// A `row_to_json` record as ActiveRecord `serializable_hash` writes it:
/// whole-second UTC times and the YAML-serialized column decoded.
fn record(raw: &str, yaml_col: &str) -> Result<Map<String, Value>, Fallback> {
    let mut m = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for key in ["created_at", "updated_at"] {
        if let Some(Value::String(s)) = m.get(key) {
            if let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
                m.insert(key.into(), json!(api::json::time(t.and_utc())));
            }
        }
    }
    if let Some(Value::String(s)) = m.get(yaml_col) {
        let doc = crate::api::raised::yaml(s)?;
        let v = yaml_to_json(&doc)?;
        m.insert(yaml_col.into(), v);
    }
    Ok(m)
}

fn yaml_to_json(v: &Yaml) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}
