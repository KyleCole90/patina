//! Scalar fields on object roots. Check the entire selection before
//! loading anything, then reuse the same node permissions as projections.

use super::super::{GqlRequest, Outcome, helpers, ops_reads, variable_errors};
use super::*;
use crate::api::{Fallback, raised::db_err};
use serde_json::json;

struct Root<'a> {
    field: &'a Sel,
    kind: &'a str,
    id: String,
}

fn supported(kind: &str, field: &Sel) -> bool {
    if field.sub || !field.args.is_empty() {
        return false;
    }
    match field.name.as_str() {
        "id" | "_id" | "__typename" => true,
        "name" => matches!(kind, "Account" | "User" | "Course"),
        "shortName" | "pronouns" => kind == "User",
        "state" | "courseCode" | "assetString" => kind == "Course",
        "workflowState" => kind == "Account",
        _ => false,
    }
}

fn prepare<'a>(op: &'a Op, vars: &Map<String, Value>, field: &'a Sel) -> Option<Root<'a>> {
    let (kind, arg) = match (field.name.as_str(), field.args.as_slice()) {
        ("user", [(k, v)]) if k == "id" => ("User", v),
        ("course", [(k, v)]) if k == "id" => ("Course", v),
        ("account", [(k, v)]) if k == "id" => ("Account", v),
        ("legacyNode", [(k, v), (t, GValue::Enum(ty))]) if k == "_id" && t == "type" => {
            (ty.as_str(), v)
        }
        ("legacyNode", [(k, v), (t, GValue::Variable(n))]) if k == "_id" && t == "type" => {
            let (decl, default, _) = op.vars.get(n.as_str())?;
            if decl != "NodeType!" {
                return None;
            }
            let name = vars.get(n.as_str()).or(default.as_ref())?.as_str()?;
            (schema().get_key_value(name)?.0.as_str(), v)
        }
        ("node", [(k, v)]) if k == "id" => ("Node", v),
        _ => return None,
    };
    let id = match arg {
        GValue::String(s) => s.clone(),
        GValue::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
        GValue::Variable(n) => {
            let (ty, default, _) = op.vars.get(n.as_str())?;
            if ty != "ID!"
                && !(ty == "ID" && (matches!(kind, "Account" | "Course") || default.is_some()))
            {
                return None;
            }
            let v = vars.get(n.as_str()).or(default.as_ref())?;
            if v.is_i64() || v.is_u64() {
                v.to_string()
            } else {
                v.as_str()?.to_owned()
            }
        }
        _ => return None,
    };
    let (kind, id) = if kind == "Node" {
        let (ty, raw) = helpers::decode_relay_id(&id)?;
        let (name, _) = schema().get_key_value(&ty)?;
        (name.as_str(), raw)
    } else {
        (kind, id)
    };
    if !matches!(
        kind,
        "Account"
            | "User"
            | "Course"
            | "Group"
            | "Section"
            | "Enrollment"
            | "Conversation"
            | "File"
            | "Folder"
            | "Submission"
            | "LearningOutcomeGroup"
            | "Assignment"
            | "Discussion"
            | "Module"
    ) || !field.sub
    {
        return None;
    }
    let mut keys = HashMap::new();
    for f in &field.children {
        if !applies(f, kind) {
            continue;
        }
        if !supported(kind, f) || keys.insert(&f.key, &f.name).is_some_and(|n| n != &f.name) {
            return None;
        }
    }
    Some(Root { field, kind, id })
}

fn applies(field: &Sel, kind: &str) -> bool {
    field
        .conds
        .iter()
        .all(|c| schema()[c].possible.contains(kind))
}

async fn resolve(
    req: &GqlRequest,
    root: Root<'_>,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let Root { field, kind, id } = root;
    let raw = match field.name.as_str() {
        "node" | "legacyNode" => id,
        _ => match helpers::prepare_relay_or_legacy_id(&id, kind) {
            helpers::Prepared::Id(s) => s,
            helpers::Prepared::WrongType => return Ok(Value::Null),
            helpers::Prepared::InvalidInput => {
                errors.push(helpers::invalid_input_error(
                    &req.raw_query,
                    &[&field.key],
                    &id,
                ));
                return Ok(Value::Null);
            }
        },
    };
    let Some(id) = helpers::loader_id(req, &raw, kind).await? else {
        return Ok(Value::Null);
    };
    let pool = req.call.ctx.app.db.default_pool();
    let attrs = match kind {
        "User" => {
            if !ops_reads::legacy_user_visible(req, id).await? {
                return Ok(Value::Null);
            }
            let Some(user) = canvas_db::users::profile(pool, id).await.map_err(db_err)? else {
                return Ok(Value::Null);
            };
            json!({"name":user.name, "shortName":user.short_name(), "pronouns":user.pronouns})
        }
        "Account" => {
            if !helpers::membership_visible(req, kind, id).await? {
                return Ok(Value::Null);
            }
            let Some(row) = canvas_db::accounts_rows::find_account(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            json!({"name":row.name, "workflowState":row.workflow_state})
        }
        "Course" => {
            if !ops_reads::course_rights_pair(req, id, "read", "read_as_admin")
                .await?
                .0
            {
                return Ok(Value::Null);
            }
            let Some(row) = canvas_db::graphql_rows::find_course(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let code = canvas_db::graphql_reads::course_name_code(pool, id)
                .await
                .map_err(db_err)?
                .and_then(|(_, c)| c);
            json!({"name":row.name, "courseCode":code, "state":row.workflow_state, "assetString":format!("course_{id}")})
        }
        _ => {
            let node = helpers::other_node(req, kind, id, false).await?;
            if node.is_null() {
                return Ok(Value::Null);
            }
            node
        }
    };
    let mut result = Map::new();
    for child in field.children.iter().filter(|c| applies(c, kind)) {
        let value = match child.name.as_str() {
            "__typename" => json!(kind),
            "id" => json!(helpers::encode_relay_id(kind, id)),
            "_id" => json!(id.to_string()),
            name => attrs[name].clone(),
        };
        result.insert(child.key.clone(), value);
    }
    Ok(Value::Object(result))
}

pub(in super::super) async fn execute(req: &GqlRequest, limits: Limits) -> Option<Outcome> {
    if token_count(&req.raw_query) > limits.tokens {
        return None;
    }
    let doc = async_graphql_parser::parse_query(&req.raw_query).ok()?;
    let op = flatten_op(
        &doc,
        (!req.op_name.is_empty()).then_some(&req.op_name),
        &req.variables,
    )?;
    if op.mutation
        || op.aliases > limits.aliases
        || op.directives > limits.directives
        || op.root.is_empty()
        || op.vars.values().any(|(ty, _, _)| {
            !matches!(
                ty.as_str(),
                "ID!" | "ID" | "Boolean!" | "Boolean" | "NodeType!"
            )
        })
    {
        return None;
    }
    let mut keys = HashSet::new();
    let mut roots = Vec::new();
    for field in &op.root {
        if !keys.insert(&field.key) {
            return None;
        }
        roots.push(prepare(&op, &req.variables, field)?);
    }
    Some(
        async {
            if let Some(error) = variable_errors(&req.call, &req.raw_query, &req.variables).await? {
                return Ok(error);
            }
            let mut errors = Vec::new();
            let mut data = Map::new();
            for root in roots {
                data.insert(
                    root.field.key.clone(),
                    resolve(req, root, &mut errors).await?,
                );
            }
            let body = if errors.is_empty() {
                json!({"data": data})
            } else {
                json!({"errors": errors, "data": data})
            };
            Ok(req.call.json(body))
        }
        .await,
    )
}
