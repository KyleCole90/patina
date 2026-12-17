//! `Aws::DynamoDB::Client` (`simple_attributes`) for the JSON API calls
//! Canvas makes: one signed POST per operation, an error response raised as
//! `Aws::DynamoDB::Errors::<code>`.

use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::aws_sigv4::{Creds, sign_post};

/// `Canvas::AwsCredentialProvider.new(name, vault_path).credentials`,
/// with the SDK's check that they're set.
pub fn credentials(name: &str, vault_path: Option<&str>, test_mode: bool) -> Result<crate::aws_sigv4::Creds, Fallback> {
    let (key, secret, token) = match vault_path {
        Some(path) => crate::vault::aws_credentials(path, test_mode)?,
        None => {
            let Some(c) = crate::vault::credential(name, test_mode)? else {
                return Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()));
            };
            let s = |k: &str| c[k].as_str().map(str::to_string);
            (s("aws_access_key_id"), s("aws_secret_access_key"), s("aws_security_token"))
        }
    };
    match (key.filter(|k| !k.is_empty()), secret.filter(|s| !s.is_empty())) {
        (Some(access_key_id), Some(secret_access_key)) => Ok(crate::aws_sigv4::Creds { access_key_id, secret_access_key, session_token: token }),
        _ => Err(Fallback::raised("Aws::Errors::MissingCredentialsError", "unable to sign request without credentials set".into())),
    }
}

pub struct Client {
    pub endpoint: String,
    pub region: String,
    pub creds: Creds,
}

impl Client {
    /// One `DynamoDB_20120810.<op>` call.
    pub async fn call(&self, op: &str, body: &Value, now: chrono::DateTime<chrono::Utc>) -> Result<Value, Fallback> {
        self.request(op, body, now).await?.map_err(|(class, message)| Fallback::raised(class, message))
    }

    /// Some callers rescue DynamoDB service errors, while transport errors
    /// still propagate to the controller.
    pub async fn request(
        &self, op: &str, body: &Value, now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Result<Value, (&'static str, String)>, Fallback> {
        let body = body.to_string();
        let target = format!("DynamoDB_20120810.{op}");
        let signed = sign_post(
            &self.creds,
            "dynamodb",
            &self.region,
            &self.endpoint,
            &[("content-type", "application/x-amz-json-1.0"), ("x-amz-target", &target)],
            body.as_bytes(),
            now,
        );
        let headers: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let res = crate::canvas_http::post_with_headers(&self.endpoint, &headers, body.as_bytes())
            .await
            .map_err(|e| Fallback::raised("Seahorse::Client::NetworkingError", self.networking_message(&e)))?;
        let parsed: Value = serde_json::from_slice(&res.body).unwrap_or(Value::Null);
        if (200..300).contains(&res.status) {
            return Ok(Ok(parsed));
        }
        let code = parsed["__type"].as_str().and_then(|t| t.rsplit('#').next()).unwrap_or("ServiceError");
        let message = parsed["message"].as_str().or(parsed["Message"].as_str()).unwrap_or_default();
        Ok(Err((error_class(code), message.to_string())))
    }
}

impl Client {
    fn networking_message(&self, e: &crate::canvas_http::HttpError) -> String {
        networking_message(&self.endpoint, e)
    }
}

/// `Net::HTTP`'s message for a failed request to `endpoint`, as the AWS
/// SDK re-raises it.
pub fn networking_message(endpoint: &str, e: &crate::canvas_http::HttpError) -> String {
    use crate::canvas_http::HttpError;
    let authority = endpoint.split_once("://").map_or(endpoint, |(_, r)| r).split('/').next().unwrap_or_default();
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.to_string()),
        None => (authority.to_string(), if endpoint.starts_with("https") { "443".into() } else { "80".into() }),
    };
    match e {
        HttpError::Unresolvable => format!("Failed to open TCP connection to {host}:{port} (getaddrinfo(3): Name or service not known)"),
        HttpError::Io(m) if m.contains("refused") => {
            format!("Failed to open TCP connection to {host}:{port} (Connection refused - connect(2) for \"{host}\" port {port})")
        }
        other => format!("{other:?}"),
    }
}

/// `Aws::DynamoDB::Errors::<code>`, interned: the SDK names an error class
/// after any code the service sends.
fn error_class(code: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static CLASSES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let name = format!("Aws::DynamoDB::Errors::{code}");
    let mut set = CLASSES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = set.get(name.as_str()) {
        return c;
    }
    let c: &'static str = Box::leak(name.into_boxed_str());
    set.insert(c);
    c
}

/// A value as `simple_attributes` hands it to Ruby, and back.
#[derive(Clone, Debug, PartialEq)]
pub enum Rb {
    Nil,
    Bool(bool),
    Str(String),
    Int(String),
    Float(String),
    /// An `N` attribute: a `BigDecimal`.
    Dec(String),
    List(Vec<Rb>),
    Map(Vec<(String, Rb)>),
}

impl Rb {
    /// The attribute value the SDK marshals this into.
    pub fn to_attr(&self) -> Value {
        match self {
            Rb::Nil => json!({ "NULL": true }),
            Rb::Bool(b) => json!({ "BOOL": b }),
            Rb::Str(s) => json!({ "S": s }),
            Rb::Int(n) | Rb::Float(n) | Rb::Dec(n) => json!({ "N": n }),
            Rb::List(l) => json!({ "L": l.iter().map(Rb::to_attr).collect::<Vec<_>>() }),
            Rb::Map(m) => json!({ "M": m.iter().map(|(k, v)| (k.clone(), v.to_attr())).collect::<Map<_, _>>() }),
        }
    }

