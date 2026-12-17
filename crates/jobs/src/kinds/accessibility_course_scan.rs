//! Course and resource scans share the same issue writer for native jobs
//! and the Rails Progress::Work and PerformableMethod queue formats.
use crate::{
    queue::Strand,
    ruby::{self, RubyValue as R},
};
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
    let id = canvas_db::accounts::special(env.pool, "site_admin")
        .await?
        .map(|a| a.id);
    let target = match id {
        Some(id) => Target::load(&flags_env(env, Some(id)), ContextRef::Account(id)).await?,
        None => None,
    };
    Ok((id, target))
}

async fn site_admin_flag(
    env: &Env<'_>,
    sa: &(Option<i64>, Option<Target>),
    flag: &str,
) -> Result<bool, JobError> {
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
    fn published(&self, kind: Resource) -> &'static str {
        if self.workflow_state
            == match kind {
                Resource::Assignment => "published",
                Resource::Syllabus => "available",
                _ => "active",
            }
        {
            "published"
        } else {
            "unpublished"
        }
    }
}

const PAGE_COLUMNS: &str = "id, title, body, workflow_state, updated_at";

/// Select the historical compact job format for simple wiki-only scans.
/// More complex courses use the Rails queue format handled by perform_rails.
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
    for flag in [
        "a11y_checker_additional_resources",
        "a11y_checker_account_statistics",
    ] {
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
    let progress = progress::find(&mut conn, progress_id)
        .await?
        .ok_or_else(|| JobError::not_found("progress"))?;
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
pub async fn on_permanent_failure(
    env: &Env<'_>,
    progress_id: i64,
    _error: &JobError,
) -> Result<(), sqlx::Error> {
    let mut conn = env.pool.acquire().await?;
    progress::set_message(
        &mut conn,
        progress_id,
        "Unexpected error, ID: unknown",
        env.now(),
    )
    .await?;
    progress::fire(&mut conn, progress_id, Event::Fail, env.now())
        .await
        .map(drop)
}

#[derive(sqlx::FromRow)]
struct ScanRow {
    id: i64,
    resource_id: i64,
    workflow_state: String,
    updated_at: NaiveDateTime,
}

/// Each resource table has a dedicated foreign key on scans and issues.
/// A syllabus belongs directly to the course.
#[derive(Clone, Copy, PartialEq)]
enum Resource {
    Page,
    Assignment,
    Discussion,
    Announcement,
    Syllabus,
}

impl Resource {
    fn column(self) -> &'static str {
        match self {
            Self::Page => "wiki_page_id",
            Self::Assignment => "assignment_id",
            Self::Discussion => "discussion_topic_id",
            Self::Announcement => "announcement_id",
            Self::Syllabus => "course_id",
        }
    }
    fn source(self) -> &'static str {
        match self {
            Self::Page => "SELECT id,title,body,workflow_state,updated_at FROM wiki_pages",
            Self::Assignment => {
                "SELECT id,title,description AS body,workflow_state,updated_at FROM assignments"
            }
            Self::Discussion | Self::Announcement => {
                "SELECT id,title,message AS body,workflow_state,updated_at FROM discussion_topics"
            }
            Self::Syllabus => {
                "SELECT id,'Course Syllabus' AS title,syllabus_body AS body,workflow_state,updated_at FROM courses"
            }
        }
    }
    fn scope(self) -> &'static str {
        match self {
            Self::Page=>"context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
            Self::Assignment=>"context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'
              AND submission_types<>'online_quiz' AND NOT EXISTS (
               SELECT 1 FROM content_tags ct JOIN context_external_tools t ON ct.content_type='ContextExternalTool' AND t.id=ct.content_id
               WHERE ct.context_type='Assignment' AND ct.context_id=assignments.id AND t.tool_id='Quizzes 2')",
            Self::Discussion=>"context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND type IS NULL AND assignment_id IS NULL",
            Self::Announcement=>"context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND type='Announcement'",
            Self::Syllabus=>"id=$1 AND btrim(syllabus_body)<>''",
        }
    }
}

struct Options {
    additional: bool,
    statistics: bool,
    ga2: bool,
    conditional: bool,
    account: i64,
    root: i64,
}

