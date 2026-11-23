//! The counters the page chrome polls (route group `chrome`):
//! `users.unread_conversations_count`, a user's unread received content
//! shares, and the two halves of `User#fake_student?`.

use sqlx::PgPool;

/// `users.unread_conversations_count`; `None` for a NULL column.
pub async fn unread_conversations(pool: &PgPool, user_id: i64) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar("SELECT unread_conversations_count FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// `user.received_content_shares.where(read_state: "unread").count`.
pub async fn unread_received_shares(pool: &PgPool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.content_shares
         WHERE type = 'ReceivedContentShare' AND user_id = $1 AND read_state = 'unread'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `users.preferences` (Psych YAML), and whether the user has a
/// `StudentViewEnrollment`: `fake_student?` needs the `:fake_student`
/// preference and the enrollment.
pub async fn fake_student_facts(
    pool: &PgPool,
    user_id: i64,
) -> Result<(Option<String>, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT preferences, EXISTS (SELECT 1 FROM public.enrollments
           WHERE user_id = u.id AND type = 'StudentViewEnrollment')
         FROM public.users u WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether `User#roles(root)` has `student`: an active student or student
/// view enrollment in the root account.
pub async fn student_in_root(pool: &PgPool, user_id: i64, root_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments
           WHERE user_id = $1 AND root_account_id = $2 AND workflow_state = 'active'
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment'))",
    )
    .bind(user_id)
    .bind(root_id)
    .fetch_one(pool)
    .await
}
