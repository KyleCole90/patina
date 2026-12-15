//! `AuthenticationProvider::LDAP`'s connection tests and `bind_as`, on
//! `ldap_net`'s `Net::LDAP`.

pub use canvas_web_core::routes::auth::ldap_provider::*;

use crate::api::Fallback;
use crate::ctx::Ctx;

/// `account.feature_enabled?(flag)` for the provider's account.
pub async fn account_feature(ctx: &Ctx, account_id: i64, flag: &str) -> Result<bool, Fallback> {
    account_feature_at(&ctx.app, ctx.clock, ctx.domain_root_account.id, account_id, flag).await
}
