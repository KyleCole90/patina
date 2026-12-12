//! `params[:developer_key]` (form or JSON body), `developer_key_params`'s
//! permit list, and what assigning it does to a `DeveloperKey` before save:
//! the attribute casts and setters, `before_validation` and `before_save`
//! callbacks, and the validations.

use canvas_db::dev_keys_store::{Fields, Key};
use super::scopes;
use crate::api::{Call, Fallback, Param};
use crate::ruby_uri::{Checked, validate_url_any_scheme};

/// `params[:developer_key]`.
pub enum Submitted {
    /// The key isn't there.
    Missing,
    /// A value that isn't a hash.
    Other(Param),
    /// A hash: its `event`, whether it had any key, and the permitted pairs.
    Hash { event: Option<Param>, empty: bool, attrs: Vec<(String, Param)> },
}

const STRINGS: &[&str] = &[
    "email", "icon_url", "name", "notes", "redirect_uri", "unified_tool_id", "vendor_code",
    "client_credentials_audience",
];
const BOOLS: &[&str] = &["auto_expire_tokens", "visible", "test_cluster_only", "require_scopes", "allow_includes"];

fn permitted(attr: &str) -> bool {
    STRINGS.contains(&attr) || BOOLS.contains(&attr) || attr == "redirect_uris" || attr == "scopes"
}

pub fn read(call: &Call) -> Submitted {
    let map = match call.params.value("developer_key") {
        None => return Submitted::Missing,
        Some(Param::Hash(map)) => map,
        Some(other) => return Submitted::Other(other.clone()),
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
        match v {
            Param::Hash(_) => continue,
            Param::List(items) if !list_ok || items.iter().any(|i| matches!(i, Param::Hash(_) | Param::List(_))) => continue,
            Param::List(_) => {}
            _ if k == "scopes" => continue,
            _ => {}
        }
        attrs.push((k.clone(), v.clone()));
    }
    Submitted::Hash { event, empty: map.is_empty(), attrs }
}

/// `ActiveModel::Type::String#cast` on a permitted scalar.
fn string(v: &Param) -> Option<String> {
    match v {
        Param::Null => None,
        Param::Bool(b) => Some(if *b { "t" } else { "f" }.into()),
        other => Some(other.ruby_to_s()),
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
                auto_expire_tokens: Some(false),
                visible: Some(false),
                test_cluster_only: Some(false),
                require_scopes: Some(false),
                allow_includes: Some(false),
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
                auto_expire_tokens: Some(k.auto_expire_tokens),
                visible: Some(k.visible),
                test_cluster_only: Some(k.test_cluster_only),
                require_scopes: Some(k.require_scopes),
                allow_includes: Some(k.allow_includes),
                workflow_state: k.workflow_state.clone(),
            },
            scopes: scopes::parse(k.scopes.as_deref())?,
        })
    }

    /// `key.attributes = developer_key_params`, with each attribute's setter.
    pub fn assign(&mut self, attrs: &[(String, Param)]) -> Result<(), Fallback> {
        let f = &mut self.fields;
        for (attr, v) in attrs {
            match attr.as_str() {
                "name" => f.name = string(v),
                "email" => f.email = string(v),
                "icon_url" => f.icon_url = string(v),
                "notes" => f.notes = string(v),
                // `redirect_uri=`: `value.presence`
                "redirect_uri" => f.redirect_uri = string(v).filter(|s| !blank(s) && v != &Param::Bool(false)),
                "unified_tool_id" => f.unified_tool_id = string(v),
                "vendor_code" => f.vendor_code = string(v),
                "client_credentials_audience" => f.client_credentials_audience = string(v),
                // `redirect_uris=`: a string splits on whitespace
                "redirect_uris" => {
                    f.redirect_uris = match v {
                        Param::Str(s) => s.split_ascii_whitespace().map(str::to_string).collect(),
                        Param::List(items) => items.iter().filter_map(string).collect(),
                        Param::Null => return Err(Fallback::nil_method("any?")),
                        // PG's array type casts a non-array scalar to a String.
                        _ => return Err(Fallback::raised("NoMethodError", "undefined method 'map' for an instance of String".into())),
                    }
                }
                // Preserve Ruby's typed equality in `normalize_scopes` before
                // `validate_scopes!` joins the invalid values into one message.
                "scopes" => {
                    let Param::List(items) = v else { unreachable!("permit only accepts arrays") };
                    self.scopes = items.iter().enumerate()
                        .filter(|(i, item)| !items[..*i].contains(item))
                        .map(|(_, item)| item.ruby_to_s())
                        .collect();
                }
                "auto_expire_tokens" => f.auto_expire_tokens = v.ar_bool(),
                "visible" => f.visible = v.ar_bool(),
                "test_cluster_only" => f.test_cluster_only = v.ar_bool(),
                "require_scopes" => f.require_scopes = v.ar_bool(),
                "allow_includes" => f.allow_includes = v.ar_bool(),
                _ => unreachable!("read keeps permitted attributes"),
            }
        }
        Ok(())
    }

    /// `validate_scopes!`, `validates_as_url :redirect_uri`, `validate_redirect_uris`.
    /// Returns `Ok(Ok(()))` on valid, `Ok(Err(errors))` for ActiveModel 400 errors
    /// `(attribute, message, type)`, or `Err(Fallback)` for a URL requiring Addressable encoding.
    pub fn validate_for_save(&mut self) -> Result<Result<(), Vec<(&'static str, String, String)>>, Fallback> {
        let mut errs: Vec<(&'static str, String, String)> = Vec::new();
        let bad_scopes: Vec<_> = self.scopes.iter().filter(|s| !scopes::known(s)).cloned().collect();
        if !bad_scopes.is_empty() {
            let msg = format!("cannot contain {}", bad_scopes.join(", "));
            errs.push(("scopes", msg.clone(), msg));
        }
        if let Some(uri) = &mut self.fields.redirect_uri
            && !normalize_url(uri)?
        {
            errs.push(("redirect_uri", "is not a valid URL".into(), "is not a valid URL".into()));
        }
        let mut uris_invalid = false;
        for uri in &mut self.fields.redirect_uris {
            if !normalize_url(uri)? {
                uris_invalid = true;
                break;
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

    /// `before_save` callbacks. A workflow transition uses update_attribute,
    /// which skips validation and still runs these callbacks.
    pub fn saved(mut self, has_jwk: bool, stored: Option<&Attrs>) -> Attrs {
        let f = &mut self.fields;
        // nullify_empty_icon_url, set_require_scopes
        if f.icon_url.as_deref().is_some_and(blank) {
            f.icon_url = None;
        }
        if has_jwk {
            f.require_scopes = Some(true);
        }
        f.scopes = match stored {
            Some(old) if old.scopes == self.scopes => old.fields.scopes.clone(),
            _ => scopes::dump(&self.scopes).expect("only validated scopes change"),
        };
        self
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

pub(super) fn normalize_url(uri: &mut String) -> Result<bool, Fallback> {
    match validate_url_any_scheme(uri) {
        Checked::Valid(normalized) => {
            *uri = normalized;
            Ok(true)
        }
        Checked::Invalid => Ok(false),
        Checked::Unported(reason) => Err(Fallback(reason)),
    }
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

/// The public JWK update only writes the JWK and require_scopes.
pub(crate) fn valid_url(v: &str) -> Result<(), Fallback> {
    match validate_url_any_scheme(v) {
        Checked::Valid(normalized) if normalized == v => Ok(()),
        _ => Err(Fallback("redirect URI Rails would rewrite or reject")),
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
