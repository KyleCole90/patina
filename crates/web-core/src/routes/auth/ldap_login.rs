//! The part of `routes::auth::ldap_login` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/ldap_login.rs.

use canvas_db::auth_ldap_rows as ldap_rows;
use canvas_db::auth_rows::{self as db, AuthProviderRow, AuthPseudonymRow};

use super::ldap_net::Entry;
use super::ldap_provider::LdapProvider;
use crate::api::Fallback;
use crate::ctx::Ctx;

/// A successful LDAP bind: the provider and the entry it found.
pub struct LdapLogin {
    pub provider: AuthProviderRow,
    pub entry: Entry,
}

pub async fn bind_at(
    app: &crate::AppState, clock: crate::ctx::Clock, root: i64,
    row: &AuthProviderRow, unique_id: &str, password: &str,
) -> Result<Option<Entry>, Fallback> {
    if password.trim().is_empty() {
        return Ok(None);
    }
    let pool = app.db.default_pool();
    let fallback = canvas_db::settings::get(pool, "ldap_timelimit")
        .await
        .map_err(crate::api::raised::db_err)?
        .map_or(5.0, |s| crate::api::format::ruby_to_f(&s));
    let global_id = crate::routes::speedgrader::common::global_id(pool, row.id).await?;
    let ap = LdapProvider::load_at(app, clock, root, row).await?;
    let service = format!("ldap:{global_id}");
    let run = ap.bind_as_login(unique_id, password);
    use crate::canvas_http::Protected;
    match crate::canvas_http::protect(pool, &service, app.test_mode, clock, fallback, run).await? {
        Protected::Ran(Ok(entry)) => Ok(entry),
        Protected::Ran(Err(_)) => Ok(None),
        // `Canvas::TimeoutCutoff` is a `Timeout::Error` too
        Protected::Cutoff | Protected::TimedOut => {
            // `update_attribute(:last_timeout_failure, Time.zone.now)`
            // Rails' rerun meets the cutoff, which stamps it again and
            // write-safety: fails the bind the same way (an idempotent rerun)
            ldap_rows::set_auth_provider_last_timeout_failure(pool, row.id, clock.now_naive())
                .await
                .map_err(crate::api::raised::db_err)?;
            Ok(None)
        }
    }
}

/// `Pseudonym#valid_ldap_credentials?`: the pseudonym's own LDAP provider,
/// or every active LDAP provider of its account when it has none.
pub async fn pseudonym_ldap_bind(
    ctx: &Ctx,
    ps: &AuthPseudonymRow,
    password: &str,
) -> Result<Option<LdapLogin>, Fallback> {
    pseudonym_ldap_bind_at(&ctx.app, ctx.clock, ctx.domain_root_account.id, ps, password).await
}

/// SOAP runs as middleware, before a controller session or Ctx exists.
pub async fn pseudonym_ldap_bind_at(
    app: &crate::AppState, clock: crate::ctx::Clock, root: i64,
    ps: &AuthPseudonymRow, password: &str,
) -> Result<Option<LdapLogin>, Fallback> {
    let pool = app.db.default_pool();
    let providers: Vec<AuthProviderRow> = match (ps.authentication_provider_id, ps.authentication_provider_type.as_deref()) {
        (Some(id), Some("ldap")) => db::find_active_auth_provider_by_id(pool, ps.account_id, id)
            .await
            .map_err(crate::api::raised::db_err)?
            .into_iter()
            .collect(),
        (None, _) => active_providers(pool, ps.account_id).await?,
        _ => vec![],
    };
    for provider in providers {
        if let Some(entry) = bind_at(app, clock, root, &provider, &ps.unique_id, password).await? {
            return Ok(Some(LdapLogin { provider, entry }));
        }
    }
    Ok(None)
}

pub async fn active_providers(pool: &canvas_db::PgPool, account_id: i64) -> Result<Vec<AuthProviderRow>, Fallback> {
    Ok(db::list_active_auth_providers(pool, account_id)
        .await
        .map_err(crate::api::raised::db_err)?
        .into_iter()
        .filter(|p| p.auth_type.as_deref() == Some("ldap"))
        .collect())
}

pub async fn add_ldap_channel_at(
    pool: &canvas_db::PgPool, now: chrono::NaiveDateTime, ps: &AuthPseudonymRow, entry: &Entry,
) -> Result<(), Fallback> {
    let Some(email) = entry.get("mail").into_iter().next() else { return Ok(()) };
    let roots = canvas_db::feature_flag_writes::user_root_account_ids(pool, ps.user_id)
        .await
        .map_err(Fallback::after_write)?;
    let existing = db::find_comm_channel_by_path_type(pool, ps.user_id, &email, "email", false)
        .await
        .map_err(Fallback::after_write)?;
    let cc_id = match existing {
        Some(cc) if cc.workflow_state == "active" && cc.root_account_ids.as_deref().unwrap_or_default() == roots.as_slice() => Some(cc.id),
        Some(cc) => Some(
            db::update_comm_channel_reactivate(
                pool,
                cc.id,
                &cc.path,
                "active",
                cc.confirmation_code.is_none().then(|| super::crypto::canvas_slug(None, 25)).as_deref(),
                cc.build_pseudonym_on_confirm.unwrap_or(false),
                &roots,
                now,
            )
            .await
            .map_err(Fallback::after_write)?
            .id,
        ),
        None => {
            // `cc.save` (not `save!`): a channel that fails validation is
            // left unsaved, and the pseudonym keeps no channel
            let over_limit = db::count_comm_channels_for_user(pool, ps.user_id).await.map_err(Fallback::after_write)?
                > super::communication_channels::MAX_CCS_PER_USER;
            if over_limit || !crate::routes::users::email_address_valid(&email) {
                None
            } else {
                let id = db::insert_comm_channel(pool, ps.user_id, &email, "email", "active", &super::crypto::canvas_slug(None, 25), false, &roots, now)
                    .await
                    .map_err(Fallback::after_write)?
                    .id;
                ldap_rows::unset_build_pseudonym_on_confirm(pool, id).await.map_err(Fallback::after_write)?;
                Some(id)
            }
        }
    };
    if let Some(id) = cc_id
        && ps.communication_channel_id != Some(id)
    {
        ldap_rows::set_pseudonym_communication_channel(pool, ps.id, id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// Pseudonym#valid_ldap_credentials? for callers that handle provider
/// inference with their own pseudonym save and don't add a login channel.
pub async fn ldap_provider_for_password(
    ctx: &Ctx,
    pseudonym: &AuthPseudonymRow,
    password: &str,
) -> Result<Option<i64>, Fallback> {
    Ok(pseudonym_ldap_bind(ctx, pseudonym, password).await?.map(|login| login.provider.id))
}
