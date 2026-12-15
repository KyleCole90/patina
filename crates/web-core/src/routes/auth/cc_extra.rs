//! The part of `routes::auth::cc_extra` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/cc_extra.rs.

use canvas_db::comm_channels_extra as cdb;
use crate::api::Fallback;

/// NotificationEndpoint#delete_platform_endpoint after soft deletion.
/// A token may only remove a platform endpoint that it still owns.
pub async fn delete_platform_endpoint(
    pool: &canvas_db::PgPool,
    ep: &cdb::UserNotificationEndpointRow,
    creds: Option<&super::sns::SnsCreds>,
) -> Result<(), Fallback> {
    let Some(region) = ep.sns_arn.as_deref().and_then(super::sns::arn_region) else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "Aws::Errors::InvalidARNError",
            message: "Aws::Errors::InvalidARNError".into(),
        }));
    };
    let Some(creds) = creds else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'get_endpoint_attributes' for nil".into(),
        }));
    };
    let Some(ref arn) = ep.arn else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "ArgumentError",
            message: "missing required parameter params[:endpoint_arn]".into(),
        }));
    };
    let after_write = |e: super::sns::SnsCallError| {
        Fallback::after_write(crate::after_write::DynamicRubyError { class: e.class(), message: e.message() })
    };
    let client = super::sns::Client::new(creds, region).map_err(after_write)?;
    let attrs = match client.get_endpoint_attributes(arn).await {
        Ok(a) => a,
        Err(super::sns::SnsCallError::Sns { code, .. }) if code == "NotFound" => return Ok(()),
        Err(e) => return Err(after_write(e)),
    };
    let global_at = crate::routes::speedgrader::common::global_id(pool, ep.access_token_id)
        .await
        .map_err(Fallback::after_write)?;
    if attrs.get("CustomUserData").is_some_and(|v| v == &global_at.to_string()) {
        client.delete_endpoint(arn).await.map_err(after_write)?;
    }
    Ok(())
}
