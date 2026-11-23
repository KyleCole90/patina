//! Postgres queries for the `dashboard` route group: planner items/notes/overrides,
//! dashboard cards, favorites, course nicknames, dashboard positions, activity stream,
//! missing submissions, ignores, history, and dashboard HTML views.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// User preferences & user_preference_values
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserPrefsRow {
    pub id: i64,
    pub preferences: Option<String>,
    pub updated_at: NaiveDateTime,
    pub uuid: Option<String>,
    pub features_used: Option<String>,
    pub time_zone: Option<String>,
}

pub async fn user_prefs(pool: &PgPool, user_id: i64) -> Result<Option<UserPrefsRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, preferences, updated_at, uuid, features_used, time_zone
         FROM public.users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_user_preferences(
    pool: &PgPool,
    user_id: i64,
    prefs_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.users SET preferences = $1, updated_at = $2 WHERE id = $3")
        .bind(prefs_yaml)
        .bind(now)
        .bind(user_id)
        .execute(pool)
        .await
        .map(drop)
}

pub async fn touch_user(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.users SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(user_id)
        .execute(pool)
        .await
        .map(drop)
}

#[derive(Clone, Debug, FromRow)]
pub struct PrefValueRow {
    pub id: i64,
    pub sub_key: Option<String>,
    pub value: Option<String>,
}

pub async fn list_pref_values(pool: &PgPool, user_id: i64, key: &str) -> Result<Vec<PrefValueRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sub_key, value FROM public.user_preference_values
         WHERE user_id = $1 AND key = $2 ORDER BY id ASC",
    )
    .bind(user_id)
    .bind(key)
    .fetch_all(pool)
    .await
}

pub async fn get_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: Option<&str>,
) -> Result<Option<PrefValueRow>, sqlx::Error> {
    match sub_key {
        Some(sk) => {
            sqlx::query_as(
                "SELECT id, sub_key, value FROM public.user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key = $3 LIMIT 1",
            )
            .bind(user_id)
            .bind(key)
            .bind(sk)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT id, sub_key, value FROM public.user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key IS NULL LIMIT 1",
            )
            .bind(user_id)
            .bind(key)
            .fetch_optional(pool)
            .await
        }
    }
}

