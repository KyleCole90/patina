//! Postgres queries for the `users` route group: preferences, custom colors,
//! settings, user profile, avatars, user services, manageable courses,
//! account users index, custom data, comm messages, page views, observees,
//! observer alerts & thresholds & pairing codes, notification preferences,
//! user_for_merge, and grades_for_student.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ============================================================================
// Core user rows & preference storage (`users`, `user_preference_values`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub time_zone: Option<String>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
    pub uuid: Option<String>,
    pub lti_context_id: Option<String>,
    pub lti_id: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_image_updated_at: Option<NaiveDateTime>,
    pub avatar_state: Option<String>,
    pub preferences: Option<String>,
    pub features_used: Option<String>,
    pub stuck_sis_fields: Option<String>,
    pub merged_into_user_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub reminder_time_for_due_dates: Option<i32>,
    pub reminder_time_for_grading: Option<i32>,
    pub initial_enrollment_type: Option<String>,
}

pub async fn find_user(pool: &PgPool, id: i64) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, workflow_state, time_zone, locale,
                browser_locale, uuid, lti_context_id, lti_id, pronouns, avatar_image_url,
                avatar_image_source, avatar_image_updated_at, avatar_state, preferences,
                features_used, stuck_sis_fields, merged_into_user_id, created_at, updated_at,
                reminder_time_for_due_dates, reminder_time_for_grading, initial_enrollment_type
         FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_user(pool: &PgPool, id: i64) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, workflow_state, time_zone, locale,
                browser_locale, uuid, lti_context_id, lti_id, pronouns, avatar_image_url,
                avatar_image_source, avatar_image_updated_at, avatar_state, preferences,
                features_used, stuck_sis_fields, merged_into_user_id, created_at, updated_at,
                reminder_time_for_due_dates, reminder_time_for_grading, initial_enrollment_type
         FROM users WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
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

