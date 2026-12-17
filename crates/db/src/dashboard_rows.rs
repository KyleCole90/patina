//! Postgres queries for the `dashboard` route group: planner items/notes/overrides,
//! dashboard cards, favorites, course nicknames, dashboard positions, activity stream,
//! missing submissions, ignores, history, and dashboard HTML views.

use std::collections::HashMap;

use chrono::{NaiveDateTime, Timelike};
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

pub async fn user_is_pre_registered(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    let ws: Option<String> = sqlx::query_scalar(
        "SELECT workflow_state FROM public.users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(ws.as_deref() == Some("pre_registered"))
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET preferences = $1, updated_at = $2 WHERE id = $3")
        .bind(prefs_yaml)
        .bind(now)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// write-safety: `user.touch`; Rails' rerun touches it again
pub async fn touch_user(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    match sub_key {
        Some(sk) => {
            sqlx::query(
                "INSERT INTO user_preference_values (user_id, key, sub_key, value)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (user_id, key, sub_key) DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .bind(sk)
            .bind(value_yaml)
            .execute(&mut *scope.tx)
            .await
            .map(drop)
        }
        None => {
            sqlx::query(
                "INSERT INTO user_preference_values (user_id, key, sub_key, value)
                 VALUES ($1, $2, NULL, $3)
                 ON CONFLICT (user_id, key) WHERE sub_key IS NULL DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .bind(value_yaml)
            .execute(&mut *scope.tx)
            .await
            .map(drop)
        }
    }

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: Option<&str>,
) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let res = match sub_key {
        Some(sk) => {
            sqlx::query(
                "DELETE FROM user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key = $3",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .bind(sk)
            .execute(&mut *scope.tx)
            .await?
        }
        None => {
            sqlx::query(
                "DELETE FROM user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key IS NULL",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .execute(&mut *scope.tx)
            .await?
        }
    };
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_all_pref_values(pool: &PgPool, user_id: i64, key: &str) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let res = sqlx::query("DELETE FROM user_preference_values WHERE user_id = $1 AND key = $2")
        .bind(scope.stored(user_id)?)
        .bind(key)
        .execute(&mut *scope.tx)
        .await?;
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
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

/// User#temporary_invitations adds Enrollment.invited.for_email for each
/// active address. These are pending users, not matching pseudonym logins.
pub(crate) const TEMPORARY_INVITATIONS: &str = "
             SELECT e.id, own.id AS channel
             FROM public.communication_channels own
             JOIN public.communication_channels invited ON LOWER(invited.path) = LOWER(own.path)
             JOIN public.users u ON u.id = invited.user_id
             JOIN public.enrollments e ON e.user_id = u.id
             WHERE own.user_id = $1 AND own.workflow_state = 'active' AND own.path_type = 'email'
               AND invited.workflow_state = 'unconfirmed' AND invited.path_type = 'email'
               AND u.id <> own.user_id AND u.workflow_state = 'creation_pending'
               AND e.workflow_state = 'invited'";

/// StudentEnrollment.active_by_date, without student view enrollments.
pub async fn dashboard_student_courses(pool: &PgPool, user: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1 AND e.type = 'StudentEnrollment' AND es.state = 'active'",
    )
    .bind(user)
    .fetch_all(pool)
    .await
}

/// Services::Athena.user_authenticated? checks for an active access
/// token belonging to the configured developer key.
pub async fn dashboard_agent_authenticated(
    pool: &PgPool,
    user: i64,
    key: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.access_tokens t
         JOIN public.developer_keys k ON k.id = t.developer_key_id
         WHERE t.user_id = $1 AND k.id = $2 AND t.workflow_state <> 'deleted'
           AND (t.permanent_expires_at IS NULL OR t.permanent_expires_at > $3))",
    )
    .bind(user)
    .bind(key)
    .bind(now)
    .fetch_one(pool)
    .await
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
    // Only the current list appends temporary invitations. DISTINCT ON
    // must keep a real enrollment if the course was already in that list.
    let temporary = if favorite_ids.is_none() {
        format!("OR enrollments.id IN (SELECT id FROM ({TEMPORARY_INVITATIONS}) pending)")
    } else {
        String::new()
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
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = enrollments.id
         LEFT JOIN public.enrollment_terms et ON et.id = courses.enrollment_term_id
         LEFT JOIN public.roles r ON r.id = enrollments.role_id
         LEFT JOIN public.wikis w ON w.id = courses.wiki_id
         LEFT JOIN public.wiki_pages wp ON wp.wiki_id = w.id AND wp.url = w.front_page_url AND wp.workflow_state <> 'deleted'
         WHERE (courses.workflow_state <> 'deleted'
           AND enrollments.user_id = $1
           AND es.restricted_access = false
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
           AND {current_and_invited}
           {observee_cond}
           {fav_cond})
           {temporary}
         ORDER BY courses.id, (enrollments.user_id = $1) DESC, ({type_rank}), ({state_rank}), enrollments.id"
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

async fn temporary_invitation_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(&format!("SELECT DISTINCT id FROM ({TEMPORARY_INVITATIONS}) invitations ORDER BY id"))
        .bind(user_id)
        .fetch_all(pool)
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
) -> Result<Vec<Option<String>>, sqlx::Error> {
    // `ObserverEnrollment.observed_students(course, user).keys.map(&:name)`:
    // users in the order of Rails' unordered query, which runs verbatim
    let user_ids: Vec<i64> = sqlx::query(
        "SELECT \"enrollments\".* FROM \"public\".\"enrollments\" WHERE \"enrollments\".\"course_id\" = $1 \
         AND (enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
         AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment')) \
         AND \"enrollments\".\"user_id\" IN (SELECT \"enrollments\".\"associated_user_id\" FROM \"public\".\"enrollments\" \
         WHERE \"enrollments\".\"type\" = 'ObserverEnrollment' AND \"enrollments\".\"course_id\" = $1 \
         AND (enrollments.workflow_state NOT IN ('rejected', 'deleted')) AND \"enrollments\".\"user_id\" = $2 \
         AND \"enrollments\".\"associated_user_id\" IS NOT NULL)",
    )
    .bind(course_id)
    .bind(observer_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| sqlx::Row::try_get::<i64, _>(r, "user_id"))
    .collect::<Result<_, _>>()?;
    let mut seen = Vec::new();
    for id in user_ids {
        if !seen.contains(&id) {
            seen.push(id);
        }
    }
    let names: HashMap<i64, Option<String>> =
        sqlx::query_as::<_, (i64, Option<String>)>("SELECT id, name FROM public.users WHERE id = ANY($1)")
        .bind(&seen)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
    Ok(seen.iter().map(|id| names.get(id).cloned().flatten()).collect())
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
    { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query(
        "INSERT INTO favorites (user_id, context_id, context_type, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         ON CONFLICT (user_id, context_id, context_type) DO NOTHING",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(context_id)?)
    .bind(context_type)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    find_favorite(pool, user_id, context_type, context_id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

pub async fn delete_favorite(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("DELETE FROM favorites WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_favorites_by_type(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("DELETE FROM favorites WHERE user_id = $1 AND context_type = $2")
        .bind(scope.stored(user_id)?)
        .bind(context_type)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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
    pub todo_date: Option<crate::civil_date::WideTime>,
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

/// PlannerNotesController#create scopes find_by! to the supplied course.
/// An Announcement is a DiscussionTopic with an STI discriminator.
pub async fn planner_link_title(
    pool: &PgPool,
    class: &str,
    course_id: i64,
    id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let (table, filter) = match class {
        "Assignment" => ("assignments", ""),
        "DiscussionTopic" => ("discussion_topics", ""),
        "Announcement" => ("discussion_topics", " AND type = 'Announcement'"),
        "WikiPage" => ("wiki_pages", ""),
        _ => return Ok(None),
    };
    let sql = format!(
        "SELECT COALESCE(title, '') FROM public.{table}
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2{filter}"
    );
    sqlx::query_scalar(&sql).bind(id).bind(course_id).fetch_optional(pool).await
}

pub async fn create_planner_note(
    pool: &PgPool,
    user_id: i64,
    title: &str,
    details: Option<&str>,
    course_id: Option<i64>,
    todo_date: crate::civil_date::WideTime,
    linked_object_type: Option<&str>,
    linked_object_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<PlannerNoteRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let mut __res: PlannerNoteRow = {
    sqlx::query_as(
        "INSERT INTO planner_notes
           (user_id, title, details, course_id, todo_date, workflow_state,
            linked_object_type, linked_object_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, 'active', $6, $7, $8, $8)
         RETURNING id, todo_date, title, details, user_id, course_id, workflow_state,
                   created_at, updated_at, linked_object_type, linked_object_id",
    )
    .bind(scope.stored(user_id)?)
    .bind(title)
    .bind(details)
    .bind(scope.stored_opt(course_id)?)
    .bind(todo_date)
    .bind(linked_object_type)
    .bind(scope.stored_opt(linked_object_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.course_id = scope.returned_opt(__res.course_id)?;
    __res.linked_object_id = scope.returned_opt(__res.linked_object_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_planner_note(
    pool: &PgPool,
    id: i64,
    title: &str,
    details: Option<&str>,
    course_id: Option<i64>,
    todo_date: crate::civil_date::WideTime,
    now: NaiveDateTime,
) -> Result<PlannerNoteRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: PlannerNoteRow = {
    sqlx::query_as(
        "UPDATE planner_notes
         SET title = $2, details = $3, course_id = $4, todo_date = $5, updated_at = $6
         WHERE id = $1
         RETURNING id, todo_date, title, details, user_id, course_id, workflow_state,
                   created_at, updated_at, linked_object_type, linked_object_id",
    )
    .bind(scope.stored(id)?)
    .bind(title)
    .bind(details)
    .bind(scope.stored_opt(course_id)?)
    .bind(todo_date)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.course_id = scope.returned_opt(__res.course_id)?;
    __res.linked_object_id = scope.returned_opt(__res.linked_object_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_planner_note(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<PlannerNoteRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: PlannerNoteRow = {
    sqlx::query_as(
        "UPDATE planner_notes
         SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1
         RETURNING id, todo_date, title, details, user_id, course_id, workflow_state,
                   created_at, updated_at, linked_object_type, linked_object_id",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.course_id = scope.returned_opt(__res.course_id)?;
    __res.linked_object_id = scope.returned_opt(__res.linked_object_id)?;
    scope.tx.commit().await?;
    Ok(__res)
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let mut __res: PlannerOverrideRow = {
    sqlx::query_as(
        "INSERT INTO planner_overrides
           (plannable_type, plannable_id, user_id, workflow_state, marked_complete, dismissed, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $5, $6, $6)
         RETURNING id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                   deleted_at, created_at, updated_at, dismissed",
    )
    .bind(plannable_type)
    .bind(scope.stored(plannable_id)?)
    .bind(scope.stored(user_id)?)
    .bind(marked_complete)
    .bind(dismissed)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.plannable_id = scope.returned(__res.plannable_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_planner_override(
    pool: &PgPool,
    id: i64,
    marked_complete: bool,
    dismissed: bool,
    now: NaiveDateTime,
) -> Result<PlannerOverrideRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: PlannerOverrideRow = {
    sqlx::query_as(
        "UPDATE planner_overrides
         SET marked_complete = $2, dismissed = $3, updated_at = $4
         WHERE id = $1
         RETURNING id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                   deleted_at, created_at, updated_at, dismissed",
    )
    .bind(scope.stored(id)?)
    .bind(marked_complete)
    .bind(dismissed)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.plannable_id = scope.returned(__res.plannable_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_planner_override(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<PlannerOverrideRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: PlannerOverrideRow = {
    sqlx::query_as(
        "UPDATE planner_overrides
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2
         WHERE id = $1
         RETURNING id, plannable_type, plannable_id, user_id, workflow_state, marked_complete,
                   deleted_at, created_at, updated_at, dismissed",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.plannable_id = scope.returned(__res.plannable_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `item.context_module_tags` (`PlannerApiHelper#mark_doneable_tag`):
/// `(tag id, context_module_id, module completion_requirements)`; the module
/// columns are NULL when the tag's module row is missing.
pub async fn module_tags_with_requirements(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Vec<(i64, Option<i64>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, cm.id, cm.completion_requirements
         FROM public.content_tags t
         LEFT JOIN public.context_modules cm ON cm.id = t.context_module_id
         WHERE t.content_type = $1 AND t.content_id = $2
           AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
         ORDER BY t.id",
    )
    .bind(content_type)
    .bind(content_id)
    .fetch_all(pool)
    .await
}

/// Look up plannable metadata needed for `PlannerOverride#create` and `planner_override_json`.
#[derive(Clone, Debug)]
pub struct PlannableMeta {
    pub canonical_type: String,
    pub canonical_id: i64,
    pub json_type_override: Option<String>,
    pub associated_assignment_id: Option<i64>,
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
                    return Ok(Some(PlannableMeta {
                        canonical_type: "Quizzes::Quiz".into(),
                        canonical_id: qid,
                        json_type_override: None,
                        associated_assignment_id: Some(id),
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
                    return Ok(Some(PlannableMeta {
                        canonical_type: "DiscussionTopic".into(),
                        canonical_id: canon_id,
                        json_type_override: ttype,
                        associated_assignment_id: Some(id),
                    }));
                }
                if let Some(pid) = sqlx::query_scalar::<_, i64>(
                    "SELECT id FROM public.wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
                )
                .bind(id)
                .fetch_optional(pool)
                .await?
                {
                    return Ok(Some(PlannableMeta {
                        canonical_type: "WikiPage".into(),
                        canonical_id: pid,
                        json_type_override: None,
                        associated_assignment_id: Some(id),
                    }));
                }
            }
            let canon_type = sti.unwrap_or_else(|| "Assignment".into());
            Ok(Some(PlannableMeta {
                canonical_type: canon_type.clone(),
                canonical_id: id,
                json_type_override: None,
                associated_assignment_id: if canon_type == "Assignment" { Some(id) } else { None },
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
            Ok(Some(PlannableMeta {
                canonical_type: "DiscussionTopic".into(),
                canonical_id: canon_id,
                json_type_override: ttype,
                associated_assignment_id: assign_id,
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
            Ok(Some(PlannableMeta {
                canonical_type: "WikiPage".into(),
                canonical_id: id,
                json_type_override: None,
                associated_assignment_id: assign_id,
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
            Ok(Some(PlannableMeta {
                canonical_type: "Quizzes::Quiz".into(),
                canonical_id: id,
                json_type_override: None,
                associated_assignment_id: assign_id,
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
    pub has_sub_assignments: bool,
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

    // Include section events and the user's reservations, whose context
    // is different from the course in the request.
    let has_calendar_events = !context_codes.is_empty() && sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.calendar_events ce
            WHERE ce.workflow_state <> 'deleted'
              AND (ce.context_code = ANY($1) OR string_to_array(ce.effective_context_code, ',') && $1)
              AND ce.start_at <= $3 AND ce.end_at >= $2
        )",
    )
    .bind(context_codes)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await?;

    let has_assessment_requests = if course_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.assessment_requests ar
                JOIN public.submissions sub ON sub.id = ar.asset_id AND ar.asset_type = 'Submission'
                JOIN public.assignments a ON a.id = sub.assignment_id
                JOIN public.submissions aa
                  ON aa.id = ar.assessor_asset_id AND aa.assignment_id = a.id
                JOIN public.enrollments e
                  ON e.user_id = ar.user_id AND e.course_id = aa.course_id
                 AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
                WHERE ar.assessor_id = $1
                  AND aa.course_id = ANY($2)
                  AND sub.workflow_state <> 'deleted'
                  AND a.workflow_state = 'published'
                  AND a.peer_reviews = TRUE
                  AND aa.cached_due_date > $3 AND aa.cached_due_date <= $4
            )",
        )
        .bind(user_id)
        .bind(course_ids)
        .bind(start)
        .bind(end)
        .fetch_one(pool)
        .await?
    };

    let has_sub_assignments = if course_ids.is_empty() {
        false
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM public.assignments a
                WHERE a.context_type = 'Course' AND a.context_id = ANY($1)
                  AND a.workflow_state = 'published'
                  AND a.type IN ('SubAssignment', 'PeerReviewSubAssignment')
            )",
        )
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
        has_sub_assignments,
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE stream_item_instances SET hidden = true
         WHERE id = (SELECT id FROM stream_item_instances
                     WHERE user_id = $1 AND stream_item_id = $2
                     ORDER BY id LIMIT 1)",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(stream_item_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn hide_all_stream_items(pool: &PgPool, user_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE stream_item_instances SET hidden = true
         WHERE user_id = $1 AND hidden = false",
    )
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StreamItemPageRow {
    pub instance_id: i64,
    pub instance_workflow_state: Option<String>,
    pub stream_item_id: Option<i64>,
    pub asset_type: Option<String>,
    pub asset_id: Option<i64>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub notification_category: Option<String>,
    pub data: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
}

/// Preload stream items from the shards named by the viewer's instances.
/// The instance lives on the viewer's shard. Local foreign keys on a remote
/// item have to be qualified before they can be used on the viewer's shard.
/// Schema names come from pg_namespace and are quoted by PostgreSQL.
async fn stream_source(
    pool: &PgPool, user: i64, context: Option<(&str, i64)>, active: Option<&[i64]>,
) -> Result<String, sqlx::Error> {
    use canvas_core::id::IDS_PER_SHARD;
    let shards: Vec<(i64, String)> = sqlx::query_as(
        "SELECT sh.id, quote_ident(n.nspname) FROM public.switchman_shards sh
         JOIN pg_namespace n ON n.nspname = sh.name
         WHERE NOT sh.\"default\" AND EXISTS (
           SELECT 1 FROM public.stream_item_instances i
           WHERE i.user_id = $1 AND NOT i.hidden AND i.stream_item_id / $2 = sh.id
             AND ($3::text IS NULL OR (i.context_type = $3 AND i.context_id = $4))
             AND ($5::bigint[] IS NULL OR (i.context_type = 'Course' AND i.context_id = ANY($5))))
         AND EXISTS (SELECT 1 FROM pg_class c WHERE c.relnamespace = n.oid AND c.relname = 'stream_items')",
    ).bind(user).bind(IDS_PER_SHARD)
        .bind(context.map(|c| c.0)).bind(context.map(|c| c.1))
        .bind(if context.is_none() { active } else { None })
        .fetch_all(pool).await?;
    if shards.is_empty() {
        return Ok("public.stream_items".into());
    }
    let home = crate::shards::default_shard_id(pool).await?;
    let mut source = String::from("(SELECT id, asset_type, asset_id, context_type, context_id, notification_category, data, created_at, updated_at FROM public.stream_items");
    for (id, schema) in shards {
        let base = id * IDS_PER_SHARD;
        let relative = |col: &str| format!(
            "CASE WHEN {col} < {IDS_PER_SHARD} THEN {base} + {col}
                  WHEN {col} / {IDS_PER_SHARD} = {home} THEN {col} % {IDS_PER_SHARD}
                  ELSE {col} END"
        );
        source.push_str(&format!(
            " UNION ALL SELECT {base} + id, asset_type, {}, context_type, {}, notification_category,
              data, created_at, updated_at FROM {schema}.stream_items",
            relative("asset_id"), relative("context_id")
        ));
    }
    source.push(')');
    Ok(source)
}

/// The activity stream's `submissions.user_id = ?` filter.
pub enum SubmissionUser {
    /// Only submissions with comments.
    Any,
    /// Also `user_id = value`, the value as Rails quoted it: text with the
    /// cast Postgres applies to that literal, or `NULL`.
    Is(Option<(String, LiteralCast)>),
}

/// How Postgres reads a quoted literal compared with a bigint column.
#[derive(Clone, Copy)]
pub enum LiteralCast {
    /// `'12'`: an unknown literal, read as bigint (and raising when it isn't one).
    Bigint,
    /// `12` or `1.5`: a numeric literal.
    Numeric,
    /// `TRUE`: a boolean, which bigint can't be compared with.
    Boolean,
}

impl LiteralCast {
    fn sql(self) -> &'static str {
        match self {
            LiteralCast::Bigint => "bigint",
            LiteralCast::Numeric => "numeric",
            LiteralCast::Boolean => "boolean",
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn visible_stream_items_page(
    pool: &PgPool,
    user_id: i64,
    context: Option<(&str, i64)>,
    only_active_courses: Option<&[i64]>,
    asset_types: Option<&[String]>,
    submission_filter: Option<SubmissionUser>,
    notif_categories: Option<(&[String], bool)>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<StreamItemPageRow>), sqlx::Error> {
    visible_stream_items_with_groups(pool, user_id, context, &[], only_active_courses, asset_types,
        submission_filter, notif_categories, limit, offset).await
}

/// The course feed includes the viewer's groups in the same ordered,
/// limited list as the course items.
pub async fn visible_stream_items_with_groups(
    pool: &PgPool,
    user_id: i64,
    context: Option<(&str, i64)>,
    groups: &[i64],
    only_active_courses: Option<&[i64]>,
    asset_types: Option<&[String]>,
    submission_filter: Option<SubmissionUser>,
    notif_categories: Option<(&[String], bool)>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<StreamItemPageRow>), sqlx::Error> {
    if let Some(cids) = only_active_courses
        && context.is_none()
        && cids.is_empty()
    {
        return Ok((0, vec![]));
    }
    // notification_categories explicitly eager-loads on the current shard.
    let source = if notif_categories.is_some() {
        "public.stream_items".into()
    } else {
        stream_source(pool, user_id, context.filter(|_| groups.is_empty()), only_active_courses).await?
    };
    // filtered_stream_item_ids only appends for a scalar Submission.
    if source != "public.stream_items" && asset_types.is_some()
        && !matches!(asset_types, Some([kind]) if kind == "Submission" && submission_filter.is_some())
    {
        return Ok((0, vec![]));
    }
    let inner_join = asset_types.is_some() || notif_categories.is_some();
    let join_kw = if inner_join { "INNER JOIN" } else { "LEFT JOIN" };

    let mut qb_count = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "SELECT count(*)::bigint FROM public.stream_item_instances sii \
         {join_kw} {source} si ON si.id = sii.stream_item_id \
         WHERE sii.user_id = "
    ));
    qb_count.push_bind(user_id);
    qb_count.push(" AND sii.hidden = false");

    let mut qb_rows = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "SELECT sii.id AS instance_id, sii.workflow_state AS instance_workflow_state, \
         si.id AS stream_item_id, si.asset_type, si.asset_id, si.context_type, si.context_id, \
         si.notification_category, si.data, si.created_at, si.updated_at \
         FROM public.stream_item_instances sii \
         {join_kw} {source} si ON si.id = sii.stream_item_id \
         WHERE sii.user_id = "
    ));
    qb_rows.push_bind(user_id);
    qb_rows.push(" AND sii.hidden = false");

    if let Some((ct, cid)) = context {
        for query in [&mut qb_count, &mut qb_rows] {
            query.push(" AND ((sii.context_type = ").push_bind(ct);
            query.push(" AND sii.context_id = ").push_bind(cid).push(")");
            if !groups.is_empty() {
                query.push(" OR (sii.context_type = 'Group' AND sii.context_id = ANY(").push_bind(groups).push("))");
            }
            query.push(")");
        }
    } else if let Some(cids) = only_active_courses {
        qb_count.push(" AND sii.context_type = 'Course' AND sii.context_id = ANY(").push_bind(cids).push(")");
        qb_rows.push(" AND sii.context_type = 'Course' AND sii.context_id = ANY(").push_bind(cids).push(")");
    }

    if let Some(types) = asset_types {
        qb_count.push(" AND si.asset_type = ANY(").push_bind(types).push(")");
        qb_rows.push(" AND si.asset_type = ANY(").push_bind(types).push(")");
    }

    if let Some(user) = &submission_filter {
        for query in [&mut qb_count, &mut qb_rows] {
            query.push(" AND EXISTS (SELECT 1 FROM public.submissions s WHERE s.id = si.asset_id \
                        AND s.workflow_state <> 'deleted' AND s.submission_comments_count > 0");
            if let SubmissionUser::Is(value) = user {
                match value {
                    Some((text, cast)) => {
                        query.push(" AND s.user_id = ").push_bind(text.clone()).push(format!("::{}", cast.sql()));
                    }
                    None => {
                        query.push(" AND s.user_id = NULL");
                    }
                }
            }
            query.push(")");
        }
    }

    if let Some((cats, include_null)) = notif_categories {
        match (cats.is_empty(), include_null) {
            (true, false) => return Ok((0, vec![])),
            (true, true) => {
                qb_count.push(" AND si.notification_category IS NULL");
                qb_rows.push(" AND si.notification_category IS NULL");
            }
            (false, false) => {
                qb_count.push(" AND si.notification_category = ANY(").push_bind(cats).push(")");
                qb_rows.push(" AND si.notification_category = ANY(").push_bind(cats).push(")");
            }
            (false, true) => {
                qb_count.push(" AND (si.notification_category IS NULL OR si.notification_category = ANY(").push_bind(cats).push("))");
                qb_rows.push(" AND (si.notification_category IS NULL OR si.notification_category = ANY(").push_bind(cats).push("))");
            }
        }
    }

    qb_rows.push(" ORDER BY sii.id DESC LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);

    let total: i64 = qb_count.build_query_scalar().fetch_one(pool).await?;
    let rows: Vec<StreamItemPageRow> = if total == 0 {
        vec![]
    } else {
        qb_rows.build_query_as().fetch_all(pool).await?
    };
    Ok((total, rows))
}

pub async fn conversation_participant_read_states(
    pool: &PgPool,
    user_id: i64,
    conversation_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if conversation_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT conversation_id, workflow_state
         FROM public.conversation_participants
         WHERE user_id = $1 AND conversation_id = ANY($2)",
    )
    .bind(user_id)
    .bind(conversation_ids)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AssessmentRequestStreamInfo {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub assignment_id: i64,
    pub assignment_title: Option<String>,
}

pub async fn assessment_request_stream_info(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AssessmentRequestStreamInfo>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ar.id, ar.user_id, a.context_id AS course_id,
                a.id AS assignment_id, a.title AS assignment_title
         FROM public.assessment_requests ar
         INNER JOIN public.submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission'
         INNER JOIN public.assignments a ON a.id = s.assignment_id
         WHERE ar.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DiscussionEntryStreamTopicInfo {
    pub course_id: Option<i64>,
    pub id: i64,
    pub require_initial_post: Option<bool>,
    pub anonymous_state: Option<String>,
}

pub async fn discussion_topic_stream_info(
    pool: &PgPool,
    topic_ids: &[i64],
) -> Result<Vec<DiscussionEntryStreamTopicInfo>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, require_initial_post, anonymous_state,
                CASE WHEN context_type = 'Course' THEN context_id END AS course_id
         FROM public.discussion_topics
         WHERE id = ANY($1)",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_short_names(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, COALESCE(NULLIF(short_name, ''), name, '')
         FROM public.users
         WHERE id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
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
           AND a.type = 'Assignment'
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO ignores (asset_type, asset_id, user_id, purpose, permanent, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $6)
         ON CONFLICT (asset_id, asset_type, user_id, purpose)
         DO UPDATE SET permanent = EXCLUDED.permanent",
    )
    .bind(asset_type)
    .bind(scope.stored(asset_id)?)
    .bind(scope.stored(user_id)?)
    .bind(purpose)
    .bind(permanent)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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

/// AssetUserAccess#asset_display_name for a stale name equal to its asset
/// code. Context.find_asset_by_asset_string checks both polymorphic columns
/// where present. Missing records clear the label, untitled ones keep it.
pub async fn history_asset_name(pool: &PgPool, access: &AssetUserAccessRow) -> Result<Option<String>, sqlx::Error> {
    let code = access.asset_code.as_deref().unwrap_or_default();
    let Some((kind, raw)) = code.rsplit(':').next().and_then(|s| s.rsplit_once('_')) else { return Ok(None) };
    let Ok(id) = raw.parse::<i64>() else { return Ok(None) };
    if kind == "enrollment" {
        return sqlx::query_scalar("SELECT u.name FROM public.enrollments e JOIN public.users u ON u.id=e.user_id WHERE e.id=$1")
            .bind(id).fetch_optional(pool).await;
    }
    let (table, column, scoped) = match kind {
        "announcement" | "discussion_topic" => ("discussion_topics", "title", true),
        "assessment_question" => ("assessment_questions", "name", true),
        "assessment_question_bank" => ("assessment_question_banks", "title", true),
        "assignment" => ("assignments", "title", true),
        "assignment_group" => ("assignment_groups", "name", true),
        "attachment" => ("attachments", "display_name", true),
        "calendar_event" => ("calendar_events", "title", true),
        "collaboration" => ("collaborations", "title", true),
        "content_tag" => ("content_tags", "title", true),
        "context_external_tool" => ("context_external_tools", "name", true),
        "context_module" => ("context_modules", "name", true),
        "discussion_entry" => ("discussion_entries", "NULL::text", false),
        "folder" => ("folders", "name", true),
        "learning_outcome" => ("learning_outcomes", "short_description", true),
        "learning_outcome_group" => ("learning_outcome_groups", "title", true),
        "media_object" => ("media_objects", "title", true),
        "progress" => ("progresses", "NULL::text", true),
        "quiz" => ("quizzes", "title", true),
        "quiz_group" => ("quiz_groups", "name", false),
        "quiz_question" => ("quiz_questions", "NULL::text", false),
        "quiz_submission" => ("quiz_submissions", "NULL::text", false),
        "rubric" => ("rubrics", "title", true),
        "rubric_association" => ("rubric_associations", "title", true),
        "submission" => ("submissions", "NULL::text", false),
        "web_conference" => ("web_conferences", "title", true),
        "wiki" => ("wikis", "title", false),
        "wiki_page" => ("wiki_pages", "title", true),
        "eportfolio" => ("eportfolios", "name", false),
        _ => return Ok(None),
    };
    let mut sql = format!("SELECT COALESCE({column}, $2) FROM public.{table} WHERE id=$1");
    if kind == "announcement" {
        sql.push_str(" AND type = 'Announcement'");
    }
    if scoped && access.context_id.is_some() {
        sql.push_str(" AND context_id=$3 AND context_type=$4");
    }
    let mut query = sqlx::query_scalar(&sql).bind(id).bind(code);
    if scoped && access.context_id.is_some() {
        query = query.bind(access.context_id).bind(&access.context_type);
    }
    query.fetch_optional(pool).await
}

pub async fn repair_history_labels(
    pool: &PgPool, repairs: &[(i64, Option<String>)], now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, repairs.first().map(|x| x.0).unwrap_or(0)).await?;
    let (ids, labels): (Vec<_>, Vec<_>) = repairs.iter().cloned().unzip();
    sqlx::query(
        "UPDATE asset_user_accesses a SET display_name = r.label, updated_at = $3
         FROM unnest($1::bigint[], $2::text[]) r(id, label)
         WHERE a.id = r.id AND a.display_name = a.asset_code",
    ).bind(ids).bind(labels).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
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
             WHERE e.user_id = $1 AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
               AND es.restricted_access IS NOT TRUE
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
    find_mcc_account_id_named(pool, root_account_id, from_settings, "Manually-Created Courses").await
}

pub async fn find_mcc_account_id_named(
    pool: &PgPool,
    root_account_id: i64,
    from_settings: Option<i64>,
    name: &str,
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
         WHERE parent_account_id = $1 AND name = $2 AND workflow_state <> 'deleted'
         ORDER BY id LIMIT 1",
    )
    .bind(root_account_id)
    .bind(name)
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
    create_mcc_account_named(pool, root_account_id, uuid, lti_guid, now, "Manually-Created Courses").await
}

pub async fn create_mcc_account_named(
    pool: &PgPool,
    root_account_id: i64,
    uuid: &str,
    lti_guid: &str,
    now: NaiveDateTime,
    name: &str,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO accounts
           (name, workflow_state, parent_account_id, root_account_id, external_status,
            uuid, lti_guid, stuck_sis_fields, created_at, updated_at)
         VALUES ($5, 'active', $1, $1, 'active', $2, $3,
                 'name,parent_account_id', $4, $4)
         RETURNING id",
    )
    .bind(scope.stored(root_account_id)?)
    .bind(uuid)
    .bind(lti_guid)
    .bind(now)
    .bind(name)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_account_settings(
    pool: &PgPool,
    account_id: i64,
    settings_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let __res = {
    sqlx::query("UPDATE accounts SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(account_id)?)
        .bind(settings_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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
            WHERE a.context_type = 'Course' AND a.context_id = ANY($2)
              AND a.workflow_state <> 'deleted'
              AND (
                a.moderated_grading = TRUE
                OR (a.workflow_state = 'published' AND (
                  (a.due_at >= $3 AND a.due_at <= $4)
                  OR EXISTS (
                    SELECT 1 FROM public.assignment_overrides ao
                    WHERE ao.assignment_id = a.id
                      AND ao.workflow_state = 'active'
                      AND ao.due_at_overridden = TRUE
                      AND ao.due_at >= $3 AND ao.due_at <= $4
                  )
                ))
                OR EXISTS (
                  SELECT 1 FROM public.submissions s
                  WHERE s.assignment_id = a.id
                    AND s.workflow_state <> 'deleted'
                    AND s.submission_type IS NOT NULL
                    AND COALESCE(s.excused, FALSE) = FALSE
                    AND (s.workflow_state = 'pending_review'
                         OR (s.workflow_state IN ('submitted', 'graded')
                             AND (s.score IS NULL OR s.grade_matches_current_submission = FALSE)))
                )
                OR EXISTS (
                  SELECT 1 FROM public.submissions s
                  WHERE s.assignment_id = a.id
                    AND s.user_id = $1
                    AND s.workflow_state <> 'deleted'
                    AND s.submission_type IS NULL
                    AND COALESCE(s.excused, FALSE) = FALSE
                    AND s.cached_due_date >= ($3 - interval '4 weeks')
                    AND s.cached_due_date <= $4
                )
              )
        )",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(now)
    .bind(one_week_ahead)
    .fetch_one(pool)
    .await?;
    if has_assign {
        return Ok(true);
    }
    let has_quiz: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.quizzes q
            WHERE q.context_type = 'Course' AND q.context_id = ANY($1)
              AND q.workflow_state = 'available'
              AND q.assignment_id IS NULL
              AND (
                (q.due_at >= $2 AND q.due_at <= $3)
                OR EXISTS (
                  SELECT 1 FROM public.assignment_overrides ao
                  WHERE ao.quiz_id = q.id
                    AND ao.workflow_state = 'active'
                    AND ao.due_at >= $2 AND ao.due_at <= $3
                )
              )
        )",
    )
    .bind(course_ids)
    .bind(now)
    .bind(one_week_ahead)
    .fetch_one(pool)
    .await?;
    if has_quiz {
        return Ok(true);
    }
    let has_pr: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.assessment_requests ar
            JOIN public.submissions s ON s.id = ar.assessor_asset_id
            WHERE ar.assessor_id = $1 AND s.course_id = ANY($2)
        )",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_one(pool)
    .await?;
    Ok(has_pr)
}

// ============================================================================
// Wave 3 additions: missing_submissions, todo_items, todo_item_count,
// upcoming_events, planner items, and course image attachments.
// ============================================================================

/// Resolve `GradingPeriod.for(course).find(&:current?)&.id` for each course.
pub async fn current_grading_period_ids_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
    now: NaiveDateTime,
) -> Result<HashMap<i64, Option<i64>>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let trunc_min = |dt: NaiveDateTime| {
        dt.with_second(0)
            .and_then(|d| d.with_nanosecond(0))
            .unwrap_or(dt)
    };
    let now_min = trunc_min(now);

    let course_gps: Vec<(i64, i64, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT gpg.course_id, gp.id, gp.start_date, gp.end_date
         FROM public.grading_periods gp
         JOIN public.grading_period_groups gpg ON gpg.id = gp.grading_period_group_id
         WHERE gpg.course_id = ANY($1)
           AND gpg.workflow_state <> 'deleted'
           AND gp.workflow_state <> 'deleted'
         ORDER BY gp.id ASC",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await?;

    let mut out: HashMap<i64, Option<i64>> = HashMap::with_capacity(course_ids.len());
    let mut has_course_gp: HashMap<i64, bool> = HashMap::new();
    for (cid, gp_id, start_date, end_date) in course_gps {
        has_course_gp.insert(cid, true);
        let entry = out.entry(cid).or_insert(None);
        if entry.is_none() && trunc_min(start_date) < now_min && now_min <= trunc_min(end_date) {
            *entry = Some(gp_id);
        }
    }

    let inherit_cids: Vec<i64> = course_ids
        .iter()
        .copied()
        .filter(|cid| !has_course_gp.contains_key(cid))
        .collect();
    if !inherit_cids.is_empty() {
        let term_gps: Vec<(i64, i64, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
            "SELECT c.id, gp.id, gp.start_date, gp.end_date
             FROM public.courses c
             JOIN public.enrollment_terms et ON et.id = c.enrollment_term_id
             JOIN public.grading_period_groups gpg ON gpg.id = et.grading_period_group_id
             JOIN public.grading_periods gp ON gp.grading_period_group_id = gpg.id
             WHERE c.id = ANY($1)
               AND gpg.workflow_state <> 'deleted'
               AND gp.workflow_state <> 'deleted'
             ORDER BY gp.id ASC",
        )
        .bind(&inherit_cids)
        .fetch_all(pool)
        .await?;
        for (cid, gp_id, start_date, end_date) in term_gps {
            let entry = out.entry(cid).or_insert(None);
            if entry.is_none() && trunc_min(start_date) < now_min && now_min <= trunc_min(end_date)
            {
                *entry = Some(gp_id);
            }
        }
    }
    for &cid in course_ids {
        out.entry(cid).or_insert(None);
    }
    Ok(out)
}

/// Returns assignment IDs for `users#missing_submissions` in `ORDER BY cached_due_date, id`.
pub async fn missing_submissions_assignment_ids(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    only_submittable: bool,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    missing_submissions_assignment_ids_with_gp(
        pool,
        user_id,
        course_ids,
        only_submittable,
        None,
        now,
    )
    .await
}

/// Returns assignment IDs for `users#missing_submissions`, optionally filtered by
/// `Submission.in_current_grading_period_for_courses`.
pub async fn missing_submissions_assignment_ids_with_gp(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    only_submittable: bool,
    current_gp: Option<&HashMap<i64, Option<i64>>>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let lock_clause = if only_submittable {
        "AND (a.unlock_at IS NULL OR a.unlock_at < $3) AND (a.lock_at IS NULL OR a.lock_at > $3)"
    } else {
        ""
    };
    let (gp_clause, unrestricted_cids, restricted_cids, restricted_gpids) =
        if let Some(gp_map) = current_gp {
            let mut unres = Vec::new();
            let mut rcids = Vec::new();
            let mut rgpids = Vec::new();
            for &cid in course_ids {
                match gp_map.get(&cid).copied().flatten() {
                    Some(gpid) => {
                        rcids.push(cid);
                        rgpids.push(gpid);
                    }
                    None => unres.push(cid),
                }
            }
            (
                "AND (
                   s.course_id = ANY($4)
                   OR EXISTS (
                     SELECT 1 FROM unnest($5::bigint[], $6::bigint[]) AS gp(cid, gpid)
                     WHERE s.course_id = gp.cid AND s.grading_period_id = gp.gpid
                   )
                 )",
                unres,
                rcids,
                rgpids,
            )
        } else {
            ("", Vec::new(), Vec::new(), Vec::new())
        };
    let sql = format!(
        "SELECT s.assignment_id
         FROM public.submissions s
         JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.user_id = $1
           AND a.context_id = ANY($2)
           AND a.type = 'Assignment'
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
           {lock_clause}
           {gp_clause}
         ORDER BY s.cached_due_date ASC NULLS LAST, s.id ASC"
    );
    let mut q = sqlx::query_scalar(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(now);
    if current_gp.is_some() {
        q = q
            .bind(&unrestricted_cids)
            .bind(&restricted_cids)
            .bind(&restricted_gpids);
    }
    q.fetch_all(pool).await
}

/// Courses where `user` has an active admin-type enrollment (`Course#user_is_admin?`).
pub async fn user_admin_course_ids(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT course_id
         FROM public.enrollments
         WHERE user_id = $1
           AND course_id = ANY($2)
           AND workflow_state = 'active'
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')",
    )
    .bind(user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Active root accounts' YAML `settings` that list `:k5_accounts:`.
pub async fn k5_root_account_settings(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT settings
         FROM public.accounts
         WHERE root_account_id = 0
           AND id != 0
           AND workflow_state <> 'deleted'
           AND settings LIKE '%k5_accounts:\n- %'",
    )
    .fetch_all(pool)
    .await
}

/// Whether `user` has any active/pending observer enrollment linked to a student.
pub async fn has_linked_observer_enrollments(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1
           FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
           WHERE e.user_id = $1
             AND e.type = 'ObserverEnrollment'
             AND e.associated_user_id IS NOT NULL
             AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Active or pending (non-restricted) enrollments for `ObserverEnrollmentsHelper#observed_users`:
/// returns `(has_own_enrollments, observed_users)` where `observed_users` are `(user_id, sortable_name)`.
pub async fn observer_k5_users(
    pool: &PgPool,
    user_id: i64,
) -> Result<(bool, Vec<(i64, Option<String>)>), sqlx::Error> {
    let has_own: bool = sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1
           FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
           WHERE e.user_id = $1
             AND es.restricted_access = false
             AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
             AND (e.type <> 'ObserverEnrollment' OR e.associated_user_id IS NULL)
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;

    let observed: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT u.id, u.sortable_name
         FROM public.users u
         WHERE u.id IN (
           SELECT DISTINCT e.associated_user_id
           FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
           WHERE e.user_id = $1
             AND e.type = 'ObserverEnrollment'
             AND e.associated_user_id IS NOT NULL
             AND es.restricted_access = false
             AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
           LIMIT 1000
         )
         ORDER BY u.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    Ok((has_own, observed))
}

/// Account IDs (including full ancestor chain) for the courses where `observer_id`
/// has an active-or-pending observer enrollment for `observed_user_id` (`K5::UserService`).
/// Returns `None` if there are no matching courses (so caller falls back to `observed_user`'s
/// own associations, matching `if @course_ids.present?`).
pub async fn observer_k5_course_account_ids(
    pool: &PgPool,
    observer_id: i64,
    observed_user_id: i64,
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    let course_acct_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT c.account_id
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.type = 'ObserverEnrollment'
           AND e.associated_user_id = $2
           AND es.restricted_access = false
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')",
    )
    .bind(observer_id)
    .bind(observed_user_id)
    .fetch_all(pool)
    .await?;

    if course_acct_ids.is_empty() {
        return Ok(None);
    }

    let chain_ids: Vec<i64> = sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
           SELECT a.id, a.parent_account_id
           FROM public.accounts a
           WHERE a.id = ANY($1)
           UNION
           SELECT p.id, p.parent_account_id
           FROM public.accounts p
           JOIN chain c ON c.parent_account_id = p.id
         )
         SELECT DISTINCT id FROM chain",
    )
    .bind(&course_acct_ids)
    .fetch_all(pool)
    .await?;

    Ok(Some(chain_ids))
}

/// Account IDs (including full ancestor chain) associated with `user` for `K5::UserService`.
pub async fn user_k5_associated_account_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE seed AS (
           SELECT DISTINCT c.account_id AS id
           FROM public.enrollments e
           JOIN public.enrollment_states es ON es.enrollment_id = e.id
           JOIN public.courses c ON c.id = e.course_id
           WHERE e.user_id = $1
             AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active', 'creation_pending')
             AND (e.type <> 'ObserverEnrollment' OR e.associated_user_id IS NULL)
           UNION
           SELECT DISTINCT au.account_id AS id
           FROM public.account_users au
           WHERE au.user_id = $1
             AND au.workflow_state = 'active'
         ),
         chain AS (
           SELECT a.id, a.parent_account_id
           FROM public.accounts a
           JOIN seed s ON s.id = a.id
           UNION
           SELECT p.id, p.parent_account_id
           FROM public.accounts p
           JOIN chain c ON c.parent_account_id = p.id
         )
         SELECT DISTINCT id FROM chain",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Active course image attachments `(id, context_id, uuid)` for `Course#image`.
pub async fn course_image_attachments(
    pool: &PgPool,
    attachment_ids: &[i64],
) -> Result<Vec<(i64, Option<i64>, Option<String>)>, sqlx::Error> {
    if attachment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, uuid::text
         FROM public.attachments
         WHERE id = ANY($1)
           AND context_type = 'Course'
           AND file_state <> 'deleted'",
    )
    .bind(attachment_ids)
    .fetch_all(pool)
    .await
}

/// All course IDs a user is enrolled in (any non-deleted enrollment, matching `@current_user.courses.pluck(:id)`).
pub async fn user_all_enrolled_course_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.workflow_state <> 'deleted'
           AND (
             c.workflow_state = 'available'
             OR (
               c.workflow_state <> 'deleted'
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
             )
           )",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Row returned by `todo_items` grading / submitting scopes.
#[derive(Clone, Debug, FromRow)]
pub struct TodoAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub course_name: Option<String>,
    pub course_short_name: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub sub_assignment_tag: Option<String>,
    pub parent_assignment_id: Option<i64>,
}

/// `UserLearningObjectScopes#assignments_needing_grading` (`scope_only: true`, ordered `due_at, id`).
pub async fn todo_assignments_needing_grading(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    checkpoint_enabled_courses: &[i64],
    is_sub_assignment: bool,
) -> Result<Vec<TodoAssignmentRow>, sqlx::Error> {
    let kind = if is_sub_assignment { "SubAssignment" } else { "Assignment" };
    grading_todos(pool, user_id, course_ids, checkpoint_enabled_courses, kind).await
}

pub async fn peer_review_grading_todos(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<TodoAssignmentRow>, sqlx::Error> {
    grading_todos(pool, user_id, course_ids, &[], "PeerReviewSubAssignment").await
}

async fn grading_todos(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    checkpoint_enabled_courses: &[i64],
    asset_type: &str,
) -> Result<Vec<TodoAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let is_sub_assignment = asset_type != "Assignment";
    let type_filter = if is_sub_assignment {
        "a.type = $3"
    } else {
        "(a.type IS NULL OR a.type = 'Assignment')"
    };
    let checkpoint_clause = if is_sub_assignment {
        ""
    } else if checkpoint_enabled_courses.is_empty() {
        ""
    } else {
        "AND NOT (a.context_id = ANY($4) AND a.has_sub_assignments = TRUE)"
    };
    let sql = format!(
        "SELECT a.id, a.context_id, c.name AS course_name, c.course_code AS course_short_name,
                a.due_at, NULL::timestamp AS cached_due_date, a.created_at, a.updated_at,
                COALESCE(a.type, 'Assignment') AS type, a.sub_assignment_tag, a.parent_assignment_id
         FROM public.assignments a
         JOIN public.courses c ON c.id = a.context_id
         JOIN public.enrollments ge
           ON ge.course_id = a.context_id
          AND ge.user_id = $1
          AND ge.workflow_state = 'active'
          AND ge.type IN ('TeacherEnrollment', 'TaEnrollment')
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state <> 'deleted'
           AND {type_filter}
           AND a.submission_types IS NOT NULL
           AND a.submission_types NOT IN ('', 'none', 'not_graded', 'on_paper', 'wiki_page')
           {checkpoint_clause}
           AND NOT EXISTS (
             SELECT 1 FROM public.ignores ig
             WHERE ig.asset_type = $3 AND ig.asset_id = a.id
               AND ig.user_id = $1 AND ig.purpose = 'grading'
           )
           AND EXISTS (
             SELECT 1
             FROM public.submissions s
             JOIN public.enrollments se
               ON se.user_id = s.user_id
              AND se.course_id = a.context_id
              AND se.workflow_state = 'active'
             WHERE s.assignment_id = a.id
               AND s.workflow_state <> 'deleted'
               AND s.submission_type IS NOT NULL
               AND (s.excused = false OR s.excused IS NULL)
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
               AND (ge.limit_privileges_to_course_section = false
                    OR se.course_section_id = ge.course_section_id)
           )
         GROUP BY a.id, c.id
         ORDER BY a.due_at ASC NULLS LAST, a.id ASC"
    );
    let mut q = sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(asset_type);
    if !is_sub_assignment && !checkpoint_enabled_courses.is_empty() {
        q = q.bind(checkpoint_enabled_courses);
    }
    q.fetch_all(pool).await
}

/// `UserLearningObjectScopes#assignments_needing_submitting` (`scope_only: true`, ordered `due_at, id`).
#[allow(clippy::too_many_arguments)]
pub async fn todo_assignments_needing_submitting(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    checkpoint_enabled_courses: &[i64],
    is_sub_assignment: bool,
    due_after: NaiveDateTime,
    due_before: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<Vec<TodoAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let type_filter = if is_sub_assignment {
        "a.type = 'SubAssignment'"
    } else {
        "(a.type IS NULL OR a.type = 'Assignment')"
    };
    let asset_type = if is_sub_assignment {
        "SubAssignment"
    } else {
        "Assignment"
    };
    let checkpoint_clause = if !is_sub_assignment && !checkpoint_enabled_courses.is_empty() {
        "AND NOT (a.context_id = ANY($7) AND a.has_sub_assignments = TRUE)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT a.id, a.context_id, c.name AS course_name, c.course_code AS course_short_name,
                a.due_at, s.cached_due_date, a.created_at, a.updated_at,
                COALESCE(a.type, 'Assignment') AS type, a.sub_assignment_tag, a.parent_assignment_id
         FROM public.assignments a
         JOIN public.courses c ON c.id = a.context_id
         JOIN public.submissions s
           ON s.assignment_id = a.id
          AND s.user_id = $1
          AND s.workflow_state <> 'deleted'
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state = 'published'
           AND a.suppress_assignment = FALSE
           AND {type_filter}
           AND s.cached_due_date >= $4
           AND s.cached_due_date <= $5
           AND (a.unlock_at IS NULL OR a.unlock_at < $6)
           AND (a.lock_at IS NULL OR a.lock_at > $6)
           AND (
             (a.submission_types IS NOT NULL
              AND a.submission_types NOT IN ('on_paper', 'external_tool', 'none', 'not_graded', 'wiki_page', 'peer_review'))
             OR s.cached_due_date > $6
           )
           AND NOT EXISTS (
             SELECT 1 FROM public.submissions s2
             WHERE s2.assignment_id = a.id
               AND s2.workflow_state <> 'deleted'
               AND (s2.submission_type IS NOT NULL OR s2.excused = true)
               AND s2.user_id = $1
           )
           AND NOT EXISTS (
             SELECT 1 FROM public.ignores ig
             WHERE ig.asset_type = $3 AND ig.asset_id = a.id
               AND ig.user_id = $1 AND ig.purpose = 'submitting'
           )
           {checkpoint_clause}
         ORDER BY a.due_at ASC NULLS LAST, a.id ASC"
    );
    let mut q = sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(asset_type)
        .bind(due_after)
        .bind(due_before)
        .bind(now);
    if !is_sub_assignment && !checkpoint_enabled_courses.is_empty() {
        q = q.bind(checkpoint_enabled_courses);
    }
    q.fetch_all(pool).await
}

/// `UserLearningObjectScopes#submissions_needing_grading_count`.
pub async fn submissions_needing_grading_count(
    pool: &PgPool,
    user_id: i64,
    manage_grades_course_ids: &[i64],
) -> Result<i64, sqlx::Error> {
    if manage_grades_course_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar(
        "SELECT count(*)::bigint
         FROM public.submissions s
         JOIN public.assignments a ON a.id = s.assignment_id
         JOIN public.enrollments se
           ON se.user_id = s.user_id
          AND se.course_id = a.context_id
          AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
          AND se.workflow_state = 'active'
         JOIN public.enrollments ge
           ON ge.course_id = a.context_id
          AND ge.user_id = $1
          AND ge.workflow_state = 'active'
          AND ge.type IN ('TeacherEnrollment', 'TaEnrollment')
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state = 'published'
           AND a.submission_types IS NOT NULL
           AND a.submission_types NOT IN ('', 'none', 'not_graded', 'on_paper', 'wiki_page')
           AND s.workflow_state <> 'deleted'
           AND s.submission_type IS NOT NULL
           AND (s.excused = false OR s.excused IS NULL)
           AND (s.workflow_state = 'pending_review'
                OR (s.workflow_state IN ('submitted', 'graded')
                    AND (s.score IS NULL OR s.grade_matches_current_submission = false)))
           AND (ge.limit_privileges_to_course_section = false
                OR ge.course_section_id = se.course_section_id)
           AND NOT EXISTS (
             SELECT 1 FROM public.ignores ig
             WHERE ig.asset_type = 'Assignment'
               AND ig.user_id = $1
               AND ig.purpose = 'grading'
               AND ig.asset_id = s.assignment_id
           )",
    )
    .bind(user_id)
    .bind(manage_grades_course_ids)
    .fetch_one(pool)
    .await
}

/// Checks if any ungraded quizzes needing submitting exist in `course_ids` (`due_after..=due_before`).
pub async fn ungraded_quizzes_needing_submitting_count(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    due_after: NaiveDateTime,
    due_before: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar(
        "SELECT count(DISTINCT q.id)::bigint
         FROM public.quizzes q
         WHERE q.context_type = 'Course'
           AND q.context_id = ANY($2)
           AND q.workflow_state = 'available'
           AND q.assignment_id IS NULL
           AND (q.unlock_at IS NULL OR q.unlock_at < $5)
           AND (q.lock_at IS NULL OR q.lock_at > $5)
           AND (
             (q.due_at >= $3 AND q.due_at <= $4)
             OR EXISTS (
               SELECT 1 FROM public.assignment_overrides ao
               WHERE ao.quiz_id = q.id
                 AND ao.workflow_state = 'active'
                 AND ao.due_at >= $3 AND ao.due_at <= $4
             )
           )
           AND NOT EXISTS (
             SELECT 1 FROM public.quiz_submissions qs
             WHERE qs.quiz_id = q.id
               AND qs.user_id = $1
               AND qs.workflow_state <> 'untaken'
           )
           AND NOT EXISTS (
             SELECT 1 FROM public.ignores ig
             WHERE ig.asset_type = 'Quizzes::Quiz'
               AND ig.asset_id = q.id
               AND ig.user_id = $1
               AND ig.purpose = 'viewing'
           )",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(due_after)
    .bind(due_before)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Active-by-date course IDs & active group IDs for `User#cached_context_codes`.
pub async fn user_cached_context_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<(Vec<i64>, Vec<i64>), sqlx::Error> {
    let courses: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.workflow_state IN ('active', 'invited')
           AND es.state = 'active'
           AND (
             c.workflow_state = 'available'
             OR (
               c.workflow_state <> 'deleted'
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
             )
           )",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let groups: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT g.id
         FROM public.groups g
         JOIN public.group_memberships gm ON gm.group_id = g.id
         WHERE gm.user_id = $1
           AND gm.workflow_state = 'accepted'
           AND g.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok((courses, groups))
}

/// Active-by-date courses where the user has a teacher/TA/designer/admin-eligible enrollment for `manage_grades`.
pub async fn user_active_teacher_ta_course_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.workflow_state = 'active'
           AND es.state = 'active'
           AND c.workflow_state <> 'deleted'
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Published assignments (or sub-assignments) in `course_ids` due (base or override) in `[start, end]`.
pub async fn upcoming_assignment_ids(
    pool: &PgPool,
    course_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
    kind: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let type_cond = match kind {
        "SubAssignment" => "a.type = 'SubAssignment'",
        "PeerReviewSubAssignment" => "a.type = 'PeerReviewSubAssignment'",
        _ => "(a.type IS NULL OR a.type = 'Assignment')",
    };
    let sql = format!(
        "SELECT a.id
         FROM public.assignments a
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($1)
           AND a.workflow_state = 'published'
           AND {type_cond}
           AND ((a.due_at >= $2 AND a.due_at <= $3)
                OR EXISTS (
                  SELECT 1 FROM public.assignment_overrides ao
                  WHERE ao.assignment_id = a.id
                    AND ao.workflow_state = 'active'
                    AND ao.due_at_overridden = TRUE
                    AND ao.due_at >= $2 AND ao.due_at <= $3
                ))
         ORDER BY a.due_at ASC NULLS LAST, a.id ASC"
    );
    sqlx::query_scalar(&sql)
        .bind(course_ids)
        .bind(start)
        .bind(end)
        .fetch_all(pool)
        .await
}

// ============================================================================
// Planner items queries (assignments, calendar events, wiki pages, discussions)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PlannerAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub submission_types: Option<String>,
    pub grading_type: Option<String>,
    pub muted: bool,
    pub only_visible_to_overrides: bool,
    pub quiz_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub wiki_page_id: Option<i64>,
    pub description: Option<String>,
}

/// Student assignments for `PlannerController#assignment_collection`.
pub async fn planner_assignments_for_user(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    checkpoint_enabled_courses: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
) -> Result<Vec<PlannerAssignmentRow>, sqlx::Error> {
    planner_assignments_for_user_ex(
        pool,
        user_id,
        course_ids,
        checkpoint_enabled_courses,
        start,
        end,
        completion_filter,
        false,
    )
    .await
}

/// Student assignments for `PlannerController#assignment_collection`, with optional
/// `planner_submittable_completion_filter` support (`lib/plannable.rb`).
#[allow(clippy::too_many_arguments)]
pub async fn planner_assignments_for_user_ex(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    checkpoint_enabled_courses: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
    submittable_completion_filter: bool,
) -> Result<Vec<PlannerAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let cp_clause = if checkpoint_enabled_courses.is_empty() {
        ""
    } else {
        "AND NOT (a.context_id = ANY($5) AND a.has_sub_assignments = TRUE)"
    };
    let submittable_override_exists = |col: &str, marked: &str| {
        format!(
            "(EXISTS (
                SELECT 1 FROM public.quizzes sq
                JOIN public.planner_overrides spo
                  ON spo.plannable_id = sq.id AND spo.plannable_type = 'Quizzes::Quiz'
                 AND spo.user_id = $1 AND spo.marked_complete = {marked}
                WHERE sq.assignment_id = {col}
              ) OR EXISTS (
                SELECT 1 FROM public.discussion_topics sdt
                JOIN public.planner_overrides spo
                  ON spo.plannable_id = sdt.id AND spo.plannable_type = 'DiscussionTopic'
                 AND spo.user_id = $1 AND spo.marked_complete = {marked}
                WHERE sdt.assignment_id = {col}
              ) OR EXISTS (
                SELECT 1 FROM public.wiki_pages swp
                JOIN public.planner_overrides spo
                  ON spo.plannable_id = swp.id AND spo.plannable_type = 'WikiPage'
                 AND spo.user_id = $1 AND spo.marked_complete = {marked}
                WHERE swp.assignment_id = {col}
              ))"
        )
    };
    let comp_clause = match completion_filter {
        Some("incomplete_items") => {
            let extra_outer = if submittable_completion_filter {
                format!("AND NOT {}", submittable_override_exists("a.id", "TRUE"))
            } else {
                String::new()
            };
            let extra_sub = if submittable_completion_filter {
                format!(
                    "AND NOT {}",
                    submittable_override_exists("s2.assignment_id", "FALSE")
                )
            } else {
                String::new()
            };
            format!(
                "AND NOT EXISTS (
                    SELECT 1 FROM public.planner_overrides po
                    WHERE po.plannable_type = 'Assignment' AND po.plannable_id = a.id
                      AND po.user_id = $1 AND po.marked_complete = TRUE
                 )
                 {extra_outer}
                 AND NOT EXISTS (
                    SELECT 1 FROM public.submissions s2
                    LEFT JOIN public.planner_overrides po2
                      ON po2.plannable_id = s2.assignment_id
                     AND po2.plannable_type = 'Assignment'
                     AND po2.user_id = $1
                    WHERE s2.user_id = $1 AND s2.assignment_id = a.id
                      AND s2.submitted_at IS NOT NULL
                      AND COALESCE(s2.redo_request, FALSE) = FALSE
                      AND po2.marked_complete IS NOT FALSE
                      {extra_sub}
                 )"
            )
        }
        Some("complete_items") => {
            let extra_sub = if submittable_completion_filter {
                format!("AND NOT {}", submittable_override_exists("a.id", "FALSE"))
            } else {
                String::new()
            };
            let extra_or = if submittable_completion_filter {
                format!("OR {}", submittable_override_exists("a.id", "TRUE"))
            } else {
                String::new()
            };
            format!(
                "AND (
                    EXISTS (
                      SELECT 1 FROM public.planner_overrides po
                      WHERE po.plannable_type = 'Assignment' AND po.plannable_id = a.id
                        AND po.user_id = $1 AND po.marked_complete = TRUE
                    )
                    OR EXISTS (
                      SELECT 1 FROM public.submissions s2
                      LEFT JOIN public.planner_overrides po2
                        ON po2.plannable_id = s2.assignment_id
                       AND po2.plannable_type = 'Assignment'
                       AND po2.user_id = $1
                      WHERE s2.user_id = $1 AND s2.assignment_id = a.id
                        AND s2.submitted_at IS NOT NULL
                        AND COALESCE(s2.redo_request, FALSE) = FALSE
                        AND po2.marked_complete IS NOT FALSE
                        {extra_sub}
                    )
                    {extra_or}
                 )"
            )
        }
        _ => String::new(),
    };
    let sql = format!(
        "SELECT a.id, a.context_id, a.title, a.points_possible, a.due_at,
                s.cached_due_date, a.created_at, a.updated_at, a.submission_types,
                a.grading_type, a.muted, a.only_visible_to_overrides,
                q.id AS quiz_id, dt.id AS discussion_topic_id, wp.id AS wiki_page_id,
                a.description
         FROM public.assignments a
         JOIN public.submissions s
           ON s.assignment_id = a.id
          AND s.user_id = $1
          AND s.workflow_state <> 'deleted'
         LEFT JOIN public.quizzes q
           ON q.assignment_id = a.id AND q.workflow_state <> 'deleted'
         LEFT JOIN public.discussion_topics dt
           ON dt.assignment_id = a.id AND dt.workflow_state <> 'deleted'
         LEFT JOIN public.wiki_pages wp
           ON wp.assignment_id = a.id AND wp.workflow_state <> 'deleted'
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state = 'published'
           AND a.suppress_assignment = FALSE
           AND (a.type IS NULL OR a.type = 'Assignment')
           AND s.cached_due_date >= $3 AND s.cached_due_date <= $4
           {cp_clause}
           {comp_clause}
         ORDER BY COALESCE(s.cached_due_date, a.due_at, a.created_at) ASC NULLS LAST, a.id ASC"
    );
    let mut q = sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(start)
        .bind(end);
    if !checkpoint_enabled_courses.is_empty() {
        q = q.bind(checkpoint_enabled_courses);
    }
    q.fetch_all(pool).await
}

/// Submission status details for `Api::V1::PlannerItem#submission_statuses`.
#[derive(Clone, Debug, FromRow)]
pub struct PlannerSubStatusRow {
    pub id: i64,
    pub assignment_id: i64,
    pub submission_type: Option<String>,
    pub workflow_state: String,
    pub excused: Option<bool>,
    pub score: Option<f64>,
    pub grade_matches_current_submission: Option<bool>,
    pub posted_at: Option<NaiveDateTime>,
    pub submitted_at: Option<NaiveDateTime>,
    pub seconds_late_override: Option<i64>,
    pub late_policy_status: Option<String>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub cached_quiz_lti: Option<bool>,
    pub custom_grade_status_id: Option<i64>,
    pub grader_id: Option<i64>,
    pub redo_request: Option<bool>,
    pub has_unread_participation: bool,
    pub has_teacher_comment: bool,
}

pub async fn planner_submission_statuses(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<PlannerSubStatusRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.submission_type, s.workflow_state,
                s.excused, s.score, s.grade_matches_current_submission, s.posted_at,
                s.submitted_at, s.seconds_late_override, s.late_policy_status,
                s.cached_due_date, s.cached_quiz_lti,
                s.custom_grade_status_id, s.grader_id, s.redo_request,
                EXISTS (
                  SELECT 1 FROM public.content_participations cp
                  WHERE cp.content_type = 'Submission' AND cp.content_id = s.id
                    AND cp.user_id = $1 AND cp.workflow_state = 'unread'
                ) AS has_unread_participation,
                EXISTS (
                  SELECT 1 FROM public.submission_comments sc
                  WHERE sc.submission_id = s.id
                    AND sc.author_id IS DISTINCT FROM $1
                    AND COALESCE(sc.hidden, FALSE) = FALSE
                    AND COALESCE(sc.draft, FALSE) = FALSE
                ) AS has_teacher_comment
         FROM public.submissions s
         WHERE s.user_id = $1 AND s.assignment_id = ANY($2)",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PlannerWikiPageRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub title: Option<String>,
    pub url: Option<String>,
    pub todo_date: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// Wiki pages with `todo_date` in `[start, end]` for `planner#index` / `all_ungraded_todo_items`.
#[allow(clippy::too_many_arguments)]
pub async fn planner_wiki_pages(
    pool: &PgPool,
    user_id: Option<i64>,
    pub_course_ids: &[i64],
    unpub_course_ids: &[i64],
    group_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
) -> Result<Vec<PlannerWikiPageRow>, sqlx::Error> {
    if pub_course_ids.is_empty() && unpub_course_ids.is_empty() && group_ids.is_empty() {
        return Ok(vec![]);
    }
    let comp_clause = match (user_id, completion_filter) {
        (Some(_), Some("incomplete_items")) => {
            "AND NOT EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'WikiPage' AND po.plannable_id = wp.id
                  AND po.user_id = $6 AND po.marked_complete = TRUE
             )"
        }
        (Some(_), Some("complete_items")) => {
            "AND EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'WikiPage' AND po.plannable_id = wp.id
                  AND po.user_id = $6 AND po.marked_complete = TRUE
             )"
        }
        _ => "",
    };
    let sql = format!(
        "SELECT wp.id, wp.context_type, wp.context_id, wp.title, wp.url,
                wp.todo_date, wp.created_at, wp.updated_at
         FROM public.wiki_pages wp
         WHERE wp.todo_date >= $4 AND wp.todo_date <= $5
           AND (
             (wp.context_type = 'Course' AND wp.context_id = ANY($1) AND wp.workflow_state = 'active')
             OR (wp.context_type = 'Course' AND wp.context_id = ANY($2) AND wp.workflow_state <> 'deleted')
             OR (wp.context_type = 'Group' AND wp.context_id = ANY($3) AND wp.workflow_state = 'active')
           )
           {comp_clause}
         ORDER BY COALESCE(wp.todo_date, wp.created_at) ASC, wp.id ASC"
    );
    let mut q = sqlx::query_as(&sql)
        .bind(pub_course_ids)
        .bind(unpub_course_ids)
        .bind(group_ids)
        .bind(start)
        .bind(end);
    if matches!((user_id, completion_filter), (Some(_), Some("incomplete_items" | "complete_items"))) {
        q = q.bind(user_id.unwrap());
    }
    q.fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct PlannerDiscussionRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub title: Option<String>,
    pub todo_date: Option<NaiveDateTime>,
    pub posted_at: Option<NaiveDateTime>,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    #[sqlx(rename = "type")]
    pub kind: Option<String>,
}

/// Ungraded discussion topics (and announcements when `!all_ungraded_mode`) for `planner#index`.
#[allow(clippy::too_many_arguments)]
pub async fn planner_discussions(
    pool: &PgPool,
    user_id: Option<i64>,
    pub_course_ids: &[i64],
    unpub_course_ids: &[i64],
    group_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
    all_ungraded_mode: bool,
) -> Result<Vec<PlannerDiscussionRow>, sqlx::Error> {
    if pub_course_ids.is_empty() && unpub_course_ids.is_empty() && group_ids.is_empty() {
        return Ok(vec![]);
    }
    let date_clause = if all_ungraded_mode {
        "dt.todo_date >= $4 AND dt.todo_date <= $5"
    } else {
        "(dt.todo_date >= $4 AND dt.todo_date <= $5
          OR (dt.type = 'Announcement' AND COALESCE(dt.posted_at, dt.delayed_post_at, dt.created_at) >= $4
              AND COALESCE(dt.posted_at, dt.delayed_post_at, dt.created_at) <= $5))"
    };
    let pub_state = if all_ungraded_mode {
        "dt.workflow_state IN ('active', 'post_delayed')"
    } else {
        "dt.workflow_state = 'active'"
    };
    let unpub_state = "dt.workflow_state <> 'deleted'";
    let comp_clause = match (user_id, completion_filter) {
        (Some(_), Some("incomplete_items")) => {
            "AND NOT EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type IN ('DiscussionTopic', 'Announcement')
                  AND po.plannable_id = dt.id
                  AND po.user_id = $6 AND po.marked_complete = TRUE
             )"
        }
        (Some(_), Some("complete_items")) => {
            "AND EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type IN ('DiscussionTopic', 'Announcement')
                  AND po.plannable_id = dt.id
                  AND po.user_id = $6 AND po.marked_complete = TRUE
             )"
        }
        _ => "",
    };
    let sec_clause = if user_id.is_some() {
        "AND (
           COALESCE(dt.is_section_specific, FALSE) = FALSE
           OR (dt.context_type = 'Course' AND dt.context_id = ANY($2))
           OR EXISTS (
             SELECT 1 FROM public.discussion_topic_section_visibilities dtsv
             JOIN public.enrollments e ON e.course_section_id = dtsv.course_section_id
             WHERE dtsv.discussion_topic_id = dt.id
               AND dtsv.workflow_state = 'active'
               AND e.user_id = $6
               AND e.workflow_state = 'active'
           )
         )"
    } else {
        "AND COALESCE(dt.is_section_specific, FALSE) = FALSE"
    };
    let sql = format!(
        "SELECT dt.id, dt.context_type, dt.context_id, dt.title, dt.todo_date,
                dt.posted_at, dt.delayed_post_at, dt.created_at, dt.updated_at, dt.type
         FROM public.discussion_topics dt
         WHERE dt.assignment_id IS NULL
           AND {date_clause}
           AND (
             (dt.context_type = 'Course' AND dt.context_id = ANY($1) AND {pub_state})
             OR (dt.context_type = 'Course' AND dt.context_id = ANY($2) AND {unpub_state})
             OR (dt.context_type = 'Group' AND dt.context_id = ANY($3) AND {pub_state})
           )
           {sec_clause}
           {comp_clause}
         ORDER BY COALESCE(dt.todo_date, dt.posted_at, dt.created_at) ASC, dt.id ASC"
    );
    let mut q = sqlx::query_as(&sql)
        .bind(pub_course_ids)
        .bind(unpub_course_ids)
        .bind(group_ids)
        .bind(start)
        .bind(end);
    if let Some(uid) = user_id {
        q = q.bind(uid);
    }
    q.fetch_all(pool).await
}

/// `Api::V1::PlannerItem#topics_status_for` (`topic_id, unread_entry_count, unread_state`).
pub async fn planner_topic_statuses(
    pool: &PgPool,
    user_id: Option<i64>,
    topic_ids: &[i64],
) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT dt.id,
                COALESCE(dtp.unread_entry_count, count(de.id))::bigint AS unread_entry_count,
                COALESCE(dtp.workflow_state, 'unread') AS unread_state
         FROM public.discussion_topics dt
         LEFT JOIN public.discussion_topic_participants dtp
           ON dtp.discussion_topic_id = dt.id AND dtp.user_id = $1
         LEFT JOIN public.discussion_entries de
           ON de.discussion_topic_id = dt.id AND dtp.id IS NULL
         WHERE dt.id = ANY($2)
         GROUP BY dt.id, dtp.id",
    )
    .bind(user_id)
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

/// Active, non-hidden calendar events in `[start, end]` for `PlannerController#calendar_events_collection`.
pub async fn planner_calendar_events(
    pool: &PgPool,
    user_id: i64,
    context_codes: &[String],
    section_codes: &[String],
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
) -> Result<Vec<crate::calendar_rows::CalendarEventRow>, sqlx::Error> {
    if context_codes.is_empty() && section_codes.is_empty() {
        return Ok(vec![]);
    }
    let comp_clause = match completion_filter {
        Some("incomplete_items") => {
            "AND NOT EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'CalendarEvent' AND po.plannable_id = ce.id
                  AND po.user_id = $1 AND po.marked_complete = TRUE
             )"
        }
        Some("complete_items") => {
            "AND EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'CalendarEvent' AND po.plannable_id = ce.id
                  AND po.user_id = $1 AND po.marked_complete = TRUE
             )"
        }
        _ => "",
    };
    let sql = format!(
        "SELECT ce.id, ce.title, ce.description, ce.start_at, ce.end_at,
                ce.location_name, ce.location_address, ce.context_id, ce.context_type,
                ce.workflow_state, ce.created_at, ce.updated_at, ce.user_id,
                ce.all_day, ce.all_day_date, ce.context_code, ce.time_zone_edited,
                ce.parent_calendar_event_id, ce.effective_context_code,
                ce.participants_per_appointment, ce.override_participants_per_appointment,
                ce.comments, ce.root_account_id, ce.important_dates, ce.rrule,
                ce.series_uuid::text AS series_uuid, ce.series_head, ce.blackout_date,
                ce.web_conference_id, ce.deleted_at, ce.timetable_code
         FROM public.calendar_events ce
         WHERE ce.workflow_state <> 'deleted'
           AND NOT EXISTS (
             SELECT 1 FROM public.calendar_events ch
             WHERE ch.parent_calendar_event_id = ce.id AND ch.workflow_state <> 'deleted'
           )
           AND ((ce.context_code = ANY($2) AND ce.effective_context_code IS NULL)
                OR ((ce.context_code = ANY($3) OR ce.context_code = 'user_' || $1::bigint::text)
                    AND string_to_array(ce.effective_context_code, ',') && $2))
           AND ce.start_at <= $5 AND ce.end_at >= $4
           {comp_clause}
         ORDER BY COALESCE(ce.start_at, ce.created_at) ASC, ce.id ASC"
    );
    sqlx::query_as(&sql)
        .bind(user_id)
        .bind(context_codes)
        .bind(section_codes)
        .bind(start)
        .bind(end)
        .fetch_all(pool)
        .await
}

// ============================================================================
// Wave 5 planner additions: submittables, ungraded quizzes, sub_assignments,
// account calendars / deep context lookup, and new_activity collections.
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PlannerQuizRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub assignment_id: Option<i64>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
}

pub async fn planner_submittable_quizzes(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<PlannerQuizRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, title, description, assignment_id, points_possible,
                due_at, created_at, updated_at
         FROM public.quizzes
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PlannerSubmittableDiscussionRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub title: Option<String>,
    pub todo_date: Option<NaiveDateTime>,
    pub posted_at: Option<NaiveDateTime>,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    #[sqlx(rename = "type")]
    pub kind: Option<String>,
    pub assignment_id: Option<i64>,
    pub reply_to_entry_required_count: Option<i32>,
}

pub async fn planner_submittable_discussions(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<PlannerSubmittableDiscussionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_type, context_id, title, todo_date, posted_at, delayed_post_at,
                created_at, updated_at, type, assignment_id, reply_to_entry_required_count
         FROM public.discussion_topics
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn planner_submittable_wiki_pages(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<PlannerWikiPageRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_type, context_id, title, url, todo_date, created_at, updated_at
         FROM public.wiki_pages
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PlannerUngradedQuizRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub assignment_id: Option<i64>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub user_due_date: Option<NaiveDateTime>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
}

/// `User#ungraded_quizzes` (`Quizzes::Quiz.ungraded_due_between_for_user`).
pub async fn planner_ungraded_quizzes_for_user(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
) -> Result<Vec<PlannerUngradedQuizRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let comp_clause = match completion_filter {
        Some("incomplete_items") => {
            "AND NOT EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'Quizzes::Quiz' AND po.plannable_id = q.id
                  AND po.user_id = $1 AND po.marked_complete = TRUE
             )"
        }
        Some("complete_items") => {
            "AND EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'Quizzes::Quiz' AND po.plannable_id = q.id
                  AND po.user_id = $1 AND po.marked_complete = TRUE
             )"
        }
        _ => "",
    };
    let sql = format!(
        "WITH overrides AS (
           SELECT DISTINCT ON (o.quiz_id, o.user_id) *
           FROM (
             SELECT ao.quiz_id, aos.user_id, ao.due_at, ao.due_at_overridden, 1 AS priority
             FROM public.assignment_overrides ao
             INNER JOIN public.assignment_override_students aos
               ON ao.id = aos.assignment_override_id AND ao.set_type = 'ADHOC'
             WHERE aos.user_id = $1
               AND ao.workflow_state = 'active'
               AND aos.workflow_state <> 'deleted'
             UNION
             SELECT ao.quiz_id, e.user_id, ao.due_at, ao.due_at_overridden, 1 AS priority
             FROM public.assignment_overrides ao
             INNER JOIN public.enrollments e
               ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection'
             WHERE e.user_id = $1
               AND e.workflow_state NOT IN ('rejected', 'deleted', 'inactive')
               AND ao.workflow_state = 'active'
             UNION
             SELECT q2.id, e.user_id, q2.due_at, FALSE AS due_at_overridden, 2 AS priority
             FROM public.quizzes q2
             INNER JOIN public.enrollments e ON e.course_id = q2.context_id
             WHERE e.workflow_state NOT IN ('rejected', 'deleted', 'inactive')
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.user_id = $1
               AND q2.assignment_id IS NULL
               AND NOT q2.only_visible_to_overrides
           ) o
           ORDER BY o.user_id ASC, o.quiz_id ASC, priority ASC, o.due_at_overridden DESC, o.due_at DESC NULLS FIRST
         )
         SELECT q.id, q.context_id, q.title, q.description, q.assignment_id,
                q.points_possible, q.due_at,
                (CASE WHEN overrides.due_at_overridden THEN overrides.due_at ELSE q.due_at END) AS user_due_date,
                q.created_at, q.updated_at
         FROM public.quizzes q
         INNER JOIN overrides ON overrides.quiz_id = q.id
         WHERE q.context_type = 'Course'
           AND q.context_id = ANY($2)
           AND q.workflow_state = 'available'
           AND q.assignment_id IS NULL
           AND (CASE WHEN overrides.due_at_overridden THEN overrides.due_at ELSE q.due_at END) >= $3
           AND (CASE WHEN overrides.due_at_overridden THEN overrides.due_at ELSE q.due_at END) <= $4
           {comp_clause}
         ORDER BY COALESCE(CASE WHEN overrides.due_at_overridden THEN overrides.due_at ELSE q.due_at END, q.due_at, q.created_at) ASC NULLS LAST, q.id ASC"
    );
    sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(start)
        .bind(end)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PlannerSubAssignmentRow {
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub submission_types: Option<String>,
    pub grading_type: Option<String>,
    pub muted: bool,
    pub only_visible_to_overrides: bool,
    pub parent_assignment_id: Option<i64>,
    pub sub_assignment_tag: Option<String>,
    pub parent_discussion_topic_id: Option<i64>,
    pub parent_reply_to_entry_required_count: Option<i32>,
    pub description: Option<String>,
    pub is_peer_review: bool,
}

/// Student sub-assignments or peer-review sub-assignments for `PlannerController`.
#[allow(clippy::too_many_arguments)]
pub async fn planner_sub_assignments_for_user(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    is_peer_review: bool,
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
) -> Result<Vec<PlannerSubAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let sti = if is_peer_review {
        "PeerReviewSubAssignment"
    } else {
        "SubAssignment"
    };
    let comp_clause = match (completion_filter, is_peer_review) {
        (Some("incomplete_items"), false) => {
            "AND NOT EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'SubAssignment' AND po.plannable_id = a.id
                  AND po.user_id = $1 AND po.marked_complete = TRUE
             )
             AND NOT EXISTS (
                SELECT 1 FROM public.submissions s2
                LEFT JOIN public.planner_overrides po2
                  ON po2.plannable_id = s2.assignment_id
                 AND po2.plannable_type = 'Assignment'
                 AND po2.user_id = $1
                WHERE s2.user_id = $1 AND s2.assignment_id = a.id
                  AND s2.submitted_at IS NOT NULL
                  AND COALESCE(s2.redo_request, FALSE) = FALSE
                  AND po2.marked_complete IS NOT FALSE
             )"
        }
        (Some("complete_items"), false) => {
            "AND (
                EXISTS (
                  SELECT 1 FROM public.planner_overrides po
                  WHERE po.plannable_type = 'SubAssignment' AND po.plannable_id = a.id
                    AND po.user_id = $1 AND po.marked_complete = TRUE
                )
                OR EXISTS (
                  SELECT 1 FROM public.submissions s2
                  LEFT JOIN public.planner_overrides po2
                    ON po2.plannable_id = s2.assignment_id
                   AND po2.plannable_type = 'SubAssignment'
                   AND po2.user_id = $1
                  WHERE s2.user_id = $1 AND s2.assignment_id = a.id
                    AND s2.submitted_at IS NOT NULL
                    AND COALESCE(s2.redo_request, FALSE) = FALSE
                    AND po2.marked_complete IS NOT FALSE
                )
             )"
        }
        (Some("incomplete_items"), true) => {
            "AND NOT EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'PeerReviewSubAssignment' AND po.plannable_id = a.id
                  AND po.user_id = $1 AND po.marked_complete = TRUE
             )"
        }
        (Some("complete_items"), true) => {
            "AND EXISTS (
                SELECT 1 FROM public.planner_overrides po
                WHERE po.plannable_type = 'PeerReviewSubAssignment' AND po.plannable_id = a.id
                  AND po.user_id = $1 AND po.marked_complete = TRUE
             )"
        }
        _ => "",
    };
    let sql = format!(
        "SELECT a.id, a.context_id, a.title, a.points_possible, a.due_at,
                s.cached_due_date, a.created_at, a.updated_at, a.submission_types,
                a.grading_type, a.muted, a.only_visible_to_overrides,
                a.parent_assignment_id, a.sub_assignment_tag,
                pdt.id AS parent_discussion_topic_id,
                pdt.reply_to_entry_required_count AS parent_reply_to_entry_required_count,
                a.description,
                $5::boolean AS is_peer_review
         FROM public.assignments a
         JOIN public.submissions s
           ON s.assignment_id = a.id
          AND s.user_id = $1
          AND s.workflow_state <> 'deleted'
         LEFT JOIN public.discussion_topics pdt
           ON pdt.assignment_id = a.parent_assignment_id
          AND pdt.workflow_state <> 'deleted'
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state = 'published'
           AND a.suppress_assignment = FALSE
           AND a.type = '{sti}'
           AND s.cached_due_date >= $3 AND s.cached_due_date <= $4
           {comp_clause}
         ORDER BY COALESCE(s.cached_due_date, a.due_at, a.created_at) ASC NULLS LAST, a.id ASC"
    );
    sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(start)
        .bind(end)
        .bind(is_peer_review)
        .fetch_all(pool)
        .await
}

/// `User#all_account_calendars.pluck(:id)` (`app/models/user.rb:4065-4076`).
pub async fn user_allowed_account_calendar_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE
           admin_seeds AS (
             SELECT a.id
             FROM public.account_users au
             JOIN public.accounts a ON a.id = au.account_id
             WHERE au.user_id = $1
               AND au.workflow_state = 'active'
               AND a.workflow_state <> 'deleted'
               AND a.account_calendar_visible = TRUE
           ),
           admin_desc AS (
             SELECT id FROM admin_seeds
             UNION
             SELECT child.id
             FROM public.accounts child
             JOIN admin_desc d ON child.parent_account_id = d.id
             WHERE child.workflow_state <> 'deleted'
           ),
           assoc_seeds AS (
             SELECT DISTINCT c.account_id AS id
             FROM public.enrollments e
             JOIN public.courses c ON c.id = e.course_id
             WHERE e.user_id = $1 AND e.workflow_state NOT IN ('deleted', 'rejected')
               AND c.workflow_state <> 'deleted'
             UNION
             SELECT DISTINCT au.account_id AS id
             FROM public.account_users au
             WHERE au.user_id = $1 AND au.workflow_state = 'active'
             UNION
             SELECT DISTINCT p.account_id AS id
             FROM public.pseudonyms p
             WHERE p.user_id = $1 AND p.workflow_state <> 'deleted'
           ),
           assoc_anc AS (
             SELECT a.id, a.parent_account_id
             FROM public.accounts a
             JOIN assoc_seeds s ON s.id = a.id
             WHERE a.workflow_state <> 'deleted'
             UNION
             SELECT p.id, p.parent_account_id
             FROM public.accounts p
             JOIN assoc_anc c ON c.parent_account_id = p.id
             WHERE p.workflow_state <> 'deleted'
           )
         SELECT DISTINCT a.id
         FROM public.accounts a
         WHERE a.workflow_state <> 'deleted'
           AND a.account_calendar_visible = TRUE
           AND (a.id IN (SELECT id FROM admin_desc) OR a.id IN (SELECT id FROM assoc_anc))",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Active/existing IDs matching `ActiveRecord::Base.find_all_by_asset_string`.
/// Whether any of `ids` is a `course_sections` row (any state).
pub async fn any_course_section(pool: &PgPool, ids: &[i64]) -> Result<bool, sqlx::Error> {
    if ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.course_sections WHERE id = ANY($1))")
        .bind(ids)
        .fetch_one(pool)
        .await
}

pub async fn existing_context_ids_for_planner(
    pool: &PgPool,
    courses: &[i64],
    groups: &[i64],
    users: &[i64],
    accounts: &[i64],
) -> Result<(Vec<i64>, Vec<i64>, Vec<i64>, Vec<i64>), sqlx::Error> {
    let cids = if courses.is_empty() {
        vec![]
    } else {
        sqlx::query_scalar("SELECT id FROM public.courses WHERE id = ANY($1)")
            .bind(courses)
            .fetch_all(pool)
            .await?
    };
    let gids = if groups.is_empty() {
        vec![]
    } else {
        sqlx::query_scalar("SELECT id FROM public.groups WHERE id = ANY($1)")
            .bind(groups)
            .fetch_all(pool)
            .await?
    };
    let uids = if users.is_empty() {
        vec![]
    } else {
        sqlx::query_scalar("SELECT id FROM public.users WHERE id = ANY($1)")
            .bind(users)
            .fetch_all(pool)
            .await?
    };
    let aids = if accounts.is_empty() {
        vec![]
    } else {
        sqlx::query_scalar("SELECT id FROM public.accounts WHERE id = ANY($1)")
            .bind(accounts)
            .fetch_all(pool)
            .await?
    };
    Ok((cids, gids, uids, aids))
}

/// `PlannerController#unread_discussion_topic_collection`.
pub async fn planner_unread_discussions(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    group_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Result<Vec<PlannerDiscussionRow>, sqlx::Error> {
    if course_ids.is_empty() && group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT dt.id, dt.context_type, dt.context_id, dt.title, dt.todo_date,
                dt.posted_at, dt.delayed_post_at, dt.created_at, dt.updated_at, dt.type
         FROM public.discussion_topics dt
         LEFT OUTER JOIN public.discussion_topic_participants dtp
           ON dtp.discussion_topic_id = dt.id AND dtp.user_id = $1
         WHERE dt.assignment_id IS NULL
           AND dt.workflow_state = 'active'
           AND (
             (dt.context_type = 'Course' AND dt.context_id = ANY($2))
             OR (dt.context_type = 'Group' AND dt.context_id = ANY($3))
           )
           AND (
             (dt.todo_date >= $4 AND dt.todo_date <= $5)
             OR (dt.type = 'Announcement'
                 AND COALESCE(dt.posted_at, dt.delayed_post_at, dt.created_at) >= $4
                 AND COALESCE(dt.posted_at, dt.delayed_post_at, dt.created_at) <= $5)
           )
           AND (
             COALESCE(dt.is_section_specific, FALSE) = FALSE
             OR EXISTS (
               SELECT 1 FROM public.discussion_topic_section_visibilities dtsv
               JOIN public.enrollments e ON e.course_section_id = dtsv.course_section_id
               WHERE dtsv.discussion_topic_id = dt.id
                 AND dtsv.workflow_state = 'active'
                 AND e.user_id = $1
                 AND e.workflow_state = 'active'
             )
           )
           AND (dtp.id IS NULL OR dtp.workflow_state <> 'read' OR dtp.unread_entry_count > 0)
         ORDER BY COALESCE(dt.todo_date, dt.posted_at, dt.delayed_post_at, dt.created_at) ASC, dt.id ASC",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(group_ids)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
}

/// `PlannerController#unread_assignment_collection`.
pub async fn planner_unread_assignments(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Result<Vec<PlannerAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.context_id, a.title, a.points_possible, a.due_at,
                s.cached_due_date, a.created_at, a.updated_at, a.submission_types,
                a.grading_type, a.muted, a.only_visible_to_overrides,
                q.id AS quiz_id, dt.id AS discussion_topic_id, wp.id AS wiki_page_id,
                a.description
         FROM public.assignments a
         JOIN public.submissions s
           ON s.assignment_id = a.id
          AND s.user_id = $1
          AND s.workflow_state <> 'deleted'
         LEFT JOIN public.quizzes q
           ON q.assignment_id = a.id AND q.workflow_state <> 'deleted'
         LEFT JOIN public.discussion_topics dt
           ON dt.assignment_id = a.id AND dt.workflow_state <> 'deleted'
         LEFT JOIN public.wiki_pages wp
           ON wp.assignment_id = a.id AND wp.workflow_state <> 'deleted'
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
           AND (a.type IS NULL OR a.type = 'Assignment')
           AND s.cached_due_date >= $3 AND s.cached_due_date <= $4
           AND (
             ((a.muted IS NULL OR NOT a.muted) AND EXISTS (
               SELECT 1 FROM public.content_participations cp
               WHERE cp.content_type = 'Submission'
                 AND cp.content_id = s.id
                 AND cp.user_id = $1
                 AND cp.workflow_state = 'unread'
             ))
             OR EXISTS (
               SELECT 1 FROM public.discussion_topics udt
               LEFT OUTER JOIN public.discussion_topic_participants dtp
                 ON dtp.discussion_topic_id = udt.id AND dtp.user_id = $1
               WHERE udt.assignment_id = a.id
                 AND udt.context_type = 'Course'
                 AND udt.context_id = ANY($2)
                 AND udt.workflow_state = 'active'
                 AND (dtp.id IS NULL OR dtp.workflow_state <> 'read' OR dtp.unread_entry_count > 0)
             )
           )
         ORDER BY COALESCE(s.cached_due_date, a.due_at, a.created_at) ASC NULLS LAST, a.id ASC",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
}

/// `PlannerController#unread_sub_assignment_collection`.
pub async fn planner_unread_sub_assignments(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Result<Vec<PlannerSubAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.context_id, a.title, a.points_possible, a.due_at,
                s.cached_due_date, a.created_at, a.updated_at, a.submission_types,
                a.grading_type, a.muted, a.only_visible_to_overrides,
                a.parent_assignment_id, a.sub_assignment_tag,
                pdt.id AS parent_discussion_topic_id,
                pdt.reply_to_entry_required_count AS parent_reply_to_entry_required_count,
                a.description,
                FALSE AS is_peer_review
         FROM public.assignments a
         JOIN public.submissions s
           ON s.assignment_id = a.id
          AND s.user_id = $1
          AND s.workflow_state <> 'deleted'
         LEFT JOIN public.discussion_topics pdt
           ON pdt.assignment_id = a.parent_assignment_id
          AND pdt.workflow_state <> 'deleted'
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
           AND a.type = 'SubAssignment'
           AND s.cached_due_date >= $3 AND s.cached_due_date <= $4
           AND (
             ((a.muted IS NULL OR NOT a.muted) AND EXISTS (
               SELECT 1 FROM public.content_participations cp
               WHERE cp.content_type = 'Submission'
                 AND cp.content_id = s.id
                 AND cp.user_id = $1
                 AND cp.workflow_state = 'unread'
             ))
             OR EXISTS (
               SELECT 1 FROM public.discussion_topics udt
               LEFT OUTER JOIN public.discussion_topic_participants dtp
                 ON dtp.discussion_topic_id = udt.id AND dtp.user_id = $1
               WHERE udt.assignment_id = a.parent_assignment_id
                 AND udt.context_type = 'Course'
                 AND udt.context_id = ANY($2)
                 AND udt.workflow_state = 'active'
                 AND (dtp.id IS NULL OR dtp.workflow_state <> 'read' OR dtp.unread_entry_count > 0)
             )
           )
         ORDER BY COALESCE(s.cached_due_date, a.due_at, a.created_at) ASC NULLS LAST, a.id ASC",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Wave 6 additions: widget/educator dashboard & dashboard_sidebar feedback
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct WidgetDashboardFlags {
    pub is_educator: bool,
    pub has_observer_enrollment: bool,
    pub has_active_non_student: bool,
    pub has_account_membership: bool,
}

/// Evaluates `User#educator_dashboard_user?`, `observer_enrollments.active_or_pending.any?`,
/// `active_non_student_enrollment?`, and `account_membership?` in one query.
pub async fn user_widget_dashboard_flags(
    pool: &PgPool,
    user_id: i64,
) -> Result<WidgetDashboardFlags, sqlx::Error> {
    sqlx::query_as(
        "SELECT
            EXISTS (
                SELECT 1 FROM public.enrollments
                WHERE user_id = $1
                  AND type IN ('TeacherEnrollment', 'DesignerEnrollment')
                  AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
            ) AS is_educator,
            EXISTS (
                SELECT 1 FROM public.enrollments
                WHERE user_id = $1
                  AND type = 'ObserverEnrollment'
                  AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
            ) AS has_observer_enrollment,
            EXISTS (
                SELECT 1 FROM public.enrollments
                WHERE user_id = $1
                  AND type NOT IN ('StudentEnrollment', 'StudentViewEnrollment', 'ObserverEnrollment')
                  AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
            ) AS has_active_non_student,
            EXISTS (
                SELECT 1 FROM public.account_users
                WHERE user_id = $1
                  AND workflow_state = 'active'
            ) AS has_account_membership",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct WidgetCourseGradeRow {
    pub course_id: i64,
    pub enrollment_id: i64,
    pub enrollment_workflow_state: String,
    pub section_end_at: Option<NaiveDateTime>,
    pub course_conclude_at: Option<NaiveDateTime>,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    pub homeroom_course: bool,
    pub grading_standard_id: Option<i64>,
    pub grading_standard_data: Option<String>,
    pub course_settings: Option<String>,
    pub term_name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub current_score: Option<f64>,
    pub override_score: Option<f64>,
    pub score_updated_at: Option<NaiveDateTime>,
}

/// Loads enrollment, section/course dates, course score, and grading standard for
/// `UsersController#fetch_courses_with_grades`.
pub async fn widget_course_grade_rows(
    pool: &PgPool,
    target_user_id: i64,
    course_ids: &[i64],
) -> Result<Vec<WidgetCourseGradeRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (e.course_id)
            e.course_id,
            e.id AS enrollment_id,
            e.workflow_state AS enrollment_workflow_state,
            cs.end_at AS section_end_at,
            c.conclude_at AS course_conclude_at,
            c.course_code,
            c.name AS course_name,
            COALESCE(c.homeroom_course, false) AS homeroom_course,
            c.grading_standard_id,
            gs.data AS grading_standard_data,
            c.settings AS course_settings,
            et.name AS term_name,
            c.account_id,
            c.root_account_id,
            sc.current_score,
            sc.override_score,
            sc.updated_at AS score_updated_at
         FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id
         LEFT JOIN public.course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN public.enrollment_terms et ON et.id = c.enrollment_term_id
         LEFT JOIN public.grading_standards gs ON gs.id = c.grading_standard_id AND gs.workflow_state <> 'deleted'
         LEFT JOIN LATERAL (
             SELECT s.current_score, s.override_score, s.updated_at
             FROM public.scores s
             WHERE s.enrollment_id = e.id
               AND s.course_score = true
               AND s.workflow_state = 'active'
             ORDER BY s.id ASC
             LIMIT 1
         ) sc ON true
         WHERE e.user_id = $1
           AND e.course_id = ANY($2)
           AND e.workflow_state <> 'deleted'
         ORDER BY e.course_id, e.id DESC",
    )
    .bind(target_user_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RecentFeedbackRow {
    pub submission_id: i64,
    pub assignment_id: i64,
    pub parent_assignment_id: Option<i64>,
    pub assignment_type: Option<String>,
    pub sub_assignment_tag: Option<String>,
    pub assignment_title: Option<String>,
    pub grading_type: Option<String>,
    pub points_possible: Option<f64>,
    pub submission_types: Option<String>,
    pub assignment_settings: Option<String>,
    pub course_id: i64,
    pub course_account_id: i64,
    pub course_name: Option<String>,
    pub course_code: Option<String>,
    pub course_settings: Option<String>,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub workflow_state: String,
    pub posted_at: Option<NaiveDateTime>,
    pub last_comment_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub has_sub_assignments: bool,
    pub required_replies: Option<i32>,
    /// `""` for a comment with no text; `None` without a teacher comment.
    pub last_comment_text: Option<String>,
    pub last_comment_media_id: Option<String>,
    pub last_comment_media_type: Option<String>,
    pub course_root_account_id: i64,
    /// `quiz? || discussion_topic? || wiki_page? || quiz_lti?`, which
    /// `a2_enabled?` rules out before the course's flag.
    pub a2_excluded: bool,
}

/// Matches `User#submissions_for_course_ids` for `dashboard_sidebar` recent feedback.
pub async fn recent_feedback_rows(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    since: NaiveDateTime,
    limit: i64,
) -> Result<Vec<RecentFeedbackRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "WITH scored AS (
             SELECT s.id
             FROM public.submissions s
             JOIN public.assignments a ON a.id = s.assignment_id
             WHERE s.user_id = $1
               AND s.course_id = ANY($2)
               AND s.workflow_state <> 'deleted'
               AND s.posted_at IS NOT NULL
               AND s.score IS NOT NULL
               AND GREATEST(s.submitted_at, s.created_at) > $3
               AND a.workflow_state = 'published'
             ORDER BY s.created_at DESC
             LIMIT $4
         ),
         commented AS (
             SELECT s.id
             FROM public.submissions s
             JOIN public.assignments a ON a.id = s.assignment_id
             JOIN public.post_policies pp ON pp.assignment_id = a.id
             WHERE s.user_id = $1
               AND s.course_id = ANY($2)
               AND s.workflow_state <> 'deleted'
               AND (s.posted_at IS NOT NULL OR pp.post_manually = false)
               AND a.workflow_state = 'published'
               AND s.last_comment_at > $3
             ORDER BY s.last_comment_at ASC
             LIMIT $4
         ),
         combined AS (
             SELECT id FROM scored
             UNION
             SELECT id FROM commented
         )
         SELECT
             s.id AS submission_id,
             s.assignment_id,
             a.parent_assignment_id,
             a.type AS assignment_type,
             a.sub_assignment_tag,
             a.title AS assignment_title,
             a.grading_type,
             a.points_possible,
             a.submission_types,
             a.settings::text AS assignment_settings,
             s.course_id,
             c.account_id AS course_account_id,
             c.name AS course_name,
             c.course_code,
             c.settings AS course_settings,
             s.score,
             s.grade,
             s.workflow_state,
             s.posted_at,
             s.last_comment_at,
             s.created_at,
             EXISTS (
                 SELECT 1 FROM public.assignments sub
                 WHERE sub.parent_assignment_id = a.id
                   AND sub.workflow_state <> 'deleted'
             ) AS has_sub_assignments,
             COALESCE(dt.reply_to_entry_required_count, 1) AS required_replies,
             lc.comment AS last_comment_text,
             lc.media_comment_id AS last_comment_media_id,
             lc.media_comment_type AS last_comment_media_type,
             c.root_account_id AS course_root_account_id,
             (a.submission_types = 'online_quiz'
                  AND EXISTS (SELECT 1 FROM public.quizzes q WHERE q.assignment_id = a.id))
              OR (a.submission_types = 'discussion_topic'
                  AND EXISTS (SELECT 1 FROM public.discussion_topics d
                              WHERE d.assignment_id = a.id AND d.root_topic_id IS NULL))
              OR (a.submission_types = 'wiki_page'
                  AND EXISTS (SELECT 1 FROM public.wiki_pages w WHERE w.assignment_id = a.id))
              OR (a.submission_types = 'external_tool'
                  AND COALESCE((SELECT ct.content_type = 'ContextExternalTool'
                                       AND EXISTS (SELECT 1 FROM public.context_external_tools t
                                                   WHERE t.id = ct.content_id
                                                     AND t.tool_id = 'Quizzes 2')
                                FROM public.content_tags ct
                                WHERE ct.context_type = 'Assignment' AND ct.context_id = a.id
                                ORDER BY ct.id LIMIT 1), false))
              AS a2_excluded
         FROM combined cmb
         JOIN public.submissions s ON s.id = cmb.id
         JOIN public.assignments a ON a.id = s.assignment_id
         JOIN public.courses c ON c.id = s.course_id
         -- `parent_assignment.discussion_topic ||
         -- DiscussionTopic.find_by(old_assignment_id: parent_assignment.id)`
         LEFT JOIN LATERAL (
             SELECT d.reply_to_entry_required_count
             FROM public.discussion_topics d
             WHERE a.type = 'SubAssignment'
               AND ((d.assignment_id = a.parent_assignment_id AND d.root_topic_id IS NULL)
                    OR d.old_assignment_id = a.parent_assignment_id)
             ORDER BY (d.assignment_id = a.parent_assignment_id AND d.root_topic_id IS NULL) DESC,
                      d.created_at, d.id
             LIMIT 1
         ) dt ON true
         -- `last_teacher_comment`: off the preloaded `submission_comments`
         -- for the submission itself; off a query for a sub-assignment's
         -- parent submission (`submission_for_student`, deleted ones too)
         LEFT JOIN LATERAL (
             SELECT COALESCE(sc.comment, '') AS comment, sc.media_comment_id, sc.media_comment_type
             FROM public.submission_comments sc
             WHERE sc.provisional_grade_id IS NULL
               AND CASE WHEN a.type = 'SubAssignment' THEN
                       sc.submission_id = (SELECT ps.id FROM public.submissions ps
                                           WHERE ps.assignment_id = a.parent_assignment_id
                                             AND ps.user_id = s.user_id
                                           ORDER BY ps.id LIMIT 1)
                       AND sc.draft = false
                       AND sc.author_id <> s.user_id
                   ELSE
                       sc.submission_id = s.id
                       AND sc.draft IS NOT TRUE
                       AND sc.author_id IS DISTINCT FROM s.user_id
                   END
             ORDER BY sc.created_at DESC, sc.id DESC
             LIMIT 1
         ) lc ON true
         ORDER BY COALESCE(s.last_comment_at, s.created_at) DESC, s.id DESC
         LIMIT $4",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(since)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// `User#as_observer_observation_links.active.exists?` (`user_observers`).
pub async fn user_has_active_observer_links(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM public.user_observers
             WHERE observer_id = $1
               AND workflow_state <> 'deleted'
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PlannerFeedbackCommentRow {
    pub submission_id: i64,
    pub comment: Option<String>,
    pub media_comment_id: Option<String>,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub anonymous: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
    pub anonymous_grading: Option<bool>,
    pub course_id: i64,
}

/// Last non-student visible teacher comment for each submission in `submission_ids`
/// (`Submission#last_teacher_comment` for `Api::V1::PlannerItem#feedback_data`).
pub async fn planner_last_teacher_comments(
    pool: &PgPool,
    student_id: i64,
    submission_ids: &[i64],
) -> Result<Vec<PlannerFeedbackCommentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (sc.submission_id)
             sc.submission_id,
             sc.comment,
             sc.media_comment_id,
             sc.author_id,
             COALESCE(sc.author_name, u.short_name, u.name) AS author_name,
             sc.anonymous,
             a.anonymous_peer_reviews,
             a.anonymous_grading,
             s.course_id
         FROM public.submission_comments sc
         JOIN public.submissions s ON s.id = sc.submission_id
         JOIN public.assignments a ON a.id = s.assignment_id
         LEFT JOIN public.users u ON u.id = sc.author_id
         WHERE sc.submission_id = ANY($1)
           AND sc.author_id IS DISTINCT FROM $2
           AND COALESCE(sc.hidden, FALSE) = FALSE
           AND COALESCE(sc.draft, FALSE) = FALSE
         ORDER BY sc.submission_id, sc.created_at DESC, sc.id DESC",
    )
    .bind(submission_ids)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, FromRow)]
pub struct StreamReview {
    pub course_id: i64,
    pub assignment_id: i64,
    pub title: Option<String>,
    pub user_id: i64,
    pub user_name: Option<String>,
    pub anonymous: Option<bool>,
    pub anonymous_id: Option<String>,
    pub unsubmitted: Option<bool>,
}

/// Load the live associations of the assessment request saved in the stream.
pub async fn stream_review(
    pool: &PgPool,
    asset_id: i64,
    assessor_asset_id: Option<i64>,
) -> Result<Option<StreamReview>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.course_id, s.assignment_id, a.title, s.user_id, u.name AS user_name,
                a.anonymous_peer_reviews AS anonymous, s.anonymous_id,
                reviewer.workflow_state = 'unsubmitted' AS unsubmitted
         FROM public.submissions s
         JOIN public.assignments a ON a.id = s.assignment_id
         JOIN public.users u ON u.id = s.user_id
         LEFT JOIN public.submissions reviewer ON reviewer.id = $2
         WHERE s.id = $1",
    )
    .bind(asset_id)
    .bind(assessor_asset_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PlannerPeerReviewRow {
    pub id: i64,
    pub user_id: i64,
    pub asset_id: i64,
    pub course_id: i64,
    pub assignment_id: i64,
    pub assignment_title: Option<String>,
    pub anonymous_peer_reviews: Option<bool>,
    pub asset_anonymous_id: Option<String>,
    pub assessor_workflow_state: String,
    pub peer_reviews_due_at: Option<NaiveDateTime>,
    pub assessor_cached_due_date: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// `PlannerController#peer_reviews_collection` (`User#submissions_needing_peer_review`).
pub async fn planner_peer_reviews(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    exclude_praa_course_ids: &[i64],
    start: NaiveDateTime,
    end: NaiveDateTime,
    completion_filter: Option<&str>,
) -> Result<Vec<PlannerPeerReviewRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let comp_clause = match completion_filter {
        Some("incomplete_items") => {
            "AND NOT EXISTS (
                 SELECT 1 FROM public.planner_overrides po
                 WHERE po.plannable_type = 'AssessmentRequest'
                   AND po.plannable_id = ar.id
                   AND po.user_id = $1
                   AND po.marked_complete = TRUE
             )"
        }
        Some("complete_items") => {
            "AND EXISTS (
                 SELECT 1 FROM public.planner_overrides po
                 WHERE po.plannable_type = 'AssessmentRequest'
                   AND po.plannable_id = ar.id
                   AND po.user_id = $1
                   AND po.marked_complete = TRUE
             )"
        }
        _ => "",
    };
    let praa_clause = if exclude_praa_course_ids.is_empty() {
        ""
    } else {
        "AND NOT (assessor_asset.course_id = ANY($5))"
    };
    let sql = format!(
        "SELECT DISTINCT ON (ar.id)
             ar.id,
             ar.user_id,
             ar.asset_id,
             s.course_id,
             a.id AS assignment_id,
             a.title AS assignment_title,
             a.anonymous_peer_reviews,
             s.anonymous_id AS asset_anonymous_id,
             assessor_asset.workflow_state AS assessor_workflow_state,
             a.peer_reviews_due_at,
             assessor_asset.cached_due_date AS assessor_cached_due_date,
             ar.workflow_state,
             ar.created_at,
             ar.updated_at
         FROM public.assessment_requests ar
         JOIN public.submissions s
           ON s.id = ar.asset_id
          AND ar.asset_type = 'Submission'
          AND s.workflow_state <> 'deleted'
         JOIN public.assignments a
           ON a.id = s.assignment_id
          AND a.workflow_state = 'published'
          AND a.peer_reviews = TRUE
         JOIN public.submissions assessor_asset
           ON assessor_asset.id = ar.assessor_asset_id
          AND assessor_asset.assignment_id = a.id
          AND assessor_asset.course_id = ANY($2)
         JOIN public.enrollments e
           ON e.user_id = ar.user_id
          AND e.course_id = assessor_asset.course_id
          AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         WHERE ar.assessor_id = $1
           AND ar.workflow_state <> 'deleted'
           AND assessor_asset.cached_due_date > $3
           AND assessor_asset.cached_due_date <= $4
           {praa_clause}
           {comp_clause}
         ORDER BY ar.id ASC"
    );
    let mut q = sqlx::query_as(&sql)
        .bind(user_id)
        .bind(course_ids)
        .bind(start)
        .bind(end);
    if !exclude_praa_course_ids.is_empty() {
        q = q.bind(exclude_praa_course_ids);
    }
    q.fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct TeacherTodoMetricsRow {
    pub on_time_needs_grading_count: i64,
    pub late_needs_grading_count: i64,
    pub resubmitted_needs_grading_count: i64,
    pub submitted_submissions_count: i64,
    pub total_submissions_count: i64,
}

/// `Assignments::TeacherTodoMetricsQuery#metrics` in a single query.
pub async fn teacher_todo_metrics(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    section_ids: Option<&[i64]>,
    has_sub_assignments: bool,
    exclude_ids: &[i64],
) -> Result<TeacherTodoMetricsRow, sqlx::Error> {
    let asg_filter = if has_sub_assignments {
        "s.assignment_id IN (SELECT sub.id FROM public.assignments sub WHERE sub.parent_assignment_id = $1 AND sub.workflow_state <> 'deleted')"
    } else {
        "s.assignment_id = $1"
    };
    let sql = format!(
        "WITH active_subs AS (
             SELECT DISTINCT ON (s.id)
                 s.id,
                 s.submission_type,
                 s.workflow_state,
                 s.score,
                 s.grade_matches_current_submission,
                 COALESCE(s.excused, FALSE) AS excused,
                 s.custom_grade_status_id,
                 s.late_policy_status,
                 s.submitted_at,
                 s.cached_due_date,
                 s.quiz_submission_id,
                 qs.workflow_state AS quiz_sub_state
             FROM public.submissions s
             JOIN public.enrollments se
               ON se.user_id = s.user_id
              AND se.course_id = $2
              AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND se.workflow_state = 'active'
             LEFT JOIN public.quiz_submissions qs ON qs.id = s.quiz_submission_id
             WHERE {asg_filter}
               AND s.workflow_state <> 'deleted'
               AND ($3::bigint[] IS NULL OR se.course_section_id = ANY($3))
               AND NOT (s.id = ANY($4))
             ORDER BY s.id
         ),
         classified AS (
             SELECT
                 id,
                 submission_type,
                 excused,
                 grade_matches_current_submission,
                 (submission_type IS NOT NULL
                  AND NOT excused
                  AND (workflow_state = 'pending_review'
                       OR (workflow_state IN ('submitted', 'graded')
                           AND (score IS NULL OR grade_matches_current_submission = FALSE)))) AS needs_grading,
                 (NOT excused
                  AND custom_grade_status_id IS NULL
                  AND (late_policy_status = 'late'
                       OR (late_policy_status IS NULL
                           AND submitted_at IS NOT NULL
                           AND cached_due_date IS NOT NULL
                           AND submitted_at >= cached_due_date +
                               CASE submission_type WHEN 'online_quiz' THEN interval '1 minute' ELSE interval '0 minutes' END
                           AND (quiz_submission_id IS NULL OR quiz_sub_state = 'complete')))) AS is_late,
                 (excused
                  OR custom_grade_status_id IS NOT NULL
                  OR late_policy_status = 'extended'
                  OR (late_policy_status IS DISTINCT FROM 'late'
                      AND (submitted_at IS NULL
                           OR cached_due_date IS NULL
                           OR submitted_at < cached_due_date +
                               CASE submission_type WHEN 'online_quiz' THEN interval '1 minute' ELSE interval '0 minutes' END
                           OR quiz_sub_state <> 'complete'))) AS is_not_late
             FROM active_subs
         )
         SELECT
             COUNT(*) FILTER (WHERE needs_grading AND is_not_late)::bigint AS on_time_needs_grading_count,
             COUNT(*) FILTER (WHERE needs_grading AND is_late)::bigint AS late_needs_grading_count,
             COUNT(*) FILTER (WHERE needs_grading AND grade_matches_current_submission = FALSE)::bigint AS resubmitted_needs_grading_count,
             COUNT(*) FILTER (WHERE submission_type IS NOT NULL AND NOT excused)::bigint AS submitted_submissions_count,
             COUNT(*) FILTER (WHERE NOT excused)::bigint AS total_submissions_count
         FROM classified"
    );
    sqlx::query_as(&sql)
        .bind(assignment_id)
        .bind(course_id)
        .bind(section_ids)
        .bind(exclude_ids)
        .fetch_one(pool)
        .await
}

