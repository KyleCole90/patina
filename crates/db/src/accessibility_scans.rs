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
    pub from_date: Option<NaiveDateTime>,
    pub to_date: Option<NaiveDateTime>,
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
    if let Some(from) = f.from_date {
        q.push(" AND accessibility_resource_scans.resource_updated_at >= ").push_bind(from);
    }
    if let Some(to) = f.to_date {
        q.push(" AND accessibility_resource_scans.resource_updated_at <= ").push_bind(to);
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
    let mut scope = crate::shards::WriteScope::for_parent(pool, scan_id).await?;
    sqlx::query(
        "UPDATE accessibility_issues SET workflow_state = 'closed', updated_by_id = $2, updated_at = $3 \
         WHERE accessibility_resource_scan_id = $1 AND workflow_state = 'active'",
    )
    .bind(scope.stored(scan_id)?)
    .bind(scope.stored(user_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("UPDATE accessibility_resource_scans SET closed_at = $2, issue_count = 0, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(scan_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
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
    sqlx::query("UPDATE wiki_pages SET body = $1, revised_at = $2, updated_at = $2 WHERE id = $3")
        .bind(body)
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    if let Some(wid) = wiki_id {
        sqlx::query("UPDATE wikis SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(wid)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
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
    sqlx::query("UPDATE assignments SET description = $1, updated_at = $2 WHERE id = $3")
        .bind(description)
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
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
    sqlx::query("UPDATE discussion_topics SET message = $1, edited_at = $2, updated_at = $2 WHERE id = $3")
        .bind(message)
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(course_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A graded discussion save syncs the description and touches the assignment group.
pub async fn sync_graded_topic(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    assignment_id: i64,
    html: &str,
    yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let group_id = sqlx::query_scalar::<_, Option<i64>>(
        "UPDATE assignments SET description = $1, updated_at = $2
         WHERE id = $3 AND description IS DISTINCT FROM $1 RETURNING assignment_group_id",
    ).bind(html).bind(now).bind(assignment_id).fetch_optional(&mut **tx).await?;
    if let Some(group) = group_id {
        sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
            .bind(now).bind(group).execute(&mut **tx).await?;
        crate::assignment_versions::insert_version(tx, assignment_id, yaml, now).await?;
    }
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
        "UPDATE accessibility_issues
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
        "UPDATE accessibility_resource_scans
         SET issue_count = (
             SELECT COUNT(*)::int FROM accessibility_issues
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

/// Metadata from the resource referenced by an `AccessibilityResourceScan`,
/// used when reopening (`BulkCloseIssuesService#reopen_issues` -> `ResourceScannerService#call`).
#[derive(Clone, Debug)]
pub struct ScanResourceMeta {
    pub ar_class: &'static str,
    pub singleton_type: &'static str,
    pub resource_id: i64,
    pub resource_name: Option<String>,
    pub resource_workflow_state: String,
    pub resource_updated_at: Option<NaiveDateTime>,
}

pub async fn load_scan_resource_meta(
    pool: &PgPool,
    scan: &Scan,
) -> Result<Option<ScanResourceMeta>, sqlx::Error> {
    if scan.is_syllabus {
        let row: Option<(String, Option<NaiveDateTime>)> = sqlx::query_as(
            "SELECT workflow_state, updated_at FROM public.courses WHERE id = $1",
        )
        .bind(scan.course_id)
        .fetch_optional(pool)
        .await?;
        let Some((ws, updated_at)) = row else {
            return Ok(None);
        };
        let rws = if ws == "available" { "published" } else { "unpublished" };
        return Ok(Some(ScanResourceMeta {
            ar_class: "Course",
            singleton_type: "accessibility/syllabus_resource",
            resource_id: scan.course_id,
            resource_name: Some("Syllabus".into()),
            resource_workflow_state: rws.into(),
            resource_updated_at: updated_at,
        }));
    }
    if let Some(id) = scan.wiki_page_id {
        let row: Option<(Option<String>, String, Option<NaiveDateTime>)> = sqlx::query_as(
            "SELECT title, workflow_state, updated_at FROM public.wiki_pages WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        let Some((title, ws, updated_at)) = row else {
            return Ok(None);
        };
        let rws = if ws == "active" { "published" } else { "unpublished" };
        return Ok(Some(ScanResourceMeta {
            ar_class: "WikiPage",
            singleton_type: "wiki_page",
            resource_id: id,
            resource_name: title,
            resource_workflow_state: rws.into(),
            resource_updated_at: updated_at,
        }));
    }
    if let Some(id) = scan.assignment_id {
        let row: Option<(Option<String>, String, Option<NaiveDateTime>)> = sqlx::query_as(
            "SELECT title, workflow_state, updated_at FROM public.assignments WHERE id = $1 AND type = 'Assignment'",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        let Some((title, ws, updated_at)) = row else {
            return Ok(None);
        };
        let rws = if ws == "published" { "published" } else { "unpublished" };
        return Ok(Some(ScanResourceMeta {
            ar_class: "Assignment",
            singleton_type: "assignment",
            resource_id: id,
            resource_name: title,
            resource_workflow_state: rws.into(),
            resource_updated_at: updated_at,
        }));
    }
    if let Some(id) = scan.discussion_topic_id.or(scan.announcement_id) {
        let is_ann = scan.announcement_id.is_some();
        let row: Option<(Option<String>, String, Option<NaiveDateTime>, Option<String>)> = sqlx::query_as(
            "SELECT title, workflow_state, updated_at, type FROM public.discussion_topics WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        let Some((title, ws, updated_at, kind)) = row else {
            return Ok(None);
        };
        let rws = if ws == "active" { "published" } else { "unpublished" };
        let (ar_class, singleton_type) = if is_ann || kind.as_deref() == Some("Announcement") {
            ("Announcement", "announcement")
        } else {
            ("DiscussionTopic", "discussion_topic")
        };
        return Ok(Some(ScanResourceMeta {
            ar_class,
            singleton_type,
            resource_id: id,
            resource_name: title,
            resource_workflow_state: rws.into(),
            resource_updated_at: updated_at,
        }));
    }
    Ok(None)
}

/// `BulkCloseIssuesService#reopen_issues` + `ResourceScannerService#first_or_initialize_scan`:
/// clears `closed_at` and resets the scan to `queued` with 0 issues.
pub async fn reopen_scan_to_queued(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    scan_id: i64,
    meta: &ScanResourceMeta,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE accessibility_resource_scans
         SET closed_at = NULL, workflow_state = 'queued',
             resource_name = $2, resource_workflow_state = $3,
             resource_updated_at = $4, issue_count = 0, error_message = NULL,
             updated_at = $5
         WHERE id = $1",
    )
    .bind(scan_id)
    .bind(&meta.resource_name)
    .bind(&meta.resource_workflow_state)
    .bind(meta.resource_updated_at)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map(drop)
}

/// Active TeacherEnrollment/DesignerEnrollment course ids in non-completed, non-deleted courses.
pub async fn user_educator_course_ids(pool: &PgPool, user_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT c.id, c.account_id
         FROM public.enrollments e
         INNER JOIN public.courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND e.workflow_state = 'active'
           AND e.type IN ('TeacherEnrollment', 'DesignerEnrollment')
           AND c.workflow_state NOT IN ('completed', 'deleted')",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct EducatorCourseStatRow {
    pub id: i64,
    pub course_id: i64,
    pub active_issue_count: i32,
    pub resolved_issue_count: i32,
    pub closed_issue_count: i32,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub course_name: Option<String>,
    pub course_code: Option<String>,
    pub course_workflow_state: String,
}

pub async fn count_educator_course_statistics(pool: &PgPool, course_ids: &[i64]) -> Result<i64, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.accessibility_course_statistics
         WHERE course_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(course_ids)
    .fetch_one(pool)
    .await
}

pub async fn list_educator_course_statistics(
    pool: &PgPool,
    course_ids: &[i64],
    limit: i64,
    offset: i64,
) -> Result<Vec<EducatorCourseStatRow>, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT s.id, s.course_id, s.active_issue_count, s.resolved_issue_count, s.closed_issue_count,
                s.workflow_state, s.created_at, s.updated_at,
                c.name AS course_name, c.course_code, c.workflow_state AS course_workflow_state
         FROM public.accessibility_course_statistics s
         INNER JOIN public.courses c ON c.id = s.course_id
         WHERE s.course_id = ANY($1) AND s.workflow_state = 'active'
         LIMIT $2 OFFSET $3",
    )
    .bind(course_ids)
    .bind(limit)
    .bind(offset)
    .persistent(false)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct LegacyIssueResourceRow {
    pub id: i64,
    pub title: Option<String>,
    pub url_slug: Option<String>,
    pub body: Option<String>,
    pub workflow_state: String,
    pub updated_at: Option<NaiveDateTime>,
}

pub async fn list_course_wiki_pages_for_issues(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<LegacyIssueResourceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT wp.id, wp.title, wp.url AS url_slug, wp.body, wp.workflow_state, wp.updated_at
         FROM public.wiki_pages wp
         INNER JOIN public.courses c ON c.wiki_id = wp.wiki_id
         WHERE c.id = $1 AND wp.workflow_state <> 'deleted'
         ORDER BY wp.updated_at DESC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn list_course_assignments_for_issues(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<LegacyIssueResourceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, NULL::text AS url_slug, description AS body, workflow_state, updated_at
         FROM public.assignments
         WHERE context_type = 'Course' AND context_id = $1
           AND workflow_state <> 'deleted'
           AND type = 'Assignment'
           AND COALESCE(submission_types, '') NOT LIKE '%online_quiz%'
           AND (assignment_group_id IS NOT NULL OR true)
         ORDER BY updated_at DESC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn list_course_announcements_for_issues(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<LegacyIssueResourceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, NULL::text AS url_slug, message AS body, workflow_state, updated_at
         FROM public.discussion_topics
         WHERE context_type = 'Course' AND context_id = $1
           AND type = 'Announcement' AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn list_course_discussion_topics_for_issues(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<LegacyIssueResourceRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, NULL::text AS url_slug, message AS body, workflow_state, updated_at
         FROM public.discussion_topics
         WHERE context_type = 'Course' AND context_id = $1
           AND type IS NULL AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseSyllabusInfo {
    pub syllabus_body: Option<String>,
    pub workflow_state: String,
    pub updated_at: Option<NaiveDateTime>,
}

pub async fn load_course_syllabus_info(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<CourseSyllabusInfo>, sqlx::Error> {
    sqlx::query_as(
        "SELECT syllabus_body, workflow_state, updated_at FROM public.courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AltTextAttachmentRow {
    pub id: i64,
    pub size: Option<i64>,
    pub content_type: Option<String>,
    pub context_type: String,
    pub context_id: i64,
}

pub async fn find_attachment_basic(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AltTextAttachmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, size, content_type, context_type, context_id FROM public.attachments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}
