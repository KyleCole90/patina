//! `Accessibility::CourseScanService.scan(progress)`, run as a
//! `Progress::Work` job, for the courses [`unsupported`] accepts: wiki pages
//! only, each within what `canvas_a11y` checks, and none of the flags that
//! make Rails scan more or queue statistics jobs.

use canvas_db::feature_flags::ContextRef;
use canvas_flags::Target;
use chrono::NaiveDateTime;
use serde_json::json;
use sqlx::types::Json;

use crate::progress::{self, Event};
use crate::worker::{Env, JobError};

pub const SCAN_TAG: &str = "course_accessibility_scan";
/// `Accessibility::ResourceScannerService::MAX_HTML_SIZE`.
const MAX_HTML_SIZE: usize = 125 * 1024;
/// `Course::MAX_ACCESSIBILITY_SCAN_RESOURCES`.
const MAX_SCAN_RESOURCES: i64 = 1000;

fn flags_env<'a>(env: &'a Env<'_>, site_admin_id: Option<i64>) -> canvas_flags::Env<'a> {
    canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        site_admin_id,
        domain_root_account_id: None,
        local: env.local,
    }
}

async fn site_admin(env: &Env<'_>) -> Result<(Option<i64>, Option<Target>), JobError> {
    let id = canvas_db::accounts::special(env.pool, "site_admin").await?.map(|a| a.id);
    let target = match id {
        Some(id) => Target::load(&flags_env(env, Some(id)), ContextRef::Account(id)).await?,
        None => None,
    };
    Ok((id, target))
}

async fn site_admin_flag(env: &Env<'_>, sa: &(Option<i64>, Option<Target>), flag: &str) -> Result<bool, JobError> {
    match &sa.1 {
        Some(t) => Ok(flags_env(env, sa.0).feature_enabled(t, flag).await?),
        None => Ok(false),
    }
}

#[derive(sqlx::FromRow)]
struct Page {
    id: i64,
    title: Option<String>,
    body: Option<String>,
    workflow_state: String,
    updated_at: NaiveDateTime,
}

impl Page {
    /// `resource_workflow_state` for a `WikiPage`.
    fn published(&self) -> &'static str {
        if self.workflow_state == "active" { "published" } else { "unpublished" }
    }
}

const PAGE_COLUMNS: &str = "id, title, body, workflow_state, updated_at";

/// Why Rails, not Rust, must run this course's scan; `None` when Rust can.
/// The course-scan route asks before it enqueues, so a request Rust can't
/// finish goes to Rails whole.
pub async fn unsupported(env: &Env<'_>, course_id: i64) -> Result<Option<&'static str>, JobError> {
    let account_id: i64 = sqlx::query_scalar("SELECT account_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("course"))?;
    let sa = site_admin(env).await?;
    let fenv = flags_env(env, sa.0);
    let account = Target::load(&fenv, ContextRef::Account(account_id))
        .await?
        .ok_or_else(|| JobError::not_found("course account"))?;
    let checker = fenv.feature_enabled(&account, "a11y_checker").await?
        || site_admin_flag(env, &sa, "a11y_checker_ga2_features").await?;
    // `a11y_checker_additional_resources?` and `a11y_checker_account_statistics?`
    for flag in ["a11y_checker_additional_resources", "a11y_checker_account_statistics"] {
        if checker && site_admin_flag(env, &sa, flag).await? {
            return Ok(Some("a11y additional resources or statistics"));
        }
    }
    let others: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM assignments WHERE context_type = 'Course' AND context_id = $1 \
           AND workflow_state <> 'deleted') \
         OR EXISTS (SELECT 1 FROM discussion_topics WHERE context_type = 'Course' AND context_id = $1 \
           AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_one(env.pool)
    .await?;
    if others {
        return Ok(Some("course scan of assignments or topics"));
    }
    let pages = pages(env, course_id).await?;
    if pages.len() as i64 > MAX_SCAN_RESOURCES {
        return Ok(Some("course scan limit"));
    }
    for page in &pages {
        let body = page.body.as_deref().unwrap_or("");
        if body.chars().count() > MAX_HTML_SIZE {
            return Ok(Some("page too large to scan"));
        }
        if let Err(canvas_a11y::Unsupported(why)) = canvas_a11y::check_content(body) {
            return Ok(Some(why));
        }
    }
    Ok(None)
}

/// `course.wiki_pages.not_deleted`, in `in_batches` (id) order.
async fn pages(env: &Env<'_>, course_id: i64) -> Result<Vec<Page>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {PAGE_COLUMNS} FROM wiki_pages WHERE context_type = 'Course' AND context_id = $1 \
         AND workflow_state <> 'deleted' ORDER BY id"
    ))
    .bind(course_id)
    .fetch_all(env.pool)
    .await
}

