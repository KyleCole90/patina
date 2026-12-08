//! `Lti::IMS::Registration`'s conversions, as `developer_key_json` prints
//! them: `as_json`, `canvas_configuration`, `to_internal_lti_configuration`,
//! and `Schemas::LtiConfiguration.from_internal_lti_configuration`.
//! Only the no-overlay case: with an overlay row the caller falls back.

use canvas_db::dev_keys_lti::{ImsRegistration, ManualConfiguration};
use chrono::{TimeZone, Utc};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::api::json::time;
use crate::routes::lti::settings::ALL_PLACEMENTS;

const PREFIX: &str = "https://canvas.instructure.com/lti";
const PLACEMENTLESS_MESSAGE_TYPES: &[&str] = &["LtiEulaRequest"];
const VISIBILITY_OPTIONS: &[&str] = &["admins", "members", "public"];

fn ext(name: &str) -> String {
    format!("{PREFIX}/{name}")
}

/// Ruby truthiness of a JSON value.
fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// `Hash#compact` while building: skip nil.
fn put(h: &mut Map<String, Value>, k: &str, v: Option<&Value>) {
    if let Some(v) = v.filter(|v| !v.is_null()) {
        h.insert(k.into(), v.clone());
    }
}

/// Ruby `String#to_i`: leading whitespace, a sign, then digits.
fn str_to_i(s: &str) -> Result<i64, Fallback> {
    let t = s.trim_start();
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
    if t[digits.len()..].starts_with('_') {
        return Err(Fallback("LTI developer key launch size underscore"));
    }
    let n: i64 = if digits.is_empty() { 0 } else { digits.parse().map_err(|_| Fallback("LTI developer key launch size"))? };
    Ok(if neg { -n } else { n })
}

/// `value&.to_i`
fn to_i(v: Option<&Value>) -> Result<Option<Value>, Fallback> {
    Ok(match v {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => Some(Value::Number(n.clone())),
        Some(Value::Number(n)) => Some(json!(n.as_f64().unwrap_or(0.0).trunc() as i64)),
        Some(Value::String(s)) => Some(json!(str_to_i(s)?)),
        Some(_) => return Err(Fallback("LTI developer key launch size type")),
    })
}

fn canvas_placement_name(p: &Value) -> Result<String, Fallback> {
    let Value::String(p) = p else {
        return Err(Fallback("LTI developer key non-string placement"));
    };
    Ok(match p.as_str() {
        "ContentArea" => "link_selection".into(),
        "RichTextEditor" => "editor_button".into(),
        _ => p.strip_prefix(&format!("{PREFIX}/")).unwrap_or(p).to_string(),
    })
}

/// `build_placement_for`
fn build_placement(placement_type: &Value, m: &Map<String, Value>) -> Result<Option<Value>, Fallback> {
    let name = canvas_placement_name(placement_type)?;
    if !ALL_PLACEMENTS.contains(&name.as_str()) {
        return Ok(None);
    }
    let mut h = Map::new();
    h.insert("placement".into(), json!(name));
    h.insert("enabled".into(), json!(true));
    put(&mut h, "message_type", m.get("type"));
    put(&mut h, "text", m.get("label"));
    put(&mut h, "custom_fields", m.get("custom_parameters"));
    put(&mut h, "icon_url", m.get("icon_uri"));
    put(&mut h, "target_link_uri", m.get("target_link_uri"));
    let vis = m.get(&ext("visibility"));
    if truthy(vis) && vis.and_then(Value::as_str).is_some_and(|v| VISIBILITY_OPTIONS.contains(&v)) {
        put(&mut h, "visibility", vis);
    }
    if m.get(&ext("course_navigation/default_enabled")) == Some(&Value::Bool(false)) && name == "course_navigation" {
        h.insert("default".into(), json!("disabled"));
    }
    let display = m.get(&ext("display_type"));
    if display.and_then(Value::as_str) == Some("new_window") {
        h.insert("display_type".into(), json!("default"));
        h.insert("windowTarget".into(), json!("_blank"));
    } else {
        put(&mut h, "display_type", display);
    }
    let (w, ht) = if ["assignment_edit", "post_grades"].contains(&name.as_str()) {
        ("launch_width", "launch_height")
    } else {
        ("selection_width", "selection_height")
    };
    put(&mut h, w, to_i(m.get(&ext("launch_width")))?.as_ref());
    put(&mut h, ht, to_i(m.get(&ext("launch_height")))?.as_ref());
    Ok(Some(Value::Object(h)))
}

