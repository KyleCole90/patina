//! Postgres rows and queries for the `migrations` route group:
//! `content_migrations`, `migration_issues`, `content_exports`, `epub_exports`,
//! `master_courses_*`, selective content lists, and asset id mapping.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ---------------------------------------------------------------------------
// Context & shared helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct MigrationCourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub enrollment_term_id: i64,
    pub sis_source_id: Option<String>,
    pub time_zone: Option<String>,
    pub horizon_course: bool,
    pub settings: Option<String>,
    pub syllabus_body: Option<String>,
    pub is_public: Option<bool>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MigrationAccountRow {
    pub id: i64,
    pub root_account_id: Option<i64>,
    pub parent_account_id: Option<i64>,
    pub workflow_state: String,
    pub settings: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MigrationGroupRow {
    pub id: i64,
    pub root_account_id: Option<i64>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct MigrationUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub time_zone: Option<String>,
    pub workflow_state: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct ProgressRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub user_id: Option<i64>,
    pub tag: Option<String>,
    pub completion: Option<f64>,
    pub delayed_job_id: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn course_by_id(pool: &PgPool, id: i64) -> Result<Option<MigrationCourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, course_code, account_id, root_account_id, workflow_state, \
         start_at, conclude_at, enrollment_term_id, sis_source_id, time_zone, \
         horizon_course, settings, syllabus_body, is_public \
         FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn course_by_sis_id(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
) -> Result<Option<MigrationCourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, course_code, account_id, root_account_id, workflow_state, \
         start_at, conclude_at, enrollment_term_id, sis_source_id, time_zone, \
         horizon_course, settings, syllabus_body, is_public \
         FROM courses WHERE root_account_id = $1 AND sis_source_id = $2 \
         AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .fetch_optional(pool)
    .await
}

pub async fn courses_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<MigrationCourseRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, name, course_code, account_id, root_account_id, workflow_state, \
         start_at, conclude_at, enrollment_term_id, sis_source_id, time_zone, \
         horizon_course, settings, syllabus_body, is_public \
         FROM courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn account_by_id(pool: &PgPool, id: i64) -> Result<Option<MigrationAccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_account_id, parent_account_id, workflow_state, settings \
         FROM accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn group_by_id(pool: &PgPool, id: i64) -> Result<Option<MigrationGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_account_id, context_type, context_id, workflow_state \
         FROM groups WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn user_by_id(pool: &PgPool, id: i64) -> Result<Option<MigrationUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, time_zone, workflow_state \
         FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn setting_value(pool: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM settings WHERE name = $1 LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

pub async fn folder_exists_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    folder_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM folders WHERE context_type = $1 AND context_id = $2 AND id = $3)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(folder_id)
    .fetch_one(pool)
    .await
}

pub async fn find_progress_by_contexts(
    pool: &PgPool,
    context_type: &str,
    context_ids: &[i64],
) -> Result<HashMap<i64, ProgressRow>, sqlx::Error> {
    if context_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<ProgressRow> = sqlx::query_as(
        "SELECT DISTINCT ON (context_id) id, context_type, context_id, user_id, tag, \
         completion, delayed_job_id, workflow_state, created_at, updated_at \
         FROM progresses \
         WHERE context_type = $1 AND context_id = ANY($2) AND id / $3 = context_id / $3 \
         ORDER BY context_id, id ASC",
    )
    .bind(context_type)
    .bind(context_ids)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.context_id, r)).collect())
}

/// The progress `create_progress_on_login` saved for a new context.
pub async fn created_progress(pool: &PgPool, context_type: &str, context_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM progresses WHERE context_type = $1 AND context_id = $2 AND id < $3 ORDER BY id DESC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(canvas_core::id::IDS_PER_SHARD)
    .fetch_optional(pool)
    .await
}