/// `Progress::Work#perform` around `CourseScanService.scan(progress)`.
pub async fn perform(env: &Env<'_>, progress_id: i64) -> Result<(), JobError> {
    let mut conn = env.pool.acquire().await?;
    let progress = progress::find(&mut conn, progress_id).await?.ok_or_else(|| JobError::not_found("progress"))?;
    if progress.context_type != "Course" {
        return Err(JobError::new("course scan progress without a course"));
    }
    progress::fire(&mut conn, progress_id, Event::Start, env.now()).await?;
    if let Err(e) = scan_course(env, progress.context_id).await {
        progress::fire(&mut conn, progress_id, Event::Fail, env.now()).await?;
        return Err(e);
    }
    progress::set_results(&mut conn, progress_id, "--- {}\n", env.now()).await?;
    progress::fire(&mut conn, progress_id, Event::Complete, env.now()).await?;
    Ok(())
}

/// `Progress::Work#on_permanent_failure`. Rails writes the id of the
/// `ErrorReport` it logs; the port logs none, which Rails writes as
/// `unknown`.
pub async fn on_permanent_failure(env: &Env<'_>, progress_id: i64, _error: &JobError) -> Result<(), sqlx::Error> {
    let mut conn = env.pool.acquire().await?;
    progress::set_message(&mut conn, progress_id, "Unexpected error, ID: unknown", env.now()).await?;
    progress::fire(&mut conn, progress_id, Event::Fail, env.now()).await.map(drop)
}

#[derive(sqlx::FromRow)]
struct ScanRow {
    id: i64,
    wiki_page_id: Option<i64>,
    workflow_state: String,
    updated_at: NaiveDateTime,
}

/// `CourseScanService#scan_course` for a course of wiki pages.
async fn scan_course(env: &Env<'_>, course_id: i64) -> Result<(), JobError> {
    if let Some(why) = unsupported(env, course_id).await? {
        return Err(JobError::new(format!("course scan the port doesn't cover: {why}")));
    }
    let root_account_id: i64 = sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(env.pool)
        .await?;
    let sa = site_admin(env).await?;
    let conditional = site_admin_flag(env, &sa, "a11y_checker_course_scan_conditional_resource_scan").await?;
    let ga2 = site_admin_flag(env, &sa, "a11y_checker_ga2_features").await?;
    let batch_size = canvas_db::settings::get(env.pool, "accessibility_scan_batch_size")
        .await?
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(200);
    let pages = pages(env, course_id).await?;
    for batch in pages.chunks(batch_size) {
        let ids: Vec<i64> = batch.iter().map(|p| p.id).collect();
        let scans: Vec<ScanRow> = sqlx::query_as(
            "SELECT id, wiki_page_id, workflow_state, updated_at FROM accessibility_resource_scans \
             WHERE root_account_id = $1 AND wiki_page_id = ANY($2)",
        )
        .bind(root_account_id)
        .bind(&ids)
        .fetch_all(env.pool)
        .await?;
        for page in batch {
            let scan = scans.iter().find(|s| s.wiki_page_id == Some(page.id));
            // `needs_scan?`
            let needed = match scan {
                None => true,
                Some(s) if matches!(s.workflow_state.as_str(), "queued" | "in_progress") => false,
                Some(s) => !conditional || page.updated_at > s.updated_at,
            };
            if !needed {
                continue;
            }
            let scan_id = match scan {
                Some(s) => s.id,
                None => first_or_initialize_scan(env, course_id, root_account_id, page).await?,
            };
            scan_resource(env, course_id, root_account_id, scan_id, ga2).await?;
        }
    }
    Ok(())
}

