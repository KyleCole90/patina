//! `accessibility_resource_scans`, `accessibility_issues`, and the course
//! scan's `progresses` row, as the accessibility checker's endpoints read
//! them (`Accessibility::ResourceScanController`, `IssueSummaryController`,
//! `CourseScanController`, `AccessibilityFilters`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

/// `Accessibility::CourseScanService::SCAN_TAG`.
pub const SCAN_TAG: &str = "course_accessibility_scan";

#[derive(Clone, Debug, FromRow, PartialEq)]
pub struct Progress {
    pub id: i64,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
}

/// `CourseScanService.last_accessibility_course_scan(course)`:
/// `Progress.where(tag:, context: course).last`.
pub async fn last_course_scan(pool: &PgPool, course_id: i64) -> Result<Option<Progress>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, created_at FROM public.progresses
         WHERE tag = $1 AND context_type = 'Course' AND context_id = $2
         ORDER BY id DESC LIMIT 1",
    )
    .bind(SCAN_TAG)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `apply_accessibility_filters`, with every filter it reads already parsed.
/// An empty list means the filter wasn't given.
#[derive(Clone, Debug, Default)]
pub struct Filters {
    pub rule_types: Vec<String>,
    /// `artifactTypes`, already intersected with the valid ones. `Some(empty)`
    /// is `relation.none`.
    pub resource_columns: Option<Vec<ResourceColumn>>,
    pub workflow_states: Vec<String>,
    /// The `ILIKE` pattern: stripped, LIKE-escaped, downcased, wrapped in `%`.
    pub search: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceColumn {
    WikiPage,
    Assignment,
    DiscussionTopic,
    Announcement,
    Syllabus,
}

impl ResourceColumn {
    fn condition(self) -> &'static str {
        match self {
            ResourceColumn::WikiPage => "accessibility_resource_scans.wiki_page_id IS NOT NULL",
            ResourceColumn::Assignment => "accessibility_resource_scans.assignment_id IS NOT NULL",
            ResourceColumn::DiscussionTopic => "accessibility_resource_scans.discussion_topic_id IS NOT NULL",
            ResourceColumn::Announcement => "accessibility_resource_scans.announcement_id IS NOT NULL",
            ResourceColumn::Syllabus => "accessibility_resource_scans.is_syllabus = true",
        }
    }
}

/// `ResourceScanController#apply_sorting`, already whitelisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    ResourceName,
    ResourceType,
    ResourceWorkflowState,
    ResourceUpdatedAt,
    /// With `a11y_checker_close_issues?`, ties break on the closed count.
    IssueCount { closed_tiebreak: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub desc: bool,
}

