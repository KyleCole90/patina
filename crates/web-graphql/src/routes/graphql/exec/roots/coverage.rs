//! Offline coverage check: which documents would the dispatcher answer?
//! `GQL_COVERAGE_IN` names a JSON list of `{name, doc}` (from
//! `rust/scripts/graphql/coverage/extract.py`); the verdicts go to
//! `GQL_COVERAGE_OUT`. Runs only when both are set.

use super::*;

/// The resolver the dispatcher would pick, without running it.
fn route(raw: &str, op_name: &str, vars: &Map<String, Value>) -> Result<&'static str, String> {
    let candidates = crate::routes::graphql::doc::known_docs();
    let hash = crate::routes::graphql::doc::request_hash(raw);
    if crate::routes::graphql::lookup(op_name, &hash, true).is_some() {
        return Ok("registered");
    }
    let limits = Limits::DEFAULT;
    if meta::execute(raw, op_name, vars, limits).is_some() {
        return Ok("meta");
    }
    if plan(raw, op_name, vars, &candidates, Some(limits)).is_some() {
        return Ok("projection");
    }
    let projection_why = why();
    let doc = async_graphql_parser::parse_query(raw).map_err(|e| format!("parse: {e}"))?;
    let op = flatten_op(&doc, (!op_name.is_empty()).then_some(op_name), vars)
        .ok_or_else(|| format!("flatten; projection: {projection_why}"))?;
    if op.mutation {
        let single = op.root.iter().filter(|r| r.name != "__typename").count() == 1;
        let field = op.root.iter().find(|r| r.name != "__typename");
        if let Some(field) = field && single
            && (settings::plannable(&op, field, vars)
                || preferences::prepare(&op, vars, field).is_some())
        {
            return Ok("direct-mutation");
        }
        return Err(format!("mutation {}; projection: {projection_why}",
            op.root.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(",")));
    }
    // The inventory has no runtime values. A required ID on a typed
    // root needs a value to get past argument coercion and check its
    // selection. A generic Relay node still needs a genuine encoded ID.
    let mut sample = vars.clone();
    for (name, (ty, _, _)) in &op.vars {
        if ty == "ID!" {
            sample.entry(name.clone()).or_insert_with(|| json!("1"));
        }
    }
    let mut missing = Vec::new();
    for field in &op.root {
        if field.name.starts_with("__") || prepare(&op, &sample, field, false).is_some() {
            continue;
        }
        if op.root.len() > 1 && project_root(&op, field, vars, &candidates, limits).is_some() {
            continue;
        }
        missing.push(format!("{} ({})", field.name, why()));
    }
    if missing.is_empty() && op.root.len() > 1 {
        Ok("direct+projection")
    } else if missing.is_empty() {
        Ok("direct")
    } else {
        Err(format!("roots: {}; projection: {projection_why}", missing.join("; ")))
    }
}

/// `Type.field` and `Type.field(arg)` for every selection in the document.
fn pairs(raw: &str, op_name: &str, vars: &Map<String, Value>, out: &mut HashSet<String>) {
    fn walk(sel: &Sel, out: &mut HashSet<String>) {
        out.insert(format!("{}.{}", sel.scope, sel.name));
        for (arg, _) in &sel.args {
            out.insert(format!("{}.{}({arg})", sel.scope, sel.name));
        }
        sel.children.iter().for_each(|c| walk(c, out));
    }
    let Ok(doc) = async_graphql_parser::parse_query(raw) else { return };
    if let Some(op) = flatten_op(&doc, (!op_name.is_empty()).then_some(op_name), vars) {
        op.root.iter().for_each(|r| walk(r, out));
    }
}

#[test]
fn ui_document_coverage() {
    let (Ok(input), Ok(output)) = (std::env::var("GQL_COVERAGE_IN"), std::env::var("GQL_COVERAGE_OUT")) else {
        return;
    };
    crate::routes::graphql::warm();
    let docs: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(input).unwrap()).unwrap();
    let vars = Map::new();
    let mut known = HashSet::new();
    for (_, text) in crate::routes::graphql::doc::known_docs() {
        let name = crate::routes::graphql::doc::declared_operation_name(&text).unwrap_or_default();
        pairs(&text, &name, &vars, &mut known);
    }
    let verdict = |raw: &str, name: &str| match route(raw, name, &vars) {
        Ok(how) => serde_json::json!({"ok": how}),
        Err(why) => {
            let mut mine = HashSet::new();
            pairs(raw, name, &vars, &mut mine);
            let mut gap: Vec<_> = mine.difference(&known).cloned().collect();
            gap.sort();
            serde_json::json!({"miss": why, "gap": gap})
        }
    };
    let out: Vec<Value> = docs
        .iter()
        .map(|d| {
            let name = d["name"].as_str().unwrap_or("");
            serde_json::json!({
                "name": name, "file": d["file"], "variant": d["variant"],
                "plain": verdict(d["doc"].as_str().unwrap(), name),
                "apollo": verdict(d["apollo_doc"].as_str().unwrap(), name),
            })
        })
        .collect();
    std::fs::write(output, serde_json::to_string_pretty(&out).unwrap()).unwrap();
}


#[test]
fn required_ids_reach_the_typed_root_selection_check() {
    let vars = Map::new();
    for doc in [
        "query Q($id: ID!) { moduleItem(id: $id) { next { id position title url } previous { id } } }",
        "query Q($id: ID!) { learningOutcome(id: $id) { id: _id calculationInt calculationMethod contextId contextType displayName description masteryPoints title } }",
    ] {
        assert!(route(doc, "Q", &vars).is_ok(), "{doc}");
    }
}
