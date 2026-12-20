use super::*;
use canvas_web_core::routes::lti::settings::{ALL_PLACEMENTS, calculate_identity_hash};

fn normalize_sizes(settings: &mut Map<String, V>) {
    for key in ["selection_width", "selection_height"] {
        if let Some(s) = settings.get(key).and_then(V::as_str) {
            settings.insert(
                key.into(),
                json!(canvas_web_core::api::paginate::ruby_to_i(s)),
            );
        }
    }
}

fn merge_fields(target: &mut Map<String, V>, source: &V) {
    if let Some(fields) = source.get("custom_fields").and_then(V::as_object) {
        if let Some(dest) = target
            .entry("custom_fields")
            .or_insert_with(|| json!({}))
            .as_object_mut()
        {
            dest.extend(fields.clone());
        }
    }
}

/// ContextExternalToolImporter.create_tool_settings and the placement
/// callbacks. Keep insertion order for the serialized indifferent hash.
fn tool_settings(tool: &V, not_selectable: &mut bool) -> Map<String, V> {
    let mut settings = tool
        .get("settings")
        .and_then(V::as_object)
        .cloned()
        .unwrap_or_default();
    normalize_sizes(&mut settings);
    if let Some(extensions) = tool.get("extensions").and_then(V::as_array) {
        if let Some(vendors) = settings
            .entry("vendor_extensions")
            .or_insert_with(|| json!([]))
            .as_array_mut()
        {
            for ext in extensions.iter().filter(|e| e["custom_fields"].is_object()) {
                if let Some(existing) = vendors
                    .iter_mut()
                    .find(|v| v["platform"] == ext["platform"])
                {
                    if let Some(obj) = existing.as_object_mut() {
                        merge_fields(obj, ext);
                    }
                } else {
                    vendors.push(
                        json!({"platform": ext["platform"], "custom_fields": ext["custom_fields"]}),
                    );
                }
            }
        }
    }
    if tool["oidc_initiation_urls"].is_object() {
        settings.insert(
            "oidc_initiation_urls".into(),
            tool["oidc_initiation_urls"].clone(),
        );
    }
    for &name in ALL_PLACEMENTS {
        let Some(value) = settings.get_mut(name) else {
            continue;
        };
        let Some(placement) = value.as_object_mut() else {
            settings.shift_remove(name);
            continue;
        };
        normalize_sizes(placement);
        if placement.contains_key("enabled") {
            let enabled = is_truthy(placement.get("enabled"));
            placement.insert("enabled".into(), json!(enabled));
            if !enabled {
                *not_selectable |= name == "resource_selection";
                let inactive = settings.shift_remove(name).unwrap();
                settings
                    .entry("inactive_placements")
                    .or_insert_with(|| json!({}))[name] = inactive;
            }
        } else if placement
            .get("url")
            .and_then(V::as_str)
            .or_else(|| tool["url"].as_str())
            .is_none()
        {
            settings.shift_remove(name);
        }
    }
    merge_fields(&mut settings, tool);
    settings
}
pub(super) async fn import_external_tools(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    for t in data
        .get("external_tools")
        .and_then(V::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mig_id) = t.get("migration_id").and_then(V::as_str) else {
            continue;
        };
        if !state.import_object("context_external_tools", mig_id)
            && !state.import_object("external_tools", mig_id)
        {
            continue;
        }
        let name = t
            .get("title")
            .and_then(V::as_str)
            .unwrap_or("External Tool");
        let url = t.get("url").and_then(V::as_str).filter(|s| !s.is_empty());
        let domain = t
            .get("domain")
            .and_then(V::as_str)
            .filter(|s| !s.is_empty());
        let client_id: Option<i64> =
            t.get("settings")
                .and_then(|s| s.get("client_id"))
                .and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                });
        let lti_version = t
            .get("lti_version")
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| client_id.map(|_| "1.3"))
            .unwrap_or("1.1");
        if url.is_none() && domain.is_none() && client_id.is_none() && lti_version != "1.3" {
            continue;
        }
        let desc = t.get("description").and_then(V::as_str);
        let consumer_key = t.get("consumer_key").and_then(V::as_str).unwrap_or("fake");
        let shared_secret = t.get("shared_secret").and_then(V::as_str).unwrap_or("fake");
        let wf = t
            .get("privacy_level")
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("name_only");
        let mut not_sel = is_truthy(t.get("not_selectable"));
        let settings = tool_settings(t, &mut not_sel);
        let placements = ALL_PLACEMENTS
            .iter()
            .filter(|&&p| settings.contains_key(p))
            .map(|&p| p.to_owned())
            .collect::<Vec<_>>();
        let settings_yaml = encode_ruby(&indifferent(json_to_ruby(&V::Object(settings.clone()))));
        // client_id stays global in settings. The foreign key is relative to the deployment.
        let dk_id = match client_id {
            Some(id) => {
                let shard = state.shard_id;
                Some(canvas_db::shards::relative_to(id, shard, shard)?)
            }
            None => None,
        };
        let (lti_registration_id, unified_tool_id) = if let Some(id) = dk_id {
            sqlx::query_as::<_, (Option<i64>, Option<String>)>("SELECT dk.lti_registration_id, tc.unified_tool_id FROM developer_keys dk
                LEFT JOIN lti_tool_configurations tc ON tc.developer_key_id=dk.id WHERE dk.id=$1 LIMIT 1")
                .bind(id).fetch_optional(pool).await?.unwrap_or_default()
        } else {
            (None, None)
        };
        let unified_tool_id = t
            .get("unified_tool_id")
            .and_then(V::as_str)
            .or(unified_tool_id.as_deref());
        let mut tx = pool.begin().await?;
        let existing: Option<(i64, String, String)> = sqlx::query_as(
            "SELECT id, consumer_key, shared_secret FROM context_external_tools
             WHERE context_type='Course' AND context_id=$1 AND migration_id=$2 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(state.context_id)
        .bind(mig_id)
        .fetch_optional(&mut *tx)
        .await?;
        let (consumer_key, shared_secret) = existing
            .as_ref()
            .map(|(_, k, s)| (k.as_str(), s.as_str()))
            .unwrap_or((consumer_key, shared_secret));
        let hash = calculate_identity_hash(
            name,
            state.context_id,
            "Course",
            domain,
            url,
            consumer_key,
            shared_secret,
            desc,
            wf,
            &settings,
        );
        let duplicate: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_external_tools WHERE identity_hash=$1 AND id IS DISTINCT FROM $2)")
            .bind(&hash).bind(existing.as_ref().map(|e|e.0)).fetch_one(&mut *tx).await?;
        if duplicate && existing.is_none() {
            continue;
        }
        let identity = if duplicate { "duplicate" } else { &hash };
        let tid = if let Some(&(id, _, _)) = existing.as_ref() {
            sqlx::query(
                "UPDATE context_external_tools
                 SET name=$2, description=$3, url=$4, domain=$5, settings=$6,
                     not_selectable=$7, lti_version=$8,
                     developer_key_id=COALESCE($9, developer_key_id),
                     lti_registration_id=COALESCE($10, lti_registration_id),
                     app_id=COALESCE($10, app_id),
                     updated_at=$11, identity_hash=$12, unified_tool_id=COALESCE($13, unified_tool_id), workflow_state=$14, tool_id=$15
                 WHERE id=$1",
            )
            .bind(id)
            .bind(name)
            .bind(desc)
            .bind(url)
            .bind(domain)
            .bind(&settings_yaml)
            .bind(not_sel)
            .bind(lti_version)
            .bind(dk_id)
            .bind(lti_registration_id)
            .bind(state.now)
            .bind(identity)
            .bind(unified_tool_id)
            .bind(wf)
            .bind(t.get("tool_id").and_then(V::as_str))
            .execute(&mut *tx)
            .await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO context_external_tools
                 (context_type, context_id, name, description, url, domain, consumer_key,
                  shared_secret, settings, workflow_state, migration_id, not_selectable,
                  tool_id, lti_version, developer_key_id, lti_registration_id, app_id,
                  root_account_id, created_at, updated_at, identity_hash, unified_tool_id)
                 VALUES ('Course', $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $15, $16, $17, $17, $18, $19)
                 RETURNING id",
            )
            .bind(state.context_id)
            .bind(name)
            .bind(desc)
            .bind(url)
            .bind(domain)
            .bind(consumer_key)
            .bind(shared_secret)
            .bind(&settings_yaml)
            .bind(wf)
            .bind(mig_id)
            .bind(not_sel)
            .bind(t.get("tool_id").and_then(V::as_str))
            .bind(lti_version)
            .bind(dk_id)
            .bind(lti_registration_id)
            .bind(state.root_account_id)
            .bind(state.now)
            .bind(identity)
            .bind(unified_tool_id)
            .fetch_one(&mut *tx)
            .await?
        };
        canvas_db::lti_rows::sync_tool_placements(&mut tx, tid, &placements).await?;
        // Older packages omit the primary control. Save it atomically with the deployment.
        let has_control = data
            .get("lti_context_controls")
            .and_then(V::as_array)
            .is_some_and(|cs| cs.iter().any(|c| c["deployment_migration_id"] == mig_id));
        let primary = if let Some(registration_id) =
            lti_registration_id.filter(|_| lti_version == "1.3" && !has_control)
        {
            let path = calculate_course_control_path(pool, state.context_id).await?;
            Some(save_control(&mut tx, state, tid, registration_id, true, &path, None).await?)
        } else {
            None
        };
        tx.commit().await?;
        // ContextExternalTool schedules the unified id lookup on creation.
        if existing.is_none() && wf != "deleted" {
            use canvas_jobs::ruby;
            let (job, opts) = ruby::update_unified_tool_id(
                "ContextExternalTool",
                tid,
                ruby::shard_id_from_default(state.shard_id),
            );
            ruby::enqueue(&mut *pool.acquire().await?, &job, &opts, state.now)
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
        if let Some(id) = primary {
            state.record_imported("Lti::ContextControl", id);
        }
        if lti_version != "1.3" && (consumer_key == "fake" || shared_secret == "fake") {
            state.warnings.push(format!(
                r#"The security parameters for the external tool "{name}" may need to be set in Course Settings."#
            ));
        }
        state.external_tools.insert(mig_id.to_string(), tid);
        state.record_imported("ContextExternalTool", tid);
    }
    Ok(())
}