/// `AccessibilityResourceScan.where(course_id:)` with the filters applied.
fn scans_where(q: &mut QueryBuilder<'_, Postgres>, course_id: i64, f: &Filters) {
    q.push(" WHERE accessibility_resource_scans.course_id = ").push_bind(course_id);
    if !f.rule_types.is_empty() {
        // `joins(:accessibility_issues).where(rule_type:).distinct` keeps the
        // same rows as this, in the same order
        q.push(
            " AND EXISTS (SELECT 1 FROM public.accessibility_issues
              WHERE accessibility_issues.accessibility_resource_scan_id = accessibility_resource_scans.id
              AND accessibility_issues.rule_type = ANY(",
        )
        .push_bind(f.rule_types.clone())
        .push("))");
    }
    if let Some(columns) = &f.resource_columns {
        if columns.is_empty() {
            q.push(" AND false");
        } else {
            let any: Vec<&str> = columns.iter().map(|c| c.condition()).collect();
            q.push(format!(" AND ({})", any.join(" OR ")));
        }
    }
    if !f.workflow_states.is_empty() {
        q.push(" AND accessibility_resource_scans.resource_workflow_state = ANY(")
            .push_bind(f.workflow_states.clone())
            .push(")");
    }
    if let Some(term) = &f.search {
        q.push(" AND accessibility_resource_scans.resource_name ILIKE ").push_bind(term.clone());
    }
}

#[derive(Clone, Debug, FromRow, PartialEq)]
pub struct Scan {
    pub id: i64,
    pub course_id: i64,
    pub wiki_page_id: Option<i64>,
    pub assignment_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub announcement_id: Option<i64>,
    pub is_syllabus: bool,
    pub resource_name: Option<String>,
    pub resource_workflow_state: String,
    pub resource_updated_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub error_message: Option<String>,
    pub closed_at: Option<NaiveDateTime>,
    pub issue_count: i32,
}

const SCAN_COLUMNS: &str = "accessibility_resource_scans.id, accessibility_resource_scans.course_id, \
    wiki_page_id, assignment_id, attachment_id, discussion_topic_id, announcement_id, is_syllabus, \
    resource_name, resource_workflow_state, resource_updated_at, workflow_state, error_message, \
    closed_at, accessibility_resource_scans.issue_count";

/// How many scans the filters keep (`total_entries`).
pub async fn count_scans(pool: &PgPool, course_id: i64, f: &Filters) -> Result<i64, sqlx::Error> {
    let mut q = QueryBuilder::new("SELECT COUNT(*) FROM public.accessibility_resource_scans");
    scans_where(&mut q, course_id, f);
    q.build_query_scalar().fetch_one(pool).await
}

/// One page of scans, ordered as `apply_sorting` orders them.
pub async fn scans_page(
    pool: &PgPool,
    course_id: i64,
    f: &Filters,
    sort: Sort,
    limit: i64,
    offset: i64,
) -> Result<Vec<Scan>, sqlx::Error> {
    let dir = if sort.desc { "DESC" } else { "ASC" };
    let mut q = QueryBuilder::new(format!("SELECT {SCAN_COLUMNS} FROM public.accessibility_resource_scans"));
    scans_where(&mut q, course_id, f);
    let order = match sort.key {
        SortKey::ResourceName => format!("accessibility_resource_scans.resource_name {dir}"),
        SortKey::ResourceWorkflowState => format!("accessibility_resource_scans.resource_workflow_state {dir}"),
        SortKey::ResourceUpdatedAt => format!("accessibility_resource_scans.resource_updated_at {dir}"),
        SortKey::ResourceType => format!(
            "CASE
               WHEN accessibility_resource_scans.is_syllabus = true THEN 'syllabus'
               WHEN accessibility_resource_scans.wiki_page_id IS NOT NULL THEN 'page'
               WHEN accessibility_resource_scans.assignment_id IS NOT NULL THEN 'assignment'
               WHEN accessibility_resource_scans.attachment_id IS NOT NULL THEN 'attachment'
               WHEN accessibility_resource_scans.discussion_topic_id IS NOT NULL THEN 'discussion_topic'
               WHEN accessibility_resource_scans.announcement_id IS NOT NULL THEN 'announcement'
             END {dir}"
        ),
        SortKey::IssueCount { closed_tiebreak: false } => format!("accessibility_resource_scans.issue_count {dir}"),
        SortKey::IssueCount { closed_tiebreak: true } => format!(
            "accessibility_resource_scans.issue_count {dir},
             (SELECT COUNT(*) FROM public.accessibility_issues
              WHERE accessibility_issues.accessibility_resource_scan_id = accessibility_resource_scans.id
              AND accessibility_issues.workflow_state = 'closed') {dir}"
        ),
    };
    q.push(format!(" ORDER BY {order}, accessibility_resource_scans.id ASC LIMIT "))
        .push_bind(limit)
        .push(" OFFSET ")
        .push_bind(offset);
    q.build_query_as().fetch_all(pool).await
}

/// `AccessibilityResourceScan.where(id: ids, course_id:)`, in heap order
/// (`ResourceScanController#poll` has no `ORDER BY`).
pub async fn scans_by_ids(pool: &PgPool, course_id: i64, ids: &[i64]) -> Result<Vec<Scan>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SCAN_COLUMNS} FROM public.accessibility_resource_scans WHERE id = ANY($1) AND course_id = $2"
    ))
    .bind(ids)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `AccessibilityResourceScan.find(id)`.
