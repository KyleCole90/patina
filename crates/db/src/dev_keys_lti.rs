//! The LTI rows `Api::V1::DeveloperKey#developer_key_json` reads through a
//! key's associations: its `Lti::IMS::Registration`, its `Lti::Registration`,
//! and whether overlays or a manual configuration exist.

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

/// Every `lti_ims_registrations` row of a key (`has_one :ims_registration`
/// reads one with no ORDER BY; the caller requires at most one).
pub async fn ims_for_key(pool: &PgPool, developer_key_id: i64) -> Result<Vec<ImsRegistration>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {IMS_COLUMNS} FROM public.lti_ims_registrations WHERE developer_key_id = $1 LIMIT 2"))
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

/// An `Lti::Registration`'s `workflow_state`, and whether it has any
/// `lti_overlays` or `lti_tool_configurations` (manual configuration) row.
#[derive(Clone, Debug, FromRow)]
pub struct Registration {
    pub workflow_state: String,
    pub has_overlays: bool,
    pub has_manual_configuration: bool,
}

pub async fn registration(pool: &PgPool, id: i64) -> Result<Option<Registration>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.workflow_state,
           EXISTS (SELECT 1 FROM public.lti_overlays o WHERE o.registration_id = r.id) AS has_overlays,
           EXISTS (SELECT 1 FROM public.lti_tool_configurations c WHERE c.lti_registration_id = r.id) AS has_manual_configuration
         FROM public.lti_registrations r WHERE r.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}
