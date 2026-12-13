//! `BigBlueButtonConference.send_request`: a signed GET to the BigBlueButton
//! API through `CanvasHttp` inside `Canvas.timeout_protection`, `nil`
//! unless it answers 2xx with `returncode` SUCCESS. The port makes the same
//! call; an answer Rails would parse goes to Rails (a GET, before any write).

use canvas_db::groups_collab_store::PluginSettingRow;

use super::collab_conf_html::yaml_get_str_pub as yaml_str;
use canvas_core::yaml::RubyValue;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::canvas_http;

/// A plugin's `domain` and decrypted `secret` (`config[:secret_dec]`).
struct Config {
    domain: String,
    /// `None` when the plugin saved no secret: Rails' checksum raises on it.
    secret: Option<String>,
    /// The plugin's `settings` YAML, for keys read as Ruby values.
    raw: Option<String>,
}

pub(super) struct Bbb {
    clock: crate::ctx::Clock,
    config: Option<Config>,
    fallback: Option<Config>,
    /// The current config's `use_fallback`.
    use_fallback: bool,
}

/// The plugin's settings when `Canvas::Plugin#enabled?`; Rails reads a
/// disabled or undecryptable plugin as no config.
fn plugin_config(row: Option<&PluginSettingRow>, keys: &[String]) -> Option<Config> {
    let row = row.filter(|r| !r.disabled.unwrap_or(false))?;
    let secret = canvas_db::groups_collab_store::plugin_secret(row, keys)?;
    let domain = yaml_str(row.settings.as_deref(), "domain").unwrap_or_default();
    Some(Config { domain, secret, raw: row.settings.clone() })
}

impl Bbb {
    /// The `big_blue_button` and `big_blue_button_fallback` plugin settings.
    pub(super) async fn load(ctx: &crate::ctx::Ctx) -> Result<Bbb, Fallback> {
        let pool = ctx.app.db.default_pool();
        let keys = &ctx.app.encryption_keys;
        let rows: Vec<PluginSettingRow> = sqlx_rows(pool).await?;
        let config = plugin_config(rows.iter().find(|r| r.name == "big_blue_button"), keys);
        let use_fallback = config
            .as_ref()
            .and_then(|c| yaml_str(c.raw.as_deref(), "use_fallback"))
            .is_some_and(|v| !matches!(v.as_str(), "" | "false" | "0" | "f" | "off" | "no"));
        Ok(Bbb {
            clock: ctx.clock,
            use_fallback,
            config,
            fallback: plugin_config(rows.iter().find(|r| r.name == "big_blue_button_fallback"), keys),
        })
    }

    /// `use_fallback_config?`: the current config says `use_fallback` and the
    /// conference saved another domain.
    pub(super) fn uses_fallback(&self, conference_settings: Option<&str>) -> bool {
        self.use_fallback && yaml_str(conference_settings, "domain") != self.config.as_ref().map(|c| c.domain.clone())
    }

    /// `send_request(action, options, use_fallback_config:)`: the answer's
    /// `xml_to_hash` when it says `returncode` SUCCESS, `None` where Rails
    /// gets `nil` (no config, a failed call, a non-2xx answer, or anything
    /// that raises inside its `rescue`).
    pub(super) async fn request(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        action: &str,
        options: &[(&str, &str)],
        use_fallback_config: bool,
    ) -> Result<Option<Map<String, Value>>, Fallback> {
        let values: Vec<(&str, RubyValue)> = options.iter().map(|(k, v)| (*k, RubyValue::Str((*v).to_string()))).collect();
        self.request_values(pool, test_mode, action, &values, use_fallback_config).await
    }