async fn calculate_course_control_path(pool: &PgPool, course_id: i64) -> Result<String, JobError> {
    let mut chain = Vec::new();
    let mut cur: Option<i64> = sqlx::query_scalar("SELECT account_id FROM courses WHERE id=$1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?;
    let mut depth = 0;
    while let Some(aid) = cur {
        chain.push(aid);
        depth += 1;
        if depth > 32 {
            break;
        }
        cur = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT parent_account_id FROM accounts WHERE id=$1",
        )
        .bind(aid)
        .fetch_optional(pool)
        .await?
        .flatten();
    }
    chain.reverse();
    let mut path = String::new();
    for aid in chain {
        path.push('a');
        path.push_str(&aid.to_string());
        path.push('.');
    }
    path.push('c');
    path.push_str(&course_id.to_string());
    path.push('.');
    Ok(path)
}

pub(super) async fn import_lti_context_controls(
    pool: &PgPool,
    state: &mut ImportState,
    data: &V,
) -> Result<(), JobError> {
    let Some(controls) = data.get("lti_context_controls").and_then(V::as_array) else {
        return Ok(());
    };
    if controls.is_empty() {
        return Ok(());
    }
    let path = calculate_course_control_path(pool, state.context_id).await?;
    for ctrl in controls {
        let Some(dep_mig_id) = ctrl
            .get("deployment_migration_id")
            .and_then(V::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(available) = ctrl.get("available").and_then(V::as_bool) else {
            continue;
        };
        if !state.import_object("context_external_tools", dep_mig_id)
            && !state.import_object("external_tools", dep_mig_id)
        {
            continue;
        }
        let tool_row: Option<(i64, Option<i64>, Option<i64>)> =
            if let Some(&tid) = state.external_tools.get(dep_mig_id) {
                sqlx::query_as(
                    "SELECT id, lti_registration_id, developer_key_id
                 FROM context_external_tools
                 WHERE id=$1 AND workflow_state<>'deleted'
                 LIMIT 1",
                )
                .bind(tid)
                .fetch_optional(pool)
                .await?
            } else {
                sqlx::query_as(
                    "SELECT id, lti_registration_id, developer_key_id
                 FROM context_external_tools
                 WHERE context_type='Course' AND context_id=$1 AND migration_id=$2
                   AND workflow_state<>'deleted'
                 LIMIT 1",
                )
                .bind(state.context_id)
                .bind(dep_mig_id)
                .fetch_optional(pool)
                .await?
            };
        let Some((deployment_id, tool_reg_id, dk_id)) = tool_row else {
            continue;
        };
        let reg_id = match tool_reg_id {
            Some(rid) => Some(rid),
            None => match dk_id {
                Some(dk) => sqlx::query_scalar::<_, Option<i64>>(
                    "SELECT lti_registration_id FROM developer_keys WHERE id=$1 LIMIT 1",
                )
                .bind(dk)
                .fetch_optional(pool)
                .await?
                .flatten(),
                None => None,
            },
        };
        let Some(registration_id) = reg_id else {
            continue;
        };
        let mut tx = pool.begin().await?;
        save_control(
            &mut tx,
            state,
            deployment_id,
            registration_id,
            available,
            &path,
            Some("Imported from migration"),
        )
        .await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn save_control(
    tx: &mut sqlx::PgConnection,
    state: &ImportState,
    deployment_id: i64,
    registration_id: i64,
    available: bool,
    path: &str,
    comment: Option<&str>,
) -> Result<i64, JobError> {
    let existing: Option<(i64, bool, String)> = sqlx::query_as(
        "SELECT id, available, workflow_state FROM lti_context_controls
             WHERE course_id=$1 AND deployment_id=$2
             LIMIT 1",
    )
    .bind(state.context_id)
    .bind(deployment_id)
    .fetch_optional(&mut *tx)
    .await?;
    let cid = if let Some(&(id, _, _)) = existing.as_ref() {
        sqlx::query(
            "UPDATE lti_context_controls
                 SET available=$2, workflow_state='active', updated_by_id=$3, updated_at=$4
                 WHERE id=$1",
        )
        .bind(id)
        .bind(available)
        .bind(state.user_id)
        .bind(state.now)
        .execute(&mut *tx)
        .await?;
        id
    } else {
        sqlx::query_scalar(
            "INSERT INTO lti_context_controls
                 (course_id, deployment_id, registration_id, app_id, available, workflow_state,
                  created_by_id, updated_by_id, root_account_id, path, created_at, updated_at)
                 VALUES ($1, $2, $3, $3, $4, 'active', $9, $5, $6, $7, $8, $8)
                 RETURNING id",
        )
        .bind(state.context_id)
        .bind(deployment_id)
        .bind(registration_id)
        .bind(available)
        .bind(state.user_id)
        .bind(state.root_account_id)
        .bind(path)
        .bind(state.now)
        .bind(state.user_id.filter(|_| comment.is_none()))
        .fetch_one(&mut *tx)
        .await?
    };

    // RegistrationHistoryEntry.track_bulk_control_changes compares only TRACKED_ATTRIBUTES.
    let tracked = |available: bool, workflow: &str| {
        json!({
            "id": cid, "account_id": null, "course_id": state.context_id,
            "deployment_id": deployment_id, "available": available, "workflow_state": workflow
        })
    };
    let new = tracked(available, "active");
    let (old, changes) = if let Some((_, prev, wf)) = existing {
        let old = tracked(prev, &wf);
        let changes = ["available", "workflow_state"]
            .into_iter()
            .filter(|&k| old[k] != new[k])
            .map(|k| json!(["~", [cid, k], old[k], new[k]]))
            .collect::<Vec<_>>();
        (json!({cid.to_string(): old}), changes)
    } else {
        (json!({}), vec![json!(["+", [cid], new])])
    };
    if let Some(user) = state.user_id.filter(|_| !changes.is_empty()) {
        canvas_db::lti_reg_rows::insert_control_history(
            tx,
            state.root_account_id,
            registration_id,
            Some(registration_id),
            user,
            comment,
            &json!({"context_controls": changes}).to_string(),
            &old.to_string(),
            &json!({cid.to_string(): new}).to_string(),
            state.now,
        )
        .await?;
    }
    Ok(cid)
}
