//! Shared LTI registration write services:
//! - `Lti::ToolConfigurationCleaner` + `Lti::ToolConfiguration` validations
//! - `Lti::Overlay` normalization, `apply_to`, upsert & versioning
//! - `Lti::AccountBindingService`
//! - `Lti::Registration#new_external_tool` (`ContextExternalToolImporter`)
//! - `Lti::RegistrationHistoryEntry.track_changes`
//! - `Lti::CreateRegistrationService`
//! - `Lti::UpdateRegistrationService`
//! - `Lti::InstallTemplateRegistrationService`
//! - `Lti::ApplyRegistrationUpdateRequestService`

use canvas_core::id::IDS_PER_SHARD;
use canvas_db::PgPool;
use canvas_db::dev_keys_lti::{self, ImsRegistration};
use canvas_db::lti_gates_rows::{self as grows, NewHistoryEntry, RegistrationFull};
use canvas_db::lti_reg_rows::{
    self as reg_rows, DeveloperKeyFull, DeveloperKeyUpdate, ImsRegistrationUpdate, NewLtiDeployment,
    NewLtiDeveloperKey, NewRegistration, RegistrationPatch, ToolConfigFull, ToolConfigWrite,
    UpdateRequestInsert, UpdateRequestRow,
};
use canvas_db::lti_rows::{self as db, AccountRow};
use canvas_jobs::ruby::{self as rjob, RubyJob, RubyOptions};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::Env;
use super::hashdiff;
use super::registration_writes::resolve_workflow_state;
use super::schema::Schema;
use super::settings::{
    ALL_PLACEMENTS, calculate_identity_hash, dump_settings, extension_keys_for_placement,
};
use crate::api::Fallback;
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::dev_keys::{lti_config, scopes};

/// `TokenScopes::ALL_LTI_SCOPES` (`LTI_SCOPES.keys + LTI_HIDDEN_SCOPES.keys`).
pub(super) const ALL_LTI_SCOPES: &[&str] = &[
    "https://purl.imsglobal.org/spec/lti-reg/scope/registration.readonly",
    "https://purl.imsglobal.org/spec/lti-reg/scope/registration",
    "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem",
    "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly",
    "https://purl.imsglobal.org/spec/lti-ags/scope/result.readonly",
    "https://purl.imsglobal.org/spec/lti-ags/scope/score",
    "https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly",
    "https://purl.imsglobal.org/spec/lti/scope/noticehandlers",
    "https://purl.imsglobal.org/spec/lti/scope/asset.readonly",
    "https://purl.imsglobal.org/spec/lti/scope/report",
    "https://purl.imsglobal.org/spec/lti/scope/eula/deployment",
    "https://purl.imsglobal.org/spec/lti/scope/eula/user",
    "https://canvas.instructure.com/lti/public_jwk/scope/update",
    "https://canvas.instructure.com/lti/account_lookup/scope/show",
    "https://canvas.instructure.com/lti-ags/progress/scope/show",
    "https://canvas.instructure.com/lti/page_content/show",
    "https://canvas.instructure.com/lti/account_external_tools/scope/create",
    "https://canvas.instructure.com/lti/account_external_tools/scope/destroy",
    "https://canvas.instructure.com/lti/account_external_tools/scope/list",
    "https://canvas.instructure.com/lti/account_external_tools/scope/show",
    "https://canvas.instructure.com/lti/account_external_tools/scope/update",
    "https://canvas.instructure.com/lti/data_services/scope/create",
    "https://canvas.instructure.com/lti/data_services/scope/show",
    "https://canvas.instructure.com/lti/data_services/scope/update",
    "https://canvas.instructure.com/lti/data_services/scope/list",
    "https://canvas.instructure.com/lti/data_services/scope/destroy",
    "https://canvas.instructure.com/lti/data_services/scope/list_event_types",
    "https://canvas.instructure.com/lti/feature_flags/scope/show",
    "https://canvas.instructure.com/lti/replace_editor_contents",
];

/// Clear `MultiCache` keys in Redis for a Site Admin registration/developer key.
/// In `test_mode`, Rails uses `NullStore`, so this is a no-op.
pub(super) fn clear_multi_cache_for_reg(
    test_mode: bool,
    shard: i64,
    reg_id: i64,
    dk_id: i64,
    vendor_code: Option<&str>,
    is_site_admin: bool,
) {
    if test_mode || !is_site_admin {
        return;
    }
    let Ok(mut r) = RedisClient::connect(test_mode) else { return };
    let reg_gid = shard * IDS_PER_SHARD + reg_id;
    let dk_gid = shard * IDS_PER_SHARD + dk_id;
    let keys: Vec<String> = vec![
        format!("lti_registration/{reg_gid}"),
        format!("lti_registration_overlay/{reg_gid}"),
        format!("lti_registration_account_binding/{reg_gid}"),
        format!("developer_key/{dk_gid}"),
    ];
    for k in &keys {
        let _ = r.cmd(&["DEL", k]);
    }
    if let Some(vc) = vendor_code.filter(|s| !s.is_empty()) {
        let k = format!("developer_key_vendor_code/{vc}");
        let _ = r.cmd(&["DEL", &k]);
    }
}

/// Invalidate `Lti::NavigationCache` key in Redis (no-op in `test_mode`).
pub(super) fn invalidate_navigation_cache(
    test_mode: bool,
    shard: i64,
    account_id: i64,
    updated_at: NaiveDateTime,
) {
    if test_mode {
        return;
    }
    let Ok(mut r) = RedisClient::connect(test_mode) else { return };
    let acct_gid = shard * IDS_PER_SHARD + account_id;
    let ts = updated_at.and_utc().timestamp();
    let k = format!("lti_navigation_cache/{acct_gid}/{ts}");
    let _ = r.cmd(&["DEL", &k]);
}

/// `ActiveRecord::RecordInvalid` from `create!` or `save!`: the record's
/// errors in the order `errors.add` ran, as (attribute, message, type).
/// `rescue_action_in_api` renders it 422 with no `ErrorReport`.
#[derive(Debug)]
pub(super) struct Invalid(pub Vec<(&'static str, String, String)>);

impl Invalid {
    /// `Api::Errors::Reporter.to_hash`.
    pub(super) fn to_hash(&self) -> Value {
        let list: Vec<Value> = self
            .0
            .iter()
            .map(|(a, m, t)| json!({ "field": if *a == "base" { Value::Null } else { json!(a) }, "message": m, "error_code": t }))
            .collect();
        json!({ "errors": list })
    }

    pub(super) fn render(&self, call: &crate::api::Call) -> axum::response::Response {
        call.error(crate::api::ApiError::Json(axum::http::StatusCode::UNPROCESSABLE_ENTITY, self.to_hash()))
    }
}

/// `errors.add(attr, "message")`: a string message is its own type.
fn added(attr: &'static str, message: &str) -> (&'static str, String, String) {
    (attr, message.to_string(), message.to_string())
}

const PRIVACY_LEVELS: &[&str] = &["anonymous", "name_only", "email_only", "public"];
const DEFAULT_PRIVACY_LEVEL: &str = "anonymous";
const ROOT_KEYS: &[&str] = &[
    "title",
    "description",
    "custom_fields",
    "target_link_uri",
    "oidc_initiation_url",
    "domain",
    "privacy_level",
];
const LAUNCH_SETTINGS_KEYS: &[&str] = &[
    "message_settings",
    "custom_fields",
    "icon_url",
    "target_link_uri",
];
const REG_TRACKED_KEYS: &[&str] = &[
    "admin_nickname",
    "name",
    "vendor",
    "workflow_state",
    "description",
    "lock_deploying",
];

const RLR_PLACEMENTS: &[&str] = &[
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
];

const DL_PLACEMENTS: &[&str] = &[
    "assignment_selection",
    "ActivityAssetProcessor",
    "ActivityAssetProcessorContribution",
    "collaboration",
    "conference_selection",
    "course_assignments_menu",
    "editor_button",
    "homework_submission",
    "link_selection",
    "migration_selection",
    "module_index_menu_modal",
    "module_menu_modal",
    "resource_selection",
    "submission_type_selection",
];

pub(super) fn supported_message_type(placement: Option<&str>, message_type: Option<&str>) -> bool {
    let Some(mt) = message_type.filter(|s| !s.trim().is_empty()) else {
        return true;
    };
    let Some(pl) = placement.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    match mt {
        "LtiResourceLinkRequest" => RLR_PLACEMENTS.contains(&pl),
        "LtiDeepLinkingRequest" => DL_PLACEMENTS.contains(&pl),
        _ => false,
    }
}

/// `Lti::ResourcePlacement.supported_message_type?` on a placement hash's
/// raw values.
fn supported_message_type_value(placement: Option<&Value>, message_type: Option<&Value>) -> Result<bool, Fallback> {
    if is_blank(message_type) {
        return Ok(true);
    }
    if is_blank(placement) {
        return Ok(false);
    }
    let Some(pl) = placement.and_then(Value::as_str) else {
        // `placement.to_sym`
        let recv = match placement {
            Some(Value::Bool(true)) => "true".to_string(),
            Some(Value::Number(n)) if n.is_f64() => "an instance of Float".into(),
            Some(Value::Number(_)) => "an instance of Integer".into(),
            Some(Value::Array(_)) => "an instance of Array".into(),
            _ => "an instance of ActiveSupport::HashWithIndifferentAccess".into(),
        };
        return Err(Fallback::raised("NoMethodError", format!("undefined method 'to_sym' for {recv}")));
    };
    if !ALL_PLACEMENTS.contains(&pl) {
        return Ok(false);
    }
    // `PLACEMENTS_BY_MESSAGE_TYPE[message_type.to_s]`: only the two strings name a list
    let Some(mt) = message_type.and_then(Value::as_str) else {
        return Ok(false);
    };
    Ok(supported_message_type(Some(pl), Some(mt)))
}

/// JSON.parse (Oj compatibility mode). ActionDispatch and controller
/// parsing wrap the same syntax error in different exception classes.
pub(super) fn parse_json(body: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(body).map_err(|err| {
        if body.is_empty() {
            return "An empty string is not a valid JSON string.".into();
        }
        let source = String::from_utf8_lossy(body);
        let text = source.trim_start();
        let (kind, line, at) = if !text.starts_with(['{', '[', '"', '-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']) {
            ("Empty input", 1239, "")
        } else {
            let path = if text.starts_with('[') {
                "[0]"
            } else if let Some((key, _)) = text.rsplit_once(':') {
                key.trim_end()
                    .strip_suffix('"')
                    .and_then(|s| s.rsplit_once('"'))
                    .map_or("", |(_, s)| s)
            } else {
                ""
            };
            ("unexpected character", if err.is_eof() { 863 } else { 931 }, path)
        };
        format!(
            "{kind} (after {at}) at line {}, column {} [parse.c:{line}] in '{source}",
            err.line().max(1),
            if line == 1239 { 1 } else { err.column().max(1) }
        )
    })
}

pub(super) fn no_method(method: &str, v: &Value) -> Fallback {
    Fallback::raised(
        "NoMethodError",
        format!("undefined method '{method}' for {}", super::schema::receiver(v)),
    )
}

/// Ruby's `to_s` of a JSON value, as string interpolation prints it.
pub(super) fn ruby_to_s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Number(n) => crate::api::params::ruby_num_to_s(&n.to_string()),
        other => super::schema::ruby_s(other),
    }
}

/// The `scopes` column for `scopes`: NULL for none, else Psych's dump,
/// for a scope `all_scopes` lacks too.
pub(super) fn scopes_yaml(list: &[String]) -> Option<String> {
    scopes::dump(list).unwrap_or_else(|| {
        let seq = list.iter().cloned().map(canvas_core::yaml::Value::Str).collect();
        Some(canvas_core::yaml::encode(&canvas_core::yaml::Value::Array(seq)))
    })
}

/// `ActiveModel::Type::String#cast` of a JSON value assigned to a string
/// attribute: `nil` stays `nil`, `true`/`false` become `"t"`/`"f"`, the rest
/// `to_s`.
pub(super) fn ar_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Bool(true) => Some("t".into()),
        Value::Bool(false) => Some("f".into()),
        other => Some(ruby_to_s(other)),
    }
}

/// `raise ArgumentError, "Invalid overlay parameters: #{errors.to_json}"`.
fn invalid_overlay(errors: &[String]) -> Fallback {
    Fallback::raised("ArgumentError", format!("Invalid overlay parameters: {}", crate::api::json::escape_html_entities(&json!(errors).to_string())))
}

/// `raise Lti::ContextExternalToolErrors, tool.errors` (unrescued):
/// "Error creating ContextExternalTool: " and the errors' `full_messages`.
fn context_external_tool_errors(errs: &Map<String, Value>) -> Fallback {
    let mut full = Vec::new();
    if let Some(Value::Object(by_attr)) = errs.get("errors") {
        for (attr, list) in by_attr {
            for err in list.as_array().into_iter().flatten() {
                let message = err.get("message").and_then(Value::as_str).unwrap_or_default();
                full.push(format!("{} {message}", humanize(attr)));
            }
        }
    }
    Fallback::raised("Lti::ContextExternalToolErrors", format!("Error creating ContextExternalTool: {}", full.join(", ")))
}

/// `String#humanize` of an attribute name: `consumer_key` is "Consumer key".
fn humanize(attr: &str) -> String {
    let words = attr.trim_end_matches("_id").replace('_', " ");
    let mut c = words.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// A string-array attribute's cast of a JSON value: each element as a
/// string column casts it, a lone value as a one-element list.
fn string_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(|x| ar_string(x).unwrap_or_default()).collect(),
        Value::Null => Vec::new(),
        other => ar_string(other).into_iter().collect(),
    }
}

/// `ActiveModel::Type::Boolean#cast`: nil for nil or "", false for Rails'
/// false values, true for anything else.
fn ar_boolean(v: &Value) -> Option<bool> {
    match v {
        Value::Null => None,
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(!matches!(s.as_str(), "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF")),
        // `FALSE_VALUES.include?` compares with `==`: 0.0 is 0
        Value::Number(n) => Some(n.as_f64() != Some(0.0)),
        _ => Some(true),
    }
}

fn blank_str(s: &str) -> bool {
    s.chars().all(char::is_whitespace)
}

fn is_blank(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => true,
        Some(Value::String(s)) => blank_str(s),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        _ => false,
    }
}

fn value_to_boolean(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_i64() {
            Some(1) => Some(true),
            Some(0) => Some(false),
            _ => None,
        },
        Value::String(s) => match s.to_ascii_lowercase().as_str() {
            "true" | "1" | "t" | "yes" | "y" | "on" => Some(true),
            "false" | "0" | "f" | "no" | "n" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn ruby_integer_opt(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i)
            } else {
                n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)
            }
        }
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            // Ruby `Integer("08")` fails (octal); reject leading zeros unless "0" or signed "0"
            let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
            if unsigned.len() > 1 && unsigned.starts_with('0') {
                return None;
            }
            t.parse::<i64>().ok()
        }
        _ => None,
    }
}

pub(super) fn generate_api_key() -> String {
    const CHARS: &[u8] = b"2346789acefhkmnrtuvwxyzABCDEFGHJKLMNPQRTUVWXYZ";
    let limit = 256 - 256 % CHARS.len();
    let mut out = String::with_capacity(64);
    while out.len() < 64 {
        let mut b = [0u8; 64];
        getrandom::fill(&mut b).expect("OS randomness");
        for v in b.into_iter().map(usize::from).filter(|&v| v < limit).take(64 - out.len()) {
            out.push(char::from(CHARS[v % CHARS.len()]));
        }
    }
    out
}

/// `Hash#deep_sort_values` + `.compact` (for `Lti::Overlay#data=`).
fn normalize_overlay_data(data: &Map<String, Value>) -> Result<Map<String, Value>, Fallback> {
    fn sort_val(v: &Value) -> Result<Value, Fallback> {
        match v {
            Value::Object(m) => {
                let mut out = Map::new();
                for (k, x) in m {
                    out.insert(k.clone(), sort_val(x)?);
                }
                Ok(Value::Object(out))
            }
            Value::Array(a) => {
                if a.iter().all(Value::is_string) {
                    let mut strs: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_string).collect();
                    strs.sort();
                    Ok(Value::Array(strs.into_iter().map(Value::String).collect()))
                } else {
                    Ok(Value::Array(a.clone()))
                }
            }
            _ => Ok(v.clone()),
        }
    }
    let mut out = Map::new();
    for (k, v) in data {
        if !v.is_null() {
            out.insert(k.clone(), sort_val(v)?);
        }
    }
    Ok(out)
}

