//! `ContextExternalTool` settings, placements, visibility, URL matching,
//! identity hash, and `Api::V1::ExternalTools#external_tool_json`.


use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::lti_rows::{AccountRow, ExternalToolRow};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::api::Fallback;
use crate::api::json::time;

/// `Lti::ResourcePlacement::PLACEMENTS` in exact Ruby order.
pub const ALL_PLACEMENTS: &[&str] = &[
    "account_navigation",
    "analytics_hub",
    "assignment_edit",
    "assignment_group_menu",
    "assignment_index_menu",
    "assignment_menu",
    "assignment_selection",
    "assignment_view",
    "collaboration",
    "conference_selection",
    "course_assignments_menu",
    "course_home_sub_navigation",
    "course_navigation",
    "course_settings_sub_navigation",
    "discussion_topic_index_menu",
    "discussion_topic_menu",
    "file_index_menu",
    "file_menu",
    "global_navigation",
    "homework_submission",
    "link_selection",
    "migration_selection",
    "module_group_menu",
    "module_index_menu",
    "module_index_menu_modal",
    "module_menu_modal",
    "module_menu",
    "post_grades",
    "quiz_index_menu",
    "quiz_menu",
    "resource_selection",
    "similarity_detection",
    "student_context_card",
    "submission_type_selection",
    "tool_configuration",
    "top_navigation",
    "user_navigation",
    "wiki_index_menu",
    "wiki_page_menu",
    "ActivityAssetProcessor",
    "ActivityAssetProcessorContribution",
    "editor_button",
];

/// `Lti::ResourcePlacement::LEGACY_DEFAULT_PLACEMENTS`.
pub const LEGACY_DEFAULT_PLACEMENTS: &[&str] = &["assignment_selection", "link_selection"];

/// `ContextExternalTool::STANDARD_EXTENSION_KEYS`.
pub const STANDARD_EXTENSION_KEYS: &[&str] = &[
    "canvas_icon_class",
    "custom_fields",
    "default",
    "display_type",
    "enabled",
    "icon_svg_path_64",
    "icon_url",
    "message_type",
    "prefer_sis_email",
    "required_permissions",
    "launch_height",
    "launch_width",
    "launch_method",
    "selection_height",
    "selection_width",
    "text",
    "labels",
    "windowTarget",
    "url",
    "target_link_uri",
    "root_account_only",
    "visibility",
];

pub fn extension_keys_for_placement(placement: &str) -> Vec<&'static str> {
    let mut keys = STANDARD_EXTENSION_KEYS.to_vec();
    match placement {
        "file_menu" => keys.push("accept_media_types"),
        "editor_button" => keys.push("use_tray"),
        "submission_type_selection" => {
            keys.push("description");
            keys.push("require_resource_selection");
        }
        _ => {}
    }
    keys
}

/// `Lti::ResourcePlacement.valid_placements(root_account)`.
pub fn valid_placements(
    conference_selection: bool,
    lti_asset_processor: bool,
    lti_asset_processor_discussions: bool,
    top_navigation_placement: bool,
) -> Vec<&'static str> {
    ALL_PLACEMENTS
        .iter()
        .copied()
        .filter(|&p| match p {
            "conference_selection" => conference_selection,
            "ActivityAssetProcessor" => lti_asset_processor,
            "ActivityAssetProcessorContribution" => lti_asset_processor_discussions,
            "top_navigation" => top_navigation_placement,
            _ => true,
        })
        .collect()
}

/// Parse `context_external_tools.settings` (Psych YAML) into a JSON object (`HashWithIndifferentAccess`).
pub fn parse_settings(raw: Option<&str>) -> Result<Map<String, Value>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Map::new());
    };
    let val = crate::api::raised::yaml(s)?;
    match yaml_to_json(&val) {
        Value::Object(m) => Ok(m),
        // ContextExternalTool#settings uses ||= {}. The first access
        // on a malformed truthy value is by a symbol (e.g. :labels).
        Value::Null | Value::Bool(false) => Ok(Map::new()),
        Value::String(_) | Value::Array(_) => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        Value::Number(n) if !n.is_f64() => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        other => Err(Fallback::no_method_on("[]", &crate::api::Param::from_json(other))),
    }
}