pub async fn update_user_avatar_state(
    pool: &PgPool,
    user_id: i64,
    avatar_state: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET avatar_state = $1, updated_at = $2 WHERE id = $3")
        .bind(avatar_state)
        .bind(now)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `User#avatar_state=` then `save` (users#update_avatar_image). "none" also
/// clears the image and stamps `avatar_image_updated_at`, so it always writes;
/// any other state writes only when it changes (AR dirty tracking).
pub async fn save_user_avatar_state(
    pool: &PgPool,
    user_id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let sql = if state == "none" {
        "UPDATE users SET avatar_state = $1, avatar_image_url = NULL,
                avatar_image_source = 'no_pic', avatar_image_updated_at = $2, updated_at = $2
         WHERE id = $3"
    } else {
        "UPDATE users SET avatar_state = $1, updated_at = $2
         WHERE id = $3 AND avatar_state IS DISTINCT FROM $1"
    };
    sqlx::query(sql).bind(state).bind(now).bind(scope.stored(user_id)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// `users.name`, for `User#infer_defaults`.
pub async fn user_name(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// The column fills `User#infer_defaults` / `assign_uuid` / `ensure_lti_id`
/// make on save when `name` is already set (bulk-inserted rows lack them).
/// A `used_feature` save also persists the inferred name and preferences
/// the page read, together with the updated list of features.
pub async fn apply_user_save_defaults(
    pool: &PgPool,
    user_id: i64,
    sortable_name: &str,
    lti_id: &str,
    uuid: &str,
    now: NaiveDateTime,
    feature_save: Option<(&str, &str)>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE users SET
                name = COALESCE($6, name),
                features_used = COALESCE($7, features_used),
                preferences = CASE WHEN $7::text IS NULL THEN preferences ELSE COALESCE(preferences, E'--- {}\\n') END,
                short_name = NULLIF(short_name, ''),
                sortable_name = COALESCE(NULLIF(sortable_name, ''), $2),
                reminder_time_for_due_dates = COALESCE(reminder_time_for_due_dates, 172800),
                reminder_time_for_grading = COALESCE(reminder_time_for_grading, 0),
                initial_enrollment_type = CASE WHEN initial_enrollment_type IN
                    ('student','teacher','ta','observer') THEN initial_enrollment_type END,
                lti_id = COALESCE(lti_id, $3), uuid = COALESCE(uuid, $4), updated_at = $5
         WHERE id = $1 AND ($7::text IS NOT NULL OR short_name = ''
                OR sortable_name IS NULL OR sortable_name = ''
                OR reminder_time_for_due_dates IS NULL OR reminder_time_for_grading IS NULL
                OR (initial_enrollment_type IS NOT NULL
                    AND initial_enrollment_type NOT IN ('student','teacher','ta','observer'))
                OR lti_id IS NULL OR uuid IS NULL)",
    )
    .bind(scope.stored(user_id)?)
    .bind(sortable_name)
    .bind(lti_id)
    .bind(uuid)
    .bind(now)
    .bind(feature_save.map(|(name, _)| name))
    .bind(feature_save.map(|(_, list)| list))
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_user_basic_fields(
    pool: &PgPool,
    user_id: i64,
    name: Option<&str>,
    short_name: Option<&str>,
    sortable_name: Option<&str>,
    time_zone: Option<&str>,
    locale: Option<&str>,
    pronouns: Option<&str>,
    preferences: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE users
         SET name = $1, short_name = $2, sortable_name = $3, time_zone = $4,
             locale = $5, pronouns = $6, preferences = $7, updated_at = $8
         WHERE id = $9",
    )
    .bind(name)
    .bind(short_name)
    .bind(sortable_name)
    .bind(time_zone)
    .bind(locale)
    .bind(pronouns)
    .bind(preferences)
    .bind(now)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn terminate_user_sessions(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET last_logged_out = $1, updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query(
        "UPDATE access_tokens
         SET updated_at = $1, permanent_expires_at = $1
         WHERE user_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn get_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT value FROM user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key IS NULL LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .fetch_optional(pool)
    .await
    .map(|opt| opt.flatten())
}

pub async fn upsert_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    value_yaml: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO user_preference_values (user_id, key, sub_key, value)
         VALUES ($1, $2, NULL, $3)
         ON CONFLICT (user_id, key) WHERE sub_key IS NULL
         DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(scope.stored(user_id)?)
    .bind(key)
    .bind(value_yaml)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn student_course_account_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT c.account_id
         FROM enrollments e
         INNER JOIN courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.type = 'StudentEnrollment'
           AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
           AND c.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Check whether a context referenced by an `asset_string` exists
/// (`Context.find_by_asset_string`), returning the canonical `asset_string` if found.
pub async fn context_exists_by_asset_string(
    pool: &PgPool,
    prefix: &str,
    id: i64,
) -> Result<bool, sqlx::Error> {
    let sql = match prefix {
        "course" => "SELECT EXISTS(SELECT 1 FROM courses WHERE id = $1)",
        "group" => "SELECT EXISTS(SELECT 1 FROM groups WHERE id = $1)",
        "user" => "SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)",
        "account" => "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = $1)",
        _ => return Ok(false),
    };
    sqlx::query_scalar(sql).bind(id).fetch_one(pool).await
}

// ============================================================================
// Profiles, Links, Services, Avatars
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserProfileRow {
    pub id: i64,
    pub user_id: i64,
    pub title: Option<String>,
    pub bio: Option<String>,
    pub pronunciation: Option<String>,
}

pub async fn find_user_profile(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<UserProfileRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, title, bio, pronunciation
         FROM user_profiles WHERE user_id = $1 LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn upsert_user_profile(
    pool: &PgPool,
    user_id: i64,
    title: Option<&str>,
    bio: Option<&str>,
    pronunciation: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT id FROM user_profiles WHERE user_id = $1 LIMIT 1")
            .bind(scope.stored(user_id)?)
            .fetch_optional(&mut *scope.tx)
            .await?;
    if let Some(pid) = existing {
        sqlx::query(
            "UPDATE user_profiles SET title = $1, bio = $2, pronunciation = $3 WHERE id = $4",
        )
        .bind(title)
        .bind(bio)
        .bind(pronunciation)
        .bind(pid)
        .execute(&mut *scope.tx)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO user_profiles (user_id, title, bio, pronunciation)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(scope.stored(user_id)?)
        .bind(title)
        .bind(bio)
        .bind(pronunciation)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct UserProfileLinkRow {
    pub url: Option<String>,
    pub title: Option<String>,
}

pub async fn user_profile_links(
    pool: &PgPool,
    user_profile_id: i64,
) -> Result<Vec<UserProfileLinkRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT url, title FROM user_profile_links
         WHERE user_profile_id = $1 ORDER BY id ASC",
    )
    .bind(user_profile_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct UserServiceRow {
    pub id: i64,
    pub service: String,
    pub r#type: Option<String>,
    pub service_user_id: String,
    pub service_user_url: Option<String>,
    pub service_user_name: Option<String>,
    pub visible: Option<bool>,
}

pub async fn list_user_services(
    pool: &PgPool,
    user_id: i64,
    service_types: Option<&[String]>,
    visible_only: bool,
) -> Result<Vec<UserServiceRow>, sqlx::Error> {
    match (service_types, visible_only) {
        (Some(types), false) => {
            sqlx::query_as(
                "SELECT id, service, type, service_user_id, service_user_url, service_user_name, visible
                 FROM user_services
                 WHERE user_id = $1 AND type = ANY($2)
                 ORDER BY id ASC",
            )
            .bind(user_id)
            .bind(types)
            .fetch_all(pool)
            .await
        }
        (None, false) => {
            sqlx::query_as(
                "SELECT id, service, type, service_user_id, service_user_url, service_user_name, visible
                 FROM user_services
                 WHERE user_id = $1
                 ORDER BY id ASC",
            )
            .bind(user_id)
            .fetch_all(pool)
            .await
        }
        (None, true) => {
            sqlx::query_as(
                "SELECT id, service, type, service_user_id, service_user_url, service_user_name, visible
                 FROM user_services
                 WHERE user_id = $1 AND visible = true
                 ORDER BY id ASC",
            )
            .bind(user_id)
            .fetch_all(pool)
            .await
        }
        (Some(types), true) => {
            sqlx::query_as(
                "SELECT id, service, type, service_user_id, service_user_url, service_user_name, visible
                 FROM user_services
                 WHERE user_id = $1 AND visible = true AND type = ANY($2)
                 ORDER BY id ASC",
            )
            .bind(user_id)
            .bind(types)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn user_past_lti_uuid(
    pool: &PgPool,
    user_id: i64,
    context_id: i64,
    context_type: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_uuid FROM user_past_lti_ids
         WHERE user_id = $1 AND context_id = $2 AND context_type = $3
         LIMIT 1",
    )
    .bind(user_id)
    .bind(context_id)
    .bind(context_type)
    .fetch_optional(pool)
    .await
    .map(|o| o.flatten())
}

/// Candidates for User#profile_pics_folder.active_file_attachments
/// with a thumbnail. The serializer checks the image content type.
pub async fn profile_picture_candidates(pool: &PgPool, user_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.content_type FROM attachments a
          WHERE a.folder_id = (
              SELECT id FROM folders WHERE context_type = 'User' AND context_id = $1
                AND name = 'profile pictures' AND workflow_state <> 'deleted' ORDER BY id LIMIT 1
          ) AND a.file_state <> 'deleted'
            AND (a.instfs_uuid IS NOT NULL OR EXISTS (
                SELECT 1 FROM thumbnails t WHERE t.parent_id = a.id AND t.thumbnail = 'thumb'
            ))
          ORDER BY a.id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_first_email_channel(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<(i64, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, confirmation_code
         FROM communication_channels
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired'
         ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_last_login_for_account(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MAX(current_login_at) FROM pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted' AND account_id = $2",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
    .map(|o| o.flatten())
}

pub async fn batch_user_last_login(
    pool: &PgPool,
    user_ids: &[i64],
    root_account_id: i64,
) -> Result<Vec<(i64, Option<NaiveDateTime>)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT user_id, MAX(current_login_at)
         FROM pseudonyms
         WHERE user_id = ANY($1) AND workflow_state <> 'deleted' AND account_id = $2
         GROUP BY user_id",
    )
    .bind(user_ids)
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Account users listing (`GET /api/v1/accounts/:account_id/users`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct AccountUserListRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub email: Option<String>,
    pub last_login: Option<NaiveDateTime>,
}

/// The pseudonym subquery from `UserSearch.order_scope`. Only the login
/// sort excludes deleted pseudonyms when listing non-deleted users.
pub enum LoginField {
    Login,
    Sis,
    Integration,
}

pub struct LoginOrder {
    pub root_id: i64,
    pub sort: LoginField,
    pub collation: &'static str,
    pub desc: bool,
}

/// `SisPseudonym.order` after the workflow state, in the viewer's locale.
fn login_priority(collation: &'static str) -> String {
    format!(r#"p.workflow_state, p.sis_user_id IS NULL, p.unique_id COLLATE public."{collation}", p.position"#)
}

/// `SisPseudonym.for` with no account context: the live logins on the
/// default shard (`all_active_pseudonyms`).
pub async fn profile_login_id(pool: &PgPool, user: i64, collation: &'static str) -> Result<Option<i64>, sqlx::Error> {
    let sql = format!(
        "SELECT p.id FROM pseudonyms p WHERE p.user_id = $1 AND p.workflow_state <> 'deleted'
           AND p.id BETWEEN 0 AND $2 - 1 ORDER BY {} LIMIT 1",
        login_priority(collation),
    );
    sqlx::query_scalar(&sql).bind(user).bind(canvas_core::id::IDS_PER_SHARD).fetch_optional(pool).await
}

/// SisPseudonym.for after merging two sets of logins.
pub async fn merged_login(pool: &PgPool, user: i64, root: i64, collation: &'static str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(&format!(
        "SELECT p.unique_id FROM pseudonyms p WHERE p.user_id = $1 AND p.account_id = $2
         AND p.workflow_state <> 'deleted' ORDER BY {} LIMIT 1", login_priority(collation)
    )).bind(user).bind(root).fetch_optional(pool).await
}

impl LoginOrder {
    fn sql(&self) -> String {
        let (column, filter) = match self.sort {
            LoginField::Login => ("unique_id", "AND p.workflow_state <> 'deleted'"),
            LoginField::Sis => ("sis_user_id", ""),
            LoginField::Integration => ("integration_id", ""),
        };
        let order = if self.desc { " DESC NULLS LAST, u.id DESC" } else { "" };
        format!(
            r#" ORDER BY (SELECT p.{column} FROM pseudonyms p
                         WHERE p.user_id = u.id {filter} AND p.account_id = {}
                         ORDER BY {} LIMIT 1){order}"#,
            self.root_id, login_priority(self.collation),
        )
    }
}

pub async fn account_users_base(
    pool: &PgPool,
    account_id: i64,
    include_deleted_users: bool,
    uuids: Option<&[String]>,
    enrollment_types: Option<&[String]>,
    login_order: Option<&LoginOrder>,
) -> Result<Vec<AccountUserListRow>, sqlx::Error> {
    // `UserSearch.account_scope` runs on Shard.current, the default shard,
    // even for an account on another shard
    let mut sql = String::from(
        "WITH user_scope AS (WITH inner_user_scope AS MATERIALIZED (
           SELECT user_id FROM user_account_associations WHERE account_id = $1 AND div(id, 10000000000000) = 0",
    );
    if include_deleted_users {
        sql.push_str(" UNION SELECT user_id FROM pseudonyms WHERE account_id = $1 AND div(id, 10000000000000) = 0");
    }
    sql.push_str(
        ") SELECT user_id FROM inner_user_scope)
         SELECT u.id, u.name, u.short_name, u.sortable_name,
                (SELECT cc.path FROM communication_channels cc
                 WHERE cc.user_id = u.id AND cc.path_type = 'email' AND cc.workflow_state <> 'retired'
                 ORDER BY cc.position ASC, cc.id ASC LIMIT 1) AS email,
                (SELECT MAX(p.current_login_at) FROM pseudonyms p
                 WHERE p.user_id = u.id AND p.workflow_state <> 'deleted') AS last_login
         FROM users u
         INNER JOIN user_scope us ON us.user_id = u.id
         WHERE ",
    );
    if include_deleted_users {
        sql.push_str("u.delete_me_frd != TRUE");
    } else {
        sql.push_str("u.workflow_state <> 'deleted'");
    }
    if uuids.is_some() {
        sql.push_str(" AND u.uuid = ANY($2)");
    }
    if enrollment_types.is_some() {
        let idx = if uuids.is_some() { "$3" } else { "$2" };
        sql.push_str(&format!(
            " AND EXISTS (
                SELECT 1 FROM enrollments e
                INNER JOIN course_account_associations caa ON caa.course_id = e.course_id
                WHERE e.user_id = u.id AND caa.account_id = $1
                  AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
                  AND e.type = ANY({idx})
              )"
        ));
    }
    if let Some(order) = login_order {
        sql.push_str(&order.sql());
    } else {
        sql.push_str(" ORDER BY u.id ASC");
    }

    let mut q = sqlx::query_as::<_, AccountUserListRow>(&sql).bind(account_id);
    if let Some(u) = uuids {
        q = q.bind(u);
    }
    if let Some(et) = enrollment_types {
        q = q.bind(et);
    }
    q.fetch_all(pool).await
}

// ============================================================================
// Manageable courses (`GET /users/:user_id/manageable_courses`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ManageableCourseRow {
    pub id: i64,
    pub name: String,
    pub course_code: Option<String>,
    pub sis_source_id: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub enrollment_term_id: i64,
    pub term_name: Option<String>,
    pub term_start_at: Option<NaiveDateTime>,
    pub term_root_account_id: i64,
    pub term_sis_source_id: Option<String>,
    pub account_name: Option<String>,
    pub is_default_term: bool,
}

/// The per-shard name order and limit precede the controller's term sort.
pub async fn manageable_courses(
    pool: &PgPool,
    user_id: i64,
    include_concluded: bool,
    now: NaiveDateTime,
    collation: &'static str,
    query: Option<(&str, i64)>,
) -> Result<Vec<ManageableCourseRow>, sqlx::Error> {
    let states = if include_concluded {
        &["active", "completed"][..]
    } else {
        &["active"][..]
    };
    // `$3` is always bound, so the concluded branch still names it.
    let completed_clause = if include_concluded {
        " AND $3::timestamp IS NOT NULL"
    } else {
        " AND c.workflow_state <> 'completed'
          AND ((et.end_at IS NULL OR et.end_at >= $3)
               OR (c.restrict_enrollments_to_course_dates = true AND c.conclude_at >= $3))"
    };
    let limit = if query.is_some() { 50 } else { 100 };
    let query_clause = if query.is_some() {
        " AND ((COALESCE(LOWER(c.name), '') || ' ' || COALESCE(LOWER(c.sis_source_id), '')
                || ' ' || COALESCE(LOWER(c.course_code), '')) LIKE $4 OR c.id = $5)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT DISTINCT c.id, c.name, c.course_code, c.sis_source_id,
                c.name COLLATE public.\"{collation}\" AS sort_key,
                c.start_at, c.conclude_at, c.enrollment_term_id,
                et.name AS term_name, et.start_at AS term_start_at,
                et.root_account_id AS term_root_account_id,
                et.sis_source_id AS term_sis_source_id,
                a.name AS account_name,
                (et.name = 'Default Term') AS is_default_term
         FROM courses c
         INNER JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         INNER JOIN accounts a ON a.id = et.root_account_id
         INNER JOIN (
           SELECT caa.course_id
           FROM course_account_associations caa
           INNER JOIN accounts acc ON acc.id = caa.account_id AND acc.workflow_state = 'active'
           INNER JOIN account_users au ON au.account_id = acc.id AND au.user_id = $1 AND au.workflow_state = 'active'
           UNION
           SELECT e.course_id
           FROM enrollments e
           INNER JOIN enrollment_states es ON es.enrollment_id = e.id AND es.state = ANY($2)
           WHERE e.user_id = $1 AND e.workflow_state = ANY($2)
             AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
         ) cu ON cu.course_id = c.id
         WHERE c.workflow_state <> 'deleted'{completed_clause}{query_clause}
         ORDER BY sort_key LIMIT {limit}"
    );
    let mut q = sqlx::query_as::<_, ManageableCourseRow>(&sql)
        .bind(user_id)
        .bind(states)
        .bind(now);
    if let Some((pattern, id)) = query {
        q = q.bind(pattern).bind(id);
    }
    q.fetch_all(pool).await
}

pub async fn course_nickname_values(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT sub_key, value FROM user_preference_values
         WHERE user_id = $1 AND key = 'course_nicknames'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn master_course_ids(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT course_id FROM master_courses_master_templates
         WHERE course_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_locale(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT locale FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

// ============================================================================
// User for merge (`GET /users/:user_id/user_for_merge`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct MergeEnrollmentRow {
    pub course_name: String,
    pub r#type: String,
    pub role_name: Option<String>,
}

pub async fn current_enrollments_for_merge(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<MergeEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.name AS course_name, e.type, r.name AS role_name
         FROM enrollments e
         INNER JOIN courses c ON c.id = e.course_id
         LEFT JOIN roles r ON r.id = e.role_id
         WHERE e.user_id = $1
           AND e.workflow_state = 'active'
           AND (c.workflow_state = 'available'
                OR (c.workflow_state IN ('created', 'claimed')
                    AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'StudentViewEnrollment')))
         ORDER BY e.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn active_pseudonyms_for_merge(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.unique_id, COALESCE(a.name, '')
         FROM pseudonyms p
         INNER JOIN accounts a ON a.id = p.account_id
         WHERE p.user_id = $1 AND p.workflow_state = 'active'
         ORDER BY p.position ASC, p.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn unretired_email_paths(pool: &PgPool, user_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT path FROM communication_channels
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired'
         ORDER BY position ASC, id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Grades for student (`GET /grades_for_student`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct GradeEnrollmentRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub r#type: String,
    pub associated_user_id: Option<i64>,
    pub course_settings: Option<String>,
    pub course_grading_standard_id: Option<i64>,
    pub course_account_id: i64,
    pub course_root_account_id: i64,
}

pub async fn find_active_enrollment_for_grades(
    pool: &PgPool,
    enrollment_id: i64,
) -> Result<Option<GradeEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.course_id, e.user_id, e.type, e.associated_user_id,
                c.settings AS course_settings, c.grading_standard_id AS course_grading_standard_id,
                c.account_id AS course_account_id, c.root_account_id AS course_root_account_id
         FROM enrollments e
         INNER JOIN courses c ON c.id = e.course_id
         WHERE e.id = $1 AND e.workflow_state = 'active'",
    )
    .bind(enrollment_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoreRow {
    pub current_score: Option<f64>,
    pub unposted_current_score: Option<f64>,
    pub override_score: Option<f64>,
}

pub async fn find_score_for_enrollment(
    pool: &PgPool,
    enrollment_id: i64,
    grading_period_id: Option<i64>,
) -> Result<Option<ScoreRow>, sqlx::Error> {
    match grading_period_id {
        Some(gpid) => {
            sqlx::query_as(
                "SELECT current_score, unposted_current_score, override_score
                 FROM scores
                 WHERE enrollment_id = $1 AND grading_period_id = $2 AND workflow_state = 'active'
                 LIMIT 1",
            )
            .bind(enrollment_id)
            .bind(gpid)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT current_score, unposted_current_score, override_score
                 FROM scores
                 WHERE enrollment_id = $1 AND course_score = true AND workflow_state = 'active'
                 LIMIT 1",
            )
            .bind(enrollment_id)
            .fetch_optional(pool)
            .await
        }
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct GradingStandardRow {
    pub data: Option<String>,
    pub points_based: bool,
    pub scaling_factor: f64,
}

pub async fn find_grading_standard(
    pool: &PgPool,
    id: i64,
) -> Result<Option<GradingStandardRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT data, points_based, scaling_factor::double precision AS scaling_factor
         FROM grading_standards WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// Custom Data (`custom_data`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CustomDataRow {
    pub id: i64,
    pub data_json: String,
}

pub async fn find_custom_data(
    pool: &PgPool,
    user_id: i64,
    namespace: &str,
) -> Result<Option<CustomDataRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, data_json::text AS data_json FROM custom_data
         WHERE user_id = $1 AND namespace = $2 AND div(id, 10000000000000) = 0 LIMIT 1",
    )
    .bind(user_id)
    .bind(namespace)
    .fetch_optional(pool)
    .await
}

/// `CustomData.where(user_id: @context.id, ...).first_or_create!` runs on
/// Shard.current, the default shard, whatever the user's home shard.
pub async fn find_or_create_custom_data(
    pool: &PgPool,
    user_id: i64,
    namespace: &str,
    now: NaiveDateTime,
) -> Result<CustomDataRow, sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    let row = sqlx::query_as(
        "INSERT INTO custom_data (user_id, namespace, data_json, created_at, updated_at)
         VALUES ($1, $2, '{}'::jsonb, $3, $3)
         ON CONFLICT (user_id, namespace) DO UPDATE SET user_id = EXCLUDED.user_id
         RETURNING id, data_json::text AS data_json",
    )
    .bind(user_id)
    .bind(namespace)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn update_custom_data(
    pool: &PgPool,
    id: i64,
    data_json: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE custom_data SET data_json = $1::jsonb, updated_at = $2 WHERE id = $3")
        .bind(data_json)
        .bind(now)
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_custom_data(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("DELETE FROM custom_data WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// Comm Messages (`messages`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CommMessageRow {
    pub id: i64,
    pub created_at: NaiveDateTime,
    pub sent_at: Option<NaiveDateTime>,
    pub workflow_state: Option<String>,
    pub from: Option<String>,
    pub from_name: Option<String>,
    pub to: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub html_body: Option<String>,
}

pub async fn list_comm_messages(
    pool: &PgPool,
    user_id: i64,
    root_account_id: Option<i64>,
    start_time: Option<crate::civil_date::WideTime>,
    end_time: Option<crate::civil_date::WideTime>,
) -> Result<Vec<CommMessageRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT id, created_at, sent_at, workflow_state, \"from\", from_name, \"to\",
                subject, body, html_body
         FROM messages WHERE user_id = $1",
    );
    let mut idx = 2;
    if root_account_id.is_some() {
        sql.push_str(&format!(" AND root_account_id = ${idx}"));
        idx += 1;
    }
    if start_time.is_some() {
        sql.push_str(&format!(" AND created_at >= ${idx}::text::timestamp"));
        idx += 1;
    }
    if end_time.is_some() {
        sql.push_str(&format!(" AND created_at <= ${idx}::text::timestamp"));
    }
    sql.push_str(" ORDER BY created_at DESC, id DESC");

    let mut q = sqlx::query_as::<_, CommMessageRow>(&sql).bind(user_id);
    if let Some(ra) = root_account_id {
        q = q.bind(ra);
    }
    if let Some(st) = start_time {
        q = q.bind(st.pg_literal());
    }
    if let Some(et) = end_time {
        q = q.bind(et.pg_literal());
    }
    q.fetch_all(pool).await
}

pub async fn find_user_message_html(
    pool: &PgPool,
    user_id: i64,
    message_id: i64,
) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT html_body FROM messages WHERE user_id = $1 AND id = $2 LIMIT 1",
    )
    .bind(user_id)
    .bind(message_id)
    .fetch_optional(pool)
    .await
}

// ============================================================================
// Page Views (`page_views`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct PageViewRow {
    pub request_id: String,
    pub session_id: Option<String>,
    pub user_id: i64,
    pub url: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub asset_id: Option<i64>,
    pub asset_type: Option<String>,
    pub controller: Option<String>,
    pub action: Option<String>,
    pub interaction_seconds: Option<f64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_request: Option<bool>,
    pub render_time: Option<f64>,
    pub user_agent: Option<String>,
    pub asset_user_access_id: Option<i64>,
    pub participated: Option<bool>,
    pub summarized: Option<bool>,
    pub account_id: Option<i64>,
    pub real_user_id: Option<i64>,
    pub http_method: Option<String>,
    pub remote_ip: Option<String>,
    pub developer_key_id: Option<i64>,
}

pub async fn list_page_views(
    pool: &PgPool,
    user_id: i64,
    oldest: Option<crate::civil_date::WideTime>,
    newest: Option<crate::civil_date::WideTime>,
    allowed_accounts: Option<&[i64]>,
    offset: i64,
    limit: i64,
) -> Result<Vec<PageViewRow>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT request_id, session_id, user_id, url, context_id, context_type, asset_id, asset_type,
                controller, action, interaction_seconds, created_at, updated_at, user_request, render_time,
                user_agent, asset_user_access_id, participated, summarized, account_id, real_user_id,
                http_method, remote_ip, developer_key_id
         FROM page_views WHERE user_id = $1",
    );
    let mut idx = 2;
    if oldest.is_some() {
        sql.push_str(&format!(" AND created_at >= ${idx}::text::timestamp"));
        idx += 1;
    }
    if newest.is_some() {
        sql.push_str(&format!(" AND created_at <= ${idx}::text::timestamp"));
        idx += 1;
    }
    if allowed_accounts.is_some() {
        sql.push_str(&format!(" AND (account_id IS NULL OR account_id = ANY(${idx}))"));
        idx += 1;
    }
    sql.push_str(&format!(" ORDER BY created_at DESC LIMIT ${idx} OFFSET ${}", idx + 1));

    let mut q = sqlx::query_as::<_, PageViewRow>(&sql).bind(user_id);
    if let Some(o) = oldest {
        q = q.bind(o.pg_literal());
    }
    if let Some(n) = newest {
        q = q.bind(n.pg_literal());
    }
    if let Some(accs) = allowed_accounts {
        q = q.bind(accs);
    }
    q.bind(limit).bind(offset).fetch_all(pool).await
}

pub async fn developer_key_names(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM developer_keys WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

// ============================================================================
// Observees, Observer Alerts, Thresholds, Pairing Codes
// ============================================================================

/// `common_root_accounts_for`: run over the users' shared
/// `associated_shards`, which in OSS Switchman is only the default shard.
pub async fn common_root_account_ids(
    pool: &PgPool,
    user_ids: &[i64],
    filter_account_id: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    let expected = user_ids.len() as i64;
    match filter_account_id {
        Some(ra) => {
            sqlx::query_scalar(
                "SELECT a.id FROM accounts a
                 WHERE a.id = $3 AND a.parent_account_id IS NULL
                   AND (SELECT COUNT(DISTINCT uaa.user_id)
                        FROM user_account_associations uaa
                        WHERE uaa.account_id = a.id AND uaa.user_id = ANY($1)
                          AND div(uaa.id, 10000000000000) = 0) = $2",
            )
            .bind(user_ids)
            .bind(expected)
            .bind(ra)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT uaa.account_id
                 FROM user_account_associations uaa
                 INNER JOIN accounts a ON a.id = uaa.account_id
                 WHERE a.parent_account_id IS NULL AND uaa.user_id = ANY($1)
                   AND div(uaa.id, 10000000000000) = 0
                 GROUP BY uaa.account_id
                 HAVING COUNT(DISTINCT uaa.user_id) = $2
                 ORDER BY uaa.account_id ASC",
            )
            .bind(user_ids)
            .bind(expected)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn linked_student_ids(pool: &PgPool, observer_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT u.id
         FROM users u
         INNER JOIN user_observers uo ON uo.user_id = u.id
         WHERE uo.observer_id = $1 AND uo.workflow_state <> 'deleted'
           AND u.workflow_state <> 'deleted'",
    )
    .bind(observer_id)
    .fetch_all(pool)
    .await
}

pub async fn linked_observer_ids(pool: &PgPool, student_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT u.id
         FROM users u
         INNER JOIN user_observers uo ON uo.observer_id = u.id
         WHERE uo.user_id = $1 AND uo.workflow_state <> 'deleted'
           AND u.workflow_state <> 'deleted'",
    )
    .bind(student_id)
    .fetch_all(pool)
    .await
}

pub async fn observation_links_for_observer(
    pool: &PgPool,
    observer_id: i64,
    student_ids: &[i64],
    root_account_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if student_ids.is_empty() {
        return Ok(vec![]);
    }
    match root_account_ids {
        Some(ras) => {
            sqlx::query_as(
                "SELECT user_id, root_account_id FROM user_observers
                 WHERE observer_id = $1 AND user_id = ANY($2)
                   AND workflow_state <> 'deleted' AND root_account_id = ANY($3)
                 ORDER BY id ASC",
            )
            .bind(observer_id)
            .bind(student_ids)
            .bind(ras)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT user_id, root_account_id FROM user_observers
                 WHERE observer_id = $1 AND user_id = ANY($2)
                   AND workflow_state <> 'deleted'
                 ORDER BY id ASC",
            )
            .bind(observer_id)
            .bind(student_ids)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn observation_links_for_student(
    pool: &PgPool,
    student_id: i64,
    observer_ids: &[i64],
    root_account_ids: Option<&[i64]>,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if observer_ids.is_empty() {
        return Ok(vec![]);
    }
    match root_account_ids {
        Some(ras) => {
            sqlx::query_as(
                "SELECT observer_id, root_account_id FROM user_observers
                 WHERE user_id = $1 AND observer_id = ANY($2)
                   AND workflow_state <> 'deleted' AND root_account_id = ANY($3)
                 ORDER BY id ASC",
            )
            .bind(student_id)
            .bind(observer_ids)
            .bind(ras)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT observer_id, root_account_id FROM user_observers
                 WHERE user_id = $1 AND observer_id = ANY($2)
                   AND workflow_state <> 'deleted'
                 ORDER BY id ASC",
            )
            .bind(student_id)
            .bind(observer_ids)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn has_observation_link(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    root_account_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    match root_account_id {
        Some(ra) => {
            sqlx::query_scalar(
                "SELECT EXISTS(
                   SELECT 1 FROM user_observers
                   WHERE observer_id = $1 AND user_id = $2 AND root_account_id = $3
                     AND workflow_state <> 'deleted'
                 )",
            )
            .bind(observer_id)
            .bind(student_id)
            .bind(ra)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS(
                   SELECT 1 FROM user_observers
                   WHERE observer_id = $1 AND user_id = $2
                     AND workflow_state <> 'deleted'
                 )",
            )
            .bind(observer_id)
            .bind(student_id)
            .fetch_one(pool)
            .await
        }
    }
}

pub async fn users_are_still_linked(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM user_observers
           WHERE observer_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         ) OR EXISTS(
           SELECT 1 FROM enrollments
           WHERE user_id = $1 AND associated_user_id = $2 AND workflow_state = 'active'
         )",
    )
    .bind(observer_id)
    .bind(student_id)
    .fetch_one(pool)
    .await
}

pub async fn observer_has_linked_enrollments(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    root_account_ids: Option<&[i64]>,
) -> Result<bool, sqlx::Error> {
    match root_account_ids {
        Some(ras) => {
            sqlx::query_scalar(
                "SELECT EXISTS(
                   SELECT 1 FROM enrollments
                   WHERE user_id = $1 AND type = 'ObserverEnrollment'
                     AND associated_user_id = $2 AND workflow_state <> 'deleted'
                     AND root_account_id = ANY($3)
                 )",
            )
            .bind(observer_id)
            .bind(student_id)
            .bind(ras)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS(
                   SELECT 1 FROM enrollments
                   WHERE user_id = $1 AND type = 'ObserverEnrollment'
                     AND associated_user_id = $2 AND workflow_state <> 'deleted'
                 )",
            )
            .bind(observer_id)
            .bind(student_id)
            .fetch_one(pool)
            .await
        }
    }
}

/// The shards a `UserObservationLink` lives on: the primary record on the
/// student's shard, plus a copy on the observer's shard when they differ.
fn observation_link_parents(student_id: i64, observer_id: i64) -> Vec<i64> {
    let shard = |id: i64| canvas_core::id::GlobalId(id).shard();
    if shard(student_id) == shard(observer_id) {
        vec![student_id]
    } else {
        vec![student_id, observer_id]
    }
}

pub async fn create_or_restore_observation_link(
    pool: &PgPool,
    student_id: i64,
    observer_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for parent in observation_link_parents(student_id, observer_id) {
        create_or_restore_observation_link_on(pool, parent, student_id, observer_id, root_account_id, now).await?;
    }
    Ok(())
}

async fn create_or_restore_observation_link_on(
    pool: &PgPool,
    parent: i64,
    student_id: i64,
    observer_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, parent).await?;
    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, workflow_state FROM user_observers
         WHERE user_id = $1 AND observer_id = $2 AND root_account_id = $3
         LIMIT 1",
    )
    .bind(scope.stored(student_id)?)
    .bind(scope.stored(observer_id)?)
    .bind(scope.stored(root_account_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?;

    if let Some((id, ws)) = existing {
        if ws == "deleted" {
            sqlx::query(
                "UPDATE user_observers
                 SET workflow_state = 'active', sis_batch_id = NULL, updated_at = $1
                 WHERE id = $2",
            )
            .bind(now)
            .bind(id)
            .execute(&mut *scope.tx)
            .await?;
        }
    } else {
        sqlx::query(
            "INSERT INTO user_observers
             (user_id, observer_id, root_account_id, workflow_state, created_at, updated_at)
             VALUES ($1, $2, $3, 'active', $4, $4)",
        )
        .bind(scope.stored(student_id)?)
        .bind(scope.stored(observer_id)?)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_observation_links(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    root_account_ids: Option<&[i64]>,
    now: NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    // `destroy` also destroys the other shard's record; the count is the
    // observer shard's (the last one), as before
    let mut count = 0;
    for parent in observation_link_parents(student_id, observer_id) {
        count = soft_delete_observation_links_on(pool, parent, observer_id, student_id, root_account_ids, now).await?;
    }
    Ok(count)
}

async fn soft_delete_observation_links_on(
    pool: &PgPool,
    parent: i64,
    observer_id: i64,
    student_id: i64,
    root_account_ids: Option<&[i64]>,
    now: NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, parent).await?;
    let res = match root_account_ids {
        Some(ras) => {
            sqlx::query(
                "UPDATE user_observers
                 SET workflow_state = 'deleted', updated_at = $4
                 WHERE observer_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
                   AND root_account_id = ANY($3)",
            )
            .bind(scope.stored(observer_id)?)
            .bind(scope.stored(student_id)?)
            .bind(ras.iter().map(|&ra| scope.stored(ra)).collect::<Result<Vec<_>, _>>()?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?
        }
        None => {
            sqlx::query(
                "UPDATE user_observers
                 SET workflow_state = 'deleted', updated_at = $3
                 WHERE observer_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
            )
            .bind(scope.stored(observer_id)?)
            .bind(scope.stored(student_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?
        }
    };
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn account_has_self_registration(
    pool: &PgPool,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    let jit: Option<bool> = sqlx::query_scalar(
        "SELECT jit_provisioning FROM authentication_providers
         WHERE account_id = $1 AND workflow_state = 'active' AND auth_type = 'canvas'
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    Ok(jit.unwrap_or(false))
}

pub async fn user_has_student_enrollment(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM enrollments e
           INNER JOIN courses c ON c.id = e.course_id
           WHERE e.user_id = $1 AND e.type = 'StudentEnrollment'
             AND e.workflow_state IN ('active', 'invited', 'creation_pending')
             AND c.workflow_state <> 'deleted'
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PairingCodeRow {
    pub id: i64,
    pub user_id: i64,
    pub code: String,
    pub expires_at: NaiveDateTime,
    pub workflow_state: String,
}

pub async fn find_active_pairing_code(
    pool: &PgPool,
    code: &str,
    now: NaiveDateTime,
) -> Result<Option<PairingCodeRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, code, expires_at, workflow_state
         FROM observer_pairing_codes
         WHERE code = $1 AND workflow_state <> 'deleted' AND expires_at > $2
         LIMIT 1",
    )
    .bind(code)
    .bind(now)
    .fetch_optional(pool)
    .await
}

pub async fn insert_pairing_code(
    pool: &PgPool,
    user_id: i64,
    code: &str,
    expires_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<PairingCodeRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let mut __res: PairingCodeRow = {
    sqlx::query_as(
        "INSERT INTO observer_pairing_codes
         (user_id, code, expires_at, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $4)
         RETURNING id, user_id, code, expires_at, workflow_state",
    )
    .bind(scope.stored(user_id)?)
    .bind(code)
    .bind(expires_at)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_pairing_code(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE observer_pairing_codes SET workflow_state = 'deleted', updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[derive(Clone, Debug, FromRow)]
pub struct ObserverAlertRow {
    pub id: i64,
    pub title: String,
    pub user_id: i64,
    pub observer_id: i64,
    pub observer_alert_threshold_id: i64,
    pub alert_type: String,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub workflow_state: String,
    pub action_date: NaiveDateTime,
}

pub async fn list_active_observer_alerts_by_student(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
) -> Result<Vec<ObserverAlertRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, user_id, observer_id, observer_alert_threshold_id, alert_type,
                context_type, context_id, workflow_state, action_date
         FROM observer_alerts
         WHERE observer_id = $1 AND user_id = $2
           AND workflow_state NOT IN ('dismissed', 'deleted')
         ORDER BY id DESC",
    )
    .bind(observer_id)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

pub async fn list_unread_observer_alert_students(
    pool: &PgPool,
    observer_id: i64,
    student_id: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    match student_id {
        Some(sid) => {
            sqlx::query_scalar(
                "SELECT user_id FROM observer_alerts
                 WHERE observer_id = $1 AND user_id = $2 AND workflow_state = 'unread'",
            )
            .bind(observer_id)
            .bind(sid)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT user_id FROM observer_alerts
                 WHERE observer_id = $1 AND workflow_state = 'unread'",
            )
            .bind(observer_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn find_observer_alert(
    pool: &PgPool,
    id: i64,
) -> Result<Option<ObserverAlertRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, user_id, observer_id, observer_alert_threshold_id, alert_type,
                context_type, context_id, workflow_state, action_date
         FROM observer_alerts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn update_observer_alert_state(
    pool: &PgPool,
    id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE observer_alerts SET workflow_state = $1, updated_at = $2 WHERE id = $3",
    )
    .bind(workflow_state)
    .bind(now)
    .bind(scope.stored(id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn deleted_or_expired_account_notifications(
    pool: &PgPool,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM account_notifications
         WHERE id = ANY($1) AND (workflow_state = 'deleted' OR end_at < $2)",
    )
    .bind(ids)
    .bind(now)
    .fetch_all(pool)
    .await
}

pub async fn student_active_or_pending_course_ids(
    pool: &PgPool,
    student_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM enrollments e
         INNER JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1 AND es.state IN ('active', 'invited', 'creation_pending')",
    )
    .bind(student_id)
    .fetch_all(pool)
    .await
}

pub async fn resolve_alert_context_course(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Option<(i64, Option<i64>)>, sqlx::Error> {
    // Returns `(course_id, assignment_id_for_url)`
    match context_type {
        "Course" => {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM courses WHERE id = $1)")
                    .bind(context_id)
                    .fetch_one(pool)
                    .await?;
            Ok(exists.then_some((context_id, None)))
        }
        "DiscussionTopic" => {
            let row: Option<(Option<i64>, Option<String>)> = sqlx::query_as(
                "SELECT context_id, context_type FROM discussion_topics WHERE id = $1",
            )
            .bind(context_id)
            .fetch_optional(pool)
            .await?;
            Ok(row.and_then(|(cid, ct)| {
                if ct.as_deref() == Some("Course") {
                    cid.map(|c| (c, None))
                } else {
                    None
                }
            }))
        }
        "Assignment" => {
            let row: Option<(i64, Option<i64>)> = sqlx::query_as(
                "SELECT context_id, parent_assignment_id FROM assignments WHERE id = $1",
            )
            .bind(context_id)
            .fetch_optional(pool)
            .await?;
            Ok(row.map(|(cid, parent)| (cid, Some(parent.unwrap_or(context_id)))))
        }
        "Submission" => {
            let row: Option<(i64, i64)> = sqlx::query_as(
                "SELECT a.context_id, a.id
                 FROM submissions s
                 INNER JOIN assignments a ON a.id = s.assignment_id
                 WHERE s.id = $1",
            )
            .bind(context_id)
            .fetch_optional(pool)
            .await?;
            Ok(row.map(|(cid, aid)| (cid, Some(aid))))
        }
        _ => Ok(None),
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct ObserverAlertThresholdRow {
    pub id: i64,
    pub user_id: i64,
    pub observer_id: i64,
    pub alert_type: String,
    pub threshold: Option<String>,
    pub workflow_state: String,
}

pub async fn list_active_thresholds(
    pool: &PgPool,
    observer_id: i64,
    student_id: Option<i64>,
) -> Result<Vec<ObserverAlertThresholdRow>, sqlx::Error> {
    match student_id {
        Some(sid) => {
            sqlx::query_as(
                "SELECT id, user_id, observer_id, alert_type, threshold, workflow_state
                 FROM observer_alert_thresholds
                 WHERE observer_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
                 ORDER BY id ASC",
            )
            .bind(observer_id)
            .bind(sid)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT id, user_id, observer_id, alert_type, threshold, workflow_state
                 FROM observer_alert_thresholds
                 WHERE observer_id = $1 AND workflow_state <> 'deleted'
                 ORDER BY id ASC",
            )
            .bind(observer_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn find_active_threshold(
    pool: &PgPool,
    id: i64,
) -> Result<Option<ObserverAlertThresholdRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, observer_id, alert_type, threshold, workflow_state
         FROM observer_alert_thresholds
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_threshold_by_key(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    alert_type: &str,
) -> Result<Option<ObserverAlertThresholdRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, observer_id, alert_type, threshold, workflow_state
         FROM observer_alert_thresholds
         WHERE observer_id = $1 AND user_id = $2 AND alert_type = $3
         LIMIT 1",
    )
    .bind(observer_id)
    .bind(student_id)
    .bind(alert_type)
    .fetch_optional(pool)
    .await
}

pub async fn find_opposite_threshold(
    pool: &PgPool,
    observer_id: i64,
    opposite_alert_type: &str,
) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT threshold FROM observer_alert_thresholds
         WHERE observer_id = $1 AND alert_type = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(observer_id)
    .bind(opposite_alert_type)
    .fetch_optional(pool)
    .await
}

pub async fn insert_threshold(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    alert_type: &str,
    threshold: Option<&str>,
    now: NaiveDateTime,
) -> Result<ObserverAlertThresholdRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, observer_id).await?;
    let mut __res: ObserverAlertThresholdRow = {
    sqlx::query_as(
        "INSERT INTO observer_alert_thresholds
         (observer_id, user_id, alert_type, threshold, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'active', $5, $5)
         RETURNING id, user_id, observer_id, alert_type, threshold, workflow_state",
    )
    .bind(scope.stored(observer_id)?)
    .bind(scope.stored(student_id)?)
    .bind(alert_type)
    .bind(threshold)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.observer_id = scope.returned(__res.observer_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_threshold(
    pool: &PgPool,
    id: i64,
    threshold: Option<&str>,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<ObserverAlertThresholdRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: ObserverAlertThresholdRow = {
    sqlx::query_as(
        "UPDATE observer_alert_thresholds
         SET threshold = $1, workflow_state = $2, updated_at = $3
         WHERE id = $4
         RETURNING id, user_id, observer_id, alert_type, threshold, workflow_state",
    )
    .bind(threshold)
    .bind(workflow_state)
    .bind(now)
    .bind(scope.stored(id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    __res.observer_id = scope.returned(__res.observer_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// Notification Preferences (`notifications`, `notification_policies`, `communication_channels`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct CommChannelRow {
    pub id: i64,
    pub user_id: i64,
    pub path: String,
    pub path_type: String,
    pub workflow_state: String,
}

pub async fn find_unretired_cc_by_id(
    pool: &PgPool,
    user_id: i64,
    cc_id: i64,
) -> Result<Option<CommChannelRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, path, path_type, workflow_state
         FROM communication_channels
         WHERE user_id = $1 AND id = $2 AND workflow_state <> 'retired'",
    )
    .bind(user_id)
    .bind(cc_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_unretired_cc_by_address(
    pool: &PgPool,
    user_id: i64,
    path_type: &str,
    address: &str,
) -> Result<Option<CommChannelRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, path, path_type, workflow_state
         FROM communication_channels
         WHERE user_id = $1 AND path_type = $2 AND LOWER(path) = LOWER($3)
           AND workflow_state <> 'retired'
         ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(user_id)
    .bind(path_type)
    .bind(address)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct NotificationRow {
    pub id: i64,
    pub name: String,
    pub category: Option<String>,
}

pub async fn list_all_notifications(pool: &PgPool) -> Result<Vec<NotificationRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, category FROM public.notifications ORDER BY id ASC")
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct NotificationPolicyRow {
    pub id: i64,
    pub notification_id: Option<i64>,
    pub communication_channel_id: i64,
    pub frequency: String,
}

/// `communication_channel.notification_policies.to_a`: unordered, so in the
/// table's physical order like Rails (`category_index` lists in that order).
pub async fn list_notification_policies(
    pool: &PgPool,
    cc_id: i64,
) -> Result<Vec<NotificationPolicyRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, notification_id, communication_channel_id, frequency
         FROM notification_policies
         WHERE communication_channel_id = $1",
    )
    .bind(cc_id)
    .fetch_all(pool)
    .await
}

pub async fn upsert_notification_policy(
    pool: &PgPool,
    cc_id: i64,
    notification_id: i64,
    frequency: &str,
    now: NaiveDateTime,
) -> Result<NotificationPolicyRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, cc_id).await?;
    let mut __res: NotificationPolicyRow = {
    let changed: Option<NotificationPolicyRow> = sqlx::query_as(
        "INSERT INTO notification_policies
         (communication_channel_id, notification_id, frequency, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)
         ON CONFLICT (communication_channel_id, notification_id)
         DO UPDATE SET frequency = EXCLUDED.frequency, updated_at = EXCLUDED.updated_at
         WHERE notification_policies.frequency IS DISTINCT FROM EXCLUDED.frequency
         RETURNING id, notification_id, communication_channel_id, frequency",
    )
    .bind(scope.stored(cc_id)?)
    .bind(notification_id) // Notification is unsharded
    .bind(frequency)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?;
    // `policy.save! if policy.changed?`: an unchanged row stays where it is
    match changed {
        Some(row) => Ok(row),
        None => sqlx::query_as(
            "SELECT id, notification_id, communication_channel_id, frequency FROM notification_policies
             WHERE communication_channel_id = $1 AND notification_id = $2",
        )
        .bind(scope.stored(cc_id)?)
        .bind(notification_id)
        .fetch_one(&mut *scope.tx)
        .await,
    }
    }?;
    __res.id = scope.returned(__res.id)?;
    __res.communication_channel_id = scope.returned(__res.communication_channel_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_notification_policy_if_missing(
    pool: &PgPool,
    cc_id: i64,
    notification_id: i64,
    frequency: &str,
    now: NaiveDateTime,
) -> Result<NotificationPolicyRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, cc_id).await?;
    let mut __res: NotificationPolicyRow = {
    sqlx::query_as(
        "INSERT INTO notification_policies
         (communication_channel_id, notification_id, frequency, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)
         ON CONFLICT (communication_channel_id, notification_id)
         DO UPDATE SET communication_channel_id = EXCLUDED.communication_channel_id
         RETURNING id, notification_id, communication_channel_id, frequency",
    )
    .bind(scope.stored(cc_id)?)
    .bind(notification_id) // Notification is unsharded
    .bind(frequency)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.communication_channel_id = scope.returned(__res.communication_channel_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `user.associated_accounts.shard(user)`: Switchman expands a user to
/// `user.associated_shards`, which is `[Shard.default]` in OSS, so only the
/// login shard's associations count, even for a user on another shard.
/// Deleted accounts included and ordered by depth, as the association is.
pub async fn user_associated_accounts(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.name
         FROM accounts a
         INNER JOIN user_account_associations uaa ON uaa.account_id = a.id
         WHERE uaa.user_id = $1 AND uaa.id < $2
         ORDER BY uaa.depth",
    )
    .bind(user_id)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_all(pool)
    .await
}

pub async fn account_tz_and_settings(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT default_time_zone, settings FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
}

pub async fn account_uuid(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT uuid FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

// ============================================================================
// Global Grades (`GET /grades`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct GlobalGradeEnrollmentRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub r#type: String,
    pub associated_user_id: Option<i64>,
    pub workflow_state: String,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub course_name: Option<String>,
    pub course_workflow_state: String,
    pub course_settings: Option<String>,
    pub course_account_id: i64,
    pub course_root_account_id: i64,
    pub course_start_at: Option<NaiveDateTime>,
    pub course_conclude_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub term_id: i64,
    pub term_start_at: Option<NaiveDateTime>,
    pub term_end_at: Option<NaiveDateTime>,
    pub current_score: Option<f64>,
    pub override_score: Option<f64>,
}

/// `@user.enrollments.current` in `users#grades`: Rails' own SQL picks the
/// rows and their order (no ORDER BY, so heap order), then the columns the
/// presenter reads are loaded for those ids.
pub async fn user_current_enrollments_for_grades(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<GlobalGradeEnrollmentRow>, sqlx::Error> {
    use sqlx::Row;
    let ids: Vec<i64> = sqlx::query(
        "SELECT \"enrollments\".* FROM \"public\".\"enrollments\" \
         INNER JOIN \"public\".\"courses\" ON \"courses\".\"id\" = \"enrollments\".\"course_id\" \
         WHERE \"enrollments\".\"user_id\" = $1 AND (enrollments.workflow_state='active' AND \
         (courses.workflow_state='available' OR courses.workflow_state IN ('created', 'claimed') \
         AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?
    .iter()
    .map(|r| r.get::<i64, _>("id"))
    .collect();
    let rows: Vec<GlobalGradeEnrollmentRow> = sqlx::query_as(
        "SELECT e.id, e.course_id, e.user_id, e.type, e.associated_user_id, e.workflow_state,
                e.start_at, e.end_at,
                c.name AS course_name, c.workflow_state AS course_workflow_state,
                c.settings AS course_settings, c.account_id AS course_account_id,
                c.root_account_id AS course_root_account_id,
                c.start_at AS course_start_at, c.conclude_at AS course_conclude_at,
                c.restrict_enrollments_to_course_dates,
                c.enrollment_term_id AS term_id,
                et.start_at AS term_start_at, et.end_at AS term_end_at,
                s.current_score, s.override_score
         FROM enrollments e
         INNER JOIN courses c ON c.id = e.course_id
         LEFT JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         LEFT JOIN scores s
           ON s.enrollment_id = e.id AND s.course_score = true AND s.workflow_state = 'active'
         WHERE e.id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok(ids
        .iter()
        .filter_map(|id| rows.iter().find(|r| r.id == *id).cloned())
        .collect())
}

pub async fn courses_with_active_grading_periods(
    pool: &PgPool,
    course_ids: &[i64],
    term_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if course_ids.is_empty() && term_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM grading_period_groups gpg
            INNER JOIN grading_periods gp ON gp.grading_period_group_id = gpg.id
            WHERE gpg.workflow_state = 'active' AND gp.workflow_state = 'active'
              AND (
                gpg.course_id = ANY($1)
                OR EXISTS (
                  SELECT 1 FROM enrollment_terms et
                  WHERE et.id = ANY($2) AND et.grading_period_group_id = gpg.id
                )
              )
         )",
    )
    .bind(course_ids)
    .bind(term_ids)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseScoreStatRow {
    pub course_id: i64,
    pub average: Option<f64>,
    pub count: Option<i32>,
}

pub async fn course_score_statistics_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<CourseScoreStatRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT course_id, average::double precision AS average, score_count AS count
         FROM course_score_statistics
         WHERE course_id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_messages_count(pool: &PgPool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// A `messages` row as `messages/_message.html.erb` shows it.
#[derive(Debug, Clone, FromRow)]
pub struct UserMessageRow {
    pub id: i64,
    pub user_id: i64,
    #[sqlx(rename = "from")]
    pub sender: Option<String>,
    pub subject: Option<String>,
    pub to: Option<String>,
    pub from_name: Option<String>,
    pub body: Option<String>,
    pub html_body: Option<String>,
    pub created_at: NaiveDateTime,
    pub sent_at: Option<NaiveDateTime>,
    pub delay_for: Option<i32>,
    pub path_type: Option<String>,
    pub notification_name: Option<String>,
    pub workflow_state: String,
    pub context_type: Option<String>,
}

pub async fn user_message_count(pool: &PgPool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// Keep the same projection, ordering and limit as Active Record. The
/// planner and top-N sort decide which equal timestamps cross a page.
pub async fn user_messages_page(pool: &PgPool, user_id: i64, offset: i64) -> Result<Vec<UserMessageRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT messages.* FROM messages WHERE user_id = $1 ORDER BY created_at DESC LIMIT 20 OFFSET $2",
    )
    .bind(user_id)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// `UserSearch`'s temporary enrollment filter: of `user_ids`, the recipients
/// of temporary enrollments they provide and/or the providers of ones they
/// received, over `Enrollment.active_or_pending_by_date.active` in live courses.
pub async fn temporary_enrollment_filter(
    pool: &PgPool,
    user_ids: &[i64],
    recipients: bool,
    providers: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH e AS (
            SELECT e.user_id, e.temporary_enrollment_source_user_id AS source_id
            FROM enrollments e
            JOIN enrollment_states es ON es.enrollment_id = e.id
            JOIN courses c ON c.id = e.course_id
            WHERE es.restricted_access = false
              AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
              AND e.workflow_state <> 'deleted'
              AND c.workflow_state IN ('available', 'claimed', 'created'))
         SELECT user_id FROM e WHERE $2 AND source_id = ANY($1)
         UNION
         SELECT source_id FROM e WHERE $3 AND user_id = ANY($1) AND source_id IS NOT NULL",
    )
    .bind(user_ids)
    .bind(recipients)
    .bind(providers)
    .fetch_all(pool)
    .await
}

/// `user.pseudonyms.active` (not deleted): `(id, account_id, sis_user_id, workflow_state)`.
pub async fn user_live_pseudonyms(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, i64, Option<String>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, sis_user_id, workflow_state FROM pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY position, id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `pseudo.suspend!` / `unsuspend!`.
pub async fn set_pseudonym_state(pool: &PgPool, id: i64, state: &str, token: Option<&str>, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE pseudonyms SET workflow_state = $1, updated_at = $2, perishable_token = COALESCE($4, perishable_token) WHERE id = $3")
        .bind(state)
        .bind(now)
        .bind(scope.stored(id)?)
        .bind(token)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The avatar columns `User#avatar_image=` / `avatar_state=` assign.
pub async fn set_user_avatar(
    pool: &PgPool,
    user_id: i64,
    state: Option<&str>,
    url: Option<&str>,
    source: Option<&str>,
    updated_at: Option<NaiveDateTime>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE users SET avatar_state = $1, avatar_image_url = $2, avatar_image_source = $3,
                avatar_image_updated_at = $4 WHERE id = $5",
    )
    .bind(state)
    .bind(url)
    .bind(source)
    .bind(updated_at)
    .bind(scope.stored(user_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `User#associated_root_accounts` ids.
pub async fn user_associated_root_account_ids(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT a.id FROM user_account_associations uaa
         JOIN accounts a ON a.id = uaa.account_id
         WHERE uaa.user_id = $1 AND (a.root_account_id IS NULL OR a.root_account_id = 0)
         ORDER BY a.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `User#associated_root_accounts` (`Account.root_accounts.active`) ids.
pub async fn user_associated_active_root_account_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT a.id FROM user_account_associations uaa
         JOIN accounts a ON a.id = uaa.account_id
         WHERE uaa.user_id = $1 AND (a.root_account_id IS NULL OR a.root_account_id = 0)
           AND a.workflow_state = 'active'
         ORDER BY a.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Course.active.where(id:)` name for profile common contexts.
pub async fn active_course_name(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM courses WHERE id = $1 AND workflow_state <> 'deleted'")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `ApplicationController#common_contexts` reads the two scopes separately,
/// each in the order returned by PostgreSQL.
pub async fn active_course_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name FROM courses WHERE workflow_state <> 'deleted' AND id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn active_collaborative_group_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name FROM groups
         WHERE workflow_state <> 'deleted' AND id = ANY($1) AND non_collaborative IS NOT TRUE",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `User#email=(e)`: find or create the email channel (`acts_as_list`
/// bottom on create), `move_to_top`, fix its path case, unretire it.
pub async fn set_user_primary_email(
    pool: &PgPool,
    user_id: i64,
    email: &str,
    confirmation_code: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let found: Option<(i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, position FROM communication_channels
         WHERE user_id = $1 AND path_type = 'email' AND LOWER(path) = LOWER($2)
         ORDER BY position, id LIMIT 1",
    )
    .bind(scope.stored(user_id)?)
    .bind(email)
    .fetch_optional(&mut *scope.tx)
    .await?;
    let (cc_id, position) = match found {
        Some(f) => f,
        None => {
            sqlx::query_as(
                "INSERT INTO communication_channels
                   (path, path_type, user_id, workflow_state, position, confirmation_code,
                    root_account_ids, created_at, updated_at)
                 SELECT $2, 'email', $1, 'unconfirmed',
                        COALESCE((SELECT MAX(position) FROM communication_channels WHERE user_id = $1), 0) + 1,
                        $3, u.root_account_ids, $4, $4
                 FROM users u WHERE u.id = $1
                 RETURNING id, position",
            )
            .bind(scope.stored(user_id)?)
            .bind(email)
            .bind(confirmation_code)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?
        }
    };
    // `move_to_top` -> `insert_at(top_position)`
    let top: Option<i32> =
        sqlx::query_scalar("SELECT MIN(position) FROM communication_channels WHERE user_id = $1")
            .bind(scope.stored(user_id)?)
            .fetch_one(&mut *scope.tx)
            .await?;
    if let Some(top) = top {
        let shift = match position {
            Some(cur) if top < cur => Some((top, cur - 1)),
            Some(_) => None,
            None => Some((top, i32::MAX)),
        };
        if let Some((lo, hi)) = shift {
            sqlx::query(
                "UPDATE communication_channels SET position = position + 1
                 WHERE user_id = $1 AND position BETWEEN $2 AND $3",
            )
            .bind(scope.stored(user_id)?)
            .bind(lo)
            .bind(hi)
            .execute(&mut *scope.tx)
            .await?;
            sqlx::query("UPDATE communication_channels SET position = $1, updated_at = $2 WHERE id = $3")
                .bind(top)
                .bind(now)
                .bind(cc_id)
                .execute(&mut *scope.tx)
                .await?;
        }
    }
    sqlx::query(
        "UPDATE communication_channels
         SET path = $1,
             workflow_state = CASE WHEN workflow_state = 'retired' THEN 'unconfirmed' ELSE workflow_state END,
             updated_at = CASE WHEN path IS DISTINCT FROM $1 OR workflow_state = 'retired' THEN $2 ELSE updated_at END
         WHERE id = $3",
    )
    .bind(email)
    .bind(now)
    .bind(cc_id)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// Communication channel count (`under_user_cc_limit`).
pub async fn user_channel_count(pool: &PgPool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM communication_channels WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// A student enrollment row for `users#teacher_activity`.
#[derive(Debug, Clone, FromRow)]
pub struct TeacherActivityStudent {
    pub enrollment_id: i64,
    pub user_id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub current_score: Option<f64>,
    pub final_score: Option<f64>,
}

/// `course.all_student_enrollments` with each enrollment's course score.
pub async fn teacher_activity_students(pool: &PgPool, course_id: i64) -> Result<Vec<TeacherActivityStudent>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id, e.user_id, u.name, u.sortable_name,
                sc.current_score::float8 AS current_score, sc.final_score::float8 AS final_score
         FROM enrollments e
         JOIN users u ON u.id = e.user_id
         LEFT JOIN scores sc ON sc.enrollment_id = e.id AND sc.course_score AND sc.workflow_state <> 'deleted'
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted'
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
         ORDER BY e.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `course.all_student_enrollments` as Rails reads it (the same SQL, no
/// `ORDER BY`): the enrollment ids in the heap order Rails sees.
pub async fn all_student_enrollment_ids_rails_order(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT \"enrollments\".* FROM \"public\".\"enrollments\" WHERE \"enrollments\".\"course_id\" = $1 AND (enrollments.workflow_state<>'deleted' AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment'))",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

/// `student.student_enrollments.active`: `(enrollment id, course id)` in
/// Rails' order (no `ORDER BY`, so heap order like Rails).
pub async fn active_student_enrollment_courses(pool: &PgPool, user_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id FROM enrollments
         WHERE user_id = $1 AND type = 'StudentEnrollment' AND (workflow_state<>'deleted')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// One enrollment as a `TeacherActivityStudent`, with its course name.
pub async fn teacher_activity_enrollment(
    pool: &PgPool,
    enrollment_id: i64,
) -> Result<Option<(String, TeacherActivityStudent)>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT COALESCE(c.name, '') FROM enrollments e JOIN courses c ON c.id = e.course_id WHERE e.id = $1",
    )
    .bind(enrollment_id)
    .fetch_optional(pool)
    .await?;
    let Some((name,)) = row else { return Ok(None) };
    let st: Option<TeacherActivityStudent> = sqlx::query_as(
        "SELECT e.id AS enrollment_id, e.user_id, u.name, u.sortable_name,
                sc.current_score::float8 AS current_score, sc.final_score::float8 AS final_score
         FROM enrollments e
         JOIN users u ON u.id = e.user_id
         LEFT JOIN scores sc ON sc.enrollment_id = e.id AND sc.course_score AND sc.workflow_state <> 'deleted'
         WHERE e.id = $1",
    )
    .bind(enrollment_id)
    .fetch_optional(pool)
    .await?;
    Ok(st.map(|st| (name, st)))
}

/// The sections of a user's enrollments that `section_visibilities_for`
/// keeps (not deleted, rejected or inactive).
pub async fn visibility_section_ids(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_section_id FROM enrollments
         WHERE course_id = $1 AND user_id = $2 AND workflow_state NOT IN ('deleted', 'rejected', 'inactive')
           AND course_section_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `(enrollment id, course_section_id)` for the given enrollments.
pub async fn enrollment_section_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT id, course_section_id FROM enrollments WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `(type, workflow_state, limit_privileges_to_course_section)` of a user's enrollments.
pub async fn user_course_enrollment_kinds(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(String, String, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT type, workflow_state, COALESCE(limit_privileges_to_course_section, false)
         FROM enrollments WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Latest teacher comment and teacher message per student
/// (`SubmissionCommentInteraction.in_course_between` and the conversation
/// message maximum).
pub async fn teacher_last_interactions(
    pool: &PgPool,
    course_id: i64,
    teacher_id: i64,
    student_ids: &[i64],
) -> Result<Vec<(i64, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, MAX(at) FROM (
           SELECT s.user_id, sc.created_at AS at
           FROM submission_comments sc JOIN submissions s ON s.id = sc.submission_id
           WHERE sc.context_type = 'Course' AND sc.context_id = $1 AND sc.author_id = $2
             AND sc.draft IS NOT TRUE AND s.user_id = ANY($3)
           UNION ALL
           SELECT cmp.user_id, cm.created_at
           FROM conversation_messages cm
           JOIN conversation_message_participants cmp ON cmp.conversation_message_id = cm.id
           WHERE cm.author_id = $2 AND cmp.user_id = ANY($3) AND NOT cm.generated
         ) t GROUP BY user_id",
    )
    .bind(course_id)
    .bind(teacher_id)
    .bind(student_ids)
    .fetch_all(pool)
    .await
}

/// `course.submissions` that need grading, by `submitted_at`:
/// `(user_id, assignment_id, title, submitted_at)`.
pub async fn ungraded_course_submissions(
    pool: &PgPool,
    course_id: i64,
    student_ids: &[i64],
) -> Result<Vec<(i64, i64, Option<String>, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.user_id, s.assignment_id, a.title, s.submitted_at
         FROM submissions s JOIN assignments a ON a.id = s.assignment_id
         WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
           AND s.user_id = ANY($2)
           AND s.submission_type IS NOT NULL
           AND (s.excused = false OR s.excused IS NULL)
           AND (s.workflow_state = 'pending_review'
                OR (s.workflow_state IN ('submitted', 'graded')
                    AND (s.score IS NULL OR s.grade_matches_current_submission = 'f')))
         ORDER BY s.submitted_at NULLS LAST",
    )
    .bind(course_id)
    .bind(student_ids)
    .fetch_all(pool)
    .await
}

// ============================================================================
// Account Users Search (`UserSearch.for_user_in_context` on Account)
// ============================================================================

#[allow(clippy::too_many_arguments)]
pub async fn account_users_search(
    pool: &PgPool,
    account_id: i64,
    root_account_id: i64,
    search_term: &str,
    include_login: bool,
    include_sis: bool,
    include_email: bool,
    uuids: Option<&[String]>,
    enrollment_types: Option<&[String]>,
    role_filter_id: Option<i64>,
    include_deleted_users: bool,
    login_order: Option<&LoginOrder>,
) -> Result<Vec<AccountUserListRow>, sqlx::Error> {
    let escaped = search_term
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("%{}%", escaped.to_lowercase());
    let db_id: Option<i64> = search_term
        .trim()
        .chars()
        .all(|c| c.is_ascii_digit())
        .then(|| search_term.trim().parse::<i64>().ok())
        .flatten();

    // `UserSearch.for_user_in_context` activates the account's shard: its
    // associations, logins and channels are the ones stored there
    let shard = canvas_core::id::GlobalId(account_id).shard();
    let mut qb = sqlx::QueryBuilder::new(
        "WITH user_scope AS (WITH inner_user_scope AS MATERIALIZED (
           SELECT user_id FROM user_account_associations WHERE account_id = ",
    );
    qb.push_bind(account_id);
    qb.push(" AND div(id, 10000000000000) = ").push_bind(shard);
    if include_deleted_users {
        qb.push(" UNION SELECT user_id FROM pseudonyms WHERE account_id = ").push_bind(account_id);
        qb.push(" AND div(id, 10000000000000) = ").push_bind(shard);
    }
    qb.push(
        ") SELECT user_id FROM inner_user_scope)
         SELECT u.id, u.name, u.short_name, u.sortable_name,
                (SELECT cc.path FROM communication_channels cc
                 WHERE cc.user_id = u.id AND cc.path_type = 'email' AND cc.workflow_state <> 'retired'
                 ORDER BY cc.position ASC, cc.id ASC LIMIT 1) AS email,
                (SELECT MAX(p.current_login_at) FROM pseudonyms p
                 WHERE p.user_id = u.id AND p.workflow_state <> 'deleted') AS last_login
         FROM users u
         INNER JOIN user_scope us ON us.user_id = u.id
         WHERE ",
    );
    qb.push(if include_deleted_users { "u.delete_me_frd != TRUE" } else { "u.workflow_state <> 'deleted'" });
    if let Some(uu) = uuids {
        qb.push(" AND u.uuid = ANY(").push_bind(uu).push(")");
    }
    if let Some(rid) = role_filter_id {
        qb.push(
            " AND EXISTS (
                SELECT 1 FROM enrollments e
                WHERE e.user_id = u.id
                  AND e.workflow_state NOT IN ('rejected', 'inactive', 'deleted')
                  AND e.role_id = ",
        )
        .push_bind(rid)
        .push(")");
    } else if let Some(ets) = enrollment_types {
        qb.push(
            " AND EXISTS (
                SELECT 1 FROM enrollments e
                INNER JOIN course_account_associations caa ON caa.course_id = e.course_id
                WHERE e.user_id = u.id AND caa.account_id = ",
        )
        .push_bind(account_id)
        .push(" AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed') AND e.type = ANY(")
        .push_bind(ets)
        .push("))");
    }
    qb.push(" AND (LOWER(COALESCE(u.name, '')) LIKE ")
        .push_bind(pattern.clone())
        .push(" ESCAPE '\\' OR LOWER(COALESCE(u.short_name, '')) LIKE ")
        .push_bind(pattern.clone())
        .push(" ESCAPE '\\'");
    if let Some(id_val) = db_id {
        qb.push(" OR u.id = ").push_bind(id_val);
    }
    if include_login {
        qb.push(
            " OR EXISTS (SELECT 1 FROM pseudonyms p
                WHERE p.user_id = u.id AND p.account_id = ",
        )
        .push_bind(root_account_id)
        .push(" AND p.workflow_state = 'active' AND LOWER(p.unique_id) LIKE ")
        .push_bind(pattern.clone())
        .push(" ESCAPE '\\')");
    }
    if include_sis {
        qb.push(
            " OR EXISTS (SELECT 1 FROM pseudonyms p
                WHERE p.user_id = u.id AND p.account_id = ",
        )
        .push_bind(root_account_id)
        .push(" AND p.workflow_state IN ('active', 'suspended') AND (LOWER(p.sis_user_id) LIKE ")
        .push_bind(pattern.clone())
        .push(" ESCAPE '\\' OR LOWER(p.integration_id) LIKE ")
        .push_bind(pattern.clone())
        .push(" ESCAPE '\\'))");
    }
    if include_email {
        qb.push(
            " OR EXISTS (SELECT 1 FROM communication_channels cc
                WHERE cc.user_id = u.id AND cc.path_type = 'email'
                  AND cc.workflow_state IN ('active', 'unconfirmed')
                  AND div(cc.id, 10000000000000) = ",
        )
        .push_bind(shard)
        .push(" AND LOWER(cc.path) LIKE ")
        .push_bind(pattern)
        .push(" ESCAPE '\\')");
    }
    qb.push(")");
    if let Some(order) = login_order {
        qb.push(order.sql());
    }
    if shard == 0 {
        return qb.build_query_as().fetch_all(pool).await;
    }
    // ...and reads its own `users` rows: a foreign user is its shadow row
    let mut tx = crate::shards::begin_translated(pool, account_id).await?;
    let rows: Vec<AccountUserListRow> = qb.build_query_as().fetch_all(&mut *tx).await?;
    tx.rollback().await?;
    Ok(rows)
}

// ============================================================================
// UserListV2 (`POST /courses/:course_id/user_lists`, `/accounts/:account_id/user_lists`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct UserListMatchRow {
    pub address: String,
    pub user_id: i64,
    pub user_uuid: String,
    pub account_id: i64,
    pub user_name: Option<String>,
    pub account_name: Option<String>,
}

pub async fn user_list_v2_by_unique_id(
    pool: &PgPool,
    account_ids: &[i64],
    unique_ids_lower: &[String],
) -> Result<Vec<UserListMatchRow>, sqlx::Error> {
    if account_ids.is_empty() || unique_ids_lower.is_empty() {
        return Ok(vec![]);
    }
    // UserListV2 keeps the first login per user in pluck order. Mirror
    // ActiveRecord's scalar predicate for one account to allow the same
    // composite index scan when two logins for a user both match.
    let mut q = sqlx::QueryBuilder::new(
        "SELECT p.unique_id AS address, p.user_id, u.uuid AS user_uuid,
                p.account_id, u.name AS user_name, a.name AS account_name
         FROM pseudonyms p
         INNER JOIN users u ON u.id = p.user_id
         INNER JOIN accounts a ON a.id = p.account_id
         WHERE p.workflow_state <> 'deleted' AND p.account_id = ",
    );
    if let [id] = account_ids {
        q.push_bind(*id);
    } else {
        q.push("ANY(").push_bind(account_ids).push(")");
    }
    q.push(" AND p.unique_id_normalized = ANY(").push_bind(unique_ids_lower).push(")");
    q.build_query_as().fetch_all(pool).await
}

pub async fn user_list_v2_by_sis_user_id(
    pool: &PgPool,
    account_ids: &[i64],
    sis_ids: &[String],
) -> Result<Vec<UserListMatchRow>, sqlx::Error> {
    if account_ids.is_empty() || sis_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT p.sis_user_id AS address, p.user_id, u.uuid AS user_uuid,
                p.account_id, u.name AS user_name, a.name AS account_name
         FROM pseudonyms p
         INNER JOIN users u ON u.id = p.user_id
         INNER JOIN accounts a ON a.id = p.account_id
         WHERE p.workflow_state <> 'deleted'
           AND p.account_id = ANY($1)
           AND p.sis_user_id = ANY($2)
         UNION ALL
         SELECT p.integration_id AS address, p.user_id, u.uuid AS user_uuid,
                p.account_id, u.name AS user_name, a.name AS account_name
         FROM pseudonyms p
         INNER JOIN users u ON u.id = p.user_id
         INNER JOIN accounts a ON a.id = p.account_id
         WHERE p.workflow_state <> 'deleted'
           AND p.account_id = ANY($1)
           AND p.integration_id = ANY($2)",
    )
    .bind(account_ids)
    .bind(sis_ids)
    .fetch_all(pool)
    .await
}


pub async fn account_trusted_ids(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT managing_account_id FROM account_associations
         WHERE account_id = $1 AND workflow_state = 'active'",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

pub async fn invalidate_mobile_tokens(
    pool: &PgPool,
    root_account_id: i64,
    target_user_id: Option<i64>,
    skip_admins: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE access_tokens
         SET updated_at = $1, permanent_expires_at = $1
         WHERE workflow_state <> 'deleted'
           AND (permanent_expires_at IS NULL OR permanent_expires_at > $1)
           AND developer_key_id IN (
               SELECT id FROM developer_keys
               WHERE sns_arn IS NOT NULL AND workflow_state <> 'deleted'
           )
           AND user_id IN (
               SELECT u.id FROM users u
               INNER JOIN pseudonyms p ON p.user_id = u.id
               WHERE u.workflow_state <> 'deleted'
                 AND p.account_id = $2
                 AND ($3::bigint IS NULL OR u.id = $3)
                 AND (
                     NOT $4
                     OR NOT EXISTS (
                         SELECT 1 FROM account_users au
                         WHERE au.user_id = u.id
                           AND au.account_id = $2
                           AND au.workflow_state = 'active'
                     )
                 )
           )",
    )
    .bind(now)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored_opt(target_user_id)?)
    .bind(skip_admins)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn canvas_auth_provider_self_registration(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<(bool, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT jit_provisioning, auth_filter
         FROM authentication_providers
         WHERE account_id = $1 AND auth_type = 'canvas' AND workflow_state = 'active'
         ORDER BY id ASC
         LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_has_active_account_user(
    pool: &PgPool,
    user_id: i64,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM account_users
            WHERE user_id = $1 AND account_id = $2 AND workflow_state = 'active'
         )",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

pub async fn user_active_pronunciation_enrollment_types(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.type
         FROM enrollments e
         INNER JOIN courses c ON c.id = e.course_id
         LEFT JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         WHERE e.user_id = $1
           AND e.root_account_id = $2
           AND e.workflow_state = 'active'
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'StudentEnrollment')
           AND c.workflow_state <> 'deleted'
           AND (e.start_at IS NULL OR e.start_at <= $3)
           AND (e.end_at IS NULL OR e.end_at >= $3)
           AND (
               CASE WHEN COALESCE(c.restrict_enrollments_to_course_dates, false) THEN
                   (c.start_at IS NULL OR c.start_at <= $3)
                   AND (c.conclude_at IS NULL OR c.conclude_at >= $3)
               ELSE
                   (et.start_at IS NULL OR et.start_at <= $3)
                   AND (et.end_at IS NULL OR et.end_at >= $3)
               END
           )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .bind(now)
    .fetch_all(pool)
    .await
}

pub async fn accept_user_terms(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE users
         SET workflow_state = CASE WHEN workflow_state = 'creation_pending' THEN 'registered' ELSE workflow_state END,
             updated_at = $2
         WHERE id = $1",
    )
    .bind(scope.stored(user_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn course_root_account_id(pool: &PgPool, course_id: i64) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT account_id, root_account_id FROM courses
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn account_root_and_settings(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT CASE WHEN root_account_id IS NULL OR root_account_id = 0 THEN id ELSE root_account_id END,
                settings
         FROM accounts
         WHERE id = $1 AND COALESCE(workflow_state, '') <> 'deleted'",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn active_pseudonym_exists_in_account(
    pool: &PgPool,
    account_id: i64,
    unique_id_normalized: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM pseudonyms
            WHERE account_id = $1
              AND workflow_state <> 'deleted'
              AND unique_id_normalized = $2
         )",
    )
    .bind(account_id)
    .bind(unique_id_normalized)
    .fetch_one(pool)
    .await
}

pub async fn active_sis_pseudonym_exists_in_account(
    pool: &PgPool,
    account_id: i64,
    sis_user_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM pseudonyms
            WHERE account_id = $1
              AND workflow_state <> 'deleted'
              AND sis_user_id = $2
         )",
    )
    .bind(account_id)
    .bind(sis_user_id)
    .fetch_one(pool)
    .await
}

pub struct NewAdminUser {
    pub root_account_id: i64,
    pub name: String,
    pub short_name: String,
    pub sortable_name: String,
    pub workflow_state: String,
    pub uuid: String,
    pub lti_context_id: String,
    pub preferences: Option<String>,
    pub unique_id: String,
    pub unique_id_normalized: String,
    pub sis_user_id: Option<String>,
    pub integration_id: Option<String>,
    pub crypted_password: String,
    pub password_salt: String,
    pub persistence_token: String,
    pub single_access_token: String,
    pub perishable_token: String,
    pub cc_type: String,
    pub cc_addr: Option<String>,
    pub now: NaiveDateTime,
}

pub async fn create_admin_user(
    pool: &PgPool,
    u: &NewAdminUser,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, u.root_account_id).await?;
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (
            name, short_name, sortable_name, workflow_state, uuid, lti_context_id,
            preferences, root_account_ids, created_at, updated_at
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, ARRAY[$8::bigint], $9, $9)
         RETURNING id",
    )
    .bind(&u.name)
    .bind(&u.short_name)
    .bind(&u.sortable_name)
    .bind(&u.workflow_state)
    .bind(&u.uuid)
    .bind(&u.lti_context_id)
    .bind(&u.preferences)
    .bind(scope.stored(u.root_account_id)?)
    .bind(u.now)
    .fetch_one(&mut *scope.tx)
    .await?;

    let pseudonym_id: i64 = sqlx::query_scalar(
        "INSERT INTO pseudonyms (
            user_id, account_id, workflow_state, unique_id, unique_id_normalized,
            sis_user_id, integration_id, crypted_password, password_salt,
            persistence_token, single_access_token, perishable_token,
            position, created_at, updated_at
         ) VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, $8, $9, $10, $11, 1, $12, $12)
         RETURNING id",
    )
    .bind(user_id)
    .bind(scope.stored(u.root_account_id)?)
    .bind(&u.unique_id)
    .bind(&u.unique_id_normalized)
    .bind(&u.sis_user_id)
    .bind(&u.integration_id)
    .bind(&u.crypted_password)
    .bind(&u.password_salt)
    .bind(&u.persistence_token)
    .bind(&u.single_access_token)
    .bind(&u.perishable_token)
    .bind(u.now)
    .fetch_one(&mut *scope.tx)
    .await?;

    if let Some(ref addr) = u.cc_addr {
        let cc_id: i64 = sqlx::query_scalar(
            "INSERT INTO communication_channels (
                path, path_type, position, user_id, pseudonym_id, workflow_state,
                root_account_ids, created_at, updated_at
             ) VALUES ($1, $2, 1, $3, $4, 'active', ARRAY[$5::bigint], $6, $6)
             RETURNING id",
        )
        .bind(addr)
        .bind(&u.cc_type)
        .bind(user_id)
        .bind(pseudonym_id)
        .bind(scope.stored(u.root_account_id)?)
        .bind(u.now)
        .fetch_one(&mut *scope.tx)
        .await?;

        sqlx::query("UPDATE pseudonyms SET communication_channel_id = $2 WHERE id = $1")
            .bind(pseudonym_id)
            .bind(cc_id)
            .execute(&mut *scope.tx)
            .await?;
    }

    sqlx::query(
        "INSERT INTO user_account_associations (
            user_id, account_id, root_account_id, depth, created_at, updated_at
         ) VALUES ($1, $2, $2, 0, $3, $3)",
    )
    .bind(user_id)
    .bind(scope.stored(u.root_account_id)?)
    .bind(u.now)
    .execute(&mut *scope.tx)
    .await?;

    let __res = scope.returned(user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn user_has_splitable_merge_data(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let days: i64 = sqlx::query_scalar::<_, Option<String>>(
        "SELECT value FROM public.settings WHERE name = 'user_merge_to_split_time' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?
    .flatten()
    .and_then(|s| s.parse::<i64>().ok())
    .unwrap_or(180);
    let cutoff = now - chrono::Duration::days(days);
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM user_merge_data
            WHERE user_id = $1
              AND id < 10000000000000
              AND workflow_state NOT IN ('deleted', 'failed')
              AND created_at > $2
         )",
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_one(pool)
    .await
}

// ============================================================================
// Profile Settings Page (`GET /profile/settings`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ProfileSettingsUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub uuid: Option<String>,
    pub lti_context_id: Option<String>,
    pub time_zone: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_state: Option<String>,
    pub subscribe_to_emails: Option<bool>,
    pub show_user_services: Option<bool>,
    pub otp_secret_key_enc: Option<String>,
    pub otp_communication_channel_id: Option<i64>,
}

pub async fn find_user_for_profile_settings(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<ProfileSettingsUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, workflow_state, uuid, lti_context_id,
                time_zone, pronouns, avatar_state, subscribe_to_emails, show_user_services,
                otp_secret_key_enc, otp_communication_channel_id
         FROM users
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ProfileChannelRow {
    pub id: i64,
    pub user_id: i64,
    pub path: String,
    pub path_type: String,
    pub workflow_state: String,
    pub bounce_count: i32,
    pub pseudonym_id: Option<i64>,
    pub confirmation_code: Option<String>,
    pub has_merge_candidates: bool,
}

pub async fn list_unretired_channels_full(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<ProfileChannelRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT cc.id, cc.user_id, cc.path, cc.path_type, cc.workflow_state,
                COALESCE(cc.bounce_count, 0) AS bounce_count,
                cc.pseudonym_id, cc.confirmation_code,
                (cc.path_type <> 'push' AND cc.workflow_state = 'active' AND EXISTS(
                    SELECT 1 FROM communication_channels cc2
                    INNER JOIN pseudonyms p2
                      ON p2.user_id = cc2.user_id AND p2.workflow_state = 'active'
                    WHERE cc2.path_type = cc.path_type
                      AND LOWER(cc2.path) = LOWER(cc.path)
                      AND cc2.workflow_state = 'active'
                      AND cc2.user_id <> cc.user_id
                )) AS has_merge_candidates
         FROM communication_channels cc
         WHERE cc.user_id = $1 AND cc.workflow_state <> 'retired'
         ORDER BY cc.position ASC, cc.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ProfilePseudonymRow {
    pub id: i64,
    pub account_id: i64,
    pub unique_id: String,
    pub sis_user_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub account_name: Option<String>,
    pub account_settings: Option<String>,
    pub auth_type: Option<String>,
    pub auth_settings: Option<String>,
    pub account_has_non_canvas_auth: bool,
}

pub async fn list_active_pseudonyms_for_settings(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<ProfilePseudonymRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.id, p.account_id, p.unique_id, p.sis_user_id, p.sis_batch_id,
                a.name AS account_name, a.settings AS account_settings,
                ap.auth_type, ap.settings::text AS auth_settings,
                EXISTS(
                    SELECT 1 FROM authentication_providers ap2
                    WHERE ap2.account_id = p.account_id
                      AND ap2.workflow_state = 'active'
                      AND ap2.auth_type <> 'canvas'
                ) AS account_has_non_canvas_auth
         FROM pseudonyms p
         INNER JOIN accounts a ON a.id = p.account_id
         LEFT JOIN authentication_providers ap ON ap.id = p.authentication_provider_id
         WHERE p.user_id = $1 AND p.workflow_state = 'active'
         ORDER BY p.position ASC, p.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn list_visible_access_tokens(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT t.id
         FROM access_tokens t
         LEFT JOIN developer_keys dk ON dk.id = t.developer_key_id
         WHERE t.user_id = $1
           AND t.workflow_state IN ('active', 'pending')
           AND COALESCE(dk.internal_service, false) = false
         ORDER BY t.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_only_student_or_observer_in_root(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    let has_other_role: bool = sqlx::query_scalar(
        "SELECT (
            EXISTS(
                SELECT 1 FROM account_users au
                INNER JOIN accounts a ON a.id = au.account_id
                WHERE au.user_id = $1
                  AND au.workflow_state = 'active'
                  AND (a.id = $2 OR a.root_account_id = $2)
            )
            OR EXISTS(
                SELECT 1 FROM enrollments e
                WHERE e.user_id = $1
                  AND e.root_account_id = $2
                  AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
                  AND e.type NOT IN ('StudentEnrollment', 'ObserverEnrollment', 'StudentViewEnrollment')
            )
         )",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await?;
    Ok(!has_other_role)
}

// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn get_or_create_profile_pics_folder(
    pool: &PgPool,
    user_id: i64,
    _root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    crate::files_store::user_default_folder(pool, user_id, "profile pictures", now).await
}

pub async fn user_has_only_student_enrollments(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<bool, sqlx::Error> {
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM account_users
            WHERE account_id = $1 AND user_id = $2
         )",
    )
    .bind(root_account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    if is_admin {
        return Ok(false);
    }
    let has_active: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollments
            WHERE user_id = $1 AND workflow_state = 'active'
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    if !has_active {
        return Ok(false);
    }
    let has_non_student: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollments
            WHERE user_id = $1
              AND workflow_state = 'active'
              AND type <> 'StudentEnrollment'
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(!has_non_student)
}

pub async fn user_has_participating_instructor_courses(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM enrollments e
            INNER JOIN courses c ON c.id = e.course_id
            WHERE e.user_id = $1
              AND e.type IN ('TeacherEnrollment', 'TaEnrollment')
              AND e.workflow_state = 'active'
              AND c.workflow_state IN ('available', 'claimed', 'created')
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct KnownUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub time_zone: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_image_updated_at: Option<NaiveDateTime>,
    pub school_name: Option<String>,
    pub school_position: Option<String>,
    pub short_name: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub show_user_services: Option<bool>,
    pub reminder_time_for_due_dates: Option<i32>,
    pub reminder_time_for_grading: Option<i32>,
    pub storage_quota: Option<i64>,
    pub visible_inbox_types: Option<String>,
    pub subscribe_to_emails: Option<bool>,
    pub preferences: Option<String>,
    pub avatar_state: Option<String>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
    pub unread_conversations_count: Option<i32>,
    pub stuck_sis_fields: Option<String>,
    pub public: Option<bool>,
    pub initial_enrollment_type: Option<String>,
    pub crocodoc_id: Option<i32>,
    pub last_logged_out: Option<NaiveDateTime>,
    pub lti_context_id: Option<String>,
    pub turnitin_id: Option<i64>,
    pub lti_id: Option<String>,
    pub pronouns: Option<String>,
    pub root_account_ids: Vec<i64>,
    pub merged_into_user_id: Option<i64>,
    pub instructure_identity_id: Option<String>,
}

pub async fn find_known_user_row(
    pool: &PgPool,
    user_id: i64,
) -> Result<KnownUserRow, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, sortable_name, workflow_state, time_zone, created_at, updated_at,
                avatar_image_url, avatar_image_source, avatar_image_updated_at,
                school_name, school_position, short_name, deleted_at, show_user_services,
                reminder_time_for_due_dates, reminder_time_for_grading, storage_quota,
                visible_inbox_types, subscribe_to_emails, preferences, avatar_state,
                locale, browser_locale, unread_conversations_count, stuck_sis_fields,
                public, initial_enrollment_type, crocodoc_id, last_logged_out,
                lti_context_id, turnitin_id, lti_id, pronouns, root_account_ids,
                merged_into_user_id, instructure_identity_id
         FROM users
         WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// users#show (`GET /users/:id`, `users/show.html.erb`)
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct ShowUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub pronouns: Option<String>,
    pub time_zone: Option<String>,
    pub workflow_state: String,
    pub has_otp: bool,
    pub preferences: Option<String>,
    pub merged_into_user_id: Option<i64>,
    pub merged_into_user_name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

pub async fn show_user(pool: &PgPool, id: i64) -> Result<Option<ShowUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.short_name, u.sortable_name, u.pronouns, u.time_zone, u.workflow_state,
                u.otp_secret_key_enc IS NOT NULL AS has_otp, u.preferences,
                u.merged_into_user_id, mu.name AS merged_into_user_name,
                u.avatar_image_url, u.avatar_image_source, u.avatar_state
         FROM users u
         LEFT JOIN users mu ON mu.id = u.merged_into_user_id
         WHERE u.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `@user.enrollments` joined to their course, term, section, role and
/// cached `enrollment_states`, skipping deleted enrollments and courses.
#[derive(Clone, Debug, FromRow)]
pub struct ShowEnrollmentRow {
    pub id: i64,
    pub course_id: i64,
    pub course_account_id: i64,
    pub course_root_account_id: i64,
    pub kind: String,
    pub workflow_state: String,
    pub role_name: String,
    pub role_built_in: bool,
    pub associated_user_id: Option<i64>,
    pub associated_user_name: Option<String>,
    pub temporary_source: Option<i64>,
    pub temporary_source_name: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub course_name: Option<String>,
    pub course_state: String,
    pub course_settings: Option<String>,
    pub term_name: Option<String>,
    pub section_name: Option<String>,
    /// The stored `enrollment_states` columns, current or not.
    pub date_state: Option<String>,
    pub restricted_access: Option<bool>,
    pub state_is_current: Option<bool>,
    pub access_is_current: Option<bool>,
    pub state_valid_until: Option<crate::civil_date::WideTime>,
}

pub async fn show_enrollments(pool: &PgPool, user_id: i64) -> Result<Vec<ShowEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.course_id, c.account_id AS course_account_id, c.root_account_id AS course_root_account_id,
                e.type AS kind, e.workflow_state, r.name AS role_name,
                r.workflow_state = 'built_in' AS role_built_in, e.associated_user_id,
                au.name AS associated_user_name,
                e.temporary_enrollment_source_user_id AS temporary_source,
                tu.name AS temporary_source_name,
                e.start_at, e.end_at,
                c.name AS course_name, c.workflow_state AS course_state, c.settings AS course_settings,
                t.name AS term_name,
                cs.name AS section_name, es.state AS date_state, es.restricted_access,
                es.state_is_current, es.access_is_current, es.state_valid_until
         FROM enrollments e
         JOIN courses c ON c.id = e.course_id
         JOIN roles r ON r.id = e.role_id
         LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id
         LEFT JOIN course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         LEFT JOIN users au ON au.id = e.associated_user_id
         LEFT JOIN users tu ON tu.id = e.temporary_enrollment_source_user_id
         WHERE e.user_id = $1 AND e.workflow_state <> 'deleted' AND c.workflow_state <> 'deleted'
         ORDER BY e.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Account metadata for each login's account on `users#show`.
#[derive(Clone, Debug, FromRow)]
pub struct ShowLoginAccount {
    pub id: i64,
    pub name: Option<String>,
    pub settings: Option<String>,
    pub canvas_auth: bool,
}

pub async fn show_login_accounts(pool: &PgPool, ids: &[i64]) -> Result<Vec<ShowLoginAccount>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT a.id, a.name, a.settings,
                EXISTS (SELECT 1 FROM authentication_providers ap
                        WHERE ap.account_id = a.id AND ap.workflow_state = 'active' AND ap.auth_type = 'canvas') AS canvas_auth
         FROM accounts a
         WHERE a.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn show_auth_provider_types(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as("SELECT id, auth_type FROM authentication_providers WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn user_has_any_pseudonym_in_account(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms WHERE account_id = $1 AND user_id = $2)",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Enrollment ids in the order of users#show's `@user.enrollments` query
/// (`eager_load(:course)`, no ORDER BY): the same FROM and WHERE, so the
/// same plan and row order.
pub async fn show_enrollment_order(pool: &PgPool, user_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    use sqlx::Row;
    let rows = sqlx::query(
        "SELECT enrollments.*, courses.* FROM enrollments
         LEFT OUTER JOIN courses ON courses.id = enrollments.course_id
         WHERE enrollments.user_id = $1
           AND (enrollments.workflow_state<>'deleted' AND courses.workflow_state<>'deleted')",
    )
    .bind(user_id)
    .persistent(false)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(|r| r.get::<i64, _>(0)).collect())
}

/// One of users#show's `linked_observers.active.where(workflow_state:
/// 'registered').linked_through_root_account(root)`.
#[derive(Clone, Debug, FromRow)]
pub struct ShowObserver {
    pub id: i64,
    pub name: Option<String>,
    /// `User#email`
    pub email: Option<String>,
    /// `pseudonyms.maximum(:last_request_at)`
    pub last_request_at: Option<NaiveDateTime>,
    /// `User#pseudonym`'s account
    pub pseudonym_account_id: Option<i64>,
}

/// `root_ids` is the root and its `trusted_account_ids`.
pub async fn show_observers(pool: &PgPool, student_id: i64, root_ids: &[i64]) -> Result<Vec<ShowObserver>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name,
           (SELECT path FROM communication_channels WHERE user_id = u.id AND path_type = 'email'
              AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1) AS email,
           (SELECT max(last_request_at) FROM pseudonyms WHERE user_id = u.id) AS last_request_at,
           (SELECT account_id FROM pseudonyms WHERE user_id = u.id AND workflow_state <> 'deleted'
              ORDER BY position, id LIMIT 1) AS pseudonym_account_id
         FROM users u
         WHERE u.workflow_state = 'registered'
           AND EXISTS (SELECT 1 FROM user_observers l WHERE l.user_id = $1 AND l.observer_id = u.id
                       AND l.workflow_state <> 'deleted' AND (l.root_account_id = ANY($2) OR l.root_account_id IS NULL))
         ORDER BY u.id",
    )
    .bind(student_id)
    .bind(root_ids)
    .fetch_all(pool)
    .await
}

/// What the page lists or checks only when present: admin accounts, group
/// memberships, linked observers (left to Rails), splittable merges, account
/// outcomes.
#[derive(Clone, Debug, FromRow)]
pub struct ShowExtras {
    pub account_users: bool,
    pub group_memberships: bool,
    pub observers: bool,
    pub splittable: bool,
    pub root_outcomes: bool,
}

/// `split_days` is `Setting.get("user_merge_to_split_time", "180").to_i`.
pub async fn show_extras(pool: &PgPool, user_id: i64, root_id: i64, split_days: i64) -> Result<ShowExtras, sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM account_users WHERE user_id = $1 AND workflow_state <> 'deleted') AS account_users,
           EXISTS (SELECT 1 FROM group_memberships WHERE user_id = $1 AND workflow_state <> 'deleted') AS group_memberships,
           EXISTS (SELECT 1 FROM user_observers WHERE user_id = $1 AND workflow_state <> 'deleted') AS observers,
           EXISTS (SELECT 1 FROM user_merge_data WHERE user_id = $1 AND workflow_state NOT IN ('deleted', 'failed')
                   AND created_at > now() - make_interval(days => $3::int)) AS splittable,
           EXISTS (SELECT 1 FROM content_tags ct JOIN learning_outcomes lo ON lo.id = ct.content_id
                   WHERE ct.context_type = 'Account' AND ct.context_id = $2 AND ct.content_type = 'LearningOutcome'
                   AND ct.tag_type = 'learning_outcome_association' AND ct.workflow_state <> 'deleted') AS root_outcomes",
    )
    .bind(user_id)
    .bind(root_id)
    .bind(split_days)
    .fetch_one(pool)
    .await
}

/// One of `User#cached_current_group_memberships_by_date`, with what
/// users#show renders of its group.
#[derive(Clone, Debug, FromRow)]
pub struct ShowGroupMembership {
    pub group_id: i64,
    pub group_name: Option<String>,
    pub context_name: Option<String>,
}

/// `User#cached_current_group_memberships_by_date`: the same joins and WHERE
/// (an enrollment per course row, no ORDER BY), so the same rows in the same
/// order; then each group's name and its context's.
pub async fn show_group_memberships(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<ShowGroupMembership>, sqlx::Error> {
    use sqlx::Row;
    let rows = sqlx::query(
        "SELECT \"group_memberships\".* FROM \"public\".\"group_memberships\"
         INNER JOIN \"public\".\"groups\" ON \"groups\".\"id\" = \"group_memberships\".\"group_id\"
         LEFT OUTER JOIN \"public\".\"enrollments\" ON enrollments.user_id=group_memberships.user_id AND enrollments.course_id=groups.context_id AND groups.context_type='Course'
         LEFT OUTER JOIN \"public\".\"enrollment_states\" ON enrollment_states.enrollment_id=enrollments.id
         WHERE \"group_memberships\".\"user_id\" = $1
           AND (group_memberships.workflow_state='accepted' AND groups.workflow_state<>'deleted' AND COALESCE(enrollment_states.state,'active') IN ('invited','active'))",
    )
    .bind(user_id)
    .persistent(false)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let group_id: i64 = r.try_get("group_id")?;
        let g: ShowGroupMembership = sqlx::query_as(
            "SELECT g.id AS group_id, g.name AS group_name,
                    CASE g.context_type WHEN 'Course' THEN (SELECT name FROM courses WHERE id = g.context_id)
                                        WHEN 'Account' THEN (SELECT name FROM accounts WHERE id = g.context_id) END AS context_name
             FROM groups g WHERE g.id = $1",
        )
        .bind(group_id)
        .fetch_one(pool)
        .await?;
        out.push(g);
    }
    Ok(out)
}

/// `Account#canvas_authentication?` inputs: whether the account has any
/// active non-Canvas provider.
pub async fn has_non_canvas_auth(pool: &PgPool, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM authentication_providers
                        WHERE account_id = $1 AND workflow_state = 'active' AND auth_type <> 'canvas')",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
}

/// `user.associated_accounts.exists?`
pub async fn has_account_associations(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM user_account_associations WHERE user_id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// `User#active_merged_into_user`'s associated account ids: the first user
/// along `merged_into_users` (at most 20, stopping at a cycle) with account
/// associations.
pub async fn active_merged_into_accounts(pool: &PgPool, user_id: i64) -> Result<Option<Vec<i64>>, sqlx::Error> {
    let next_of = |id: i64| async move {
        sqlx::query_scalar::<_, Option<i64>>("SELECT merged_into_user_id FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .map(Option::flatten)
    };
    let mut chain: Vec<i64> = Vec::new();
    let mut next = next_of(user_id).await?;
    while let Some(id) = next {
        if chain.contains(&id) || chain.len() >= 20 {
            break;
        }
        chain.push(id);
        next = next_of(id).await?;
    }
    for id in chain {
        let accounts: Vec<i64> = sqlx::query_scalar(
            "SELECT account_id FROM user_account_associations WHERE user_id = $1 ORDER BY depth, account_id",
        )
        .bind(id)
        .fetch_all(pool)
        .await?;
        if !accounts.is_empty() {
            return Ok(Some(accounts));
        }
    }
    Ok(None)
}

/// The first deleted login in the account with this SIS id.
pub async fn deleted_sis_login(
    pool: &PgPool,
    account_id: i64,
    sis_user_id: &str,
) -> Result<Option<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, id, persistence_token FROM pseudonyms
         WHERE account_id = $1 AND sis_user_id = $2 AND workflow_state = 'deleted'
         ORDER BY id LIMIT 1",
    )
    .bind(account_id)
    .bind(sis_user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Copy)]
pub struct SisReactivation<'a> {
    pub user_id: i64,
    pub login_id: i64,
    pub account_id: i64,
    pub sis: &'a str,
    pub relink: bool,
}

/// perform_sis_reactivation saves the login, account associations and
/// optionally the latest email even when the subsequent validation fails.
pub async fn reactivate_sis_login(
    pool: &PgPool,
    w: SisReactivation<'_>,
    now: NaiveDateTime,
) -> Result<usize, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, w.user_id).await?;
    sqlx::query_scalar::<_, i64>(
        "UPDATE pseudonyms SET workflow_state = 'active', updated_at = $5,
          stuck_sis_fields = array_to_string(ARRAY(
            SELECT DISTINCT field FROM unnest(string_to_array(stuck_sis_fields, ',') || ARRAY['workflow_state']) field
            WHERE field <> '' ORDER BY field), ',')
         WHERE id = $1 AND user_id = $2 AND account_id = $3 AND sis_user_id = $4
           AND workflow_state = 'deleted' RETURNING id",
    )
    .bind(scope.stored(w.login_id)?).bind(scope.stored(w.user_id)?).bind(scope.stored(w.account_id)?).bind(w.sis).bind(now)
    .fetch_one(&mut *scope.tx).await?;
    let gained = crate::courses_rows::sync_reactivated_associations(&mut scope.tx, w.user_id, now).await?;
    if w.relink {
        let channel: Option<i64> = sqlx::query_scalar(
            "UPDATE communication_channels SET pseudonym_id = $2, workflow_state = 'active', updated_at = $3
             WHERE id = (SELECT id FROM communication_channels WHERE user_id = $1 AND path_type = 'email'
                         ORDER BY updated_at DESC LIMIT 1)
               AND (pseudonym_id IS DISTINCT FROM $2 OR workflow_state <> 'active') RETURNING id",
        )
        .bind(scope.stored(w.user_id)?).bind(scope.stored(w.login_id)?).bind(now)
        .fetch_optional(&mut *scope.tx).await?;
        if let Some(id) = channel {
            crate::registration_rows::build_policies_for_channel(&mut scope.tx, id, now).await?;
        }
    }
    scope.tx.commit().await?;
    Ok(gained)
}

/// `account.pseudonyms.active.where(user_id:).sis.exists?`
pub async fn has_active_sis_login_in(pool: &PgPool, user_id: i64, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms
                        WHERE user_id = $1 AND account_id = $2 AND workflow_state = 'active' AND sis_user_id IS NOT NULL)",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

// ============================================================================
// UserList v1 (`lib/user_list.rb` `resolve`)
// ============================================================================

/// A login `UserList#resolve` matched: `unique_id AS address`, the user's
/// name, `user_id`, `account_id`, `sis_user_id`.
#[derive(Clone, Debug, FromRow)]
pub struct UserListV1Row {
    pub address: String,
    pub name: Option<String>,
    pub user_id: i64,
    pub account_id: i64,
    pub sis_user_id: Option<String>,
}

/// `Pseudonym.active.where(account_id:).merge(by_unique_id(addresses).or(
/// where(sis_user_id: addresses)))`, in Postgres' order for the table.
pub async fn user_list_v1_logins(
    pool: &PgPool,
    account_ids: &[i64],
    normalized: &[String],
    raw: &[String],
) -> Result<Vec<UserListV1Row>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.unique_id AS address, (SELECT name FROM users WHERE users.id = p.user_id) AS name,
                p.user_id, p.account_id, p.sis_user_id
         FROM pseudonyms p
         WHERE p.workflow_state = 'active' AND p.account_id = ANY($1)
           AND (p.unique_id_normalized = ANY($2) OR p.sis_user_id = ANY($3))
         ORDER BY p.id",
    )
    .bind(account_ids)
    .bind(normalized)
    .bind(raw)
    .fetch_all(pool)
    .await
}

/// An email channel of an active login's user: `path AS address`,
/// `users.name`, the channel's `user_id` and `workflow_state`.
#[derive(Clone, Debug, FromRow)]
pub struct UserListV1EmailRow {
    pub address: String,
    pub name: Option<String>,
    pub user_id: i64,
    pub workflow_state: String,
}

/// `Pseudonym.active.joins(user: :communication_channels)` where
/// `LOWER(path) IN (?)` in the accounts, channels active (or unretired).
pub async fn user_list_v1_emails(
    pool: &PgPool,
    account_ids: &[i64],
    lower: &[String],
    unretired: bool,
) -> Result<Vec<UserListV1EmailRow>, sqlx::Error> {
    let state = if unretired { "cc.workflow_state <> 'retired'" } else { "cc.workflow_state = 'active'" };
    sqlx::query_as(&format!(
        "SELECT cc.path AS address, u.name, cc.user_id, cc.workflow_state
         FROM pseudonyms p
         JOIN users u ON u.id = p.user_id
         JOIN communication_channels cc ON cc.user_id = u.id
         WHERE p.workflow_state = 'active' AND p.account_id = ANY($1)
           AND {state} AND LOWER(cc.path) = ANY($2)
         ORDER BY p.id, cc.id"
    ))
    .bind(account_ids)
    .bind(lower)
    .fetch_all(pool)
    .await
}

/// An SMS match: `path AS address`, `users.name`, the channel's `user_id`.
#[derive(Clone, Debug, FromRow)]
pub struct UserListV1SmsRow {
    pub address: String,
    pub name: Option<String>,
    pub user_id: i64,
}

/// `Pseudonym(.where(account_id:)).active.joins(user: :communication_channels)`
/// with an active channel whose path starts with one of the digit runs.
pub async fn user_list_v1_sms(
    pool: &PgPool,
    account_ids: Option<&[i64]>,
    digits: &[String],
) -> Result<Vec<UserListV1SmsRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT cc.path AS address, u.name, cc.user_id
         FROM pseudonyms p
         JOIN users u ON u.id = p.user_id
         JOIN communication_channels cc ON cc.user_id = u.id
         WHERE ($1::bigint[] IS NULL OR p.account_id = ANY($1)) AND p.workflow_state = 'active'
           AND cc.workflow_state = 'active'
           AND EXISTS (SELECT 1 FROM unnest($2::text[]) d WHERE starts_with(cc.path, d))
         ORDER BY p.id, cc.id",
    )
    .bind(account_ids)
    .bind(digits)
    .fetch_all(pool)
    .await
}

/// A channel `UserListV2#resolve_by_cc_path` found.
#[derive(Clone, Debug, FromRow)]
pub struct UserListV2CcRow {
    pub address: String,
    pub path_type: String,
    pub user_id: i64,
}

/// `scope.sms.where("path LIKE ? OR ...")`, then `scope.email.where("LOWER(path)
/// IN (?)")`, `scope` being active (or unretired) channels.
pub async fn user_list_v2_ccs(
    pool: &PgPool,
    sms_like: &[String],
    emails_lower: &[String],
    unretired: bool,
) -> Result<Vec<UserListV2CcRow>, sqlx::Error> {
    let state = if unretired { "cc.workflow_state <> 'retired'" } else { "cc.workflow_state = 'active'" };
    // Rails preloads users separately. A join or ORDER BY here can change
    // which address rows.uniq! keeps for a user with multiple channels.
    let mut out = Vec::new();
    if !sms_like.is_empty() {
        let mut q = sqlx::QueryBuilder::new(format!(
            "SELECT cc.path AS address, cc.path_type, cc.user_id
             FROM communication_channels cc
             WHERE {state} AND cc.path_type = 'sms' AND ("
        ));
        let mut patterns = q.separated(" OR ");
        for pattern in sms_like {
            patterns.push("cc.path LIKE ").push_bind_unseparated(pattern);
        }
        out = q.push(")").build_query_as().fetch_all(pool).await?;
    }
    if !emails_lower.is_empty() {
        let emails: Vec<UserListV2CcRow> = sqlx::query_as(&format!(
            "SELECT cc.path AS address, cc.path_type, cc.user_id
             FROM communication_channels cc
             WHERE {state} AND cc.path_type IN ('email', 'personal_email') AND LOWER(cc.path) = ANY($1)"
        ))
        .bind(emails_lower)
        .fetch_all(pool)
        .await?;
        out.extend(emails);
    }
    Ok(out)
}

/// One of a user's logins (`user.pseudonyms`), for `SisPseudonym`.
#[derive(Clone, Debug, FromRow)]
pub struct UserListPseudonym {
    pub account_id: i64,
    pub account_name: Option<String>,
    pub unique_id: String,
    pub sis_user_id: Option<String>,
    pub workflow_state: String,
    pub position: Option<i32>,
}

pub async fn user_list_pseudonyms(pool: &PgPool, user_id: i64) -> Result<Vec<UserListPseudonym>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.account_id, a.name AS account_name, p.unique_id, p.sis_user_id, p.workflow_state, p.position
         FROM pseudonyms p JOIN accounts a ON a.id = p.account_id
         WHERE p.user_id = $1 ORDER BY p.position, p.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `UserList#users` for an address with no user: a `creation_pending` user
/// named after the address with an unconfirmed email channel.
#[allow(clippy::too_many_arguments)]
pub async fn create_user_list_user(
    pool: &PgPool,
    root_id: i64,
    name: &str,
    sortable_name: &str,
    uuid: &str,
    lti_id: &str,
    path: &str,
    confirmation_code: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_id).await?;
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (name, sortable_name, workflow_state, uuid, lti_id, stuck_sis_fields,
                                   root_account_ids, created_at, updated_at)
         VALUES ($1, $2, 'creation_pending', $3, $4, 'name,sortable_name', ARRAY[$5::bigint], $6, $6)
         RETURNING id",
    )
    .bind(name)
    .bind(sortable_name)
    .bind(uuid)
    .bind(lti_id)
    .bind(scope.stored(root_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    sqlx::query(
        "INSERT INTO communication_channels (path, path_type, position, user_id, workflow_state,
                                                    confirmation_code, root_account_ids, created_at, updated_at)
         VALUES ($1, 'email', 1, $2, 'unconfirmed', $3, ARRAY[$4::bigint], $5, $5)",
    )
    .bind(path)
    .bind(user_id)
    .bind(confirmation_code)
    .bind(scope.stored(root_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    let __res = scope.returned(user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ============================================================================
// users#create (`UsersController#create_user`)
// ============================================================================

/// An active login with this unique_id in the account whose user hasn't
/// finished registering (`creation_pending` / `pending_approval`).
pub async fn incomplete_registration(
    pool: &PgPool,
    account_id: i64,
    normalized: &str,
) -> Result<Option<(i64, i64, String)>, sqlx::Error> {
    // create_user takes the first active login, then checks its user.
    sqlx::query_as(
        "SELECT u.id, p.id, p.persistence_token FROM
           (SELECT id, user_id, persistence_token FROM pseudonyms
            WHERE account_id = $1 AND workflow_state = 'active' AND unique_id_normalized = $2
            ORDER BY id LIMIT 1) p
         JOIN users u ON u.id = p.user_id
         WHERE u.workflow_state IN ('creation_pending', 'pending_approval')",
    )
    .bind(account_id)
    .bind(normalized)
    .fetch_optional(pool)
    .await
}

/// `Pseudonym#validate_unique_id`'s uniqueness check for a login with no
/// authentication provider.
pub async fn unique_id_taken(pool: &PgPool, account_id: i64, unique_id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms p
                        LEFT JOIN authentication_providers ap ON ap.id = p.authentication_provider_id
                        WHERE p.account_id = $1 AND p.workflow_state <> 'deleted' AND LOWER(p.unique_id) = LOWER($2)
                          AND (ap.auth_type IS NULL OR ap.auth_type IN ('canvas', 'cas', 'ldap', 'saml')))",
    )
    .bind(account_id)
    .bind(unique_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SelfEnrollmentCourse {
    pub id: i64,
    pub self_enrollment: Option<bool>,
    pub sis_source_id: Option<String>,
    pub self_enrollment_limit: Option<i32>,
    pub concluded: bool,
    /// `self_enrollment` settings from the course's account up to the root.
    pub account_settings: Vec<Option<String>>,
}

pub async fn self_enrollment_course(pool: &PgPool, root_id: i64, code: &str, now: NaiveDateTime) -> Result<Option<SelfEnrollmentCourse>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.self_enrollment, c.sis_source_id, c.self_enrollment_limit,
                (c.workflow_state = 'completed' OR COALESCE(
                  CASE WHEN c.restrict_enrollments_to_course_dates THEN c.conclude_at END,
                  (SELECT o.end_at FROM enrollment_dates_overrides o
                   WHERE o.enrollment_term_id = t.id AND o.enrollment_type = 'StudentEnrollment' ORDER BY o.id LIMIT 1),
                  t.end_at, $3) < $3) AS concluded,
                ARRAY(WITH RECURSIVE chain(id, settings, parent, depth) AS (
                        SELECT a.id, a.settings, a.parent_account_id, 0 FROM accounts a WHERE a.id = c.account_id
                        UNION ALL
                        SELECT a.id, a.settings, a.parent_account_id, chain.depth + 1 FROM accounts a JOIN chain ON a.id = chain.parent)
                      SELECT settings FROM chain ORDER BY depth) AS account_settings
         FROM courses c LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id
         WHERE c.root_account_id = $1 AND c.self_enrollment_code = $2 AND c.workflow_state <> 'deleted'
         ORDER BY c.id LIMIT 1",
    )
    .bind(root_id)
    .bind(code)
    .bind(now)
    .fetch_optional(pool)
    .await
}

/// `ObserverPairingCode.active.where(code:).first`: (student, code id).
pub async fn active_pairing_code(pool: &PgPool, code: &str, now: NaiveDateTime) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, id FROM observer_pairing_codes
         WHERE code = $1 AND workflow_state <> 'deleted' AND expires_at > $2 ORDER BY id LIMIT 1",
    )
    .bind(code)
    .bind(now)
    .fetch_optional(pool)
    .await
}

pub async fn notifications_exist(pool: &PgPool, names: &[&str]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.notifications WHERE name = ANY($1))")
        .bind(names)
        .fetch_one(pool)
        .await
}

pub struct NewUser<'a> {
    pub existing: Option<(i64, i64)>,
    pub reactivated: bool,
    pub root_id: i64,
    pub domain_id: i64,
    pub name: &'a str,
    pub short_name: Option<&'a str>,
    pub show_user_services: Option<bool>,
    pub subscribe_to_emails: Option<bool>,
    pub clear_avatar: bool,
    pub sortable_name: &'a str,
    pub workflow_state: &'a str,
    pub initial_enrollment_type: Option<&'a str>,
    pub preferences: Option<&'a str>,
    pub stuck_sis_fields: &'a str,
    pub uuid: &'a str,
    pub lti_id: &'a str,
    pub unique_id: &'a str,
    pub unique_id_normalized: &'a str,
    pub sis_user_id: Option<&'a str>,
    pub integration_id: Option<&'a str>,
    pub crypted_password: &'a str,
    pub password_salt: &'a str,
    pub password_auto_generated: bool,
    pub persistence_token: &'a str,
    pub single_access_token: &'a str,
    pub perishable_token: &'a str,
    /// `Some(remote_ip)` when the save logs the new login in.
    pub login: Option<Option<&'a str>>,
    pub cc_path: Option<&'a str>,
    pub cc_type: &'a str,
    pub cc_active: bool,
    pub confirmation_code: &'a str,
    pub self_enrollment_code: Option<&'a str>,
    pub now: NaiveDateTime,
}

pub struct CreatedUser {
    pub gained: usize,
    pub user_id: i64,
    pub pseudonym_id: i64,
    pub cc_id: Option<i64>,
}

/// `@user.save!` with its new login and email channel, and the login's
/// root account association.
pub async fn create_registered_user(pool: &PgPool, u: &NewUser<'_>) -> Result<CreatedUser, sqlx::Error> {
    let _ = u.self_enrollment_code;
    let mut scope = crate::shards::WriteScope::for_parent(pool, u.root_id).await?;
    // `@user.root_account_ids = [@domain_root_account.id]`: the domain root's
    // own (local) id, stored raw on whichever shard the user is saved on
    let raw_domain_id = u.domain_id.rem_euclid(canvas_core::id::IDS_PER_SHARD);
    let (user_id, pseudonym_id) = if let Some((user, login)) = u.existing {
        // Recheck both rows under lock. An already completed registration
        // must never be reopened by a concurrent request.
        sqlx::query_scalar::<_, i64>(
            "SELECT p.id FROM users u JOIN pseudonyms p ON p.user_id = u.id
             WHERE u.id = $1 AND p.id = $2 AND p.account_id = $3 AND p.workflow_state = 'active'
               AND (CASE WHEN $5 THEN p.sis_user_id = $6
                         ELSE p.unique_id_normalized = $4 AND u.workflow_state IN ('creation_pending','pending_approval') END)
             FOR UPDATE OF u, p",
        )
        .bind(user).bind(login).bind(scope.stored(u.root_id)?).bind(u.unique_id_normalized).bind(u.reactivated).bind(u.sis_user_id)
        .fetch_one(&mut *scope.tx).await?;
        sqlx::query(
            "UPDATE users SET name = $2, short_name = COALESCE($3, short_name), sortable_name = $4,
             workflow_state = $5, initial_enrollment_type = COALESCE($6, initial_enrollment_type),
             preferences = COALESCE($7, preferences), stuck_sis_fields = $8,
             root_account_ids = CASE WHEN $14 THEN root_account_ids ELSE ARRAY[$9::bigint] END,
             updated_at = $10, show_user_services = COALESCE($11, show_user_services),
             subscribe_to_emails = COALESCE($12, subscribe_to_emails),
             avatar_image_source = CASE WHEN $13 THEN 'no_pic' ELSE avatar_image_source END,
             avatar_state = CASE WHEN $13 THEN 'approved' ELSE avatar_state END,
             avatar_image_url = CASE WHEN $13 THEN NULL ELSE avatar_image_url END WHERE id = $1",
        )
        .bind(user).bind(u.name).bind(u.short_name).bind(u.sortable_name).bind(u.workflow_state)
        .bind(u.initial_enrollment_type).bind(u.preferences).bind(u.stuck_sis_fields).bind(raw_domain_id)
        .bind(u.now).bind(u.show_user_services).bind(u.subscribe_to_emails).bind(u.clear_avatar).bind(u.reactivated)
        .execute(&mut *scope.tx).await?;
        if let Some(ip) = u.login {
            sqlx::query(
                "UPDATE pseudonyms SET login_count = COALESCE(login_count,0) + 1, failed_login_count = 0,
                 last_login_at = current_login_at, last_login_ip = current_login_ip, current_login_ip = $2,
                 last_request_at = $3, current_login_at = $3, updated_at = $3 WHERE id = $1",
            ).bind(login).bind(ip).bind(u.now).execute(&mut *scope.tx).await?;
        }
        (user, login)
    } else {
        let user_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (name, short_name, sortable_name, workflow_state, initial_enrollment_type, preferences,
                                       stuck_sis_fields, uuid, lti_id, root_account_ids, created_at, updated_at,
                                       show_user_services, subscribe_to_emails, avatar_image_source, avatar_state)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, ARRAY[$10::bigint], $11, $11,
                     $12, $13, CASE WHEN $14 THEN 'no_pic' END, CASE WHEN $14 THEN 'approved' END) RETURNING id",
        )
        .bind(u.name)
        .bind(u.short_name)
        .bind(u.sortable_name)
        .bind(u.workflow_state)
        .bind(u.initial_enrollment_type)
        .bind(u.preferences)
        .bind(u.stuck_sis_fields)
        .bind(u.uuid)
        .bind(u.lti_id)
        .bind(raw_domain_id)
        .bind(u.now)
        .bind(u.show_user_services)
        .bind(u.subscribe_to_emails)
        .bind(u.clear_avatar)
        .fetch_one(&mut *scope.tx)
        .await?;
        let (login_count, login_at, ip) = match u.login {
            Some(ip) => (1, Some(u.now), ip),
            None => (0, None, None),
        };
        let pseudonym_id: i64 = sqlx::query_scalar(
            "INSERT INTO pseudonyms (user_id, account_id, workflow_state, unique_id, unique_id_normalized, sis_user_id,
                                            crypted_password, password_salt, password_auto_generated, persistence_token,
                                            single_access_token, perishable_token, position, stuck_sis_fields, unique_ids,
                                            login_count, failed_login_count, last_request_at, current_login_at, current_login_ip,
                                            created_at, updated_at, integration_id)
             VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, $8, $9, $10, $11, 1, 'unique_id,workflow_state', '{}',
                     $12, 0, $13, $13, $14, $15, $15, $16) RETURNING id",
        )
        .bind(user_id)
        .bind(scope.stored(u.root_id)?)
        .bind(u.unique_id)
        .bind(u.unique_id_normalized)
        .bind(u.sis_user_id)
        .bind(u.crypted_password)
        .bind(u.password_salt)
        .bind(u.password_auto_generated)
        .bind(u.persistence_token)
        .bind(u.single_access_token)
        .bind(u.perishable_token)
        .bind(login_count)
        .bind(login_at)
        .bind(ip)
        .bind(u.now)
        .bind(u.integration_id)
        .fetch_one(&mut *scope.tx)
        .await?;
        (user_id, pseudonym_id)
    };
    let existing_cc: Option<i64> = if u.existing.is_some() && u.cc_path.is_some() {
        sqlx::query_scalar(
            "SELECT id FROM communication_channels WHERE user_id = $1 AND path_type = $2
             AND LOWER(path) = LOWER($3) ORDER BY id LIMIT 1",
        ).bind(user_id).bind(u.cc_type).bind(u.cc_path).fetch_optional(&mut *scope.tx).await?
    } else { None };
    let cc_id = if let Some(id) = existing_cc {
        let changed = sqlx::query(
            "UPDATE communication_channels SET workflow_state = $2, updated_at = $3,
             root_account_ids = (SELECT root_account_ids FROM users WHERE id = communication_channels.user_id)
             WHERE id = $1 AND workflow_state <> 'confirmed' AND workflow_state <> $2",
        ).bind(id).bind(if u.cc_active { "active" } else { "unconfirmed" }).bind(u.now)
        .execute(&mut *scope.tx).await?;
        if u.cc_active && changed.rows_affected() != 0 {
            crate::registration_rows::build_policies_for_channel(&mut scope.tx, id, u.now).await?;
        }
        Some(id)
    } else {
        match u.cc_path {
            Some(path) => Some(
                sqlx::query_scalar::<_, i64>(
                    "INSERT INTO communication_channels (path, path_type, position, user_id, workflow_state,
                                                                confirmation_code, bounce_count, confirmation_sent_count,
                                                                root_account_ids, created_at, updated_at)
                     VALUES ($1, $2, (SELECT COALESCE(MAX(position), 0) + 1 FROM communication_channels WHERE user_id = $3), $3, $4, $5, 0, 0, (SELECT root_account_ids FROM users WHERE id = $3), $6, $6) RETURNING id",
                )
                .bind(path)
                .bind(u.cc_type)
                .bind(user_id)
                .bind(if u.cc_active { "active" } else { "unconfirmed" })
                .bind(u.confirmation_code)
                .bind(u.now)
                .fetch_one(&mut *scope.tx)
                .await?,
            ),
            None => None,
        }
    };
    if u.cc_active && existing_cc.is_none() && let Some(id) = cc_id {
        crate::registration_rows::build_policies_for_channel(&mut scope.tx, id, u.now).await?;
    }
    let gained = crate::courses_rows::sync_user_account_associations(&mut scope.tx, user_id, false, u.now).await?;
    let mut __res = CreatedUser { user_id, pseudonym_id, cc_id, gained };
    __res.user_id = scope.returned(__res.user_id)?;
    __res.pseudonym_id = scope.returned(__res.pseudonym_id)?;
    __res.cc_id = scope.returned_opt(__res.cc_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Save a new observation link and consume the pairing code. Linked
/// enrollments are created after commit.
pub async fn link_observer(
    pool: &PgPool,
    student: i64,
    observer: i64,
    root_id: i64,
    code_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, observer).await?;
    sqlx::query(
        "INSERT INTO user_observers (user_id, observer_id, root_account_id, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $4)",
    )
    .bind(scope.stored(student)?)
    .bind(scope.stored(observer)?)
    .bind(scope.stored(root_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("UPDATE observer_pairing_codes SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(scope.stored(code_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1").bind(scope.stored(student)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

#[derive(Clone, Debug, FromRow)]
pub struct UserBasics {
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub created_at: NaiveDateTime,
    pub uuid: Option<String>,
}

pub async fn user_basics(pool: &PgPool, id: i64) -> Result<Option<UserBasics>, sqlx::Error> {
    sqlx::query_as("SELECT name, short_name, sortable_name, created_at, uuid FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `row_to_json` of one row, columns in table order.
pub async fn row_json(pool: &PgPool, table: &str, id: i64) -> Result<Option<String>, sqlx::Error> {
    let allowed = ["users", "pseudonyms", "communication_channels", "courses"];
    assert!(allowed.contains(&table));
    sqlx::query_scalar(&format!("SELECT row_to_json(t)::text FROM {table} t WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `CommunicationChannel#has_merge_candidates?` for a new user's channel:
/// another user with an active channel of this type and path and an active login.
pub async fn channel_has_merge_candidates(pool: &PgPool, path: &str, path_type: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM communication_channels cc
                        WHERE cc.workflow_state = 'active' AND cc.path_type = $2 AND LOWER(cc.path) = LOWER($1)
                          AND EXISTS (SELECT 1 FROM pseudonyms p WHERE p.user_id = cc.user_id AND p.workflow_state = 'active'))",
    )
    .bind(path)
    .bind(path_type)
    .fetch_one(pool)
    .await
}

/// `@context.authentication_providers.active.find(id_or_auth_type)`: every
/// match (callers refuse an ambiguous auth type).
pub async fn active_auth_providers(pool: &PgPool, account_id: i64, key: &str) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM authentication_providers
         WHERE account_id = $1 AND workflow_state = 'active' AND (auth_type = $2 OR id::text = $2) ORDER BY id",
    )
    .bind(account_id)
    .bind(key)
    .fetch_all(pool)
    .await
}

pub async fn unique_id_taken_for_provider(pool: &PgPool, account_id: i64, unique_id: &str, provider_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms
                        WHERE account_id = $1 AND workflow_state <> 'deleted' AND LOWER(unique_id) = LOWER($2)
                          AND authentication_provider_id = $3)",
    )
    .bind(account_id)
    .bind(unique_id)
    .bind(provider_id)
    .fetch_one(pool)
    .await
}

pub async fn set_user_time_zone_locale(
    pool: &PgPool,
    user_id: i64,
    time_zone: Option<&str>,
    locale: Option<&str>,
    provider_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    sqlx::query("UPDATE users SET time_zone = COALESCE($2, time_zone), locale = COALESCE($3, locale) WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(time_zone)
        .bind(locale)
        .execute(&mut *scope.tx)
        .await?;
    if let Some(p) = provider_id {
        sqlx::query("UPDATE pseudonyms SET authentication_provider_id = $2 WHERE user_id = $1")
            .bind(scope.stored(user_id)?)
            .bind(p)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// `perform_sis_reactivation`'s `@context.pseudonyms.where(sis_user_id:, workflow_state: "deleted")`.
pub async fn deleted_sis_login_exists(pool: &PgPool, account_id: i64, sis: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms WHERE account_id = $1 AND sis_user_id = $2 AND workflow_state = 'deleted')",
    )
    .bind(account_id)
    .bind(sis)
    .fetch_one(pool)
    .await
}

// ============================================================================
// UserMerge / SplitUsers
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct MergeUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub preferences: Option<String>,
    pub avatar_state: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_updated_at: Option<NaiveDateTime>,
    pub uuid: Option<String>,
    pub lti_id: Option<String>,
    pub lti_context_id: Option<String>,
    pub root_account_ids: Option<Vec<i64>>,
    pub has_enrollment: bool,
    pub has_account_user: bool,
}

pub async fn merge_user(pool: &PgPool, id: i64) -> Result<Option<MergeUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.workflow_state, u.preferences, u.avatar_state, u.avatar_image_source, u.avatar_image_url, u.avatar_image_updated_at, u.uuid, u.lti_id, u.lti_context_id,
                u.root_account_ids,
                EXISTS (SELECT 1 FROM enrollments e WHERE e.user_id = u.id) AS has_enrollment,
                EXISTS (SELECT 1 FROM account_users a WHERE a.user_id = u.id AND a.workflow_state <> 'deleted') AS has_account_user
         FROM users u WHERE u.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Conflicts for the channels actually moving back. A retired channel
/// left with the original user during a merge is itself restored in place.
pub async fn split_channel_conflicts(
    pool: &PgPool,
    md: i64,
    source: i64,
    restored: i64,
) -> Result<Vec<(i64, i64, String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, other.id, other.workflow_state, r.id
           FROM user_merge_data_records r
           JOIN communication_channels c ON c.id = r.context_id AND c.user_id = $2
           JOIN communication_channels other ON other.user_id = $3
                AND other.path_type = c.path_type AND LOWER(other.path) = LOWER(c.path)
          WHERE r.user_merge_data_id = $1 AND r.context_type = 'CommunicationChannel'
            AND r.previous_user_id = $3 ORDER BY r.id, other.position, other.id",
    )
    .bind(md)
    .bind(source)
    .bind(restored)
    .fetch_all(pool)
    .await
}

/// CommunicationChannel#destroy_permanently! removes its dependents
/// and closes the gap in the user's position list.
async fn destroy_duplicate_channel(conn: &mut sqlx::PgConnection, id: i64, user_id: i64) -> Result<(), sqlx::Error> {
    // Lock before deleting dependents. A concurrent activation cancels
    // the transaction rather than orphaning an active channel's policies.
    sqlx::query(
        "SELECT id FROM communication_channels WHERE id = $1 AND user_id = $2
             AND workflow_state IN ('unconfirmed','retired') FOR UPDATE",
    )
    .bind(id)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM delayed_messages WHERE communication_channel_id = $1
            OR notification_policy_id IN (SELECT id FROM notification_policies WHERE communication_channel_id = $1)
            OR notification_policy_override_id IN (SELECT id FROM notification_policy_overrides WHERE communication_channel_id = $1)",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    for table in ["notification_policies", "notification_policy_overrides"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE communication_channel_id = $1"))
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query(
        "WITH removed AS (
             DELETE FROM communication_channels WHERE id = $1 AND user_id = $2
              AND workflow_state IN ('unconfirmed','retired') RETURNING position
         ) UPDATE communication_channels SET position = position - 1
            WHERE user_id = $2 AND position > (SELECT position FROM removed)",
    )
    .bind(id)
    .bind(user_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// UserMerge#handle_communication_channels. Prefer an active address,
/// then an unconfirmed one. On a tie the target keeps its channel.
async fn merge_duplicate_channels(
    conn: &mut sqlx::PgConnection,
    md: i64,
    from: i64,
    target: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let rows: Vec<(i64, String, i64, String)> = sqlx::query_as(
        "SELECT c.id, c.workflow_state, other.id, other.workflow_state
           FROM communication_channels c
           JOIN communication_channels other ON other.user_id = $2
                AND other.path_type = c.path_type AND LOWER(other.path) = LOWER(c.path)
          WHERE c.user_id = $1 AND c.workflow_state <> 'retired'
          ORDER BY c.position, c.id, other.position, other.id FOR UPDATE OF c, other",
    )
    .bind(from)
    .bind(target)
    .fetch_all(&mut *conn)
    .await?;
    let mut previous = None;
    let mut retire = vec![];
    for (id, state, other, other_state) in rows {
        if previous == Some(id) {
            continue;
        }
        previous = Some(id);
        if other_state != "active" && (state == "active" || other_state == "retired") {
            destroy_duplicate_channel(conn, other, target).await?;
        } else {
            sqlx::query(
                "INSERT INTO notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at)
                 SELECT notification_id, $2, frequency, $3, $3 FROM notification_policies
                  WHERE communication_channel_id = $1 AND notification_id NOT IN (
                      SELECT notification_id FROM notification_policies WHERE communication_channel_id = $2
                  ) ORDER BY id",
            )
            .bind(id)
            .bind(other)
            .bind(now)
            .execute(&mut *conn)
            .await?;
            retire.push(id);
        }
    }
    if !retire.is_empty() {
        sqlx::query(
            "INSERT INTO user_merge_data_records (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
             SELECT $1, id, user_id, 'CommunicationChannel', workflow_state FROM communication_channels WHERE id = ANY($2) ORDER BY id",
        )
        .bind(md)
        .bind(&retire)
        .execute(&mut *conn)
        .await?;
        sqlx::query("UPDATE communication_channels SET workflow_state = 'retired' WHERE id = ANY($1)")
            .bind(&retire)
            .execute(conn)
            .await?;
    }
    Ok(())
}

/// `sis_user_id:<value>` in a root account: the users of its non-deleted logins.
pub async fn users_by_sis_id(pool: &PgPool, root_id: i64, sis: &str) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM pseudonyms
         WHERE account_id = $1 AND sis_user_id = $2 AND workflow_state <> 'deleted' ORDER BY user_id",
    )
    .bind(root_id)
    .bind(sis)
    .fetch_all(pool)
    .await
}

mod conversations;
pub use conversations::{ParticipantMove, duplicate_threads, participant_moves};
use conversations::move_participants;
pub(crate) mod dependents;

pub struct MergeWrite<'a> {
    pub request_id: &'a str,
    pub merger: i64,
    pub override_students: Vec<i64>,
    pub participants: Vec<ParticipantMove>,
    /// A channel confirmed in the same transaction as the merge.
    pub confirmation: Option<&'a crate::registration_rows::MergeConfirmation>,
    pub from: &'a MergeUserRow,
    pub target: &'a MergeUserRow,
    /// YAML items in `UserMerge#into` order: `(user_id, item_type, item)`.
    pub items: Vec<(i64, &'a str, String)>,
    /// The target's merged preferences, when they changed.
    pub inferred_name: Option<(String, String)>,
    pub target_preferences: Option<String>,
    pub move_avatar: bool,
    /// `Some((from's new uuid, from's new lti_id))` when the LTI ids move.
    pub move_lti: Option<(String, String)>,
    /// The source's enrollments: past LTI ids and the move.
    pub enrollments: Option<crate::users_merge_enrollments::Plan>,
    pub now: NaiveDateTime,
}

/// Rows UserMerge records by id, separate from user_merge_data_records.
/// The id lists are serialized into merge items before ownership changes.
pub const ID_ITEMS: &[(&str, &str, &str)] = &[
    ("access_token_ids", "access_tokens", "user_id"),
    ("conversation_messages_ids", "conversation_messages", "author_id"),
    ("conversation_ids", "conversation_participants", "user_id"),
    ("ignore_ids", "ignores", "user_id"),
    ("user_past_lti_id_ids", "user_past_lti_ids", "user_id"),
    ("Polling::Poll_ids", "polling_polls", "user_id"),
];

pub async fn merge_id_items(pool: &PgPool, user: i64) -> Result<Vec<(&'static str, Vec<i64>)>, sqlx::Error> {
    let mut items = Vec::new();
    for &(ty, table, column) in ID_ITEMS {
        let condition = if table == "conversation_messages" { " AND conversation_id IS NULL" } else { "" };
        let ids: Vec<i64> = sqlx::query_scalar(&format!("SELECT id FROM {table} WHERE {column} = $1{condition} ORDER BY id"))
            .bind(user).fetch_all(pool).await?;
        if !ids.is_empty() {
            items.push((ty, ids));
        }
    }
    Ok(items)
}

pub async fn split_first_login(pool: &PgPool, md: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT p.unique_id FROM pseudonyms p JOIN user_merge_data_records r ON r.context_id = p.id
         WHERE r.user_merge_data_id = $1 AND r.context_type = 'Pseudonym' ORDER BY p.id LIMIT 1",
    )
    .bind(md)
    .fetch_optional(pool)
    .await
}

async fn add_records(
    conn: &mut sqlx::PgConnection,
    merge_data_id: i64,
    context_type: &str,
    table: &str,
    user_id: i64,
    extra: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(&format!(
        "WITH moved AS (SELECT id, workflow_state FROM {table} WHERE user_id = $2 {extra} ORDER BY id)
         INSERT INTO user_merge_data_records (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
         SELECT $1, id, $2, $3, workflow_state FROM moved ORDER BY id RETURNING context_id"
    ))
    .bind(merge_data_id)
    .bind(user_id)
    .bind(context_type)
    .fetch_all(&mut *conn)
    .await
}

/// UserMerge#move_observees saves both sides for a later split. On a
/// duplicate the target link wins even if it needs to be reactivated.
async fn move_observees(
    conn: &mut sqlx::PgConnection,
    md: i64,
    from: i64,
    target: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for (owner, peer) in [("observer_id", "user_id"), ("user_id", "observer_id")] {
        let ids: Vec<i64> = sqlx::query_scalar(&format!(
            "INSERT INTO user_merge_data_records
               (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
             SELECT $1, id, $2, 'UserObservationLink', workflow_state FROM user_observers
             WHERE {owner} = $2 AND workflow_state <> 'deleted' ORDER BY id RETURNING context_id"
        )).bind(md).bind(from).fetch_all(&mut *conn).await?;
        if ids.is_empty() {
            continue;
        }
        sqlx::query(&format!(
            "UPDATE user_observers SET workflow_state = 'active', updated_at = $3
             WHERE {owner} = $2 AND workflow_state = 'deleted'
               AND {peer} IN (SELECT {peer} FROM user_observers WHERE id = ANY($1))"
        )).bind(&ids).bind(target).bind(now).execute(&mut *conn).await?;
        // Unlike the two update_all calls, destroy_all fires
        // UserObservationLink#remove_linked_enrollments and touches the observer.
        sqlx::query(&format!(
            "WITH removed AS (
                 UPDATE user_observers SET workflow_state = 'deleted', updated_at = $3
                 WHERE id = ANY($1) AND ({peer} = $2 OR {peer} IN (
                     SELECT {peer} FROM user_observers WHERE {owner} = $2 AND workflow_state <> 'deleted'))
                 RETURNING observer_id
             )
             UPDATE users SET updated_at = $3 WHERE id IN (SELECT observer_id FROM removed)"
        )).bind(&ids).bind(target).bind(now).execute(&mut *conn).await?;
        sqlx::query(&format!(
            "UPDATE user_observers SET {owner} = $2, updated_at = $3
             WHERE id = ANY($1) AND workflow_state <> 'deleted'"
        )).bind(&ids).bind(target).bind(now).execute(&mut *conn).await?;
    }
    Ok(())
}

/// The rows of `UserMerge#into` for two users the caller has checked.
/// Returns how many root account associations the target gained.
pub async fn perform_merge(pool: &PgPool, w: &MergeWrite<'_>) -> Result<(usize, Vec<i64>), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, w.target.id).await?;
    let (login, active) = (scope.login_shard(), scope.active_shard());
    let (from, target, now) = (scope.stored(w.from.id)?, scope.stored(w.target.id)?, w.now);
    let tx = &mut scope.tx;
    if let Some(confirmation) = w.confirmation {
        // Reading User#preferences initializes the serialized hash. The
        // confirmation and merge save both accounts, including empty hashes.
        sqlx::query("UPDATE users SET preferences = $3 WHERE id IN ($1, $2) AND preferences IS NULL")
            .bind(from).bind(target).bind("--- {}\n").execute(&mut **tx).await?;
        crate::registration_rows::activate_channel(
            tx, confirmation.channel_id, from, confirmation.notifications_disabled, now,
        ).await?;
        if let Some(acceptance) = &confirmation.acceptance {
            acceptance.apply(tx, now).await?;
        }
    }
    let md: i64 = sqlx::query_scalar(
        "INSERT INTO user_merge_data (user_id, from_user_id, workflow_state, created_at, updated_at)
         VALUES ($1, $2, 'merging', $3, $3) RETURNING id",
    )
    .bind(target)
    .bind(from)
    .bind(now)
    .fetch_one(&mut **tx)
    .await?;
    for (uid, ty, item) in &w.items {
        sqlx::query("INSERT INTO user_merge_data_items (user_merge_data_id, user_id, item_type, item) VALUES ($1, $2, $3, $4)")
            .bind(md)
            .bind(crate::shards::relative_to(*uid, login, active)?)
            .bind(ty)
            .bind(item)
            .execute(&mut **tx)
            .await?;
    }
    if w.move_avatar {
        sqlx::query(
            "UPDATE users SET avatar_image_source = $2, avatar_image_url = $3, avatar_image_updated_at = $4,
                    avatar_state = $5, updated_at = $6 WHERE id = $1",
        )
        .bind(target)
        .bind(&w.from.avatar_image_source)
        .bind(&w.from.avatar_image_url)
        .bind(w.from.avatar_image_updated_at)
        .bind(&w.from.avatar_state)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }
    if let Some((name, sortable)) = &w.inferred_name {
        sqlx::query("UPDATE users SET name = $2, sortable_name = $3 WHERE id = $1")
            .bind(target).bind(name).bind(sortable).execute(&mut **tx).await?;
    }
    if let Some(p) = &w.target_preferences {
        sqlx::query("UPDATE users SET preferences = $2, updated_at = $3 WHERE id = $1")
            .bind(target)
            .bind(p)
            .bind(now)
            .execute(&mut **tx)
            .await?;
    }
    if let Some((new_uuid, new_lti)) = &w.move_lti {
        sqlx::query("UPDATE users SET lti_context_id = NULL, lti_id = $2, uuid = $3, updated_at = $4 WHERE id = $1")
            .bind(from)
            .bind(new_lti)
            .bind(new_uuid)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE users SET lti_context_id = $2, lti_id = $3, uuid = $4, updated_at = $5 WHERE id = $1")
            .bind(target)
            .bind(&w.from.lti_context_id)
            .bind(&w.from.lti_id)
            .bind(&w.from.uuid)
            .bind(now)
            .execute(&mut **tx)
            .await?;
    }
    // move_existing_past_lti_ids only moves nonconflicting contexts.
    if w.move_lti.is_none() {
        sqlx::query(
            "UPDATE user_past_lti_ids p SET user_id = $2
             WHERE p.user_id = $1 AND (
               NOT EXISTS (SELECT 1 FROM user_past_lti_ids WHERE user_id = $2)
               OR (EXISTS (SELECT 1 FROM user_past_lti_ids t WHERE t.user_id = $2 AND t.context_type = p.context_type)
                   AND NOT EXISTS (SELECT 1 FROM user_past_lti_ids t WHERE t.user_id = $2
                                   AND t.context_type = p.context_type AND t.context_id = p.context_id)))",
        ).bind(from).bind(target).execute(&mut **tx).await?;
    }
    // `populate_past_lti_ids` when the LTI ids can't move
    if let (Some(plan), None) = (&w.enrollments, &w.move_lti) {
        crate::users_merge_enrollments::write_past_lti_ids(&mut **tx, plan, target).await?;
    }
    if w.move_lti.is_none() {
        for (table, column, context) in [("group_memberships", "group_id", "Group"), ("account_users", "account_id", "Account")] {
            sqlx::query(&format!(
                "INSERT INTO user_past_lti_ids (user_id, context_id, context_type, user_uuid, user_lti_id, user_lti_context_id)
                 SELECT DISTINCT ON (m.{column}) $2, m.{column}, $3, u.uuid, u.lti_id, u.lti_context_id
                   FROM {table} m JOIN users u ON u.id = m.user_id
                  WHERE m.user_id = $1 AND NOT EXISTS (
                    SELECT 1 FROM user_past_lti_ids l WHERE l.user_id IN ($1, $2)
                    AND l.context_type = $3 AND l.context_id = m.{column}) ORDER BY m.{column}",
            )).bind(from).bind(target).bind(context).execute(&mut **tx).await?;
        }
    }
    // On the same shard serialized preference keys and values don't need
    // translating. A missing sub_key matches another missing sub_key.
    sqlx::query(
        "UPDATE user_preference_values t SET value = f.value FROM user_preference_values f
         WHERE f.user_id = $1 AND t.user_id = $2 AND t.key = f.key AND t.sub_key IS NOT DISTINCT FROM f.sub_key",
    ).bind(from).bind(target).execute(&mut **tx).await?;
    sqlx::query(
        "INSERT INTO user_preference_values (user_id, key, sub_key, value)
         SELECT $2, f.key, f.sub_key, f.value FROM user_preference_values f WHERE f.user_id = $1
         AND NOT EXISTS (SELECT 1 FROM user_preference_values t WHERE t.user_id = $2
                         AND t.key = f.key AND t.sub_key IS NOT DISTINCT FROM f.sub_key) ORDER BY f.id",
    ).bind(from).bind(target).execute(&mut **tx).await?;
    sqlx::query(
        "INSERT INTO favorites (user_id, context_type, context_id, root_account_id, created_at, updated_at)
         SELECT $2, f.context_type, f.context_id, COALESCE(c.root_account_id, g.root_account_id), $3, $3
         FROM favorites f
         LEFT JOIN courses c ON f.context_type = 'Course' AND f.context_id = c.id
         LEFT JOIN groups g ON f.context_type = 'Group' AND f.context_id = g.id
         WHERE f.user_id = $1 AND (c.id IS NOT NULL OR g.id IS NOT NULL)
         AND NOT EXISTS (SELECT 1 FROM favorites t WHERE t.user_id = $2
                         AND t.context_type = f.context_type AND t.context_id = f.context_id) ORDER BY f.id",
    ).bind(from).bind(target).bind(now).execute(&mut **tx).await?;
    // channels: after the target's last position, with its root account ids
    let cc_max: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT position FROM communication_channels WHERE user_id = $1 ORDER BY position DESC NULLS LAST, id DESC LIMIT 1) + 1, 0)::bigint",
    )
    .bind(target)
    .fetch_one(&mut **tx)
    .await?;
    merge_duplicate_channels(tx, md, from, target, now).await?;
    let ccs = add_records(tx, md, "CommunicationChannel", "communication_channels", from, "AND workflow_state <> 'retired'").await?;
    sqlx::query(
        // `root_account_ids='{?}'` sanitizes an empty list to `'{NULL}'`
        "UPDATE communication_channels SET user_id = $2, position = position + $3,
                root_account_ids = CASE WHEN cardinality($4::bigint[]) = 0 THEN ARRAY[NULL]::bigint[] ELSE $4 END, updated_at = $5
         WHERE id = ANY($1)",
    )
    .bind(&ccs)
    .bind(target)
    .bind(cc_max as i32)
    .bind(w.target.root_account_ids.clone().unwrap_or_default())
    .bind(now)
    .execute(&mut **tx)
    .await?;
    // Keep the more advanced progression for each conflicting module.
    sqlx::query(
        "DELETE FROM context_module_progressions WHERE id IN (
           SELECT (SELECT id FROM context_module_progressions p WHERE p.context_module_id = f.context_module_id
                   AND p.user_id IN ($1,$2) ORDER BY CASE workflow_state WHEN 'completed' THEN 0 WHEN 'started' THEN 1
                       WHEN 'unlocked' THEN 2 WHEN 'locked' THEN 3 END DESC LIMIT 1)
           FROM context_module_progressions f JOIN context_module_progressions t USING (context_module_id)
           WHERE f.user_id = $1 AND t.user_id = $2)",
    ).bind(from).bind(target).execute(&mut **tx).await?;
    let target_is_default = canvas_core::id::GlobalId(w.target.id).shard() == 0;
    if target_is_default {
        if let Some(plan) = &w.enrollments {
            crate::users_merge_enrollments::write_move(&mut **tx, md, plan, from, target, now).await?;
        }
        move_observees(tx, md, from, target, now).await?;
    }
    // logins: OSS `from_user.associated_shards` is `[Shard.default]`, so only
    // default-shard pseudonyms (`id < 10_000_000_000_000`) are moved.
    let all_ps: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, workflow_state FROM pseudonyms WHERE user_id = $1 AND id < 10000000000000 ORDER BY id",
    )
    .bind(w.from.id)
    .fetch_all(pool)
    .await?;
    let mut same_shard_ps = Vec::new();
    let mut foreign_ps = Vec::new();
    for (p_id, p_ws) in &all_ps {
        let stored_pid = crate::shards::relative_to(*p_id, login, active)?;
        sqlx::query(
            "INSERT INTO user_merge_data_records (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
             VALUES ($1, $2, $3, 'Pseudonym', $4)",
        )
        .bind(md)
        .bind(stored_pid)
        .bind(from)
        .bind(p_ws)
        .execute(&mut **tx)
        .await?;
        if target_is_default {
            same_shard_ps.push(stored_pid);
        } else {
            foreign_ps.push(*p_id);
        }
    }
    if !same_shard_ps.is_empty() {
        let ps_max: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(position), 0)::bigint FROM pseudonyms WHERE user_id = $1")
            .bind(target)
            .fetch_one(&mut **tx)
            .await?;
        sqlx::query("UPDATE pseudonyms SET user_id = $2, position = position + $3, updated_at = NOW() WHERE id = ANY($1)")
            .bind(&same_shard_ps)
            .bind(target)
            .bind(ps_max as i32)
            .execute(&mut **tx)
            .await?;
    }
    for &id in &w.override_students {
        crate::enrollments_store::soft_delete_override_student(tx, id, now).await?;
    }
    dependents::merge_submissions(tx, md, from, target).await?;
    let changed = move_participants(tx, &w.participants, target, now).await?;
    sqlx::query(
        "UPDATE discussion_topics SET updated_at = $2 WHERE id IN
         (SELECT discussion_topic_id FROM discussion_entries WHERE user_id = $1)",
    ).bind(from).bind(now).execute(&mut **tx).await?;
    dependents::merge_owners(tx, md, from, target, w.merger, w.request_id, now).await?;
    for (table, column, touch) in [
        ("discussion_entries", "user_id", false), ("discussion_topics", "user_id", true),
        ("access_tokens", "user_id", true), ("calendar_events", "user_id", false),
        ("asset_user_accesses", "user_id", false), ("group_memberships", "user_id", true),
        ("collaborations", "user_id", false), ("ignores", "user_id", false),
        ("submission_comments", "author_id", false),
        ("page_comments", "user_id", false), ("polling_polls", "user_id", false),
        ("user_services", "user_id", false), ("web_conference_participants", "user_id", false),
        ("web_conferences", "user_id", false), ("conversation_messages", "author_id", false),
    ] {
        // As in UserMerge, an ownership conflict rolls back just this model.
        let mut batch = sqlx::Acquire::begin(&mut **tx).await?;
        let set_time = if touch { ", updated_at = $3" } else { "" };
        let stmt = format!("UPDATE {table} SET {column} = $2{set_time} WHERE {column} = $1");
        let mut q = sqlx::query(&stmt).bind(from).bind(target);
        if touch {
            q = q.bind(now);
        }
        match q.execute(&mut *batch).await {
            Ok(_) => batch.commit().await?,
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => batch.rollback().await?,
            Err(e) => return Err(e),
        }
    }
    sqlx::query("UPDATE context_module_progressions SET user_id = $2, lock_version = COALESCE(lock_version, 0) + 1 WHERE user_id = $1")
        .bind(from).bind(target).execute(&mut **tx).await?;
    sqlx::query("UPDATE calendar_events SET context_id = $2, context_code = $3 WHERE context_type = 'User' AND context_id = $1")
        .bind(from).bind(target).bind(format!("user_{target}")).execute(&mut **tx).await?;
    let mut gained = if target_is_default {
        crate::courses_rows::sync_user_account_associations(tx, target, false, now).await?
    } else {
        0
    };
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1").bind(target).bind(now).execute(&mut **tx).await?;
    // `from_user.update!(merged_into_user:)` and `from_user.destroy`
    sqlx::query(
        "UPDATE users SET merged_into_user_id = $2, workflow_state = 'deleted', deleted_at = $3, updated_at = $3,
            preferences = CASE WHEN $4 THEN COALESCE(preferences, E'--- {}\\n') ELSE preferences END WHERE id = $1",
    )
    .bind(from)
    .bind(target)
    .bind(now)
    .bind(w.move_lti.is_some())
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE communication_channels SET workflow_state = 'retired', updated_at = $2 WHERE user_id = $1 AND workflow_state <> 'retired'")
        .bind(from)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    crate::accounts_ext_rows::remove_user_links(tx, from, now).await?;
    crate::users_destroy_rows::delete_gradebook_filters(tx, from).await?;
    if target_is_default {
        crate::courses_rows::sync_user_account_associations(tx, from, false, now).await?;
    }
    sqlx::query("UPDATE user_merge_data SET workflow_state = 'active', updated_at = $2 WHERE id = $1")
        .bind(md)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    let target_state: String = sqlx::query_scalar("SELECT workflow_state FROM users WHERE id = $1")
        .bind(target)
        .fetch_one(&mut **tx)
        .await?;
    let changed = scope.returned_slice(changed)?;
    scope.tx.commit().await?;
    for (ps_shard, ps_ids) in crate::shards::group_by_shard(&foreign_ps) {
        let mut ps_scope = crate::shards::WriteScope::for_shard(pool, ps_shard).await?;
        let ps_target = ps_scope.stored(w.target.id)?;
        let ps_max: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(position), 0)::bigint FROM pseudonyms WHERE user_id = $1")
            .bind(ps_target)
            .fetch_one(&mut *ps_scope.tx)
            .await?;
        sqlx::query("UPDATE pseudonyms SET user_id = $2, position = position + $3, updated_at = NOW() WHERE id = ANY($1)")
            .bind(ps_scope.stored_slice(&ps_ids)?)
            .bind(ps_target)
            .bind(ps_max as i32)
            .execute(&mut *ps_scope.tx)
            .await?;
        ps_scope.tx.commit().await?;
    }
    if canvas_core::id::GlobalId(w.target.id).shard() != 0 {
        gained += crate::courses_rows::sync_user_account_associations_on_shard(
            pool,
            0,
            w.target.id,
            &target_state,
            w.target_preferences.as_deref().or(w.target.preferences.as_deref()),
            false,
            now,
        )
        .await?;
        crate::courses_rows::sync_user_account_associations_on_shard(
            pool,
            0,
            w.from.id,
            "deleted",
            w.from.preferences.as_deref(),
            false,
            now,
        )
        .await?;
    }
    Ok((gained, changed))
}

