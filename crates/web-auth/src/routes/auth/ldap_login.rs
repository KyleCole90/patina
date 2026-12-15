//! The LDAP steps of `Login::CanvasController#create`:
//! `Pseudonym#valid_ldap_credentials?`, the `identifier_format` lookup for
//! a login with no pseudonym, and `Pseudonym#add_ldap_channel`.

pub use canvas_web_core::routes::auth::ldap_login::*;
use canvas_db::auth_ldap_rows as ldap_rows;
use canvas_db::auth_rows::{AuthProviderRow, AuthPseudonymRow};

use super::ldap_net::Entry;
use crate::api::Fallback;
use crate::ctx::Ctx;

/// `AuthenticationProvider::LDAP#ldap_bind_result(unique_id, password)`:
/// `bind_as` inside `Canvas.timeout_protection("ldap:<global id>")`. A
/// timeout (or the cutoff) stamps `last_timeout_failure`; every error is
/// captured at `:warn` (no ErrorReport) and answers nil.
pub(super) async fn ldap_bind_result(
    ctx: &Ctx,
    row: &AuthProviderRow,
    unique_id: &str,
    password: &str,
) -> Result<Option<Entry>, Fallback> {
    bind_at(&ctx.app, ctx.clock, ctx.domain_root_account.id, row, unique_id, password).await
}

/// `account.authentication_providers.active.where(auth_type: "ldap")`
pub(super) async fn active_ldap_providers(ctx: &Ctx, account_id: i64) -> Result<Vec<AuthProviderRow>, Fallback> {
    active_providers(ctx.app.db.default_pool(), account_id).await
}

/// What the lookup loop found for a login with no pseudonym.
pub(super) enum Lookup {
    Found(AuthPseudonymRow, LdapLogin),
    /// A provider with `jit_provisioning` bound but no pseudonym matched:
    /// Rails provisions a user here.
    Provision(String, LdapLogin),
    None,
}

/// `Login::CanvasController#create`'s loop over LDAP providers with an
/// `identifier_format` or JIT provisioning, for a login no pseudonym
/// matched: bind, read the unique id from the entry, and find the
/// provider's pseudonym (`for_auth_configuration`).
pub(super) async fn lookup_login(ctx: &Ctx, root_id: i64, unique_id: &str, password: &str) -> Result<Lookup, Fallback> {
    let pool = ctx.app.db.default_pool();
    for aac in active_ldap_providers(ctx, root_id).await? {
        let format = aac.identifier_format.clone().filter(|f| !f.trim().is_empty());
        if format.is_none() && !aac.jit_provisioning {
            continue;
        }
        let Some(entry) = ldap_bind_result(ctx, &aac, unique_id, password).await? else { continue };
        let found_id = match &format {
            Some(f) => entry.get(f).into_iter().next(),
            None => Some(unique_id.to_string()),
        };
        let Some(found_id) = found_id else { continue };
        let normalized = super::crypto::normalize_unique_id(&found_id)?;
        let ps = ldap_rows::find_pseudonym_for_auth_configuration(pool, root_id, aac.id, &normalized)
            .await
            .map_err(crate::api::raised::db_err)?;
        let login = LdapLogin { provider: aac.clone(), entry };
        match ps {
            Some(ps) => return Ok(Lookup::Found(ps, login)),
            None if aac.jit_provisioning => return Ok(Lookup::Provision(found_id, login)),
            None => continue,
        }
    }
    Ok(Lookup::None)
}

/// `Pseudonym#infer_auth_provider(ap)` for a pseudonym with no provider:
/// saved only when the root persists inferred providers.
pub(super) async fn infer_auth_provider(ctx: &Ctx, ps: &AuthPseudonymRow, provider_id: i64) -> Result<(), Fallback> {
    if ps.authentication_provider_id.is_some() {
        return Ok(());
    }
    let pool = ctx.app.db.default_pool();
    if super::ldap_provider::account_feature(ctx, ps.account_id, "persist_inferred_authentication_providers").await? {
        ldap_rows::set_pseudonym_auth_provider(pool, ps.id, provider_id, ctx.clock.now_naive())
            .await
            .map_err(crate::api::raised::db_err)?;
    }
    Ok(())
}

/// `Pseudonym#add_ldap_channel` from `login_assertions_for_user`: the
/// entry's first `mail` becomes the user's active email channel and the
/// pseudonym's `communication_channel`. Runs after the login writes.
pub(super) async fn add_ldap_channel(ctx: &Ctx, ps: &AuthPseudonymRow, entry: &Entry) -> Result<(), Fallback> {
    add_ldap_channel_at(ctx.app.db.default_pool(), ctx.clock.now_naive(), ps, entry).await
}