fn messages(config: &Map<String, Value>) -> Result<Vec<&Map<String, Value>>, Fallback> {
    match config.get("messages") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(vec![]),
        Some(Value::Array(a)) => a
            .iter()
            .map(|m| m.as_object().ok_or(Fallback("LTI developer key non-hash message")))
            .collect(),
        Some(_) => Err(Fallback("LTI developer key non-array messages")),
    }
}

fn placementless(m: &Map<String, Value>) -> bool {
    m.get("type").and_then(Value::as_str).is_some_and(|t| PLACEMENTLESS_MESSAGE_TYPES.contains(&t))
}

/// `ims_lti_config_to_internal_placement_config`
pub(crate) fn placements(config: &Map<String, Value>) -> Result<Vec<Value>, Fallback> {
    let mut out: Vec<Value> = Vec::new();
    for m in messages(config)? {
        if placementless(m) {
            continue;
        }
        let built: Vec<Value> = match m.get("placements") {
            // `blank?`: nil, false, empty
            None | Some(Value::Null) | Some(Value::Bool(false)) => build_placement(&json!("link_selection"), m)?.into_iter().collect(),
            Some(Value::Array(a)) if a.is_empty() => build_placement(&json!("link_selection"), m)?.into_iter().collect(),
            Some(Value::String(s)) if s.trim().is_empty() => build_placement(&json!("link_selection"), m)?.into_iter().collect(),
            Some(Value::Array(a)) => {
                let mut v = Vec::new();
                for p in a {
                    v.extend(build_placement(p, m)?);
                }
                v
            }
            Some(_) => return Err(Fallback("LTI developer key non-array placements")),
        };
        for p in built {
            if !out.iter().any(|q| q.get("placement") == p.get("placement")) {
                out.push(p);
            }
        }
    }
    Ok(out)
}

/// `ims_lti_config_to_internal_message_settings`, `.presence`
pub(crate) fn message_settings(config: &Map<String, Value>) -> Result<Option<Value>, Fallback> {
    let mut out = Vec::new();
    for m in messages(config)? {
        if !placementless(m) {
            continue;
        }
        let mut h = Map::new();
        put(&mut h, "type", m.get("type"));
        h.insert("enabled".into(), json!(true));
        put(&mut h, "target_link_uri", m.get("target_link_uri"));
        put(&mut h, "custom_fields", m.get("custom_parameters"));
        out.push(Value::Object(h));
    }
    Ok((!out.is_empty()).then_some(Value::Array(out)))
}

/// `Lti::IMS::Registration#privacy_level`
fn privacy_level(config: &Map<String, Value>) -> Result<Value, Fallback> {
    let explicit = config.get(&ext("privacy_level"));
    if truthy(explicit) {
        return Ok(explicit.cloned().unwrap_or(Value::Null));
    }
    let claims: Vec<&str> = match config.get("claims") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => vec![],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        Some(_) => return Err(Fallback("LTI developer key non-array claims")),
    };
    let has = |c: &str| claims.contains(&c);
    let name = has("name") || has("given_name") || has("family_name") || has("https://purl.imsglobal.org/spec/lti/claim/lis");
    let email = has("email");
    Ok(json!(if has("picture") || (name && email) {
        "public"
    } else if name {
        "name_only"
    } else if email {
        "email_only"
    } else {
        "anonymous"
    }))
}