    /// [`Bbb::request`] with options of any Ruby value.
    pub(super) async fn request_values(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        action: &str,
        options: &[(&str, RubyValue)],
        use_fallback_config: bool,
    ) -> Result<Option<Map<String, Value>>, Fallback> {
        // `config_to_use[:secret_dec]` on a nil config raises inside the rescue: nil
        let Some(url) = self.generate_request_values(action, options, use_fallback_config) else { return Ok(None) };
        // Rails' `logger.debug "big blue button api call: #{url_str}"`
        tracing::info!(url = %url, "big blue button api call");
        let res = canvas_http::timeout_protection(
            pool, "big_blue_button", test_mode, self.clock, canvas_http::get(&url, 5, test_mode),
        )
        .await?;
        match res {
            Some(Ok(r)) if (200..300).contains(&r.status) => {
                // `response[:returncode]` raises for an Array or String root: nil
                match xml_to_hash(&String::from_utf8_lossy(&r.body)) {
                    Some(Value::Object(m)) if m.get("returncode").and_then(Value::as_str) == Some("SUCCESS") => Ok(Some(m)),
                    _ => Ok(None),
                }
            }
            // timed out, skipped, refused, or not 2xx: nil
            _ => Ok(None),
        }
    }

    /// `generate_request(action, options, use_fallback_config:)`: the signed
    /// URL, `None` with no config (Rails raises on `nil[:secret_dec]`).
    pub(super) fn generate_request_values(&self, action: &str, options: &[(&str, RubyValue)], use_fallback_config: bool) -> Option<String> {
        let cfg = self.config_to_use(use_fallback_config)?;
        let query = to_query(options);
        let secret = cfg.secret.as_deref()?;
        let digest = crate::routes::lti::crypto::sha1_digest(format!("{action}{query}{secret}").as_bytes());
        let checksum: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Some(format!("https://{}/bigbluebutton/api/{action}?{query}&checksum={checksum}", cfg.domain))
    }

    pub(super) fn secret(&self, use_fallback_config: bool) -> Option<&str> {
        self.config_to_use(use_fallback_config).and_then(|c| c.secret.as_deref())
    }

    fn config_to_use(&self, use_fallback_config: bool) -> Option<&Config> {
        match (use_fallback_config, &self.fallback) {
            (true, Some(f)) if !f.domain.is_empty() || f.secret.is_some() => Some(f),
            _ => self.config.as_ref(),
        }
    }

    /// `config[key]` of the current plugin, as the Ruby value its YAML holds.
    pub(super) fn config_value(&self, key: &str) -> RubyValue {
        use canvas_core::yaml;
        let Some(raw) = self.config.as_ref().and_then(|c| c.raw.as_deref()) else { return RubyValue::Nil };
        let entries = match yaml::decode(raw).map(RubyValue::from) {
            Ok(RubyValue::Hash(e) | RubyValue::HashWithIndifferentAccess(e)) => e,
            _ => return RubyValue::Nil,
        };
        entries
            .into_iter()
            .find(|(k, _)| matches!(k, RubyValue::Symbol(s) | RubyValue::Str(s) if s == key))
            .map_or(RubyValue::Nil, |(_, v)| v)
    }
}

/// The `big_blue_button` and `big_blue_button_fallback` rows.
async fn sqlx_rows(pool: &canvas_db::PgPool) -> Result<Vec<PluginSettingRow>, Fallback> {
    Ok(canvas_db::media_services_rows::bbb_plugin_settings(pool)
        .await?
        .into_iter()
        .map(|(name, settings, disabled)| PluginSettingRow { name, settings, disabled })
        .collect())
}

/// `xml_to_hash`: `None` where Nokogiri's document has no root (Rails'
/// `xml_to_value(nil)` raises inside the rescue).
pub(super) fn xml_to_hash(xml: &str) -> Option<Value> {
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(xml, opts).ok()?;
    Some(xml_to_value(doc.root_element()))
}