impl Options {
    async fn load(env: &Env<'_>, course: i64) -> Result<Self, JobError> {
        let (account, root): (i64, i64) =
            sqlx::query_as("SELECT account_id,root_account_id FROM courses WHERE id=$1")
                .bind(course)
                .fetch_one(env.pool)
                .await?;
        let sa = site_admin(env).await?;
        let flags = flags_env(env, sa.0);
        let target = Target::load(&flags, ContextRef::Account(account))
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let ga2 = site_admin_flag(env, &sa, "a11y_checker_ga2_features").await?;
        let enabled = ga2 || flags.feature_enabled(&target, "a11y_checker").await?;
        Ok(Self {
            additional: enabled
                && site_admin_flag(env, &sa, "a11y_checker_additional_resources").await?,
            statistics: enabled
                && site_admin_flag(env, &sa, "a11y_checker_account_statistics").await?,
            ga2,
            conditional: site_admin_flag(
                env,
                &sa,
                "a11y_checker_course_scan_conditional_resource_scan",
            )
            .await?,
            account,
            root,
        })
    }

    async fn queue_statistics(&self, env: &Env<'_>, course: i64) -> Result<(), JobError> {
        if !self.statistics {
            return Ok(());
        }
        let now = env.now();
        let mut tx = env.pool.begin().await?;
        let stat:Option<i64>=sqlx::query_scalar(
            "INSERT INTO accessibility_course_statistics(course_id,root_account_id,workflow_state,created_at,updated_at)
             VALUES ($1,$2,'queued',$3,$3) ON CONFLICT(course_id) DO UPDATE SET workflow_state='queued',updated_at=$3
             WHERE accessibility_course_statistics.workflow_state NOT IN ('queued','in_progress') RETURNING id")
            .bind(course).bind(self.root).bind(now).fetch_optional(&mut *tx).await?;
        if let Some(id) = stat {
            let login = env.login_pool();
            let delay = canvas_db::settings::get(
                &login,
                "accessibility_course_statistics_calculation_delay",
            )
            .await?
            .and_then(|v| v.parse().ok())
            .unwrap_or(300);
            let shard = env.current_shard_id().await?;
            let tag = "accessibility_course_statistics";
            let opts = ruby::RubyOptions {
                run_at: Some(now + chrono::TimeDelta::seconds(delay)),
                strand: Strand::N(tag.into(), Some(canvas_db::shards::global_id(shard, self.account).to_string())),
                singleton: Some(format!("{tag}_{}", canvas_db::shards::global_id(shard, course))),
                shard_id: ruby::shard_id_from_default(shard),
                ..Default::default()
            };
            let method = ruby::PerformableMethod::new(
                ruby::Target::Class("Accessibility::CourseStatisticCalculatorService".into()),
                "perform_calculation",
            )
            .arg(R::Int(id));
            let mut jtx = env.job_tx().await?;
            ruby::enqueue(
                &mut jtx,
                &ruby::RubyJob::PerformableMethod(method),
                &opts,
                now,
            )
            .await
            .map_err(|e| JobError::new(format!("{e:?}")))?;
            jtx.commit().await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn scan_course(env: &Env<'_>, course_id: i64) -> Result<(), JobError> {
    let opts = Options::load(env, course_id).await?;
    let mut kinds = vec![Resource::Page, Resource::Assignment];
    if opts.additional {
        kinds.extend([
            Resource::Discussion,
            Resource::Announcement,
            Resource::Syllabus,
        ]);
    }
    let batch_size = canvas_db::settings::get(env.pool, "accessibility_scan_batch_size")
        .await?
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(200);
    for kind in kinds {
        // ActiveRecord in_batches picks ordered ids, then materializes
        // each relation without an order when the scanner calls to_a.
        let source = format!("{} WHERE {}", kind.source(), kind.scope());
        let resource_ids: Vec<i64> = sqlx::query_scalar(&format!(
            "SELECT id FROM ({source}) AS resources ORDER BY id"
        )).bind(course_id).fetch_all(env.pool).await?;
        let column = kind.column();
        for ids in resource_ids.chunks(batch_size) {
            let batch: Vec<Page> = sqlx::query_as(&format!("{source} AND id=ANY($2)"))
                .bind(course_id).bind(ids).fetch_all(env.pool).await?;
            let scans:Vec<ScanRow>=sqlx::query_as(&format!("SELECT id,{column} AS resource_id,workflow_state,updated_at FROM accessibility_resource_scans
                WHERE root_account_id=$1 AND {column}=ANY($2) AND is_syllabus=$3"))
                .bind(opts.root).bind(&ids).bind(kind==Resource::Syllabus).fetch_all(env.pool).await?;
            for page in &batch {
                let scan = scans.iter().find(|s| s.resource_id == page.id);
                let id=match scan {
                    Some(s) if matches!(s.workflow_state.as_str(),"queued"|"in_progress") || (opts.conditional && page.updated_at<=s.updated_at)=>continue,
                    Some(s)=>s.id,
                    None=>sqlx::query_scalar(&format!("INSERT INTO accessibility_resource_scans
                        (root_account_id,course_id,{},workflow_state,resource_name,resource_workflow_state,resource_updated_at,issue_count,created_at,updated_at)
                        VALUES ($1,$2,{},'queued',$3,$4,$5,0,$6,$6) RETURNING id",
                        if kind==Resource::Syllabus {"is_syllabus"}else{column},
                        if kind==Resource::Syllabus {"($7::bigint IS NOT NULL)"}else{"$7"}))
                        .bind(opts.root).bind(course_id).bind(&page.title).bind(page.published(kind)).bind(page.updated_at).bind(env.now())
                        .bind(page.id).fetch_one(env.pool).await?,
                };
                scan_resource(env, course_id, id, &opts, kind, page).await?;
            }
        }
    }
    opts.queue_statistics(env, course_id).await
}

async fn scan_queued(env: &Env<'_>, scan_id: i64) -> Result<(), JobError> {
    let (course,page,assignment,discussion,announcement,syllabus):(i64,Option<i64>,Option<i64>,Option<i64>,Option<i64>,bool)=
        sqlx::query_as("SELECT course_id,wiki_page_id,assignment_id,discussion_topic_id,announcement_id,is_syllabus FROM accessibility_resource_scans WHERE id=$1")
        .bind(scan_id).fetch_optional(env.pool).await?.ok_or_else(||JobError::not_found("AccessibilityResourceScan"))?;
    let (kind, id) = match (page, assignment, discussion, announcement, syllabus) {
        (Some(id), ..) => (Resource::Page, id),
        (_, Some(id), ..) => (Resource::Assignment, id),
        (_, _, Some(id), ..) => (Resource::Discussion, id),
        (_, _, _, Some(id), _) => (Resource::Announcement, id),
        (_, _, _, _, true) => (Resource::Syllabus, course),
        _ => return Err(JobError::new("Unknown accessibility resource")),
    };
    let page: Page = sqlx::query_as(&format!("{} WHERE id=$1", kind.source()))
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("Scan resource"))?;
    let opts = Options::load(env, course).await?;
    scan_resource(env, course, scan_id, &opts, kind, &page).await?;
    opts.queue_statistics(env, course).await
}

async fn scan_resource(
    env: &Env<'_>,
    course_id: i64,
    scan_id: i64,
    opts: &Options,
    kind: Resource,
    page: &Page,
) -> Result<(), JobError> {
    let ga2 = opts.ga2;
    let root_account_id = opts.root;
    let pool = env.pool;
    sqlx::query(
        "UPDATE accessibility_resource_scans SET workflow_state = 'in_progress', updated_at = $2 \
         WHERE id = $1 AND workflow_state <> 'in_progress'",
    )
    .bind(scan_id)
    .bind(env.now())
    .execute(pool)
    .await?;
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
        let column = if kind == Resource::Syllabus {
            "wiki_page_id"
        } else {
            kind.column()
        };
        sqlx::query(&format!(
            "INSERT INTO accessibility_issues (root_account_id, course_id, {column}, rule_type, node_path, \
             metadata, workflow_state, created_at, updated_at, accessibility_resource_scan_id, is_syllabus) \
             VALUES ($1, $2, $3, $4, $5, $6, 'active', $7, $7, $8, $9)"
        ))
        .bind(root_account_id)
        .bind(course_id)
        .bind((kind!=Resource::Syllabus).then_some(page.id))
        .bind(issue.rule_id)
        .bind(&issue.path)
        .bind(Json(json!({ "element": issue.element, "form": issue.form })))
        .bind(now)
        .bind(scan_id)
        .bind(kind==Resource::Syllabus)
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
    .bind(page.published(kind))
    .bind(page.updated_at)
    .bind(env.now())
    .execute(pool)
    .await?;
    Ok(())
}
async fn queue_user_courses(env: &Env<'_>, pid: i64, user: i64, root: i64) -> Result<(), JobError> {
    let sa = site_admin(env).await?;
    let flags = flags_env(env, sa.0);
    let target = Target::load(&flags, ContextRef::Account(root))
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let all = flags.feature_enabled(&target, "a11y_checker_ga1").await?;
    let courses:Vec<(i64,i64)>=sqlx::query_as("SELECT id, account_id FROM courses c WHERE workflow_state NOT IN ('deleted','completed')
        AND EXISTS(SELECT 1 FROM enrollments WHERE course_id=c.id AND user_id=$1 AND workflow_state='active'
                   AND type IN ('TeacherEnrollment','DesignerEnrollment')) ORDER BY id").bind(user).fetch_all(env.pool).await?;
    let shard = env.current_shard_id().await?;
    for (id, account) in courses {
        if !all {
            let Some(a) = Target::load(&flags, ContextRef::Account(account)).await? else {
                continue;
            };
            let Some(c) = Target::load(&flags, ContextRef::Course(id)).await? else {
                continue;
            };
            if !(flags.feature_enabled(&a, "a11y_checker_ga1").await?
                || flags.feature_enabled(&a, "a11y_checker").await?
                    && flags.feature_enabled(&c, "a11y_checker_eap").await?)
            {
                continue;
            }
        }
        let mut tx = env.pool.begin().await?;
        if progress::last(&mut tx, SCAN_TAG, "Course", id)
            .await?
            .is_some_and(|p| p.pending())
            || canvas_db::nav_tabs::accessibility_resource_count(env.pool, id).await?
                > MAX_SCAN_RESOURCES
        {
            continue;
        }
        let global = canvas_db::shards::global_id(shard, id);
        let task = progress::create(&mut tx, SCAN_TAG, "Course", id, None, env.now()).await?;
        let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
        opts.strand = Strand::N(SCAN_TAG.into(), Some(global.to_string()));
        opts.singleton = Some(format!("{SCAN_TAG}_{global}"));
        ruby::progress_process_job(
            &mut tx,
            &task,
            ruby::Target::Class("Accessibility::CourseScanService".into()),
            "scan",
            vec![],
            vec![],
            opts,
            false,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
        tx.commit().await?;
    }
    let mut conn = env.pool.acquire().await?;
    progress::set_results(&mut conn, pid, "--- {}\n", env.now()).await?;
    Ok(())
}

pub(crate) async fn perform_rails(
    env: &Env<'_>,
    call: &crate::registry::Call,
) -> Result<(), JobError> {
    match (call.method.as_str(), call.args.as_slice()) {
        ("scan", [R::ActiveRecord { id, .. }]) => perform(env, *id).await,
        ("scan_resource", _) => {
            let Some(R::ActiveRecord { id, .. }) = call.keyword("scan") else {
                return Err(JobError::new("Expected resource scan"));
            };
            scan_queued(env, *id).await
        }
        ("perform_scan", [R::ActiveRecord { id, .. }, R::Int(user), R::Int(root)]) => {
            queue_user_courses(env, *id, *user, *root).await
        }
        ("perform_calculation", [R::Int(id)]) => {
            let mut tx = env.pool.begin().await?;
            let course:i64=sqlx::query_scalar("UPDATE accessibility_course_statistics SET workflow_state='in_progress',updated_at=$2 WHERE id=$1 RETURNING course_id")
                .bind(id).bind(env.now()).fetch_optional(&mut *tx).await?.ok_or_else(||JobError::not_found("AccessibilityCourseStatistic"))?;
            sqlx::query("UPDATE accessibility_course_statistics SET workflow_state='active',updated_at=$2,
                active_issue_count=(SELECT count(*) FROM accessibility_issues WHERE course_id=$3 AND workflow_state='active'),
                resolved_issue_count=(SELECT count(*) FROM accessibility_issues WHERE course_id=$3 AND workflow_state='resolved') WHERE id=$1")
                .bind(id).bind(env.now()).bind(course).execute(&mut *tx).await?;
            tx.commit().await?;
            Ok(())
        }
        _ => Err(JobError::new("Invalid accessibility job arguments")),
    }
}