/// `TeacherTodoMetricsQuery#submission_ids_resolved_for_grader`: submissions
/// `user_id` already scored provisionally, plus those other graders took to
/// the threshold (2 for students in the moderation set, else 1).
pub async fn moderated_resolved_submission_ids(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT s.id FROM public.submissions s
         JOIN public.moderated_grading_provisional_grades pg ON pg.submission_id = s.id
         WHERE s.assignment_id = $1 AND pg.final = FALSE
         GROUP BY s.id, s.user_id
         HAVING bool_or(pg.scorer_id = $2 AND pg.score IS NOT NULL)
             OR COUNT(*) FILTER (WHERE pg.scorer_id <> $2) >=
                CASE WHEN EXISTS (SELECT 1 FROM public.moderated_grading_selections mgs
                                  WHERE mgs.assignment_id = $1 AND mgs.student_id = s.user_id)
                     THEN 2 ELSE 1 END",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Course metadata needed by `dashboard_sidebar` and `dashboard_stream_items`.
pub async fn course_sidebar_info(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>, Option<String>, Option<String>, Option<String>, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, settings, course_code, time_zone, workflow_state
         FROM public.courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// True when any discussion topic / announcement in `topic_ids` is inactive, delayed, or section-specific.
pub async fn has_special_stream_topic(
    pool: &PgPool,
    topic_ids: &[i64],
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    if topic_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM public.discussion_topics dt
             WHERE dt.id = ANY($1)
               AND (dt.workflow_state <> 'active'
                    OR (dt.delayed_post_at IS NOT NULL AND dt.delayed_post_at > $2)
                    OR COALESCE(dt.is_section_specific, FALSE) = TRUE)
         )",
    )
    .bind(topic_ids)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// True when any of `course_ids` has an active `PeerReviewSubAssignment` (the Coming Up
/// sidebar renders those with peer-review icons and parent links, not ported).
pub async fn has_active_peer_review_sub_assignments(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM public.assignments
            WHERE context_type = 'Course' AND context_id = ANY($1)
              AND type = 'PeerReviewSubAssignment' AND workflow_state <> 'deleted'
        )",
    )
    .bind(course_ids)
    .fetch_one(pool)
    .await
}

