use super::*;
use canvas_db::groups_collab_store as db;

async fn tags_disabled(env: &Env<'_>, course: i64) -> Result<Option<i64>, JobError> {
    let account: i64 = sqlx::query_scalar("SELECT account_id FROM courses WHERE id=$1")
        .bind(course)
        .fetch_one(env.pool)
        .await?;
    let chain = canvas_db::page_env_store::account_chain_settings(env.pool, account).await?;
    Ok((!canvas_web_core::page::env_helpers::account_inherited_bool(
        &chain,
        "allow_assign_to_differentiation_tags",
        false,
    ))
    .then_some(account))
}

pub(super) async fn group(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let tag = row.file.kind.starts_with("differentiation_tag");
    let category = matches!(row.file.kind, "group_category" | "differentiation_tag_set");
    let (label, key, name) = if tag && category {
        ("differentiation tag set", row.get("tag_set_id"), row.get("set_name"))
    } else if tag {
        ("differentiation tag", row.get("tag_id"), row.get("name"))
    } else if category {
        ("group category", row.get("group_category_id"), row.get("category_name"))
    } else {
        ("group", row.get("group_id"), row.get("name"))
    };
    let status = row.get("status");
    let suffix = if category { "" } else { "." };
    if key.is_empty() {
        return row
            .warning(
                env,
                if category {
                    "No sis_id given for a group category"
                } else {
                    "No group_id given for a group."
                },
            )
            .await;
    }
    if name.is_empty() {
        return row
            .warning(env, format!("No name given for {label} {key}{suffix}"))
            .await;
    }
    if category && status.is_empty() {
        return row
            .warning(env, format!("No status given for group category {key}"))
            .await;
    }
    let allowed: &[&str] = if category {
        &["active", "deleted"]
    } else {
        &["available", "closed", "completed", "deleted"]
    };
    if !allowed.iter().any(|s| status.to_ascii_lowercase().starts_with(s)) {
        let tail = if category { ", skipping" } else { "." };
        return row
            .warning(env, format!("Improper status \"{status}\" for {label} {key}{tail}"))
            .await;
    }
    let deleted = status.eq_ignore_ascii_case("deleted");
    if deleted && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let mut context = match (row.optional("account_id"), row.optional("course_id")) {
        (Some(_), Some(_)) => return row
            .warning(
                env,
                format!(
                    "Only one context is allowed and both course_id and account_id where provided for {label} {key}."
                ),
            )
            .await,
        (Some(id), None) => {
            let Some(account) = db::find_account_by_sis(env.pool, row.root, id).await? else {
                return row
                    .warning(
                        env,
                        if category {
                            format!("Account with id \"{id}\" didn't exist for group category {key}")
                        } else {
                            format!("Account with sis id {id} didn't exist for group {key}.")
                        },
                    )
                    .await;
            };
            Some(("Account".to_owned(), account.id))
        }
        (None, Some(id)) => {
            let Some(course) = db::find_course_by_sis(env.pool, row.root, id).await? else {
                return row
                    .warning(
                        env,
                        if category {
                            format!("Course with id \"{id}\" didn't exist for group category {key}")
                        } else {
                            format!("Course with sis id {id} didn't exist for group {key}.")
                        },
                    )
                    .await;
            };
            Some(("Course".to_owned(), course.id))
        }
        _ => None,
    };
    let now = env.now();
    if tag && category && context.is_none() {
        return row.warning(env, format!("No course_id given for {label} {key}")).await;
    }
    if tag
        && let Some((_, course)) = &context
        && let Some(id) = tags_disabled(env, *course).await?
    {
        return row
            .warning(env, format!("Differentiation Tags are not enabled for Account {id}."))
            .await;
    }
    if category {
        let (kind, ctx) = context.unwrap_or(("Account".into(), row.root));
        let mut tx = env.pool.begin().await?;
        let old: Option<(i64, String, i64, bool)> = sqlx::query_as(
            "SELECT id, context_type,context_id,deleted_at IS NOT NULL FROM group_categories
            WHERE root_account_id=$1 AND sis_source_id=$2 AND non_collaborative=$3 FOR UPDATE",
        )
        .bind(row.root)
        .bind(key)
        .bind(tag)
        .fetch_optional(&mut *tx)
        .await?;
        let (id, before) = if let Some((id, was, parent, inactive)) = old {
            if (was != kind || parent != ctx)
                && sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT FROM groups WHERE group_category_id=$1 AND workflow_state<>'deleted')",
                )
                .bind(id)
                .fetch_one(&mut *tx)
                .await?
            {
                return row
                    .warning(
                        env,
                        format!("Cannot move group category {key} because it has groups in it."),
                    )
                    .await;
            }
            (id, Some(if inactive { "deleted" } else { "active" }))
        } else {
            let saved = db::insert_group_category(
                &mut tx,
                &db::NewGroupCategory {
                    context_type: &kind,
                    context_id: ctx,
                    name,
                    role: None,
                    self_signup: None,
                    self_signup_end_at: None,
                    group_limit: None,
                    auto_leader: None,
                    root_account_id: row.root,
                    sis_source_id: Some(key),
                    non_collaborative: tag,
                    now,
                },
            )
            .await?;
            (saved.id, None)
        };
        sqlx::query("UPDATE group_categories SET name=$2,context_type=$3,context_id=$4,sis_batch_id=$5,updated_at=$6,deleted_at=$7 WHERE id=$1")
            .bind(id).bind(name).bind(kind).bind(ctx).bind(row.batch).bind(now).bind(deleted.then_some(now)).execute(&mut *tx).await?;
        row.change(
            &mut tx,
            "GroupCategory",
            id,
            before,
            if deleted { "deleted" } else { "active" },
            now,
        )
        .await?;
        tx.commit().await?;
        return Ok(true);
    }
    let mut category_id = None;
    if let Some(code) = row.optional(if tag { "tag_set_id" } else { "group_category_id" }) {
        let cat = db::find_active_group_category_by_sis(env.pool, row.root, code).await?;
        let Some(cat) = cat.filter(|c| {
            c.non_collaborative == tag
                && context
                    .as_ref()
                    .is_none_or(|(k, id)| Some(*id) == c.context_id && Some(k.as_str()) == c.context_type.as_deref())
        }) else {
            let scope = if row.optional("course_id").is_some() {
                format!(" in course {}", row.get("course_id"))
            } else if row.optional("account_id").is_some() {
                format!(" in account {}", row.get("account_id"))
            } else {
                String::new()
            };
            return row
                .warning(
                    env,
                    format!("Group Category {code} didn't exist{scope} for group {key}."),
                )
                .await;
        };
        category_id = Some(cat.id);
        context = cat.context_type.zip(cat.context_id);
    }
    let mut tx = env.pool.begin().await?;
    let old:Option<(i64,String,i64,String,Option<String>)>=sqlx::query_as(
        "SELECT id,context_type,context_id,workflow_state,stuck_sis_fields FROM groups WHERE root_account_id=$1 AND sis_source_id=$2 AND non_collaborative=$3 FOR UPDATE")
        .bind(row.root).bind(key).bind(tag).fetch_optional(&mut *tx).await?;
    let (kind, ctx) = context
        .or_else(|| old.as_ref().map(|g| (g.1.clone(), g.2)))
        .unwrap_or(("Account".into(), row.root));
    if tag && kind != "Course" {
        return row.warning(env,format!("No tag_set_id or course_id given for differentiation tag {key}. At least one is required for new tags.")).await;
    }
    if tag && let Some(id) = tags_disabled(env, ctx).await? {
        return row
            .warning(env, format!("Differentiation Tags are not enabled for Account {id}."))
            .await;
    }
    if tag && category_id.is_none() {
        category_id = Some(
            db::insert_group_category(
                &mut tx,
                &db::NewGroupCategory {
                    context_type: &kind,
                    context_id: ctx,
                    name,
                    role: None,
                    self_signup: None,
                    self_signup_end_at: None,
                    group_limit: None,
                    auto_leader: None,
                    root_account_id: row.root,
                    sis_source_id: None,
                    non_collaborative: true,
                    now,
                },
            )
            .await?
            .id,
        );
    }
    let account = if kind == "Course" {
        sqlx::query_scalar("SELECT account_id FROM courses WHERE id=$1")
            .bind(ctx)
            .fetch_one(&mut *tx)
            .await?
    } else {
        ctx
    };
    let (id, before, stuck) = if let Some((id, was, parent, state, fields)) = old {
        if (kind != was || ctx != parent)
            && (kind == "Course" || was == "Course")
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT FROM group_memberships WHERE group_id=$1 AND workflow_state<>'deleted')",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?
        {
            return row
                .warning(
                    env,
                    format!("Cannot move group {key} because it has group_memberships."),
                )
                .await;
        }
        (id, Some(state), fields)
    } else {
        let saved = db::insert_group(
            &mut tx,
            &db::NewGroup {
                name,
                description: None,
                context_type: &kind,
                context_id: ctx,
                account_id: account,
                root_account_id: row.root,
                group_category_id: category_id,
                join_level: "invitation_only",
                is_public: false,
                max_membership: None,
                storage_quota: None,
                sis_source_id: Some(key),
                non_collaborative: tag,
                uuid: &file_store::generate_uuid(),
                now,
            },
        )
        .await?;
        (saved.id, None, None)
    };
    let state = if deleted { "deleted" } else { "available" };
    let change_name =
        row.enabled("override_sis_stickiness") || !stuck.as_deref().unwrap_or_default().split(',').any(|k| k == "name");
    let fields = if row.enabled("clear_sis_stickiness") {
        None
    } else if row.enabled("add_sis_stickiness") {
        Some("name")
    } else {
        stuck.as_deref()
    };
    sqlx::query("UPDATE groups SET name=CASE WHEN $2 THEN $3 ELSE name END,context_type=$4,context_id=$5,account_id=$6,
        group_category_id=coalesce($7,group_category_id),workflow_state=$8,stuck_sis_fields=$9,sis_batch_id=$10,updated_at=$11 WHERE id=$1")
        .bind(id).bind(change_name).bind(name).bind(&kind).bind(ctx).bind(account).bind(category_id).bind(state).bind(fields).bind(row.batch).bind(now).execute(&mut *tx).await?;
    row.change(&mut tx, "Group", id, before.as_deref(), state, now).await?;
    if deleted {
        sqlx::query(
            "INSERT INTO sis_batch_roll_back_data (sis_batch_id,context_type,context_id,previous_workflow_state,
            updated_workflow_state,batch_mode_delete,workflow_state,created_at,updated_at)
            SELECT $1,'GroupMembership',id,workflow_state,'deleted',false,'active',$3,$3 FROM group_memberships
            WHERE group_id=$2 AND workflow_state<>'deleted'",
        )
        .bind(row.batch)
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub(super) async fn membership(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let tag = row.file.kind == "differentiation_tag_membership";
    let key = row.get(if tag { "tag_id" } else { "group_id" });
    let user_key = row.get("user_id");
    let status = row.get("status");
    if key.is_empty() {
        return row.warning(env, "No group_id given for a group user").await;
    }
    if user_key.is_empty() {
        return row.warning(env, "No user_id given for a group user").await;
    }
    let state = if status.to_lowercase().starts_with("accepted") {
        "accepted"
    } else if status.to_lowercase().starts_with("deleted") {
        "deleted"
    } else {
        return row
            .warning(env, format!("Improper status \"{status}\" for a group user"))
            .await;
    };
    if state == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let Some(user) = db::find_user_id_by_sis(env.pool, row.root, user_key).await? else {
        return row
            .warning(env, format!("User {user_key} didn't exist for group user"))
            .await;
    };
    let group:Option<(i64,String,i64)>=sqlx::query_as("SELECT id,context_type,context_id FROM groups WHERE root_account_id=$1 AND sis_source_id=$2 AND non_collaborative=$3")
        .bind(row.root).bind(key).bind(tag).fetch_optional(env.pool).await?;
    let Some((id, kind, ctx)) = group else {
        return row
            .warning(env, format!("Group {key} didn't exist for group user"))
            .await;
    };
    if tag && let Some(id) = tags_disabled(env, ctx).await? {
        return row
            .warning(env, format!("Differentiation Tags are not enabled for Account {id}."))
            .await;
    }
    if kind=="Course" && !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM enrollments WHERE course_id=$1 AND user_id=$2 AND type<>'StudentViewEnrollment' AND workflow_state<>'deleted')")
        .bind(ctx).bind(user).fetch_one(env.pool).await?{
        return row.warning(env,format!("User {user_key} doesn't have an enrollment in the course of group {key}.")).await;
    }
    let now = env.now();
    let mut tx = env.pool.begin().await?;
    let previous:Option<(i64,String)>=sqlx::query_as("SELECT id,workflow_state FROM group_memberships WHERE group_id=$1 AND user_id=$2 ORDER BY workflow_state='accepted' DESC LIMIT 1 FOR UPDATE")
        .bind(id).bind(user).fetch_optional(&mut *tx).await?;
    let (membership, before) = if let Some((mid, was)) = previous {
        sqlx::query("UPDATE group_memberships SET workflow_state=$2,sis_batch_id=$3,updated_at=$4 WHERE id=$1")
            .bind(mid)
            .bind(state)
            .bind(row.batch)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        (mid, Some(was))
    } else {
        let mid=sqlx::query_scalar("INSERT INTO group_memberships(group_id,user_id,workflow_state,sis_batch_id,root_account_id,uuid,created_at,updated_at)
            VALUES($1,$2,$3,$4,$5,$6,$7,$7) RETURNING id").bind(id).bind(user).bind(state).bind(row.batch).bind(row.root).bind(file_store::generate_uuid()).bind(now).fetch_one(&mut *tx).await?;
        (mid, None)
    };
    row.change(&mut tx, "GroupMembership", membership, before.as_deref(), state, now)
        .await?;
    tx.commit().await?;
    Ok(true)
}