/// `Lti::Overlay.apply_to(overlay, internal_config)`.
pub(super) fn apply_overlay(
    overlay: Option<&Map<String, Value>>,
    mut config: Map<String, Value>,
) -> Result<Map<String, Value>, Fallback> {
    let Some(overlay) = overlay.filter(|o| !o.is_empty()) else {
        return Ok(config);
    };
    for k in ROOT_KEYS {
        if let Some(v) = overlay.get(*k) {
            config.insert((*k).to_string(), v.clone());
        }
    }
    if let Value::Object(ls) = config.entry("launch_settings").or_insert_with(|| Value::Object(Map::new())) {
        for k in LAUNCH_SETTINGS_KEYS {
            if let Some(v) = overlay.get(*k) {
                ls.insert((*k).to_string(), v.clone());
            }
        }
    }
    let disabled_scopes = overlay
        .get("disabled_scopes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Value::Array(scopes_arr) = config.entry("scopes").or_insert_with(|| Value::Array(Vec::new())) {
        scopes_arr.retain(|s| !disabled_scopes.contains(s));
        let mut seen: Vec<Value> = Vec::new();
        scopes_arr.retain(|s| {
            if seen.contains(s) {
                false
            } else {
                seen.push(s.clone());
                true
            }
        });
    }
    let placement_overlays = overlay.get("placements").and_then(Value::as_object);
    if let Value::Array(placements) = config.entry("placements").or_insert_with(|| Value::Array(Vec::new())) {
        for p in placements.iter_mut() {
            let Some(p) = p.as_object_mut() else { continue };
            let Some(name) = p.get("placement").and_then(Value::as_str).map(str::to_string) else { continue };
            if let Some(Value::Object(o)) = placement_overlays.and_then(|m| m.get(&name)) {
                p.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        if let Some(Value::Array(names)) = overlay.get("disabled_placements") {
            for name in names {
                if let Some(m) = placements.iter_mut().find_map(|p| match p {
                    Value::Object(m) if m.get("placement") == Some(name) => Some(m),
                    _ => None,
                }) {
                    m.insert("enabled".into(), Value::Bool(false));
                }
            }
        }
    }
    config.retain(|_, v| !v.is_null());
    Ok(config)
}

/// `Schemas::InternalLtiConfiguration.to_sorted(config)`.
fn to_sorted_internal(config: &Map<String, Value>) -> Result<Map<String, Value>, Fallback> {
    let mut c = config.clone();
    if let Some(Value::Array(a)) = c.get_mut("scopes") {
        let mut s: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_string).collect();
        s.sort();
        *a = s.into_iter().map(Value::String).collect();
    }
    if let Some(Value::Array(a)) = c.get_mut("redirect_uris") {
        let mut s: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_string).collect();
        s.sort();
        *a = s.into_iter().map(Value::String).collect();
    }
    if let Some(Value::Array(a)) = c.get_mut("placements") {
        let mut pairs: Vec<(String, Value)> = std::mem::take(a)
            .into_iter()
            .map(|v| {
                let k = v
                    .as_object()
                    .and_then(|m| m.get("placement"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                (k, v)
            })
            .collect();
        pairs.sort_by(|(k1, _), (k2, _)| k1.cmp(k2));
        *a = pairs.into_iter().map(|(_, v)| v).collect();
    }
    Ok(c)
}

fn slice_map(m: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|k| m.get(*k).map(|v| ((*k).to_string(), v.clone())))
        .collect()
}

// ============================================================================
// ToolConfiguration cleaner + validator
// ============================================================================

#[derive(Clone, Debug)]
struct PreparedToolConfig {
    title: Option<String>,
    description: Option<String>,
    domain: Option<String>,
    tool_id: Option<String>,
    privacy_level: String,
    target_link_uri: Option<String>,
    oidc_initiation_url: Option<String>,
    oidc_initiation_urls: Value,
    public_jwk_url: Option<String>,
    public_jwk: Option<Value>,
    custom_fields: Value,
    scopes: Vec<String>,
    redirect_uris: Vec<String>,
    launch_settings: Map<String, Value>,
    placements: Vec<Value>,
    // Values that cannot be represented by the typed columns still
    // participate in internal_configuration schema validation.
    invalid_shapes: Map<String, Value>,
}

impl PreparedToolConfig {
    fn from_existing(c: &ToolConfigFull) -> Result<Self, Fallback> {
        let parse_val = |s: &str, default: Value| serde_json::from_str::<Value>(s).unwrap_or(default);
        let ls = match parse_val(&c.launch_settings, json!({})) {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        let placements = match parse_val(&c.placements, json!([])) {
            Value::Array(a) => a,
            _ => Vec::new(),
        };
        let public_jwk = c.public_jwk.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok());
        Ok(Self {
            title: c.title.clone(),
            description: c.description.clone(),
            domain: c.domain.clone(),
            tool_id: c.tool_id.clone(),
            privacy_level: c.privacy_level.clone().unwrap_or_else(|| DEFAULT_PRIVACY_LEVEL.into()),
            target_link_uri: c.target_link_uri.clone(),
            oidc_initiation_url: c.oidc_initiation_url.clone(),
            oidc_initiation_urls: parse_val(&c.oidc_initiation_urls, json!({})),
            public_jwk_url: c.public_jwk_url.clone(),
            public_jwk,
            custom_fields: parse_val(&c.custom_fields, json!({})),
            scopes: c.scopes.clone(),
            redirect_uris: c.redirect_uris.clone(),
            launch_settings: ls,
            placements,
            invalid_shapes: Map::new(),
        })
    }

    fn empty() -> Self {
        Self {
            title: None,
            description: None,
            domain: None,
            tool_id: None,
            privacy_level: DEFAULT_PRIVACY_LEVEL.into(),
            target_link_uri: None,
            oidc_initiation_url: None,
            oidc_initiation_urls: Value::Object(Map::new()),
            public_jwk_url: None,
            public_jwk: None,
            custom_fields: Value::Object(Map::new()),
            scopes: Vec::new(),
            redirect_uris: Vec::new(),
            launch_settings: Map::new(),
            placements: Vec::new(),
            invalid_shapes: Map::new(),
        }
    }

    fn apply_patch(&mut self, patch: &Map<String, Value>) -> Result<(), Fallback> {
        // ActiveModel casts the elements of PostgreSQL string arrays.
        // Leave nested arrays and nil elements intact for the schema.
        for (key, column) in [("scopes", &mut self.scopes), ("redirect_uris", &mut self.redirect_uris)] {
            let Some(value) = patch.get(key) else { continue };
            self.invalid_shapes.shift_remove(key);
            match value {
                Value::Null => column.clear(),
                Value::Array(values) => {
                    *column = values.iter().filter_map(ar_string).collect();
                    if values.iter().any(|x| x.is_null() || x.is_array()) {
                        self.invalid_shapes.insert(
                            key.into(),
                            Value::Array(
                                values
                                    .iter()
                                    .map(|v| if v.is_array() { v.clone() } else { json!(ar_string(v)) })
                                    .collect(),
                            ),
                        );
                    }
                }
                other => {
                    self.invalid_shapes.insert(key.into(), other.clone());
                }
            }
        }
        if let Some(v) = patch.get("title") {
            self.title = ar_string(v);
        }
        if let Some(v) = patch.get("description") {
            self.description = ar_string(v);
        }
        if let Some(v) = patch.get("domain") {
            self.domain = ar_string(v);
        }
        if let Some(v) = patch.get("tool_id") {
            self.tool_id = ar_string(v);
        }
        if let Some(v) = patch.get("privacy_level") {
            self.privacy_level = ar_string(v).unwrap_or_default();
        }
        if let Some(v) = patch.get("target_link_uri") {
            self.target_link_uri = ar_string(v);
        }
        if let Some(v) = patch.get("oidc_initiation_url") {
            self.oidc_initiation_url = ar_string(v);
        }
        if let Some(v) = patch.get("oidc_initiation_urls") {
            if v.is_null() {
                self.oidc_initiation_urls = Value::Object(Map::new());
            } else {
                self.oidc_initiation_urls = v.clone();
            }
        }
        if let Some(v) = patch.get("public_jwk_url") {
            self.public_jwk_url = ar_string(v);
        }
        if let Some(v) = patch.get("public_jwk") {
            self.public_jwk = if v.is_null() { None } else { Some(v.clone()) };
        }
        if let Some(v) = patch.get("custom_fields") {
            if v.is_null() {
                self.custom_fields = Value::Object(Map::new());
            } else {
                self.custom_fields = v.clone();
            }
        }
        if let Some(v) = patch.get("launch_settings") {
            match v {
                Value::Null => self.launch_settings = Map::new(),
                Value::Object(m) => self.launch_settings = m.clone(),
                Value::Array(a) => {
                    let mut kept = Vec::new();
                    for item in a {
                        let Some(key) = item.as_str() else {
                            return Err(no_method("to_sym", item));
                        };
                        if !ALL_PLACEMENTS.contains(&key) {
                            kept.push(item.clone());
                        }
                    }
                    self.invalid_shapes.insert("launch_settings".into(), Value::Array(kept));
                }
                _ => return Err(no_method("delete_if", v)),
            }
        }
        if let Some(v) = patch.get("placements") {
            match v {
                Value::Null => self.placements = Vec::new(),
                Value::Array(a) => self.placements = a.clone(),
                Value::Object(m) if m.is_empty() => {
                    self.invalid_shapes.insert("placements".into(), v.clone());
                }
                Value::Object(_) => {
                    return Err(Fallback::raised(
                        "TypeError",
                        "no implicit conversion of String into Integer".into(),
                    ));
                }
                _ => return Err(no_method("each", v)),
            }
        }
        Ok(())
    }

    /// `Lti::ToolConfiguration` `create!`/`save!`: its `before_validation`
    /// cleaners, then its validations in Rails' order. `Ok(Err(..))` is the
    /// `RecordInvalid` it raises.
    fn clean_and_validate(&mut self) -> Result<Result<(), Invalid>, Fallback> {
        // 1. before_validation :set_redirect_uris (`[nil]` without a target_link_uri,
        // which the schema then refuses)
        let mut nil_redirect = false;
        if self.redirect_uris.is_empty() {
            match &self.target_link_uri {
                Some(t) => self.redirect_uris = vec![t.clone()],
                None => nil_redirect = true,
            }
        }
        // 2. before_validation :remove_placements_from_launch_settings
        self.launch_settings.retain(|k, _| !ALL_PLACEMENTS.contains(&k.as_str()));

        // 3. before_validation Lti::ToolConfigurationCleaner
        clean_dimensions(&mut self.launch_settings);
        clean_custom_fields(&mut self.custom_fields);
        if self.target_link_uri.as_deref().is_none_or(blank_str) {
            if let Some(u) = self.placements.iter().find_map(|p| {
                p.as_object()
                    .and_then(|m| m.get("target_link_uri"))
                    .and_then(Value::as_str)
                    .filter(|s| !blank_str(s))
                    .map(str::to_string)
            }) {
                self.target_link_uri = Some(u);
            }
        }
        if !matches!(&self.public_jwk, Some(Value::Object(m)) if !m.is_empty()) {
            if is_blank(self.public_jwk.as_ref()) {
                self.public_jwk = None;
            }
        }
        if !PRIVACY_LEVELS.contains(&self.privacy_level.as_str()) {
            self.privacy_level = DEFAULT_PRIVACY_LEVEL.into();
        }
        for pl in &mut self.placements {
            if let Value::Object(m) = pl {
                clean_bool_field(m, "enabled");
                clean_bool_field(m, "use_tray");
                if let Some(wt) = m.get("windowTarget") {
                    if wt.as_str() != Some("_blank") {
                        m.shift_remove("windowTarget");
                    }
                }
                clean_dimensions(m);
                if let Some(def) = m.get("default") {
                    if !matches!(def.as_str(), Some("enabled" | "disabled")) {
                        m.insert("default".into(), Value::String("enabled".into()));
                    }
                }
                if m.get("visibility").and_then(Value::as_str) == Some("admin") {
                    m.insert("visibility".into(), Value::String("admins".into()));
                }
                if let Some(cf) = m.get_mut("custom_fields") {
                    clean_custom_fields(cf);
                }
            }
        }

        // 4. validate_configuration
        let mut errors = Vec::new();
        let has_jwk = !is_blank(self.public_jwk.as_ref());
        let has_jwk_url = self.public_jwk_url.as_deref().is_some_and(|s| !blank_str(s));
        if !has_jwk && !has_jwk_url {
            errors.push(added("lti_key", "tool configuration must have public jwk or public jwk url"));
        }
        if let Some(jwk) = self.public_jwk.as_ref().filter(|_| has_jwk) {
            for err in Schema::PublicJwk.simple_validation_errors(jwk) {
                errors.push(added("configuration", &err));
            }
        }
        let mut compacted = self.internal_lti_configuration();
        if nil_redirect {
            compacted.insert("redirect_uris".into(), json!([null]));
        }
        compacted.retain(|_, v| !v.is_null());
        for err in Schema::InternalLtiConfiguration.simple_validation_errors(&Value::Object(compacted)) {
            errors.push(added("configuration", &err));
        }
        // validate_placements
        for pl in &self.placements {
            let (name, mt) = match pl {
                Value::Object(m) => (m.get("placement").cloned(), m.get("message_type").cloned()),
                // `String#[]`: the key itself when the string contains it
                Value::String(t) => {
                    let sub = |k: &str| t.contains(k).then(|| Value::String(k.to_string()));
                    (sub("placement"), sub("message_type"))
                }
                Value::Null => return Err(Fallback::nil_method("[]")),
                Value::Bool(b) => {
                    return Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for {b}")));
                }
                Value::Number(n) if n.is_f64() => {
                    return Err(Fallback::raised("NoMethodError", "undefined method '[]' for an instance of Float".into()));
                }
                Value::Number(_) | Value::Array(_) => {
                    return Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()));
                }
            };
            if !supported_message_type_value(name.as_ref(), mt.as_ref())? {
                let s = |v: Option<&Value>| v.map_or(String::new(), ruby_to_s);
                errors.push(added(
                    "placements",
                    &format!("Placement {} does not support message type {}", s(name.as_ref()), s(mt.as_ref())),
                ));
            }
        }
        // validate_oidc_initiation_urls: the first url `validate_url`
        // raises on stops the loop
        if let Value::Object(urls) = &self.oidc_initiation_urls {
            for v in urls.values() {
                match v {
                    Value::String(u) => {
                        if url_any_scheme(u)?.is_none() {
                            errors.push(added("configuration", "oidc_initiation_urls must be valid urls"));
                            break;
                        }
                    }
                    _ => errors.push(added("configuration", "oidc_initiation_urls must be strings")),
                }
            }
        }
        Ok(if errors.is_empty() { Ok(()) } else { Err(Invalid(errors)) })
    }

    fn internal_lti_configuration(&self) -> Map<String, Value> {
        let opt = |s: &Option<String>| s.as_deref().map_or(Value::Null, |x| Value::String(x.to_string()));
        let mut h = Map::new();
        h.insert("title".into(), opt(&self.title));
        h.insert("description".into(), opt(&self.description));
        h.insert("domain".into(), opt(&self.domain));
        h.insert("tool_id".into(), opt(&self.tool_id));
        h.insert("privacy_level".into(), Value::String(self.privacy_level.clone()));
        h.insert("target_link_uri".into(), opt(&self.target_link_uri));
        h.insert("oidc_initiation_url".into(), opt(&self.oidc_initiation_url));
        h.insert("oidc_initiation_urls".into(), self.oidc_initiation_urls.clone());
        h.insert("public_jwk_url".into(), opt(&self.public_jwk_url));
        h.insert("public_jwk".into(), self.public_jwk.clone().unwrap_or(Value::Null));
        h.insert("custom_fields".into(), self.custom_fields.clone());
        h.insert("scopes".into(), json!(self.scopes));
        h.insert("redirect_uris".into(), json!(self.redirect_uris));
        h.insert("launch_settings".into(), Value::Object(self.launch_settings.clone()));
        h.insert("placements".into(), Value::Array(self.placements.clone()));
        h.extend(self.invalid_shapes.clone());
        h
    }

    fn to_write<'a>(
        &'a self,
        developer_key_id: Option<i64>,
        lti_registration_id: i64,
        unified_tool_id: Option<&'a str>,
        oidc_urls_s: &'a str,
        public_jwk_s: Option<&'a str>,
        custom_fields_s: &'a str,
        launch_settings_s: &'a str,
        placements_s: &'a str,
    ) -> ToolConfigWrite<'a> {
        ToolConfigWrite {
            developer_key_id,
            lti_registration_id,
            unified_tool_id,
            title: self.title.as_deref(),
            description: self.description.as_deref(),
            domain: self.domain.as_deref(),
            tool_id: self.tool_id.as_deref(),
            privacy_level: Some(&self.privacy_level),
            target_link_uri: self.target_link_uri.as_deref(),
            oidc_initiation_url: self.oidc_initiation_url.as_deref(),
            oidc_initiation_urls: oidc_urls_s,
            public_jwk_url: self.public_jwk_url.as_deref(),
            public_jwk: public_jwk_s,
            custom_fields: custom_fields_s,
            scopes: &self.scopes,
            redirect_uris: &self.redirect_uris,
            launch_settings: launch_settings_s,
            placements: placements_s,
        }
    }
}

fn clean_dimensions(m: &mut Map<String, Value>) {
    for field in ["selection_height", "selection_width", "launch_height", "launch_width"] {
        if let Some(v) = m.get(field) {
            if let Some(n) = ruby_integer_opt(v) {
                m.insert(field.into(), json!(n));
            }
        }
    }
}