#[derive(Clone, Debug, FromRow)]
pub struct MergeDataRow {
    pub id: i64,
    pub from_user_id: i64,
}

/// `UserMergeData.active.splitable.where(user_id:)`, newest first.
pub async fn splitable_merge_data(pool: &PgPool, user_id: i64, cutoff: NaiveDateTime) -> Result<Vec<MergeDataRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, from_user_id FROM user_merge_data
         WHERE user_id = $1 AND workflow_state NOT IN ('deleted', 'failed') AND created_at > $2
         ORDER BY created_at DESC",
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_all(pool)
    .await
}

pub async fn merge_items(pool: &PgPool, md: i64) -> Result<Vec<(i64, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT user_id, item_type, item FROM user_merge_data_items WHERE user_merge_data_id = $1 ORDER BY id")
        .bind(md)
        .fetch_all(pool)
        .await
}


pub struct SplitWrite<'a> {
    pub participants: Vec<ParticipantMove>,
    pub enrollment_states: Vec<(String, crate::users_merge_enrollments::Recalc)>,
    pub duplicate_channels: Vec<i64>,
    pub id_items: Vec<(&'static str, Vec<i64>)>,
    pub md: i64,
    pub source: i64,
    pub restored: i64,
    pub source_name: Option<&'a str>,
    pub source_preferences: Option<Option<String>>,
    pub restored_name: &'a str,
    pub restored_preferences: Option<&'a str>,
    /// `(source lti_id, source uuid, restored lti_id, restored uuid, restored lti_context_id)`.
    pub lti: Option<(String, String, Option<String>, Option<String>, Option<String>)>,
    pub now: NaiveDateTime,
}

