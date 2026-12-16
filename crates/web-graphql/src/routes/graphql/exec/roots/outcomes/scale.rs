//! OutcomeProficiencyBase creates a local scale even when a course
//! currently inherits an account scale. Updates may revive a deleted row.
use super::super::super::super::ops_w12_outcomes::val_errors_json;
use super::super::Outcome;
use super::*;
use crate::routes::outcomes_rubrics::callbacks;
use canvas_db::outcomes_rubrics_writes::RatingInput;

pub(in super::super) fn selected(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    scale: &ResolvedProficiency,
) -> Value {
    let row = &scale.row;
    let attrs = json!({
        "id":helpers::encode_relay_id(SCALE,row.id),"_id":row.id.to_string(),"__typename":SCALE,
        "contextType":row.context_type,"contextId":row.context_id.to_string(),
        "masteryPoints":scale.mastery_points(),"locked":false,
    });
    project(req, op, field, SCALE, &attrs, Some(scale))
}

fn validate(values: &[Value]) -> Result<Vec<RatingInput>, Value> {
    let mut errors = Vec::new();
    let mut inputs = Vec::new();
    for value in values {
        let description = value["description"].as_str().unwrap_or_default();
        let points = value["points"].as_f64().unwrap_or_default();
        let color = value["color"].as_str().unwrap_or_default();
        if description.trim().is_empty() {
            errors.push((None, "can't be blank".to_owned()));
        }
        if points < 0.0 {
            errors.push((None, "must be greater than or equal to 0".to_owned()));
        }
        if color.trim().is_empty() {
            errors.push((None, "can't be blank".to_owned()));
        }
        if color.len() != 6 || !color.bytes().all(|b| b.is_ascii_hexdigit()) {
            errors.push((None, "is invalid".to_owned()));
        }
        inputs.push(RatingInput {
            description: description.into(),
            points,
            color: color.into(),
            mastery: value["mastery"] == true,
        });
    }
    if inputs.is_empty() {
        errors.push((None, "Missing required ratings".to_owned()));
    }
    if inputs.iter().filter(|r| r.mastery).count() != 1 {
        errors.push((None, "Exactly one rating can have mastery".to_owned()));
    }
    for pair in inputs.windows(2) {
        if pair[0].points <= pair[1].points {
            errors.push((
                None,
                format!(
                    "Points should be strictly decreasing: {:?} <= {:?}",
                    pair[0].points, pair[1].points
                ),
            ));
        }
    }
    if errors.is_empty() {
        Ok(inputs)
    } else {
        Err(val_errors_json(&errors))
    }
}

pub(in super::super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<Option<ResolvedProficiency>, Outcome> {
    let pool = req.call.ctx.app.db.default_pool();
    let delete = field.name == "deleteOutcomeProficiency";
    let missing = || settings::failure(req, field, "Unable to find OutcomeProficiency");
    let (ty, key, record) = if field.name == "createOutcomeProficiency" {
        let (name, key) = context_input(req, field, input).await?;
        (name.to_owned(), key, None)
    } else {
        let Some(id) = record_input(req, field, input, SCALE)? else {
            return Err(missing());
        };
        let Some(row) = graphql_rows::scale_record(pool, id)
            .await
            .map_err(|e| Err(db_err(e)))?
            .filter(|row| !delete || row.workflow_state == "active")
        else {
            return Err(missing());
        };
        (row.context_type, row.context_id, Some(id))
    };
    let Some(ctx) = find_ctx(req, &ty, key).await.map_err(Err)? else {
        return Err(super::super::preferences::localized(req, field, "context not found").await);
    };
    let me = Some(UserId(req.user_id));
    let mut perm = Perm::load(&req.call, scope_for_context(&ctx, me), &Default::default())
        .await
        .map_err(Err)?;
    if !perm
        .context_grants(&ctx, me, "manage_proficiency_scales")
        .await
        .map_err(Err)?
    {
        return Err(settings::failure(req, field, "insufficient permission"));
    }
    if delete {
        let Some(id) = record else {
            return Err(missing());
        };
        graphql_rows::delete_scale(pool, id, req.call.ctx.clock.now_naive())
            .await
            .map_err(|e| Err(db_err(e)))?;
        payload["outcomeProficiencyId"] = json!(id.to_string());
        return Ok(None);
    }
    let Some(items) = input.get("proficiencyRatings").filter(|v| !v.is_null()) else {
        return Err(Err(Fallback::nil_method("each_with_index")));
    };
    let inputs = match validate(helpers::list_items(Some(items))) {
        Ok(inputs) => inputs,
        Err(errors) => {
            payload["errors"] = errors;
            return Ok(None);
        }
    };
    callbacks::save_proficiency(&req.call, &perm, &ctx, &inputs)
        .await
        .map(Some)
        .map_err(Err)
}
