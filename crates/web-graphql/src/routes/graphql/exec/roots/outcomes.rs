//! Outcome settings can be selected by ID or inherited from a context.
//! Use the same account hierarchy and default creation as the REST API.
pub(super) mod method;
pub(super) mod scale;

use super::super::super::ops_w12_outcomes::find_ctx;
use super::{GValue, GqlRequest, Op, Sel, Value, helpers, settings};
use crate::api::{Fallback, raised::db_err};
use crate::routes::outcomes_rubrics::common::{
    Perm, ResolvedProficiency, resolved_outcome_calculation_method, resolved_outcome_proficiency,
    scope_for_context,
};
use canvas_db::graphql_rows;
use canvas_policy::ids::UserId;
use serde_json::{Map, json};

const METHOD: &str = "OutcomeCalculationMethod";
const SCALE: &str = "OutcomeProficiency";
const RATINGS: &str = "proficiencyRatingsConnection";

pub(super) fn kind(parent: &str, name: &str) -> Option<&'static str> {
    match (parent, name) {
        ("Account", RATINGS) | ("Account" | "Course", "outcomeProficiency") => Some(SCALE),
        ("Account" | "Course", "outcomeCalculationMethod") => Some(METHOD),
        _ => None,
    }
}

pub(super) fn supported(parent: &str, field: &Sel) -> bool {
    let name = field.name.as_str();
    if let Some(child_type) = kind(parent, name).filter(|_| name != RATINGS) {
        return field.args.is_empty()
            && field.sub
            && field.children.iter().all(|c| supported(child_type, c));
    }
    if matches!(parent, SCALE | "Account") && name == RATINGS {
        return field.sub
            && field
                .args
                .iter()
                .all(|(key, _)| matches!(key.as_str(), "first" | "after" | "last" | "before"))
            && field
                .children
                .iter()
                .all(|c| supported("ProficiencyRatingConnection", c));
    }
    if !field.args.is_empty() {
        return false;
    }
    if field.sub {
        let child_type = match (parent, name) {
            ("ProficiencyRatingConnection", "nodes") | ("ProficiencyRatingEdge", "node") => {
                "ProficiencyRating"
            }
            ("ProficiencyRatingConnection", "edges") => "ProficiencyRatingEdge",
            ("ProficiencyRatingConnection", "pageInfo") => "PageInfo",
            _ => return false,
        };
        return field.children.iter().all(|c| supported(child_type, c));
    }
    match parent {
        METHOD | SCALE
            if matches!(
                name,
                "id" | "_id" | "contextType" | "contextId" | "locked" | "__typename"
            ) =>
        {
            true
        }
        METHOD => matches!(name, "calculationMethod" | "calculationInt"),
        SCALE => name == "masteryPoints",
        "ProficiencyRatingConnection" => name == "__typename",
        "ProficiencyRatingEdge" => matches!(name, "cursor" | "__typename"),
        "ProficiencyRating" => matches!(
            name,
            "_id" | "mastery" | "color" | "description" | "points" | "__typename"
        ),
        "PageInfo" => matches!(
            name,
            "startCursor" | "endCursor" | "hasNextPage" | "hasPreviousPage" | "__typename"
        ),
        _ => false,
    }
}

fn connection(req: &GqlRequest, op: &Op, field: &Sel, scale: &ResolvedProficiency) -> Value {
    let arg = |name: &str| {
        let (_, v) = field.args.iter().find(|(k, _)| k == name)?;
        match v {
            GValue::Variable(n) => req
                .variables
                .get(n.as_str())
                .or(op.vars.get(n.as_str())?.1.as_ref())
                .cloned(),
            _ => v.clone().into_json().ok(),
        }
    };
    let page = helpers::paginate_connection(
        &scale.ratings,
        arg("first").as_ref().and_then(Value::as_i64),
        arg("after").as_ref().and_then(Value::as_str),
        arg("last").as_ref().and_then(Value::as_i64),
        arg("before").as_ref().and_then(Value::as_str),
        helpers::DEFAULT_MAX_PAGE_SIZE,
    );
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for (index, row) in page.edges {
        let node = json!({"__typename":"ProficiencyRating", "_id":row.id.to_string(),
            "mastery":row.mastery, "points":row.points, "color":row.color, "description":row.description});
        edges.push(json!({"__typename":"ProficiencyRatingEdge","node":node,"cursor":helpers::encode_cursor(index)}));
        nodes.push(node);
    }
    json!({"__typename":"ProficiencyRatingConnection","nodes":nodes,"edges":edges,
        "pageInfo":{"__typename":"PageInfo","startCursor":page.start_cursor,"endCursor":page.end_cursor,
            "hasNextPage":page.has_next_page,"hasPreviousPage":page.has_previous_page}})
}