pub async fn scan_by_id(pool: &PgPool, id: i64) -> Result<Option<Scan>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {SCAN_COLUMNS} FROM public.accessibility_resource_scans WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `AccessibilityResourceScan#bulk_close_issues!`: every active issue closed
/// by `user_id` (`update_all`), then the scan closed with no issues left.
pub async fn bulk_close_issues(pool: &PgPool, scan_id: i64, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE public.accessibility_issues SET workflow_state = 'closed', updated_by_id = $2, updated_at = $3 \
         WHERE accessibility_resource_scan_id = $1 AND workflow_state = 'active'",
    )
    .bind(scan_id)
    .bind(user_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE public.accessibility_resource_scans SET closed_at = $2, issue_count = 0, updated_at = $2 WHERE id = $1")
        .bind(scan_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[derive(Clone, Debug, FromRow, PartialEq)]
pub struct Issue {
    pub id: i64,
    pub accessibility_resource_scan_id: i64,
    pub rule_type: String,
    pub node_path: Option<String>,
    pub workflow_state: String,
    /// `metadata["element"]` and `metadata["form"]` as JSON text; `None`
    /// when the key is missing.
    pub element: Option<String>,
    pub form: Option<String>,
}

/// `preload(:accessibility_issues)`: in the order Postgres returns them,
/// since the preload has no `ORDER BY` either.
pub async fn issues_for_scans(pool: &PgPool, scan_ids: &[i64]) -> Result<Vec<Issue>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, accessibility_resource_scan_id, rule_type, node_path, workflow_state,
                (metadata -> 'element')::text AS element, (metadata -> 'form')::text AS form
         FROM public.accessibility_issues WHERE accessibility_resource_scan_id = ANY($1)",
    )
    .bind(scan_ids)
    .persistent(false)
    .fetch_all(pool)
    .await
}

/// The STI `type` of an assignment or discussion topic row.
pub async fn resource_type(pool: &PgPool, table: ResourceTable, id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    let sql = match table {
        ResourceTable::Assignments => "SELECT type FROM public.assignments WHERE id = $1",
        ResourceTable::DiscussionTopics => "SELECT type FROM public.discussion_topics WHERE id = $1",
    };
    sqlx::query_scalar(sql).bind(id).fetch_optional(pool).await
}

#[derive(Clone, Copy, Debug)]
pub enum ResourceTable {
    Assignments,
    DiscussionTopics,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub active: i64,
    pub resolved: i64,
    /// `all_issues.active.group(:rule_type).count`, in the order Postgres
    /// returns the groups, as Rails builds its hash.
    pub by_rule_type: Vec<(String, i64)>,
}

/// `IssueSummaryController#calculate_issue_summary`, query for query.
pub async fn summary(pool: &PgPool, course_id: i64, f: &Filters) -> Result<Summary, sqlx::Error> {
    let issues = |select: &str, state: &str, tail: &str| {
        let mut q = QueryBuilder::new(format!(
            "SELECT {select} FROM public.accessibility_issues
             INNER JOIN public.accessibility_resource_scans
               ON accessibility_resource_scans.id = accessibility_issues.accessibility_resource_scan_id
             WHERE accessibility_resource_scans.id IN (SELECT accessibility_resource_scans.id FROM public.accessibility_resource_scans"
        ));
        scans_where(&mut q, course_id, f);
        q.push(format!(") AND accessibility_issues.workflow_state = '{state}'{tail}"));
        q
    };
    let active = issues("COUNT(*)", "active", "").build_query_scalar().fetch_one(pool).await?;
    let resolved = issues("COUNT(*)", "resolved", "").build_query_scalar().fetch_one(pool).await?;
    let by_rule_type = issues(
        "COUNT(*) AS count_all, accessibility_issues.rule_type",
        "active",
        " GROUP BY accessibility_issues.rule_type",
    )
    .build_query_as::<(i64, String)>()
    // unprepared, as Rails sends it (`prepared_statements: false`), so
    // Postgres picks the same plan and returns the groups in the same order
    .persistent(false)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(n, rule)| (rule, n))
    .collect();
    Ok(Summary { active, resolved, by_rule_type })
}