/// The rows of `SplitUsers#split_users` for a merge of logins and channels.
/// Returns how many root account associations the restored user gained.
pub async fn perform_split(pool: &PgPool, w: &SplitWrite<'_>) -> Result<(usize, Vec<i64>), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, w.source).await?;
    let (login, active) = (scope.login_shard(), scope.active_shard());
    let (source, restored, md, now) = (
        scope.stored(w.source)?,
        scope.stored(w.restored)?,
        scope.stored(w.md)?,
        w.now,
    );
    let tx = &mut scope.tx;
    if w.source_name.is_some() || w.source_preferences.is_some() {
        sqlx::query(
            "UPDATE users SET name = COALESCE($2, name), preferences = CASE WHEN $3 THEN $4 ELSE preferences END, updated_at = $5
             WHERE id = $1",
        )
        .bind(source)
        .bind(w.source_name)
        .bind(w.source_preferences.is_some())
        .bind(w.source_preferences.clone().flatten())
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query(
        "UPDATE users SET name = $2, preferences = COALESCE($3, preferences), workflow_state = 'registered', updated_at = $4
         WHERE id = $1",
    )
    .bind(restored)
    .bind(w.restored_name)
    .bind(w.restored_preferences)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let ps_raw: Vec<i64> = sqlx::query_scalar(
        "SELECT context_id FROM user_merge_data_records WHERE user_merge_data_id = $1 AND context_type = 'Pseudonym' ORDER BY id",
    )
    .bind(md)
    .fetch_all(&mut **tx)
    .await?;
    let ps_global: Vec<i64> = ps_raw
        .iter()
        .map(|&v| crate::shards::relative_to(v, active, login))
        .collect::<Result<_, _>>()?;
    let source_shard = canvas_core::id::GlobalId(w.source).shard();
    let mut ps = Vec::new();
    let mut foreign_ps = Vec::new();
    for (&raw_id, &glob_id) in ps_raw.iter().zip(ps_global.iter()) {
        if canvas_core::id::GlobalId(glob_id).shard() == source_shard {
            ps.push(raw_id);
        } else {
            foreign_ps.push(glob_id);
        }
    }
    if !ps.is_empty() {
        sqlx::query("UPDATE pseudonyms SET user_id = $2, updated_at = $3 WHERE id = ANY($1)")
            .bind(&ps)
            .bind(restored)
            .bind(now)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query(
        "DELETE FROM user_past_lti_ids WHERE user_id = $1 AND user_lti_id =
         (SELECT lti_id FROM users WHERE id = $2)",
    ).bind(source).bind(restored).execute(&mut **tx).await?;
    let changed = move_participants(tx, &w.participants, restored, now).await?;
    for &(ty, table, column) in ID_ITEMS {
        if ty == "conversation_ids" { continue; }
        if let Some((_, ids)) = w.id_items.iter().find(|(item, _)| *item == ty) {
            sqlx::query(&format!("UPDATE {table} SET {column} = $2 WHERE id = ANY($1)"))
                .bind(ids).bind(restored).execute(&mut **tx).await?;
        }
    }
    if let Some((s_lti, s_uuid, r_lti, r_uuid, r_ctx)) = &w.lti {
        // `move_lti_ids_to(restored)`, then the source's own ids back
        sqlx::query("UPDATE users SET lti_context_id = NULL, lti_id = NULL, uuid = $2 WHERE id = $1")
            .bind(source)
            .bind(format!("split-{source}"))
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE users SET lti_context_id = $2, lti_id = $3, uuid = $4, updated_at = $5 WHERE id = $1")
            .bind(restored)
            .bind(r_ctx)
            .bind(r_lti)
            .bind(r_uuid)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE users SET lti_id = $2, uuid = $3, updated_at = $4 WHERE id = $1")
            .bind(source)
            .bind(s_lti)
            .bind(s_uuid)
            .bind(now)
            .execute(&mut **tx)
            .await?;
    }
    // `fix_communication_channels`
    for &id in &w.duplicate_channels {
        destroy_duplicate_channel(tx, id, restored).await?;
    }
    let cc_max: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT position FROM communication_channels WHERE user_id = $1 ORDER BY position DESC NULLS LAST, id DESC LIMIT 1) + 1, 0)::bigint",
    )
    .bind(restored)
    .fetch_one(&mut **tx)
    .await?;
    let restored_roots: Vec<i64> = sqlx::query_scalar("SELECT COALESCE(root_account_ids, '{}') FROM users WHERE id = $1")
        .bind(restored)
        .fetch_one(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE communication_channels SET user_id = $3, position = position + $4,
                root_account_ids = CASE WHEN cardinality($5::bigint[]) = 0 THEN ARRAY[NULL]::bigint[] ELSE $5 END
         WHERE user_id = $2 AND id IN (SELECT context_id FROM user_merge_data_records
                                       WHERE user_merge_data_id = $1 AND context_type = 'CommunicationChannel' AND previous_user_id = $3)",
    )
    .bind(md)
    .bind(source)
    .bind(restored)
    .bind(cc_max as i32)
    .bind(&restored_roots)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE communication_channels c SET workflow_state = r.previous_workflow_state
         FROM user_merge_data_records r
         WHERE r.user_merge_data_id = $1 AND r.context_type = 'CommunicationChannel' AND r.context_id = c.id
           AND r.previous_workflow_state IS NOT NULL AND r.previous_workflow_state <> 'non existent'",
    )
    .bind(md)
    .execute(&mut **tx)
    .await?;
    // SplitUsers#move_user_observers reactivates links between the
    // two accounts. Restoring either foreign key uses update_all.
    sqlx::query(
        "UPDATE user_observers SET workflow_state = 'active', updated_at = $3
         WHERE user_id IN ($1, $2) AND observer_id IN ($1, $2) AND workflow_state <> 'active'",
    ).bind(source).bind(restored).bind(now).execute(&mut **tx).await?;
    sqlx::query(
        "UPDATE user_observers o SET
           user_id = CASE WHEN o.user_id = $2 THEN $3 ELSE o.user_id END,
           observer_id = CASE WHEN o.observer_id = $2 THEN $3 ELSE o.observer_id END
         FROM user_merge_data_records r
         WHERE r.user_merge_data_id = $1 AND r.context_type IN ('UserObservationLink','UserObserver')
           AND r.previous_user_id = $3 AND r.context_id = o.id
           AND NOT (o.user_id IN ($2,$3) AND o.observer_id IN ($2,$3))",
    ).bind(md).bind(source).bind(restored).execute(&mut **tx).await?;
    sqlx::query(
        "DELETE FROM user_observers o USING user_merge_data_records r
         WHERE r.user_merge_data_id = $1 AND r.context_type = 'UserObservationLink'
           AND r.previous_workflow_state = 'non_existent' AND r.previous_user_id = $2
           AND r.context_id = o.id AND $2 IN (o.user_id, o.observer_id)",
    ).bind(md).bind(source).execute(&mut **tx).await?;
    dependents::restore(tx, md, source, restored, now).await?;
    crate::users_merge_enrollments::split(tx, md, source, restored, &ps, now).await?;
    sqlx::query(
        "UPDATE user_observers o SET workflow_state = r.previous_workflow_state, updated_at = $2
         FROM user_merge_data_records r WHERE r.user_merge_data_id = $1 AND r.context_id = o.id
           AND r.context_type IN ('UserObservationLink', 'UserObserver') AND r.previous_workflow_state <> 'non_existent'
           AND o.workflow_state <> r.previous_workflow_state",
    ).bind(md).bind(now).execute(&mut **tx).await?;
    for (workflow, state) in &w.enrollment_states {
        use crate::enrollments_store as es;
        let old: (i64, i64, String) = sqlx::query_as("SELECT course_id, user_id, workflow_state FROM enrollments WHERE id = $1")
            .bind(state.enrollment_id).fetch_one(&mut **tx).await?;
        es::update_enrollment_workflow_state(tx, state.enrollment_id, workflow, None, now).await?;
        if old.2 == "deleted" && workflow != "deleted" {
            es::restore_submissions_and_scores(tx, old.0, old.1, state.enrollment_id).await?;
        }
        es::upsert_enrollment_state(
            tx, state.enrollment_id, state.root_account_id, &state.state,
            state.started_at, state.valid_until, state.restricted, now,
        ).await?;
    }
    let mut gained = crate::courses_rows::sync_user_account_associations(tx, restored, false, now).await?;
    crate::courses_rows::sync_user_account_associations(tx, source, false, now).await?;
    let source_state: (String, Option<String>) =
        sqlx::query_as("SELECT workflow_state, preferences FROM users WHERE id = $1")
            .bind(source)
            .fetch_one(&mut **tx)
            .await?;
    let restored_prefs: Option<String> =
        sqlx::query_scalar("SELECT preferences FROM users WHERE id = $1")
            .bind(restored)
            .fetch_one(&mut **tx)
            .await?;
    sqlx::query("UPDATE user_merge_data SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(md)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id IN ($1, $3)")
        .bind(restored)
        .bind(now)
        .bind(source)
        .execute(&mut **tx)
        .await?;
    let changed = scope.returned_slice(changed)?;
    scope.tx.commit().await?;
    for (ps_shard, ps_ids) in crate::shards::group_by_shard(&foreign_ps) {
        let mut ps_scope = crate::shards::WriteScope::for_shard(pool, ps_shard).await?;
        sqlx::query("UPDATE pseudonyms SET user_id = $2, updated_at = $3 WHERE id = ANY($1)")
            .bind(ps_scope.stored_slice(&ps_ids)?)
            .bind(ps_scope.stored(w.restored)?)
            .bind(now)
            .execute(&mut *ps_scope.tx)
            .await?;
        ps_scope.tx.commit().await?;
    }
    if source_shard != 0 {
        gained += crate::courses_rows::sync_user_account_associations_on_shard(
            pool,
            0,
            w.restored,
            "registered",
            restored_prefs.as_deref(),
            false,
            now,
        )
        .await?;
        crate::courses_rows::sync_user_account_associations_on_shard(
            pool,
            0,
            w.source,
            &source_state.0,
            source_state.1.as_deref(),
            false,
            now,
        )
        .await?;
    }
    Ok((gained, changed))
}