fn clean_custom_fields(cf: &mut Value) {
    let Value::Object(m) = cf else { return };
    for v in m.values_mut() {
        match v {
            Value::String(_) | Value::Null => {}
            Value::Bool(b) => *v = Value::String(b.to_string()),
            Value::Number(n) => *v = Value::String(n.to_string()),
            ref other => *v = Value::String(other.to_string()),
        }
    }
}

fn clean_bool_field(m: &mut Map<String, Value>, field: &str) {
    if let Some(v) = m.get(field) {
        if let Some(b) = value_to_boolean(v) {
            m.insert(field.into(), Value::Bool(b));
        }
    }
}

// ============================================================================
// DeveloperKey normalization & validation
// ============================================================================

pub(super) struct PreparedDevKey {
    pub name: Option<String>,
    pub icon_url: Option<String>,
    pub email: Option<String>,
    pub notes: Option<String>,
    pub test_cluster_only: bool,
    pub client_credentials_audience: Option<String>,
    pub oidc_initiation_url: Option<String>,
    pub public_jwk: Option<String>,
    pub public_jwk_url: Option<String>,
    pub redirect_uris: Vec<String>,
    pub scopes_vec: Vec<String>,
    pub scopes_yaml: Option<String>,
    pub require_scopes: bool,
}

impl PreparedDevKey {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_new(
        name: Option<String>,
        icon_url: Option<String>,
        email: Option<String>,
        notes: Option<String>,
        test_cluster_only: bool,
        client_credentials_audience: Option<String>,
        oidc_initiation_url: Option<String>,
        public_jwk: Option<Value>,
        public_jwk_url: Option<String>,
        redirect_uris: Vec<String>,
        scopes_in: Vec<String>,
    ) -> Result<Result<Self, Invalid>, Fallback> {
        let mut p = match validate_and_prepare_dk(
            name,
            icon_url,
            oidc_initiation_url,
            public_jwk,
            public_jwk_url,
            redirect_uris,
            scopes_in,
            false,
            None,
            true,
        )? {
            Ok(p) => p,
            Err(invalid) => return Ok(Err(invalid)),
        };
        p.email = email;
        p.notes = notes;
        p.test_cluster_only = test_cluster_only;
        p.client_credentials_audience = client_credentials_audience;
        Ok(Ok(p))
    }
}

fn dedup_strings(list: Vec<String>) -> Vec<String> {
    let mut seen = Vec::with_capacity(list.len());
    for s in list {
        if !seen.contains(&s) {
            seen.push(s);
        }
    }
    seen
}

/// `CanvasHttp.validate_url(value, allowed_schemes: nil)`: the value
/// `validates_as_url` writes back, or `None` where it adds an error.
fn url_any_scheme(v: &str) -> Result<Option<String>, Fallback> {
    match crate::ruby_uri::validate_url_any_scheme(v) {
        crate::ruby_uri::Checked::Valid(v) => Ok(Some(v)),
        crate::ruby_uri::Checked::Invalid | crate::ruby_uri::Checked::Unported(_) => Ok(None),
    }
}

/// `DeveloperKey.create!`/`save!` for an LTI key: its `before_validation`
/// normalizers and validations in Rails' order. `Ok(Err(..))` is the
/// `RecordInvalid` it raises.
#[allow(clippy::too_many_arguments)]
fn validate_and_prepare_dk(
    name: Option<String>,
    icon_url: Option<String>,
    oidc_initiation_url: Option<String>,
    public_jwk: Option<Value>,
    public_jwk_url: Option<String>,
    redirect_uris: Vec<String>,
    scopes_in: Vec<String>,
    existing_require_scopes: bool,
    existing_scopes: Option<(&[String], Option<&str>)>,
    is_lti_key: bool,
) -> Result<Result<PreparedDevKey, Invalid>, Fallback> {
    let mut errors = Vec::new();
    // before_validation: normalize_public_jwk_url, normalize_scopes,
    // validate_scopes!, normalize_public_jwk
    let public_jwk_url = public_jwk_url.filter(|s| !blank_str(s));
    let scopes_vec = dedup_strings(scopes_in);
    let unknown: Vec<&str> = scopes_vec.iter().map(String::as_str).filter(|s| !scopes::known(s)).collect();
    if !unknown.is_empty() {
        errors.push(added("scopes", &format!("cannot contain {}", unknown.join(", "))));
    }
    let public_jwk = public_jwk.filter(|v| !is_blank(Some(v)));
    // validates_as_url :redirect_uri, :oidc_initiation_url, :public_jwk_url (allow_nil)
    let oidc_initiation_url = match oidc_initiation_url {
        None => None,
        Some(u) => url_any_scheme(&u)?.or_else(|| {
            errors.push(added("oidc_initiation_url", "is not a valid URL"));
            Some(u)
        }),
    };
    let public_jwk_url = match public_jwk_url {
        None => None,
        Some(u) => url_any_scheme(&u)?.or_else(|| {
            errors.push(added("public_jwk_url", "is not a valid URL"));
            Some(u)
        }),
    };
    // validate_redirect_uris: the first value `validate_url` raises on
    // stops the map
    let mut checked = Vec::with_capacity(redirect_uris.len());
    for u in &redirect_uris {
        match url_any_scheme(u)? {
            Some(v) => checked.push(v),
            None => break,
        }
    }
    let redirect_uris = if checked.len() < redirect_uris.len() {
        errors.push(added("redirect_uris", "is not a valid URI"));
        redirect_uris
    } else {
        if checked.iter().any(|u| u.chars().count() > 4096) {
            errors.push(added("redirect_uris", "a redirect_uri is too long"));
        }
        checked
    };
    if let Some(jwk) = &public_jwk {
        for err in Schema::PublicJwk.simple_validation_errors(jwk) {
            errors.push(added("public_jwk", &err));
        }
    }
    if is_lti_key && public_jwk.is_none() && public_jwk_url.is_none() {
        errors.push(added("lti_key", "developer key must have public jwk or public jwk url"));
    }
    if !errors.is_empty() {
        return Ok(Err(Invalid(errors)));
    }
    // before_save :nullify_empty_icon_url
    let icon_url = icon_url.filter(|s| !blank_str(s));
    let require_scopes = existing_require_scopes || public_jwk.is_some() || public_jwk_url.is_some();
    let scopes_yaml = match existing_scopes {
        Some((old_vec, old_yaml)) if old_vec == scopes_vec.as_slice() => old_yaml.map(str::to_string),
        _ => scopes_yaml(&scopes_vec),
    };
    let public_jwk_str = public_jwk.map(|v| v.to_string());
    Ok(Ok(PreparedDevKey {
        name,
        icon_url,
        email: None,
        notes: None,
        test_cluster_only: false,
        client_credentials_audience: None,
        oidc_initiation_url,
        public_jwk: public_jwk_str,
        public_jwk_url,
        redirect_uris,
        scopes_vec,
        scopes_yaml,
        require_scopes,
    }))
}

pub(super) fn dk_manage_job(
    dk_id: i64,
    dk_account_id: Option<i64>,
    method: &str,
    affected_account_id: Option<i64>,
    site_admin: i64,
    now: NaiveDateTime,
    shard: i64,
) -> (RubyJob, RubyOptions) {
    let owner_global = dk_account_id.map(|id| if id >= IDS_PER_SHARD { id } else { shard * IDS_PER_SHARD + id });
    let shard_opt = rjob::shard_id_from_default(shard);
    let ts = now.and_utc().timestamp();
    match affected_account_id {
        None => rjob::developer_key_manage_external_tools_multi_shard(dk_id, owner_global, method, None, ts, shard_opt),
        Some(a) if a == site_admin => {
            rjob::developer_key_manage_external_tools_multi_shard(dk_id, owner_global, method, Some(a), ts, shard_opt)
        }
        Some(a) => rjob::developer_key_manage_external_tools(dk_id, owner_global, method, a, ts, shard_opt),
    }
}

// ============================================================================
// Registration validation
// ============================================================================

/// `Lti::Registration` validations, in Rails' order: the length checks
/// (`name`, `admin_nickname`, `vendor`, then `description` when present),
/// then `name` presence. The account is always a root account here.
fn validate_registration_fields(
    name: Option<&str>,
    admin_nickname: Option<&str>,
    vendor: Option<&str>,
    description: Option<&str>,
) -> Result<(), Invalid> {
    let mut errors = Vec::new();
    let mut too_long = |attr: &'static str, v: Option<&str>, max: usize, shown: &str| {
        if v.is_some_and(|s| s.chars().count() > max) {
            errors.push((attr, format!("is too long (maximum is {shown} characters)"), "too_long".to_string()));
        }
    };
    too_long("name", name, 255, "255");
    too_long("admin_nickname", admin_nickname, 255, "255");
    too_long("vendor", vendor, 255, "255");
    too_long("description", description.filter(|s| !blank_str(s)), 2048, "2,048");
    if name.is_none_or(blank_str) {
        errors.push(("name", "can't be blank".to_string(), "blank".to_string()));
    }
    if errors.is_empty() { Ok(()) } else { Err(Invalid(errors)) }
}

// ============================================================================
// ContextExternalTool importer + Lti::Registration#new_external_tool
// ============================================================================

#[derive(Clone, Debug)]
pub(super) enum DeployContext {
    Account { id: i64, root_account_id: i64 },
    Course { id: i64, account_id: i64, root_account_id: i64 },
}

impl DeployContext {
    fn context_type(&self) -> &'static str {
        match self {
            DeployContext::Account { .. } => "Account",
            DeployContext::Course { .. } => "Course",
        }
    }
    fn context_id(&self) -> i64 {
        match self {
            DeployContext::Account { id, .. } => *id,
            DeployContext::Course { id, .. } => *id,
        }
    }
    fn root_account_id(&self) -> i64 {
        match self {
            DeployContext::Account { root_account_id, .. } => *root_account_id,
            DeployContext::Course { root_account_id, .. } => *root_account_id,
        }
    }
    fn account_id(&self) -> Option<i64> {
        match self {
            DeployContext::Account { id, .. } => Some(*id),
            DeployContext::Course { .. } => None,
        }
    }
    fn course_id(&self) -> Option<i64> {
        match self {
            DeployContext::Account { .. } => None,
            DeployContext::Course { id, .. } => Some(*id),
        }
    }
}

pub(super) struct PreparedDeployment {
    pub ctx: DeployContext,
    pub name: String,
    pub description: Option<String>,
    pub tool_id: Option<String>,
    pub url: Option<String>,
    pub domain: Option<String>,
    pub workflow_state: String,
    pub settings_yaml: String,
    pub not_selectable: bool,
    pub raw_identity_hash: String,
    pub unified_tool_id: Option<String>,
    pub developer_key_id: Option<i64>,
    pub registration_id: i64,
    pub app_id: Option<i64>,
    pub placements: Vec<String>,
    pub available: bool,
    pub control_path: String,
    pub uses_cached_placements: bool,
}

pub(super) fn normalize_sizes_in_map(m: &mut Map<String, Value>) -> Result<(), Fallback> {
    for k in ["selection_width", "selection_height"] {
        if let Some(v) = m.get(k) {
            if !matches!(v, Value::Null | Value::Bool(false)) {
                let n = match v {
                    Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)).unwrap_or(0),
                    Value::String(s) => crate::api::paginate::ruby_to_i(s),
                    _ => return Err(no_method("to_i", v)),
                };
                m.insert(k.into(), json!(n));
            }
        }
    }
    Ok(())
}

fn set_extension_setting(
    settings: &mut Map<String, Value>,
    pl_type: &str,
    val: Value,
    not_selectable: &mut bool,
) -> Result<(), Fallback> {
    let Value::Object(mut hash) = val else {
        settings.shift_remove(pl_type);
        if let Some(Value::Object(inact)) = settings.get_mut("inactive_placements") {
            inact.shift_remove(pl_type);
        }
        return Ok(());
    };
    if let Some(en) = hash.get("enabled") {
        if !matches!(en, Value::Null | Value::Bool(false)) {
            if let Some(b) = value_to_boolean(en) {
                hash.insert("enabled".into(), Value::Bool(b));
            }
        }
    }
    let allowed = extension_keys_for_placement(pl_type);
    let mut target = match settings.get(pl_type) {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    for key in allowed {
        if let Some(v) = hash.get(key) {
            if key == "visibility" {
                let ok = v.is_null() || matches!(v.as_str(), Some("members" | "admins" | "public"));
                if !ok {
                    continue;
                }
            }
            target.insert(key.to_string(), v.clone());
        }
    }
    let deactivated = target.get("enabled").is_some_and(|v| matches!(v, Value::Null | Value::Bool(false)));
    if deactivated {
        if pl_type == "resource_selection" {
            *not_selectable = true;
        }
        let inact = settings
            .entry("inactive_placements")
            .or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(inact_map) = inact else {
            return Err(no_method("[]", inact));
        };
        let entry = inact_map.entry(pl_type.to_string()).or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(entry_map) = entry else {
            return Err(no_method("merge!", entry));
        };
        for (k, v) in target {
            entry_map.insert(k, v);
        }
        settings.shift_remove(pl_type);
        return Ok(());
    }
    settings.insert(pl_type.to_string(), Value::Object(target));
    Ok(())
}

/// Prepare a `ContextExternalTool` + primary `Lti::ContextControl` from a
/// registration's effective configuration (no DB writes yet).
#[allow(clippy::too_many_arguments)]
pub(super) async fn prepare_new_external_tool(
    e: &Env<'_>,
    reg_id: i64,
    reg_account_id: i64,
    developer_key_id: Option<i64>,
    privacy_level: &str,
    unified_tool_id: Option<&str>,
    disabled_placements: &[String],
    overlaid_config: &Map<String, Value>,
    ctx: DeployContext,
    available: Option<bool>,
    enabled: bool,
) -> Result<Result<PreparedDeployment, Map<String, Value>>, Fallback> {
    let root_id = ctx.root_account_id();
    let app_id = resolve_app_id(e, reg_id, reg_account_id, root_id).await?;
    prepare_new_external_tool_with_app(
        e.pool,
        reg_id,
        app_id,
        developer_key_id,
        privacy_level,
        unified_tool_id,
        disabled_placements,
        overlaid_config,
        ctx,
        available,
        enabled,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn prepare_new_external_tool_with_app(
    pool: &PgPool,
    reg_id: i64,
    app_id: Option<i64>,
    developer_key_id: Option<i64>,
    privacy_level: &str,
    unified_tool_id: Option<&str>,
    disabled_placements: &[String],
    overlaid_config: &Map<String, Value>,
    ctx: DeployContext,
    available: Option<bool>,
    enabled: bool,
) -> Result<Result<PreparedDeployment, Map<String, Value>>, Fallback> {
    // 1. Apply registration_level_disabled_placements
    let mut base = overlaid_config.clone();
    if !disabled_placements.is_empty() {
        if let Some(Value::Array(pls)) = base.get_mut("placements") {
            for p in pls.iter_mut() {
                if let Value::Object(m) = p {
                    if m.get("placement").and_then(Value::as_str).is_some_and(|n| disabled_placements.iter().any(|d| d == n)) {
                        m.insert("enabled".into(), Value::Bool(false));
                    }
                }
            }
        }
    }

    // 2. to_deployment_configuration + create_tool_settings
    let mut settings = match base.get("launch_settings") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let placements_val = base.get("placements").cloned();
    if let Some(ref pls) = placements_val {
        settings.insert("placements".into(), pls.clone());
        if let Value::Array(arr) = pls {
            for p in arr {
                if let Some(name) = p.get("placement").and_then(Value::as_str) {
                    settings.insert(name.to_string(), p.clone());
                }
            }
        }
    }
    normalize_sizes_in_map(&mut settings)?;
    for pl in ALL_PLACEMENTS {
        if let Some(Value::Object(m)) = settings.get_mut(*pl) {
            normalize_sizes_in_map(m)?;
        }
    }
    if let Some(urls @ Value::Object(_)) = base.get("oidc_initiation_urls") {
        settings.insert("oidc_initiation_urls".into(), urls.clone());
    }

    // 3. set_extension_setting for each placement present in settings
    let mut not_selectable = false;
    for pl in ALL_PLACEMENTS {
        if let Some(val) = settings.get(*pl).cloned() {
            set_extension_setting(&mut settings, pl, val, &mut not_selectable)?;
        }
    }

    // 4. Merge hash[:custom_fields] into settings[:custom_fields]
    if let Some(Value::Object(cf)) = base.get("custom_fields") {
        let entry = settings
            .entry("custom_fields")
            .or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(dst) = entry else {
            return Err(no_method("merge!", entry));
        };
        for (k, v) in cf {
            dst.insert(k.clone(), v.clone());
        }
    }

    // 5. Extract tool fields + infer_defaults
    let name = base.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
    let description = base.get("description").and_then(Value::as_str).map(str::to_string);
    let tool_id = base.get("tool_id").and_then(Value::as_str).map(str::to_string);
    let url = base
        .get("target_link_uri")
        .and_then(Value::as_str)
        .filter(|s| !blank_str(s))
        .map(str::to_string);
    let domain = base
        .get("domain")
        .and_then(Value::as_str)
        .filter(|s| !blank_str(s))
        .map(str::to_string);
    let workflow_state = if enabled {
        privacy_level.to_string()
    } else {
        "disabled".to_string()
    };

    // infer_defaults: normalize_sizes! again and prune placements without enabled or url
    normalize_sizes_in_map(&mut settings)?;
    for pl in ALL_PLACEMENTS {
        if let Some(Value::Object(m)) = settings.get_mut(*pl) {
            normalize_sizes_in_map(m)?;
        }
    }
    let has_top_url = url.is_some()
        || settings.get("url").is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));
    for pl in ALL_PLACEMENTS {
        if let Some(Value::Object(m)) = settings.get(*pl) {
            let has_enabled = m.contains_key("enabled");
            let has_pl_url = m.get("url").is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));
            if !has_enabled && !has_pl_url && !has_top_url {
                settings.shift_remove(*pl);
            }
        }
    }
    let kept_placements: Vec<String> = ALL_PLACEMENTS
        .iter()
        .filter(|pl| settings.get(**pl).is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false))))
        .map(|pl| (*pl).to_string())
        .collect();
    let uses_cached_placements = kept_placements
        .iter()
        .any(|p| matches!(p.as_str(), "user_navigation" | "course_navigation" | "account_navigation"));

    // 6. Validate ContextExternalTool
    let errs = super::external_tools::validate_tool(
        &name,
        "fake",
        "fake",
        url.as_deref(),
        domain.as_deref(),
        &settings,
    );
    if !errs.is_empty() {
        return Ok(Err(errs));
    }

    // 8. Control path (`Account.account_chain_ids`)
    let chain_account_id = match ctx {
        DeployContext::Account { id, .. } => id,
        DeployContext::Course { account_id, .. } => account_id,
    };
    let chain = db::account_chain(pool, chain_account_id).await?;
    let mut path: String = chain.iter().rev().map(|a| format!("a{}.", a.id)).collect();
    if let DeployContext::Course { id, .. } = ctx {
        path.push_str(&format!("c{id}."));
    }

    let raw_identity_hash = calculate_identity_hash(
        &name,
        ctx.context_id(),
        ctx.context_type(),
        domain.as_deref(),
        url.as_deref(),
        "fake",
        "fake",
        description.as_deref(),
        &workflow_state,
        &settings,
    );
    let settings_yaml = dump_settings(&settings);

    Ok(Ok(PreparedDeployment {
        ctx,
        name,
        description,
        tool_id,
        url,
        domain,
        workflow_state,
        settings_yaml,
        not_selectable,
        raw_identity_hash,
        unified_tool_id: unified_tool_id.map(str::to_string),
        developer_key_id,
        registration_id: reg_id,
        app_id,
        placements: kept_placements,
        available: available.unwrap_or(true),
        control_path: path,
        uses_cached_placements,
    }))
}

