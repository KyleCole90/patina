//! The part of `routes::lti::notice_handlers` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/notice_handlers.rs.

pub mod delivery;
use canvas_db::{lti_ags as rows, lti_rows as db};
use serde_json::{Map, Value, json};
use super::crypto::hmac_sha1_hex;
use canvas_core::id::IDS_PER_SHARD;
use crate::AppState;
use crate::api::Fallback;
pub const HELLO_WORLD: &str = "LtiHelloWorldNotice";

pub const UNSIGNED: &str = "undefined method 'sign' for nil";

/// `private_key.sign` on the nil present key.
pub fn unsigned_notice() -> Fallback {
    Fallback::raised("NoMethodError", UNSIGNED.into())
}

/// `Lti::V1p1::Asset.opaque_identifier_for(context)` for a course or an
/// account: its `lti_context_id`, saved when missing.
pub async fn save_opaque_id(
    pool: &canvas_db::PgPool, key: &str, shard: i64, kind: &str, id: i64, now: chrono::NaiveDateTime,
) -> Result<String, canvas_db::Error> {
    let opaque = hmac_sha1_hex(&format!("{}_{}", kind.to_ascii_lowercase(), shard * IDS_PER_SHARD + id), key);
    match kind {
        "Course" => db::set_course_lti_context_id(pool, id, &opaque, now).await?,
        "Account" => db::set_account_lti_context_id(pool, id, &opaque, now).await?,
        _ => {}
    }
    Ok(opaque)
}
