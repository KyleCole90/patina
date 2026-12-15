//! `DeveloperKey.sns(region:)` and `NotificationEndpoint#create_platform_endpoint`:
//! the AWS SNS Query API call Rails makes through `Aws::SNS::Client`, signed
//! with SigV4 from `Rails.application.credentials.sns_creds`.

pub use canvas_web_core::routes::auth::sns::*;
use crate::api::Fallback;

pub(crate) fn invalid_arn() -> Fallback {
    raise("Aws::Errors::InvalidARNError".into(), "Aws::Errors::InvalidARNError".into())
}

/// `NotificationEndpoint#create_platform_endpoint` (`before_create`): the
/// new endpoint's ARN. An endpoint that exists for the same token with
/// other attributes is taken over (`set_endpoint_attributes`), retrying
/// the create once if it disappears meanwhile. Every failure raises.
pub(crate) async fn register_endpoint(
    ctx: &crate::ctx::Ctx,
    access_token_id: i64,
    sns_arn: &str,
    token: &str,
) -> Result<Option<String>, Fallback> {
    let Some(region) = arn_region(sns_arn) else { return Err(invalid_arn()) };
    let Some(creds) = creds(ctx.app.test_mode)? else {
        return Err(raise("NoMethodError".into(), "undefined method 'create_platform_endpoint' for nil".into()));
    };
    let client = Client::new(&creds, region).map_err(|e| e.raise())?;
    let global = crate::routes::speedgrader::common::global_id(ctx.app.db.default_pool(), access_token_id).await?.to_string();
    let mut retried = false;
    loop {
        // write-safety: SNS CreatePlatformEndpoint is idempotent for one token
        let invalid = match client.create_platform_endpoint(sns_arn, token, &global).await {
            Ok(arn) => return Ok(arn),
            Err(e @ SnsCallError::Sns { .. }) if e.class() == "Aws::SNS::Errors::InvalidParameter" => e,
            Err(e) => return Err(e.raise()),
        };
        let Some(arn) = different_attributes_arn(&invalid.message()) else {
            return Err(invalid.raise());
        };
        match client.set_custom_user_data(&arn, &global).await {
            Ok(()) => return Ok(Some(arn)),
            Err(e @ SnsCallError::Sns { .. }) if e.class() == "Aws::SNS::Errors::NotFound" => {
                if retried {
                    // raised in both `rescue`s: the NotFound, then the
                    // InvalidParameter, are its causes
                    let m = format!("Unable to create or reassign SNS endpoint for access_token {global}");
                    return Err(raise(
                        "NotificationEndpoint::FailedSnsInteraction".into(),
                        format!("{m} caused by {} caused by {}", e.message(), invalid.message()),
                    ));
                }
                retried = true;
            }
            Err(e) => return Err(e.raise()),
        }
    }
}

/// `DIFFERENT_ATTRIBUTES_ERROR_REGEX`'s endpoint ARN.
fn different_attributes_arn(message: &str) -> Option<String> {
    use std::sync::LazyLock;
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?m)^Invalid parameter: Token Reason: Endpoint (.*) already exists with the same Token, but different attributes.$").expect("regex")
    });
    RE.captures(message).map(|c| c[1].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_and_escape() {
        assert_eq!(arn_region("arn:aws:sns:us-west-2:123:app/GCM/x"), Some("us-west-2"));
        assert_eq!(arn_region("nope"), None);
        assert_eq!(uri_escape("a b/c~"), "a%20b%2Fc~");
        let xml = "<Attributes><entry><key>CustomUserData</key><value>10000000000042</value></entry><entry><key>Enabled</key><value>true</value></entry></Attributes>";
        let attrs = parse_attributes_xml(xml);
        assert_eq!(attrs.get("CustomUserData").map(String::as_str), Some("10000000000042"));
        assert_eq!(attrs.get("Enabled").map(String::as_str), Some("true"));
    }
}
