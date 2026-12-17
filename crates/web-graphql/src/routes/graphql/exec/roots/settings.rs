//! Site administration and jobs UI. Validate every input and output
//! selection before calling Setting.set or Setting.remove.
use super::super::super::{GqlRequest, Outcome, helpers, node_context, variable_errors, variables};
use super::{GValue, HashSet, Map, Op, Sel, Value};
use crate::api::{Fallback, find::find_id, raised::db_err};
use canvas_db::graphql_rows::{self as rows, InternalSetting};
use serde_json::json;

fn attributes(row: InternalSetting) -> Value {
    json!({
        "__typename": "InternalSetting",
        "id": helpers::encode_relay_id("InternalSetting", row.id),
        "_id": row.id.to_string(),
        "name": row.name,
        "secret": row.secret,
        "value": row.value,
        "createdAt": helpers::iso8601(row.created_at),
        "updatedAt": helpers::iso8601(row.updated_at),
    })
}

pub(super) async fn by_id(req: &GqlRequest, id: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    Ok(rows::internal_settings(pool, Some(id))
        .await
        .map_err(db_err)?
        .into_iter()
        .next()
        .map(attributes)
        .unwrap_or(Value::Null))
}

pub(super) fn select(field: &Sel, object: &Value) -> Value {
    if object.is_null() || !field.sub {
        return object.clone();
    }
    if let Some(items) = object.as_array() {
        return Value::Array(items.iter().map(|item| select(field, item)).collect());
    }
    Value::Object(
        field
            .children
            .iter()
            .map(|child| (child.key.clone(), select(child, &object[&child.name])))
            .collect(),
    )
}

pub(super) async fn list(req: &GqlRequest, field: &Sel) -> Result<Value, Fallback> {
    if !node_context::setting_access(req).await? {
        return Ok(json!([]));
    }
    let pool = req.call.ctx.app.db.default_pool();
    let rows = rows::internal_settings(pool, None).await.map_err(db_err)?;
    Ok(Value::Array(
        rows.into_iter()
            .map(|row| select(field, &attributes(row)))
            .collect(),
    ))
}

fn response_valid(field: &Sel) -> bool {
    let mut keys = HashSet::new();
    field.sub
        && field.children.iter().all(|child| {
            child.args.is_empty()
                && keys.insert(&child.key)
                && match child.name.as_str() {
                    "internalSetting" | "errors" => response_valid(child),
                    _ => !child.sub,
                }
        })
}

pub(super) fn input_value(
    op: &Op,
    vars: &Map<String, Value>,
    value: &GValue,
    ty: &str,
) -> Option<Value> {
    match value {
        GValue::Variable(name) => {
            let (decl, default, _) = op.vars.get(name.as_str())?;
            if decl != ty {
                return None;
            }
            Some(
                vars.get(name.as_str())
                    .or(default.as_ref())
                    .cloned()
                    .unwrap_or(Value::Null),
            )
        }
        _ => variables::literal(ty, value),
    }
}

enum Action {
    Create,
    Update,
    Delete,
}

struct Change {
    action: Action,
    input: Value,
    payload: String,
}

fn prepare(op: &Op, field: &Sel, vars: &Map<String, Value>) -> Option<Change> {
    let (action, ty, args): (_, _, &[(&str, &str)]) = match field.name.as_str() {
        "createInternalSetting" => (
            Action::Create,
            "CreateInternalSetting",
            &[("name", "String!"), ("value", "String!")],
        ),
        "updateInternalSetting" => (
            Action::Update,
            "UpdateInternalSetting",
            &[("internalSettingId", "ID!"), ("value", "String!")],
        ),
        "deleteInternalSetting" => (
            Action::Delete,
            "DeleteInternalSetting",
            &[("internalSettingId", "ID!")],
        ),
        _ => return None,
    };
    let [(key, input)] = field.args.as_slice() else {
        return None;
    };
    if key != "input" || !response_valid(field) {
        return None;
    }
    let input = if let GValue::Object(obj) = input {
        if args.len() != obj.len() {
            return None;
        }
        let mut fields = Map::new();
        for &(key, ty) in args {
            fields.insert(key.into(), input_value(op, vars, obj.get(key)?, ty)?);
        }
        Value::Object(fields)
    } else {
        input_value(op, vars, input, &format!("{ty}Input!"))?
    };
    Some(Change {
        action,
        input,
        payload: format!("{ty}Payload"),
    })
}

