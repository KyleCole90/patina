//! The part of `routes::lti::tool_configurations_api` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/tool_configurations_api.rs.

use canvas_db::dev_keys_lti;
use serde_json::{Map, Value};
use super::registrations::{apply_overlay_str, overlay_for};
use super::Env;
use crate::api::Fallback;
use crate::routes::dev_keys::lti_config;

/// `Lti::Registration#canvas_configuration(context:)` with overlay applied.
pub async fn canvas_configuration_for(e: &Env<'_>, reg_id: i64, ctx_root_id: i64) -> Result<Value, Fallback> {
    // `lti_registration` (any state); `reg_id` is a foreign key
    let reg = canvas_db::lti_reg_rows::registration_full_any_state(e.pool, reg_id)
        .await?
        .ok_or(canvas_db::Error::RowNotFound)?;
    let ims = dev_keys_lti::ims_for_registration(e.pool, reg_id).await?;
    let mut internal = if let Some(i) = ims.first() {
        lti_config::internal_lti_configuration(i)?
    } else if let Some(m) = dev_keys_lti::manual_configuration(e.pool, reg_id).await? {
        lti_config::manual_internal_lti_configuration(&m)
    } else {
        Map::new()
    };
    let ov = overlay_for(e, reg_id, reg.account_id, ctx_root_id).await?;
    if let Some(ov) = ov {
        internal = apply_overlay_str(&ov.data, internal)?;
    }
    lti_config::from_internal(internal)
}
