//! The ims-lti gem's `IMS::LTI::Models` for a tool proxy (`LTIModel#from_json`
//! and `#as_json`) and the `ToolProxyValidator` checks Canvas runs on one.
//! Values stay Ruby-typed ([`Y`]) so `as_json` keeps the symbol keys and
//! `Time`s that `serialize :raw_data` dumps.

use canvas_core::yaml::{Time, Value as Y};
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Value, json};

use super::super::{
    reg_services::{ar_string, no_method, ruby_to_s},
    settings::yaml_to_json,
};
use crate::{api::Fallback, time_parse};

fn missing(method: &str, v: Option<&Y>) -> Fallback {
    no_method(method, &yaml_to_json(v.unwrap_or(&Y::Nil)))
}

#[derive(Clone, Copy)]
enum Kind {
    Plain,
    /// `json_key:`
    Key(&'static str),
    /// `relation:`
    Rel(&'static Class),
    /// `json_converter: TimeJSONConverter`
    Time,
}

pub struct Class {
    name: &'static str,
    attrs: &'static [(&'static str, Kind)],
}

impl std::fmt::Debug for Class {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

use Kind::{Key, Plain, Rel};

pub static TOOL_PROXY: Class = Class {
    name: "ToolProxy",
    attrs: &[
        ("lti_version", Plain),
        ("tool_proxy_guid", Plain),
        ("custom", Plain),
        ("custom_url", Plain),
        ("enabled_capability", Plain),
        ("tc_half_shared_secret", Plain),
        ("context", Key("@context")),
        ("type", Key("@type")),
        ("id", Key("@id")),
        ("tool_consumer_profile", Plain),
        ("tool_profile", Rel(&TOOL_PROFILE)),
        ("security_contract", Rel(&SECURITY_CONTRACT)),
    ],
};
static TOOL_PROFILE: Class = Class {
    name: "ToolProfile",
    attrs: &[
        ("lti_version", Plain),
        ("id", Key("@id")),
        ("product_instance", Rel(&PRODUCT_INSTANCE)),
        ("base_url_choice", Rel(&BASE_URL_CHOICE)),
        ("resource_handler", Rel(&RESOURCE_HANDLER)),
        ("message", Rel(&MESSAGE_HANDLER)),
        ("service_offered", Rel(&REST_SERVICE)),
        ("security_profile", Rel(&SECURITY_PROFILE)),
    ],
};
static PRODUCT_INSTANCE: Class = Class {
    name: "ProductInstance",
    attrs: &[
        ("guid", Plain),
        ("product_info", Rel(&PRODUCT_INFO)),
        ("service_owner", Rel(&SERVICE_OWNER)),
        ("service_provider", Rel(&SERVICE_PROVIDER)),
        ("support", Rel(&CONTACT)),
    ],
};
static PRODUCT_INFO: Class = Class {
    name: "ProductInfo",
    attrs: &[
        ("product_version", Plain),
        ("product_family", Rel(&PRODUCT_FAMILY)),
        ("description", Rel(&LOCALIZED_TEXT)),
        ("product_name", Rel(&LOCALIZED_NAME)),
        ("technical_description", Rel(&LOCALIZED_TEXT)),
    ],
};
static PRODUCT_FAMILY: Class = Class {
    name: "ProductFamily",
    attrs: &[("code", Plain), ("id", Key("@id")), ("vendor", Rel(&VENDOR))],
};
static VENDOR: Class = Class {
    name: "Vendor",
    attrs: &[
        ("code", Plain),
        ("website", Plain),
        ("id", Key("@id")),
        ("contact", Rel(&CONTACT)),
        ("vendor_name", Rel(&LOCALIZED_NAME)),
        ("description", Rel(&LOCALIZED_TEXT)),
        ("timestamp", Kind::Time),
    ],
};
static CONTACT: Class = Class { name: "Contact", attrs: &[("email", Plain)] };
static LOCALIZED_NAME: Class = Class { name: "LocalizedName", attrs: &[("default_value", Plain), ("key", Plain)] };
static LOCALIZED_TEXT: Class = Class { name: "LocalizedText", attrs: &[("default_value", Plain), ("key", Plain)] };
static SERVICE_OWNER: Class = Class {
    name: "ServiceOwner",
    attrs: &[
        ("id", Key("@id")),
        ("description", Rel(&LOCALIZED_TEXT)),
        ("timestamp", Kind::Time),
        ("service_owner_name", Rel(&LOCALIZED_NAME)),
        ("support", Rel(&CONTACT)),
    ],
};
static SERVICE_PROVIDER: Class = Class {
    name: "ServiceProvider",
    attrs: &[
        ("guid", Plain),
        ("id", Key("@id")),
        ("service_provider_name", Rel(&LOCALIZED_NAME)),
        ("description", Rel(&LOCALIZED_TEXT)),
        ("support", Rel(&CONTACT)),
        ("timestamp", Kind::Time),
    ],
};
static BASE_URL_CHOICE: Class = Class {
    name: "BaseUrlChoice",
    attrs: &[("default_base_url", Plain), ("secure_base_url", Plain), ("selector", Rel(&BASE_URL_SELECTOR))],
};
static BASE_URL_SELECTOR: Class = Class { name: "BaseUrlSelector", attrs: &[("applies_to", Plain)] };
pub static RESOURCE_HANDLER: Class = Class {
    name: "ResourceHandler",
    attrs: &[
        ("resource_type", Rel(&RESOURCE_TYPE)),
        ("resource_name", Rel(&LOCALIZED_NAME)),
        ("description", Rel(&LOCALIZED_TEXT)),
        ("message", Rel(&MESSAGE_HANDLER)),
        ("icon_info", Rel(&ICON_INFO)),
    ],
};
static RESOURCE_TYPE: Class = Class { name: "ResourceType", attrs: &[("code", Plain)] };
static MESSAGE_HANDLER: Class = Class {
    name: "MessageHandler",
    attrs: &[("message_type", Plain), ("path", Plain), ("enabled_capability", Plain), ("parameter", Rel(&PARAMETER))],
};
static PARAMETER: Class = Class { name: "Parameter", attrs: &[("name", Plain), ("variable", Plain), ("fixed", Plain)] };
static ICON_INFO: Class = Class {
    name: "IconInfo",
    attrs: &[("key", Plain), ("icon_style", Plain), ("default_location", Rel(&ICON_ENDPOINT))],
};
static ICON_ENDPOINT: Class = Class { name: "IconEndpoint", attrs: &[("path", Plain)] };
static REST_SERVICE: Class = Class {
    name: "RestService",
    attrs: &[("endpoint", Plain), ("format", Plain), ("action", Plain), ("id", Key("@id")), ("type", Key("@type"))],
};
static SECURITY_PROFILE: Class = Class {
    name: "SecurityProfile",
    attrs: &[("security_profile_name", Plain), ("digest_algorithm", Plain)],
};
static SECURITY_CONTRACT: Class = Class {
    name: "SecurityContract",
    attrs: &[
        ("shared_secret", Plain),
        ("tp_half_shared_secret", Plain),
        ("tool_service", Rel(&REST_SERVICE_PROFILE)),
        ("end_user_service", Rel(&REST_SERVICE_PROFILE)),
    ],
};
static REST_SERVICE_PROFILE: Class = Class {
    name: "RestServiceProfile",
    attrs: &[("service", Plain), ("action", Plain), ("type", Key("@type"))],
};

#[derive(Clone, Debug)]
pub enum Val {
    Raw(Y),
    One(Box<Obj>),
    Many(Vec<Obj>),
}

/// An `LTIModel` instance: its attributes in class order, then
/// `@unknown_attributes` and `@ext_attributes` (symbol keys in Ruby).
#[derive(Clone, Debug)]
pub struct Obj {
    class: &'static Class,
    vals: Vec<Option<Val>>,
    unknown: Vec<(String, Y)>,
    ext: Vec<(String, Y)>,
}

fn truthy(v: &Y) -> bool {
    !matches!(v, Y::Nil | Y::Bool(false))
}

/// Ruby `Hash#[]=`: replace in place, else append.
fn store(entries: &mut Vec<(String, Y)>, key: &str, val: Y) {
    match entries.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = val,
        None => entries.push((key.to_string(), val)),
    }
}