/// `Course#grading_standard_or_default` for the global grades page: the
/// course's standard when `grading_standard_id` is set (id 0 or a missing
/// row is the default), else the first account in the chain with one,
/// unless the course is concluded. Return the failed Ruby operation for an invalid stored scheme.
pub async fn course_grading_standard_or_default(
    pool: &PgPool,
    e: &GlobalGradeEnrollmentRow,
    now: NaiveDateTime,
) -> Result<Result<crate::submissions_grading::GradingStandardData, &'static str>, sqlx::Error> {
    use crate::submissions_grading::GradingStandardData;
    let concluded = e.course_workflow_state == "completed"
        || if e.restrict_enrollments_to_course_dates.unwrap_or(false) {
            e.course_conclude_at.is_some_and(|c| c <= now)
        } else {
            e.term_end_at.is_some_and(|t| t <= now)
        };
    let course_gs: Option<Option<i64>> =
        sqlx::query_scalar("SELECT grading_standard_id FROM courses WHERE id = $1")
            .bind(e.course_id)
            .fetch_optional(pool)
            .await?;
    let gs_id = match course_gs.flatten() {
        Some(id) => Some(id),
        None if concluded => None,
        None => {
            sqlx::query_scalar(
                "WITH RECURSIVE chain(id, parent, gs, depth) AS (
                   SELECT id, parent_account_id, grading_standard_id, 0 FROM accounts WHERE id = $1
                   UNION ALL
                   SELECT a.id, a.parent_account_id, a.grading_standard_id, c.depth + 1
                   FROM accounts a JOIN chain c ON a.id = c.parent WHERE c.depth < 50
                 )
                 SELECT gs FROM chain WHERE gs IS NOT NULL ORDER BY depth LIMIT 1",
            )
            .bind(e.course_account_id)
            .fetch_optional(pool)
            .await?
        }
    };
    let row: Option<(Option<String>, Option<i32>, bool, f64)> = match gs_id {
        Some(id) => {
            sqlx::query_as(
                "SELECT data, version, COALESCE(points_based, FALSE),
                        COALESCE(scaling_factor::float8, 1.0)
                 FROM grading_standards WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
        }
        None => None,
    };
    Ok(match row {
        Some((data, version, points_based, sf)) => {
            GradingStandardData::from_yaml(data.as_deref(), version, points_based, sf)
                .ok_or(if data.as_deref().is_none_or(|s| s.trim().is_empty() || s.trim() == "---") {
                    "sort_by"
                } else {
                    "[]"
                })
        }
        None => Ok(GradingStandardData::default_scheme()),
    })
}

