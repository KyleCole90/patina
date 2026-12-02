//! The ims-lti gem's `IMS::LTI::Models` for a tool proxy (`LTIModel#from_json`
//! and `#as_json`) and the `ToolProxyValidator` checks Canvas runs on one.
//! Values stay Ruby-typed ([`Y`]) so `as_json` keeps the symbol keys and
//! `Time`s that `serialize :raw_data` dumps. Every shape the gem would raise
//! on is a [`Fallback`].

use canvas_core::yaml::{Time, Value as Y};

use crate::api::Fallback;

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

/// `JSON.parse(value.to_json)` on a deserialized `update_payload` value:
/// symbol keys become strings and a repeated key keeps its first position
/// with its last value.
pub fn json_roundtrip(v: &Y) -> Result<Y, Fallback> {
    Ok(match v {
        Y::Nil | Y::Bool(_) | Y::Int(_) | Y::Str(_) => v.clone(),
        Y::Float(f) if f.is_finite() => v.clone(),
        Y::Symbol(s) => Y::Str(s.clone()),
        Y::Array(a) => Y::Array(a.iter().map(json_roundtrip).collect::<Result<_, _>>()?),
        Y::Hash(h) | Y::HashWithIndifferentAccess(h) => {
            let mut out: Vec<(String, Y)> = Vec::new();
            for (k, val) in h {
                let key = match k {
                    Y::Str(s) | Y::Symbol(s) => s.clone(),
                    Y::Int(i) => i.to_string(),
                    _ => return Err(Fallback("accept_update payload hash key type")),
                };
                store(&mut out, &key, json_roundtrip(val)?);
            }
            Y::Hash(out.into_iter().map(|(k, v)| (Y::Str(k), v)).collect())
        }
        _ => return Err(Fallback("accept_update payload value type")),
    })
}