pub async fn upsert_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: Option<&str>,
    value_yaml: &str,
) -> Result<(), sqlx::Error> {
    match sub_key {
        Some(sk) => {
            sqlx::query(
                "INSERT INTO public.user_preference_values (user_id, key, sub_key, value)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (user_id, key, sub_key) DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(user_id)
            .bind(key)
            .bind(sk)
            .bind(value_yaml)
            .execute(pool)
            .await
            .map(drop)
        }
        None => {
            sqlx::query(
                "INSERT INTO public.user_preference_values (user_id, key, sub_key, value)
                 VALUES ($1, $2, NULL, $3)
                 ON CONFLICT (user_id, key) WHERE sub_key IS NULL DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(user_id)
            .bind(key)
            .bind(value_yaml)
            .execute(pool)
            .await
            .map(drop)
        }
    }
}

pub async fn delete_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: Option<&str>,
) -> Result<u64, sqlx::Error> {
    let res = match sub_key {
        Some(sk) => {
            sqlx::query(
                "DELETE FROM public.user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key = $3",
            )
            .bind(user_id)
            .bind(key)
            .bind(sk)
            .execute(pool)
            .await?
        }
        None => {
            sqlx::query(
                "DELETE FROM public.user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key IS NULL",
            )
            .bind(user_id)
            .bind(key)
            .execute(pool)
            .await?
        }
    };
    Ok(res.rows_affected())
}

pub async fn delete_all_pref_values(pool: &PgPool, user_id: i64, key: &str) -> Result<u64, sqlx::Error> {
    let res = sqlx::query("DELETE FROM public.user_preference_values WHERE user_id = $1 AND key = $2")
        .bind(user_id)
        .bind(key)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

pub async fn course_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM public.courses WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn course_basic_info(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>, Option<String>, i64, i64, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, settings, account_id, root_account_id, workflow_state
         FROM public.courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `User#student_in_limited_access_account?`: checks if any account of an active
/// student enrollment has `enable_limited_access_for_students` enabled (including inherited).
pub async fn student_course_account_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT c.account_id
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.type = 'StudentEnrollment'
           AND e.workflow_state = 'active'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Menu courses & Dashboard cards
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct MenuCourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub workflow_state: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub term_name: Option<String>,
    pub default_view: Option<String>,
    pub homeroom_course: bool,
    pub horizon_course: bool,
    pub template: bool,
    pub settings: Option<String>,
    pub tab_configuration: Option<String>,
    pub time_zone: Option<String>,
    pub wiki_id: Option<i64>,
    pub front_page_title: Option<String>,
    pub primary_enrollment_id: i64,
    pub primary_enrollment_type: String,
    pub primary_enrollment_role_id: i64,
    pub primary_enrollment_role_name: Option<String>,
    pub primary_enrollment_rank: i32,
    pub primary_enrollment_state: String,
    pub primary_enrollment_date: Option<NaiveDateTime>,
}

/// `User#courses_with_primary_enrollment(:current_and_invited_courses | :favorite_courses)`.
pub async fn courses_with_primary_enrollment(
    pool: &PgPool,
    user_id: i64,
    favorite_ids: Option<&[i64]>,
    observee_user_id: Option<i64>,
) -> Result<Vec<MenuCourseRow>, sqlx::Error> {
    if let Some(favs) = favorite_ids {
        if favs.is_empty() {
            return Ok(vec![]);
        }
    }
    let type_rank = "CASE enrollments.type
        WHEN 'TeacherEnrollment' THEN 0
        WHEN 'TaEnrollment' THEN 1
        WHEN 'DesignerEnrollment' THEN 2
        WHEN 'StudentEnrollment' THEN 3
        WHEN 'StudentViewEnrollment' THEN 4
        WHEN 'ObserverEnrollment' THEN 5
        ELSE 6 END";
    let state_rank = "CASE enrollments.workflow_state
        WHEN 'active' THEN 0
        WHEN 'invited' THEN 1
        WHEN 'creation_pending' THEN 1
        WHEN 'completed' THEN 2
        WHEN 'inactive' THEN 3
        WHEN 'rejected' THEN 4
        WHEN 'deleted' THEN 5
        ELSE 6 END";
    // Enrollment::QueryBuilder.new(:current_and_invited).conditions
    let current_and_invited = "(
        (enrollments.workflow_state = 'active' AND (courses.workflow_state = 'available' OR courses.workflow_state IN ('created', 'claimed') AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))
        OR (enrollments.workflow_state = 'invited' AND (courses.workflow_state = 'available' OR courses.workflow_state <> 'deleted' AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))
    )";
    let observee_cond = match observee_user_id {
        Some(obs) if obs != user_id => {
            "AND enrollments.type = 'ObserverEnrollment' AND enrollments.associated_user_id = $2"
        }
        Some(_) => "AND NOT (enrollments.type = 'ObserverEnrollment' AND enrollments.associated_user_id IS NOT NULL)",
        None => "",
    };
    let fav_cond = if favorite_ids.is_some() {
        "AND courses.id = ANY($3)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT DISTINCT ON (courses.id)
                courses.id, courses.name, courses.course_code, courses.workflow_state,
                courses.account_id, courses.root_account_id, courses.enrollment_term_id,
                et.name AS term_name, courses.default_view, courses.homeroom_course,
                courses.horizon_course, courses.template, courses.settings,
                courses.tab_configuration, courses.time_zone, courses.wiki_id,
                wp.title AS front_page_title,
                enrollments.id AS primary_enrollment_id,
                enrollments.type AS primary_enrollment_type,
                enrollments.role_id AS primary_enrollment_role_id,
                r.name AS primary_enrollment_role_name,
                ({type_rank})::int AS primary_enrollment_rank,
                enrollments.workflow_state AS primary_enrollment_state,
                enrollments.created_at AS primary_enrollment_date
         FROM public.courses
         INNER JOIN public.enrollments ON enrollments.course_id = courses.id
         INNER JOIN public.enrollment_states es ON es.enrollment_id = enrollments.id
         LEFT JOIN public.enrollment_terms et ON et.id = courses.enrollment_term_id
         LEFT JOIN public.roles r ON r.id = enrollments.role_id
         LEFT JOIN public.wikis w ON w.id = courses.wiki_id
         LEFT JOIN public.wiki_pages wp ON wp.wiki_id = w.id AND wp.url = w.front_page_url AND wp.workflow_state <> 'deleted'
         WHERE courses.workflow_state <> 'deleted'
           AND enrollments.user_id = $1
           AND es.restricted_access = false
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
           AND {current_and_invited}
           {observee_cond}
           {fav_cond}
         ORDER BY courses.id, ({type_rank}), ({state_rank}), enrollments.id"
    );
    let mut q = sqlx::query_as(&sql).bind(user_id);
    if observee_user_id.is_some_and(|obs| obs != user_id) {
        q = q.bind(observee_user_id.unwrap());
    } else if favorite_ids.is_some() {
        // bind dummy $2 if $3 is used
        let sql2 = sql.replace("$3", "$2");
        return sqlx::query_as(&sql2)
            .bind(user_id)
            .bind(favorite_ids.unwrap())
            .fetch_all(pool)
            .await;
    }
    if let Some(favs) = favorite_ids {
        q = q.bind(favs);
    }
    q.fetch_all(pool).await
}

pub async fn has_temporary_invitations(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.communication_channels cc
            JOIN public.pseudonyms p ON lower(p.unique_id) = lower(cc.path) AND p.workflow_state = 'active'
            JOIN public.enrollments e ON e.user_id = p.user_id
            WHERE cc.user_id = $1 AND cc.path_type = 'email' AND cc.workflow_state = 'active'
              AND e.workflow_state = 'invited' AND e.user_id <> $1
        )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn blueprint_course_ids(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT course_id FROM public.master_courses_master_templates
         WHERE course_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Active/invited enrollments of `user_id` in `course_ids` (`course.current_enrollments.where(user_id:)`).
pub async fn user_current_enrollments_in_courses(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64, String, Option<i64>)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT e.id, e.course_id, e.type, e.associated_user_id
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1 AND e.course_id = ANY($2)
           AND e.workflow_state = 'active'
           AND (c.workflow_state = 'available' OR (c.workflow_state IN ('created', 'claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))
         ORDER BY e.id",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `ObserverEnrollment.observed_enrollments_for_courses(course, observer)`.
pub async fn observed_enrollments_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
    observer_id: i64,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT se.id, se.course_id
         FROM public.enrollments se
         JOIN public.enrollments oe
           ON oe.course_id = se.course_id
          AND oe.associated_user_id = se.user_id
          AND oe.user_id = $2
          AND oe.type = 'ObserverEnrollment'
          AND oe.workflow_state = 'active'
         WHERE se.course_id = ANY($1)
           AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND se.workflow_state = 'active'
         ORDER BY se.id",
    )
    .bind(course_ids)
    .bind(observer_id)
    .fetch_all(pool)
    .await
}

pub async fn observed_student_names(
    pool: &PgPool,
    course_id: i64,
    observer_id: i64,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT u.name
         FROM public.enrollments oe
         JOIN public.enrollments se
           ON se.course_id = oe.course_id
          AND se.user_id = oe.associated_user_id
          AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
          AND se.workflow_state IN ('active', 'invited', 'completed')
         JOIN public.users u ON u.id = se.user_id
         WHERE oe.course_id = $1
           AND oe.user_id = $2
           AND oe.type = 'ObserverEnrollment'
           AND oe.workflow_state = 'active'
           AND u.name IS NOT NULL",
    )
    .bind(course_id)
    .bind(observer_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Favorites & Groups
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct FavoriteRow {
    pub id: i64,
    pub user_id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub root_account_id: i64,
}

pub async fn favorite_context_ids(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT context_id FROM public.favorites WHERE user_id = $1 AND context_type = $2 ORDER BY id",
    )
    .bind(user_id)
    .bind(context_type)
    .fetch_all(pool)
    .await
}

pub async fn has_any_favorites(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.favorites WHERE user_id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

pub async fn find_favorite(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Option<FavoriteRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, context_id, context_type, root_account_id
         FROM public.favorites
         WHERE user_id = $1 AND context_type = $2 AND context_id = $3
         LIMIT 1",
    )
    .bind(user_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

pub async fn create_or_find_favorite(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<FavoriteRow, sqlx::Error> {
    sqlx::query(
        "INSERT INTO public.favorites (user_id, context_id, context_type, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         ON CONFLICT (user_id, context_id, context_type) DO NOTHING",
    )
    .bind(user_id)
    .bind(context_id)
    .bind(context_type)
    .bind(root_account_id)
    .bind(now)
    .execute(pool)
    .await?;
    find_favorite(pool, user_id, context_type, context_id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn delete_favorite(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM public.favorites WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .map(drop)
}

pub async fn delete_favorites_by_type(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM public.favorites WHERE user_id = $1 AND context_type = $2")
        .bind(user_id)
        .bind(context_type)
        .execute(pool)
        .await
        .map(drop)
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub description: Option<String>,
    pub is_public: Option<bool>,
    pub join_level: Option<String>,
    pub group_category_id: Option<i64>,
    pub max_membership: Option<i32>,
    pub created_at: NaiveDateTime,
    pub context_id: i64,
    pub context_type: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub storage_quota: Option<i64>,
    pub avatar_attachment_id: Option<i64>,
    pub leader_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub non_collaborative: bool,
    pub workflow_state: String,
}

pub async fn find_group(pool: &PgPool, id: i64) -> Result<Option<GroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, description, is_public, join_level, group_category_id, max_membership,
                created_at, context_id, context_type, account_id, root_account_id, storage_quota,
                avatar_attachment_id, leader_id, sis_source_id, sis_batch_id, non_collaborative,
                workflow_state
         FROM public.groups WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn user_active_groups(
    pool: &PgPool,
    user_id: i64,
    filter_ids: Option<&[i64]>,
) -> Result<Vec<GroupRow>, sqlx::Error> {
    match filter_ids {
        Some(ids) => {
            if ids.is_empty() {
                return Ok(vec![]);
            }
            sqlx::query_as(
                "SELECT g.id, g.name, g.description, g.is_public, g.join_level, g.group_category_id,
                        g.max_membership, g.created_at, g.context_id, g.context_type, g.account_id,
                        g.root_account_id, g.storage_quota, g.avatar_attachment_id, g.leader_id,
                        g.sis_source_id, g.sis_batch_id, g.non_collaborative, g.workflow_state
                 FROM public.groups g
                 JOIN public.group_memberships gm ON gm.group_id = g.id
                 WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted'
                   AND g.workflow_state <> 'deleted' AND g.id = ANY($2)
                 ORDER BY g.id",
            )
            .bind(user_id)
            .bind(ids)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT g.id, g.name, g.description, g.is_public, g.join_level, g.group_category_id,
                        g.max_membership, g.created_at, g.context_id, g.context_type, g.account_id,
                        g.root_account_id, g.storage_quota, g.avatar_attachment_id, g.leader_id,
                        g.sis_source_id, g.sis_batch_id, g.non_collaborative, g.workflow_state
                 FROM public.groups g
                 JOIN public.group_memberships gm ON gm.group_id = g.id
                 WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted'
                   AND g.workflow_state <> 'deleted'
                 ORDER BY g.id",
            )
            .bind(user_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn group_members_counts(pool: &PgPool, group_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT gm.group_id, count(*)::bigint
         FROM public.group_memberships gm
         JOIN public.users u ON u.id = gm.user_id
         WHERE gm.group_id = ANY($1)
           AND gm.workflow_state = 'accepted'
           AND u.workflow_state NOT IN ('deleted', 'rejected')
         GROUP BY gm.group_id",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

pub async fn group_has_submissions(pool: &PgPool, group_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT group_id FROM public.submissions
         WHERE group_id = ANY($1) AND submission_type IS NOT NULL",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

pub async fn group_category_roles(pool: &PgPool, cat_ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if cat_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, role FROM public.group_categories WHERE id = ANY($1)")
        .bind(cat_ids)
        .fetch_all(pool)
        .await
}

// ============================================================================
// Planner Notes
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PlannerNoteRow {
    pub id: i64,
    pub todo_date: Option<NaiveDateTime>,
    pub title: Option<String>,
    pub details: Option<String>,
    pub user_id: i64,
    pub course_id: Option<i64>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub linked_object_type: Option<String>,
    pub linked_object_id: Option<i64>,
}

pub async fn list_planner_notes(
    pool: &PgPool,
    user_id: i64,
    course_filter: Option<(&[i64], bool)>,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
) -> Result<Vec<PlannerNoteRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT pn.id, pn.todo_date, pn.title, pn.details, pn.user_id, pn.course_id,
                pn.workflow_state, pn.created_at, pn.updated_at,
                pn.linked_object_type, pn.linked_object_id
         FROM public.planner_notes pn
         LEFT JOIN public.courses c ON c.id = pn.course_id
         WHERE pn.user_id = $1
           AND pn.workflow_state <> 'deleted'
           AND (c.id IS NULL OR c.workflow_state <> 'deleted')",
    );
    let mut idx = 2;
    if let Some((cids, include_null)) = course_filter {
        if cids.is_empty() && !include_null {
            return Ok(vec![]);
        } else if cids.is_empty() && include_null {
            sql.push_str(" AND pn.course_id IS NULL");
        } else if include_null {
            sql.push_str(&format!(" AND (pn.course_id = ANY(${idx}) OR pn.course_id IS NULL)"));
            idx += 1;
        } else {
            sql.push_str(&format!(" AND pn.course_id = ANY(${idx})"));
            idx += 1;
        }
    }
    if start_at.is_some() {
        sql.push_str(&format!(" AND pn.todo_date >= ${idx}"));
        idx += 1;
    }
    if end_at.is_some() {
        sql.push_str(&format!(" AND pn.todo_date <= ${idx}"));
    }
    sql.push_str(" ORDER BY pn.id");
    let mut q = sqlx::query_as(&sql).bind(user_id);
    if let Some((cids, _)) = course_filter {
        if !cids.is_empty() {
            q = q.bind(cids);
        }
    }
    if let Some(s) = start_at {
        q = q.bind(s);
    }
    if let Some(e) = end_at {
        q = q.bind(e);
    }
    q.fetch_all(pool).await
}

pub async fn find_planner_note(
    pool: &PgPool,
    user_id: i64,
    id: i64,
) -> Result<Option<PlannerNoteRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, todo_date, title, details, user_id, course_id, workflow_state,
                created_at, updated_at, linked_object_type, linked_object_id
         FROM public.planner_notes WHERE user_id = $1 AND id = $2",
    )
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create_planner_note(
    pool: &PgPool,
    user_id: i64,
    title: &str,
    details: Option<&str>,
    course_id: Option<i64>,
    todo_date: NaiveDateTime,
    linked_object_type: Option<&str>,
    linked_object_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<PlannerNoteRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO public.planner_notes
           (user_id, title, details, course_id, todo_date, workflow_state,
            linked_object_type, linked_object_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, 'active', $6, $7, $8, $8)
         RETURNING id, todo_date, title, details, user_id, course_id, workflow_state,
                   created_at, updated_at, linked_object_type, linked_object_id",
    )
    .bind(user_id)
    .bind(title)
    .bind(details)
    .bind(course_id)
    .bind(todo_date)
    .bind(linked_object_type)
    .bind(linked_object_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_planner_note(
    pool: &PgPool,
    id: i64,
    title: &str,
    details: Option<&str>,
    course_id: Option<i64>,
    todo_date: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<PlannerNoteRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE public.planner_notes
         SET title = $2, details = $3, course_id = $4, todo_date = $5, updated_at = $6
         WHERE id = $1
         RETURNING id, todo_date, title, details, user_id, course_id, workflow_state,
                   created_at, updated_at, linked_object_type, linked_object_id",
    )
    .bind(id)
    .bind(title)
    .bind(details)
    .bind(course_id)
    .bind(todo_date)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn soft_delete_planner_note(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<PlannerNoteRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE public.planner_notes
         SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1
         RETURNING id, todo_date, title, details, user_id, course_id, workflow_state,
                   created_at, updated_at, linked_object_type, linked_object_id",
    )
    .bind(id)
    .bind(now)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Planner Overrides
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PlannerOverrideRow {
    pub id: i64,
    pub plannable_type: String,
    pub plannable_id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub marked_complete: Option<bool>,
    pub deleted_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub dismissed: Option<bool>,
}

pub async fn list_planner_overrides(pool: &PgPool, user_id: i64) -> Result<Vec<PlannerOverrideRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                deleted_at, created_at, updated_at, dismissed
         FROM public.planner_overrides
         WHERE user_id = $1 AND workflow_state = 'active'
         ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn all_planner_overrides_for_user(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<PlannerOverrideRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                deleted_at, created_at, updated_at, dismissed
         FROM public.planner_overrides
         WHERE user_id = $1
         ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_planner_override(
    pool: &PgPool,
    user_id: i64,
    id: i64,
) -> Result<Option<PlannerOverrideRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                deleted_at, created_at, updated_at, dismissed
         FROM public.planner_overrides
         WHERE user_id = $1 AND id = $2",
    )
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create_planner_override(
    pool: &PgPool,
    user_id: i64,
    plannable_type: &str,
    plannable_id: i64,
    marked_complete: bool,
    dismissed: bool,
    now: NaiveDateTime,
) -> Result<PlannerOverrideRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO public.planner_overrides
           (plannable_type, plannable_id, user_id, workflow_state, marked_complete, dismissed, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $5, $6, $6)
         RETURNING id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                   deleted_at, created_at, updated_at, dismissed",
    )
    .bind(plannable_type)
    .bind(plannable_id)
    .bind(user_id)
    .bind(marked_complete)
    .bind(dismissed)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_planner_override(
    pool: &PgPool,
    id: i64,
    marked_complete: bool,
    dismissed: bool,
    now: NaiveDateTime,
) -> Result<PlannerOverrideRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE public.planner_overrides
         SET marked_complete = $2, dismissed = $3, updated_at = $4
         WHERE id = $1
         RETURNING id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                   deleted_at, created_at, updated_at, dismissed",
    )
    .bind(id)
    .bind(marked_complete)
    .bind(dismissed)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn soft_delete_planner_override(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<PlannerOverrideRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE public.planner_overrides
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2
         WHERE id = $1
         RETURNING id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                   deleted_at, created_at, updated_at, dismissed",
    )
    .bind(id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Look up plannable metadata needed for `PlannerOverride#create` and `planner_override_json`.
#[derive(Clone, Debug)]
pub struct PlannableMeta {
    pub canonical_type: String,
    pub canonical_id: i64,
    pub json_type_override: Option<String>,
    pub associated_assignment_id: Option<i64>,
    pub has_module_tag: bool,
}

pub async fn resolve_plannable_for_override(
    pool: &PgPool,
    ruby_class: &str,
    plannable_id: i64,
) -> Result<Option<PlannableMeta>, sqlx::Error> {
    match ruby_class {
        "PlannerNote" => {
            let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.planner_notes WHERE id = $1)")
                .bind(plannable_id)
                .fetch_one(pool)
                .await?;
            Ok(exists.then(|| PlannableMeta {
                canonical_type: "PlannerNote".into(),
                canonical_id: plannable_id,
                json_type_override: None,
                associated_assignment_id: None,
                has_module_tag: false,
            }))
        }
        "CalendarEvent" => {
            let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.calendar_events WHERE id = $1)")
                .bind(plannable_id)
                .fetch_one(pool)
                .await?;
            Ok(exists.then(|| PlannableMeta {
                canonical_type: "CalendarEvent".into(),
                canonical_id: plannable_id,
                json_type_override: None,
                associated_assignment_id: None,
                has_module_tag: false,
            }))
        }
        "Assignment" | "SubAssignment" | "PeerReviewSubAssignment" => {
            let row: Option<(i64, Option<String>)> = sqlx::query_as(
                "SELECT id, type FROM public.assignments WHERE id = $1",
            )
            .bind(plannable_id)
            .fetch_optional(pool)
            .await?;
            let Some((id, sti)) = row else { return Ok(None) };
            // If Assignment, check link_to_submittable (quiz, discussion_topic, wiki_page)
            if ruby_class == "Assignment" && sti.is_none() {
                if let Some(qid) = sqlx::query_scalar::<_, i64>(
                    "SELECT id FROM public.quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
                )
                .bind(id)
                .fetch_optional(pool)
                .await?
                {
                    let has_tag: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = 'Quizzes::Quiz' AND content_id = $1 AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
                    )
                    .bind(qid)
                    .fetch_one(pool)
                    .await?;
                    return Ok(Some(PlannableMeta {
                        canonical_type: "Quizzes::Quiz".into(),
                        canonical_id: qid,
                        json_type_override: None,
                        associated_assignment_id: Some(id),
                        has_module_tag: has_tag,
                    }));
                }
                if let Some((tid, ttype, root_id)) = sqlx::query_as::<_, (i64, Option<String>, Option<i64>)>(
                    "SELECT id, type, root_topic_id FROM public.discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
                )
                .bind(id)
                .fetch_optional(pool)
                .await?
                {
                    let canon_id = root_id.unwrap_or(tid);
                    let has_tag: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = 'DiscussionTopic' AND content_id = $1 AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
                    )
                    .bind(canon_id)
                    .fetch_one(pool)
                    .await?;
                    return Ok(Some(PlannableMeta {
                        canonical_type: "DiscussionTopic".into(),
                        canonical_id: canon_id,
                        json_type_override: ttype,
                        associated_assignment_id: Some(id),
                        has_module_tag: has_tag,
                    }));
                }
                if let Some(pid) = sqlx::query_scalar::<_, i64>(
                    "SELECT id FROM public.wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
                )
                .bind(id)
                .fetch_optional(pool)
                .await?
                {
                    let has_tag: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = 'WikiPage' AND content_id = $1 AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
                    )
                    .bind(pid)
                    .fetch_one(pool)
                    .await?;
                    return Ok(Some(PlannableMeta {
                        canonical_type: "WikiPage".into(),
                        canonical_id: pid,
                        json_type_override: None,
                        associated_assignment_id: Some(id),
                        has_module_tag: has_tag,
                    }));
                }
            }
            let canon_type = sti.unwrap_or_else(|| "Assignment".into());
            let has_tag: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = 'Assignment' AND content_id = $1 AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
            )
            .bind(id)
            .fetch_one(pool)
            .await?;
            Ok(Some(PlannableMeta {
                canonical_type: canon_type.clone(),
                canonical_id: id,
                json_type_override: None,
                associated_assignment_id: if canon_type == "Assignment" { Some(id) } else { None },
                has_module_tag: has_tag,
            }))
        }
        "DiscussionTopic" | "Announcement" => {
            let row: Option<(i64, Option<String>, Option<i64>, Option<i64>)> = sqlx::query_as(
                "SELECT id, type, root_topic_id, assignment_id FROM public.discussion_topics WHERE id = $1",
            )
            .bind(plannable_id)
            .fetch_optional(pool)
            .await?;
            let Some((id, ttype, root_id, assign_id)) = row else { return Ok(None) };
            if ruby_class == "Announcement" && ttype.as_deref() != Some("Announcement") {
                return Ok(None);
            }
            let canon_id = root_id.unwrap_or(id);
            let has_tag: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = 'DiscussionTopic' AND content_id = $1 AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
            )
            .bind(canon_id)
            .fetch_one(pool)
            .await?;
            Ok(Some(PlannableMeta {
                canonical_type: "DiscussionTopic".into(),
                canonical_id: canon_id,
                json_type_override: ttype,
                associated_assignment_id: assign_id,
                has_module_tag: has_tag,
            }))
        }
        "WikiPage" => {
            let row: Option<(i64, Option<i64>)> = sqlx::query_as(
                "SELECT id, assignment_id FROM public.wiki_pages WHERE id = $1",
            )
            .bind(plannable_id)
            .fetch_optional(pool)
            .await?;
            let Some((id, assign_id)) = row else { return Ok(None) };
            let has_tag: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = 'WikiPage' AND content_id = $1 AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
            )
            .bind(id)
            .fetch_one(pool)
            .await?;
            Ok(Some(PlannableMeta {
                canonical_type: "WikiPage".into(),
                canonical_id: id,
                json_type_override: None,
                associated_assignment_id: assign_id,
                has_module_tag: has_tag,
            }))
        }
        "Quizzes::Quiz" => {
            let row: Option<(i64, Option<i64>)> = sqlx::query_as(
                "SELECT id, assignment_id FROM public.quizzes WHERE id = $1",
            )
            .bind(plannable_id)
            .fetch_optional(pool)
            .await?;
            let Some((id, assign_id)) = row else { return Ok(None) };
            let has_tag: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = 'Quizzes::Quiz' AND content_id = $1 AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
            )
            .bind(id)
            .fetch_one(pool)
            .await?;
            Ok(Some(PlannableMeta {
                canonical_type: "Quizzes::Quiz".into(),
                canonical_id: id,
                json_type_override: None,
                associated_assignment_id: assign_id,
                has_module_tag: has_tag,
            }))
        }
        "AssessmentRequest" => {
            let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.assessment_requests WHERE id = $1)")
                .bind(plannable_id)
                .fetch_one(pool)
                .await?;
            Ok(exists.then(|| PlannableMeta {
                canonical_type: "AssessmentRequest".into(),
                canonical_id: plannable_id,
                json_type_override: None,
                associated_assignment_id: None,
                has_module_tag: false,
            }))
        }
        _ => Ok(None),
    }
}