/// Whether a `plugin_settings` row exists for `name` (a configured plugin).
pub async fn plugin_setting_exists(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM plugin_settings WHERE name = $1)")
        .bind(name)
        .fetch_one(pool)
        .await
}

/// Whether `User#email_channel` would find one: an unretired email channel.
pub async fn has_unretired_email_channel(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM communication_channels
                        WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `values` in `Canvas::ICU` order for English (ICU root, numeric), via the
/// `public."und-u-kn-true"` collation Canvas installs.
pub async fn icu_order(pool: &PgPool, values: &[String]) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(r#"SELECT v FROM unnest($1::text[]) AS v ORDER BY v COLLATE public."und-u-kn-true""#)
        .bind(values)
        .fetch_all(pool)
        .await
}

/// Root accounts of the active observation links `destroy` will delete
/// (`for_root_accounts` also matches a NULL root account).
pub async fn observation_link_roots(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    root_account_ids: Option<&[i64]>,
) -> Result<Vec<Option<i64>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT root_account_id FROM user_observers
         WHERE observer_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
           AND ($3::bigint[] IS NULL OR root_account_id = ANY($3) OR root_account_id IS NULL)
         ORDER BY id",
    )
    .bind(observer_id)
    .bind(student_id)
    .bind(root_account_ids)
    .fetch_all(pool)
    .await
}