pub(super) fn failure(req: &GqlRequest, field: &Sel, message: &str) -> Outcome {
    // GraphQL::Language::Lexer#column_at searches for the next newline.
    // If none follows the field, it uses the offset from the start of the query.
    let mut column = field.pos.column;
    let mut lines = req.raw_query.split_inclusive('\n');
    let prior = lines.by_ref().take(field.pos.line.saturating_sub(1)).map(|s| s.chars().count()).sum::<usize>();
    if lines.next().is_some_and(|line| !line.ends_with('\n')) {
        column += prior;
    }
    let error = json!({"message":message, "locations":[{"line":field.pos.line,"column":column}], "path":[field.key]});
    // The failure nulls only this field. Sibling root type selections
    // still resolve, including aliases and expanded fragments.
    let mut data = Map::new();
    if req.raw_query.contains("__typename")
        && let Ok(doc) = async_graphql_parser::parse_query(&req.raw_query)
        && let Some(op) = super::super::flatten_op(&doc, None, &req.variables)
    {
        for root in op.root {
            if root.name == "__typename" {
                data.insert(root.key, json!(root.scope));
            } else if root.key == field.key {
                data.insert(root.key, Value::Null);
            }
        }
    }
    data.insert(field.key.clone(), Value::Null);
    Ok(req.call.json(json!({"errors":[error], "data":data})))
}

pub(super) async fn execute(req: &GqlRequest, op: &Op) -> Option<Outcome> {
    let [field] = op.root.as_slice() else {
        return None;
    };
    let change = prepare(op, field, &req.variables)?;
    Some(apply(req, field, change).await)
}

async fn apply(req: &GqlRequest, field: &Sel, change: Change) -> Outcome {
    if let Some(error) = variable_errors(&req.call, &req.raw_query, &req.variables).await? {
        return Ok(error);
    }
    let Change {
        action,
        input,
        payload,
    } = change;
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let id = if matches!(action, Action::Create) {
        None
    } else {
        let arg = &input["internalSettingId"];
        let raw = arg
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| arg.to_string());
        match helpers::prepare_relay_or_legacy_id(&raw, "InternalSetting") {
            helpers::Prepared::Id(id) => find_id(&id)?,
            helpers::Prepared::WrongType => None,
            helpers::Prepared::InvalidInput => {
                let quoted = crate::api::raised::ruby_inspect_str(&raw);
                return failure(req, field, &format!("Invalid input: {quoted}"));
            }
        }
    };
    if !node_context::setting_access(req).await? {
        return failure(req, field, "insufficient permission");
    }
    let row = match action {
        Action::Create => {
            let (Some(name), Some(value)) = (input["name"].as_str(), input["value"].as_str())
            else {
                return failure(req, field, "Invalid input");
            };
            rows::set_internal_setting(pool, name, value, now)
                .await
                .map_err(db_err)?
        }
        Action::Update | Action::Delete => {
            let Some(id) = id else {
                return failure(req, field, "not found");
            };
            let Some(row) = rows::internal_settings(pool, Some(id))
                .await
                .map_err(db_err)?
                .pop()
            else {
                return failure(req, field, "not found");
            };
            if row.secret {
                return failure(req, field, "insufficient permission");
            }
            let value = if matches!(action, Action::Delete) {
                None
            } else {
                let Some(value) = input["value"].as_str() else {
                    return failure(req, field, "Invalid input");
                };
                Some(value)
            };
            let Some(row) = rows::change_public_setting(pool, id, value, now)
                .await
                .map_err(db_err)?
            else {
                return failure(req, field, "not found");
            };
            row
        }
    };
    let data = json!({"__typename":payload, "internalSettingId":helpers::encode_relay_id("InternalSetting", row.id),
                      "internalSetting":attributes(row), "errors":null});
    Ok(req
        .call
        .json(json!({"data":{(field.key.clone()):select(field,&data)}})))
}

#[cfg(test)]
mod tests {
    use super::super::super::flatten_op;
    use super::*;

    #[test]
    fn check_the_whole_change_before_any_writes() {
        for (input, selections, valid) in [
            (
                r#"{name: "test", value: "new"}"#,
                "internalSetting { id }",
                true,
            ),
            (r#"{name: "test", value: "new"}"#, "internalSetting", false),
            (
                r#"{name: "test", value: "new"}"#,
                "errors { message(bad: 1) }",
                false,
            ),
            (
                r#"{name: "test", value: 23}"#,
                "internalSetting { id }",
                false,
            ),
            (r#"{name: "test"}"#, "internalSetting { id }", false),
        ] {
            let query =
                format!("mutation {{ createInternalSetting(input: {input}) {{ {selections} }} }}");
            let doc = async_graphql_parser::parse_query(&query).unwrap();
            let op = flatten_op(&doc, None, &Map::new()).unwrap();
            assert_eq!(
                prepare(&op, &op.root[0], &Map::new()).is_some(),
                valid,
                "{query}"
            );
        }
    }
}

#[cfg(test)]
pub(super) fn plannable(op: &Op, field: &Sel, vars: &Map<String, Value>) -> bool {
    prepare(op, field, vars).is_some()
}