pub fn yaml_to_json(v: &YamlVal) -> Value {
    match v {
        YamlVal::Nil => Value::Null,
        YamlVal::Bool(b) => Value::Bool(*b),
        YamlVal::Int(i) => json!(i),
        YamlVal::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        YamlVal::BigDecimal(s) => Value::String(s.clone()),
        YamlVal::Str(s) | YamlVal::Symbol(s) => Value::String(s.clone()),
        YamlVal::Binary(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
        YamlVal::Date(d) => Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        YamlVal::Time(t) | YamlVal::DateTime(t) => Value::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        YamlVal::Array(arr) => Value::Array(arr.iter().map(yaml_to_json).collect()),
        YamlVal::Hash(pairs) | YamlVal::HashWithIndifferentAccess(pairs) => {
            let mut map = Map::new();
            for (k, val) in pairs {
                let ks = match k {
                    YamlVal::Str(s) | YamlVal::Symbol(s) => s.clone(),
                    YamlVal::Int(i) => i.to_string(),
                    _ => continue,
                };
                map.insert(ks, yaml_to_json(val));
            }
            Value::Object(map)
        }
        YamlVal::Object { .. } => Value::Null,
    }
}

pub fn json_to_yaml(v: &Value) -> YamlVal {
    match v {
        Value::Null => YamlVal::Nil,
        Value::Bool(b) => YamlVal::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                YamlVal::Int(i)
            } else if let Some(f) = n.as_f64() {
                YamlVal::Float(f)
            } else {
                YamlVal::Nil
            }
        }
        Value::String(s) => YamlVal::Str(s.clone()),
        Value::Array(arr) => YamlVal::Array(arr.iter().map(json_to_yaml).collect()),
        Value::Object(map) => YamlVal::HashWithIndifferentAccess(
            map.iter()
                .map(|(k, v)| (YamlVal::Str(k.clone()), json_to_yaml(v)))
                .collect(),
        ),
    }
}

pub fn dump_settings(map: &Map<String, Value>) -> String {
    let val = json_to_yaml(&Value::Object(map.clone()));
    yaml::encode(&val)
}

/// `ContextExternalTool#extension_default_value(type, property)`.
pub fn extension_default_value(tool: &ExternalToolRow, placement: &str, prop: &str) -> Value {
    match prop {
        "enabled" => json!(true),
        "url" | "target_link_uri" => tool.url.as_deref().map_or(Value::Null, |u| json!(u)),
        "selection_width" => json!(800),
        "selection_height" => json!(400),
        "message_type" => {
            if tool.lti_version == "1.3" && placement == "editor_button" {
                json!("LtiDeepLinkingRequest")
            } else if tool.lti_version == "1.3" {
                json!("LtiResourceLinkRequest")
            } else if placement == "resource_selection" {
                json!("resource_selection")
            } else {
                json!("basic-lti-launch-request")
            }
        }
        _ => Value::Null,
    }
}

/// `ContextExternalTool#extension_setting(placement, property)` when `property` is Some.
pub fn extension_setting_prop(
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    placement: &str,
    prop: &str,
) -> Value {
    let Some(Value::Object(p_obj)) = settings.get(placement) else {
        return Value::Null;
    };
    let val = p_obj
        .get(prop)
        .filter(|v| !v.is_null() && **v != Value::Bool(false))
        .or_else(|| settings.get(prop).filter(|v| !v.is_null() && **v != Value::Bool(false)))
        .cloned()
        .unwrap_or_else(|| extension_default_value(tool, placement, prop));
    if prop == "icon_url" {
        if let Some(s) = val.as_str() {
            if s.contains(' ') {
                return Value::Null;
            }
        }
    }
    val
}

/// `ContextExternalTool#extension_setting(placement)` (no property) + fallback to `inactive_placements`.
pub fn placement_object(settings: &Map<String, Value>, placement: &str) -> Option<Map<String, Value>> {
    if let Some(Value::Object(p_obj)) = settings.get(placement) {
        let mut out = Map::new();
        out.insert("enabled".into(), json!(true));
        for (k, v) in p_obj {
            out.insert(k.clone(), v.clone());
        }
        return Some(out);
    }
    if let Some(Value::Object(inactive)) = settings.get("inactive_placements") {
        if let Some(Value::Object(p_obj)) = inactive.get(placement) {
            return Some(p_obj.clone());
        }
    }
    None
}