/// `observer.observer_enrollments.where(associated_user_id: student)` in the
/// given root accounts, not yet deleted: (id, root_account_id).
pub async fn linked_observer_enrollments(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    root_account_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_account_id FROM enrollments
         WHERE user_id = $1 AND type = 'ObserverEnrollment' AND associated_user_id = $2
           AND workflow_state <> 'deleted' AND root_account_id = ANY($3)
         ORDER BY id",
    )
    .bind(observer_id)
    .bind(student_id)
    .bind(root_account_ids)
    .fetch_all(pool)
    .await
}

/// `User#adminable_accounts`: active accounts with an active account_user
/// for the user, by id.
pub async fn adminable_accounts(pool: &PgPool, user_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.name FROM accounts a
         WHERE a.workflow_state = 'active'
           AND a.id IN (SELECT account_id FROM account_users WHERE user_id = $1 AND workflow_state = 'active')
         ORDER BY a.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Account.root_accounts.active.non_shadow`: (id, name, settings YAML), in Rails' SQL heap order.
pub async fn active_root_accounts(pool: &PgPool) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, settings FROM accounts
         WHERE root_account_id = 0 AND id <> 0 AND workflow_state <> 'deleted'
           AND id >= 0 AND id < 10000000000000",
    )
    .persistent(false)
    .fetch_all(pool)
    .await
}

/// `StudentEnrollment.active.where(user_id:, course_id:)` rows, in the shape
/// of the grades page's enrollments (`GradesPresenter#observed_enrollments`).
pub async fn active_student_enrollments_in_course(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Vec<GlobalGradeEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.course_id, e.user_id, e.type, e.associated_user_id, e.workflow_state,
                e.start_at, e.end_at,
                c.name AS course_name, c.workflow_state AS course_workflow_state,
                c.settings AS course_settings, c.account_id AS course_account_id,
                c.root_account_id AS course_root_account_id,
                c.start_at AS course_start_at, c.conclude_at AS course_conclude_at,
                c.restrict_enrollments_to_course_dates,
                c.enrollment_term_id AS term_id,
                et.start_at AS term_start_at, et.end_at AS term_end_at,
                s.current_score, s.override_score
         FROM enrollments e
         INNER JOIN courses c ON c.id = e.course_id
         LEFT JOIN enrollment_terms et ON et.id = c.enrollment_term_id
         LEFT JOIN scores s
           ON s.enrollment_id = e.id AND s.course_score = true AND s.workflow_state = 'active'
         WHERE e.user_id = $1 AND e.course_id = $2
           AND e.type = 'StudentEnrollment' AND e.workflow_state <> 'deleted'
         ORDER BY e.id",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `context_user_name_display` inputs: the short name (or name) and the
/// stored pronouns.
pub async fn context_user_name(pool: &PgPool, user_id: i64) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    let row: Option<(Option<String>, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT short_name, name, pronouns FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(short, name, pronouns)| (short.or(name).unwrap_or_default(), pronouns)))
}

