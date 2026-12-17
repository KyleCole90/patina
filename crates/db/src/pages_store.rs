//! Postgres queries for the `pages` route group (`wiki_pages`, `wikis`,
//! `versions`, `wiki_page_lookups`, `block_editors`, `page_comments`,
//! and page-level accessibility scan writes).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool, Postgres, QueryBuilder};

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub wiki_id: Option<i64>,
    pub default_view: Option<String>,
    pub default_wiki_editing_roles: Option<String>,
    pub allow_student_wiki_edits: Option<bool>,
    pub horizon_course: bool,
    pub homeroom_course: bool,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub settings: Option<String>,
    pub tab_configuration: Option<String>,
    pub uuid: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub account_id: Option<i64>,
    pub root_account_id: i64,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub name: Option<String>,
    pub workflow_state: String,
    pub wiki_id: Option<i64>,
    pub non_collaborative: bool,
    pub group_category_id: Option<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct WikiRow {
    pub id: i64,
    pub title: Option<String>,
    pub front_page_url: Option<String>,
    pub has_no_front_page: Option<bool>,
    pub root_account_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl WikiRow {
    pub fn has_front_page(&self) -> bool {
        !self.has_no_front_page.unwrap_or(false)
    }

    pub fn get_front_page_url(&self) -> Option<&str> {
        if self.has_front_page() {
            Some(self.front_page_url.as_deref().unwrap_or("front-page"))
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, FromRow)]
pub struct WikiPageRow {
    pub id: i64,
    pub wiki_id: i64,
    pub title: Option<String>,
    pub body: Option<String>,
    pub workflow_state: String,
    pub user_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub url: Option<String>,
    pub protected_editing: Option<bool>,
    pub editing_roles: Option<String>,
    pub revised_at: Option<NaiveDateTime>,
    pub could_be_locked: Option<bool>,
    pub cloned_item_id: Option<i64>,
    pub migration_id: Option<String>,
    pub assignment_id: Option<i64>,
    pub old_assignment_id: Option<i64>,
    pub todo_date: Option<crate::civil_date::WideTime>,
    pub context_id: i64,
    pub context_type: String,
    pub root_account_id: Option<i64>,
    pub publish_at: Option<crate::civil_date::WideTime>,
    pub current_lookup_id: Option<i64>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub only_visible_to_overrides: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct VersionRow {
    pub id: i64,
    pub versionable_id: Option<i64>,
    pub versionable_type: Option<String>,
    pub number: Option<i32>,
    pub yaml: Option<String>,
    pub created_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug, FromRow)]
pub struct BlockEditorRow {
    pub id: i64,
    pub root_account_id: i64,
    pub context_type: String,
    pub context_id: i64,
    pub time: Option<i64>,
    pub blocks: String,
    pub editor_version: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct PageCommentRow {
    pub id: i64,
    pub message: Option<String>,
    pub page_id: Option<i64>,
    pub page_type: Option<String>,
    pub user_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct EportfolioRow {
    pub id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub public: Option<bool>,
    pub spam_status: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct EportfolioEntryRow {
    pub id: i64,
    pub eportfolio_id: i64,
    pub eportfolio_category_id: i64,
    pub allow_comments: Option<bool>,
    pub slug: Option<String>,
    pub category_slug: Option<String>,
}

const WIKI_PAGE_COLS: &str = "id, wiki_id, title, body, workflow_state, user_id, created_at, updated_at, \
    url, protected_editing, editing_roles, revised_at, could_be_locked, cloned_item_id, migration_id, \
    assignment_id, old_assignment_id, todo_date, context_id, context_type, root_account_id, publish_at, \
    current_lookup_id, unlock_at, lock_at, only_visible_to_overrides";

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, name, workflow_state, wiki_id, default_view,
                default_wiki_editing_roles, allow_student_wiki_edits,
                horizon_course, homeroom_course, locale, time_zone, settings, tab_configuration, uuid
         FROM courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `wiki_pages.active.exists?` (`Context#active_record_types`' `pages`).
pub async fn course_has_active_pages(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM wiki_pages
                        WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn find_group(pool: &PgPool, id: i64) -> Result<Option<GroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, context_type, context_id, name, workflow_state,
                wiki_id, non_collaborative, group_category_id
         FROM groups WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_wiki(pool: &PgPool, id: i64) -> Result<Option<WikiRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, front_page_url, has_no_front_page, root_account_id, created_at, updated_at
         FROM wikis WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Wiki.wiki_for_context(context)`: returns existing wiki or creates one and links it.
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_wiki_for_context(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    context_name: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<WikiRow, sqlx::Error> {
    ensure_wiki_with_code(pool, context_type, context_id, context_name, root_account_id, now, None).await
}

/// CoursesController may have already generated the course's self-enrollment
/// code for its join link. Save it together with the new wiki id.
// write-safety: the locked existing-wiki branch returns without a write
pub async fn ensure_wiki_with_code(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    context_name: &str,
    root_account_id: i64,
    now: NaiveDateTime,
    enrollment_code: Option<&str>,
) -> Result<WikiRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    let existing_wid: Option<i64> = match context_type {
        "Course" => {
            sqlx::query_scalar("SELECT wiki_id FROM courses WHERE id = $1 FOR UPDATE")
                .bind(scope.stored(context_id)?)
                .fetch_one(&mut *scope.tx)
                .await?
        }
        "Group" => {
            sqlx::query_scalar("SELECT wiki_id FROM groups WHERE id = $1 FOR UPDATE")
                .bind(scope.stored(context_id)?)
                .fetch_one(&mut *scope.tx)
                .await?
        }
        _ => None,
    };
    if let Some(wid) = existing_wid {
        let wiki: WikiRow = sqlx::query_as(
            "SELECT id, title, front_page_url, has_no_front_page, root_account_id, created_at, updated_at
             FROM wikis WHERE id = $1",
        )
        .bind(wid)
        .fetch_one(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
        return Ok(wiki);
    }
    // CanvasTextHelper.truncate_text(context.name, max_length: 200, ellipsis: "")
    let truncated: String = context_name.chars().take(200).collect();
    let title = format!("{truncated} Wiki");
    let wiki: WikiRow = sqlx::query_as(
        "INSERT INTO wikis (title, has_no_front_page, root_account_id, created_at, updated_at)
         VALUES ($1, true, $2, $3, $3)
         RETURNING id, title, front_page_url, has_no_front_page, root_account_id, created_at, updated_at",
    )
    .bind(&title)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    match context_type {
        "Course" => {
            // Wiki.wiki_for_context saves the course, including validate_license.
            sqlx::query(
                "UPDATE courses SET wiki_id = $1, updated_at = $2,
                    license = CASE WHEN license <> ALL($4::text[]) THEN 'private' ELSE license END,
                    self_enrollment_code = COALESCE(self_enrollment_code, $5)
                 WHERE id = $3",
            )
                .bind(wiki.id)
                .bind(now)
                .bind(scope.stored(context_id)?)
                .bind(crate::courses_rows::VALID_LICENSES)
                .bind(enrollment_code)
                .execute(&mut *scope.tx)
                .await?;
        }
        "Group" => {
            sqlx::query("UPDATE groups SET wiki_id = $1, updated_at = $2 WHERE id = $3")
                .bind(wiki.id)
                .bind(now)
                .bind(scope.stored(context_id)?)
                .execute(&mut *scope.tx)
                .await?;
        }
        _ => {}
    }
    let mut __res = wiki;
    __res.id = scope.returned(__res.id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_page_by_id(
    pool: &PgPool,
    wiki_id: i64,
    page_id: i64,
    include_deleted: bool,
) -> Result<Option<WikiPageRow>, sqlx::Error> {
    let sql = if include_deleted {
        format!(
            "SELECT {WIKI_PAGE_COLS} FROM wiki_pages WHERE wiki_id = $1 AND id = $2
             ORDER BY CASE WHEN workflow_state <> 'deleted' THEN 0 ELSE 1 END LIMIT 1"
        )
    } else {
        format!(
            "SELECT {WIKI_PAGE_COLS} FROM wiki_pages
             WHERE wiki_id = $1 AND id = $2 AND workflow_state <> 'deleted' LIMIT 1"
        )
    };
    sqlx::query_as(&sql)
        .bind(wiki_id)
        .bind(page_id)
        .fetch_optional(pool)
        .await
}

/// Exact `Wiki#find_page` for `page_id:<n>` prefix (includes deleted!).
pub async fn find_page_by_explicit_id(
    pool: &PgPool,
    wiki_id: i64,
    page_id: i64,
) -> Result<Option<WikiPageRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {WIKI_PAGE_COLS} FROM wiki_pages WHERE wiki_id = $1 AND id = $2 LIMIT 1"
    );
    sqlx::query_as(&sql)
        .bind(wiki_id)
        .bind(page_id)
        .fetch_optional(pool)
        .await
}

pub async fn find_page_by_urls(
    pool: &PgPool,
    wiki_id: i64,
    urls: &[String],
    include_deleted: bool,
) -> Result<Option<WikiPageRow>, sqlx::Error> {
    let sql = if include_deleted {
        format!(
            "SELECT {WIKI_PAGE_COLS} FROM wiki_pages
             WHERE wiki_id = $1 AND url = ANY($2)
             ORDER BY CASE WHEN workflow_state <> 'deleted' THEN 0 ELSE 1 END, id ASC LIMIT 1"
        )
    } else {
        format!(
            "SELECT {WIKI_PAGE_COLS} FROM wiki_pages
             WHERE wiki_id = $1 AND workflow_state <> 'deleted' AND url = ANY($2)
             ORDER BY id ASC LIMIT 1"
        )
    };
    sqlx::query_as(&sql)
        .bind(wiki_id)
        .bind(urls)
        .fetch_optional(pool)
        .await
}

/// `WikiPageLookup.by_wiki_id(wiki_id).find_by(slug: ...)`
pub async fn find_page_by_lookup_slug(
    pool: &PgPool,
    wiki_id: i64,
    slug: &str,
    include_deleted: bool,
) -> Result<Option<WikiPageRow>, sqlx::Error> {
    let page_id: Option<i64> = sqlx::query_scalar(
        "SELECT l.wiki_page_id
         FROM wiki_page_lookups l
         JOIN wiki_pages p ON p.id = l.wiki_page_id
         WHERE p.wiki_id = $1 AND l.slug = $2
         LIMIT 1",
    )
    .bind(wiki_id)
    .bind(slug)
    .fetch_optional(pool)
    .await?;
    match page_id {
        Some(pid) => find_page_by_id(pool, wiki_id, pid, include_deleted).await,
        None => Ok(None),
    }
}

/// Batch fetch `wiki_page_lookups.slug` by lookup id.
pub async fn lookup_slugs(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, slug FROM wiki_page_lookups WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, Default)]
pub struct ListQuery<'a> {
    pub wiki_id: i64,
    /// `Some(true)` -> active, `Some(false)` -> unpublished, `None` -> not deleted
    pub published: Option<bool>,
    pub can_view_unpublished: bool,
    /// Escaped LIKE pattern (`%term%`)
    pub search_pattern: Option<String>,
    /// Optional Differentiated Assignments visibility filter (`wiki_pages.id = ANY(...)`).
    pub visible_ids: Option<Vec<i64>>,
    pub sort: Option<&'a str>,
    pub desc: bool,
}

fn push_list_where(q: &mut QueryBuilder<'_, Postgres>, lq: &ListQuery<'_>) {
    q.push(" WHERE wiki_pages.wiki_id = ").push_bind(lq.wiki_id);
    match (lq.published, lq.can_view_unpublished) {
        (Some(true), _) => {
            q.push(" AND wiki_pages.workflow_state = 'active'");
        }
        (Some(false), true) => {
            q.push(" AND wiki_pages.workflow_state = 'unpublished'");
        }
        (Some(false), false) => {
            // published=false AND .published => impossible
            q.push(" AND false");
        }
        (None, true) => {
            q.push(" AND wiki_pages.workflow_state <> 'deleted'");
        }
        (None, false) => {
            q.push(" AND wiki_pages.workflow_state = 'active'");
        }
    }
    if let Some(pat) = &lq.search_pattern {
        q.push(" AND wiki_pages.title ILIKE ").push_bind(pat.clone());
    }
    if let Some(ids) = &lq.visible_ids {
        q.push(" AND wiki_pages.id = ANY(")
            .push_bind(ids.clone())
            .push(")");
    }
}

pub async fn count_pages(pool: &PgPool, lq: &ListQuery<'_>) -> Result<i64, sqlx::Error> {
    let mut q = QueryBuilder::new("SELECT COUNT(*) FROM wiki_pages");
    push_list_where(&mut q, lq);
    q.build_query_scalar().fetch_one(pool).await
}

pub async fn list_pages(
    pool: &PgPool,
    lq: &ListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<Vec<WikiPageRow>, sqlx::Error> {
    let mut q = QueryBuilder::new(format!("SELECT {WIKI_PAGE_COLS} FROM wiki_pages"));
    push_list_where(&mut q, lq);
    let dir = if lq.desc { "DESC" } else { "ASC" };
    match lq.sort {
        Some("title") => {
            q.push(format!(
                " ORDER BY (wiki_pages.title COLLATE public.\"und-u-kn-true\") {dir}, wiki_pages.id {dir}"
            ));
        }
        Some("updated_at") => {
            q.push(format!(
                " ORDER BY wiki_pages.revised_at {dir}, wiki_pages.id {dir}"
            ));
        }
        Some("created_at") => {
            q.push(format!(
                " ORDER BY wiki_pages.created_at {dir}, wiki_pages.id {dir}"
            ));
        }
        Some("todo_date") => {
            q.push(format!(
                " ORDER BY wiki_pages.todo_date {dir}, wiki_pages.id {dir}"
            ));
        }
        _ => {
            q.push(format!(" ORDER BY wiki_pages.id {dir}"));
        }
    }
    q.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(offset);
    q.build_query_as().fetch_all(pool).await
}

pub async fn check_title_conflict(
    pool: &PgPool,
    wiki_id: i64,
    title: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM wiki_pages
                 WHERE wiki_id = $1 AND workflow_state <> 'deleted' AND title = $2 AND id <> $3)",
            )
            .bind(wiki_id)
            .bind(title)
            .bind(eid)
            .fetch_one(pool)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM wiki_pages
                 WHERE wiki_id = $1 AND workflow_state <> 'deleted' AND title = $2)",
            )
            .bind(wiki_id)
            .bind(title)
            .fetch_one(pool)
            .await
        }
    }
}

