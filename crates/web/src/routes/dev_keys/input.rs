//! `params[:developer_key]` (form or JSON body), `developer_key_params`'s
//! permit list, and what assigning it does to a `DeveloperKey` before save:
//! the attribute casts and setters, `before_validation` and `before_save`
//! callbacks, and the validations. Anything Rails would turn into a
//! validation error or a database error is a [`Fallback`].

use canvas_db::dev_keys_store::{Fields, Key};
use serde_json::Value;

use super::scopes;
use crate::api::{Call, Fallback};

/// A permitted value as Rails holds it in `params`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Null,
    Bool(bool),
    Str(String),
    List(Vec<String>),
}

/// `params[:developer_key]`.
pub enum Submitted {
    /// The key isn't there.
    Missing,
    /// A hash: its `event`, whether it had any key, and the permitted pairs.
    Hash { event: Option<Input>, empty: bool, attrs: Vec<(String, Input)> },
}

const STRINGS: &[&str] = &[
    "email", "icon_url", "name", "notes", "redirect_uri", "unified_tool_id", "vendor_code",
    "client_credentials_audience",
];
const BOOLS: &[&str] = &["auto_expire_tokens", "visible", "test_cluster_only", "require_scopes", "allow_includes"];

fn permitted(attr: &str) -> bool {
    STRINGS.contains(&attr) || BOOLS.contains(&attr) || attr == "redirect_uris" || attr == "scopes"
}

pub fn read(call: &Call) -> Result<Submitted, Fallback> {
    if let Some(body) = &call.json {
        return match body.get("developer_key") {
            None => Ok(Submitted::Missing),
            Some(Value::Object(map)) => {
                let mut event = None;
                let mut attrs = Vec::new();
                for (k, v) in map {
                    let input = match v {
                        Value::Null => Input::Null,
                        Value::Bool(b) => Input::Bool(*b),
                        Value::String(s) => Input::Str(s.clone()),
                        Value::Array(items) => Input::List(
                            items
                                .iter()
                                .map(|i| i.as_str().map(str::to_string))
                                .collect::<Option<_>>()
                                .ok_or(Fallback("developer_key list of non-strings"))?,
                        ),
                        // numbers cast, hashes nest; neither is sent by the UI
                        _ if !permitted(k) && k != "event" => continue,
                        _ => return Err(Fallback("developer_key value type")),
                    };
                    if k == "event" {
                        event = Some(input);
                    } else if permitted(k) {
                        attrs.push((k.clone(), input));
                    }
                }
                Ok(Submitted::Hash { event, empty: map.is_empty(), attrs })
            }
            Some(_) => Err(Fallback("developer_key is not a hash")),
        };
    }
    let mut present = false;
    let mut event = None;
    let mut attrs: Vec<(String, Input)> = Vec::new();
    for (k, v) in call.params.pairs() {
        if k == "developer_key" {
            return Err(Fallback("developer_key is not a hash"));
        }
        let Some(rest) = k.strip_prefix("developer_key[") else { continue };
        present = true;
        let (attr, list) = match rest.strip_suffix("][]") {
            Some(a) => (a, true),
            None => (rest.strip_suffix(']').ok_or(Fallback("developer_key param shape"))?, false),
        };
        if attr.contains(['[', ']']) {
            return Err(Fallback("developer_key param shape"));
        }
        if attr == "event" {
            event = Some(Input::Str(v.clone()));
            continue;
        }
        if !permitted(attr) {
            continue;
        }
        match (list, attrs.iter_mut().find(|(a, _)| a == attr)) {
            (true, Some((_, Input::List(items)))) => items.push(v.clone()),
            (true, None) => attrs.push((attr.to_string(), Input::List(vec![v.clone()]))),
            (false, Some((_, slot))) => *slot = Input::Str(v.clone()),
            (false, None) => attrs.push((attr.to_string(), Input::Str(v.clone()))),
            (true, Some(_)) => return Err(Fallback("developer_key param shape")),
        }
    }
    if !present {
        return Ok(Submitted::Missing);
    }
    Ok(Submitted::Hash { event, empty: false, attrs })
}

