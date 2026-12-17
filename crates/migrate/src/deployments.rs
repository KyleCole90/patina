//! DeveloperKey#manage_external_tools_on_shard for existing manual deployments.
use crate::{Result, jobs};
use canvas_jobs::ruby::{self, RubyJob, RubyValue as R, Sender};
use canvas_web_core::routes::lti::settings::{
    calculate_identity_hash, dump_settings, parse_settings,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, query, query_as, query_scalar};

fn deploy(tool: &mut Value, config: &Value) -> Result<()> {
    for (dest, source) in [
        ("name", "title"),
        ("url", "target_link_uri"),
        ("domain", "domain"),
        ("tool_id", "tool_id"),
        ("description", "description"),
        ("unified_tool_id", "unified_tool_id"),
    ] {
        tool[dest] = config[source].clone();
    }
    if tool["workflow_state"] != "disabled" {
        tool["workflow_state"] = config["privacy_level"].clone();
    }
    let mut settings = config["launch_settings"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut placements = config["placements"].as_array().cloned().unwrap_or_default();
    for placement in &mut placements {
        if config["disabled_placements"]
            .as_array()
            .is_some_and(|a| a.contains(&placement["placement"]))
        {
            placement["enabled"] = json!(false);
        }
    }
    settings.insert("placements".into(), json!(placements));
    for p in &placements {
        if let Some(name) = p["placement"].as_str() {
            settings.insert(name.to_owned(), p.clone());
        }
    }
    if config["oidc_initiation_urls"].is_object() {
        settings.insert(
            "oidc_initiation_urls".into(),
            config["oidc_initiation_urls"].clone(),
        );
    }
    for p in &placements {
        if p["enabled"] == false
            && let Some(name) = p["placement"].as_str()
        {
            settings.shift_remove(name);
            settings.entry("inactive_placements").or_insert(json!({}))[name] = p.clone();
            if name == "resource_selection" {
                tool["not_selectable"] = json!(true);
            }
        }
    }
    if let Some(fields) = config["custom_fields"].as_object() {
        settings
            .entry("custom_fields")
            .or_insert(json!({}))
            .as_object_mut()
            .ok_or("Invalid custom fields")?
            .extend(fields.clone());
    }
    tool["settings"] = json!(dump_settings(&settings));
    Ok(())
}

pub async fn manage(db: &mut PgConnection, key: i64, args: &[R]) -> Result<()> {
    let [R::Symbol(action), account, R::Int(_)] = args else {
        return Err("Invalid tool management arguments".into());
    };
    let account = match account {
        R::ActiveRecord { class, id } if class == "Account" => Some(*id),
        R::Nil => None,
        _ => return Err("Missing account".into()),
    };
    let restore = action == "restore_tools_on_active_shard!";
    let rows:Vec<(String,Option<String>,Option<String>,Option<String>)>=query_as(
        "SELECT to_jsonb(t)::text,to_jsonb(c)::text,o.data::text,b.workflow_state
         FROM context_external_tools t JOIN developer_keys k ON k.id=t.developer_key_id AND k.lti_registration_id=t.lti_registration_id
         LEFT JOIN lti_tool_configurations c ON c.developer_key_id=k.id
         LEFT JOIN lti_overlays o ON o.registration_id=t.lti_registration_id AND o.account_id=t.root_account_id
         LEFT JOIN developer_key_account_bindings b ON b.developer_key_id=k.id AND b.account_id=t.root_account_id
         WHERE k.id=$1 AND t.workflow_state<>'deleted'
         AND ($2::bigint IS NULL OR $2=(SELECT value::bigint FROM settings WHERE name='site_admin_account_id') OR t.root_account_id=$2)
         AND ((t.context_type='Course' AND EXISTS(SELECT FROM courses WHERE id=t.context_id))
           OR (t.context_type='Account' AND EXISTS(SELECT FROM accounts WHERE id=t.context_id)))
         ORDER BY t.id FOR UPDATE OF t")
        .bind(key).bind(if restore{None}else{account}).fetch_all(&mut *db).await?;
    for (raw, config, overlay, binding) in rows {
        let original: Value = serde_json::from_str(&raw)?;
        let mut tool = original.clone();
        let id = tool["id"].as_i64().ok_or("Missing tool id")?;
        let action = if restore {
            match binding.as_deref() {
                Some("on") => "enable_tools_on_active_shard!",
                Some("off") => "disable_tools_on_active_shard!",
                _ => continue,
            }
        } else {
            action.as_str()
        };
        let mut config: Value = match config {
            Some(c) => serde_json::from_str(&c)?,
            None if action == "destroy_tools_from_active_shard!" => Value::Null,
            None => continue,
        };
        match action {
            "update_tools_on_active_shard!" => {
                if let Some(overlay) = overlay {
                    crate::lti::apply(&mut config, &serde_json::from_str(&overlay)?);
                }
                deploy(&mut tool, &config)?;
            }
            "disable_tools_on_active_shard!" => tool["workflow_state"] = json!("disabled"),
            "enable_tools_on_active_shard!" => {
                if tool["workflow_state"] != "disabled" {
                    continue;
                }
                tool["workflow_state"] = config["privacy_level"].clone();
            }
            "destroy_tools_from_active_shard!" => {
                tool["workflow_state"] = json!("deleted");
                query("UPDATE lti_context_controls SET workflow_state='deleted' WHERE deployment_id=$1").bind(id).execute(&mut *db).await?;
            }
            _ => return Err("Unknown developer key action".into()),
        }
        if tool == original {
            continue;
        }
        let context = tool["context_type"]
            .as_str()
            .ok_or("Missing tool context")?;
        let context_id = tool["context_id"].as_i64().ok_or("Missing tool owner")?;
        let settings =
            parse_settings(tool["settings"].as_str()).map_err(|_| "Invalid deployment settings")?;
        let hash = calculate_identity_hash(
            tool["name"].as_str().unwrap_or_default(),
            context_id,
            context,
            tool["domain"].as_str(),
            tool["url"].as_str(),
            tool["consumer_key"].as_str().unwrap_or_default(),
            tool["shared_secret"].as_str().unwrap_or_default(),
            tool["description"].as_str(),
            tool["workflow_state"]
                .as_str()
                .ok_or("Missing privacy level")?,
            &settings,
        );
        query("UPDATE context_external_tools t SET name=v.name,url=v.url,domain=v.domain,tool_id=v.tool_id,
             description=v.description,settings=v.settings,workflow_state=v.workflow_state,not_selectable=v.not_selectable,
             unified_tool_id=v.unified_tool_id,updated_at=now(),
             identity_hash=CASE WHEN EXISTS(SELECT FROM context_external_tools WHERE identity_hash=$2) THEN 'duplicate' ELSE $2 END
             FROM jsonb_populate_record(NULL::context_external_tools,$1::text::jsonb) v WHERE t.id=v.id")
             .bind(tool.to_string()).bind(hash).execute(&mut *db).await?;
        let global = canvas_db::shards::global_id(jobs::shard(db).await?, context_id);
        let course = context == "Course";
        query(if course {
            "UPDATE courses SET updated_at=now() WHERE id=$1"
        } else {
            "UPDATE accounts SET updated_at=now() WHERE id=$1"
        })
        .bind(context_id)
        .execute(&mut *db)
        .await?;
        if course {
            crate::invalidate(&format!("rails80:course_tool_domains/{global}"))?;
        } else {
            crate::invalidate(&format!(
                "{{cache_register/accounts/{global}}}/global_navigation"
            ))?;
            for suffix in ["", "/internal_service_only"] {
                crate::invalidate(&format!("rails80:account_tool_domains/{global}{suffix}"))?;
            }
        }
        if tool["workflow_state"] != "deleted"
            && ["tool_id", "name", "domain", "url", "settings"]
                .iter()
                .any(|&k| tool[k] != original[k])
        {
            let (job, opts) = ruby::update_unified_tool_id("ContextExternalTool", id, None);
            if let RubyJob::PerformableMethod(pm) = job {
                jobs::send(db, pm.sender(Sender::Bypass), opts).await?;
            }
        }
    }
    Ok(())
}

pub async fn unified_id(db: &mut PgConnection, id: i64) -> Result<()> {
    let row: Option<String> =
        query_scalar("SELECT to_jsonb(t)::text FROM context_external_tools t WHERE t.id=$1")
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    let Some(row) = row else { return Ok(()) };
    let tool: Value = serde_json::from_str(&row)?;
    if tool["lti_version"]=="1.3" && query("UPDATE context_external_tools t SET unified_tool_id=c.unified_tool_id FROM lti_tool_configurations c WHERE t.id=$1 AND c.developer_key_id=t.developer_key_id AND c.unified_tool_id IS NOT NULL").bind(id).execute(&mut *db).await?.rows_affected()>0 {return Ok(())}
    let settings =
        parse_settings(tool["settings"].as_str()).map_err(|_| "Invalid tool settings")?;
    let redirect = if tool["tool_id"] == "redirect" {
        settings
            .get("custom_fields")
            .and_then(|f| f["url"].as_str())
    } else {
        None
    };
    let fields = ["name", "tool_id", "domain", "lti_version", "url"].map(|k| tool[k].as_str());
    if let Some(unified) = crate::lti::lookup(fields, redirect).await? {
        query("UPDATE context_external_tools SET unified_tool_id=$1 WHERE id=$2")
            .bind(unified)
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(())
}