pub(super) async fn resolve(
    req: &GqlRequest,
    op: &Op,
    parent: &str,
    id: i64,
    field: &Sel,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let nested = kind(parent, &field.name);
    let ty = match nested {
        Some(kind) => kind,
        None => parent,
    };
    let (name, key) = if nested.is_some() {
        (parent.to_owned(), id)
    } else {
        let Some((name, key)) = graphql_rows::node_context(pool, ty, id)
            .await
            .map_err(db_err)?
            .and_then(|r| r.kind.zip(r.id))
        else {
            return Ok(Value::Null);
        };
        (name, key)
    };
    let Some(ctx) = find_ctx(req, &name, key).await? else {
        return Ok(Value::Null);
    };
    let me = req.viewer_id().map(UserId);
    let perm = Perm::load(&req.call, scope_for_context(&ctx, me), &Default::default()).await?;
    let mut scale = None;
    let (key, context_type, context_id, mut item, right) = if ty == METHOD {
        let Some(method) = resolved_outcome_calculation_method(&req.call, &perm, &ctx).await?
        else {
            return Ok(Value::Null);
        };
        let attrs = json!({"calculationInt":method.calculation_int,"calculationMethod":method.calculation_method});
        (
            method.id,
            method.context_type,
            method.context_id,
            attrs,
            "manage_proficiency_calculations",
        )
    } else {
        let Some(value) = resolved_outcome_proficiency(&req.call, &perm, &ctx).await? else {
            return Ok(Value::Null);
        };
        if parent == "Account" && field.name == RATINGS {
            return Ok(settings::select(field, &connection(req, op, field, &value)));
        }
        if value.mastery_points().is_none()
            && field.children.iter().any(|x| x.name == "masteryPoints")
        {
            return Err(Fallback::nil_method("points"));
        }
        let row = &value.row;
        let attrs = json!({"masteryPoints":value.mastery_points()});
        let data = (
            row.id,
            row.context_type.clone(),
            row.context_id,
            attrs,
            "manage_proficiency_scales",
        );
        scale = Some(value);
        data
    };
    if nested.is_none() && key != id {
        return Ok(Value::Null);
    }
    item["__typename"] = json!(ty);
    item["_id"] = json!(key.to_string());
    item["id"] = json!(helpers::encode_relay_id(ty, key));
    item["contextType"] = json!(context_type);
    item["contextId"] = json!(context_id.to_string());
    if field.children.iter().any(|f| f.name == "locked") {
        let Some(owner) = find_ctx(req, &context_type, context_id).await? else {
            return Err(Fallback::nil_method("grants_right?"));
        };
        let mut owner_perm = Perm::load(
            &req.call,
            scope_for_context(&owner, me),
            &Default::default(),
        )
        .await?;
        item["locked"] = json!(!owner_perm.context_grants(&owner, me, right).await?);
    }
    Ok(project(req, op, field, ty, &item, scale.as_ref()))
}

fn project(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    ty: &str,
    item: &Value,
    scale: Option<&ResolvedProficiency>,
) -> Value {
    let mut result = Map::new();
    for f in field.children.iter().filter(|f| super::applies(f, ty)) {
        let v = if let Some(scale) = scale.filter(|_| f.name == RATINGS) {
            settings::select(f, &connection(req, op, f, scale))
        } else {
            item[&f.name].clone()
        };
        result.insert(f.key.clone(), v);
    }
    Value::Object(result)
}

async fn context_input<'a>(
    req: &GqlRequest,
    field: &Sel,
    input: &'a Value,
) -> Result<(&'a str, i64), super::Outcome> {
    let name = input["contextType"].as_str().unwrap_or_default();
    if !matches!(name, "Account" | "Course") {
        return Err(super::preferences::localized(req, field, "invalid context type").await);
    }
    let Some(key) = crate::api::find::where_id(&helpers::id_text(&input["contextId"])) else {
        return Err(super::preferences::localized(req, field, "context not found").await);
    };
    Ok((name, key))
}

pub(super) fn record_input(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    ty: &str,
) -> Result<Option<i64>, super::Outcome> {
    let raw = helpers::id_text(&input["id"]);
    let id = match helpers::prepare_relay_or_legacy_id(&raw, ty) {
        helpers::Prepared::Id(value) => crate::api::find::where_id(&value),
        helpers::Prepared::WrongType => {
            return Err(Err(Fallback::raised(
                "GraphQLHelpers::InvalidIDError",
                format!("expected an id for {ty}"),
            )));
        }
        helpers::Prepared::InvalidInput => {
            return Err(helpers::path_invalid_input(req, &[&field.key], &raw));
        }
    };
    Ok(id)
}
