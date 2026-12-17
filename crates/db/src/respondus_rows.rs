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
    pub developer_key_id: Option<i64>,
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
        "SELECT t.id, t.developer_key_id, t.crypted_token, t.user_id, t.workflow_state, t.expires_at,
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

pub async fn rehash_access_token(
    pool: &PgPool,
    id: i64,
    crypted_token: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE access_tokens SET crypted_token = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(crypted_token)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn set_pseudonym_persistence_token(
    pool: &PgPool,
    id: i64,
    token: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE pseudonyms SET persistence_token = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(token)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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

/// Credential changes made by validating a pseudonym without starting a
/// browser session. This does not update the session's last-login fields.
pub async fn save_validated_credentials(
    pool: &PgPool, id: i64, provider: Option<i64>, perishable: Option<&str>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE pseudonyms SET authentication_provider_id = COALESCE($2, authentication_provider_id),
            perishable_token = COALESCE($3, perishable_token),
            updated_at = $4 WHERE id = $1",
    )
    .bind(scope.stored(id)?).bind(scope.stored_opt(provider)?).bind(perishable).bind(now)
    .execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow)]
pub struct CurrentishEnrollment {
    pub user_id: i64,
    pub course_section_id: i64,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub id: i64,
    pub kind: String,
    pub course_id: i64,
    pub workflow_state: String,
}