pub async fn find_block_editors(
    pool: &PgPool,
    page_ids: &[i64],
) -> Result<Vec<BlockEditorRow>, sqlx::Error> {
    if page_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, root_account_id, context_type, context_id, time, blocks::text AS blocks,
                editor_version, created_at, updated_at
         FROM block_editors
         WHERE context_type = 'WikiPage' AND context_id = ANY($1)",
    )
    .bind(page_ids)
    .fetch_all(pool)
    .await
}

/// Pages with any non-deleted context_module tag.
pub async fn pages_with_module_tags(
    pool: &PgPool,
    page_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if page_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT content_id FROM content_tags
         WHERE content_type = 'WikiPage' AND content_id = ANY($1)
           AND tag_type = 'context_module' AND workflow_state <> 'deleted'",
    )
    .bind(page_ids)
    .fetch_all(pool)
    .await
}

/// Whether the page sits in a non-deleted module whose lock depends on the
/// viewer's progression (prerequisites or sequential progress).
pub async fn page_in_progression_locked_module(
    pool: &PgPool,
    page_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM content_tags ct
           JOIN context_modules cm ON cm.id = ct.context_module_id
           WHERE ct.content_type = 'WikiPage' AND ct.content_id = $1
             AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
             AND cm.workflow_state <> 'deleted'
             AND (cm.require_sequential_progress
                  OR cm.prerequisites IS NOT NULL AND cm.prerequisites <> ''
                     AND cm.prerequisites <> '--- []\n')
         )",
    )
    .bind(page_id)
    .fetch_one(pool)
    .await
}

