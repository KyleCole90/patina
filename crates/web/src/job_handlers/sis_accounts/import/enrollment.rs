use super::*;
use canvas_db::{accounts_roles_rows as roles, courses_rows as courses, enrollments_store as store};
use canvas_web_core::routes::enrollments::{callbacks::restricted_access, compute_enrollment_state};

async fn role(env: &Env<'_>, row: &Row<'_>, account: i64) -> Result<Option<roles::RoleRow>, JobError> {
    let chain: Vec<_> = canvas_db::accounts_rows::account_chain(env.pool, account)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let mut roles = roles::built_in_roles(env.pool, row.root).await?;
    roles.extend(roles::custom_roles_in_accounts(env.pool, &chain, &["active"]).await?);
    roles.retain(|r| r.is_course_role());
    let name = row.get("role");
    let alias = match name.to_lowercase().as_str() {
        "teacher" => "TeacherEnrollment",
        "ta" => "TaEnrollment",
        "designer" => "DesignerEnrollment",
        "observer" => "ObserverEnrollment",
        s if s.starts_with("student") => "StudentEnrollment",
        _ => "",
    };
    let id = row.get("role_id").parse::<i64>().ok();
    Ok(roles
        .into_iter()
        .filter_map(|r| {
            let rank = if Some(r.id) == id {
                0
            } else if r.name == name {
                1
            } else if r.name == alias {
                2
            } else {
                return None;
            };
            Some((rank, r))
        })
        .min_by_key(|x| x.0)
        .map(|x| x.1))
}