/// Registration#local_copy_for includes deleted copies, unlike sync_app_id.
pub(super) async fn local_copy_for(e: &Env<'_>, reg_id: i64, owner: i64, account: i64, templates: bool) -> Result<Option<i64>, Fallback> {
    if owner == account {
        return Ok(Some(reg_id));
    }
    let copy = reg_rows::local_copy(e.pool, reg_id, account).await?;
    if copy.is_none() && templates {
        return Err(Fallback::raised("Lti::LocalAppNotFound", "Lti::LocalAppNotFound".into()));
    }
    Ok(copy.map(|(id, _)| id))
}

/// Without templates, local_copy_for captures a string and returns nil.
/// Defer the report until the caller has finished all pre-write checks.
pub(super) async fn report_missing_copy(e: &Env<'_>, reg_id: i64, account: i64) -> Result<(), Fallback> {
    use canvas_core::yaml::{self, Value as Y};
    let ctx = &e.call.ctx;
    let rc = ctx.request_context.as_ref();
    let s = |v: &str| Y::Str(v.into());
    let data = yaml::encode(&Y::Hash(vec![
        (s("inst.team"), s("unknown")),
        (s("type"), s("Lti::LocalAppNotFound")),
        (s("request_id"), rc.map_or(Y::Nil, |r| Y::Str(r.id()))),
        (s("session_id"), rc.and_then(|r| r.log_session_id()).map_or(Y::Nil, Y::Str)),
        (s("meta_headers"), rc.map_or(Y::Nil, |r| Y::Str(r.meta()))),
        (s("hostname"), s(std::env::var("HOSTNAME").as_deref().unwrap_or_default())),
        (s("pid"), Y::Int(std::process::id().into())),
    ]));
    let global = |id| if id < IDS_PER_SHARD { e.shard * IDS_PER_SHARD + id } else { id };
    let category = format!(
        "No local copy found for registration {} on account {}",
        global(reg_id),
        global(account)
    );
    reg_rows::report_missing_copy(
        e.pool,
        &category,
        &crate::api::error_report::unknown_email(),
        &data,
        ctx.clock.now_naive(),
    )
    .await
    .map_err(Fallback::after_write)
}

/// `sync_app_id`: local copy id when a Site Admin registration is referenced in
/// a non-Site-Admin root account; else `Some(reg_id)`.
pub(super) async fn resolve_app_id(
    e: &Env<'_>,
    reg_id: i64,
    reg_account_id: i64,
    root_account_id: i64,
) -> Result<Option<i64>, Fallback> {
    install_app_id(e.pool, e.site_admin, reg_id, reg_account_id, root_account_id,
        e.account_flag(root_account_id, "lti_registrations_templates")).await
}

pub(super) async fn install_app_id(
    pool: &PgPool,
    site_admin: i64,
    reg_id: i64,
    reg_account_id: i64,
    root_account_id: i64,
    templates: impl std::future::Future<Output = Result<bool, Fallback>>,
) -> Result<Option<i64>, Fallback> {
    if reg_account_id == site_admin && root_account_id != site_admin {
        if let Some((local_id, _)) = reg_rows::active_local_copy_id(pool, reg_id, root_account_id).await? {
            return Ok(Some(local_id));
        }
        let templates = templates.await?;
        if templates {
            return Err(Fallback::raised(
                "Lti::LocalAppNotFound",
                format!("No local App/Lti::Registration found for lti_registration_id={reg_id}"),
            ));
        }
        return Ok(None);
    }
    Ok(Some(reg_id))
}

/// Execute the DB writes for `PreparedDeployment` inside an active transaction.
/// Returns `(deployment_id, after_commit_job)`.
pub(super) async fn write_new_external_tool(
    tx: &mut canvas_db::PgConnection,
    d: &PreparedDeployment,
    current_user_id: Option<i64>,
    now: NaiveDateTime,
    shard: i64,
) -> Result<(i64, (RubyJob, RubyOptions)), canvas_db::Error> {
    let identity_hash = if db::identity_hash_exists(&mut *tx, &d.raw_identity_hash).await? {
        "duplicate"
    } else {
        &d.raw_identity_hash
    };
    let tool_id = reg_rows::insert_lti_deployment(
        &mut *tx,
        &NewLtiDeployment {
            context_type: d.ctx.context_type(),
            context_id: d.ctx.context_id(),
            root_account_id: d.ctx.root_account_id(),
            name: &d.name,
            description: d.description.as_deref(),
            tool_id: d.tool_id.as_deref(),
            url: d.url.as_deref(),
            domain: d.domain.as_deref(),
            consumer_key: "fake",
            shared_secret: "fake",
            workflow_state: &d.workflow_state,
            settings: Some(&d.settings_yaml),
            not_selectable: d.not_selectable,
            identity_hash,
            lti_version: "1.3",
            unified_tool_id: d.unified_tool_id.as_deref(),
            developer_key_id: d.developer_key_id,
            lti_registration_id: d.registration_id,
            app_id: d.app_id,
        },
        now,
    )
    .await?;
    db::sync_tool_placements(&mut *tx, tool_id, &d.placements).await?;

    // Primary Lti::ContextControl (primary controls never need an anchor control)
    let ctrl_id = reg_rows::insert_control_opt_app(
        &mut *tx,
        d.available,
        &d.control_path,
        tool_id,
        d.registration_id,
        d.ctx.account_id(),
        d.ctx.course_id(),
        current_user_id,
        current_user_id,
        d.ctx.root_account_id(),
        d.app_id,
        now,
    )
    .await?;

    // Lti::RegistrationHistoryEntry.track_bulk_control_changes -> control_edit
    let tracked = json!({
        "id": ctrl_id,
        "account_id": d.ctx.account_id(),
        "course_id": d.ctx.course_id(),
        "deployment_id": tool_id,
        "available": d.available,
        "workflow_state": "active",
    });
    let diff = json!({ "context_controls": [["+", [ctrl_id], tracked]] }).to_string();
    let new_cc = json!({ ctrl_id.to_string(): tracked }).to_string();
    reg_rows::insert_history_entry_tx(
        &mut *tx,
        &NewHistoryEntry {
            root_account_id: d.ctx.root_account_id(),
            lti_registration_id: d.registration_id,
            app_id: d.app_id,
            created_by_id: current_user_id,
            update_type: "control_edit",
            comment: None,
            diff: &diff,
            old_context_controls: Some("{}"),
            new_context_controls: Some(&new_cc),
            old_configuration: None,
            new_configuration: None,
        },
        now,
    )
    .await?;

    let job = rjob::update_unified_tool_id(
        "ContextExternalTool",
        tool_id,
        rjob::shard_id_from_default(shard),
    );
    Ok((tool_id, job))
}

/// `Lti::DeploymentsController#create`: run `lti_registration.new_external_tool`
/// for an existing registration in `ctx` (`Account` or `Course`).
pub(super) async fn create_deployment_for_reg(
    e: &Env<'_>,
    reg: &grows::RegistrationRow,
    ctx: DeployContext,
    user_id: Option<i64>,
    available: Option<bool>,
) -> Result<i64, Fallback> {
    let app_id = resolve_app_id(e, reg.id, reg.account_id, ctx.root_account_id()).await?;
    let prepared = match prepare_registration_deployment(e.pool, e.site_admin, reg, app_id, ctx, available).await?
    {
        Ok(p) => p,
        // `rescue Lti::ContextExternalToolErrors` renders with `MIME_TYPE`,
        // which `Lti::DeploymentsController` doesn't define
        Err(_) => {
            return Err(Fallback::raised(
                "NameError",
                "uninitialized constant Lti::DeploymentsController::MIME_TYPE".into(),
            ));
        }
    };

    save_deployment(e.pool, &prepared, user_id, e.call.ctx.clock.now_naive(), e.call.ctx.app.test_mode).await
}

/// Both external tool APIs need the proposed URL and domain for the
/// optional duplicate check before any deployment or history writes.
pub(super) async fn prepare_registration_deployment(
    pool: &PgPool,
    site_admin: i64,
    reg: &grows::RegistrationRow,
    app_id: Option<i64>,
    ctx: DeployContext,
    available: Option<bool>,
) -> Result<Result<PreparedDeployment, Map<String, Value>>, Fallback> {
    let parts = grows::registration_parts(pool, reg.id).await?;
    let dk_id = match parts.developer_keys.first().copied() {
        Some(id) => Some(id),
        None => match reg.template_registration_id {
            Some(tpl) => grows::registration_parts(pool, tpl).await?.developer_keys.first().copied(),
            None => None,
        },
    };
    let ims_list = if !parts.ims.is_empty() {
        dev_keys_lti::ims_for_registration(pool, reg.id).await?
    } else {
        Vec::new()
    };
    let ims = ims_list.first();
    let manual = if ims.is_none() {
        reg_rows::tool_config_for_registration(pool, reg.id).await?
    } else {
        None
    };

    let base_config = base_config_from(manual.as_ref(), ims)?;
    let ctx_root = ctx.root_account_id();
    let ov = match reg_rows::find_overlay(pool, reg.id, ctx_root).await? {
        Some(o) => Some(parse_overlay_map(&o.data)?),
        None if reg.account_id == site_admin && ctx_root != site_admin => {
            match reg_rows::find_overlay(pool, reg.id, site_admin).await? {
                Some(o) => Some(parse_overlay_map(&o.data)?),
                None => None,
            }
        }
        None => None,
    };
    let overlaid = apply_overlay(ov.as_ref(), base_config)?;

    let privacy_level = if ims.is_some() {
        overlaid
            .get("privacy_level")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_PRIVACY_LEVEL)
            .to_string()
    } else {
        manual
            .as_ref()
            .and_then(|m| m.privacy_level.clone())
            .unwrap_or_else(|| DEFAULT_PRIVACY_LEVEL.to_string())
    };
    let utid = if let Some(i) = ims {
        reg_rows::ims_unified_tool_id(pool, i.id).await?
    } else {
        manual.as_ref().and_then(|m| m.unified_tool_id.clone())
    };
    let disabled_placements = if ims.is_some() {
        Vec::new()
    } else {
        manual
            .as_ref()
            .and_then(|m| m.disabled_placements.clone())
            .unwrap_or_default()
    };

    prepare_new_external_tool_with_app(
        pool,
        reg.id,
        app_id,
        dk_id,
        &privacy_level,
        utid.as_deref(),
        &disabled_placements,
        &overlaid,
        ctx,
        available,
        true,
    )
    .await
}

pub(super) async fn save_deployment(
    pool: &PgPool,
    prepared: &PreparedDeployment,
    user_id: Option<i64>,
    now: NaiveDateTime,
    test_mode: bool,
) -> Result<i64, Fallback> {
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await?;
    let (dep_id, cet_job) = write_new_external_tool(&mut *tx, prepared, user_id, now, shard)
        .await
        .map_err(Fallback::after_write)?;
    rjob::enqueue(&mut *tx, &cet_job.0, &cet_job.1, now)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    tx.commit().await.map_err(Fallback::after_write)?;

    db::touch_context(pool, prepared.ctx.context_type(), prepared.ctx.context_id(), now)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    if !test_mode && prepared.uses_cached_placements {
        if let Ok(Some(ts)) = reg_rows::account_updated_at(pool, prepared.ctx.root_account_id()).await {
            invalidate_navigation_cache(false, shard, prepared.ctx.root_account_id(), ts);
        }
    }
    Ok(dep_id)
}

// ============================================================================
// Lti::AccountBindingService (inside transaction)
// ============================================================================

struct AccountBindingResult {
    rab_id: i64,
    jobs: Vec<(RubyJob, RubyOptions)>,
}

async fn run_account_binding_tx(
    tx: &mut canvas_db::PgConnection,
    reg_id: i64,
    reg_account_id: i64,
    reg_workflow_state: &str,
    dk_id: i64,
    dk_account_id: Option<i64>,
    dk_has_tool_config: bool,
    account: &AccountRow,
    site_admin: i64,
    user_id: Option<i64>,
    workflow_state: &str,
    overwrite_created_by: bool,
    now: NaiveDateTime,
    shard: i64,
) -> Result<AccountBindingResult, canvas_db::Error> {
    let mut jobs = Vec::new();
    let root_id = account.resolved_root_id();

    // 1. update_registration (only when registration.account == account)
    if reg_account_id == account.id {
        if let Some((_, target_reg_state)) = resolve_workflow_state(workflow_state) {
            if reg_workflow_state != target_reg_state {
                reg_rows::update_registration_workflow_state(&mut *tx, reg_id, target_reg_state, Some(user_id), now).await?;
            }
        }
    }

    // 2. bind_to_registration
    let rab_id = match reg_rows::find_reg_binding(&mut *tx, reg_id, account.id).await? {
        Some(existing) => {
            let created_by = if overwrite_created_by { user_id } else { existing.created_by_id };
            reg_rows::update_reg_binding(&mut *tx, existing.id, created_by, user_id, workflow_state, now).await?;
            existing.id
        }
        None => {
            reg_rows::insert_reg_binding(&mut *tx, reg_id, account.id, root_id, user_id, user_id, workflow_state, now).await?
        }
    };

    // 3. bind_to_developer_key
    let dkab_id = match reg_rows::find_dkab_for(&mut *tx, dk_id, account.id).await? {
        Some(existing) => {
            reg_rows::set_reg_binding_dkab_id(&mut *tx, rab_id, existing.id, now).await?;
            let changed = existing.workflow_state != workflow_state;
            if changed {
                reg_rows::update_dkab_state(&mut *tx, existing.id, workflow_state, now).await?;
                if dk_has_tool_config {
                    let method = match workflow_state {
                        "off" | "deleted" => Some("disable_tools_on_active_shard!"),
                        "on" => Some("enable_tools_on_active_shard!"),
                        "allow" => Some("restore_tools_on_active_shard!"),
                        _ => None,
                    };
                    if let Some(m) = method {
                        jobs.push(dk_manage_job(dk_id, dk_account_id, m, Some(account.id), site_admin, now, shard));
                    }
                }
            }
            existing.id
        }
        None => {
            let new_id = reg_rows::insert_dkab(&mut *tx, dk_id, account.id, root_id, workflow_state, now).await?;
            reg_rows::set_reg_binding_dkab_id(&mut *tx, rab_id, new_id, now).await?;
            new_id
        }
    };
    let _ = dkab_id;

    Ok(AccountBindingResult { rab_id, jobs })
}