/// Checks if any page in the course has active assignment_overrides or only_visible_to_overrides
/// or assignment_id (used to detect selective release / differentiated assignments).
pub async fn course_has_differentiated_pages(
    pool: &PgPool,
    wiki_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM wiki_pages wp
           WHERE wp.wiki_id = $1 AND wp.workflow_state <> 'deleted'
             AND (
               wp.only_visible_to_overrides = true
               OR wp.assignment_id IS NOT NULL
               OR EXISTS (
                 SELECT 1 FROM assignment_overrides ao
                 WHERE ao.wiki_page_id = wp.id AND ao.workflow_state = 'active'
               )
             )
         )",
    )
    .bind(wiki_id)
    .fetch_one(pool)
    .await
}

pub async fn page_has_active_overrides(pool: &PgPool, page_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM assignment_overrides
           WHERE wiki_page_id = $1 AND workflow_state = 'active'
         )",
    )
    .bind(page_id)
    .fetch_one(pool)
    .await
}

/// `Course#user_has_been_observer?(user)`: any non-deleted ObserverEnrollment in the course.
pub async fn user_has_been_observer(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM enrollments
           WHERE course_id = $1 AND user_id = $2
             AND type = 'ObserverEnrollment' AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `ObserverEnrollment.observed_student_ids(course, user)`
pub async fn observed_student_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT associated_user_id FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type = 'ObserverEnrollment' AND workflow_state <> 'deleted'
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `DatesOverridable#visible_to_everyone` for a `WikiPage` (or its linked `Assignment`).
pub async fn wiki_page_visible_to_everyone(
    pool: &PgPool,
    page_id: i64,
    only_visible_to_overrides: bool,
    assignment_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    if let Some(aid) = assignment_id {
        let row: Option<(bool, bool)> = sqlx::query_as(
            "SELECT
               COALESCE(a.only_visible_to_overrides, false),
               EXISTS(
                 SELECT 1 FROM assignment_overrides ao
                 WHERE ao.assignment_id = a.id AND ao.set_type = 'Course' AND ao.workflow_state = 'active'
               )
             FROM assignments a WHERE a.id = $1",
        )
        .bind(aid)
        .fetch_optional(pool)
        .await?;
        let Some((asg_ov_only, has_course_ov)) = row else {
            return Ok(true);
        };
        if has_course_ov {
            return Ok(true);
        }
        if asg_ov_only {
            return Ok(false);
        }
        let mod_ok: bool = sqlx::query_scalar(
            "WITH mods AS (
               SELECT DISTINCT m.id
               FROM content_tags t
               JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
               WHERE t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
                 AND ((t.content_type = 'WikiPage' AND t.content_id = $1)
                   OR (t.content_type = 'Assignment' AND t.content_id = $2))
             )
             SELECT (NOT EXISTS (SELECT 1 FROM mods))
                 OR EXISTS (
                   SELECT 1 FROM mods m
                   WHERE NOT EXISTS (
                     SELECT 1 FROM assignment_overrides ao
                     WHERE ao.context_module_id = m.id AND ao.workflow_state = 'active'
                   )
                 )",
        )
        .bind(page_id)
        .bind(aid)
        .fetch_one(pool)
        .await?;
        return Ok(mod_ok);
    }

    let has_course_ov: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM assignment_overrides
           WHERE wiki_page_id = $1 AND set_type = 'Course' AND workflow_state = 'active'
         )",
    )
    .bind(page_id)
    .fetch_one(pool)
    .await?;
    if has_course_ov {
        return Ok(true);
    }
    if only_visible_to_overrides {
        return Ok(false);
    }
    sqlx::query_scalar(
        "WITH mods AS (
           SELECT DISTINCT m.id
           FROM content_tags t
           JOIN context_modules m ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           WHERE t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
             AND t.content_type = 'WikiPage' AND t.content_id = $1
         )
         SELECT (NOT EXISTS (SELECT 1 FROM mods))
             OR EXISTS (
               SELECT 1 FROM mods m
               WHERE NOT EXISTS (
                 SELECT 1 FROM assignment_overrides ao
                 WHERE ao.context_module_id = m.id AND ao.workflow_state = 'active'
               )
             )",
    )
    .bind(page_id)
    .fetch_one(pool)
    .await
}