/// One quiz of `User#ungraded_quizzes(needing_submitting: true, scope_only: true)`.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct UngradedQuizTodoRow {
    pub id: i64,
    pub context_id: i64,
    pub due_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub user_due_date: NaiveDateTime,
}

/// `Quizzes::Quiz.not_ignored_by(user, "viewing").for_course(course_ids).available.not_locked
/// .ungraded_due_between_for_user(due_after, due_before, user).need_submitting_info(user, 15)
/// .reorder(:due_at, :id)`.
pub async fn ungraded_quizzes_needing_submitting(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    due_after: NaiveDateTime,
    due_before: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<Vec<UngradedQuizTodoRow>, sqlx::Error> {
    ungraded_quiz_todos(pool, user_id, course_ids, due_after, due_before, now, 15).await
}

pub async fn ungraded_quiz_todos(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    due_after: NaiveDateTime,
    due_before: NaiveDateTime,
    now: NaiveDateTime,
    limit: i64,
) -> Result<Vec<UngradedQuizTodoRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "WITH overrides AS (
           SELECT DISTINCT ON (o.quiz_id, o.user_id) *
           FROM (
             SELECT ao.quiz_id, aos.user_id, ao.due_at, ao.due_at_overridden, 1 AS priority
             FROM public.assignment_overrides ao
             INNER JOIN public.assignment_override_students aos
               ON ao.id = aos.assignment_override_id AND ao.set_type = 'ADHOC'
             WHERE aos.user_id = $1 AND ao.workflow_state = 'active' AND aos.workflow_state <> 'deleted'
             UNION
             SELECT ao.quiz_id, e.user_id, ao.due_at, ao.due_at_overridden, 1 AS priority
             FROM public.assignment_overrides ao
             INNER JOIN public.enrollments e ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection'
             WHERE e.user_id = $1 AND e.workflow_state NOT IN ('rejected', 'deleted', 'inactive')
               AND ao.workflow_state = 'active'
             UNION
             SELECT q.id, e.user_id, q.due_at, FALSE AS due_at_overridden, 2 AS priority
             FROM public.quizzes q
             INNER JOIN public.enrollments e ON e.course_id = q.context_id
             WHERE e.workflow_state NOT IN ('rejected', 'deleted', 'inactive')
               AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND e.user_id = $1 AND q.assignment_id IS NULL AND NOT q.only_visible_to_overrides
           ) o
           ORDER BY o.user_id ASC, o.quiz_id ASC, priority ASC, o.due_at_overridden DESC, o.due_at DESC NULLS FIRST
         )
         SELECT quizzes.id, quizzes.context_id, quizzes.due_at, quizzes.created_at,
                quizzes.title, quizzes.points_possible, quizzes.user_due_date
         FROM (
           SELECT CASE WHEN overrides.due_at_overridden THEN overrides.due_at ELSE q.due_at END AS user_due_date, q.*
           FROM public.quizzes q INNER JOIN overrides ON overrides.quiz_id = q.id
         ) AS quizzes
         WHERE NOT EXISTS (
             SELECT 1 FROM public.ignores
             WHERE asset_type = 'Quizzes::Quiz' AND user_id = $1 AND purpose = 'viewing'
               AND asset_id = quizzes.id)
           AND quizzes.context_type = 'Course' AND quizzes.context_id = ANY($2)
           AND quizzes.workflow_state = 'available'
           AND (quizzes.unlock_at IS NULL OR quizzes.unlock_at < $5)
           AND (quizzes.lock_at IS NULL OR quizzes.lock_at > $5)
           AND quizzes.user_due_date BETWEEN $3 AND $4
           AND quizzes.assignment_id IS NULL
           AND (SELECT COUNT(id) FROM public.quiz_submissions
                WHERE quiz_id = quizzes.id AND workflow_state = 'complete' AND user_id = $1) = 0
         ORDER BY quizzes.due_at, quizzes.id
         LIMIT $6",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(due_after)
    .bind(due_before)
    .bind(now)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// `(assignment_id, grade, workflow_state)` of `user`'s submissions to `assignment_ids`,