/// A student enrollment `UserObservationLink#create_linked_enrollments`
/// mirrors for the observer, with the dates that decide its state.
#[derive(Clone, Debug, FromRow)]
pub struct LinkableEnrollment {
    pub id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub sis_batch_id: Option<i64>,
}

/// `student.student_enrollments.all_active_or_pending` in the root accounts,
/// by course id.
pub async fn linkable_student_enrollments(
    pool: &PgPool,
    student_id: i64,
    root_account_ids: &[i64],
) -> Result<Vec<LinkableEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.course_id, e.course_section_id, e.root_account_id, e.workflow_state,
                e.start_at, e.end_at, e.sis_batch_id
         FROM enrollments e
         WHERE e.user_id = $1 AND e.type = 'StudentEnrollment'
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted')
           AND e.root_account_id = ANY($2)
         ORDER BY e.course_id",
    )
    .bind(student_id)
    .bind(root_account_ids)
    .fetch_all(pool)
    .await
}

/// `linked_enrollment_for(observer)`: the observer's enrollment for the
/// student in the section, any state.
pub async fn observer_enrollment_in_section(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
    section_id: i64,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM enrollments
         WHERE user_id = $1 AND type = 'ObserverEnrollment' AND associated_user_id = $2
           AND course_section_id = $3
         ORDER BY id LIMIT 1",
    )
    .bind(observer_id)
    .bind(student_id)
    .bind(section_id)
    .fetch_optional(pool)
    .await
}

/// `Enrollment#update_from` preserves observer-specific fields. Only a
/// previously SIS-managed row copies the student's batch.
pub async fn restore_observer_enrollment(
    conn: &mut sqlx::PgConnection,
    id: i64,
    e: &LinkableEnrollment,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE enrollments
         SET course_id = $2, course_section_id = $3, root_account_id = $4, workflow_state = $5,
             start_at = $6, end_at = $7, sis_batch_id = CASE WHEN sis_batch_id IS NOT NULL THEN $8 END,
             stuck_sis_fields = CASE WHEN start_at IS DISTINCT FROM $6 OR end_at IS DISTINCT FROM $7 THEN
                 array_to_string(ARRAY(
                     SELECT DISTINCT f COLLATE \"C\" FROM unnest(string_to_array(COALESCE(stuck_sis_fields, ''), ',') || ARRAY[
                         CASE WHEN end_at IS DISTINCT FROM $7 THEN 'end_at' END,
                         CASE WHEN start_at IS DISTINCT FROM $6 THEN 'start_at' END
                     ]) f WHERE f <> '' ORDER BY 1
                 ), ',') ELSE stuck_sis_fields END,
             updated_at = $9 WHERE id = $1",
    )
    .bind(id)
    .bind(e.course_id)
    .bind(e.course_section_id)
    .bind(e.root_account_id)
    .bind(state)
    .bind(e.start_at)
    .bind(e.end_at)
    .bind(e.sis_batch_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// `users#invite_users`' existing-user check: active logins in the root
/// whose user has a non-retired email channel matching `LOWER(path)`:
/// (path, user_id, uuid, account_id, user name, account name).
pub async fn invite_existing_rows(
    pool: &PgPool,
    root_id: i64,
    email_lower: &str,
) -> Result<Vec<(String, i64, Option<String>, i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT cc.path, p.user_id, u.uuid, p.account_id, u.name, a.name
         FROM pseudonyms p
         JOIN users u ON u.id = p.user_id
         JOIN communication_channels cc ON cc.user_id = u.id
         JOIN accounts a ON a.id = p.account_id
         WHERE p.workflow_state <> 'deleted' AND p.account_id = $1
           AND cc.path_type = 'email' AND LOWER(cc.path) = $2 AND cc.workflow_state <> 'retired'",
    )
    .bind(root_id)
    .bind(email_lower)
    .fetch_all(pool)
    .await
}

/// The same scope with an unconfirmed matching channel (retired included).
pub async fn invite_unconfirmed_exists(pool: &PgPool, root_id: i64, email_lower: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms p
                        JOIN communication_channels cc ON cc.user_id = p.user_id
                        WHERE p.workflow_state <> 'deleted' AND p.account_id = $1
                          AND cc.path_type = 'email' AND LOWER(cc.path) = $2
                          AND cc.workflow_state = 'unconfirmed')",
    )
    .bind(root_id)
    .bind(email_lower)
    .fetch_one(pool)
    .await
}

/// A user's uuid.
pub async fn user_uuid(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT uuid FROM users WHERE id = $1").bind(user_id).fetch_optional(pool).await.map(Option::flatten)
}

/// `@domain_root_account.pseudonym_users.find(user_id)` check (`users#expire_mobile_sessions`).
pub async fn user_has_pseudonym_in_account(pool: &PgPool, root_account_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms WHERE account_id = $1 AND user_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(root_account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// BookmarkService credentials are encrypted with the Canvas user service key.
pub async fn bookmark_credentials(
    pool: &PgPool, user_id: i64, service: &str,
) -> Result<Option<(Option<String>, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT service_user_name, crypted_password, password_salt FROM user_services
         WHERE user_id = $1 AND type = 'BookmarkService' AND service = $2 ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .bind(service)
    .fetch_optional(pool)
    .await
}

pub struct ServiceRegistration<'a> {
    pub service: &'static str,
    pub protocol: &'static str,
    pub domain: &'static str,
    pub kind: &'static str,
    pub external_id: &'a str,
    pub name: &'a str,
    pub token: Option<&'a str>,
    pub secret: Option<&'a str>,
    pub password: Option<(String, String)>,
}

/// UserService.register, including assert_relations and the after-commit
/// touch. Return only the attributes allowed by serialization_excludes.
pub async fn register_service(
    pool: &PgPool, user: i64, s: ServiceRegistration<'_>, now: NaiveDateTime,
) -> Result<String, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user).await?;
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM user_services WHERE user_id=$1 AND service=$2 AND protocol=$3 ORDER BY id LIMIT 1",
    ).bind(scope.stored(user)?).bind(s.service).bind(s.protocol).fetch_optional(&mut *scope.tx).await?;
    let (password, salt) = s.password.unzip();
    let id = match existing {
        Some(id) => {
            sqlx::query(
                "UPDATE user_services SET service_domain=$2, service_user_id=$3, service_user_name=$4,
                   type=$5, token=$6, secret=$7, crypted_password=COALESCE($8,crypted_password),
                   password_salt=COALESCE($9,password_salt), refresh_at=COALESCE(refresh_at,$10), updated_at=$10
                 WHERE id=$1",
            ).bind(id).bind(s.domain).bind(s.external_id).bind(s.name).bind(s.kind)
                .bind(s.token).bind(s.secret).bind(password).bind(salt).bind(now).execute(&mut *scope.tx).await?;
            id
        }
        None => sqlx::query_scalar(
            "INSERT INTO user_services (user_id,service,protocol,service_domain,service_user_id,
               service_user_name,type,token,secret,crypted_password,password_salt,workflow_state,refresh_at,created_at,updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'active',$12,$12,$12) RETURNING id",
        ).bind(scope.stored(user)?).bind(s.service).bind(s.protocol).bind(s.domain).bind(s.external_id).bind(s.name)
            .bind(s.kind).bind(s.token).bind(s.secret).bind(password).bind(salt).bind(now).fetch_one(&mut *scope.tx).await?,
    };
    sqlx::query("DELETE FROM user_services WHERE user_id=$1 AND service=$2 AND id<>$3")
        .bind(scope.stored(user)?).bind(s.service).bind(id).execute(&mut *scope.tx).await?;
    let ret_id = scope.returned(id)?;
    let attrs = sqlx::query_scalar(
        r#"SELECT row_to_json(v)::text FROM (
             SELECT $2::bigint AS id, $3::bigint AS user_id, protocol,service,to_char(created_at,'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS created_at,
               to_char(updated_at,'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS updated_at,service_user_url,service_user_id,
               service_user_name,service_domain,workflow_state,last_result_id,
               to_char(refresh_at,'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS refresh_at,visible
             FROM user_services WHERE id=$1
           ) v"#,
    ).bind(id).bind(ret_id).bind(user).fetch_one(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    touch_user(pool, user, now).await?;
    Ok(attrs)
}

/// `AccountNotification.find(id)` existence check (`users#close_notification`).
pub async fn account_notification_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account_notifications WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

/// `@current_user.email_channel.try(:id)` (`profile#toggle_disable_inbox`).
pub async fn user_active_email_channel_id(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM communication_channels \
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state IN ('active', 'unconfirmed') \
         ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

// --- Wave 16 Batch 2 (users_rows.rs) ---
// Note: account_notification_exists already exists in users_rows.rs!

pub async fn delete_user_service_for_user(
    pool: &PgPool,
    user_id: i64,
    service_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query_scalar(
        "DELETE FROM user_services WHERE id = $1 AND user_id = $2 RETURNING service",
    )
    .bind(scope.stored(service_id)?)
    .bind(scope.stored(user_id)?)
    .fetch_optional(&mut *scope.tx)
    .await

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserCommChannelIdRow {
    pub id: i64,
}

pub async fn find_communication_channel_by_id(
    pool: &PgPool,
    user_id: i64,
    channel_id: i64,
) -> Result<Option<UserCommChannelIdRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id FROM communication_channels
         WHERE id = $1 AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(channel_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn list_splitable_merge_from_user_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT from_user_id FROM user_merge_data
         WHERE user_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}


/// One page of `user_graded_submissions`' leaf collection
/// (`Plannable::Bookmarker.new(Submission, true, :graded_at, :id)`): up to
/// `limit` `(id, assignment_id, course_id, graded_at)` rows in
/// `graded_at IS NULL, graded_at DESC, id DESC` order, after `after`
/// (`(graded_at text, id)`, compared the way the bookmarker's SQL does).
pub async fn user_graded_submissions_page(
    pool: &PgPool,
    user_id: i64,
    only_current_enrollments: bool,
    only_published_assignments: bool,
    after: Option<(Option<&str>, i64)>,
    limit: i64,
) -> Result<Vec<(i64, i64, i64, Option<NaiveDateTime>)>, sqlx::Error> {
    let mut sql = String::from(
        "SELECT DISTINCT s.id, s.assignment_id, a.context_id, s.graded_at
         FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id
         WHERE s.user_id = $1
           AND ((s.score IS NOT NULL AND s.workflow_state = 'graded') OR s.excused = true)",
    );
    if only_published_assignments {
        sql.push_str(" AND a.workflow_state = 'published'");
    }
    if only_current_enrollments {
        sql.push_str(
            " AND EXISTS(
                SELECT 1 FROM enrollments e
                WHERE e.course_id = a.context_id AND e.user_id = $1
                  AND e.type = 'StudentEnrollment'
                  AND e.workflow_state IN ('active', 'invited', 'creation_pending')
              )",
        );
    }
    match after {
        // `graded_at < ?` (with NULLs, which sort last) or a tie on `id < ?`
        Some((Some(_), _)) => sql.push_str(
            " AND ((s.graded_at < $3::timestamp OR s.graded_at IS NULL)
                   OR s.graded_at = $3::timestamp AND s.id < $4)",
        ),
        // a nil `graded_at` with `<` becomes `IS NOT NULL` in `column_comparison`
        Some((None, _)) => sql.push_str(" AND ($3::text IS NULL AND (s.graded_at IS NOT NULL OR s.graded_at IS NULL AND s.id < $4))"),
        None => {}
    }
    // `graded_at IS NULL, graded_at DESC`, spelled so DISTINCT accepts it
    sql.push_str(" ORDER BY s.graded_at DESC NULLS LAST, s.id DESC LIMIT $2");
    let q = sqlx::query_as(&sql).bind(user_id).bind(limit);
    let q = match after {
        Some((Some(t), id)) => q.bind(t).bind(id),
        // $3 unused: bind a NULL so $4 keeps its number
        Some((None, id)) => q.bind(None::<String>).bind(id),
        None => q,
    };
    q.fetch_all(pool).await
}


/// `user.messages.find(id)`.
pub async fn user_message(pool: &PgPool, user_id: i64, id: i64) -> Result<Option<UserMessageRow>, sqlx::Error> {
    sqlx::query_as("SELECT messages.* FROM messages WHERE user_id = $1 AND id = $2 LIMIT 1")
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Shard.current.id` for this database: the default `switchman_shards`
/// row's id, or `None` for Switchman's `DefaultShard` (id `"default"`).
pub async fn default_shard_id(pool: &PgPool) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(r#"SELECT id FROM public.switchman_shards WHERE "default" ORDER BY id LIMIT 1"#)
        .fetch_optional(pool)
        .await
}

/// `CanvasCareer::UserExperience.where(user:, root_account:).first`: its id
/// and `workflow_state`.
pub async fn career_experience_first(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM canvas_career_user_experiences
         WHERE user_id = $1 AND root_account_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

/// `UserExperience.active.find_by(user:, root_account:)`'s id.
pub async fn career_experience_active(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM canvas_career_user_experiences
         WHERE user_id = $1 AND root_account_id = $2 AND workflow_state = 'active' LIMIT 1",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

/// A new active `UserExperience`.
pub async fn career_experience_create(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO canvas_career_user_experiences (user_id, root_account_id, workflow_state, created_at, updated_at)
         VALUES ($1, $2, 'active', $3, $3)",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `destroy` / `undestroy`: the soft-delete state and `updated_at`.
pub async fn career_experience_set_state(
    pool: &PgPool,
    id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE canvas_career_user_experiences SET workflow_state = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(state)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `OAuthRequest.where(token:, service:).first` for `users#oauth_success`.
#[derive(Clone, Debug, FromRow)]
pub struct OAuthRequestRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub return_url: Option<String>,
    pub original_host_with_port: Option<String>,
}

pub async fn find_oauth_request(
    pool: &PgPool,
    token: &str,
    service: Option<&str>,
) -> Result<Option<OAuthRequestRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, return_url, original_host_with_port
         FROM oauth_requests
         WHERE token = $1 AND service IS NOT DISTINCT FROM $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(token)
    .bind(service)
    .fetch_optional(pool)
    .await
}

/// `CanvasCareer::ExperienceResolver` queries for a user on a domain root account.
#[derive(Clone, Debug, Default)]
pub struct CareerResolverData {
    pub enrollment_horizon_flags: Vec<bool>,
    pub career_enrollment_roles: Vec<String>,
    pub account_user_account_ids: Vec<i64>,
    pub account_chains: Vec<(i64, Vec<i64>)>,
    pub has_active_experience: bool,
}

pub async fn career_resolver_data(
    pool: &PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<CareerResolverData, sqlx::Error> {
    let enrollment_horizon_flags: Vec<bool> = sqlx::query_scalar(
        "SELECT DISTINCT c.horizon_course
         FROM courses c
         WHERE c.workflow_state <> 'deleted'
           AND c.id IN (
             SELECT e.course_id
             FROM enrollments e
             JOIN enrollment_states es ON es.enrollment_id = e.id
             WHERE e.user_id = $1
               AND es.restricted_access = false
               AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
           )",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let career_enrollment_roles: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT e.type
         FROM enrollments e
         JOIN enrollment_states es ON es.enrollment_id = e.id
         JOIN courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND es.restricted_access = false
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
           AND c.workflow_state <> 'deleted'
           AND c.horizon_course = true",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let account_user_account_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT account_id FROM account_users WHERE user_id = $1 AND workflow_state = 'active'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let mut account_chains = Vec::with_capacity(account_user_account_ids.len());
    if !account_user_account_ids.is_empty() {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "WITH RECURSIVE chain(orig_id, id, parent_id) AS (
               SELECT a.id, a.id, a.parent_account_id
               FROM accounts a
               WHERE a.id = ANY($1)
               UNION ALL
               SELECT c.orig_id, p.id, p.parent_account_id
               FROM chain c
               JOIN accounts p ON p.id = c.parent_id
               WHERE c.parent_id IS NOT NULL
             )
             SELECT orig_id, id FROM chain",
        )
        .bind(&account_user_account_ids)
        .fetch_all(pool)
        .await?;
        for &aid in &account_user_account_ids {
            let ids: Vec<i64> = rows.iter().filter(|(o, _)| *o == aid).map(|(_, id)| *id).collect();
            account_chains.push((aid, ids));
        }
    }

    let has_active_experience = career_experience_active(pool, user_id, root_account_id)
        .await?
        .is_some();

    Ok(CareerResolverData {
        enrollment_horizon_flags,
        career_enrollment_roles,
        account_user_account_ids,
        account_chains,
        has_active_experience,
    })
}

pub mod incoming;