/// Exact port of `WikiPage.visible_to_students_in_course_with_da(user_ids, [course_id])`:
/// evaluates `WikiPageVisibleToStudentRepository.visibility_query` (left-to-right UNION/EXCEPT)
/// for pages without `assignment_id`, and `AssignmentVisibleToStudentRepository` for pages
/// with `assignment_id`.
pub async fn visible_wiki_page_ids_for_students(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let mut ids: Vec<i64> = sqlx::query_scalar(
        "WITH user_enr AS (
           SELECT e.user_id, e.course_id, e.course_section_id
           FROM enrollments e
           WHERE e.course_id = $2 AND e.user_id = ANY($1)
             AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
         ),
         vis_pairs AS (
           -- 1. Everyone
           SELECT DISTINCT o.id AS wiki_page_id, e.user_id
           FROM wiki_pages o
           JOIN user_enr e ON e.course_id = o.context_id AND o.context_type = 'Course'
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'WikiPage'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m
             ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           LEFT JOIN assignment_overrides ao
             ON m.id = ao.context_module_id AND ao.workflow_state = 'active'
           WHERE o.assignment_id IS NULL
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND o.only_visible_to_overrides = FALSE
             AND (m.id IS NULL OR ao.context_module_id IS NULL)

           UNION

           -- 2. Section overrides (page or module)
           SELECT DISTINCT o.id AS wiki_page_id, e.user_id
           FROM wiki_pages o
           JOIN user_enr e ON e.course_id = o.context_id AND o.context_type = 'Course'
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'WikiPage'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m
             ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON e.course_section_id = ao.set_id
             AND ao.set_type = 'CourseSection'
             AND (ao.wiki_page_id = o.id OR m.id = ao.context_module_id)
             AND ao.workflow_state = 'active'
           WHERE o.assignment_id IS NULL
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE OR ao.wiki_page_id = o.id)
             AND ao.unassign_item = FALSE

           EXCEPT

           -- 3. Remove students with unassigned section overrides
           SELECT DISTINCT o.id AS wiki_page_id, e.user_id
           FROM wiki_pages o
           JOIN user_enr e ON e.course_id = o.context_id AND o.context_type = 'Course'
           JOIN assignment_overrides ao
             ON e.course_section_id = ao.set_id
             AND ao.set_type = 'CourseSection'
             AND ao.wiki_page_id = o.id
             AND ao.workflow_state = 'active'
           WHERE o.assignment_id IS NULL
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ao.unassign_item = TRUE

           UNION

           -- 4. Adhoc student overrides (page or module)
           SELECT DISTINCT o.id AS wiki_page_id, e.user_id
           FROM wiki_pages o
           JOIN user_enr e ON e.course_id = o.context_id AND o.context_type = 'Course'
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'WikiPage'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m
             ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON (ao.wiki_page_id = o.id OR m.id = ao.context_module_id)
             AND ao.set_type = 'ADHOC'
             AND ao.workflow_state = 'active'
           JOIN assignment_override_students aos
             ON ao.id = aos.assignment_override_id
             AND aos.user_id = e.user_id
             AND aos.workflow_state <> 'deleted'
           WHERE o.assignment_id IS NULL
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE OR ao.wiki_page_id = o.id)
             AND ao.unassign_item = FALSE

           EXCEPT

           -- 5. Remove students with unassigned adhoc overrides
           SELECT DISTINCT o.id AS wiki_page_id, e.user_id
           FROM wiki_pages o
           JOIN user_enr e ON e.course_id = o.context_id AND o.context_type = 'Course'
           JOIN assignment_overrides ao
             ON o.id = ao.wiki_page_id
             AND ao.set_type = 'ADHOC'
             AND ao.workflow_state = 'active'
           JOIN assignment_override_students aos
             ON ao.id = aos.assignment_override_id
             AND aos.user_id = e.user_id
             AND aos.workflow_state <> 'deleted'
           WHERE o.assignment_id IS NULL
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ao.unassign_item = TRUE

           UNION

           -- 6. Non-collaborative groups
           SELECT DISTINCT o.id AS wiki_page_id, e.user_id
           FROM wiki_pages o
           JOIN user_enr e ON e.course_id = o.context_id AND o.context_type = 'Course'
           LEFT JOIN content_tags t
             ON t.content_id = o.id AND t.content_type = 'WikiPage'
             AND t.tag_type = 'context_module' AND t.workflow_state <> 'deleted'
           LEFT JOIN context_modules m
             ON m.id = t.context_module_id AND m.workflow_state <> 'deleted'
           JOIN assignment_overrides ao
             ON (ao.wiki_page_id = o.id OR m.id = ao.context_module_id)
             AND ao.set_type = 'Group'
             AND ao.workflow_state = 'active'
           JOIN groups g ON g.id = ao.set_id AND g.non_collaborative = TRUE
           JOIN group_memberships gm
             ON gm.group_id = g.id AND gm.user_id = e.user_id AND gm.workflow_state = 'accepted'
           WHERE o.assignment_id IS NULL
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND (m.id IS NOT NULL OR o.only_visible_to_overrides = TRUE)
             AND ao.unassign_item = FALSE

           UNION

           -- 7. Course overrides
           SELECT DISTINCT o.id AS wiki_page_id, e.user_id
           FROM wiki_pages o
           JOIN user_enr e ON e.course_id = o.context_id AND o.context_type = 'Course'
           JOIN assignment_overrides ao
             ON e.course_id = ao.set_id
             AND ao.set_type = 'Course'
             AND o.id = ao.wiki_page_id
           WHERE o.assignment_id IS NULL
             AND o.workflow_state NOT IN ('deleted', 'unpublished')
             AND ao.workflow_state = 'active'
         )
         SELECT DISTINCT wiki_page_id FROM vis_pairs",
    )
    .bind(user_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    // Also include pages linked to an assignment whose assignment is visible to the student(s).
    let has_asg_pages: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM wiki_pages
           WHERE context_type = 'Course' AND context_id = $1
             AND assignment_id IS NOT NULL AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if has_asg_pages {
        let vis_asgs = crate::modules_rows::visible_assignment_ids_for_students(
            pool, course_id, user_ids,
        )
        .await?;
        if !vis_asgs.is_empty() {
            let asg_vec: Vec<i64> = vis_asgs.into_iter().collect();
            let linked_page_ids: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM wiki_pages
                 WHERE context_type = 'Course' AND context_id = $1
                   AND assignment_id = ANY($2)
                   AND workflow_state NOT IN ('deleted', 'unpublished')",
            )
            .bind(course_id)
            .bind(&asg_vec)
            .fetch_all(pool)
            .await?;
            ids.extend(linked_page_ids);
        }
    }
    Ok(ids)
}

pub async fn is_wiki_page_visible_to_students(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    page_id: i64,
    assignment_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(false);
    }
    if let Some(aid) = assignment_id {
        let vis_asgs = crate::modules_rows::visible_assignment_ids_for_students(
            pool, course_id, user_ids,
        )
        .await?;
        return Ok(vis_asgs.contains(&aid));
    }
    let vis = visible_wiki_page_ids_for_students(pool, course_id, user_ids).await?;
    Ok(vis.contains(&page_id))
}

pub async fn course_has_master_course(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM master_courses_master_templates
           WHERE course_id = $1 AND workflow_state <> 'deleted'
         ) OR EXISTS(
           SELECT 1 FROM master_courses_child_subscriptions
           WHERE child_course_id = $1 AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Existing non-deleted page titles in context matching `title` (excluding `exclude_id`).
pub async fn existing_title_match(
    conn: &mut PgConnection,
    context_type: &str,
    context_id: i64,
    title: &str,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM wiki_pages
                 WHERE context_type = $1 AND context_id = $2
                   AND workflow_state <> 'deleted' AND title = $3 AND id <> $4)",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(title)
            .bind(eid)
            .fetch_one(conn)
            .await
        }
        None => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM wiki_pages
                 WHERE context_type = $1 AND context_id = $2
                   AND workflow_state <> 'deleted' AND title = $3)",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(title)
            .fetch_one(conn)
            .await
        }
    }
}

/// Non-deleted pages titled `"Front Page"` whose `url` is not `"front-page"`.
pub async fn find_front_page_baddies(
    conn: &mut PgConnection,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, url FROM wiki_pages
         WHERE context_type = $1 AND context_id = $2
           AND workflow_state <> 'deleted' AND title = 'Front Page'
           AND COALESCE(url, '') <> 'front-page'
         ORDER BY id",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(conn)
    .await
}

/// Rename a Front Page baddie's title without broadcasting (`ensure_unique_title`).
pub async fn update_wiki_page_title_only(
    conn: &mut PgConnection,
    page_id: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wiki_pages SET title = $2, updated_at = $3, revised_at = $3 WHERE id = $1",
    )
    .bind(page_id)
    .bind(title)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

/// Existing URLs (from `wiki_pages` and `wiki_page_lookups`) starting with `base_url` in context.
pub async fn existing_urls_with_prefix(
    conn: &mut PgConnection,
    context_type: &str,
    context_id: i64,
    base_url: &str,
    exclude_id: Option<i64>,
) -> Result<Vec<String>, sqlx::Error> {
    let escaped = base_url
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("{escaped}%");
    let mut urls: Vec<String> = match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT url FROM wiki_pages
                 WHERE context_type = $1 AND context_id = $2
                   AND workflow_state <> 'deleted'
                   AND url ILIKE $3 AND id <> $4",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(&pattern)
            .bind(eid)
            .fetch_all(&mut *conn)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT url FROM wiki_pages
                 WHERE context_type = $1 AND context_id = $2
                   AND workflow_state <> 'deleted'
                   AND url ILIKE $3",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(&pattern)
            .fetch_all(&mut *conn)
            .await?
        }
    };
    let lookup_urls: Vec<String> = match exclude_id {
        Some(eid) => {
            sqlx::query_scalar(
                "SELECT slug FROM wiki_page_lookups
                 WHERE context_type = $1 AND context_id = $2
                   AND slug ILIKE $3 AND wiki_page_id <> $4",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(&pattern)
            .bind(eid)
            .fetch_all(&mut *conn)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT slug FROM wiki_page_lookups
                 WHERE context_type = $1 AND context_id = $2
                   AND slug ILIKE $3",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(&pattern)
            .fetch_all(&mut *conn)
            .await?
        }
    };
    urls.extend(lookup_urls);
    Ok(urls)
}

