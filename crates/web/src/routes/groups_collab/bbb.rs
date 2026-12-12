//! `BigBlueButtonConference.send_request`: a signed GET to the BigBlueButton
//! API through `CanvasHttp` inside `Canvas.timeout_protection`, `nil`
//! unless it answers 2xx with `returncode` SUCCESS. The port makes the same
//! call; an answer Rails would parse goes to Rails (a GET, before any write).

use canvas_db::groups_collab_store::PluginSettingRow;

use super::collab_conf_html::yaml_get_str_pub as yaml_str;
use crate::api::Fallback;
use crate::canvas_http;

/// A plugin's `domain` and decrypted `secret` (`config[:secret_dec]`).
struct Config {
    domain: String,
    secret: String,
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

fn config(row: Option<&PluginSettingRow>, keys: &[String]) -> Result<Option<Config>, Fallback> {
    let Some(row) = row.filter(|r| !r.disabled.unwrap_or(false)) else { return Ok(None) };
    let s = row.settings.as_deref();
    let domain = yaml_str(s, "domain").unwrap_or_default();
    let secret = match (yaml_str(s, "secret_enc"), yaml_str(s, "secret_salt")) {
        (Some(enc), Some(salt)) => canvas_core::security::decrypt_password(&enc, &salt, "instructure_plugin_setting", keys)
            .ok_or(Fallback("BigBlueButton secret"))?,
        (None, _) => String::new(),
        _ => return Err(Fallback("BigBlueButton secret")),
    };
    Ok(Some(Config { domain, secret, raw: row.settings.clone() }))
}

/// `CGI.escape`.
fn escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'*' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl Bbb {
    /// The `big_blue_button` and `big_blue_button_fallback` plugin settings.
    pub(super) async fn load(ctx: &crate::ctx::Ctx) -> Result<Bbb, Fallback> {
        let pool = ctx.app.db.default_pool();
        let keys = &ctx.app.encryption_keys;
        let rows: Vec<PluginSettingRow> = sqlx_rows(pool).await?;
        let current = rows.iter().find(|r| r.name == "big_blue_button" && !r.disabled.unwrap_or(false));
        let use_fallback = current
            .and_then(|r| yaml_str(r.settings.as_deref(), "use_fallback"))
            .is_some_and(|v| !matches!(v.as_str(), "" | "false" | "0" | "f" | "off" | "no"));
        Ok(Bbb {
            clock: ctx.clock,
            use_fallback,
            config: config(rows.iter().find(|r| r.name == "big_blue_button"), keys)?,
            fallback: config(rows.iter().find(|r| r.name == "big_blue_button_fallback"), keys)?,
        })
    }

    /// `use_fallback_config?`: the current config says `use_fallback` and the
    /// conference saved another domain.
    pub(super) fn uses_fallback(&self, conference_settings: Option<&str>) -> bool {
        self.use_fallback && yaml_str(conference_settings, "domain") != self.config.as_ref().map(|c| c.domain.clone())
    }

    /// `send_request(action, options, use_fallback_config:)`: `Ok(())` when
    /// Rails gets `nil`; an answer Rails would parse goes to Rails.
    pub(super) async fn send_request(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        action: &str,
        options: &[(&str, &str)],
        use_fallback_config: bool,
    ) -> Result<(), Fallback> {
        match self.request(pool, test_mode, action, options, use_fallback_config).await? {
            Some(_) => Err(Fallback("BigBlueButton API answered")),
            None => Ok(()),
        }
    }

    /// `send_request`: the answer's XML when `returncode` is SUCCESS, `None`
    /// where Rails gets `nil`.
    pub(super) async fn request(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        action: &str,
        options: &[(&str, &str)],
        use_fallback_config: bool,
    ) -> Result<Option<String>, Fallback> {
        // `config_to_use[:secret_dec]` on a nil config raises inside the rescue: nil
        let Some(url) = self.generate_request(action, options, use_fallback_config) else { return Ok(None) };
        // Rails' `logger.debug "big blue button api call: #{url_str}"`
        tracing::info!(url = %url, "big blue button api call");
        let res = canvas_http::timeout_protection(
            pool, "big_blue_button", test_mode, self.clock, canvas_http::get(&url, 5, test_mode),
        )
        .await?;
        match res {
            Some(Ok(r)) if (200..300).contains(&r.status) => {
                let body = String::from_utf8_lossy(&r.body).into_owned();
                Ok((top_level_text(&body, "returncode").as_deref() == Some("SUCCESS")).then_some(body))
            }
            // timed out, skipped, refused, or not 2xx: nil
            _ => Ok(None),
        }
    }

    /// `generate_request(action, options, use_fallback_config:)`: the signed URL,
    /// `None` with no config (Rails raises on `nil[:secret_dec]`).
    pub(super) fn generate_request(&self, action: &str, options: &[(&str, &str)], use_fallback_config: bool) -> Option<String> {
        let cfg = self.config_to_use(use_fallback_config)?;
        // `Hash#to_query`: escaped pairs, sorted
        let mut pairs: Vec<String> = options.iter().map(|(k, v)| format!("{}={}", escape(k), escape(v))).collect();
        pairs.sort();
        let query = pairs.join("&");
        let digest = crate::routes::lti::crypto::sha1_digest(format!("{action}{query}{}", cfg.secret).as_bytes());
        let checksum: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Some(format!("https://{}/bigbluebutton/api/{action}?{query}&checksum={checksum}", cfg.domain))
    }

    pub(super) fn secret(&self, use_fallback_config: bool) -> Option<&str> {
        self.config_to_use(use_fallback_config).map(|c| c.secret.as_str())
    }

    fn config_to_use(&self, use_fallback_config: bool) -> Option<&Config> {
        match (use_fallback_config, &self.fallback) {
            (true, Some(f)) if !f.domain.is_empty() || !f.secret.is_empty() => Some(f),
            _ => self.config.as_ref(),
        }
    }

    /// `config[key]` of the current plugin, as the Ruby value its YAML holds.
    pub(super) fn config_value(&self, key: &str) -> canvas_core::yaml::RubyValue {
        use canvas_core::yaml::{self, RubyValue};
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

/// `xml_to_hash(xml)[name]` for a text element directly under the root:
/// `nil` for an empty element, else its content with entities decoded.
pub(super) fn top_level_text(xml: &str, name: &str) -> Option<String> {
    let mut depth = 0usize;
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i..];
        let end = rest.find('>')?;
        let tag = &rest[1..end];
        if tag.starts_with('?') || tag.starts_with('!') {
            rest = &rest[end + 1..];
            continue;
        }
        if let Some(_closing) = tag.strip_prefix('/') {
            depth = depth.saturating_sub(1);
            rest = &rest[end + 1..];
            continue;
        }
        let self_closing = tag.ends_with('/');
        let tag_name = tag.trim_end_matches('/').split_whitespace().next().unwrap_or("");
        if depth == 1 && tag_name == name {
            if self_closing {
                return None;
            }
            let body = &rest[end + 1..];
            let close = body.find(&format!("</{name}>"))?;
            let inner = &body[..close];
            if inner.is_empty() || inner.contains('<') {
                return None;
            }
            return Some(
                inner.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"),
            );
        }
        if !self_closing {
            depth += 1;
        }
        rest = &rest[end + 1..];
    }
    None
}

async fn sqlx_rows(pool: &canvas_db::PgPool) -> Result<Vec<PluginSettingRow>, Fallback> {
    Ok(canvas_db::media_services_rows::bbb_plugin_settings(pool)
        .await?
        .into_iter()
        .map(|(name, settings, disabled)| PluginSettingRow { name, settings, disabled })
        .collect())
}
