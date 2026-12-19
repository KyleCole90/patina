//! `config/initializers/outgoing_mail.rb`: `config/outgoing_mail.yml`'s
//! section for the Rails environment over the built-in defaults.

use std::sync::OnceLock;

pub struct Config {
    pub domain: String,
    /// SMTP `address` (ActionMailer's default `localhost`).
    pub address: String,
    /// SMTP `port` (default 25).
    pub port: u16,
    pub outgoing_address: Option<String>,
    pub delivery_method: String,
    /// `default_name` (`HostUrl.outgoing_email_default_name`).
    pub default_name: Option<String>,
    /// `reply_to_addresses` (`IncomingMail::ReplyToAddress.address_pool`).
    pub reply_to_addresses: Vec<String>,
    /// SMTP `user_name`, `password` and `authentication`.
    pub user_name: Option<String>,
    pub password: Option<String>,
    pub authentication: Option<String>,
    /// `enable_starttls_auto` (Rails' smtp default true), `openssl_verify_mode`,
    /// and `tls`/`ssl` (implicit TLS).
    pub enable_starttls_auto: bool,
    pub openssl_verify_mode: Option<String>,
    pub tls: bool,
    /// `IncomingMailProcessor::MailboxAccount.reply_to_enabled`:
    /// `reply_to_disabled.blank?`.
    pub reply_to_enabled: bool,
}

fn section_value<'a>(section: &'a yaml_rust2::Yaml, key: &str) -> Option<&'a yaml_rust2::Yaml> {
    let v = &section[key];
    if !v.is_badvalue() {
        return Some(v);
    }
    // a `<<: *alias` merge key
    let merged = &section["<<"];
    (!merged[key].is_badvalue()).then(|| &merged[key])
}

pub fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let env = rails_env();
        let text = std::fs::read_to_string(std::path::Path::new(&root).join("config/outgoing_mail.yml")).unwrap_or_default();
        let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok().and_then(|d| d.into_iter().next());
        let section = doc.as_ref().map(|d| d[env.as_str()].clone()).filter(|s| !s.is_badvalue() && !s.is_null());
        let get = |k: &str| section.as_ref().and_then(|s| section_value(s, k)).cloned();
        let str_of = |k: &str| get(k).and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|i| i.to_string())));
        Config {
            domain: str_of("domain").unwrap_or_else(|| "unknowndomain.example.com".into()),
            address: str_of("address").unwrap_or_else(|| "localhost".into()),
            port: str_of("port").and_then(|p| p.parse().ok()).unwrap_or(25),
            outgoing_address: str_of("outgoing_address"),
            delivery_method: str_of("delivery_method").unwrap_or_else(|| "smtp".into()),
            default_name: str_of("default_name"),
            reply_to_addresses: match get("reply_to_addresses") {
                Some(yaml_rust2::Yaml::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                Some(yaml_rust2::Yaml::String(s)) => vec![s],
                _ => Vec::new(),
            },
            user_name: str_of("user_name"),
            password: str_of("password"),
            authentication: str_of("authentication"),
            enable_starttls_auto: get("enable_starttls_auto").is_none_or(|v| !matches!(v, yaml_rust2::Yaml::Boolean(false) | yaml_rust2::Yaml::Null)),
            openssl_verify_mode: str_of("openssl_verify_mode"),
            tls: ["tls", "ssl"].iter().any(|k| get(k).is_some_and(|v| !matches!(v, yaml_rust2::Yaml::Boolean(false) | yaml_rust2::Yaml::Null))),
            reply_to_enabled: get("reply_to_disabled").is_none_or(|v| match v {
                yaml_rust2::Yaml::Null | yaml_rust2::Yaml::Boolean(false) => true,
                yaml_rust2::Yaml::String(s) => s.trim().is_empty(),
                _ => false,
            }),
        }
    })
}

/// The Rails environment whose config sections apply: the test server's
/// (`test`) when this server stands in for it (`CANVAS_TEST_SERVER_MODE`),
/// else `RAILS_ENV`.
pub fn rails_env() -> String {
    if std::env::var("CANVAS_TEST_SERVER_MODE").is_ok_and(|v| v == "1") {
        return "test".into();
    }
    std::env::var("RAILS_ENV").unwrap_or_else(|_| "development".into())
}