/// for `courses/_recent_event`'s `readable_grade(submission)`. One row per assignment.
pub async fn user_submission_grades(
    pool: &PgPool,
    user_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, Option<String>, String)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (assignment_id) assignment_id, grade, workflow_state
         FROM public.submissions
         WHERE user_id = $1 AND assignment_id = ANY($2)
         ORDER BY assignment_id, id",
    )
    .bind(user_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// `UserLearningObjectScopes#assignments_needing_moderation`: unpublished moderated
/// assignments `user` is the final grader of, with a provisional grade on a
/// submission that needs grading. Rails doesn't order these.
pub async fn todo_assignments_needing_moderation(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    checkpoint_enabled_courses: &[i64],
) -> Result<Vec<TodoAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.context_id, c.name AS course_name, c.course_code AS course_short_name,
                a.due_at, NULL::timestamp AS cached_due_date, a.created_at, a.updated_at,
                COALESCE(a.type, 'Assignment') AS type, a.sub_assignment_tag, a.parent_assignment_id
         FROM public.assignments a
         JOIN public.courses c ON c.id = a.context_id
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.workflow_state <> 'deleted'
           AND (a.type IS NULL OR a.type = 'Assignment')
           AND a.submission_types IS NOT NULL
           AND a.submission_types NOT IN ('', 'none', 'not_graded', 'on_paper', 'wiki_page')
           AND NOT (a.context_id = ANY($3) AND a.has_sub_assignments = TRUE)
           AND NOT EXISTS (
             SELECT 1 FROM public.ignores ig
             WHERE ig.asset_type = 'Assignment' AND ig.asset_id = a.id
               AND ig.user_id = $1 AND ig.purpose = 'moderation')
           AND a.final_grader_id = $1
           AND a.moderated_grading = TRUE
           AND a.grades_published_at IS NULL
           AND a.id IN (
             SELECT s.assignment_id
             FROM public.moderated_grading_provisional_grades pg
             JOIN public.submissions s ON s.id = pg.submission_id
             WHERE s.assignment_id = a.id
               AND s.submission_type IS NOT NULL
               AND (s.excused = false OR s.excused IS NULL)
               AND (s.workflow_state = 'pending_review'
                    OR (s.workflow_state IN ('submitted', 'graded')
                        AND (s.score IS NULL OR s.grade_matches_current_submission = false))))
         LIMIT 100",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(checkpoint_enabled_courses)
    .fetch_all(pool)
    .await
}

