//! The part of `routes::files::services_api` other areas use; the rest is in
//! rust/crates/web-files/src/routes/files/services_api.rs.

use serde_json::{Map, Value, json};
use crate::api::Fallback;

impl super::media_objects::KalturaConfig {
    /// Public settings shared by inst_env and the upload session.
    pub fn public_settings(&self) -> Result<Map<String, Value>, Fallback> {
        let mut setting = Map::new();
        for k in [
            "domain", "resource_domain", "rtmp_domain", "protocol", "partner_id", "subpartner_id", "player_ui_conf",
            "player_cache_st", "kcw_ui_conf", "upload_ui_conf", "max_file_size_bytes", "do_analytics", "hide_rte_button",
            "js_uploader",
        ] {
            if k == "max_file_size_bytes" {
                // `ClientV3.config` defaults it to 510 MB unless positive
                let v = self.json(k)?;
                let positive = match &v {
                    Value::Number(n) => n.as_f64().is_some_and(|f| f.trunc() > 0.0),
                    Value::String(s) => crate::api::paginate::ruby_to_i(s) > 0,
                    _ => false,
                };
                setting.insert(k.into(), if positive { v } else { json!(510 * 1024 * 1024) });
            } else if self.has_key(k) {
                setting.insert(k.into(), self.json(k)?);
            }
        }
        Ok(setting)
    }
}
