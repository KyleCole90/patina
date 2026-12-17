use crate::{Result, jobs};
use canvas_jobs::ruby::{self, RubyJob, Sender};
use serde_json::{Value, json};
use sqlx::{PgConnection, query, query_as};

fn dimensions(value: &mut Value) {
    for name in [
        "selection_height",
        "selection_width",
        "launch_height",
        "launch_width",
    ] {
        if let Some(n) = value[name]
            .as_str()
            .and_then(|v| v.trim().parse::<i64>().ok())
        {
            value[name] = json!(n);
        }
    }
}
fn custom_fields(value: &mut Value) {
    if let Some(fields) = value.as_object_mut() {
        for field in fields
            .values_mut()
            .filter(|v| !v.is_null() && !v.is_string())
        {
            *field = Value::String(field.to_string());
        }
    }
}

fn clean(config: &mut Value) {
    if config["redirect_uris"] == json!([]) && !config["target_link_uri"].is_null() {
        config["redirect_uris"] = json!([config["target_link_uri"]]);
    }
    dimensions(&mut config["launch_settings"]);
    custom_fields(&mut config["custom_fields"]);
    if config["target_link_uri"].as_str().unwrap_or("").is_empty() {
        if let Some(uri) = config["placements"].as_array().and_then(|ps| {
            ps.iter()
                .find_map(|p| p["target_link_uri"].as_str().filter(|s| !s.is_empty()))
        }) {
            config["target_link_uri"] = json!(uri);
        }
    }
    if matches!(
        config["public_jwk"].to_string().as_str(),
        "[]" | "{}" | "\"\""
    ) {
        config["public_jwk"] = Value::Null;
    }
    if !matches!(
        config["privacy_level"].as_str(),
        Some("public" | "email_only" | "name_only" | "anonymous")
    ) {
        config["privacy_level"] = json!("anonymous");
    }
    if let Some(placements) = config["placements"].as_array_mut() {
        for p in placements.iter_mut().filter(|p| p.is_object()) {
            dimensions(p);
            for k in ["enabled", "use_tray"] {
                if let Some(v) = p.get_mut(k) {
                    match v.to_string().trim_matches('"').to_lowercase().as_str() {
                        "1" | "yes" | "true" | "on" => *v = json!(true),
                        "0" | "no" | "false" | "off" => *v = json!(false),
                        _ => {}
                    }
                }
            }
            if p["windowTarget"] != "_blank" {
                p.as_object_mut().unwrap().remove("windowTarget");
            }
            if p.get("default").is_some() && p["default"] != "disabled" {
                p["default"] = json!("enabled");
            }
            if p["visibility"] == "admin" {
                p["visibility"] = json!("admins");
            }
            if let Some(fields) = p.get_mut("custom_fields") {
                custom_fields(fields);
            }
        }
    }
}

pub(super) fn apply(config: &mut Value, overlay: &Value) {
    for key in [
        "title",
        "description",
        "domain",
        "custom_fields",
        "target_link_uri",
        "oidc_initiation_url",
        "privacy_level",
    ] {
        if let Some(v) = overlay.get(key) {
            config[key] = v.clone();
        }
    }
    for key in ["icon_url", "message_settings"] {
        if let Some(v) = overlay.get(key) {
            config["launch_settings"][key] = v.clone();
        }
    }
    if let Some(scopes) = config["scopes"].as_array_mut() {
        let mut seen = Vec::new();
        scopes.retain(|s| {
            if overlay["disabled_scopes"]
                .as_array()
                .is_some_and(|a| a.contains(s))
                || seen.contains(s)
            {
                return false;
            }
            seen.push(s.clone());
            true
        });
    }
    if let Some(placements) = config["placements"].as_array_mut() {
        for p in placements {
            let Some(name) = p["placement"].as_str().map(str::to_owned) else {
                continue;
            };
            if let Some(attrs) = overlay["placements"][&name].as_object() {
                p.as_object_mut().unwrap().extend(attrs.clone());
            }
            if overlay["disabled_placements"]
                .as_array()
                .is_some_and(|a| a.contains(&json!(name)))
            {
                p["enabled"] = json!(false);
            }
        }
    }
}

