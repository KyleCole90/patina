//! The LTI 1.3 `LtiResourceLinkRequest` an assignment's tool tag launches
//! (`Lti::LtiAdvantageAdapter#generate_post_payload_for_assignment`): the
//! id_token claims are cached in Redis under a random verifier, as
//! `Lti::RedisMessageClient#cache_launch` does, and the page posts the
//! login-initiation params to the tool.

pub use canvas_web_core::routes::lti::launches::resource_link::*;

use serde_json::Value;
use super::eula::{CLAIM, ID_TOKEN_PREFIX};
use super::*;

/// The claims `add_public_claims!`, `add_include_email_claims!` and
/// `add_include_name_claims!` add for a tool's privacy level, read and checked
/// before any write.
pub(super) async fn privacy_claims(
    pool: &canvas_db::PgPool,
    tool: &ExternalToolRow,
    user_id: i64,
    course: &db::CourseRow,
    host: &str,
    file_association_access: bool,
) -> Result<Vec<(String, Value)>, Fallback> {
    privacy_claims_in(pool, tool, user_id, Some(course.id), course.root_account_id, host, file_association_access, false).await
}