/// `User#peer_review_sub_assignments_needing_submitting` (`ORDER BY due_at`, limit 15).
pub async fn todo_peer_review_sub_assignments_needing_submitting(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    due_after: NaiveDateTime,
    due_before: NaiveDateTime,
) -> Result<Vec<TodoAssignmentRow>, sqlx::Error> {
    peer_review_submission_todos(pool, user_id, course_ids, due_after, due_before, 15).await
}

pub async fn peer_review_submission_todos(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    due_after: NaiveDateTime,
    due_before: NaiveDateTime,
    limit: i64,
) -> Result<Vec<TodoAssignmentRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.context_id, c.name AS course_name, c.course_code AS course_short_name,
                a.due_at, NULL::timestamp AS cached_due_date, a.created_at, a.updated_at,
                a.type, a.sub_assignment_tag, a.parent_assignment_id
         FROM public.assignments a
         JOIN public.courses c ON c.id = a.context_id
         WHERE a.context_type = 'Course'
           AND a.context_id = ANY($2)
           AND a.type = 'PeerReviewSubAssignment'
           AND a.workflow_state = 'published'
           AND a.submission_types IS NOT NULL
           AND a.submission_types NOT IN ('', 'none', 'not_graded', 'on_paper', 'wiki_page')
           AND NOT EXISTS (
             SELECT 1 FROM public.ignores ig
             WHERE ig.asset_type = 'Assignment' AND ig.asset_id = a.id
               AND ig.user_id = $1 AND ig.purpose = 'submitting')
           AND NOT EXISTS (
             SELECT 1 FROM public.submissions s
             WHERE s.assignment_id = a.id AND s.workflow_state <> 'deleted'
               AND (s.submission_type IS NOT NULL OR s.excused = TRUE) AND s.user_id = $1)
           AND (a.due_at IS NULL OR a.due_at > $3)
           AND (a.due_at IS NULL OR a.due_at <= $4)
         ORDER BY a.due_at
         LIMIT $5",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(due_after)
    .bind(due_before)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// `Course#section_visibilities_for(user)`: `(course_section_id,
