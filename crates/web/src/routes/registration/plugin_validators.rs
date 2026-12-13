//! Canvas::Plugin#validate_settings and the installed validators.
use super::plugins_registry::{PluginMeta, find_plugin};
use crate::api::{Call, Fallback, Param};
use crate::routes::accounts::param_to_bool;
use indexmap::IndexMap;

pub(super) type Fields = IndexMap<String, Param>;

fn slice(fields: &Fields, keys: &[&str]) -> Fields {
    keys.iter().filter_map(|key| fields.get(*key).map(|v| (key.to_string(), v.clone()))).collect()
}

fn boolean(value: Option<&Param>) -> Result<Param, Fallback> {
    match value {
        Some(Param::Hash(_) | Param::List(_)) => Ok(Param::Null),
        Some(Param::Num(n)) if n.contains(['.', 'e', 'E']) => Ok(Param::Null),
        _ => param_to_bool(value).map(Param::Bool),
    }
}

pub(super) async fn validate(
    call: &Call,
    plugin: &PluginMeta,
    mut fields: Fields,
    secret_present: bool,
) -> Result<Result<Fields, Vec<String>>, Fallback> {
    for value in fields.values_mut() {
        if let Param::Str(text) = value { *text = text.trim().to_owned(); }
    }
    let all_blank = fields.values().all(Param::blank);
    let any_blank = fields.values().any(Param::blank);
    let invalid = |message: &str| Ok(Err(vec![message.to_owned()]));
    let required = "All fields are required";
    let result = match plugin.id {
        "account_reports" | "i18n" => {
            for val in fields.values_mut() { *val = boolean(Some(val))?; }
            fields
        }
        "app_center" | "pandapub" | "diigo" | "etherpad" | "wimba" | "big_blue_button" | "big_blue_button_fallback" | "kaltura" if all_blank => Fields::new(),
        "app_center" | "pandapub" | "diigo" | "etherpad" | "wimba" if any_blank => return invalid(required),
        "app_center" | "pandapub" => {
            if !fields.get("base_url").and_then(Param::text).is_some_and(crate::ruby_uri::valid_reference) {
                return invalid("Invalid URL");
            }
            if plugin.id == "app_center" {
                slice(&fields, &["base_url", "token", "apps_index_endpoint", "app_reviews_endpoint"])
            } else {
                slice(&fields, &["base_url", "application_id", "key_id", "key_secret"])
            }
        }
        "big_blue_button" | "big_blue_button_fallback" => {
            let secret = fields.shift_remove("secret").filter(|s| !s.blank());
            let keys: &[&str] = if plugin.id == "big_blue_button" {
                &["domain", "recording_enabled", "replace_with_alternatives", "free_trial", "send_avatar", "use_fallback"]
            } else { &["domain"] };
            if fields.len() != keys.len() || fields.values().any(Param::blank) || (secret.is_none() && !secret_present) {
                return invalid(required);
            }
            let mut out = slice(&fields, keys);
            if let Some(secret) = secret { out.insert("secret".into(), secret); }
            for &key in &keys[1..] { out.insert(key.into(), boolean(fields.get(key))?); }
            out
        }
        "conditional_release_tuning" => {
            if fields.len() != 1 || !fields.contains_key("priority") {
                return invalid("Conditional release tuning settings can only accept priority");
            }
            if !matches!(fields["priority"].text(), Some("low" | "medium" | "high")) {
                return invalid("Conditional release tuning priority must be one of low, medium, high");
            }
            fields
        }
        "diigo" => {
            if !fields.contains_key("api_key") { return invalid("Configuration check failed, please check your settings"); }
            slice(&fields, &["api_key"])
        }
        "etherpad" => {
            let mut out = slice(&fields, &["domain", "name"]);
            let domain = fields.get("domain").and_then(Param::text).map(|s| {
                let s = s.strip_prefix("https:").or_else(|| s.strip_prefix("http:")).unwrap_or(s);
                Param::Str(s.trim_matches('/').to_owned())
            });
            out.insert("domain".into(), domain.unwrap_or(Param::Null));
            out.entry("name".into()).or_insert_with(|| Param::Str("EtherPad".into()));
            out
        }
        "google_drive" => {
            let keys = ["client_id", "client_secret", "redirect_uri", "client_secret_json"];
            if all_blank {
                keys.into_iter().map(|k| (k.to_owned(), Param::Str(String::new()))).collect()
            } else if let Some(raw) = fields.get("client_secret_json").and_then(Param::text).filter(|s| !s.is_empty()) {
                let Ok(json) = serde_json::from_str::<serde_json::Value>(raw) else { return invalid("Is not valid JSON") };
                let Some(web) = json.get("web") else { return invalid("Missing application type (Needs `web` somewhere in there)") };
                let mut out = Fields::new();
                for key in ["client_id", "client_secret"] {
                    let Some(val) = web[key].as_str() else { return invalid(&format!("Missing `{key}`")) };
                    out.insert(key.into(), Param::Str(val.into()));
                }
                let Some(uris) = web["redirect_uris"].as_array() else { return invalid("Missing `redirect_uris` (need at least one)") };
                out.insert("redirect_uri".into(), uris.first().and_then(|v| v.as_str()).map_or(Param::Null, |s| Param::Str(s.into())));
                out.insert("client_secret_json".into(), Param::Str(String::new()));
                out
            } else { fields }
        }
        "inst_fs" => {
            let rate = fields.get("migration_rate").and_then(Param::text).map(crate::api::format::ruby_to_f).unwrap_or_default();
            if !(0.0..=100.0).contains(&rate) { return invalid("Please enter a number between 0 and 100 for the migration rate"); }
            fields.insert("service_worker".into(), boolean(fields.get("service_worker"))?);
            slice(&fields, &["migration_rate", "service_worker"])
        }
        "kaltura" => {
            let mut errors = Vec::new();
            for (k, v) in &fields {
                if v.blank() && !matches!(k.as_str(), "rtmp_domain" | "cache_play_list_seconds") {
                    errors.push(format!("The field \"{k}\" is required"));
                }
            }
            if !errors.is_empty() { return Ok(Err(errors)); }
            let sec = match fields.get("cache_play_list_seconds").and_then(Param::text) {
                None | Some("") => Param::Null,
                Some(v) if v.bytes().all(|b| b.is_ascii_digit()) => Param::Num(crate::api::paginate::ruby_to_i128(v).to_string()),
                _ => return invalid("Please enter an integer for the play list cache"),
            };
            fields.insert("cache_play_list_seconds".into(), sec);
            fields.insert("protocol".into(), Param::Str("https".into()));
            for k in ["do_analytics", "hide_rte_button", "js_uploader"] { fields.insert(k.into(), boolean(fields.get(k))?); }
            slice(&fields, &["domain", "resource_domain", "rtmp_domain", "protocol", "partner_id", "subpartner_id",
                "secret_key", "user_secret_key", "player_ui_conf", "kcw_ui_conf", "upload_ui_conf", "cache_play_list_seconds",
                "kaltura_sis", "do_analytics", "hide_rte_button", "js_uploader"])
        }
        "qti_converter" | "respondus_soap_endpoint" => {
            if plugin.id == "respondus_soap_endpoint" && fields.get("enabled").is_some_and(|v| !matches!(v, Param::Null | Param::Bool(false))) {
                let qti = canvas_db::public_feeds_rows::plugin_setting_row(call.ctx.app.db.default_pool(), "qti_converter").await?;
                let enabled = match qti.and_then(|(_, raw, _)| raw) {
                    Some(raw) => crate::api::raised::yaml_as_json(&crate::api::raised::yaml(&raw)?)?.get("enabled")
                        .is_some_and(|v| !v.is_null() && v != false),
                    None => false,
                };
                if !enabled { return invalid("QTI Converter plugin must be enabled first"); }
            }
            slice(&fields, &["enabled"])
        }
        "sessions" => {
            let mut out = Fields::new();
            let mut errors = Vec::new();
            for (key, minimum) in [("session_timeout", 20), ("mobile_timeout", 2880)] {
                let timeout = match fields.get(key).and_then(Param::text) {
                    None | Some("") => Param::Null,
                    Some(s) => {
                        let n = crate::api::format::ruby_to_f(s) as i64;
                        if n < minimum { errors.push(format!("Session expiration must be {minimum} minutes or greater")); }
                        Param::Num(n.to_string())
                    }
                };
                out.insert(key.into(), timeout);
            }
            if !errors.is_empty() { return Ok(Err(errors)); }
            out
        }
        "ticketing_system" => {
            let kind = fields.get("type").and_then(Param::text).unwrap_or_default();
            if find_plugin(kind).is_none() {
                return Err(Fallback::raised("RuntimeError", format!("could not find plugin for {kind}")));
            }
            slice(&fields, &["type"])
        }
        "wimba" => {
            if fields.len() != 3 { return invalid(required); }
            slice(&fields, &["domain", "user", "password", "timezone"])
        }
        _ => fields,
    };
    Ok(Ok(result))
}