// ============================================================================
// Planner Items (planner#index)
// ============================================================================

/// `User#participating_student_course_ids`.
pub async fn participating_student_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state = 'active'
           AND (c.workflow_state = 'available' OR (c.workflow_state IN ('created', 'claimed') AND e.type = 'StudentViewEnrollment'))
           AND es.state = 'active'
           AND es.restricted_access IS NOT TRUE",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `User#participating_course_ids`.
pub async fn participating_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND e.workflow_state = 'active'
           AND (c.workflow_state = 'available' OR (c.workflow_state IN ('created', 'claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))
           AND es.state = 'active'
           AND es.restricted_access IS NOT TRUE",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `User#all_course_ids`.
pub async fn all_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM public.enrollments
         WHERE user_id = $1 AND workflow_state NOT IN ('rejected', 'deleted', 'inactive')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `User#cached_current_group_memberships_by_date.map(&:group_id)`.
pub async fn group_ids_for_todo_lists(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT gm.group_id
         FROM public.group_memberships gm
         JOIN public.groups g ON g.id = gm.group_id
         LEFT OUTER JOIN public.enrollments e
           ON e.user_id = gm.user_id AND e.course_id = g.context_id AND g.context_type = 'Course'
         LEFT OUTER JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE gm.user_id = $1
           AND gm.workflow_state = 'accepted'
           AND g.workflow_state <> 'deleted'
           AND COALESCE(es.state, 'active') IN ('invited', 'active')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn observer_course_ids(
    pool: &PgPool,
    observer_id: i64,
    associated_user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM public.enrollments
         WHERE user_id = $1 AND type = 'ObserverEnrollment'
           AND workflow_state = 'active' AND associated_user_id = $2",
    )
    .bind(observer_id)
    .bind(associated_user_id)
    .fetch_all(pool)
    .await
}

pub async fn any_visible_account_calendars(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.accounts WHERE workflow_state <> 'deleted' AND account_calendar_visible = true)",
    )
    .fetch_one(pool)
    .await
}

/// Fast existence check for planner collections in date range so empty responses
/// (the majority of planner/items requests!) can be served immediately, and
/// non-empty planner notes / simple items can be serialized accurately.
#[derive(Clone, Debug, Default)]
pub struct PlannerRangePresence {
    pub has_assignments: bool,
    pub has_quizzes: bool,
    pub has_wiki_pages: bool,
    pub has_discussion_topics: bool,
    pub has_calendar_events: bool,
    pub has_assessment_requests: bool,
}

pub async fn planner_range_presence(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    group_ids: &[i64],
    context_codes: &[String],
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Result<PlannerRangePresence, sqlx::Error> {
    let has_assignments = if course_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.assignments a
                LEFT JOIN public.submissions s ON s.assignment_id = a.id AND s.user_id = $1
                WHERE a.context_type = 'Course' AND a.context_id = ANY($2)
                  AND a.workflow_state = 'published'
                  AND COALESCE(s.cached_due_date, a.due_at) BETWEEN $3 AND $4
            )",
        )
        .bind(user_id)
        .bind(course_ids)
        .bind(start)
        .bind(end)
        .fetch_one(pool)
        .await?
    };

    let has_quizzes = if course_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.quizzes q
                WHERE q.context_type = 'Course' AND q.context_id = ANY($1)
                  AND q.workflow_state = 'available'
                  AND q.assignment_id IS NULL
                  AND (q.due_at IS NULL OR q.due_at BETWEEN $2 AND $3)
            )",
        )
        .bind(course_ids)
        .bind(start)
        .bind(end)
        .fetch_one(pool)
        .await?
    };

    let has_wiki_pages = if course_ids.is_empty() && group_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.wiki_pages wp
                WHERE wp.workflow_state IN ('active', 'published')
                  AND wp.todo_date BETWEEN $3 AND $4
                  AND ((wp.context_type = 'Course' AND wp.context_id = ANY($1))
                       OR (wp.context_type = 'Group' AND wp.context_id = ANY($2)))
            )",
        )
        .bind(course_ids)
        .bind(group_ids)
        .bind(start)
        .bind(end)
        .fetch_one(pool)
        .await?
    };

    let has_discussion_topics = if course_ids.is_empty() && group_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.discussion_topics dt
                WHERE dt.workflow_state = 'active'
                  AND ((dt.context_type = 'Course' AND dt.context_id = ANY($1))
                       OR (dt.context_type = 'Group' AND dt.context_id = ANY($2)))
                  AND (dt.todo_date BETWEEN $3 AND $4
                       OR (dt.type = 'Announcement' AND COALESCE(dt.posted_at, dt.delayed_post_at, dt.created_at) BETWEEN $3 AND $4))
            )",
        )
        .bind(course_ids)
        .bind(group_ids)
        .bind(start)
        .bind(end)
        .fetch_one(pool)
        .await?
    };

    let has_calendar_events = if context_codes.is_empty() && course_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.calendar_events ce
                WHERE ce.workflow_state IN ('active', 'locked')
                  AND ce.parent_calendar_event_id IS NULL
                  AND (ce.context_code = ANY($1) OR (ce.context_type = 'Course' AND ce.context_id = ANY($2)))
                  AND ((ce.start_at <= $4 AND COALESCE(ce.end_at, ce.start_at) >= $3)
                       OR (ce.start_at BETWEEN $3 AND $4))
            )",
        )
        .bind(context_codes)
        .bind(course_ids)
        .bind(start)
        .bind(end)
        .fetch_one(pool)
        .await?
    };

    let has_assessment_requests = if course_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.assessment_requests ar
                JOIN public.submissions s ON s.id = ar.assessor_asset_id
                WHERE ar.assessor_id = $1 AND s.course_id = ANY($2)
            )",
        )
        .bind(user_id)
        .bind(course_ids)
        .fetch_one(pool)
        .await?
    };

    Ok(PlannerRangePresence {
        has_assignments,
        has_quizzes,
        has_wiki_pages,
        has_discussion_topics,
        has_calendar_events,
        has_assessment_requests,
    })
}

