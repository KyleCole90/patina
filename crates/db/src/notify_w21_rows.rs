//! SQL helpers for Wave 21 broadcast notifications (wiki pages, groups,
//! collaborations, enrollments, and account admins).

use std::collections::HashSet;

use chrono::NaiveDateTime;
use sqlx::PgPool;

pub async fn outgoing_email_default_name(pool: &PgPool) -> Result<String, sqlx::Error> {
    let val: Option<String> = sqlx::query_scalar(
        "SELECT value FROM public.settings WHERE name = 'outgoing_email_default_name' ORDER BY id LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(val.filter(|s| !s.is_empty()).unwrap_or_else(|| "Instructure Canvas".to_string()))
}

pub async fn wiki_can_update_user_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let admins: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) \
           AND workflow_state = 'active' \
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(admins.into_iter().collect())
}

pub async fn wiki_page_locked_for_students(
    pool: &PgPool,
    page_id: i64,
    lock_at: Option<crate::civil_date::WideTime>,
    unlock_at: Option<crate::civil_date::WideTime>,
    publish_at: Option<crate::civil_date::WideTime>,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    if unlock_at.is_some_and(|u| u > now.into())
        || lock_at.is_some_and(|l| l < now.into())
        || publish_at.is_some_and(|p| p > now.into())
    {
        return Ok(true);
    }
    let mod_rows: Vec<(String, Option<NaiveDateTime>, Option<String>)> = sqlx::query_as(
        "SELECT m.workflow_state, m.unlock_at, m.prerequisites \
         FROM public.content_tags t \
         JOIN public.context_modules m ON m.id = t.context_module_id \
         WHERE t.content_type = 'WikiPage' AND t.content_id = $1 \
           AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted' \
           AND m.workflow_state <> 'deleted'",
    )
    .bind(page_id)
    .fetch_all(pool)
    .await?;
    if mod_rows.is_empty() {
        return Ok(false);
    }
    let any_open = mod_rows.iter().any(|(ws, m_unlock, prereq)| {
        ws == "active"
            && m_unlock.is_none_or(|u| u <= now)
            && prereq.as_deref().is_none_or(|p| p.trim().is_empty() || p.trim() == "--- []")
    });
    Ok(!any_open)
}

pub async fn wiki_page_selective_participants(
    pool: &PgPool,
    course_id: i64,
    page_id: i64,
    assignment_id: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    let admins: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND es.state = 'active' \
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let all_students: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND es.state = 'active' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let visible_students: Vec<i64> = if let Some(aid) = assignment_id {
        sqlx::query_scalar(
            "SELECT DISTINCT u.uid FROM unnest($1::bigint[]) AS u(uid) \
             WHERE EXISTS ( \
               SELECT 1 FROM public.assignment_overrides ao \
               LEFT JOIN public.assignment_override_students aos \
                 ON aos.assignment_override_id = ao.id AND aos.workflow_state = 'active' \
               LEFT JOIN public.enrollments se \
                 ON ao.set_type = 'CourseSection' AND se.course_section_id = ao.set_id \
                 AND se.user_id = u.uid AND se.workflow_state = 'active' \
               WHERE ao.assignment_id = $2 AND ao.workflow_state = 'active' \
                 AND ((ao.set_type = 'ADHOC' AND aos.user_id = u.uid) \
                   OR (ao.set_type = 'CourseSection' AND se.id IS NOT NULL)) \
             )",
        )
        .bind(&all_students)
        .bind(aid)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT u.uid FROM unnest($1::bigint[]) AS u(uid) \
             WHERE EXISTS ( \
               SELECT 1 FROM public.assignment_overrides ao \
               LEFT JOIN public.assignment_override_students aos \
                 ON aos.assignment_override_id = ao.id AND aos.workflow_state = 'active' \
               LEFT JOIN public.enrollments se \
                 ON ao.set_type = 'CourseSection' AND se.course_section_id = ao.set_id \
                 AND se.user_id = u.uid AND se.workflow_state = 'active' \
               WHERE ao.wiki_page_id = $2 AND ao.workflow_state = 'active' \
                 AND ((ao.set_type = 'ADHOC' AND aos.user_id = u.uid) \
                   OR (ao.set_type = 'CourseSection' AND se.id IS NOT NULL)) \
             )",
        )
        .bind(&all_students)
        .bind(page_id)
        .fetch_all(pool)
        .await?
    };
    let mut out = admins;
    for s in all_students {
        if visible_students.contains(&s) && !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

pub async fn group_accepted_user_ids(pool: &PgPool, group_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.group_memberships \
         WHERE group_id = $1 AND workflow_state = 'accepted' ORDER BY user_id",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

pub async fn group_membership_count(pool: &PgPool, group_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM public.group_memberships WHERE group_id = $1")
        .bind(group_id)
        .fetch_one(pool)
        .await
}

pub async fn group_can_participate(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    is_communities: bool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    if is_communities {
        return Ok(true);
    }
    match context_type {
        "Course" => {
            sqlx::query_scalar(
                "SELECT EXISTS ( \
                   SELECT 1 FROM public.enrollments e \
                   INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
                   WHERE e.course_id = $1 AND e.user_id = $2 \
                     AND e.type <> 'StudentViewEnrollment' AND es.state = 'active' \
                 )",
            )
            .bind(context_id)
            .bind(user_id)
            .fetch_one(pool)
            .await
        }
        "Account" => {
            sqlx::query_scalar(
                "SELECT EXISTS ( \
                   SELECT 1 FROM public.user_account_associations \
                   WHERE account_id = $1 AND user_id = $2 \
                 )",
            )
            .bind(root_account_id)
            .bind(user_id)
            .fetch_one(pool)
            .await
        }
        _ => Ok(false),
    }
}

pub async fn course_active_admin_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND es.state = 'active' \
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
         ORDER BY e.user_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn user_display_name(pool: &PgPool, user_id: i64) -> Result<String, sqlx::Error> {
    Ok(
        sqlx::query_scalar("SELECT COALESCE(name, '') FROM public.users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or_default(),
    )
}

pub async fn course_collab_eligible_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<HashSet<i64>, sqlx::Error> {
    let ws: Option<String> = sqlx::query_scalar("SELECT workflow_state FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?;
    if !matches!(ws.as_deref(), Some("available" | "completed")) {
        return Ok(HashSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND es.state = 'active'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

pub async fn collaborator_rows_for_collab(
    pool: &PgPool,
    collab_id: i64,
) -> Result<Vec<(i64, Option<i64>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, group_id FROM public.collaborators WHERE collaboration_id = $1 ORDER BY id",
    )
    .bind(collab_id)
    .fetch_all(pool)
    .await
}
