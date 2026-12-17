use super::*;

pub(super) async fn feature_enabled(env: &Env<'_>, root: i64, feature: &str) -> Result<bool, JobError> {
    let ctrl = super::control_pool(env);
    let flags = canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        local: env.local,
        site_admin_id: canvas_db::accounts::special(&ctrl, "site_admin")
            .await?
            .map(|a| a.id),
        domain_root_account_id: Some(root),
    };
    let target = canvas_db::feature_flags::ContextRef::Account(root);
    let Some(account) = canvas_flags::Target::load(&flags, target).await? else {
        return Ok(false);
    };
    Ok(flags.feature_enabled(&account, feature).await?)
}

pub(super) async fn enabled(env: &Env<'_>, root: i64) -> Result<bool, JobError> {
    feature_enabled(env, root, "institutional_tags").await
}

pub(super) async fn apply(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let category = row.file.kind == "institutional_tag_category";
    let association = row.file.kind == "institutional_tag_association";
    let key = row.get(if category {
        "category_id"
    } else {
        "institutional_tag_id"
    });
    let user = row.get("user_id");
    let label = if category {
        format!("institutional tag category {key}")
    } else if association {
        format!("institutional tag association (tag: {key}, user: {user})")
    } else {
        format!("institutional tag {key}")
    };
    if key.is_empty() {
        let message = if category {
            "No category_id given for an institutional tag category"
        } else if association {
            "No institutional_tag_id given for an institutional tag association"
        } else {
            "No institutional_tag_id given for an institutional tag"
        };
        return row.warning(env, message).await;
    }
    if association && user.is_empty() {
        return row
            .warning(
                env,
                format!("No user_id given for institutional tag association with tag {key}"),
            )
            .await;
    }
    let fields: &[&str] = if category {
        &["name", "status"]
    } else if association {
        &["status"]
    } else {
        &["category_id", "name", "description", "status"]
    };
    for field in fields {
        if row.optional(field).is_none() {
            return row.warning(env, format!("No {field} given for {label}")).await;
        }
    }
    let status = row.get("status").to_lowercase();
    let state = if status.starts_with("active") {
        "active"
    } else if status.starts_with("deleted") {
        "deleted"
    } else {
        return row
            .warning(env, format!("Improper status \"{}\" for {label}", row.get("status")))
            .await;
    };
    if state == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let now = env.now();
    let mut tx = env.pool.begin().await?;
    let (kind, table, id, previous) = if association {
        let Some(uid) = canvas_db::groups_collab_store::find_user_id_by_sis(env.pool, row.root, user).await? else {
            return row
                .warning(
                    env,
                    format!(
                        "User with sis_user_id \"{user}\" didn't exist for institutional tag association with tag {key}"
                    ),
                )
                .await;
        };
        let Some(tag) = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM institutional_tags WHERE root_account_id=$1 AND sis_source_id=$2",
        )
        .bind(row.root)
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return row
                .warning(env, format!("Institutional tag with id \"{key}\" didn't exist"))
                .await;
        };
        let old:Option<(i64,String)>=sqlx::query_as("SELECT id,workflow_state FROM institutional_tag_associations WHERE institutional_tag_id=$1 AND user_id=$2 FOR UPDATE")
            .bind(tag).bind(uid).fetch_optional(&mut *tx).await?;
        let (id, previous) = if let Some((id, old)) = old {
            (id, Some(old))
        } else {
            let id=sqlx::query_scalar("INSERT INTO institutional_tag_associations(root_account_id,institutional_tag_id,user_id,workflow_state,sis_batch_id,created_at,updated_at)
                VALUES($1,$2,$3,$4,$5,$6,$6) RETURNING id").bind(row.root).bind(tag).bind(uid).bind(state).bind(row.batch).bind(now).fetch_one(&mut *tx).await?;
            (id, None)
        };
        (
            "InstitutionalTagAssociation",
            "institutional_tag_associations",
            id,
            previous,
        )
    } else {
        let (kind, table, parent, parent_id) = if category {
            (
                "InstitutionalTagCategory",
                "institutional_tag_categories",
                "account_id",
                row.root,
            )
        } else {
            let code = row.get("category_id");
            let Some(id) = sqlx::query_scalar::<_, i64>(
                "SELECT id FROM institutional_tag_categories WHERE root_account_id=$1 AND sis_source_id=$2",
            )
            .bind(row.root)
            .bind(code)
            .fetch_optional(&mut *tx)
            .await?
            else {
                return row
                    .warning(
                        env,
                        format!("Category with id \"{code}\" didn't exist for institutional tag {key}"),
                    )
                    .await;
            };
            ("InstitutionalTag", "institutional_tags", "category_id", id)
        };
        let old: Option<(i64, String)> = sqlx::query_as(&format!(
            "SELECT id,workflow_state FROM {table} WHERE root_account_id=$1 AND sis_source_id=$2 FOR UPDATE"
        ))
        .bind(row.root)
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
        let (id, previous) = if let Some((id, old)) = old {
            sqlx::query(&format!("UPDATE {table} SET name=$2,description=$3 WHERE id=$1"))
                .bind(id)
                .bind(row.get("name"))
                .bind(row.optional("description"))
                .execute(&mut *tx)
                .await?;
            (id, Some(old))
        } else {
            let id=sqlx::query_scalar(&format!("INSERT INTO {table}(root_account_id,{parent},sis_source_id,workflow_state,sis_batch_id,created_at,updated_at,name,description,stuck_sis_fields)
                VALUES($1,$2,$3,$4,$5,$6,$6,$7,$8,'description,name') RETURNING id")).bind(row.root).bind(parent_id).bind(key).bind(state).bind(row.batch).bind(now)
                .bind(row.get("name")).bind(row.optional("description")).fetch_one(&mut *tx).await?;
            (id, None)
        };
        (kind, table, id, previous)
    };
    sqlx::query(&format!(
        "UPDATE {table} SET workflow_state=$2,sis_batch_id=$3,updated_at=$4 WHERE id=$1"
    ))
    .bind(id)
    .bind(state)
    .bind(row.batch)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    row.change(&mut tx, kind, id, previous.as_deref(), state, now).await?;
    if !association && state == "deleted" {
        let ids = if category {
            sqlx::query_scalar("UPDATE institutional_tags SET workflow_state='deleted',updated_at=$2 WHERE category_id=$1 AND workflow_state='active' RETURNING id")
            .bind(id).bind(now).fetch_all(&mut *tx).await?
        } else {
            vec![id]
        };
        sqlx::query("UPDATE institutional_tag_associations SET workflow_state='deleted',updated_at=$2 WHERE institutional_tag_id=ANY($1) AND workflow_state='active'")
            .bind(ids).bind(now).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(true)
}