/// `ContextExternalTool#default_label(lang)`.
pub fn default_label(tool: &ExternalToolRow, settings: &Map<String, Value>, lang: &str) -> String {
    if let Some(Value::Object(labels)) = settings.get("labels") {
        if let Some(s) = labels.get(lang).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return s.to_string();
        }
        if let Some(base) = lang.split('-').next() {
            if let Some(s) = labels.get(base).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return s.to_string();
            }
        }
    }
    if let Some(s) = settings.get("text").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return s.to_string();
    }
    if !tool.name.is_empty() {
        tool.name.clone()
    } else {
        "External Tool".to_string()
    }
}

/// `ContextExternalTool#label_for(placement, lang)`.
pub fn label_for(
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    placement: Option<&str>,
    lang: &str,
) -> String {
    if let Some(p) = placement {
        if let Some(Value::Object(p_obj)) = settings.get(p) {
            if let Some(Value::Object(labels)) = p_obj.get("labels") {
                if let Some(s) = labels.get(lang).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    return s.to_string();
                }
                if let Some(base) = lang.split('-').next() {
                    if let Some(s) = labels.get(base).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        return s.to_string();
                    }
                }
            }
            if let Some(s) = p_obj.get("text").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return s.to_string();
            }
        }
    }
    default_label(tool, settings, lang)
}

/// `ContextExternalTool#has_placement?(type)`.
pub fn has_placement(tool: &ExternalToolRow, placements: &[String], placement: &str) -> bool {
    if tool.lti_version == "1.1"
        && LEGACY_DEFAULT_PLACEMENTS.contains(&placement)
        && !tool.not_selectable
        && (tool.domain.as_deref().is_some_and(|s| !s.is_empty())
            || tool.url.as_deref().is_some_and(|s| !s.is_empty()))
    {
        return true;
    }
    placements.iter().any(|p| p == placement)
}

/// Read an inherited `i64` list setting (`rce_favorite_tool_ids` / `top_nav_favorite_tool_ids`)
/// from an account chain (nearest-first!).
pub fn account_chain_i64_list(chain: &[AccountRow], key: &str) -> Option<Vec<i64>> {
    // Account#get_setting walks account_chain nearest-first (or stops at locked parent?
    // For rce_favorite_tool_ids / top_nav_favorite_tool_ids, nearest account with a value wins).
    for acc in chain {
        let Some(raw) = acc.settings.as_deref() else { continue };
        let Ok(val) = yaml::decode(raw) else { continue };
        let Value::Object(map) = yaml_to_json(&val) else { continue };
        if let Some(entry) = map.get(key) {
            let arr = match entry {
                Value::Object(obj) => obj.get("value").and_then(Value::as_array),
                Value::Array(a) => Some(a),
                _ => None,
            };
            if let Some(a) = arr {
                return Some(a.iter().filter_map(Value::as_i64).collect());
            }
        }
    }
    None
}

/// `ContextExternalTool#deployment_id`: `"#{id}:#{opaque_identifier_for(context)}"[0..254]`.
pub fn deployment_id(tool_id: i64, context_opaque_id: &str) -> String {
    let full = format!("{tool_id}:{context_opaque_id}");
    if full.len() > 255 {
        full[..255].to_string()
    } else {
        full
    }
}

/// Options for `external_tool_json`.
pub struct ToolJsonOpts<'a> {
    pub valid_placements: &'a [&'static str],
    pub allow_membership_flag: bool,
    pub rce_favorite_ids: Option<&'a [i64]>,
    pub top_nav_favorite_ids: Option<&'a [i64]>,
    pub tool_placements: &'a [String],
    pub shard_id: i64,
    pub deployment_id: String,
    pub lti_registrations_templates_flag: bool,
}