    /// An attribute value from a response.
    pub fn from_attr(v: &Value) -> Rb {
        let Some((t, v)) = v.as_object().and_then(|o| o.iter().next()) else {
            return Rb::Nil;
        };
        match (t.as_str(), v) {
            ("S", Value::String(s)) => Rb::Str(s.clone()),
            ("N", Value::String(n)) => Rb::Dec(n.clone()),
            ("BOOL", Value::Bool(b)) => Rb::Bool(*b),
            ("L", Value::Array(l)) => Rb::List(l.iter().map(Rb::from_attr).collect()),
            ("M", Value::Object(m)) => Rb::Map(m.iter().map(|(k, v)| (k.clone(), Rb::from_attr(v))).collect()),
            ("SS", Value::Array(l)) => Rb::List(l.iter().filter_map(|s| s.as_str().map(|s| Rb::Str(s.into()))).collect()),
            _ => Rb::Nil,
        }
    }

    /// A param as Rails holds it.
    pub fn from_param(p: &crate::api::params::Param) -> Rb {
        use crate::api::params::Param;
        match p {
            Param::Null => Rb::Nil,
            Param::Bool(b) => Rb::Bool(*b),
            Param::Str(s) => Rb::Str(s.clone()),
            Param::Num(n) if p.ruby_class() == "Float" => Rb::Float(crate::api::params::ruby_num_to_s(n)),
            Param::Num(n) => Rb::Int(n.clone()),
            Param::List(l) => Rb::List(l.iter().map(Rb::from_param).collect()),
            Param::Hash(h) => Rb::Map(h.iter().map(|(k, v)| (k.clone(), Rb::from_param(v))).collect()),
        }
    }

    pub fn truthy(&self) -> bool {
        !matches!(self, Rb::Nil | Rb::Bool(false))
    }

    pub fn class(&self) -> &'static str {
        match self {
            Rb::Nil => "nil",
            Rb::Bool(true) => "true",
            Rb::Bool(false) => "false",
            Rb::Str(_) => "String",
            Rb::Int(_) => "Integer",
            Rb::Float(_) => "Float",
            Rb::Dec(_) => "BigDecimal",
            Rb::List(_) => "Array",
            Rb::Map(_) => "Hash",
        }
    }

    /// `"#{value}"`.
    pub fn to_s(&self) -> String {
        match self {
            Rb::Nil => String::new(),
            Rb::Bool(b) => b.to_string(),
            Rb::Str(s) | Rb::Int(s) | Rb::Float(s) => s.clone(),
            Rb::Dec(n) => bigdecimal_to_s(n),
            Rb::List(_) | Rb::Map(_) => self.inspect(),
        }
    }

    fn inspect(&self) -> String {
        match self {
            Rb::Nil => "nil".into(),
            Rb::Str(s) => crate::api::params::ruby_str_inspect(s),
            Rb::List(l) => format!("[{}]", l.iter().map(Rb::inspect).collect::<Vec<_>>().join(", ")),
            Rb::Map(m) => format!(
                "{{{}}}",
                m.iter().map(|(k, v)| format!("{} => {}", crate::api::params::ruby_str_inspect(k), v.inspect())).collect::<Vec<_>>().join(", ")
            ),
            other => other.to_s(),
        }
    }

    /// `as_json`.
    pub fn to_json(&self) -> Value {
        match self {
            Rb::Nil => Value::Null,
            Rb::Bool(b) => Value::Bool(*b),
            Rb::Str(s) => Value::String(s.clone()),
            Rb::Int(n) | Rb::Float(n) => serde_json::from_str(n).unwrap_or_else(|_| Value::String(n.clone())),
            Rb::Dec(n) => Value::String(bigdecimal_to_s(n)),
            Rb::List(l) => Value::Array(l.iter().map(Rb::to_json).collect()),
            Rb::Map(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
        }
    }
}

/// `BigDecimal#to_s`: `"0.15e1"`, `"0.0"`, `"-0.1e-2"`.
fn bigdecimal_to_s(n: &str) -> String {
    let (neg, n) = n.strip_prefix('-').map_or((false, n), |r| (true, r));
    let n = n.strip_prefix('+').unwrap_or(n);
    let (mant, exp) = match n.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i64>().unwrap_or(0)),
        None => (n, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let digits = format!("{int}{frac}");
    let lead = digits.len() - digits.trim_start_matches('0').len();
    let digits = digits.trim_matches('0');
    if digits.is_empty() {
        return if neg { "-0.0".into() } else { "0.0".into() };
    }
    let point = int.len() as i64 - lead as i64 + exp;
    format!("{}0.{digits}e{point}", if neg { "-" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_bigdecimals_like_ruby() {
        assert_eq!(bigdecimal_to_s("1"), "0.1e1");
        assert_eq!(bigdecimal_to_s("1.5"), "0.15e1");
        assert_eq!(bigdecimal_to_s("0"), "0.0");
        assert_eq!(bigdecimal_to_s("-2.5"), "-0.25e1");
        assert_eq!(bigdecimal_to_s("0.001"), "0.1e-2");
        assert_eq!(bigdecimal_to_s("100"), "0.1e3");
    }
}
