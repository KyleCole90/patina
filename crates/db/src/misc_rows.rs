//! Small reads for the routes outside any big area (security, misc pages).

use sqlx::{FromRow, PgPool};

use crate::Error;

/// The account columns `SecurityController#openid_configuration` reads.
#[derive(Clone, Debug, FromRow)]
pub struct OpenidAccount {
    pub id: i64,
    pub name: Option<String>,
    pub lti_guid: Option<String>,
    pub root_account_id: Option<i64>,
}

/// `Account.find_by(id:)`, any workflow state.
pub async fn openid_account(pool: &PgPool, id: i64) -> Result<Option<OpenidAccount>, Error> {
    sqlx::query_as("SELECT id, name, lti_guid, root_account_id FROM public.accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// A `bookmarks_bookmarks` row.
#[derive(Clone, Debug, FromRow)]
pub struct Bookmark {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub url: String,
    pub position: Option<i32>,
    pub json: Option<String>,
}

const BOOKMARK_COLS: &str = "id, user_id, name, url, position, json";

/// `Bookmarks::Bookmark.where(user_id:).ordered`.
pub async fn bookmarks(pool: &PgPool, user_id: i64) -> Result<Vec<Bookmark>, Error> {
    sqlx::query_as(&format!(
        "SELECT {BOOKMARK_COLS} FROM public.bookmarks_bookmarks WHERE user_id = $1 ORDER BY position, id"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `Bookmarks::Bookmark.find_by(id:, user_id:)`.
pub async fn bookmark(pool: &PgPool, id: i64, user_id: i64) -> Result<Option<Bookmark>, Error> {
    sqlx::query_as(&format!(
        "SELECT {BOOKMARK_COLS} FROM public.bookmarks_bookmarks WHERE id = $1 AND user_id = $2"
    ))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `Bookmarks::Bookmark.create`: acts_as_list's `add_to_list_bottom` puts
/// it after the user's last bookmark.
pub async fn create_bookmark(
    pool: &PgPool,
    user_id: i64,
    name: Option<&str>,
    url: Option<&str>,
    json: Option<&str>,
) -> Result<Bookmark, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO public.bookmarks_bookmarks (user_id, name, url, position, json) \
         VALUES ($1, $2, $3, (SELECT COALESCE(MAX(position), 0) + 1 FROM public.bookmarks_bookmarks WHERE user_id = $1), $4) \
         RETURNING {BOOKMARK_COLS}"
    ))
    .bind(user_id)
    .bind(name)
    .bind(url)
    .bind(json)
    .fetch_one(pool)
    .await
}

/// `@bookmark.update(valid_params)`: `None` keeps the column, `Some(None)`
/// writes NULL (which raises `NotNullViolation` for `name`/`url`).
pub async fn update_bookmark(
    pool: &PgPool,
    row: &Bookmark,
    name: Option<Option<&str>>,
    url: Option<Option<&str>>,
    json: Option<Option<&str>>,
) -> Result<Bookmark, Error> {
    if name.is_some() || url.is_some() || json.is_some() {
        sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET \
             name = CASE WHEN $2 THEN $3 ELSE name END, \
             url = CASE WHEN $4 THEN $5 ELSE url END, \
             json = CASE WHEN $6 THEN $7 ELSE json END \
             WHERE id = $1",
        )
        .bind(row.id)
        .bind(name.is_some())
        .bind(name.flatten())
        .bind(url.is_some())
        .bind(url.flatten())
        .bind(json.is_some())
        .bind(json.flatten())
        .execute(pool)
        .await?;
    }
    reload(pool, row.id).await
}

/// `@bookmark.insert_at(p)` in its own transaction, reloading the row.
pub async fn bookmark_insert_at(pool: &PgPool, row: &Bookmark, p: i32) -> Result<Bookmark, Error> {
    let mut tx = pool.begin().await?;
    insert_at(&mut tx, row, p).await?;
    tx.commit().await?;
    reload(pool, row.id).await
}

/// `@bookmark.destroy`: acts_as_list closes the gap first.
pub async fn destroy_bookmark(pool: &PgPool, row: &Bookmark) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE public.bookmarks_bookmarks SET position = (position - 1) WHERE user_id = $1 AND position > $2")
        .bind(row.user_id)
        .bind(row.position)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM public.bookmarks_bookmarks WHERE id = $1")
        .bind(row.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// acts_as_list `insert_at(p)` within the user's bookmarks, from the
/// position `row` was loaded with.
async fn insert_at(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, row: &Bookmark, p: i32) -> Result<(), Error> {
    let shift = match row.position {
        Some(cur) if cur == p => return Ok(()),
        Some(cur) if p < cur => sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET position = (position + 1) \
             WHERE user_id = $1 AND position BETWEEN $2 AND $3",
        )
        .bind(row.user_id)
        .bind(p)
        .bind(cur - 1),
        Some(cur) => sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET position = (position - 1) \
             WHERE user_id = $1 AND position BETWEEN $2 AND $3",
        )
        .bind(row.user_id)
        .bind(cur + 1)
        .bind(p),
        None => sqlx::query(
            "UPDATE public.bookmarks_bookmarks SET position = (position + 1) WHERE user_id = $1 AND position >= $2",
        )
        .bind(row.user_id)
        .bind(p),
    };
    shift.execute(&mut **tx).await?;
    sqlx::query("UPDATE public.bookmarks_bookmarks SET position = $2 WHERE id = $1")
        .bind(row.id)
        .bind(p)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn reload(pool: &PgPool, id: i64) -> Result<Bookmark, Error> {
    sqlx::query_as(&format!("SELECT {BOOKMARK_COLS} FROM public.bookmarks_bookmarks WHERE id = $1"))
        .bind(id)
        .fetch_one(pool)
        .await
}

/// An `error_reports` row joined with optional user & account names (`ErrorsController`).
#[derive(Clone, Debug, FromRow)]
pub struct ErrorReportRow {
    pub id: i64,
    pub backtrace: Option<String>,
    pub url: Option<String>,
    pub message: Option<String>,
    pub comments: Option<String>,
    pub user_id: Option<i64>,
    pub created_at: Option<chrono::NaiveDateTime>,
    pub email: Option<String>,
    pub subject: Option<String>,
    pub request_context_id: Option<String>,
    pub account_id: Option<i64>,
    pub data: Option<String>,
    pub category: Option<String>,
    pub http_env: Option<String>,
    pub user_name: Option<String>,
    pub account_name: Option<String>,
}

const ERROR_REPORT_SELECT: &str = "\
    SELECT e.id, e.backtrace, e.url, e.message, e.comments, e.user_id, e.created_at, \
           e.email, e.subject, e.request_context_id, e.account_id, e.data, e.category, \
           e.http_env, u.name AS user_name, a.name AS account_name \
    FROM public.error_reports e \
    LEFT JOIN public.users u ON u.id = e.user_id \
    LEFT JOIN public.accounts a ON a.id = e.account_id";

/// `ErrorReport.categories` (`distinct_values("category")`).
pub async fn error_report_categories(pool: &PgPool) -> Result<Vec<String>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT category FROM public.error_reports \
         WHERE category IS NOT NULL ORDER BY category",
    )
    .fetch_all(pool)
    .await
}

