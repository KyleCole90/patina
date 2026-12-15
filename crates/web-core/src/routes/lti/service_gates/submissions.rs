//! The part of `routes::lti::service_gates::submissions` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/service_gates/submissions.rs.

use canvas_core::id::GlobalId;
use serde_json::Value;

use super::super::ims_services as ims;
use crate::api;

pub fn local_id(raw: &str, shard: i64) -> Option<i64> {
    let gid = GlobalId(api::find::where_id(raw)?);
    Some(if gid.shard() == shard { gid.local() } else { gid.0 })
}

pub fn attachment_ids(v: &Value, shard: i64) -> Vec<i64> {
    let mut ids: Vec<_> = v["attachment_ids"].as_str().unwrap_or_default().split(',')
        .filter_map(|s| local_id(s, shard)).collect();
    if let Some(id) = v["attachment_id"].as_i64() {
        if let Some(local) = local_id(&id.to_string(), shard) { ids.push(local); }
    }
    ids
}