/// Checks if `filter=new_activity` has any unread discussion topics or unread assignment submissions.
pub async fn planner_new_activity_exists(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    group_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    if course_ids.is_empty() && group_ids.is_empty() {
        return Ok(false);
    }
    let disc: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.discussion_topics dt
            LEFT JOIN public.discussion_topic_participants dtp
              ON dtp.discussion_topic_id = dt.id AND dtp.user_id = $1
            WHERE dt.workflow_state = 'active'
              AND ((dt.context_type = 'Course' AND dt.context_id = ANY($2))
                   OR (dt.context_type = 'Group' AND dt.context_id = ANY($3)))
              AND (dtp.id IS NULL OR dtp.workflow_state = 'unread' OR dtp.unread_entry_count > 0)
              AND (dt.todo_date BETWEEN $4 AND $5
                   OR COALESCE(dt.posted_at, dt.delayed_post_at, dt.created_at) BETWEEN $4 AND $5)
        )",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(group_ids)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await?;
    if disc {
        return Ok(true);
    }
    if course_ids.is_empty() {
        return Ok(false);
    }
    let sub: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.assignments a
            JOIN public.submissions s ON s.assignment_id = a.id
            JOIN public.content_participations cp
              ON cp.content_type = 'Submission' AND cp.content_id = s.id
             AND cp.user_id = $1 AND cp.workflow_state = 'unread'
            WHERE a.context_type = 'Course' AND a.context_id = ANY($2)
              AND a.workflow_state <> 'deleted'
              AND (a.muted IS NULL OR NOT a.muted)
        )",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_one(pool)
    .await?;
    Ok(sub)
}