/// `ActiveModel::Type::Boolean#cast` into a NOT NULL column.
fn boolean(v: &Input) -> Result<bool, Fallback> {
    match v {
        Input::Bool(b) => Ok(*b),
        Input::Str(s) if s.is_empty() => Err(Fallback("nil into a NOT NULL boolean")),
        Input::Str(s) => Ok(!matches!(s.as_str(), "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF")),
        Input::Null => Err(Fallback("nil into a NOT NULL boolean")),
        Input::List(_) => Err(Fallback("list for a boolean")),
    }
}

fn string(v: &Input) -> Result<Option<String>, Fallback> {
    match v {
        Input::Null => Ok(None),
        Input::Str(s) => Ok(Some(s.clone())),
        _ => Err(Fallback("developer_key string value type")),
    }
}

/// The attributes of a key as the model holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attrs {
    pub fields: Fields,
    pub scopes: Vec<String>,
}

impl Attrs {
    /// `DeveloperKey.new`: column defaults.
    pub fn new_record() -> Attrs {
        Attrs {
            fields: Fields {
                name: None,
                email: None,
                icon_url: None,
                notes: None,
                redirect_uri: None,
                redirect_uris: Vec::new(),
                unified_tool_id: None,
                vendor_code: None,
                client_credentials_audience: None,
                scopes: None,
                auto_expire_tokens: false,
                visible: false,
                test_cluster_only: false,
                require_scopes: false,
                allow_includes: false,
                workflow_state: "active".into(),
            },
            scopes: Vec::new(),
        }
    }

    pub fn of(k: &Key) -> Result<Attrs, Fallback> {
        Ok(Attrs {
            fields: Fields {
                name: k.name.clone(),
                email: k.email.clone(),
                icon_url: k.icon_url.clone(),
                notes: k.notes.clone(),
                redirect_uri: k.redirect_uri.clone(),
                redirect_uris: k.redirect_uris.clone(),
                unified_tool_id: k.unified_tool_id.clone(),
                vendor_code: k.vendor_code.clone(),
                client_credentials_audience: k.client_credentials_audience.clone(),
                scopes: k.scopes.clone(),
                auto_expire_tokens: k.auto_expire_tokens,
                visible: k.visible,
                test_cluster_only: k.test_cluster_only,
                require_scopes: k.require_scopes,
                allow_includes: k.allow_includes,
                workflow_state: k.workflow_state.clone(),
            },
            scopes: scopes::parse(k.scopes.as_deref())?,
        })
    }

    /// `key.attributes = developer_key_params`, with each attribute's setter.
    pub fn assign(&mut self, attrs: &[(String, Input)]) -> Result<(), Fallback> {
        let f = &mut self.fields;
        for (attr, v) in attrs {
            match attr.as_str() {
                "name" => f.name = string(v)?,
                "email" => f.email = string(v)?,
                "icon_url" => f.icon_url = string(v)?,
                "notes" => f.notes = string(v)?,
                // `redirect_uri=`: `value.presence`
                "redirect_uri" => f.redirect_uri = string(v)?.filter(|s| !blank(s)),
                "unified_tool_id" => f.unified_tool_id = string(v)?,
                "vendor_code" => f.vendor_code = string(v)?,
                "client_credentials_audience" => f.client_credentials_audience = string(v)?,
                // `redirect_uris=`: a string splits on whitespace
                "redirect_uris" => {
                    f.redirect_uris = match v {
                        Input::Str(s) => s.split_whitespace().map(str::to_string).collect(),
                        Input::List(items) => items.clone(),
                        _ => return Err(Fallback("redirect_uris value type")),
                    }
                }
                // permitted only as a list
                "scopes" => match v {
                    Input::List(items) => self.scopes = items.clone(),
                    Input::Null => {}
                    _ => return Err(Fallback("scopes value type")),
                },
                "auto_expire_tokens" => f.auto_expire_tokens = boolean(v)?,
                "visible" => f.visible = boolean(v)?,
                "test_cluster_only" => f.test_cluster_only = boolean(v)?,
                "require_scopes" => f.require_scopes = boolean(v)?,
                "allow_includes" => f.allow_includes = boolean(v)?,
                _ => unreachable!("read keeps permitted attributes"),
            }
        }
        Ok(())
    }