/// `xml_to_value`: `nil` for a node without children, its text with no child
/// elements, an array for a plural element (`<bars><bar/>…`) or `playback`,
/// else a hash of the child elements (a repeated name keeps its first place
/// and its last value, like `to_h`).
fn xml_to_value(node: roxmltree::Node) -> Value {
    let elements: Vec<roxmltree::Node> = node.children().filter(|c| c.is_element()).collect();
    if node.children().next().is_none() {
        return Value::Null;
    }
    let Some(first) = elements.first() else {
        let text: String = node.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect();
        return Value::String(text);
    };
    let name = node.tag_name().name();
    if super::inflect::singularize(name) == first.tag_name().name() || name == "playback" {
        return Value::Array(elements.into_iter().map(xml_to_value).collect());
    }
    let mut out = Map::new();
    for child in elements {
        out.insert(child.tag_name().name().to_string(), xml_to_value(child));
    }
    Value::Object(out)
}

/// `response[:recordings]` as `fetch_recordings` reads it: a String is no
/// recordings, and `Array(...)` wraps anything else.
pub(super) fn recordings_of(response: Option<&Map<String, Value>>) -> Vec<Value> {
    match response.and_then(|r| r.get("recordings")) {
        None | Some(Value::Null | Value::String(_)) => vec![],
        Some(Value::Array(a)) => a.clone(),
        // `Array(hash)` is its pairs
        Some(Value::Object(m)) => m.iter().map(|(k, v)| Value::Array(vec![Value::String(k.clone()), v.clone()])).collect(),
        Some(other) => vec![other.clone()],
    }
}

/// `BigBlueButtonConference#recordings`: the fetched recordings that aren't
/// deleted, as `recording_formats`.
pub(super) fn live_recordings(raw: &[Value]) -> Result<Vec<Value>, Fallback> {
    let mut out = Vec::new();
    for r in raw {
        if recording_get(r, "state")?.and_then(Value::as_str) != Some("deleted") {
            out.push(recording_formats(r)?);
        }
    }
    Ok(out)
}

/// A BigBlueButton conference as `preload_recordings` reads it.
pub(super) struct Recorded<'a> {
    pub id: i64,
    pub key: &'a str,
    pub settings: Option<&'a str>,
}

impl Bbb {
    /// `BigBlueButtonConference#fetch_recordings` without a preload: one
    /// `getRecordings` for the conference's own key.
    pub(super) async fn fetch_recordings(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        c: &Recorded<'_>,
    ) -> Result<Vec<Value>, Fallback> {
        let use_fallback = self.uses_fallback(c.settings);
        let res = self.request(pool, test_mode, "getRecordings", &[("meetingID", c.key)], use_fallback).await?;
        Ok(recordings_of(res.as_ref()))
    }

    /// `BigBlueButtonConference.preload_recordings(conferences)` for
    /// conferences with a key and `settings[:record]`: one `getRecordings` per
    /// 50 meeting ids, split by config. Each conference's fetched recordings.
    pub(super) async fn preload_recordings(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        conferences: &[Recorded<'_>],
    ) -> Result<std::collections::HashMap<i64, Vec<Value>>, Fallback> {
        let mut loaded = std::collections::HashMap::new();
        let (fallback, current): (Vec<&Recorded>, Vec<&Recorded>) =
            conferences.iter().partition(|c| self.uses_fallback(c.settings));
        for (group, use_fallback) in [(fallback, true), (current, false)] {
            for chunk in group.chunks(50) {
                let ids: Vec<&str> = chunk.iter().map(|c| c.key).collect();
                let res = self.request(pool, test_mode, "getRecordings", &[("meetingID", &ids.join(","))], use_fallback).await?;
                let mut grouped: Vec<(Option<Value>, Vec<Value>)> = Vec::new();
                for r in recordings_of(res.as_ref()) {
                    let meeting = recording_get(&r, "meetingID")?.cloned();
                    match grouped.iter_mut().find(|(m, _)| *m == meeting) {
                        Some((_, rs)) => rs.push(r),
                        None => grouped.push((meeting, vec![r])),
                    }
                }
                for c in chunk {
                    let mine = grouped.iter().find(|(m, _)| m.as_ref().and_then(Value::as_str) == Some(c.key));
                    loaded.insert(c.id, mine.map(|(_, rs)| rs.clone()).unwrap_or_default());
                }
            }
        }
        Ok(loaded)
    }
}

/// `recording[key]`, raising where Ruby's `[]` would on a non-Hash recording.
pub(super) fn recording_get<'a>(recording: &'a Value, key: &str) -> Result<Option<&'a Value>, Fallback> {
    match recording {
        Value::Object(m) => Ok(m.get(key)),
        Value::Array(_) | Value::String(_) => {
            Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()))
        }
        _ => Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into())),
    }
}