/// JSON.parse creates ordinary Hashes. Tool settings use indifferent
/// access, which would add a different Psych tag to the pending payload.
pub(super) fn json_to_y(v: &serde_json::Value) -> Y {
    match v {
        serde_json::Value::Null => Y::Nil,
        serde_json::Value::Bool(b) => Y::Bool(*b),
        serde_json::Value::Number(n) => n.as_i64().map(Y::Int).unwrap_or_else(|| Y::Float(n.as_f64().unwrap())),
        serde_json::Value::String(s) => Y::Str(s.clone()),
        serde_json::Value::Array(a) => Y::Array(a.iter().map(json_to_y).collect()),
        serde_json::Value::Object(m) => Y::Hash(m.iter().map(|(k, v)| (Y::Str(k.clone()), json_to_y(v))).collect()),
    }
}

/// `JSON.parse(value.to_json)` on a deserialized `update_payload` value:
/// symbol keys become strings and a repeated key keeps its first position
/// with its last value.
pub fn json_roundtrip(v: &Y) -> Result<Y, Fallback> {
    Ok(json_to_y(&crate::api::raised::yaml_as_json(v)?))
}

/// TimeJSONConverter uses Time.parse. Preserve the original offset for Psych.
fn parse_time(v: &Y, now: NaiveDateTime) -> Result<Y, Fallback> {
    let Y::Str(s) = v else {
        return Err(Fallback::raised("TypeError", "no implicit conversion into String".into()));
    };
    let p = time_parse::date_parse(s)?;
    let utc_offset = p.offset.map_or(0, |o| (o.num / o.den) as i32);
    let utc = matches!(p.zone.as_deref(), Some("Z" | "UTC" | "UT" | "-00:00" | "-0000"));
    let instant = time_parse::zone_parse(&crate::routes::calendar::tz::CalTz::utc(), s, now)?
        .ok_or_else(|| Fallback::raised("ArgumentError", format!("no time information in {s:?}")))?;
    let parsed = instant.representative + chrono::Duration::seconds(utc_offset.into());
    Ok(Y::Time(Time {
        year: time_parse::yaml_year(instant, parsed)?,
        month: parsed.month() as u8,
        day: parsed.day() as u8,
        hour: parsed.hour() as u8,
        min: parsed.minute() as u8,
        sec: parsed.second() as u8,
        nsec: parsed.nanosecond(),
        utc,
        utc_offset,
    }))
}

