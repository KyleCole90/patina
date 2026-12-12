//! `params[:developer_key]` (form or JSON body), `developer_key_params`'s
//! permit list, and what assigning it does to a `DeveloperKey` before save:
//! the attribute casts and setters, `before_validation` and `before_save`
//! callbacks, and the validations. Anything Rails would turn into a
//! validation error or a database error is a [`Fallback`].

use canvas_db::dev_keys_store::{Fields, Key};
use super::scopes;
use crate::api::{Call, Fallback, Param};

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
    /// A value that isn't a hash.
    Other(Param),
    /// A hash: its `event`, whether it had any key, and the permitted pairs.
    Hash { event: Option<Param>, empty: bool, attrs: Vec<(String, Input)> },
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
    let map = match call.params.value("developer_key") {
        None => return Ok(Submitted::Missing),
        Some(Param::Hash(map)) => map,
        Some(other) => return Ok(Submitted::Other(other.clone())),
    };
    let mut event = None;
    let mut attrs = Vec::new();
    for (k, v) in map {
        if k == "event" {
            event = Some(v.clone());
            continue;
        }
        if !permitted(k) {
            continue;
        }
        // `permit`: `redirect_uris` takes a scalar or an array of scalars,
        // `scopes` only an array, the rest only scalars; anything else is dropped
        let list_ok = k == "redirect_uris" || k == "scopes";
        let input = match v {
            Param::Hash(_) => continue,
            Param::List(_) if !list_ok => continue,
            Param::List(items) if items.iter().any(|i| matches!(i, Param::Hash(_) | Param::List(_))) => continue,
            Param::List(items) => Input::List(
                items
                    .iter()
                    .map(|i| match i {
                        Param::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect::<Option<_>>()
                    .ok_or(Fallback("developer_key list of non-strings"))?,
            ),
            _ if k == "scopes" => continue,
            Param::Null => Input::Null,
            Param::Bool(b) => Input::Bool(*b),
            Param::Str(s) => Input::Str(s.clone()),
            Param::Num(_) => return Err(Fallback("developer_key value type")),
        };
        attrs.push((k.clone(), input));
    }
    Ok(Submitted::Hash { event, empty: map.is_empty(), attrs })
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

/// `ActiveModel::Type::String#cast`: `true` is `"t"`, `false` is `"f"`.
fn string(v: &Input) -> Result<Option<String>, Fallback> {
    match v {
        Input::Null => Ok(None),
        Input::Str(s) => Ok(Some(s.clone())),
        Input::Bool(b) => Ok(Some(if *b { "t" } else { "f" }.to_string())),
        Input::List(_) => Err(Fallback("developer_key string value type")),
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

    /// `validate_scopes!`, `validates_as_url :redirect_uri`, `validate_redirect_uris`.
    /// Returns `Ok(Ok(self))` on valid, `Ok(Err(errors))` for ActiveModel 400 errors
    /// `(attribute, message, type)`, or `Err(Fallback)` when Rails would rewrite a URL.
    pub fn validate_for_save(&self) -> Result<Result<(), Vec<(&'static str, String, String)>>, Fallback> {
        let mut errs: Vec<(&'static str, String, String)> = Vec::new();
        let mut seen = Vec::new();
        let mut bad_scopes = Vec::new();
        for s in &self.scopes {
            if !seen.contains(s) {
                seen.push(s.clone());
                if !scopes::known(s) {
                    bad_scopes.push(s.clone());
                }
            }
        }
        if !bad_scopes.is_empty() {
            let msg = format!("cannot contain {}", bad_scopes.join(", "));
            errs.push(("scopes", msg.clone(), msg));
        }
        if let Some(uri) = &self.fields.redirect_uri {
            match check_url(uri) {
                UrlCheck::Valid => {}
                UrlCheck::Invalid => {
                    errs.push(("redirect_uri", "is not a valid URL".into(), "is not a valid URL".into()));
                }
                UrlCheck::MaybeRewrite => return Err(Fallback("redirect URI Rails would rewrite or reject")),
            }
        }
        let mut uris_invalid = false;
        for uri in &self.fields.redirect_uris {
            match check_url(uri) {
                UrlCheck::Valid => {}
                UrlCheck::Invalid => {
                    uris_invalid = true;
                    break;
                }
                UrlCheck::MaybeRewrite => return Err(Fallback("redirect URI Rails would rewrite or reject")),
            }
        }
        if uris_invalid {
            errs.push(("redirect_uris", "is not a valid URI".into(), "is not a valid URI".into()));
        } else if self.fields.redirect_uris.iter().any(|u| u.chars().count() > 4096) {
            errs.push(("redirect_uris", "a redirect_uri is too long".into(), "a redirect_uri is too long".into()));
        }
        if errs.is_empty() {
            Ok(Ok(()))
        } else {
            Ok(Err(errs))
        }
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

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum UrlCheck {
    Valid,
    Invalid,
    MaybeRewrite,
}

/// Classifies `CanvasHttp.validate_url(value, allowed_schemes: nil)`:
/// - `Valid`: accepted unchanged.
/// - `Invalid`: rejected with `CanvasHttp::Error` / `URI::Error`.
/// - `MaybeRewrite`: schemeless host or edge case Rails may rewrite by prepending `http://`.
pub(crate) fn check_url(v: &str) -> UrlCheck {
    if v.is_empty() || v.chars().any(char::is_whitespace) || !v.is_ascii() {
        return UrlCheck::Invalid;
    }
    if let Some((scheme, rest)) = v.split_once("://") {
        let mut sc = scheme.chars();
        if !sc.next().is_some_and(|c| c.is_ascii_alphabetic())
            || !sc.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return UrlCheck::Invalid;
        }
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        let host = host.split(':').next().unwrap_or("");
        if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c)) {
            return UrlCheck::Invalid;
        }
        if !rest.chars().all(|c| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)) {
            return UrlCheck::Invalid;
        }
        return UrlCheck::Valid;
    }
    if v.starts_with('/') || v.contains(':') || !v.chars().all(|c| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)) {
        return UrlCheck::Invalid;
    }
    UrlCheck::MaybeRewrite
}

/// `CanvasHttp.validate_url(value, allowed_schemes: nil)` for a value it
/// returns unchanged: no surrounding whitespace, a scheme and a host, and
/// only characters `URI.parse` takes. Anything else Rails would rewrite or
/// reject.
pub(crate) fn valid_url(v: &str) -> Result<(), Fallback> {
    match check_url(v) {
        UrlCheck::Valid => Ok(()),
        UrlCheck::Invalid | UrlCheck::MaybeRewrite => Err(Fallback("redirect URI Rails would rewrite or reject")),
    }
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