/// `WikiPage#get_potentially_conflicting_titles(title_base)`
pub async fn titles_starting_with(
    pool: &PgPool,
    wiki_id: i64,
    prefix: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let pattern = format!("{prefix}%");
    sqlx::query_scalar(
        "SELECT title FROM wiki_pages
         WHERE wiki_id = $1 AND workflow_state <> 'deleted' AND title ILIKE $2 AND title IS NOT NULL",
    )
    .bind(wiki_id)
    .bind(&pattern)
    .fetch_all(pool)
    .await
}

pub struct NewWikiPage<'a> {
    pub wiki_id: i64,
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub title: &'a str,
    pub url: &'a str,
    pub body: Option<&'a str>,
    pub workflow_state: &'a str,
    pub user_id: Option<i64>,
    pub editing_roles: Option<&'a str>,
    pub protected_editing: bool,
    pub todo_date: Option<crate::civil_date::WideTime>,
    pub publish_at: Option<crate::civil_date::WideTime>,
    pub now: NaiveDateTime,
}

/// A horizon page's `estimated_duration_json` (`id duration created_at updated_at`,
/// the duration as whole seconds).
pub async fn wiki_page_estimated_duration(
    pool: &PgPool,
    wiki_page_id: i64,
) -> Result<Option<(i64, Option<i64>, NaiveDateTime, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, TRUNC(EXTRACT(EPOCH FROM duration))::bigint, created_at, updated_at \
         FROM estimated_durations WHERE wiki_page_id = $1",
    )
    .bind(wiki_page_id)
    .fetch_optional(pool)
    .await
}

