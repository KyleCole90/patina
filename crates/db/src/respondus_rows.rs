//! Reads and the QTI import writes for the Respondus SOAP endpoint
//! (`gems/plugins/respondus_soap_endpoint`), in the SQL Rails issues.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// `AccessToken.not_deleted.where(crypted_token: hashes)
/// .order("workflow_state = 'active' DESC, workflow_state").first`, with
/// what `AccessToken#usable?` reads from its developer key.
#[derive(Debug, Clone, FromRow)]
pub struct SoapToken {
    pub id: i64,
    pub crypted_token: Option<String>,
    pub user_id: Option<i64>,
    pub workflow_state: String,
    pub expires_at: Option<NaiveDateTime>,
    pub permanent_expires_at: Option<NaiveDateTime>,
    pub last_used_at: Option<NaiveDateTime>,
    pub key_workflow_state: Option<String>,
    pub key_auto_expire_tokens: Option<bool>,
    pub key_test_cluster_only: Option<bool>,
}

pub async fn token_by_crypted(pool: &PgPool, hashes: &[String]) -> Result<Option<SoapToken>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.crypted_token, t.user_id, t.workflow_state, t.expires_at,
                t.permanent_expires_at, t.last_used_at,
                k.workflow_state AS key_workflow_state,
                k.auto_expire_tokens AS key_auto_expire_tokens,
                k.test_cluster_only AS key_test_cluster_only
         FROM public.access_tokens t
         LEFT JOIN public.developer_keys k ON k.id = t.developer_key_id
         WHERE t.workflow_state <> 'deleted' AND t.crypted_token = ANY($1)
         ORDER BY t.workflow_state = 'active' DESC, t.workflow_state LIMIT 1",
    )
    .bind(hashes)
    .fetch_optional(pool)
    .await
}

