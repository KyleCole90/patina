//! Print the same schema the Rust GraphQL endpoint exposes.
use crate::Result;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write, fs};

const INTROSPECTION: &str =
    include_str!("../../web-graphql/src/routes/graphql/introspection/response.json");

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn sorted_items(value: &Value) -> Vec<&Value> {
    let mut list: Vec<_> = items(value).iter().collect();
    list.sort_unstable_by_key(|v| name(v));
    list
}

fn name(v: &Value) -> &str {
    v["name"].as_str().expect("introspection name")
}

fn type_ref(v: &Value) -> String {
    match v["kind"].as_str() {
        Some("LIST") => format!("[{}]", type_ref(&v["ofType"])),
        Some("NON_NULL") => format!("{}!", type_ref(&v["ofType"])),
        _ => name(v).to_owned(),
    }
}

fn describe(out: &mut String, item: &Value, indent: &str, first: bool) {
    if let Some(description) = item["description"].as_str() {
        if !first {
            out.push('\n');
        }
        let quote = "\"\"\"";
        writeln!(out, "{indent}{quote}").unwrap();
        // GraphQL::Language::BlockString starts wrapping at 125
        // columns, then uses 80-column segments at word boundaries.
        for mut line in description.trim_end_matches('\n').split('\n') {
            if line.is_empty() {
                out.push('\n');
                continue;
            }
            if line.chars().count() + indent.len() >= 125 {
                while line.chars().count() > 80 - indent.len() {
                    let end = line
                        .char_indices()
                        .nth(81 - indent.len())
                        .map_or(line.len(), |(i, _)| i);
                    let Some(split) = line[..end].rfind(' ').filter(|i| *i >= 15) else {
                        break;
                    };
                    if line[split..].chars().count() < 16 {
                        break;
                    }
                    writeln!(out, "{indent}{}", &line[..split]).unwrap();
                    line = &line[split + 1..];
                }
            }
            writeln!(out, "{indent}{line}").unwrap();
        }
        writeln!(out, "{indent}{quote}").unwrap();
    }
}

fn field(v: &Value) -> String {
    let mut out = name(v).to_owned();
    let args = sorted_items(&v["args"]);
    if args.iter().any(|a| !a["description"].is_null()) {
        out.push_str("(\n");
        for (i, a) in args.iter().enumerate() {
            describe(&mut out, a, "    ", i == 0);
            writeln!(out, "    {}", field(a)).unwrap();
        }
        out.push_str("  )");
    } else if !args.is_empty() {
        write!(
            out,
            "({})",
            args.into_iter().map(field).collect::<Vec<_>>().join(", ")
        )
        .unwrap();
    }
    if !v["type"].is_null() {
        write!(out, ": {}", type_ref(&v["type"])).unwrap();
    }
    if let Some(default) = v["defaultValue"].as_str() {
        write!(out, " = {default}").unwrap();
    }
    if let Some(reason) = v["deprecationReason"].as_str() {
        write!(out, " @deprecated(reason: {reason:?})").unwrap();
    }
    out
}

pub fn generate() -> Result<()> {
    let schema: Value = serde_json::from_str(INTROSPECTION)?;
    let mut out = String::new();
    let mut possible = BTreeMap::new();
    for t in items(&schema["data"]["__schema"]["types"]) {
        let id = name(t);
        if id.starts_with("__") || matches!(id, "Boolean" | "String" | "Float" | "Int" | "ID") {
            continue;
        }
        let (kind, fields) = match t["kind"].as_str() {
            Some("OBJECT") => ("type", "fields"),
            Some("INTERFACE") => ("interface", "fields"),
            Some("ENUM") => ("enum", "enumValues"),
            Some("INPUT_OBJECT") => ("input", "inputFields"),
            Some("UNION") => ("union", ""),
            Some("SCALAR") => ("scalar", ""),
            _ => return Err(format!("unknown type kind for {id}").into()),
        };
        if !out.is_empty() {
            out.push('\n');
        }
        describe(&mut out, t, "", true);
        write!(out, "{kind} {id}")?;
        if matches!(kind, "union" | "interface") {
            let mut types = items(&t["possibleTypes"])
                .iter()
                .map(name)
                .collect::<Vec<_>>();
            types.sort_unstable();
            if kind == "union" {
                writeln!(out, " = {}", types.join(" | "))?;
            }
            possible.insert(id, types);
        }
        if kind == "scalar" {
            // specifiedByURL is absent from the endpoint's introspection query.
            if id == "ISO8601DateTime" {
                out.push_str(r#" @specifiedBy(url: "https:\/\/tools.ietf.org\/html\/rfc3339")"#);
            }
            out.push('\n');
        }
        if fields.is_empty() {
            continue;
        }
        let interfaces = items(&t["interfaces"]);
        if !interfaces.is_empty() {
            write!(
                out,
                " implements {}",
                interfaces.iter().map(name).collect::<Vec<_>>().join(" & ")
            )?;
        }
        out.push_str(" {\n");
        for (i, f) in sorted_items(&t[fields]).into_iter().enumerate() {
            describe(&mut out, f, "  ", i == 0);
            writeln!(out, "  {}", field(f))?;
        }
        out.push_str("}\n");
    }
    fs::write("schema.graphql", out)?;
    fs::write(
        "ui/shared/apollo-v3/possibleTypes.json",
        serde_json::to_string_pretty(&possible)?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prints_nested_list_types_and_argument_defaults() {
        let v = json!({
            "name":"events",
            "args":[{"name":"all","type":{"name":"Boolean"},"defaultValue":"false"}],
            "type":{"kind":"NON_NULL","ofType":{"kind":"LIST","ofType":{"kind":"NON_NULL","ofType":{"name":"Event"}}}}
        });
        assert_eq!(field(&v), "events(all: Boolean = false): [Event!]!");
    }
}
