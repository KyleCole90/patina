//! Queries for the fuc-tail3 ports (files, users, courses write paths).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// `touch_context` (`config/initializers/active_record.rb`): the polymorphic
/// context's `updated_at`, after the commit.
pub async fn touch_context(pool: &PgPool, context_type: &str, context_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let table = match context_type {
        "Course" => "courses",
        "Group" => "groups",
        "Account" => "accounts",
        "User" => "users",
        _ => return Ok(()),
    };
    sqlx::query(&format!("UPDATE public.{table} SET updated_at = $2 WHERE id = $1"))
        .bind(context_id)
        .bind(now)
        .execute(pool)
        .await
        .map(drop)
}

/// `StickySisFields#set_sis_stickiness`'s column (sorted, comma-joined).
pub async fn set_user_stuck_sis_fields(pool: &PgPool, user_id: i64, stuck: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.users SET stuck_sis_fields = $2 WHERE id = $1")
        .bind(user_id)
        .bind(stuck)
        .execute(pool)
        .await
        .map(drop)
}

/// `acts_as_list scope: :parent_folder`'s `update_order(ids)` on a folder's
/// sub folders (`@folders.first&.update_order` in `files#reorder`).
pub async fn folders_update_order(pool: &PgPool, parent_folder_id: i64, raw_ids: &[String]) -> Result<(), sqlx::Error> {
    let mut done: Vec<i64> = Vec::new();
    let mut updates: Vec<String> = Vec::new();
    for raw in raw_ids {
        let id = ruby_to_i(raw);
        if id <= 0 || done.contains(&id) {
            continue;
        }
        done.push(id);
        updates.push(format!("WHEN \"id\"={id} THEN {}", done.len()));
    }
    if updates.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    let moving: Vec<Option<i32>> = sqlx::query_scalar(
        "SELECT \"folders\".\"position\" FROM \"folders\" WHERE \"folders\".\"parent_folder_id\" = $1 AND \"folders\".\"id\" = ANY($2)",
    )
    .bind(parent_folder_id)
    .bind(&done)
    .fetch_all(&mut *tx)
    .await?;
    let n = moving.len();
    for (index, position) in moving.iter().enumerate() {
        let Some(position) = position else { continue };
        updates.push(format!("WHEN position<={position} THEN position+{}", n - index));
    }
    sqlx::query(&format!(
        "UPDATE \"folders\" SET position=CASE {} ELSE position END WHERE \"folders\".\"parent_folder_id\" = $1",
        updates.join(" ")
    ))
    .bind(parent_folder_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Ruby's `String#to_i`: leading whitespace, an optional sign, then digits.
fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, digits) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let d: String = digits.chars().take_while(char::is_ascii_digit).collect();
    let v: i64 = d.parse().unwrap_or(0);
    if neg { -v } else { v }
}

/// What `User#remove_from_root_account(:all)` would do that the port doesn't
/// model, or `None`: observers, eportfolios, non-student enrollments,
/// enrollment callbacks with side effects (overrides, appointments,
/// conferences, Microsoft sync, late policies), group leaders and group
/// assignments.
pub async fn user_destroy_unported(pool: &PgPool, user_id: i64) -> Result<Option<&'static str>, sqlx::Error> {
    let checks: [(&str, &str); 11] = [
        ("users#destroy observer links",
         "SELECT EXISTS (SELECT 1 FROM public.user_observers WHERE (user_id = $1 OR observer_id = $1) AND workflow_state <> 'deleted')"),
        ("users#destroy eportfolios",
         "SELECT EXISTS (SELECT 1 FROM public.eportfolios WHERE user_id = $1 AND workflow_state <> 'deleted')"),
        ("users#destroy non-student enrollment",
         "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE user_id = $1 AND workflow_state <> 'deleted' AND type <> 'StudentEnrollment')"),
        ("users#destroy enrollment without a state row",
         "SELECT EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = $1 AND e.workflow_state <> 'deleted'
            AND NOT EXISTS (SELECT 1 FROM public.enrollment_states s WHERE s.enrollment_id = e.id))"),
        ("users#destroy observed by an observer enrollment",
         "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE associated_user_id = $1 AND workflow_state <> 'deleted')"),
        ("users#destroy assignment override student",
         "SELECT EXISTS (SELECT 1 FROM public.assignment_override_students WHERE user_id = $1 AND workflow_state <> 'deleted')"),
        ("users#destroy group leader",
         "SELECT EXISTS (SELECT 1 FROM public.groups WHERE leader_id = $1 AND workflow_state <> 'deleted')"),
        ("users#destroy group assignments",
         "SELECT EXISTS (SELECT 1 FROM public.group_memberships gm JOIN public.groups g ON g.id = gm.group_id
            JOIN public.assignments a ON a.group_category_id = g.group_category_id AND a.workflow_state <> 'deleted'
            WHERE gm.user_id = $1 AND gm.workflow_state <> 'deleted')"),
        ("users#destroy course with appointments or conferences",
         "SELECT EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = $1 AND e.workflow_state <> 'deleted' AND (
              EXISTS (SELECT 1 FROM public.appointment_group_contexts c WHERE c.context_type = 'Course' AND c.context_id = e.course_id)
           OR EXISTS (SELECT 1 FROM public.web_conferences w WHERE w.context_type = 'Course' AND w.context_id = e.course_id)))"),
        ("users#destroy course with a late policy or Microsoft sync",
         "SELECT EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = $1 AND e.workflow_state <> 'deleted' AND (
              EXISTS (SELECT 1 FROM public.late_policies l WHERE l.course_id = e.course_id)
           OR EXISTS (SELECT 1 FROM public.microsoft_sync_groups m WHERE m.course_id = e.course_id)))"),
        ("users#destroy moderated assignment",
         "SELECT EXISTS (SELECT 1 FROM public.enrollments e JOIN public.assignments a ON a.context_type = 'Course' AND a.context_id = e.course_id
            WHERE e.user_id = $1 AND e.workflow_state <> 'deleted' AND a.workflow_state <> 'deleted' AND a.moderated_grading)"),
    ];
    for (reason, sql) in checks {
        if sqlx::query_scalar::<_, bool>(sql).bind(user_id).fetch_one(pool).await? {
            return Ok(Some(reason));
        }
    }
    Ok(None)
}