#[derive(Clone, Debug, FromRow, PartialEq)]
pub struct IssueDetail {
    pub id: i64,
    pub course_id: i64,
    pub accessibility_resource_scan_id: i64,
    pub rule_type: String,
    pub node_path: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub wiki_page_id: Option<i64>,
    pub assignment_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub announcement_id: Option<i64>,
    pub is_syllabus: bool,
}

const ISSUE_DETAIL_COLS: &str = "id, course_id, accessibility_resource_scan_id, rule_type, \
    node_path, workflow_state, created_at, wiki_page_id, assignment_id, attachment_id, \
    discussion_topic_id, announcement_id, is_syllabus";

/// `AccessibilityIssue.find(issue_id)` (`Accessibility::ContentLoader`).
pub async fn find_issue_by_id(pool: &PgPool, id: i64) -> Result<Option<IssueDetail>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {ISSUE_DETAIL_COLS} FROM public.accessibility_issues WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `@context.accessibility_issues.find(params[:id])`.
pub async fn find_course_issue(pool: &PgPool, course_id: i64, id: i64) -> Result<Option<IssueDetail>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ISSUE_DETAIL_COLS} FROM public.accessibility_issues WHERE course_id = $1 AND id = $2"
    ))
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ResourceContent {
    pub html: Option<String>,
    pub updated_at: Option<NaiveDateTime>,
    /// `wiki_id` for `WikiPage`, `assignment_id` for `DiscussionTopic`/`Announcement`.
    pub extra_id: Option<i64>,
}

pub async fn load_wiki_page(
    pool: &PgPool,
    id: i64,
    course_id: Option<i64>,
) -> Result<Option<ResourceContent>, sqlx::Error> {
    match course_id {
        Some(cid) => {
            sqlx::query_as(
                "SELECT wp.body AS html, wp.updated_at, wp.wiki_id AS extra_id
                 FROM public.wiki_pages wp
                 INNER JOIN public.courses c ON c.wiki_id = wp.wiki_id
                 WHERE c.id = $1 AND wp.id = $2",
            )
            .bind(cid)
            .bind(id)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query_as("SELECT body AS html, updated_at, wiki_id AS extra_id FROM public.wiki_pages WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await
        }
    }
}

pub async fn load_assignment(
    pool: &PgPool,
    id: i64,
    course_id: Option<i64>,
) -> Result<Option<ResourceContent>, sqlx::Error> {
    match course_id {
        Some(cid) => {
            sqlx::query_as(
                "SELECT description AS html, updated_at, NULL::bigint AS extra_id
                 FROM public.assignments
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2 AND type = 'Assignment'",
            )
            .bind(cid)
            .bind(id)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT description AS html, updated_at, NULL::bigint AS extra_id
                 FROM public.assignments
                 WHERE id = $1 AND type = 'Assignment'",
            )
            .bind(id)
            .fetch_optional(pool)
            .await
        }
    }
}