/// limit_privileges_to_course_section)` of the user's enrollments that aren't
/// deleted, rejected or inactive; temporary ones only while their state is active.
pub async fn user_course_section_visibilities(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Vec<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.course_section_id, COALESCE(e.limit_privileges_to_course_section, FALSE)
         FROM public.enrollments e
         WHERE e.user_id = $1 AND e.course_id = $2
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
           AND (e.temporary_enrollment_source_user_id IS NULL
                OR EXISTS (SELECT 1 FROM public.enrollment_states es
                           WHERE es.enrollment_id = e.id AND es.state = 'active'))
         ORDER BY e.id",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `api_find_all(Course, ["sis_course_id:..."])` within the domain root account.
pub async fn course_ids_by_sis_source_id(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.courses WHERE root_account_id = $1 AND sis_source_id = $2 ORDER BY id",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .fetch_all(pool)
    .await
}

/// `Canvas::ICU.collation_key` (numeric collation) ranks for `keys`: equal keys
/// share a rank, via the `und-u-kn-true` collation Canvas indexes with.
pub async fn icu_numeric_ranks(pool: &PgPool, keys: &[String]) -> Result<Vec<i64>, sqlx::Error> {
    if keys.is_empty() {
        return Ok(vec![]);
    }
    let idxs: Vec<i32> = (0..keys.len() as i32).collect();
    let rows: Vec<(i32, i64)> = sqlx::query_as(
        r#"SELECT i, dense_rank() OVER (ORDER BY k COLLATE "public"."und-u-kn-true")
           FROM unnest($1::int4[], $2::text[]) AS t(i, k)"#,
    )
    .bind(&idxs)
    .bind(keys)
    .fetch_all(pool)
    .await?;
    let mut ranks = vec![0i64; keys.len()];
    for (i, r) in rows {
        ranks[i as usize] = r;
    }
    Ok(ranks)
}

/// `(topic id, course id)` for the course-context topics among `topic_ids`.
pub async fn stream_topic_course_ids(pool: &PgPool, topic_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id FROM public.discussion_topics
         WHERE id = ANY($1) AND context_type = 'Course' ORDER BY id",
    )
    .bind(topic_ids)
    .fetch_all(pool)
    .await
}

