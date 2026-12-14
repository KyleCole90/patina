//! `OutcomesAcademicBenchmarkImportApiController`
//! (`app/controllers/outcomes_academic_benchmark_import_api_controller.rb`).
//! - `GET  /api/v1/global/outcomes_import/available`
//! - `POST /api/v1/global/outcomes_import`
//! - `GET  /api/v1/global/outcomes_import/migration_status/{migration_id}`

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::RubyValue;
use canvas_db::outcomes_rubrics_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::json;

use super::common::{Outcome, Perm, parse_id, unauthorized};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

pub async fn available(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, available_action).await
}

pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, create_action).await
}

pub async fn migration_status(
    State(app): State<AppState>,
    Path(migration_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| migration_status_action(call, migration_id)).await
}

/// `AcademicBenchmark.config`: `Canvas::Plugin.find("academic_benchmark_importer").settings`,
/// the saved `PluginSetting` where it is enabled and has settings, else the
/// plugin's defaults (no partner id or key).
struct Config {
    /// `!ruby/hash:ActiveSupport::HashWithIndifferentAccess` (`settings[:k]` and
    /// `settings["k"]` both hit); a plain `Hash` matches only the key's own type.
    indifferent: bool,
    root: Option<yaml_rust2::Yaml>,
    /// `converter_class` is a `!ruby/class` (what the plugin form saves).
    converter_class: Option<String>,
}

impl Config {
    async fn load(pool: &canvas_db::PgPool) -> Result<Config, Fallback> {
        let none = Config { indifferent: true, root: None, converter_class: None };
        let Some((Some(raw), disabled)) = db::plugin_settings_by_name(pool, "academic_benchmark_importer").await? else {
            return Ok(none);
        };
        if disabled == Some(true) {
            return Ok(none);
        }
        // Psych keeps anchors and `!ruby/class`, which canvas_core::yaml refuses
        let root = yaml_rust2::YamlLoader::load_from_str(&raw)
            .map_err(|e| Fallback::raised("Psych::SyntaxError", e.to_string()))?
            .into_iter()
            .next();
        if matches!(root, None | Some(yaml_rust2::Yaml::Null)) {
            return Ok(none);
        }
        let indifferent = raw.starts_with("--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess");
        let converter_class = regex::Regex::new(r"(?m)^:?converter_class: (?:&\S+ )?!ruby/class '([^']+)'")
            .expect("regex")
            .captures(&raw)
            .map(|c| c[1].to_string());
        Ok(Config { indifferent, root, converter_class })
    }

    /// `config[:key]` (`symbol`) or `config["key"]`.
    fn get(&self, key: &str, symbol: bool) -> Option<&yaml_rust2::Yaml> {
        let yaml_rust2::Yaml::Hash(h) = self.root.as_ref()? else { return None };
        let names: Vec<String> = match (self.indifferent, symbol) {
            (true, _) => vec![key.to_string()],
            (false, true) => vec![format!(":{key}")],
            (false, false) => vec![key.to_string()],
        };
        h.iter().find_map(|(k, v)| match k {
            yaml_rust2::Yaml::String(s) if names.contains(s) => Some(v),
            _ => None,
        })
    }

    fn present(&self, key: &str) -> bool {
        use yaml_rust2::Yaml as Y;
        match self.get(key, true) {
            None | Some(Y::Null | Y::Boolean(false) | Y::BadValue) => false,
            Some(Y::String(s)) => !s.chars().all(char::is_whitespace),
            Some(Y::Array(a)) => !a.is_empty(),
            Some(Y::Hash(h)) => !h.is_empty(),
            Some(_) => true,
        }
    }

    /// `AcademicBenchmark.check_config`.
    fn check(&self) -> Option<&'static str> {
        if !self.present("partner_key") {
            Some("(needs partner_key)")
        } else if !self.present("partner_id") {
            Some("(needs partner_id)")
        } else {
            None
        }
    }
}