/// `Api::V1::ExternalTools#external_tool_json`.
pub fn external_tool_json(
    tool: &ExternalToolRow,
    opts: &ToolJsonOpts<'_>,
    settings: &Map<String, Value>,
) -> Value {
    let mut json = Map::new();

    // `only = %w[id name description url domain consumer_key created_at updated_at]`
    json.insert("id".into(), json!(tool.id));
    json.insert("name".into(), json!(tool.name));
    json.insert(
        "description".into(),
        tool.description.as_deref().map_or(Value::Null, |s| json!(s)),
    );
    json.insert("url".into(), tool.url.as_deref().map_or(Value::Null, |s| json!(s)));
    json.insert("domain".into(), tool.domain.as_deref().map_or(Value::Null, |s| json!(s)));
    json.insert("consumer_key".into(), json!(tool.consumer_key));
    json.insert("created_at".into(), json!(time(tool.created_at.and_utc())));
    json.insert("updated_at".into(), json!(time(tool.updated_at.and_utc())));
    if opts.allow_membership_flag {
        json.insert(
            "allow_membership_service_access".into(),
            json!(tool.allow_membership_service_access),
        );
    }

    // `methods = %w[privacy_level custom_fields workflow_state message_settings] + extension_types`
    json.insert("privacy_level".into(), json!(tool.workflow_state));
    json.insert(
        "custom_fields".into(),
        settings.get("custom_fields").cloned().unwrap_or(Value::Null),
    );
    json.insert("workflow_state".into(), json!(tool.workflow_state));
    json.insert(
        "message_settings".into(),
        settings.get("message_settings").cloned().unwrap_or(Value::Null),
    );

    for &p in opts.valid_placements {
        if let Some(mut p_obj) = placement_object(settings, p) {
            p_obj.insert("label".into(), json!(label_for(tool, settings, Some(p), "en")));
            p_obj.remove("labels");
            for key in ["selection_width", "selection_height", "icon_url"] {
                let val = extension_setting_prop(tool, settings, p, key);
                if !val.is_null() && val != Value::Bool(false) {
                    p_obj.insert(key.into(), val);
                }
            }
            json.insert(p.into(), Value::Object(p_obj));
        } else {
            json.insert(p.into(), Value::Null);
        }
    }

    let global_tool_id = opts.shard_id * canvas_core::id::IDS_PER_SHARD + tool.id;
    let can_be_rce_fav = placement_object(settings, "editor_button").is_some();
    if can_be_rce_fav {
        let fav = match opts.rce_favorite_ids {
            Some(ids) => ids.contains(&global_tool_id),
            None => tool.is_rce_favorite,
        };
        json.insert("is_rce_favorite".into(), json!(fav));
    }
    let can_be_top_nav_fav = has_placement(tool, opts.tool_placements, "top_navigation");
    if can_be_top_nav_fav {
        let fav = opts
            .top_nav_favorite_ids
            .is_some_and(|ids| ids.contains(&global_tool_id));
        json.insert("is_top_nav_favorite".into(), json!(fav));
    }

    for key in ["selection_width", "selection_height", "prefer_sis_email"] {
        if let Some(v) = settings.get(key) {
            json.insert(key.into(), v.clone());
        }
    }
    if let Some(icon) = settings.get("icon_url").filter(|v| !v.is_null() && **v != Value::Bool(false)) {
        json.insert("icon_url".into(), icon.clone());
    }
    json.insert("not_selectable".into(), json!(tool.not_selectable));
    json.insert(
        "version".into(),
        json!(if tool.lti_version == "1.3" { "1.3" } else { "1.1" }),
    );
    json.insert(
        "unified_tool_id".into(),
        tool.unified_tool_id.as_deref().map_or(Value::Null, |s| json!(s)),
    );
    if let Some(dk) = tool.developer_key_id {
        json.insert("developer_key_id".into(), json!(dk));
    }
    let reg_id = if opts.lti_registrations_templates_flag {
        tool.app_id
    } else {
        tool.lti_registration_id
    };
    if let Some(rid) = reg_id {
        json.insert("lti_registration_id".into(), json!(rid));
    }
    if !opts.deployment_id.is_empty() {
        json.insert("deployment_id".into(), json!(opts.deployment_id));
    }

    Value::Object(json)
}

