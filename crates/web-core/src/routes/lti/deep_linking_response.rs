//! The part of `routes::lti::deep_linking_response` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/deep_linking_response.rs.

pub mod resources;
use base64::Engine as _;
use canvas_db::dev_keys_store as store;
use canvas_db::lti_rows as db;
use serde_json::{Map, Value, json};
use crate::api::Fallback;
use crate::page::Req;