pub async fn planner_notes_for_planner(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    include_null_course: bool,
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
) -> Result<Vec<PlannerNoteRow>, sqlx::Error> {
    if course_ids.is_empty() && !include_null_course {
        return Ok(vec![]);
    }
    let course_clause = if course_ids.is_empty() {
        "pn.course_id IS NULL"
    } else if include_null_course {
        "(pn.course_id = ANY($4) OR pn.course_id IS NULL)"
    } else {
        "pn.course_id = ANY($4)"
    };
    let comp_clause = match completion_filter {
        Some("incomplete_items") => {
            "AND NOT EXISTS (SELECT 1 FROM public.planner_overrides po WHERE po.plannable_type = 'PlannerNote' AND po.plannable_id = pn.id AND po.user_id = $1 AND po.marked_complete = true)"
        }
        Some("complete_items") => {
            "AND EXISTS (SELECT 1 FROM public.planner_overrides po WHERE po.plannable_type = 'PlannerNote' AND po.plannable_id = pn.id AND po.user_id = $1 AND po.marked_complete = true)"
        }
        _ => "",
    };
    let sql = format!(
        "SELECT pn.id, pn.todo_date, pn.title, pn.details, pn.user_id, pn.course_id,
                pn.workflow_state, pn.created_at, pn.updated_at,
                pn.linked_object_type, pn.linked_object_id
         FROM public.planner_notes pn
         WHERE pn.user_id = $1
           AND pn.workflow_state <> 'deleted'
           AND pn.todo_date BETWEEN $2 AND $3
           AND {course_clause}
           {comp_clause}
         ORDER BY pn.todo_date ASC, pn.created_at ASC, pn.id ASC"
    );
    let mut q = sqlx::query_as(&sql).bind(user_id).bind(start).bind(end);
    if !course_ids.is_empty() {
        q = q.bind(course_ids);
    }
    q.fetch_all(pool).await
}