/// `result.assignment = assignment.duplicate(...)` on a duplicated page.
pub async fn set_wiki_page_assignment(conn: &mut PgConnection, page_id: i64, assignment_id: i64) -> Result<(), sqlx::Error> {
    // The duplicate's assignment was unsaved when default_submission_values ran.
    sqlx::query("UPDATE wiki_pages SET assignment_id = $2 WHERE id = $1")
        .bind(page_id)
        .bind(assignment_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// A page's `estimated_durations` row id, in the page save's transaction.
pub async fn wiki_page_estimated_duration_id(conn: &mut PgConnection, wiki_page_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM estimated_durations WHERE wiki_page_id = $1")
        .bind(wiki_page_id)
        .fetch_optional(conn)
        .await
}

/// Nested `estimated_duration_attributes: { id:, minutes: }`: the row's duration
/// becomes `PT<minutes>M`, touching it only when that changes.
pub async fn update_wiki_page_estimated_duration(conn: &mut PgConnection, id: i64, seconds: Option<f64>, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE estimated_durations SET duration = make_interval(secs => $2), updated_at = $3 \
         WHERE id = $1 AND duration IS DISTINCT FROM make_interval(secs => $2)",
    )
    .bind(id)
    .bind(seconds)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// Nested `estimated_duration_attributes: { id:, _destroy: true }`.
pub async fn delete_wiki_page_estimated_duration(conn: &mut PgConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM estimated_durations WHERE id = $1").bind(id).execute(conn).await?;
    Ok(())
}

/// `estimated_duration_attributes: { minutes: }` on a new horizon page: `PT<minutes>M`.
pub async fn insert_wiki_page_estimated_duration(
    conn: &mut PgConnection,
    wiki_page_id: i64,
    seconds: Option<f64>,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO estimated_durations (duration, wiki_page_id, root_account_id, created_at, updated_at) \
         VALUES (make_interval(secs => $2), $1, $3, $4, $4)",
    )
    .bind(wiki_page_id)
    .bind(seconds)
    .bind(root_account_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn insert_wiki_page(
    conn: &mut PgConnection,
    p: &NewWikiPage<'_>,
) -> Result<WikiPageRow, sqlx::Error> {
    let sql = format!(
        "INSERT INTO wiki_pages (
            wiki_id, title, body, workflow_state, user_id, created_at, updated_at,
            url, protected_editing, editing_roles, revised_at, todo_date,
            context_id, context_type, root_account_id, publish_at, only_visible_to_overrides
         ) VALUES (
            $1, $2, $3, $4, $5, $6, $6,
            $7, $8, $9, $6, $10,
            $11, $12, $13, $14, false
         ) RETURNING {WIKI_PAGE_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(p.wiki_id)
        .bind(p.title)
        .bind(p.body)
        .bind(p.workflow_state)
        .bind(p.user_id)
        .bind(p.now)
        .bind(p.url)
        .bind(p.protected_editing)
        .bind(p.editing_roles)
        .bind(p.todo_date)
        .bind(p.context_id)
        .bind(p.context_type)
        .bind(p.root_account_id)
        .bind(p.publish_at)
        .fetch_one(conn)
        .await
}

pub struct UpdateWikiPage<'a> {
    pub id: i64,
    pub title: &'a str,
    pub url: &'a str,
    pub body: Option<&'a str>,
    pub workflow_state: &'a str,
    pub user_id: Option<i64>,
    pub editing_roles: Option<&'a str>,
    pub revised_at: Option<NaiveDateTime>,
    pub todo_date: Option<crate::civil_date::WideTime>,
    pub publish_at: Option<crate::civil_date::WideTime>,
    pub now: NaiveDateTime,
}

pub async fn update_wiki_page(
    conn: &mut PgConnection,
    p: &UpdateWikiPage<'_>,
) -> Result<WikiPageRow, sqlx::Error> {
    let sql = format!(
        "UPDATE wiki_pages SET
            title = $2, url = $3, body = $4, workflow_state = $5,
            user_id = $6, editing_roles = $7, revised_at = $8,
            todo_date = $9, publish_at = $10, updated_at = $11
         WHERE id = $1
         RETURNING {WIKI_PAGE_COLS}"
    );
    sqlx::query_as(&sql)
        .bind(p.id)
        .bind(p.title)
        .bind(p.url)
        .bind(p.body)
        .bind(p.workflow_state)
        .bind(p.user_id)
        .bind(p.editing_roles)
        .bind(p.revised_at)
        .bind(p.todo_date)
        .bind(p.publish_at)
        .bind(p.now)
        .fetch_one(conn)
        .await
}

pub async fn create_lookup(
    conn: &mut PgConnection,
    page_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    slug: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM wiki_page_lookups WHERE wiki_page_id = $1 AND slug = $2 LIMIT 1",
    )
    .bind(page_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let lookup_id = match existing {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                "INSERT INTO wiki_page_lookups
                    (slug, wiki_page_id, root_account_id, context_id, context_type, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $6)
                 RETURNING id",
            )
            .bind(slug)
            .bind(page_id)
            .bind(root_account_id)
            .bind(context_id)
            .bind(context_type)
            .bind(now)
            .fetch_one(&mut *conn)
            .await?
        }
    };
    sqlx::query("UPDATE wiki_pages SET current_lookup_id = $1 WHERE id = $2")
        .bind(lookup_id)
        .bind(page_id)
        .execute(&mut *conn)
        .await?;
    Ok(lookup_id)
}

pub async fn delete_lookups(conn: &mut PgConnection, page_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE wiki_pages SET current_lookup_id = NULL WHERE id = $1")
        .bind(page_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM wiki_page_lookups WHERE wiki_page_id = $1")
        .bind(page_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn set_wiki_front_page(
    conn: &mut PgConnection,
    wiki_id: i64,
    url: &str,
    page_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wikis SET has_no_front_page = false, front_page_url = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(wiki_id)
    .bind(url)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE wiki_pages SET updated_at = $2 WHERE id = $1")
        .bind(page_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn unset_wiki_front_page(
    conn: &mut PgConnection,
    wiki_id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if context_type == "Course" {
        sqlx::query(
            "UPDATE courses SET default_view = NULL, updated_at = $2
             WHERE id = $1 AND default_view = 'wiki'",
        )
        .bind(context_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "UPDATE wikis SET front_page_url = NULL, has_no_front_page = true, updated_at = $2 WHERE id = $1",
    )
    .bind(wiki_id)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn touch_wiki_and_context(
    conn: &mut PgConnection,
    wiki_id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE wikis SET updated_at = $2 WHERE id = $1")
        .bind(wiki_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    match context_type {
        "Course" => {
            sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(&mut *conn)
                .await?;
        }
        "Group" => {
            sqlx::query("UPDATE groups SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(&mut *conn)
                .await?;
        }
        _ => {}
    }
    Ok(())
}

pub async fn touch_context_modules_for_page(
    conn: &mut PgConnection,
    page_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE context_modules SET updated_at = $2
         WHERE id IN (
           SELECT context_module_id FROM content_tags
           WHERE content_type = 'WikiPage' AND content_id = $1
             AND tag_type = 'context_module' AND workflow_state <> 'deleted'
         )",
    )
    .bind(page_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn upsert_block_editor(
    conn: &mut PgConnection,
    page_id: i64,
    root_account_id: i64,
    time: Option<i64>,
    editor_version: Option<&str>,
    blocks_json: Option<&str>,
    now: NaiveDateTime,
) -> Result<BlockEditorRow, sqlx::Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM block_editors WHERE context_type = 'WikiPage' AND context_id = $1 LIMIT 1",
    )
    .bind(page_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE block_editors
             SET time = $2, blocks = $3::jsonb, editor_version = $4, updated_at = $5
             WHERE id = $1
             RETURNING id, root_account_id, context_type, context_id, time, blocks::text AS blocks,
                       editor_version, created_at, updated_at",
        )
        .bind(id)
        .bind(time)
        .bind(blocks_json)
        .bind(editor_version)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO block_editors
                (root_account_id, context_type, context_id, time, blocks, editor_version, created_at, updated_at)
             VALUES ($1, 'WikiPage', $2, $3, $4::jsonb, $5, $6, $6)
             RETURNING id, root_account_id, context_type, context_id, time, blocks::text AS blocks,
                       editor_version, created_at, updated_at",
        )
        .bind(root_account_id)
        .bind(page_id)
        .bind(time)
        .bind(blocks_json)
        .bind(editor_version)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

// ============================================================================
// Versions (`versions` table)
// ============================================================================

pub async fn count_versions(pool: &PgPool, page_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM versions
         WHERE versionable_type = 'WikiPage' AND versionable_id = $1",
    )
    .bind(page_id)
    .fetch_one(pool)
    .await
}

pub async fn list_versions(
    pool: &PgPool,
    page_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<VersionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, versionable_id, versionable_type, number, yaml, created_at
         FROM versions
         WHERE versionable_type = 'WikiPage' AND versionable_id = $1
         ORDER BY number DESC LIMIT $2 OFFSET $3",
    )
    .bind(page_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

pub async fn find_version(
    pool: &PgPool,
    page_id: i64,
    number: i32,
) -> Result<Option<VersionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, versionable_id, versionable_type, number, yaml, created_at
         FROM versions
         WHERE versionable_type = 'WikiPage' AND versionable_id = $1 AND number = $2
         LIMIT 1",
    )
    .bind(page_id)
    .bind(number)
    .fetch_optional(pool)
    .await
}

pub async fn latest_version(
    pool: &PgPool,
    page_id: i64,
) -> Result<Option<VersionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, versionable_id, versionable_type, number, yaml, created_at
         FROM versions
         WHERE versionable_type = 'WikiPage' AND versionable_id = $1
         ORDER BY number DESC LIMIT 1",
    )
    .bind(page_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_version(
    conn: &mut PgConnection,
    page_id: i64,
    yaml: &str,
    now: NaiveDateTime,
) -> Result<VersionRow, sqlx::Error> {
    let max_num: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(number) FROM versions
         WHERE versionable_type = 'WikiPage' AND versionable_id = $1",
    )
    .bind(page_id)
    .fetch_one(&mut *conn)
    .await?;
    let next = max_num.unwrap_or(0) + 1;
    sqlx::query_as(
        &format!(
        "INSERT INTO {table} (versionable_id, versionable_type, number, yaml, created_at)
         VALUES ($1, 'WikiPage', $2, $3, $4)
         RETURNING id, versionable_id, versionable_type, number, yaml, created_at",
        table = crate::assignment_versions::versions_table(page_id),
    ),
    )
    .bind(page_id)
    .bind(next)
    .bind(yaml)
    .bind(now)
    .fetch_one(conn)
    .await
}

// ============================================================================
// Accessibility scan writes for a WikiPage
// ============================================================================

#[derive(Clone, Debug, FromRow)]
pub struct A11yScanRow {
    pub id: i64,
    pub course_id: i64,
    pub wiki_page_id: Option<i64>,
    pub resource_name: Option<String>,
    pub resource_workflow_state: String,
    pub resource_updated_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub error_message: Option<String>,
    pub issue_count: i32,
}

#[derive(Clone, Debug, FromRow)]
pub struct A11yIssueRow {
    pub id: i64,
    pub rule_type: String,
    pub node_path: Option<String>,
    pub workflow_state: String,
    pub metadata: String,
}

pub async fn find_queued_or_in_progress_a11y_scan(
    pool: &PgPool,
    wiki_page_id: i64,
) -> Result<Option<A11yScanRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, wiki_page_id, resource_name, resource_workflow_state,
                resource_updated_at, workflow_state, error_message, issue_count
         FROM accessibility_resource_scans
         WHERE wiki_page_id = $1 AND workflow_state IN ('queued', 'in_progress')
         ORDER BY id ASC LIMIT 1",
    )
    .bind(wiki_page_id)
    .fetch_optional(pool)
    .await
}

pub async fn upsert_queued_page_a11y_scan(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    page: &WikiPageRow,
    now: NaiveDateTime,
) -> Result<A11yScanRow, sqlx::Error> {
    let res_state = if page.workflow_state == "active" {
        "published"
    } else {
        "unpublished"
    };
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans WHERE wiki_page_id = $1 LIMIT 1",
    )
    .bind(page.id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE accessibility_resource_scans SET
                course_id = $2, workflow_state = 'queued', resource_name = $3,
                resource_workflow_state = $4, resource_updated_at = $5,
                issue_count = 0, error_message = NULL, updated_at = $6
             WHERE id = $1
             RETURNING id, course_id, wiki_page_id, resource_name, resource_workflow_state,
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(id)
        .bind(course_id)
        .bind(&page.title)
        .bind(res_state)
        .bind(page.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO accessibility_resource_scans
                (course_id, root_account_id, wiki_page_id, workflow_state, resource_name,
                 resource_workflow_state, resource_updated_at, issue_count, is_syllabus,
                 created_at, updated_at)
             VALUES ($1, $2, $3, 'queued', $4, $5, $6, 0, false, $7, $7)
             RETURNING id, course_id, wiki_page_id, resource_name, resource_workflow_state,
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(course_id)
        .bind(root_account_id)
        .bind(page.id)
        .bind(&page.title)
        .bind(res_state)
        .bind(page.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

pub async fn upsert_page_a11y_scan(
    conn: &mut PgConnection,
    course_id: i64,
    root_account_id: i64,
    page: &WikiPageRow,
    now: NaiveDateTime,
) -> Result<A11yScanRow, sqlx::Error> {
    let res_state = if page.workflow_state == "active" {
        "published"
    } else {
        "unpublished"
    };
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans WHERE wiki_page_id = $1 LIMIT 1",
    )
    .bind(page.id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE accessibility_resource_scans SET
                course_id = $2, workflow_state = 'in_progress', resource_name = $3,
                resource_workflow_state = $4, resource_updated_at = $5,
                issue_count = 0, error_message = NULL, updated_at = $6
             WHERE id = $1
             RETURNING id, course_id, wiki_page_id, resource_name, resource_workflow_state,
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(id)
        .bind(course_id)
        .bind(&page.title)
        .bind(res_state)
        .bind(page.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO accessibility_resource_scans
                (course_id, root_account_id, wiki_page_id, workflow_state, resource_name,
                 resource_workflow_state, resource_updated_at, issue_count, is_syllabus,
                 created_at, updated_at)
             VALUES ($1, $2, $3, 'in_progress', $4, $5, $6, 0, false, $7, $7)
             RETURNING id, course_id, wiki_page_id, resource_name, resource_workflow_state,
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(course_id)
        .bind(root_account_id)
        .bind(page.id)
        .bind(&page.title)
        .bind(res_state)
        .bind(page.updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

pub async fn delete_rescannable_issues(
    conn: &mut PgConnection,
    scan_id: i64,
) -> Result<(), sqlx::Error> {
    // AccessibilityIssue.rescannable = where(workflow_state: %w[active resolved])
    sqlx::query(
        "DELETE FROM accessibility_issues
         WHERE accessibility_resource_scan_id = $1
           AND workflow_state IN ('active', 'resolved')",
    )
    .bind(scan_id)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn count_active_course_a11y_issues(
    conn: &mut PgConnection,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM accessibility_issues
         WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_one(conn)
    .await
}

pub async fn insert_page_a11y_issue(
    conn: &mut PgConnection,
    scan_id: i64,
    course_id: i64,
    root_account_id: i64,
    page_id: i64,
    rule_type: &str,
    node_path: &str,
    metadata_json: &str,
    now: NaiveDateTime,
) -> Result<A11yIssueRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO accessibility_issues
            (accessibility_resource_scan_id, course_id, root_account_id, wiki_page_id,
             rule_type, node_path, metadata, workflow_state, is_syllabus, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, 'active', false, $8, $8)
         RETURNING id, rule_type, node_path, workflow_state, metadata::text AS metadata",
    )
    .bind(scan_id)
    .bind(course_id)
    .bind(root_account_id)
    .bind(page_id)
    .bind(rule_type)
    .bind(node_path)
    .bind(metadata_json)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn finish_page_a11y_scan(
    conn: &mut PgConnection,
    scan_id: i64,
    workflow_state: &str,
    issue_count: i32,
    error_message: Option<&str>,
    now: NaiveDateTime,
) -> Result<A11yScanRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE accessibility_resource_scans SET
            workflow_state = $2, issue_count = $3, error_message = $4,
            closed_at = NULL, updated_at = $5
         WHERE id = $1
         RETURNING id, course_id, wiki_page_id, resource_name, resource_workflow_state,
                   resource_updated_at, workflow_state, error_message, issue_count",
    )
    .bind(scan_id)
    .bind(workflow_state)
    .bind(issue_count)
    .bind(error_message)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn list_active_scan_issues(
    conn: &mut PgConnection,
    scan_id: i64,
) -> Result<Vec<A11yIssueRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, rule_type, node_path, workflow_state, metadata::text AS metadata
         FROM accessibility_issues
         WHERE accessibility_resource_scan_id = $1 AND workflow_state = 'active'
         ORDER BY id",
    )
    .bind(scan_id)
    .fetch_all(conn)
    .await
}

// ============================================================================
// PageComments (`page_comments` on `eportfolio_entries`)
// ============================================================================

pub async fn find_active_eportfolio(
    pool: &PgPool,
    id: i64,
) -> Result<Option<EportfolioRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, workflow_state, public, spam_status
         FROM eportfolios
         WHERE id = $1 AND workflow_state = 'active'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn delete_versions_for_page(
    conn: &mut PgConnection,
    wiki_page_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM versions WHERE versionable_type = 'WikiPage' AND versionable_id = $1",
    )
    .bind(wiki_page_id)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn find_eportfolio_entry(
    pool: &PgPool,
    eportfolio_id: i64,
    entry_id: i64,
) -> Result<Option<EportfolioEntryRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.eportfolio_id, e.eportfolio_category_id, e.allow_comments, e.slug, c.slug AS category_slug
         FROM eportfolio_entries e
         JOIN eportfolio_categories c ON c.id = e.eportfolio_category_id
         WHERE e.eportfolio_id = $1 AND e.id = $2",
    )
    .bind(eportfolio_id)
    .bind(entry_id)
    .fetch_optional(pool)
    .await
}

pub async fn insert_page_comment(
    pool: &PgPool,
    entry_id: i64,
    user_id: Option<i64>,
    message: Option<&str>,
    now: NaiveDateTime,
) -> Result<PageCommentRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, entry_id).await?;
    let mut __res: PageCommentRow = {
    sqlx::query_as(
        "INSERT INTO page_comments (message, page_id, page_type, user_id, created_at, updated_at)
         VALUES ($1, $2, 'EportfolioEntry', $3, $4, $4)
         RETURNING id, message, page_id, page_type, user_id, created_at, updated_at",
    )
    .bind(message)
    .bind(scope.stored(entry_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.page_id = scope.returned_opt(__res.page_id)?;
    __res.user_id = scope.returned_opt(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn find_page_comment(
    pool: &PgPool,
    entry_id: i64,
    comment_id: i64,
) -> Result<Option<PageCommentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, message, page_id, page_type, user_id, created_at, updated_at
         FROM page_comments
         WHERE page_type = 'EportfolioEntry' AND page_id = $1 AND id = $2",
    )
    .bind(entry_id)
    .bind(comment_id)
    .fetch_optional(pool)
    .await
}

pub async fn delete_page_comment(pool: &PgPool, comment_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, comment_id).await?;
    sqlx::query("DELETE FROM page_comments WHERE id = $1")
        .bind(scope.stored(comment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Active course sections for `SECTION_LIST` in `wiki_pages_js_env`.
#[derive(Clone, Debug, FromRow)]
pub struct SectionRow {
    pub id: i64,
    pub name: String,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
}

pub async fn active_course_sections(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SectionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, start_at, end_at, restrict_enrollments_to_section_dates
         FROM course_sections
         WHERE course_id = $1 AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn account_has_brand_config(pool: &PgPool, account_id: i64) -> Result<bool, sqlx::Error> {
    let md5: Option<Option<String>> = sqlx::query_scalar(
        "SELECT brand_config_md5 FROM accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    Ok(md5.flatten().is_some())
}

#[derive(Clone, Debug, FromRow)]
pub struct AttachmentRewriteRow {
    pub id: i64,
    pub uuid: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub file_state: String,
    pub content_type: Option<String>,
    pub replacement_attachment_id: Option<i64>,
    pub root_account_id: Option<i64>,
}

/// Look up an attachment for `UserContent::FilesHandler`, following `replacement_attachment_id`.
pub async fn find_attachment_for_rewrite(
    pool: &PgPool,
    id: i64,
) -> Result<Option<AttachmentRewriteRow>, sqlx::Error> {
    let Some(mut row) = sqlx::query_as::<_, AttachmentRewriteRow>(
        "SELECT id, uuid, context_type, context_id, file_state, content_type,
                replacement_attachment_id, root_account_id
         FROM attachments WHERE id = $1 LIMIT 1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let mut hops = 0;
    while let Some(rep_id) = row.replacement_attachment_id {
        if hops >= 8 || rep_id == row.id {
            break;
        }
        hops += 1;
        let Some(next) = sqlx::query_as::<_, AttachmentRewriteRow>(
            "SELECT id, uuid, context_type, context_id, file_state, content_type,
                    replacement_attachment_id, root_account_id
             FROM attachments WHERE id = $1 LIMIT 1",
        )
        .bind(rep_id)
        .fetch_optional(pool)
        .await?
        else {
            break;
        };
        row = next;
    }
    Ok(Some(row))
}

/// `course.learning_outcome_links.empty?` (`LearningOutcomeContext`'s
/// association: alignment tags not deleted).
pub async fn course_has_outcome_links(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM content_tags
           WHERE context_type = 'Course' AND context_id = $1
             AND tag_type = 'learning_outcome_association' AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// BlockEditorTemplatesApiController#index selects the heavy fields only
/// when requested. The remaining columns are also the API representation.
pub async fn block_templates(
    pool: &PgPool,
    course: i64,
    drafts: bool,
    types: Option<&[String]>,
    includes: &[String],
    sort: Option<&str>,
    desc: bool,
    collation: &'static str,
) -> Result<Vec<String>, sqlx::Error> {
    let mut sql = String::from("SELECT row_to_json(t)::text FROM (SELECT id, root_account_id,
        context_type, context_id, name, description, tags, editor_version, template_type, workflow_state");
    for field in ["node_tree", "thumbnail"] {
        if includes.iter().any(|i| i == field) {
            sql.push_str(", ");
            sql.push_str(field);
        }
    }
    sql.push_str(" FROM block_editor_templates WHERE context_type = 'Course' AND context_id = $1
        AND (workflow_state = 'active' OR ($2 AND workflow_state = 'unpublished'))
        AND ($3::text[] IS NULL OR template_type = ANY($3)) ORDER BY ");
    let direction = if desc { " DESC" } else { " ASC" };
    let column = match sort {
        Some("name") => Some(format!("name COLLATE \"{collation}\"")),
        Some("created_at" | "updated_at" | "todo_date") => sort.map(str::to_owned),
        _ => None,
    };
    if let Some(column) = column {
        sql.push_str(&format!("{column}{direction}, "));
    }
    sql.push_str(&format!("id{direction}) t"));
    sqlx::query_scalar(&sql).bind(course).bind(drafts).bind(types).fetch_all(pool).await
}

pub async fn block_template(
    pool: &PgPool,
    course: i64,
    id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(t)::text FROM block_editor_templates t
                         WHERE context_type = 'Course' AND context_id = $1 AND id = $2")
        .bind(course).bind(id).fetch_optional(pool).await
}

/// Bind the permitted attributes as one object. PostgreSQL preserves the
/// distinction between JSON strings and nested objects in node_tree.
pub async fn create_block_template(
    pool: &PgPool,
    course: i64,
    root: i64,
    attrs: &str,
    now: NaiveDateTime,
) -> Result<String, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course).await?;
    let (raw_id, raw_ctx, raw_root, raw_json): (i64, Option<i64>, Option<i64>, String) = sqlx::query_as(
        "INSERT INTO block_editor_templates AS t
            (id, root_account_id, context_type, context_id, name, description, node_tree,
             editor_version, template_type, thumbnail, workflow_state, created_at, updated_at)
         SELECT COALESCE(p.id, nextval('block_editor_templates_id_seq')), $2, 'Course', $1,
                p.name, p.description, p.node_tree, p.editor_version, p.template_type, p.thumbnail,
                p.workflow_state, $4, $4
           FROM jsonb_populate_record(NULL::block_editor_templates, $3::jsonb) p
         RETURNING t.id, t.context_id, t.root_account_id, row_to_json(t)::text",
    )
    .bind(scope.stored(course)?).bind(scope.stored(root)?).bind(attrs).bind(now).fetch_one(&mut *scope.tx).await?;
    let __res = if scope.active_shard() != scope.login_shard() {
        sqlx::query_scalar(
            "SELECT (to_jsonb($1::json) || jsonb_build_object('id', $2::bigint, 'context_id', $3::bigint, 'root_account_id', $4::bigint))::text",
        )
        .bind(&raw_json)
        .bind(scope.returned(raw_id)?)
        .bind(scope.returned_opt(raw_ctx)?)
        .bind(scope.returned_opt(raw_root)?)
        .fetch_one(&mut *scope.tx)
        .await?
    } else {
        raw_json
    };
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_block_template(
    pool: &PgPool,
    course: i64,
    id: i64,
    attrs: &str,
    now: NaiveDateTime,
) -> Result<String, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let (raw_id, raw_ctx, raw_root, raw_json): (i64, Option<i64>, Option<i64>, String) = sqlx::query_as(
        "UPDATE block_editor_templates AS t
            SET (name, description, node_tree, editor_version, template_type, thumbnail, workflow_state, updated_at) =
                (SELECT p.name, p.description, p.node_tree, p.editor_version, p.template_type, p.thumbnail,
                        p.workflow_state, $4 FROM jsonb_populate_record(t, $3::jsonb) p)
          WHERE context_type = 'Course' AND context_id = $1 AND id = $2
          RETURNING t.id, t.context_id, t.root_account_id, row_to_json(t)::text",
    )
    .bind(scope.stored(course)?).bind(scope.stored(id)?).bind(attrs).bind(now).fetch_one(&mut *scope.tx).await?;
    let __res = if scope.active_shard() != scope.login_shard() {
        sqlx::query_scalar(
            "SELECT (to_jsonb($1::json) || jsonb_build_object('id', $2::bigint, 'context_id', $3::bigint, 'root_account_id', $4::bigint))::text",
        )
        .bind(&raw_json)
        .bind(scope.returned(raw_id)?)
        .bind(scope.returned_opt(raw_ctx)?)
        .bind(scope.returned_opt(raw_root)?)
        .fetch_one(&mut *scope.tx)
        .await?
    } else {
        raw_json
    };
    scope.tx.commit().await?;
    Ok(__res)
}

/// Active Record inspect lists the context attributes in table order.
pub async fn wiki_redirect_context(pool: &PgPool, group: bool, id: i64) -> Result<String, sqlx::Error> {
    sqlx::query_scalar(if group {
        "SELECT row_to_json(g)::text FROM groups g WHERE id = $1"
    } else {
        "SELECT row_to_json(c)::text FROM courses c WHERE id = $1"
    })
    .bind(id)
    .fetch_one(pool)
    .await
}
