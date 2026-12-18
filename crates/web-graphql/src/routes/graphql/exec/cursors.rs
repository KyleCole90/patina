//! graphql-ruby's answer to a connection cursor that is not base64.
//!
//! `Base64Encoder.decode` raises `Invalid input: "<cursor>"` from every
//! connection method that reads the cursor: `nodes`, `edges` and the four
//! `pageInfo` fields. Each selected one adds the error in document order
//! and answers null; `hasNextPage`/`hasPreviousPage` are non-null, so the
//! first of them nulls `pageInfo` and with it the connection, and nothing
//! after it in the connection runs. Resolvers page with their own decoders,
//! so this rewrites their answer once, the same way for every document.

use super::*;

/// `Base64Bp.urlsafe_decode64` (padding added when absent) rejects it.
fn invalid(cursor: &str) -> bool {
    use base64::Engine as _;
    if cursor.is_empty() {
        // `after == ""` reads as no cursor
        return false;
    }
    let mut s = cursor.replace('-', "+").replace('_', "/");
    if !s.ends_with('=') && s.len() % 4 != 0 {
        while s.len() % 4 != 0 {
            s.push('=');
        }
    }
    base64::engine::general_purpose::STANDARD.decode(s).is_err()
}

/// Cheap test before parsing: some string variable is not a cursor.
fn any_invalid(vars: &Map<String, Value>) -> bool {
    vars.values().any(|v| v.as_str().is_some_and(invalid))
}

const READS_CURSOR: [&str; 4] = ["endCursor", "hasNextPage", "hasPreviousPage", "startCursor"];

fn nullable(scope: &str, name: &str) -> bool {
    schema().get(scope).and_then(|t| t.nullable.get(name)).and_then(|n| n.first().copied()).unwrap_or(true)
}

struct Rewrite<'a> {
    vars: &'a Map<String, Value>,
    errors: Vec<Value>,
}

impl Rewrite<'_> {
    fn bad_cursor(&self, sel: &Sel) -> Option<String> {
        sel.args.iter().filter(|(n, _)| n == "after" || n == "before").find_map(|(_, v)| {
            let raw = match v {
                GValue::Variable(x) => self.vars.get(x.as_str())?.as_str()?.to_string(),
                GValue::String(s) => s.clone(),
                _ => return None,
            };
            invalid(&raw).then_some(raw)
        })
    }

    fn error(&mut self, sel: &Sel, path: &[Value], raw: &str) {
        let mut e = Map::new();
        e.insert("message".into(), Value::String(format!("Invalid input: {}", crate::api::raised::ruby_inspect_str(raw))));
        e.insert("locations".into(), serde_json::json!([{"line": sel.pos.line, "column": sel.pos.column}]));
        e.insert("path".into(), Value::Array(path.to_vec()));
        self.errors.push(Value::Object(e));
    }

    /// Walks `value` (what `sels` selected); true when it must become null.
    fn walk(&mut self, sels: &[Sel], value: &mut Value, path: &mut Vec<Value>) -> bool {
        match value {
            Value::Array(items) => {
                for (i, item) in items.iter_mut().enumerate() {
                    path.push(Value::from(i));
                    let dead = self.walk(sels, item, path);
                    path.pop();
                    if dead {
                        *item = Value::Null;
                    }
                }
                false
            }
            Value::Object(obj) => {
                for sel in sels {
                    let Some(child) = obj.get_mut(&sel.key) else { continue };
                    if !child.is_object() && !child.is_array() {
                        continue;
                    }
                    path.push(Value::String(sel.key.clone()));
                    let dead = match self.bad_cursor(sel) {
                        Some(raw) if child.is_object() => self.connection(sel, child, path, &raw),
                        _ => self.walk(&sel.children, child, path),
                    };
                    path.pop();
                    if dead {
                        if !nullable(&sel.scope, &sel.name) {
                            return true;
                        }
                        *child = Value::Null;
                    }
                }
                false
            }
            _ => false,
        }
    }

    /// The connection's own answer; true when it is null.
    fn connection(&mut self, sel: &Sel, conn: &mut Value, path: &mut Vec<Value>, raw: &str) -> bool {
        let ty = field_type(&sel.scope, &sel.name).unwrap_or_default();
        if !ty.ends_with("Connection") {
            return self.walk(&sel.children, conn, path);
        }
        for child in &sel.children {
            match child.name.as_str() {
                "nodes" | "edges" => {
                    path.push(Value::String(child.key.clone()));
                    self.error(child, path, raw);
                    path.pop();
                    if !nullable(&child.scope, &child.name) {
                        return true;
                    }
                    conn[child.key.as_str()] = Value::Null;
                }
                "pageInfo" => {
                    path.push(Value::String(child.key.clone()));
                    let mut dead = false;
                    for f in child.children.iter().filter(|f| READS_CURSOR.contains(&f.name.as_str())) {
                        path.push(Value::String(f.key.clone()));
                        self.error(f, path, raw);
                        path.pop();
                        if !nullable(&f.scope, &f.name) {
                            dead = true;
                            break;
                        }
                        if let Some(info) = conn.get_mut(child.key.as_str()).and_then(Value::as_object_mut) {
                            info.insert(f.key.clone(), Value::Null);
                        }
                    }
                    path.pop();
                    if dead {
                        if !nullable(&child.scope, &child.name) {
                            return true;
                        }
                        conn[child.key.as_str()] = Value::Null;
                    }
                }
                _ => {}
            }
        }
        false
    }
}

/// Whether [`rewrite`] can change an answer to `doc` with `vars`.
pub(in super::super) fn may_rewrite(doc: &str, vars: &Map<String, Value>) -> bool {
    any_invalid(vars) || doc.contains("after: \"") || doc.contains("before: \"")
}

/// Rails' answer to `body` when `doc` pages a connection with a cursor
/// that does not decode; `None` when nothing changes.
pub(in super::super) fn rewrite(doc: &str, vars: &Map<String, Value>, body: &Value) -> Option<Value> {
    let parsed = parsed(doc)?;
    let op = flatten_op(&parsed, None, vars)?;
    let mut data = body.get("data")?.clone();
    let mut rw = Rewrite { vars, errors: Vec::new() };
    let dead = rw.walk(&op.root, &mut data, &mut Vec::new());
    if rw.errors.is_empty() {
        return None;
    }
    if dead {
        data = Value::Null;
    }
    let mut out = Map::new();
    let mut errors = body.get("errors").and_then(Value::as_array).cloned().unwrap_or_default();
    errors.extend(rw.errors);
    out.insert("errors".into(), Value::Array(errors));
    out.insert("data".into(), data);
    for (k, v) in body.as_object()? {
        if k != "errors" && k != "data" {
            out.insert(k.clone(), v.clone());
        }
    }
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_base64() {
        for ok in ["MQ", "MA", "OTk", "MQ==", "Mg", "YXJyYXljb25uZWN0aW9uOjE="] {
            assert!(!invalid(ok), "{ok}");
        }
        for bad in ["!!", "zz", "%%", "??", "a"] {
            assert!(invalid(bad), "{bad}");
        }
    }
}