fn yaml_to_s(v: Option<&yaml_rust2::Yaml>) -> String {
    use yaml_rust2::Yaml as Y;
    match v {
        Some(Y::String(s)) | Some(Y::Real(s)) => s.clone(),
        Some(Y::Integer(i)) => i.to_string(),
        Some(Y::Boolean(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// An exception the AcademicBenchmarks gem raises: `available` answers its
/// 500, `create` rescues it into its `error`.
struct Raised(&'static str, String);

impl From<Raised> for Fallback {
    fn from(Raised(class, message): Raised) -> Fallback {
        Fallback::raised(class, message)
    }
}

/// `AcademicBenchmarks::Api::Standards` over `AcademicBenchmarks::Api::Handle`
/// (HTTParty at `Constants.base_url`, Net::HTTP with VERIFY_PEER).
struct Api {
    partner_id: String,
    partner_key: String,
    expires: i64,
}

const AB_BASE: &str = "https://api.abconnect.certicaconnect.com/rest/v4.1";

#[derive(Clone)]
struct Authority {
    acronym: serde_json::Value,
    guid: serde_json::Value,
    descr: serde_json::Value,
}

impl Authority {
    fn to_json(&self) -> serde_json::Value {
        json!({ "acronym": self.acronym, "guid": self.guid, "descr": self.descr })
    }
}

impl Api {
    fn new(cfg: &Config, now: chrono::NaiveDateTime) -> Result<Api, Raised> {
        use yaml_rust2::Yaml as Y;
        let partner_key = match cfg.get("partner_key", true) {
            Some(Y::String(s)) => s.clone(),
            Some(Y::Integer(_)) => return Err(Raised("TypeError", "no implicit conversion of Integer into String".into())),
            _ => return Err(Raised("TypeError", "no implicit conversion into String".into())),
        };
        Ok(Api {
            partner_id: yaml_to_s(cfg.get("partner_id", true)),
            partner_key,
            // `expire_time_in_2_hours`
            expires: now.and_utc().timestamp() + 7200,
        })
    }

    /// `Standards#request_facet`: one page of no standards with the facet.
    async fn facet(&self, facet: &str, filter: Option<&str>) -> Result<serde_json::Value, Raised> {
        use base64::Engine;
        use hmac::{Hmac, Mac};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(self.partner_key.as_bytes()).expect("hmac key");
        mac.update(self.expires.to_string().as_bytes());
        let signature = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        let expires = self.expires.to_string();
        let mut q: Vec<(&str, &str)> = vec![
            ("facet", facet),
            ("partner.id", &self.partner_id),
            ("auth.signature", &signature),
            ("auth.expires", &expires),
        ];
        if let Some(f) = filter {
            q.push(("filter[standards]", f));
        }
        q.extend([("limit", "0"), ("offset", "0")]);
        // HTTParty's `HashConversions.to_params` (`ERB::Util.url_encode`)
        let enc = |s: &str| {
            s.bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => (b as char).to_string(),
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>()
        };
        let query = q.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&");
        let url = format!("{AB_BASE}/standards?{query}");
        let retry = std::env::var("ACADEMIC_BENCHMARKS_TOO_MANY_REQUESTS_RETRY")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .unwrap_or(5.0);
        let res = loop {
            let res = crate::canvas_http::service_request("GET", &url, &[], b"")
                .await
                .map_err(|e| Raised("SocketError", format!("Failed to open TCP connection to api.abconnect.certicaconnect.com:443 ({e:?})")))?;
            if res.status == 429 {
                tokio::time::sleep(std::time::Duration::from_secs_f64(retry.max(0.0))).await;
                continue;
            }
            break res;
        };
        if res.status != 200 {
            let reason = axum::http::StatusCode::from_u16(res.status)
                .ok()
                .and_then(|s| s.canonical_reason())
                .unwrap_or("");
            return Err(Raised(
                "RuntimeError",
                format!("Received response '{}: {reason}' requesting standards from Academic Benchmarks:", res.status),
            ));
        }
        // HTTParty parses a JSON content type; any other body stays a String
        let is_json = res.header("content-type").is_some_and(|c| c.to_ascii_lowercase().contains("json"));
        if !is_json {
            return Err(Raised("NoMethodError", "undefined method 'dig' for an instance of String".into()));
        }
        let page: serde_json::Value = serde_json::from_slice(&res.body)
            .map_err(|e| Raised("JSON::ParserError", e.to_string()))?;
        // `page.dig("meta", "facets", 0, "details")`
        let mut at = &page;
        for step in [Step::Key("meta"), Step::Key("facets"), Step::Index(0), Step::Key("details")] {
            let next = match (at, step) {
                (serde_json::Value::Object(o), Step::Key(k)) => o.get(k),
                (serde_json::Value::Array(a), Step::Index(i)) => a.get(i),
                (serde_json::Value::Null, _) => None,
                (other, _) => {
                    return Err(Raised("TypeError", format!("{} does not have #dig method", ruby_class(other))));
                }
            };
            match next {
                Some(v) if !v.is_null() => at = v,
                _ => return Ok(serde_json::Value::Null),
            }
        }
        Ok(at.clone())
    }

    /// `raw_facet(...).map { |a| Klass.from_hash(a["data"]) }`.
    async fn facet_items(&self, facet: &str, filter: Option<&str>) -> Result<Vec<Authority>, Raised> {
        let details = self.facet(facet, filter).await?;
        let serde_json::Value::Array(items) = details else {
            return Err(match details {
                serde_json::Value::Null => Raised("NoMethodError", "undefined method 'map' for nil".into()),
                other => Raised("NoMethodError", format!("undefined method 'map' for an instance of {}", ruby_class(&other))),
            });
        };
        items
            .iter()
            .map(|a| {
                let data = match a {
                    serde_json::Value::Object(o) => o.get("data").filter(|d| !d.is_null()),
                    _ => return Err(Raised("TypeError", "no implicit conversion of String into Integer".into())),
                };
                let Some(serde_json::Value::Object(d)) = data else {
                    return Err(Raised("NoMethodError", "undefined method '[]' for nil".into()));
                };
                let f = |k: &str| d.get(k).cloned().unwrap_or(serde_json::Value::Null);
                Ok(Authority { acronym: f("acronym"), guid: f("guid"), descr: f("descr") })
            })
            .collect()
    }

    fn authorities(&self) -> impl std::future::Future<Output = Result<Vec<Authority>, Raised>> + '_ {
        self.facet_items("document.publication.authorities", None)
    }

    /// `authority_publications(code_guid_or_desc)`.
    async fn authority_publications(&self, data: &serde_json::Value) -> Result<Vec<Authority>, Raised> {
        let matches: Vec<Authority> = self
            .authorities()
            .await?
            .into_iter()
            .filter(|a| ruby_eq(&a.acronym, data) || ruby_eq(&a.guid, data) || ruby_eq(&a.descr, data))
            .collect();
        let authority = match matches.len() {
            0 => {
                return Err(Raised(
                    "StandardError",
                    format!("No authority code, guid, or description matched '{}'", json_to_s(data)),
                ));
            }
            1 => &matches[0],
            _ => {
                let all = matches.iter().map(|m| m.to_json().to_string()).collect::<Vec<_>>().join("; ");
                return Err(Raised(
                    "StandardError",
                    format!("AUTHORITY code, guid, or description matched more than one authority.  matched '{all}'"),
                ));
            }
        };
        let filter = match &authority.guid {
            serde_json::Value::Null | serde_json::Value::Bool(false) => None,
            g => Some(format!("document.publication.authorities.guid eq '{}'", json_to_s(g))),
        };
        self.facet_items("document.publication", filter.as_deref()).await
    }
}

#[derive(Clone, Copy)]
enum Step {
    Key(&'static str),
    Index(usize),
}

fn ruby_class(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "NilClass",
        serde_json::Value::Bool(true) => "TrueClass",
        serde_json::Value::Bool(false) => "FalseClass",
        serde_json::Value::Number(n) if n.is_f64() => "Float",
        serde_json::Value::Number(_) => "Integer",
        serde_json::Value::String(_) => "String",
        serde_json::Value::Array(_) => "Array",
        serde_json::Value::Object(_) => "Hash",
    }
}

fn ruby_eq(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// `"#{value}"`.
fn json_to_s(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `AcademicBenchmark.sort_authorities_by_description` (`sort_by(&:description)`).
fn sort_by_descr(list: &mut [Authority]) -> Result<(), Raised> {
    if list.len() > 1 {
        if let Some(bad) = list.iter().find(|a| !a.descr.is_string()) {
            let other = if ruby_class(&bad.descr) == "NilClass" { "nil".to_string() } else { ruby_class(&bad.descr).to_string() };
            return Err(Raised("ArgumentError", format!("comparison of String with {other} failed")));
        }
    }
    list.sort_by(|a, b| a.descr.as_str().unwrap_or("").as_bytes().cmp(b.descr.as_str().unwrap_or("").as_bytes()));
    Ok(())
}

/// `AcademicBenchmark.list_of_available_guids`.
async fn list_of_available_guids(api: &Api) -> Result<serde_json::Value, Raised> {
    const NATIONAL: [&str; 3] = ["CC", "ISTE", "Achieve"];
    const COUNTRY: [&str; 2] = ["Australian Curriculum, Assessment and Reporting Authority", "UK Department for Education"];
    let is = |v: &serde_json::Value, set: &[&str]| v.as_str().is_some_and(|s| set.contains(&s));
    // `retrieve_authorities`: national, then country, then the rest
    let (mut national, rest): (Vec<_>, Vec<_>) =
        api.authorities().await?.into_iter().partition(|a| is(&a.acronym, &NATIONAL) || is(&a.descr, &NATIONAL));
    let (mut country, mut rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|a| is(&a.descr, &COUNTRY));
    sort_by_descr(&mut national)?;
    sort_by_descr(&mut country)?;
    sort_by_descr(&mut rest)?;
    let auths: Vec<Authority> = national.into_iter().chain(country).chain(rest).collect();
    // `nat_stds_guid_from_auths` and `extract_nat_stds`
    let nat = match auths.iter().find(|a| a.acronym.as_str() == Some("ISTE")).map(|a| a.guid.clone()) {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(guid) => api.authority_publications(&guid).await?,
    };
    let achieve = api.authority_publications(&json!("Achieve")).await?;
    let cc = api.authority_publications(&json!("CC")).await?;
    let out: Vec<serde_json::Value> = cc
        .iter()
        .chain(&achieve)
        .chain(&nat)
        .chain(&auths)
        .map(|a| json!({ "title": a.descr, "guid": a.guid }))
        .collect();
    Ok(serde_json::Value::Array(out))
}

async fn check_global_and_config(call: &Call) -> Result<Result<Config, Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(unauthorized(call)));
    };
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::account(&call.ctx).await?;
    if !grants_global_outcomes(call, site_admin.id, login.user.id).await? {
        return Ok(Err(unauthorized(call)));
    }
    let cfg = Config::load(pool).await?;
    if let Some(err) = cfg.check() {
        return Ok(Err(call.json(json!({ "error": format!("The AcademicBenchmark API is not configured {err}") }))));
    }
    Ok(Ok(cfg))
}

/// `Account.site_admin.grants_right?(user, :manage_global_outcomes)`.
async fn grants_global_outcomes(call: &Call, site_admin_id: i64, user_id: i64) -> Result<bool, Fallback> {
    let mut perm = Perm::load(
        call,
        GroupScope { users: vec![UserId(user_id)], accounts: vec![AccountId(site_admin_id)], ..GroupScope::default() },
        &OutcomesRubricsScope::default(),
    )
    .await?;
    let sa_id = AccountId(site_admin_id);
    perm.ask(|p| p.grants(p.account(sa_id), Some(UserId(user_id)), "manage_global_outcomes")).await
}

async fn available_action(call: Call) -> Outcome {
    let cfg = match check_global_and_config(&call).await? {
        Ok(cfg) => cfg,
        Err(res) => return Ok(res),
    };
    let api = Api::new(&cfg, call.ctx.clock.now_naive())?;
    Ok(call.json(list_of_available_guids(&api).await?))
}

fn valid_guid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 36 {
        return false;
    }
    // Rails regex: /[A-F0-9]{8}-[A-F0-9]{4}-[A-F0-9]{4}-[A-F0-9]{4}-[A-F0-9]{12}/i
    for start in 0..=(b.len() - 36) {
        let w = &b[start..start + 36];
        let ok = w[8] == b'-'
            && w[13] == b'-'
            && w[18] == b'-'
            && w[23] == b'-'
            && w.iter()
                .enumerate()
                .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) || c.is_ascii_hexdigit());
        if ok {
            return true;
        }
    }
    false
}