/// `recording_formats(recording)`.
pub(super) fn recording_formats(recording: &Value) -> Result<Value, Fallback> {
    let playback = match recording_get(recording, "playback")? {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Null) => return Err(Fallback::raised("NoMethodError", "undefined method 'map' for nil".into())),
        Some(_) => return Err(Fallback::raised("NoMethodError", "undefined method 'map' for an instance of String".into())),
    };
    let mut formats = Vec::new();
    for format in &playback {
        recording_get(format, "length")?;
        let Value::Object(mut f) = format.clone() else { continue };
        let kind = f.get("type").cloned().unwrap_or(Value::Null);
        let show = !matches!(f.get("length"), None | Some(Value::Null)) || kind.as_str() == Some("notes");
        let translated = match kind.as_str() {
            Some("notes") => json!("Notes"),
            Some("presentation") => json!("Presentation"),
            Some("statistics") => json!("Statistics"),
            Some("podcast") => json!("Podcast"),
            Some("video") => json!("Video"),
            _ => kind,
        };
        f.insert("translated_type".into(), translated);
        f.insert("show_to_students".into(), json!(show));
        formats.push(Value::Object(f));
    }
    // `filter_duration`: the first present `length.to_i`, else `each`'s receiver
    let duration = formats
        .iter()
        .find_map(|f| f.get("length").filter(|l| present(l)).map(|l| json!(ruby_to_i(l))))
        .unwrap_or_else(|| Value::Array(formats.clone()));
    let text = |k: &str| -> Result<Value, Fallback> { Ok(recording_get(recording, k)?.cloned().unwrap_or(Value::Null)) };
    let created = recording_get(recording, "startTime")?.map_or(0, ruby_to_i);
    Ok(json!({
        "recording_id": text("recordID")?,
        "title": text("name")?,
        "duration_minutes": duration,
        "playback_url": null,
        "playback_formats": formats,
        "created_at": created,
    }))
}

/// `Object#present?` for an `xml_to_value` result.
fn present(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.chars().all(char::is_whitespace),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => true,
    }
}

/// `to_i` of an `xml_to_value` result: nil is 0. Arrays and hashes don't
/// answer `to_i`; nothing BBB sends has one there.
fn ruby_to_i(v: &Value) -> i64 {
    v.as_str().map_or(0, |s| crate::api::paginate::ruby_to_i(s.replace('_', "").as_str()))
}

/// `Hash#to_query`: each value's `to_query(key)`, empty hashes and arrays
/// left out, sorted.
pub(super) fn to_query(options: &[(&str, RubyValue)]) -> String {
    let entries: Vec<(String, &RubyValue)> = options.iter().map(|(k, v)| ((*k).to_string(), v)).collect();
    hash_to_query(&entries, None)
}

fn hash_to_query(entries: &[(String, &RubyValue)], namespace: Option<&str>) -> String {
    let mut query: Vec<String> = entries
        .iter()
        .filter(|(_, v)| !is_empty_collection(v))
        .map(|(k, v)| {
            let key = namespace.map_or_else(|| k.clone(), |ns| format!("{ns}[{k}]"));
            value_to_query(v, &key)
        })
        .collect();
    if !namespace.is_some_and(|ns| ns.contains("[]")) {
        query.sort();
    }
    query.join("&")
}

