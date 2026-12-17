//! AuthenticationProvider::ProviderRefresher and LDAP certificate diagnostics.
use super::{Call, Env, JobError};
use canvas_db::auth_rows::{self as db, AuthProviderRow};
use canvas_web_auth::routes::auth::{assign_saml, build_synthetic_saml_metadata, effective_uri, verify_federation};
use canvas_web_core::{
    canvas_http,
    ctx::{Clock, Ctx},
    routes::auth::{ldap_provider::LdapProvider, redis_client::RedisClient},
};
use serde_json::{Value, json};

pub(super) const FEDERATION: &str = "AuthenticationProvider::SAML::UKFederation.refresh_providers";
pub(super) const TICK: &str = "periodic: AuthenticationProvider::SAML::UKFederation.refresh_providers";
pub(super) const TAGS: &[&str] = &[
    "AuthenticationProvider::OpenIDConnect::DiscoveryRefresher.refresh_providers",
    "AuthenticationProvider::OpenIDConnect::JwksRefresher.refresh_providers",
    "AuthenticationProvider::SAML::MetadataRefresher.refresh_providers",
    "AuthenticationProvider::LDAP.ensure_tls_cert_validity",
];

pub(super) async fn run(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let kind = match call.tag.as_str() {
        "AuthenticationProvider::LDAP.ensure_tls_cert_validity" => "ldap",
        "AuthenticationProvider::SAML::MetadataRefresher.refresh_providers" => "saml",
        _ => "openid_connect",
    };
    let jwks = call.tag.contains("::JwksRefresher.");
    let ids:Vec<(i64,i64)>=sqlx::query_as("SELECT account_id,id FROM authentication_providers
 WHERE workflow_state<>'deleted' AND auth_type=$1 AND ($1='ldap' OR CASE WHEN $2 THEN settings->>'jwks_uri' IS NOT NULL ELSE NULLIF(metadata_uri,'') IS NOT NULL END)
 AND ($1<>'saml' OR metadata_uri<>'http://ukfederation.org.uk') ORDER BY id").bind(kind).bind(jwks).fetch_all(env.pool).await?;
    for (account, id) in ids {
        let Some(row) = db::find_active_auth_provider_by_id(env.pool, account, id).await? else {
            continue;
        };
        if kind == "ldap" {
            if !cert_validity(env, &row).await {
                break;
            }
        } else if let Err(err) = refresh(env, row, jwks).await {
            tracing::warn!(id, error = err.message, "Authentication provider refresh failed");
        }
    }
    Ok(())
}

// No directory credentials or user queries are needed for the TLS handshake.
async fn cert_validity(env: &Env<'_>, row: &AuthProviderRow) -> bool {
    for verify in [false, true] {
        let provider = LdapProvider {
            row,
            verify_ldap_certs: verify,
            password: Ok(None),
            now: env.now(),
        };
        let result = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            provider.ldap_connection()?.connect().await.map(|_| ())
        })
        .await;
        if !matches!(result, Ok(Ok(()))) {
            if !verify {
                return false;
            }
            tracing::warn!(
                account = row.account_id,
                provider = row.id,
                "LDAP provider failed TLS validity check"
            );
        }
    }
    true
}

async fn get(env: &Env<'_>, url: &str, conditional: bool) -> Result<Option<String>, JobError> {
    let key: String = sqlx::query_scalar("SELECT 'auth_provider_refresh_'||md5($1)||'_etag'")
        .bind(url)
        .fetch_one(env.pool)
        .await?;
    let etag = if conditional {
        RedisClient::connect(env.local)
            .ok()
            .and_then(|mut r| r.get(&key).ok().flatten())
    } else {
        None
    };
    let headers: Vec<_> = etag.as_deref().map(|v| ("If-None-Match", v)).into_iter().collect();
    let response = canvas_http::provider_get(url, &headers, env.local)
        .await
        .map_err(|_| JobError::new("Provider download failed"))?;
    if response.status == 304 {
        return Ok(None);
    }
    if !(200..300).contains(&response.status) {
        return Err(JobError::new(format!("Provider HTTP {}", response.status)));
    }
    if conditional
        && let Some(v) = response.header("etag")
        && let Ok(mut r) = RedisClient::connect(env.local)
    {
        let _ = r.cmd(&["SET", &key, v]);
    }
    Ok(Some(
        String::from_utf8(response.body).map_err(|_| JobError::new("Provider returned invalid UTF-8"))?,
    ))
}

fn set_keys(settings: &mut Value, keys: String) -> Result<(), JobError> {
    let doc: Value = serde_json::from_str(&keys).map_err(|_| JobError::new("Invalid JWKS"))?;
    if !doc["keys"]
        .as_array()
        .is_some_and(|a| a.iter().all(|k| k["kty"].is_string()))
    {
        return Err(JobError::new("Invalid JWKS"));
    }
    settings["jwks"] = json!(keys);
    Ok(())
}

