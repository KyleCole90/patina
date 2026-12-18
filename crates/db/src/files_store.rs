//! Database rows and queries for `attachments`, `folders`, `usage_rights`,
//! `attachment_upload_statuses`, `attachment_associations`, `canvadocs`,
//! `master_courses_*`, and the cross-table reads needed by the `files` group
//! and shared piece 8 (file storage & uploads).

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

pub const MINIMUM_SIZE_FOR_QUOTA: i64 = 512;
pub const DEFAULT_COURSE_QUOTA: i64 = 500_000_000;
pub const DEFAULT_USER_QUOTA: i64 = 50_000_000;
pub const DEFAULT_GROUP_QUOTA: i64 = 50_000_000;

/// Full `attachments` row for serialization, download, upload, and updates.
#[derive(Clone, Debug, FromRow)]
pub struct AttachmentRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub size: Option<i64>,
    pub folder_id: Option<i64>,
    pub content_type: Option<String>,
    pub filename: Option<String>,
    pub uuid: Option<String>,
    pub display_name: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub workflow_state: Option<String>,
    pub user_id: Option<i64>,
    pub locked: Option<bool>,
    pub file_state: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub position: Option<i32>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub could_be_locked: Option<bool>,
    pub root_attachment_id: Option<i64>,
    pub cloned_item_id: Option<i64>,
    pub migration_id: Option<String>,
    pub namespace: Option<String>,
    pub media_entry_id: Option<String>,
    pub md5: Option<String>,
    pub encoding: Option<String>,
    pub replacement_attachment_id: Option<i64>,
    pub usage_rights_id: Option<i64>,
    pub modified_at: Option<NaiveDateTime>,
    pub instfs_uuid: Option<String>,
    pub root_account_id: Option<i64>,
    pub category: String,
    pub visibility_level: String,
    pub only_visible_to_overrides: bool,
}

/// Full `folders` row.
#[derive(Clone, Debug, FromRow)]
pub struct FolderRow {
    pub id: i64,
    pub name: Option<String>,
    pub full_name: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub parent_folder_id: Option<i64>,
    pub workflow_state: String,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub deleted_at: Option<NaiveDateTime>,
    pub locked: Option<bool>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub position: Option<i32>,
    pub submission_context_code: Option<String>,
    pub unique_type: Option<String>,
    pub root_account_id: Option<i64>,
    pub cloned_item_id: Option<i64>,
}

pub(crate) fn returned_folder(scope: &crate::shards::WriteScope, mut f: FolderRow) -> Result<FolderRow, sqlx::Error> {
    f.id = scope.returned(f.id)?;
    f.context_id = scope.returned(f.context_id)?;
    f.parent_folder_id = scope.returned_opt(f.parent_folder_id)?;
    f.root_account_id = scope.returned_opt(f.root_account_id)?;
    f.cloned_item_id = scope.returned_opt(f.cloned_item_id)?;
    Ok(f)
}

fn returned_attachment(scope: &crate::shards::WriteScope, mut a: AttachmentRow) -> Result<AttachmentRow, sqlx::Error> {
    a.id = scope.returned(a.id)?;
    a.context_id = scope.returned_opt(a.context_id)?;
    a.folder_id = scope.returned_opt(a.folder_id)?;
    a.user_id = scope.returned_opt(a.user_id)?;
    a.root_attachment_id = scope.returned_opt(a.root_attachment_id)?;
    a.cloned_item_id = scope.returned_opt(a.cloned_item_id)?;
    a.replacement_attachment_id = scope.returned_opt(a.replacement_attachment_id)?;
    a.usage_rights_id = scope.returned_opt(a.usage_rights_id)?;
    a.root_account_id = scope.returned_opt(a.root_account_id)?;
    Ok(a)
}

/// `usage_rights` row.
#[derive(Clone, Debug, FromRow)]
pub struct UsageRightsRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub use_justification: String,
    pub license: String,
    pub legal_copyright: Option<String>,
}

/// Minimal `courses` row for `files` / `folders` / `usage_rights` routes.
#[derive(Clone, Debug, FromRow)]
pub struct FileCourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub storage_quota: Option<i64>,
    pub settings: Option<String>,
    pub locale: Option<String>,
}

/// Minimal `groups` row for `files` / `folders` / `usage_rights` routes.
#[derive(Clone, Debug, FromRow)]
pub struct FileGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub storage_quota: Option<i64>,
}

/// Minimal `users` row for `files` / `folders` / `usage_rights` routes.
#[derive(Clone, Debug, FromRow)]
pub struct FileUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub storage_quota: Option<i64>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
}

/// Minimal `accounts` row for quota / namespace / settings resolution.
#[derive(Clone, Debug, FromRow)]
pub struct FileAccountRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub storage_quota: Option<i64>,
    pub default_storage_quota: Option<i64>,
    pub default_user_storage_quota: Option<i64>,
    pub default_group_storage_quota: Option<i64>,
    pub settings: Option<String>,
    pub default_locale: Option<String>,
}

const ATTACHMENT_COLS: &str = "id, context_id, context_type, size, folder_id, content_type,
    filename, uuid, display_name, created_at, updated_at, workflow_state, user_id, locked,
    file_state, deleted_at, position, lock_at, unlock_at, could_be_locked, root_attachment_id,
    cloned_item_id, migration_id, namespace, media_entry_id, md5, encoding,
    replacement_attachment_id, usage_rights_id, modified_at, instfs_uuid, root_account_id,
    category, visibility_level, only_visible_to_overrides";

const FOLDER_COLS: &str = "id, name, full_name, context_id, context_type, parent_folder_id,
    workflow_state, created_at, updated_at, deleted_at, locked, lock_at, unlock_at, position,
    submission_context_code, unique_type, root_account_id, cloned_item_id";

// ---------------------------------------------------------------------------
// Attachment queries
// ---------------------------------------------------------------------------

pub async fn attachment_by_id(pool: &PgPool, id: i64) -> Result<Option<AttachmentRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ATTACHMENT_COLS} FROM attachments WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn attachments_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<AttachmentRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {ATTACHMENT_COLS} FROM attachments WHERE id = ANY($1)"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn attachment_by_id_and_uuid(
    pool: &PgPool,
    id: i64,
    uuid: &str,
) -> Result<Option<AttachmentRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ATTACHMENT_COLS} FROM attachments WHERE id = $1 AND uuid = $2"
    ))
    .bind(id)
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

pub async fn attachment_by_migration_id(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    migration_id: &str,
) -> Result<Option<AttachmentRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ATTACHMENT_COLS} FROM attachments
         WHERE context_type = $1 AND context_id = $2
           AND file_state <> 'deleted' AND migration_id = $3
         LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(migration_id)
    .fetch_optional(pool)
    .await
}

/// Follows `replacement_attachment_id` (matching `Attachment::FindInContextAssociation`).
pub async fn attachment_or_replacement(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<AttachmentRow>, sqlx::Error> {
    let Some(att) = sqlx::query_as::<_, AttachmentRow>(&format!(
        "SELECT {ATTACHMENT_COLS} FROM attachments
         WHERE id = $1 AND context_type = $2 AND context_id = $3"
    ))
    .bind(id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    if att.file_state.as_deref() != Some("deleted") {
        return Ok(Some(att));
    }
    if let Some(rep_id) = att.replacement_attachment_id {
        if let Some(rep) = sqlx::query_as::<_, AttachmentRow>(&format!(
            "SELECT {ATTACHMENT_COLS} FROM attachments
             WHERE id = $1 AND context_type = $2 AND context_id = $3
               AND file_state IN ('available', 'hidden')"
        ))
        .bind(rep_id)
        .bind(context_type)
        .bind(context_id)
        .fetch_optional(pool)
        .await?
        {
            return Ok(Some(rep));
        }
    }
    Ok(Some(att))
}

/// Checks if a related attachment (sharing `root_attachment_id` or `cloned_item_id`) has `uuid`.
pub async fn related_attachment_has_uuid(
    pool: &PgPool,
    att: &AttachmentRow,
    uuid: &str,
) -> Result<bool, sqlx::Error> {
    let root_id = att.root_attachment_id.unwrap_or(att.id);
    if let Some(cid) = att.cloned_item_id {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(
                SELECT 1 FROM attachments
                WHERE uuid = $1 AND (id = $2 OR root_attachment_id = $2 OR cloned_item_id = $3)
             )",
        )
        .bind(uuid)
        .bind(root_id)
        .bind(cid)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(
                SELECT 1 FROM attachments
                WHERE uuid = $1 AND (id = $2 OR root_attachment_id = $2)
             )",
        )
        .bind(uuid)
        .bind(root_id)
        .fetch_one(pool)
        .await
    }
}

/// Attachments that have at least one row in `attachment_upload_statuses` (upload_status == "failed").
pub async fn failed_upload_attachment_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT attachment_id FROM attachment_upload_statuses
         WHERE attachment_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// `canvadocs.document_id` by `attachment_id`.
pub async fn canvadoc_document_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT attachment_id, document_id FROM canvadocs
         WHERE attachment_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(aid, doc)| doc.map(|d| (aid, d)))
        .collect())
}

/// `Canvadocs.enabled?` (`PluginSetting.settings_for_plugin(:canvadocs)` truthy).
pub async fn canvadocs_plugin_enabled(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT settings IS NOT NULL AND NOT COALESCE(disabled, false)
         FROM plugin_settings
         WHERE name = 'canvadocs'
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(val.unwrap_or(false))
}

/// `PluginSetting.settings_for_plugin(:inst_fs)` enabled check for `InstFS.enabled?`.
pub async fn instfs_plugin_enabled(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT NOT COALESCE(disabled, false)
         FROM plugin_settings
         WHERE name = 'inst_fs'
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(val.unwrap_or(false))
}

/// Persist InstFS direct-upload metadata (`Attachments::Storage.store_for_attachment`).
pub async fn mark_attachment_instfs_uploaded(
    pool: &PgPool,
    id: i64,
    instfs_uuid: &str,
    digest: &str,
    size: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE attachments
         SET instfs_uuid = $2, md5 = $3, size = $4,
             workflow_state = 'processed', updated_at = $5
         WHERE id = $1",
    )
    .bind(id)
    .bind(instfs_uuid)
    .bind(digest)
    .bind(size)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Folder IDs among `ids` where `folder.for_submissions? || folder.for_student_annotation_documents?`.
pub async fn canvadoc_submission_folder_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashSet<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM folders
         WHERE id = ANY($1)
           AND (submission_context_code IS NOT NULL OR unique_type = 'student annotation documents')",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct FileDuration {
    pub attachment_id: i64,
    pub account_id: i64,
    pub id: i64,
    pub seconds: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// Only Horizon courses serialize an attachment duration. The account
/// feature flag is checked by the serializer together with its other flags.
pub async fn attachment_durations(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, FileDuration>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query_as::<_, FileDuration>(
        "SELECT d.attachment_id, c.account_id, d.id, trunc(extract(epoch from d.duration))::bigint AS seconds,
                d.created_at, d.updated_at
         FROM estimated_durations d
         JOIN attachments a ON a.id = d.attachment_id AND a.context_type = 'Course'
         JOIN courses c ON c.id = a.context_id AND c.horizon_course
         WHERE d.attachment_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|row| (row.attachment_id, row)).collect())
}

/// `usage_rights` rows by ids.
pub async fn usage_rights_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, UsageRightsRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<UsageRightsRow> = sqlx::query_as(
        "SELECT id, context_id, context_type, use_justification, license, legal_copyright
         FROM usage_rights
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

/// Submission IDs associated with an attachment via `attachment_associations`.
pub async fn submission_ids_for_attachment(
    pool: &PgPool,
    attachment_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT context_id FROM attachment_associations
         WHERE attachment_id = $1 AND context_type = 'Submission' AND context_id IS NOT NULL",
    )
    .bind(attachment_id)
    .fetch_all(pool)
    .await
}

/// Checks if a submission includes an attachment (by `attachment_ids` CSV or `attachment_associations`).
pub async fn submission_includes_attachment(
    pool: &PgPool,
    submission_id: i64,
    attachment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM attachment_associations
            WHERE context_type = 'Submission' AND context_id = $1 AND attachment_id = $2
         ) OR EXISTS(
            SELECT 1 FROM submissions
            WHERE id = $1 AND workflow_state <> 'deleted'
              AND ($2 = ANY(regexp_split_to_array(NULLIF(attachment_ids, ''), ',')::bigint[]))
         )",
    )
    .bind(submission_id)
    .bind(attachment_id)
    .fetch_one(pool)
    .await
}

/// Checks if a course is a master course or child blueprint course.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlueprintStatus {
    None,
    Master,
    Child,
}

pub async fn course_blueprint_status(
    pool: &PgPool,
    course_id: i64,
) -> Result<BlueprintStatus, sqlx::Error> {
    let is_master: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM master_courses_master_templates
            WHERE course_id = $1 AND workflow_state <> 'deleted' AND full_course IS TRUE
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if is_master {
        return Ok(BlueprintStatus::Master);
    }
    let is_child: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM master_courses_child_subscriptions
            WHERE child_course_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if is_child {
        return Ok(BlueprintStatus::Child);
    }
    Ok(BlueprintStatus::None)
}

/// Checks if an attachment is restricted by a master course (`editing_restricted?(:any)`).
pub async fn attachment_master_restrictions(
    pool: &PgPool,
    migration_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT restrictions FROM master_courses_master_content_tags
         WHERE migration_id = $1 LIMIT 1",
    )
    .bind(migration_id)
    .fetch_optional(pool)
    .await
    .map(|o| o.flatten())
}

/// `MasterTemplate.full_template_for(course)`: `active.for_full_course.first`.
pub async fn full_master_template_id(pool: &PgPool, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM master_courses_master_templates
         WHERE course_id = $1 AND workflow_state = 'active' AND full_course IS TRUE
         ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `(migration_id, restrictions)` of master content tags, in one template or any.
pub async fn master_content_tag_restrictions(
    pool: &PgPool,
    template_id: Option<i64>,
    migration_ids: &[String],
) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    if migration_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT migration_id, restrictions FROM master_courses_master_content_tags
         WHERE migration_id = ANY($1) AND ($2::bigint IS NULL OR master_template_id = $2)",
    )
    .bind(migration_ids)
    .bind(template_id)
    .fetch_all(pool)
    .await
}

