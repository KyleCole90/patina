//! The LTI rows `Api::V1::DeveloperKey#developer_key_json` reads through a
//! key's associations: its `Lti::IMS::Registration`, its `Lti::Registration`,
//! its account, and its manual configuration.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// An `lti_ims_registrations` row, jsonb as text (keys in Postgres order).
#[derive(Clone, Debug, FromRow)]
pub struct ImsRegistration {
    pub id: i64,
    pub lti_tool_configuration: String,
    pub developer_key_id: i64,
    pub redirect_uris: Vec<String>,
    pub initiate_login_uri: String,
    pub client_name: String,
    pub jwks_uri: String,
    pub logo_uri: Option<String>,
    pub contacts: Vec<String>,
    pub client_uri: Option<String>,
    pub policy_uri: Option<String>,
    pub tos_uri: Option<String>,
    pub scopes: Vec<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub guid: Option<String>,
    pub lti_registration_id: Option<i64>,
    pub registration_url: Option<String>,
}

const IMS_COLUMNS: &str = "id, lti_tool_configuration::text AS lti_tool_configuration, developer_key_id,
    redirect_uris::text[] AS redirect_uris, initiate_login_uri, client_name, jwks_uri, logo_uri,
    contacts::text[] AS contacts, client_uri, policy_uri, tos_uri, scopes::text[] AS scopes,
    created_at, updated_at, guid, lti_registration_id, registration_url";

/// `has_one :ims_registration` reads one row with no ORDER BY.
pub async fn ims_for_key(pool: &PgPool, developer_key_id: i64) -> Result<Vec<ImsRegistration>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {IMS_COLUMNS} FROM public.lti_ims_registrations WHERE developer_key_id = $1 LIMIT 1"))
        .bind(developer_key_id)
        .fetch_all(pool)
        .await
}

/// Every `lti_ims_registrations` row of an `Lti::Registration`.
pub async fn ims_for_registration(pool: &PgPool, lti_registration_id: i64) -> Result<Vec<ImsRegistration>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {IMS_COLUMNS} FROM public.lti_ims_registrations WHERE lti_registration_id = $1 LIMIT 2"))
        .bind(lti_registration_id)
        .fetch_all(pool)
        .await
}

/// An `lti_tool_configurations` row (`Lti::Registration#manual_configuration`),
/// jsonb as text (keys in Postgres order).
#[derive(Clone, Debug, FromRow)]
pub struct ManualConfiguration {
    pub title: Option<String>,
    pub description: Option<String>,
    pub domain: Option<String>,
    pub tool_id: Option<String>,
    pub privacy_level: Option<String>,
    pub target_link_uri: Option<String>,
    pub oidc_initiation_url: Option<String>,
    pub oidc_initiation_urls: Option<String>,
    pub public_jwk_url: Option<String>,
    pub public_jwk: Option<String>,
    pub custom_fields: Option<String>,
    pub scopes: Option<Vec<String>>,
    pub redirect_uris: Option<Vec<String>>,
    pub launch_settings: Option<String>,
    pub placements: Option<String>,
}

/// `has_one :manual_configuration`: Rails' `LIMIT 1` with no ORDER BY.
pub async fn manual_configuration(pool: &PgPool, lti_registration_id: i64) -> Result<Option<ManualConfiguration>, sqlx::Error> {
    sqlx::query_as(
        "SELECT title, description, domain, tool_id, privacy_level, target_link_uri, oidc_initiation_url,
           oidc_initiation_urls::text AS oidc_initiation_urls, public_jwk_url, public_jwk::text AS public_jwk,
           custom_fields::text AS custom_fields, scopes::text[] AS scopes, redirect_uris::text[] AS redirect_uris,
           launch_settings::text AS launch_settings, placements::text AS placements
         FROM public.lti_tool_configurations WHERE lti_registration_id = $1 LIMIT 1",
    )
    .bind(lti_registration_id)
    .fetch_optional(pool)
    .await
}

