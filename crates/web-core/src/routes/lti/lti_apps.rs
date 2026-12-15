//! The part of `routes::lti::lti_apps` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/lti_apps.rs.

use std::collections::HashMap;
use canvas_db::lti_rows::ExternalToolRow;
use serde_json::{Map, Value, json};

use super::settings::{extension_default_value, extension_setting_prop, has_placement, label_for, parse_settings};
use crate::api::Fallback;

// ============================================================================
// Route handlers
// ============================================================================

/// Ports `Lti::ContextControl.self_and_all_parent_paths` (`app/models/lti/context_control.rb:148-224`).
/// `account_ids` is leaf-to-root (as returned by `db::account_chain`).
pub fn context_control_paths(account_ids: &[i64], course_id: Option<i64>) -> Vec<String> {
    let mut paths = Vec::with_capacity(account_ids.len() + usize::from(course_id.is_some()));
    let mut cur = String::new();
    for &aid in account_ids.iter().rev() {
        cur.push_str(&format!("a{aid}."));
        paths.push(cur.clone());
    }
    if let Some(cid) = course_id {
        cur.push_str(&format!("c{cid}."));
        paths.push(cur);
    }
    paths
}

// ============================================================================
// `lti/lti_apps#launch_definitions`
// ============================================================================

pub const CONTENT_MESSAGE_TYPES: &[&str] = &[
    "ContentItemSelection",
    "ContentItemSelectionRequest",
    "LtiDeepLinkingRequest",
];

pub fn lti1_launch_definition(
    tool: &ExternalToolRow,
    tool_placements: &[String],
    placements: &[String],
    context_names: &HashMap<(String, i64), Option<String>>,
    target_link_uri_flag: bool,
) -> Result<Value, Fallback> {
    let settings = parse_settings(tool.settings.as_deref())?;
    let mut def = Map::new();
    def.insert("definition_type".into(), json!("ContextExternalTool"));
    def.insert("definition_id".into(), json!(tool.id));
    def.insert("url".into(), tool.url.as_deref().map_or(Value::Null, |s| json!(s)));
    def.insert(
        "name".into(),
        json!(label_for(tool, &settings, placements.first().map(String::as_str), "en")),
    );
    def.insert(
        "description".into(),
        tool.description.as_deref().map_or(Value::Null, |s| json!(s)),
    );
    def.insert(
        "domain".into(),
        tool.domain.as_deref().map_or(Value::Null, |s| json!(s)),
    );

    let mut pl_map = Map::new();
    for p in placements {
        if !has_placement(tool, tool_placements, p) {
            continue;
        }
        let msg_type = {
            let v = extension_setting_prop(tool, &settings, p, "message_type");
            if v.is_null() {
                extension_default_value(tool, p, "message_type")
            } else {
                v
            }
        };
        let mut p_url = {
            let v = extension_setting_prop(tool, &settings, p, "url");
            if v.is_null() {
                let d = extension_default_value(tool, p, "url");
                if d.is_null() {
                    extension_default_value(tool, p, "target_link_uri")
                } else {
                    d
                }
            } else {
                v
            }
        };

        let mut p_obj = Map::new();
        p_obj.insert("message_type".into(), msg_type.clone());
        p_obj.insert("url".into(), p_url.clone());
        p_obj.insert("title".into(), json!(label_for(tool, &settings, Some(p), "en")));

        if p == "global_navigation" {
            let icon_url = extension_setting_prop(tool, &settings, "global_navigation", "icon_url");
            let icon_svg = extension_setting_prop(tool, &settings, "global_navigation", "icon_svg_path_64");
            let window_target = extension_setting_prop(tool, &settings, "global_navigation", "windowTarget");
            let cid = tool.context_id.unwrap_or(0);
            let html_url = if window_target.as_str() == Some("_blank") {
                format!("/accounts/{cid}/external_tools/{}?display=borderless&launch_type=global_navigation", tool.id)
            } else {
                format!("/accounts/{cid}/external_tools/{}?launch_type=global_navigation", tool.id)
            };
            p_obj.insert("icon_url".into(), icon_url);
            p_obj.insert("icon_svg_path_64".into(), icon_svg);
            p_obj.insert("html_url".into(), json!(html_url));
        }

        if p == "ActivityAssetProcessor" || p == "ActivityAssetProcessorContribution" {
            let icon_url = extension_setting_prop(tool, &settings, p, "icon_url");
            p_obj.insert("icon_url".into(), icon_url);
            p_obj.insert("tool_name_for_default_icon".into(), json!(tool.name));
        }

        if target_link_uri_flag && (p == "assignment_edit" || p == "assignment_view") {
            let tlu = extension_setting_prop(tool, &settings, p, "target_link_uri");
            if let Some(s) = tlu.as_str().filter(|s| !s.is_empty()) {
                p_url = json!(s);
                p_obj.insert("url".into(), p_url);
            }
        }

        let mt_str = msg_type.as_str().unwrap_or("");
        if CONTENT_MESSAGE_TYPES.contains(&mt_str) || p == "resource_selection" {
            for prop in ["selection_width", "selection_height"] {
                let rs_val = extension_setting_prop(tool, &settings, "resource_selection", prop);
                let val = if !rs_val.is_null() {
                    rs_val
                } else {
                    extension_setting_prop(tool, &settings, p, prop)
                };
                if !val.is_null() {
                    p_obj.insert(prop.into(), val);
                }
            }
        }

        for prop in ["launch_width", "launch_height"] {
            let val = extension_setting_prop(tool, &settings, p, prop);
            if !val.is_null() && val != Value::Bool(false) {
                p_obj.insert(prop.into(), val);
            }
        }

        pl_map.insert(p.clone(), Value::Object(p_obj));
    }

    def.insert("placements".into(), Value::Object(pl_map));
    if !context_names.is_empty() {
        let key = (
            tool.context_type.clone().unwrap_or_default(),
            tool.context_id.unwrap_or(0),
        );
        def.insert(
            "context_name".into(),
            context_names
                .get(&key)
                .and_then(|opt| opt.as_deref())
                .map_or(Value::Null, |s| json!(s)),
        );
    }

    Ok(Value::Object(def))
}