/// `ErrorsController#index` query (`limit` = PER_PAGE + 1 for `will_paginate`).
pub async fn list_error_reports(
    pool: &PgPool,
    message_like: Option<&str>,
    category: Option<&str>,
    exclude_404: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<ErrorReportRow>, Error> {
    sqlx::query_as(&format!(
        "{ERROR_REPORT_SELECT} \
         WHERE ($1::text IS NULL OR e.message LIKE $1) \
           AND ($2::text IS NULL OR e.category = $2) \
           AND (NOT $3 OR e.category <> '404') \
         ORDER BY e.created_at DESC \
         LIMIT $4 OFFSET $5"
    ))
    .bind(message_like)
    .bind(category)
    .bind(exclude_404)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

/// `ErrorReport.find_by(id:)`.
pub async fn find_error_report(pool: &PgPool, id: i64) -> Result<Option<ErrorReportRow>, Error> {
    sqlx::query_as(&format!("{ERROR_REPORT_SELECT} WHERE e.id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Fields to update or insert an `error_reports` row (`ErrorsController#create`).
pub struct UpdateErrorReport<'a> {
    pub id: i64,
    pub subject: Option<&'a str>,
    pub comments: Option<&'a str>,
    pub email: Option<&'a str>,
    pub url: Option<&'a str>,
    pub message: Option<&'a str>,
    pub category: Option<&'a str>,
    pub backtrace: &'a str,
    pub user_agent: Option<&'a str>,
    pub http_env: &'a str,
    pub data: Option<&'a str>,
    pub request_context_id: &'a str,
    pub user_id: Option<i64>,
    pub account_id: i64,
}

/// Inserts a new `error_reports` row with nullable `data` (`ErrorsController#create`).
pub async fn insert_error_report(
    pool: &PgPool,
    r: &UpdateErrorReport<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "INSERT INTO public.error_reports \
           (subject, comments, email, url, message, category, backtrace, user_agent, \
            request_method, http_env, data, request_context_id, user_id, account_id, \
            during_tests, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NULL, $9, $10, $11, $12, $13, false, $14, $14) \
         RETURNING id",
    )
    .bind(r.subject)
    .bind(r.comments)
    .bind(r.email)
    .bind(r.url)
    .bind(r.message)
    .bind(r.category)
    .bind(r.backtrace)
    .bind(r.user_agent)
    .bind(r.http_env)
    .bind(r.data)
    .bind(r.request_context_id)
    .bind(r.user_id)
    .bind(r.account_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Updates an existing `error_reports` row.
pub async fn update_error_report(
    pool: &PgPool,
    r: &UpdateErrorReport<'_>,
    now: chrono::NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE public.error_reports \
         SET subject = $2, comments = $3, email = $4, url = $5, message = $6, \
             category = $7, backtrace = $8, user_agent = $9, http_env = $10, \
             data = $11, request_context_id = $12, user_id = $13, account_id = $14, \
             updated_at = $15 \
         WHERE id = $1",
    )
    .bind(r.id)
    .bind(r.subject)
    .bind(r.comments)
    .bind(r.email)
    .bind(r.url)
    .bind(r.message)
    .bind(r.category)
    .bind(r.backtrace)
    .bind(r.user_agent)
    .bind(r.http_env)
    .bind(r.data)
    .bind(r.request_context_id)
    .bind(r.user_id)
    .bind(r.account_id)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Active authentication provider (`DiscoveryPagesApiController`).
#[derive(Clone, Debug, FromRow)]
pub struct AuthProviderRow {
    pub id: i64,
    pub auth_type: Option<String>,
}

pub async fn active_auth_providers(pool: &PgPool, account_id: i64) -> Result<Vec<AuthProviderRow>, Error> {
    sqlx::query_as(
        "SELECT id, auth_type FROM public.authentication_providers \
         WHERE account_id = $1 AND workflow_state = 'active' \
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

pub async fn account_uuid(pool: &PgPool, account_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT uuid FROM public.accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn update_account_settings(
    pool: &PgPool,
    account_id: i64,
    settings_yaml: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE public.accounts SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(account_id)
        .bind(settings_yaml)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// BlockEditorsController#show & AnalyticsHubController#show
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct BlockEditorRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub blocks_json: String,
    pub editor_version: Option<String>,
}

pub async fn find_block_editor(pool: &PgPool, id: i64) -> Result<Option<BlockEditorRow>, Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, blocks::text AS blocks_json, editor_version \
         FROM public.block_editors WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct WikiPageCourseMeta {
    pub workflow_state: String,
    pub course_id: i64,
    pub course_workflow_state: String,
    pub course_is_public: bool,
}

pub async fn find_wiki_page_course(pool: &PgPool, wiki_page_id: i64) -> Result<Option<WikiPageCourseMeta>, Error> {
    sqlx::query_as(
        "SELECT wp.workflow_state, c.id AS course_id, c.workflow_state AS course_workflow_state, \
                COALESCE(c.is_public, false) AS course_is_public \
         FROM public.wiki_pages wp \
         JOIN public.courses c ON c.wiki_id = wp.wiki_id \
         WHERE wp.id = $1 LIMIT 1",
    )
    .bind(wiki_page_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CoursePublicMeta {
    pub id: i64,
    pub workflow_state: String,
    pub is_public: bool,
    pub horizon_course: bool,
}

pub async fn find_course_public_meta(pool: &PgPool, id: i64) -> Result<Option<CoursePublicMeta>, Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, COALESCE(is_public, false) AS is_public, \
                COALESCE(horizon_course, false) AS horizon_course \
         FROM public.courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn external_integration_keys(
    pool: &PgPool,
    context_id: i64,
    context_type: &str,
) -> Result<Vec<(String, String)>, Error> {
    sqlx::query_as(
        "SELECT key_type, key_value FROM public.external_integration_keys \
         WHERE context_id = $1 AND context_type = $2",
    )
    .bind(context_id)
    .bind(context_type)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// SearchController#all_courses (JSON) & SearchController#rubrics
// ---------------------------------------------------------------------------

fn escape_like_pattern(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// `Course.where(root_account_id:, indexed: true, workflow_state: "available").order(:created_at)`
/// returned as raw Postgres `row_to_json(c)::text` strings.
pub async fn catalog_courses_raw_json(
    pool: &PgPool,
    root_account_id: i64,
    search: Option<&str>,
    public_only: bool,
    open_enrollment_only: bool,
) -> Result<Vec<String>, Error> {
    let mut wheres = vec![
        "root_account_id = $1".to_string(),
        "indexed = true".to_string(),
        "workflow_state = 'available'".to_string(),
    ];
    if public_only {
        wheres.push("is_public = true".into());
    }
    if open_enrollment_only {
        wheres.push("open_enrollment = true".into());
    }
    let search_like = search.filter(|s| !s.trim().is_empty()).map(|s| {
        format!("%{}%", escape_like_pattern(&s.to_lowercase()))
    });
    let search_id: Option<i64> = search.and_then(|s| s.trim().parse::<i64>().ok());
    if search_like.is_some() {
        wheres.push(
            "(LOWER(COALESCE(name, '') || ' ' || COALESCE(sis_source_id, '') || ' ' || COALESCE(course_code, '')) LIKE $2 \
              OR ($3::int8 IS NOT NULL AND id = $3))"
                .into(),
        );
    }
    let sql = format!(
        "SELECT row_to_json(c)::text FROM public.courses c WHERE {} ORDER BY c.created_at ASC",
        wheres.join(" AND ")
    );
    let mut q = sqlx::query_scalar::<_, String>(&sql).bind(root_account_id);
    if let Some(pat) = search_like {
        q = q.bind(pat).bind(search_id);
    }
    q.fetch_all(pool).await
}

/// Rubrics owned by a user, their enrolled courses, their active groups, plus
/// `Rubric.publicly_reusable.matching(q)`, as raw `row_to_json(r)::text` rows.
pub async fn search_rubrics_raw_json(
    pool: &PgPool,
    user_id: i64,
    q: &str,
) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    // 1. User's own rubrics (`has_many :rubrics`, `user_id = $1`)
    let user_rows: Vec<String> = sqlx::query_scalar(
        "SELECT row_to_json(r)::text FROM public.rubrics r WHERE r.user_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    out.extend(user_rows);

    // 2. Course contexts (`courses` + `all_courses_for_active_enrollments`, deduped)
    let course_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT c.id FROM public.courses c \
         JOIN public.enrollments e ON e.course_id = c.id \
         WHERE e.user_id = $1 \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending', 'completed') \
           AND c.workflow_state <> 'deleted' \
         ORDER BY c.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    if !course_ids.is_empty() {
        let course_rows: Vec<String> = sqlx::query_scalar(
            "SELECT row_to_json(r)::text FROM public.rubrics r \
             WHERE r.context_type = 'Course' AND r.context_id = ANY($1) \
             ORDER BY r.context_id ASC, r.id ASC",
        )
        .bind(&course_ids)
        .fetch_all(pool)
        .await?;
        out.extend(course_rows);
    }

    // 3. Active groups (`groups.active`)
    let group_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT g.id FROM public.groups g \
         JOIN public.group_memberships gm ON gm.group_id = g.id \
         WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted' \
           AND g.workflow_state = 'available' \
         ORDER BY g.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    if !group_ids.is_empty() {
        let group_rows: Vec<String> = sqlx::query_scalar(
            "SELECT row_to_json(r)::text FROM public.rubrics r \
             WHERE r.context_type = 'Group' AND r.context_id = ANY($1) \
             ORDER BY r.context_id ASC, r.id ASC",
        )
        .bind(&group_ids)
        .fetch_all(pool)
        .await?;
        out.extend(group_rows);
    }

    // 4. `Rubric.publicly_reusable.matching(q)`
    let pat = format!("%{}%", escape_like_pattern(&q.to_lowercase()));
    let pub_rows: Vec<String> = sqlx::query_scalar(
        r#"SELECT row_to_json(r)::text FROM public.rubrics r
           WHERE r.reusable = TRUE AND LOWER(r.title) LIKE $1
           ORDER BY (r.title COLLATE "public"."und-u-kn-true"), r.association_count DESC"#,
    )
    .bind(&pat)
    .fetch_all(pool)
    .await?;
    out.extend(pub_rows);

    Ok(out)
}

// ---------------------------------------------------------------------------
// SupportHelpers::AssetProcessorController
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct ApAssignmentRow {
    pub id: i64,
    pub title: Option<String>,
    pub submission_types: Option<String>,
    pub created_at: Option<chrono::NaiveDateTime>,
    pub updated_at: Option<chrono::NaiveDateTime>,
}

pub async fn find_ap_assignment(pool: &PgPool, id: i64) -> Result<Option<ApAssignmentRow>, Error> {
    sqlx::query_as(
        "SELECT id, title, submission_types, created_at, updated_at \
         FROM public.assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ApSubmissionRow {
    pub id: i64,
    pub attempt: Option<i32>,
    pub workflow_state: String,
    pub submitted_at: Option<chrono::NaiveDateTime>,
    pub created_at: Option<chrono::NaiveDateTime>,
    pub updated_at: Option<chrono::NaiveDateTime>,
}

pub async fn find_ap_submission(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<ApSubmissionRow>, Error> {
    sqlx::query_as(
        "SELECT id, attempt, workflow_state, submitted_at, created_at, updated_at \
         FROM public.submissions WHERE assignment_id = $1 AND user_id = $2 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ApProcessorRow {
    pub id: i64,
    pub title: Option<String>,
    pub url: Option<String>,
    pub context_external_tool_id: i64,
    pub workflow_state: String,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
}

pub async fn list_ap_processors(pool: &PgPool, assignment_id: i64) -> Result<Vec<ApProcessorRow>, Error> {
    sqlx::query_as(
        "SELECT id, title, url, context_external_tool_id, workflow_state, created_at, updated_at \
         FROM public.lti_asset_processors WHERE assignment_id = $1 ORDER BY id DESC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ApToolRow {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub url: Option<String>,
    pub domain: Option<String>,
    pub workflow_state: String,
    pub lti_version: String,
    pub created_at: Option<chrono::NaiveDateTime>,
    pub updated_at: Option<chrono::NaiveDateTime>,
}

pub async fn list_ap_tools(pool: &PgPool, tool_ids: &[i64]) -> Result<Vec<ApToolRow>, Error> {
    if tool_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, name, description, url, domain, workflow_state, lti_version, created_at, updated_at \
         FROM public.context_external_tools WHERE id = ANY($1)",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ApNoticeHandlerRow {
    pub id: i64,
    pub context_external_tool_id: i64,
    pub notice_type: String,
    pub url: String,
    pub max_batch_size: Option<i32>,
    pub workflow_state: String,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
}

pub async fn list_ap_notice_handlers(pool: &PgPool, tool_ids: &[i64]) -> Result<Vec<ApNoticeHandlerRow>, Error> {
    if tool_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, context_external_tool_id, notice_type, url, max_batch_size, workflow_state, created_at, updated_at \
         FROM public.lti_notice_handlers WHERE context_external_tool_id = ANY($1) ORDER BY id DESC",
    )
    .bind(tool_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ApAssetRow {
    pub id: i64,
    pub attachment_id: Option<i64>,
    pub submission_attempt: Option<i32>,
    pub uuid: String,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub attachment_display_name: Option<String>,
}

pub async fn list_ap_assets(pool: &PgPool, submission_id: i64) -> Result<Vec<ApAssetRow>, Error> {
    sqlx::query_as(
        "SELECT a.id, a.attachment_id, a.submission_attempt, a.uuid::text AS uuid, \
                a.created_at, a.updated_at, att.display_name AS attachment_display_name \
         FROM public.lti_assets a \
         LEFT JOIN public.attachments att ON att.id = a.attachment_id \
         WHERE a.submission_id = $1 ORDER BY a.id DESC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ApAssetReportRow {
    pub id: i64,
    pub lti_asset_id: i64,
    pub lti_asset_processor_id: i64,
    pub processing_progress: String,
    pub report_type: String,
    pub title: Option<String>,
    pub result: Option<String>,
    pub comment: Option<String>,
    pub indication_color: Option<String>,
    pub indication_alt: Option<String>,
    pub error_code: Option<String>,
    pub priority: i32,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub extensions_json: String,
    pub timestamp: chrono::NaiveDateTime,
    pub workflow_state: String,
    pub visible_to_owner: bool,
}

pub async fn list_ap_asset_reports(pool: &PgPool, asset_ids: &[i64]) -> Result<Vec<ApAssetReportRow>, Error> {
    if asset_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT id, lti_asset_id, lti_asset_processor_id, processing_progress, report_type, \
                title, result, comment, indication_color, indication_alt, error_code, priority, \
                created_at, updated_at, extensions::text AS extensions_json, timestamp, \
                workflow_state, visible_to_owner \
         FROM public.lti_asset_reports WHERE lti_asset_id = ANY($1) ORDER BY id DESC",
    )
    .bind(asset_ids)
    .fetch_all(pool)
    .await
}

pub async fn ap_course_exists(pool: &PgPool, course_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.courses WHERE id = $1)")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

pub async fn ap_discussion_topic_info(pool: &PgPool, id: i64) -> Result<Option<(i64, Option<i64>)>, Error> {
    sqlx::query_as("SELECT id, assignment_id FROM public.discussion_topics WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Whether `AssetProcessorNoticeResubmission#fix` would notify any active submission
/// that actually has an active `lti_asset_processor` on its assignment.
pub async fn ap_bulk_resubmit_has_work(
    pool: &PgPool,
    assignment_id: Option<i64>,
    course_id: Option<i64>,
    tool_id: Option<i64>,
) -> Result<bool, Error> {
    if let Some(aid) = assignment_id {
        sqlx::query_scalar(
            "SELECT EXISTS( \
                SELECT 1 FROM public.submissions s \
                JOIN public.lti_asset_processors p ON p.assignment_id = s.assignment_id \
                WHERE s.assignment_id = $1 AND s.workflow_state <> 'deleted' \
                  AND p.workflow_state = 'active' \
                  AND ($2::bigint IS NULL OR p.context_external_tool_id = $2) \
             )",
        )
        .bind(aid)
        .bind(tool_id)
        .fetch_one(pool)
        .await
    } else if let Some(cid) = course_id {
        sqlx::query_scalar(
            "SELECT EXISTS( \
                SELECT 1 FROM public.submissions s \
                JOIN public.assignments a ON a.id = s.assignment_id \
                JOIN public.lti_asset_processors p ON p.assignment_id = s.assignment_id \
                WHERE a.context_type = 'Course' AND a.context_id = $1 \
                  AND s.workflow_state <> 'deleted' \
                  AND p.workflow_state = 'active' \
                  AND ($2::bigint IS NULL OR p.context_external_tool_id = $2) \
             )",
        )
        .bind(cid)
        .bind(tool_id)
        .fetch_one(pool)
        .await
    } else {
        Ok(false)
    }
}

pub async fn ap_discussion_bulk_resubmit_has_work(
    pool: &PgPool,
    discussion_topic_id: Option<i64>,
    course_id: Option<i64>,
    tool_id: Option<i64>,
) -> Result<bool, Error> {
    if let Some(dtid) = discussion_topic_id {
        sqlx::query_scalar(
            "SELECT EXISTS( \
                SELECT 1 FROM public.discussion_topics dt \
                JOIN public.lti_asset_processors p ON p.assignment_id = dt.assignment_id \
                JOIN public.discussion_entries de ON de.discussion_topic_id = dt.id \
                WHERE dt.id = $1 AND p.workflow_state = 'active' \
                  AND de.workflow_state <> 'deleted' \
                  AND ($2::bigint IS NULL OR p.context_external_tool_id = $2) \
             )",
        )
        .bind(dtid)
        .bind(tool_id)
        .fetch_one(pool)
        .await
    } else if let Some(cid) = course_id {
        sqlx::query_scalar(
            "SELECT EXISTS( \
                SELECT 1 FROM public.discussion_topics dt \
                JOIN public.lti_asset_processors p ON p.assignment_id = dt.assignment_id \
                JOIN public.discussion_entries de ON de.discussion_topic_id = dt.id \
                WHERE dt.context_type = 'Course' AND dt.context_id = $1 \
                  AND dt.assignment_id IS NOT NULL \
                  AND p.workflow_state = 'active' \
                  AND de.workflow_state <> 'deleted' \
                  AND ($2::bigint IS NULL OR p.context_external_tool_id = $2) \
             )",
        )
        .bind(cid)
        .bind(tool_id)
        .fetch_one(pool)
        .await
    } else {
        Ok(false)
    }
}
