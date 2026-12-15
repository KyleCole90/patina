//! The part of `routes::assignments::unregistered` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/unregistered.rs.

use canvas_core::yaml::Value as Y;
use canvas_db::assignments_store as store;
use crate::api::Fallback;

/// OutcomesService::Service.settings and enabled_in_context?
pub async fn outcomes_service_settings(pool: &canvas_db::PgPool, root_account_id: i64) -> Result<Option<Y>, Fallback> {
    let Some(raw) = store::account_settings_raw(pool, root_account_id).await? else {
        return Ok(None);
    };
    if !raw.contains("outcomes") {
        return Ok(None);
    }
    let doc = crate::api::raised::yaml(&raw)?;
    let Some(settings) = doc.get("provision").and_then(|p| p.get("outcomes")) else {
        return Ok(None);
    };
    let enabled = ["consumer_key", "jwt_secret", "domain"].iter().all(|key|
        matches!(settings.get(key), Some(Y::Str(s)) if !s.trim().is_empty()));
    Ok(enabled.then(|| settings.clone()))
}