impl Obj {
    fn new(class: &'static Class) -> Obj {
        let mut o = Obj { class, vals: vec![None; class.attrs.len()], unknown: Vec::new(), ext: Vec::new() };
        match class.name {
            "ToolProxy" => {
                o.set_raw("context", Y::Array(vec![Y::Str("http://purl.imsglobal.org/ctx/lti/v2/ToolProxy".into())]));
                o.set_raw("type", Y::Str("ToolProxy".into()));
            }
            "RestService" => o.set_raw("type", Y::Str("RestService".into())),
            "RestServiceProfile" => o.set_raw("type", Y::Str("RestServiceProfile".into())),
            _ => {}
        }
        o
    }

    fn idx(&self, name: &str) -> Option<usize> {
        self.class.attrs.iter().position(|(a, _)| *a == name)
    }

    pub fn set_raw(&mut self, name: &str, v: Y) {
        self.set(name, Val::Raw(v));
    }

    pub fn set(&mut self, name: &str, v: Val) {
        let i = self.idx(name).expect("known ims-lti attribute");
        self.vals[i] = Some(v);
    }

    /// `LTIModel#from_json` on a parsed JSON object.
    pub fn from_json(class: &'static Class, json: &Y, now: NaiveDateTime) -> Result<Obj, Fallback> {
        let Y::Hash(pairs) = json else {
            return Err(missing(
                if matches!(json, Y::Array(_)) {
                    "tool_proxy_guid="
                } else {
                    "has_key?"
                },
                Some(json),
            ));
        };
        let mut entries: Vec<(String, Y)> = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            entries.push((ruby_to_s(&yaml_to_json(k)), v.clone()));
        }
        // `change_json_keys_to_attrs!`
        for (name, kind) in class.attrs {
            if let Key(key) = kind {
                if let Some(pos) = entries.iter().position(|(k, _)| k == key) {
                    let (_, v) = entries.remove(pos);
                    store(&mut entries, name, v);
                }
            }
        }
        // `from_json_conversions`, assigned last
        let mut times = Vec::new();
        for (name, kind) in class.attrs {
            if let Kind::Time = kind {
                if let Some((_, v)) = entries.iter().find(|(k, _)| k == name).filter(|(_, v)| truthy(v)) {
                    times.push((*name, parse_time(v, now)?));
                }
            }
        }
        let mut obj = Obj::new(class);
        // `deserialize_json_relations!`
        for (i, (name, kind)) in class.attrs.iter().enumerate() {
            if let Rel(rc) = kind {
                if let Some(pos) = entries.iter().position(|(k, _)| k == name) {
                    let (_, v) = entries.remove(pos);
                    if truthy(&v) {
                        obj.vals[i] = Some(match &v {
                            Y::Array(items) => Val::Many(items.iter().map(|it| Obj::from_json(rc, it, now)).collect::<Result<_, _>>()?),
                            _ => Val::One(Box::new(Obj::from_json(rc, &v, now)?)),
                        });
                    }
                }
            }
        }
        // `attributes=`
        for (k, v) in entries {
            if let Some(i) = obj.idx(&k) {
                obj.vals[i] = Some(Val::Raw(v));
            } else if k.starts_with("ext_") {
                store(&mut obj.ext, &k, v);
            } else {
                store(&mut obj.unknown, &k, v);
            }
        }
        for (name, t) in times {
            obj.set_raw(name, t);
        }
        Ok(obj)
    }

    /// `LTIModel#as_json`.
    pub fn as_json(&self) -> Y {
        let mut out: Vec<(Y, Y)> = Vec::new();
        for (k, v) in self.ext.iter().chain(&self.unknown) {
            out.push((Y::Symbol(k.clone()), v.clone()));
        }
        for (i, (name, kind)) in self.class.attrs.iter().enumerate() {
            if matches!(kind, Key(_)) {
                continue;
            }
            if let Some(v) = self.val(i) {
                out.push((Y::Str((*name).into()), val_json(v)));
            }
        }
        for (i, (_, kind)) in self.class.attrs.iter().enumerate() {
            if let (Key(key), Some(v)) = (kind, self.val(i)) {
                out.push((Y::Str((*key).into()), val_json(v)));
            }
        }
        Y::Hash(out)
    }

    fn val(&self, i: usize) -> Option<&Val> {
        self.vals[i].as_ref().filter(|v| !matches!(v, Val::Raw(Y::Nil)))
    }

    pub fn get(&self, name: &str) -> Option<&Val> {
        self.val(self.idx(name)?)
    }

    /// A plain attribute's value (`nil` is `None`).
    pub fn raw(&self, name: &str) -> Option<&Y> {
        match self.get(name) {
            Some(Val::Raw(y)) => Some(y),
            _ => None,
        }
    }

    /// Assign a plain attribute to an ActiveRecord string column.
    pub fn string(&self, name: &str) -> Option<String> {
        self.raw(name).and_then(|v| ar_string(&yaml_to_json(v)))
    }

    /// A relation called as a single model.
    pub fn one(&self, name: &str, method: &str) -> Result<Option<&Obj>, Fallback> {
        match self.get(name) {
            None => Ok(None),
            Some(Val::One(o)) => Ok(Some(o)),
            Some(_) => Err(no_method(method, &json!([]))),
        }
    }

    /// `[*relation]`
    pub fn many(&self, name: &str) -> Vec<&Obj> {
        match self.get(name) {
            Some(Val::One(o)) => vec![o],
            Some(Val::Many(os)) => os.iter().collect(),
            _ => Vec::new(),
        }
    }

    /// `[*attribute]` for a plain attribute.
    pub fn splat(&self, name: &str) -> Vec<Y> {
        match self.raw(name) {
            None => Vec::new(),
            Some(Y::Array(a)) => a.clone(),
            Some(Y::Hash(h) | Y::HashWithIndifferentAccess(h)) => h.iter().map(|(k, v)| Y::Array(vec![k.clone(), v.clone()])).collect(),
            Some(other) => vec![other.clone()],
        }
    }

    pub fn need(&self, name: &str, method: &str) -> Result<&Obj, Fallback> {
        self.one(name, method)?.ok_or_else(|| missing(method, None))
    }

    /// `x.default_value` of a LocalizedName/Text relation (`x && ...`).
    pub fn localized(&self, name: &str) -> Result<Option<String>, Fallback> {
        match self.one(name, "default_value")? {
            None => Ok(None),
            Some(o) => Ok(o.string("default_value")),
        }
    }
}

