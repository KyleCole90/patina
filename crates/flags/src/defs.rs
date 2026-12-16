//! Feature definitions: `config/feature_flags/*.yml`, loaded the way
//! `FeatureFlags::Loader` and `Feature.register` load them (`lib/feature.rb`).

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;
use yaml_rust2::{Yaml, YamlLoader};

use crate::hooks::{Transition, VisibleOn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    On,
    /// `STATE_DEFAULT_OFF`: off, and lower contexts may turn it on.
    Allowed,
    /// `STATE_DEFAULT_ON`: on, and lower contexts may turn it off.
    AllowedOn,
    Hidden,
}

impl State {
    pub fn parse(s: &str) -> Option<State> {
        Some(match s {
            "off" => State::Off,
            "on" => State::On,
            "allowed" => State::Allowed,
            "allowed_on" => State::AllowedOn,
            "hidden" => State::Hidden,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            State::Off => "off",
            State::On => "on",
            State::Allowed => "allowed",
            State::AllowedOn => "allowed_on",
            State::Hidden => "hidden",
        }
    }

    pub fn enabled(self) -> bool {
        matches!(self, State::On | State::AllowedOn)
    }

    pub fn can_override(self) -> bool {
        matches!(self, State::Allowed | State::AllowedOn)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppliesTo {
    Course,
    Account,
    RootAccount,
    User,
    SiteAdmin,
}

impl AppliesTo {
    fn parse(s: &str) -> Option<AppliesTo> {
        Some(match s {
            "Course" => AppliesTo::Course,
            "Account" => AppliesTo::Account,
            "RootAccount" => AppliesTo::RootAccount,
            "User" => AppliesTo::User,
            "SiteAdmin" => AppliesTo::SiteAdmin,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AppliesTo::Course => "Course",
            AppliesTo::Account => "Account",
            AppliesTo::RootAccount => "RootAccount",
            AppliesTo::User => "User",
            AppliesTo::SiteAdmin => "SiteAdmin",
        }
    }
}

/// A `display_name` or `description`, as `Loader.wrap_translate_text` takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Text {
    /// `I18n.t("Some text")`: the text is its own key.
    Plain(String),
    /// `I18n.t(key, default, wrapper: {"*" => wrapper})`.
    Keyed {
        default: String,
        wrapper: Option<String>,
    },
}

impl Text {
    /// The English rendering. i18nliner strips the text; a wrapper makes it
    /// escape the text as HTML and replace each `*x*` with the wrapper, `\1`
    /// standing for `x`.
    pub fn render(&self) -> String {
        match self {
            Text::Plain(s) | Text::Keyed { default: s, wrapper: None } => s.trim().to_string(),
            Text::Keyed {
                default,
                wrapper: Some(w),
            } => {
                let escaped = html_escape(default.trim());
                let mut out = String::new();
                let mut parts = escaped.split('*');
                out.push_str(parts.next().unwrap_or(""));
                let rest: Vec<&str> = parts.collect();
                let mut i = 0;
                while i < rest.len() {
                    if i + 1 < rest.len() {
                        out.push_str(&w.replace("\\1", rest[i]));
                        out.push_str(rest[i + 1]);
                        i += 2;
                    } else {
                        out.push('*');
                        out.push_str(rest[i]);
                        i += 1;
                    }
                }
                out
            }
        }
    }
}

/// `ERB::Util.html_escape`.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// One `Feature`. The `Option<Value>` attributes are the ones `feature_json`
/// copies only when the YAML set them.
#[derive(Clone, Debug)]
pub struct Definition {
    pub feature: String,
    pub state: State,
    pub applies_to: AppliesTo,
    pub root_opt_in: Option<Value>,
    pub early_access_program: Option<Value>,
    pub beta: Option<Value>,
    pub release_notes_url: Option<Value>,
    pub autoexpand: Option<Value>,
    /// `type`: `feature_option` or `setting`.
    pub kind: String,
    pub shadow: bool,
    pub display_name: Text,
    pub description: Text,
    pub visible_on: Option<VisibleOn>,
    pub custom_transition: Option<Transition>,
    pub after_state_change: Option<String>,
    /// `touch_context`: a write to the flag touches its context.
    pub touch_context: bool,
}

impl Definition {
    pub fn root_opt_in(&self) -> bool {
        truthy(&self.root_opt_in)
    }

    pub fn early_access_program(&self) -> bool {
        truthy(&self.early_access_program)
    }

    pub fn hidden(&self) -> bool {
        self.state == State::Hidden
    }

    /// `Api::V1::FeatureFlag#feature_json`, in English.
    pub fn feature_json(&self) -> Value {
        let mut h = serde_json::Map::new();
        h.insert("feature".into(), Value::String(self.feature.clone()));
        h.insert("applies_to".into(), self.applies_to.as_str().into());
        for (k, v) in [
            ("root_opt_in", &self.root_opt_in),
            ("early_access_program", &self.early_access_program),
            ("beta", &self.beta),
            ("release_notes_url", &self.release_notes_url),
            ("autoexpand", &self.autoexpand),
        ] {
            if let Some(v) = v {
                h.insert(k.into(), v.clone());
            }
        }
        h.insert("type".into(), Value::String(self.kind.clone()));
        if self.shadow {
            h.insert("shadow".into(), Value::Bool(true));
        }
        h.insert("display_name".into(), self.display_name.render().into());
        h.insert("description".into(), self.description.render().into());
        Value::Object(h)
    }
}

fn truthy(v: &Option<Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// Which `Feature.environment` overrides apply. Test mode is `ci`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    Development,
    Ci,
    Beta,
    Test,
    Production,
}

impl Environment {
    fn key(self) -> &'static str {
        match self {
            Environment::Development => "development",
            Environment::Ci => "ci",
            Environment::Beta => "beta",
            Environment::Test => "test",
            Environment::Production => "production",
        }
    }
}

/// `Feature.definitions`, in registration order.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    defs: Vec<Definition>,
    index: HashMap<String, usize>,
    /// Defined with `state: disabled`: `Feature.definitions` has the key, but
    /// the value is `DISABLED_FEATURE`, which applies to nothing.
    disabled: Vec<String>,
}

impl Registry {
    /// Every `*.yml` in `dirs`, merged in sorted path order like `load_yaml_files`.
    pub fn load(dirs: &[&Path], env: Environment) -> Result<Registry, String> {
        let mut paths = Vec::new();
        for dir in dirs {
            let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            for entry in entries {
                let path = entry.map_err(|e| e.to_string())?.path();
                if path.extension().is_some_and(|x| x == "yml") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        // Hash#merge!: a repeated name keeps its first position, takes the last value
        let mut merged: Vec<(String, Yaml)> = Vec::new();
        for path in &paths {
            let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let docs =
                YamlLoader::load_from_str(&src).map_err(|e| format!("{}: {e}", path.display()))?;
            let Some(Yaml::Hash(h)) = docs.into_iter().next() else {
                continue;
            };
            for (k, v) in h {
                let name = k.as_str().ok_or("non-string feature name")?.to_string();
                match merged.iter_mut().find(|(n, _)| *n == name) {
                    Some(slot) => slot.1 = v,
                    None => merged.push((name, v)),
                }
            }
        }
        let mut reg = Registry::default();
        for (name, attrs) in merged {
            match parse_definition(&name, &attrs, env)? {
                Some(def) => {
                    reg.index.insert(name, reg.defs.len());
                    reg.defs.push(def);
                }
                None => reg.disabled.push(name),
            }
        }
        Ok(reg)
    }

    /// A live definition. `None` for unknown and disabled features.
    pub fn get(&self, feature: &str) -> Option<&Definition> {
        self.index.get(feature).map(|&i| &self.defs[i])
    }

    /// `Feature.definitions.key?`: true for disabled features too.
    pub fn exists(&self, feature: &str) -> bool {
        self.index.contains_key(feature) || self.disabled.iter().any(|d| d == feature)
    }

    pub fn all(&self) -> &[Definition] {
        &self.defs
    }
}

/// `None` for a disabled feature.
fn parse_definition(name: &str, attrs: &Yaml, env: Environment) -> Result<Option<Definition>, String> {
    let err = |m: &str| format!("feature {name}: {m}");
    let mut attrs = match attrs {
        Yaml::Hash(h) => h.clone(),
        _ => return Err(err("not a hash")),
    };
    // apply_environment_overrides!
    if let Some(Yaml::Hash(envs)) = attrs.remove(&Yaml::String("environments".into())) {
        if let Some(Yaml::Hash(over)) = envs.get(&Yaml::String(env.key().into())) {
            for (k, v) in over {
                attrs.insert(k.clone(), v.clone());
            }
        }
    }
    let get = |k: &str| attrs.get(&Yaml::String(k.into()));
    let state = match get("state") {
        Some(Yaml::Boolean(b)) => if *b { "on" } else { "off" }.to_string(),
        Some(Yaml::String(s)) => s.clone(),
        _ => return Err(err("state is required")),
    };
    if state == "disabled" {
        return Ok(None);
    }
    let state = State::parse(&state).ok_or_else(|| err("invalid state"))?;
    let applies_to = get("applies_to")
        .and_then(Yaml::as_str)
        .and_then(AppliesTo::parse)
        .ok_or_else(|| err("invalid applies_to"))?;
    let json = |k: &str| get(k).map(to_json);
    let text = |k: &str| -> Result<Text, String> {
        match get(k) {
            Some(Yaml::String(s)) => Ok(Text::Plain(s.clone())),
            Some(Yaml::Hash(h)) => {
                let mut wrapper = None;
                let mut rest = Vec::new();
                for (hk, hv) in h {
                    if hk.as_str() == Some("wrapper") {
                        wrapper = hv.as_str().map(str::to_string);
                    } else {
                        rest.push(hv.as_str().unwrap_or_default().to_string());
                    }
                }
                match rest.as_slice() {
                    [default] => Ok(Text::Keyed {
                        default: default.clone(),
                        wrapper,
                    }),
                    _ => Err(err("invalid i18n settings")),
                }
            }
            _ => Err(err(&format!("missing {k}"))),
        }
    };
    let hook = |k: &str| get(k).and_then(Yaml::as_str).map(str::to_string);
    let mut def = Definition {
        feature: name.to_string(),
        state,
        applies_to,
        root_opt_in: json("root_opt_in"),
        early_access_program: json("early_access_program"),
        beta: json("beta"),
        release_notes_url: json("release_notes_url"),
        autoexpand: json("autoexpand"),
        kind: hook("type").unwrap_or_else(|| "feature_option".into()),
        shadow: matches!(get("shadow"), Some(Yaml::Boolean(true))),
        display_name: text("display_name")?,
        description: text("description")?,
        visible_on: hook("visible_on")
            .map(|h| VisibleOn::parse(&h).ok_or_else(|| err(&format!("unknown hook {h}"))))
            .transpose()?,
        custom_transition: hook("custom_transition_proc")
            .map(|h| Transition::parse(&h).ok_or_else(|| err(&format!("unknown hook {h}"))))
            .transpose()?,
        after_state_change: hook("after_state_change_proc"),
        touch_context: matches!(get("touch_context"), Some(Yaml::Boolean(true))),
    };
    if def.applies_to == AppliesTo::RootAccount || def.early_access_program() {
        def.root_opt_in = Some(Value::Bool(true));
    }
    if def.kind != "feature_option" && def.kind != "setting" {
        return Err(err("invalid type"));
    }
    Ok(Some(def))
}

fn to_json(y: &Yaml) -> Value {
    match y {
        Yaml::String(s) | Yaml::Real(s) => Value::String(s.clone()),
        Yaml::Integer(i) => Value::from(*i),
        Yaml::Boolean(b) => Value::Bool(*b),
        Yaml::Array(a) => Value::Array(a.iter().map(to_json).collect()),
        Yaml::Hash(h) => Value::Object(
            h.iter()
                .map(|(k, v)| (k.as_str().unwrap_or_default().to_string(), to_json(v)))
                .collect(),
        ),
        _ => Value::Null,
    }
}