// ============================================================================
// RegistrationHistoryEntry.track_changes snapshots
// ============================================================================

struct HistorySnapshot {
    registration: Value,
    internal_config: Value,
    overlaid_internal_config: Value,
    overlay: Value,
    developer_key: Value,
}

fn reg_tracked_json(r: &RegistrationFull) -> Value {
    let mut m = Map::new();
    m.insert("admin_nickname".into(), json!(r.admin_nickname));
    m.insert("name".into(), json!(r.name));
    m.insert("vendor".into(), json!(r.vendor));
    m.insert("workflow_state".into(), json!(r.workflow_state));
    m.insert("description".into(), json!(r.description));
    m.insert("lock_deploying".into(), json!(r.lock_deploying));
    let _ = REG_TRACKED_KEYS;
    Value::Object(m)
}

fn dk_tracked_json(k: &DeveloperKeyFull) -> Result<Value, Fallback> {
    let parsed_scopes = scopes::parse(k.scopes.as_deref())?;
    let pub_jwk = k
        .public_jwk
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("email".into(), json!(k.email));
    m.insert("user_name".into(), json!(k.user_name));
    m.insert("name".into(), json!(k.name));
    m.insert("redirect_uri".into(), json!(k.redirect_uri));
    m.insert("redirect_uris".into(), json!(k.redirect_uris));
    m.insert("icon_url".into(), json!(k.icon_url));
    m.insert("vendor_code".into(), json!(k.vendor_code));
    m.insert("public_jwk".into(), pub_jwk);
    m.insert("oidc_initiation_url".into(), json!(k.oidc_initiation_url));
    m.insert("public_jwk_url".into(), json!(k.public_jwk_url));
    m.insert("scopes".into(), json!(parsed_scopes));
    Ok(Value::Object(m))
}

fn build_snapshot(
    reg: &RegistrationFull,
    base_config: &Map<String, Value>,
    reg_account_overlay: Option<&Map<String, Value>>,
    context_overlay: Option<&Map<String, Value>>,
    dk: &DeveloperKeyFull,
) -> Result<HistorySnapshot, Fallback> {
    let ic = to_sorted_internal(base_config)?;
    let overlaid = to_sorted_internal(&apply_overlay(reg_account_overlay, base_config.clone())?)?;
    let overlay_val = context_overlay.map(|m| Value::Object(m.clone())).unwrap_or(Value::Null);
    Ok(HistorySnapshot {
        registration: reg_tracked_json(reg),
        internal_config: Value::Object(ic),
        overlaid_internal_config: Value::Object(overlaid),
        overlay: overlay_val,
        developer_key: dk_tracked_json(dk)?,
    })
}

/// `track_changes`' diff: registration, internal config, developer key
/// and overlay, each only when it changed.
fn history_diff(old: &HistorySnapshot, new: &HistorySnapshot) -> Map<String, Value> {
    let arr_opts = hashdiff::Opts {
        array_path: true,
        preserve_key_order: true,
        use_lcs: true,
        ..hashdiff::Opts::default()
    };
    let reg_diff = hashdiff::diff(&old.registration, &new.registration, &arr_opts);
    let ic_diff = hashdiff::best_diff(&old.internal_config, &new.internal_config, &arr_opts);
    let dk_diff = hashdiff::diff(&old.developer_key, &new.developer_key, &arr_opts);
    let ov_diff = hashdiff::diff(&old.overlay, &new.overlay, &arr_opts);

    let mut diff = Map::new();
    if !reg_diff.is_empty() {
        diff.insert("registration".into(), Value::Array(reg_diff));
    }
    if !ic_diff.is_empty() {
        diff.insert("internal_lti_configuration".into(), Value::Array(ic_diff));
    }
    if !dk_diff.is_empty() {
        diff.insert("developer_key".into(), Value::Array(dk_diff));
    }
    if !ov_diff.is_empty() {
        diff.insert("overlay".into(), Value::Array(ov_diff));
    }
    diff
}

/// `RegistrationHistoryEntry` validates a present comment at most 2000
/// characters; the entry is only created when something changed.
fn history_comment_invalid(old: &HistorySnapshot, new: &HistorySnapshot, comment: Option<&str>) -> Option<Invalid> {
    let long = comment.is_some_and(|c| !blank_str(c) && c.chars().count() > 2000);
    (long && !history_diff(old, new).is_empty())
        .then(|| Invalid(vec![("comment", "is too long (maximum is 2,000 characters)".into(), "too_long".into())]))
}

async fn write_history_diff_tx(
    tx: &mut canvas_db::PgConnection,
    old: &HistorySnapshot,
    new: &HistorySnapshot,
    reg_id: i64,
    app_id: Option<i64>,
    root_account_id: i64,
    user_id: Option<i64>,
    comment: Option<&str>,
    update_type: &str,
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    let diff = history_diff(old, new);
    if diff.is_empty() {
        return Ok(());
    }
    let old_cfg = json!({
        "internal_config": old.internal_config,
        "overlaid_internal_config": old.overlaid_internal_config,
        "registration": old.registration,
        "developer_key": old.developer_key,
        "overlay": old.overlay,
    })
    .to_string();
    let new_cfg = json!({
        "internal_config": new.internal_config,
        "overlaid_internal_config": new.overlaid_internal_config,
        "registration": new.registration,
        "developer_key": new.developer_key,
        "overlay": new.overlay,
    })
    .to_string();
    let diff_s = Value::Object(diff).to_string();
    reg_rows::insert_history_entry_tx(
        &mut *tx,
        &NewHistoryEntry {
            root_account_id,
            lti_registration_id: reg_id,
            app_id,
            created_by_id: user_id,
            update_type,
            comment,
            diff: &diff_s,
            old_context_controls: None,
            new_context_controls: None,
            old_configuration: Some(&old_cfg),
            new_configuration: Some(&new_cfg),
        },
        now,
    )
    .await?;
    Ok(())
}

// ============================================================================
// Service 1: Lti::CreateRegistrationService
// ============================================================================

pub(super) struct CreateInput {
    pub name: String,
    pub admin_nickname: Option<String>,
    pub vendor: Option<String>,
    pub description: Option<String>,
    pub workflow_state: Option<String>,
    pub lock_deploying: bool,
    pub unified_tool_id: Option<String>,
    pub configuration: Map<String, Value>,
    pub overlay: Option<Map<String, Value>>,
    pub developer_key_params: Map<String, Value>,
}

