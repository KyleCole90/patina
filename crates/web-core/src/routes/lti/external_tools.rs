//! The part of `routes::lti::external_tools` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/external_tools.rs.

use std::collections::HashMap;
use canvas_db::lti_rows as db;
use canvas_db::lti_rows::ExternalToolRow;
use serde_json::{Map, Value, json};

use super::settings::{ALL_PLACEMENTS, ToolJsonOpts, account_chain_i64_list, deployment_id, external_tool_json, parse_settings, valid_placements};
use super::Env;
use crate::api;
use crate::api::Fallback;

// ============================================================================
// Shared helpers for external_tools
// ============================================================================

pub async fn serialize_tools(
    e: &Env<'_>,
    tools: &[ExternalToolRow],
    tool_placements: &HashMap<i64, Vec<String>>,
    fav_chain_account_id: i64,
    root_account_id: i64,
) -> Result<Vec<Value>, Fallback> {
    let conf_flag = e.site_admin_flag("conference_selection_lti_placement").await?;
    let ap_flag = e.account_flag(root_account_id, "lti_asset_processor").await?;
    let ap_disc_flag = e
        .account_flag(root_account_id, "lti_asset_processor_discussions")
        .await?;
    let top_nav_flag = e.account_flag(root_account_id, "top_navigation_placement").await?;
    let v_placements = valid_placements(conf_flag, ap_flag, ap_disc_flag, top_nav_flag);
    let allow_membership_flag = e
        .account_flag(root_account_id, "membership_service_for_lti_tools")
        .await?;
    let lti_reg_templates = e
        .account_flag(root_account_id, "lti_registrations_templates")
        .await?;

    let account_chain = db::account_chain(e.pool, fav_chain_account_id).await?;
    let rce_favs = account_chain_i64_list(&account_chain, "rce_favorite_tool_ids");
    let top_nav_favs = account_chain_i64_list(&account_chain, "top_nav_favorite_tool_ids");

    let course_tools: Vec<_> = tools.iter().filter(|t| t.context_type.as_deref() == Some("Course")).map(|t| t.id).collect();
    let mut durations = HashMap::new();
    if !course_tools.is_empty() && e.account_flag(fav_chain_account_id, "horizon_course_setting").await? {
        for (tool, id, duration, created, updated) in db::tool_durations(e.pool, &course_tools).await? {
            durations.insert(tool, json!({
                "id": id, "duration": duration,
                "created_at": api::json::time(created.and_utc()), "updated_at": api::json::time(updated.and_utc()),
            }));
        }
    }
    let mut out = Vec::with_capacity(tools.len());
    for t in tools {
        // Reading settings can fail before deployment_id persists a
        // fresh LTI context id on the course or account.
        let settings = parse_settings(t.settings.as_deref())?;
        let ctx_opaque = e
            .opaque_id_for_context(
                t.context_type.as_deref().unwrap_or(""),
                t.context_id.unwrap_or(0),
            )
            .await?;
        let dep_id = deployment_id(t.id, &ctx_opaque);
        let tp = tool_placements.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
        let opts = ToolJsonOpts {
            valid_placements: &v_placements,
            allow_membership_flag,
            rce_favorite_ids: rce_favs.as_deref(),
            top_nav_favorite_ids: top_nav_favs.as_deref(),
            tool_placements: tp,
            shard_id: e.shard,
            deployment_id: dep_id,
            lti_registrations_templates_flag: lti_reg_templates,
        };
        let mut value = external_tool_json(t, &opts, &settings);
        if let Some(duration) = durations.remove(&t.id)
            && let Some(course) = t.context_id
            && canvas_db::submissions_rows::course_horizon_course(e.pool, course).await?
        {
            value["estimated_duration"] = duration;
        }
        out.push(value);
    }
    Ok(out)
}

pub fn validate_tool(
    name: &str,
    consumer_key: &str,
    shared_secret: &str,
    url: Option<&str>,
    domain: Option<&str>,
    settings: &Map<String, Value>,
) -> Map<String, Value> {
    validate_configured_tool(name, consumer_key, shared_secret, url, domain, settings, None)
}

pub fn validate_configured_tool(
    name: &str,
    consumer_key: &str,
    shared_secret: &str,
    url: Option<&str>,
    domain: Option<&str>,
    settings: &Map<String, Value>,
    config: Option<(&str, &str)>,
) -> Map<String, Value> {
    let mut errs = Map::new();
    let mut add = |field: &str, msg: &str| {
        let arr = errs
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(a) = arr {
            let kind = match msg {
                "can't be blank" => "blank",
                s if s.starts_with("is too long") => "too_long",
                _ => msg,
            };
            a.push(json!({ "attribute": field, "message": msg, "type": kind }));
        }
    };
    if name.trim().is_empty() {
        add("name", "can't be blank");
    }
    if consumer_key.trim().is_empty() {
        add("consumer_key", "can't be blank");
    }
    if shared_secret.trim().is_empty() {
        add("shared_secret", "can't be blank");
    }
    if name.chars().count() > 255 {
        add("name", "is too long (maximum is 255 characters)");
    }
    if consumer_key.chars().count() > 2048 {
        add("consumer_key", "is too long (maximum is 2,048 characters)");
    }
    if let Some((field, "can't be blank")) = config {
        add(field, "can't be blank");
    }
    if domain.is_some_and(|v| v.chars().count() > 253) {
        add("domain", "is too long (maximum is 253 characters)");
    }
    let any_placement_url = ALL_PLACEMENTS.iter().any(|&pl| {
        settings.get(pl).and_then(Value::as_object).is_some_and(|m| {
            m.get("url").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
                || m.get("target_link_uri")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        })
    });
    if url.is_none() && domain.is_none() && !any_placement_url {
        let msg = "Either the url or domain should be set.";
        add("url", msg);
        add("domain", msg);
    }
    if let Some((field, msg)) = config.filter(|(_, msg)| *msg != "can't be blank") {
        add(field, msg);
    }
    if !errs.is_empty() {
        let mut wrap = Map::new();
        wrap.insert("errors".into(), Value::Object(errs));
        wrap
    } else {
        errs
    }
}