fn is_empty_collection(v: &RubyValue) -> bool {
    match v {
        RubyValue::Array(a) => a.is_empty(),
        RubyValue::Hash(h) | RubyValue::HashWithIndifferentAccess(h) => h.is_empty(),
        _ => false,
    }
}

/// `value.to_query(key)`.
fn value_to_query(v: &RubyValue, key: &str) -> String {
    use crate::api::params::cgi_escape;
    match v {
        RubyValue::Array(a) if a.is_empty() => format!("{}=", cgi_escape(&format!("{key}[]"))),
        RubyValue::Array(a) => a.iter().map(|x| value_to_query(x, &format!("{key}[]"))).collect::<Vec<_>>().join("&"),
        RubyValue::Hash(h) | RubyValue::HashWithIndifferentAccess(h) => {
            let entries: Vec<(String, &RubyValue)> = h.iter().map(|(k, v)| (to_param(k), v)).collect();
            hash_to_query(&entries, Some(key))
        }
        RubyValue::Anchor(_, inner) => value_to_query(inner, key),
        other => format!("{}={}", cgi_escape(key), cgi_escape(&to_param(other))),
    }
}

/// `to_param.to_s` of a scalar settings value.
fn to_param(v: &RubyValue) -> String {
    match v {
        RubyValue::Nil => String::new(),
        RubyValue::Bool(b) => b.to_string(),
        RubyValue::Int(n) => n.to_string(),
        RubyValue::UInt(n) => n.to_string(),
        RubyValue::Float(x) => crate::throttle::ruby_float(*x),
        RubyValue::BigDecimal(s) | RubyValue::Str(s) | RubyValue::Symbol(s) | RubyValue::Class(s) | RubyValue::Module(s) => s.clone(),
        RubyValue::Binary(b) => String::from_utf8_lossy(b).into_owned(),
        RubyValue::Date(d) => format!("{:04}-{:02}-{:02}", d.year, d.month, d.day),
        RubyValue::Time(t) => {
            let zone = if t.utc { "UTC".to_string() } else { offset(t.utc_offset, "") };
            format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} {zone}", t.year, t.month, t.day, t.hour, t.min, t.sec)
        }
        RubyValue::DateTime(t) => format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}",
            t.year, t.month, t.day, t.hour, t.min, t.sec, offset(if t.utc { 0 } else { t.utc_offset }, ":")
        ),
        RubyValue::Anchor(_, inner) => to_param(inner),
        // objects print their class and address
        RubyValue::Object { class, .. } | RubyValue::Struct { class, .. } | RubyValue::ActiveRecord { class, .. }
        | RubyValue::ActiveRecordKey { class, .. } => format!("#<{class}>"),
        RubyValue::Alias(_) | RubyValue::Array(_) | RubyValue::Hash(_) | RubyValue::HashWithIndifferentAccess(_) => String::new(),
    }
}

/// `+HHMM` (or `+HH:MM`) for an offset in seconds.
fn offset(secs: i32, sep: &str) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.unsigned_abs();
    format!("{sign}{:02}{sep}{:02}", a / 3600, (a % 3600) / 60)
}

/// An `xml_to_value` result as the Ruby value saved into settings: hashes
/// keyed by symbols.
pub(super) fn xml_value_to_ruby(v: &Value) -> RubyValue {
    match v {
        Value::String(s) => RubyValue::Str(s.clone()),
        Value::Array(a) => RubyValue::Array(a.iter().map(xml_value_to_ruby).collect()),
        Value::Object(m) => RubyValue::Hash(m.iter().map(|(k, v)| (RubyValue::Symbol(k.clone()), xml_value_to_ruby(v))).collect()),
        _ => RubyValue::Nil,
    }
}