/// `user.enrollments.current_and_invited`, in heap order: Rails' query has
/// no ORDER BY (`User#cached_currentish_enrollments`).
pub async fn currentish_enrollments(pool: &PgPool, user_id: i64) -> Result<Vec<CurrentishEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollments.id, enrollments.user_id, enrollments.course_section_id, enrollments.start_at, enrollments.end_at,
                enrollments.type AS kind, enrollments.course_id, enrollments.workflow_state
         FROM public.enrollments INNER JOIN public.courses ON courses.id = enrollments.course_id
         WHERE enrollments.user_id = $1 AND (enrollments.workflow_state='active' AND (courses.workflow_state='available' OR courses.workflow_state IN ('created', 'claimed') AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')) OR enrollments.workflow_state='invited' AND (courses.workflow_state='available' OR courses.workflow_state<>'deleted' AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Invitations for a pending user with the same email are appended
/// after current enrollments. They retain the invited user's identity.
pub async fn temporary_invitations(pool: &PgPool, user_id: i64) -> Result<Vec<CurrentishEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.course_section_id, e.start_at, e.end_at, e.type AS kind, e.course_id, e.workflow_state
           FROM public.communication_channels mine
           JOIN public.communication_channels cc
             ON cc.workflow_state = 'unconfirmed' AND cc.path_type = 'email' AND LOWER(cc.path) = LOWER(mine.path)
           JOIN public.users u ON u.id = cc.user_id AND u.workflow_state = 'creation_pending'
           JOIN public.enrollments e ON e.user_id = u.id AND e.workflow_state = 'invited'
           WHERE mine.user_id = $1 AND mine.workflow_state = 'active'
             AND mine.path_type IN ('email', 'personal_email') AND e.user_id <> $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct EnrollmentStateRow {
    pub enrollment_id: i64,
    pub state: Option<String>,
    pub state_is_current: bool,
    pub access_is_current: bool,
    pub restricted_access: bool,
    pub state_started_at: Option<NaiveDateTime>,
    pub state_valid_until: Option<NaiveDateTime>,
}

pub async fn enrollment_states(pool: &PgPool, ids: &[i64]) -> Result<Vec<EnrollmentStateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollment_id, state, COALESCE(state_is_current, false) AS state_is_current,
                COALESCE(access_is_current, false) AS access_is_current,
                COALESCE(restricted_access, false) AS restricted_access, state_started_at, state_valid_until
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

pub async fn course_id_and_root(pool: &PgPool, id: i64) -> Result<Option<(i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT id, root_account_id FROM public.courses WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn ensure_user_account_association_with_root(
    pool: &PgPool,
    user_id: i64,
    account_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO user_account_associations
            (user_id, account_id, depth, created_at, updated_at, root_account_id)
         VALUES ($1, $2, 0, $3, $3, $4)
         ON CONFLICT (user_id, account_id) DO NOTHING",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(account_id)?)
    .bind(now)
    .bind(scope.stored(root_account_id)?)
    .execute(&mut *scope.tx)
    .await
    .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn quiz_assignment_and_type(pool: &PgPool, quiz_id: i64) -> Result<Option<(Option<i64>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT assignment_id, quiz_type FROM public.quizzes WHERE id = $1")
        .bind(quiz_id)
        .fetch_optional(pool)
        .await
}

/// `Quizzes::Quiz#has_student_submissions?`:
/// `quiz_submissions.not_settings_only.where.not(user_id: nil).exists?`.
pub async fn quiz_has_student_submissions(pool: &PgPool, quiz_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM public.quiz_submissions
           WHERE quiz_id = $1 AND workflow_state <> 'settings_only' AND user_id IS NOT NULL
         )",
    )
    .bind(quiz_id)
    .fetch_one(pool)
    .await
}

/// `Quizzes::Quiz#clear_for_replacement` + `quiz.save!`, after
/// `has_student_submissions?` returned false.
pub async fn clear_quiz_for_replacement(
    pool: &PgPool,
    quiz_id: i64,
    before: &crate::assignment_versions::RowAttrs,
    now: NaiveDateTime,
    test_mode: bool,
) -> Result<(), sqlx::Error> {
    let row: Option<(Option<i32>, bool, Option<i64>, Option<i64>, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT question_count, quiz_data IS NULL, assignment_id, last_assignment_id, quiz_type,
                CASE WHEN context_type = 'Course' THEN context_id ELSE NULL END
         FROM public.quizzes WHERE id = $1",
    )
    .bind(quiz_id)
    .fetch_optional(pool)
    .await?;
    let Some((question_count, quiz_data_is_null, assignment_id, last_assignment_id, quiz_type, course_id)) = row else {
        return Ok(());
    };
    let qq_rows = { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
        "UPDATE quiz_questions SET workflow_state = 'deleted', updated_at = $2
         WHERE quiz_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r }
    .rows_affected();
    let qg_rows = { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query("DELETE FROM quiz_groups WHERE quiz_id = $1")
        .bind(scope.stored(quiz_id)?)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r }
        .rows_affected();
    let edited = qq_rows > 0 || qg_rows > 0;
    if edited {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query("UPDATE quizzes SET last_edited_at = $2, updated_at = $2 WHERE id = $1")
            .bind(scope.stored(quiz_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    let new_last_aid = assignment_id.or(last_assignment_id);
    let attrs_changed = question_count != Some(0) || !quiz_data_is_null || new_last_aid != last_assignment_id;
    // `after_save :touch_context` on `Quizzes::Quiz`
    if let Some(cid) = course_id {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
            .bind(cid)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    if attrs_changed {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
            "UPDATE quizzes
             SET question_count = 0, quiz_data = NULL, last_assignment_id = $2, updated_at = $3
             WHERE id = $1",
        )
        .bind(scope.stored(quiz_id)?)
        .bind(new_last_aid)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    if test_mode {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query("UPDATE quizzes SET unpublished_question_count = 0 WHERE id = $1")
            .bind(scope.stored(quiz_id)?)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    if let Some(aid) = assignment_id
        && matches!(quiz_type.as_deref(), Some("assignment" | "graded_survey"))
    {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
            "UPDATE quizzes SET workflow_state = 'deleted', assignment_id = NULL, updated_at = $2
             WHERE assignment_id = $1 AND id <> $3",
        )
        .bind(aid)
        .bind(now)
        .bind(scope.stored(quiz_id)?)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query(
            "UPDATE assignment_groups SET updated_at = $2
             WHERE id = (SELECT assignment_group_id FROM assignments WHERE id = $1)",
        )
        .bind(aid)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    // `after_save :touch_context` on `Quizzes::Quiz`
    if let Some(cid) = course_id {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?; let __r = sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
            .bind(cid)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    if attrs_changed {
        let mut after = crate::quiz_versions::snapshot(pool, quiz_id).await?;
        // Rails does not reload `item` after `mark_quiz_edited`, so the
        // versioned YAML keeps the pre-replacement `last_edited_at`.
        if edited && let Some(v) = before.get("last_edited_at") {
            after.set("last_edited_at", v.clone());
        }
        if !before.same_except_updated_at(&after) {
            const QUIZ_VERSION_LEADING: &[&str] = &[
                "context_id",
                "question_count",
                "quiz_data",
                "workflow_state",
                "quiz_type",
                "ip_filter",
                "time_limit",
                "hide_results",
                "show_correct_answers_at",
                "hide_correct_answers_at",
                "context_type",
                "title",
                "points_possible",
                "description",
                "cant_go_back",
                "show_correct_answers_last_attempt",
                "assignment_id",
                "last_assignment_id",
                "require_lockdown_browser_for_results",
                "due_at",
                "lock_at",
                "unlock_at",
            ];
            let yaml = after.version_yaml(QUIZ_VERSION_LEADING);
            crate::quizzes_store::insert_quiz_version(pool, quiz_id, &yaml, now).await?;
        }
    }
    Ok(())
}

/// `AssessmentQuestionBank#clear_for_replacement` + `bank.save!`.
pub async fn clear_bank_for_replacement(pool: &PgPool, bank_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, bank_id).await?;
    let aq_rows = sqlx::query(
        "UPDATE assessment_questions
         SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2
         WHERE assessment_question_bank_id = $1",
    )
    .bind(scope.stored(bank_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?
    .rows_affected();
    if aq_rows > 0 {
        sqlx::query("UPDATE assessment_question_banks SET updated_at = $2 WHERE id = $1")
            .bind(scope.stored(bank_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    let groups: Vec<(i64, i64)> =
        sqlx::query_as("SELECT id, quiz_id FROM quiz_groups WHERE assessment_question_bank_id = $1")
            .bind(scope.stored(bank_id)?)
            .fetch_all(&mut *scope.tx)
            .await?;
    if !groups.is_empty() {
        let gids: Vec<i64> = groups.iter().map(|(g, _)| *g).collect();
        let mut qids: Vec<i64> = groups.iter().map(|(_, q)| *q).collect();
        qids.sort_unstable();
        qids.dedup();
        sqlx::query(
            "UPDATE quiz_questions SET workflow_state = 'deleted', updated_at = $2
             WHERE quiz_group_id = ANY($1) AND workflow_state <> 'deleted'",
        )
        .bind(&gids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query("UPDATE quizzes SET last_edited_at = $2, updated_at = $2 WHERE id = ANY($1)")
            .bind(&qids)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        sqlx::query("DELETE FROM quiz_groups WHERE assessment_question_bank_id = $1")
            .bind(scope.stored(bank_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO content_migrations
            (context_id, user_id, workflow_state, migration_settings, created_at, updated_at, context_type, root_account_id)
         VALUES ($1, $2, 'created', $3, $4, $4, 'Course', $5) RETURNING id",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(settings)
    .bind(now)
    .bind(scope.stored(root_account_id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The QTI upload: `Attachment.new(context: migration, uploaded_data:,
/// filename: "qti_import.zip").save!`, as its row ends up (`processed`).
pub struct ImportAttachment<'a> {
    pub migration_id: i64,
    pub size: i64,
    pub content_type: &'a str,
    pub filename: &'a str,
    pub uuid: &'a str,
    pub namespace: &'a str,
    pub md5: &'a str,
    pub root_attachment_id: Option<i64>,
    pub root_account_id: i64,
    pub now: NaiveDateTime,
}

pub async fn insert_import_attachment(pool: &PgPool, a: &ImportAttachment<'_>) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, a.root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO attachments
            (context_id, context_type, size, content_type, filename, uuid, display_name, created_at, updated_at,
             workflow_state, locked, file_state, root_attachment_id, namespace, md5, modified_at, root_account_id,
             category, visibility_level, only_visible_to_overrides)
         VALUES ($1, 'ContentMigration', $2, $3, $4, $5, 'qti_import.zip', $6, $6,
                 'processed', false, 'available', $7, $8, $9, $6, $10, 'uncategorized', 'inherit', false)
         RETURNING id",
    )
    .bind(scope.stored(a.migration_id)?)
    .bind(a.size)
    .bind(a.content_type)
    .bind(a.filename)
    .bind(a.uuid)
    .bind(a.now)
    .bind(scope.stored_opt(a.root_attachment_id)?)
    .bind(a.namespace)
    .bind(a.md5)
    .bind(scope.stored(a.root_account_id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The attachment's `touch_context`, then `migration.attachment = ...; save!`.
pub async fn set_migration_attachment(pool: &PgPool, id: i64, attachment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE content_migrations SET attachment_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(scope.stored(attachment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}
