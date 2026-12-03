//! graphql-ruby's answer when a required variable is absent or null.
//!
//! Variables are coerced before anything runs, so for a document the port
//! recognizes Rails answers 200 with one error per invalid variable, in the
//! order they are declared:
//!
//! ```json
//! {"errors":[{"message":"Variable $courseId of type ID! was provided invalid value",
//!   "locations":[{"line":2,"column":23}],
//!   "extensions":{"value":null,"problems":[{"path":[],"explanation":"Expected value to not be null"}]}}]}
//! ```

use serde_json::{Map, Value, json};

use super::{GqlRequest, Outcome};
use crate::api::Fallback;

/// For a handler that found `name` absent or unusable: Rails' variable errors
/// when every declared variable is either fine or a required one left out.
/// A present value of the wrong type gets a coercion message the port
/// doesn't write, so that request still goes to Rails.
pub fn required_variable(req: &GqlRequest, name: &str) -> Outcome {
    match variable_errors(&req.raw_query, &req.variables) {
        Some(errors) if errors.iter().any(|e| e["message"].as_str().is_some_and(|m| m.starts_with(&format!("Variable ${name} ")))) => {
            Ok(req.call.json(json!({ "errors": errors })))
        }
        _ => Err(Fallback("graphql: variable of the wrong type")),
    }
}

struct Declared {
    name: String,
    ty: String,
    has_default: bool,
    line: usize,
    column: usize,
}

/// `None` when some present value isn't a plain value of its scalar type.
fn variable_errors(doc: &str, vars: &Map<String, Value>) -> Option<Vec<Value>> {
    let mut errors = Vec::new();
    for d in declared(doc)? {
        let value = vars.get(&d.name).unwrap_or(&Value::Null);
        let required = d.ty.ends_with('!') && !d.has_default;
        if value.is_null() {
            if required {
                errors.push(json!({
                    "message": format!("Variable ${} of type {} was provided invalid value", d.name, d.ty),
                    "locations": [{ "line": d.line, "column": d.column }],
                    "extensions": {
                        "value": null,
                        "problems": [{ "path": [], "explanation": "Expected value to not be null" }],
                    },
                }));
            }
            continue;
        }
        let fits = match d.ty.trim_end_matches('!') {
            "ID" => value.is_string() || value.is_i64() || value.is_u64(),
            "String" => value.is_string(),
            "Int" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
            "Float" => value.is_number(),
            "Boolean" => value.is_boolean(),
            _ => false,
        };
        if !fits {
            return None;
        }
    }
    Some(errors)
}

/// The operation's variable definitions, with the 1-based position of each `$`.
fn declared(doc: &str) -> Option<Vec<Declared>> {
    let chars: Vec<char> = doc.chars().collect();
    let (mut i, mut line, mut col) = (0, 1, 1);
    let advance = |i: &mut usize, line: &mut usize, col: &mut usize| {
        if chars[*i] == '\n' {
            *line += 1;
            *col = 1;
        } else {
            *col += 1;
        }
        *i += 1;
    };
    // the first `(` before the operation's selection set opens its definitions
    while i < chars.len() && chars[i] != '(' {
        if chars[i] == '{' || chars[i] == '#' {
            return Some(Vec::new());
        }
        advance(&mut i, &mut line, &mut col);
    }
    let mut out = Vec::new();
    while i < chars.len() && chars[i] != ')' {
        if chars[i] == '#' {
            return None;
        }
        if chars[i] != '$' {
            advance(&mut i, &mut line, &mut col);
            continue;
        }
        let (l, c) = (line, col);
        advance(&mut i, &mut line, &mut col);
        let mut name = String::new();
        while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
            name.push(chars[i]);
            advance(&mut i, &mut line, &mut col);
        }
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == ':') {
            advance(&mut i, &mut line, &mut col);
        }
        let mut ty = String::new();
        while i < chars.len() && !matches!(chars[i], '$' | ')' | '=' | ',' | '@') && !chars[i].is_whitespace() {
            ty.push(chars[i]);
            advance(&mut i, &mut line, &mut col);
        }
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == ',') {
            advance(&mut i, &mut line, &mut col);
        }
        let has_default = i < chars.len() && chars[i] == '=';
        if i < chars.len() && chars[i] == '@' {
            return None;
        }
        if has_default {
            // skip the default literal up to the next definition
            while i < chars.len() && !matches!(chars[i], '$' | ')') {
                if chars[i] == '"' || chars[i] == '{' || chars[i] == '[' {
                    return None;
                }
                advance(&mut i, &mut line, &mut col);
            }
        }
        if name.is_empty() || ty.is_empty() {
            return None;
        }
        out.push(Declared { name, ty, has_default, line: l, column: c });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\n  query GetCourseName($courseId: ID!) {\n    legacyNode(_id: $courseId, type: Course) {\n      ... on Course {\n        _id\n        name\n      }\n    }\n  }\n";

    /// Captured from `CanvasSchema.execute(DOC, variables: {})` (graphql-ruby 2.5).
    #[test]
    fn absent_and_null_match_rails() {
        let rails = r#"[{"message":"Variable $courseId of type ID! was provided invalid value","locations":[{"line":2,"column":23}],"extensions":{"value":null,"problems":[{"path":[],"explanation":"Expected value to not be null"}]}}]"#;
        let want: Value = serde_json::from_str(rails).unwrap();
        assert_eq!(Value::Array(variable_errors(DOC, &Map::new()).unwrap()), want);
        let mut null = Map::new();
        null.insert("courseId".into(), Value::Null);
        assert_eq!(Value::Array(variable_errors(DOC, &null).unwrap()), want);
    }

    #[test]
    fn wrong_type_is_not_answered() {
        let mut v = Map::new();
        v.insert("courseId".into(), json!({"a": 1}));
        assert!(variable_errors(DOC, &v).is_none());
    }

    #[test]
    fn defaults_and_nullable_are_fine() {
        let doc = "query X($a: ID, $b: Int = 3, $c: String!) { x }";
        let errs = variable_errors(doc, &Map::new()).unwrap();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0]["locations"], json!([{ "line": 1, "column": 30 }]));
    }
}
