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
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{
    PerformableMethod, RubyJob, RubyOptions, enqueue as enqueue_ruby_job, shard_id_from_default,
};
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

fn unprocessable(call: &Call, errors: Vec<Value>) -> Response {
    call.error(ApiError::Json(
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({ "errors": errors }),
    ))
}

fn format_ruby_points(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{:.1}", v)
    } else {
        v.to_string()
    }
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
    let (ct, cid) = ctx.context_pair().expect("only called for a Course or an Account");
    let pool = call.ctx.app.db.default_pool();

    let mastery_scales_on = perm
        .account_feature_enabled(root_id, "account_level_mastery_scales")
        .await?;
    let raw_ratings = match call.params.value("ratings") {
        Some(Param::List(items)) => items,
        None | Some(Param::Null) => {
            return Ok(unprocessable(
                &call,
                vec![json!({
                    "field": "outcome_proficiency_ratings",
                    "message": "Missing required ratings",
                    "error_code": "blank"
                })],
            ));
        }
        _ => return Err(Fallback::nil_method("each_with_index")),
    };

    let mut inputs = Vec::with_capacity(raw_ratings.len());
    let mut rating_errors: Vec<Value> = Vec::new();
    for item in raw_ratings {
        if !matches!(item, Param::Hash(_)) {
            continue;
        }
        let description = item
            .get("description")
            .and_then(Param::text)
            .unwrap_or("")
            .to_string();
        if description.trim().is_empty() {
            rating_errors.push(json!({
                "field": "outcome_proficiency_ratings.description",
                "message": "can't be blank",
                "error_code": "blank"
            }));
        }
        let points_raw = item.get("points");
        let points = match parse_f64_param(points_raw) {
            Some(v) if v >= 0.0 => v,
            Some(_) => {
                rating_errors.push(json!({
                    "field": "outcome_proficiency_ratings.points",
                    "message": "must be greater than or equal to 0",
                    "error_code": "greater_than_or_equal_to"
                }));
                -1.0
            }
            None => {
                if points_raw.and_then(Param::text).is_none_or(|s| s.trim().is_empty()) {
                    rating_errors.push(json!({
                        "field": "outcome_proficiency_ratings.points",
                        "message": "can't be blank",
                        "error_code": "blank"
                    }));
                }
                rating_errors.push(json!({
                    "field": "outcome_proficiency_ratings.points",
                    "message": "is not a number",
                    "error_code": "not_a_number"
                }));
                0.0
            }
        };
        let mastery = parse_bool_param(item.get("mastery"));
        let color = item
            .get("color")
            .and_then(Param::text)
            .unwrap_or("")
            .to_string();
        if color.trim().is_empty() {
            rating_errors.push(json!({
                "field": "outcome_proficiency_ratings.color",
                "message": "can't be blank",
                "error_code": "blank"
            }));
        }
        if !valid_hex_color(&color) {
            rating_errors.push(json!({
                "field": "outcome_proficiency_ratings.color",
                "message": "is invalid",
                "error_code": "invalid"
            }));
        }
        inputs.push(RatingInput {
            description,
            points,
            mastery,
            color,
        });
    }

    let mut errors = rating_errors;
    if inputs.is_empty() {
        errors.push(json!({
            "field": "outcome_proficiency_ratings",
            "message": "Missing required ratings",
            "error_code": "blank"
        }));
    }
    if inputs.iter().filter(|r| r.mastery).count() != 1 {
        let msg = "Exactly one rating can have mastery";
        errors.push(json!({
            "field": "outcome_proficiency_ratings",
            "message": msg,
            "error_code": msg
        }));
    }
    for w in inputs.windows(2) {
        if w[0].points <= w[1].points {
            let msg = format!(
                "Points should be strictly decreasing: {} <= {}",
                format_ruby_points(w[0].points),
                format_ruby_points(w[1].points)
            );
            errors.push(json!({
                "field": "outcome_proficiency_ratings",
                "message": msg,
                "error_code": msg
            }));
        }
    }
    if !errors.is_empty() {
        return Ok(unprocessable(&call, errors));
    }

    let previous = match db::find_outcome_proficiency(pool, ct, cid, false).await? {
        Some(prof) => db::proficiency_ratings(pool, prof.id).await?,
        None => vec![],
    };
    // Rating after_commit runs on update only. Newly inserted and removed
    // ratings affect the scale but do not enqueue student recalculation.
    let score_changed = previous
        .iter()
        .zip(&inputs)
        .any(|(a, b)| a.points != b.points || a.mastery != b.mastery);
    let changed = score_changed
        || previous.len() != inputs.len()
        || previous
            .iter()
            .zip(&inputs)
            .any(|(a, b)| a.description != b.description || a.color != b.color);
    let rollup = score_changed
        && matches!(ctx, ContextObj::Course(_))
        && perm.site_admin_feature_enabled("outcomes_rollup_propagation").await?;
    if !changed {
        return Ok(call.json(ratings_json(&previous)));
    }
    let now = call.ctx.clock.now_naive();
    let (prof, final_ratings) =
        writes::upsert_outcome_proficiency(pool, ct, cid, root_id, &inputs, now).await?;

    if rollup {
        super::callbacks::enqueue_course_rollups(pool, cid, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if mastery_scales_on && call.ctx.app.test_mode {
        super::callbacks::update_mastery_scales(&call, &perm, (ct, cid), now)
            .await
            .map_err(Fallback::after_write)?;
    } else if mastery_scales_on {
        let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
        let prof_gid = default_shard * 10_000_000_000_000 + prof.id;
        let shard_id = shard_id_from_default(default_shard);
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "OutcomeProficiency",
            prof.id,
            "update_associated_rubrics",
        ));
        let opts = RubyOptions {
            strand: Strand::One(format!("update_rubrics_from_mastery_scales_{prof_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    Ok(call.json(ratings_json(&final_ratings)))
}
