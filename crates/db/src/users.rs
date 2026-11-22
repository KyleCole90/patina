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
