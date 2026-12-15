//! The part of `routes::outcomes_rubrics::html` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics/html.rs.

use std::fmt::Write as _;
use canvas_db::outcomes_rubrics_rows as db;
use canvas_db::outcomes_rubrics_rows::{OutcomeCalculationMethodRow, OutcomeProficiencyRatingRow};
use canvas_db::outcomes_rubrics_writes as writes;
use serde_json::{Map, Value, json};

use super::common::json_number_f64;
use crate::api::Fallback;
use crate::page::Req;

pub fn proficiency_as_json(ratings: &[OutcomeProficiencyRatingRow]) -> Value {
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

pub fn calc_method_as_json(m: &OutcomeCalculationMethodRow) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(m.id));
    obj.insert("context_id".into(), json!(m.context_id));
    obj.insert("context_type".into(), Value::String(m.context_type.clone()));
    obj.insert("calculation_method".into(), Value::String(m.calculation_method.clone()));
    obj.insert(
        "calculation_int".into(),
        m.calculation_int.map(|n| json!(n)).unwrap_or(Value::Null),
    );
    Value::Object(obj)
}

pub async fn insert_mastery_scales_js_env(
    env: &mut Map<String, Value>,
    req: &Req,
    mastery_scales: bool,
    context_type: &str,
    context_id: i64,
    account_id: i64,
) -> Result<(), Fallback> {
    if !mastery_scales {
        return Ok(());
    }
    let pool = req.ctx.app.db.default_pool();
    let chain = db::account_chain_ids(pool, account_id).await?;

    // Resolve outcome_proficiency
    let mut prof_json = Value::Null;
    if context_type == "Course" {
        if let Some(p) = db::find_outcome_proficiency(pool, "Course", context_id, true).await? {
            let ratings = db::proficiency_ratings(pool, p.id).await?;
            prof_json = proficiency_as_json(&ratings);
        }
    }
    if prof_json.is_null() {
        for &aid in &chain {
            if let Some(p) = db::find_outcome_proficiency(pool, "Account", aid, true).await? {
                let ratings = db::proficiency_ratings(pool, p.id).await?;
                prof_json = proficiency_as_json(&ratings);
                break;
            }
        }
    }
    if prof_json.is_null() {
        let root_id = chain.last().copied().unwrap_or(account_id);
        let (_, ratings) = writes::find_or_create_default_outcome_proficiency(
            pool,
            "Account",
            root_id,
            root_id,
            req.ctx.clock.now_naive(),
        )
        .await?;
        prof_json = proficiency_as_json(&ratings);
    }

    // Resolve outcome_calculation_method
    let mut calc_json = Value::Null;
    if context_type == "Course" {
        if let Some(cm) = db::find_outcome_calculation_method(pool, "Course", context_id).await? {
            calc_json = calc_method_as_json(&cm);
        }
    }
    if calc_json.is_null() {
        for &aid in &chain {
            if let Some(cm) = db::find_outcome_calculation_method(pool, "Account", aid).await? {
                calc_json = calc_method_as_json(&cm);
                break;
            }
        }
    }
    if calc_json.is_null() {
        let root_id = chain.last().copied().unwrap_or(account_id);
        let cm = writes::find_or_create_default_outcome_calculation_method(
            pool,
            "Account",
            root_id,
            root_id,
            req.ctx.clock.now_naive(),
        )
        .await?;
        // A newly created record serializes in assignment order.
        calc_json = json!({
            "id": cm.id,
            "calculation_method": cm.calculation_method,
            "calculation_int": cm.calculation_int,
            "context_type": cm.context_type,
            "context_id": cm.context_id,
        });
    }

    env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(true));
    env.insert(
        "MASTERY_SCALE".into(),
        json!({
            "outcome_proficiency": prof_json,
            "outcome_calculation_method": calc_json,
        }),
    );
    Ok(())
}
