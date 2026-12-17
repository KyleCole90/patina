use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub last_logged_out: Option<NaiveDateTime>,
}

impl User {
    /// `User#unavailable?`
    pub fn unavailable(&self) -> bool {
        self.workflow_state == "deleted"
    }
}

pub async fn find(pool: &PgPool, id: i64) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, last_logged_out FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `AuthenticationMethods::InstAccessToken.find_user_by_uuid_prefer_local`:
/// `User.active.where(uuid:).order(:id).first`.
pub async fn find_active_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<User>, sqlx::Error> {
    find_active_by_uuid_on_shard(pool, uuid, 0).await
}

/// Shard projections expose foreign rows with global IDs. An unavailable
/// shard must never authenticate a local row with the same UUID.
pub async fn find_active_by_uuid_on_shard(pool: &PgPool, uuid: &str, shard: i64) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, last_logged_out FROM users
         WHERE workflow_state <> 'deleted' AND uuid = $1 AND id / $2 = $3
         ORDER BY id ASC LIMIT 1",
    )
    .bind(uuid)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .bind(shard)
    .fetch_optional(pool)
    .await
}

/// The columns the page layout reads (`js_env`, the global nav, the avatar).
#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct Profile {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub uuid: Option<String>,
    /// `serialize :preferences`: Psych YAML with symbol keys.
    pub preferences: Option<String>,
    pub avatar_image_url: Option<String>,
    pub pronouns: Option<String>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
    pub time_zone: Option<String>,
    pub features_used: Option<String>,
    pub created_at: NaiveDateTime,
}

impl Profile {
    /// `User#short_name`: `short_name`, else `name`.
    pub fn short_name(&self) -> &str {
        self.short_name
            .as_deref()
            .or(self.name.as_deref())
            .unwrap_or_default()
    }
}

pub async fn profile(pool: &PgPool, id: i64) -> Result<Option<Profile>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, uuid, preferences, avatar_image_url, pronouns, locale,
                browser_locale, time_zone, features_used, created_at
         FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `User#email`: the path of the first unretired email channel by position.
pub async fn email(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT path FROM public.communication_channels
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired'
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `User#pseudonym`: the first active login by position.
pub async fn first_login_account(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT account_id FROM public.pseudonyms
         WHERE user_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// The columns `User`'s `before_save` callbacks (`infer_defaults`,
/// `assign_uuid`) read and fill.
#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct SaveRow {
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub lti_id: Option<String>,
    pub uuid: Option<String>,
    pub reminder_time_for_due_dates: Option<i32>,
    pub reminder_time_for_grading: Option<i32>,
    pub initial_enrollment_type: Option<String>,
    pub stuck_sis_fields: Option<String>,
}

pub async fn save_row(pool: &PgPool, id: i64) -> Result<Option<SaveRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, short_name, sortable_name, lti_id, uuid, reminder_time_for_due_dates,
                reminder_time_for_grading, initial_enrollment_type, stuck_sis_fields
         FROM public.users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `user.update_attribute(:browser_locale, locale)`, with the columns
/// `before_save` left (`cols`).
pub async fn set_browser_locale(
    pool: &PgPool,
    id: i64,
    locale: &str,
    cols: &SaveRow,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // `serialize :preferences`: a NULL column loads as `{}`, which the save
    // writes back as YAML
    save_column(pool, id, "browser_locale = $2, preferences = COALESCE(preferences, E'--- {}\\n')", locale, cols, now, false).await
}

/// `user.save!` after a change to `preferences` (the YAML given), with the
/// columns `before_save` left (`cols`).
pub async fn set_preferences(pool: &PgPool, id: i64, yaml: &str, cols: &SaveRow, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    save_column(pool, id, "preferences = $2", yaml, cols, now, false).await
}

/// `User#uuid` calls update_attribute, including the normal before-save
/// defaults. A concurrent reader may already have assigned the UUID.
pub async fn assign_missing_uuid(pool: &PgPool, id: i64, cols: &SaveRow, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    save_column(pool, id, "preferences = COALESCE(preferences, $2)", "--- {}\n", cols, now, true).await
}

/// `User#save` setting `assign` (with `$2` bound to `value`) and the
/// `before_save` columns.
async fn save_column(pool: &PgPool, id: i64, assign: &str, value: &str, cols: &SaveRow, now: NaiveDateTime, only_missing_uuid: bool) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(&format!(
        "UPDATE users SET {assign}, updated_at = $3, name = $4, short_name = $5, sortable_name = $6,
                lti_id = $7, uuid = $8, reminder_time_for_due_dates = $9, reminder_time_for_grading = $10,
                initial_enrollment_type = $11, stuck_sis_fields = $12
         WHERE id = $1 AND (NOT $13 OR uuid IS NULL)"
    ))
    .bind(scope.stored(id)?)
    .bind(value)
    .bind(now)
    .bind(&cols.name)
    .bind(&cols.short_name)
    .bind(&cols.sortable_name)
    .bind(&cols.lti_id)
    .bind(&cols.uuid)
    .bind(cols.reminder_time_for_due_dates)
    .bind(cols.reminder_time_for_grading)
    .bind(&cols.initial_enrollment_type)
    .bind(&cols.stuck_sis_fields)
    .bind(only_missing_uuid)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Extra avatar columns read only when the root account's `avatars` service is on.
#[derive(Clone, Debug, FromRow, PartialEq, Eq)]
pub struct AvatarInfo {
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

pub async fn avatar_info(pool: &PgPool, id: i64) -> Result<Option<AvatarInfo>, sqlx::Error> {
    sqlx::query_as(
        "SELECT avatar_image_source, avatar_state FROM public.users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}