/// A relation's `as_json` (`val.as_json` / `map(&:as_json)`).
pub fn val_json(v: &Val) -> Y {
    match v {
        Val::Raw(y) => y.clone(),
        Val::One(o) => o.as_json(),
        Val::Many(os) => Y::Array(os.iter().map(Obj::as_json).collect()),
    }
}

/// `create_json(obj)` / ActiveSupport `as_json` of an `as_json` result:
/// symbols become strings.
pub fn support_json(v: &Y) -> Result<Y, Fallback> {
    json_roundtrip(v)
}

/// Ruby `String#strip`.
fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0' || c == '\x0b')
}

/// `Object#present?` for a JSON value.
pub fn present(v: Option<&Y>) -> bool {
    match v {
        None | Some(Y::Nil | Y::Bool(false)) => false,
        Some(Y::Str(s)) => !s.chars().all(char::is_whitespace),
        Some(Y::Array(a)) => !a.is_empty(),
        Some(Y::Hash(h)) => !h.is_empty(),
        Some(_) => true,
    }
}

fn has_str(list: &[Y], s: &str) -> bool {
    list.iter().any(|v| matches!(v, Y::Str(x) if x == s))
}

/// `empty?` on the secret attributes (`!= nil && !empty?`).
fn filled(v: Option<&Y>) -> Result<bool, Fallback> {
    Ok(match v {
        None => false,
        Some(Y::Str(s)) => !s.is_empty(),
        Some(Y::Array(a)) => !a.is_empty(),
        Some(Y::Hash(h)) => !h.is_empty(),
        Some(_) => return Err(missing("empty?", v)),
    })
}

