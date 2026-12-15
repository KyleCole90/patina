//! The part of `routes::discussions::edit_page` other areas use; the rest is in
//! rust/crates/web-discussions/src/routes/discussions/edit_page.rs.

use axum::http::header;
use base64::Engine as _;
use canvas_db::discussions_store as ddb;
use hmac::Mac;
use serde_json::{Map, Value, json};

pub fn parse_mc_restrictions(raw: Option<&str>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return out;
    };
    let entries = match canvas_core::yaml::decode(raw) {
        Ok(
            canvas_core::yaml::Value::Hash(e)
            | canvas_core::yaml::Value::HashWithIndifferentAccess(e),
        ) => e,
        _ => return out,
    };
    for (k, v) in entries {
        let key = match k {
            canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => s,
            _ => continue,
        };
        let val = match v {
            canvas_core::yaml::Value::Bool(b) => Value::Bool(b),
            canvas_core::yaml::Value::Nil => Value::Null,
            canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => {
                Value::String(s)
            }
            canvas_core::yaml::Value::Int(i) => json!(i),
            _ => continue,
        };
        out.insert(key, val);
    }
    out
}

pub fn default_restrictions_for_type(
    tpl: &ddb::MasterTemplateRow,
    class_name: &str,
) -> Map<String, Value> {
    if tpl.use_default_restrictions_by_type {
        let Some(raw) = tpl
            .default_restrictions_by_type
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            return Map::new();
        };
        let entries = match canvas_core::yaml::decode(raw) {
            Ok(
                canvas_core::yaml::Value::Hash(e)
                | canvas_core::yaml::Value::HashWithIndifferentAccess(e),
            ) => e,
            _ => return Map::new(),
        };
        for (k, v) in entries {
            let key = match k {
                canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => s,
                _ => continue,
            };
            if key == class_name {
                if let canvas_core::yaml::Value::Hash(inner)
                | canvas_core::yaml::Value::HashWithIndifferentAccess(inner) = v
                {
                    let mut out = Map::new();
                    for (ik, iv) in inner {
                        let ikey = match ik {
                            canvas_core::yaml::Value::Str(s)
                            | canvas_core::yaml::Value::Symbol(s) => s,
                            _ => continue,
                        };
                        if let canvas_core::yaml::Value::Bool(b) = iv {
                            out.insert(ikey, Value::Bool(b));
                        }
                    }
                    return out;
                }
            }
        }
        Map::new()
    } else {
        parse_mc_restrictions(tpl.default_restrictions.as_deref())
    }
}