/// `MasterCourses::FolderHelper.locked_folder_ids_for_course`'s pairs:
/// distinct `(folder_id, restrictions)` of the course's live blueprint-synced files.
pub async fn child_course_folder_restrictions(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(Option<i64>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT a.folder_id, t.restrictions FROM attachments a
         INNER JOIN master_courses_master_content_tags t ON a.migration_id = t.migration_id
         WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.file_state <> 'deleted'
           AND a.migration_id IS NOT NULL AND a.migration_id LIKE 'mastercourse_%'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// The folders and all their ancestors.
pub async fn folders_with_ancestors(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "WITH RECURSIVE t AS (
           SELECT id, parent_folder_id FROM folders WHERE id = ANY($1)
           UNION
           SELECT f.id, f.parent_folder_id FROM folders f INNER JOIN t ON f.id = t.parent_folder_id
         ) SELECT DISTINCT id FROM t",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Folder queries
// ---------------------------------------------------------------------------

pub async fn folder_by_id(pool: &PgPool, id: i64) -> Result<Option<FolderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {FOLDER_COLS} FROM folders WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn folders_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<FolderRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {FOLDER_COLS} FROM folders WHERE id = ANY($1)"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn active_folder_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    folder_id: i64,
) -> Result<Option<FolderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE id = $1 AND context_type = $2 AND context_id = $3
           AND workflow_state <> 'deleted'"
    ))
    .bind(folder_id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// `Folder.root_folder_name_for_context(context)`
pub fn root_folder_name(context_type: &str) -> &'static str {
    match context_type {
        "Course" => "course files",
        "User" => "my files",
        _ => "files",
    }
}

/// `Folder#populate_root_account_id`: 0 for a user's folders, else the
/// context's root account (an account root is its own).
pub fn folder_root_account_id(context_type: &str, root_account_id: i64) -> i64 {
    if context_type == "User" { 0 } else { root_account_id }
}

/// `touch_context` (after_save, after commit): the context's `updated_at`.
pub async fn touch_context(pool: &PgPool, context_type: &str, context_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let table = match context_type {
        "Course" => "courses",
        "User" => "users",
        "Group" => "groups",
        "Account" => "accounts",
        "Assignment" => "assignments",
        "AssessmentQuestion" => "assessment_questions",
        "Quizzes::Quiz" => "quizzes",
        _ => return Ok(()),
    };

    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let __res = {    sqlx::query(&format!("UPDATE {table} SET updated_at = $2 WHERE id = $1"))
        .bind(scope.stored(context_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Folder.get_or_create_root_folder_for(context, name)`
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn get_or_create_root_folder(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<FolderRow, sqlx::Error> {
    let name = root_folder_name(context_type);
    if let Some(existing) = sqlx::query_as::<_, FolderRow>(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND parent_folder_id IS NULL AND name = $3
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(name)
    .fetch_optional(pool)
    .await?
    {
        return Ok(existing);
    }

    // `folder.insert`: only the given columns (no position or locked), the
    // before_create root account, and after_save's `touch_context`
    let inserted = { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __r = sqlx::query_as::<_, FolderRow>(&format!(
        "INSERT INTO folders
            (name, full_name, context_type, context_id,
             workflow_state, root_account_id, created_at, updated_at)
         VALUES ($1, $1, $2, $3, 'visible', $4, $5, $5)
         ON CONFLICT DO NOTHING
         RETURNING {FOLDER_COLS}"
    ))
    .bind(name)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored(folder_root_account_id(context_type, root_account_id))?)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?; let __r = __r.map(|f| returned_folder(&scope, f)).transpose()?; scope.tx.commit().await?; __r };

    if let Some(f) = inserted {
        touch_context(pool, context_type, context_id, now).await?;
        return Ok(f);
    }

    sqlx::query_as::<_, FolderRow>(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND parent_folder_id IS NULL AND name = $3
           AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(name)
    .fetch_one(pool)
    .await
}

/// `User#initialize_default_folder(name)`: the user's first active folder
/// with that name, else a new one under `my files` (`create!`:
/// acts_as_list's bottom position among the siblings, root account 0, and
/// `touch_context` on the user).
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn user_default_folder(pool: &PgPool, user_id: i64, name: &str, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM folders
         WHERE context_id = $1 AND context_type = 'User' AND workflow_state <> 'deleted' AND name = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(user_id)
    .bind(name)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    let root = get_or_create_root_folder(pool, "User", user_id, 0, now).await?;
    let id = { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO folders
           (name, full_name, context_id, context_type, parent_folder_id,
            workflow_state, position, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, 'User', $4, 'visible',
                 (SELECT COALESCE(MAX(position), 0) + 1 FROM folders WHERE parent_folder_id = $4), 0, $5, $5)
         RETURNING id",
    )
    .bind(name)
    .bind(format!("{}/{name}", root.full_name.as_deref().unwrap_or("my files")))
    .bind(scope.stored(user_id)?)
    .bind(scope.stored(root.id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
    touch_context(pool, "User", user_id, now).await?;
    Ok(id)
}

/// `Folder.unfiled_folder(context)`
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn get_or_create_unfiled_folder(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<FolderRow, sqlx::Error> {
    let root =
        get_or_create_root_folder(pool, context_type, context_id, root_account_id, now).await?;
    if let Some(existing) = sqlx::query_as::<_, FolderRow>(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND parent_folder_id = $3 AND workflow_state = 'visible'
           AND name SIMILAR TO 'unfiled(\\s\\d+)?'
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(root.id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(existing);
    }
    let pos = next_folder_position(pool, root.id).await?;
    let full_name = format!("{}/unfiled", root.name.as_deref().unwrap_or(""));
    // `save!`: locked stays NULL; after_save `touch_context`
    let f = { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __r = sqlx::query_as::<_, FolderRow>(&format!(
        "INSERT INTO folders
            (name, full_name, context_type, context_id, parent_folder_id,
             workflow_state, locked, position, root_account_id, created_at, updated_at)
         VALUES ('unfiled', $1, $2, $3, $4, 'visible', NULL, $5, $6, $7, $7)
         RETURNING {FOLDER_COLS}"
    ))
    .bind(full_name)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored(root.id)?)
    .bind(pos)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = returned_folder(&scope, __r)?; scope.tx.commit().await?; __r };
    touch_context(pool, context_type, context_id, now).await?;
    Ok(f)
}

/// `Folder.unique_folder(context, unique_type, default_name)`
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn get_or_create_unique_folder(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    unique_type: &str,
    default_name: &str,
    now: NaiveDateTime,
) -> Result<FolderRow, sqlx::Error> {
    if let Some(existing) = sqlx::query_as::<_, FolderRow>(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND workflow_state <> 'deleted' AND unique_type = $3
         LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(unique_type)
    .fetch_optional(pool)
    .await?
    {
        return Ok(existing);
    }
    let root =
        get_or_create_root_folder(pool, context_type, context_id, root_account_id, now).await?;
    let name = deduplicate_folder_name(pool, root.id, default_name, None).await?;
    let full_name = format!("{}/{name}", root.full_name.as_deref().unwrap_or(""));
    let pos = next_folder_position(pool, root.id).await?;
    let inserted = { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __r = sqlx::query_as::<_, FolderRow>(&format!(
        "INSERT INTO folders
            (name, full_name, context_type, context_id, parent_folder_id,
             workflow_state, locked, position, unique_type, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, 'hidden', CASE WHEN $7 = 'student annotation documents' THEN NULL ELSE false END, $6, $7, $8, $9, $9)
         ON CONFLICT DO NOTHING
         RETURNING {FOLDER_COLS}"
    ))
    .bind(&name)
    .bind(&full_name)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored(root.id)?)
    .bind(pos)
    .bind(unique_type)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_optional(&mut *scope.tx)
    .await?; let __r = __r.map(|f| returned_folder(&scope, f)).transpose()?; scope.tx.commit().await?; __r };
    if let Some(f) = inserted {
        return Ok(f);
    }
    sqlx::query_as::<_, FolderRow>(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND workflow_state <> 'deleted' AND unique_type = $3
         LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(unique_type)
    .fetch_one(pool)
    .await
}

/// `Folder.assert_path(path, context)`
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn assert_folder_path(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    path: &str,
    now: NaiveDateTime,
) -> Result<FolderRow, sqlx::Error> {
    assert_folder_path_hidden(pool, context_type, context_id, root_account_id, path, false, now).await
}

/// `Folder.assert_path(path, context) { |f| f.hidden = true }` when
/// `hidden`: the block marks each folder it creates.
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn assert_folder_path_hidden(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    path: &str,
    hidden: bool,
    now: NaiveDateTime,
) -> Result<FolderRow, sqlx::Error> {
    assert_path(pool, context_type, context_id, root_account_id, path, hidden, false, now).await
}

/// UserMerge excludes submission folders even when the names match.
pub async fn assert_user_file_path(
    pool: &PgPool, user: i64, path: &str, now: NaiveDateTime,
) -> Result<FolderRow, sqlx::Error> {
    assert_path(pool, "User", user, 0, path, false, true, now).await
}

#[allow(clippy::too_many_arguments)]
async fn assert_path(
    pool: &PgPool, context_type: &str, context_id: i64, root_account_id: i64,
    path: &str, hidden: bool, exclude_submissions: bool, now: NaiveDateTime,
) -> Result<FolderRow, sqlx::Error> {
    let mut current =
        get_or_create_root_folder(pool, context_type, context_id, root_account_id, now).await?;
    let mut parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.first().copied() == current.name.as_deref() {
        parts.remove(0);
    }
    for seg in parts {
        let existing = sqlx::query_as::<_, FolderRow>(&format!(
            "SELECT {FOLDER_COLS} FROM folders
             WHERE parent_folder_id = $1 AND name = $2 AND workflow_state <> 'deleted'
               AND (NOT $3 OR submission_context_code IS NULL)
             ORDER BY id ASC LIMIT 1"
        ))
        .bind(current.id)
        .bind(seg)
        .bind(exclude_submissions)
        .fetch_optional(pool)
        .await?;
        if let Some(f) = existing {
            current = f;
        } else {
            let clean = seg.trim().replace('/', "_");
            let clean = if clean.is_empty() {
                "New Folder".to_string()
            } else {
                clean
            };
            let name = deduplicate_folder_name(pool, current.id, &clean, None).await?;
            let full_name = format!(
                "{}/{name}",
                current.full_name.as_deref().unwrap_or("")
            );
            let pos = next_folder_position(pool, current.id).await?;
            let ws = if hidden || current.workflow_state == "hidden" {
                "hidden"
            } else {
                "visible"
            };
            current = { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __r = sqlx::query_as::<_, FolderRow>(&format!(
                "INSERT INTO folders
                    (name, full_name, context_type, context_id, parent_folder_id,
                     workflow_state, position, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)
                 RETURNING {FOLDER_COLS}"
            ))
            .bind(&name)
            .bind(&full_name)
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(scope.stored(current.id)?)
            .bind(ws)
            .bind(pos)
            .bind(scope.stored(root_account_id)?)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = returned_folder(&scope, __r)?; scope.tx.commit().await?; __r };
            // `after_save :touch_context`
            touch_context(pool, context_type, context_id, now).await?;
        }
    }
    Ok(current)
}

/// `Folder.resolve_path(context, path, include_hidden_and_locked:)`
pub async fn resolve_folder_path(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    components: &[String],
    include_hidden_and_locked: bool,
    now: NaiveDateTime,
) -> Result<Option<Vec<FolderRow>>, sqlx::Error> {
    let root =
        get_or_create_root_folder(pool, context_type, context_id, root_account_id, now).await?;
    resolve_components(pool, root, components, include_hidden_and_locked, now).await
}

fn resolve_components<'a>(
    pool: &'a PgPool,
    folder: FolderRow,
    components: &'a [String],
    include_hidden_and_locked: bool,
    now: NaiveDateTime,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<Vec<FolderRow>>, sqlx::Error>> + Send + 'a>> {
    Box::pin(async move {
        if components.is_empty() {
            return Ok(Some(vec![folder]));
        }
        let name = &components[0];
        let rest = &components[1..];
        let children: Vec<FolderRow> = if include_hidden_and_locked {
            sqlx::query_as(&format!(
                "SELECT {FOLDER_COLS} FROM folders
                 WHERE parent_folder_id = $1 AND workflow_state <> 'deleted' AND name = $2
                 ORDER BY id ASC"
            ))
            .bind(folder.id)
            .bind(name)
            .fetch_all(pool)
            .await?
        } else {
            sqlx::query_as(&format!(
                "SELECT {FOLDER_COLS} FROM folders
                 WHERE parent_folder_id = $1 AND workflow_state <> 'deleted'
                   AND workflow_state <> 'hidden'
                   AND (locked IS NULL OR locked = false)
                   AND (lock_at IS NULL OR lock_at > $3 OR (unlock_at IS NOT NULL AND unlock_at < $3))
                   AND name = $2
                 ORDER BY id ASC"
            ))
            .bind(folder.id)
            .bind(name)
            .bind(now)
            .fetch_all(pool)
            .await?
        };
        for child in children {
            if let Some(mut sub) =
                resolve_components(pool, child, rest, include_hidden_and_locked, now).await?
            {
                let mut out = Vec::with_capacity(1 + sub.len());
                out.push(folder);
                out.append(&mut sub);
                return Ok(Some(out));
            }
        }
        Ok(None)
    })
}

/// `Folder.all_visible_folder_ids(context)`
pub async fn all_visible_folder_ids(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let root =
        get_or_create_root_folder(pool, context_type, context_id, root_account_id, now).await?;
    let rows: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, parent_folder_id FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND workflow_state <> 'deleted' AND workflow_state <> 'hidden'
           AND (locked IS NULL OR locked = false)
           AND (lock_at IS NULL OR lock_at > $3 OR (unlock_at IS NOT NULL AND unlock_at < $3))",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(now)
    .fetch_all(pool)
    .await?;

    let mut tree: HashMap<Option<i64>, Vec<i64>> = HashMap::new();
    for (id, pid) in rows {
        tree.entry(pid).or_default().push(id);
    }
    let mut visible = Vec::new();
    let mut stack = vec![root.id];
    while let Some(fid) = stack.pop() {
        visible.push(fid);
        if let Some(kids) = tree.get(&Some(fid)) {
            stack.extend(kids.iter().copied());
        }
    }
    Ok(visible)
}

/// Batch `(files_count, folders_count)` for `folder_json`.
pub async fn folder_counts(
    pool: &PgPool,
    folder_ids: &[i64],
    can_view_hidden: bool,
    now: NaiveDateTime,
) -> Result<HashMap<i64, (i64, i64)>, sqlx::Error> {
    if folder_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let file_rows: Vec<(i64, i64)> = if can_view_hidden {
        sqlx::query_as(
            "SELECT folder_id, COUNT(*) FROM attachments
             WHERE folder_id = ANY($1) AND file_state <> 'deleted'
             GROUP BY folder_id",
        )
        .bind(folder_ids)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT folder_id, COUNT(*) FROM attachments
             WHERE folder_id = ANY($1)
               AND file_state <> 'deleted' AND file_state <> 'hidden'
               AND locked IS NOT TRUE
               AND (lock_at IS NULL OR lock_at > $2)
               AND (unlock_at IS NULL OR unlock_at < $2)
             GROUP BY folder_id",
        )
        .bind(folder_ids)
        .bind(now)
        .fetch_all(pool)
        .await?
    };

    let sub_rows: Vec<(i64, i64)> = if can_view_hidden {
        sqlx::query_as(
            "SELECT parent_folder_id, COUNT(*) FROM folders
             WHERE parent_folder_id = ANY($1) AND workflow_state <> 'deleted'
             GROUP BY parent_folder_id",
        )
        .bind(folder_ids)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT parent_folder_id, COUNT(*) FROM folders
             WHERE parent_folder_id = ANY($1)
               AND workflow_state <> 'deleted' AND workflow_state <> 'hidden'
               AND (locked IS NULL OR locked = false)
               AND (lock_at IS NULL OR lock_at > $2 OR (unlock_at IS NOT NULL AND unlock_at < $2))
             GROUP BY parent_folder_id",
        )
        .bind(folder_ids)
        .bind(now)
        .fetch_all(pool)
        .await?
    };

    let mut out: HashMap<i64, (i64, i64)> = folder_ids.iter().map(|&id| (id, (0, 0))).collect();
    for (fid, c) in file_rows {
        out.entry(fid).or_default().0 = c;
    }
    for (fid, c) in sub_rows {
        out.entry(fid).or_default().1 = c;
    }
    Ok(out)
}

/// `Folder#has_contents?`
pub async fn folder_has_contents(pool: &PgPool, folder_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM attachments WHERE folder_id = $1 AND file_state <> 'deleted')
             OR EXISTS(SELECT 1 FROM folders WHERE parent_folder_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(folder_id)
    .fetch_one(pool)
    .await
}

/// `FoldersController#find_duplicate_folders`
pub async fn duplicate_folders(
    pool: &PgPool,
    folder: &FolderRow,
) -> Result<Vec<FolderRow>, sqlx::Error> {
    let Some(pid) = folder.parent_folder_id else {
        return Ok(vec![]);
    };
    sqlx::query_as(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE parent_folder_id = $1 AND workflow_state <> 'deleted'
           AND name = $2 AND id <> $3
         ORDER BY id ASC"
    ))
    .bind(pid)
    .bind(folder.name.as_deref().unwrap_or(""))
    .bind(folder.id)
    .fetch_all(pool)
    .await
}

/// `Folder#prevent_duplicate_name`
pub async fn deduplicate_folder_name(
    pool: &PgPool,
    parent_folder_id: i64,
    name: &str,
    exclude_id: Option<i64>,
) -> Result<String, sqlx::Error> {
    let existing: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM folders
         WHERE parent_folder_id = $1 AND workflow_state <> 'deleted'
           AND id <> $2 AND name IS NOT NULL",
    )
    .bind(parent_folder_id)
    .bind(exclude_id.unwrap_or(0))
    .fetch_all(pool)
    .await?;

    let prefix_lower = name.to_lowercase();
    let matching: Vec<&String> = existing
        .iter()
        .filter(|n| {
            let nl = n.to_lowercase();
            if nl == prefix_lower {
                return true;
            }
            if let Some(rest) = nl.strip_prefix(&prefix_lower) {
                if let Some(num) = rest.strip_prefix(' ') {
                    return !num.is_empty() && num.chars().all(|c| c.is_ascii_digit());
                }
            }
            false
        })
        .collect();

    if !matching.iter().any(|n| n.as_str() == name) {
        return Ok(name.to_string());
    }

    let mut iterations: Vec<usize> = matching
        .iter()
        .filter_map(|n| n.split_whitespace().last()?.parse::<usize>().ok())
        .filter(|&i| i > 1)
        .collect();
    iterations.sort_unstable();

    let mut candidate = 2usize;
    let mut usable = None;
    for i in iterations {
        if candidate < i {
            usable = Some(candidate);
            break;
        } else {
            candidate = i + 1;
        }
    }
    let n = usable.unwrap_or(matching.len() + 1);
    Ok(format!("{name} {n}"))
}

pub async fn next_folder_position(pool: &PgPool, parent_folder_id: i64) -> Result<i32, sqlx::Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM folders WHERE parent_folder_id = $1",
    )
    .bind(parent_folder_id)
    .fetch_one(pool)
    .await?;
    Ok(max.unwrap_or(0) + 1)
}

pub async fn next_attachment_position(pool: &PgPool, folder_id: i64) -> Result<i32, sqlx::Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM attachments WHERE folder_id = $1",
    )
    .bind(folder_id)
    .fetch_one(pool)
    .await?;
    Ok(max.unwrap_or(0) + 1)
}