fn config_of(ims: &ImsRegistration) -> Result<Map<String, Value>, Fallback> {
    match serde_json::from_str(&ims.lti_tool_configuration) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(Fallback("LTI developer key non-hash lti_tool_configuration")),
    }
}

fn opt_str(s: &Option<String>) -> Value {
    s.as_deref().map_or(Value::Null, |s| json!(s))
}

/// `Lti::IMS::Registration.to_internal_lti_configuration(self)`, which
/// `Lti::Overlay.apply_to(nil, _)` returns unchanged.
pub fn internal_lti_configuration(ims: &ImsRegistration) -> Result<Map<String, Value>, Fallback> {
    let config = config_of(ims)?;
    let mut h = Map::new();
    h.insert("title".into(), json!(ims.client_name));
    put(&mut h, "description", config.get("description"));
    put(&mut h, "custom_fields", config.get("custom_parameters"));
    put(&mut h, "target_link_uri", config.get("target_link_uri"));
    h.insert("oidc_initiation_url".into(), json!(ims.initiate_login_uri));
    h.insert("public_jwk_url".into(), json!(ims.jwks_uri));
    h.insert("scopes".into(), json!(ims.scopes));
    h.insert("redirect_uris".into(), json!(ims.redirect_uris));
    put(&mut h, "domain", config.get("domain"));
    put(&mut h, "tool_id", config.get(&ext("tool_id")));
    h.insert("privacy_level".into(), privacy_level(&config)?);
    h.insert("placements".into(), Value::Array(placements(&config)?));
    let mut ls = Map::new();
    put(&mut ls, "icon_url", Some(&opt_str(&ims.logo_uri)));
    ls.insert("text".into(), json!(ims.client_name));
    put(&mut ls, "content_migration", config.get(&ext("content_migration")));
    put(&mut ls, "message_settings", message_settings(&config)?.as_ref());
    h.insert("launch_settings".into(), Value::Object(ls));
    Ok(h)
}

/// `Lti::ToolConfiguration#internal_lti_configuration` (every key, nil
/// included), which `Lti::Overlay.apply_to(nil, _)` returns unchanged.
pub fn manual_internal_lti_configuration(c: &ManualConfiguration) -> Map<String, Value> {
    let jsonb = |t: &Option<String>| -> Value {
        t.as_deref().map_or(Value::Null, |t| serde_json::from_str(t).expect("Postgres prints jsonb as JSON"))
    };
    let mut h = Map::new();
    h.insert("title".into(), opt_str(&c.title));
    h.insert("description".into(), opt_str(&c.description));
    h.insert("domain".into(), opt_str(&c.domain));
    h.insert("tool_id".into(), opt_str(&c.tool_id));
    h.insert("privacy_level".into(), opt_str(&c.privacy_level));
    h.insert("target_link_uri".into(), opt_str(&c.target_link_uri));
    h.insert("oidc_initiation_url".into(), opt_str(&c.oidc_initiation_url));
    h.insert("oidc_initiation_urls".into(), jsonb(&c.oidc_initiation_urls));
    h.insert("public_jwk_url".into(), opt_str(&c.public_jwk_url));
    h.insert("public_jwk".into(), jsonb(&c.public_jwk));
    h.insert("custom_fields".into(), jsonb(&c.custom_fields));
    h.insert("scopes".into(), c.scopes.as_ref().map_or(Value::Null, |v| json!(v)));
    h.insert("redirect_uris".into(), c.redirect_uris.as_ref().map_or(Value::Null, |v| json!(v)));
    h.insert("launch_settings".into(), jsonb(&c.launch_settings));
    h.insert("placements".into(), jsonb(&c.placements));
    h
}

