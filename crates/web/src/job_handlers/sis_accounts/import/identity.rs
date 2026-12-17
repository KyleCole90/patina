//! SIS user, login, admin and observer rows are scoped by the importing root.
use super::*;
use canvas_db::{accounts_roles_rows as roles, auth_rows as auth, groups_collab_store as groups};
use canvas_web_core::routes::auth::crypto;

async fn remove_access(
    tx: &mut sqlx::PgConnection,
    row: &Row<'_>,
    user: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), JobError> {
    let other: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM pseudonyms WHERE user_id=$1 AND account_id=$2
        AND workflow_state='active' AND sis_user_id IS DISTINCT FROM $3)",
    )
    .bind(user)
    .bind(row.root)
    .bind(row.get("user_id"))
    .fetch_one(&mut *tx)
    .await?;
    if other {
        return Ok(());
    }
    for (kind,table,filter) in [
        ("Enrollment","enrollments","(user_id=$1 OR (associated_user_id=$1 AND type='ObserverEnrollment' AND user_id IN
         (SELECT observer_id FROM user_observers WHERE user_id=$1 AND root_account_id=$2 AND workflow_state='active'))) AND workflow_state='active'"),
        ("GroupMembership","group_memberships","user_id=$1 AND workflow_state='accepted'"),
        ("AccountUser","account_users","user_id=$1 AND workflow_state='active'")] {
        let rows:Vec<(i64,String)>=sqlx::query_as(&format!("SELECT id,workflow_state FROM {table} WHERE root_account_id=$2 AND {filter} ORDER BY id FOR UPDATE"))
            .bind(user).bind(row.root).fetch_all(&mut *tx).await?;
        if rows.is_empty(){continue;}
        let ids:Vec<_>=rows.iter().map(|r|r.0).collect();
        for (id,state) in rows {row.change(tx,kind,id,Some(&state),"deleted",now).await?;}
        sqlx::query(&format!("UPDATE {table} SET workflow_state='deleted',updated_at=$2 WHERE id=ANY($1)"))
            .bind(&ids).bind(now).execute(&mut *tx).await?;
        if kind=="Enrollment"{
            sqlx::query("UPDATE enrollment_states SET state='deleted',state_is_current=true,updated_at=$2 WHERE enrollment_id=ANY($1)")
                .bind(&ids).bind(now).execute(&mut *tx).await?;
        }else if kind=="GroupMembership"{
            sqlx::query("UPDATE groups SET leader_id=NULL WHERE root_account_id=$1 AND leader_id=$2").bind(row.root).bind(user).execute(&mut *tx).await?;
        }
    }
    Ok(())
}

async fn channel(
    tx: &mut sqlx::PgConnection,
    row: &Row<'_>,
    user: i64,
    login: i64,
    path: &str,
    state: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), JobError> {
    let old: Option<(i64, String)> = sqlx::query_as(
        "SELECT id,workflow_state FROM communication_channels WHERE user_id=$1
        AND path_type='email' AND lower(path)=lower($2) ORDER BY workflow_state='active' DESC,id LIMIT 1 FOR UPDATE",
    )
    .bind(user)
    .bind(path)
    .fetch_optional(&mut *tx)
    .await?;
    let target = if state == "deleted" { "retired" } else { "active" };
    let (id, before) = if let Some((id, was)) = old {
        sqlx::query(
            "UPDATE communication_channels SET workflow_state=$2,pseudonym_id=$3,path=$4,updated_at=$5 WHERE id=$1",
        )
        .bind(id)
        .bind(target)
        .bind(login)
        .bind(path)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        (id, Some(was))
    } else {
        let id=sqlx::query_scalar("INSERT INTO communication_channels(user_id,pseudonym_id,path,path_type,workflow_state,
            position,confirmation_code,bounce_count,confirmation_sent_count,created_at,updated_at,root_account_ids)
            VALUES($1,$2,$3,'email',$4,(SELECT coalesce(max(position),0)+1 FROM communication_channels WHERE user_id=$1),
            $5,0,0,$6,$6,(SELECT root_account_ids FROM users WHERE id=$1)) RETURNING id")
            .bind(user).bind(login).bind(path).bind(target).bind(crypto::friendly_token(25)).bind(now).fetch_one(&mut *tx).await?;
        (id, None)
    };
    row.change(tx, "CommunicationChannel", id, before.as_deref(), target, now)
        .await?;
    sqlx::query("UPDATE pseudonyms SET sis_communication_channel_id=$2,communication_channel_id=$2 WHERE id=$1")
        .bind(login)
        .bind(id)
        .execute(tx)
        .await?;
    Ok(())
}