/// `user.conversation_participant(conversation_id)`: `(workflow_state, last_message_at)`.
pub async fn stream_conversation_participant(
    pool: &PgPool,
    user_id: i64,
    conversation_id: i64,
) -> Result<Option<(Option<String>, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT workflow_state, last_message_at FROM public.conversation_participants
         WHERE user_id = $1 AND conversation_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .bind(conversation_id)
    .fetch_optional(pool)
    .await
}

/// `participant.messages.human.first`: the newest undeleted, non-generated
/// message the user takes part in, as `(author_id, body, author short name)`.
pub async fn stream_conversation_last_message(
    pool: &PgPool,
    user_id: i64,
    conversation_id: i64,
) -> Result<Option<(Option<i64>, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT m.author_id, m.body, COALESCE(u.short_name, u.name)
         FROM public.conversation_messages m
         JOIN public.conversation_message_participants cmp ON cmp.conversation_message_id = m.id
         LEFT JOIN public.users u ON u.id = m.author_id
         WHERE m.conversation_id = $1 AND cmp.user_id = $2
           AND (cmp.workflow_state <> 'deleted' OR cmp.workflow_state IS NULL)
           AND NOT m.generated
         ORDER BY m.created_at DESC, m.id DESC LIMIT 1",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// One of `User#cached_invitations` (`enrollments.invited_by_date` in
/// courses that aren't deleted) with what `shared/_dashboard_invitation` shows.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DashboardInvitationRow {
    pub id: i64,
    pub uuid: Option<String>,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_settings: Option<String>,
    pub section_name: Option<String>,
    pub role_name: String,
    pub role_workflow_state: String,
    pub role_base_type: String,
    pub role_account_settings: Option<String>,
}

