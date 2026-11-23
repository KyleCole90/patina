//! `OutcomeProficiencyApiController` (`app/controllers/outcome_proficiency_api_controller.rb`).
//! - `GET  /api/v1/accounts/{account_id}/outcome_proficiency`
//! - `GET  /api/v1/courses/{course_id}/outcome_proficiency`
//! - `POST /api/v1/accounts/{account_id}/outcome_proficiency`
//! - `POST /api/v1/courses/{course_id}/outcome_proficiency`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::outcomes_rubrics_rows::{self as db, OutcomeProficiencyRatingRow};
use canvas_db::outcomes_rubrics_writes::{self as writes, RatingInput};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, Outcome, Perm, ScopeKind, json_number_f64, load_context,
    resolved_outcome_proficiency, scope_for_context, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub async fn account_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Account, id)).await
}

pub async fn course_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Course, id)).await
}

pub async fn account_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create(call, ScopeKind::Account, id)).await
}

pub async fn course_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create(call, ScopeKind::Course, id)).await
}

fn ratings_json(ratings: &[OutcomeProficiencyRatingRow]) -> Value {
    let arr: Vec<Value> = ratings
        .iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("description".into(), Value::String(r.description.clone()));
            m.insert("points".into(), json_number_f64(r.points));
            m.insert("mastery".into(), json!(r.mastery));
            m.insert("color".into(), Value::String(r.color.clone()));
            Value::Object(m)
        })
        .collect();
    json!({ "ratings": arr })
}

async fn show(call: Call, scope: ScopeKind, raw_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "read").await? {
        return Ok(unauthorized(&call));
    }

    let Some(prof) = resolved_outcome_proficiency(&call, &perm, &ctx).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "ActiveRecord::RecordNotFound" }),
        )));
    };
    Ok(call.json(ratings_json(&prof.ratings)))
}

fn parse_bool_param(p: Option<&Param>) -> bool {
    match p {
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s)) | Some(Param::Num(s)) => {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "true" | "t" | "1" | "yes" | "y" | "on"
            )
        }
        _ => false,
    }
}

fn parse_f64_param(p: Option<&Param>) -> Option<f64> {
    match p {
        Some(Param::Num(s)) | Some(Param::Str(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn valid_hex_color(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

async fn create(call: Call, scope: ScopeKind, raw_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_proficiency_scales").await? {
        return Ok(unauthorized(&call));
    }

    let root_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    // If account_level_mastery_scales is enabled, saving propagates changes to aligned rubrics
    // via a delayed job; if outcomes_rollup_propagation is enabled on a course, it enqueues rollups.
    if perm
        .account_feature_enabled(root_id, "account_level_mastery_scales")
        .await?
    {
        return Err(Fallback("outcome_proficiency propagate_changes_to_rubrics"));
    }
    if matches!(ctx, ContextObj::Course(_))
        && perm
            .site_admin_feature_enabled("outcomes_rollup_propagation")
            .await?
    {
        return Err(Fallback("outcome_proficiency rollup_calculation callback"));
    }

    let raw_ratings = match call.params.value("ratings") {
        Some(Param::List(items)) => items,
        _ => return Err(Fallback("outcome_proficiency missing/non-array ratings validation")),
    };

    let mut inputs = Vec::with_capacity(raw_ratings.len());
    for item in raw_ratings {
        let description = item
            .get("description")
            .and_then(Param::text)
            .unwrap_or("")
            .to_string();
        let points = match parse_f64_param(item.get("points")) {
            Some(v) if v >= 0.0 => v,
            _ => return Err(Fallback("outcome_proficiency invalid rating points")),
        };
        let mastery = parse_bool_param(item.get("mastery"));
        let color = item
            .get("color")
            .and_then(Param::text)
            .unwrap_or("")
            .to_string();
        if description.trim().is_empty() || !valid_hex_color(&color) {
            return Err(Fallback("outcome_proficiency rating validation error"));
        }
        inputs.push(RatingInput {
            description,
            points,
            mastery,
            color,
        });
    }

    // Validate model rules: non-empty, exactly 1 mastery, strictly decreasing points
    if inputs.is_empty() {
        return Err(Fallback("outcome_proficiency empty ratings validation"));
    }
    if inputs.iter().filter(|r| r.mastery).count() != 1 {
        return Err(Fallback("outcome_proficiency single_mastery_rating validation"));
    }
    if inputs.windows(2).any(|w| w[0].points <= w[1].points) {
        return Err(Fallback("outcome_proficiency strictly_decreasing_points validation"));
    }

    let (ct, cid) = ctx.context_pair().ok_or(Fallback("global outcome_proficiency"))?;
    let pool = call.ctx.app.db.default_pool();
    let (_prof, final_ratings) =
        writes::upsert_outcome_proficiency(pool, ct, cid, root_id, &inputs, call.ctx.clock.now_naive())
            .await?;

    // Note: in Rails, Account#clear_downstream_caches clears Redis cache keys; test mode flushes
    // Redis between examples, and we check if Redis cache might have stale entry in same example.
    let _ = db::find_outcome_proficiency; // keep import clean
    Ok(call.json(ratings_json(&final_ratings)))
}
