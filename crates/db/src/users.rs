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

/// The enrollment half of `User#fake_student?`. Rails also checks
/// `preferences[:fake_student]`, which only student view sets, alongside
/// this enrollment.
pub async fn is_fake_student(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE user_id = $1 AND type = 'StudentViewEnrollment')",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}