pub(super) async fn apply(env: &Env<'_>, row: &Row<'_>, favorites: &mut Vec<i64>) -> Result<bool, JobError> {
    let c = row.get("course_id");
    let s = row.get("section_id");
    let u = row.get("user_id");
    let integration = row.optional("user_integration_id");
    let mut status = row.get("status").to_lowercase();
    if c.is_empty() && s.is_empty() {
        return row
            .warning(env, "No course_id or section_id given for an enrollment")
            .await;
    }
    if u.is_empty() && integration.is_none() {
        return row.warning(env, "No user_id given for an enrollment").await;
    }
    if !matches!(
        status.as_str(),
        "active" | "completed" | "inactive" | "deleted" | "deleted_last_completed"
    ) {
        return row
            .warning(
                env,
                format!("Improper status \"{}\" for an enrollment", row.get("status")),
            )
            .await;
    }
    if row.enabled("skip_deletes") && status.starts_with("deleted") {
        return Ok(false);
    }
    let pseudo:Option<(i64,i64,String,String)>=sqlx::query_as("SELECT id,user_id,workflow_state,unique_id FROM pseudonyms
        WHERE account_id=$1 AND CASE WHEN $2::text IS NULL THEN sis_user_id=$3 ELSE integration_id=$2 END ORDER BY id LIMIT 1")
        .bind(row.root).bind(integration).bind(u).fetch_optional(env.pool).await?;
    let Some((pseudo, user, login_state, login)) = pseudo else {
        return row
            .warning(
                env,
                format!("User not found for enrollment (User ID: {u}, Course ID: {c}, Section ID: {s})"),
            )
            .await;
    };
    if login_state == "deleted" && status == "active" {
        return row
            .warning(
                env,
                format!("Attempted enrolling with deleted sis login {login} in course {c}"),
            )
            .await;
    }
    let mut course = store::course_by_sis(env.pool, row.root, c).await?;
    let section = store::section_by_sis(env.pool, row.root, s).await?;
    if course.is_none() && section.is_none() {
        return row.warning(env,format!("Neither course nor section existed for user enrollment (Course ID: {c}, Section ID: {s}, User ID: {u})")).await;
    }
    if section.is_none() && !s.is_empty() {
        return row
            .warning(env, format!("An enrollment referenced a non-existent section {s}"))
            .await;
    }
    if let Some(sec) = &section
        && (c.is_empty() || course.as_ref().is_some_and(|v| Some(v.id) == sec.nonxlist_course_id))
    {
        course = store::course_by_id(env.pool, sec.course_id).await?;
    }
    let Some(course) = course else {
        return row
            .warning(env, format!("An enrollment referenced a non-existent course {c}"))
            .await;
    };
    let now = env.now();
    let section = match section {
        Some(sec) if sec.course_id != course.id => {
            return row
                .warning(
                    env,
                    format!(
                        "An enrollment listed a section ({s}) and a course ({c}) that are unrelated for user ({u})"
                    ),
                )
                .await;
        }
        Some(sec) => sec,
        None => match store::default_section(env.pool, course.id).await? {
            Some(sec) => sec,
            None => {
                let section = store::create_default_section(env.pool, &course, now).await?;
                canvas_jobs::registry::update_course_associations(env, &[course.id], false).await?;
                section
            }
        },
    };
    let Some(role) = role(env, row, course.account_id).await? else {
        return row
            .warning(env, format!("Improper role \"{}\" for an enrollment", row.get("role")))
            .await;
    };
    let kind = role.base_role_type.as_str();
    if matches!(kind, "StudentEnrollment" | "ObserverEnrollment")
        && store::is_master_course(env.pool, course.id).await?
    {
        return row
            .warning(
                env,
                format!(
                    "{} enrollment for \"{u}\" not allowed in blueprint course \"{c}\"",
                    kind.trim_end_matches("Enrollment")
                ),
            )
            .await;
    }
    let associated = if kind == "ObserverEnrollment"
        && let Some(key) = row.optional("associated_user_id")
    {
        let Some(id) = canvas_db::groups_collab_store::find_user_id_by_sis(env.pool, row.root, key).await? else {
            return row
                .warning(
                    env,
                    format!("An enrollment referenced a non-existent associated user {key}"),
                )
                .await;
        };
        Some(id)
    } else {
        None
    };
    if row.optional("temporary_enrollment_source_user_id").is_some() {
        return row.warning(env, "Temporary enrollments are not enabled").await;
    }
    let [mut start, mut end] = teaching::dates(env, row, "enrollment").await?;
    let term = store::term_by_id(env.pool, row.root, course.enrollment_term_id).await?;
    let overrides = store::term_overrides(env.pool, &[course.enrollment_term_id]).await?;
    let mut tx = env.pool.begin().await?;
    let old = store::find_existing_enrollment(&mut tx, course.id, section.id, user, kind, role.id, associated)
        .await?
        .filter(|e| e.course_section_id == section.id);
    let previous = old.as_ref().map(|e| e.workflow_state.as_str());
    if status == "deleted_last_completed" {
        let other: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM enrollments WHERE course_id=$1 AND user_id=$2 AND role_id=$3
            AND associated_user_id IS NOT DISTINCT FROM $4 AND id IS DISTINCT FROM $5 AND workflow_state='active')",
        )
        .bind(course.id)
        .bind(user)
        .bind(role.id)
        .bind(associated)
        .bind(old.as_ref().map(|e| e.id))
        .fetch_one(&mut *tx)
        .await?;
        status = if other { "deleted" } else { "completed" }.into();
    }
    let limit = row.optional("limit_section_privileges").map_or_else(
        || old.as_ref().is_some_and(|e| e.limit_privileges_to_course_section),
        |s| matches!(s.to_lowercase().as_str(), "true" | "1" | "yes"),
    );
    let id = if let Some(e) = &old {
        let fields: Option<String> = sqlx::query_scalar("SELECT stuck_sis_fields FROM enrollments WHERE id=$1")
            .bind(e.id)
            .fetch_one(&mut *tx)
            .await?;
        if !row.enabled("override_sis_stickiness")
            && fields
                .as_deref()
                .unwrap_or_default()
                .split(',')
                .any(|s| matches!(s, "start_at" | "end_at"))
        {
            start = e.start_at;
            end = e.end_at;
        }
        sqlx::query("UPDATE enrollments SET workflow_state=$2,start_at=$3,end_at=$4,limit_privileges_to_course_section=$5,updated_at=$6 WHERE id=$1")
            .bind(e.id).bind(&status).bind(start).bind(end).bind(limit).bind(now).execute(&mut *tx).await?;
        e.id
    } else {
        store::insert_enrollment(
            &mut tx,
            &store::NewEnrollment {
                user_id: user,
                course_id: course.id,
                kind,
                uuid: &file_store::generate_uuid(),
                workflow_state: &status,
                course_section_id: section.id,
                root_account_id: row.root,
                role_id: role.id,
                associated_user_id: associated,
                self_enrolled: None,
                limit_privileges_to_course_section: limit,
                start_at: start,
                end_at: end,
                temporary_enrollment_source_user_id: None,
                temporary_enrollment_pairing_id: None,
            },
            now,
        )
        .await?
    };
    sqlx::query("UPDATE enrollments SET sis_batch_id=$2,sis_pseudonym_id=$3,stuck_sis_fields=CASE WHEN $4 THEN NULL ELSE stuck_sis_fields END WHERE id=$1")
        .bind(id).bind(row.batch).bind(pseudo).bind(row.enabled("clear_sis_stickiness") || (old.is_none() && !row.enabled("add_sis_stickiness"))).execute(&mut *tx).await?;
    row.change(&mut tx, "Enrollment", id, previous, &status, now).await?;
    let (state, from, until) = compute_enrollment_state(
        &status,
        kind,
        start,
        end,
        &course,
        &section,
        term.as_ref(),
        &overrides,
        now,
    );
    store::upsert_enrollment_state(
        &mut tx,
        id,
        row.root,
        &state,
        from,
        until,
        restricted_access(&course, &state, kind),
        now,
    )
    .await?;
    if old.is_none() {
        courses::bump_enrollment_state_lock_version(&mut tx, id).await?;
    }
    if status == "deleted" {
        store::soft_delete_enrollment_scores(&mut tx, id, now).await?;
    }
    store::touch_course(&mut tx, course.id, now).await?;
    sqlx::query("UPDATE users SET updated_at=$2 WHERE id=$1")
        .bind(user)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    courses::sync_user_account_associations(&mut tx, user, false, now).await?;
    tx.commit().await?;
    if status == "active" && previous != Some("active") {
        favorites.push(id);
    }
    Ok(true)
}