/// `delete_enrollments`: each active student enrollment's `destroy`
/// (enrollment, its state recalculated to `deleted`, its active scores),
/// then `SubmissionLifecycleManager.recompute_users_for_course`, inline in
/// tests: the user's active submissions to the course's active assignments
/// are deleted (`deleted_student_ids`). Then `group_memberships.destroy_all`
/// (`audit_groups_for_deleted_enrollments` too) with the groups touched.
pub async fn delete_user_enrollments_and_memberships(
    conn: &mut sqlx::PgConnection,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, course_id FROM public.enrollments WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    let mut courses: Vec<i64> = rows.iter().map(|r| r.1).collect();
    courses.sort_unstable();
    courses.dedup();
    if !ids.is_empty() {
        sqlx::query("UPDATE public.enrollments SET workflow_state = 'deleted', updated_at = $2 WHERE id = ANY($1)")
            .bind(&ids)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        sqlx::query(
            "UPDATE public.enrollment_states SET state = 'deleted', lock_version = lock_version + 1, updated_at = $2
             WHERE enrollment_id = ANY($1) AND state <> 'deleted'",
        )
        .bind(&ids)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        sqlx::query("UPDATE public.scores SET workflow_state = 'deleted', updated_at = $2 WHERE enrollment_id = ANY($1) AND workflow_state = 'active'")
            .bind(&ids)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    delete_submission_and_group_rows(conn, user_id, courses, None, now).await
}

/// User#remove_from_root_account limits membership removal to groups of
/// the selected root. User#destroy passes no root and removes all of them.
pub async fn delete_submission_and_group_rows(
    conn: &mut sqlx::PgConnection,
    user_id: i64,
    courses: Vec<i64>,
    root: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for course_id in courses {
        sqlx::query(
            "UPDATE public.submissions SET workflow_state = 'deleted', updated_at = $3
             WHERE user_id = $1 AND workflow_state <> 'deleted' AND assignment_id IN (
               SELECT id FROM public.assignments WHERE context_type = 'Course' AND context_id = $2 AND workflow_state <> 'deleted')",
        )
        .bind(user_id)
        .bind(course_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    let groups: Vec<i64> = sqlx::query_scalar(
        "UPDATE public.group_memberships SET workflow_state = 'deleted', updated_at = $2
         WHERE user_id = $1 AND workflow_state <> 'deleted'
           AND ($3::bigint IS NULL OR group_id IN (SELECT id FROM public.groups WHERE root_account_id = $3))
         RETURNING group_id",
    )
    .bind(user_id)
    .bind(now)
    .bind(root)
    .fetch_all(&mut *conn)
    .await?;
    if !groups.is_empty() {
        sqlx::query("UPDATE public.groups SET updated_at = $2 WHERE id = ANY($1)")
            .bind(&groups)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// `@profile.links.exists?`
pub async fn user_profile_has_links(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.user_profile_links l JOIN public.user_profiles p ON p.id = l.user_profile_id WHERE p.user_id = $1)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Replace all `user_profile_links` for `user_id`'s `user_profiles` row (creating the profile row if needed).
pub async fn replace_user_profile_links(
    pool: &PgPool,
    user_id: i64,
    links: &[(String, String)],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let profile_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.user_profiles WHERE user_id = $1 ORDER BY id ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some(pid) = profile_id else {
        return Ok(());
    };
    sqlx::query("DELETE FROM public.user_profile_links WHERE user_profile_id = $1")
        .bind(pid)
        .execute(pool)
        .await?;
    for (url, title) in links {
        sqlx::query(
            "INSERT INTO public.user_profile_links (user_profile_id, url, title, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind(pid)
        .bind(url)
        .bind(title)
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Update `user_services.visible` for `profile#update_profile`.
pub async fn update_user_services_visibility(
    pool: &PgPool,
    user_id: i64,
    services: &[String],
    visible: bool,
) -> Result<(), sqlx::Error> {
    if services.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE public.user_services SET visible = $3 WHERE user_id = $1 AND service = ANY($2)",
    )
    .bind(user_id)
    .bind(services)
    .bind(visible)
    .execute(pool)
    .await
    .map(drop)
}

/// `User#can_change_pronunciation?(account)`: active enrollment types & active account user on `root_account_id`.
pub async fn user_pronunciation_roles(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<(Vec<String>, bool), sqlx::Error> {
    let types: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT e.type
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND e.root_account_id = $2
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'StudentEnrollment')
           AND es.state = 'active'",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_all(pool)
    .await?;
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.account_users WHERE user_id = $1 AND account_id = $2 AND workflow_state = 'active')",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await?;
    Ok((types, is_admin))
}

/// `@user.save!` in profile#update_profile: short name, pronouns, the
/// `{}` a NULL preferences column saves as, and the stuck SIS fields when
/// they changed.
pub async fn save_user_profile_fields(
    pool: &PgPool,
    user_id: i64,
    short_name: Option<&str>,
    pronouns: Option<&str>,
    stuck_sis_fields: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.users SET short_name = $2, pronouns = $3, preferences = COALESCE(preferences, E'--- {}\\n'),
           stuck_sis_fields = COALESCE($4, stuck_sis_fields), updated_at = $5
         WHERE id = $1",
    )
    .bind(user_id)
    .bind(short_name)
    .bind(pronouns)
    .bind(stuck_sis_fields)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
}

/// `StickySisFields` on a new course: every sticky column the insert set
/// (`are_sis_sticky` in `Course`), sorted.
pub async fn set_new_course_stuck_fields(conn: &mut sqlx::PgConnection, course_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.courses SET stuck_sis_fields = concat_ws(',',
           CASE WHEN account_id IS NOT NULL THEN 'account_id' END,
           CASE WHEN conclude_at IS NOT NULL THEN 'conclude_at' END,
           CASE WHEN course_code IS NOT NULL THEN 'course_code' END,
           CASE WHEN enrollment_term_id IS NOT NULL THEN 'enrollment_term_id' END,
           CASE WHEN grade_passback_setting IS NOT NULL THEN 'grade_passback_setting' END,
           CASE WHEN name IS NOT NULL THEN 'name' END,
           CASE WHEN restrict_enrollments_to_course_dates THEN 'restrict_enrollments_to_course_dates' END,
           CASE WHEN start_at IS NOT NULL THEN 'start_at' END,
           CASE WHEN workflow_state IS NOT NULL THEN 'workflow_state' END)
         WHERE id = $1",
    )
    .bind(course_id)
    .execute(conn)
    .await
    .map(drop)
}

/// The course's enrollment states are saved again when `claim` moves the
/// course out of `created` (`update_enrolled_users`).
pub async fn bump_course_enrollment_state_locks(conn: &mut sqlx::PgConnection, course_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.enrollment_states SET lock_version = lock_version + 1
         WHERE enrollment_id IN (SELECT id FROM public.enrollments WHERE course_id = $1)",
    )
    .bind(course_id)
    .execute(conn)
    .await
    .map(drop)
}

/// A `discussion_entries` row as `row_to_json` text (column order, for `as_json`).
pub async fn discussion_entry_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(e)::text FROM public.discussion_entries e WHERE e.id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `DiscussionEntry#user_name` (the author's name, or "User Name") and
/// `#read_state` for `user_id` (its participant row's state, else "unread").
pub async fn entry_user_name_and_read_state(pool: &PgPool, entry_id: i64, user_id: i64) -> Result<(String, String), sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE(u.name, 'User Name'),
                COALESCE((SELECT p.workflow_state FROM public.discussion_entry_participants p
                          WHERE p.discussion_entry_id = e.id AND p.user_id = $2 LIMIT 1), 'unread')
         FROM public.discussion_entries e LEFT JOIN public.users u ON u.id = e.user_id
         WHERE e.id = $1",
    )
    .bind(entry_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `DiscussionTopic#has_threaded_replies?`: a live entry with a parent in the
/// topic or its child topics.
pub async fn topic_has_threaded_replies(pool: &PgPool, topic_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.discussion_entries
           WHERE parent_id IS NOT NULL AND workflow_state <> 'deleted'
             AND discussion_topic_id IN (SELECT $1 UNION SELECT id FROM public.discussion_topics WHERE root_topic_id = $1))",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}