/// `ResourceScannerService#first_or_initialize_scan`.
async fn first_or_initialize_scan(env: &Env<'_>, course_id: i64, root_account_id: i64, page: &Page) -> Result<i64, JobError> {
    let now = env.now();
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT id FROM accessibility_resource_scans WHERE wiki_page_id = $1 ORDER BY id LIMIT 1")
            .bind(page.id)
            .fetch_optional(env.pool)
            .await?;
    let id = match existing {
        Some(id) => {
            sqlx::query(
                "UPDATE accessibility_resource_scans SET course_id = $2, workflow_state = 'queued', \
                 resource_name = $3, resource_workflow_state = $4, resource_updated_at = $5, issue_count = 0, \
                 error_message = NULL, updated_at = $6 WHERE id = $1",
            )
            .bind(id)
            .bind(course_id)
            .bind(&page.title)
            .bind(page.published())
            .bind(page.updated_at)
            .bind(now)
            .execute(env.pool)
            .await?;
            id
        }
        None => {
            sqlx::query_scalar(
                "INSERT INTO accessibility_resource_scans (root_account_id, course_id, wiki_page_id, \
                 workflow_state, resource_name, resource_workflow_state, resource_updated_at, issue_count, \
                 created_at, updated_at) VALUES ($1, $2, $3, 'queued', $4, $5, $6, 0, $7, $7) RETURNING id",
            )
            .bind(root_account_id)
            .bind(course_id)
            .bind(page.id)
            .bind(&page.title)
            .bind(page.published())
            .bind(page.updated_at)
            .bind(now)
            .fetch_one(env.pool)
            .await?
        }
    };
    Ok(id)
}

/// `ResourceScannerService#scan_resource(scan:)` for a wiki page scan.
async fn scan_resource(env: &Env<'_>, course_id: i64, root_account_id: i64, scan_id: i64, ga2: bool) -> Result<(), JobError> {
    let pool = env.pool;
    sqlx::query(
        "UPDATE accessibility_resource_scans SET workflow_state = 'in_progress', updated_at = $2 \
         WHERE id = $1 AND workflow_state <> 'in_progress'",
    )
    .bind(scan_id)
    .bind(env.now())
    .execute(pool)
    .await?;
    let page: Page = sqlx::query_as(&format!(
        "SELECT {PAGE_COLUMNS} FROM wiki_pages WHERE id = \
         (SELECT wiki_page_id FROM accessibility_resource_scans WHERE id = $1)"
    ))
    .bind(scan_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| JobError::new("scan resource row"))?;
    let body = page.body.as_deref().unwrap_or("");
    if body.chars().count() > MAX_HTML_SIZE {
        sqlx::query(
            "UPDATE accessibility_resource_scans SET workflow_state = 'failed', error_message = $2, updated_at = $3 \
             WHERE id = $1",
        )
        .bind(scan_id)
        .bind("This content is too large to check. HTML body must not be greater than 125 KB.")
        .bind(env.now())
        .execute(pool)
        .await?;
        return Ok(());
    }
    let issues = canvas_a11y::check_content(body)
        .map_err(|canvas_a11y::Unsupported(why)| JobError::new(format!("a11y check: {why}")))?;

    sqlx::query(
        "DELETE FROM accessibility_issues WHERE accessibility_resource_scan_id = $1 \
         AND workflow_state IN ('active', 'closed')",
    )
    .bind(scan_id)
    .execute(pool)
    .await?;

    if ga2 && !issues.is_empty() {
        let limit = canvas_db::settings::get(pool, "a11y_checker_course_issue_limit")
            .await?
            .map(|v| v.trim().parse::<i64>().unwrap_or(0))
            .unwrap_or(2500);
        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM accessibility_issues WHERE workflow_state = 'active' AND course_id = $1",
        )
        .bind(course_id)
        .fetch_one(pool)
        .await?;
        if active + issues.len() as i64 > limit {
            sqlx::query(
                "UPDATE accessibility_resource_scans SET workflow_state = 'failed', \
                 error_message = 'issue_limit_reached', issue_count = 0, updated_at = $2 WHERE id = $1",
            )
            .bind(scan_id)
            .bind(env.now())
            .execute(pool)
            .await?;
            return Ok(());
        }
    }

    for issue in &issues {
        let now = env.now();
        sqlx::query(
            "INSERT INTO accessibility_issues (root_account_id, course_id, wiki_page_id, rule_type, node_path, \
             metadata, workflow_state, created_at, updated_at, accessibility_resource_scan_id, is_syllabus) \
             VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $7, $8, false)",
        )
        .bind(root_account_id)
        .bind(course_id)
        .bind(page.id)
        .bind(issue.rule_id)
        .bind(&issue.path)
        .bind(Json(json!({ "element": issue.element, "form": issue.form })))
        .bind(now)
        .bind(scan_id)
        .execute(pool)
        .await?;
    }

    sqlx::query(
        "UPDATE accessibility_resource_scans SET workflow_state = 'completed', issue_count = $2, closed_at = NULL, \
         resource_name = $3, resource_workflow_state = $4, resource_updated_at = $5, updated_at = $6 WHERE id = $1",
    )
    .bind(scan_id)
    .bind(issues.len() as i32)
    .bind(&page.title)
    .bind(page.published())
    .bind(page.updated_at)
    .bind(env.now())
    .execute(pool)
    .await?;
    Ok(())
}
