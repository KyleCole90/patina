//! The part of `routes::lti::registrations` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/registrations.rs.

use canvas_db::lti_gates_rows as rows;
use canvas_db::lti_gates_rows::OverlayRow;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use super::Env;
use crate::api;
use crate::api::Fallback;

pub fn t(d: NaiveDateTime) -> Value {
    Value::String(api::json::time(d.and_utc()))
}

pub fn overlay_data(o: &OverlayRow) -> Map<String, Value> {
    match serde_json::from_str(&o.data) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

pub fn apply_overlay_str(overlay_json: &str, config: Map<String, Value>) -> Result<Map<String, Value>, Fallback> {
    let map = match serde_json::from_str(overlay_json) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    super::reg_services::apply_overlay(Some(&map), config)
}

/// `overlay_for(context)`: the root account's overlay, else Site Admin's
/// for a Site Admin registration (`Lti::Overlay.find_in_site_admin`).
pub async fn overlay_for(e: &Env<'_>, reg_id: i64, reg_account: i64, root_account_id: i64) -> Result<Option<OverlayRow>, Fallback> {
    let mut o = rows::overlays_for(e.pool, reg_id, root_account_id).await?;
    if o.is_empty() && reg_account == e.site_admin && root_account_id != e.site_admin {
        o = rows::overlays_for(e.pool, reg_id, e.site_admin).await?;
    }
    Ok(o.into_iter().next())
}

pub async fn overlay_json(e: &Env<'_>, o: &OverlayRow, account_id: i64) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(o.id));
    m.insert("account_id".into(), json!(o.account_id));
    m.insert("root_account_id".into(), json!(o.root_account_id));
    m.insert("registration_id".into(), json!(o.registration_id));
    m.insert("workflow_state".into(), json!(o.workflow_state));
    m.insert("created_at".into(), t(o.created_at));
    m.insert("updated_at".into(), t(o.updated_at));
    m.insert("data".into(), Value::Object(overlay_data(o)));
    let by = match o.updated_by_id {
        Some(uid) if rows::user_exists(e.pool, uid).await? => {
            let excludes = ["pseudonym".to_string()];
            crate::routes::outcomes_rubrics::common::serialize_user_json_in_account(e.call, uid, None, account_id, &[], &excludes).await?
        }
        _ => Value::Null,
    };
    m.insert("updated_by".into(), by);
    Ok(Value::Object(m))
}