pub(super) async fn create_registration(
    e: &Env<'_>,
    acc: &AccountRow,
    user_id: i64,
    input: CreateInput,
) -> Result<Result<(i64, Vec<Value>, Value), Invalid>, Fallback> {
    // Resolve workflow states
    let mut binding_ws = "on";
    let mut reg_ws = "active";
    if let Some(ws) = input.workflow_state.as_deref() {
        if let Some((b, r)) = resolve_workflow_state(ws) {
            binding_ws = b;
            reg_ws = r;
        }
    }
    if acc.id == e.site_admin && binding_ws == "on" {
        binding_ws = "allow";
    }

    // `Lti::Registration.create!`
    if let Err(invalid) = validate_registration_fields(
        Some(&input.name),
        input.admin_nickname.as_deref(),
        input.vendor.as_deref(),
        input.description.as_deref(),
    ) {
        return Ok(Err(invalid));
    }

    // Merge overlay into configuration for manual registrations
    let allowed_ic = Schema::InternalLtiConfiguration.property_names();
    let mut final_config = slice_map(&input.configuration, &allowed_ic);
    if let Some(ov) = input.overlay.as_ref().filter(|o| !o.is_empty()) {
        let allowed_ov = Schema::Overlay.property_names();
        let ov_sliced = slice_map(ov, &allowed_ov);
        let errors = Schema::Overlay.validation_errors(&Value::Object(ov_sliced.clone()), true);
        if !errors.is_empty() {
            return Err(invalid_overlay(&errors));
        }
        let merged = apply_overlay(Some(&ov_sliced), final_config)?;
        final_config = slice_map(&merged, &allowed_ic);
    }

    // `DeveloperKey.create!`
    let dk_icon_url = final_config
        .get("launch_settings")
        .and_then(Value::as_object)
        .and_then(|ls| ls.get("icon_url"))
        .and_then(ar_string);
    let dk_name = Some(input.name.clone());
    let dk_redirect_uris = match final_config.get("redirect_uris") {
        Some(Value::Array(a)) => a.iter().map(|v| ar_string(v).unwrap_or_default()).collect(),
        _ => vec![final_config.get("target_link_uri").and_then(ar_string).unwrap_or_default()],
    };
    let dk_scopes = match input.developer_key_params.get("scopes").or_else(|| final_config.get("scopes")) {
        Some(Value::Array(a)) => a.iter().filter_map(ar_string).collect(),
        _ => Vec::new(),
    };
    let dk_pub_jwk = final_config.get("public_jwk").cloned();
    let dk_pub_jwk_url = final_config.get("public_jwk_url").and_then(ar_string);
    let dk_oidc = final_config.get("oidc_initiation_url").and_then(ar_string);
    let mut dk = match validate_and_prepare_dk(
        dk_name,
        dk_icon_url,
        dk_oidc,
        dk_pub_jwk,
        dk_pub_jwk_url,
        dk_redirect_uris,
        dk_scopes,
        false,
        None,
        true,
    )? {
        Ok(dk) => dk,
        Err(invalid) => return Ok(Err(invalid)),
    };

    // `Lti::ToolConfiguration.create!`
    let mut tc = PreparedToolConfig::empty();
    tc.apply_patch(&final_config)?;
    if let Err(invalid) = tc.clean_and_validate()? {
        return Ok(Err(invalid));
    }

    dk.email = input.developer_key_params.get("email").and_then(Value::as_str).map(str::to_string);
    dk.notes = input.developer_key_params.get("notes").and_then(Value::as_str).map(str::to_string);
    dk.test_cluster_only = input
        .developer_key_params
        .get("test_cluster_only")
        .and_then(value_to_boolean)
        .unwrap_or(false);
    dk.client_credentials_audience = input
        .developer_key_params
        .get("client_credentials_audience")
        .and_then(Value::as_str)
        .map(str::to_string);

    // If `lti_registrations_next` is enabled, pre-validate the root account deployment BEFORE writing
    let reg_next = e.account_flag(acc.id, "lti_registrations_next").await?;
    let mut prepared_dep = if reg_next {
        let ic = tc.internal_lti_configuration();
        match prepare_new_external_tool(
            e,
            0, // placeholder; filled with real reg_id after insert
            acc.id,
            None, // filled with real dk_id after insert
            &tc.privacy_level,
            input.unified_tool_id.as_deref(),
            &[],
            &ic,
            DeployContext::Account {
                id: acc.id,
                root_account_id: acc.resolved_root_id(),
            },
            Some(false),
            reg_ws == "active",
        )
        .await?
        {
            Ok(p) => Some(p),
            Err(errs) => return Err(context_external_tool_errors(&errs)),
        }
    } else {
        None
    };

    let shard = canvas_db::default_shard_id(e.pool).await?;
    let now = e.call.ctx.clock.now_naive();
    let api_key = generate_api_key();
    let root_id = acc.resolved_root_id();
    let dk_account_id = if acc.id == e.site_admin { None } else { Some(acc.id) };

    let oidc_urls_s = tc.oidc_initiation_urls.to_string();
    let pub_jwk_s = tc.public_jwk.as_ref().map(Value::to_string);
    let custom_fields_s = tc.custom_fields.to_string();
    let launch_settings_s = Value::Object(tc.launch_settings.clone()).to_string();
    let placements_s = Value::Array(tc.placements.clone()).to_string();

    // All validations succeeded — execute transaction!
    let mut tx = e.pool.begin().await?;
    let reg_id = reg_rows::insert_registration(
        &mut *tx,
        &NewRegistration {
            account_id: acc.id,
            root_account_id: root_id,
            created_by_id: Some(user_id),
            updated_by_id: Some(user_id),
            name: &input.name,
            admin_nickname: input.admin_nickname.as_deref(),
            vendor: input.vendor.as_deref(),
            description: input.description.as_deref(),
            workflow_state: reg_ws,
            lock_deploying: input.lock_deploying,
            template_registration_id: None,
            internal_service: false,
        },
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    let dk_id = reg_rows::insert_lti_developer_key(
        &mut *tx,
        &NewLtiDeveloperKey {
            account_id: dk_account_id,
            root_account_id: root_id,
            lti_registration_id: reg_id,
            name: dk.name.as_deref(),
            icon_url: dk.icon_url.as_deref(),
            email: dk.email.as_deref(),
            notes: dk.notes.as_deref(),
            test_cluster_only: dk.test_cluster_only,
            client_credentials_audience: dk.client_credentials_audience.as_deref(),
            public_jwk: dk.public_jwk.as_deref(),
            public_jwk_url: dk.public_jwk_url.as_deref(),
            redirect_uris: &dk.redirect_uris,
            oidc_initiation_url: dk.oidc_initiation_url.as_deref(),
            scopes: dk.scopes_yaml.as_deref(),
            visible: acc.id != e.site_admin,
            require_scopes: dk.require_scopes,
            api_key: &api_key,
        },
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    // DeveloperKey after_create :create_default_account_binding ("off")
    reg_rows::insert_dkab(&mut *tx, dk_id, acc.id, root_id, "off", now)
        .await
        .map_err(Fallback::after_write)?;

    let tc_write = tc.to_write(
        Some(dk_id),
        reg_id,
        input.unified_tool_id.as_deref(),
        &oidc_urls_s,
        pub_jwk_s.as_deref(),
        &custom_fields_s,
        &launch_settings_s,
        &placements_s,
    );
    let tc_id = reg_rows::insert_tool_config(&mut *tx, &tc_write, now)
        .await
        .map_err(Fallback::after_write)?;

    let ab = run_account_binding_tx(
        &mut *tx,
        reg_id,
        acc.id,
        reg_ws,
        dk_id,
        dk_account_id,
        true,
        acc,
        e.site_admin,
        Some(user_id),
        binding_ws,
        true,
        now,
        shard,
    )
    .await
    .map_err(Fallback::after_write)?;

    let mut after_commit_jobs = Vec::new();
    // Job order matches Rails: ToolConfiguration#update_unified_tool_id,
    // ContextExternalTool#update_unified_tool_id, then DeveloperKey#manage_external_tools
    if tc.title.is_some() || tc.tool_id.is_some() || tc.domain.is_some() || tc.target_link_uri.is_some() {
        after_commit_jobs.push(rjob::update_unified_tool_id(
            "Lti::ToolConfiguration",
            tc_id,
            rjob::shard_id_from_default(shard),
        ));
    }
    let mut touch_ctx = None;
    if let Some(ref mut dep) = prepared_dep {
        dep.registration_id = reg_id;
        dep.developer_key_id = Some(dk_id);
        dep.app_id = Some(reg_id);
        let (_dep_id, cet_job) = write_new_external_tool(&mut *tx, dep, Some(user_id), now, shard)
            .await
            .map_err(Fallback::after_write)?;
        after_commit_jobs.push(cet_job);
        touch_ctx = Some((dep.ctx.context_type(), dep.ctx.context_id()));
    }
    after_commit_jobs.extend(ab.jobs);

    for (job, opts) in &after_commit_jobs {
        rjob::enqueue(&mut *tx, job, opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;

    if let Some((ct, cid)) = touch_ctx {
        db::touch_context(e.pool, ct, cid, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    clear_multi_cache_for_reg(e.call.ctx.app.test_mode, shard, reg_id, dk_id, None, acc.id == e.site_admin);
    Ok(Ok((reg_id, tc.placements, tc.custom_fields)))
}

// ============================================================================
// Service 2: Lti::UpdateRegistrationService
// ============================================================================

pub(super) struct UpdateInput {
    pub reg_params: Map<String, Value>,
    pub config_params: Option<Map<String, Value>>,
    pub overlay_params: Option<Map<String, Value>>,
    pub dev_key_params: Map<String, Value>,
    pub comment: Option<String>,
}

/// Core of `UpdateRegistrationService`, usable standalone or inside
/// `ApplyRegistrationUpdateRequestService`'s transaction.
pub(super) async fn update_registration(
    e: &Env<'_>,
    acc: &AccountRow,
    reg: &RegistrationFull,
    user_id: Option<i64>,
    input: UpdateInput,
) -> Result<Result<(), Invalid>, Fallback> {
    let parts = grows::registration_parts(e.pool, reg.id).await?;
    let dk_id = match parts.developer_keys.first().copied() {
        Some(id) => id,
        None => match reg.template_registration_id {
            Some(tpl) => *grows::registration_parts(e.pool, tpl)
                .await?
                .developer_keys
                .first()
                .ok_or_else(|| Fallback::nil_method("current_tracked_attributes"))?,
            // `track_changes` reads `developer_key.current_tracked_attributes` first
            None => return Err(Fallback::nil_method("current_tracked_attributes")),
        },
    };
    let dk = reg_rows::developer_key_full(e.pool, dk_id)
        .await?
        .ok_or_else(|| Fallback::nil_method("current_tracked_attributes"))?;
    let manual = reg_rows::tool_config_for_registration(e.pool, reg.id).await?;
    let ims_list = if !parts.ims.is_empty() {
        dev_keys_lti::ims_for_registration(e.pool, reg.id).await?
    } else {
        Vec::new()
    };
    let ims = ims_list.first();

    let shard = canvas_db::default_shard_id(e.pool).await?;
    let now = e.call.ctx.clock.now_naive();
    let app_id = resolve_app_id(e, reg.id, reg.account_id, acc.resolved_root_id()).await?;

    // Pre-load overlays for history snapshot + overlay update
    let existing_ctx_ov = reg_rows::find_overlay(e.pool, reg.id, acc.id).await?;
    let existing_reg_ov = if reg.account_id == acc.id {
        existing_ctx_ov.clone()
    } else {
        reg_rows::find_overlay(e.pool, reg.id, reg.account_id).await?
    };
    let existing_sa_ov = if reg.account_id == e.site_admin && acc.id != e.site_admin {
        reg_rows::find_overlay(e.pool, reg.id, e.site_admin).await?
    } else {
        None
    };

    // Plan everything BEFORE opening the transaction!
    let plan = plan_update(
        e.site_admin,
        acc,
        reg,
        &dk,
        manual.as_ref(),
        ims,
        existing_ctx_ov.as_ref(),
        existing_reg_ov.as_ref(),
        existing_sa_ov.as_ref(),
        user_id,
        input,
    )
    .await?;
    let plan = match plan {
        Ok(p) => p,
        Err(invalid) => return Ok(Err(invalid)),
    };
    // `RegistrationHistoryEntry.create!` runs only with a diff
    if let Some(invalid) = history_comment_invalid(&plan.old_snap, &plan.new_snap, plan.comment.as_deref()) {
        return Ok(Err(invalid));
    }

    let mut tx = e.pool.begin().await?;
    let jobs = execute_update_tx(
        &mut *tx,
        e.call.ctx.app.test_mode,
        e.site_admin,
        acc,
        reg,
        &dk,
        manual.as_ref(),
        &plan,
        app_id,
        user_id,
        now,
        shard,
    )
    .await
    .map_err(Fallback::after_write)?;
    for (job, opts) in &jobs {
        rjob::enqueue(&mut *tx, job, opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    clear_multi_cache_for_reg(
        e.call.ctx.app.test_mode,
        shard,
        reg.id,
        dk.id,
        dk.vendor_code.as_deref(),
        acc.id == e.site_admin || reg.account_id == e.site_admin,
    );
    Ok(Ok(()))
}

struct UpdatePlan {
    new_reg: RegistrationFull,
    reg_changed: bool,
    binding_ws: Option<&'static str>,
    /// Merged / updated manual tool configuration, if any.
    new_tc: Option<(i64, PreparedToolConfig, bool /* utid_changed */)>,
    /// Existing overlay to clear (`data: {}`) when overlay merged into manual config:
    /// `(overlay_id, old_data, existing_updated_by_id)`.
    clear_overlay: Option<(i64, Map<String, Value>, Option<i64>)>,
    /// Overlay create/update (`None` if no overlay update).
    overlay_write: Option<OverlayWrite>,
    /// Updated developer key (`None` if no DK update params).
    dk_update: Option<(PreparedDevKey, bool /* scopes_removed */)>,
    propagate_tools: bool,
    comment: Option<String>,
    old_snap: HistorySnapshot,
    new_snap: HistorySnapshot,
}

struct OverlayWrite {
    existing_id: Option<i64>,
    new_data: Map<String, Value>,
    diff: Vec<Value>,
}

fn parse_overlay_map(s: &str) -> Result<Map<String, Value>, Fallback> {
    Ok(match serde_json::from_str::<Value>(s) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    })
}

fn base_config_from(manual: Option<&ToolConfigFull>, ims: Option<&ImsRegistration>) -> Result<Map<String, Value>, Fallback> {
    if let Some(i) = ims {
        return lti_config::internal_lti_configuration(i);
    }
    if let Some(m) = manual {
        let tc = PreparedToolConfig::from_existing(m)?;
        return Ok(tc.internal_lti_configuration());
    }
    Ok(Map::new())
}

#[allow(clippy::too_many_arguments)]
async fn plan_update(
    site_admin: i64,
    acc: &AccountRow,
    reg: &RegistrationFull,
    dk: &DeveloperKeyFull,
    manual: Option<&ToolConfigFull>,
    ims: Option<&ImsRegistration>,
    existing_ctx_ov: Option<&reg_rows::OverlayState>,
    existing_reg_ov: Option<&reg_rows::OverlayState>,
    existing_sa_ov: Option<&reg_rows::OverlayState>,
    user_id: Option<i64>,
    input: UpdateInput,
) -> Result<Result<UpdatePlan, Invalid>, Fallback> {
    // 1. Old snapshot for track_changes
    let old_base = base_config_from(manual, ims)?;
    let old_ctx_ov_map = match existing_ctx_ov {
        Some(o) => Some(parse_overlay_map(&o.data)?),
        None => match existing_sa_ov {
            Some(o) => Some(parse_overlay_map(&o.data)?),
            None => None,
        },
    };
    let old_reg_ov_map = match existing_reg_ov {
        Some(o) => Some(parse_overlay_map(&o.data)?),
        None => None,
    };
    let old_snap = build_snapshot(reg, &old_base, old_reg_ov_map.as_ref(), old_ctx_ov_map.as_ref(), dk)?;

    // 2. Resolve workflow_state in reg_params
    let mut reg_params = input.reg_params;
    let mut binding_ws: Option<&'static str> = None;
    if let Some(ws) = reg_params.get("workflow_state").and_then(Value::as_str).map(str::to_string) {
        if let Some((mut b, r)) = resolve_workflow_state(&ws) {
            if acc.id == site_admin && b == "on" {
                b = "allow";
            }
            binding_ws = Some(b);
            reg_params.insert("workflow_state".into(), Value::String(r.into()));
        }
    }

    // 3. Apply registration updates
    let mut new_reg = reg.clone();
    let reg_changed = !reg_params.is_empty();
    if reg_changed {
        // `registration.update!`: string columns cast the param (`5` is "5")
        let opt_s = |k: &str, cur: Option<String>| match reg_params.get(k) {
            None => cur,
            Some(v) => ar_string(v),
        };
        if let Some(v) = reg_params.get("name") {
            new_reg.name = ar_string(v).unwrap_or_default();
        }
        new_reg.admin_nickname = opt_s("admin_nickname", new_reg.admin_nickname);
        new_reg.vendor = opt_s("vendor", new_reg.vendor);
        new_reg.description = opt_s("description", new_reg.description);
        // `validate_workflow_state` let only the resolvable strings through
        if let Some(v) = reg_params.get("workflow_state") {
            new_reg.workflow_state = ar_string(v).unwrap_or_default();
        }
        // the controller passes `lock_deploying` already cast to a boolean
        if let Some(b) = reg_params.get("lock_deploying").and_then(ar_boolean) {
            new_reg.lock_deploying = b;
        }
        if let Err(invalid) = validate_registration_fields(
            reg_params.get("name").map_or(Some(new_reg.name.as_str()), |v| (!v.is_null()).then_some(new_reg.name.as_str())),
            new_reg.admin_nickname.as_deref(),
            new_reg.vendor.as_deref(),
            new_reg.description.as_deref(),
        ) {
            return Ok(Err(invalid));
        }
        new_reg.updated_by_id = user_id;
    }

    // 4. apply_overlay_to_manual_configuration!
    let mut config_params = input.config_params.unwrap_or_default();
    let mut overlay_params = input.overlay_params.unwrap_or_default();
    let mut clear_overlay: Option<(i64, Map<String, Value>, Option<i64>)> = None;

    if manual.is_some() && reg.template_registration_id.is_none() && !overlay_params.is_empty() {
        let errors = Schema::Overlay.validation_errors(&Value::Object(overlay_params.clone()), true);
        if !errors.is_empty() {
            return Err(invalid_overlay(&errors));
        }
        let mut base = old_base.clone();
        if !config_params.is_empty() {
            for (k, v) in &config_params {
                base.insert(k.clone(), v.clone());
            }
        }
        let merged = apply_overlay(Some(&overlay_params), base)?;
        let allowed_ic = Schema::InternalLtiConfiguration.property_names();
        config_params = slice_map(&merged, &allowed_ic);
        if let Some(ov) = existing_ctx_ov {
            let old_data = parse_overlay_map(&ov.data)?;
            clear_overlay = Some((ov.id, old_data, ov.updated_by_id));
        }
        overlay_params.clear();
    }

    // 5. update_manual_configuration!
    let mut new_tc = None;
    let mut new_base = old_base.clone();
    if !config_params.is_empty() {
        let Some(m) = manual else {
            // `registration.manual_configuration.update!` on nil
            return Err(Fallback::nil_method("update!"));
        };
        let mut tc = PreparedToolConfig::from_existing(m)?;
        let old_utid_fields = (
            tc.title.clone(),
            tc.tool_id.clone(),
            tc.domain.clone(),
            tc.target_link_uri.clone(),
        );
        tc.apply_patch(&config_params)?;
        if let Err(invalid) = tc.clean_and_validate()? {
            return Ok(Err(invalid));
        }
        let utid_changed = (
            tc.title.as_deref(),
            tc.tool_id.as_deref(),
            tc.domain.as_deref(),
            tc.target_link_uri.as_deref(),
        ) != (
            old_utid_fields.0.as_deref(),
            old_utid_fields.1.as_deref(),
            old_utid_fields.2.as_deref(),
            old_utid_fields.3.as_deref(),
        );
        new_base = tc.internal_lti_configuration();
        new_tc = Some((m.id, tc, utid_changed));
    }

    // 6. update_overlay!
    let mut overlay_write = None;
    let mut new_ctx_ov_map = if clear_overlay.is_some() {
        Some(Map::new())
    } else {
        old_ctx_ov_map.clone()
    };
    if !overlay_params.is_empty() {
        let norm = normalize_overlay_data(&overlay_params)?;
        // `Lti::Overlay#validate_data`
        let errors = Schema::Overlay.validation_errors(&Value::Object(norm.clone()), true);
        if !errors.is_empty() {
            let msg = crate::api::json::escape_html_entities(&json!(errors).to_string());
            return Ok(Err(Invalid(vec![("data", msg.clone(), msg)])));
        }
        let (existing_id, diff) = match existing_ctx_ov {
            Some(ov) => {
                let od = parse_overlay_map(&ov.data)?;
                let d = hashdiff::diff(
                    &Value::Object(od),
                    &Value::Object(norm.clone()),
                    &hashdiff::Opts::default(),
                );
                (Some(ov.id), d)
            }
            None => (None, Vec::new()),
        };
        new_ctx_ov_map = Some(norm.clone());
        overlay_write = Some(OverlayWrite {
            existing_id,
            new_data: norm,
            diff,
        });
    }
    let new_reg_ov_map = if reg.account_id == acc.id {
        new_ctx_ov_map.clone()
    } else {
        old_reg_ov_map.clone()
    };

    // 7. update_developer_key!
    // Rails computes `registration.internal_lti_configuration(include_overlay: true)[:scopes]`
    // (overlay_for(nil) -> reg.account's overlay!)
    let overlaid_for_dk = apply_overlay(new_reg_ov_map.as_ref(), new_base.clone())?;
    let mut dk_patch = Map::new();
    if let Some(v) = reg_params.get("name").filter(|v| !v.is_null()) {
        dk_patch.insert("name".into(), v.clone());
    }
    if let Some(v) = config_params
        .get("launch_settings")
        .and_then(Value::as_object)
        .and_then(|ls| ls.get("icon_url"))
        .filter(|v| !v.is_null())
    {
        dk_patch.insert("icon_url".into(), v.clone());
    }
    for k in ["oidc_initiation_url", "public_jwk", "public_jwk_url", "redirect_uris"] {
        if let Some(v) = config_params.get(k).filter(|v| !v.is_null()) {
            dk_patch.insert(k.into(), v.clone());
        }
    }
    if let Some(v) = overlaid_for_dk.get("scopes").filter(|v| !v.is_null()) {
        dk_patch.insert("scopes".into(), v.clone());
    }
    for (k, v) in input.dev_key_params {
        if !v.is_null() {
            dk_patch.insert(k, v);
        }
    }

    let mut new_dk_full = dk.clone();
    let dk_update = if !dk_patch.is_empty() {
        let old_scopes = scopes::parse(dk.scopes.as_deref())?;
        let name = dk_patch
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| dk.name.clone());
        let icon_url = dk_patch
            .get("icon_url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| dk.icon_url.clone());
        let oidc = dk_patch
            .get("oidc_initiation_url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| dk.oidc_initiation_url.clone());
        let pub_jwk_url = dk_patch
            .get("public_jwk_url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| dk.public_jwk_url.clone());
        let pub_jwk = match dk_patch.get("public_jwk") {
            Some(v) => Some(v.clone()),
            None => dk.public_jwk.as_deref().and_then(|s| serde_json::from_str(s).ok()),
        };
        // the tool configuration's schema already passed these: arrays of strings
        let redirect_uris = match dk_patch.get("redirect_uris") {
            None => dk.redirect_uris.clone(),
            Some(v) => string_list(v),
        };
        let new_scopes = match dk_patch.get("scopes") {
            None => old_scopes.clone(),
            Some(v) => string_list(v),
        };
        let mut prep = match validate_and_prepare_dk(
            name,
            icon_url,
            oidc,
            pub_jwk,
            pub_jwk_url,
            redirect_uris,
            new_scopes,
            dk.require_scopes,
            Some((&old_scopes, dk.scopes.as_deref())),
            dk.is_lti_key,
        )? {
            Ok(p) => p,
            Err(invalid) => return Ok(Err(invalid)),
        };
        prep.email = match dk_patch.get("email") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) => None,
            _ => dk.email.clone(),
        };
        prep.notes = match dk_patch.get("notes") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) => None,
            _ => dk.notes.clone(),
        };
        prep.test_cluster_only = match dk_patch.get("test_cluster_only") {
            Some(v) => value_to_boolean(v).unwrap_or(dk.test_cluster_only),
            None => dk.test_cluster_only,
        };
        prep.client_credentials_audience = match dk_patch.get("client_credentials_audience") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) => None,
            _ => dk.client_credentials_audience.clone(),
        };
        let scopes_removed = old_scopes.iter().any(|s| !prep.scopes_vec.contains(s));
        new_dk_full.name = prep.name.clone();
        new_dk_full.icon_url = prep.icon_url.clone();
        new_dk_full.email = prep.email.clone();
        new_dk_full.notes = prep.notes.clone();
        new_dk_full.test_cluster_only = prep.test_cluster_only;
        new_dk_full.client_credentials_audience = prep.client_credentials_audience.clone();
        new_dk_full.oidc_initiation_url = prep.oidc_initiation_url.clone();
        new_dk_full.public_jwk = prep.public_jwk.clone();
        new_dk_full.public_jwk_url = prep.public_jwk_url.clone();
        new_dk_full.redirect_uris = prep.redirect_uris.clone();
        new_dk_full.scopes = prep.scopes_yaml.clone();
        new_dk_full.require_scopes = prep.require_scopes;
        Some((prep, scopes_removed))
    } else {
        None
    };

    // 8. AccountBindingService may also sync reg.workflow_state if reg.account == acc
    if let Some(bws) = binding_ws {
        if reg.account_id == acc.id {
            if let Some((_, target_reg_state)) = resolve_workflow_state(bws) {
                new_reg.workflow_state = target_reg_state.into();
            }
        }
    }

    let propagate_tools = !config_params.is_empty() || !overlay_params.is_empty();
    let new_snap = build_snapshot(
        &new_reg,
        &new_base,
        new_reg_ov_map.as_ref(),
        new_ctx_ov_map.as_ref(),
        &new_dk_full,
    )?;

    Ok(Ok(UpdatePlan {
        new_reg,
        reg_changed,
        binding_ws,
        new_tc,
        clear_overlay,
        overlay_write,
        dk_update,
        propagate_tools,
        comment: input.comment,
        old_snap,
        new_snap,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn execute_update_tx(
    tx: &mut canvas_db::PgConnection,
    test_mode: bool,
    site_admin: i64,
    acc: &AccountRow,
    reg: &RegistrationFull,
    dk: &DeveloperKeyFull,
    _manual: Option<&ToolConfigFull>,
    plan: &UpdatePlan,
    app_id: Option<i64>,
    user_id: Option<i64>,
    now: NaiveDateTime,
    shard: i64,
) -> Result<Vec<(RubyJob, RubyOptions)>, canvas_db::Error> {
    let mut jobs = Vec::new();
    let root_id = acc.resolved_root_id();

    if plan.reg_changed {
        reg_rows::update_registration(
            &mut *tx,
            reg.id,
            &RegistrationPatch {
                name: &plan.new_reg.name,
                admin_nickname: plan.new_reg.admin_nickname.as_deref(),
                vendor: plan.new_reg.vendor.as_deref(),
                description: plan.new_reg.description.as_deref(),
                workflow_state: &plan.new_reg.workflow_state,
                lock_deploying: plan.new_reg.lock_deploying,
                updated_by_id: user_id,
            },
            now,
        )
        .await?;
    }

    if let Some((ov_id, ref old_data, ov_updated_by)) = plan.clear_overlay {
        let diff = hashdiff::diff(&Value::Object(old_data.clone()), &json!({}), &hashdiff::Opts::default());
        if !diff.is_empty() {
            reg_rows::insert_overlay_version(
                &mut *tx,
                acc.id,
                ov_id,
                ov_updated_by,
                &Value::Array(diff).to_string(),
                root_id,
                true,
                now,
            )
            .await?;
        }
        reg_rows::update_overlay(&mut *tx, ov_id, ov_updated_by, "{}", now).await?;
    }

    if let Some((tc_id, ref tc, utid_changed)) = plan.new_tc {
        let oidc_urls_s = tc.oidc_initiation_urls.to_string();
        let pub_jwk_s = tc.public_jwk.as_ref().map(Value::to_string);
        let custom_fields_s = tc.custom_fields.to_string();
        let launch_settings_s = Value::Object(tc.launch_settings.clone()).to_string();
        let placements_s = Value::Array(tc.placements.clone()).to_string();
        let w = tc.to_write(
            Some(dk.id),
            reg.id,
            None,
            &oidc_urls_s,
            pub_jwk_s.as_deref(),
            &custom_fields_s,
            &launch_settings_s,
            &placements_s,
        );
        let affected = reg_rows::update_tool_config(&mut *tx, tc_id, &w, now).await?;
        if affected > 0 && utid_changed {
            jobs.push(rjob::update_unified_tool_id(
                "Lti::ToolConfiguration",
                tc_id,
                rjob::shard_id_from_default(shard),
            ));
        }
    }

    if let Some(ref ov) = plan.overlay_write {
        let data_s = Value::Object(ov.new_data.clone()).to_string();
        match ov.existing_id {
            Some(ov_id) => {
                if !ov.diff.is_empty() {
                    reg_rows::insert_overlay_version(
                        &mut *tx,
                        acc.id,
                        ov_id,
                        user_id,
                        &Value::Array(ov.diff.clone()).to_string(),
                        root_id,
                        ov.new_data.is_empty(),
                        now,
                    )
                    .await?;
                }
                reg_rows::update_overlay(&mut *tx, ov_id, user_id, &data_s, now).await?;
            }
            None => {
                reg_rows::insert_overlay(&mut *tx, reg.id, acc.id, root_id, user_id, &data_s, now).await?;
            }
        }
    }

    if let Some((ref dku, scopes_removed)) = plan.dk_update {
        let affected = reg_rows::update_lti_developer_key(
            &mut *tx,
            dk.id,
            &DeveloperKeyUpdate {
                name: dku.name.as_deref(),
                icon_url: dku.icon_url.as_deref(),
                email: dku.email.as_deref(),
                notes: dku.notes.as_deref(),
                test_cluster_only: dku.test_cluster_only,
                client_credentials_audience: dku.client_credentials_audience.as_deref(),
                oidc_initiation_url: dku.oidc_initiation_url.as_deref(),
                public_jwk: dku.public_jwk.as_deref(),
                public_jwk_url: dku.public_jwk_url.as_deref(),
                redirect_uris: &dku.redirect_uris,
                scopes: dku.scopes_yaml.as_deref(),
                require_scopes: dku.require_scopes,
            },
            now,
        )
        .await?;
        if affected > 0 && scopes_removed && test_mode {
            reg_rows::delete_active_access_tokens(&mut *tx, dk.id).await?;
        }
    }

    if plan.propagate_tools && dk.has_tool_configuration {
        jobs.push(dk_manage_job(
            dk.id,
            dk.account_id,
            "update_tools_on_active_shard!",
            dk.account_id,
            site_admin,
            now,
            shard,
        ));
    }

    if let Some(bws) = plan.binding_ws {
        let ab = run_account_binding_tx(
            &mut *tx,
            reg.id,
            reg.account_id,
            &plan.new_reg.workflow_state,
            dk.id,
            dk.account_id,
            dk.has_tool_configuration,
            acc,
            site_admin,
            user_id,
            bws,
            false,
            now,
            shard,
        )
        .await?;
        jobs.extend(ab.jobs);
    }

    write_history_diff_tx(
        &mut *tx,
        &plan.old_snap,
        &plan.new_snap,
        reg.id,
        app_id,
        root_id,
        user_id,
        plan.comment.as_deref(),
        "manual_edit",
        now,
    )
    .await?;

    Ok(jobs)
}

// ============================================================================
// Service 3: Lti::InstallTemplateRegistrationService (bind + install_from_template)
// ============================================================================

pub(super) struct InstallResult {
    pub local_copy_id: i64,
    pub rab_id: i64,
}

pub(super) enum InstallOutcome {
    Ok(InstallResult),
    Invalid(Invalid),
}

pub(super) async fn install_template_registration(
    e: &Env<'_>,
    acc: &AccountRow,
    template: &RegistrationFull,
    user_id: i64,
    state: &str,
    create_tool: bool,
) -> Result<InstallOutcome, Fallback> {
    // update_state maps only on/off. Other values reset each workflow
    // to its initial state (active on the copy, off on the bindings).
    let binding_state = if state == "on" { "on" } else { "off" };
    let target_reg_ws = if state == "off" { "inactive" } else { "active" };

    let parts = grows::registration_parts(e.pool, template.id).await?;
    let dk_id = *parts
        .developer_keys
        .first()
        .ok_or_else(|| Fallback::nil_method("unified_tool_id"))?;
    let dk = reg_rows::developer_key_full(e.pool, dk_id)
        .await?
        .ok_or_else(|| Fallback::nil_method("unified_tool_id"))?;

    let existing_copy = reg_rows::active_local_copy_id(e.pool, template.id, acc.id).await?;

    // If creating a new local copy, prepare & validate ToolConfiguration and deployment BEFORE any write
    let new_copy_plan = if existing_copy.is_none() {
        // `Lti::Registration.create!` of the local copy: the field checks,
        // then `template_registration_must_be_in_site_admin`
        let mut errors = match validate_registration_fields(
            Some(&template.name),
            template.admin_nickname.as_deref(),
            template.vendor.as_deref(),
            template.description.as_deref(),
        ) {
            Ok(()) => Vec::new(),
            Err(Invalid(errors)) => errors,
        };
        if acc.id == e.site_admin {
            errors.push(added("template_registration", "Site Admin registrations cannot inherit from a template"));
        }
        if template.account_id != e.site_admin {
            errors.push(added("template_registration", "must be inherited from Site Admin"));
        }
        if !errors.is_empty() {
            return Ok(InstallOutcome::Invalid(Invalid(errors)));
        }
        let tpl_base = match reg_rows::tool_config_for_registration(e.pool, template.id).await? {
            Some(tc) => PreparedToolConfig::from_existing(&tc)?.internal_lti_configuration(),
            None => Map::new(),
        };
        // `template.internal_lti_configuration(include_overlay: true)` -> overlay_for(nil) = template.account (Site Admin)
        let tpl_ov = match reg_rows::find_overlay(e.pool, template.id, template.account_id).await? {
            Some(o) => Some(parse_overlay_map(&o.data)?),
            None => None,
        };
        let overlaid = apply_overlay(tpl_ov.as_ref(), tpl_base)?;
        let mut local_tc = PreparedToolConfig::empty();
        local_tc.apply_patch(&overlaid)?;
        if let Err(invalid) = local_tc.clean_and_validate()? {
            return Ok(InstallOutcome::Invalid(invalid));
        }

        let dep = if create_tool {
            let ic = local_tc.internal_lti_configuration();
            match prepare_new_external_tool(
                e,
                0,
                acc.id,
                Some(dk.id),
                &local_tc.privacy_level,
                dk.unified_tool_id.as_deref(),
                &[],
                &ic,
                DeployContext::Account {
                    id: acc.id,
                    root_account_id: acc.resolved_root_id(),
                },
                Some(false),
                true,
            )
            .await?
            {
                Ok(p) => Some(p),
                Err(errs) => return Err(context_external_tool_errors(&errs)),
            }
        } else {
            None
        };
        Some((local_tc, dep))
    } else {
        None
    };

    let shard = canvas_db::default_shard_id(e.pool).await?;
    let now = e.call.ctx.clock.now_naive();
    let root_id = acc.resolved_root_id();

    let mut tx = e.pool.begin().await?;
    let mut after_commit_jobs = Vec::new();
    let mut touch_ctx = None;

    let (local_copy_id, local_copy_ws) = match existing_copy {
        Some((id, ws)) => (id, ws),
        None => {
            let (local_tc, mut dep_opt) = new_copy_plan.expect("built above");
            let copy_id = reg_rows::insert_registration(
                &mut *tx,
                &NewRegistration {
                    account_id: acc.id,
                    root_account_id: root_id,
                    created_by_id: Some(user_id),
                    updated_by_id: Some(user_id),
                    name: &template.name,
                    admin_nickname: template.admin_nickname.as_deref(),
                    vendor: template.vendor.as_deref(),
                    description: template.description.as_deref(),
                    workflow_state: "active",
                    lock_deploying: false,
                    template_registration_id: Some(template.id),
                    internal_service: template.internal_service,
                },
                now,
            )
            .await
            .map_err(Fallback::after_write)?;

            let oidc_urls_s = local_tc.oidc_initiation_urls.to_string();
            let pub_jwk_s = local_tc.public_jwk.as_ref().map(Value::to_string);
            let custom_fields_s = local_tc.custom_fields.to_string();
            let launch_settings_s = Value::Object(local_tc.launch_settings.clone()).to_string();
            let placements_s = Value::Array(local_tc.placements.clone()).to_string();
            let tc_write = local_tc.to_write(
                None,
                copy_id,
                dk.unified_tool_id.as_deref(),
                &oidc_urls_s,
                pub_jwk_s.as_deref(),
                &custom_fields_s,
                &launch_settings_s,
                &placements_s,
            );
            let tc_id = reg_rows::insert_tool_config(&mut *tx, &tc_write, now)
                .await
                .map_err(Fallback::after_write)?;
            if local_tc.title.is_some()
                || local_tc.tool_id.is_some()
                || local_tc.domain.is_some()
                || local_tc.target_link_uri.is_some()
            {
                after_commit_jobs.push(rjob::update_unified_tool_id(
                    "Lti::ToolConfiguration",
                    tc_id,
                    rjob::shard_id_from_default(shard),
                ));
            }

            // Blank overlay so local copy can make its own changes
            reg_rows::insert_overlay(&mut *tx, copy_id, acc.id, root_id, Some(user_id), "{}", now)
                .await
                .map_err(Fallback::after_write)?;

            if let Some(ref mut dep) = dep_opt {
                dep.registration_id = copy_id;
                dep.app_id = Some(copy_id);
                let (_dep_id, cet_job) = write_new_external_tool(&mut *tx, dep, Some(user_id), now, shard)
                    .await
                    .map_err(Fallback::after_write)?;
                after_commit_jobs.push(cet_job);
                touch_ctx = Some((dep.ctx.context_type(), dep.ctx.context_id()));
            }
            (copy_id, "active".to_string())
        }
    };

    // update_state: keep local_copy.workflow_state and template account bindings in sync
    if local_copy_ws != target_reg_ws {
        reg_rows::update_registration_workflow_state(&mut *tx, local_copy_id, target_reg_ws, None, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    let ab = run_account_binding_tx(
        &mut *tx,
        template.id,
        template.account_id,
        &template.workflow_state,
        dk.id,
        dk.account_id,
        dk.has_tool_configuration,
        acc,
        e.site_admin,
        Some(user_id),
        binding_state,
        false,
        now,
        shard,
    )
    .await
    .map_err(Fallback::after_write)?;
    after_commit_jobs.extend(ab.jobs);

    for (job, opts) in &after_commit_jobs {
        rjob::enqueue(&mut *tx, job, opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;

    if let Some((ct, cid)) = touch_ctx {
        db::touch_context(e.pool, ct, cid, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    Ok(InstallOutcome::Ok(InstallResult {
        local_copy_id,
        rab_id: ab.rab_id,
    }))
}

// ============================================================================
// Service 4: Lti::ApplyRegistrationUpdateRequestService
// ============================================================================

struct ExtractedImsFields {
    client_name: String,
    jwks_uri: String,
    initiate_login_uri: String,
    redirect_uris: Vec<String>,
    scopes_arr: Vec<String>,
    logo_uri: Option<String>,
    client_uri: Option<String>,
    tos_uri: Option<String>,
    policy_uri: Option<String>,
    lti_tool_config_str: String,
}

/// `ims_registration.update!(...)` with an update request's fields:
/// `Err` the `RecordInvalid` its presence and format validations raise.
fn extract_ims_fields(src: &Map<String, Value>) -> Result<ExtractedImsFields, Invalid> {
    let text = |k: &str| src.get(k).and_then(ar_string);
    let list = |k: &str| src.get(k).map(string_list).unwrap_or_default();
    let mut attrs = Map::new();
    for k in ["client_name", "jwks_uri", "initiate_login_uri", "logo_uri", "client_uri", "tos_uri", "policy_uri"] {
        attrs.insert(k.into(), text(k).map_or(Value::Null, Value::String));
    }
    attrs.insert("redirect_uris".into(), json!(list("redirect_uris")));
    attrs.insert("scopes".into(), json!(list("scopes")));
    let tool_config = src.get("lti_tool_configuration").cloned().unwrap_or(Value::Null);
    attrs.insert("lti_tool_configuration".into(), tool_config.clone());
    // validates ..., presence: true
    let mut errors: Vec<(&'static str, String, String)> = Vec::new();
    for k in ["redirect_uris", "initiate_login_uri", "client_name", "jwks_uri", "lti_tool_configuration"] {
        if is_blank(attrs.get(k)) {
            errors.push((k, "can't be blank".into(), "blank".into()));
        }
    }
    if matches!(tool_config, Value::Object(_)) {
        for (attr, message, ty) in super::dynamic_registration::validate_ims_attrs(&attrs) {
            let attr = ["initiate_login_uri", "jwks_uri", "logo_uri", "client_uri", "tos_uri", "policy_uri", "redirect_uris", "lti_tool_configuration", "scopes"]
                .into_iter()
                .find(|a| *a == attr)
                .unwrap_or("base");
            errors.push((attr, message, ty));
        }
    }
    if !errors.is_empty() {
        return Err(Invalid(errors));
    }
    let req = |k: &str| text(k).unwrap_or_default();
    Ok(ExtractedImsFields {
        client_name: req("client_name"),
        jwks_uri: req("jwks_uri"),
        initiate_login_uri: req("initiate_login_uri"),
        redirect_uris: list("redirect_uris"),
        scopes_arr: list("scopes"),
        logo_uri: text("logo_uri"),
        client_uri: text("client_uri"),
        tos_uri: text("tos_uri"),
        policy_uri: text("policy_uri"),
        lti_tool_config_str: tool_config.to_string(),
    })
}

pub(super) async fn apply_update_request(
    e: &Env<'_>,
    acc: &AccountRow,
    reg: &RegistrationFull,
    u: &UpdateRequestRow,
    user_id: i64,
    overlay_data: Option<Map<String, Value>>,
    comment: Option<String>,
) -> Result<Result<(), Invalid>, Fallback> {
    let only_dr = || {
        Fallback::raised(
            "ArgumentError",
            "Only Registration update requests for Dynamic Registrations are currently supported".into(),
        )
    };
    // a jsonb column: always JSON
    let stored: Value = u.lti_ims_registration.as_deref().map_or(Value::Null, |s| serde_json::from_str(s).unwrap_or(Value::Null));
    let ims_list = dev_keys_lti::ims_for_registration(e.pool, reg.id).await?;
    let (new_ims_cfg, old_ims) = match (stored, ims_list.first()) {
        (Value::Null | Value::Bool(false), _) | (_, None) => return Err(only_dr()),
        (Value::Object(m), Some(old)) => (m, old),
        // `new_config["client_name"]` on what isn't a hash
        (Value::Bool(true), _) => return Err(Fallback::raised("NoMethodError", "undefined method '[]' for true".into())),
        (Value::String(t), Some(old)) => {
            // `String#[]`: the key itself where the text contains it
            let m = ["client_name", "jwks_uri", "initiate_login_uri", "redirect_uris", "lti_tool_configuration", "scopes", "logo_uri", "client_uri", "tos_uri", "policy_uri"]
                .into_iter()
                .filter(|k| t.contains(k))
                .map(|k| (k.to_string(), Value::String(k.to_string())))
                .collect();
            (m, old)
        }
        (Value::Number(n), _) if n.is_f64() => {
            return Err(Fallback::raised("NoMethodError", "undefined method '[]' for an instance of Float".into()));
        }
        (Value::Number(_) | Value::Array(_), _) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()));
        }
    };
    let parts = grows::registration_parts(e.pool, reg.id).await?;
    let dk_id = *parts
        .developer_keys
        .first()
        .ok_or_else(|| Fallback::nil_method("current_tracked_attributes"))?;
    let dk = reg_rows::developer_key_full(e.pool, dk_id)
        .await?
        .ok_or_else(|| Fallback::nil_method("current_tracked_attributes"))?;

    let ExtractedImsFields {
        client_name,
        jwks_uri,
        initiate_login_uri,
        redirect_uris,
        scopes_arr,
        logo_uri,
        client_uri,
        tos_uri,
        policy_uri,
        lti_tool_config_str,
    } = match extract_ims_fields(&new_ims_cfg) {
        Ok(f) => f,
        Err(invalid) => return Ok(Err(invalid)),
    };

    // Build post-IMS-update ImsRegistration struct for snapshot & inner UpdateRegistrationService
    let mut updated_ims = old_ims.clone();
    updated_ims.client_name = client_name.clone();
    updated_ims.jwks_uri = jwks_uri.clone();
    updated_ims.initiate_login_uri = initiate_login_uri.clone();
    updated_ims.redirect_uris = redirect_uris.clone();
    updated_ims.lti_tool_configuration = lti_tool_config_str.clone();
    updated_ims.scopes = scopes_arr.clone();
    updated_ims.logo_uri = logo_uri.clone();
    updated_ims.client_uri = client_uri.clone();
    updated_ims.tos_uri = tos_uri.clone();
    updated_ims.policy_uri = policy_uri.clone();

    // Outer snapshot BEFORE any change
    let existing_ctx_ov = reg_rows::find_overlay(e.pool, reg.id, acc.id).await?;
    let existing_reg_ov = if reg.account_id == acc.id {
        existing_ctx_ov.clone()
    } else {
        reg_rows::find_overlay(e.pool, reg.id, reg.account_id).await?
    };
    let existing_sa_ov = if reg.account_id == e.site_admin && acc.id != e.site_admin {
        reg_rows::find_overlay(e.pool, reg.id, e.site_admin).await?
    } else {
        None
    };
    let outer_old_base = lti_config::internal_lti_configuration(old_ims)?;
    let old_ctx_ov_map = match &existing_ctx_ov {
        Some(o) => Some(parse_overlay_map(&o.data)?),
        None => match &existing_sa_ov {
            Some(o) => Some(parse_overlay_map(&o.data)?),
            None => None,
        },
    };
    let old_reg_ov_map = match &existing_reg_ov {
        Some(o) => Some(parse_overlay_map(&o.data)?),
        None => None,
    };
    let outer_old_snap = build_snapshot(reg, &outer_old_base, old_reg_ov_map.as_ref(), old_ctx_ov_map.as_ref(), &dk)?;

    // Build params for inner UpdateRegistrationService
    let mut reg_params = Map::new();
    reg_params.insert("name".into(), Value::String(client_name.clone()));
    let mut dev_key_params = Map::new();
    dev_key_params.insert("name".into(), Value::String(client_name.clone()));
    if let Some(ref v) = logo_uri {
        dev_key_params.insert("icon_url".into(), Value::String(v.clone()));
    }
    dev_key_params.insert("oidc_initiation_url".into(), Value::String(initiate_login_uri.clone()));
    dev_key_params.insert("public_jwk_url".into(), Value::String(jwks_uri.clone()));
    dev_key_params.insert("redirect_uris".into(), json!(redirect_uris));
    dev_key_params.insert("scopes".into(), json!(scopes_arr));

    // Plan inner UpdateRegistrationService against the UPDATED ims_registration!
    let inner_plan = plan_update(
        e.site_admin,
        acc,
        reg,
        &dk,
        None,
        Some(&updated_ims),
        existing_ctx_ov.as_ref(),
        existing_reg_ov.as_ref(),
        existing_sa_ov.as_ref(),
        Some(user_id),
        UpdateInput {
            reg_params,
            config_params: None,
            overlay_params: overlay_data,
            dev_key_params,
            comment: None,
        },
    )
    .await?;
    let inner_plan = match inner_plan {
        Ok(p) => p,
        Err(invalid) => return Ok(Err(invalid)),
    };
    if let Some(invalid) = history_comment_invalid(&outer_old_snap, &inner_plan.new_snap, comment.as_deref()) {
        return Ok(Err(invalid));
    }

    let shard = canvas_db::default_shard_id(e.pool).await?;
    let now = e.call.ctx.clock.now_naive();
    let today = crate::time_parse::request_zone(&e.call.ctx).await?.today(now);
    let root_id = acc.resolved_root_id();
    let app_id = resolve_app_id(e, reg.id, reg.account_id, root_id).await?;

    let mut tx = e.pool.begin().await?;
    reg_rows::update_ims_registration(
        &mut *tx,
        old_ims.id,
        &ImsRegistrationUpdate {
            client_name: &client_name,
            jwks_uri: &jwks_uri,
            initiate_login_uri: &initiate_login_uri,
            redirect_uris: &redirect_uris,
            lti_tool_configuration: &lti_tool_config_str,
            scopes: &scopes_arr,
            logo_uri: logo_uri.as_deref(),
            client_uri: client_uri.as_deref(),
            tos_uri: tos_uri.as_deref(),
            policy_uri: policy_uri.as_deref(),
        },
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    // Inner UpdateRegistrationService (also writes nested `manual_edit` history entry if inner diff present)
    let jobs = execute_update_tx(
        &mut *tx,
        e.call.ctx.app.test_mode,
        e.site_admin,
        acc,
        reg,
        &dk,
        None,
        &inner_plan,
        app_id,
        Some(user_id),
        now,
        shard,
    )
    .await
    .map_err(Fallback::after_write)?;

    // Outer `registration_update` history entry
    write_history_diff_tx(
        &mut *tx,
        &outer_old_snap,
        &inner_plan.new_snap,
        reg.id,
        app_id,
        root_id,
        Some(user_id),
        comment.as_deref(),
        "registration_update",
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    reg_rows::accept_update_request(&mut *tx, u.id, today, now)
        .await
        .map_err(Fallback::after_write)?;

    for (job, opts) in &jobs {
        rjob::enqueue(&mut *tx, job, opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    clear_multi_cache_for_reg(
        e.call.ctx.app.test_mode,
        shard,
        reg.id,
        dk.id,
        dk.vendor_code.as_deref(),
        acc.id == e.site_admin || reg.account_id == e.site_admin,
    );
    Ok(Ok(()))
}

// ============================================================================
// Service 5: Lti::Registration#destroy
// ============================================================================

pub(super) async fn destroy_registration(e: &Env<'_>, acc: &AccountRow, reg: &RegistrationFull) -> Result<Result<(), Invalid>, Fallback> {
    let templates = e.account_flag(acc.resolved_root_id(), "lti_registrations_templates").await?;
    let parts = grows::registration_parts(e.pool, reg.id).await?;
    let dk = match parts.developer_keys.first().copied() {
        Some(id) => reg_rows::developer_key_full(e.pool, id).await?,
        None => None,
    };
    let dkabs = match &dk {
        Some(d) if reg.template_registration_id.is_none() => reg_rows::active_dkabs_for_key(e.pool, d.id).await?,
        _ => Vec::new(),
    };
    let deployments = reg_rows::deployment_ids_for_reg(e.pool, reg.id, templates).await?;
    let mut planned_destroys = Vec::with_capacity(deployments.len());
    for (dep_id, _, _) in &deployments {
        let Some(tool) = db::find_external_tool(e.pool, *dep_id).await? else {
            continue;
        };
        match super::deployment_writes::plan_tool_destroy(e, &tool).await? {
            Ok(plan) => planned_destroys.push(plan),
            Err(invalid) => return Ok(Err(invalid)),
        }
    }
    let shard = canvas_db::default_shard_id(e.pool).await?;
    let now = e.call.ctx.clock.now_naive();

    let mut tx = e.pool.begin().await?;
    reg_rows::soft_delete_tool_configs_for_reg(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;
    reg_rows::soft_delete_ims_for_reg(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;

    let mut jobs = Vec::new();
    if reg.template_registration_id.is_none() {
        if let Some(ref d) = dk {
            for (dkab_id, dkab_account_id) in &dkabs {
                reg_rows::soft_delete_dkab(&mut *tx, *dkab_id, now)
                    .await
                    .map_err(Fallback::after_write)?;
                if d.has_tool_configuration {
                    jobs.push(dk_manage_job(
                        d.id,
                        d.account_id,
                        "disable_tools_on_active_shard!",
                        Some(*dkab_account_id),
                        e.site_admin,
                        now,
                        shard,
                    ));
                }
            }
            if d.workflow_state != "deleted" {
                reg_rows::soft_delete_developer_key(&mut *tx, d.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
                if d.has_tool_configuration {
                    jobs.push(dk_manage_job(
                        d.id,
                        d.account_id,
                        "destroy_tools_from_active_shard!",
                        d.account_id,
                        e.site_admin,
                        now,
                        shard,
                    ));
                }
            }
        }
    }

    reg_rows::soft_delete_reg_bindings_for_reg(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;

    for d in &planned_destroys {
        super::deployment_writes::write_tool_destroy(&mut *tx, d, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    reg_rows::soft_delete_registration(&mut *tx, reg.id, now)
        .await
        .map_err(Fallback::after_write)?;

    for (job, opts) in &jobs {
        rjob::enqueue(&mut *tx, job, opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;

    for d in &planned_destroys {
        super::deployment_writes::touch_after_tool_destroy(e, d, now).await?;
    }
    if let Some(ref d) = dk {
        clear_multi_cache_for_reg(
            e.call.ctx.app.test_mode,
            shard,
            reg.id,
            d.id,
            d.vendor_code.as_deref(),
            acc.id == e.site_admin || reg.account_id == e.site_admin,
        );
    }
    Ok(Ok(()))
}

// ============================================================================
// Service 6: Dynamic Registration initial deployment + unsaved auto-accept update
// ============================================================================

#[allow(clippy::too_many_arguments)]
pub(super) async fn create_initial_ims_deployment_in_tx(
    pool: &PgPool,
    tx: &mut canvas_db::PgConnection,
    root_account: &AccountRow,
    reg_id: i64,
    dk_id: i64,
    ims: &ImsRegistration,
    unified_tool_id: Option<&str>,
    current_user_id: Option<i64>,
    now: NaiveDateTime,
    shard: i64,
) -> Result<(i64, (RubyJob, RubyOptions)), Fallback> {
    let ic = lti_config::internal_lti_configuration(ims)?;
    let privacy_level = ic
        .get("privacy_level")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PRIVACY_LEVEL);
    let prepared = match prepare_new_external_tool_with_app(
        pool,
        reg_id,
        Some(reg_id),
        Some(dk_id),
        privacy_level,
        unified_tool_id,
        &[],
        &ic,
        DeployContext::Account {
            id: root_account.id,
            root_account_id: root_account.resolved_root_id(),
        },
        Some(false),
        false,
    )
    .await?
    {
        Ok(p) => p,
        Err(_) => return Err(Fallback::AFTER_WRITE),
    };
    write_new_external_tool(tx, &prepared, current_user_id, now, shard)
        .await
        .map_err(Fallback::after_write)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn apply_unsaved_dr_update(
    pool: &PgPool,
    test_mode: bool,
    shard: i64,
    site_admin: i64,
    root_account: &AccountRow,
    reg: &RegistrationFull,
    old_ims: &ImsRegistration,
    uuid: Option<&str>,
    created_by_id: Option<i64>,
    reg_attrs: &Map<String, Value>,
    now: NaiveDateTime,
) -> Result<Result<(), Invalid>, Fallback> {
    let dk = reg_rows::developer_key_full(pool, old_ims.developer_key_id)
        .await?
        .ok_or_else(|| Fallback::nil_method("current_tracked_attributes"))?;

    let ExtractedImsFields {
        client_name,
        jwks_uri,
        initiate_login_uri,
        redirect_uris,
        scopes_arr,
        logo_uri,
        client_uri,
        tos_uri,
        policy_uri,
        lti_tool_config_str,
    } = match extract_ims_fields(reg_attrs) {
        Ok(f) => f,
        Err(invalid) => return Ok(Err(invalid)),
    };

    let mut updated_ims = old_ims.clone();
    updated_ims.client_name = client_name.clone();
    updated_ims.jwks_uri = jwks_uri.clone();
    updated_ims.initiate_login_uri = initiate_login_uri.clone();
    updated_ims.redirect_uris = redirect_uris.clone();
    updated_ims.lti_tool_configuration = lti_tool_config_str.clone();
    updated_ims.scopes = scopes_arr.clone();
    updated_ims.logo_uri = logo_uri.clone();
    updated_ims.client_uri = client_uri.clone();
    updated_ims.tos_uri = tos_uri.clone();
    updated_ims.policy_uri = policy_uri.clone();

    let existing_ctx_ov = reg_rows::find_overlay(pool, reg.id, root_account.id).await?;
    let existing_reg_ov = if reg.account_id == root_account.id {
        existing_ctx_ov.clone()
    } else {
        reg_rows::find_overlay(pool, reg.id, reg.account_id).await?
    };
    let existing_sa_ov = if reg.account_id == site_admin && root_account.id != site_admin {
        reg_rows::find_overlay(pool, reg.id, site_admin).await?
    } else {
        None
    };
    let outer_old_base = lti_config::internal_lti_configuration(old_ims)?;
    let old_ctx_ov_map = match &existing_ctx_ov {
        Some(o) => Some(parse_overlay_map(&o.data)?),
        None => match &existing_sa_ov {
            Some(o) => Some(parse_overlay_map(&o.data)?),
            None => None,
        },
    };
    let old_reg_ov_map = match &existing_reg_ov {
        Some(o) => Some(parse_overlay_map(&o.data)?),
        None => None,
    };
    let outer_old_snap = build_snapshot(reg, &outer_old_base, old_reg_ov_map.as_ref(), old_ctx_ov_map.as_ref(), &dk)?;

    let mut reg_params = Map::new();
    reg_params.insert("name".into(), Value::String(client_name.clone()));
    let mut dev_key_params = Map::new();
    dev_key_params.insert("name".into(), Value::String(client_name.clone()));
    if let Some(ref v) = logo_uri {
        dev_key_params.insert("icon_url".into(), Value::String(v.clone()));
    }
    dev_key_params.insert("oidc_initiation_url".into(), Value::String(initiate_login_uri.clone()));
    dev_key_params.insert("public_jwk_url".into(), Value::String(jwks_uri.clone()));
    dev_key_params.insert("redirect_uris".into(), json!(redirect_uris));
    dev_key_params.insert("scopes".into(), json!(scopes_arr));

    let inner_plan = plan_update(
        site_admin,
        root_account,
        reg,
        &dk,
        None,
        Some(&updated_ims),
        existing_ctx_ov.as_ref(),
        existing_reg_ov.as_ref(),
        existing_sa_ov.as_ref(),
        None,
        UpdateInput {
            reg_params,
            config_params: None,
            overlay_params: None,
            dev_key_params,
            comment: None,
        },
    )
    .await?;
    let inner_plan = match inner_plan {
        Ok(p) => p,
        Err(invalid) => return Ok(Err(invalid)),
    };

    let root_id = root_account.resolved_root_id();
    let app_id = Some(reg.id);
    let today = now.date();
    let ur_json = Value::Object(reg_attrs.clone()).to_string();

    let mut tx = pool.begin().await?;
    reg_rows::update_ims_registration(
        &mut *tx,
        old_ims.id,
        &ImsRegistrationUpdate {
            client_name: &client_name,
            jwks_uri: &jwks_uri,
            initiate_login_uri: &initiate_login_uri,
            redirect_uris: &redirect_uris,
            lti_tool_configuration: &lti_tool_config_str,
            scopes: &scopes_arr,
            logo_uri: logo_uri.as_deref(),
            client_uri: client_uri.as_deref(),
            tos_uri: tos_uri.as_deref(),
            policy_uri: policy_uri.as_deref(),
        },
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    let jobs = execute_update_tx(
        &mut *tx,
        test_mode,
        site_admin,
        root_account,
        reg,
        &dk,
        None,
        &inner_plan,
        app_id,
        None,
        now,
        shard,
    )
    .await
    .map_err(Fallback::after_write)?;

    write_history_diff_tx(
        &mut *tx,
        &outer_old_snap,
        &inner_plan.new_snap,
        reg.id,
        app_id,
        root_id,
        None,
        None,
        "registration_update",
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    reg_rows::insert_update_request(
        &mut *tx,
        &UpdateRequestInsert {
            root_account_id: reg.root_account_id,
            lti_registration_id: reg.id,
            uuid,
            lti_ims_registration: &ur_json,
            created_by_id,
            accepted_at: Some(today),
        },
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    for (job, opts) in &jobs {
        rjob::enqueue(&mut *tx, job, opts, now)
            .await
            .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    clear_multi_cache_for_reg(
        test_mode,
        shard,
        reg.id,
        dk.id,
        dk.vendor_code.as_deref(),
        root_account.id == site_admin || reg.account_id == site_admin,
    );
    Ok(Ok(()))
}
