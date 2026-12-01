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
}

pub(super) struct Bbb {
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
    Ok(Some(Config { domain, secret }))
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
    pub(super) async fn load(pool: &canvas_db::PgPool, keys: &[String]) -> Result<Bbb, Fallback> {
        let rows: Vec<PluginSettingRow> = sqlx_rows(pool).await?;
        let current = rows.iter().find(|r| r.name == "big_blue_button" && !r.disabled.unwrap_or(false));
        let use_fallback = current
            .and_then(|r| yaml_str(r.settings.as_deref(), "use_fallback"))
            .is_some_and(|v| !matches!(v.as_str(), "" | "false" | "0" | "f" | "off" | "no"));
        Ok(Bbb {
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
    /// Rails gets `nil`.
    pub(super) async fn send_request(
        &self,
        pool: &canvas_db::PgPool,
        test_mode: bool,
        action: &str,
        options: &[(&str, &str)],
        use_fallback_config: bool,
    ) -> Result<(), Fallback> {
        let cfg = match (use_fallback_config, &self.fallback) {
            (true, Some(f)) if !f.domain.is_empty() || !f.secret.is_empty() => Some(f),
            _ => self.config.as_ref(),
        };
        // `config_to_use[:secret_dec]` on a nil config raises inside the rescue: nil
        let Some(cfg) = cfg else { return Ok(()) };
        // `Hash#to_query`: escaped pairs, sorted
        let mut pairs: Vec<String> = options.iter().map(|(k, v)| format!("{}={}", escape(k), escape(v))).collect();
        pairs.sort();
        let query = pairs.join("&");
        let digest = crate::routes::lti::crypto::sha1_digest(format!("{action}{query}{}", cfg.secret).as_bytes());
        let checksum: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let url = format!("https://{}/bigbluebutton/api/{action}?{query}&checksum={checksum}", cfg.domain);
        // Rails' `logger.debug "big blue button api call: #{url_str}"`
        tracing::info!(url = %url, "big blue button api call");
        let res = canvas_http::timeout_protection(pool, "big_blue_button", test_mode, canvas_http::get(&url, 5, test_mode)).await?;
        match res {
            Some(Ok(r)) if (200..300).contains(&r.status) => {
                let body = String::from_utf8_lossy(&r.body);
                if body.contains("<returncode>SUCCESS</returncode>") {
                    return Err(Fallback("BigBlueButton API answered"));
                }
                Ok(())
            }
            // timed out, skipped, refused, or not 2xx: nil
            _ => Ok(()),
        }
    }
}

async fn sqlx_rows(pool: &canvas_db::PgPool) -> Result<Vec<PluginSettingRow>, Fallback> {
    Ok(canvas_db::media_services_rows::bbb_plugin_settings(pool)
        .await?
        .into_iter()
        .map(|(name, settings, disabled)| PluginSettingRow { name, settings, disabled })
        .collect())
}