/// `OutcomeCalculationMethod::CALCULATION_METHODS`.
const CALCULATION_METHODS: [&str; 7] =
    ["decaying_average", "weighted_average", "standard_decaying_average", "n_mastery", "highest", "latest", "average"];

/// `"#{value}"` of a param.
fn param_to_s(p: Option<&Param>) -> String {
    match p {
        None | Some(Param::Null) => String::new(),
        Some(Param::Str(s)) | Some(Param::Num(s)) => s.clone(),
        Some(Param::Bool(b)) => b.to_string(),
        Some(other) => crate::after_write::RubyError::no_method_on("", other).message.replace("undefined method '' for ", ""),
    }
}

/// Ruby `Integer(string)`: surrounding whitespace, a sign, a `0x`/`0b`/`0o`/`0`
/// prefix and single underscores between digits.
fn ruby_integer_str(s: &str) -> Option<i64> {
    let t = s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let lower = t.to_ascii_lowercase();
    let (radix, digits) = if let Some(r) = lower.strip_prefix("0x") {
        (16, r)
    } else if let Some(r) = lower.strip_prefix("0b") {
        (2, r)
    } else if let Some(r) = lower.strip_prefix("0o") {
        (8, r)
    } else if let Some(r) = lower.strip_prefix("0d") {
        (10, r)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    let v = i64::from_str_radix(&digits.replace('_', ""), radix).ok()?;
    Some(if neg { -v } else { v })
}

/// The controller's `parse_int`: `Integer value`, else its message.
fn parse_int(p: Option<&Param>) -> Result<i64, String> {
    let n = match p {
        Some(Param::Str(s)) => ruby_integer_str(s),
        Some(Param::Num(s)) => s.parse::<i64>().ok().or_else(|| s.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)),
        _ => None,
    };
    n.ok_or_else(|| format!("invalid value, must be integer: {}", param_to_s(p)))
}

