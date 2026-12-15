//! The part of `routes::lti::lti_api` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/lti_api.rs.



/// JSON.parse on the raw body (independent of ActionDispatch parameters).
pub fn parse_json(body: &[u8]) -> Result<serde_json::Value, crate::after_write::RubyError> {
    crate::api::json::ruby_parse(body)
}
