//! GraphQL meta-fields read the same schema as variable coercion. Follow
//! named references lazily: materializing nested type definitions eagerly
//! would cycle through e.g. Course -> Assignment -> Course.

use super::*;
use serde_json::json;

fn types() -> &'static HashMap<&'static str, &'static Value> {
    static TYPES: OnceLock<HashMap<&str, &Value>> = OnceLock::new();
    TYPES.get_or_init(|| {
        super::super::introspection::schema()["data"]["__schema"]["types"]
            .as_array()
            .expect("introspection types")
            .iter()
            .map(|ty| (ty["name"].as_str().expect("type name"), ty))
            .collect()
    })
}

struct Meta<'a> {
    op: &'a Op,
    vars: &'a Map<String, Value>,
    remaining: usize,
}

impl Meta<'_> {
    fn argument(&self, field: &Sel, key: &str) -> Option<Value> {
        let [(name, value)] = field.args.as_slice() else {
            return None;
        };
        if name != key {
            return None;
        }
        match value {
            GValue::Variable(n) => {
                let (ty, default, _) = self.op.vars.get(n.as_str())?;
                let expected = if key == "name" { "String" } else { "Boolean" };
                if ty.trim_end_matches('!') != expected
                    || (key == "name" && ty == "String" && default.is_none())
                {
                    return None;
                }
                self.vars.get(n.as_str()).or(default.as_ref()).cloned()
            }
            GValue::String(s) => Some(json!(s)),
            GValue::Boolean(b) => Some(json!(b)),
            _ => None,
        }
    }

    fn object(
        &mut self,
        scope: &str,
        value: &Value,
        fields: &[Sel],
        depth: usize,
    ) -> Option<Value> {
        if depth > 15 {
            return None;
        }
        let mut result = Map::new();
        for field in fields {
            self.remaining = self.remaining.checked_sub(1)?;
            let name = field.name.as_str();
            let ty = field_type(scope, name)?;
            if field.sub != schema().get(&ty)?.object {
                return None;
            }
            let include_deprecated = match (scope, name) {
                ("__Type", "fields" | "enumValues" | "inputFields")
                | ("__Field" | "__Directive", "args")
                    if !field.args.is_empty() =>
                {
                    self.argument(field, "includeDeprecated")?.as_bool()?
                }
                ("Query", "__type") => false,
                _ if !field.args.is_empty() => return None,
                _ => false,
            };
            let source = match (scope, name) {
                (_, "__typename") => {
                    result.insert(field.key.clone(), json!(scope));
                    continue;
                }
                ("Query", "__type") => {
                    let arg = self.argument(field, "name")?;
                    types().get(arg.as_str()?).copied().unwrap_or(&Value::Null)
                }
                ("__Type", "ofType") => &value["ofType"],
                (
                    "__Type",
                    "fields" | "enumValues" | "inputFields" | "interfaces" | "possibleTypes"
                    | "description",
                ) if value["name"].is_null() => &Value::Null,
                ("__Directive", "onOperation" | "onField" | "onFragment") => {
                    let required: &[&str] = match name {
                        "onOperation" => &["QUERY", "MUTATION", "SUBSCRIPTION"],
                        "onField" => &["FIELD"],
                        _ => &["FRAGMENT_SPREAD", "INLINE_FRAGMENT"],
                    };
                    let locations = value["locations"].as_array()?;
                    result.insert(
                        field.key.clone(),
                        json!(required.iter().all(|k| locations.iter().any(|v| v == *k))),
                    );
                    continue;
                }
                ("__Type", "isOneOf")
                | ("__InputValue", "isDeprecated")
                | ("__Directive", "isRepeatable") => &Value::Bool(false),
                ("__Type", "specifiedByURL")
                | ("__InputValue", "deprecationReason")
                | ("__Schema", "description") => &Value::Null,
                _ => value.get(name)?,
            };
            let mut project = |v: &Value| {
                if v.is_null() || !field.sub {
                    return Some(v.clone());
                }
                let target = if ty == "__Type"
                    && let Some(n) = v["name"].as_str()
                {
                    *types().get(n)?
                } else {
                    v
                };
                self.object(&ty, target, &field.children, depth + 1)
            };
            let child = if let Some(values) = source.as_array() {
                Value::Array(
                    values
                        .iter()
                        .filter(|v| include_deprecated || v["isDeprecated"] != true)
                        .map(project)
                        .collect::<Option<_>>()?,
                )
            } else {
                project(source)?
            };
            if result.insert(field.key.clone(), child).is_some() {
                return None;
            }
        }
        Some(Value::Object(result))
    }
}

/// Root-only introspection and __typename never invoke an application
/// resolver, even if the only selected field is on the mutation root.
pub(in super::super) fn execute(
    text: &str,
    operation: &str,
    vars: &Map<String, Value>,
    limits: Limits,
) -> Option<Value> {
    if !text.contains("__") || token_count(text) > limits.tokens {
        return None;
    }
    let doc = async_graphql_parser::parse_query(text).ok()?;
    let op = flatten_op(&doc, (!operation.is_empty()).then_some(operation), vars)?;
    if op
        .vars
        .values()
        .any(|(ty, _, _)| !matches!(ty.as_str(), "Boolean" | "Boolean!" | "String" | "String!"))
        || op.aliases > limits.aliases
        || op.directives > limits.directives
        || op.root.iter().any(|s| !s.name.starts_with("__"))
    {
        return None;
    }
    let result = fields(&op, vars, &op.root)?;
    Some(json!({"data": result}))
}

pub(super) fn fields(op: &Op, vars: &Map<String, Value>, selections: &[Sel]) -> Option<Value> {
    let mut meta = Meta {
        op,
        vars,
        remaining: 375_000,
    };
    let root = if op.mutation { "Mutation" } else { "Query" };
    let result = meta.object(
        root,
        &super::super::introspection::schema()["data"],
        selections,
        1,
    )?;
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_named_types_and_filters_deprecated_fields() {
        let text = r#"query Schema($name: String!) {
          t: __type(name: $name) {
            active: fields { name }
            all: fields(includeDeprecated: true) { name type { name ofType { name } } }
          }
          absent: __type(name: "Nonexistent") { name }
          __schema { queryType { fields { name } } }
        }"#;
        let vars = json!({"name":"Assignment"});
        let v = execute(text, "Schema", vars.as_object().unwrap(), Limits::DEFAULT).unwrap();
        let fields = |k: &str| v["data"]["t"][k].as_array().unwrap();
        assert!(fields("active").len() < fields("all").len());
        assert!(v["data"]["absent"].is_null());
        assert!(
            v["data"]["__schema"]["queryType"]["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == "course")
        );
    }

    #[test]
    fn mutation_typename_needs_no_mutation_resolver() {
        let v = execute("mutation { __typename }", "", &Map::new(), Limits::DEFAULT);
        assert_eq!(v, Some(json!({"data":{"__typename":"Mutation"}})));
    }
}
