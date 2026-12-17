use super::*;
use canvas_core::id::GlobalId;
use canvas_db::{accounts_roles_rows as roles, courses_rows as courses, enrollments_store as store};
use canvas_web_core::routes::enrollments::{callbacks::restricted_access, compute_enrollment_state};
use canvas_web_core::time_parse::WideTime;

fn format_ruby_utc(t: Option<WideTime>) -> String {
    match t {
        None => String::new(),
        Some(w) => format!("{:04}-{} UTC", w.year, w.representative.format("%m-%d %H:%M:%S")),
    }
}

async fn find_temp_enrollment(
    conn: &mut sqlx::PgConnection,
    section_id: i64,
    user_id: i64,
    kind: &str,
    role_id: i64,
    associated_user_id: Option<i64>,
    source_user_id: i64,
) -> Result<Option<store::EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, course_id, type, uuid, workflow_state, course_section_id,
                root_account_id, role_id, associated_user_id, created_at, updated_at,
                completed_at, self_enrolled, sis_batch_id, sis_pseudonym_id,
                limit_privileges_to_course_section, start_at, end_at, last_activity_at,
                last_attended_at, total_activity_time,
                temporary_enrollment_source_user_id, temporary_enrollment_pairing_id
         FROM enrollments
         WHERE course_section_id=$1 AND user_id=$2 AND type=$3 AND role_id=$4
           AND associated_user_id IS NOT DISTINCT FROM $5
           AND temporary_enrollment_source_user_id=$6
         ORDER BY id LIMIT 1",
    )
    .bind(section_id)
    .bind(user_id)
    .bind(kind)
    .bind(role_id)
    .bind(associated_user_id)
    .bind(source_user_id)
    .fetch_optional(conn)
    .await
}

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
    let [mut start, mut end] = teaching::dates(env, row, "enrollment").await?;
    let importing_shard = identity::active_shard(env, row.shard).await?;
    let target_root = if let Some(raw_root) = row.optional("root_account") {
        let Some(resolved) = identity::resolve_root_account(env, row.root, row.shard, raw_root).await? else {
            return Ok(false);
        };
        resolved
    } else {
        identity::ResolvedRoot {
            shard: importing_shard,
            local_id: row.root,
            same_shard: true,
            same_root: true,
        }
    };
    let pseudo = identity::lookup_pseudonym_on_root(
        env,
        target_root,
        importing_shard,
        Some(u),
        integration,
        false,
    )
    .await?;
    let Some((pseudo, user, login_state, login)) = pseudo else {
        return row
            .enrollment_warning(
                env,
                start,
                end,
                format!("User not found for enrollment (User ID: {u}, Course ID: {c}, Section ID: {s})"),
            )
            .await;
    };
    if !target_root.same_root && !identity::has_usable_login(env, importing_shard, row.root, user).await? {
        return row
            .enrollment_warning(
                env,
                start,
                end,
                format!(
                    "User {}:{u} does not have a usable login for this account",
                    row.get("root_account")
                ),
            )
            .await;
    }
    if login_state == "deleted" && status == "active" {
        return row
            .enrollment_warning(
                env,
                start,
                end,
                format!("Attempted enrolling with deleted sis login {login} in course {c}"),
            )
            .await;
    }
    let mut course = store::course_by_sis(env.pool, row.root, c).await?;
    let section = store::section_by_sis(env.pool, row.root, s).await?;
    if course.is_none() && section.is_none() {
        return row
            .enrollment_warning(
                env,
                start,
                end,
                format!("Neither course nor section existed for user enrollment (Course ID: {c}, Section ID: {s}, User ID: {u})"),
            )
            .await;
    }
    if section.is_none() && !s.is_empty() {
        return row
            .enrollment_warning(env, start, end, format!("An enrollment referenced a non-existent section {s}"))
            .await;
    }
    if let Some(sec) = &section
        && (c.is_empty() || course.as_ref().is_some_and(|v| Some(v.id) == sec.nonxlist_course_id))
    {
        course = store::course_by_id(env.pool, sec.course_id).await?;
    }
    let Some(course) = course else {
        return row
            .enrollment_warning(env, start, end, format!("An enrollment referenced a non-existent course {c}"))
            .await;
    };
    let now = env.now();
    let section = match section {
        Some(sec) if sec.course_id != course.id => {
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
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
            .enrollment_warning(env, start, end, format!("Improper role \"{}\" for an enrollment", row.get("role")))
            .await;
    };
    let kind = role.base_role_type.as_str();
    if matches!(kind, "StudentEnrollment" | "ObserverEnrollment")
        && store::is_master_course(env.pool, course.id).await?
    {
        return row
            .enrollment_warning(
                env,
                start,
                end,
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
        let Some((_, id, _, _)) =
            identity::lookup_pseudonym_on_root(env, target_root, importing_shard, Some(key), None, false).await?
        else {
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
                    format!("An enrollment referenced a non-existent associated user {key}"),
                )
                .await;
        };
        Some(id)
    } else {
        None
    };
    let temp_enabled = tags::feature_enabled(env, row.root, "temporary_enrollments").await?;
    let temp_source = if let Some(src_sis) = row.optional("temporary_enrollment_source_user_id") {
        if !temp_enabled {
            return row
                .enrollment_warning(env, start, end, "Temporary enrollments are not enabled")
                .await;
        }
        let Some((_, src_uid, _, _)) =
            identity::lookup_pseudonym_on_root(env, target_root, importing_shard, Some(src_sis), None, false).await?
        else {
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
                    format!("An enrollment referenced a non-existent temporary enrollment provider {src_sis}"),
                )
                .await;
        };
        Some((src_sis, src_uid))
    } else {
        None
    };
    let temp_source_uid = temp_source.map(|(_, uid)| uid);
    if let Some((src_sis, src_uid)) = temp_source {
        if user == src_uid {
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
                    format!(
                        "A temporary enrollment provider and recipient are the same (temporary_source_user_id: {src_sis}, user: {u})"
                    ),
                )
                .await;
        }
        if start.is_none() || end.is_none() {
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
                    format!(
                        "A temporary enrollment is missing a start or end date (start_date: {}, end_date: {})",
                        format_ruby_utc(start),
                        format_ruby_utc(end)
                    ),
                )
                .await;
        }
        if start >= end {
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
                    format!(
                        "A temporary enrollment end date is before the start date (start_date: {}, end_date: {})",
                        format_ruby_utc(start),
                        format_ruby_utc(end)
                    ),
                )
                .await;
        }
        let provider_enrolled: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM enrollments
             WHERE user_id=$1 AND course_id=$2
               AND workflow_state NOT IN ('rejected','completed','deleted'))",
        )
        .bind(src_uid)
        .bind(course.id)
        .fetch_one(env.pool)
        .await?;
        if !provider_enrolled {
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
                    format!(
                        "The temporary enrollment provider is not enrolled in the course (course: {c}, temporary_source_user_id: {src_sis})"
                    ),
                )
                .await;
        }
    }
    let term = store::term_by_id(env.pool, row.root, course.enrollment_term_id).await?;
    let overrides = store::term_overrides(env.pool, &[course.enrollment_term_id]).await?;
    let mut tx = env.pool.begin().await?;
    let pairing_id = if temp_source_uid.is_some() {
        let created_by: Option<i64> = sqlx::query_scalar(
            "SELECT b.user_id FROM sis_batches b JOIN users u ON u.id = b.user_id WHERE b.id=$1",
        )
        .bind(row.batch)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        let Some(created_by_id) = created_by else {
            tx.rollback().await?;
            return row
                .enrollment_warning(
                    env,
                    start,
                    end,
                    format!(
                        "A temporary enrollment did not pass validation (course: {c}, section: {s}, user: {u}, role: {}, error: )",
                        row.get("role")
                    ),
                )
                .await;
        };
        let pairing = store::insert_pairing(&mut tx, row.root, "active", created_by_id, "deleted", now).await?;
        Some(pairing.id)
    } else {
        None
    };
    let old = if let Some(src_uid) = temp_source_uid {
        find_temp_enrollment(&mut tx, section.id, user, kind, role.id, associated, src_uid).await?
    } else {
        store::find_existing_enrollment(&mut tx, course.id, section.id, user, kind, role.id, associated)
            .await?
            .filter(|e| e.course_section_id == section.id)
    };
    let previous = old.as_ref().map(|e| e.workflow_state.as_str());
    if status == "deleted_last_completed" {
        let other: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM enrollments WHERE course_id=$1 AND user_id=$2 AND role_id=$3
            AND associated_user_id IS NOT DISTINCT FROM $4
            AND temporary_enrollment_source_user_id IS NOT DISTINCT FROM $5
            AND id IS DISTINCT FROM $6 AND workflow_state='active')",
        )
        .bind(course.id)
        .bind(user)
        .bind(role.id)
        .bind(associated)
        .bind(temp_source_uid)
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
        sqlx::query(
            "UPDATE enrollments SET workflow_state=$2,start_at=$3,end_at=$4,limit_privileges_to_course_section=$5,
             temporary_enrollment_source_user_id=$6,temporary_enrollment_pairing_id=$7,updated_at=$8 WHERE id=$1",
        )
        .bind(e.id)
        .bind(&status)
        .bind(start)
        .bind(end)
        .bind(limit)
        .bind(temp_source_uid)
        .bind(pairing_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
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
                temporary_enrollment_source_user_id: temp_source_uid,
                temporary_enrollment_pairing_id: pairing_id,
            },
            now,
        )
        .await?
    };
    sqlx::query("UPDATE enrollments SET sis_batch_id=$2,sis_pseudonym_id=$3,stuck_sis_fields=CASE WHEN $4 THEN NULL ELSE stuck_sis_fields END WHERE id=$1")
        .bind(id).bind(row.batch).bind(pseudo).bind(row.enabled("clear_sis_stickiness") || (old.is_none() && !row.enabled("add_sis_stickiness"))).execute(&mut *tx).await?;
    row.change(&mut tx, "Enrollment", id, previous, &status, now).await?;
    let (mut state, from, until) = compute_enrollment_state(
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
    if temp_source_uid.is_some()
        && state == "completed"
        && course.workflow_state != "completed"
        && matches!(status.as_str(), "invited" | "active")
    {
        sqlx::query("UPDATE enrollments SET workflow_state='deleted',updated_at=$2 WHERE id=$1")
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        state = "deleted".into();
        status = "deleted".into();
    }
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
    if GlobalId(user).shard() == 0 {
        sqlx::query("UPDATE users SET updated_at=$2 WHERE id=$1")
            .bind(user)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        courses::sync_user_account_associations(&mut tx, user, false, now).await?;
    }
    tx.commit().await?;
    if status == "active" && previous != Some("active") {
        favorites.push(id);
    }
    Ok(true)
}