/// The registration and its default overlay context.
#[derive(Clone, Debug, FromRow)]
pub struct Registration {
    pub workflow_state: String,
    pub account_id: i64,
}

pub async fn registration(pool: &PgPool, id: i64) -> Result<Option<Registration>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.workflow_state, r.account_id
         FROM public.lti_registrations r WHERE r.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Full `lti_tool_configurations` row for `Lti::ToolConfiguration#as_json`.
#[derive(Clone, Debug, FromRow)]
pub struct ToolConfigRow {
    pub id: i64,
    pub developer_key_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub disabled_placements: Option<Vec<String>>,
    pub privacy_level: Option<String>,
    pub unified_tool_id: Option<String>,
    pub lti_registration_id: Option<i64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub target_link_uri: Option<String>,
    pub domain: Option<String>,
    pub tool_id: Option<String>,
    pub public_jwk_url: Option<String>,
    pub oidc_initiation_url: Option<String>,
    pub oidc_initiation_urls: String,
    pub custom_fields: String,
    pub launch_settings: String,
    pub placements: String,
    pub public_jwk: Option<String>,
    pub scopes: Vec<String>,
    pub redirect_uris: Vec<String>,
    pub workflow_state: String,
}

impl ToolConfigRow {
    pub fn as_manual(&self) -> ManualConfiguration {
        ManualConfiguration {
            title: self.title.clone(),
            description: self.description.clone(),
            domain: self.domain.clone(),
            tool_id: self.tool_id.clone(),
            privacy_level: self.privacy_level.clone(),
            target_link_uri: self.target_link_uri.clone(),
            oidc_initiation_url: self.oidc_initiation_url.clone(),
            oidc_initiation_urls: Some(self.oidc_initiation_urls.clone()),
            public_jwk_url: self.public_jwk_url.clone(),
            public_jwk: self.public_jwk.clone(),
            custom_fields: Some(self.custom_fields.clone()),
            scopes: Some(self.scopes.clone()),
            redirect_uris: Some(self.redirect_uris.clone()),
            launch_settings: Some(self.launch_settings.clone()),
            placements: Some(self.placements.clone()),
        }
    }
}

/// `DeveloperKey#referenced_tool_configuration`: `lti_registration&.manual_configuration || has_one :tool_configuration`.
pub async fn find_tool_config_for_key(
    pool: &PgPool,
    developer_key_id: i64,
    lti_registration_id: Option<i64>,
) -> Result<Option<ToolConfigRow>, sqlx::Error> {
    const COLS: &str = "id, developer_key_id, created_at, updated_at,
        disabled_placements::text[] AS disabled_placements, privacy_level, unified_tool_id,
        lti_registration_id, title, description, target_link_uri, domain, tool_id,
        public_jwk_url, oidc_initiation_url, oidc_initiation_urls::text AS oidc_initiation_urls,
        custom_fields::text AS custom_fields, launch_settings::text AS launch_settings,
        placements::text AS placements, public_jwk::text AS public_jwk,
        scopes::text[] AS scopes, redirect_uris::text[] AS redirect_uris, workflow_state";
    if let Some(reg_id) = lti_registration_id
        && let Some(row) = sqlx::query_as::<_, ToolConfigRow>(&format!(
            "SELECT {COLS} FROM public.lti_tool_configurations WHERE lti_registration_id = $1 LIMIT 1"
        ))
        .bind(reg_id)
        .fetch_optional(pool)
        .await?
    {
        return Ok(Some(row));
    }
    sqlx::query_as(&format!(
        "SELECT {COLS} FROM public.lti_tool_configurations WHERE developer_key_id = $1 LIMIT 1"
    ))
    .bind(developer_key_id)
    .fetch_optional(pool)
    .await
}

pub async fn ims_workflow_state(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT workflow_state FROM public.lti_ims_registrations WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn soft_delete_tool_config(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE lti_tool_configurations SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_ims_registration(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE lti_ims_registrations SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}