/// `ContextExternalTool#calculate_identity_hash`: SHA-256 of JSON array of identity fields + sorted settings.
pub fn calculate_identity_hash(
    name: &str,
    context_id: i64,
    context_type: &str,
    domain: Option<&str>,
    url: Option<&str>,
    consumer_key: &str,
    shared_secret: &str,
    description: Option<&str>,
    workflow_state: &str,
    settings: &Map<String, Value>,
) -> String {
    let arr = json!([
        name,
        context_id,
        context_type,
        domain,
        url,
        consumer_key,
        shared_secret,
        description,
        workflow_state,
        sort_nested_json(&Value::Object(settings.clone())),
    ]);
    let digest = Sha256::digest(crate::api::json::escape_html_entities(&arr.to_string()).as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `Utils::HashUtils.sort_nested_data` turns hashes into sorted arrays
/// of pairs, sorts arrays recursively, and calls `to_s` on every leaf.
fn sort_nested_json(v: &Value) -> Value {
    fn compare(a: &Value, b: &Value) -> std::cmp::Ordering {
        match (a, b) {
            (Value::Array(a), Value::Array(b)) => a.iter().zip(b).map(|(x, y)| compare(x, y))
                .find(|c| !c.is_eq()).unwrap_or_else(|| a.len().cmp(&b.len())),
            _ => a.as_str().cmp(&b.as_str()),
        }
    }
    let mut items: Vec<Value> = match v {
        Value::Object(m) => m.iter().map(|(k, v)| json!([k, sort_nested_json(v)])).collect(),
        Value::Array(a) => a.iter().map(sort_nested_json).collect(),
        other => return Value::String(super::reg_services::ruby_to_s(other)),
    };
    items.sort_by(compare);
    Value::Array(items)
}

/// `ContextExternalTool.standardize_url(url)` -> `(scheme, host, port, path, sorted_query)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandardUrl {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub query_parts: Vec<String>,
}

pub fn standardize_url(raw: &str) -> Option<StandardUrl> {
    let stripped: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if stripped.is_empty() {
        return None;
    }
    let with_scheme = if stripped.contains("://") {
        stripped
    } else {
        format!("http://{stripped}")
    };
    let (scheme, rest) = with_scheme.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path_and_q) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => match rest.find('?') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        },
    };
    let authority = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            let port_num: u16 = p.parse().ok()?;
            let is_default = (scheme == "http" && port_num == 80) || (scheme == "https" && port_num == 443);
            (h.to_ascii_lowercase(), if is_default { None } else { Some(port_num) })
        }
        None => (authority.to_ascii_lowercase(), None),
    };
    if host.is_empty() {
        return None;
    }
    let path_and_q = path_and_q.split('#').next().unwrap_or(path_and_q);
    let (path, query) = match path_and_q.split_once('?') {
        Some((p, q)) => (if p.is_empty() { "/" } else { p }, Some(q)),
        None => (if path_and_q.is_empty() { "/" } else { path_and_q }, None),
    };
    let mut query_parts: Vec<String> = query
        .filter(|q| !q.is_empty())
        .map(|q| q.split('&').map(str::to_string).collect())
        .unwrap_or_default();
    query_parts.sort();
    Some(StandardUrl {
        scheme,
        host,
        port,
        path: path.to_string(),
        query_parts,
    })
}

pub fn tool_matches_url(tool: &ExternalToolRow, url: &str, match_queries_exactly: bool) -> bool {
    let Some(tool_url_raw) = tool.url.as_deref().filter(|s| !s.is_empty()) else {
        return false;
    };
    let (Some(tu), Some(mut u)) = (standardize_url(tool_url_raw), standardize_url(url)) else {
        return false;
    };
    if match_queries_exactly {
        u == tu
    } else {
        u.query_parts.retain(|p| tu.query_parts.contains(p));
        u.query_parts.sort();
        u == tu
    }
}

pub fn tool_matches_domain(tool: &ExternalToolRow, url: &str) -> bool {
    let Some(domain) = tool.domain.as_deref().filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(u) = standardize_url(url) else {
        return false;
    };
    let d = domain
        .to_ascii_lowercase()
        .replace("https://", "")
        .replace("http://", "");
    let host_with_port = match u.port {
        Some(p) => format!(".{}:{p}", u.host),
        None => format!(".{}", u.host),
    };
    host_with_port.ends_with(&format!(".{d}"))
}

pub fn tool_matches_host(tool: &ExternalToolRow, url: &str) -> bool {
    if tool_matches_domain(tool, url) {
        return true;
    }
    if let (Some(tu), Some(u)) = (
        tool.url.as_deref().and_then(standardize_url),
        standardize_url(url),
    ) {
        return tu.host == u.host;
    }
    false
}