pub async fn update(
    db: &mut PgConnection,
    merge: bool,
    local: bool,
    bounds: (i64, i64),
    receiver: Option<&canvas_jobs::ruby::RubyValue>,
) -> Result<()> {
    let rows: Vec<(i64, String, Option<i64>, Option<String>)> = query_as(
        "SELECT c.id,to_jsonb(c)::text,o.id,o.data::text FROM lti_tool_configurations c
         LEFT JOIN lti_registrations r ON r.id=c.lti_registration_id
         LEFT JOIN lti_overlays o ON o.registration_id=r.id AND o.account_id=r.account_id AND $1
         WHERE (NOT $1 OR o.data<>'{}'::jsonb) AND (CASE WHEN $1 THEN r.id ELSE c.id END) BETWEEN $2 AND $3 ORDER BY c.id",
    )
    .bind(merge).bind(bounds.0).bind(bounds.1)
    .fetch_all(&mut *db)
    .await?;
    let mut report = String::new();
    let sender = if local {
        Sender::SelfObject
    } else {
        Sender::Bypass
    };
    for (id, raw, overlay_id, data) in rows {
        let original: Value = serde_json::from_str(&raw)?;
        let mut config = original.clone();
        if let Some(data) = data {
            apply(&mut config, &serde_json::from_str(&data)?);
        }
        clean(&mut config);
        if config["public_jwk"].is_null()
            && config["public_jwk_url"].as_str().is_none_or(str::is_empty)
        {
            eprintln!("Skipping invalid LTI configuration {id}: missing public key");
            continue;
        }
        if config != original {
            query("UPDATE lti_tool_configurations c SET title=v.title,description=v.description,domain=v.domain,
                target_link_uri=v.target_link_uri,oidc_initiation_url=v.oidc_initiation_url,custom_fields=v.custom_fields,
                scopes=v.scopes,redirect_uris=v.redirect_uris,public_jwk=v.public_jwk,privacy_level=v.privacy_level,
                launch_settings=v.launch_settings,placements=v.placements,updated_at=now()
                FROM jsonb_populate_record(NULL::lti_tool_configurations,$1::text::jsonb) v WHERE c.id=$2")
                .bind(config.to_string()).bind(id).execute(&mut *db).await?;
            if !merge {
                let shard = jobs::shard(db).await?;
                report.push_str(&format!("{}\n", canvas_db::shards::global_id(shard, id)));
                if let Some(key) = config["developer_key_id"].as_i64() {
                    let account: Option<i64> =
                        sqlx::query_scalar("SELECT account_id FROM developer_keys WHERE id=$1")
                            .bind(key)
                            .fetch_one(&mut *db)
                            .await?;
                    if let Some(account) = account {
                        let (job, opts) = ruby::developer_key_manage_external_tools(
                            key,
                            Some(canvas_db::shards::global_id(shard, account)),
                            "update_tools_on_active_shard!",
                            account,
                            chrono::Utc::now().timestamp(),
                            None,
                        );
                        if let RubyJob::PerformableMethod(pm) = job {
                            jobs::send(db, pm.sender(sender), opts).await?;
                        }
                    }
                }
            }
            if ["title", "tool_id", "domain", "target_link_uri"]
                .iter()
                .any(|&k| config[k] != original[k])
            {
                let (job, opts) = ruby::update_unified_tool_id("Lti::ToolConfiguration", id, None);
                if let RubyJob::PerformableMethod(pm) = job {
                    jobs::send(db, pm.sender(sender), opts).await?;
                }
            }
        }
        if let Some(overlay) = overlay_id {
            query("INSERT INTO lti_overlay_versions(account_id,lti_overlay_id,created_by_id,diff,created_at,updated_at,root_account_id,caused_by_reset)
                SELECT account_id,id,updated_by_id,(SELECT jsonb_agg(jsonb_build_array('-',key,value) ORDER BY key)
                    FROM jsonb_each(data)),now(),now(),root_account_id,true FROM lti_overlays WHERE id=$1 AND updated_by_id IS NOT NULL")
                .bind(overlay).execute(&mut *db).await?;
            query("UPDATE lti_overlays SET data='{}',updated_at=now() WHERE id=$1")
                .bind(overlay)
                .execute(&mut *db)
                .await?;
        }
    }
    crate::audit::write(
        db,
        "DataFixup::CleanLtiToolConfigurations",
        &report,
        local,
        receiver,
    )
    .await
}

pub async fn inherit(
    db: &mut PgConnection,
    forced: bool,
    local: bool,
    bounds: (i64, i64),
    receiver: Option<&canvas_jobs::ruby::RubyValue>,
) -> Result<()> {
    let copies: Vec<(i64, i64, i64, i64)> = query_as(include_str!("../sql/inherited.sql"))
        .bind(forced)
        .bind(bounds.0)
        .bind(bounds.1)
        .fetch_all(&mut *db)
        .await?;
    if copies.is_empty() {
        return Ok(());
    }
    let shard = jobs::shard(db).await?;
    let mut report = String::new();
    for group in copies.chunk_by(|a, b| forced && a.0 == b.0) {
        let mut changes = Vec::new();
        for &(account, copy, template, config) in group {
            let (job, opts) = ruby::update_unified_tool_id("Lti::ToolConfiguration", config, None);
            if let RubyJob::PerformableMethod(pm) = job {
                jobs::send(
                    db,
                    pm.sender(if local {
                        Sender::SelfObject
                    } else {
                        Sender::Bypass
                    }),
                    opts,
                )
                .await?;
            }
            changes.push([
                canvas_db::shards::global_id(shard, copy),
                canvas_db::shards::global_id(shard, template),
                canvas_db::shards::global_id(shard, account),
            ]);
        }
        if forced {
            report.push_str(&format!("{changes:?}\n"));
        } else {
            report.push_str(&format!("{:?}\n", changes[0]));
        }
    }
    let class = if forced {
        "DataFixup::Lti::BackfillForcedOnRegistrations"
    } else {
        "DataFixup::Lti::BackfillInheritedRegistrations"
    };
    crate::audit::write(db, class, &report, local, receiver).await
}

pub async fn unified_id(db: &mut PgConnection, id: i64) -> Result<()> {
    let row: Option<(String, Option<String>, Option<String>, String)> = query_as(
        "SELECT title,tool_id,domain,target_link_uri FROM lti_tool_configurations WHERE id=$1",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some((name, tool, domain, uri)) = row else {
        return Ok(());
    };
    if let Some(unified) = lookup(
        [
            Some(&name),
            tool.as_deref(),
            domain.as_deref(),
            Some("1.3"),
            Some(&uri),
        ],
        None,
    )
    .await?
    {
        query("UPDATE lti_tool_configurations SET unified_tool_id=$1 WHERE id=$2")
            .bind(unified)
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(())
}

pub async fn lookup(
    [name, tool, domain, version, uri]: [Option<&str>; 5],
    redirect: Option<&str>,
) -> Result<Option<String>> {
    use canvas_web_core::{
        canvas_http,
        routes::{lti::crypto::sign_jwt_hs256, users::profile_settings::url_encode_query_val},
    };
    let Ok(endpoint) = std::env::var("CANVAS_LEARN_PLATFORM_ENDPOINT") else {
        return Ok(None);
    };
    let secret = std::env::var("CANVAS_LEARN_PLATFORM_SECRET")?;
    if secret.is_empty() {
        return Err("Missing LearnPlatform secret".into());
    }
    let issuer =
        std::env::var("CANVAS_LEARN_PLATFORM_SERVICE").unwrap_or_else(|_| "interop".into());
    let token = sign_jwt_hs256(
        &json!({"iss":issuer,"exp":chrono::Utc::now().timestamp()+300}),
        &secret,
    );
    let params = [
        ("lti_name", name),
        ("lti_tool_id", tool),
        ("lti_domain", domain),
        ("lti_version", version),
        ("lti_url", uri),
        ("integration_type", None),
        ("lti_redirect_url", redirect),
    ];
    let query_string = params
        .into_iter()
        .map(|(k, v)| {
            v.map_or_else(
                || k.to_owned(),
                |v| format!("{k}={}", url_encode_query_val(v)),
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    let url = format!(
        "{}/api/v2/lti/global_products/unified_tool_id?{query_string}",
        endpoint.trim_end_matches('/')
    );
    if let Ok(response) = canvas_http::service_request(
        "GET",
        &url,
        &[("Authorization", &format!("Bearer {token}"))],
        &[],
    )
    .await
        && (200..300).contains(&response.status)
        && let Some(unified) =
            serde_json::from_slice::<Value>(&response.body)?["unified_tool_id"].as_str()
    {
        return Ok(Some(unified.to_owned()));
    }
    Ok(None)
}