// ============================================================================
// Activity Stream & Stream Summary
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct StreamSummaryRow {
    pub asset_type: String,
    pub notification_category: Option<String>,
    pub workflow_state: String,
    pub count: i64,
}

pub async fn stream_summary_counts(
    pool: &PgPool,
    user_id: i64,
    context: Option<(&str, i64)>,
    only_active_courses: Option<&[i64]>,
) -> Result<(Vec<StreamSummaryRow>, Vec<(String, i64)>), sqlx::Error> {
    let mut where_extra = String::new();
    if context.is_some() {
        where_extra.push_str(" AND sii.context_type = $2 AND sii.context_id = $3");
    } else if only_active_courses.is_some() {
        where_extra.push_str(" AND sii.context_type = 'Course' AND sii.context_id = ANY($2)");
    }

    let sql = format!(
        "SELECT si.asset_type, si.notification_category, COALESCE(sii.workflow_state, '') AS workflow_state, count(*)::bigint AS count
         FROM public.stream_item_instances sii
         INNER JOIN public.stream_items si ON si.id = sii.stream_item_id
         WHERE sii.user_id = $1 AND sii.hidden = false
           {where_extra}
         GROUP BY si.asset_type, si.notification_category, COALESCE(sii.workflow_state, '')"
    );
    let rows: Vec<StreamSummaryRow> = if let Some((ct, cid)) = context {
        sqlx::query_as(&sql).bind(user_id).bind(ct).bind(cid).fetch_all(pool).await?
    } else if let Some(cids) = only_active_courses {
        if cids.is_empty() {
            return Ok((vec![], vec![]));
        }
        sqlx::query_as(&sql).bind(user_id).bind(cids).fetch_all(pool).await?
    } else {
        sqlx::query_as(&sql).bind(user_id).fetch_all(pool).await?
    };

    let has_dt = rows.iter().any(|r| r.asset_type == "DiscussionTopic");
    let ann_rows: Vec<(String, i64)> = if has_dt {
        let ann_sql = format!(
            "SELECT COALESCE(sii.workflow_state, '') AS workflow_state, count(*)::bigint AS count
             FROM public.stream_item_instances sii
             INNER JOIN public.stream_items si ON si.id = sii.stream_item_id
             INNER JOIN public.discussion_topics dt ON dt.id = si.asset_id
             WHERE sii.user_id = $1 AND sii.hidden = false
               AND si.asset_type = 'DiscussionTopic'
               AND dt.type = 'Announcement'
               {where_extra}
             GROUP BY COALESCE(sii.workflow_state, '')"
        );
        if let Some((ct, cid)) = context {
            sqlx::query_as(&ann_sql).bind(user_id).bind(ct).bind(cid).fetch_all(pool).await?
        } else if let Some(cids) = only_active_courses {
            sqlx::query_as(&ann_sql).bind(user_id).bind(cids).fetch_all(pool).await?
        } else {
            sqlx::query_as(&ann_sql).bind(user_id).fetch_all(pool).await?
        }
    } else {
        vec![]
    };

    Ok((rows, ann_rows))
}