async fn refresh(env: &Env<'_>, mut row: AuthProviderRow, jwks: bool) -> Result<(), JobError> {
    let saml = row.auth_type.as_deref() == Some("saml");
    let mut settings: Value = serde_json::from_str(&row.settings).map_err(|_| JobError::new("Invalid settings"))?;
    let url = if saml {
        let account = canvas_db::accounts::find(env.pool, row.account_id)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let ctx = Ctx::for_service(super::super::app(), Clock::Frozen(env.now().and_utc()), account);
        effective_uri(&ctx, &row).await.map_err(JobError::new)?
    } else if jwks {
        settings["jwks_uri"].as_str().unwrap_or_default().to_owned()
    } else {
        row.metadata_uri.clone().unwrap_or_default()
    };
    let Some(body) = get(env, &url, true).await? else {
        return Ok(());
    };
    if saml {
        let previous = row.idp_entity_id.clone();
        assign_saml(&mut row, &body, "manual").map_err(JobError::new)?;
        if previous != row.idp_entity_id {
            let body = get(env, &url, false)
                .await?
                .ok_or_else(|| JobError::new("Missing SAML metadata"))?;
            assign_saml(&mut row, &body, "url").map_err(JobError::new)?;
        }
        settings = serde_json::from_str(&row.settings).map_err(|_| JobError::new("Invalid SAML settings"))?;
    } else if jwks {
        set_keys(&mut settings, body)?;
    } else {
        let discovery: serde_json::Map<String, Value> =
            serde_json::from_str(&body).map_err(|_| JobError::new("Invalid discovery JSON"))?;
        let old = settings["jwks_uri"].clone();
        canvas_web_auth::routes::auth::assign_discovery(
            &mut row,
            settings
                .as_object_mut()
                .ok_or_else(|| JobError::new("Invalid settings"))?,
            &discovery,
        );
        if let Some(uri) = settings["jwks_uri"].as_str() {
            if old != settings["jwks_uri"] || settings["jwks"].is_null() {
                let keys = get(env, uri, false)
                    .await?
                    .ok_or_else(|| JobError::new("Missing JWKS"))?;
                set_keys(&mut settings, keys)?;
            }
        } else {
            settings["jwks"] = Value::Null;
        }
    }
    save(env, row, settings).await
}

async fn save(env: &Env<'_>, row: AuthProviderRow, mut settings: Value) -> Result<(), JobError> {
    if settings["federated_attributes"].is_null() {
        settings["federated_attributes"] = json!({})
    }
    // Do not overwrite a provider edited or deleted while the HTTP request ran.
    sqlx::query("UPDATE authentication_providers SET settings=$2,log_in_url=$3,log_out_url=$4,auth_base=$5,idp_entity_id=$6,
 certificate_fingerprint=$7,identifier_format=$8,updated_at=$9 WHERE id=$1 AND updated_at=$10 AND workflow_state<>'deleted'
 AND (settings,log_in_url,log_out_url,auth_base,idp_entity_id,certificate_fingerprint,identifier_format)
 IS DISTINCT FROM ($2,$3,$4,$5,$6,$7,$8)")
 .bind(row.id).bind(settings).bind(row.log_in_url).bind(row.log_out_url).bind(row.auth_base).bind(row.idp_entity_id).bind(row.certificate_fingerprint).bind(row.identifier_format).bind(env.now()).bind(row.updated_at).execute(env.pool).await?;
    Ok(())
}

pub(super) async fn federation(env: &Env<'_>) -> Result<(), JobError> {
    let refs:Vec<(i64,i64)>=sqlx::query_as("SELECT account_id,id FROM authentication_providers WHERE workflow_state<>'deleted' AND auth_type='saml' AND metadata_uri='http://ukfederation.org.uk' ORDER BY id").fetch_all(env.pool).await?;
    let Some(&(root, _)) = refs.first() else { return Ok(()) };
    let account = canvas_db::accounts::find(env.pool, root)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let ctx = Ctx::for_service(super::super::app(), Clock::Frozen(env.now().and_utc()), account);
    let url = canvas_db::settings::get(env.pool, "ukfederation_metadata_url")
        .await?
        .unwrap_or_else(|| "http://metadata.ukfederation.org.uk/ukfederation-metadata.xml".into());
    let Some(body) = get(env, &url, true).await? else {
        return Ok(());
    };
    verify_federation(&ctx, &body).map_err(JobError::new)?;
    for (account, id) in refs {
        let Some(mut row) = db::find_active_auth_provider_by_id(env.pool, account, id).await? else {
            continue;
        };
        let old = row.clone();
        if let Err(reason) = assign_saml(&mut row, &body, "generated") {
            tracing::warn!(id, reason, "Skipping federation entity");
            continue;
        }
        let mut settings: Value =
            serde_json::from_str(&row.settings).map_err(|_| JobError::new("Invalid SAML settings"))?;
        let previous: Value =
            serde_json::from_str(&old.settings).map_err(|_| JobError::new("Invalid SAML settings"))?;
        // The generated XML has a fresh random ID. Avoid touching an unchanged provider.
        if previous["metadata_source"] == "generated"
            && old.log_in_url == row.log_in_url
            && old.log_out_url == row.log_out_url
            && old.identifier_format == row.identifier_format
            && old.certificate_fingerprint == row.certificate_fingerprint
            && previous["signing_keys"] == settings["signing_keys"]
            && previous["signing_certificates"] == settings["signing_certificates"]
            && previous["sig_alg"] == settings["sig_alg"]
        {
            continue;
        }
        let certs = settings["signing_certificates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>();
        settings["metadata"] = json!(build_synthetic_saml_metadata(&row, &certs));
        if let Err(e) = save(env, row, settings).await {
            tracing::warn!(id, error = e.message, "Unable to save federation entity")
        }
    }
    Ok(())
}
