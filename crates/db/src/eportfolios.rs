//! Queries for `eportfolios`, `eportfolio_categories`, and `eportfolio_entries`.

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct EportfolioRow {
    pub id: i64,
    pub user_id: i64,
    pub name: Option<String>,
    pub public: Option<bool>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub uuid: Option<String>,
    pub workflow_state: String,
    pub deleted_at: Option<NaiveDateTime>,
    pub spam_status: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct EportfolioCategoryRow {
    pub id: i64,
    pub eportfolio_id: i64,
    pub name: Option<String>,
    pub position: Option<i32>,
    pub slug: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct EportfolioEntryRow {
    pub id: i64,
    pub eportfolio_id: i64,
    pub eportfolio_category_id: i64,
    pub position: Option<i32>,
    pub name: Option<String>,
    pub allow_comments: Option<bool>,
    pub show_comments: Option<bool>,
    pub slug: Option<String>,
    pub content: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

const EP_COLS: &str = "id, user_id, name, public, created_at, updated_at, uuid, workflow_state, deleted_at, spam_status";
const CAT_COLS: &str = "id, eportfolio_id, name, position, slug, created_at, updated_at";
const ENTRY_COLS: &str = "id, eportfolio_id, eportfolio_category_id, position, name, allow_comments, show_comments, slug, content, created_at, updated_at";

/// Raw YAML `settings` column of an account (`None` if the account row does not exist).
pub async fn account_settings(pool: &PgPool, account_id: i64) -> Result<Option<Option<String>>, Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT settings FROM public.accounts WHERE id = $1")
            .bind(account_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(s,)| s))
}

pub async fn find_eportfolio(pool: &PgPool, id: i64) -> Result<Option<EportfolioRow>, Error> {
    let sql = format!("SELECT {EP_COLS} FROM eportfolios WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn find_active_eportfolio(pool: &PgPool, id: i64) -> Result<Option<EportfolioRow>, Error> {
    let sql = format!("SELECT {EP_COLS} FROM eportfolios WHERE id = $1 AND workflow_state <> 'deleted'");
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

pub async fn list_user_eportfolios(
    pool: &PgPool,
    user_id: i64,
    include_deleted: bool,
) -> Result<Vec<EportfolioRow>, Error> {
    let sql = if include_deleted {
        format!("SELECT {EP_COLS} FROM eportfolios WHERE user_id = $1 ORDER BY updated_at ASC")
    } else {
        format!("SELECT {EP_COLS} FROM eportfolios WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY updated_at ASC")
    };
    sqlx::query_as(&sql).bind(user_id).fetch_all(pool).await
}

pub async fn user_has_active_spam_eportfolio(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM eportfolios \
         WHERE user_id = $1 AND workflow_state <> 'deleted' \
         AND spam_status IN ('flagged_as_possible_spam', 'marked_as_spam'))",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn create_eportfolio(
    pool: &PgPool,
    user_id: i64,
    name: Option<&str>,
    public: Option<bool>,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<EportfolioRow, Error> {
    let sql = format!(
        "INSERT INTO eportfolios (user_id, name, public, uuid, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'active', $5, $5) RETURNING {EP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(user_id)
        .bind(name)
        .bind(public)
        .bind(uuid)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn update_eportfolio(
    pool: &PgPool,
    id: i64,
    name: Option<&str>,
    public: Option<bool>,
    spam_status: Option<&str>,
    now: NaiveDateTime,
) -> Result<EportfolioRow, Error> {
    let sql = format!(
        "UPDATE eportfolios SET name = $2, public = $3, spam_status = $4, updated_at = $5 \
         WHERE id = $1 RETURNING {EP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(name)
        .bind(public)
        .bind(spam_status)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn soft_delete_eportfolio(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<EportfolioRow, Error> {
    let sql = format!(
        "UPDATE eportfolios SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 \
         WHERE id = $1 RETURNING {EP_COLS}"
    );
    sqlx::query_as(&sql).bind(id).bind(now).fetch_one(pool).await
}

pub async fn restore_eportfolio(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<EportfolioRow, Error> {
    let sql = format!(
        "UPDATE eportfolios SET workflow_state = 'active', deleted_at = NULL, updated_at = $2 \
         WHERE id = $1 RETURNING {EP_COLS}"
    );
    sqlx::query_as(&sql).bind(id).bind(now).fetch_one(pool).await
}

pub async fn moderate_eportfolio(
    pool: &PgPool,
    id: i64,
    spam_status: &str,
    now: NaiveDateTime,
) -> Result<EportfolioRow, Error> {
    let sql = format!(
        "UPDATE eportfolios SET spam_status = $2, updated_at = $3 \
         WHERE id = $1 RETURNING {EP_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(spam_status)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn moderate_all_user_eportfolios(
    pool: &PgPool,
    user_id: i64,
    spam_status: &str,
    now: NaiveDateTime,
) -> Result<u64, Error> {
    let res = sqlx::query(
        "UPDATE eportfolios SET spam_status = $2, updated_at = $3 \
         WHERE user_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(spam_status)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

pub async fn touch_eportfolio(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query("UPDATE eportfolios SET updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(pool)
        .await
        .map(drop)
}

pub async fn list_categories(
    pool: &PgPool,
    eportfolio_id: i64,
) -> Result<Vec<EportfolioCategoryRow>, Error> {
    let sql = format!(
        "SELECT {CAT_COLS} FROM eportfolio_categories \
         WHERE eportfolio_id = $1 ORDER BY position ASC, id ASC"
    );
    sqlx::query_as(&sql).bind(eportfolio_id).fetch_all(pool).await
}

pub async fn find_category(
    pool: &PgPool,
    eportfolio_id: i64,
    id: i64,
) -> Result<Option<EportfolioCategoryRow>, Error> {
    let sql = format!(
        "SELECT {CAT_COLS} FROM eportfolio_categories WHERE eportfolio_id = $1 AND id = $2"
    );
    sqlx::query_as(&sql)
        .bind(eportfolio_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn count_category_slug(
    pool: &PgPool,
    eportfolio_id: i64,
    slug: &str,
    exclude_id: Option<i64>,
) -> Result<i64, Error> {
    match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM eportfolio_categories \
                 WHERE eportfolio_id = $1 AND slug = $2 AND id <> $3",
            )
            .bind(eportfolio_id)
            .bind(slug)
            .bind(eid)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM eportfolio_categories \
                 WHERE eportfolio_id = $1 AND slug = $2",
            )
            .bind(eportfolio_id)
            .bind(slug)
            .fetch_one(pool)
            .await
        }
    }
}

pub async fn next_category_position(pool: &PgPool, eportfolio_id: i64) -> Result<i32, Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM eportfolio_categories WHERE eportfolio_id = $1",
    )
    .bind(eportfolio_id)
    .fetch_one(pool)
    .await?;
    Ok(max.unwrap_or(0) + 1)
}

pub async fn create_category(
    pool: &PgPool,
    eportfolio_id: i64,
    name: &str,
    position: i32,
    slug: &str,
    now: NaiveDateTime,
) -> Result<EportfolioCategoryRow, Error> {
    let sql = format!(
        "INSERT INTO eportfolio_categories (eportfolio_id, name, position, slug, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $5) RETURNING {CAT_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(eportfolio_id)
        .bind(name)
        .bind(position)
        .bind(slug)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn update_category(
    pool: &PgPool,
    id: i64,
    name: &str,
    slug: &str,
    now: NaiveDateTime,
) -> Result<EportfolioCategoryRow, Error> {
    let sql = format!(
        "UPDATE eportfolio_categories SET name = $2, slug = $3, updated_at = $4 \
         WHERE id = $1 RETURNING {CAT_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(name)
        .bind(slug)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn delete_category(
    pool: &PgPool,
    cat: &EportfolioCategoryRow,
) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM eportfolio_entries WHERE eportfolio_category_id = $1")
        .bind(cat.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM eportfolio_categories WHERE id = $1")
        .bind(cat.id)
        .execute(&mut *tx)
        .await?;
    if let Some(pos) = cat.position {
        sqlx::query(
            "UPDATE eportfolio_categories SET position = position - 1 \
             WHERE eportfolio_id = $1 AND position > $2",
        )
        .bind(cat.eportfolio_id)
        .bind(pos)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

pub async fn list_entries_for_eportfolio(
    pool: &PgPool,
    eportfolio_id: i64,
) -> Result<Vec<EportfolioEntryRow>, Error> {
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM eportfolio_entries \
         WHERE eportfolio_id = $1 ORDER BY position ASC"
    );
    sqlx::query_as(&sql).bind(eportfolio_id).fetch_all(pool).await
}

pub async fn list_entries_for_category(
    pool: &PgPool,
    category_id: i64,
) -> Result<Vec<EportfolioEntryRow>, Error> {
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM eportfolio_entries \
         WHERE eportfolio_category_id = $1 ORDER BY position ASC, id ASC"
    );
    sqlx::query_as(&sql).bind(category_id).fetch_all(pool).await
}

pub async fn find_entry(
    pool: &PgPool,
    eportfolio_id: i64,
    id: i64,
) -> Result<Option<EportfolioEntryRow>, Error> {
    let sql = format!(
        "SELECT {ENTRY_COLS} FROM eportfolio_entries WHERE eportfolio_id = $1 AND id = $2"
    );
    sqlx::query_as(&sql)
        .bind(eportfolio_id)
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn count_entry_slug(
    pool: &PgPool,
    category_id: i64,
    slug: &str,
    exclude_id: Option<i64>,
) -> Result<i64, Error> {
    match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM eportfolio_entries \
                 WHERE eportfolio_category_id = $1 AND slug = $2 AND id <> $3",
            )
            .bind(category_id)
            .bind(slug)
            .bind(eid)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM eportfolio_entries \
                 WHERE eportfolio_category_id = $1 AND slug = $2",
            )
            .bind(category_id)
            .bind(slug)
            .fetch_one(pool)
            .await
        }
    }
}

pub async fn next_entry_position(pool: &PgPool, category_id: i64) -> Result<i32, Error> {
    let max: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM eportfolio_entries WHERE eportfolio_category_id = $1",
    )
    .bind(category_id)
    .fetch_one(pool)
    .await?;
    Ok(max.unwrap_or(0) + 1)
}

#[allow(clippy::too_many_arguments)]
pub async fn create_entry(
    pool: &PgPool,
    eportfolio_id: i64,
    category_id: i64,
    position: i32,
    name: &str,
    allow_comments: Option<bool>,
    show_comments: Option<bool>,
    slug: &str,
    content: Option<&str>,
    now: NaiveDateTime,
) -> Result<EportfolioEntryRow, Error> {
    let sql = format!(
        "INSERT INTO eportfolio_entries \
         (eportfolio_id, eportfolio_category_id, position, name, allow_comments, show_comments, slug, content, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9) RETURNING {ENTRY_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(eportfolio_id)
        .bind(category_id)
        .bind(position)
        .bind(name)
        .bind(allow_comments)
        .bind(show_comments)
        .bind(slug)
        .bind(content)
        .bind(now)
        .fetch_one(pool)
        .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_entry(
    pool: &PgPool,
    id: i64,
    category_id: i64,
    name: &str,
    allow_comments: Option<bool>,
    show_comments: Option<bool>,
    slug: &str,
    content: Option<&str>,
    now: NaiveDateTime,
) -> Result<EportfolioEntryRow, Error> {
    let sql = format!(
        "UPDATE eportfolio_entries \
         SET eportfolio_category_id = $2, name = $3, allow_comments = $4, show_comments = $5, \
             slug = $6, content = $7, updated_at = $8 \
         WHERE id = $1 RETURNING {ENTRY_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(category_id)
        .bind(name)
        .bind(allow_comments)
        .bind(show_comments)
        .bind(slug)
        .bind(content)
        .bind(now)
        .fetch_one(pool)
        .await
}

pub async fn delete_entry(pool: &PgPool, entry: &EportfolioEntryRow) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM eportfolio_entries WHERE id = $1")
        .bind(entry.id)
        .execute(&mut *tx)
        .await?;
    if let Some(pos) = entry.position {
        sqlx::query(
            "UPDATE eportfolio_entries SET position = position - 1 \
             WHERE eportfolio_category_id = $1 AND position > $2",
        )
        .bind(entry.eportfolio_category_id)
        .bind(pos)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

pub async fn user_has_recent_submissions(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM submissions s \
           INNER JOIN courses c ON c.id = s.course_id \
           INNER JOIN assignments a ON a.id = s.assignment_id \
           WHERE s.user_id = $1 \
             AND s.workflow_state IN ('submitted', 'graded') \
             AND c.workflow_state NOT IN ('created', 'claimed', 'deleted') \
             AND a.workflow_state NOT IN ('unpublished', 'deleted') \
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `@portfolio.user.submissions.where(id:).first&.assignment&.title`: the
/// owner's non-deleted submission's assignment title.
pub async fn owner_submission_assignment_title(
    pool: &PgPool,
    user_id: i64,
    submission_id: i64,
) -> Result<Option<Option<String>>, Error> {
    sqlx::query_scalar(
        "SELECT a.title FROM submissions s JOIN assignments a ON a.id = s.assignment_id \
         WHERE s.user_id = $1 AND s.id = $2 AND s.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

pub async fn submission_exists_for_user(
    pool: &PgPool,
    user_id: i64,
    submission_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions WHERE user_id = $1 AND id = $2)",
    )
    .bind(user_id)
    .bind(submission_id)
    .fetch_one(pool)
    .await
}

pub async fn active_attachment_exists_for_user(
    pool: &PgPool,
    user_id: i64,
    attachment_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM attachments \
         WHERE context_type = 'User' AND context_id = $1 \
         AND file_state <> 'deleted' AND id = $2)",
    )
    .bind(user_id)
    .bind(attachment_id)
    .fetch_one(pool)
    .await
}

/// `user.attachments.exists?` (any file state): the owner's file list and
/// `file_uuid_*` divs, which Rails renders in no fixed order.
pub async fn user_has_any_attachment(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM attachments WHERE context_type = 'User' AND context_id = $1)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `entry.page_comments.exists?`.
pub async fn entry_has_page_comments(pool: &PgPool, entry_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM page_comments WHERE page_type = 'EportfolioEntry' AND page_id = $1)")
        .bind(entry_id)
        .fetch_one(pool)
        .await
}

/// A user file for the eportfolio editing templates: `(id, uuid, file_state, display_name, content_type, folder_id)`.
pub type OwnerFile = (i64, Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>);

/// `user.attachments` (every file state).
pub async fn user_attachments(pool: &PgPool, user_id: i64) -> Result<Vec<OwnerFile>, Error> {
    sqlx::query_as(
        "SELECT id, uuid, file_state, display_name, content_type, folder_id FROM attachments \
         WHERE context_type = 'User' AND context_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `user.active_folders` (`workflow_state <> 'deleted'`, by name): `(id, name, parent_folder_id)`.
pub async fn user_active_folders(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<i64>)>, Error> {
    sqlx::query_as(
        "SELECT id, name, parent_folder_id FROM folders \
         WHERE context_type = 'User' AND context_id = $1 AND workflow_state <> 'deleted' ORDER BY name, id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `eportfolio_page_attributes`' `@recent_submissions`: `(id, assignment title, course name,
/// submitted_at, updated_at, version attachment ids, created_at)`, newest first.
pub async fn user_recent_submissions(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<String>, Option<NaiveDateTime>, NaiveDateTime, Option<String>, NaiveDateTime)>, Error> {
    sqlx::query_as(
        "SELECT s.id, a.title, c.name, s.submitted_at, s.updated_at, concat_ws(',', s.attachment_ids, s.attachment_id), s.created_at \
         FROM submissions s JOIN courses c ON c.id = s.course_id JOIN assignments a ON a.id = s.assignment_id \
         WHERE s.user_id = $1 AND s.workflow_state IN ('submitted', 'graded') \
           AND c.workflow_state NOT IN ('created', 'claimed', 'deleted') \
           AND a.workflow_state NOT IN ('unpublished', 'deleted') \
         ORDER BY s.created_at DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `entry.page_comments` (`created_at DESC`): `(id, message, user name, created_at)`.
pub async fn entry_page_comments(
    pool: &PgPool,
    entry_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<String>, NaiveDateTime)>, Error> {
    sqlx::query_as(
        "SELECT c.id, c.message, u.name, c.created_at FROM page_comments c LEFT JOIN users u ON u.id = c.user_id \
         WHERE c.page_type = 'EportfolioEntry' AND c.page_id = $1 ORDER BY c.created_at DESC",
    )
    .bind(entry_id)
    .fetch_all(pool)
    .await
}

/// `@portfolio.attachments.not_deleted.where(display_name: "eportfolio.zip",
/// workflow_state: [...], user_id:)`, oldest first.
pub async fn eportfolio_zip_attachments(
    pool: &PgPool,
    eportfolio_id: i64,
    user_id: i64,
) -> Result<Vec<crate::submissions_rows::SubmissionZipAttachmentRow>, Error> {
    let cols = crate::submissions_rows::ZIP_ATT_COLS;
    let sql = format!(
        "SELECT {cols} FROM public.attachments \
         WHERE context_type = 'Eportfolio' AND context_id = $1 AND file_state <> 'deleted' \
           AND display_name = 'eportfolio.zip' \
           AND workflow_state IN ('to_be_zipped', 'zipping', 'zipped', 'unattached') \
           AND user_id = $2 \
         ORDER BY created_at ASC, id ASC"
    );
    sqlx::query_as(&sql).bind(eportfolio_id).bind(user_id).fetch_all(pool).await
}

/// `@portfolio.attachments.build(display_name: "eportfolio.zip")` saved as
/// `to_be_zipped` with `file_state` "0" (the domain root's namespace).
pub async fn create_eportfolio_zip_attachment(
    pool: &PgPool,
    eportfolio_id: i64,
    user_id: i64,
    root_account_id: i64,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<crate::submissions_rows::SubmissionZipAttachmentRow, Error> {
    let cols = crate::submissions_rows::ZIP_ATT_COLS;
    let sql = format!(
        "INSERT INTO attachments ( \
             context_id, context_type, content_type, display_name, uuid, \
             created_at, updated_at, modified_at, workflow_state, file_state, \
             user_id, namespace, root_account_id, category, \
             visibility_level, only_visible_to_overrides \
         ) VALUES ( \
             $1, 'Eportfolio', 'unknown/unknown', 'eportfolio.zip', $2, \
             $3, $3, $3, 'to_be_zipped', '0', \
             $4, $5, $6, 'uncategorized', \
             'inherit', FALSE \
         ) RETURNING {cols}"
    );
    let mut scope = crate::shards::WriteScope::for_parent(pool, eportfolio_id).await?;
    let local_root = scope.stored(root_account_id)?;
    let mut row: crate::submissions_rows::SubmissionZipAttachmentRow = sqlx::query_as(&sql)
        .bind(scope.stored(eportfolio_id)?)
        .bind(uuid)
        .bind(now)
        .bind(scope.stored(user_id)?)
        .bind(format!("account_{local_root}"))
        .bind(local_root)
        .fetch_one(&mut *scope.tx)
        .await?;
    // `Attachment#touch_context_if_appropriate`
    sqlx::query("UPDATE eportfolios SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(eportfolio_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    row.id = scope.returned(row.id)?;
    row.folder_id = scope.returned_opt(row.folder_id)?;
    scope.tx.commit().await?;
    Ok(row)
}

/// The owner's recent submissions as `eportfolios#recent_submissions` orders
/// them (`COALESCE(submitted_at, created_at) DESC`): `(id, assignment_id,
/// course_id, assignment title, course name, version attachment ids, sort key)`.
pub async fn owner_recent_submissions(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, i64, i64, Option<String>, Option<String>, Option<String>, NaiveDateTime)>, Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, c.id, a.title, c.name, concat_ws(',', s.attachment_ids, s.attachment_id), COALESCE(s.submitted_at, s.created_at) \
         FROM submissions s JOIN courses c ON c.id = s.course_id JOIN assignments a ON a.id = s.assignment_id \
         WHERE s.user_id = $1 AND s.workflow_state IN ('submitted', 'graded') \
           AND c.workflow_state NOT IN ('created', 'claimed', 'deleted') \
           AND a.workflow_state NOT IN ('unpublished', 'deleted') \
         ORDER BY 7 DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `@portfolio.user.submissions.find(id)` (the association skips deleted
/// rows): the submission's assignment and that assignment's course.
pub async fn owner_submission_assignment(
    pool: &PgPool,
    user_id: i64,
    submission_id: i64,
) -> Result<Option<(i64, String, i64)>, Error> {
    sqlx::query_as(
        "SELECT a.id, a.context_type, a.context_id FROM submissions s JOIN assignments a ON a.id = s.assignment_id \
         WHERE s.user_id = $1 AND s.id = $2 AND s.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// Reorder `eportfolio_categories` for an ePortfolio (`update_order`), returning `(id, position)` pairs.
pub async fn reorder_categories(
    pool: &PgPool,
    eportfolio_id: i64,
    ordered_ids: &[i64],
    _now: NaiveDateTime,
) -> Result<Vec<(i64, i32)>, Error> {
    let mut tx = pool.begin().await?;
    let existing: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM eportfolio_categories WHERE eportfolio_id = $1 ORDER BY position ASC, id ASC",
    )
    .bind(eportfolio_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut final_order: Vec<i64> = Vec::with_capacity(existing.len());
    for &id in ordered_ids {
        if existing.contains(&id) && !final_order.contains(&id) {
            final_order.push(id);
        }
    }
    for id in existing {
        if !final_order.contains(&id) {
            final_order.push(id);
        }
    }
    for (idx, id) in final_order.iter().enumerate() {
        sqlx::query("UPDATE eportfolio_categories SET position = $1 WHERE id = $2 AND eportfolio_id = $3")
            .bind((idx + 1) as i32)
            .bind(id)
            .bind(eportfolio_id)
            .execute(&mut *tx)
            .await?;
    }
    let rows: Vec<(i64, i32)> = sqlx::query_as(
        "SELECT id, COALESCE(position, 0) FROM eportfolio_categories WHERE eportfolio_id = $1 ORDER BY position ASC, id ASC",
    )
    .bind(eportfolio_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Reorder `eportfolio_entries` for a category (`update_order`), returning `(id, position)` pairs.
pub async fn reorder_entries(
    pool: &PgPool,
    eportfolio_id: i64,
    category_id: i64,
    ordered_ids: &[i64],
    _now: NaiveDateTime,
) -> Result<Vec<(i64, i32)>, Error> {
    let mut tx = pool.begin().await?;
    let existing: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM eportfolio_entries WHERE eportfolio_id = $1 AND eportfolio_category_id = $2 ORDER BY position ASC, id ASC",
    )
    .bind(eportfolio_id)
    .bind(category_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut final_order: Vec<i64> = Vec::with_capacity(existing.len());
    for &id in ordered_ids {
        if existing.contains(&id) && !final_order.contains(&id) {
            final_order.push(id);
        }
    }
    for id in existing {
        if !final_order.contains(&id) {
            final_order.push(id);
        }
    }
    for (idx, id) in final_order.iter().enumerate() {
        sqlx::query(
            "UPDATE eportfolio_entries SET position = $1 \
             WHERE id = $2 AND eportfolio_id = $3 AND eportfolio_category_id = $4",
        )
        .bind((idx + 1) as i32)
        .bind(id)
        .bind(eportfolio_id)
        .bind(category_id)
        .execute(&mut *tx)
        .await?;
    }
    let rows: Vec<(i64, i32)> = sqlx::query_as(
        "SELECT id, COALESCE(position, 0) FROM eportfolio_entries \
         WHERE eportfolio_id = $1 ORDER BY id ASC",
    )
    .bind(eportfolio_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}