pub async fn hide_stream_item(pool: &PgPool, user_id: i64, stream_item_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.stream_item_instances SET hidden = true
         WHERE id = (SELECT id FROM public.stream_item_instances
                     WHERE user_id = $1 AND stream_item_id = $2
                     ORDER BY id LIMIT 1)",
    )
    .bind(user_id)
    .bind(stream_item_id)
    .execute(pool)
    .await
    .map(drop)
}

pub async fn hide_all_stream_items(pool: &PgPool, user_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.stream_item_instances SET hidden = true
         WHERE user_id = $1 AND hidden = false",
    )
    .bind(user_id)
    .execute(pool)
    .await
    .map(drop)
}

pub async fn has_visible_stream_items(
    pool: &PgPool,
    user_id: i64,
    context: Option<(&str, i64)>,
    only_active_courses: Option<&[i64]>,
) -> Result<bool, sqlx::Error> {
    if let Some((ct, cid)) = context {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.stream_item_instances
             WHERE user_id = $1 AND hidden = false AND context_type = $2 AND context_id = $3)",
        )
        .bind(user_id)
        .bind(ct)
        .bind(cid)
        .fetch_one(pool)
        .await
    } else if let Some(cids) = only_active_courses {
        if cids.is_empty() {
            return Ok(false);
        }
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.stream_item_instances
             WHERE user_id = $1 AND hidden = false AND context_type = 'Course' AND context_id = ANY($2))",
        )
        .bind(user_id)
        .bind(cids)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.stream_item_instances
             WHERE user_id = $1 AND hidden = false)",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
    }
}

// ============================================================================
// Missing submissions, Ignores, Todo counts
// ============================================================================

pub async fn missing_submissions_count(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    only_submittable: bool,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(0);
    }
    let lock_clause = if only_submittable {
        "AND (a.lock_at IS NULL OR a.lock_at > $3)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT count(*)::bigint
         FROM public.submissions s
         JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.user_id = $1
           AND a.context_id = ANY($2)
           AND s.workflow_state <> 'deleted'
           AND a.workflow_state = 'published'
           AND (s.late_policy_status IS NULL OR s.late_policy_status != 'none')
           AND s.excused IS NOT TRUE
           AND s.custom_grade_status_id IS NULL
           AND (s.late_policy_status IS DISTINCT FROM 'extended')
           AND NOT (
             s.late_policy_status IS DISTINCT FROM 'missing' AND NOT (
               s.cached_due_date IS NOT NULL
               AND $3 >= s.cached_due_date + CASE a.submission_types WHEN 'online_quiz' THEN interval '1 minute' ELSE interval '0 minutes' END
               AND s.submission_type IS NULL
               AND NOT (
                 s.cached_quiz_lti IS NOT TRUE AND
                 a.submission_types IN ('', 'none', 'not_graded', 'on_paper', 'wiki_page', 'external_tool', 'ams')
               )
               AND a.submission_types IS NOT NULL
               AND NOT (s.late_policy_status IS NULL AND s.grader_id IS NOT NULL)
             )
           )
           {lock_clause}"
    );
    sqlx::query_scalar(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn asset_exists_for_ignore(
    pool: &PgPool,
    asset_type: &str,
    asset_id: i64,
) -> Result<bool, sqlx::Error> {
    match asset_type {
        "Assignment" | "SubAssignment" | "PeerReviewSubAssignment" => {
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.assignments WHERE id = $1)")
                .bind(asset_id)
                .fetch_one(pool)
                .await
        }
        "Quizzes::Quiz" => {
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.quizzes WHERE id = $1)")
                .bind(asset_id)
                .fetch_one(pool)
                .await
        }
        "AssessmentRequest" => {
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.assessment_requests WHERE id = $1)")
                .bind(asset_id)
                .fetch_one(pool)
                .await
        }
        _ => Ok(false),
    }
}

pub async fn upsert_ignore(
    pool: &PgPool,
    user_id: i64,
    asset_type: &str,
    asset_id: i64,
    purpose: &str,
    permanent: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO public.ignores (asset_type, asset_id, user_id, purpose, permanent, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $6)
         ON CONFLICT (asset_id, asset_type, user_id, purpose)
         DO UPDATE SET permanent = EXCLUDED.permanent",
    )
    .bind(asset_type)
    .bind(asset_id)
    .bind(user_id)
    .bind(purpose)
    .bind(permanent)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
}

// ============================================================================
// History (page_views + asset_user_accesses)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct HistoryPageViewRow {
    pub url: Option<String>,
    pub created_at: NaiveDateTime,
    pub interaction_seconds: Option<f64>,
    pub asset_user_access_id: Option<i64>,
    pub real_user_id: Option<i64>,
}

pub async fn history_page_views(
    pool: &PgPool,
    user_id: i64,
    oldest: NaiveDateTime,
    limit: i64,
    offset: i64,
) -> Result<Vec<HistoryPageViewRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT url, created_at, interaction_seconds, asset_user_access_id, real_user_id
         FROM public.page_views
         WHERE user_id = $1 AND created_at > $2
         ORDER BY created_at DESC
         LIMIT $3 OFFSET $4",
    )
    .bind(user_id)
    .bind(oldest)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssetUserAccessRow {
    pub id: i64,
    pub asset_code: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub asset_category: Option<String>,
    pub display_name: Option<String>,
}

