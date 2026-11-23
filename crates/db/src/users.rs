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