pub async fn load_discussion_topic(
    pool: &PgPool,
    id: i64,
    course_id: Option<i64>,
) -> Result<Option<ResourceContent>, sqlx::Error> {
    match course_id {
        Some(cid) => {
            sqlx::query_as(
                "SELECT message AS html, updated_at, assignment_id AS extra_id
                 FROM public.discussion_topics
                 WHERE context_type = 'Course' AND context_id = $1 AND id = $2",
            )
            .bind(cid)
            .bind(id)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query_as(
                "SELECT message AS html, updated_at, assignment_id AS extra_id
                 FROM public.discussion_topics
                 WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await
        }
    }
}

pub async fn load_syllabus(pool: &PgPool, course_id: i64) -> Result<Option<ResourceContent>, sqlx::Error> {
    sqlx::query_as(
        "SELECT syllabus_body AS html, updated_at, NULL::bigint AS extra_id
         FROM public.courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_wiki_page_body(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    id: i64,
    wiki_id: Option<i64>,
    course_id: i64,
    body: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.wiki_pages SET body = $1, revised_at = $2, updated_at = $2 WHERE id = $3")
        .bind(body)
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    if let Some(wid) = wiki_id {
        sqlx::query("UPDATE public.wikis SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(wid)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query("UPDATE public.courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(course_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn update_assignment_description(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    id: i64,
    course_id: i64,
    description: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.assignments SET description = $1, updated_at = $2 WHERE id = $3")
        .bind(description)
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE public.courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(course_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn update_discussion_topic_message(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    id: i64,
    course_id: i64,
    message: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.discussion_topics SET message = $1, edited_at = $2, updated_at = $2 WHERE id = $3")
        .bind(message)
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE public.courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(course_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn update_course_syllabus(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    course_id: i64,
    syllabus_body: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.courses SET syllabus_body = $1, syllabus_updated_at = $2, updated_at = $2 WHERE id = $3",
    )
    .bind(syllabus_body)
    .bind(now)
    .bind(course_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn update_issue_and_scan_count(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    issue_id: i64,
    scan_id: i64,
    workflow_state: &str,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.accessibility_issues
         SET workflow_state = $1, updated_by_id = $2, updated_at = $3
         WHERE id = $4",
    )
    .bind(workflow_state)
    .bind(user_id)
    .bind(now)
    .bind(issue_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE public.accessibility_resource_scans
         SET issue_count = (
             SELECT COUNT(*)::int FROM public.accessibility_issues
             WHERE accessibility_resource_scan_id = $1 AND workflow_state = 'active'
         ),
         updated_at = $2
         WHERE id = $1",
    )
    .bind(scan_id)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct AccountBasic {
    pub id: i64,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
}

pub async fn find_account(pool: &PgPool, id: i64) -> Result<Option<AccountBasic>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, root_account_id, workflow_state
         FROM public.accounts
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_enrollment_term_id(
    pool: &PgPool,
    root_account_id: i64,
    term_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.enrollment_terms WHERE root_account_id = $1 AND id = $2",
    )
    .bind(root_account_id)
    .bind(term_id)
    .fetch_optional(pool)
    .await
}

/// `AccountsController#accessibility_issue_summary` aggregate across
/// `@account.associated_courses.where.not(workflow_state: "deleted")`
/// (optionally filtered by `enrollment_term_id`).
pub async fn account_issue_summary(
    pool: &PgPool,
    account_id: i64,
    is_root: bool,
    enrollment_term_id: Option<i64>,
) -> Result<(i64, i64), sqlx::Error> {
    let mut q = QueryBuilder::new(
        "SELECT
            COALESCE(SUM(s.active_issue_count), 0)::bigint,
            COALESCE(SUM(s.resolved_issue_count), 0)::bigint
         FROM public.courses c
         LEFT OUTER JOIN public.accessibility_course_statistics s ON s.course_id = c.id
         WHERE c.workflow_state <> 'deleted'
           AND (s.workflow_state = 'active' OR s.id IS NULL)",
    );
    if is_root {
        q.push(" AND c.root_account_id = ").push_bind(account_id);
    } else {
        q.push(
            " AND EXISTS (
                SELECT 1 FROM public.course_account_associations caa
                WHERE caa.account_id = ",
        )
        .push_bind(account_id)
        .push(" AND caa.course_section_id IS NULL AND caa.course_id = c.id)");
    }
    if let Some(tid) = enrollment_term_id {
        q.push(" AND c.enrollment_term_id = ").push_bind(tid);
    }
    let row: (i64, i64) = q.build_query_as().fetch_one(pool).await?;
    Ok(row)
}