/// `valid_options`: the import's `migration_options`, else the message it raises.
fn valid_options(call: &Call) -> Result<Vec<(RubyValue, RubyValue)>, String> {
    let mut options = Vec::new();
    if call.params.has("calculation_method") {
        let cm = call.params.value("calculation_method");
        let method = match cm {
            Some(Param::Str(s)) if CALCULATION_METHODS.contains(&s.as_str()) => s.clone(),
            other => return Err(format!("invalid calculation_method: {}", param_to_s(other))),
        };
        let raw_int = call.params.value("calculation_int");
        let int = match raw_int {
            None | Some(Param::Null) => None,
            other => Some(parse_int(other)?),
        };
        let ok = match (method.as_str(), int) {
            ("decaying_average" | "weighted_average", Some(v)) => (1..=99).contains(&v),
            ("standard_decaying_average", Some(v)) => (50..=99).contains(&v),
            ("n_mastery", Some(v)) => (1..=10).contains(&v),
            ("highest" | "latest" | "average", None) => true,
            _ => false,
        };
        if !ok {
            return Err(format!("invalid calculation_int: {}", param_to_s(raw_int)));
        }
        options.push((RubyValue::Str("calculation_method".into()), RubyValue::Str(method)));
        options.push((RubyValue::Str("calculation_int".into()), int.map_or(RubyValue::Nil, RubyValue::Int)));
    }
    for key in ["mastery_points", "points_possible"] {
        if call.params.has(key) {
            let v = parse_int(call.params.value(key))?;
            options.push((RubyValue::Str(key.into()), RubyValue::Int(v)));
        }
    }
    match call.params.value("ratings") {
        None | Some(Param::Null) => {}
        Some(Param::List(items)) => {
            let mut ratings = Vec::new();
            for r in items {
                if !matches!(r, Param::Hash(_)) {
                    return Err(format!("invalid ratings value: {}", param_to_s(Some(r))));
                }
                let description = match r.get("description") {
                    Some(Param::Str(s)) => s.clone(),
                    other => return Err(format!("invalid description value: {}", param_to_s(other))),
                };
                let points = parse_int(r.get("points"))?;
                ratings.push(RubyValue::HashWithIndifferentAccess(vec![
                    (RubyValue::Str("description".into()), RubyValue::Str(description)),
                    (RubyValue::Str("points".into()), RubyValue::Int(points)),
                ]));
            }
            options.push((RubyValue::Str("ratings".into()), RubyValue::Array(ratings)));
        }
        Some(_) => return Err("ratings expected to be an array".into()),
    }
    Ok(options)
}

