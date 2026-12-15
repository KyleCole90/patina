//! `Lti::IMS::Registration`'s conversions, as `developer_key_json` prints
//! them: `as_json`, `canvas_configuration`, `to_internal_lti_configuration`,
//! and `Schemas::LtiConfiguration.from_internal_lti_configuration`.

use std::borrow::Cow;
use canvas_db::dev_keys_lti::{ImsRegistration, ManualConfiguration};
use chrono::{TimeZone, Utc};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::api::json::time;
use crate::routes::lti::settings::ALL_PLACEMENTS;

pub const PREFIX: &str = "https://canvas.instructure.com/lti";
pub const PLACEMENTLESS_MESSAGE_TYPES: &[&str] = &["LtiEulaRequest"];
pub const VISIBILITY_OPTIONS: &[&str] = &["admins", "members", "public"];

pub fn ext(name: &str) -> String {
    format!("{PREFIX}/{name}")
}

/// Ruby truthiness of a JSON value.
pub fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// `Hash#compact` while building: skip nil.
pub fn put(h: &mut Map<String, Value>, k: &str, v: Option<&Value>) {
    if let Some(v) = v.filter(|v| !v.is_null()) {
        h.insert(k.into(), v.clone());
    }
}

pub fn no_method(method: &str, value: &Value) -> Fallback {
    let receiver = crate::routes::lti::json_receiver(value);
    Fallback::raised("NoMethodError", format!("undefined method '{method}' for {receiver}"))
}

/// Ruby `String#to_i` accepts one underscore between digits.
pub fn str_to_i(s: &str) -> Result<Value, Fallback> {
    let text = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let mut digits = String::new();
    for c in text.strip_prefix(['+', '-']).unwrap_or(text).chars() {
        match c {
            '0'..='9' => digits.push(c),
            '_' if !digits.is_empty() && !digits.ends_with('_') => digits.push(c),
            _ => break,
        }
    }
    let digits = digits.replace('_', "");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Ok(json!(0));
    }
    let signed = if text.starts_with('-') { format!("-{digits}") } else { digits.to_string() };
    serde_json::from_str(&signed).map_err(crate::api::raised::db_err)
}

/// `value&.to_i`
pub fn to_i(v: Option<&Value>) -> Result<Option<Value>, Fallback> {
    Ok(match v {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => Some(Value::Number(n.clone())),
        Some(Value::Number(n)) => Some(json!(n.as_f64().unwrap_or(0.0).trunc() as i64)),
        Some(Value::String(s)) => Some(str_to_i(s)?),
        Some(v) => return Err(no_method("to_i", v)),
    })
}

pub fn canvas_placement_name(p: &Value) -> Result<String, Fallback> {
    let Value::String(p) = p else {
        return Err(no_method("start_with?", p));
    };
    Ok(match p.as_str() {
        "ContentArea" => "link_selection".into(),
        "RichTextEditor" => "editor_button".into(),
        _ => p.strip_prefix(&format!("{PREFIX}/")).unwrap_or(p).to_string(),
    })
}

/// `build_placement_for`
pub fn build_placement(placement_type: &Value, m: &Map<String, Value>) -> Result<Option<Value>, Fallback> {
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

pub fn string_index(v: &Value) -> Fallback {
    match v {
        Value::Array(_) => Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()),
        Value::Number(n) if !n.is_f64() => Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()),
        _ => no_method("[]", v),
    }
}

pub fn messages(config: &Map<String, Value>) -> Result<Vec<Cow<'_, Map<String, Value>>>, Fallback> {
    match config.get("messages") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(vec![]),
        Some(Value::Array(a)) => a.iter().map(|m| match m {
            Value::Object(h) => Ok(Cow::Borrowed(h)),
            // String#[] returns the matching substring or nil.
            Value::String(s) => {
                let mut h = Map::new();
                for key in ["type", "placements", "label", "custom_parameters", "icon_uri", "target_link_uri"] {
                    if s.contains(key) {
                        h.insert(key.into(), json!(key));
                    }
                }
                Ok(Cow::Owned(h))
            }
            other => Err(string_index(other)),
        }).collect(),
        Some(Value::Object(h)) if h.is_empty() => Ok(vec![]),
        Some(Value::Object(_)) => Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into())),
        Some(v) => Err(no_method("map", v)),
    }
}

