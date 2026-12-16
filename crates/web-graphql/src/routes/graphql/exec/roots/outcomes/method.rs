//! Context-specific calculation method changes. Unlike a resolved setting,
//! a mutation targets the selected context even when it inherits a default.
use super::super::super::super::ops_w12_outcomes::{
    CALCULATION_METHODS, adjust_method, val_errors_json, valid_int,
};
use super::super::Outcome;
use super::*;
use crate::routes::outcomes_rubrics::callbacks;

pub(in super::super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let create = field.name == "createOutcomeCalculationMethod";
    let delete = field.name == "deleteOutcomeCalculationMethod";
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let fail = |msg: &str| Err(settings::failure(req, field, msg));
    let missing = "Unable to find OutcomeCalculationMethod";
    let (name, key, old) = if create {
        let name = input["contextType"].as_str().unwrap_or_default();
        if !matches!(name, "Account" | "Course") {
            return Err(
                super::super::preferences::localized(req, field, "invalid context type").await,
            );
        }
        let Some(key) = crate::api::find::where_id(&helpers::id_text(&input["contextId"])) else {
            return Err(
                super::super::preferences::localized(req, field, "context not found").await,
            );
        };
        let old = graphql_rows::calculation_method_record(pool, None, Some((name, key)))
            .await
            .map_err(|e| Err(db_err(e)))?;
        (name.to_owned(), key, old)
    } else {
        let raw = helpers::id_text(&input["id"]);
        let id = match helpers::prepare_relay_or_legacy_id(&raw, METHOD) {
            helpers::Prepared::Id(value) => crate::api::find::where_id(&value),
            helpers::Prepared::WrongType => {
                return Err(Err(Fallback::raised(
                    "GraphQLHelpers::InvalidIDError",
                    format!("expected an id for {METHOD}"),
                )));
            }
            helpers::Prepared::InvalidInput => {
                return Err(helpers::path_invalid_input(req, &[&field.key], &raw));
            }
        };
        let Some(row) = graphql_rows::calculation_method_record(pool, id, None)
            .await
            .map_err(|e| Err(db_err(e)))?
            .filter(|row| !delete || row.workflow_state == "active")
        else {
            return fail(missing);
        };
        (row.context_type.clone(), row.context_id, Some(row))
    };
    let Some(ctx) = find_ctx(req, &name, key).await.map_err(Err)? else {
        return Err(super::super::preferences::localized(req, field, "context not found").await);
    };
    let me = Some(UserId(req.user_id));
    let mut perm = Perm::load(&req.call, scope_for_context(&ctx, me), &Default::default())
        .await
        .map_err(Err)?;
    if !perm
        .context_grants(&ctx, me, "manage_proficiency_calculations")
        .await
        .map_err(Err)?
    {
        return fail("insufficient permission");
    }
    if delete {
        let Some(row) = old else { return fail(missing) };
        graphql_rows::delete_calculation_method(pool, row.id, now)
            .await
            .map_err(|e| Err(db_err(e)))?;
        payload["outcomeCalculationMethodId"] = json!(row.id.to_string());
        return Ok(());
    }
    let root = ctx.root_account_id(req.call.ctx.domain_root_account.id);
    let new_average = perm
        .account_feature_enabled(root, "outcomes_new_decaying_average_calculation")
        .await
        .map_err(Err)?;
    let method = match input.get("calculationMethod") {
        None => old.as_ref().map(|row| row.calculation_method.clone()),
        Some(v) => v.as_str().map(str::to_owned),
    };
    let method = adjust_method(method, new_average).unwrap_or_default();
    let number = match input.get("calculationInt") {
        Some(v) => v.as_i64(),
        None => old
            .as_ref()
            .and_then(|row| row.calculation_int.map(i64::from)),
    };
    if !CALCULATION_METHODS.contains(&method.as_str()) {
        payload["errors"] = val_errors_json(&[(
            Some("calculationMethod"),
            format!("calculation_method must be one of {CALCULATION_METHODS:?}"),
        )]);
        return Ok(());
    }
    if !valid_int(&method, number) {
        let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None)
            .await
            .map_err(Err)?;
        let msg = crate::i18n::t_inferred(
            &locale,
            "invalid calculation_int for this calculation_method",
            &[],
        );
        payload["errors"] = val_errors_json(&[(Some("calculationInt"), msg)]);
        return Ok(());
    }
    let number = number.map(|n| n as i16);
    let rollup = name == "Course"
        && old
            .as_ref()
            .is_some_and(|r| r.calculation_method != method || r.calculation_int != number)
        && perm
            .site_admin_feature_enabled("outcomes_rollup_propagation")
            .await
            .map_err(Err)?;
    let id = graphql_rows::save_calculation_method(pool, (&name, key), root, &method, number, now)
        .await
        .map_err(|e| Err(db_err(e)))?;
    if rollup {
        // OutcomeCalculationMethod#rollup_calculation rescues failures
        // after commit, keeping the saved method.
        if let Err(error) = callbacks::enqueue_course_rollups(pool, key, now).await {
            tracing::warn!(?error, course_id = key, "outcome_rollup_callback");
        }
    }
    payload["outcomeCalculationMethod"] = json!({
        "__typename":METHOD, "id":helpers::encode_relay_id(METHOD,id), "_id":id.to_string(),
        "contextId":key.to_string(), "contextType":name, "calculationMethod":method,
        "calculationInt":number, "locked":false,
    });
    Ok(())
}