/// `Schemas::LtiConfiguration.from_internal_lti_configuration`
pub fn from_internal(mut config: Map<String, Value>) -> Result<Value, Fallback> {
    let Some(Value::Object(mut settings)) = config.shift_remove("launch_settings") else {
        return Err(Fallback("LTI developer key internal config without launch_settings"));
    };
    settings.insert("placements".into(), config.shift_remove("placements").unwrap_or(Value::Null));
    if config.shift_remove("vendor_extensions").is_some() {
        return Err(Fallback("LTI developer key vendor_extensions"));
    }
    let mut canvas_ext = Map::new();
    for k in ["domain", "tool_id", "privacy_level"] {
        if let Some(v) = config.shift_remove(k) {
            canvas_ext.insert(k.into(), v);
        }
    }
    canvas_ext.insert("platform".into(), json!("canvas.instructure.com"));
    canvas_ext.insert("settings".into(), Value::Object(settings));
    config.insert("extensions".into(), json!([canvas_ext]));
    config.shift_remove("redirect_uris");
    Ok(Value::Object(config))
}

/// `Lti::IMS::Registration#canvas_configuration`
fn canvas_configuration(ims: &ImsRegistration) -> Result<Value, Fallback> {
    let config = config_of(ims)?;
    let privacy = privacy_level(&config)?;
    let get = |k: &str| config.get(k).cloned().unwrap_or(Value::Null);
    let mut settings = Map::new();
    settings.insert("text".into(), json!(ims.client_name));
    put(&mut settings, "icon_url", Some(&opt_str(&ims.logo_uri)));
    settings.insert("platform".into(), json!("canvas.instructure.com"));
    settings.insert("placements".into(), Value::Array(placements(&config)?));
    put(&mut settings, "message_settings", message_settings(&config)?.as_ref());
    Ok(json!({
        "title": ims.client_name,
        "scopes": ims.scopes,
        "public_jwk_url": ims.jwks_uri,
        "description": get("description"),
        "custom_fields": get("custom_parameters"),
        "target_link_uri": get("target_link_uri"),
        "oidc_initiation_url": ims.initiate_login_uri,
        "url": get("target_link_uri"),
        "privacy_level": privacy,
        "extensions": [{
            "domain": get("domain"),
            "platform": "canvas.instructure.com",
            "tool_id": config.get(&ext("tool_id")).cloned().unwrap_or(Value::Null),
            "privacy_level": privacy,
            "settings": settings,
        }],
    }))
}

/// `Lti::IMS::Registration#as_json` with no context: `tool_configuration`
/// is the `lti_registration`'s, whose IMS registration is this one.
pub fn ims_as_json(ims: &ImsRegistration, global: impl Fn(i64) -> i64) -> Result<Value, Fallback> {
    let at = |t| json!(time(Utc.from_utc_datetime(&t)));
    let config: Value = serde_json::from_str(&ims.lti_tool_configuration).map_err(|_| Fallback("lti_tool_configuration json"))?;
    Ok(json!({
        "id": global(ims.id).to_string(),
        "lti_registration_id": ims.lti_registration_id.map(|id| global(id).to_string()).unwrap_or_default(),
        "developer_key_id": global(ims.developer_key_id).to_string(),
        "lti_tool_configuration": config,
        "application_type": "web",
        "grant_types": ["client_credentials", "implicit"],
        "response_types": ["id_token"],
        "redirect_uris": ims.redirect_uris,
        "initiate_login_uri": ims.initiate_login_uri,
        "client_name": ims.client_name,
        "jwks_uri": ims.jwks_uri,
        "logo_uri": ims.logo_uri,
        "token_endpoint_auth_method": "private_key_jwt",
        "contacts": ims.contacts,
        "client_uri": ims.client_uri,
        "policy_uri": ims.policy_uri,
        "tos_uri": ims.tos_uri,
        "scopes": ims.scopes,
        "created_at": at(ims.created_at),
        "updated_at": at(ims.updated_at),
        "guid": ims.guid,
        "tool_configuration": from_internal(internal_lti_configuration(ims)?)?,
        "default_configuration": canvas_configuration(ims)?,
        "registration_url": ims.registration_url,
    }))
}