/// `Time.parse` of an ISO 8601 stamp with an explicit zone.
fn parse_time(v: &Y) -> Result<Y, Fallback> {
    let bad = Fallback("ims-lti timestamp Time.parse shape");
    let Y::Str(s) = v else { return Err(bad) };
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = s.get(r)?;
        part.bytes().all(|c| c.is_ascii_digit()).then(|| part.parse().ok()).flatten()
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return Err(bad);
    }
    let (Some(year), Some(month), Some(day), Some(hour), Some(min), Some(sec)) =
        (num(0..4), num(5..7), num(8..10), num(11..13), num(14..16), num(17..19))
    else {
        return Err(bad);
    };
    let mut rest = &s[19..];
    let mut nsec = 0u32;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return Err(bad);
        }
        let mut padded: String = frac[..digits.min(9)].to_string();
        while padded.len() < 9 {
            padded.push('0');
        }
        nsec = padded.parse().map_err(|_| Fallback("ims-lti timestamp fraction"))?;
        rest = &frac[digits..];
    }
    let (utc, utc_offset) = if rest == "Z" {
        (true, 0)
    } else {
        let rb = rest.as_bytes();
        if rb.len() != 6 || !matches!(rb[0], b'+' | b'-') || rb[3] != b':' {
            return Err(bad);
        }
        let (Some(oh), Some(om)) = (num(s.len() - 5..s.len() - 3), num(s.len() - 2..s.len())) else {
            return Err(bad);
        };
        let off = (oh * 3600 + om * 60) as i32;
        (false, if rb[0] == b'-' { -off } else { off })
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 59 {
        return Err(bad);
    }
    Ok(Y::Time(Time {
        year: year as i32,
        month: month as u8,
        day: day as u8,
        hour: hour as u8,
        min: min as u8,
        sec: sec as u8,
        nsec,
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
    pub fn from_json(class: &'static Class, json: &Y) -> Result<Obj, Fallback> {
        let Y::Hash(pairs) = json else {
            return Err(Fallback("ims-lti from_json on a non-object"));
        };
        let mut entries: Vec<(String, Y)> = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            let Y::Str(k) = k else { return Err(Fallback("ims-lti from_json key type")) };
            entries.push((k.clone(), v.clone()));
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
                    times.push((*name, parse_time(v)?));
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
                            Y::Hash(_) => Val::One(Box::new(Obj::from_json(rc, &v)?)),
                            Y::Array(items) => Val::Many(items.iter().map(|it| Obj::from_json(rc, it)).collect::<Result<_, _>>()?),
                            _ => return Err(Fallback("ims-lti relation on a scalar")),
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

    /// A plain attribute that has to be a String (or nil).
    pub fn string(&self, name: &str) -> Result<Option<&str>, Fallback> {
        match self.raw(name) {
            None => Ok(None),
            Some(Y::Str(s)) => Ok(Some(s)),
            Some(_) => Err(Fallback("ims-lti attribute not a String")),
        }
    }

    /// A relation called as a single model.
    pub fn one(&self, name: &str) -> Result<Option<&Obj>, Fallback> {
        match self.get(name) {
            None => Ok(None),
            Some(Val::One(o)) => Ok(Some(o)),
            Some(_) => Err(Fallback("ims-lti relation is an Array")),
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
    pub fn splat(&self, name: &str) -> Result<Vec<&Y>, Fallback> {
        Ok(match self.raw(name) {
            None => Vec::new(),
            Some(Y::Array(a)) => a.iter().collect(),
            Some(Y::Hash(_) | Y::HashWithIndifferentAccess(_)) => return Err(Fallback("ims-lti splat of a Hash")),
            Some(other) => vec![other],
        })
    }

    /// A required single-model relation (`nil.foo` raises).
    pub fn need(&self, name: &str) -> Result<&Obj, Fallback> {
        self.one(name)?.ok_or(Fallback("ims-lti missing relation"))
    }

    /// `x.default_value` of a LocalizedName/Text relation (`x && ...`).
    pub fn localized(&self, name: &str) -> Result<Option<&str>, Fallback> {
        match self.one(name)? {
            None => Ok(None),
            Some(o) => o.string("default_value"),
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
    Ok(match v {
        Y::Symbol(s) => Y::Str(s.clone()),
        Y::Array(a) => Y::Array(a.iter().map(support_json).collect::<Result<_, _>>()?),
        Y::Hash(h) => {
            let mut out: Vec<(String, Y)> = Vec::new();
            for (k, val) in h {
                let key = match k {
                    Y::Str(s) | Y::Symbol(s) => s.clone(),
                    _ => return Err(Fallback("as_json hash key type")),
                };
                store(&mut out, &key, support_json(val)?);
            }
            Y::Hash(out.into_iter().map(|(k, v)| (Y::Str(k), v)).collect())
        }
        Y::Nil | Y::Bool(_) | Y::Int(_) | Y::Float(_) | Y::Str(_) => v.clone(),
        _ => return Err(Fallback("as_json value type")),
    })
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

fn has_str(list: &[&Y], s: &str) -> bool {
    list.iter().any(|v| matches!(v, Y::Str(x) if x == s))
}

/// `empty?` on the secret attributes (`!= nil && !empty?`).
fn filled(v: Option<&Y>) -> Result<bool, Fallback> {
    Ok(match v {
        None => false,
        Some(Y::Str(s)) => !s.is_empty(),
        Some(Y::Array(a)) => !a.is_empty(),
        Some(Y::Hash(h)) => !h.is_empty(),
        Some(_) => return Err(Fallback("ims-lti secret without empty?")),
    })
}

/// The `ToolConsumerProfileCreator` security profiles: name and digests.
const TCP_SECURITY_PROFILES: [(&str, &[&str]); 4] = [
    ("lti_oauth_hash_message_security", &["HMAC-SHA1"]),
    ("oauth2_access_token_ws_security", &[]),
    ("lti_jwt_ws_security", &["HS256"]),
    ("lti_jwt_message_security", &["HS256"]),
];

/// Whether `Lti::ToolProxyValidator#validate!` raises
/// `InvalidToolProxyError`. `capabilities` and `services` (service id and
/// actions) are what the consumer profile offers.
pub fn invalid_tool_proxy(tp: &Obj, capabilities: &[String], services: &[(String, Vec<String>)]) -> Result<bool, Fallback> {
    let offered = |v: &Y| matches!(v, Y::Str(s) if capabilities.contains(s));
    let enabled = tp.splat("enabled_capability")?;
    let contract = tp.need("security_contract")?;
    let profile = tp.need("tool_profile")?;
    let mut invalid = false;

    // `invalid_security_contract`
    let split = has_str(&enabled, "Security.splitSecret");
    let shared = filled(contract.raw("shared_secret"))?;
    let half = filled(contract.raw("tp_half_shared_secret"))?;
    invalid |= if split { !half || shared } else { !shared || half };

    // `invalid_capabilities`
    invalid |= enabled.iter().any(|c| !offered(c));

    // `invalid_message_handlers`; the Canvas wrapper raises NoMethodError
    // on a report without resource handler messages
    let bad_handlers = |handlers: &[&Obj]| -> Result<(bool, bool), Fallback> {
        let mut bad_types = false;
        let mut bad_mhs = false;
        for mh in handlers {
            bad_types |= !mh.raw("message_type").is_some_and(offered);
            bad_mhs |= mh.splat("enabled_capability")?.iter().any(|c| !offered(c));
            for p in mh.many("parameter") {
                let fixed = match p.raw("fixed") {
                    None => false,
                    Some(Y::Str(s)) => !strip(s).is_empty(),
                    Some(_) => true,
                };
                bad_mhs |= !fixed && !p.raw("variable").is_some_and(offered);
            }
        }
        Ok((bad_types, bad_mhs))
    };
    let mut rh_report = false;
    for rh in profile.many("resource_handler") {
        let (types, mhs) = bad_handlers(&rh.many("message"))?;
        if types || mhs {
            rh.need("resource_type")?;
            if !mhs {
                return Err(Fallback("Lti::ToolProxyValidator resource handler without messages"));
            }
            rh_report = true;
        }
    }
    let (types, mhs) = bad_handlers(&profile.many("message"))?;
    if (types || mhs) && !rh_report {
        return Err(Fallback("Lti::ToolProxyValidator singleton message handler errors"));
    }
    invalid |= rh_report;

    // `invalid_services`
    let mut used: Vec<(String, Vec<&Y>)> = Vec::new();
    for s in contract.many("tool_service").into_iter().chain(contract.many("end_user_service")) {
        let service = s.string("service")?.ok_or(Fallback("ims-lti service nil"))?;
        let mut parts: Vec<&str> = service.split('#').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let id = strip(parts.last().ok_or(Fallback("ims-lti blank service"))?).to_string();
        let actions = s.splat("action")?;
        match used.iter_mut().find(|(k, _)| *k == id) {
            Some(slot) => slot.1 = actions,
            None => used.push((id, actions)),
        }
    }
    for (id, actions) in &used {
        let Some((_, offered_actions)) = services.iter().find(|(sid, _)| sid == id) else {
            invalid = true;
            continue;
        };
        if actions.is_empty() {
            return Err(Fallback("ims-lti normalize_strings with no actions"));
        }
        let norm_offered: Vec<String> = offered_actions.iter().map(|a| strip(&a.to_uppercase()).to_string()).collect();
        for a in actions {
            let Y::Str(a) = a else { return Err(Fallback("ims-lti non-string action")) };
            invalid |= !norm_offered.contains(&strip(&a.to_uppercase()).to_string());
        }
    }

    // `invalid_security_profiles` and `restricted_security_profile_errors`
    let mut restricted = false;
    for sp in profile.many("security_profile") {
        let name = sp.raw("security_profile_name");
        restricted |= matches!(name, Some(Y::Str(n)) if n == "oauth2_access_token_ws_security" || n == "lti_jwt_ws_security");
        match TCP_SECURITY_PROFILES.iter().find(|(n, _)| matches!(name, Some(Y::Str(x)) if x == n)) {
            None => invalid = true,
            Some((_, algs)) => {
                invalid |= sp.splat("digest_algorithm")?.iter().any(|a| !matches!(a, Y::Str(x) if algs.contains(&x.as_str())));
            }
        }
    }
    invalid |= restricted && !split;
    Ok(invalid)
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
        _ => return Err(Fallback("deprecated_split_secret? include? shape")),
    };
    Ok(includes && present(tp.need("security_contract")?.raw("tp_half_shared_secret")))
}

/// `ToolProfile#base_message_url`
pub fn base_message_url(profile: &Obj) -> Result<String, Fallback> {
    let choices = match profile.get("base_url_choice") {
        None => return Ok(String::new()),
        Some(Val::Many(os)) => os,
        Some(_) => return Err(Fallback("base_url_choice not an Array")),
    };
    for choice in choices {
        let applies = match choice.one("selector")? {
            None => true,
            Some(sel) => match sel.raw("applies_to") {
                None => false,
                Some(Y::Array(a)) => a.iter().any(|v| matches!(v, Y::Str(s) if s == "MessageHandler")),
                Some(Y::Str(s)) => s.contains("MessageHandler"),
                Some(_) => return Err(Fallback("applies_to shape")),
            },
        };
        if !applies {
            continue;
        }
        let url = match (choice.raw("secure_base_url"), choice.raw("default_base_url")) {
            (Some(Y::Bool(false)) | None, Some(Y::Bool(false)) | None) => String::new(),
            (Some(Y::Str(s)), _) => s.clone(),
            (Some(Y::Bool(false)) | None, Some(Y::Str(s))) => s.clone(),
            _ => return Err(Fallback("base url not a String")),
        };
        if !url.is_empty() {
            return Ok(url);
        }
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_to_y(v: &serde_json::Value) -> Y {
        match v {
            serde_json::Value::Null => Y::Nil,
            serde_json::Value::Bool(b) => Y::Bool(*b),
            serde_json::Value::Number(n) => n.as_i64().map(Y::Int).unwrap_or_else(|| Y::Float(n.as_f64().unwrap())),
            serde_json::Value::String(s) => Y::Str(s.clone()),
            serde_json::Value::Array(a) => Y::Array(a.iter().map(json_to_y).collect()),
            serde_json::Value::Object(m) => Y::Hash(m.iter().map(|(k, v)| (Y::Str(k.clone()), json_to_y(v))).collect()),
        }
    }

    fn fixture() -> Obj {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../spec/fixtures/lti/tool_proxy.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        Obj::from_json(&TOOL_PROXY, &json_to_y(&v)).unwrap()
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
        let o = Obj::from_json(&RESOURCE_TYPE, &input).unwrap();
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
    fn fixture_validates_against_default_profile() {
        let tp = fixture();
        let caps: Vec<String> = ["basic-lti-launch-request"].iter().map(|s| s.to_string()).collect();
        let services = vec![("ToolProxy.collection".to_string(), vec!["POST".to_string()]), ("ToolProxy.item".to_string(), vec!["GET".to_string()])];
        assert!(!invalid_tool_proxy(&tp, &caps, &services).unwrap());
        assert_eq!(base_message_url(tp.need("tool_profile").unwrap()).unwrap(), "https://acme.example.com/");
        let missing = vec![("ToolProxy.collection".to_string(), vec!["POST".to_string()])];
        assert!(invalid_tool_proxy(&tp, &caps, &missing).unwrap());
    }
}