    /// The `before_validation` callbacks and validations of `save`, then the
    /// `before_save` callbacks; `has_jwk` is `public_jwk` or
    /// `public_jwk_url` present. `stored` is the record before this write:
    /// unchanged scopes keep their column text, as Rails writes only dirty
    /// attributes.
    pub fn saved(mut self, has_jwk: bool, stored: Option<&Attrs>) -> Result<Attrs, Fallback> {
        // normalize_scopes, validate_scopes!
        let mut seen = Vec::new();
        self.scopes.retain(|s| {
            let fresh = !seen.contains(s);
            seen.push(s.clone());
            fresh
        });
        if self.scopes.iter().any(|s| !scopes::known(s)) {
            return Err(Fallback("invalid scopes"));
        }
        let f = &mut self.fields;
        // validates_as_url :redirect_uri; validate_redirect_uris
        if let Some(uri) = &f.redirect_uri {
            valid_url(uri)?;
        }
        for uri in &f.redirect_uris {
            if uri.chars().count() > 4096 {
                return Err(Fallback("redirect_uri too long"));
            }
            valid_url(uri)?;
        }
        // nullify_empty_icon_url, set_require_scopes
        if f.icon_url.as_deref().is_some_and(blank) {
            f.icon_url = None;
        }
        if has_jwk {
            f.require_scopes = true;
        }
        for s in [&f.name, &f.email, &f.icon_url, &f.redirect_uri, &f.unified_tool_id].into_iter().flatten() {
            if s.chars().count() > 255 {
                return Err(Fallback("value too long for varchar(255)"));
            }
        }
        f.scopes = match stored {
            Some(old) if old.scopes == self.scopes => old.fields.scopes.clone(),
            _ => scopes::dump(&self.scopes).ok_or(Fallback("scope YAML"))?,
        };
        Ok(self)
    }

    /// Whether saving `self` over `old` changes a column (`changed?`).
    pub fn differs(&self, old: &Attrs) -> bool {
        self.scopes != old.scopes || {
            let (mut a, mut b) = (self.fields.clone(), old.fields.clone());
            (a.scopes, b.scopes) = (None, None);
            a != b
        }
    }
}

/// Ruby's `blank?` on a string.
pub fn blank(s: &str) -> bool {
    s.chars().all(char::is_whitespace)
}

/// `CanvasHttp.validate_url(value, allowed_schemes: nil)` for a value it
/// returns unchanged: no surrounding whitespace, a scheme and a host, and
/// only characters `URI.parse` takes. Anything else Rails would rewrite or
/// reject.
fn valid_url(v: &str) -> Result<(), Fallback> {
    let ok = (|| {
        let (scheme, rest) = v.split_once("://")?;
        let mut sc = scheme.chars();
        if !sc.next()?.is_ascii_alphabetic() || !sc.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            return None;
        }
        let host = rest.split(['/', '?', '#']).next()?;
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        let host = host.split(':').next()?;
        if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c)) {
            return None;
        }
        rest.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c))
            .then_some(())
    })();
    ok.ok_or(Fallback("redirect URI Rails would rewrite or reject"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_urls_rails_keeps() {
        for good in ["http://example.com", "https://b/", "http://a:8080/x?y=1#z", "custom-app://cb"] {
            assert!(valid_url(good).is_ok(), "{good}");
        }
        for bad in ["example.com", " http://a", "http://", "http://a b", "/images/x.png", "http://é.com"] {
            assert!(valid_url(bad).is_err(), "{bad}");
        }
    }
}