/// `ContentExport#initialize_job_progress` for a new export: Rails builds
/// the `Progress` on `Shard.current` (the login shard), not the export's,
/// so its own `job_progress` association never finds it again.
pub async fn create_progress_on_login(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    tag: &str,
    user_id: Option<i64>,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<ProgressRow, sqlx::Error> {
    let mut tx = crate::shards::begin_write(pool).await?;
    let row = sqlx::query_as(
        "INSERT INTO progresses (context_type, context_id, user_id, tag, completion, \
         workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 0.0, $5, $6, $6) \
         RETURNING id, context_type, context_id, user_id, tag, completion, delayed_job_id, \
                   workflow_state, created_at, updated_at",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(user_id)
    .bind(tag)
    .bind(workflow_state)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn reset_or_create_progress(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    tag: &str,
    user_id: Option<i64>,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<ProgressRow, sqlx::Error> {
    // The progress lives on its context's shard
    let mut tx = crate::shards::begin_translated(pool, context_id).await?;
    let existing: Option<ProgressRow> = sqlx::query_as(
        "SELECT id, context_type, context_id, user_id, tag, completion, delayed_job_id, \
         workflow_state, created_at, updated_at \
         FROM progresses WHERE context_type = $1 AND context_id = $2 ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(&mut *tx)
    .await?;
    let row = if let Some(p) = existing {
        sqlx::query_as(
            "UPDATE progresses SET workflow_state = $2, completion = 0.0, user_id = $3, updated_at = $4 \
             WHERE id = $1 \
             RETURNING id, context_type, context_id, user_id, tag, completion, delayed_job_id, \
                       workflow_state, created_at, updated_at",
        )
        .bind(p.id)
        .bind(workflow_state)
        .bind(user_id)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as(
            "INSERT INTO progresses (context_type, context_id, user_id, tag, completion, \
             workflow_state, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, 0.0, $5, $6, $6) \
             RETURNING id, context_type, context_id, user_id, tag, completion, delayed_job_id, \
                       workflow_state, created_at, updated_at",
        )
        .bind(context_type)
        .bind(context_id)
        .bind(user_id)
        .bind(tag)
        .bind(workflow_state)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?
    };
    tx.commit().await?;
    Ok(row)
}

pub async fn fail_progress(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    // Write on id's shard
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    let out: Result<(), sqlx::Error> = async {
        sqlx::query("UPDATE progresses SET workflow_state = 'failed', updated_at = $2 WHERE id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        Ok(())
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn set_progress_delayed_job_id(
    pool: &PgPool,
    id: i64,
    job_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // Write on id's shard
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    let out: Result<(), sqlx::Error> = async {
        sqlx::query("UPDATE progresses SET delayed_job_id = $2, updated_at = $3 WHERE id = $1")
            .bind(id)
            .bind(job_id.to_string())
            .bind(now)
            .execute(&mut *tx)
            .await?;
        Ok(())
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_dummy_root_account(pool: &PgPool, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounts WHERE id = 0)")
        .fetch_one(pool)
        .await?;
    if !exists {
        sqlx::query(
            "INSERT INTO accounts (id, name, workflow_state, created_at, updated_at) \
             VALUES (0, 'Dummy Root Account', 'deleted', $1, $1) ON CONFLICT (id) DO NOTHING",
        )
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Content Migrations
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct ContentMigrationRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: Option<String>,
    pub user_id: Option<i64>,
    pub workflow_state: String,
    pub migration_settings: Option<String>,
    pub started_at: Option<NaiveDateTime>,
    pub finished_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub progress: Option<f64>,
    pub attachment_id: Option<i64>,
    pub overview_attachment_id: Option<i64>,
    pub exported_attachment_id: Option<i64>,
    pub source_course_id: Option<i64>,
    pub migration_type: Option<String>,
    pub child_subscription_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub asset_map_attachment_id: Option<i64>,
}

pub struct NewContentMigration<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub user_id: Option<i64>,
    pub workflow_state: &'a str,
    pub migration_type: &'a str,
    pub migration_settings: Option<&'a str>,
    pub source_course_id: Option<i64>,
    pub root_account_id: i64,
    pub started_at: Option<NaiveDateTime>,
    pub finished_at: Option<NaiveDateTime>,
    pub now: NaiveDateTime,
}

const CM_COLS: &str = "id, context_id, context_type, user_id, workflow_state, migration_settings, \
    started_at, finished_at, created_at, updated_at, progress, attachment_id, \
    overview_attachment_id, exported_attachment_id, source_course_id, migration_type, \
    child_subscription_id, root_account_id, asset_map_attachment_id";

pub async fn list_content_migrations(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ContentMigrationRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM content_migrations \
         WHERE context_type = $1 AND context_id = $2 AND child_subscription_id IS NULL",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await?;
    let sql = format!(
        "SELECT {CM_COLS} FROM content_migrations \
         WHERE context_type = $1 AND context_id = $2 AND child_subscription_id IS NULL \
         ORDER BY id DESC LIMIT $3 OFFSET $4"
    );
    let rows = sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    Ok((rows, total))
}

/// ContentMigration.find for the global academic benchmarks controller.
pub async fn content_migration_by_id(pool: &PgPool, id: i64) -> Result<Option<ContentMigrationRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {CM_COLS} FROM content_migrations WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_content_migration(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<ContentMigrationRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {CM_COLS} FROM content_migrations \
         WHERE context_type = $1 AND context_id = $2 AND id = $3"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_course_copy_migration(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<ContentMigrationRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {CM_COLS} FROM content_migrations WHERE context_id = $1 AND id = $2 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn insert_content_migration(
    pool: &PgPool,
    new: &NewContentMigration<'_>,
) -> Result<ContentMigrationRow, sqlx::Error> {
    let sql = format!(
        "INSERT INTO content_migrations \
         (context_type, context_id, user_id, workflow_state, migration_type, migration_settings, \
          source_course_id, root_account_id, started_at, finished_at, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11) \
         RETURNING {CM_COLS}"
    );
    let mut tx = crate::shards::begin_translated(pool, new.context_id).await?;
    let row = sqlx::query_as(&sql)
        .bind(new.context_type)
        .bind(new.context_id)
        .bind(new.user_id)
        .bind(new.workflow_state)
        .bind(new.migration_type)
        .bind(new.migration_settings)
        .bind(new.source_course_id)
        .bind(new.root_account_id)
        .bind(new.started_at)
        .bind(new.finished_at)
        .bind(new.now)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(row)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_content_migration(
    pool: &PgPool,
    id: i64,
    workflow_state: &str,
    migration_settings: Option<&str>,
    started_at: Option<NaiveDateTime>,
    finished_at: Option<NaiveDateTime>,
    source_course_id: Option<i64>,
    attachment_id: Option<i64>,
    progress: Option<f64>,
    now: NaiveDateTime,
) -> Result<ContentMigrationRow, sqlx::Error> {
    let sql = format!(
        "UPDATE content_migrations SET \
           workflow_state = $2, migration_settings = $3, started_at = $4, finished_at = $5, \
           source_course_id = $6, attachment_id = $7, progress = $8, updated_at = $9 \
         WHERE id = $1 RETURNING {CM_COLS}"
    );
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    let row = sqlx::query_as(&sql)
        .bind(id)
        .bind(workflow_state)
        .bind(migration_settings)
        .bind(started_at)
        .bind(finished_at)
        .bind(source_course_id)
        .bind(attachment_id)
        .bind(progress)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn has_blocking_migration(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    migration_id: i64,
    running_cutoff: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_migrations \
         WHERE context_type = $1 AND context_id = $2 \
           AND workflow_state IN ('created','queued','pre_processing','pre_processed','exporting','importing') \
           AND id < $3 AND started_at > $4)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(migration_id)
    .bind(running_cutoff)
    .fetch_one(pool)
    .await
}

pub async fn unblock_next_queued_migration(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let next_cm_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM content_migrations \
         WHERE context_type = $1 AND context_id = $2 AND workflow_state = 'queued' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await?;
    let Some(cm_id) = next_cm_id else {
        return Ok(());
    };
    let job_id_str: Option<String> = sqlx::query_scalar(
        "SELECT delayed_job_id FROM progresses \
         WHERE context_type = 'ContentMigration' AND context_id = $1 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(cm_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    if let Some(job_id) = job_id_str.and_then(|s| s.parse::<i64>().ok()) {
        sqlx::query(
            "UPDATE delayed_jobs SET run_at = $2, updated_at = $2 \
             WHERE id = $1 AND locked_at IS NULL",
        )
        .bind(job_id)
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Clones `source_attachment_id` onto `ContentMigration` (`export.attachment.clone_for(@content_migration)`).
pub async fn clone_attachment_for_migration(
    pool: &PgPool,
    source_attachment_id: i64,
    migration_id: i64,
    root_account_id: i64,
    migration_key: &str,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    #[derive(FromRow)]
    struct SrcAtt {
        id: i64,
        size: Option<i64>,
        content_type: Option<String>,
        filename: Option<String>,
        display_name: Option<String>,
        user_id: Option<i64>,
        file_state: String,
        root_attachment_id: Option<i64>,
        cloned_item_id: Option<i64>,
        md5: Option<String>,
        encoding: Option<String>,
        namespace: Option<String>,
        category: String,
        usage_rights_id: Option<i64>,
    }
    let Some(src) = sqlx::query_as::<_, SrcAtt>(
        "SELECT id, size, content_type, filename, display_name, user_id, file_state, \
         root_attachment_id, cloned_item_id, md5, encoding, namespace, category, usage_rights_id \
         FROM attachments WHERE id = $1",
    )
    .bind(source_attachment_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let cloned_item_id = match src.cloned_item_id {
        Some(cid) => Some(cid),
        None => {
            let cid: i64 = sqlx::query_scalar(
                "INSERT INTO cloned_items (original_item_id, original_item_type, created_at, updated_at) \
                 VALUES ($1, 'Attachment', $2, $2) RETURNING id",
            )
            .bind(src.id)
            .bind(now)
            .fetch_one(pool)
            .await?;
            sqlx::query("UPDATE attachments SET cloned_item_id = $2 WHERE id = $1")
                .bind(src.id)
                .bind(cid)
                .execute(pool)
                .await?;
            Some(cid)
        }
    };

    let root_att_id = src.root_attachment_id.unwrap_or(src.id);
    let new_id: i64 = sqlx::query_scalar(
        "INSERT INTO attachments \
         (context_type, context_id, size, folder_id, content_type, filename, uuid, display_name, \
          created_at, updated_at, workflow_state, user_id, locked, file_state, \
          root_attachment_id, cloned_item_id, migration_id, namespace, md5, encoding, \
          need_notify, usage_rights_id, root_account_id, category) \
         VALUES ('ContentMigration', $1, $2, NULL, $3, $4, $5, $6, $7, $7, 'available', $8, \
                 false, $9, $10, $11, $12, $13, $14, $15, false, $16, $17, $18) \
         RETURNING id",
    )
    .bind(migration_id)
    .bind(src.size)
    .bind(&src.content_type)
    .bind(&src.filename)
    .bind(uuid)
    .bind(&src.display_name)
    .bind(now)
    .bind(src.user_id)
    .bind(&src.file_state)
    .bind(root_att_id)
    .bind(cloned_item_id)
    .bind(migration_key)
    .bind(&src.namespace)
    .bind(&src.md5)
    .bind(&src.encoding)
    .bind(src.usage_rights_id)
    .bind(root_account_id)
    .bind(&src.category)
    .fetch_one(pool)
    .await?;

    Ok(Some(new_id))
}

// ---------------------------------------------------------------------------
// Migration Issues
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct MigrationIssueRow {
    pub id: i64,
    pub content_migration_id: i64,
    pub description: Option<String>,
    pub workflow_state: String,
    pub fix_issue_html_url: Option<String>,
    pub issue_type: String,
    pub error_report_id: Option<i64>,
    pub error_message: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn list_migration_issues(
    pool: &PgPool,
    content_migration_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MigrationIssueRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM migration_issues WHERE content_migration_id = $1",
    )
    .bind(content_migration_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query_as(
        "SELECT id, content_migration_id, description, workflow_state, fix_issue_html_url, \
         issue_type, error_report_id, error_message, created_at, updated_at \
         FROM migration_issues WHERE content_migration_id = $1 \
         ORDER BY created_at ASC, id ASC LIMIT $2 OFFSET $3",
    )
    .bind(content_migration_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

pub async fn find_migration_issue(
    pool: &PgPool,
    content_migration_id: i64,
    id: i64,
) -> Result<Option<MigrationIssueRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_migration_id, description, workflow_state, fix_issue_html_url, \
         issue_type, error_report_id, error_message, created_at, updated_at \
         FROM migration_issues WHERE content_migration_id = $1 AND id = $2",
    )
    .bind(content_migration_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn count_migration_issues_by_migration(
    pool: &PgPool,
    migration_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if migration_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT content_migration_id, COUNT(*) FROM migration_issues \
         WHERE content_migration_id = ANY($1) GROUP BY content_migration_id",
    )
    .bind(migration_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn insert_migration_issue_dedup(
    pool: &PgPool,
    content_migration_id: i64,
    issue_type: &str,
    description: &str,
    error_message: Option<&str>,
    fix_issue_html_url: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // Write on content_migration_id's shard
    let mut tx = crate::shards::begin_translated(pool, content_migration_id).await?;
    let out: Result<(), sqlx::Error> = async {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM migration_issues \
             WHERE content_migration_id = $1 AND issue_type = $2 \
               AND description IS NOT DISTINCT FROM $3 \
               AND error_message IS NOT DISTINCT FROM $4 \
               AND fix_issue_html_url IS NOT DISTINCT FROM $5)",
        )
        .bind(content_migration_id)
        .bind(issue_type)
        .bind(description)
        .bind(error_message)
        .bind(fix_issue_html_url)
        .fetch_one(&mut *tx)
        .await?;
        if exists {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO migration_issues \
             (content_migration_id, description, workflow_state, fix_issue_html_url, \
              issue_type, error_message, created_at, updated_at) \
             VALUES ($1, $2, 'active', $3, $4, $5, $6, $6)",
        )
        .bind(content_migration_id)
        .bind(description)
        .bind(fix_issue_html_url)
        .bind(issue_type)
        .bind(error_message)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        Ok(())
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn update_migration_issue_state(
    pool: &PgPool,
    id: i64,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<MigrationIssueRow, sqlx::Error> {
    // Write on id's shard
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    let out: Result<MigrationIssueRow, sqlx::Error> = async {
        sqlx::query_as(
            "UPDATE migration_issues SET workflow_state = $2, updated_at = $3 WHERE id = $1 \
             RETURNING id, content_migration_id, description, workflow_state, fix_issue_html_url, \
                       issue_type, error_report_id, error_message, created_at, updated_at",
        )
        .bind(id)
        .bind(workflow_state)
        .bind(now)
        .fetch_one(&mut *tx)
        .await
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn delete_migration_issues(
    pool: &PgPool,
    content_migration_id: i64,
) -> Result<(), sqlx::Error> {
    // Write on content_migration_id's shard
    let mut tx = crate::shards::begin_translated(pool, content_migration_id).await?;
    let out: Result<(), sqlx::Error> = async {
        sqlx::query("DELETE FROM migration_issues WHERE content_migration_id = $1")
            .bind(content_migration_id)
            .execute(&mut *tx)
            .await?;
        Ok(())
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

// ---------------------------------------------------------------------------
// Content Exports
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct ContentExportRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub export_type: Option<String>,
    pub settings: Option<String>,
    pub progress: Option<f64>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub content_migration_id: Option<i64>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub global_identifiers: bool,
}

const CE_COLS: &str = "content_exports.id, content_exports.user_id, content_exports.attachment_id, \
    content_exports.export_type, content_exports.settings, content_exports.progress, \
    content_exports.workflow_state, content_exports.created_at, content_exports.updated_at, \
    content_exports.content_migration_id, content_exports.context_type, \
    content_exports.context_id, content_exports.global_identifiers";

pub async fn find_content_export_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<ContentExportRow>, sqlx::Error> {
    let sql = format!("SELECT {CE_COLS} FROM content_exports WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn find_content_export_for_migration(
    pool: &PgPool,
    migration_id: i64,
    source_course_id: Option<i64>,
    attachment_id: Option<i64>,
) -> Result<Option<ContentExportRow>, sqlx::Error> {
    // `Shard.shard_for(source_course_id).activate`: another shard's source
    // course keeps its course-copy export there.
    if let Some(src) = source_course_id
        && canvas_core::id::GlobalId(src).shard() != 0
    {
        let shard = canvas_core::id::GlobalId(src).shard();
        let login = crate::default_shard_id(pool).await?;
        let rel = |id: i64| crate::shards::relative_to(id, login, shard);
        let mut tx = crate::shards::read_on(pool, Some(shard)).await?;
        let sql = format!(
            "SELECT {CE_COLS} FROM content_exports WHERE content_migration_id = $1 \
             OR ($2::bigint IS NOT NULL AND context_type = 'Course' AND context_id = $3 AND attachment_id = $2) \
             ORDER BY content_migration_id = $1 DESC LIMIT 1"
        );
        let row: Option<ContentExportRow> = sqlx::query_as(&sql)
            .bind(rel(migration_id)?)
            .bind(attachment_id.map(rel).transpose()?)
            .bind(rel(src)?)
            .fetch_optional(&mut *tx)
            .await?;
        // Callers read its progress and flags, not its ids.
        return Ok(row);
    }
    let sql = format!("SELECT {CE_COLS} FROM content_exports WHERE content_migration_id = $1 LIMIT 1");
    if let Some(row) = sqlx::query_as::<_, ContentExportRow>(&sql)
        .bind(migration_id)
        .fetch_optional(pool)
        .await?
    {
        return Ok(Some(row));
    }
    if let (Some(src_id), Some(att_id)) = (source_course_id, attachment_id) {
        let sql2 = format!(
            "SELECT {CE_COLS} FROM content_exports \
             WHERE context_type = 'Course' AND context_id = $1 AND attachment_id = $2 LIMIT 1"
        );
        return sqlx::query_as(&sql2)
            .bind(src_id)
            .bind(att_id)
            .fetch_optional(pool)
            .await;
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
pub async fn list_content_exports_api(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: Option<i64>,
    course_admin: bool,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ContentExportRow>, i64), sqlx::Error> {
    // Course: admin -> export_type NOT IN ('zip','user_data') OR user_id = $3
    //         non_admin -> export_type IN ('zip','user_data') AND user_id = $3
    // Group/User: user_id = $3
    // Note: in Rails, `where(user_id: nil)` matches `user_id IS NULL` for unauthenticated public course.
    let vis_clause = match (context_type, course_admin, user_id) {
        ("Course", true, Some(_)) => {
            "(content_exports.export_type NOT IN ('zip', 'user_data') OR content_exports.export_type IS NULL OR content_exports.user_id = $3)"
        }
        ("Course", true, None) => {
            "(content_exports.export_type NOT IN ('zip', 'user_data') OR content_exports.export_type IS NULL)"
        }
        ("Course", false, Some(_)) => {
            "(content_exports.export_type IN ('zip', 'user_data') AND content_exports.user_id = $3)"
        }
        ("Course", false, None) => "FALSE",
        (_, _, Some(_)) => "(content_exports.user_id = $3)",
        (_, _, None) => "(content_exports.user_id IS NULL)",
    };

    let base_where = format!(
        "content_exports.context_type = $1 AND content_exports.context_id = $2 \
         AND content_exports.workflow_state <> 'deleted' \
         AND (content_exports.export_type IS NULL OR content_exports.export_type NOT IN ('course_copy', 'master_course_copy')) \
         AND {vis_clause}"
    );

    let count_sql = format!("SELECT COUNT(*) FROM content_exports WHERE {base_where}");
    let total: i64 = if let Some(uid) = user_id {
        sqlx::query_scalar(&count_sql)
            .bind(context_type)
            .bind(context_id)
            .bind(uid)
            .fetch_one(pool)
            .await?
    } else {
        sqlx::query_scalar(&count_sql)
            .bind(context_type)
            .bind(context_id)
            .fetch_one(pool)
            .await?
    };

    let rows_sql = if user_id.is_some() {
        format!(
            "SELECT {CE_COLS} FROM content_exports WHERE {base_where} \
             ORDER BY content_exports.id DESC LIMIT $4 OFFSET $5"
        )
    } else {
        format!(
            "SELECT {CE_COLS} FROM content_exports WHERE {base_where} \
             ORDER BY content_exports.id DESC LIMIT $3 OFFSET $4"
        )
    };
    let rows = if let Some(uid) = user_id {
        sqlx::query_as(&rows_sql)
            .bind(context_type)
            .bind(context_id)
            .bind(uid)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await?
    } else {
        sqlx::query_as(&rows_sql)
            .bind(context_type)
            .bind(context_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await?
    };
    Ok((rows, total))
}

pub async fn find_content_export_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
    not_for_copy: bool,
    common_cartridge_only: bool,
) -> Result<Option<ContentExportRow>, sqlx::Error> {
    let mut sql = format!(
        "SELECT {CE_COLS} FROM content_exports \
         WHERE content_exports.context_type = $1 AND content_exports.context_id = $2 \
           AND content_exports.id = $3"
    );
    if not_for_copy {
        sql.push_str(
            " AND (content_exports.export_type IS NULL OR content_exports.export_type NOT IN ('course_copy', 'master_course_copy'))",
        );
    }
    if common_cartridge_only {
        sql.push_str(" AND content_exports.export_type = 'common_cartridge'");
    }
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_visible_content_export_for_web(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
    course_admin: bool,
    id: i64,
) -> Result<Option<ContentExportRow>, sqlx::Error> {
    let vis_clause = match (context_type, course_admin) {
        ("Course", true) => {
            "(content_exports.export_type NOT IN ('zip', 'user_data') OR content_exports.export_type IS NULL OR content_exports.user_id = $3)"
        }
        ("Course", false) => {
            "(content_exports.export_type IN ('zip', 'user_data') AND content_exports.user_id = $3)"
        }
        _ => "(content_exports.user_id = $3)",
    };
    let sql = format!(
        "SELECT {CE_COLS} FROM content_exports \
         WHERE content_exports.context_type = $1 AND content_exports.context_id = $2 \
           AND {vis_clause} AND content_exports.id = $4 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(user_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_running_content_export_for_web(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
    course_admin: bool,
) -> Result<Option<ContentExportRow>, sqlx::Error> {
    let vis_clause = match (context_type, course_admin) {
        ("Course", true) => {
            "(content_exports.export_type NOT IN ('zip', 'user_data') OR content_exports.export_type IS NULL OR content_exports.user_id = $3)"
        }
        ("Course", false) => {
            "(content_exports.export_type IN ('zip', 'user_data') AND content_exports.user_id = $3)"
        }
        _ => "(content_exports.user_id = $3)",
    };
    let sql = format!(
        "SELECT {CE_COLS} FROM content_exports \
         WHERE content_exports.context_type = $1 AND content_exports.context_id = $2 \
           AND {vis_clause} AND content_exports.workflow_state IN ('created', 'exporting') \
         ORDER BY content_exports.id ASC LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(context_type)
        .bind(context_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

pub async fn has_local_identifier_cc_export(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_exports \
         WHERE context_type = $1 AND context_id = $2 \
           AND export_type IN ('common_cartridge', 'course_copy', 'master_course_copy', 'qti', 'quizzes2') \
           AND global_identifiers = false)",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_quiz(pool: &PgPool, course_id: i64, quiz_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM quizzes WHERE context_type = 'Course' AND context_id = $1 AND id = $2)",
    )
    .bind(course_id)
    .bind(quiz_id)
    .fetch_one(pool)
    .await
}

/// `course.assignments.active.type_quiz_lti.where.not(workflow_state: ['failed_to_duplicate', 'fail_to_import'])`
pub async fn course_new_quiz_assignment_ids(
    pool: &PgPool,
    course_id: i64,
    filter_ids: Option<&[i64]>,
) -> Result<Vec<i64>, sqlx::Error> {
    if let Some(ids) = filter_ids {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        sqlx::query_scalar(
            "SELECT a.id FROM assignments a \
             WHERE a.context_type = 'Course' AND a.context_id = $1 \
               AND a.workflow_state NOT IN ('deleted', 'failed_to_duplicate', 'fail_to_import') \
               AND a.id = ANY($2) \
               AND EXISTS ( \
                 SELECT 1 FROM content_tags ct \
                 JOIN context_external_tools cet ON cet.id = ct.content_id \
                 WHERE ct.context_type = 'Assignment' AND ct.context_id = a.id \
                   AND ct.content_type = 'ContextExternalTool' \
                   AND cet.tool_id = 'Quizzes 2' \
               )",
        )
        .bind(course_id)
        .bind(ids)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT a.id FROM assignments a \
             WHERE a.context_type = 'Course' AND a.context_id = $1 \
               AND a.workflow_state NOT IN ('deleted', 'failed_to_duplicate', 'fail_to_import') \
               AND EXISTS ( \
                 SELECT 1 FROM content_tags ct \
                 JOIN context_external_tools cet ON cet.id = ct.content_id \
                 WHERE ct.context_type = 'Assignment' AND ct.context_id = a.id \
                   AND ct.content_type = 'ContextExternalTool' \
                   AND cet.tool_id = 'Quizzes 2' \
               )",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn insert_content_export(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: Option<i64>,
    export_type: &str,
    workflow_state: &str,
    settings: Option<&str>,
    progress: Option<f64>,
    global_identifiers: bool,
    now: NaiveDateTime,
) -> Result<ContentExportRow, sqlx::Error> {
    // Write on context_id's shard
    let mut tx = crate::shards::begin_translated(pool, context_id).await?;
    let out: Result<ContentExportRow, sqlx::Error> = async {
        let sql = format!(
            "INSERT INTO content_exports \
             (context_type, context_id, user_id, export_type, workflow_state, settings, progress, \
              global_identifiers, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9) \
             RETURNING {CE_COLS}"
        );
        sqlx::query_as(&sql)
            .bind(context_type)
            .bind(context_id)
            .bind(user_id)
            .bind(export_type)
            .bind(workflow_state)
            .bind(settings)
            .bind(progress)
            .bind(global_identifiers)
            .bind(now)
            .fetch_one(&mut *tx)
            .await
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn update_content_export(
    pool: &PgPool,
    id: i64,
    workflow_state: &str,
    settings: Option<&str>,
    now: NaiveDateTime,
) -> Result<ContentExportRow, sqlx::Error> {
    // Write on id's shard
    let mut tx = crate::shards::begin_translated(pool, id).await?;
    let out: Result<ContentExportRow, sqlx::Error> = async {
        let sql = format!(
            "UPDATE content_exports SET workflow_state = $2, settings = $3, updated_at = $4 \
             WHERE id = $1 RETURNING {CE_COLS}"
        );
        sqlx::query_as(&sql)
            .bind(id)
            .bind(workflow_state)
            .bind(settings)
            .bind(now)
            .fetch_one(&mut *tx)
            .await
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn user_has_content_share(
    pool: &PgPool,
    user_id: i64,
    content_export_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_shares WHERE user_id = $1 AND content_export_id = $2)",
    )
    .bind(user_id)
    .bind(content_export_id)
    .fetch_one(pool)
    .await
}

pub async fn course_assignment_ids_for_modules(
    pool: &PgPool,
    course_id: i64,
    module_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if module_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT content_id FROM content_tags \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND context_module_id = ANY($2) AND content_type = 'Assignment' \
           AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(module_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_assignment_ids_for_groups(
    pool: &PgPool,
    course_id: i64,
    group_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND assignment_group_id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

pub async fn course_assignment_ids_for_module_items(
    pool: &PgPool,
    course_id: i64,
    tag_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if tag_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT content_id FROM content_tags \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND id = ANY($2) AND content_type = 'Assignment' \
           AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(tag_ids)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// ePub Exports
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct EpubExportRow {
    pub id: i64,
    pub content_export_id: Option<i64>,
    pub course_id: Option<i64>,
    pub user_id: Option<i64>,
    pub workflow_state: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct EpubCourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
}

pub async fn user_epub_courses(pool: &PgPool, user_id: i64) -> Result<Vec<EpubCourseRow>, sqlx::Error> {
    // Matches `Course.joins(:enrollments).where(current_and_concluded).where(type IN [Student, Teacher, Ta], user_id: user)`
    sqlx::query_as(
        "SELECT c.id, c.name, c.account_id, c.root_account_id \
         FROM courses c \
         INNER JOIN enrollments e ON e.course_id = c.id \
         WHERE e.user_id = $1 \
           AND e.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment') \
           AND e.workflow_state IN ('active', 'completed', 'invited', 'creation_pending') \
           AND c.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn latest_epub_exports_for_courses(
    pool: &PgPool,
    course_ids: &[i64],
    user_id: i64,
) -> Result<Vec<EpubExportRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (course_id) id, content_export_id, course_id, user_id, \
         workflow_state, created_at, updated_at \
         FROM epub_exports \
         WHERE course_id = ANY($1) AND user_id = $2 AND type IS NULL \
         ORDER BY course_id, created_at DESC",
    )
    .bind(course_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_epub_export(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<EpubExportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_export_id, course_id, user_id, workflow_state, created_at, updated_at \
         FROM epub_exports WHERE course_id = $1 AND id = $2 AND type IS NULL",
    )
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_running_epub_export(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<EpubExportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_export_id, course_id, user_id, workflow_state, created_at, updated_at \
         FROM epub_exports \
         WHERE course_id = $1 AND user_id = $2 AND type IS NULL \
           AND workflow_state IN ('created', 'exporting', 'exported', 'generating') \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_epub_export(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<EpubExportRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO epub_exports (course_id, user_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, 'created', $3, $3) \
         RETURNING id, content_export_id, course_id, user_id, workflow_state, created_at, updated_at",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn mark_epub_export_failed(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE epub_exports SET workflow_state = 'failed', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn epub_attachment_ids(
    pool: &PgPool,
    epub_ids: &[i64],
) -> Result<HashMap<i64, (Option<i64>, Option<i64>)>, sqlx::Error> {
    if epub_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT DISTINCT ON (context_id, content_type) context_id, content_type, id \
         FROM attachments \
         WHERE context_type = 'EpubExport' AND context_id = ANY($1) \
           AND content_type IN ('application/epub+zip', 'application/zip') \
         ORDER BY context_id, content_type, created_at DESC",
    )
    .bind(epub_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, (Option<i64>, Option<i64>)> = HashMap::new();
    for (eid, ct, aid) in rows {
        let entry = map.entry(eid).or_insert((None, None));
        if ct == "application/epub+zip" {
            entry.0 = Some(aid);
        } else if ct == "application/zip" {
            entry.1 = Some(aid);
        }
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// Master Courses (Blueprints)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct MasterTemplateRow {
    pub id: i64,
    pub course_id: i64,
    pub full_course: bool,
    pub workflow_state: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub active_migration_id: Option<i64>,
    pub default_restrictions: Option<String>,
    pub use_default_restrictions_by_type: bool,
    pub default_restrictions_by_type: Option<String>,
    pub root_account_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MasterMigrationRow {
    pub id: i64,
    pub master_template_id: i64,
    pub user_id: Option<i64>,
    pub export_results: Option<String>,
    pub exports_started_at: Option<NaiveDateTime>,
    pub imports_queued_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub imports_completed_at: Option<NaiveDateTime>,
    pub comment: Option<String>,
    pub send_notification: bool,
    pub migration_settings: Option<String>,
    pub root_account_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ChildSubscriptionRow {
    pub id: i64,
    pub master_template_id: i64,
    pub child_course_id: i64,
    pub workflow_state: String,
    pub use_selective_copy: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub root_account_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MasterContentTagRow {
    pub id: i64,
    pub master_template_id: i64,
    pub content_type: String,
    pub content_id: i64,
    pub restrictions: Option<String>,
    pub migration_id: Option<String>,
    pub use_default_restrictions: bool,
    pub root_account_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ChildContentTagRow {
    pub id: i64,
    pub child_subscription_id: i64,
    pub content_type: String,
    pub content_id: i64,
    pub downstream_changes: Option<String>,
    pub migration_id: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct MigrationResultRow {
    pub child_subscription_id: i64,
    pub results: Option<String>,
}

pub async fn find_master_template(
    pool: &PgPool,
    course_id: i64,
    template_id: Option<i64>,
) -> Result<Option<MasterTemplateRow>, sqlx::Error> {
    if let Some(tid) = template_id {
        sqlx::query_as(
            "SELECT id, course_id, full_course, workflow_state, created_at, updated_at, \
             active_migration_id, default_restrictions, use_default_restrictions_by_type, \
             default_restrictions_by_type, root_account_id \
             FROM master_courses_master_templates \
             WHERE course_id = $1 AND id = $2 AND workflow_state = 'active'",
        )
        .bind(course_id)
        .bind(tid)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, course_id, full_course, workflow_state, created_at, updated_at, \
             active_migration_id, default_restrictions, use_default_restrictions_by_type, \
             default_restrictions_by_type, root_account_id \
             FROM master_courses_master_templates \
             WHERE course_id = $1 AND full_course = true AND workflow_state = 'active' \
             ORDER BY id ASC LIMIT 1",
        )
        .bind(course_id)
        .fetch_optional(pool)
        .await
    }
}

pub async fn find_master_template_by_id(
    pool: &PgPool,
    template_id: i64,
) -> Result<Option<MasterTemplateRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, full_course, workflow_state, created_at, updated_at, \
         active_migration_id, default_restrictions, use_default_restrictions_by_type, \
         default_restrictions_by_type, root_account_id \
         FROM master_courses_master_templates WHERE id = $1",
    )
    .bind(template_id)
    .fetch_optional(pool)
    .await
}

pub async fn is_master_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM master_courses_master_templates \
         WHERE course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn blueprint_eligible(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let is_child: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM master_courses_child_subscriptions \
         WHERE child_course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if is_child {
        return Ok(false);
    }
    let has_students_or_observers: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments \
         WHERE course_id = $1 AND workflow_state NOT IN ('rejected', 'deleted') \
           AND ((type = 'StudentEnrollment') OR (type = 'ObserverEnrollment')))",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(!has_students_or_observers)
}

pub async fn count_active_subscriptions(pool: &PgPool, template_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM master_courses_child_subscriptions \
         WHERE master_template_id = $1 AND workflow_state = 'active'",
    )
    .bind(template_id)
    .fetch_one(pool)
    .await
}

pub async fn last_completed_master_migration_times(
    pool: &PgPool,
    template_id: i64,
) -> Result<(Option<NaiveDateTime>, Option<NaiveDateTime>), sqlx::Error> {
    let row: Option<(Option<NaiveDateTime>, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT exports_started_at, imports_completed_at \
         FROM master_courses_master_migrations \
         WHERE master_template_id = $1 AND workflow_state = 'completed' \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(template_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or((None, None)))
}

pub async fn find_master_migration_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<MasterMigrationRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, master_template_id, user_id, export_results, exports_started_at, \
         imports_queued_at, workflow_state, created_at, updated_at, imports_completed_at, \
         comment, send_notification, migration_settings, root_account_id \
         FROM master_courses_master_migrations WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_master_migration_in_template(
    pool: &PgPool,
    template_id: i64,
    id: i64,
) -> Result<Option<MasterMigrationRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, master_template_id, user_id, export_results, exports_started_at, \
         imports_queued_at, workflow_state, created_at, updated_at, imports_completed_at, \
         comment, send_notification, migration_settings, root_account_id \
         FROM master_courses_master_migrations \
         WHERE master_template_id = $1 AND id = $2",
    )
    .bind(template_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn list_master_migrations(
    pool: &PgPool,
    template_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MasterMigrationRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM master_courses_master_migrations WHERE master_template_id = $1",
    )
    .bind(template_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query_as(
        "SELECT id, master_template_id, user_id, export_results, exports_started_at, \
         imports_queued_at, workflow_state, created_at, updated_at, imports_completed_at, \
         comment, send_notification, migration_settings, root_account_id \
         FROM master_courses_master_migrations \
         WHERE master_template_id = $1 ORDER BY id DESC LIMIT $2 OFFSET $3",
    )
    .bind(template_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

pub async fn expire_master_migration(
    pool: &PgPool,
    id: i64,
    new_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE master_courses_master_migrations SET workflow_state = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(id)
    .bind(new_state)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_associated_courses(
    pool: &PgPool,
    template_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MigrationCourseRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM courses \
         WHERE workflow_state <> 'deleted' \
           AND id IN (SELECT child_course_id FROM master_courses_child_subscriptions \
                      WHERE master_template_id = $1 AND workflow_state = 'active')",
    )
    .bind(template_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query_as(
        "SELECT id, name, course_code, account_id, root_account_id, workflow_state, \
         start_at, conclude_at, enrollment_term_id, sis_source_id, time_zone, \
         horizon_course, settings, syllabus_body, is_public \
         FROM courses \
         WHERE workflow_state <> 'deleted' \
           AND id IN (SELECT child_course_id FROM master_courses_child_subscriptions \
                      WHERE master_template_id = $1 AND workflow_state = 'active') \
         ORDER BY id ASC LIMIT $2 OFFSET $3",
    )
    .bind(template_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

pub async fn enrollment_term_names(
    pool: &PgPool,
    term_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if term_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, name FROM enrollment_terms WHERE id = ANY($1)",
    )
    .bind(term_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| (id, name.unwrap_or_default()))
        .collect())
}

/// Returns `(course_id, vec_of_teacher_user_ids_ordered_by_sortable_name)`.
pub async fn course_teachers_by_course(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT e.course_id, u.id \
         FROM enrollments e \
         INNER JOIN users u ON u.id = e.user_id \
         WHERE e.course_id = ANY($1) \
           AND e.type = 'TeacherEnrollment' \
           AND e.workflow_state NOT IN ('rejected', 'deleted') \
         ORDER BY e.course_id, u.sortable_name ASC NULLS FIRST, u.id ASC",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (cid, uid) in rows {
        map.entry(cid).or_default().push(uid);
    }
    Ok(map)
}

/// Distinct teacher counts per course for `teacher_limit` (`preload_teachers`).
pub async fn course_distinct_teacher_counts(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<HashMap<i64, i64>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT course_id, COUNT(DISTINCT user_id) \
         FROM enrollments \
         WHERE course_id = ANY($1) \
           AND type = 'TeacherEnrollment' \
           AND workflow_state NOT IN ('rejected', 'deleted') \
         GROUP BY course_id",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Courses in `account` (root: all courses with `root_account_id = account.id`;
/// subaccount: courses with `course_account_associations(account_id, course_section_id IS NULL)`)
/// that are not deleted and not active master courses.
pub async fn valid_courses_to_associate(
    pool: &PgPool,
    account_id: i64,
    is_root_account: bool,
    candidate_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if candidate_ids.is_empty() {
        return Ok(Vec::new());
    }
    if is_root_account {
        sqlx::query_scalar(
            "SELECT c.id FROM courses c \
             WHERE c.id = ANY($1) \
               AND c.root_account_id = $2 \
               AND c.workflow_state <> 'deleted' \
               AND NOT EXISTS ( \
                 SELECT 1 FROM master_courses_master_templates mt \
                 WHERE mt.course_id = c.id AND mt.workflow_state <> 'deleted' \
               )",
        )
        .bind(candidate_ids)
        .bind(account_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT c.id FROM courses c \
             WHERE c.id = ANY($1) \
               AND c.workflow_state <> 'deleted' \
               AND EXISTS ( \
                 SELECT 1 FROM course_account_associations caa \
                 WHERE caa.course_id = c.id AND caa.account_id = $2 AND caa.course_section_id IS NULL \
               ) \
               AND NOT EXISTS ( \
                 SELECT 1 FROM master_courses_master_templates mt \
                 WHERE mt.course_id = c.id AND mt.workflow_state <> 'deleted' \
               )",
        )
        .bind(candidate_ids)
        .bind(account_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn active_subscriptions_for_child_courses(
    pool: &PgPool,
    course_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT master_template_id, child_course_id \
         FROM master_courses_child_subscriptions \
         WHERE workflow_state = 'active' AND child_course_id = ANY($1)",
    )
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// Finds an existing subscription (active or deleted) for `(template_id, child_course_id)`.
pub async fn find_child_subscription_for_pair(
    pool: &PgPool,
    template_id: i64,
    child_course_id: i64,
) -> Result<Option<ChildSubscriptionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, master_template_id, child_course_id, workflow_state, use_selective_copy, \
         created_at, updated_at, root_account_id \
         FROM master_courses_child_subscriptions \
         WHERE master_template_id = $1 AND child_course_id = $2 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(template_id)
    .bind(child_course_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_child_subscription(
    pool: &PgPool,
    template_id: i64,
    child_course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<ChildSubscriptionRow, sqlx::Error> {
    // Write on template_id's shard
    let mut tx = crate::shards::begin_translated(pool, template_id).await?;
    let out: Result<ChildSubscriptionRow, sqlx::Error> = async {
        sqlx::query_as(
            "INSERT INTO master_courses_child_subscriptions \
             (master_template_id, child_course_id, workflow_state, use_selective_copy, \
              root_account_id, created_at, updated_at) \
             VALUES ($1, $2, 'active', false, $3, $4, $4) \
             RETURNING id, master_template_id, child_course_id, workflow_state, use_selective_copy, \
                       created_at, updated_at, root_account_id",
        )
        .bind(template_id)
        .bind(child_course_id)
        .bind(root_account_id)
        .bind(now)
        .fetch_one(&mut *tx)
        .await
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn reactivate_child_subscription(
    pool: &PgPool,
    sub_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE master_courses_child_subscriptions \
         SET workflow_state = 'active', use_selective_copy = false, updated_at = $2 \
         WHERE id = $1",
    )
    .bind(sub_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_active_child_subscriptions_for_template_and_courses(
    pool: &PgPool,
    template_id: i64,
    course_ids: &[i64],
) -> Result<Vec<ChildSubscriptionRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, master_template_id, child_course_id, workflow_state, use_selective_copy, \
         created_at, updated_at, root_account_id \
         FROM master_courses_child_subscriptions \
         WHERE master_template_id = $1 AND workflow_state = 'active' AND child_course_id = ANY($2)",
    )
    .bind(template_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

pub async fn soft_delete_child_subscription(
    pool: &PgPool,
    sub_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // Write on sub_id's shard
    let mut tx = crate::shards::begin_translated(pool, sub_id).await?;
    let out: Result<(), sqlx::Error> = async {
        sqlx::query(
            "UPDATE master_courses_child_subscriptions \
             SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
        )
        .bind(sub_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        Ok(())
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn update_course_settings(
    pool: &PgPool,
    course_id: i64,
    settings: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // Write on course_id's shard
    let mut tx = crate::shards::begin_translated(pool, course_id).await?;
    let out: Result<(), sqlx::Error> = async {
        sqlx::query("UPDATE courses SET settings = $2, updated_at = $3 WHERE id = $1")
            .bind(course_id)
            .bind(settings)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        Ok(())
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

/// `ChildSubscription#add_deactivation_prefix!`
pub async fn add_deactivation_prefix(
    pool: &PgPool,
    sub_id: i64,
    child_course_id: i64,
    mig_prefix: &str,
) -> Result<(), sqlx::Error> {
    let deact = format!("deletedsub_{sub_id}_");
    let like_pat = format!("{mig_prefix}%");
    let res = sqlx::query(
        "UPDATE master_courses_child_content_tags \
         SET migration_id = concat($1, migration_id) \
         WHERE child_subscription_id = $2 AND migration_id IS NOT NULL AND migration_id LIKE $3",
    )
    .bind(&deact)
    .bind(sub_id)
    .bind(&like_pat)
    .execute(pool)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(());
    }
    for table in [
        "assignments",
        "attachments",
        "context_external_tools",
        "discussion_topics",
        "quizzes",
        "wiki_pages",
    ] {
        let sql = format!(
            "UPDATE {table} SET migration_id = concat($1, migration_id) \
             WHERE context_type = 'Course' AND context_id = $2 \
               AND migration_id IS NOT NULL AND migration_id LIKE $3"
        );
        sqlx::query(&sql)
            .bind(&deact)
            .bind(child_course_id)
            .bind(&like_pat)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// `ChildSubscription#remove_deactivation_prefix!`
pub async fn remove_deactivation_prefix(
    pool: &PgPool,
    sub_id: i64,
    child_course_id: i64,
) -> Result<(), sqlx::Error> {
    let deact = format!("deletedsub_{sub_id}_");
    let like_pat = format!("{deact}%");
    let start_pos = (deact.len() + 1) as i32;
    let res = sqlx::query(
        "UPDATE master_courses_child_content_tags \
         SET migration_id = substr(migration_id, $1) \
         WHERE child_subscription_id = $2 AND migration_id LIKE $3",
    )
    .bind(start_pos)
    .bind(sub_id)
    .bind(&like_pat)
    .execute(pool)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(());
    }
    for table in [
        "assignments",
        "attachments",
        "context_external_tools",
        "discussion_topics",
        "quizzes",
        "wiki_pages",
    ] {
        let sql = format!(
            "UPDATE {table} SET migration_id = substr(migration_id, $1) \
             WHERE context_type = 'Course' AND context_id = $2 AND migration_id LIKE $3"
        );
        sqlx::query(&sql)
            .bind(start_pos)
            .bind(child_course_id)
            .bind(&like_pat)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn insert_master_migration_and_set_active(
    pool: &PgPool,
    template_id: i64,
    user_id: i64,
    root_account_id: i64,
    comment: Option<&str>,
    send_notification: bool,
    migration_settings: Option<&str>,
    now: NaiveDateTime,
) -> Result<MasterMigrationRow, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, template_id).await?;
    let mm: MasterMigrationRow = sqlx::query_as(
        "INSERT INTO master_courses_master_migrations \
         (master_template_id, user_id, workflow_state, comment, send_notification, \
          migration_settings, root_account_id, created_at, updated_at) \
         VALUES ($1, $2, 'queued', $3, $4, $5, $6, $7, $7) \
         RETURNING id, master_template_id, user_id, export_results, exports_started_at, \
                   imports_queued_at, workflow_state, created_at, updated_at, \
                   imports_completed_at, comment, send_notification, migration_settings, \
                   root_account_id",
    )
    .bind(template_id)
    .bind(user_id)
    .bind(comment)
    .bind(send_notification)
    .bind(migration_settings)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE master_courses_master_templates SET active_migration_id = $2, updated_at = $3 \
         WHERE id = $1",
    )
    .bind(template_id)
    .bind(mm.id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(mm)
}

pub async fn find_child_subscription(
    pool: &PgPool,
    course_id: i64,
    subscription_id: Option<i64>,
) -> Result<Option<ChildSubscriptionRow>, sqlx::Error> {
    if let Some(sid) = subscription_id {
        sqlx::query_as(
            "SELECT id, master_template_id, child_course_id, workflow_state, use_selective_copy, \
             created_at, updated_at, root_account_id \
             FROM master_courses_child_subscriptions \
             WHERE child_course_id = $1 AND id = $2",
        )
        .bind(course_id)
        .bind(sid)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, master_template_id, child_course_id, workflow_state, use_selective_copy, \
             created_at, updated_at, root_account_id \
             FROM master_courses_child_subscriptions \
             WHERE child_course_id = $1 AND workflow_state = 'active' \
             ORDER BY id ASC LIMIT 1",
        )
        .bind(course_id)
        .fetch_optional(pool)
        .await
    }
}

pub async fn list_active_child_subscriptions_for_course(
    pool: &PgPool,
    course_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ChildSubscriptionRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM master_courses_child_subscriptions \
         WHERE child_course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query_as(
        "SELECT id, master_template_id, child_course_id, workflow_state, use_selective_copy, \
         created_at, updated_at, root_account_id \
         FROM master_courses_child_subscriptions \
         WHERE child_course_id = $1 AND workflow_state = 'active' \
         ORDER BY id ASC LIMIT $2 OFFSET $3",
    )
    .bind(course_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

pub async fn list_blueprint_imports(
    pool: &PgPool,
    course_id: i64,
    subscription_id: i64,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ContentMigrationRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM content_migrations \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND migration_type = 'master_course_import' AND child_subscription_id = $2",
    )
    .bind(course_id)
    .bind(subscription_id)
    .fetch_one(pool)
    .await?;
    let sql = format!(
        "SELECT {CM_COLS} FROM content_migrations \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND migration_type = 'master_course_import' AND child_subscription_id = $2 \
         ORDER BY id DESC LIMIT $3 OFFSET $4"
    );
    let rows = sqlx::query_as(&sql)
        .bind(course_id)
        .bind(subscription_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    Ok((rows, total))
}

pub async fn find_blueprint_import(
    pool: &PgPool,
    course_id: i64,
    subscription_id: Option<i64>,
    id: i64,
) -> Result<Option<ContentMigrationRow>, sqlx::Error> {
    if let Some(sub_id) = subscription_id {
        let sql = format!(
            "SELECT {CM_COLS} FROM content_migrations \
             WHERE context_type = 'Course' AND context_id = $1 \
               AND migration_type = 'master_course_import' \
               AND child_subscription_id = $2 AND id = $3"
        );
        sqlx::query_as(&sql)
            .bind(course_id)
            .bind(sub_id)
            .bind(id)
            .fetch_optional(pool)
            .await
    } else {
        let sql = format!(
            "SELECT {CM_COLS} FROM content_migrations \
             WHERE context_type = 'Course' AND context_id = $1 \
               AND migration_type = 'master_course_import' AND id = $2"
        );
        sqlx::query_as(&sql)
            .bind(course_id)
            .bind(id)
            .fetch_optional(pool)
            .await
    }
}

pub async fn list_subscriptions_by_ids(
    pool: &PgPool,
    template_id: i64,
    sub_ids: &[i64],
) -> Result<Vec<ChildSubscriptionRow>, sqlx::Error> {
    if sub_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, master_template_id, child_course_id, workflow_state, use_selective_copy, \
         created_at, updated_at, root_account_id \
         FROM master_courses_child_subscriptions \
         WHERE master_template_id = $1 AND id = ANY($2)",
    )
    .bind(template_id)
    .bind(sub_ids)
    .fetch_all(pool)
    .await
}

pub async fn migration_results_for_subscriptions(
    pool: &PgPool,
    master_migration_id: i64,
    sub_ids: &[i64],
) -> Result<Vec<MigrationResultRow>, sqlx::Error> {
    if sub_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT child_subscription_id, results \
         FROM master_courses_migration_results \
         WHERE master_migration_id = $1 AND child_subscription_id = ANY($2) AND results IS NOT NULL",
    )
    .bind(master_migration_id)
    .bind(sub_ids)
    .fetch_all(pool)
    .await
}

pub async fn master_content_tags_by_migration_ids(
    pool: &PgPool,
    template_id: i64,
    mig_ids: &[String],
) -> Result<Vec<MasterContentTagRow>, sqlx::Error> {
    if mig_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, master_template_id, content_type, content_id, restrictions, \
         migration_id, use_default_restrictions, root_account_id \
         FROM master_courses_master_content_tags \
         WHERE master_template_id = $1 AND migration_id = ANY($2)",
    )
    .bind(template_id)
    .bind(mig_ids)
    .fetch_all(pool)
    .await
}

pub async fn master_content_tags_for_template_and_content(
    pool: &PgPool,
    template_id: i64,
    content_type: &str,
    content_ids: &[i64],
) -> Result<Vec<MasterContentTagRow>, sqlx::Error> {
    if content_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, master_template_id, content_type, content_id, restrictions, \
         migration_id, use_default_restrictions, root_account_id \
         FROM master_courses_master_content_tags \
         WHERE master_template_id = $1 AND content_type = $2 AND content_id = ANY($3)",
    )
    .bind(template_id)
    .bind(content_type)
    .bind(content_ids)
    .fetch_all(pool)
    .await
}

pub async fn child_content_tags_by_migration_ids(
    pool: &PgPool,
    sub_id: i64,
    mig_ids: &[String],
) -> Result<Vec<ChildContentTagRow>, sqlx::Error> {
    if mig_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, child_subscription_id, content_type, content_id, downstream_changes, migration_id \
         FROM master_courses_child_content_tags \
         WHERE child_subscription_id = $1 AND migration_id = ANY($2)",
    )
    .bind(sub_id)
    .bind(mig_ids)
    .fetch_all(pool)
    .await
}

pub async fn find_or_create_master_content_tag(
    pool: &PgPool,
    template_id: i64,
    content_type: &str,
    content_id: i64,
    migration_id: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(MasterContentTagRow, bool), sqlx::Error> {
    // Write on template_id's shard
    let mut tx = crate::shards::begin_translated(pool, template_id).await?;
    let out: Result<(MasterContentTagRow, bool), sqlx::Error> = async {
        if let Some(tag) = sqlx::query_as::<_, MasterContentTagRow>(
            "SELECT id, master_template_id, content_type, content_id, restrictions, \
             migration_id, use_default_restrictions, root_account_id \
             FROM master_courses_master_content_tags \
             WHERE master_template_id = $1 AND content_type = $2 AND content_id = $3",
        )
        .bind(template_id)
        .bind(content_type)
        .bind(content_id)
        .fetch_optional(&mut *tx)
        .await?
        {
            return Ok((tag, false));
        }

        let tag: MasterContentTagRow = sqlx::query_as(
            "INSERT INTO master_courses_master_content_tags \
             (master_template_id, content_type, content_id, restrictions, migration_id, \
              use_default_restrictions, root_account_id, created_at, updated_at) \
             VALUES ($1, $2, $3, '--- {}\n', $4, false, $5, $6, $6) \
             ON CONFLICT (master_template_id, content_type, content_id) DO UPDATE \
               SET master_template_id = EXCLUDED.master_template_id \
             RETURNING id, master_template_id, content_type, content_id, restrictions, \
                       migration_id, use_default_restrictions, root_account_id",
        )
        .bind(template_id)
        .bind(content_type)
        .bind(content_id)
        .bind(migration_id)
        .bind(root_account_id)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        Ok((tag, true))
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

pub async fn update_master_content_tag(
    pool: &PgPool,
    tag_id: i64,
    restrictions: Option<&str>,
    use_default_restrictions: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    // Write on tag_id's shard
    let mut tx = crate::shards::begin_translated(pool, tag_id).await?;
    let out: Result<(), sqlx::Error> = async {
        sqlx::query(
            "UPDATE master_courses_master_content_tags \
             SET restrictions = $2, use_default_restrictions = $3, updated_at = $4 \
             WHERE id = $1",
        )
        .bind(tag_id)
        .bind(restrictions)
        .bind(use_default_restrictions)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        Ok(())
    }
    .await;
    if out.is_ok() {
        tx.commit().await?;
    }
    out
}

/// Touch a content row's `updated_at` when blueprint restrictions are tightened.
pub async fn touch_content_row(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let table = match content_type {
        "Assignment" | "AbstractAssignment" | "SubAssignment" => "assignments",
        "Attachment" => "attachments",
        "CoursePace" => "course_paces",
        "DiscussionTopic" | "Announcement" => "discussion_topics",
        "ContextExternalTool" => "context_external_tools",
        "Quizzes::Quiz" => "quizzes",
        "WikiPage" => "wiki_pages",
        _ => return Ok(()),
    };
    let sql = format!("UPDATE {table} SET updated_at = $2 WHERE id = $1");
    sqlx::query(&sql)
        .bind(content_id)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// Resolved target item for `MasterTemplatesController#restrict_item`.
#[derive(Clone, Debug)]
pub struct RestrictTarget {
    /// ActiveRecord `base_class.name` / tag `content_type` (e.g., `"Assignment"`, `"Quizzes::Quiz"`, `"DiscussionTopic"`, `"WikiPage"`, `"Attachment"`, `"ContextExternalTool"`, `"CoursePace"`).
    pub content_type: String,
    /// ActiveRecord `class.name` (same as `content_type` except `"SubAssignment"` vs `"AbstractAssignment"`).
    pub class_name: String,
    pub content_id: i64,
    /// Asset string prefix for `migration_id_for` (e.g., `"assignment"`, `"quizzes:quiz"`, `"discussion_topic"`, `"wiki_page"`, `"attachment"`, `"context_external_tool"`, `"course_pace"`).
    pub asset_prefix: String,
}

/// Looks up the item for `restrict_item`, resolving `Assignment#submittable_object`
/// and returning any `sub_assignments` for `DiscussionTopic`.
pub async fn find_restrict_item(
    pool: &PgPool,
    course_id: i64,
    content_type: &str,
    content_id: i64,
) -> Result<Option<(RestrictTarget, Vec<RestrictTarget>)>, sqlx::Error> {
    match content_type {
        "assignment" => {
            #[derive(FromRow)]
            struct ARow {
                id: i64,
                submission_types: Option<String>,
            }
            let Some(a) = sqlx::query_as::<_, ARow>(
                "SELECT id, submission_types FROM assignments \
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
                   AND workflow_state <> 'deleted' AND type = 'Assignment'",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            // Resolve `submittable_object` (online_quiz -> quiz, discussion_topic -> topic, wiki_page -> page)
            if let Some(sub) = resolve_assignment_submittable(pool, a.id, a.submission_types.as_deref()).await? {
                return Ok(Some((sub, Vec::new())));
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "Assignment".into(),
                    class_name: "Assignment".into(),
                    content_id: a.id,
                    asset_prefix: "assignment".into(),
                },
                Vec::new(),
            )))
        }
        "lti-quiz" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM assignments \
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
                   AND workflow_state <> 'deleted' AND type = 'Assignment')",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_one(pool)
            .await?;
            if !exists {
                return Ok(None);
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "Assignment".into(),
                    class_name: "Assignment".into(),
                    content_id,
                    asset_prefix: "assignment".into(),
                },
                Vec::new(),
            )))
        }
        "attachment" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM attachments \
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
                   AND file_state <> 'deleted')",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_one(pool)
            .await?;
            if !exists {
                return Ok(None);
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "Attachment".into(),
                    class_name: "Attachment".into(),
                    content_id,
                    asset_prefix: "attachment".into(),
                },
                Vec::new(),
            )))
        }
        "discussion_topic" => {
            let row: Option<(i64, Option<i64>)> = sqlx::query_as(
                "SELECT id, assignment_id FROM discussion_topics \
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
                   AND workflow_state <> 'deleted'",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_optional(pool)
            .await?;
            let Some((dt_id, assignment_id)) = row else {
                return Ok(None);
            };
            let mut sub_targets = Vec::new();
            if let Some(aid) = assignment_id {
                let sub_ids: Vec<i64> = sqlx::query_scalar(
                    "SELECT id FROM assignments \
                     WHERE parent_assignment_id = $1 AND type = 'SubAssignment' \
                       AND workflow_state <> 'deleted'",
                )
                .bind(aid)
                .fetch_all(pool)
                .await?;
                for sid in sub_ids {
                    sub_targets.push(RestrictTarget {
                        content_type: "AbstractAssignment".into(),
                        class_name: "SubAssignment".into(),
                        content_id: sid,
                        asset_prefix: "sub_assignment".into(),
                    });
                }
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "DiscussionTopic".into(),
                    class_name: "DiscussionTopic".into(),
                    content_id: dt_id,
                    asset_prefix: "discussion_topic".into(),
                },
                sub_targets,
            )))
        }
        "external_tool" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM context_external_tools \
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
                   AND workflow_state <> 'deleted')",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_one(pool)
            .await?;
            if !exists {
                return Ok(None);
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "ContextExternalTool".into(),
                    class_name: "ContextExternalTool".into(),
                    content_id,
                    asset_prefix: "context_external_tool".into(),
                },
                Vec::new(),
            )))
        }
        "quiz" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM quizzes \
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
                   AND workflow_state <> 'deleted')",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_one(pool)
            .await?;
            if !exists {
                return Ok(None);
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "Quizzes::Quiz".into(),
                    class_name: "Quizzes::Quiz".into(),
                    content_id,
                    asset_prefix: "quizzes:quiz".into(),
                },
                Vec::new(),
            )))
        }
        "wiki_page" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM wiki_pages \
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 \
                   AND workflow_state <> 'deleted')",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_one(pool)
            .await?;
            if !exists {
                return Ok(None);
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "WikiPage".into(),
                    class_name: "WikiPage".into(),
                    content_id,
                    asset_prefix: "wiki_page".into(),
                },
                Vec::new(),
            )))
        }
        "course_pace" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM course_paces WHERE course_id = $1 AND id = $2)",
            )
            .bind(course_id)
            .bind(content_id)
            .fetch_one(pool)
            .await?;
            if !exists {
                return Ok(None);
            }
            Ok(Some((
                RestrictTarget {
                    content_type: "CoursePace".into(),
                    class_name: "CoursePace".into(),
                    content_id,
                    asset_prefix: "course_pace".into(),
                },
                Vec::new(),
            )))
        }
        _ => Ok(None),
    }
}

async fn resolve_assignment_submittable(
    pool: &PgPool,
    assignment_id: i64,
    submission_types: Option<&str>,
) -> Result<Option<RestrictTarget>, sqlx::Error> {
    match submission_types {
        Some("online_quiz") => {
            let qid: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM quizzes WHERE assignment_id = $1 ORDER BY id ASC LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?;
            Ok(qid.map(|id| RestrictTarget {
                content_type: "Quizzes::Quiz".into(),
                class_name: "Quizzes::Quiz".into(),
                content_id: id,
                asset_prefix: "quizzes:quiz".into(),
            }))
        }
        Some("discussion_topic") => {
            let dtid: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM discussion_topics WHERE assignment_id = $1 ORDER BY id ASC LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?;
            Ok(dtid.map(|id| RestrictTarget {
                content_type: "DiscussionTopic".into(),
                class_name: "DiscussionTopic".into(),
                content_id: id,
                asset_prefix: "discussion_topic".into(),
            }))
        }
        Some("wiki_page") => {
            let wpid: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM wiki_pages WHERE assignment_id = $1 ORDER BY id ASC LIMIT 1",
            )
            .bind(assignment_id)
            .fetch_optional(pool)
            .await?;
            Ok(wpid.map(|id| RestrictTarget {
                content_type: "WikiPage".into(),
                class_name: "WikiPage".into(),
                content_id: id,
                asset_prefix: "wiki_page".into(),
            }))
        }
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// Blueprint Change Records (unsynced_changes & migration_details / import_details)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ChangedAssetInfo {
    pub class_name: String,
    pub base_class_name: String,
    pub id: i64,
    pub context_id: Option<i64>,
    pub name: String,
    pub deleted: bool,
    pub created_at: NaiveDateTime,
    pub wiki_url: Option<String>,
    pub parent_assignment_id: Option<i64>,
    pub media_attachment_id: Option<i64>,
    pub locale: Option<String>,
    /// For Assignment with submittable_object (online_quiz, discussion_topic, wiki_page),
    /// stores `(submittable_base_class, submittable_id)` for tag lookup.
    pub submittable_key: Option<(String, i64)>,
}

/// Fetches a single asset by `(content_type, content_id)` for `migration_details` / `import_details`.
pub async fn load_changed_asset(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Option<ChangedAssetInfo>, sqlx::Error> {
    match content_type {
        "Assignment" | "AbstractAssignment" | "SubAssignment" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                title: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
                r#type: String,
                parent_assignment_id: Option<i64>,
                submission_types: Option<String>,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, workflow_state, created_at, type, \
                 parent_assignment_id, submission_types FROM assignments WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            let sub = resolve_assignment_submittable(pool, r.id, r.submission_types.as_deref())
                .await?
                .map(|s| (s.content_type, s.content_id));
            let is_sub = r.r#type == "SubAssignment";
            Ok(Some(ChangedAssetInfo {
                class_name: if is_sub { "SubAssignment".into() } else { "Assignment".into() },
                base_class_name: "AbstractAssignment".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: r.parent_assignment_id,
                media_attachment_id: None,
                locale: None,
                submittable_key: sub,
            }))
        }
        "Attachment" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: Option<i64>,
                display_name: Option<String>,
                filename: Option<String>,
                file_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, display_name, filename, file_state, created_at \
                 FROM attachments WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            let name = r
                .display_name
                .filter(|s| !s.is_empty())
                .or(r.filename)
                .unwrap_or_default();
            Ok(Some(ChangedAssetInfo {
                class_name: "Attachment".into(),
                base_class_name: "Attachment".into(),
                id: r.id,
                context_id: r.context_id,
                name,
                deleted: r.file_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "DiscussionTopic" | "Announcement" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                title: Option<String>,
                r#type: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, type, workflow_state, created_at \
                 FROM discussion_topics WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            let is_ann = r.r#type.as_deref() == Some("Announcement");
            Ok(Some(ChangedAssetInfo {
                class_name: if is_ann { "Announcement".into() } else { "DiscussionTopic".into() },
                base_class_name: "DiscussionTopic".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "WikiPage" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                title: Option<String>,
                url: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, url, workflow_state, created_at \
                 FROM wiki_pages WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "WikiPage".into(),
                base_class_name: "WikiPage".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: r.url,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "Quizzes::Quiz" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                title: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, workflow_state, created_at FROM quizzes WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "Quizzes::Quiz".into(),
                base_class_name: "Quizzes::Quiz".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "ContextExternalTool" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: Option<i64>,
                name: String,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, name, workflow_state, created_at \
                 FROM context_external_tools WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "ContextExternalTool".into(),
                base_class_name: "ContextExternalTool".into(),
                id: r.id,
                context_id: r.context_id,
                name: r.name,
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "ContextModule" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                name: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, name, workflow_state, created_at \
                 FROM context_modules WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "ContextModule".into(),
                base_class_name: "ContextModule".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.name.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "CalendarEvent" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                title: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, workflow_state, created_at \
                 FROM calendar_events WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "CalendarEvent".into(),
                base_class_name: "CalendarEvent".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "AssessmentQuestionBank" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                title: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, workflow_state, created_at \
                 FROM assessment_question_banks WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "AssessmentQuestionBank".into(),
                base_class_name: "AssessmentQuestionBank".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "CoursePace" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                course_id: i64,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, course_id, workflow_state, created_at FROM course_paces WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "CoursePace".into(),
                base_class_name: "CoursePace".into(),
                id: r.id,
                context_id: Some(r.course_id),
                name: String::new(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "LearningOutcome" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: Option<i64>,
                display_name: Option<String>,
                short_description: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, display_name, short_description, workflow_state, created_at \
                 FROM learning_outcomes WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            let name = r
                .display_name
                .filter(|s| !s.is_empty())
                .or(r.short_description)
                .unwrap_or_default();
            Ok(Some(ChangedAssetInfo {
                class_name: "LearningOutcome".into(),
                base_class_name: "LearningOutcome".into(),
                id: r.id,
                context_id: r.context_id,
                name,
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "LearningOutcomeGroup" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: Option<i64>,
                title: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, workflow_state, created_at \
                 FROM learning_outcome_groups WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "LearningOutcomeGroup".into(),
                base_class_name: "LearningOutcomeGroup".into(),
                id: r.id,
                context_id: r.context_id,
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "Rubric" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: Option<i64>,
                title: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, title, workflow_state, created_at FROM rubrics WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "Rubric".into(),
                base_class_name: "Rubric".into(),
                id: r.id,
                context_id: r.context_id,
                name: r.title.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        "MediaTrack" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                attachment_id: Option<i64>,
                locale: Option<String>,
                workflow_state: Option<String>,
                created_at: NaiveDateTime,
                att_display_name: Option<String>,
                att_filename: Option<String>,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT mt.id, mt.attachment_id, mt.locale, mt.workflow_state, mt.created_at, \
                 a.display_name AS att_display_name, a.filename AS att_filename \
                 FROM media_tracks mt \
                 LEFT JOIN attachments a ON a.id = mt.attachment_id \
                 WHERE mt.id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            let name = r
                .att_display_name
                .filter(|s| !s.is_empty())
                .or(r.att_filename)
                .unwrap_or_default();
            Ok(Some(ChangedAssetInfo {
                class_name: "MediaTrack".into(),
                base_class_name: "MediaTrack".into(),
                id: r.id,
                context_id: None,
                name,
                deleted: r.workflow_state.as_deref() == Some("deleted"),
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: r.attachment_id,
                locale: r.locale,
                submittable_key: None,
            }))
        }
        "Folder" => {
            #[derive(FromRow)]
            struct LocalRow {
                id: i64,
                context_id: i64,
                name: Option<String>,
                workflow_state: String,
                created_at: NaiveDateTime,
            }
            let Some(r) = sqlx::query_as::<_, LocalRow>(
                "SELECT id, context_id, name, workflow_state, created_at FROM folders WHERE id = $1",
            )
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(None);
            };
            Ok(Some(ChangedAssetInfo {
                class_name: "Folder".into(),
                base_class_name: "Folder".into(),
                id: r.id,
                context_id: Some(r.context_id),
                name: r.name.unwrap_or_default(),
                deleted: r.workflow_state == "deleted",
                created_at: r.created_at,
                wiki_url: None,
                parent_assignment_id: None,
                media_attachment_id: None,
                locale: None,
                submittable_key: None,
            }))
        }
        _ => Ok(None),
    }
}

/// Loads unsynced items for `MasterTemplatesController#unsynced_changes` in Rails' exact class order.
pub async fn load_unsynced_changes(
    pool: &PgPool,
    course_id: i64,
    cutoff_time: NaiveDateTime,
    max_records: usize,
) -> Result<Vec<ChangedAssetInfo>, sqlx::Error> {
    let mut items: Vec<ChangedAssetInfo> = Vec::new();
    // Exact order of MasterCourses::CONTENT_TYPES_FOR_UNSYNCED_CHANGES:
    // Announcement, AssessmentQuestionBank, AbstractAssignment, Assignment, AssignmentGroup,
    // Attachment, CalendarEvent, CoursePace, ContextExternalTool, ContextModule, ContentTag,
    // DiscussionTopic, LearningOutcome, LearningOutcomeGroup, MediaTrack, Quizzes::Quiz,
    // Rubric, WikiPage, Folder
    let classes = [
        "Announcement",
        "AssessmentQuestionBank",
        "AbstractAssignment",
        "Assignment",
        "AssignmentGroup",
        "Attachment",
        "CalendarEvent",
        "CoursePace",
        "ContextExternalTool",
        "ContextModule",
        "ContentTag",
        "DiscussionTopic",
        "LearningOutcome",
        "LearningOutcomeGroup",
        "MediaTrack",
        "Quizzes::Quiz",
        "Rubric",
        "WikiPage",
        "Folder",
    ];

    for klass in classes {
        if items.len() >= max_records {
            break;
        }
        let rem = (max_records - items.len()) as i64;
        match klass {
            "Announcement" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at FROM discussion_topics \
                     WHERE context_id = $1 AND context_type = 'Course' AND type = 'Announcement' \
                       AND updated_at > $2 ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "Announcement".into(),
                        base_class_name: "DiscussionTopic".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "AssessmentQuestionBank" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at FROM assessment_question_banks \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "AssessmentQuestionBank".into(),
                        base_class_name: "AssessmentQuestionBank".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "AbstractAssignment" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                    r#type: String,
                    parent_assignment_id: Option<i64>,
                    submission_types: Option<String>,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at, type, parent_assignment_id, submission_types \
                     FROM assignments \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    let is_sub = r.r#type == "SubAssignment";
                    let sub = if !is_sub {
                        resolve_assignment_submittable(pool, r.id, r.submission_types.as_deref())
                            .await?
                            .map(|s| (s.content_type, s.content_id))
                    } else {
                        None
                    };
                    items.push(ChangedAssetInfo {
                        class_name: if is_sub { "SubAssignment".into() } else { "Assignment".into() },
                        base_class_name: "AbstractAssignment".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: r.parent_assignment_id,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: sub,
                    });
                }
            }
            "Assignment" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                    submission_types: Option<String>,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at, submission_types \
                     FROM assignments \
                     WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
                       AND updated_at > $2 ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    let sub = resolve_assignment_submittable(pool, r.id, r.submission_types.as_deref())
                        .await?
                        .map(|s| (s.content_type, s.content_id));
                    items.push(ChangedAssetInfo {
                        class_name: "Assignment".into(),
                        base_class_name: "AbstractAssignment".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: sub,
                    });
                }
            }
            "AssignmentGroup" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    name: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, name, workflow_state, created_at FROM assignment_groups \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "AssignmentGroup".into(),
                        base_class_name: "AssignmentGroup".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.name.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "Attachment" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    display_name: Option<String>,
                    filename: Option<String>,
                    file_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, display_name, filename, file_state, created_at FROM attachments \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    let name = r
                        .display_name
                        .filter(|s| !s.is_empty())
                        .or(r.filename)
                        .unwrap_or_default();
                    items.push(ChangedAssetInfo {
                        class_name: "Attachment".into(),
                        base_class_name: "Attachment".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name,
                        deleted: r.file_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "CalendarEvent" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at FROM calendar_events \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "CalendarEvent".into(),
                        base_class_name: "CalendarEvent".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "CoursePace" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, workflow_state, created_at FROM course_paces \
                     WHERE course_id = $1 AND updated_at > $2 ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "CoursePace".into(),
                        base_class_name: "CoursePace".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: String::new(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "ContextExternalTool" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    name: String,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, name, workflow_state, created_at FROM context_external_tools \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "ContextExternalTool".into(),
                        base_class_name: "ContextExternalTool".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.name,
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "ContextModule" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    name: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, name, workflow_state, created_at FROM context_modules \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "ContextModule".into(),
                        base_class_name: "ContextModule".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.name.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "ContentTag" => {
                // OUT-5483: deleted ContentTags for Account-level LearningOutcomes
                #[derive(FromRow)]
                struct LocalRow {
                    lo_id: i64,
                    lo_context_id: Option<i64>,
                    display_name: Option<String>,
                    short_description: Option<String>,
                    tag_created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT lo.id AS lo_id, lo.context_id AS lo_context_id, \
                     lo.display_name, lo.short_description, ct.created_at AS tag_created_at \
                     FROM content_tags ct \
                     INNER JOIN learning_outcomes lo ON ct.content_id = lo.id \
                     WHERE ct.context_id = $1 AND ct.context_type = 'Course' \
                       AND ct.content_type = 'LearningOutcome' AND ct.workflow_state = 'deleted' \
                       AND lo.context_type = 'Account' AND ct.updated_at > $2 \
                     ORDER BY ct.id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    let name = r
                        .display_name
                        .filter(|s| !s.is_empty())
                        .or(r.short_description)
                        .unwrap_or_default();
                    items.push(ChangedAssetInfo {
                        class_name: "LearningOutcome".into(),
                        base_class_name: "LearningOutcome".into(),
                        id: r.lo_id,
                        context_id: r.lo_context_id,
                        name,
                        deleted: true,
                        created_at: r.tag_created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "DiscussionTopic" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at FROM discussion_topics \
                     WHERE context_id = $1 AND context_type = 'Course' AND type IS NULL \
                       AND updated_at > $2 ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "DiscussionTopic".into(),
                        base_class_name: "DiscussionTopic".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "LearningOutcome" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    display_name: Option<String>,
                    short_description: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, display_name, short_description, workflow_state, created_at \
                     FROM learning_outcomes \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    let name = r
                        .display_name
                        .filter(|s| !s.is_empty())
                        .or(r.short_description)
                        .unwrap_or_default();
                    items.push(ChangedAssetInfo {
                        class_name: "LearningOutcome".into(),
                        base_class_name: "LearningOutcome".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name,
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "LearningOutcomeGroup" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at FROM learning_outcome_groups \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "LearningOutcomeGroup".into(),
                        base_class_name: "LearningOutcomeGroup".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "MediaTrack" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    attachment_id: Option<i64>,
                    locale: Option<String>,
                    workflow_state: Option<String>,
                    created_at: NaiveDateTime,
                    display_name: Option<String>,
                    filename: Option<String>,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT mt.id, mt.attachment_id, mt.locale, mt.workflow_state, mt.created_at, \
                     a.display_name, a.filename \
                     FROM media_tracks mt \
                     INNER JOIN attachments a ON a.id = mt.attachment_id \
                     WHERE a.context_id = $1 AND a.context_type = 'Course' AND mt.updated_at > $2 \
                     ORDER BY mt.id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    let name = r
                        .display_name
                        .filter(|s| !s.is_empty())
                        .or(r.filename)
                        .unwrap_or_default();
                    items.push(ChangedAssetInfo {
                        class_name: "MediaTrack".into(),
                        base_class_name: "MediaTrack".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name,
                        deleted: r.workflow_state.as_deref() == Some("deleted"),
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: r.attachment_id,
                        locale: r.locale,
                        submittable_key: None,
                    });
                }
            }
            "Quizzes::Quiz" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at FROM quizzes \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "Quizzes::Quiz".into(),
                        base_class_name: "Quizzes::Quiz".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "Rubric" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, workflow_state, created_at FROM rubrics \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "Rubric".into(),
                        base_class_name: "Rubric".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "WikiPage" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    title: Option<String>,
                    url: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, title, url, workflow_state, created_at FROM wiki_pages \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "WikiPage".into(),
                        base_class_name: "WikiPage".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.title.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: r.url,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            "Folder" => {
                #[derive(FromRow)]
                struct LocalRow {
                    id: i64,
                    name: Option<String>,
                    workflow_state: String,
                    created_at: NaiveDateTime,
                }
                let rows: Vec<LocalRow> = sqlx::query_as(
                    "SELECT id, name, workflow_state, created_at FROM folders \
                     WHERE context_id = $1 AND context_type = 'Course' AND updated_at > $2 \
                     ORDER BY id ASC LIMIT $3",
                )
                .bind(course_id)
                .bind(cutoff_time)
                .bind(rem)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    items.push(ChangedAssetInfo {
                        class_name: "Folder".into(),
                        base_class_name: "Folder".into(),
                        id: r.id,
                        context_id: Some(course_id),
                        name: r.name.unwrap_or_default(),
                        deleted: r.workflow_state == "deleted",
                        created_at: r.created_at,
                        wiki_url: None,
                        parent_assignment_id: None,
                        media_attachment_id: None,
                        locale: None,
                        submittable_key: None,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(items)
}

pub async fn all_master_content_tags_for_template(
    pool: &PgPool,
    template_id: i64,
) -> Result<Vec<MasterContentTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, master_template_id, content_type, content_id, restrictions, \
         migration_id, use_default_restrictions, root_account_id \
         FROM master_courses_master_content_tags WHERE master_template_id = $1",
    )
    .bind(template_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Selective content formatter (from Course) & asset_id_mapping
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct CourseSelectiveCounts {
    pub has_course_paces: bool,
    pub context_modules: i64,
    pub assignments: i64,
    pub quizzes: i64,
    pub assessment_question_banks: i64,
    pub discussion_topics: i64,
    pub wiki_pages: i64,
    pub context_external_tools: i64,
    pub tool_profiles: i64,
    pub announcements: i64,
    pub calendar_events: i64,
    pub rubrics: i64,
    pub learning_outcomes: i64,
    pub attachments: i64,
}

pub async fn course_selective_counts(
    pool: &PgPool,
    course_id: i64,
) -> Result<CourseSelectiveCounts, sqlx::Error> {
    let has_course_paces: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM course_paces \
         WHERE course_id = $1 AND course_section_id IS NULL AND user_id IS NULL \
           AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let context_modules: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM context_modules WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let assignments: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM assignments WHERE context_type = 'Course' AND context_id = $1 AND type = 'Assignment' AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let quizzes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM quizzes WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let assessment_question_banks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM assessment_question_banks WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let discussion_topics: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type IS NULL AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let wiki_pages: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM wiki_pages WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let context_external_tools: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM context_external_tools WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let tool_profiles: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM lti_tool_proxies WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let announcements: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type = 'Announcement' AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let calendar_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM calendar_events WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let rubrics: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM rubrics WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let learning_outcomes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM content_tags \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND content_type = 'LearningOutcome' AND associated_asset_type = 'LearningOutcomeGroup' \
           AND workflow_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    let attachments: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM attachments WHERE context_type = 'Course' AND context_id = $1 AND file_state <> 'deleted'",
    ).bind(course_id).fetch_one(pool).await?;

    Ok(CourseSelectiveCounts {
        has_course_paces,
        context_modules,
        assignments,
        quizzes,
        assessment_question_banks,
        discussion_topics,
        wiki_pages,
        context_external_tools,
        tool_profiles,
        announcements,
        calendar_events,
        rubrics,
        learning_outcomes,
        attachments,
    })
}

#[derive(Clone, Debug, FromRow)]
pub struct SimpleItemRow {
    pub id: i64,
    pub title: Option<String>,
    pub assignment_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SelectiveAssignmentGroupRow {
    pub id: i64,
    pub name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SelectiveAssignmentRow {
    pub id: i64,
    pub assignment_group_id: Option<i64>,
    pub title: Option<String>,
    pub submission_types: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SelectiveFolderRow {
    pub id: i64,
    pub full_name: Option<String>,
    pub name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SelectiveAttachmentRow {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub display_name: Option<String>,
    pub filename: Option<String>,
}

pub async fn selective_simple_items(
    pool: &PgPool,
    course_id: i64,
    kind: &str,
) -> Result<Vec<SimpleItemRow>, sqlx::Error> {
    let sql = match kind {
        "context_modules" => {
            "SELECT id, name AS title, NULL::bigint AS assignment_id FROM context_modules \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY position ASC NULLS LAST, id ASC"
        }
        "quizzes" => {
            "SELECT id, title, assignment_id FROM quizzes \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "assessment_question_banks" => {
            "SELECT id, title, NULL::bigint AS assignment_id FROM assessment_question_banks \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "discussion_topics" => {
            "SELECT id, title, assignment_id FROM discussion_topics \
             WHERE context_type = 'Course' AND context_id = $1 AND type IS NULL AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "announcements" => {
            "SELECT id, title, NULL::bigint AS assignment_id FROM discussion_topics \
             WHERE context_type = 'Course' AND context_id = $1 AND type = 'Announcement' AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "wiki_pages" => {
            "SELECT id, title, assignment_id FROM wiki_pages \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "context_external_tools" => {
            "SELECT id, name AS title, NULL::bigint AS assignment_id FROM context_external_tools \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "tool_profiles" => {
            "SELECT id, name AS title, NULL::bigint AS assignment_id FROM lti_tool_proxies \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "calendar_events" => {
            "SELECT id, title, NULL::bigint AS assignment_id FROM calendar_events \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "rubrics" => {
            "SELECT id, title, NULL::bigint AS assignment_id FROM rubrics \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        "groups" => {
            "SELECT id, name AS title, NULL::bigint AS assignment_id FROM groups \
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY id ASC"
        }
        _ => return Ok(Vec::new()),
    };
    sqlx::query_as(sql).bind(course_id).fetch_all(pool).await
}

pub async fn selective_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<(Vec<SelectiveAssignmentGroupRow>, Vec<SelectiveAssignmentRow>), sqlx::Error> {
    let groups = sqlx::query_as(
        "SELECT id, name FROM assignment_groups \
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let assignments = sqlx::query_as(
        "SELECT id, assignment_group_id, title, submission_types FROM assignments \
         WHERE context_type = 'Course' AND context_id = $1 AND type = 'Assignment' \
           AND workflow_state <> 'deleted' \
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok((groups, assignments))
}

pub async fn selective_folders_and_attachments(
    pool: &PgPool,
    course_id: i64,
) -> Result<(Vec<SelectiveFolderRow>, Vec<SelectiveAttachmentRow>), sqlx::Error> {
    let folders = sqlx::query_as(
        "SELECT id, full_name, name FROM folders \
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY full_name ASC NULLS FIRST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let attachments = sqlx::query_as(
        "SELECT id, folder_id, display_name, filename FROM attachments \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND file_state <> 'deleted' AND workflow_state <> 'deleted' \
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok((folders, attachments))
}

pub async fn find_assignment_title(
    pool: &PgPool,
    id: i64,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, COALESCE(title, '') FROM assignments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_linked_submittable_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(&'static str, &'static str, i64, String)>, sqlx::Error> {
    if let Some((id, title)) = sqlx::query_as::<_, (i64, Option<String>)>(
        "SELECT id, title FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(Some(("quizzes", "quizzes:quiz", id, title.unwrap_or_default())));
    }
    if let Some((id, title)) = sqlx::query_as::<_, (i64, Option<String>)>(
        "SELECT id, title FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(Some(("discussion_topics", "discussion_topic", id, title.unwrap_or_default())));
    }
    if let Some((id, title)) = sqlx::query_as::<_, (i64, Option<String>)>(
        "SELECT id, title FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(Some(("wiki_pages", "wiki_page", id, title.unwrap_or_default())));
    }
    Ok(None)
}

pub async fn root_outcome_group_id(pool: &PgPool, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM learning_outcome_groups \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND learning_outcome_group_id IS NULL AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn outcome_group_children(
    pool: &PgPool,
    group_id: i64,
) -> Result<(Vec<(i64, String)>, Vec<(i64, String)>), sqlx::Error> {
    let groups: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, COALESCE(title, '') FROM learning_outcome_groups \
         WHERE learning_outcome_group_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY lower(title) ASC, id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    let outcomes: Vec<(i64, String)> = sqlx::query_as(
        "SELECT lo.id, COALESCE(NULLIF(lo.display_name, ''), lo.short_description, '') \
         FROM content_tags ct \
         INNER JOIN learning_outcomes lo ON lo.id = ct.content_id \
         WHERE ct.associated_asset_type = 'LearningOutcomeGroup' AND ct.associated_asset_id = $1 \
           AND ct.content_type = 'LearningOutcome' AND ct.workflow_state <> 'deleted' \
         ORDER BY lower(lo.short_description) ASC, lo.id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    Ok((groups, outcomes))
}

// ---------------------------------------------------------------------------
// Asset ID mapping (`ContentMigration#asset_id_mapping`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct AssetMapRow {
    pub id: i64,
    pub migration_id: Option<String>,
    pub assignment_id: Option<i64>,
    pub url: Option<String>,
    pub media_entry_id: Option<String>,
    pub uuid: Option<String>,
}

pub async fn asset_map_dest_rows(
    pool: &PgPool,
    course_id: i64,
    asset_type: &str,
) -> Result<Vec<AssetMapRow>, sqlx::Error> {
    let sql = match asset_type {
        "Assignment" => {
            "SELECT id, migration_id, NULL::bigint AS assignment_id, NULL::text AS url, \
             NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM assignments WHERE context_type = 'Course' AND context_id = $1 \
               AND type = 'Assignment' AND migration_id IS NOT NULL"
        }
        "Announcement" => {
            "SELECT id, migration_id, assignment_id, NULL::text AS url, \
             NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 \
               AND type = 'Announcement' AND migration_id IS NOT NULL"
        }
        "Attachment" => {
            "SELECT id, migration_id, NULL::bigint AS assignment_id, NULL::text AS url, \
             media_entry_id, uuid \
             FROM attachments WHERE context_type = 'Course' AND context_id = $1 \
               AND migration_id IS NOT NULL"
        }
        "ContentTag" => {
            "SELECT id, migration_id, NULL::bigint AS assignment_id, NULL::text AS url, \
             NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM content_tags WHERE context_type = 'Course' AND context_id = $1 \
               AND migration_id IS NOT NULL"
        }
        "ContextModule" => {
            "SELECT id, migration_id, NULL::bigint AS assignment_id, NULL::text AS url, \
             NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM context_modules WHERE context_type = 'Course' AND context_id = $1 \
               AND migration_id IS NOT NULL"
        }
        "DiscussionTopic" => {
            "SELECT id, migration_id, assignment_id, NULL::text AS url, \
             NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 \
               AND type IS NULL AND migration_id IS NOT NULL"
        }
        "Quizzes::Quiz" => {
            "SELECT id, migration_id, assignment_id, NULL::text AS url, \
             NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM quizzes WHERE context_type = 'Course' AND context_id = $1 \
               AND migration_id IS NOT NULL"
        }
        "WikiPage" => {
            "SELECT id, migration_id, assignment_id, url, \
             NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM wiki_pages WHERE context_type = 'Course' AND context_id = $1 \
               AND migration_id IS NOT NULL"
        }
        _ => return Ok(Vec::new()),
    };
    sqlx::query_as(sql).bind(course_id).fetch_all(pool).await
}

pub async fn asset_map_source_rows(
    pool: &PgPool,
    source_course_id: i64,
    asset_type: &str,
) -> Result<Vec<AssetMapRow>, sqlx::Error> {
    let sql = match asset_type {
        "Assignment" => {
            "SELECT id, NULL::text AS migration_id, NULL::bigint AS assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM assignments WHERE context_type = 'Course' AND context_id = $1 AND type = 'Assignment'"
        }
        "Announcement" => {
            "SELECT id, NULL::text AS migration_id, assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type = 'Announcement'"
        }
        "Attachment" => {
            "SELECT id, NULL::text AS migration_id, NULL::bigint AS assignment_id, \
             NULL::text AS url, media_entry_id, uuid \
             FROM attachments WHERE context_type = 'Course' AND context_id = $1"
        }
        "ContentTag" => {
            "SELECT id, NULL::text AS migration_id, NULL::bigint AS assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM content_tags WHERE context_type = 'Course' AND context_id = $1"
        }
        "ContextModule" => {
            "SELECT id, NULL::text AS migration_id, NULL::bigint AS assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM context_modules WHERE context_type = 'Course' AND context_id = $1"
        }
        "DiscussionTopic" => {
            "SELECT id, NULL::text AS migration_id, assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 AND type IS NULL"
        }
        "Quizzes::Quiz" => {
            "SELECT id, NULL::text AS migration_id, assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM quizzes WHERE context_type = 'Course' AND context_id = $1"
        }
        "WikiPage" => {
            "SELECT id, NULL::text AS migration_id, assignment_id, \
             url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM wiki_pages WHERE context_type = 'Course' AND context_id = $1"
        }
        _ => return Ok(Vec::new()),
    };
    sqlx::query_as(sql).bind(source_course_id).fetch_all(pool).await
}

pub async fn source_context_module_tag_ids(
    pool: &PgPool,
    source_course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM content_tags \
         WHERE context_type = 'Course' AND context_id = $1 AND tag_type = 'context_module'",
    )
    .bind(source_course_id)
    .fetch_all(pool)
    .await
}

pub async fn blueprint_source_rows_for_mig_ids(
    pool: &PgPool,
    template_id: i64,
    asset_type: &str,
    mig_ids: &[String],
) -> Result<Vec<AssetMapRow>, sqlx::Error> {
    if mig_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = match asset_type {
        "Assignment" => {
            "SELECT t.content_id AS id, t.migration_id, NULL::bigint AS assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM master_courses_master_content_tags t \
             INNER JOIN assignments a ON a.id = t.content_id \
             WHERE t.master_template_id = $1 AND t.content_type = 'Assignment' AND t.migration_id = ANY($2)"
        }
        "Announcement" | "DiscussionTopic" => {
            "SELECT t.content_id AS id, t.migration_id, dt.assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM master_courses_master_content_tags t \
             INNER JOIN discussion_topics dt ON dt.id = t.content_id \
             WHERE t.master_template_id = $1 AND t.content_type = 'DiscussionTopic' AND t.migration_id = ANY($2)"
        }
        "Attachment" => {
            "SELECT t.content_id AS id, t.migration_id, NULL::bigint AS assignment_id, \
             NULL::text AS url, a.media_entry_id, a.uuid \
             FROM master_courses_master_content_tags t \
             INNER JOIN attachments a ON a.id = t.content_id \
             WHERE t.master_template_id = $1 AND t.content_type = 'Attachment' AND t.migration_id = ANY($2)"
        }
        "ContextModule" => {
            "SELECT t.content_id AS id, t.migration_id, NULL::bigint AS assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM master_courses_master_content_tags t \
             INNER JOIN context_modules cm ON cm.id = t.content_id \
             WHERE t.master_template_id = $1 AND t.content_type = 'ContextModule' AND t.migration_id = ANY($2)"
        }
        "Quizzes::Quiz" => {
            "SELECT t.content_id AS id, t.migration_id, q.assignment_id, \
             NULL::text AS url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM master_courses_master_content_tags t \
             INNER JOIN quizzes q ON q.id = t.content_id \
             WHERE t.master_template_id = $1 AND t.content_type = 'Quizzes::Quiz' AND t.migration_id = ANY($2)"
        }
        "WikiPage" => {
            "SELECT t.content_id AS id, t.migration_id, wp.assignment_id, \
             wp.url, NULL::text AS media_entry_id, NULL::text AS uuid \
             FROM master_courses_master_content_tags t \
             INNER JOIN wiki_pages wp ON wp.id = t.content_id \
             WHERE t.master_template_id = $1 AND t.content_type = 'WikiPage' AND t.migration_id = ANY($2)"
        }
        _ => return Ok(Vec::new()),
    };
    sqlx::query_as(sql)
        .bind(template_id)
        .bind(mig_ids)
        .fetch_all(pool)
        .await
}

/// Checks if a course or its account chain has any active external tools with `migration_selection` placement.
pub async fn migration_selection_external_tools(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    account_chain: &[i64],
) -> Result<Vec<(i64, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, settings FROM context_external_tools \
         WHERE workflow_state <> 'deleted' \
           AND ((context_type = $1 AND context_id = $2) \
                OR (context_type = 'Account' AND context_id = ANY($3))) \
           AND settings LIKE '%migration_selection%' \
         ORDER BY id ASC",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(account_chain)
    .fetch_all(pool)
    .await
}

/// `@context.assessment_question_banks.select([:title, :id]).active`, in
/// Postgres' unordered scan order like Rails' relation.
pub async fn course_question_banks_active(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title FROM assessment_question_banks \
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_missing_policy_enabled(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT missing_submission_deduction_enabled FROM late_policies WHERE course_id = $1 LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(val.unwrap_or(false))
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseFolderOptionRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_folder_id: Option<i64>,
}

pub async fn course_active_folders_by_position(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<CourseFolderOptionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_folder_id FROM folders \
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn user_has_any_admin_accounts(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_users WHERE user_id = $1 AND workflow_state = 'active')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `@current_user.adminable_accounts.any?`.
pub async fn user_has_adminable_accounts(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_users au JOIN accounts a ON a.id = au.account_id \
         WHERE au.user_id = $1 AND au.workflow_state = 'active' AND a.workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// The enrollment half of `manageable_courses(include_concluded: true).count`.
pub async fn enrollment_manageable_course_count(pool: &PgPool, user_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(DISTINCT c.id) FROM courses c \
         JOIN enrollments e ON e.course_id = c.id AND e.user_id = $1 \
           AND e.workflow_state IN ('active', 'completed') \
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
         JOIN enrollment_states es ON es.enrollment_id = e.id AND es.state IN ('active', 'completed') \
         WHERE c.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `@context.active_folders.by_position` (`ORDER BY name, position`):
/// `(id, name, parent_folder_id, position)`.
pub async fn course_active_folders_by_name(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String, Option<i64>, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_folder_id, position FROM folders \
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY name, position",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// One `content_shares` row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ContentShareRow {
    pub id: i64,
    pub name: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_id: i64,
    pub content_export_id: i64,
    pub sender_id: Option<i64>,
    pub read_state: String,
    pub r#type: String,
    pub root_account_id: Option<i64>,
}

const CS_COLS: &str =
    "id, name, created_at, updated_at, user_id, content_export_id, sender_id, read_state, type, root_account_id";

/// `user.{received,sent}_content_shares.by_date` (`created_at DESC`), one page, and the total.
pub async fn content_shares_page(
    pool: &PgPool,
    user_id: i64,
    share_type: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ContentShareRow>, i64), sqlx::Error> {
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM content_shares WHERE user_id = $1 AND type = $2")
            .bind(user_id)
            .bind(share_type)
            .fetch_one(pool)
            .await?;
    let rows = sqlx::query_as(&format!(
        "SELECT {CS_COLS} FROM content_shares WHERE user_id = $1 AND type = $2
         ORDER BY created_at DESC LIMIT $3 OFFSET $4"
    ))
    .bind(user_id)
    .bind(share_type)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok((rows, total))
}

/// `user.content_shares.find(id)`.
pub async fn content_share_for_user(
    pool: &PgPool,
    user_id: i64,
    id: i64,
) -> Result<Option<ContentShareRow>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {CS_COLS} FROM content_shares WHERE user_id = $1 AND id = $2"))
        .bind(user_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `SentContentShare#receivers`: the users of the export's received shares.
pub async fn content_share_receiver_ids(pool: &PgPool, content_export_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT users.id FROM users \
         INNER JOIN content_shares ON users.id = content_shares.user_id \
         INNER JOIN content_exports ON content_shares.content_export_id = content_exports.id \
         WHERE content_exports.id = $1 AND content_shares.type = 'ReceivedContentShare'",
    )
    .bind(content_export_id)
    .fetch_all(pool)
    .await
}

/// `SentContentShare#clone_for(receiver)` for additional receivers (`content_shares#add_users`).
pub async fn add_content_share_receivers(
    pool: &PgPool,
    sender_id: i64,
    content_export_id: i64,
    name: &str,
    root_account_id: Option<i64>,
    receiver_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for r in receiver_ids {
        sqlx::query(
            "INSERT INTO content_shares (name, created_at, updated_at, user_id, content_export_id, sender_id, read_state, type, root_account_id) \
             VALUES ($1, $2, $2, $3, $4, $5, 'unread', 'ReceivedContentShare', $6)",
        )
        .bind(name)
        .bind(now)
        .bind(r)
        .bind(content_export_id)
        .bind(sender_id)
        .bind(root_account_id)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn update_content_share_read_state(
    pool: &PgPool,
    id: i64,
    read_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE content_shares SET read_state = $2, updated_at = $3 WHERE id = $1")
        .bind(id)
        .bind(read_state)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_content_share(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM content_shares WHERE id = $1").bind(id).execute(pool).await?;
    Ok(())
}

/// The not-deleted content a share points at (`ContentShare::TYPE_TO_CLASS`):
/// `(context_type, context_id, Context.asset_name, context_module_id)`. Module
/// items must be `context_module` tags.
pub async fn share_content(
    pool: &PgPool,
    content_type: &str,
    id: i64,
) -> Result<Option<(Option<String>, Option<i64>, String, Option<i64>)>, sqlx::Error> {
    let sql = match content_type {
        "assignment" => "SELECT context_type, context_id, COALESCE(NULLIF(title, ''), ''), NULL::bigint FROM assignments WHERE id = $1 AND workflow_state <> 'deleted'",
        "attachment" => "SELECT context_type, context_id, COALESCE(NULLIF(display_name, ''), ''), NULL::bigint FROM attachments WHERE id = $1 AND file_state <> 'deleted'",
        "discussion_topic" => "SELECT context_type, context_id, COALESCE(NULLIF(title, ''), ''), NULL::bigint FROM discussion_topics WHERE id = $1 AND workflow_state <> 'deleted'",
        "page" => "SELECT context_type, context_id, COALESCE(NULLIF(title, ''), ''), NULL::bigint FROM wiki_pages WHERE id = $1 AND workflow_state <> 'deleted'",
        "quiz" => "SELECT context_type, context_id, COALESCE(NULLIF(title, ''), ''), NULL::bigint FROM quizzes WHERE id = $1 AND workflow_state <> 'deleted'",
        "module" => "SELECT context_type, context_id, COALESCE(name, ''), NULL::bigint FROM context_modules WHERE id = $1 AND workflow_state <> 'deleted'",
        "module_item" => "SELECT context_type, context_id, COALESCE(NULLIF(title, ''), ''), context_module_id FROM content_tags WHERE id = $1 AND workflow_state <> 'deleted' AND tag_type = 'context_module'",
        _ => return Ok(None),
    };
    sqlx::query_as(sql).bind(id).fetch_optional(pool).await
}

/// `(COALESCE(horizon_course, false), account_id)` for `Course#horizon_course?`.
pub async fn course_horizon_info(pool: &PgPool, course_id: i64) -> Result<Option<(bool, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT COALESCE(horizon_course, false), account_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// `user.sent_content_shares.create(...)`, then `clone_for(receiver)` for each receiver.
pub async fn create_content_shares(
    pool: &PgPool,
    sender_id: i64,
    content_export_id: i64,
    name: &str,
    root_account_id: Option<i64>,
    receiver_ids: &[i64],
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let sent: i64 = sqlx::query_scalar(
        "INSERT INTO content_shares (name, created_at, updated_at, user_id, content_export_id, sender_id, read_state, type, root_account_id) \
         VALUES ($1, $2, $2, $3, $4, NULL, 'read', 'SentContentShare', $5) RETURNING id",
    )
    .bind(name)
    .bind(now)
    .bind(sender_id)
    .bind(content_export_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await?;
    for r in receiver_ids {
        sqlx::query(
            "INSERT INTO content_shares (name, created_at, updated_at, user_id, content_export_id, sender_id, read_state, type, root_account_id) \
             VALUES ($1, $2, $2, $3, $4, $5, 'unread', 'ReceivedContentShare', $6)",
        )
        .bind(name)
        .bind(now)
        .bind(r)
        .bind(content_export_id)
        .bind(sender_id)
        .bind(root_account_id)
        .execute(pool)
        .await?;
    }
    Ok(sent)
}

/// `context.root_account_id` for a course, group or account context.
pub async fn context_root_account_id(pool: &PgPool, context_type: &str, id: i64) -> Result<Option<i64>, sqlx::Error> {
    let sql = match context_type {
        "Course" => "SELECT root_account_id FROM courses WHERE id = $1",
        "Group" => "SELECT root_account_id FROM groups WHERE id = $1",
        "Account" => "SELECT COALESCE(root_account_id, id) FROM accounts WHERE id = $1",
        _ => return Ok(None),
    };
    let v: Option<Option<i64>> = sqlx::query_scalar(sql).bind(id).fetch_optional(pool).await?;
    Ok(v.flatten())
}

/// Users `api_find_all(User, ids)` finds among plain numeric ids.
pub async fn existing_user_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1) ORDER BY id")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn course_root_account_id(pool: &PgPool, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// Row for rendering `content_exports/index.html.erb`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WebExportPageRow {
    pub id: i64,
    pub export_type: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub attachment_id: Option<i64>,
    pub attachment_uuid: Option<String>,
    pub has_content_share: bool,
}

/// `content_exports_visible_to(user).without_epub.active.not_for_copy.order(created_at DESC)`
/// plus `running.first.try(:id)` for `content_exports#index`.
pub async fn web_export_page_rows(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    user_id: i64,
    is_admin: bool,
) -> Result<(Vec<WebExportPageRow>, Option<i64>), sqlx::Error> {
    let vis_clause = if context_type == "User" || !is_admin {
        if context_type == "User" {
            "ce.user_id = $3"
        } else {
            "ce.export_type IN ('zip', 'user_data') AND ce.user_id = $3"
        }
    } else {
        "(ce.export_type NOT IN ('zip', 'user_data') OR ce.user_id = $3)"
    };
    let rows: Vec<WebExportPageRow> = sqlx::query_as(&format!(
        "SELECT ce.id, ce.export_type, ce.workflow_state, ce.created_at, \
                a.id AS attachment_id, a.uuid AS attachment_uuid, \
                EXISTS(SELECT 1 FROM content_shares cs WHERE cs.user_id = ce.user_id AND cs.content_export_id = ce.id) AS has_content_share \
         FROM content_exports ce \
         LEFT JOIN epub_exports ee ON ee.content_export_id = ce.id \
         LEFT JOIN attachments a ON a.id = ce.attachment_id \
         WHERE ce.context_type = $1 AND ce.context_id = $2 \
           AND ({vis_clause}) \
           AND ee.id IS NULL \
           AND ce.workflow_state <> 'deleted' \
           AND COALESCE(ce.export_type, '') NOT IN ('course_copy', 'master_course_copy') \
         ORDER BY ce.created_at DESC"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let running_id: Option<i64> = sqlx::query_scalar(&format!(
        "SELECT ce.id \
         FROM content_exports ce \
         LEFT JOIN epub_exports ee ON ee.content_export_id = ce.id \
         WHERE ce.context_type = $1 AND ce.context_id = $2 \
           AND ({vis_clause}) \
           AND ee.id IS NULL \
           AND ce.workflow_state IN ('created', 'exporting') \
         ORDER BY ce.id ASC LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok((rows, running_id))
}

/// Whether `Course#can_use_global_identifiers?` is false (a prior CC export used local ids).
pub async fn course_has_local_id_cc_export(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM content_exports \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND export_type IN ('common_cartridge', 'course_copy', 'master_course_copy') \
           AND global_identifiers = false)",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `context.assessment_question_banks.where(migration_id:).first&.title`.
pub async fn find_question_bank_title_by_migration_id(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    migration_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<Option<String>> = sqlx::query_scalar(
        "SELECT title FROM assessment_question_banks \
         WHERE context_type = $1 AND context_id = $2 AND migration_id = $3 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(migration_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.flatten())
}

/// `context.assessment_question_banks.where(id:).first&.title`.
pub async fn find_question_bank_title_by_id(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    bank_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<Option<String>> = sqlx::query_scalar(
        "SELECT title FROM assessment_question_banks \
         WHERE context_type = $1 AND context_id = $2 AND id = $3 LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(bank_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.flatten())
}

/// Whether a course has any `content_exports` row.
pub async fn course_has_content_exports(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM content_exports WHERE context_type = 'Course' AND context_id = $1)",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `Courses::ExportWarnings#export_warnings` inputs: the course's grading
/// standard is inactive; an active assignment's grading standard is inactive.
pub async fn course_export_warning_flags(pool: &PgPool, course_id: i64) -> Result<(bool, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT
           EXISTS (SELECT 1 FROM courses c JOIN grading_standards g ON g.id = c.grading_standard_id
                   WHERE c.id = $1 AND g.workflow_state <> 'active'),
           EXISTS (SELECT 1 FROM assignments a JOIN grading_standards g ON g.id = a.grading_standard_id
                   WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
                     AND g.workflow_state <> 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `course.quizzes.active` (`order(:lock_at, :title, :id)`): (id, title).
pub async fn course_active_quiz_titles(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title FROM quizzes
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY lock_at, title, id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Whether a user has any `content_exports` row (`context_type = 'User'`).
pub async fn user_has_content_exports(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM content_exports WHERE context_type = 'User' AND context_id = $1)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether a user has any non-deleted `submissions` row (`@current_user.submissions.exists?`).
pub async fn user_has_submissions(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM submissions WHERE user_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `course.web_zip_exports.visible_to(user).order(created_at: :desc)`.
pub async fn course_web_zip_exports(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<EpubExportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_export_id, course_id, user_id, workflow_state, created_at, updated_at \
         FROM epub_exports WHERE course_id = $1 AND type = 'WebZipExport' AND user_id = $2 \
         ORDER BY created_at DESC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `course.web_zip_exports.where(id:).first`.
pub async fn find_web_zip_export(pool: &PgPool, course_id: i64, id: i64) -> Result<Option<EpubExportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_export_id, course_id, user_id, workflow_state, created_at, updated_at \
         FROM epub_exports WHERE course_id = $1 AND type = 'WebZipExport' AND id = $2 ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Lti::ContextToolFinder.all_tools_for(context, placements:
/// :migration_selection)` over the context, the course above it (a group's)
/// and its account chain, in its order:
/// `best_unicode_collation_key(name)` (`collation`, an ICU collation name
/// from `api::locale::collation`), then `id`.
pub async fn migration_selection_tools(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    course_id: Option<i64>,
    account_ids: &[i64],
    collation: &'static str,
) -> Result<Vec<crate::page_env_store::ExternalToolRow>, sqlx::Error> {
    debug_assert!(collation.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let sql = format!(
        "SELECT * FROM (
           SELECT DISTINCT t.id, t.context_type, t.context_id, t.name, t.url, t.description,
                  t.settings, t.workflow_state, t.tool_id, t.developer_key_id,
                  t.is_rce_favorite, t.lti_version
           FROM context_external_tools t
           JOIN context_external_tool_placements p
             ON p.context_external_tool_id = t.id
           WHERE t.workflow_state NOT IN ('deleted', 'disabled')
             AND p.placement_type::text = 'migration_selection'
             AND (
               (t.context_type = $1 AND t.context_id = $2)
               OR (t.context_type = 'Course' AND t.context_id = $4)
               OR (t.context_type = 'Account' AND t.context_id = ANY($3))
             )
         ) t
         ORDER BY (t.name COLLATE public.\"{collation}\"), t.id"
    );
    sqlx::query_as(&sql).bind(context_type).bind(context_id).bind(account_ids).bind(course_id).fetch_all(pool).await
}

/// `Assignment.find_by(id:)` for a Quizzes 2 retry: its `assignment_group`
/// (when that row exists) and `position`.
pub async fn failed_quizzes2_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(Option<i64>, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, a.position FROM assignments a
         LEFT JOIN assignment_groups g ON g.id = a.assignment_group_id
         WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}