/// Checks whether moving `folder_id` under `new_parent_id` creates a cycle.
pub async fn would_recurse_folder(
    pool: &PgPool,
    folder_id: i64,
    new_parent_id: i64,
) -> Result<bool, sqlx::Error> {
    if folder_id == new_parent_id {
        return Ok(true);
    }
    sqlx::query_scalar::<_, bool>(
        "WITH RECURSIVE anc AS (
            SELECT id, parent_folder_id FROM folders WHERE id = $1
            UNION
            SELECT f.id, f.parent_folder_id FROM folders f
            JOIN anc ON anc.parent_folder_id = f.id
         )
         SELECT EXISTS(SELECT 1 FROM anc WHERE id = $2)",
    )
    .bind(new_parent_id)
    .bind(folder_id)
    .fetch_one(pool)
    .await
}

/// Recursively updates `full_name` on descendants of `folder_id`.
pub async fn update_subfolder_full_names(
    pool: &PgPool,
    folder_id: i64,
    parent_full_name: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, folder_id).await?;
    let children: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, name FROM folders WHERE parent_folder_id = $1",
    )
    .bind(scope.stored(folder_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;
    let mut stack: Vec<(i64, String)> = children
        .into_iter()
        .map(|(id, name)| (id, format!("{parent_full_name}/{}", name.unwrap_or_default())))
        .collect();
    while let Some((cid, full_name)) = stack.pop() {
        sqlx::query("UPDATE folders SET full_name = $1, updated_at = $2 WHERE id = $3")
            .bind(&full_name)
            .bind(now)
            .bind(cid)
            .execute(&mut *scope.tx)
            .await?;
        let grand: Vec<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, name FROM folders WHERE parent_folder_id = $1",
        )
        .bind(cid)
        .fetch_all(&mut *scope.tx)
        .await?;
        for (gid, gname) in grand {
            stack.push((gid, format!("{full_name}/{}", gname.unwrap_or_default())));
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Soft-deletes a folder tree and all active attachments inside it (`Folder#destroy`).
pub async fn soft_delete_folder_tree(
    pool: &PgPool,
    folder_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, folder_id).await?;
    let tree_ids: Vec<i64> = sqlx::query_scalar(
        "WITH RECURSIVE sub AS (
            SELECT id FROM folders WHERE id = $1
            UNION
            SELECT f.id FROM folders f JOIN sub ON f.parent_folder_id = sub.id
         )
         SELECT id FROM sub",
    )
    .bind(scope.stored(folder_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE attachments
         SET file_state = 'deleted', deleted_at = $1, updated_at = $1, modified_at = $1
         WHERE folder_id = ANY($2) AND file_state <> 'deleted'",
    )
    .bind(now)
    .bind(&tree_ids)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE folders
         SET workflow_state = 'deleted', deleted_at = $1, updated_at = $1
         WHERE id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(now)
    .bind(&tree_ids)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Soft-deletes a single attachment (`Attachment#destroy`).
pub async fn soft_delete_attachment(
    pool: &PgPool,
    attachment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attachment_id).await?;
    sqlx::query(
        "UPDATE attachments
         SET file_state = 'deleted', deleted_at = $1, updated_at = $1, modified_at = $1
         WHERE id = $2",
    )
    .bind(now)
    .bind(scope.stored(attachment_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Lists active folders in a parent folder (or whole context if `parent_folder_id` is None).
pub async fn list_folders(
    pool: &PgPool,
    parent_folder_id: Option<i64>,
    context: Option<(&str, i64)>,
    can_view_hidden: bool,
    search_term: Option<&str>,
    sort: &str,
    desc: bool,
    now: NaiveDateTime,
) -> Result<Vec<FolderRow>, sqlx::Error> {
    let mut sql = format!("SELECT {FOLDER_COLS} FROM folders WHERE workflow_state <> 'deleted'");
    let mut bind_idx = 1usize;

    if parent_folder_id.is_some() {
        sql.push_str(&format!(" AND parent_folder_id = ${bind_idx}"));
        bind_idx += 1;
    } else if context.is_some() {
        sql.push_str(&format!(" AND context_type = ${bind_idx} AND context_id = ${}", bind_idx + 1));
        bind_idx += 2;
    }

    if !can_view_hidden {
        sql.push_str(&format!(
            " AND workflow_state <> 'hidden'
              AND (locked IS NULL OR locked = false)
              AND (lock_at IS NULL OR lock_at > ${bind_idx} OR (unlock_at IS NOT NULL AND unlock_at < ${bind_idx}))"
        ));
        bind_idx += 1;
    }

    let pattern = search_term.filter(|s| !s.is_empty()).map(|s| {
        let escaped = s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        format!("%{escaped}%")
    });
    if pattern.is_some() {
        sql.push_str(&format!(" AND LOWER(name) LIKE LOWER(${bind_idx})"));
    }

    let dir = if desc { "DESC" } else { "ASC" };
    match sort {
        "position" => sql.push_str(&format!(" ORDER BY position {dir}, id {dir}")),
        "updated_at" => sql.push_str(&format!(" ORDER BY updated_at {dir}, id {dir}")),
        "created_at" => sql.push_str(&format!(" ORDER BY created_at {dir}, id {dir}")),
        _ => sql.push_str(&format!(" ORDER BY LOWER(name) {dir}, name {dir}, id {dir}")),
    }

    let mut q = sqlx::query_as::<_, FolderRow>(&sql);
    if let Some(pid) = parent_folder_id {
        q = q.bind(pid);
    } else if let Some((ct, cid)) = context {
        q = q.bind(ct).bind(cid);
    }
    if !can_view_hidden {
        q = q.bind(now);
    }
    if let Some(pat) = pattern {
        q = q.bind(pat);
    }
    q.fetch_all(pool).await
}

/// Lists active files in a folder or context (`Attachments::ScopedToUser` + `file_index_scope`).
pub async fn list_files(
    pool: &PgPool,
    folder_id: Option<i64>,
    context: Option<(&str, i64)>,
    visible_folder_ids: Option<&[i64]>,
    can_view_hidden: bool,
    search_term: Option<&str>,
    content_types: &[String],
    exclude_content_types: &[String],
    category: Option<&str>,
    sort: &str,
    desc: bool,
    now: NaiveDateTime,
) -> Result<Vec<AttachmentRow>, sqlx::Error> {
    let join = match sort {
        "user" | "modified_by" => " LEFT OUTER JOIN users u ON attachments.user_id = u.id",
        "rights" => " LEFT OUTER JOIN usage_rights ur ON attachments.usage_rights_id = ur.id",
        _ => "",
    };
    let cols = ATTACHMENT_COLS
        .split(',')
        .map(|c| format!("attachments.{}", c.trim()))
        .collect::<Vec<_>>()
        .join(", ");

    let mut sql = format!("SELECT {cols} FROM attachments{join} WHERE ");
    let mut bind_idx = 1usize;

    if can_view_hidden {
        sql.push_str("attachments.file_state <> 'deleted'");
    } else {
        sql.push_str(&format!(
            "attachments.file_state IN ('available', 'public')
             AND attachments.locked IS NOT TRUE
             AND (attachments.lock_at IS NULL OR attachments.lock_at > ${bind_idx})
             AND (attachments.unlock_at IS NULL OR attachments.unlock_at < ${bind_idx})"
        ));
        bind_idx += 1;
    }

    if folder_id.is_some() {
        sql.push_str(&format!(" AND attachments.folder_id = ${bind_idx}"));
        bind_idx += 1;
    } else if context.is_some() {
        sql.push_str(&format!(
            " AND attachments.context_type = ${bind_idx} AND attachments.context_id = ${}",
            bind_idx + 1
        ));
        bind_idx += 2;
        if visible_folder_ids.is_some() {
            sql.push_str(&format!(" AND attachments.folder_id = ANY(${bind_idx})"));
            bind_idx += 1;
        }
    }

    let pattern = search_term.filter(|s| !s.is_empty()).map(|s| {
        let escaped = s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        format!("%{escaped}%")
    });
    if pattern.is_some() {
        sql.push_str(&format!(" AND LOWER(attachments.display_name) LIKE LOWER(${bind_idx})"));
        bind_idx += 1;
    }

    if category.is_some() {
        sql.push_str(&format!(" AND attachments.category = ${bind_idx}"));
        bind_idx += 1;
    }

    // Content type filters: exact match if contains '/', prefix match `type/%` otherwise.
    let mut ct_binds: Vec<String> = Vec::new();
    if !content_types.is_empty() {
        let mut clauses = Vec::new();
        for ct in content_types {
            if ct.contains('/') {
                clauses.push(format!("attachments.content_type = ${bind_idx}"));
                ct_binds.push(ct.clone());
            } else {
                clauses.push(format!("attachments.content_type LIKE ${bind_idx}"));
                ct_binds.push(format!("{ct}/%"));
            }
            bind_idx += 1;
        }
        sql.push_str(&format!(" AND ({})", clauses.join(" OR ")));
    }
    if !exclude_content_types.is_empty() {
        let mut clauses = Vec::new();
        for ct in exclude_content_types {
            if ct.contains('/') {
                clauses.push(format!("attachments.content_type = ${bind_idx}"));
                ct_binds.push(ct.clone());
            } else {
                clauses.push(format!("attachments.content_type LIKE ${bind_idx}"));
                ct_binds.push(format!("{ct}/%"));
            }
            bind_idx += 1;
        }
        sql.push_str(&format!(" AND NOT ({})", clauses.join(" OR ")));
    }

    let dir = if desc { "DESC" } else { "ASC" };
    match sort {
        "position" => sql.push_str(&format!(
            " ORDER BY attachments.position {dir}, LOWER(attachments.display_name) {dir}, attachments.id {dir}"
        )),
        "size" => sql.push_str(&format!(" ORDER BY attachments.size {dir}, attachments.id {dir}")),
        "created_at" => sql.push_str(&format!(" ORDER BY attachments.created_at {dir}, attachments.id {dir}")),
        "updated_at" => sql.push_str(&format!(" ORDER BY attachments.updated_at {dir}, attachments.id {dir}")),
        "content_type" => sql.push_str(&format!(" ORDER BY attachments.content_type {dir}, attachments.id {dir}")),
        "user" | "modified_by" => sql.push_str(&format!(
            " ORDER BY u.sortable_name IS NULL ASC, LOWER(u.sortable_name) {dir}, attachments.id {dir}"
        )),
        "rights" => sql.push_str(&format!(
            " ORDER BY ur.use_justification {dir}, attachments.id {dir}"
        )),
        _ => sql.push_str(&format!(
            " ORDER BY LOWER(attachments.display_name) {dir}, attachments.display_name {dir}, attachments.id {dir}"
        )),
    }

    let mut q = sqlx::query_as::<_, AttachmentRow>(&sql);
    if !can_view_hidden {
        q = q.bind(now);
    }
    if let Some(fid) = folder_id {
        q = q.bind(fid);
    } else if let Some((ct, cid)) = context {
        q = q.bind(ct).bind(cid);
        if let Some(vfids) = visible_folder_ids {
            q = q.bind(vfids);
        }
    }
    if let Some(pat) = pattern {
        q = q.bind(pat);
    }
    if let Some(cat) = category {
        q = q.bind(cat);
    }
    for ct in ct_binds {
        q = q.bind(ct);
    }
    q.fetch_all(pool).await
}

// ---------------------------------------------------------------------------
// Context lookups (Course, Group, User, Account) & Quota
// ---------------------------------------------------------------------------

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<FileCourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id, workflow_state, storage_quota, settings, locale
         FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_group(pool: &PgPool, id: i64) -> Result<Option<FileGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_id, context_type, account_id, root_account_id, workflow_state, storage_quota
         FROM groups WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_user(pool: &PgPool, id: i64) -> Result<Option<FileUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, workflow_state, storage_quota, locale, browser_locale
         FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_account(pool: &PgPool, id: i64) -> Result<Option<FileAccountRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state,
                storage_quota, default_storage_quota, default_user_storage_quota,
                default_group_storage_quota, settings, default_locale
         FROM accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn account_chain(pool: &PgPool, start_id: i64) -> Result<Vec<FileAccountRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain AS (
            SELECT id, name, parent_account_id, root_account_id, workflow_state,
                   storage_quota, default_storage_quota, default_user_storage_quota,
                   default_group_storage_quota, settings, default_locale, 0 AS depth
            FROM accounts WHERE id = $1
            UNION ALL
            SELECT a.id, a.name, a.parent_account_id, a.root_account_id, a.workflow_state,
                   a.storage_quota, a.default_storage_quota, a.default_user_storage_quota,
                   a.default_group_storage_quota, a.settings, a.default_locale, c.depth + 1
            FROM accounts a JOIN chain c ON c.parent_account_id = a.id
            WHERE c.depth < 20
         )
         SELECT id, name, parent_account_id, root_account_id, workflow_state,
                storage_quota, default_storage_quota, default_user_storage_quota,
                default_group_storage_quota, settings, default_locale
         FROM chain ORDER BY depth ASC",
    )
    .bind(start_id)
    .fetch_all(pool)
    .await
}

/// Computes `Attachment.get_quota(context)` -> `(quota, quota_used)`.
pub async fn get_quota(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    site_admin_id: Option<i64>,
) -> Result<(i64, i64), sqlx::Error> {
    let quota = match context_type {
        "Course" => {
            if let Some(c) = find_course(pool, context_id).await? {
                if let Some(q) = c.storage_quota {
                    q
                } else {
                    let chain = account_chain(pool, c.account_id).await?;
                    chain
                        .iter()
                        .find_map(|a| a.default_storage_quota)
                        .unwrap_or(DEFAULT_COURSE_QUOTA)
                }
            } else {
                DEFAULT_USER_QUOTA
            }
        }
        "Group" => {
            if let Some(g) = find_group(pool, context_id).await? {
                if let Some(q) = g.storage_quota {
                    q
                } else {
                    let chain = account_chain(pool, g.account_id).await?;
                    chain
                        .iter()
                        .find_map(|a| a.default_group_storage_quota)
                        .unwrap_or(DEFAULT_GROUP_QUOTA)
                }
            } else {
                DEFAULT_GROUP_QUOTA
            }
        }
        "User" => {
            if let Some(u) = find_user(pool, context_id).await? {
                if let Some(q) = u.storage_quota {
                    q
                } else {
                    // `associated_root_accounts`: associations to the active root
                    // accounts themselves (`Account.root_accounts.active`)
                    let root_ids: Vec<i64> = sqlx::query_scalar(
                        "SELECT a.id
                         FROM user_account_associations uaa
                         JOIN accounts a ON a.id = uaa.account_id
                         WHERE uaa.user_id = $1 AND uaa.id < $2 AND a.workflow_state <> 'deleted'
                           AND a.root_account_id = 0 AND a.id <> 0",
                    )
                    // multishard `associated_root_accounts` spans `associated_shards`,
                    // which is `[Shard.default]` in OSS: login-shard rows only.
                    .bind(context_id)
                    .bind(canvas_core::id::IDS_PER_SHARD)
                    .fetch_all(pool)
                    .await?;
                    let filtered: Vec<i64> = root_ids
                        .into_iter()
                        .filter(|id| Some(*id) != site_admin_id)
                        .collect();
                    if filtered.is_empty() {
                        let setting = crate::settings::get(pool, "user_default_quota").await?;
                        setting
                            .and_then(|s| s.parse::<i64>().ok())
                            .unwrap_or(DEFAULT_USER_QUOTA)
                    } else {
                        let setting = crate::settings::get(pool, "user_default_quota").await?;
                        let fallback = setting
                            .and_then(|s| s.parse::<i64>().ok())
                            .unwrap_or(DEFAULT_USER_QUOTA);
                        let mut sum = 0i64;
                        for aid in filtered {
                            if let Some(a) = find_account(pool, aid).await? {
                                sum += a.default_user_storage_quota.unwrap_or(fallback);
                            }
                        }
                        sum
                    }
                }
            } else {
                DEFAULT_USER_QUOTA
            }
        }
        "Account" => {
            let chain = account_chain(pool, context_id).await?;
            if let Some(first) = chain.first() {
                if let Some(q) = first.storage_quota {
                    q
                } else if first.root_account_id.is_none_or(|r| r % 10_000_000_000_000 == 0) {
                    DEFAULT_COURSE_QUOTA
                } else {
                    chain
                        .iter()
                        .skip(1)
                        .find_map(|a| a.default_storage_quota)
                        .unwrap_or(DEFAULT_COURSE_QUOTA)
                }
            } else {
                DEFAULT_COURSE_QUOTA
            }
        }
        _ => DEFAULT_USER_QUOTA,
    };

    // Excluded attachment IDs matching `Attachment.excluded_ids_for_context(context)`.
    let excluded: Vec<i64> = match context_type {
        "User" => {
            sqlx::query_scalar(
                "SELECT a.id FROM attachments a
                 WHERE a.context_type = 'User' AND a.context_id = $1
                   AND (
                     EXISTS(SELECT 1 FROM attachment_associations aa
                            WHERE aa.attachment_id = a.id AND aa.context_type = 'Submission')
                     OR EXISTS(SELECT 1 FROM folders f
                               WHERE f.id = a.folder_id AND f.submission_context_code IS NOT NULL)
                   )",
            )
            .bind(context_id)
            .fetch_all(pool)
            .await?
        }
        "Group" => {
            sqlx::query_scalar(
                "SELECT a.id FROM attachments a
                 JOIN folders f ON f.id = a.folder_id
                 WHERE a.context_type = 'Group' AND a.context_id = $1
                   AND f.submission_context_code IS NOT NULL",
            )
            .bind(context_id)
            .fetch_all(pool)
            .await?
        }
        "Account" => {
            let is_root: bool = sqlx::query_scalar(
                "SELECT root_account_id IS NULL OR (root_account_id % 10000000000000) = 0
                 FROM accounts WHERE id = $1",
            )
            .bind(context_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(false);
            if is_root {
                sqlx::query_scalar(
                    "SELECT a.id FROM attachments a
                     WHERE a.folder_id IN (
                       SELECT id FROM folders
                       WHERE context_type = 'Account' AND context_id = $1 AND workflow_state <> 'deleted'
                         AND (parent_folder_id IS NULL
                              OR parent_folder_id IN (
                                SELECT id FROM folders
                                WHERE context_type = 'Account' AND context_id = $1
                                  AND parent_folder_id IS NULL AND workflow_state <> 'deleted'
                              ))
                     )",
                )
                .bind(context_id)
                .fetch_all(pool)
                .await?
            } else {
                vec![]
            }
        }
        _ => vec![],
    };

    let used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(COALESCE(CASE WHEN size < $3 THEN $3 ELSE size END, 0)), 0)::bigint
         FROM attachments
         WHERE context_type = $1 AND context_id = $2
           AND file_state = 'available'
           AND root_attachment_id IS NULL
           AND NOT (id = ANY($4))",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(MINIMUM_SIZE_FOR_QUOTA)
    .bind(&excluded)
    .fetch_one(pool)
    .await?;

    Ok((quota, used))
}

// ---------------------------------------------------------------------------
// Attachment writes (creation, upload, duplicates, update, copy, usage rights)
// ---------------------------------------------------------------------------

pub struct NewAttachment<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub folder_id: Option<i64>,
    pub user_id: Option<i64>,
    pub filename: &'a str,
    pub display_name: &'a str,
    pub content_type: &'a str,
    pub uuid: &'a str,
    pub locked: bool,
    pub file_state: &'a str,
    pub workflow_state: &'a str,
    pub category: &'a str,
    pub namespace: Option<&'a str>,
    pub size: Option<i64>,
    pub md5: Option<&'a str>,
    pub now: NaiveDateTime,
}

pub async fn insert_attachment(
    pool: &PgPool,
    a: &NewAttachment<'_>,
) -> Result<AttachmentRow, sqlx::Error> {
    precreate_attachment(pool, a, true).await
}

/// URL upload preflight can save a placeholder with only a display name
/// before a filename is available.
pub async fn precreate_attachment(
    pool: &PgPool,
    a: &NewAttachment<'_>,
    has_filename: bool,
) -> Result<AttachmentRow, sqlx::Error> {
    let pos = match a.folder_id {
        Some(fid) => Some(next_attachment_position(pool, fid).await?),
        None if a.context_type == "SisBatch" => None,
        // Attachment.create_data_attachment skips the folder list.
        None if matches!(a.context_type, "OutcomeImport" | "RubricImport" | "RubricAssessmentImport") => None,
        None => Some(1),
    };
    insert_attachment_row(pool, a, pos, has_filename).await
}

/// Group imports create an unfiled attachment with no position.
pub async fn insert_attachment_at_position(
    pool: &PgPool,
    a: &NewAttachment<'_>,
    pos: Option<i32>,
) -> Result<AttachmentRow, sqlx::Error> {
    insert_attachment_row(pool, a, pos, true).await
}

async fn insert_attachment_row(
    pool: &PgPool,
    a: &NewAttachment<'_>,
    pos: Option<i32>,
    has_filename: bool,
) -> Result<AttachmentRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, a.context_id).await?;
    let mut __res: AttachmentRow = {
    sqlx::query_as(&format!(
        "INSERT INTO attachments
            (context_type, context_id, root_account_id, folder_id, user_id,
             filename, display_name, content_type, uuid, locked, file_state,
             workflow_state, position, category, namespace, size, md5,
             visibility_level, only_visible_to_overrides, modified_at, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5,
                 $6, $7, $8, $9, $10, $11,
                 $12, $13, $14, $15, $16, $17,
                 'inherit', false, $18, $18, $18)
         RETURNING {ATTACHMENT_COLS}"
    ))
    .bind(a.context_type)
    .bind(scope.stored(a.context_id)?)
    .bind(scope.stored(a.root_account_id)?)
    .bind(scope.stored_opt(a.folder_id)?)
    .bind(scope.stored_opt(a.user_id)?)
    .bind(has_filename.then_some(a.filename))
    .bind(a.display_name)
    .bind(a.content_type)
    .bind(a.uuid)
    .bind(a.locked)
    .bind(a.file_state)
    .bind(a.workflow_state)
    .bind(pos)
    .bind(a.category)
    .bind(a.namespace)
    .bind(a.size)
    .bind(a.md5)
    .bind(a.now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.folder_id = scope.returned_opt(__res.folder_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_attachment_id = scope.returned_opt(__res.root_attachment_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.replacement_attachment_id = scope.returned_opt(__res.replacement_attachment_id)?;
    __res.usage_rights_id = scope.returned_opt(__res.usage_rights_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn active_display_name_exists(
    pool: &PgPool,
    folder_id: i64,
    display_name: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
            SELECT 1 FROM attachments
            WHERE folder_id = $1 AND display_name = $2
              AND file_state <> 'deleted' AND id <> $3
         )",
    )
    .bind(folder_id)
    .bind(display_name)
    .bind(exclude_id.unwrap_or(0))
    .fetch_one(pool)
    .await
}

pub async fn active_display_names_in_folder(
    pool: &PgPool,
    folder_id: i64,
    exclude_id: i64,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT display_name FROM attachments
         WHERE folder_id = $1 AND file_state <> 'deleted' AND id <> $2
           AND display_name IS NOT NULL",
    )
    .bind(folder_id)
    .bind(exclude_id)
    .fetch_all(pool)
    .await
}

/// Completes a local upload on `POST /files_api`.
pub async fn update_uploaded_attachment(
    pool: &PgPool,
    id: i64,
    filename: &str,
    display_name: &str,
    content_type: &str,
    size: i64,
    md5: &str,
    now: NaiveDateTime,
) -> Result<AttachmentRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: AttachmentRow = {
    sqlx::query_as(&format!(
        "UPDATE attachments
         SET filename = $1, display_name = $2, content_type = $3,
             size = $4, md5 = $5, workflow_state = 'processed',
             updated_at = $6, modified_at = $6
         WHERE id = $7
         RETURNING {ATTACHMENT_COLS}"
    ))
    .bind(filename)
    .bind(display_name)
    .bind(content_type)
    .bind(size)
    .bind(md5)
    .bind(now)
    .bind(scope.stored(id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.folder_id = scope.returned_opt(__res.folder_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_attachment_id = scope.returned_opt(__res.root_attachment_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.replacement_attachment_id = scope.returned_opt(__res.replacement_attachment_id)?;
    __res.usage_rights_id = scope.returned_opt(__res.usage_rights_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Marks an attachment `file_state = 'available'` (`api_create_success`).
pub async fn mark_attachment_available(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<AttachmentRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: AttachmentRow = {
    sqlx::query_as(&format!(
        "UPDATE attachments
         SET file_state = 'available', updated_at = $1
         WHERE id = $2
         RETURNING {ATTACHMENT_COLS}"
    ))
    .bind(now)
    .bind(scope.stored(id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.folder_id = scope.returned_opt(__res.folder_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_attachment_id = scope.returned_opt(__res.root_attachment_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.replacement_attachment_id = scope.returned_opt(__res.replacement_attachment_id)?;
    __res.usage_rights_id = scope.returned_opt(__res.usage_rights_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Handles `on_duplicate = overwrite`: copies access attributes, repoints associations/tags/replacements,
/// and soft-deletes the overwritten attachments.
pub async fn overwrite_duplicates(
    pool: &PgPool,
    att: &AttachmentRow,
    now: NaiveDateTime,
) -> Result<AttachmentRow, sqlx::Error> {
    let Some(folder_id) = att.folder_id else {
        return Ok(att.clone());
    };
    let dups: Vec<AttachmentRow> = sqlx::query_as(&format!(
        "SELECT {ATTACHMENT_COLS} FROM attachments
         WHERE folder_id = $1 AND display_name = $2
           AND file_state <> 'deleted' AND id <> $3
         ORDER BY id ASC"
    ))
    .bind(folder_id)
    .bind(att.display_name.as_deref().unwrap_or(""))
    .bind(att.id)
    .fetch_all(pool)
    .await?;

    if dups.is_empty() {
        return Ok(att.clone());
    }
    let dup_ids: Vec<i64> = dups.iter().map(|d| d.id).collect();
    let first = &dups[0];
    let could_be_locked = att.could_be_locked.unwrap_or(false)
        || dups.iter().any(|d| d.could_be_locked.unwrap_or(false));
    let new_file_state = if first.file_state.as_deref() == Some("hidden") {
        "hidden"
    } else {
        att.file_state.as_deref().unwrap_or("available")
    };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, att.id).await?; let local_dups = scope.stored_slice(&dup_ids)?; let __r = sqlx::query(
        "UPDATE attachments SET replacement_attachment_id = $1 WHERE id = ANY($2)",
    )
    .bind(scope.stored(att.id)?)
    .bind(&local_dups)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, att.id).await?; let local_dups = scope.stored_slice(&dup_ids)?; let __r = sqlx::query(
        "UPDATE attachment_associations SET attachment_id = $1 WHERE attachment_id = ANY($2)",
    )
    .bind(scope.stored(att.id)?)
    .bind(&local_dups)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, att.id).await?; let local_dups = scope.stored_slice(&dup_ids)?; let __r = sqlx::query(
        "UPDATE content_tags SET content_id = $1, updated_at = $2
         WHERE content_type = 'Attachment' AND content_id = ANY($3)",
    )
    .bind(scope.stored(att.id)?)
    .bind(now)
    .bind(&local_dups)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, att.id).await?; let local_dups = scope.stored_slice(&dup_ids)?; let __r = sqlx::query(
        "UPDATE attachments
         SET file_state = 'deleted', deleted_at = $1, updated_at = $1
         WHERE id = ANY($2)",
    )
    .bind(now)
    .bind(&local_dups)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    { let mut scope = crate::shards::WriteScope::for_parent(pool, att.id).await?; let __raw: AttachmentRow = sqlx::query_as(&format!(
        "UPDATE attachments
         SET could_be_locked = $1, file_state = $2, locked = $3,
             unlock_at = $4, lock_at = $5, usage_rights_id = $6, updated_at = $7
         WHERE id = $8
         RETURNING {ATTACHMENT_COLS}"
    ))
    .bind(could_be_locked)
    .bind(new_file_state)
    .bind(first.locked)
    .bind(first.unlock_at)
    .bind(first.lock_at)
    .bind(scope.stored_opt(first.usage_rights_id)?)
    .bind(now)
    .bind(scope.stored(att.id)?)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = returned_attachment(&scope, __raw)?; scope.tx.commit().await?; Ok(__r) }
}

/// Updates an attachment's `display_name` (used by `on_duplicate = rename`).
pub async fn update_attachment_display_name(
    pool: &PgPool,
    id: i64,
    display_name: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE attachments SET display_name = $1 WHERE id = $2")
        .bind(display_name)
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Updates an attachment's `uuid` (`reset_verifier`).
pub async fn update_attachment_uuid(
    pool: &PgPool,
    id: i64,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<AttachmentRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: AttachmentRow = {
    sqlx::query_as(&format!(
        "UPDATE attachments SET uuid = $1, updated_at = $2 WHERE id = $3
         RETURNING {ATTACHMENT_COLS}"
    ))
    .bind(uuid)
    .bind(now)
    .bind(scope.stored(id)?)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.folder_id = scope.returned_opt(__res.folder_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_attachment_id = scope.returned_opt(__res.root_attachment_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.replacement_attachment_id = scope.returned_opt(__res.replacement_attachment_id)?;
    __res.usage_rights_id = scope.returned_opt(__res.usage_rights_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Finds or creates a `usage_rights` row for a context (`UsageRightsController#set_usage_rights`).
pub async fn find_or_create_usage_rights(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    use_justification: &str,
    license: &str,
    legal_copyright: Option<&str>,
) -> Result<UsageRightsRow, sqlx::Error> {
    let existing: Option<UsageRightsRow> = sqlx::query_as(
        "SELECT id, context_id, context_type, use_justification, license, legal_copyright
         FROM usage_rights
         WHERE context_type = $1 AND context_id = $2
           AND use_justification = $3 AND license = $4
           AND (legal_copyright IS NOT DISTINCT FROM $5)
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(use_justification)
    .bind(license)
    .bind(legal_copyright)
    .fetch_optional(pool)
    .await?;
    if let Some(ur) = existing {
        return Ok(ur);
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let mut __r: UsageRightsRow = sqlx::query_as(
        "INSERT INTO usage_rights
            (context_type, context_id, use_justification, license, legal_copyright)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id, context_id, context_type, use_justification, license, legal_copyright",
    )
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(use_justification)
    .bind(license)
    .bind(legal_copyright)
    .fetch_one(&mut *scope.tx)
    .await?; __r.id = scope.returned(__r.id)?; __r.context_id = scope.returned(__r.context_id)?; scope.tx.commit().await?; Ok(__r) }
}

/// Enumerates all active attachment IDs recursively under `folder_ids` in `context`.
pub async fn enumerate_folder_file_ids(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    folder_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if folder_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "WITH RECURSIVE tree AS (
            SELECT id FROM folders
            WHERE id = ANY($1) AND context_type = $2 AND context_id = $3
              AND workflow_state <> 'deleted'
            UNION
            SELECT f.id FROM folders f
            JOIN tree t ON f.parent_folder_id = t.id
            WHERE f.workflow_state <> 'deleted'
         )
         SELECT a.id FROM attachments a
         WHERE a.folder_id IN (SELECT id FROM tree)
           AND a.file_state <> 'deleted'
         ORDER BY a.id ASC",
    )
    .bind(folder_ids)
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

/// Bulk-assigns (or clears) `usage_rights_id` on attachments in a context.
pub async fn assign_usage_rights_to_files(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    file_ids: &[i64],
    usage_rights_id: Option<i64>,
    publish: bool,
) -> Result<u64, sqlx::Error> {
    if file_ids.is_empty() {
        return Ok(0);
    }

    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;    let res = if usage_rights_id.is_some() && publish {
        sqlx::query(
            "UPDATE attachments
             SET usage_rights_id = $1, locked = false
             WHERE context_type = $2 AND context_id = $3
               AND file_state <> 'deleted' AND id = ANY($4)",
        )
        .bind(scope.stored_opt(usage_rights_id)?)
        .bind(context_type)
        .bind(scope.stored(context_id)?)
        .bind(scope.stored_slice(file_ids)?)
        .execute(&mut *scope.tx)
        .await?
    } else {
        sqlx::query(
            "UPDATE attachments
             SET usage_rights_id = $1
             WHERE context_type = $2 AND context_id = $3
               AND file_state <> 'deleted' AND id = ANY($4)",
        )
        .bind(scope.stored_opt(usage_rights_id)?)
        .bind(context_type)
        .bind(scope.stored(context_id)?)
        .bind(scope.stored_slice(file_ids)?)
        .execute(&mut *scope.tx)
        .await?
    };
    let __res = res.rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

/// Inserts a new folder row and returns its ID.
#[allow(clippy::too_many_arguments)]
pub async fn insert_folder(
    pool: &PgPool,
    name: &str,
    full_name: &str,
    context_type: &str,
    context_id: i64,
    parent_folder_id: i64,
    workflow_state: &str,
    locked: Option<bool>,
    lock_at: Option<crate::civil_date::WideTime>,
    unlock_at: Option<crate::civil_date::WideTime>,
    position: i32,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO folders
            (name, full_name, context_type, context_id, parent_folder_id,
             workflow_state, locked, lock_at, unlock_at, position,
             root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12)
         RETURNING id",
    )
    .bind(name)
    .bind(full_name)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored(parent_folder_id)?)
    .bind(workflow_state)
    .bind(locked)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(position)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Updates an existing folder's editable fields.
#[allow(clippy::too_many_arguments)]
pub async fn update_folder(
    pool: &PgPool,
    folder_id: i64,
    name: &str,
    full_name: &str,
    parent_folder_id: Option<i64>,
    workflow_state: &str,
    locked: Option<bool>,
    lock_at: Option<crate::civil_date::WideTime>,
    unlock_at: Option<crate::civil_date::WideTime>,
    position: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, folder_id).await?;
    sqlx::query(
        "UPDATE folders
         SET name = $1, full_name = $2, parent_folder_id = $3,
             workflow_state = $4, locked = $5, lock_at = $6,
             unlock_at = $7, position = $8, updated_at = $9
         WHERE id = $10",
    )
    .bind(name)
    .bind(full_name)
    .bind(scope.stored_opt(parent_folder_id)?)
    .bind(workflow_state)
    .bind(locked)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(position)
    .bind(now)
    .bind(scope.stored(folder_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// What `clone_for` and the copy's own callbacks set beyond the source's attributes.
pub struct CopyAttrs<'a> {
    /// `set_root_account`: `Attachment.current_root_account`, the domain root account.
    pub root_account_id: i64,
    /// `infer_namespace` fallback when the root attachment has none.
    pub namespace: &'a str,
    /// `CC::CCHelper.create_key(self)`.
    pub migration_id: &'a str,
    /// `set_need_notify`.
    pub need_notify: bool,
}

/// `Folder#visible?`: the folder and all of its parents are visible.
pub async fn folder_visible(pool: &PgPool, folder_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
            SELECT id, parent_folder_id, workflow_state, 0 AS depth FROM folders WHERE id = $1
            UNION ALL
            SELECT f.id, f.parent_folder_id, f.workflow_state, c.depth + 1
            FROM folders f JOIN chain c ON f.id = c.parent_folder_id WHERE c.depth < 50
         )
         SELECT COALESCE(bool_and(workflow_state = 'visible'), false) FROM chain",
    )
    .bind(folder_id)
    .fetch_one(pool)
    .await
}

/// Clones an attachment row into a destination folder (sharing backing storage via `root_attachment_id`).
/// `Attachment#clone_for(context, dup, force_copy: true)`: the source gets a `ClonedItem` on the
/// request's shard first, and the copy keeps the source's attributes except EXCLUDED_COPY_ATTRIBUTES.
#[allow(clippy::too_many_arguments)]
pub async fn copy_attachment_row(
    pool: &PgPool,
    dest_folder: &FolderRow,
    src: &AttachmentRow,
    display_name: &str,
    new_uuid: &str,
    position: i32,
    copy: &CopyAttrs<'_>,
    now: NaiveDateTime,
) -> Result<AttachmentRow, sqlx::Error> {
    let cloned_item_id = match src.cloned_item_id {
        Some(cid) => cid,
        None => {
            let cid = ensure_cloned_item(pool, "Attachment", src.id, now).await?;
            let mut tx = crate::shards::begin_translated(pool, src.id).await?;
            sqlx::query("UPDATE attachments SET cloned_item_id = $1 WHERE id = $2")
                .bind(cid)
                .bind(src.id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            cid
        }
    };
    let root_att_id = src.root_attachment_id.unwrap_or(src.id);
    let mut tx = crate::shards::begin_translated(pool, dest_folder.id).await?;
    let row: AttachmentRow = sqlx::query_as(&format!(
        "INSERT INTO attachments
            (context_type, context_id, root_account_id, folder_id, user_id,
             filename, display_name, content_type, uuid, locked, lock_at, unlock_at,
             could_be_locked, file_state, workflow_state, position, category,
             root_attachment_id, cloned_item_id, usage_rights_id, size, md5,
             encoding, media_entry_id, visibility_level, only_visible_to_overrides,
             modified_at, created_at, updated_at, namespace, migration_id, need_notify)
         VALUES ($1, $2, $3, $4, $5,
                 $6, $7, $8, $9, $10, $11, $12,
                 $13, 'available', 'processed', $14, $15,
                 $16, $17, $18, $19, $20,
                 $21, $22, 'inherit', false, COALESCE($23, $24), $24, $24,
                 COALESCE((SELECT r.namespace FROM attachments r WHERE r.id = $16), $25), $26, $27)
         RETURNING {ATTACHMENT_COLS}"
    ))
    .bind(&dest_folder.context_type)
    .bind(dest_folder.context_id)
    .bind(copy.root_account_id)
    .bind(dest_folder.id)
    // `clone_for` excludes user_id and copy_file builds the copy without one
    .bind(None::<i64>)
    .bind(&src.filename)
    .bind(display_name)
    .bind(&src.content_type)
    .bind(new_uuid)
    .bind(src.locked.unwrap_or(false))
    .bind(&src.lock_at)
    .bind(&src.unlock_at)
    .bind(src.could_be_locked)
    .bind(position)
    .bind(&src.category)
    .bind(root_att_id)
    .bind(cloned_item_id)
    .bind(src.usage_rights_id)
    .bind(src.size)
    .bind(&src.md5)
    .bind(&src.encoding)
    .bind(&src.media_entry_id)
    .bind(src.modified_at)
    .bind(now)
    .bind(copy.namespace)
    .bind(copy.migration_id)
    .bind(copy.need_notify.then_some(true))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Updates an attachment's editable metadata fields and returns the updated row.
#[allow(clippy::too_many_arguments)]
pub async fn update_attachment_metadata(
    pool: &PgPool,
    attachment_id: i64,
    folder_id: Option<i64>,
    display_name: &str,
    lock_at: Option<crate::civil_date::WideTime>,
    unlock_at: Option<crate::civil_date::WideTime>,
    locked: bool,
    file_state: &str,
    visibility_level: &str,
    duration: Option<DurationChange>,
    now: NaiveDateTime,
) -> Result<AttachmentRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, attachment_id).await?;
    let att = sqlx::query_as::<_, AttachmentRow>(&format!(
        "UPDATE attachments
         SET folder_id = $1, display_name = $2, lock_at = $3, unlock_at = $4,
             locked = $5, file_state = $6, visibility_level = $7, updated_at = $8
         WHERE id = $9
         RETURNING {ATTACHMENT_COLS}"
    ))
    .bind(scope.stored_opt(folder_id)?)
    .bind(display_name)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(locked)
    .bind(file_state)
    .bind(visibility_level)
    .bind(now)
    .bind(scope.stored(attachment_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;
    // ContentTag.update_for synchronizes publication state but preserves
    // the custom title of each Attachment item. Touch every parent module.
    if !matches!(att.context_type.as_deref(), Some("SisBatch" | "Folder")) {
        let state = if att.file_state.as_deref() == Some("deleted") {
            "deleted"
        } else if locked {
            "unpublished"
        } else {
            "active"
        };
        sqlx::query(
            "WITH tags AS (
               UPDATE content_tags SET workflow_state = $2, updated_at = $3
               WHERE content_type = 'Attachment' AND content_id = $1 AND workflow_state <> 'deleted'
               RETURNING context_module_id
             )
             UPDATE context_modules SET updated_at = $3 WHERE id IN (SELECT context_module_id FROM tags)",
        )
        .bind(att.id)
        .bind(state)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    if let Some(change) = duration {
        save_attachment_duration(&mut scope.tx, &att, change, now).await?;
    }
    let mut __res = att;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.folder_id = scope.returned_opt(__res.folder_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    __res.root_attachment_id = scope.returned_opt(__res.root_attachment_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.replacement_attachment_id = scope.returned_opt(__res.replacement_attachment_id)?;
    __res.usage_rights_id = scope.returned_opt(__res.usage_rights_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Filters a list of attachment IDs to those active (non-deleted) in a context.
pub async fn active_attachment_ids_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM attachments
         WHERE context_type = $1 AND context_id = $2
           AND file_state <> 'deleted' AND id = ANY($3)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Returns `users.sortable_name` for a single user (for `modified_by` bookmark values).
pub async fn user_sortable_name(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT sortable_name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Returns `usage_rights.use_justification` for a single row (for `rights` bookmark values).
pub async fn usage_rights_justification(
    pool: &PgPool,
    ur_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT use_justification FROM usage_rights WHERE id = $1")
        .bind(ur_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Whether `courses.horizon_course` is true for `course_id`.
pub async fn course_is_horizon(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<bool>>(
        "SELECT horizon_course FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    .flatten()
    .unwrap_or(false))
}

/// Raw `accounts.settings` YAML string for an account.
pub async fn account_settings_yaml(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Returns whether a `purgatories` row with `workflow_state = 'active'` already exists.
pub async fn has_active_purgatory(pool: &PgPool, attachment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM purgatories
         WHERE attachment_id = $1 AND workflow_state = 'active')",
    )
    .bind(attachment_id)
    .fetch_one(pool)
    .await
}

/// Inserts or updates a `purgatories` row to `workflow_state = 'active'`.
pub async fn upsert_purgatory(
    pool: &PgPool,
    att: &AttachmentRow,
    deleted_by_user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, att.id).await?;
    let old_filename = att.filename.as_deref().unwrap_or("");
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT id FROM purgatories WHERE attachment_id = $1 LIMIT 1")
            .bind(scope.stored(att.id)?)
            .fetch_optional(&mut *scope.tx)
            .await?;
    if let Some(pid) = existing {
        sqlx::query(
            "UPDATE purgatories
             SET deleted_by_user_id = $1, old_filename = $2, old_display_name = $3,
                 old_content_type = $4, old_workflow_state = $5, old_file_state = $6,
                 new_instfs_uuid = NULL, workflow_state = 'active', updated_at = $7
             WHERE id = $8",
        )
        .bind(scope.stored_opt(deleted_by_user_id)?)
        .bind(old_filename)
        .bind(&att.display_name)
        .bind(&att.content_type)
        .bind(&att.workflow_state)
        .bind(&att.file_state)
        .bind(now)
        .bind(pid)
        .execute(&mut *scope.tx)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO purgatories
                (attachment_id, deleted_by_user_id, old_filename, old_display_name,
                 old_content_type, old_workflow_state, old_file_state, new_instfs_uuid,
                 workflow_state, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, 'active', $8, $8)",
        )
        .bind(scope.stored(att.id)?)
        .bind(scope.stored_opt(deleted_by_user_id)?)
        .bind(old_filename)
        .bind(&att.display_name)
        .bind(&att.content_type)
        .bind(&att.workflow_state)
        .bind(&att.file_state)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Replaces `root_att_id` and all its children (`root_attachment_id = root_att_id`)
/// with the `file_removed.pdf` placeholder metadata and clears thumbnails/canvadocs.
pub async fn replace_attachment_and_children(
    pool: &PgPool,
    root_att_id: i64,
    size: i64,
    md5: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_att_id).await?;
    let canvadoc_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM canvadocs
         WHERE attachment_id IN (
             SELECT id FROM attachments WHERE id = $1 OR root_attachment_id = $1
         )",
    )
    .bind(scope.stored(root_att_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;
    if !canvadoc_ids.is_empty() {
        sqlx::query("DELETE FROM canvadocs_submissions WHERE canvadoc_id = ANY($1)")
            .bind(&canvadoc_ids)
            .execute(&mut *scope.tx)
            .await?;
        sqlx::query(
            "DELETE FROM anonymous_or_moderation_events WHERE canvadoc_id = ANY($1)",
        )
        .bind(&canvadoc_ids)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query("DELETE FROM canvadocs WHERE id = ANY($1)")
            .bind(&canvadoc_ids)
            .execute(&mut *scope.tx)
            .await?;
    }
    sqlx::query(
        "UPDATE attachments
         SET filename = 'file_removed.pdf', display_name = 'file_removed.pdf',
             content_type = 'application/pdf', size = $2, md5 = $3, updated_at = $4
         WHERE id = $1 OR root_attachment_id = $1",
    )
    .bind(scope.stored(root_att_id)?)
    .bind(size)
    .bind(md5)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

async fn ensure_cloned_item(
    pool: &PgPool,
    item_type: &str,
    item_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    // `ClonedItem.create(original_item: self)` runs on Shard.current: the login shard in a request.
    let mut tx = crate::shards::begin_write(pool).await?;
    let id = sqlx::query_scalar(
        "INSERT INTO cloned_items (original_item_id, original_item_type, created_at, updated_at)
         VALUES ($1, $2, $3, $3)
         RETURNING id",
    )
    .bind(item_id)
    .bind(item_type)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Recursively clones `src_folder` (and all its active subfolders and active files)
/// into `dest_parent` (`Folder#clone_for(context, dup, everything: true, force_copy: true)`).
pub fn clone_folder_recursive<'a>(
    pool: &'a PgPool,
    src_folder: &'a FolderRow,
    dest_parent: &'a FolderRow,
    now: NaiveDateTime,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FolderRow, sqlx::Error>> + Send + 'a>>
{
    clone_folder(pool, src_folder, dest_parent, now, true, false)
}

/// Folder creation with source_folder_id uses clone_for without force_copy.
pub fn clone_folder<'a>(
    pool: &'a PgPool,
    src_folder: &'a FolderRow,
    dest_parent: &'a FolderRow,
    now: NaiveDateTime,
    force_copy: bool,
    touch_source: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<FolderRow, sqlx::Error>> + Send + 'a>>
{
    Box::pin(async move {
        let src_cloned_item_id: Option<i64> = sqlx::query_scalar(
            "SELECT cloned_item_id FROM folders WHERE id = $1",
        )
        .bind(src_folder.id)
        .fetch_optional(pool)
        .await?
        .flatten();
        let cloned_item_id = match src_cloned_item_id {
            Some(cid) => cid,
            None => {
                let cid = ensure_cloned_item(pool, "Folder", src_folder.id, now).await?;
                { let mut scope = crate::shards::WriteScope::for_parent(pool, src_folder.id).await?; let __r = sqlx::query("UPDATE folders SET cloned_item_id = $1,
                             updated_at = CASE WHEN $3 THEN $4 ELSE updated_at END WHERE id = $2")
                    .bind(scope.stored(cid)?)
                    .bind(scope.stored(src_folder.id)?)
                    .bind(touch_source)
                    .bind(now)
                    .execute(&mut *scope.tx)
                    .await?; scope.tx.commit().await?; __r };
                cid
            }
        };

        if !force_copy {
            let existing = sqlx::query_as::<_, FolderRow>(&format!(
                "SELECT {FOLDER_COLS} FROM folders
                 WHERE context_type = $1 AND context_id = $2 AND workflow_state <> 'deleted'
                   AND (id = $3 OR cloned_item_id = $4)
                 ORDER BY (id = $3) DESC, id LIMIT 1"
            ))
            .bind(&dest_parent.context_type)
            .bind(dest_parent.context_id)
            .bind(src_folder.id)
            .bind(cloned_item_id)
            .fetch_optional(pool)
            .await?;
            if let Some(existing) = existing {
                return Ok(existing);
            }
        }

        let unique_type: Option<String> = match src_folder.unique_type.as_deref() {
            Some(ut) if !ut.is_empty() => {
                let exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM folders
                     WHERE context_type = $1 AND context_id = $2
                       AND workflow_state <> 'deleted' AND unique_type = $3)",
                )
                .bind(&dest_parent.context_type)
                .bind(dest_parent.context_id)
                .bind(ut)
                .fetch_one(pool)
                .await?;
                if exists { None } else { Some(ut.to_string()) }
            }
            _ => None,
        };

        let parent_full = dest_parent.full_name.as_deref().unwrap_or("");
        let raw_name = src_folder.name.as_deref().unwrap_or("New Folder").trim().replace('/', "_");
        let base_name = if raw_name.is_empty() { "New Folder" } else { raw_name.as_str() };
        let final_name = deduplicate_folder_name(pool, dest_parent.id, base_name, None).await?;
        let full_name = if parent_full.is_empty() {
            final_name.clone()
        } else {
            format!("{parent_full}/{final_name}")
        };
        let pos = next_folder_position(pool, dest_parent.id).await?;
        let dest_root_account_id = dest_parent.root_account_id.unwrap_or(0);
        let new_folder: FolderRow = { let mut scope = crate::shards::WriteScope::for_parent(pool, dest_parent.id).await?; let __raw: FolderRow = sqlx::query_as(&format!(
            "INSERT INTO folders
                (name, full_name, context_id, context_type, parent_folder_id,
                 root_account_id, workflow_state, locked, lock_at, unlock_at,
                 position, submission_context_code, cloned_item_id, unique_type,
                 created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $15)
             RETURNING {FOLDER_COLS}"
        ))
        .bind(&final_name)
        .bind(&full_name)
        .bind(scope.stored(dest_parent.context_id)?)
        .bind(&dest_parent.context_type)
        .bind(scope.stored(dest_parent.id)?)
        .bind(scope.stored(dest_root_account_id)?)
        .bind(&src_folder.workflow_state)
        .bind(src_folder.locked)
        .bind(src_folder.lock_at)
        .bind(src_folder.unlock_at)
        .bind(pos)
        .bind(&src_folder.submission_context_code)
        .bind(scope.stored(cloned_item_id)?)
        .bind(&unique_type)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?; let __r = returned_folder(&scope, __raw)?; scope.tx.commit().await?; __r };

        // Clone active subfolders first (matches Folder#subcontent order)
        let sub_folders: Vec<FolderRow> = sqlx::query_as(&format!(
            "SELECT {FOLDER_COLS} FROM folders
             WHERE parent_folder_id = $1 AND workflow_state <> 'deleted'
             ORDER BY position ASC NULLS LAST, id ASC"
        ))
        .bind(src_folder.id)
        .fetch_all(pool)
        .await?;
        for sf in &sub_folders {
            clone_folder(pool, sf, &new_folder, now, force_copy, touch_source).await?;
        }

        // Clone active attachments into new_folder
        let files: Vec<AttachmentRow> = sqlx::query_as(&format!(
            "SELECT {ATTACHMENT_COLS} FROM attachments
             WHERE folder_id = $1 AND file_state <> 'deleted'
             ORDER BY position ASC NULLS LAST, id ASC"
        ))
        .bind(src_folder.id)
        .fetch_all(pool)
        .await?;
        let mut att_pos = 1i32;
        for f in &files {
            let f_cloned_item_id: Option<i64> = sqlx::query_scalar(
                "SELECT cloned_item_id FROM attachments WHERE id = $1",
            )
            .bind(f.id)
            .fetch_optional(pool)
            .await?
            .flatten();
            let att_cid = match f_cloned_item_id {
                Some(cid) => cid,
                None => {
                    let cid = ensure_cloned_item(pool, "Attachment", f.id, now).await?;
                    { let mut scope = crate::shards::WriteScope::for_parent(pool, f.id).await?; let __r = sqlx::query("UPDATE attachments SET cloned_item_id = $1 WHERE id = $2")
                        .bind(scope.stored(cid)?)
                        .bind(scope.stored(f.id)?)
                        .execute(&mut *scope.tx)
                        .await?; scope.tx.commit().await?; __r };
                    cid
                }
            };
            let root_att_id = f.root_attachment_id.unwrap_or(f.id);
            { let mut scope = crate::shards::WriteScope::for_parent(pool, new_folder.id).await?; let __r = sqlx::query(
                "INSERT INTO attachments
                    (context_type, context_id, root_account_id, folder_id, user_id,
                     filename, display_name, content_type, uuid, locked, lock_at, unlock_at,
                     file_state, workflow_state, position, category, root_attachment_id,
                     cloned_item_id, usage_rights_id, size, md5, encoding, media_entry_id,
                     visibility_level, only_visible_to_overrides, modified_at, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5,
                         $6, $7, $8, md5(random()::text || clock_timestamp()::text), $9, $10, $11,
                         $12, $13, $14, $15, $16,
                         $17, $18, $19, $20, $21, $22,
                         $23, false, $24, $24, $24)",
            )
            .bind(&new_folder.context_type)
            .bind(scope.stored(new_folder.context_id)?)
            .bind(scope.stored(dest_root_account_id)?)
            .bind(scope.stored(new_folder.id)?)
            .bind(scope.stored_opt(f.user_id)?)
            .bind(&f.filename)
            .bind(&f.display_name)
            .bind(&f.content_type)
            .bind(f.locked.unwrap_or(false))
            .bind(f.lock_at)
            .bind(f.unlock_at)
            .bind(f.file_state.as_deref().unwrap_or("available"))
            .bind(f.workflow_state.as_deref().unwrap_or("processed"))
            .bind(att_pos)
            .bind(&f.category)
            .bind(scope.stored(root_att_id)?)
            .bind(scope.stored(att_cid)?)
            .bind(scope.stored_opt(f.usage_rights_id)?)
            .bind(f.size)
            .bind(&f.md5)
            .bind(&f.encoding)
            .bind(&f.media_entry_id)
            .bind(&f.visibility_level)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
            att_pos += 1;
        }

        Ok(new_folder)
    })
}

/// `attachment.context_module_tags.exists?` (`ContextModuleItem`).
pub async fn attachment_has_module_tags(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_tags \
         WHERE content_type = 'Attachment' AND content_id = $1 \
         AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

/// `Enrollment#type` for `@context_membership`.
pub async fn enrollment_type(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT type FROM enrollments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `InstAccessToken.find_user_by_uuid_prefer_local`: `User.active.where(uuid:).order(:id).first`.
pub async fn active_user_id_by_uuid(pool: &PgPool, uuid: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM users WHERE uuid = $1 AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
    )
    .bind(uuid)
    .fetch_optional(pool)
    .await
}

/// Whether the user has any `account_users` row (an admin anywhere).
pub async fn user_has_account_users(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM account_users WHERE user_id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// Whether the user has an active `account_users` row on this account.
pub async fn user_is_direct_account_user(pool: &PgPool, account_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_users WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active')",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether the user has an active pseudonym on the account (`SisPseudonym.for(..., require_sis: false)`).
pub async fn user_has_active_pseudonym_on(pool: &PgPool, user_id: i64, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pseudonyms WHERE user_id = $1 AND account_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

/// The course behind an attachment context that `can_replace_file?` reads
/// through `@context.context`: an assignment's or a quiz submission's quiz's.
pub async fn context_course_id(pool: &PgPool, context_type: &str, context_id: i64) -> Result<Option<i64>, sqlx::Error> {
    let sql = match context_type {
        "Assignment" => "SELECT context_id FROM assignments WHERE id = $1 AND context_type = 'Course'",
        "Submission" => {
            "SELECT a.context_id FROM submissions s JOIN assignments a ON a.id = s.assignment_id \
             WHERE s.id = $1 AND a.context_type = 'Course'"
        }
        "Quizzes::QuizSubmission" => {
            "SELECT q.context_id FROM quiz_submissions qs JOIN quizzes q ON q.id = qs.quiz_id \
             WHERE qs.id = $1 AND q.context_type = 'Course'"
        }
        _ => return Ok(None),
    };
    sqlx::query_scalar(sql).bind(context_id).fetch_optional(pool).await
}

/// `Account#limited_access_for_user?(user)` once the root feature is on: the
/// course's account has `enable_limited_access_for_students` and the user has
/// a not-deleted (`Enrollment.active`) student enrollment in one of that account's courses. `None` when
/// the account's settings can't be read as a plain flag.
pub async fn course_account_limits_user(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Option<bool>, sqlx::Error> {
    let row: Option<(i64, Option<String>, String)> = sqlx::query_as(
        "SELECT a.id, a.settings, a.workflow_state FROM courses c JOIN accounts a ON a.id = c.account_id WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some((account_id, settings, state)) = row else { return Ok(None) };
    let settings = settings.unwrap_or_default();
    let on = if settings.contains(":enable_limited_access_for_students: true") {
        true
    } else if settings.contains("enable_limited_access_for_students") {
        return Ok(None);
    } else {
        false
    };
    if !on || state == "deleted" {
        return Ok(Some(false));
    }
    let enrolled: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments e JOIN courses c ON c.id = e.course_id \
         WHERE e.user_id = $1 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND e.workflow_state <> 'deleted' AND c.account_id = $2)",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await?;
    Ok(Some(enrolled))
}

/// `User#student_in_limited_access_account?` once the root feature is on: an
/// account of one of the user's active student enrollments has
/// `enable_limited_access_for_students`. `None` when a setting isn't a plain flag.
pub async fn user_in_limited_access_account(pool: &PgPool, user_id: i64) -> Result<Option<bool>, sqlx::Error> {
    let settings: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT DISTINCT a.settings FROM enrollments e JOIN courses c ON c.id = e.course_id \
         JOIN accounts a ON a.id = c.account_id \
         WHERE e.user_id = $1 AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND e.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut any = false;
    for s in settings.into_iter().flatten() {
        if s.contains(":enable_limited_access_for_students: true") {
            any = true;
        } else if s.contains("enable_limited_access_for_students") {
            return Ok(None);
        }
    }
    Ok(Some(any))
}

/// `get_all_pertinent_contexts`' courses for a user: Rails' own `Course Load`
/// (`.current.active_by_date` through `enrollments` and `enrollment_states`),
/// with no `ORDER BY`, so both servers read the heap's order. A course
/// repeats once per matching enrollment.
/// `get_all_pertinent_contexts`' courses; `only`: `only_contexts`' course ids
/// (`where(id: course_ids)`).
pub async fn pertinent_course_ids(pool: &PgPool, user_id: i64, only: Option<&[i64]>) -> Result<Vec<i64>, sqlx::Error> {
    let filter = if only.is_some() { " AND \"courses\".\"id\" = ANY($2)" } else { "" };
    let sql = format!(
        "SELECT \"courses\".id FROM \"public\".\"courses\" INNER JOIN \"public\".\"enrollments\" ON \"enrollments\".\"course_id\" = \"courses\".\"id\" \
         AND (enrollments.workflow_state<>'deleted') INNER JOIN \"public\".\"enrollment_states\" ON \"enrollment_states\".\"enrollment_id\" = \"enrollments\".\"id\" \
         WHERE \"enrollments\".\"user_id\" = $1 AND (enrollments.workflow_state='active' AND (courses.workflow_state='available' \
         OR courses.workflow_state IN ('created', 'claimed') AND enrollments.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment'))) \
         AND (enrollment_states.state = 'active'){filter}"
    );
    let q = sqlx::query_scalar(&sql).bind(user_id);
    match only {
        Some(ids) => q.bind(ids).fetch_all(pool).await,
        None => q.fetch_all(pool).await,
    }
}

/// One of `cached_currentish_enrollments` (`current_and_invited`) as
/// `filter_visible_groups_for_user` reads it.
#[derive(Debug, sqlx::FromRow)]
pub struct CurrentishEnrollment {
    pub id: i64,
    pub course_id: i64,
    pub enrollment_type: String,
    pub course_available: bool,
    pub state: Option<String>,
    pub restricted_access: Option<bool>,
    /// The stored state is still valid, so Rails' `ensure_current_state` keeps it.
    pub state_current: bool,
}

pub async fn currentish_enrollments(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<CurrentishEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.course_id, e.type AS enrollment_type, c.workflow_state = 'available' AS course_available, es.state, es.restricted_access, \
         COALESCE(es.state_is_current AND es.access_is_current AND (es.state_valid_until IS NULL OR es.state_valid_until > $2), false) AS state_current \
         FROM enrollments e JOIN courses c ON c.id = e.course_id \
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.user_id = $1 AND (e.workflow_state='active' AND (c.workflow_state='available' OR c.workflow_state IN ('created', 'claimed') \
         AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')) \
         OR e.workflow_state='invited' AND (c.workflow_state='available' OR c.workflow_state<>'deleted' \
         AND e.type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment','StudentViewEnrollment')))",
    )
    .bind(user_id)
    .bind(now)
    .fetch_all(pool)
    .await
}

/// Whether the user has any group membership row (`current_groups` candidates).
pub async fn user_has_group_memberships(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM group_memberships WHERE user_id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

/// An id addresses the current has_one row. Supplying no id replaces it.
pub enum DurationChange {
    Replace(Option<f64>),
    Update(i64, Option<f64>),
    Destroy(i64),
}

pub async fn save_attachment_duration(
    conn: &mut sqlx::PgConnection,
    att: &AttachmentRow,
    change: DurationChange,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    match change {
        DurationChange::Replace(seconds) => {
            sqlx::query("DELETE FROM estimated_durations WHERE attachment_id = $1")
                .bind(att.id)
                .execute(&mut *conn)
                .await?;
            sqlx::query(
                "INSERT INTO estimated_durations (duration, attachment_id, root_account_id, created_at, updated_at)
                 VALUES (make_interval(secs => $1), $2, $3, $4, $4)",
            )
            .bind(seconds)
            .bind(att.id)
            .bind(att.root_account_id)
            .bind(now)
            .execute(conn)
            .await?;
        }
        DurationChange::Update(id, seconds) => {
            sqlx::query(
                "UPDATE estimated_durations SET duration = make_interval(secs => $1), updated_at = $2
                 WHERE id = $3 AND attachment_id = $4 AND duration IS DISTINCT FROM make_interval(secs => $1)",
            )
            .bind(seconds)
            .bind(now)
            .bind(id)
            .bind(att.id)
            .execute(conn)
            .await?;
        }
        DurationChange::Destroy(id) => {
            sqlx::query("DELETE FROM estimated_durations WHERE id = $1 AND attachment_id = $2")
                .bind(id)
                .bind(att.id)
                .execute(conn)
                .await?;
        }
    }
    Ok(())
}

/// Association's root account, with the syllabus concern kept distinct.
pub async fn attachment_association_root(
    pool: &PgPool,
    attachment_id: i64,
    context_type: &str,
    context_id: i64,
    concern: Option<&str>,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(root_account_id, 0) FROM attachment_associations WHERE attachment_id = $1 \
         AND context_type = $2 AND context_id = $3 AND context_concern IS NOT DISTINCT FROM $4 LIMIT 1",
    )
    .bind(attachment_id)
    .bind(context_type)
    .bind(context_id)
    .bind(concern)
    .fetch_optional(pool)
    .await
}

/// An assessment question's bank context (`AssessmentQuestion#context`), and
/// whether the question is used by any quiz question.
pub async fn assessment_question_context(
    pool: &PgPool,
    question_id: i64,
) -> Result<Option<(Option<String>, Option<i64>, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT b.context_type, b.context_id, \
                EXISTS(SELECT 1 FROM quiz_questions qq WHERE qq.assessment_question_id = q.id) \
         FROM assessment_questions q JOIN assessment_question_banks b ON b.id = q.assessment_question_bank_id \
         WHERE q.id = $1",
    )
    .bind(question_id)
    .fetch_optional(pool)
    .await
}

/// `AssessmentQuestion#name`, for the question as `@context`.
pub async fn assessment_question_name(pool: &PgPool, question_id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM assessment_questions WHERE id = $1").bind(question_id).fetch_optional(pool).await
}

/// `Attachment#clone_for(context)` into a context with no folders (an
/// `AssessmentQuestion`), on one shard and without `overwrite`: record the
/// source's `ClonedItem`, then copy the row as a new root-linked attachment.
/// Returns `(id, uuid)` of the copy, or the existing active copy in that
/// context (`find_existing_attachment_for_clone`). `None` if the source is gone.
pub async fn clone_attachment_into(
    pool: &PgPool,
    source_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    migration_key: &str,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    let src: Option<(Option<i64>,)> = sqlx::query_as("SELECT cloned_item_id FROM attachments WHERE id = $1")
        .bind(source_id)
        .fetch_optional(pool)
        .await?;
    let Some((cloned,)) = src else {
        return Ok(None);
    };
    let cloned_item_id = match cloned {
        Some(c) => c,
        None => {
            let c = ensure_cloned_item(pool, "Attachment", source_id, now).await?;
            { let mut scope = crate::shards::WriteScope::for_parent(pool, source_id).await?; let __r = sqlx::query("UPDATE attachments SET cloned_item_id = $1 WHERE id = $2")
                .bind(scope.stored(c)?)
                .bind(scope.stored(source_id)?)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            c
        }
    };
    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, uuid FROM attachments \
         WHERE context_type = $1 AND context_id = $2 AND file_state <> 'deleted' \
           AND (id = $3 OR (cloned_item_id = $4 AND (migration_id IS NULL OR migration_id = $5))) \
         ORDER BY id = $3 DESC LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(source_id)
    .bind(cloned_item_id)
    .bind(migration_key)
    .fetch_optional(pool)
    .await?;
    if existing.is_some() {
        return Ok(existing);
    }
    let row: (i64, String) = { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __raw: (i64, String) = sqlx::query_as(
        "INSERT INTO attachments \
           (context_id, context_type, size, folder_id, content_type, filename, uuid, display_name, \
            created_at, updated_at, workflow_state, user_id, locked, file_state, deleted_at, position, \
            lock_at, unlock_at, could_be_locked, root_attachment_id, cloned_item_id, migration_id, \
            namespace, media_entry_id, md5, encoding, need_notify, upload_error_message, \
            replacement_attachment_id, usage_rights_id, modified_at, viewed_at, instfs_uuid, \
            root_account_id, category, word_count, visibility_level, only_visible_to_overrides) \
         SELECT $2, $3, s.size, NULL, s.content_type, s.filename, $4, s.display_name, \
            $5, $5, 'processed', NULL, s.locked, s.file_state, s.deleted_at, s.position, \
            s.lock_at, s.unlock_at, s.could_be_locked, COALESCE(s.root_attachment_id, s.id), $6, $7, \
            s.namespace, s.media_entry_id, s.md5, s.encoding, s.need_notify, s.upload_error_message, \
            s.replacement_attachment_id, s.usage_rights_id, s.modified_at, s.viewed_at, s.instfs_uuid, \
            $8, s.category, s.word_count, s.visibility_level, s.only_visible_to_overrides \
         FROM attachments s WHERE s.id = $1 \
         RETURNING id, uuid",
    )
    .bind(scope.stored(source_id)?)
    .bind(scope.stored(context_id)?)
    .bind(context_type)
    .bind(uuid)
    .bind(now)
    .bind(scope.stored(cloned_item_id)?)
    .bind(migration_key)
    .bind(scope.stored_opt(root_account_id)?)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = (scope.returned(__raw.0)?, __raw.1); scope.tx.commit().await?; __r };
    Ok(Some(row))
}

/// Whether a blueprint child course's copy of this file exists
/// (`MasterCourses::ChildContentTag` for the attachment).
pub async fn attachment_has_child_content_tag(pool: &PgPool, attachment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM master_courses_child_content_tags \
         WHERE content_type = 'Attachment' AND content_id = $1)",
    )
    .bind(attachment_id)
    .fetch_one(pool)
    .await
}

/// `Attachment.find(id).update!(word_count:)` (`files#update_word_count`).
/// Returns `true` if the attachment row existed and was updated.
pub async fn update_attachment_word_count(
    pool: &PgPool,
    id: i64,
    word_count: i32,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let res = sqlx::query(
        "UPDATE attachments SET word_count = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(word_count)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    let __res = res.rows_affected() > 0;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Active root folders in a context matching `name`.
pub async fn root_folder_ids_by_name(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    name: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM folders \
         WHERE context_type = $1 AND context_id = $2 \
           AND parent_folder_id IS NULL AND workflow_state <> 'deleted' \
           AND name = $3",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(name)
    .fetch_all(pool)
    .await
}

/// Active sub-folders of `parent_folder_id` matching `name`.
pub async fn sub_folder_ids_by_name(
    pool: &PgPool,
    parent_folder_id: i64,
    name: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM folders \
         WHERE parent_folder_id = $1 AND workflow_state <> 'deleted' AND name = $2",
    )
    .bind(parent_folder_id)
    .bind(name)
    .fetch_all(pool)
    .await
}

/// `Folder#visible_file_attachments` (`file_state IN ('available', 'public')`).
pub async fn visible_folder_attachment_ids(
    pool: &PgPool,
    folder_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, display_name, filename FROM attachments \
         WHERE folder_id = $1 AND file_state IN ('available', 'public')",
    )
    .bind(folder_id)
    .fetch_all(pool)
    .await
}

// --- Wave 16 Batch 2 (files_store.rs) ---
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ThumbnailRow {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub content_type: String,
    pub filename: String,
    pub thumbnail: Option<String>,
    pub uuid: Option<String>,
}

pub async fn find_thumbnail_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<ThumbnailRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, parent_id, content_type, filename, thumbnail, uuid
         FROM thumbnails WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_thumbnail_by_parent_and_size(
    pool: &PgPool,
    parent_id: i64,
    size: &str,
) -> Result<Option<ThumbnailRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, parent_id, content_type, filename, thumbnail, uuid
         FROM thumbnails
         WHERE parent_id = $1 AND thumbnail = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(parent_id)
    .bind(size)
    .fetch_optional(pool)
    .await
}

pub async fn root_folders_in_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<FolderRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {FOLDER_COLS} FROM folders
         WHERE context_type = $1 AND context_id = $2
           AND parent_folder_id IS NULL AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC"
    ))
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_web_folder(
    pool: &PgPool,
    name: &str,
    full_name: &str,
    context_type: &str,
    context_id: i64,
    parent_folder_id: i64,
    workflow_state: &str,
    locked: Option<bool>,
    lock_at: Option<crate::civil_date::WideTime>,
    unlock_at: Option<crate::civil_date::WideTime>,
    position: i32,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO folders
            (name, full_name, context_type, context_id, parent_folder_id,
             workflow_state, locked, lock_at, unlock_at, position,
             root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12)
         RETURNING id",
    )
    .bind(name)
    .bind(full_name)
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored(parent_folder_id)?)
    .bind(workflow_state)
    .bind(locked)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(position)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_web_folder(
    pool: &PgPool,
    folder_id: i64,
    name: &str,
    full_name: &str,
    parent_folder_id: Option<i64>,
    workflow_state: &str,
    locked: Option<bool>,
    lock_at: Option<crate::civil_date::WideTime>,
    unlock_at: Option<crate::civil_date::WideTime>,
    position: Option<i32>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, folder_id).await?;
    sqlx::query(
        "UPDATE folders
         SET name = $2, full_name = $3, parent_folder_id = $4, workflow_state = $5,
             locked = $6, lock_at = $7, unlock_at = $8, position = $9, updated_at = $10
         WHERE id = $1",
    )
    .bind(scope.stored(folder_id)?)
    .bind(name)
    .bind(full_name)
    .bind(scope.stored_opt(parent_folder_id)?)
    .bind(workflow_state)
    .bind(locked)
    .bind(lock_at)
    .bind(unlock_at)
    .bind(position)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}


pub async fn active_context_images(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    include_hidden_locked: bool,
) -> Result<Vec<AttachmentRow>, sqlx::Error> {
    if include_hidden_locked {
        sqlx::query_as(&format!(
            "SELECT {ATTACHMENT_COLS} FROM attachments
             WHERE context_type = $1 AND context_id = $2
               AND file_state <> 'deleted' AND content_type LIKE 'image%'
             ORDER BY display_name ASC, id ASC"
        ))
        .bind(context_type)
        .bind(context_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(&format!(
            "SELECT a.* FROM attachments a
             JOIN folders f ON f.id = a.folder_id
             WHERE a.context_type = $1 AND a.context_id = $2
               AND a.file_state = 'available' AND a.content_type LIKE 'image%'
               AND a.locked IS NOT TRUE
               AND f.workflow_state = 'visible' AND f.locked IS NOT TRUE
             ORDER BY a.display_name ASC, a.id ASC"
        ))
        .bind(context_type)
        .bind(context_id)
        .fetch_all(pool)
        .await
    }
}


pub async fn attachment_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(t)::text FROM attachments t WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}


/// Attachment#can_read_through_assignment? checks the submitter and
/// observers against active submissions (including previous attempts
/// and published comments). Peer review uses all linked submissions.
pub async fn assignment_attachment_visible(
    pool: &PgPool,
    assignment: i64,
    course: i64,
    attachment: i64,
    viewer: i64,
    peer_reviews: bool,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS (
             SELECT 1 FROM submissions s
             WHERE s.assignment_id = $1 AND (
               (s.workflow_state <> 'deleted'
                AND (s.user_id = $4 OR EXISTS (
                  SELECT 1 FROM enrollments o
                  JOIN enrollments e ON e.user_id = o.associated_user_id AND e.course_id = o.course_id
                  WHERE o.course_id = $2 AND o.user_id = $4 AND o.type = 'ObserverEnrollment'
                    AND o.workflow_state NOT IN ('rejected', 'deleted')
                    AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                    AND e.workflow_state NOT IN ('rejected', 'deleted', 'inactive') AND e.user_id = s.user_id
                ))
                AND (
                  $3 = ANY(string_to_array(NULLIF(s.attachment_ids, ''), ',')::bigint[])
                  OR EXISTS (
                    SELECT 1 FROM versions v WHERE v.versionable_type = 'Submission' AND v.versionable_id = s.id
                      AND $3 = ANY(string_to_array((regexp_match(v.yaml, 'attachment_ids: [''"]([0-9,]+)[''"]'))[1], ',')::bigint[])
                  )
                  OR EXISTS (
                    SELECT 1 FROM submission_comments c WHERE c.submission_id = s.id
                      AND c.provisional_grade_id IS NULL AND c.draft = false AND c.hidden = false
                      AND $3 = ANY(string_to_array(NULLIF(c.attachment_ids, ''), ',')::bigint[])
                  )
                ))
               OR ($5 AND (s.attachment_id = $3 OR $3 = ANY(string_to_array(NULLIF(s.attachment_ids, ''), ',')::bigint[]))
                 AND EXISTS (SELECT 1 FROM attachment_associations aa WHERE aa.context_type = 'Submission'
                             AND aa.context_id = s.id AND aa.attachment_id = $3)
                 AND EXISTS (SELECT 1 FROM assessment_requests r WHERE r.asset_type = 'Submission'
                             AND r.asset_id = s.id AND r.assessor_id = $4)
                 AND EXISTS (SELECT 1 FROM enrollments e WHERE e.course_id = $2 AND e.user_id = s.user_id
                             AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND e.workflow_state = 'active'))
             )
           )"#,
    )
    .bind(assignment)
    .bind(course)
    .bind(attachment)
    .bind(viewer)
    .bind(peer_reviews)
    .fetch_one(pool)
    .await
}

/// AssessmentQuestion#user_can_see_through_quiz_question? restricts the
/// candidate quizzes to courses in which the viewer has an active enrollment.
pub async fn assessment_question_quizzes(
    pool: &PgPool,
    question: i64,
    viewer: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT q.id FROM quizzes q JOIN quiz_questions qq ON qq.quiz_id = q.id
         JOIN enrollments e ON e.course_id = q.context_id AND e.user_id = $2
         WHERE qq.assessment_question_id = $1 AND q.context_type = 'Course' AND e.workflow_state = 'active'",
    )
    .bind(question)
    .bind(viewer)
    .fetch_all(pool)
    .await
}

/// Attachment#make_childless picks one surviving copy to own the content.
pub async fn first_attachment_child(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM attachments WHERE root_attachment_id=$1 ORDER BY id LIMIT 1")
        .bind(id).fetch_optional(pool).await
}

/// Promote one copy before the root file is removed by purge or expiration.
pub async fn promote_attachment(
    tx: &mut sqlx::PgConnection, id: i64, child: i64,
    instfs: Option<&str>, filename: Option<&str>, now: NaiveDateTime,
) -> Result<(i64, Option<String>, Option<i64>, bool), sqlx::Error> {
        let promoted = sqlx::query_as("UPDATE attachments a
            SET root_attachment_id=NULL, filename=COALESCE($5,src.filename,a.filename),
                size=src.size,md5=src.md5,content_type=COALESCE(a.content_type,src.content_type),
                instfs_uuid=$3,workflow_state='processed',updated_at=$4
            FROM attachments src WHERE src.id=$1 AND a.id=$2 AND a.root_attachment_id=src.id
            RETURNING a.id,a.context_type,a.context_id,COALESCE(a.encoding IS NULL AND a.content_type LIKE '%text%'
              AND a.context_type<>'SisBatch',false)")
            .bind(id).bind(child).bind(instfs).bind(now).bind(filename).fetch_one(&mut *tx).await?;
        sqlx::query("UPDATE attachments SET root_attachment_id=$2 WHERE root_attachment_id=$1")
            .bind(id).bind(child).execute(&mut *tx).await?;
    Ok(promoted)
}

/// Hard deletion of generated files. Preserve the children and remove the
/// dependent media tracks, estimated duration and asset reports in one save.
pub async fn purge_generated_attachment(
    pool: &PgPool, id: i64, broken: bool, promote: Option<i64>,
    instfs: Option<&str>, filename: Option<&str>, now: NaiveDateTime,
) -> Result<Option<(i64, Option<String>, Option<i64>, bool)>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let local_id = scope.stored(id)?;
    let mut promoted = None;
    if broken {
        sqlx::query("UPDATE attachments SET root_attachment_id=NULL,file_state='broken'
                     WHERE root_attachment_id=$1").bind(local_id).execute(&mut *scope.tx).await?;
    } else if let Some(child) = promote {
        let local_child = scope.stored(child)?;
        let (pid, ctx_type, ctx_id, flag) =
            promote_attachment(&mut scope.tx, local_id, local_child, instfs, filename, now).await?;
        promoted = Some((scope.returned(pid)?, ctx_type, scope.returned_opt(ctx_id)?, flag));
    }
    for sql in [
        "UPDATE attachments a SET position=a.position-1 FROM attachments removed
         WHERE removed.id=$1 AND a.folder_id IS NOT DISTINCT FROM removed.folder_id AND a.position>removed.position",
        "DELETE FROM media_tracks WHERE attachment_id=$1",
        "DELETE FROM estimated_durations WHERE attachment_id=$1",
        "DELETE FROM lti_asset_reports WHERE lti_asset_id IN
           (SELECT id FROM lti_assets WHERE attachment_id=$1)",
        "DELETE FROM lti_assets WHERE attachment_id=$1",
        "DELETE FROM attachments WHERE id=$1",
    ] {
        sqlx::query(sql).bind(local_id).execute(&mut *scope.tx).await?;
    }
    scope.tx.commit().await?;
    Ok(promoted)
}

/// `merged_user_scope` finds a deleted user that was merged into another.
/// `get_context(user_scope: merged_user_scope)`: `User.active.or(merged)`
/// finds the user; `Some(true)` when it's `deleted?` (merged away).
pub async fn user_active_or_merged(pool: &PgPool, user_id: i64) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT workflow_state = 'deleted' FROM users
         WHERE id = $1 AND (workflow_state <> 'deleted' OR merged_into_user_id IS NOT NULL)",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `FilesController#context_for_file_after_user_merge`: the user down the
/// active merge chain whose files hold `file_id` (`.first`, by user id).
pub async fn user_after_merge_for_file(pool: &PgPool, from_user: i64, file_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT users.id FROM (WITH RECURSIVE user_mergers AS ( \
           SELECT umd.from_user_id, umd.user_id FROM user_merge_data umd \
           WHERE umd.from_user_id = $1 AND umd.workflow_state = 'active' \
           UNION \
           SELECT umd.from_user_id, umd.user_id FROM user_merge_data umd \
           INNER JOIN user_mergers ON user_mergers.user_id = umd.from_user_id \
           WHERE umd.workflow_state = 'active' AND umd.user_id < 10000000000000 \
         ) SELECT * FROM user_mergers) AS user_mergers \
         INNER JOIN users ON users.id = user_mergers.user_id \
         INNER JOIN attachments ON attachments.context_type = 'User' AND attachments.context_id = users.id \
         WHERE attachments.id = $2 ORDER BY users.id ASC LIMIT 1",
    )
    .bind(from_user)
    .bind(file_id)
    .fetch_optional(pool)
    .await
}

pub async fn merged_user_exists(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE id = $1 AND workflow_state = 'deleted' AND merged_into_user_id IS NOT NULL)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}


/// `folder.parent_folder = parent; folder.save` with nothing else changed.
pub async fn set_folder_parent(pool: &PgPool, folder_id: i64, parent_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, folder_id).await?;
    let __res = {
    sqlx::query("UPDATE folders SET parent_folder_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(folder_id)?)
        .bind(scope.stored(parent_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Attachment.make_unique_filename` (`app/models/attachment.rb:2315-2334`).
pub fn make_unique_filename(filename: &str, existing: &[String], attempts: usize) -> String {
    if attempts <= 1 && !existing.iter().any(|e| e == filename) {
        return filename.to_string();
    }
    let (dir, leaf) = match filename.rfind('/') {
        Some(i) => (&filename[..=i], &filename[i + 1..]),
        None => ("", filename),
    };
    let (base, ext) = split_multi_ext(leaf);
    if attempts >= 8 {
        return format!("{dir}{base}-{}{ext}", crate::submissions_grading::generate_uuid_v4());
    }
    for n in attempts.max(1)..8 {
        let candidate = format!("{dir}{base}-{n}{ext}");
        if !existing.iter().any(|e| e == &candidate) {
            return candidate;
        }
    }
    format!("{dir}{base}-{}{ext}", crate::submissions_grading::generate_uuid_v4())
}

/// Matches Ruby regex `filename[/(\.[A-Za-z][A-Za-z0-9]*)*(\.[A-Za-z0-9]*)$/]`.
fn split_multi_ext(leaf: &str) -> (&str, &str) {
    let bytes = leaf.as_bytes();
    let Some(last_dot) = bytes.iter().rposition(|&b| b == b'.') else {
        return (leaf, "");
    };
    if !bytes[last_dot + 1..].iter().all(|b| b.is_ascii_alphanumeric()) {
        return (leaf, "");
    }
    let mut start = last_dot;
    while start > 0 {
        let prefix = &bytes[..start];
        let Some(prev_dot) = prefix.iter().rposition(|&b| b == b'.') else {
            break;
        };
        let seg = &bytes[prev_dot + 1..start];
        if !seg.is_empty()
            && seg[0].is_ascii_alphabetic()
            && seg[1..].iter().all(|b| b.is_ascii_alphanumeric())
        {
            start = prev_dot;
        } else {
            break;
        }
    }
    (&leaf[..start], &leaf[start..])
}