pub fn placementless(m: &Map<String, Value>) -> bool {
    m.get("type").and_then(Value::as_str).is_some_and(|t| PLACEMENTLESS_MESSAGE_TYPES.contains(&t))
}

/// `ims_lti_config_to_internal_placement_config`
pub fn placements(config: &Map<String, Value>) -> Result<Vec<Value>, Fallback> {
    let mut out: Vec<Value> = Vec::new();
    for m in &messages(config)? {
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
            Some(Value::Object(h)) if h.is_empty() => build_placement(&json!("link_selection"), m)?.into_iter().collect(),
            Some(Value::Object(_)) => return Err(no_method("start_with?", &json!([]))),
            Some(v) => return Err(no_method("flat_map", v)),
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
pub fn message_settings(config: &Map<String, Value>) -> Result<Option<Value>, Fallback> {
    let mut out = Vec::new();
    for m in &messages(config)? {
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
pub fn privacy_level(config: &Map<String, Value>) -> Result<Value, Fallback> {
    let claims = config.get("claims");
    let has = |c: &str| match claims {
        Some(Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(c)),
        Some(Value::Object(h)) => h.contains_key(c),
        Some(Value::String(s)) => s.contains(c),
        _ => false,
    };
    if let Some(v @ (Value::Number(_) | Value::Bool(true))) = claims {
        return Err(no_method("include?", v));
    }
    let explicit = config.get(&ext("privacy_level"));
    if truthy(explicit) {
        return Ok(explicit.cloned().unwrap_or(Value::Null));
    }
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

pub fn config_of(ims: &ImsRegistration) -> Result<Map<String, Value>, Fallback> {
    match serde_json::from_str(&ims.lti_tool_configuration).map_err(crate::api::raised::db_err)? {
        Value::Object(m) => Ok(m),
        Value::String(_) => Err(Fallback::raised("TypeError", "String does not have #dig method".into())),
        v => Err(string_index(&v)),
    }
}

pub fn opt_str(s: &Option<String>) -> Value {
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
    let mut settings = match config.shift_remove("launch_settings").unwrap_or(Value::Null) {
        Value::Object(m) => m,
        v => return Err(no_method("deep_symbolize_keys", &v)),
    };
    settings.insert("placements".into(), config.shift_remove("placements").unwrap_or(Value::Null));
    let vendor = config.shift_remove("vendor_extensions");
    let mut canvas_ext = Map::new();
    for k in ["domain", "tool_id", "privacy_level"] {
        if let Some(v) = config.shift_remove(k) {
            canvas_ext.insert(k.into(), v);
        }
    }
    canvas_ext.insert("platform".into(), json!("canvas.instructure.com"));
    canvas_ext.insert("settings".into(), Value::Object(settings));
    let mut extensions = vec![Value::Object(canvas_ext)];
    match vendor {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                if !item.is_object() {
                    return Err(no_method("deep_symbolize_keys", &item));
                }
                extensions.push(item);
            }
        }
        Some(Value::Object(h)) if h.is_empty() => {}
        Some(Value::Object(_)) => return Err(no_method("deep_symbolize_keys", &json!([]))),
        Some(v) => return Err(no_method("deep_symbolize_keys", &v)),
    }
    config.insert("extensions".into(), Value::Array(extensions));
    config.shift_remove("redirect_uris");
    Ok(Value::Object(config))
}

/// `Lti::IMS::Registration#canvas_configuration`
pub fn canvas_configuration(ims: &ImsRegistration) -> Result<Value, Fallback> {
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
    ims_with_config(ims, global, from_internal(internal_lti_configuration(ims)?)?)
}

pub fn ims_with_config(ims: &ImsRegistration, global: impl Fn(i64) -> i64, tool_config: Value) -> Result<Value, Fallback> {
    let at = |t| json!(time(Utc.from_utc_datetime(&t)));
    let config: Value = serde_json::from_str(&ims.lti_tool_configuration).map_err(crate::api::raised::db_err)?;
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
        "tool_configuration": tool_config,
        "default_configuration": canvas_configuration(ims)?,
        "registration_url": ims.registration_url,
    }))
}