pub(super) async fn user(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let login_only = row.file.kind == "login";
    let key = row.get("user_id");
    let login = row.get("login_id");
    let status = if login_only {
        "active".to_string()
    } else {
        row.get("status").to_lowercase()
    };
    if key.is_empty() {
        return row.warning(env, "No user_id given for a user").await;
    }
    if login.is_empty() {
        return row.warning(env, format!("No login_id given for user {key}")).await;
    }
    if status.is_empty() {
        return row.warning(env, format!("No status given for user {key}")).await;
    }
    if !matches!(status.as_str(), "active" | "suspended" | "deleted") {
        return row.warning(env, format!("Improper status for user {key}")).await;
    }
    if row.enabled("skip_deletes") && status == "deleted" {
        return Ok(false);
    }
    let Ok(normalized) = crypto::normalize_unique_id(login) else {
        return row.warning(env, format!("Invalid login_id for user {key}")).await;
    };
    let provider = if let Some(code) = row.optional("authentication_provider_id") {
        let provider = match code.parse() {
            Ok(id) => auth::find_active_auth_provider_by_id(env.pool, row.root, id).await?,
            Err(_) => auth::find_active_auth_provider_by_type(env.pool, row.root, code).await?,
        };
        let Some(provider) = provider else {
            return row
                .warning(
                    env,
                    format!("unrecognized authentication provider {code} for {key}, skipping"),
                )
                .await;
        };
        Some(provider.id)
    } else {
        None
    };
    let found:Vec<(i64,i64,Option<String>,String,String,Option<String>,bool)>=sqlx::query_as(
        "SELECT id,user_id,sis_user_id,workflow_state,unique_id,stuck_sis_fields,coalesce(password_auto_generated,false) FROM pseudonyms
         WHERE account_id=$1 AND (sis_user_id=$2 OR (unique_id_normalized=$3 AND workflow_state<>'deleted'))
         ORDER BY (sis_user_id=$2) DESC NULLS LAST,id")
        .bind(row.root).bind(key).bind(&normalized).fetch_all(env.pool).await?;
    if login_only && !found.is_empty() {
        return row
            .warning(
                env,
                format!("An existing Canvas user with the SIS ID {key} or login of {login} already exists, skipping"),
            )
            .await;
    }
    if let Some((_, _, Some(other), _, _, _, _)) = found.last()
        && other != key
        && (found.len() > 1 || !row.enabled("update_sis_id_if_login_claimed"))
    {
        return row.warning(env,format!("An existing Canvas user with the SIS ID {other} has already claimed {key}'s user_id requested login information, skipping")).await;
    }
    if found.len() > 1 {
        return row.warning(env,format!("An existing Canvas user with the Canvas ID {} has already claimed {key}'s user_id requested login information, skipping",found[1].1)).await;
    }
    let existing = if login_only {
        let sis = row.optional("existing_user_id");
        let integration = row.optional("existing_integration_id");
        let canvas = row.optional("existing_canvas_user_id");
        if sis.is_none() && integration.is_none() && canvas.is_none() {
            return row
                .warning(env, format!("No existing user provided for login with SIS ID {key}"))
                .await;
        }
        if row.optional("root_account").is_some() {
            return Ok(false);
        }
        let uid:Option<i64>=sqlx::query_scalar("SELECT user_id FROM pseudonyms WHERE account_id=$1 AND workflow_state='active'
            AND ($2::text IS NULL OR sis_user_id=$2) AND ($3::text IS NULL OR integration_id=$3) AND ($4::text IS NULL OR user_id::text=$4) LIMIT 1")
            .bind(row.root).bind(sis).bind(integration).bind(canvas).fetch_optional(env.pool).await?;
        if uid.is_none() {
            return row
                .warning(
                    env,
                    format!("Could not find the existing user for login with SIS ID {key}, skipping"),
                )
                .await;
        }
        uid
    } else {
        found.first().map(|v| v.1)
    };
    let now = env.now();
    let mut tx = env.pool.begin().await?;
    let first = row.get("first_name");
    let last = row.get("last_name");
    let joined = format!("{first} {last}");
    let full = row
        .optional("full_name")
        .or_else(|| (!joined.trim().is_empty()).then_some(joined.trim()));
    let name = full
        .or(row.optional("sortable_name"))
        .or(row.optional("short_name"))
        .unwrap_or(login);
    let sortable = if let Some(sort) = row.optional("sortable_name") {
        sort.to_owned()
    } else if row.optional("full_name").is_none() && !joined.trim().is_empty() {
        format!("{last}, {first}").trim_matches([',', ' ']).to_owned()
    } else {
        canvas_serializers::user::last_name_first(Some(name), None, true)
    };
    let user = if let Some(user) = existing {
        if status == "deleted" {
            if sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM sis_batches WHERE id=$1 AND user_id=$2)")
                .bind(row.batch)
                .bind(user)
                .fetch_one(&mut *tx)
                .await?
            {
                return row.warning(env, format!("Can't remove yourself user_id '{key}'")).await;
            }
            if found.first().is_some_and(|p| p.3 == "deleted") {
                return Ok(false);
            }
            remove_access(&mut tx, row, user, now).await?;
        }
        if !login_only {
            sqlx::query("UPDATE users SET
                name=CASE WHEN $2 OR NOT ('name'=ANY(string_to_array(coalesce(stuck_sis_fields,''),','))) THEN coalesce($3,name) ELSE name END,
                sortable_name=CASE WHEN $2 OR NOT ('sortable_name'=ANY(string_to_array(coalesce(stuck_sis_fields,''),','))) THEN coalesce($4,sortable_name) ELSE sortable_name END,
                short_name=CASE WHEN $2 OR NOT ('short_name'=ANY(string_to_array(coalesce(stuck_sis_fields,''),','))) THEN coalesce($5,short_name) ELSE short_name END,
                workflow_state=CASE WHEN workflow_state='pre_registered' THEN workflow_state ELSE 'registered' END,updated_at=$6 WHERE id=$1")
                .bind(user).bind(row.enabled("override_sis_stickiness")).bind(full)
                .bind((full.is_some()||row.optional("sortable_name").is_some()).then_some(&sortable))
                .bind(row.optional("short_name")).bind(now).execute(&mut *tx).await?;
        }
        user
    } else {
        sqlx::query_scalar("INSERT INTO users(name,short_name,sortable_name,workflow_state,uuid,lti_id,root_account_ids,created_at,updated_at)
            VALUES($1,$2,$3,$4,$5,$6,'{}',$7,$7) RETURNING id")
            .bind(name).bind(row.optional("short_name")).bind(&sortable)
            .bind(if row.optional("canvas_password_notification").is_some() && row.optional("email").is_some() && row.get("authentication_provider_id")=="canvas"{"pre_registered"}else{"registered"})
            .bind(file_store::generate_uuid()).bind(file_store::generate_uuid_v4_like()).bind(now).fetch_one(&mut *tx).await?
    };
    let (id, previous, target) = if let Some((id, _, _, was, _, fields, auto)) = found.first() {
        let stuck = |k| {
            !row.enabled("override_sis_stickiness") && fields.as_deref().unwrap_or_default().split(',').any(|s| s == k)
        };
        let target = if stuck("workflow_state") {
            was.as_str()
        } else {
            status.as_str()
        };
        sqlx::query("UPDATE pseudonyms SET unique_id=coalesce($2,unique_id),unique_id_normalized=coalesce($3,unique_id_normalized),
            sis_user_id=$4,integration_id=coalesce($5,integration_id),workflow_state=$6,authentication_provider_id=$7,updated_at=$8 WHERE id=$1")
            .bind(id).bind((!stuck("unique_id")).then_some(login)).bind((!stuck("unique_id")).then_some(&normalized))
            .bind(key).bind(row.optional("integration_id")).bind(target).bind(provider).bind(now).execute(&mut *tx).await?;
        if *auto && let Some(password) = row.optional("password") {
            let salt = crypto::friendly_token(20);
            sqlx::query("UPDATE pseudonyms SET crypted_password=$2,password_salt=$3,persistence_token=$4 WHERE id=$1")
                .bind(id)
                .bind(crypto::scrypt_encrypt(password, &salt))
                .bind(salt)
                .bind(crypto::authlogic_hex_token())
                .execute(&mut *tx)
                .await?;
        }
        (*id, Some(was.as_str()), target)
    } else {
        let salt = crypto::friendly_token(20);
        let random = crypto::random_hex(64);
        let crypted = crypto::scrypt_encrypt(row.optional("password").unwrap_or(&random), &salt);
        let id = auth::insert_pseudonym_on(
            &mut tx,
            &auth::NewPseudonym {
                user_id: user,
                account_id: row.root,
                workflow_state: &status,
                unique_id: login,
                unique_id_normalized: &normalized,
                crypted_password: &crypted,
                password_salt: &salt,
                persistence_token: &crypto::authlogic_hex_token(),
                single_access_token: &crypto::friendly_token(20),
                perishable_token: &crypto::friendly_token(20),
                password_auto_generated: Some(true),
                sis_user_id: Some(key),
                integration_id: row.optional("integration_id"),
                authentication_provider_id: provider,
                declared_user_type: row.optional("declared_user_type"),
                now,
            },
        )
        .await?;
        (id, None, status.as_str())
    };
    sqlx::query("UPDATE pseudonyms SET sis_batch_id=$2,deleted_at=$3,sis_ssha=coalesce($4,sis_ssha),
        stuck_sis_fields=CASE WHEN $5 THEN NULL WHEN $6 THEN 'unique_id,workflow_state' ELSE stuck_sis_fields END WHERE id=$1")
        .bind(id).bind(row.batch).bind((target=="deleted").then_some(now)).bind(row.optional("ssha_password"))
        .bind(row.enabled("clear_sis_stickiness") || (previous.is_none() && !row.enabled("add_sis_stickiness"))).bind(row.enabled("add_sis_stickiness"))
        .execute(&mut *tx).await?;
    row.change(&mut tx, "Pseudonym", id, previous, target, now).await?;
    if let Some(path) = row.optional("email") {
        if canvas_web_core::routes::users::email_address_valid(path) {
            channel(&mut tx, row, user, id, path, target, now).await?;
        } else {
            row.warning(
                env,
                format!("The email address associated with user '{key}' is invalid (email: '{path}')"),
            )
            .await?;
        }
    }
    let gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, user, false, now).await?;
    tx.commit().await?;
    if gained > 0 {
        use canvas_web_core::routes::users::merge;
        merge::enqueue_at(env.pool, now, merge::root_ids_job(user), 5)
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    Ok(true)
}

pub(super) async fn admin(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let key = row.get("user_id");
    let state = row.get("status").to_lowercase();
    if key.is_empty() {
        return row.warning(env, "No user_id given for admin").await;
    }
    if state.is_empty() {
        return row.warning(env, "No status given for admin").await;
    }
    if row.optional("role_id").is_none() && row.optional("role").is_none() {
        return row.warning(env, "No role_id or role given for admin").await;
    }
    if !matches!(state.as_str(), "active" | "deleted") {
        return row
            .warning(env, format!("Invalid status {} for admin", row.get("status")))
            .await;
    }
    if state == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let account = if let Some(key) = row.optional("account_id") {
        let Some(a) = groups::find_account_by_sis(env.pool, row.root, key).await? else {
            return row.warning(env, "Invalid account_id given for admin").await;
        };
        a.id
    } else {
        row.root
    };
    let chain: Vec<_> = canvas_db::accounts_rows::account_chain(env.pool, account)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let mut available = roles::built_in_roles(env.pool, row.root).await?;
    available.extend(roles::custom_roles_in_accounts(env.pool, &chain, &["active"]).await?);
    available.retain(|r| r.is_account_role());
    let Some(role) = available
        .iter()
        .find(|r| Some(r.id) == row.get("role_id").parse().ok())
        .or_else(|| available.iter().find(|r| r.name == row.get("role")))
    else {
        let field = if row.optional("role").is_some() {
            "role"
        } else {
            "role_id"
        };
        return row
            .warning(env, format!("Invalid {field} '{}' for admin", row.get(field)))
            .await;
    };
    let Some(user) = groups::find_user_id_by_sis(env.pool, row.root, key).await? else {
        return row
            .warning(env, format!("Invalid or unknown user_id '{key}' for admin"))
            .await;
    };
    if state == "deleted"
        && account == row.root
        && sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM sis_batches WHERE id=$1 AND user_id=$2)")
            .bind(row.batch)
            .bind(user)
            .fetch_one(env.pool)
            .await?
    {
        return row.warning(env, format!("Can't remove yourself user_id '{key}'")).await;
    }
    let mut tx = env.pool.begin().await?;
    let now = env.now();
    let old: Option<(i64, String)> = sqlx::query_as(
        "SELECT id,workflow_state FROM account_users WHERE account_id=$1 AND user_id=$2 AND role_id=$3
        AND ($4='active' OR sis_batch_id IS NOT NULL) ORDER BY id LIMIT 1 FOR UPDATE",
    )
    .bind(account)
    .bind(user)
    .bind(role.id)
    .bind(&state)
    .fetch_optional(&mut *tx)
    .await?;
    let id = if let Some((id, _)) = &old {
        sqlx::query("UPDATE account_users SET workflow_state=$2,sis_batch_id=$3,updated_at=$4 WHERE id=$1")
            .bind(id)
            .bind(&state)
            .bind(row.batch)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        *id
    } else if state == "deleted" {
        return Ok(true);
    } else {
        sqlx::query_scalar("INSERT INTO account_users(account_id,root_account_id,user_id,role_id,workflow_state,sis_batch_id,created_at,updated_at)
            VALUES($1,$2,$3,$4,'active',$5,$6,$6) RETURNING id")
            .bind(account).bind(row.root).bind(user).bind(role.id).bind(row.batch).bind(now).fetch_one(&mut *tx).await?
    };
    row.change(
        &mut tx,
        "AccountUser",
        id,
        old.as_ref().map(|r| r.1.as_str()),
        &state,
        now,
    )
    .await?;
    let gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, user, false, now).await?;
    tx.commit().await?;
    if gained > 0 {
        use canvas_web_core::routes::users::merge;
        merge::enqueue_at(env.pool, now, merge::root_ids_job(user), 5)
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    Ok(true)
}

pub(super) async fn observer(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let o = row.get("observer_id");
    let s = row.get("student_id");
    let status = row.get("status").to_lowercase();
    if o.is_empty() {
        return row.warning(env, "No observer_id given for a user observer").await;
    }
    if s.is_empty() {
        return row.warning(env, "No user_id given for a user observer").await;
    }
    if !matches!(status.as_str(), "active" | "deleted") {
        return row
            .warning(
                env,
                format!("Improper status \"{}\" for a user_observer", row.get("status")),
            )
            .await;
    }
    if status == "deleted" && row.enabled("skip_deletes") {
        return Ok(false);
    }
    let Some(observer) = groups::find_user_id_by_sis(env.pool, row.root, o).await? else {
        return row
            .warning(env, format!("An observer referenced a non-existent user {o}"))
            .await;
    };
    let Some(student) = groups::find_user_id_by_sis(env.pool, row.root, s).await? else {
        return row
            .warning(env, format!("A student referenced a non-existent user {s}"))
            .await;
    };
    if observer == student {
        return row.warning(env, format!("Can't observe yourself user {s}")).await;
    }
    let now = env.now();
    if status == "active" {
        canvas_db::users_rows::create_or_restore_observation_link(env.pool, student, observer, row.root, now).await?;
    }
    let mut tx = env.pool.begin().await?;
    if sqlx::query("UPDATE user_observers SET sis_batch_id=$4,workflow_state=$5,updated_at=CASE WHEN $5='deleted' THEN $6 ELSE updated_at END
        WHERE root_account_id=$1 AND user_id=$2 AND observer_id=$3")
        .bind(row.root).bind(student).bind(observer).bind(row.batch).bind(&status).bind(now).execute(&mut *tx).await?.rows_affected()==0{
        return row.warning(env,format!("Can't delete a non-existent observer for observer: {o}, student: {s}")).await;
    }
    if status == "active" {
        use canvas_db::enrollments_store as store;
        use canvas_web_core::routes::enrollments::callbacks;
        let ids:Vec<(i64,i64)>=sqlx::query_as("SELECT course_id,id FROM enrollments WHERE root_account_id=$1 AND user_id=$2 AND type='StudentEnrollment' AND workflow_state IN ('active','invited') ORDER BY id")
            .bind(row.root).bind(student).fetch_all(&mut *tx).await?;
        for (course, id) in ids {
            let Some(e) = store::enrollment_in_course(env.pool, course, id).await? else {
                continue;
            };
            let Some(course) = store::course_by_id(env.pool, course).await? else {
                continue;
            };
            let Some(section) = store::section_by_id(env.pool, e.course_section_id).await? else {
                continue;
            };
            let term = store::term_by_id(env.pool, row.root, course.enrollment_term_id).await?;
            let overrides = store::term_overrides(env.pool, &[course.enrollment_term_id]).await?;
            let mut linked = callbacks::plan_linked(
                env.pool,
                &course,
                &e,
                None,
                &e.workflow_state,
                &section,
                term.as_ref(),
                &overrides,
                now,
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
            linked.retain(|l| l.observer_id == observer);
            callbacks::write_linked(&mut tx, &e, &e.workflow_state, &linked, now).await?;
        }
    } else {
        let ids:Vec<i64>=sqlx::query_scalar("SELECT id FROM enrollments WHERE root_account_id=$1 AND user_id=$2 AND associated_user_id=$3 AND type='ObserverEnrollment' AND workflow_state<>'deleted'")
            .bind(row.root).bind(observer).bind(student).fetch_all(&mut *tx).await?;
        if !ids.is_empty() {
            crate::job_handlers::courses::sections::destroy_batch(
                env,
                canvas_db::default_shard_id(env.pool).await?,
                &ids,
            )
            .await?;
        }
    }
    canvas_db::courses_rows::sync_user_account_associations(&mut tx, observer, false, now).await?;
    tx.commit().await?;
    Ok(true)
}

pub(super) async fn change_id(env: &Env<'_>, row: &Row<'_>) -> Result<bool, JobError> {
    let kind = row.get("type").to_lowercase();
    if kind.is_empty() {
        return row.warning(env, "No type given for change_sis_id").await;
    }
    for side in ["old", "new"] {
        if row.optional(&format!("{side}_id")).is_none() && row.optional(&format!("{side}_integration_id")).is_none() {
            return row
                .warning(
                    env,
                    format!("No {side}_id or {side}_integration_id given for change_sis_id"),
                )
                .await;
        }
    }
    let table = match kind.as_str() {
        "user" => "pseudonyms",
        "course" => "courses",
        "section" => "course_sections",
        "term" => "enrollment_terms",
        "account" => "accounts",
        "group" => "groups",
        "group_category" => "group_categories",
        _ => {
            return row
                .warning(env, format!("Invalid type '{kind}' for change_sis_id"))
                .await;
        }
    };
    let (root, column) = if kind == "user" {
        ("account_id", "sis_user_id")
    } else {
        ("root_account_id", "sis_source_id")
    };
    let mut tx = env.pool.begin().await?;
    let mut id = None;
    let mut updates = Vec::new();
    for (field, col) in [("id", column), ("integration_id", "integration_id")] {
        let old = row.optional(&format!("old_{field}"));
        let new = row.optional(&format!("new_{field}"));
        if old.is_none() && new.is_none() {
            continue;
        }
        if field == "integration_id" && kind == "group_category" {
            return row
                .warning(env, "Group categories should not have integration IDs.")
                .await;
        }
        let find = format!("SELECT id FROM {table} WHERE {root}=$1 AND {col}=$2 LIMIT 1 FOR UPDATE");
        if let Some(value) = new {
            if sqlx::query_scalar::<_, i64>(&find)
                .bind(row.root)
                .bind(value)
                .fetch_optional(&mut *tx)
                .await?
                .is_some()
            {
                return row.warning(env,format!("A new_{field}, '{value}', referenced an existing {kind} and the {kind} with {col} '{}' was not updated",old.unwrap_or_default())).await;
            }
            updates.push((col, (field != "integration_id" || value != "<delete>").then_some(value)));
        }
        if let Some(value) = old {
            let found = sqlx::query_scalar::<_, i64>(&find)
                .bind(row.root)
                .bind(value)
                .fetch_optional(&mut *tx)
                .await?;
            if id.is_some() && id != found {
                return row
                    .warning(
                        env,
                        format!(
                            "An old_id, '{}', referenced a different {kind} than the old_integration_id, '{value}'",
                            row.get("old_id")
                        ),
                    )
                    .await;
            }
            if found.is_none() {
                return row
                    .warning(
                        env,
                        format!("An old_{field}, '{value}', referenced a non-existent {kind} and was not changed."),
                    )
                    .await;
            }
            id = found;
        }
    }
    for (col, value) in updates {
        sqlx::query(&format!(
            "UPDATE {table} SET {col}=$2,sis_batch_id=$3,updated_at=$4 WHERE id=$1"
        ))
        .bind(id)
        .bind(value)
        .bind(row.batch)
        .bind(env.now())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}