pub async fn asset_user_accesses_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AssetUserAccessRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, asset_code, context_type, context_id, asset_category, display_name
         FROM public.asset_user_accesses
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn group_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM public.groups WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn account_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM public.accounts WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn user_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM public.users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

// ============================================================================
// Dashboard HTML facts (`GET /`, `GET /dashboard-sidebar`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct DashboardHtmlFacts {
    pub has_active_enrollment: bool,
    pub has_future_enrollment: bool,
    pub has_student_enrollment: bool,
    pub has_active_student_enrollment: bool,
    pub has_non_student_enrollment: bool,
    pub has_pending_invitations: bool,
    pub has_active_conferences: bool,
    pub pseudonym_login_count: Option<i32>,
}

pub async fn dashboard_html_facts(
    pool: &PgPool,
    user_id: i64,
    pseudonym_id: Option<i64>,
) -> Result<DashboardHtmlFacts, sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (
             SELECT 1 FROM public.enrollments e
             JOIN public.courses c ON c.id = e.course_id
             JOIN public.enrollment_states es ON es.enrollment_id = e.id
             WHERE e.user_id = $1 AND e.workflow_state = 'active'
               AND (c.workflow_state = 'available' OR (c.workflow_state IN ('created','claimed') AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))
               AND es.state = 'active' AND es.restricted_access IS NOT TRUE
           ) AS has_active_enrollment,
           EXISTS (
             SELECT 1 FROM public.enrollments e
             JOIN public.enrollment_states es ON es.enrollment_id = e.id
             WHERE e.user_id = $1 AND es.state IN ('active', 'pending_active') AND es.restricted_access IS NOT TRUE
           ) AS has_future_enrollment,
           EXISTS (
             SELECT 1 FROM public.enrollments e
             WHERE e.user_id = $1 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.workflow_state NOT IN ('rejected', 'inactive', 'deleted')
           ) AS has_student_enrollment,
           EXISTS (
             SELECT 1 FROM public.enrollments e
             WHERE e.user_id = $1 AND e.type = 'StudentEnrollment' AND e.workflow_state = 'active'
           ) AS has_active_student_enrollment,
           EXISTS (
             SELECT 1 FROM public.enrollments e
             WHERE e.user_id = $1 AND e.type NOT IN ('StudentEnrollment', 'StudentViewEnrollment', 'ObserverEnrollment')
               AND e.workflow_state NOT IN ('rejected', 'inactive', 'deleted')
           ) AS has_non_student_enrollment,
           EXISTS (
             SELECT 1 FROM public.enrollments e
             JOIN public.courses c ON c.id = e.course_id
             JOIN public.enrollment_states es ON es.enrollment_id = e.id
             WHERE e.user_id = $1 AND es.state = 'invited' AND es.restricted_access IS NOT TRUE
               AND c.workflow_state <> 'deleted'
           ) AS has_pending_invitations,
           EXISTS (
             SELECT 1 FROM public.web_conferences wc
             WHERE wc.started_at IS NOT NULL AND wc.ended_at IS NULL
           ) AS has_active_conferences,
           (SELECT login_count FROM public.pseudonyms WHERE id = $2) AS pseudonym_login_count",
    )
    .bind(user_id)
    .bind(pseudonym_id)
    .fetch_one(pool)
    .await
}

/// Look up an existing `manually_created_courses` sub-account without creating one.
pub async fn find_mcc_account_id(
    pool: &PgPool,
    root_account_id: i64,
    from_settings: Option<i64>,
) -> Result<Option<i64>, sqlx::Error> {
    if let Some(id) = from_settings {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM public.accounts
             WHERE id = $1 AND root_account_id = $2 AND parent_account_id = $2 AND workflow_state <> 'deleted'",
        )
        .bind(id)
        .bind(root_account_id)
        .fetch_optional(pool)
        .await?;
        if found.is_some() {
            return Ok(found);
        }
    }
    sqlx::query_scalar(
        "SELECT id FROM public.accounts
         WHERE parent_account_id = $1 AND name = 'Manually-Created Courses' AND workflow_state <> 'deleted'
         ORDER BY id LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

/// Create the `Manually-Created Courses` sub-account under `root_account_id`.
pub async fn create_mcc_account(
    pool: &PgPool,
    root_account_id: i64,
    uuid: &str,
    lti_guid: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.accounts
           (name, workflow_state, parent_account_id, root_account_id, external_status,
            uuid, lti_guid, created_at, updated_at)
         VALUES ('Manually-Created Courses', 'active', $1, $1, 'active', $2, $3, $4, $4)
         RETURNING id",
    )
    .bind(root_account_id)
    .bind(uuid)
    .bind(lti_guid)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_account_settings(
    pool: &PgPool,
    account_id: i64,
    settings_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.accounts SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(account_id)
        .bind(settings_yaml)
        .bind(now)
        .execute(pool)
        .await
        .map(drop)
}

pub async fn has_recent_feedback(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    since: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.submissions s
            JOIN public.assignments a ON a.id = s.assignment_id
            WHERE s.user_id = $1 AND s.course_id = ANY($2)
              AND s.workflow_state <> 'deleted'
              AND a.workflow_state = 'published'
              AND (
                (s.posted_at IS NOT NULL AND s.score IS NOT NULL AND GREATEST(s.submitted_at, s.created_at) > $3)
                OR (s.last_comment_at > $3)
              )
        )",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(since)
    .fetch_one(pool)
    .await
}

pub async fn has_any_upcoming_or_todo_for_sidebar(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    now: NaiveDateTime,
    one_week_ahead: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let has_cal: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.calendar_events ce
            WHERE ce.workflow_state IN ('active', 'locked')
              AND ce.parent_calendar_event_id IS NULL
              AND ((ce.context_type = 'User' AND ce.context_id = $1)
                   OR (ce.context_type = 'Course' AND ce.context_id = ANY($2)))
              AND ce.start_at BETWEEN $3 AND $4
        )",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(now)
    .bind(one_week_ahead)
    .fetch_one(pool)
    .await?;
    if has_cal {
        return Ok(true);
    }
    if course_ids.is_empty() {
        return Ok(false);
    }
    let has_assign: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.assignments a
            WHERE a.context_type = 'Course' AND a.context_id = ANY($1)
              AND a.workflow_state <> 'deleted'
        )",
    )
    .bind(course_ids)
    .fetch_one(pool)
    .await?;
    if has_assign {
        return Ok(true);
    }
    let has_quiz: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.quizzes q
            WHERE q.context_type = 'Course' AND q.context_id = ANY($1)
              AND q.workflow_state <> 'deleted'
        )",
    )
    .bind(course_ids)
    .fetch_one(pool)
    .await?;
    Ok(has_quiz)
}