/// ActiveModel's integer cast of a string id: nil unless it starts with a
/// (signed) digit, else `to_i`.
fn cast_id(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let v: i64 = digits.parse().ok()?;
    Some(if neg { -v } else { v })
}

async fn create_action(call: Call) -> Outcome {
    let cfg = match check_global_and_config(&call).await? {
        Ok(cfg) => cfg,
        Err(res) => return Ok(res),
    };
    let Some(guid) = call.params.get("guid") else {
        return Ok(call.json(json!({ "error": "must specify a guid to import" })));
    };
    let options = match valid_options(&call) {
        Ok(o) => o,
        Err(e) => return Ok(call.json(json!({ "error": format!("Invalid parameters: {e}") }))),
    };
    if !valid_guid(guid) {
        return Ok(call.json(json!({ "error": format!("Invalid parameters: GUID is invalid: {guid}") })));
    }
    match import(&call, &cfg, guid, options).await? {
        Ok(migration_id) => Ok(call.json(json!({ "migration_id": migration_id, "guid": guid }))),
        Err(message) => Ok(call.json(json!({ "error": format!("Import failed to queue: {message}") }))),
    }
}

/// `AcademicBenchmark.import`: the new migration's id, or the message of what
/// it raised.
async fn import(
    call: &Call,
    cfg: &Config,
    guid: &str,
    options: Vec<(RubyValue, RubyValue)>,
) -> Result<Result<i64, String>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let api = match Api::new(cfg, now) {
        Ok(api) => api,
        Err(Raised(_, m)) => return Ok(Err(m)),
    };
    // `auth?(guid)`
    let is_auth = match api.authorities().await {
        Ok(list) => list.iter().any(|a| a.guid.as_str() == Some(guid)),
        Err(Raised(_, m)) => return Ok(Err(m)),
    };
    // `authorized?`
    const NOT: &str = "Not importing academic benchmark data because";
    let uid = canvas_db::settings::get(pool, "academic_benchmark_migration_user_id").await?;
    let Some(uid) = uid.filter(|u| !u.chars().all(char::is_whitespace)) else {
        return Ok(Err(format!("{NOT} no user id set")));
    };
    let user = match cast_id(&uid) {
        Some(id) if db::user_exists(pool, id).await? => id,
        _ => return Ok(Err(format!("{NOT} no user found matching id '{uid}'"))),
    };
    let site_admin = crate::site_admin::account(&call.ctx).await?;
    if !grants_global_outcomes(call, site_admin.id, user).await? {
        return Ok(Err(format!("{NOT} user with ID '{user}' isn't allowed to edit global outcomes")));
    }
    // `queue_migration_for`
    let s = |k: &str| RubyValue::Str(k.into());
    let guid_or_nil = |yes: bool| if yes { RubyValue::Str(guid.into()) } else { RubyValue::Nil };
    let converter = match &cfg.converter_class {
        Some(class) => RubyValue::Class(class.clone()),
        None => match cfg.get("converter_class", false) {
            Some(yaml_rust2::Yaml::String(v)) => RubyValue::Str(v.clone()),
            Some(yaml_rust2::Yaml::Integer(i)) => RubyValue::Int(*i),
            _ => RubyValue::Nil,
        },
    };
    let ms = vec![
        (s("converter_class"), converter),
        (s("migration_type"), s("academic_benchmark_importer")),
        (s("import_immediately"), RubyValue::Bool(true)),
        (s("authority"), guid_or_nil(is_auth)),
        (s("publication"), guid_or_nil(!is_auth)),
        (s("no_archive_file"), RubyValue::Bool(true)),
        (s("skip_import_notification"), RubyValue::Bool(true)),
        (s("skip_job_progress"), RubyValue::Bool(true)),
        (s("migration_options"), RubyValue::HashWithIndifferentAccess(options)),
        (s("strand"), s("academic_benchmark")),
    ];
    let yaml = canvas_core::yaml::encode_ruby(&RubyValue::HashWithIndifferentAccess(ms.clone()));
    let id = db::insert_global_migration(pool, site_admin.id, user, &yaml, now).await?;
    // write-safety: Rails saved the migration before `export_content` too
    canvas_db::migrations_rows::ensure_dummy_root_account(pool, now).await.map_err(Fallback::after_write)?;
    let mut cm = canvas_db::migrations_rows::content_migration_by_id(pool, id)
        .await
        .map_err(Fallback::after_write)?
        .ok_or(Fallback::AFTER_WRITE)?;
    cm.migration_type = Some("academic_benchmark_importer".into());
    // `export_content`: `Canvas::Migration::Worker.const_get(plugin.settings["worker"])`
    let worker = match cfg.get("worker", false) {
        Some(yaml_rust2::Yaml::String(w)) => Some(w.clone()),
        _ => None,
    };
    // `set_default_settings`: the site admin is its own root account
    let site_admin_settings = canvas_db::migrations_rows::account_by_id(pool, site_admin.id)
        .await
        .map_err(Fallback::after_write)?
        .and_then(|a| a.settings);
    let queued = crate::routes::migrations::queue_migration_with_settings(
        pool,
        now,
        &mut cm,
        ms,
        worker.as_deref(),
        site_admin_settings.as_deref(),
    )
    .await?;
    if let Err(message) = queued {
        return Ok(Err(message));
    }
    Ok(Ok(id))
}

async fn migration_status_action(call: Call, raw_migration_id: String) -> Outcome {
    if let Err(res) = check_global_and_config(&call).await? {
        return Ok(res);
    }
    if raw_migration_id.is_empty() {
        return Ok(call.json(json!({ "error": "must specify a migration id" })));
    }
    let pool = call.ctx.app.db.default_pool();
    let Ok(mid) = parse_id(&raw_migration_id) else {
        return Ok(call.json(json!({
            "error": format!("no content migration matching id {raw_migration_id}")
        })));
    };
    let Some(migration) = canvas_db::migrations_rows::content_migration_by_id(pool, mid).await? else {
        return Ok(call.json(json!({
            "error": format!("no content migration matching id {raw_migration_id}")
        })));
    };
    let data = crate::routes::migrations::migration_with_issues(&call, &migration).await?;
    Ok(call.json(data))
}
