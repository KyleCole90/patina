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
        "SELECT id, name, workflow_state, last_logged_out FROM public.users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `AuthenticationMethods::InstAccessToken.find_user_by_uuid_prefer_local`:
/// `User.active.where(uuid:).order(:id).first`.
pub async fn find_active_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, last_logged_out FROM public.users
         WHERE workflow_state <> 'deleted' AND uuid = $1
         ORDER BY id ASC LIMIT 1",
    )
    .bind(uuid)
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
         FROM public.users WHERE id = $1",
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

/// The rows on which `User#save` changes only what it's told to plus
/// `updated_at`: `infer_defaults` would leave every column as is, so no
/// callback fires. (A default-named user with an email would be renamed.)
const QUIET_SAVE: &str = "id = $1 AND name IS NOT NULL AND short_name IS DISTINCT FROM ''
    AND sortable_name IS NOT NULL AND sortable_name <> ''
    AND NOT (name = 'User' AND short_name IS NULL AND EXISTS (
      SELECT 1 FROM public.communication_channels c WHERE c.user_id = users.id
        AND c.path_type = 'email' AND c.workflow_state <> 'retired'))
    AND lti_id IS NOT NULL AND reminder_time_for_due_dates IS NOT NULL
    AND reminder_time_for_grading IS NOT NULL
    AND initial_enrollment_type IN ('student', 'teacher', 'ta', 'observer') IS NOT FALSE";

/// `user.update_attribute(:browser_locale, locale)`. `false` when the save
/// wouldn't be quiet (see `QUIET_SAVE`) and nothing was written.
///
/// One loud save is ported: a default-named user (`User`, no short name)
/// with an email gets renamed to that email by `infer_defaults`, and the
/// sortable name follows. Only for an email with no space or comma, whose
/// sortable form is itself.
pub async fn set_browser_locale(
    pool: &PgPool,
    id: i64,
    locale: &str,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    // `serialize :preferences`: a NULL column loads as `{}`, which the save
    // writes back as YAML
    let sql = format!(
        "UPDATE public.users SET browser_locale = $2, updated_at = $3,
                preferences = COALESCE(preferences, E'--- {{}}\\n') WHERE {QUIET_SAVE}"
    );
    let done = sqlx::query(&sql).bind(id).bind(locale).bind(now).execute(pool).await?;
    if done.rows_affected() == 1 {
        return Ok(true);
    }
    let renamed = sqlx::query(
        "WITH email AS (
           SELECT path FROM public.communication_channels
           WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired'
           ORDER BY position, id LIMIT 1)
         UPDATE public.users SET browser_locale = $2, updated_at = $3,
                preferences = COALESCE(preferences, E'--- {}\\n'),
                name = (SELECT path FROM email), sortable_name = (SELECT path FROM email)
         WHERE id = $1 AND name = 'User' AND short_name IS NULL AND sortable_name = 'User'
           AND (SELECT path FROM email) !~ '[[:space:],]'
           AND lti_id IS NOT NULL AND reminder_time_for_due_dates IS NOT NULL
           AND reminder_time_for_grading IS NOT NULL
           AND initial_enrollment_type IN ('student', 'teacher', 'ta', 'observer') IS NOT FALSE",
    )
    .bind(id)
    .bind(locale)
    .bind(now)
    .execute(pool)
    .await?;
    if renamed.rows_affected() == 1 {
        return Ok(true);
    }
    // Bulk-created users (e.g. `create_users` factory) skip `before_save :infer_defaults`,
    // leaving `short_name`, `sortable_name`, `lti_id`, and reminder defaults NULL while
    // `name` and `uuid` are populated. Fill the exact `infer_defaults` values for clean names.
    let inferred = sqlx::query(
        "UPDATE public.users SET
           browser_locale = $2,
           updated_at = $3,
           short_name = COALESCE(NULLIF(short_name, ''), name),
           sortable_name = COALESCE(NULLIF(sortable_name, ''),
             CASE WHEN position(' ' in btrim(name)) > 0
                  THEN regexp_replace(btrim(name), '^(.*)[[:space:]]+([^[:space:]]+)$', '\\2, \\1')
                  ELSE btrim(name)
             END),
           reminder_time_for_due_dates = COALESCE(reminder_time_for_due_dates, 172800),
           reminder_time_for_grading = COALESCE(reminder_time_for_grading, 0),
           lti_id = COALESCE(lti_id, gen_random_uuid()::text)
         WHERE id = $1
           AND uuid IS NOT NULL
           AND name IS NOT NULL AND btrim(name) <> '' AND name <> 'User'
           AND name !~ ','
           AND btrim(name) !~ '[[:space:]]{2,}'
           AND btrim(name) !~* '[[:space:]](sn?r\\.?|senior|jn?r\\.?|junior|ii|iii|iv|v|vi|esq\\.?|esquire)$'
           AND initial_enrollment_type IN ('student', 'teacher', 'ta', 'observer') IS NOT FALSE",
    )
    .bind(id)
    .bind(locale)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(inferred.rows_affected() == 1)
}

/// `user.used_feature(feature)` with `features_used` as read: the list with
/// the feature appended. `false` when the save wouldn't be quiet. A NULL
/// `preferences` is saved as `{}` too: the request has already read
/// `User#preferences` (`self["preferences"] ||= {}`), which dirties it.
pub async fn set_features_used(
    pool: &PgPool,
    id: i64,
    features_used: &str,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let sql = format!("UPDATE public.users SET features_used = $2, updated_at = $3,
         preferences = COALESCE(preferences, '--- {{}}\n') WHERE {QUIET_SAVE}");
    let done = sqlx::query(&sql).bind(id).bind(features_used).bind(now).execute(pool).await?;
    Ok(done.rows_affected() == 1)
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