/// The `ToolConsumerProfileCreator` security profiles: name and digests.
const TCP_SECURITY_PROFILES: [(&str, &[&str]); 4] = [
    ("lti_oauth_hash_message_security", &["HMAC-SHA1"]),
    ("oauth2_access_token_ws_security", &[]),
    ("lti_jwt_ws_security", &["HS256"]),
    ("lti_jwt_message_security", &["HS256"]),
];

/// IMS::LTI::Services::ToolProxyValidator#errors. Re-registration renders this
/// whole object. Canvas's installation validator selects only some of its keys.
pub fn validation_errors(tp: &Obj, capabilities: &[String], services: &[(String, Vec<String>)]) -> Result<Value, Fallback> {
    let offered = |v: &Y| matches!(v, Y::Str(s) if capabilities.contains(s));
    let bad_caps = |model: &Obj| {
        model
            .splat("enabled_capability")
            .iter()
            .filter(|c| !offered(c))
            .map(yaml_to_json)
            .collect::<Vec<_>>()
    };
    let attr = |obj: &Obj, name: &str| yaml_to_json(obj.raw(name).unwrap_or(&Y::Nil));
    let mut errors = json!({});
    let contract = tp.need("security_contract", "shared_secret")?;
    let split = has_str(&tp.splat("enabled_capability"), "Security.splitSecret");
    let shared = filled(contract.raw("shared_secret"))?;
    let half = filled(contract.raw("tp_half_shared_secret"))?;
    if !(if split { half } else { shared }) {
        errors["invalid_security_contract"]["missing_secret"] = json!(if split { "tp_half_shared_secret" } else { "shared_secret" });
    }
    if if split { shared } else { half } {
        errors["invalid_security_contract"]["invalid_secret_type"] = json!(if split { "shared_secret" } else { "tp_half_shared_secret" });
    }
    let caps = bad_caps(tp);
    if !caps.is_empty() {
        errors["invalid_capabilities"] = json!(caps);
    }

    let profile = tp.need("tool_profile", "resource_handlers")?;
    let messages = |handler: &Obj| {
        let mut types = Vec::new();
        let mut messages = Vec::new();
        for mh in handler.many("message") {
            let mt = attr(mh, "message_type");
            if !mh.raw("message_type").is_some_and(offered) {
                types.push(mt.clone());
            }
            let caps = bad_caps(mh);
            let mut params = Vec::new();
            for p in mh.many("parameter") {
                let fixed = match p.raw("fixed") {
                    None => false,
                    Some(Y::Str(s)) => !strip(s).is_empty(),
                    Some(_) => true,
                };
                if !fixed && !p.raw("variable").is_some_and(offered) {
                    params.push(json!({"name":attr(p,"name"), "variable":attr(p,"variable")}));
                }
            }
            if !caps.is_empty() || !params.is_empty() {
                let mut msg = json!({"message_type":mt});
                if !caps.is_empty() {
                    msg["invalid_capabilities"] = json!(caps);
                }
                if !params.is_empty() {
                    msg["invalid_parameters"] = json!(params);
                }
                messages.push(msg);
            }
        }
        let mut result = serde_json::Map::new();
        if !messages.is_empty() {
            result.insert("messages".into(), json!(messages));
        }
        if !types.is_empty() {
            result.insert("invalid_message_types".into(), json!(types));
        }
        result
    };
    let mut resources = Vec::new();
    for rh in profile.many("resource_handler") {
        let msgs = messages(rh);
        if !msgs.is_empty() {
            let mut entry = serde_json::Map::new();
            entry.insert("code".into(), attr(rh.need("resource_type", "code")?, "code"));
            entry.extend(msgs);
            resources.push(Value::Object(entry));
        }
    }
    if !resources.is_empty() {
        errors["invalid_message_handlers"]["resource_handlers"] = json!(resources);
    }
    let single = messages(profile);
    if !single.is_empty() {
        errors["invalid_message_handlers"]["singleton_message_handlers"] = Value::Object(single);
    }

    let mut used = serde_json::Map::new();
    for s in contract.many("tool_service").into_iter().chain(contract.many("end_user_service")) {
        let Some(Y::Str(service)) = s.raw("service") else {
            return Err(missing("split", s.raw("service")));
        };
        let id = service.rsplit('#').find(|v| !v.is_empty()).ok_or_else(|| missing("strip", None))?;
        used.insert(strip(id).to_string(), yaml_to_json(&Y::Array(s.splat("action"))));
    }
    for (id, actions) in used {
        let Some((_, allowed)) = services.iter().find(|(sid, _)| *sid == id) else {
            errors["invalid_services"][&id] = actions;
            continue;
        };
        let Some((first, rest)) = actions.as_array().and_then(|a| a.split_first()) else {
            return Err(Fallback::raised(
                "ArgumentError",
                "wrong number of arguments (given 0, expected 1+)".into(),
            ));
        };
        // normalize_strings(string, *strings) pushes the first argument last.
        let mut bad = Vec::new();
        for action in rest.iter().chain(std::iter::once(first)) {
            let a = action.as_str().ok_or_else(|| no_method("upcase", action))?;
            let normalized = strip(a).to_uppercase();
            if !allowed.iter().any(|s| strip(s).to_uppercase() == normalized) {
                bad.push(normalized);
            }
        }
        if !bad.is_empty() {
            errors["invalid_services"][&id] = json!(bad);
        }
    }

    let mut profiles = Vec::new();
    for sp in profile.many("security_profile") {
        let name = attr(sp, "security_profile_name");
        match TCP_SECURITY_PROFILES.iter().find(|(n, _)| name == *n) {
            None => profiles.push(json!({"name":name})),
            Some((_, algs)) => {
                let bad = sp
                    .splat("digest_algorithm")
                    .iter()
                    .filter(|a| !matches!(a, Y::Str(x) if algs.contains(&x.as_str())))
                    .map(yaml_to_json)
                    .collect::<Vec<_>>();
                if !bad.is_empty() {
                    profiles.push(json!({"name":name,"algorithms":bad}));
                }
            }
        }
    }
    if !profiles.is_empty() {
        errors["invalid_security_profiles"] = json!(profiles);
    }
    Ok(errors)
}