/// `User#cached_invitations` (before the session's and temporary ones), in
/// the order of Rails' unordered `invited_by_date` query, which runs verbatim.
pub async fn dashboard_invitations(pool: &PgPool, user_id: i64) -> Result<Vec<DashboardInvitationRow>, sqlx::Error> {
    dashboard_invitations_with(pool, user_id, None).await
}

/// `User#cached_invitations(include_enrollment_uuid:)`: the user's
/// invitations, then the session's pending one (`invited_by_date`'s first
/// row with that uuid, any user's) unless already listed, then temporary ones.
pub async fn dashboard_invitations_with(
    pool: &PgPool,
    user_id: i64,
    include_uuid: Option<&str>,
) -> Result<Vec<DashboardInvitationRow>, sqlx::Error> {
    let mut order: Vec<i64> = sqlx::query(
        "SELECT \"enrollments\".* FROM \"public\".\"enrollments\" \
         INNER JOIN \"public\".\"enrollment_states\" ON \"enrollment_states\".\"enrollment_id\" = \"enrollments\".\"id\" \
         INNER JOIN \"public\".\"courses\" ON \"courses\".\"id\" = \"enrollments\".\"course_id\" \
         WHERE \"enrollments\".\"user_id\" = $1 AND \"enrollment_states\".\"restricted_access\" = FALSE \
         AND (enrollment_states.state IN ('invited', 'pending_invited')) AND \"courses\".\"workflow_state\" != 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| sqlx::Row::try_get::<i64, _>(r, "id"))
    .collect::<Result<_, _>>()?;
    if let Some(uuid) = include_uuid.filter(|u| !u.is_empty()) {
        let listed: Vec<i64> = sqlx::query_scalar("SELECT id FROM public.enrollments WHERE id = ANY($1) AND uuid = $2")
            .bind(&order)
            .bind(uuid)
            .fetch_all(pool)
            .await?;
        if listed.is_empty() {
            let pending: Option<i64> = sqlx::query_scalar(
                "SELECT \"enrollments\".\"id\" FROM \"public\".\"enrollments\" \
                 INNER JOIN \"public\".\"enrollment_states\" ON \"enrollment_states\".\"enrollment_id\" = \"enrollments\".\"id\" \
                 WHERE \"enrollment_states\".\"restricted_access\" = FALSE \
                 AND (enrollment_states.state IN ('invited', 'pending_invited')) AND \"enrollments\".\"uuid\" = $1 \
                 ORDER BY \"enrollments\".\"id\" ASC LIMIT 1",
            )
            .bind(uuid)
            .fetch_optional(pool)
            .await?;
            order.extend(pending);
        }
    }
    order.extend(temporary_invitation_ids(pool, user_id).await?);
    let rows: Vec<DashboardInvitationRow> = sqlx::query_as(
        "SELECT e.id, e.uuid, e.course_id, c.name AS course_name, c.settings AS course_settings,
                cs.name AS section_name, r.name AS role_name, r.workflow_state AS role_workflow_state,
                r.base_role_type AS role_base_type, ra.settings AS role_account_settings
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         JOIN public.courses c ON c.id = e.course_id
         LEFT JOIN public.course_sections cs ON cs.id = e.course_section_id
         JOIN public.roles r ON r.id = e.role_id
         LEFT JOIN public.accounts ra ON ra.id = r.account_id
         WHERE e.id = ANY($1)",
    )
    .bind(&order)
    .fetch_all(pool)
    .await?;
    // in list order, an enrollment listed twice (invited and temporary) twice
    Ok(order.iter().filter_map(|id| rows.iter().find(|r| r.id == *id).cloned()).collect())
}

/// `(submission id, assignment id, course id, parent assignment id)` for
/// submission stream items.
pub async fn stream_submission_assignments(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<(i64, i64, i64, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, a.context_id, a.parent_assignment_id
         FROM public.submissions s JOIN public.assignments a ON a.id = s.assignment_id
         WHERE s.id = ANY($1) AND a.context_type = 'Course'",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// `enrollments.where(course_id:).active_by_date.exists?` for the user.
pub async fn course_user_has_active_by_date_enrollment(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id
          WHERE e.course_id = $1 AND e.user_id = $2 AND es.state = 'active')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Of `assignment_ids`, those where `has_student_submissions? ||
/// has_student_submissions_for_sub_assignments?` holds as Rails computes it
/// live (an active submission with a `submission_type` and a user, on the
/// assignment or one of its active sub-assignments).
pub async fn assignment_ids_having_student_submission(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT COALESCE(CASE WHEN a.id = ANY($1) THEN a.id END, a.parent_assignment_id)
         FROM public.assignments a JOIN public.submissions s ON s.assignment_id = a.id
         WHERE (a.id = ANY($1) OR (a.parent_assignment_id = ANY($1) AND a.workflow_state <> 'deleted'))
           AND s.workflow_state <> 'deleted' AND s.submission_type IS NOT NULL AND s.user_id IS NOT NULL",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// Of `assignment_ids`, those with a discussion topic (whose JSON nests it).
pub async fn assignment_ids_with_topic(pool: &PgPool, assignment_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_id FROM public.discussion_topics
         WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

/// `@current_user.current_groups`, with Rails' own SQL (no ORDER BY): id and name.
pub async fn user_current_groups_for_planner(pool: &PgPool, user_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT groups.id, groups.name FROM public.groups \
         INNER JOIN public.group_memberships ON groups.id = group_memberships.group_id \
         WHERE group_memberships.user_id = $1 AND groups.non_collaborative = FALSE \
           AND (group_memberships.workflow_state = 'accepted' AND groups.workflow_state <> 'deleted') \
           AND (groups.workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Whether a polymorphic context row exists (`table` is one of the
/// context tables a caller names, never request text).
pub async fn context_row_exists(pool: &PgPool, table: &str, id: i64) -> Result<bool, sqlx::Error> {
    let table = match table {
        "courses" | "groups" | "accounts" | "users" | "assignments" | "assignment_overrides" => table,
        _ => return Ok(false),
    };
    let gid = canvas_core::id::GlobalId(id);
    let (schema, id) = if gid.shard() == 0 {
        ("public".to_owned(), id)
    } else {
        let schema: Option<String> = sqlx::query_scalar(
            r#"SELECT CASE WHEN sh."default" THEN 'public' ELSE quote_ident(n.nspname) END
               FROM public.switchman_shards sh LEFT JOIN pg_namespace n ON n.nspname = sh.name
               WHERE sh.id = $1"#,
        ).bind(gid.shard()).fetch_optional(pool).await?.flatten();
        let Some(schema) = schema else { return Ok(false) };
        (schema, gid.local())
    };
    sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 FROM {schema}.{table} WHERE id = $1)"))
        .bind(id)
        .fetch_one(pool)
        .await
}

/// One `courses/_to_do_list` peer review (`User#submissions_needing_peer_review`).
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct TodoPeerReviewRow {
    pub id: i64,
    /// The reviewee.
    pub user_id: i64,
    pub course_id: i64,
    pub assignment_id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub peer_reviews_due_at: Option<NaiveDateTime>,
    pub anonymous_peer_reviews: Option<bool>,
    pub asset_anonymous_id: Option<String>,
    pub assessor_workflow_state: String,
    pub reviewee_name: Option<String>,
    pub reviewee_short_name: Option<String>,
    pub reviewee_pronouns: Option<String>,
}

/// `submissions_needing_peer_review(contexts:, limit: 100)`: the user's
/// incomplete, unignored requests on published peer-review assignments in
/// `course_ids` (minus `exclude_course_ids`, the peer review allocation
/// courses) whose reviewer submission is due in `(due_after, due_before]`.
/// Rails takes them without an ORDER BY.
pub async fn todo_peer_reviews(
    pool: &PgPool,
    user_id: i64,
    course_ids: &[i64],
    exclude_course_ids: &[i64],
    due_after: NaiveDateTime,
    due_before: NaiveDateTime,
) -> Result<Vec<TodoPeerReviewRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ar.id, ar.user_id, s.course_id, a.id AS assignment_id, a.title, a.points_possible,
                a.peer_reviews_due_at, a.anonymous_peer_reviews, s.anonymous_id AS asset_anonymous_id,
                assessor_asset.workflow_state AS assessor_workflow_state,
                u.name AS reviewee_name, u.short_name AS reviewee_short_name, u.pronouns AS reviewee_pronouns
         FROM public.assessment_requests ar
         JOIN public.submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission'
         JOIN public.assignments a ON a.id = s.assignment_id
         JOIN public.submissions assessor_asset
           ON ar.assessor_asset_id = assessor_asset.id AND assessor_asset.assignment_id = a.id
         JOIN public.enrollments e
           ON e.user_id = ar.user_id AND e.course_id = assessor_asset.course_id
          AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         LEFT JOIN public.users u ON u.id = s.user_id
         WHERE NOT EXISTS (SELECT 1 FROM public.ignores i
                           WHERE i.asset_type = 'AssessmentRequest' AND i.asset_id = ar.id
                             AND i.user_id = $1 AND i.purpose = 'reviewing')
           AND ar.assessor_id = $1
           AND assessor_asset.course_id = ANY($2)
           AND ar.workflow_state = 'assigned'
           AND s.course_id = ANY($2)
           AND NOT (assessor_asset.course_id = ANY($3))
           AND s.workflow_state <> 'deleted'
           AND a.workflow_state = 'published' AND a.peer_reviews = TRUE
           AND assessor_asset.cached_due_date <= $5
           AND assessor_asset.cached_due_date > $4
         LIMIT 100",
    )
    .bind(user_id)
    .bind(course_ids)
    .bind(exclude_course_ids)
    .bind(due_after)
    .bind(due_before)
    .fetch_all(pool)
    .await
}