/// `token.user`: any workflow state.
pub async fn user_state(pool: &PgPool, id: i64) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT workflow_state, time_zone FROM public.users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Account#delegated_authentication?`: the first active provider (the
/// association's `ordered` scope) is neither Canvas nor LDAP.
pub async fn first_active_auth_type(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT auth_type FROM public.authentication_providers
         WHERE account_id = $1 AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

/// `Account#feature_enabled?(:persist_inferred_authentication_providers)`
/// has a row to read anywhere.
pub async fn inferred_provider_flag_rows(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.feature_flags WHERE feature = 'persist_inferred_authentication_providers'",
    )
    .fetch_one(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct CurrentishEnrollment {
    pub id: i64,
    pub kind: String,
    pub course_id: i64,
    pub workflow_state: String,
}

/// `user.enrollments.current_and_invited`, in heap order: Rails' query has
/// no ORDER BY (`User#cached_currentish_enrollments`).
pub async fn currentish_enrollments(pool: &PgPool, user_id: i64) -> Result<Vec<CurrentishEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollments.id, enrollments.type AS kind, enrollments.course_id, enrollments.workflow_state
         FROM public.enrollments INNER JOIN public.courses ON courses.id = enrollments.course_id
         WHERE enrollments.user_id = $1 AND (enrollments.workflow_state='active' AND (courses.workflow_state='available' OR courses.workflow_state IN ('created', 'claimed') AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')) OR enrollments.workflow_state='invited' AND (courses.workflow_state='available' OR courses.workflow_state<>'deleted' AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `User#temporary_invitations` is not empty: an invited enrollment of
/// another, `creation_pending` user whose unconfirmed email matches one of
/// this user's active email paths (`Enrollment.for_email`).
pub async fn has_temporary_invitations(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.communication_channels mine
           JOIN public.communication_channels cc
             ON cc.workflow_state = 'unconfirmed' AND cc.path_type = 'email' AND LOWER(cc.path) = LOWER(mine.path)
           JOIN public.users u ON u.id = cc.user_id AND u.workflow_state = 'creation_pending'
           JOIN public.enrollments e ON e.user_id = u.id AND e.workflow_state = 'invited'
           WHERE mine.user_id = $1 AND mine.workflow_state = 'active'
             AND mine.path_type IN ('email', 'personal_email') AND e.user_id <> $1)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct EnrollmentStateRow {
    pub enrollment_id: i64,
    pub state: Option<String>,
    pub state_is_current: bool,
    pub access_is_current: bool,
    pub restricted_access: bool,
    pub state_valid_until: Option<NaiveDateTime>,
}

pub async fn enrollment_states(pool: &PgPool, ids: &[i64]) -> Result<Vec<EnrollmentStateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollment_id, state, COALESCE(state_is_current, false) AS state_is_current,
                COALESCE(access_is_current, false) AS access_is_current,
                COALESCE(restricted_access, false) AS restricted_access, state_valid_until
         FROM public.enrollment_states WHERE enrollment_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn course_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name FROM public.courses WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn course_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.courses WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

/// `course.quizzes.active` (the association orders by lock_at, title, id).
pub async fn active_quizzes(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT quizzes.id, quizzes.title FROM public.quizzes
         WHERE quizzes.context_id = $1 AND quizzes.context_type = 'Course' AND (quizzes.workflow_state<>'deleted')
         ORDER BY quizzes.lock_at ASC, quizzes.title ASC, quizzes.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `course.assessment_question_banks.active`: no ORDER BY in Rails either.
pub async fn active_banks(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT assessment_question_banks.id, assessment_question_banks.title FROM public.assessment_question_banks
         WHERE assessment_question_banks.context_id = $1 AND assessment_question_banks.context_type = 'Course'
           AND (assessment_question_banks.workflow_state<>'deleted')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `ContentMigration.find(id)`: its workflow state and YAML settings.
pub async fn content_migration(pool: &PgPool, id: i64) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT workflow_state, migration_settings FROM public.content_migrations WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `Course.where(id:).first`'s `root_account_id`, for `do_import`.
pub async fn course_root_account_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM public.courses WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `ContentMigration.new(context: course, user:)` with its settings,
/// `save!`: the columns Rails inserts (`migration_type` stays NULL; it lives
/// in the settings).
// write-safety: do_import's first write; the caller answers AFTER_WRITE past it
pub async fn insert_import_migration(
    pool: &PgPool,
    course_id: i64,
    user_id: Option<i64>,
    settings: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.content_migrations
            (context_id, user_id, workflow_state, migration_settings, created_at, updated_at, context_type, root_account_id)
         VALUES ($1, $2, 'created', $3, $4, $4, 'Course', $5) RETURNING id",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(settings)
    .bind(now)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

/// The QTI upload: `Attachment.new(context: migration, uploaded_data:,
/// filename: "qti_import.zip").save!`, as its row ends up (`processed`).
pub struct ImportAttachment<'a> {
    pub migration_id: i64,
    pub size: i64,
    pub content_type: &'a str,
    pub uuid: &'a str,
    pub namespace: &'a str,
    pub md5: &'a str,
    pub root_account_id: i64,
    pub now: NaiveDateTime,
}

pub async fn insert_import_attachment(pool: &PgPool, a: &ImportAttachment<'_>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.attachments
            (context_id, context_type, size, content_type, filename, uuid, display_name, created_at, updated_at,
             workflow_state, locked, file_state, namespace, md5, modified_at, root_account_id, category,
             visibility_level, only_visible_to_overrides)
         VALUES ($1, 'ContentMigration', $2, $3, 'qti_import.zip', $4, 'qti_import.zip', $5, $5,
                 'processed', false, 'available', $6, $7, $5, $8, 'uncategorized', 'inherit', false)
         RETURNING id",
    )
    .bind(a.migration_id)
    .bind(a.size)
    .bind(a.content_type)
    .bind(a.uuid)
    .bind(a.now)
    .bind(a.namespace)
    .bind(a.md5)
    .bind(a.root_account_id)
    .fetch_one(pool)
    .await
}

/// The attachment's `touch_context`, then `migration.attachment = ...; save!`.
pub async fn set_migration_attachment(pool: &PgPool, id: i64, attachment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.content_migrations SET attachment_id = $2, updated_at = $3 WHERE id = $1")
        .bind(id)
        .bind(attachment_id)
        .bind(now)
        .execute(pool)
        .await
        .map(|_| ())
}
