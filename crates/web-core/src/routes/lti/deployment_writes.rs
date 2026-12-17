//! The part of `routes::lti::deployment_writes` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/deployment_writes.rs.

use canvas_db::lti_reg_rows as rows;
use canvas_db::lti_rows as db;
use serde_json::Value;
use super::reg_services;
use super::settings::{ALL_PLACEMENTS, calculate_identity_hash, parse_settings};
use super::Env;
use crate::api::Fallback;

/// ContextExternalTool#destroy validates before infer_defaults and save!.
pub struct ToolDestroy {
    pub id: i64,
    pub ctx_type: String,
    pub ctx_id: i64,
    pub placements: Vec<String>,
    pub normalized: Option<rows::ToolDefaults>,
    /// The recomputed identity hash input, when the state changes.
    pub raw_hash: Option<String>,
}

pub async fn plan_tool_destroy(
    e: &Env<'_>,
    tool: &db::ExternalToolRow,
) -> Result<Result<ToolDestroy, reg_services::Invalid>, Fallback> {
    let plan = prepare_tool_destroy(tool)?;
    if plan.is_ok() {
        super::context_controls::nav_cache_ok(e, &[tool.id]).await?;
    }
    Ok(plan)
}

pub fn prepare_tool_destroy(tool: &db::ExternalToolRow) -> Result<Result<ToolDestroy, reg_services::Invalid>, Fallback> {
    let ctx_type = tool.context_type.clone().unwrap_or_default();
    let ctx_id = tool.context_id.unwrap_or_default();
    let mut settings = parse_settings(tool.settings.as_deref())?;
    let url = tool.url.as_deref().filter(|s| !s.trim().is_empty());
    let domain = tool.domain.as_deref().filter(|s| !s.trim().is_empty());
    let invalid = super::external_tools::validate_tool(&tool.name, &tool.consumer_key, &tool.shared_secret, url, domain, &settings);
    let mut errors = Vec::new();
    for (key, missing) in [
        ("context_id", tool.context_id.is_none()),
        ("context_type", ctx_type.trim().is_empty()),
    ] {
        if missing {
            errors.push((key, "can't be blank".into(), "blank".into()));
        }
    }
    for key in ["name", "consumer_key", "shared_secret", "url", "domain"] {
        if let Some(list) = invalid.get("errors").and_then(|v| v[key].as_array()) {
            for row in list {
                let msg = row["message"].as_str().unwrap_or_default();
                errors.push((key, msg.into(), if msg == "can't be blank" { "blank" } else { msg }.into()));
            }
        }
    }
    let mut validate_url = |url: &str| {
        if !crate::ruby_uri::valid_reference(url) {
            let msg = format!("Incorrect url for {url}");
            errors.push(("url", msg.clone(), msg));
        }
    };
    if let Some(u) = &tool.url {
        validate_url(u);
    }
    for placement in ALL_PLACEMENTS {
        if let Some(v) = settings.get(*placement).filter(|v| !v.is_null()) {
            let Some(m) = v.as_object() else {
                return Err(reg_services::no_method("with_indifferent_access", v));
            };
            if let Some(u) = m.get("url").or_else(|| m.get("target_link_uri")).and_then(Value::as_str) {
                validate_url(u);
            }
        }
    }
    if !errors.is_empty() {
        return Ok(Err(reg_services::Invalid(errors)));
    }
    let original = settings.clone();
    let favorite = tool.is_rce_favorite && settings.get("editor_button").is_some_and(Value::is_object);
    reg_services::normalize_sizes_in_map(&mut settings)?;
    let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false));
    let default_url = settings.get("url").is_some_and(truthy) || url.is_some();
    let mut placements = Vec::new();
    for pl in ALL_PLACEMENTS {
        if let Some(Value::Object(m)) = settings.get_mut(*pl) {
            reg_services::normalize_sizes_in_map(m)?;
            if m.contains_key("enabled") || m.get("url").is_some_and(truthy) || default_url {
                placements.push((*pl).to_string());
            } else {
                settings.shift_remove(*pl);
            }
        }
    }
    let changed = original != settings || url != tool.url.as_deref() || domain != tool.domain.as_deref();
    // The model serializes the normalized HashWithIndifferentAccess
    // on save, including when the only change is the hash class.
    let serialized = super::settings::dump_settings(&settings);
    let retag = !settings.is_empty() && tool.settings.as_deref() != Some(serialized.as_str());
    let normalized = (changed || retag || favorite != tool.is_rce_favorite).then(|| rows::ToolDefaults {
        url: url.map(str::to_owned),
        domain: domain.map(str::to_owned),
        favorite,
        settings: serialized,
    });
    // `add_identity_hash`: only when an identity field (the state) changed
    let raw_hash = (tool.workflow_state != "deleted" || changed).then(|| {
        calculate_identity_hash(
            &tool.name,
            canvas_core::id::GlobalId(ctx_id).local(),
            &ctx_type,
            domain,
            url,
            &tool.consumer_key,
            &tool.shared_secret,
            tool.description.as_deref(),
            "deleted",
            &settings,
        )
    });
    Ok(Ok(ToolDestroy {
        id: tool.id,
        ctx_type,
        ctx_id,
        placements,
        raw_hash,
        normalized,
    }))
}

/// The writes inside the destroy's transaction: every control `deleted`
/// (`update_all`, no `updated_at`), the placement sync and the `save!`.
pub async fn write_tool_destroy(tx: &mut canvas_db::PgConnection, d: &ToolDestroy, now: chrono::NaiveDateTime) -> Result<(), canvas_db::Error> {
    rows::delete_deployment_controls(&mut *tx, d.id).await?;
    db::destroy_tool_dependents(tx, d.id, now).await?;
    db::sync_tool_placements(&mut *tx, d.id, &d.placements).await?;
    if let Some(defaults) = &d.normalized {
        rows::write_tool_defaults(&mut *tx, d.id, defaults, now).await?;
    }
    if let Some(raw) = &d.raw_hash {
        let hash = if db::identity_hash_exists(&mut *tx, raw).await? { "duplicate".to_string() } else { raw.clone() };
        rows::mark_tool_deleted(&mut *tx, d.id, &hash, now).await?;
    }
    Ok(())
}

/// `after_save :touch_context`, run after the commit.
pub async fn touch_after_tool_destroy(e: &Env<'_>, d: &ToolDestroy, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
    let mut scope = canvas_db::shards::WriteScope::for_parent(e.pool, d.ctx_id)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    let local_ctx_id = scope.stored(d.ctx_id).map_err(|_| Fallback::AFTER_WRITE)?;
    db::touch_context(&mut *scope.tx, &d.ctx_type, local_ctx_id, now)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    scope.tx.commit().await.map_err(|_| Fallback::AFTER_WRITE)
}