/// Lti::ToolProxyValidator#validate! only checks capabilities on messages.
pub fn install_error(tp: &Obj, errors: &Value) -> Result<Option<Value>, Fallback> {
    let mut messages = Vec::new();
    let mut details = json!({});
    if let Some(handlers) = errors.get("invalid_message_handlers") {
        let mut invalid = Vec::new();
        for rh in handlers["resource_handlers"].as_array().ok_or_else(|| missing("map", None))? {
            for msg in rh["messages"].as_array().ok_or_else(|| missing("map", None))? {
                if let Some(caps) = msg["invalid_capabilities"].as_array() {
                    invalid.extend(caps.iter().cloned());
                } else if let Some(params) = msg["invalid_parameters"].as_array() {
                    invalid.extend(params.iter().map(|v| v["variable"].clone()));
                }
            }
        }
        details["invalid_capabilities"] = json!(invalid);
        messages.push("Invalid Capabilities");
    }
    if let Some(map) = errors["invalid_services"].as_object() {
        details["invalid_services"] = Value::Array(map.iter().map(|(id, acts)| json!({"id":id,"actions":acts})).collect());
        messages.push("Invalid Services");
    }
    if let Some(map) = errors["invalid_security_contract"].as_object() {
        details["invalid_security_contract"] = Value::Array(map.values().cloned().collect());
        messages.push("Invalid SecurityContract");
    }
    if let Some(profiles) = errors.get("invalid_security_profiles") {
        details["invalid_security_profiles"] = profiles.clone();
        messages.push("Invalid SecurityProfiles");
    }
    if tp.need("tool_profile","security_profiles")?.many("security_profile").iter().any(|sp|
        matches!(sp.raw("security_profile_name"), Some(Y::Str(n)) if n == "oauth2_access_token_ws_security" || n == "lti_jwt_ws_security"))
        && !has_str(&tp.splat("enabled_capability"), "Security.splitSecret") {
        details["restricted_security_profiles"]=json!(["Security.splitSecret is required"]);
        messages.push("Restricted SecurityProfiles");
    }
    if messages.is_empty() || deprecated_split_secret(tp)? {
        return Ok(None);
    }
    // The Ruby method pops the last item but discards the result of String#+.
    if messages.len() > 1 {
        messages.pop();
    }
    details["error"] = json!(messages.join(", "));
    Ok(Some(details))
}

/// `ToolProxyService#deprecated_split_secret?`
pub fn deprecated_split_secret(tp: &Obj) -> Result<bool, Fallback> {
    let caps = tp.raw("enabled_capability");
    if !present(caps) {
        return Ok(false);
    }
    let includes = match caps {
        Some(Y::Array(a)) => a.iter().any(|v| matches!(v, Y::Str(s) if s == "OAuth.splitSecret")),
        Some(Y::Str(s)) => s.contains("OAuth.splitSecret"),
        Some(Y::Hash(h)) => h.iter().any(|(k, _)| matches!(k, Y::Str(s) if s=="OAuth.splitSecret")),
        _ => return Err(missing("include?", caps)),
    };
    Ok(includes && present(tp.need("security_contract", "tp_half_shared_secret")?.raw("tp_half_shared_secret")))
}

/// `ToolProfile#base_message_url`
pub fn base_message_url(profile: &Obj) -> Result<String, Fallback> {
    let choices = match profile.get("base_url_choice") {
        None => return Ok(String::new()),
        Some(Val::Many(os)) => os,
        Some(_) => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'find' for an instance of IMS::LTI::Models::BaseURLChoice".into(),
            ));
        }
    };
    for choice in choices {
        let applies = match choice.one("selector", "applies_to")? {
            None => true,
            Some(sel) => match sel.raw("applies_to") {
                None => false,
                Some(Y::Array(a)) => a.iter().any(|v| matches!(v, Y::Str(s) if s == "MessageHandler")),
                Some(Y::Str(s)) => s.contains("MessageHandler"),
                Some(Y::Bool(false)) => false,
                Some(Y::Hash(h)) => h.iter().any(|(k, _)| matches!(k, Y::Str(s) if s=="MessageHandler")),
                Some(v) => return Err(missing("include?", Some(v))),
            },
        };
        if !applies {
            continue;
        }
        let url = ["secure_base_url", "default_base_url"]
            .iter()
            .filter_map(|key| choice.raw(key))
            .find(|v| truthy(v))
            .map(|v| ruby_to_s(&yaml_to_json(v)))
            .unwrap_or_default();
        if !url.is_empty() {
            return Ok(url);
        }
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Obj {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../spec/fixtures/lti/tool_proxy.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        Obj::from_json(&TOOL_PROXY, &json_to_y(&v), NaiveDateTime::default()).unwrap()
    }

    fn keys(v: &Y) -> Vec<String> {
        v.as_hash()
            .unwrap()
            .iter()
            .map(|(k, _)| match k {
                Y::Str(s) => s.clone(),
                Y::Symbol(s) => format!(":{s}"),
                _ => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn tool_proxy_as_json_order() {
        let mut tp = fixture();
        tp.set_raw("tool_proxy_guid", Y::Str("g".into()));
        let j = tp.as_json();
        assert_eq!(
            keys(&j),
            [
                "lti_version",
                "tool_proxy_guid",
                "custom",
                "tool_consumer_profile",
                "tool_profile",
                "security_contract",
                "@context",
                "@type",
                "@id"
            ]
        );
        let profile = j.get("tool_profile").unwrap();
        assert_eq!(keys(profile), ["lti_version", "product_instance", "base_url_choice", "resource_handler", "message"]);
        let vendor = profile.get("product_instance").unwrap().get("product_info").unwrap().get("product_family").unwrap().get("vendor").unwrap();
        assert_eq!(keys(vendor), ["code", "website", "contact", "vendor_name", "description", "timestamp"]);
        assert!(matches!(vendor.get("timestamp"), Some(Y::Time(t)) if t.utc_offset == -4 * 3600 && t.hour == 9 && !t.utc));
        let contract = j.get("security_contract").unwrap();
        assert_eq!(keys(contract), ["shared_secret", "tool_service", "end_user_service"]);
        let svc = &contract.get("tool_service").unwrap().as_array().unwrap()[0];
        assert_eq!(keys(svc), ["service", "action", "@type"]);
        assert_eq!(j.get("tool_proxy_guid").and_then(Y::as_str), Some("g"));
    }

    #[test]
    fn unknown_and_ext_attributes_lead() {
        let input = Y::Hash(vec![
            (Y::Str("code".into()), Y::Str("x".into())),
            (Y::Str("zzz".into()), Y::Int(1)),
            (Y::Str("ext_a".into()), Y::Nil),
        ]);
        let o = Obj::from_json(&RESOURCE_TYPE, &input, NaiveDateTime::default()).unwrap();
        assert_eq!(keys(&o.as_json()), [":ext_a", ":zzz", "code"]);
    }

    #[test]
    fn roundtrip_dedupes_symbol_keys() {
        let input = Y::Hash(vec![
            (Y::Str("a".into()), Y::Int(1)),
            (Y::Str("b".into()), Y::Int(2)),
            (Y::Symbol("a".into()), Y::Int(3)),
        ]);
        assert_eq!(
            json_roundtrip(&input).unwrap(),
            Y::Hash(vec![(Y::Str("a".into()), Y::Int(3)), (Y::Str("b".into()), Y::Int(2))])
        );
    }

    #[test]
    fn validation_distinguishes_install_from_reregistration() {
        let mut tp = fixture();
        tp.set_raw("enabled_capability", Y::Array(vec![Y::Str("unknown".into())]));
        let caps = super::super::default_tcp_capabilities();
        let services = super::super::offered_actions("https://canvas.test/tcp");
        let errors = validation_errors(&tp, &caps, &services).unwrap();
        assert_eq!(errors, json!({"invalid_capabilities":["unknown"]}));
        assert_eq!(install_error(&tp, &errors).unwrap(), None);
    }

    #[test]
    fn invalid_service_actions_and_profiles_are_grouped() {
        let data = json!({
            "security_contract":{"shared_secret":"abc","tool_service":[
                {"service":"tcp#example","action":["get"," put ","posts"]},
                {"service":"tcp#unknown","action":"GET"}
            ]},
            "tool_profile":{"security_profile":[
                {"security_profile_name":"lti_jwt_message_security","digest_algorithm":["HS256","MD5"]},
                {"security_profile_name":"unknown"}
            ]}
        });
        let tp = Obj::from_json(&TOOL_PROXY, &json_to_y(&data), NaiveDateTime::default()).unwrap();
        let errors = validation_errors(&tp, &[], &[("example".into(), vec!["GET".into()])]).unwrap();
        assert_eq!(errors["invalid_services"], json!({"example":["PUT","POSTS"],"unknown":["GET"]}));
        assert_eq!(
            errors["invalid_security_profiles"],
            json!([
                {"name":"lti_jwt_message_security","algorithms":["MD5"]},{"name":"unknown"}
            ])
        );
        assert_eq!(install_error(&tp, &errors).unwrap().unwrap()["error"], "Invalid Services");
    }

    #[test]
    fn timestamp_preserves_fraction_and_original_offset() {
        let v = parse_time(&Y::Str("2012-04-05T09:08:16.123456789-04:00".into()), NaiveDateTime::default()).unwrap();
        let Y::Time(t) = v else { panic!("expected Time") };
        assert_eq!((t.hour, t.min, t.sec, t.nsec, t.utc_offset), (9, 8, 16, 123456789, -14400));
        assert!(!t.utc);
    }

    #[test]
    fn fixture_validates_against_default_profile() {
        let tp = fixture();
        let caps: Vec<String> = ["basic-lti-launch-request"].iter().map(|s| s.to_string()).collect();
        let services = vec![
            ("ToolProxy.collection".to_string(), vec!["POST".to_string()]),
            ("ToolProxy.item".to_string(), vec!["GET".to_string()]),
        ];
        assert!(validation_errors(&tp, &caps, &services).unwrap().as_object().unwrap().is_empty());
        assert_eq!(
            base_message_url(tp.need("tool_profile", "resource_handlers").unwrap()).unwrap(),
            "https://acme.example.com/"
        );
        let missing = vec![("ToolProxy.collection".to_string(), vec!["POST".to_string()])];
        assert!(validation_errors(&tp, &caps, &missing).unwrap().get("invalid_services").is_some());
    }
}
