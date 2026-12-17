//! Postgres row structs and queries for route group `groups-collab`:
//! `groups`, `group_categories`, `group_memberships`, `collaborations`,
//! `collaborators`, `web_conferences`, and `web_conference_participants`,
//! plus read queries over shared tables (`courses`, `accounts`, `users`,
//! `enrollments`, `course_sections`, `attachments`, `favorites`, `progresses`,
//! `assignments`, `submissions`, `assignment_overrides`, `plugin_settings`,
//! `context_external_tools`).

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgConnection, PgPool};

pub const DEFAULT_GROUP_STORAGE_QUOTA: i64 = 50_000_000;
pub const DECIMAL_MEGABYTE: i64 = 1_000_000;

#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub context_id: i64,
    pub context_type: String,
    pub max_membership: Option<i32>,
    pub is_public: Option<bool>,
    pub account_id: i64,
    pub wiki_id: Option<i64>,
    pub deleted_at: Option<NaiveDateTime>,
    pub join_level: Option<String>,
    pub default_view: Option<String>,
    pub storage_quota: Option<i64>,
    pub uuid: String,
    pub root_account_id: i64,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub stuck_sis_fields: Option<String>,
    pub group_category_id: Option<i64>,
    pub description: Option<String>,
    pub avatar_attachment_id: Option<i64>,
    pub leader_id: Option<i64>,
    pub lti_context_id: Option<String>,
    pub non_collaborative: bool,
}

const GROUP_COLS: &str = "\
    id, name, workflow_state, created_at, updated_at, context_id, context_type, \
    max_membership, is_public, account_id, wiki_id, deleted_at, join_level, \
    default_view, storage_quota, uuid, root_account_id, sis_source_id, sis_batch_id, \
    stuck_sis_fields, group_category_id, description, avatar_attachment_id, \
    leader_id, lti_context_id, non_collaborative";

#[derive(Clone, Debug, FromRow)]
pub struct GroupCategoryRow {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub name: Option<String>,
    pub role: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub self_signup: Option<String>,
    pub group_limit: Option<i32>,
    pub auto_leader: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub sis_source_id: Option<String>,
    pub root_account_id: i64,
    pub sis_batch_id: Option<i64>,
    pub non_collaborative: bool,
    pub self_signup_end_at: Option<NaiveDateTime>,
}

const GROUP_CAT_COLS: &str = "\
    id, context_id, context_type, name, role, deleted_at, self_signup, \
    group_limit, auto_leader, created_at, updated_at, sis_source_id, \
    root_account_id, sis_batch_id, non_collaborative, self_signup_end_at";

#[derive(Clone, Debug, FromRow)]
pub struct GroupMembershipRow {
    pub id: i64,
    pub group_id: i64,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_id: i64,
    pub uuid: String,
    pub sis_batch_id: Option<i64>,
    pub moderator: Option<bool>,
    pub root_account_id: i64,
}

const GM_COLS: &str = "\
    id, group_id, workflow_state, created_at, updated_at, user_id, uuid, \
    sis_batch_id, moderator, root_account_id";

#[derive(Clone, Debug, FromRow)]
pub struct CourseContextRow {
    pub id: i64,
    pub name: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub locale: Option<String>,
    pub settings: Option<String>,
    pub tab_configuration: Option<String>,
    pub allow_student_organized_groups: Option<bool>,
    pub horizon_course: bool,
    pub sis_source_id: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AccountContextRow {
    pub id: i64,
    pub name: Option<String>,
    pub parent_account_id: Option<i64>,
    pub root_account_id: i64,
    pub workflow_state: String,
    pub default_locale: Option<String>,
    pub default_group_storage_quota: Option<i64>,
    pub settings: Option<String>,
    pub sis_source_id: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct AvatarAttachmentRow {
    pub id: i64,
    pub uuid: Option<String>,
    pub filename: Option<String>,
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ProgressRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub tag: String,
    pub completion: Option<f64>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub message: Option<String>,
    pub results: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CollaborationRow {
    pub id: i64,
    pub collaboration_type: String,
    pub document_id: Option<String>,
    pub user_id: Option<i64>,
    pub context_id: i64,
    pub context_type: String,
    pub url: Option<String>,
    pub uuid: Option<String>,
    pub data: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub description: Option<String>,
    pub title: String,
    pub workflow_state: String,
    pub kind: Option<String>,
    pub root_account_id: i64,
    pub user_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CollaboratorRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub group_id: Option<i64>,
    pub collaboration_id: i64,
    pub user_sortable_name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub group_lti_context_id: Option<String>,
    pub group_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct WebConferenceRow {
    pub id: i64,
    pub title: Option<String>,
    pub conference_type: Option<String>,
    pub conference_key: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: i64,
    pub started_at: Option<NaiveDateTime>,
    pub description: Option<String>,
    pub duration: Option<f64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub ended_at: Option<NaiveDateTime>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub kind: Option<String>,
    pub settings: Option<String>,
    pub root_account_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct WebConferenceParticipantRow {
    pub web_conference_id: i64,
    pub user_id: i64,
    pub participation_type: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ExportStudentRow {
    pub id: i64,
    pub sortable_name: Option<String>,
    pub sis_pseudonym_id: Option<i64>,
    pub course_section_ids: Vec<i64>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ExportGroupMembershipRow {
    pub user_id: i64,
    pub group_name: Option<String>,
    pub group_sis_source_id: Option<String>,
    pub group_id: i64,
}

#[derive(Clone, Debug, FromRow)]
pub struct ExportTagMembershipRow {
    pub user_id: i64,
    pub group_name: Option<String>,
    pub group_sis_source_id: Option<String>,
    pub group_id: i64,
    pub category_name: Option<String>,
    pub category_sis_source_id: Option<String>,
    pub category_id: i64,
}

// ---------------------------------------------------------------------------
// Context lookups
// ---------------------------------------------------------------------------

pub async fn find_course(pool: &PgPool, id: i64) -> Result<Option<CourseContextRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id, workflow_state, locale, settings, \
                tab_configuration, allow_student_organized_groups, horizon_course, sis_source_id \
         FROM public.courses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_course_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_id: &str,
) -> Result<Option<CourseContextRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id, workflow_state, locale, settings, \
                tab_configuration, allow_student_organized_groups, horizon_course, sis_source_id \
         FROM public.courses \
         WHERE root_account_id = $1 AND sis_source_id = $2 AND workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_account(pool: &PgPool, id: i64) -> Result<Option<AccountContextRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, default_locale, \
                default_group_storage_quota, settings, sis_source_id \
         FROM public.accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_account_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_id: &str,
) -> Result<Option<AccountContextRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, default_locale, \
                default_group_storage_quota, settings, sis_source_id \
         FROM public.accounts \
         WHERE (root_account_id = $1 OR (root_account_id = 0 AND id = $1)) \
           AND sis_source_id = $2 AND workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_id)
    .fetch_optional(pool)
    .await
}

pub async fn accounts_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<AccountContextRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, parent_account_id, root_account_id, workflow_state, default_locale, \
                default_group_storage_quota, settings, sis_source_id \
         FROM public.accounts WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn courses_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<CourseContextRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, account_id, root_account_id, workflow_state, locale, settings, \
                tab_configuration, allow_student_organized_groups, horizon_course, sis_source_id \
         FROM public.courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn account_default_group_storage_quota(pool: &PgPool, account_id: i64) -> Result<Option<i64>, Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain AS ( \
            SELECT id, parent_account_id, default_group_storage_quota, 0 AS depth \
            FROM public.accounts WHERE id = $1 \
            UNION ALL \
            SELECT a.id, a.parent_account_id, a.default_group_storage_quota, c.depth + 1 \
            FROM public.accounts a JOIN chain c ON a.id = c.parent_account_id \
            WHERE c.depth < 32 \
         ) \
         SELECT default_group_storage_quota FROM chain \
         WHERE default_group_storage_quota IS NOT NULL \
         ORDER BY depth ASC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn setting_get(pool: &PgPool, name: &str) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT value FROM public.settings WHERE name = $1 LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

// ---------------------------------------------------------------------------
// Group queries & writes
// ---------------------------------------------------------------------------

pub async fn find_active_group(pool: &PgPool, id: i64) -> Result<Option<GroupRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_COLS} FROM public.groups WHERE id = $1 AND workflow_state <> 'deleted'"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_group(pool: &PgPool, id: i64) -> Result<Option<GroupRow>, Error> {
    sqlx::query_as(&format!("SELECT {GROUP_COLS} FROM public.groups WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_active_group_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_id: &str,
) -> Result<Option<GroupRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_COLS} FROM public.groups \
         WHERE root_account_id = $1 AND sis_source_id = $2 AND workflow_state <> 'deleted' LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis_id)
    .fetch_optional(pool)
    .await
}

pub async fn groups_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<GroupRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!("SELECT {GROUP_COLS} FROM public.groups WHERE id = ANY($1)"))
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn list_context_groups(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    non_collaborative: Option<bool>,
    filter: Option<&str>,
    user_id: Option<i64>,
    only_own_user_id: Option<i64>,
) -> Result<Vec<GroupRow>, Error> {
    // Order matches: order(GroupCategory::Bookmarker.order_by, Group::Bookmarker.order_by)
    // which is: group_categories.name COLLATE "und-x-icu", group_categories.id, groups.name COLLATE "und-x-icu", groups.id
    let mut sql = format!(
        "SELECT g.{cols} FROM public.groups g \
         LEFT OUTER JOIN public.group_categories gc ON gc.id = g.group_category_id ",
        cols = GROUP_COLS.replace(", ", ", g.")
    );
    let mut joins = String::new();
    let mut wheres = vec![
        "g.context_type = $1".to_string(),
        "g.context_id = $2".to_string(),
        "g.workflow_state <> 'deleted'".to_string(),
    ];
    let mut next_param = 3;

    if non_collaborative.is_some() {
        wheres.push(format!("g.non_collaborative = ${next_param}"));
        next_param += 1;
    }

    let filter_like = filter.map(|f| {
        let esc = f.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        format!("%{esc}%")
    });
    if filter_like.is_some() || user_id.is_some() {
        joins.push_str(
            "LEFT OUTER JOIN public.group_memberships gm_f ON gm_f.group_id = g.id AND gm_f.workflow_state <> 'deleted' \
             LEFT OUTER JOIN public.users u_f ON u_f.id = gm_f.user_id AND u_f.workflow_state <> 'deleted' ",
        );
    }
    if filter_like.is_some() {
        wheres.push(format!("(g.name ILIKE ${next_param} OR u_f.name ILIKE ${next_param})"));
        next_param += 1;
    }
    if user_id.is_some() {
        wheres.push(format!("u_f.id = ${next_param}"));
        next_param += 1;
    }
    if only_own_user_id.is_some() {
        wheres.push(format!(
            "EXISTS (SELECT 1 FROM public.group_memberships gm_own \
             WHERE gm_own.group_id = g.id AND gm_own.user_id = ${next_param} \
               AND gm_own.workflow_state = 'accepted') AND g.non_collaborative = false"
        ));
    }

    sql.push_str(&joins);
    sql.push_str("WHERE ");
    sql.push_str(&wheres.join(" AND "));
    // Deduplicate when left outer join on users matches multiple members while preserving Rails' exact order
    if filter_like.is_some() || user_id.is_some() {
        // Rails' `left_outer_joins(:users)` does NOT add DISTINCT, wait - actually Rails' eager_load + order:
        // Wait: in Rails `eager_load(:group_category)` triggers `apply_join_dependency` which deduplicates by primary key!
        sql = format!(
            "SELECT DISTINCT ON (gc.name COLLATE \"und-x-icu\", gc.id, g.name COLLATE \"und-x-icu\", g.id) \
             g.{cols} FROM public.groups g \
             LEFT OUTER JOIN public.group_categories gc ON gc.id = g.group_category_id {joins}\
             WHERE {where_clause} \
             ORDER BY gc.name COLLATE \"und-x-icu\", gc.id, g.name COLLATE \"und-x-icu\", g.id",
            cols = GROUP_COLS.replace(", ", ", g."),
            where_clause = wheres.join(" AND ")
        );
    } else {
        sql.push_str(
            " ORDER BY gc.name COLLATE \"und-x-icu\", gc.id, g.name COLLATE \"und-x-icu\", g.id",
        );
    }

    let mut q = sqlx::query_as::<_, GroupRow>(&sql).bind(context_type).bind(context_id);
    if let Some(nc) = non_collaborative {
        q = q.bind(nc);
    }
    if let Some(pat) = filter_like {
        q = q.bind(pat);
    }
    if let Some(uid) = user_id {
        q = q.bind(uid);
    }
    if let Some(own) = only_own_user_id {
        q = q.bind(own);
    }
    q.fetch_all(pool).await
}

pub async fn list_user_current_groups(
    pool: &PgPool,
    user_id: i64,
    context_type: Option<&str>,
) -> Result<Vec<GroupRow>, Error> {
    // `@current_user.current_groups.order(:name, :id)`
    let cols = GROUP_COLS.replace(", ", ", g.");
    let sql = if context_type.is_some() {
        format!(
            "SELECT g.{cols} FROM public.groups g \
             INNER JOIN public.group_memberships gm ON gm.group_id = g.id \
             WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted' \
               AND g.workflow_state <> 'deleted' AND g.non_collaborative = false \
               AND g.context_type = $2 \
             ORDER BY g.name COLLATE \"und-x-icu\", g.id"
        )
    } else {
        format!(
            "SELECT g.{cols} FROM public.groups g \
             INNER JOIN public.group_memberships gm ON gm.group_id = g.id \
             WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted' \
               AND g.workflow_state <> 'deleted' AND g.non_collaborative = false \
             ORDER BY g.name COLLATE \"und-x-icu\", g.id"
        )
    };
    let mut q = sqlx::query_as::<_, GroupRow>(&sql).bind(user_id);
    if let Some(ct) = context_type {
        q = q.bind(ct);
    }
    q.fetch_all(pool).await
}

pub async fn list_category_groups(pool: &PgPool, category_id: i64) -> Result<Vec<GroupRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_COLS} FROM public.groups \
         WHERE group_category_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY name COLLATE \"und-x-icu\", id"
    ))
    .bind(category_id)
    .fetch_all(pool)
    .await
}

pub async fn list_categories_groups(
    pool: &PgPool,
    category_ids: &[i64],
) -> Result<Vec<GroupRow>, Error> {
    if category_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {GROUP_COLS} FROM public.groups \
         WHERE group_category_id = ANY($1) AND workflow_state <> 'deleted' \
         ORDER BY name COLLATE \"und-x-icu\", id"
    ))
    .bind(category_ids)
    .fetch_all(pool)
    .await
}

pub async fn list_uncategorized_groups(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<GroupRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_COLS} FROM public.groups \
         WHERE context_type = $1 AND context_id = $2 AND workflow_state <> 'deleted' \
           AND non_collaborative = false AND group_category_id IS NULL \
         ORDER BY id"
    ))
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

pub async fn bulk_user_tags(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    // Note: Rails `Group.where(non_collaborative: true, context_type: "Course", context_id: course_id)
    //   .left_outer_joins(:users).where(users: { id: user_ids }).select("groups.id, users.id").distinct`
    sqlx::query_as(
        "SELECT DISTINCT g.id, u.id \
         FROM public.groups g \
         INNER JOIN public.group_memberships gm ON gm.group_id = g.id AND gm.workflow_state <> 'deleted' \
         INNER JOIN public.users u ON u.id = gm.user_id AND u.workflow_state <> 'deleted' \
         WHERE g.non_collaborative = true AND g.context_type = 'Course' AND g.context_id = $1 \
           AND u.id = ANY($2)",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub struct NewGroup<'a> {
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub context_type: &'a str,
    pub context_id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub group_category_id: Option<i64>,
    pub join_level: &'a str,
    pub is_public: bool,
    pub max_membership: Option<i32>,
    pub storage_quota: Option<i64>,
    pub sis_source_id: Option<&'a str>,
    pub non_collaborative: bool,
    pub uuid: &'a str,
    pub now: NaiveDateTime,
}

pub async fn insert_group(conn: &mut PgConnection, g: &NewGroup<'_>) -> Result<GroupRow, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO groups \
         (name, description, context_type, context_id, account_id, root_account_id, \
          group_category_id, join_level, is_public, max_membership, storage_quota, \
          sis_source_id, stuck_sis_fields, non_collaborative, workflow_state, default_view, uuid, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, \
                 CASE WHEN $1 IS NOT NULL AND $1 <> '' THEN 'name' ELSE NULL END, \
                 $13, 'available', 'feed', $14, $15, $15) \
         RETURNING {GROUP_COLS}"
    ))
    .bind(g.name)
    .bind(g.description)
    .bind(g.context_type)
    .bind(g.context_id)
    .bind(g.account_id)
    .bind(g.root_account_id)
    .bind(g.group_category_id)
    .bind(g.join_level)
    .bind(g.is_public)
    .bind(g.max_membership)
    .bind(g.storage_quota)
    .bind(g.sis_source_id)
    .bind(g.non_collaborative)
    .bind(g.uuid)
    .bind(g.now)
    .fetch_one(conn)
    .await
}

pub struct UpdateGroup<'a> {
    pub id: i64,
    pub name: Option<&'a str>,
    pub description: Option<Option<&'a str>>,
    pub join_level: Option<Option<&'a str>>,
    pub is_public: Option<bool>,
    pub max_membership: Option<Option<i32>>,
    pub storage_quota: Option<Option<i64>>,
    pub avatar_attachment_id: Option<Option<i64>>,
    pub leader_id: Option<Option<i64>>,
    pub group_category_id: Option<i64>,
    pub sis_source_id: Option<Option<&'a str>>,
    pub stuck_sis_fields: Option<Option<&'a str>>,
    pub now: NaiveDateTime,
}

pub async fn update_group(conn: &mut PgConnection, u: &UpdateGroup<'_>) -> Result<GroupRow, Error> {
    let cur: GroupRow =
        sqlx::query_as(&format!("SELECT {GROUP_COLS} FROM groups WHERE id = $1"))
            .bind(u.id)
            .fetch_one(&mut *conn)
            .await?;

    let name = u.name.map(str::to_string).or(cur.name);
    let description = match u.description {
        Some(v) => v.map(str::to_string),
        None => cur.description,
    };
    let join_level = match u.join_level {
        Some(v) => v.map(str::to_string),
        None => cur.join_level,
    };
    let is_public = u.is_public.or(cur.is_public);
    let max_membership = u.max_membership.unwrap_or(cur.max_membership);
    let storage_quota = u.storage_quota.unwrap_or(cur.storage_quota);
    let avatar_attachment_id = u.avatar_attachment_id.unwrap_or(cur.avatar_attachment_id);
    let leader_id = u.leader_id.unwrap_or(cur.leader_id);
    let group_category_id = u.group_category_id.or(cur.group_category_id);
    let sis_source_id = match u.sis_source_id {
        Some(v) => v.map(str::to_string),
        None => cur.sis_source_id,
    };
    let stuck_sis_fields = match u.stuck_sis_fields {
        Some(v) => v.map(str::to_string),
        None => cur.stuck_sis_fields,
    };

    sqlx::query_as(&format!(
        "UPDATE groups SET \
         name = $2, description = $3, join_level = $4, is_public = $5, \
         max_membership = $6, storage_quota = $7, avatar_attachment_id = $8, \
         leader_id = $9, group_category_id = $10, sis_source_id = $11, \
         stuck_sis_fields = $12, updated_at = CASE WHEN \
           (name, description, join_level, is_public, max_membership, storage_quota, avatar_attachment_id, \
            leader_id, group_category_id, sis_source_id, stuck_sis_fields) \
           IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) THEN $13 ELSE updated_at END, \
         non_collaborative = COALESCE((SELECT non_collaborative FROM group_categories \
                                        WHERE id = $14), non_collaborative) \
         WHERE id = $1 RETURNING {GROUP_COLS}"
    ))
    .bind(u.id)
    .bind(name)
    .bind(description)
    .bind(join_level)
    .bind(is_public)
    .bind(max_membership)
    .bind(storage_quota)
    .bind(avatar_attachment_id)
    .bind(leader_id)
    .bind(group_category_id)
    .bind(sis_source_id)
    .bind(stuck_sis_fields)
    .bind(u.now)
    .bind(u.group_category_id)
    .fetch_one(conn)
    .await
}

pub async fn soft_delete_group(
    conn: &mut PgConnection,
    id: i64,
    now: NaiveDateTime,
) -> Result<GroupRow, Error> {
    sqlx::query_as(&format!(
        "UPDATE groups SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 \
         WHERE id = $1 RETURNING {GROUP_COLS}"
    ))
    .bind(id)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn touch_groups(conn: &mut PgConnection, ids: &[i64], now: NaiveDateTime) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    sqlx::query("UPDATE groups SET updated_at = $2 WHERE id = ANY($1)")
        .bind(ids)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn touch_group_users(conn: &mut PgConnection, group_id: i64, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query(
        "UPDATE users SET updated_at = $2 \
         WHERE id IN (SELECT user_id FROM group_memberships WHERE group_id = $1 AND workflow_state <> 'deleted') \
           AND workflow_state <> 'deleted'",
    )
    .bind(group_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn touch_context(
    conn: &mut PgConnection,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    match context_type {
        "Course" => {
            sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(conn)
                .await
                .map(drop)
        }
        "Account" => {
            sqlx::query("UPDATE accounts SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(conn)
                .await
                .map(drop)
        }
        _ => Ok(()),
    }
}

pub async fn group_sis_id_exists(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.groups \
         WHERE root_account_id = $1 AND sis_source_id = $2 AND ($3::bigint IS NULL OR id <> $3))",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub async fn count_active_non_collab_in_category(pool: &PgPool, category_id: i64) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM public.groups \
         WHERE group_category_id = $1 AND workflow_state <> 'deleted' AND non_collaborative = true",
    )
    .bind(category_id)
    .fetch_one(pool)
    .await
}

pub async fn count_course_diff_tags(pool: &PgPool, course_id: i64) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(sub.cnt), 0)::bigint FROM ( \
            SELECT (SELECT COUNT(id) FROM public.groups WHERE group_category_id = gc.id AND workflow_state <> 'deleted') AS cnt \
            FROM public.group_categories gc \
            WHERE gc.non_collaborative = true AND gc.context_type = 'Course' \
              AND gc.context_id = $1 AND gc.deleted_at IS NULL \
         ) sub",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Group#remove_active_overrides. A tag may target a page or module
/// without an assignment. Child overrides are destroyed by their parent.
pub async fn tag_overrides(pool: &PgPool, groups: &[i64]) -> Result<Vec<(i64, Option<i64>, bool)>, Error> {
    sqlx::query_as(
        "SELECT o.id, o.assignment_id, COALESCE(a.only_visible_to_overrides, false) \
         FROM public.assignment_overrides o LEFT JOIN public.assignments a ON a.id = o.assignment_id \
         WHERE o.set_type = 'Group' AND o.set_id = ANY($1) AND o.workflow_state = 'active' \
           AND o.parent_override_id IS NULL",
    )
    .bind(groups)
    .fetch_all(pool)
    .await
}

/// `AssignmentOverride.active.where(set_type: "Group", set_id:).pluck(:assignment_id)`
pub async fn active_group_override_assignment_ids(pool: &PgPool, group_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT assignment_id FROM public.assignment_overrides \
         WHERE set_type = 'Group' AND set_id = $1 AND workflow_state = 'active' AND assignment_id IS NOT NULL",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

/// What `GroupMembership#update_cached_due_dates` reads for a
/// differentiation tag (non-collaborative group): its active overrides'
/// assignments (with their active sub-assignments), wiki pages, discussion
/// topics, quizzes and modules.
#[derive(Debug, Default, Clone)]
pub struct DiffTagOverrideTargets {
    pub assignments: Vec<i64>,
    pub wiki_pages: Vec<i64>,
    pub discussion_topics: Vec<i64>,
    pub quizzes: Vec<i64>,
    pub context_modules: Vec<i64>,
}

pub async fn diff_tag_override_targets(pool: &PgPool, group_id: i64) -> Result<DiffTagOverrideTargets, Error> {
    let rows: Vec<(Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT assignment_id, wiki_page_id, discussion_topic_id, quiz_id, context_module_id \
         FROM public.assignment_overrides \
         WHERE set_type = 'Group' AND set_id = $1 AND workflow_state = 'active' ORDER BY id",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    let mut t = DiffTagOverrideTargets::default();
    for (a, w, d, q, m) in rows {
        t.assignments.extend(a);
        t.wiki_pages.extend(w);
        t.discussion_topics.extend(d);
        t.quizzes.extend(q);
        t.context_modules.extend(m);
    }
    if !t.assignments.is_empty() {
        let subs: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM public.assignments \
             WHERE type = 'SubAssignment' AND workflow_state <> 'deleted' AND parent_assignment_id = ANY($1) ORDER BY id",
        )
        .bind(&t.assignments)
        .fetch_all(pool)
        .await?;
        t.assignments.extend(subs);
    }
    Ok(t)
}

/// `touch_and_clear_cache_keys(:availability)` on the override targets that
/// aren't assignments (the cache keys are a null store in tests).
pub async fn touch_diff_tag_override_targets(
    pool: &PgPool,
    t: &DiffTagOverrideTargets,
    now: NaiveDateTime,
) -> Result<(), Error> {
    for (table, ids) in [
        ("wiki_pages", &t.wiki_pages),
        ("discussion_topics", &t.discussion_topics),
        ("quizzes", &t.quizzes),
        ("context_modules", &t.context_modules),
    ] {
        if ids.is_empty() {
            continue;
        }
        let mut scope = crate::shards::WriteScope::for_any(pool, ids).await?;
        sqlx::query(&format!("UPDATE {table} SET updated_at = $2 WHERE id = ANY($1)"))
            .bind(scope.stored_slice(ids)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        scope.tx.commit().await?;
    }
    Ok(())
}

/// `Group#has_common_section_with_user?(user)` for a course group: some
/// active section holds a live student enrollment for the user and for every
/// member with an active or pending enrollment in the course.
pub async fn group_has_common_section_with_user(
    pool: &PgPool,
    group_id: i64,
    course_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "WITH us AS (
           SELECT u.id FROM public.group_memberships gm
           JOIN public.users u ON u.id = gm.user_id
           WHERE gm.group_id = $1 AND gm.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted'
             AND u.id IN (SELECT user_id FROM public.enrollments WHERE course_id = $2
                          AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))
           UNION SELECT $3::bigint
         )
         SELECT EXISTS (
           SELECT 1 FROM public.course_sections s
           WHERE s.course_id = $2 AND s.workflow_state <> 'deleted'
             AND NOT EXISTS (
               SELECT 1 FROM us WHERE NOT EXISTS (
                 SELECT 1 FROM public.enrollments e
                 WHERE e.course_section_id = s.id AND e.user_id = us.id
                   AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
                   AND e.workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive'))))",
    )
    .bind(group_id)
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn category_has_active_group_discussions(pool: &PgPool, category_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.discussion_topics \
         WHERE group_category_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(category_id)
    .fetch_one(pool)
    .await
}

/// `group_category.discussion_topics.active`, in id order.
pub async fn category_active_topic_ids(pool: &PgPool, category_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.discussion_topics \
         WHERE group_category_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(category_id)
    .fetch_all(pool)
    .await
}

/// `Assignment.where(context_type: "Course", context_id:, group_category_id:).pluck(:id)`
/// (any workflow state).
pub async fn category_course_assignment_ids(pool: &PgPool, course_id: i64, category_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.assignments \
         WHERE context_type = 'Course' AND context_id = $1 AND group_category_id = $2 AND type = 'Assignment'",
    )
    .bind(course_id)
    .bind(category_id)
    .fetch_all(pool)
    .await
}

/// `group_category.current_progress`: the first queued or running progress.
pub async fn category_current_progress(pool: &PgPool, category_id: i64) -> Result<Option<(i64, String)>, Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM public.progresses \
         WHERE context_type = 'GroupCategory' AND context_id = $1 AND workflow_state IN ('queued', 'running') \
         ORDER BY created_at LIMIT 1",
    )
    .bind(category_id)
    .fetch_optional(pool)
    .await
}

/// `account.users_not_in_groups(groups)`: active users associated with the
/// account and with no live membership in `group_ids`.
pub async fn account_users_not_in_groups(
    conn: &mut PgConnection,
    account_id: i64,
    group_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT users.id FROM public.users
         JOIN public.user_account_associations uaa ON uaa.user_id = users.id
         WHERE users.workflow_state <> 'deleted' AND uaa.account_id = $1
           AND (cardinality($2::bigint[]) = 0 OR NOT EXISTS (SELECT * FROM public.group_memberships gm
                WHERE gm.user_id = users.id AND gm.workflow_state <> 'deleted' AND gm.group_id = ANY($2)))",
    )
    .bind(account_id)
    .bind(group_ids)
    .fetch_all(conn)
    .await
}

pub async fn category_has_course_assignments(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    category_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.assignments \
         WHERE context_type = $1 AND context_id = $2 AND group_category_id = $3 \
         UNION ALL \
         SELECT 1 FROM public.discussion_topics \
         WHERE context_type = $1 AND context_id = $2 AND group_category_id = $3 AND assignment_id IS NOT NULL)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(category_id)
    .fetch_one(pool)
    .await
}

pub async fn find_active_group_image(
    pool: &PgPool,
    group_id: i64,
    attachment_id: i64,
) -> Result<Option<AvatarAttachmentRow>, Error> {
    sqlx::query_as(
        "SELECT id, uuid, filename, display_name FROM public.attachments \
         WHERE context_type = 'Group' AND context_id = $1 AND id = $2 \
           AND file_state <> 'deleted' AND content_type LIKE 'image%'",
    )
    .bind(group_id)
    .bind(attachment_id)
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------
// GroupCategory queries & writes
// ---------------------------------------------------------------------------

pub async fn find_active_group_category(pool: &PgPool, id: i64) -> Result<Option<GroupCategoryRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_CAT_COLS} FROM public.group_categories WHERE id = $1 AND deleted_at IS NULL"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_active_group_category_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_id: &str,
) -> Result<Option<GroupCategoryRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GROUP_CAT_COLS} FROM public.group_categories \
         WHERE root_account_id = $1 AND sis_source_id = $2 AND deleted_at IS NULL LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis_id)
    .fetch_optional(pool)
    .await
}

pub async fn group_categories_by_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<GroupCategoryRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {GROUP_CAT_COLS} FROM public.group_categories WHERE id = ANY($1)"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn list_context_group_categories(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    non_collaborative: Option<bool>,
) -> Result<Vec<GroupCategoryRow>, Error> {
    match non_collaborative {
        Some(nc) => {
            sqlx::query_as(&format!(
                "SELECT {GROUP_CAT_COLS} FROM public.group_categories \
                 WHERE context_type = $1 AND context_id = $2 AND deleted_at IS NULL \
                   AND non_collaborative = $3 \
                 ORDER BY id"
            ))
            .bind(context_type)
            .bind(context_id)
            .bind(nc)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(&format!(
                "SELECT {GROUP_CAT_COLS} FROM public.group_categories \
                 WHERE context_type = $1 AND context_id = $2 AND deleted_at IS NULL \
                 ORDER BY id"
            ))
            .bind(context_type)
            .bind(context_id)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn list_context_group_categories_for_html(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    non_collaborative: Option<bool>,
) -> Result<Vec<GroupCategoryRow>, Error> {
    // Matches: order(Arel.sql("role <> 'student_organized'"), GroupCategory.best_unicode_collation_key("name"))
    // Note: in Postgres `role <> 'student_organized'` evaluates to NULL when role IS NULL,
    // and in ASC order NULLS LAST (false < true < NULL).
    match non_collaborative {
        Some(nc) => {
            sqlx::query_as(&format!(
                "SELECT {GROUP_CAT_COLS} FROM public.group_categories \
                 WHERE context_type = $1 AND context_id = $2 AND deleted_at IS NULL \
                   AND non_collaborative = $3 \
                 ORDER BY (role <> 'student_organized'), name COLLATE \"und-x-icu\""
            ))
            .bind(context_type)
            .bind(context_id)
            .bind(nc)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query_as(&format!(
                "SELECT {GROUP_CAT_COLS} FROM public.group_categories \
                 WHERE context_type = $1 AND context_id = $2 AND deleted_at IS NULL \
                 ORDER BY (role <> 'student_organized'), name COLLATE \"und-x-icu\""
            ))
            .bind(context_type)
            .bind(context_id)
            .fetch_all(pool)
            .await
        }
    }
}

// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn find_or_create_role_category(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    role: &str,
    default_name: &str,
    now: NaiveDateTime,
) -> Result<GroupCategoryRow, Error> {
    if let Some(existing) = sqlx::query_as::<_, GroupCategoryRow>(&format!(
        "SELECT {GROUP_CAT_COLS} FROM public.group_categories \
         WHERE context_type = $1 AND context_id = $2 AND role = $3 \
           AND non_collaborative = false AND deleted_at IS NULL \
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(context_type)
    .bind(context_id)
    .bind(role)
    .fetch_optional(pool)
    .await?
    {
        return Ok(existing);
    }

    { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __r = sqlx::query_as(&format!(
        "INSERT INTO group_categories \
         (context_type, context_id, name, role, root_account_id, non_collaborative, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, false, $6, $6) RETURNING {GROUP_CAT_COLS}"
    ))
    .bind(context_type)
    .bind(scope.stored(context_id)?)
    .bind(default_name)
    .bind(role)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; scope.tx.commit().await?; Ok(__r) }
}

pub async fn category_name_in_use(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    name: &str,
    exclude_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.group_categories \
         WHERE context_type = $1 AND context_id = $2 AND deleted_at IS NULL \
           AND non_collaborative = false AND name = $3 AND id <> $4)",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(name)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub async fn category_sis_id_exists(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_id: Option<i64>,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.group_categories \
         WHERE root_account_id = $1 AND sis_source_id = $2 AND ($3::bigint IS NULL OR id <> $3))",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

pub struct NewGroupCategory<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub name: &'a str,
    pub role: Option<&'a str>,
    pub self_signup: Option<&'a str>,
    pub self_signup_end_at: Option<NaiveDateTime>,
    pub group_limit: Option<i32>,
    pub auto_leader: Option<&'a str>,
    pub root_account_id: i64,
    pub sis_source_id: Option<&'a str>,
    pub non_collaborative: bool,
    pub now: NaiveDateTime,
}

pub async fn insert_group_category(
    conn: &mut PgConnection,
    c: &NewGroupCategory<'_>,
) -> Result<GroupCategoryRow, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO group_categories \
         (context_type, context_id, name, role, self_signup, self_signup_end_at, \
          group_limit, auto_leader, root_account_id, sis_source_id, non_collaborative, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12) \
         RETURNING {GROUP_CAT_COLS}"
    ))
    .bind(c.context_type)
    .bind(c.context_id)
    .bind(c.name)
    .bind(c.role)
    .bind(c.self_signup)
    .bind(c.self_signup_end_at)
    .bind(c.group_limit)
    .bind(c.auto_leader)
    .bind(c.root_account_id)
    .bind(c.sis_source_id)
    .bind(c.non_collaborative)
    .bind(c.now)
    .fetch_one(conn)
    .await
}

pub async fn update_group_category(
    conn: &mut PgConnection,
    id: i64,
    name: Option<&str>,
    self_signup: Option<&str>,
    self_signup_end_at: Option<NaiveDateTime>,
    group_limit: Option<i32>,
    auto_leader: Option<&str>,
    sis_source_id: Option<Option<&str>>,
    now: NaiveDateTime,
) -> Result<GroupCategoryRow, Error> {
    let cur: GroupCategoryRow = sqlx::query_as(&format!(
        "SELECT {GROUP_CAT_COLS} FROM group_categories WHERE id = $1"
    ))
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;

    let sis = match sis_source_id {
        Some(v) => v.map(str::to_string),
        None => cur.sis_source_id,
    };

    sqlx::query_as(&format!(
        "UPDATE group_categories SET \
         name = $2, self_signup = $3, self_signup_end_at = $4, group_limit = $5, \
         auto_leader = $6, sis_source_id = $7, \
         updated_at = CASE WHEN (name, self_signup, self_signup_end_at, group_limit, auto_leader, sis_source_id) \
           IS DISTINCT FROM ($2, $3, $4, $5, $6, $7) THEN $8 ELSE updated_at END \
         WHERE id = $1 RETURNING {GROUP_CAT_COLS}"
    ))
    .bind(id)
    .bind(name.or(cur.name.as_deref()))
    .bind(self_signup)
    .bind(self_signup_end_at)
    .bind(group_limit)
    .bind(auto_leader)
    .bind(sis)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_category_groups_max_membership(
    conn: &mut PgConnection,
    category_id: i64,
    group_limit: Option<i32>,
) -> Result<(), Error> {
    sqlx::query("UPDATE groups SET max_membership = $2 WHERE group_category_id = $1")
        .bind(category_id)
        .bind(group_limit)
        .execute(conn)
        .await
        .map(drop)
}

pub async fn soft_delete_group_category(
    conn: &mut PgConnection,
    id: i64,
    now: NaiveDateTime,
) -> Result<GroupCategoryRow, Error> {
    sqlx::query(
        "UPDATE groups SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2 \
         WHERE group_category_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *conn)
    .await?;

    sqlx::query_as(&format!(
        "UPDATE group_categories SET deleted_at = $2, updated_at = $2 \
         WHERE id = $1 RETURNING {GROUP_CAT_COLS}"
    ))
    .bind(id)
    .bind(now)
    .fetch_one(conn)
    .await
}

// ---------------------------------------------------------------------------
// Serializer batch helpers for Group and GroupCategory
// ---------------------------------------------------------------------------

pub async fn avatar_attachments_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AvatarAttachmentRow>, Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, uuid, filename, display_name FROM public.attachments WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn group_members_counts(pool: &PgPool, group_ids: &[i64]) -> Result<Vec<(i64, i64)>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT group_id, COUNT(*)::bigint FROM public.group_memberships \
         WHERE group_id = ANY($1) AND workflow_state = 'accepted' \
         GROUP BY group_id",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

pub async fn groups_with_submissions(pool: &PgPool, group_ids: &[i64]) -> Result<Vec<i64>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT g.id FROM public.groups g \
         INNER JOIN public.assignments a ON a.group_category_id = g.group_category_id AND a.workflow_state <> 'deleted' \
         INNER JOIN public.submissions s ON s.group_id = g.id AND s.assignment_id = a.id AND s.workflow_state <> 'deleted' \
         WHERE g.id = ANY($1) AND g.context_type = 'Course'",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

pub async fn favorite_group_ids(
    pool: &PgPool,
    user_id: i64,
    group_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT context_id FROM public.favorites \
         WHERE user_id = $1 AND context_type = 'Group' AND context_id = ANY($2)",
    )
    .bind(user_id)
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

pub async fn category_active_groups_counts(
    pool: &PgPool,
    category_ids: &[i64],
) -> Result<Vec<(i64, i64)>, Error> {
    if category_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT group_category_id, COUNT(*)::bigint FROM public.groups \
         WHERE group_category_id = ANY($1) AND workflow_state <> 'deleted' \
         GROUP BY group_category_id",
    )
    .bind(category_ids)
    .fetch_all(pool)
    .await
}

pub async fn category_member_ids_for_user(
    pool: &PgPool,
    user_id: i64,
    category_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if category_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT g.group_category_id FROM public.groups g \
         WHERE g.group_category_id = ANY($1) AND g.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM public.group_memberships gm \
               WHERE gm.group_id = g.id AND gm.workflow_state <> 'deleted' AND gm.user_id = $2 \
           )",
    )
    .bind(category_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn category_pending_progresses(
    pool: &PgPool,
    category_ids: &[i64],
) -> Result<Vec<ProgressRow>, Error> {
    if category_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT DISTINCT ON (context_id) \
            id, context_id, context_type, user_id, tag, completion, workflow_state, \
            created_at, updated_at, message, results \
         FROM public.progresses \
         WHERE context_type = 'GroupCategory' AND context_id = ANY($1) \
           AND workflow_state IN ('queued', 'running') \
         ORDER BY context_id, created_at ASC",
    )
    .bind(category_ids)
    .fetch_all(pool)
    .await
}

/// `group_category.unassigned_users.count(:all)` for a Course or Account category.
pub async fn category_unassigned_users_count(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    category_id: i64,
    allows_multiple_memberships: bool,
) -> Result<i64, Error> {
    let not_in = if allows_multiple_memberships {
        ""
    } else {
        "AND NOT EXISTS ( \
            SELECT 1 FROM public.group_memberships gm \
            INNER JOIN public.groups g ON g.id = gm.group_id \
            WHERE gm.user_id = u.id AND gm.workflow_state <> 'deleted' \
              AND g.group_category_id = $2 AND g.workflow_state <> 'deleted' \
         )"
    };
    let sql = match context_type {
        "Course" => format!(
            "SELECT COUNT(DISTINCT u.id)::bigint FROM public.users u \
             INNER JOIN public.enrollments e ON e.user_id = u.id \
             WHERE e.course_id = $1 AND e.type = 'StudentEnrollment' \
               AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
               {not_in}"
        ),
        "Account" => format!(
            "SELECT COUNT(u.id)::bigint FROM public.users u \
             INNER JOIN public.user_account_associations uaa ON uaa.user_id = u.id \
             WHERE uaa.account_id = $1 AND u.workflow_state <> 'deleted' \
               {not_in}"
        ),
        _ => return Ok(0),
    };
    let mut q = sqlx::query_scalar::<_, i64>(&sql).bind(context_id);
    if !allows_multiple_memberships {
        q = q.bind(category_id);
    }
    q.fetch_one(pool).await
}

/// Returns `(group_id, user_id)` pairs of members for `include[]=users` on `group_json`.
/// `read_as_admin`: `group.users.order_by_sortable_name.limit(1000).distinct`
/// non-admin: `group.participating_users_in_context(sort: true, include_inactive_users:).limit(1000).distinct`
pub async fn group_member_user_ids_for_json(
    pool: &PgPool,
    group_id: i64,
    course_id: Option<i64>,
    read_as_admin: bool,
    include_inactive_users: bool,
    visible_student_ids: Option<&[i64]>,
) -> Result<Vec<i64>, Error> {
    let base_sql = if read_as_admin {
        "SELECT u.id FROM public.users u \
         WHERE u.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM public.group_memberships gm \
               WHERE gm.group_id = $1 AND gm.user_id = u.id AND gm.workflow_state <> 'deleted' \
           )"
    } else if course_id.is_some() && !include_inactive_users {
        "SELECT u.id FROM public.users u \
         WHERE u.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM public.group_memberships gm \
               WHERE gm.group_id = $1 AND gm.user_id = u.id AND gm.workflow_state = 'accepted' \
           ) \
           AND EXISTS ( \
               SELECT 1 FROM public.enrollments e \
               LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
               WHERE e.course_id = $2 AND e.user_id = u.id \
                 AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
                 AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited', 'creation_pending') \
           )"
    } else {
        "SELECT u.id FROM public.users u \
         WHERE u.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM public.group_memberships gm \
               WHERE gm.group_id = $1 AND gm.user_id = u.id AND gm.workflow_state = 'accepted' \
           )"
    };

    let sql = if visible_student_ids.is_some() {
        let param = if !read_as_admin && course_id.is_some() && !include_inactive_users { "$3" } else { "$2" };
        format!(
            "{base_sql} AND u.id = ANY({param}) \
             ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id LIMIT 1000"
        )
    } else {
        format!("{base_sql} ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id LIMIT 1000")
    };

    let mut q = sqlx::query_scalar::<_, i64>(&sql).bind(group_id);
    if !read_as_admin && !include_inactive_users {
        if let Some(cid) = course_id {
            q = q.bind(cid);
        }
    }
    if let Some(vis) = visible_student_ids {
        q = q.bind(vis);
    }
    q.fetch_all(pool).await
}

/// Active participating user ids in a group (used when `include_inactive_users` is true).
pub async fn group_participating_user_ids_in_context(
    pool: &PgPool,
    group_id: i64,
    course_id: Option<i64>,
) -> Result<Vec<i64>, Error> {
    if let Some(cid) = course_id {
        sqlx::query_scalar(
            "SELECT DISTINCT u.id FROM public.users u \
             INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
             INNER JOIN public.enrollments e ON e.user_id = u.id AND e.course_id = $2 \
             LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
             WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
               AND u.workflow_state <> 'deleted' \
               AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
               AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited', 'creation_pending')",
        )
        .bind(group_id)
        .bind(cid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT u.id FROM public.users u \
             INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
             WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
               AND u.workflow_state <> 'deleted'",
        )
        .bind(group_id)
        .fetch_all(pool)
        .await
    }
}

/// `SectionRestrictionsHelper`: whether the user's primary enrollment in the course has
/// `limit_privileges_to_course_section = true`.
pub async fn user_has_section_restrictions(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    // `Course#membership_for_user`: `enrollments.where(user_id:).order(:workflow_state).first`
    // (non-deleted; ties in id order)
    let limit: Option<bool> = sqlx::query_scalar(
        "SELECT limit_privileges_to_course_section FROM public.enrollments \
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY workflow_state, id ASC \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(limit.unwrap_or(false))
}

pub async fn get_visible_student_ids_in_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         WHERE e.course_id = $1 \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND e.course_section_id IN ( \
               SELECT course_section_id FROM public.enrollments \
               WHERE course_id = $1 AND user_id = $2 \
                 AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn count_visible_group_members(
    pool: &PgPool,
    group_id: i64,
    visible_student_ids: &[i64],
) -> Result<i64, Error> {
    if visible_student_ids.is_empty() {
        return Ok(0);
    }
    sqlx::query_scalar(
        "SELECT COUNT(DISTINCT u.id)::bigint FROM public.users u \
         INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
         WHERE gm.group_id = $1 AND gm.workflow_state <> 'deleted' \
           AND u.workflow_state <> 'deleted' AND u.id = ANY($2)",
    )
    .bind(group_id)
    .bind(visible_student_ids)
    .fetch_one(pool)
    .await
}

pub async fn count_active_course_sections(pool: &PgPool, course_id: i64) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM public.course_sections \
         WHERE course_id = $1 AND workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn count_student_sections_in_course(pool: &PgPool, course_id: i64) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(DISTINCT course_section_id)::bigint FROM public.enrollments \
         WHERE course_id = $1 AND type = 'StudentEnrollment' \
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `Group.ids_hidden_by_section_restriction(candidate_ids, user, course)`
pub async fn ids_hidden_by_section_restriction(
    pool: &PgPool,
    candidate_ids: &[i64],
    user_id: i64,
    course_id: i64,
) -> Result<Vec<i64>, Error> {
    if candidate_ids.is_empty() {
        return Ok(vec![]);
    }
    let pairs: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT gm.group_id, gm.user_id FROM public.group_memberships gm \
         INNER JOIN public.users u ON u.id = gm.user_id \
         WHERE gm.group_id = ANY($1) AND gm.workflow_state <> 'deleted' \
           AND u.workflow_state <> 'deleted'",
    )
    .bind(candidate_ids)
    .fetch_all(pool)
    .await?;

    let member_uids: Vec<i64> = pairs.iter().map(|(_, u)| *u).collect();
    let enrolled: Vec<i64> = if member_uids.is_empty() {
        vec![]
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM public.enrollments \
             WHERE course_id = $1 AND user_id = ANY($2) \
               AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
        )
        .bind(course_id)
        .bind(&member_uids)
        .fetch_all(pool)
        .await?
    };

    let mut all_enrolled: std::collections::HashSet<i64> = enrolled.into_iter().collect();
    all_enrolled.insert(user_id);
    let enrolled_vec: Vec<i64> = all_enrolled.iter().copied().collect();

    let sec_pairs: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT e.user_id, e.course_section_id FROM public.enrollments e \
         INNER JOIN public.course_sections cs ON cs.id = e.course_section_id \
         WHERE e.course_id = $1 AND cs.workflow_state = 'active' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND e.user_id = ANY($2)",
    )
    .bind(course_id)
    .bind(&enrolled_vec)
    .fetch_all(pool)
    .await?;

    let mut sections_by_user: std::collections::HashMap<i64, std::collections::HashSet<i64>> =
        std::collections::HashMap::new();
    for (uid, sid) in sec_pairs {
        sections_by_user.entry(uid).or_default().insert(sid);
    }

    let mut user_member_groups: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut members_by_group: std::collections::HashMap<i64, std::collections::HashSet<i64>> =
        std::collections::HashMap::new();
    for (gid, uid) in pairs {
        if uid == user_id {
            user_member_groups.insert(gid);
        }
        if all_enrolled.contains(&uid) {
            members_by_group.entry(gid).or_default().insert(uid);
        }
    }

    let mut hidden = Vec::new();
    for &gid in candidate_ids {
        if user_member_groups.contains(&gid) {
            continue;
        }
        let members = members_by_group.entry(gid).or_default();
        members.insert(user_id);
        let mut iter = members.iter();
        let Some(&first) = iter.next() else {
            hidden.push(gid);
            continue;
        };
        let mut common = sections_by_user.get(&first).cloned().unwrap_or_default();
        for uid in iter {
            if let Some(secs) = sections_by_user.get(uid) {
                common.retain(|s| secs.contains(s));
            } else {
                common.clear();
            }
            if common.is_empty() {
                break;
            }
        }
        if common.is_empty() {
            hidden.push(gid);
        }
    }
    Ok(hidden)
}

pub async fn user_is_student_in_course(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn single_tag_category_ids(pool: &PgPool, category_ids: &[i64]) -> Result<Vec<i64>, Error> {
    if category_ids.is_empty() {
        return Ok(vec![]);
    }
    // `GroupCategory#single_tag?`: `groups.count == 1 && groups.first.name == name`
    // Note `has_many :groups` has no `active` scope on GroupCategory!
    sqlx::query_scalar(
        "SELECT gc.id FROM public.group_categories gc \
         WHERE gc.id = ANY($1) \
           AND (SELECT COUNT(*) FROM public.groups g WHERE g.group_category_id = gc.id) = 1 \
           AND (SELECT g.name FROM public.groups g WHERE g.group_category_id = gc.id ORDER BY g.id LIMIT 1) = gc.name",
    )
    .bind(category_ids)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// GroupMembership queries & writes
// ---------------------------------------------------------------------------

pub async fn list_group_memberships(
    pool: &PgPool,
    group_id: i64,
    states: &[&str],
) -> Result<Vec<GroupMembershipRow>, Error> {
    if states.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {GM_COLS} FROM public.group_memberships \
         WHERE group_id = $1 AND workflow_state = ANY($2) \
         ORDER BY id"
    ))
    .bind(group_id)
    .bind(states)
    .fetch_all(pool)
    .await
}

pub async fn find_group_membership(
    pool: &PgPool,
    group_id: i64,
    membership_id: i64,
) -> Result<Option<GroupMembershipRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GM_COLS} FROM public.group_memberships \
         WHERE group_id = $1 AND id = $2 AND workflow_state <> 'deleted'"
    ))
    .bind(group_id)
    .bind(membership_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_group_membership_by_user(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<Option<GroupMembershipRow>, Error> {
    sqlx::query_as(&format!(
        "SELECT {GM_COLS} FROM public.group_memberships \
         WHERE group_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1"
    ))
    .bind(group_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_group_memberships_by_users(
    pool: &PgPool,
    group_id: i64,
    user_ids: &[i64],
) -> Result<Vec<GroupMembershipRow>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(&format!(
        "SELECT {GM_COLS} FROM public.group_memberships \
         WHERE group_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted' \
         ORDER BY id ASC"
    ))
    .bind(group_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn find_user_id_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_user_id: &str,
) -> Result<Option<i64>, Error> {
    sqlx::query_scalar(
        "SELECT p.user_id FROM public.pseudonyms p \
         INNER JOIN public.users u ON u.id = p.user_id \
         WHERE p.account_id = $1 AND p.sis_user_id = $2 \
           AND p.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(root_account_id)
    .bind(sis_user_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_exists(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.users WHERE id = $1)")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

pub async fn user_name(pool: &PgPool, user_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT name FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

pub async fn insert_group_membership(
    conn: &mut PgConnection,
    group_id: i64,
    user_id: i64,
    workflow_state: &str,
    moderator: bool,
    root_account_id: i64,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<GroupMembershipRow, Error> {
    sqlx::query_as(&format!(
        "INSERT INTO group_memberships \
         (group_id, user_id, workflow_state, moderator, root_account_id, uuid, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7) RETURNING {GM_COLS}"
    ))
    .bind(group_id)
    .bind(user_id)
    .bind(workflow_state)
    .bind(moderator)
    .bind(root_account_id)
    .bind(uuid)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn update_group_membership(
    conn: &mut PgConnection,
    id: i64,
    workflow_state: &str,
    moderator: Option<bool>,
    now: NaiveDateTime,
) -> Result<GroupMembershipRow, Error> {
    sqlx::query_as(&format!(
        "UPDATE group_memberships SET workflow_state = $2, moderator = $3, updated_at = $4 \
         WHERE id = $1 RETURNING {GM_COLS}"
    ))
    .bind(id)
    .bind(workflow_state)
    .bind(moderator)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// Soft-delete active memberships in peer groups (same group_category_id, different group_id).
/// Returns the peer group IDs that had a membership deleted (so they can be touched & leadership updated).
pub async fn delete_peer_group_memberships(
    conn: &mut PgConnection,
    group_id: i64,
    group_category_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "UPDATE group_memberships SET workflow_state = 'deleted', updated_at = $4 \
         WHERE user_id = $3 AND workflow_state <> 'deleted' \
           AND group_id IN ( \
               SELECT id FROM groups WHERE group_category_id = $2 AND id <> $1 \
           ) \
         RETURNING group_id",
    )
    .bind(group_id)
    .bind(group_category_id)
    .bind(user_id)
    .bind(now)
    .fetch_all(conn)
    .await
}

/// Revoke leader if no longer a member, and auto-assign leader if auto_leader is set and leader_id is null.
pub async fn sync_group_leadership(
    conn: &mut PgConnection,
    group_id: i64,
    auto_leader: Option<&str>,
    random_seed: u64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let cur_leader: Option<i64> =
        sqlx::query_scalar("SELECT leader_id FROM groups WHERE id = $1")
            .bind(group_id)
            .fetch_optional(&mut *conn)
            .await?
            .flatten();

    let member_user_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT gm.user_id FROM group_memberships gm \
         INNER JOIN users u ON u.id = gm.user_id \
         WHERE gm.group_id = $1 AND gm.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted' \
         ORDER BY gm.id ASC",
    )
    .bind(group_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut leader = cur_leader;
    if let Some(lid) = leader {
        if !member_user_ids.contains(&lid) {
            sqlx::query("UPDATE groups SET leader_id = NULL, updated_at = $2 WHERE id = $1")
                .bind(group_id)
                .bind(now)
                .execute(&mut *conn)
                .await?;
            leader = None;
        }
    }

    if leader.is_none() {
        if let Some(strategy) = auto_leader {
            let new_leader = match strategy {
                "first" => member_user_ids.first().copied(),
                "random" => {
                    if member_user_ids.is_empty() {
                        None
                    } else {
                        let idx = (random_seed as usize) % member_user_ids.len();
                        Some(member_user_ids[idx])
                    }
                }
                _ => None,
            };
            if let Some(nl) = new_leader {
                sqlx::query("UPDATE groups SET leader_id = $2, updated_at = $3 WHERE id = $1")
                    .bind(group_id)
                    .bind(nl)
                    .bind(now)
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    Ok(())
}

pub async fn course_student_enrollment_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM public.enrollments \
         WHERE course_id = $1 AND type = 'StudentEnrollment' AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_all_current_enrolled_user_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    // `course.all_current_enrollments` = workflow_state IN ('active', 'invited', 'creation_pending', 'inactive')
    sqlx::query_scalar(
        "SELECT user_id FROM public.enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) \
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn bulk_upsert_diff_tag_memberships(
    conn: &mut PgConnection,
    group_id: i64,
    root_account_id: i64,
    user_uuids: &[(i64, String)],
    now: NaiveDateTime,
) -> Result<Vec<i64>, Error> {
    if user_uuids.is_empty() {
        return Ok(vec![]);
    }
    let user_ids: Vec<i64> = user_uuids.iter().map(|(u, _)| *u).collect();
    let existing: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM group_memberships \
         WHERE group_id = $1 AND user_id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(group_id)
    .bind(&user_ids)
    .fetch_all(&mut *conn)
    .await?;

    let mut added = Vec::new();
    for (uid, uuid) in user_uuids {
        if existing.contains(uid) {
            continue;
        }
        sqlx::query(
            "INSERT INTO group_memberships \
             (group_id, user_id, workflow_state, moderator, root_account_id, uuid, created_at, updated_at) \
             VALUES ($1, $2, 'accepted', false, $3, $4, $5, $5)",
        )
        .bind(group_id)
        .bind(uid)
        .bind(root_account_id)
        .bind(uuid)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        added.push(*uid);
    }
    Ok(added)
}

// ---------------------------------------------------------------------------
// Users in Group / GroupCategory / Collaborations
// ---------------------------------------------------------------------------

/// `UserSearch.scope_for(group, viewer, include_inactive_enrollments:)`
pub async fn list_group_user_ids(
    pool: &PgPool,
    group_id: i64,
    course_id: Option<i64>,
    include_inactive: bool,
    visible_student_ids: Option<&[i64]>,
) -> Result<Vec<i64>, Error> {
    let base = if include_inactive {
        "SELECT u.id FROM public.users u \
         WHERE u.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM public.group_memberships gm \
               WHERE gm.group_id = $1 AND gm.user_id = u.id AND gm.workflow_state <> 'deleted' \
           )"
    } else if course_id.is_some() {
        "SELECT u.id FROM public.users u \
         WHERE u.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM public.group_memberships gm \
               WHERE gm.group_id = $1 AND gm.user_id = u.id AND gm.workflow_state = 'accepted' \
           ) \
           AND EXISTS ( \
               SELECT 1 FROM public.enrollments e \
               LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
               WHERE e.course_id = $2 AND e.user_id = u.id \
                 AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
                 AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited', 'creation_pending') \
           )"
    } else {
        "SELECT u.id FROM public.users u \
         WHERE u.workflow_state <> 'deleted' \
           AND EXISTS ( \
               SELECT 1 FROM public.group_memberships gm \
               WHERE gm.group_id = $1 AND gm.user_id = u.id AND gm.workflow_state = 'accepted' \
           )"
    };

    let sql = if visible_student_ids.is_some() {
        let param = if !include_inactive && course_id.is_some() { "$3" } else { "$2" };
        format!("{base} AND u.id = ANY({param}) ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id")
    } else {
        format!("{base} ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id")
    };

    let mut q = sqlx::query_scalar::<_, i64>(&sql).bind(group_id);
    if !include_inactive {
        if let Some(cid) = course_id {
            q = q.bind(cid);
        }
    }
    if let Some(vis) = visible_student_ids {
        q = q.bind(vis);
    }
    q.fetch_all(pool).await
}

/// `GroupCategory#submission_ids_by_user_id(user_ids)`
pub async fn category_submission_ids_by_user(
    pool: &PgPool,
    course_id: i64,
    category_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT s.user_id, s.id FROM public.submissions s \
         INNER JOIN public.assignments a ON a.id = s.assignment_id \
         WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.group_category_id = $2 \
           AND a.workflow_state <> 'deleted' \
           AND s.workflow_state = 'submitted' \
           AND s.user_id = ANY($3) \
         ORDER BY s.id",
    )
    .bind(course_id)
    .bind(category_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Users whose active/inactive enrollments in `course_id` are ALL `workflow_state = 'inactive'`.
/// Matches `Enrollment.active` (`workflow_state NOT IN ('rejected', 'completed', 'deleted')`? No,
/// wait: `Enrollment.active` in Rails is `workflow_state IN ('active', 'inactive')` or `active`! Let's check).
pub async fn course_inactive_student_ids(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    // `Enrollment.active` is `workflow_state IN ('active', 'inactive')`; `hard_inactive?` is `workflow_state == 'inactive'`
    sqlx::query_scalar(
        "SELECT user_id FROM public.enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) \
           AND workflow_state IN ('active', 'inactive') \
         GROUP BY user_id \
         HAVING BOOL_AND(workflow_state = 'inactive')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// For `user_json` with `include[]=sections`: `user.enrollments.filter_map(&:course_section).uniq.map(&:name).join(", ")`.
pub async fn user_section_names(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64, String)>, Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let enrs: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT user_id, course_section_id FROM public.enrollments WHERE user_id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    let sec_ids: Vec<i64> = enrs.iter().filter_map(|(_, sid)| *sid).collect();
    if sec_ids.is_empty() {
        return Ok(vec![]);
    }
    let secs: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, name FROM public.course_sections WHERE id = ANY($1)",
    )
    .bind(&sec_ids)
    .fetch_all(pool)
    .await?;
    let sec_map: std::collections::HashMap<i64, String> = secs.into_iter().collect();
    Ok(enrs
        .into_iter()
        .filter_map(|(uid, sid)| {
            let sid = sid?;
            let name = sec_map.get(&sid)?.clone();
            Some((uid, sid, name))
        })
        .collect())
}

/// `Account` scope for `UserSearch.scope_for(account, viewer, exclude_groups:)`
pub async fn list_account_user_ids(
    pool: &PgPool,
    account_id: i64,
    exclude_group_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if exclude_group_ids.is_empty() {
        sqlx::query_scalar(
            "SELECT u.id FROM public.users u \
             WHERE u.workflow_state <> 'deleted' \
               AND EXISTS ( \
                   SELECT 1 FROM public.user_account_associations uaa \
                   WHERE uaa.user_id = u.id AND uaa.account_id = $1 \
               ) \
             ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id",
        )
        .bind(account_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT u.id FROM public.users u \
             WHERE u.workflow_state <> 'deleted' \
               AND EXISTS ( \
                   SELECT 1 FROM public.user_account_associations uaa \
                   WHERE uaa.user_id = u.id AND uaa.account_id = $1 \
               ) \
               AND NOT EXISTS ( \
                   SELECT 1 FROM public.group_memberships gm \
                   WHERE gm.user_id = u.id AND gm.workflow_state <> 'deleted' AND gm.group_id = ANY($2) \
               ) \
             ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id",
        )
        .bind(account_id)
        .bind(exclude_group_ids)
        .fetch_all(pool)
        .await
    }
}

/// `Course` student scope for `group_categories#users` (`enrollment_type: "student"`, `exclude_groups`).
pub async fn list_course_category_user_ids(
    pool: &PgPool,
    course_id: i64,
    visible_user_ids: Option<&[i64]>,
    section_ids: Option<&[i64]>,
    limit_to_active_only: bool,
    exclude_group_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    let mut wheres = vec![
        "e.course_id = $1".to_string(),
        "e.type = 'StudentEnrollment'".to_string(),
        "u.workflow_state <> 'deleted'".to_string(),
    ];
    if limit_to_active_only {
        wheres.push("e.workflow_state IN ('active', 'invited', 'creation_pending')".to_string());
    } else {
        wheres.push("e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')".to_string());
    }
    let mut next_p = 2;
    if visible_user_ids.is_some() {
        wheres.push(format!("u.id = ANY(${next_p})"));
        next_p += 1;
    }
    if section_ids.is_some() {
        wheres.push(format!("e.course_section_id = ANY(${next_p})"));
        next_p += 1;
    }
    if !exclude_group_ids.is_empty() {
        wheres.push(format!(
            "NOT EXISTS (SELECT 1 FROM public.group_memberships gm \
             WHERE gm.user_id = u.id AND gm.workflow_state <> 'deleted' AND gm.group_id = ANY(${next_p}))"
        ));
    }

    let sql = format!(
        "SELECT u.id FROM public.users u \
         WHERE EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = u.id AND {w}) \
         ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id",
        w = wheres.join(" AND ")
    );
    let mut q = sqlx::query_scalar::<_, i64>(&sql).bind(course_id);
    if let Some(vis) = visible_user_ids {
        q = q.bind(vis);
    }
    if let Some(secs) = section_ids {
        q = q.bind(secs);
    }
    if !exclude_group_ids.is_empty() {
        q = q.bind(exclude_group_ids);
    }
    q.fetch_all(pool).await
}

/// Active group ids for a group category.
pub async fn category_active_group_ids(pool: &PgPool, category_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.groups WHERE group_category_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(category_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Export CSV queries
// ---------------------------------------------------------------------------

pub async fn export_course_students(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<ExportStudentRow>, Error> {
    // `@context.participating_students`: active_by_date StudentEnrollments (note: future course works because
    // `participating_students` uses `enrollments.active` which is `workflow_state = 'active'`!).
    // Wait: let's match `Course#participating_students`:
    // `User.joins(:enrollments).where(enrollments: { course_id:, type: 'StudentEnrollment', workflow_state: 'active' })`
    sqlx::query_as(
        "SELECT u.id, u.sortable_name, \
                MAX(e.sis_pseudonym_id) AS sis_pseudonym_id, \
                ARRAY_AGG(e.course_section_id ORDER BY e.id) AS course_section_ids \
         FROM public.users u \
         INNER JOIN public.enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 AND e.type = 'StudentEnrollment' \
           AND e.workflow_state = 'active' \
           AND u.workflow_state <> 'deleted' \
         GROUP BY u.id, u.sortable_name \
         ORDER BY u.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn export_category_memberships(
    pool: &PgPool,
    category_id: i64,
) -> Result<Vec<ExportGroupMembershipRow>, Error> {
    sqlx::query_as(
        "SELECT gm.user_id, g.name AS group_name, g.sis_source_id AS group_sis_source_id, gm.group_id \
         FROM public.group_memberships gm \
         INNER JOIN public.groups g ON g.id = gm.group_id \
         WHERE g.group_category_id = $1 AND g.workflow_state <> 'deleted' \
           AND gm.workflow_state <> 'deleted' \
         ORDER BY gm.id ASC",
    )
    .bind(category_id)
    .fetch_all(pool)
    .await
}

pub async fn export_course_tag_memberships(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<ExportTagMembershipRow>, Error> {
    sqlx::query_as(
        "SELECT gm.user_id, g.name AS group_name, g.sis_source_id AS group_sis_source_id, \
                g.id AS group_id, gc.name AS category_name, \
                gc.sis_source_id AS category_sis_source_id, gc.id AS category_id \
         FROM public.group_memberships gm \
         INNER JOIN public.groups g ON g.id = gm.group_id \
         INNER JOIN public.group_categories gc ON gc.id = g.group_category_id \
         WHERE g.context_type = 'Course' AND g.context_id = $1 AND g.non_collaborative = true \
           AND gm.workflow_state <> 'deleted' \
         ORDER BY gm.id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn course_section_names(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, String)>, Error> {
    sqlx::query_as("SELECT id, name FROM public.course_sections WHERE course_id = $1")
        .bind(course_id)
        .fetch_all(pool)
        .await
}

// ---------------------------------------------------------------------------
// Collaborations & Collaborators
// ---------------------------------------------------------------------------

pub async fn any_collaboration_plugin_or_tool(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    account_chain: &[i64],
) -> Result<bool, Error> {
    let plugin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.plugin_settings \
         WHERE name IN ('etherpad', 'google_drive') AND (disabled IS NULL OR disabled = false))",
    )
    .fetch_one(pool)
    .await?;
    if plugin {
        return Ok(true);
    }
    let tool: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.context_external_tools t \
         INNER JOIN public.context_external_tool_placements p ON p.context_external_tool_id = t.id \
         WHERE p.placement_type = 'collaboration' AND t.workflow_state <> 'deleted' \
           AND ((t.context_type = $1 AND t.context_id = $2) \
             OR (t.context_type = 'Account' AND t.context_id = ANY($3))))",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(account_chain)
    .fetch_one(pool)
    .await?;
    Ok(tool)
}

pub async fn find_collaboration(pool: &PgPool, id: i64) -> Result<Option<CollaborationRow>, Error> {
    sqlx::query_as(
        "SELECT c.id, c.collaboration_type, c.document_id, c.user_id, c.context_id, c.context_type, \
                c.url, c.uuid, c.data, c.created_at, c.updated_at, c.description, c.title, \
                c.workflow_state, c.type AS kind, c.root_account_id, u.name AS user_name \
         FROM public.collaborations c \
         LEFT JOIN public.users u ON u.id = c.user_id \
         WHERE c.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn list_external_tool_collaborations(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    viewer_id: Option<i64>,
    can_manage_content: bool,
) -> Result<Vec<CollaborationRow>, Error> {
    if can_manage_content {
        sqlx::query_as(
            "SELECT c.id, c.collaboration_type, c.document_id, c.user_id, c.context_id, c.context_type, \
                    c.url, c.uuid, c.data, c.created_at, c.updated_at, c.description, c.title, \
                    c.workflow_state, c.type AS kind, c.root_account_id, u.name AS user_name \
             FROM public.collaborations c \
             LEFT JOIN public.users u ON u.id = c.user_id \
             WHERE c.context_type = $1 AND c.context_id = $2 \
               AND c.workflow_state <> 'deleted' AND c.type = 'ExternalToolCollaboration' \
             ORDER BY c.title, c.created_at",
        )
        .bind(context_type)
        .bind(context_id)
        .fetch_all(pool)
        .await
    } else {
        let Some(uid) = viewer_id else {
            return Ok(vec![]);
        };
        if context_type == "Course" {
            sqlx::query_as(
                "SELECT c.id, c.collaboration_type, c.document_id, c.user_id, c.context_id, c.context_type, \
                        c.url, c.uuid, c.data, c.created_at, c.updated_at, c.description, c.title, \
                        c.workflow_state, c.type AS kind, c.root_account_id, u.name AS user_name \
                 FROM public.collaborations c \
                 LEFT JOIN public.users u ON u.id = c.user_id \
                 WHERE c.context_type = 'Course' AND c.context_id = $1 \
                   AND c.workflow_state <> 'deleted' AND c.type = 'ExternalToolCollaboration' \
                   AND (c.user_id = $2 \
                     OR EXISTS (SELECT 1 FROM public.collaborators col WHERE col.collaboration_id = c.id AND col.user_id = $2) \
                     OR EXISTS ( \
                         SELECT 1 FROM public.collaborators col \
                         INNER JOIN public.groups g ON g.id = col.group_id \
                         INNER JOIN public.group_memberships gm ON gm.group_id = g.id \
                         WHERE col.collaboration_id = c.id \
                           AND g.context_type = 'Course' AND g.context_id = $1 AND g.non_collaborative = false \
                           AND gm.user_id = $2 AND gm.workflow_state <> 'deleted' \
                     )) \
                 ORDER BY c.title, c.created_at",
            )
            .bind(context_id)
            .bind(uid)
            .fetch_all(pool)
            .await
        } else {
            sqlx::query_as(
                "SELECT c.id, c.collaboration_type, c.document_id, c.user_id, c.context_id, c.context_type, \
                        c.url, c.uuid, c.data, c.created_at, c.updated_at, c.description, c.title, \
                        c.workflow_state, c.type AS kind, c.root_account_id, u.name AS user_name \
                 FROM public.collaborations c \
                 LEFT JOIN public.users u ON u.id = c.user_id \
                 WHERE c.context_type = $1 AND c.context_id = $2 \
                   AND c.workflow_state <> 'deleted' AND c.type = 'ExternalToolCollaboration' \
                   AND (c.user_id = $3 \
                     OR EXISTS (SELECT 1 FROM public.collaborators col WHERE col.collaboration_id = c.id AND col.user_id = $3)) \
                 ORDER BY c.title, c.created_at",
            )
            .bind(context_type)
            .bind(context_id)
            .bind(uid)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn user_is_collaborator(
    pool: &PgPool,
    collaboration_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM public.collaborators col \
            WHERE col.collaboration_id = $1 AND col.user_id = $2 \
            UNION ALL \
            SELECT 1 FROM public.collaborators col \
            INNER JOIN public.group_memberships gm ON col.group_id = gm.group_id \
              AND gm.workflow_state <> 'deleted' \
            WHERE col.collaboration_id = $1 AND col.group_id IS NOT NULL AND gm.user_id = $2 \
         )",
    )
    .bind(collaboration_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn list_collaborators(
    pool: &PgPool,
    collaboration_id: i64,
) -> Result<Vec<CollaboratorRow>, Error> {
    sqlx::query_as(
        "SELECT col.id, col.user_id, col.group_id, col.collaboration_id, \
                u.sortable_name AS user_sortable_name, u.avatar_image_url, \
                g.lti_context_id AS group_lti_context_id, g.name AS group_name \
         FROM public.collaborators col \
         LEFT JOIN public.users u ON u.id = col.user_id \
         LEFT JOIN public.groups g ON g.id = col.group_id \
         WHERE col.collaboration_id = $1 \
         ORDER BY col.id ASC",
    )
    .bind(collaboration_id)
    .fetch_all(pool)
    .await
}

pub async fn group_potential_collaborator_user_ids(
    pool: &PgPool,
    group_id: i64,
    course_id: Option<i64>,
) -> Result<Vec<i64>, Error> {
    if let Some(cid) = course_id {
        // `participating_users_in_context + context.participating_admins`
        // ordered by `sortable_name` (Note: `scope.order(:sortable_name)` is raw SQL `ORDER BY sortable_name`)
        sqlx::query_scalar(
            "SELECT u.id FROM public.users u \
             WHERE u.workflow_state <> 'deleted' AND ( \
                 (EXISTS (SELECT 1 FROM public.group_memberships gm WHERE gm.group_id = $1 AND gm.user_id = u.id AND gm.workflow_state = 'accepted') \
                  AND EXISTS (SELECT 1 FROM public.enrollments e LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
                              WHERE e.course_id = $2 AND e.user_id = u.id \
                                AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
                                AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited', 'creation_pending'))) \
                 OR EXISTS (SELECT 1 FROM public.enrollments e WHERE e.course_id = $2 AND e.user_id = u.id \
                            AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
                            AND e.workflow_state = 'active') \
             ) \
             ORDER BY u.sortable_name, u.id",
        )
        .bind(group_id)
        .bind(cid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT u.id FROM public.users u \
             INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
             WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' AND u.workflow_state <> 'deleted' \
             ORDER BY u.sortable_name, u.id",
        )
        .bind(group_id)
        .fetch_all(pool)
        .await
    }
}

// ---------------------------------------------------------------------------
// WebConferences
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct PluginSettingRow {
    pub name: String,
    pub settings: Option<String>,
    pub disabled: Option<bool>,
}

/// `Canvas::Plugin.all_for_tag(:web_conferencing).select(&:enabled?)`: only
/// wimba and big_blue_button carry that tag, and `enabled?` needs a row with
/// settings whose encrypted value decrypts (`valid_settings?`).
pub async fn enabled_conference_plugins(pool: &PgPool, keys: &[String]) -> Result<Vec<PluginSettingRow>, Error> {
    let rows: Vec<PluginSettingRow> = sqlx::query_as(
        "SELECT name, settings, disabled FROM public.plugin_settings \
         WHERE name IN ('wimba', 'big_blue_button') \
           AND (disabled IS NULL OR disabled = false)",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().filter(|r| plugin_secret(r, keys).is_some()).collect())
}

/// `PluginSetting#initialize_plugin_setting` for a plugin row: `None` when
/// `valid_settings?` is false (no settings, or the encrypted value doesn't
/// decrypt), else the decrypted `<key>_dec` (`Some(None)` when unset).
pub fn plugin_secret(row: &PluginSettingRow, keys: &[String]) -> Option<Option<String>> {
    use canvas_core::yaml::{self, RubyValue};
    let raw = row.settings.as_deref()?;
    let key = if row.name == "wimba" { "password" } else { "secret" };
    let entries = match yaml::decode(raw).map(RubyValue::from) {
        Ok(RubyValue::Hash(e) | RubyValue::HashWithIndifferentAccess(e)) => e,
        Ok(RubyValue::Nil) => return None,
        _ => return Some(None),
    };
    let get = |name: String| {
        entries.iter().find_map(|(k, v)| match (k, v) {
            (RubyValue::Symbol(k), RubyValue::Str(v)) if *k == name => Some(v.clone()),
            _ => None,
        })
    };
    let Some(enc) = get(format!("{key}_enc")) else { return Some(None) };
    let salt = get(format!("{key}_salt"))?;
    canvas_core::security::decrypt_password(&enc, &salt, "instructure_plugin_setting", keys).map(Some)
}

pub async fn list_context_conferences(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    conference_types: &[String],
    participant_user_id: Option<i64>,
) -> Result<Vec<WebConferenceRow>, Error> {
    if conference_types.is_empty() {
        return Ok(vec![]);
    }
    if let Some(uid) = participant_user_id {
        sqlx::query_as(
            "SELECT wc.id, wc.title, wc.conference_type, wc.conference_key, wc.context_id, wc.context_type, \
                    wc.user_id, wc.started_at, wc.description, wc.duration, wc.created_at, wc.updated_at, \
                    wc.ended_at, wc.start_at, wc.end_at, wc.type AS kind, wc.settings, wc.root_account_id \
             FROM web_conferences wc \
             INNER JOIN web_conference_participants wcp ON wcp.web_conference_id = wc.id \
             WHERE wc.context_type = $1 AND wc.context_id = $2 \
               AND wc.conference_type = ANY($3) AND wcp.user_id = $4 \
             ORDER BY wc.created_at DESC, wc.id DESC",
        )
        .bind(context_type)
        .bind(context_id)
        .bind(conference_types)
        .bind(uid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT wc.id, wc.title, wc.conference_type, wc.conference_key, wc.context_id, wc.context_type, \
                    wc.user_id, wc.started_at, wc.description, wc.duration, wc.created_at, wc.updated_at, \
                    wc.ended_at, wc.start_at, wc.end_at, wc.type AS kind, wc.settings, wc.root_account_id \
             FROM web_conferences wc \
             WHERE wc.context_type = $1 AND wc.context_id = $2 \
               AND wc.conference_type = ANY($3) \
             ORDER BY wc.created_at DESC, wc.id DESC",
        )
        .bind(context_type)
        .bind(context_id)
        .bind(conference_types)
        .fetch_all(pool)
        .await
    }
}

pub async fn list_user_conferences(
    pool: &PgPool,
    user_id: i64,
    active_conference_types: &[String],
    live_only: bool,
    now: NaiveDateTime,
) -> Result<Vec<WebConferenceRow>, Error> {
    if active_conference_types.is_empty() {
        return Ok(vec![]);
    }
    let live_clause = if live_only {
        "AND wc.started_at BETWEEN ($3 - interval '1 day') AND $3 \
         AND (wc.ended_at IS NULL OR wc.ended_at > $3)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT wc.id, wc.title, wc.conference_type, wc.conference_key, wc.context_id, wc.context_type, \
                wc.user_id, wc.started_at, wc.description, wc.duration, wc.created_at, wc.updated_at, \
                wc.ended_at, wc.start_at, wc.end_at, wc.type AS kind, wc.settings, wc.root_account_id \
         FROM public.web_conferences wc \
         WHERE wc.conference_type = ANY($2) {live_clause} \
           AND EXISTS (SELECT 1 FROM public.web_conference_participants wcp \
                       WHERE wcp.web_conference_id = wc.id AND wcp.user_id = $1) \
           AND ( \
               (wc.context_type = 'Course' AND EXISTS ( \
                   SELECT 1 FROM public.enrollments e \
                   WHERE e.user_id = $1 AND e.course_id = wc.context_id AND e.workflow_state = 'active' \
               )) \
               OR (wc.context_type = 'Group' AND EXISTS ( \
                   SELECT 1 FROM public.group_memberships gm \
                   INNER JOIN public.groups g ON g.id = gm.group_id \
                   WHERE gm.user_id = $1 AND gm.group_id = wc.context_id \
                     AND gm.workflow_state <> 'deleted' \
                     AND g.workflow_state <> 'deleted' AND g.non_collaborative = false \
               )) \
           ) \
         ORDER BY wc.created_at DESC, wc.id DESC"
    );
    let mut q = sqlx::query_as::<_, WebConferenceRow>(&sql)
        .bind(user_id)
        .bind(active_conference_types);
    if live_only {
        q = q.bind(now);
    }
    q.fetch_all(pool).await
}

/// Rails plucks `user_ids`/`invitees_ids` with no ORDER BY: heap order.
pub async fn list_conference_participants(
    pool: &PgPool,
    conference_ids: &[i64],
) -> Result<Vec<WebConferenceParticipantRow>, Error> {
    if conference_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT web_conference_id, user_id, participation_type \
         FROM public.web_conference_participants \
         WHERE web_conference_id = ANY($1) \
         ORDER BY ctid",
    )
    .bind(conference_ids)
    .fetch_all(pool)
    .await
}

pub async fn count_shards(pool: &PgPool) -> Result<i64, Error> {
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM public.switchman_shards")
        .fetch_one(pool)
        .await
}

/// `AssetUserAccess.log` upsert for Course/Group views (`log_api_asset_access`).
#[allow(clippy::too_many_arguments)]
// write-safety: deferred until Rust answers (`asset_access::after_answer`)
pub async fn log_asset_access(
    pool: &PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    asset_code: &str,
    asset_category: &str,
    asset_group_code: &str,
    display_name: Option<&str>,
    membership_type: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let pool = pool.clone();
    let context_type = context_type.to_owned();
    let asset_code = asset_code.to_owned();
    let asset_category = asset_category.to_owned();
    let asset_group_code = asset_group_code.to_owned();
    let display_name = display_name.map(str::to_owned);
    let membership_type = membership_type.map(str::to_owned);
    crate::asset_access::after_answer(async move {
        let pool = &pool;
        let context_type = context_type.as_str();
        let asset_code = asset_code.as_str();
        let asset_category = asset_category.as_str();
        let asset_group_code = asset_group_code.as_str();
        let display_name = display_name.as_deref();
        let membership_type = membership_type.as_deref();
        let existing: Option<(i64, Option<f64>)> = sqlx::query_as(
            "SELECT id, view_score FROM public.asset_user_accesses \
             WHERE user_id = $1 AND context_id = $2 AND context_type = $3 AND asset_code = $4 \
             ORDER BY id ASC LIMIT 1",
        )
        .bind(user_id)
        .bind(context_id)
        .bind(context_type)
        .bind(asset_code)
        .fetch_optional(pool)
        .await?;

        if let Some((id, view_score)) = existing {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query(
                "UPDATE asset_user_accesses \
                 SET view_score = $2, last_access = $3, updated_at = $3, \
                     membership_type = COALESCE(membership_type, $4) \
                 WHERE id = $1",
            )
            .bind(id)
            .bind(view_score.unwrap_or(0.0) + 1.0)
            .bind(now)
            .bind(membership_type)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|_| crate::asset_access::record(id, false))
        } else {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __r = sqlx::query_scalar::<_, i64>(
                "INSERT INTO asset_user_accesses \
                 (asset_code, asset_group_code, user_id, context_id, context_type, \
                  last_access, created_at, updated_at, asset_category, view_score, \
                  action_level, display_name, membership_type, root_account_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $6, $6, $7, 1.0, 'view', $8, $9, $10) RETURNING id",
            )
            .bind(asset_code)
            .bind(asset_group_code)
            .bind(scope.stored(user_id)?)
            .bind(scope.stored(context_id)?)
            .bind(context_type)
            .bind(now)
            .bind(asset_category)
            .bind(crate::asset_access::display_name(asset_code, display_name))
            .bind(membership_type)
            .bind(scope.stored(root_account_id)?)
            .fetch_one(&mut *scope.tx)
            .await?; scope.tx.commit().await?; Ok(__r) }
            .map(|id| crate::asset_access::record(id, false))
        }
    })
    .await
}

pub async fn user_course_membership_type(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<String>, Error> {
    sqlx::query_scalar(
        "SELECT type FROM public.enrollments \
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY CASE workflow_state WHEN 'active' THEN 0 WHEN 'invited' THEN 1 \
                  WHEN 'creation_pending' THEN 2 ELSE 3 END, id ASC \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_has_group_membership(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.group_memberships \
         WHERE group_id = $1 AND user_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Filter an already-scoped, ordered list of user IDs using `UserSearch.for_user_in_context` rules,
/// preserving the original `candidate_ids` order.
pub async fn filter_user_ids_by_search(
    pool: &PgPool,
    candidate_ids: &[i64],
    root_account_id: i64,
    search_term: &str,
    include_login: bool,
    include_email: bool,
    include_sis: bool,
) -> Result<Vec<i64>, Error> {
    if candidate_ids.is_empty() {
        return Ok(vec![]);
    }
    let escaped = search_term
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("%{escaped}%");
    let id_match: Option<i64> = if !search_term.is_empty()
        && search_term.bytes().all(|b| b.is_ascii_digit())
    {
        search_term.parse::<i64>().ok().filter(|&id| id > 0)
    } else {
        None
    };

    let matched: Vec<i64> = sqlx::query_scalar(
        "SELECT u.id FROM public.users u \
         WHERE u.id = ANY($1) AND ( \
             lower(COALESCE(u.name, u.short_name, '')) LIKE lower($2) \
             OR ($3::bigint IS NOT NULL AND u.id = $3) \
             OR ($4 AND EXISTS ( \
                 SELECT 1 FROM public.pseudonyms p \
                 WHERE p.user_id = u.id AND p.account_id = $7 \
                   AND p.workflow_state = 'active' \
                   AND lower(p.unique_id) LIKE lower($2) \
             )) \
             OR ($5 AND EXISTS ( \
                 SELECT 1 FROM public.communication_channels cc \
                 WHERE cc.user_id = u.id \
                   AND cc.workflow_state IN ('active', 'unconfirmed') \
                   AND cc.path_type = 'email' \
                   AND lower(cc.path) LIKE lower($2) \
             )) \
             OR ($6 AND EXISTS ( \
                 SELECT 1 FROM public.pseudonyms p \
                 WHERE p.user_id = u.id AND p.account_id = $7 \
                   AND p.workflow_state IN ('active', 'suspended') \
                   AND (lower(p.sis_user_id) LIKE lower($2) \
                        OR lower(p.integration_id) LIKE lower($2)) \
             )) \
         )",
    )
    .bind(candidate_ids)
    .bind(&pattern)
    .bind(id_match)
    .bind(include_login)
    .bind(include_email)
    .bind(include_sis)
    .bind(root_account_id)
    .fetch_all(pool)
    .await?;

    let set: std::collections::HashSet<i64> = matched.into_iter().collect();
    Ok(candidate_ids
        .iter()
        .copied()
        .filter(|id| set.contains(id))
        .collect())
}

pub async fn set_progress_completion(
    conn: &mut PgConnection,
    id: i64,
    completion: f64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE progresses SET completion = $2, updated_at = $3 WHERE id = $1")
        .bind(id)
        .bind(completion)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

#[derive(Clone, Debug, FromRow)]
pub struct CollabHtmlRow {
    pub id: i64,
    pub collaboration_type: String,
    pub user_id: Option<i64>,
    pub title: String,
    pub description: Option<String>,
    pub created_at: NaiveDateTime,
    pub kind: Option<String>,
    pub data: Option<String>,
    pub resource_link_lookup_uuid: Option<String>,
    pub user_short_name: Option<String>,
    pub user_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SimpleUserRow {
    pub id: i64,
    pub sortable_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct SimpleNamedRow {
    pub id: i64,
    pub name: Option<String>,
}

pub async fn enabled_collab_plugins(pool: &PgPool) -> Result<Vec<PluginSettingRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, settings, disabled FROM public.plugin_settings \
         WHERE name IN ('etherpad', 'google_drive') AND (disabled IS NULL OR disabled = false)",
    )
    .fetch_all(pool)
    .await
}

pub async fn list_context_collaborations_html(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<CollabHtmlRow>, Error> {
    sqlx::query_as(
        "SELECT c.id, COALESCE(c.collaboration_type, '') AS collaboration_type, c.user_id, c.title, c.description, c.created_at, \
                c.type AS kind, c.data, c.resource_link_lookup_uuid::text AS resource_link_lookup_uuid, \
                u.short_name AS user_short_name, u.name AS user_name \
         FROM public.collaborations c \
         LEFT JOIN public.users u ON u.id = c.user_id \
         WHERE c.context_type = $1 AND c.context_id = $2 AND c.workflow_state <> 'deleted' \
         ORDER BY c.title, c.created_at",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

pub async fn user_member_collab_ids(
    pool: &PgPool,
    collab_ids: &[i64],
    user_id: i64,
) -> Result<Vec<i64>, Error> {
    if collab_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT col.collaboration_id FROM public.collaborators col \
         WHERE col.collaboration_id = ANY($1) AND ( \
             col.user_id = $2 \
             OR EXISTS ( \
                 SELECT 1 FROM public.group_memberships gm \
                 WHERE gm.group_id = col.group_id AND gm.user_id = $2 \
                   AND gm.workflow_state <> 'deleted' \
             ) \
         )",
    )
    .bind(collab_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_has_google_drive_service(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.user_services \
         WHERE user_id = $1 AND service = 'google_drive' \
           AND workflow_state <> 'deleted' AND token IS NOT NULL AND token <> '')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn find_course_conference_owner(
    pool: &PgPool,
    course_id: i64,
    conf_id: i64,
) -> Result<Option<(i64, i64)>, Error> {
    sqlx::query_as(
        "SELECT id, user_id FROM public.web_conferences \
         WHERE context_type = 'Course' AND context_id = $1 AND id = $2",
    )
    .bind(course_id)
    .bind(conf_id)
    .fetch_optional(pool)
    .await
}

pub async fn is_conference_participant(
    pool: &PgPool,
    conf_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.web_conference_participants \
         WHERE web_conference_id = $1 AND user_id = $2)",
    )
    .bind(conf_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn active_calendar_conference_ids(
    pool: &PgPool,
    conf_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if conf_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT web_conference_id FROM ( \
             SELECT DISTINCT ON (web_conference_id) web_conference_id, workflow_state \
             FROM public.calendar_events \
             WHERE web_conference_id = ANY($1) \
             ORDER BY web_conference_id, updated_at DESC \
         ) sub WHERE sub.workflow_state <> 'deleted'",
    )
    .bind(conf_ids)
    .fetch_all(pool)
    .await
}

/// `current_enrollments.not_fake.active_by_date` users but the viewer.
pub async fn conference_course_users(
    pool: &PgPool,
    course_id: i64,
    exclude_user_id: i64,
) -> Result<Vec<SimpleUserRow>, Error> {
    sqlx::query_as(
        "SELECT u.id, u.sortable_name FROM public.users u \
         WHERE u.id IN ( \
             SELECT e.user_id FROM public.enrollments e \
             JOIN public.enrollment_states es ON es.enrollment_id = e.id \
             WHERE e.course_id = $1 AND e.type <> 'StudentViewEnrollment' \
               AND e.user_id <> $2 \
               AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
               AND es.state = 'active' \
         ) \
         ORDER BY u.sortable_name COLLATE \"und-x-icu\", u.id",
    )
    .bind(course_id)
    .bind(exclude_user_id)
    .fetch_all(pool)
    .await
}

pub async fn conference_course_sections(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SimpleNamedRow>, Error> {
    sqlx::query_as(
        "SELECT id, name FROM public.course_sections \
         WHERE course_id = $1 AND workflow_state <> 'deleted' \
         ORDER BY ctid",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn conference_course_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<SimpleNamedRow>, Error> {
    sqlx::query_as(
        "SELECT id, name FROM public.groups \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND workflow_state <> 'deleted' AND non_collaborative = false",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn conference_section_user_ids(
    pool: &PgPool,
    course_id: i64,
    section_id: i64,
) -> Result<Vec<i64>, Error> {
    use sqlx::Row;
    // `section.participants`: participating students, then admins, each
    // Rails' own `SELECT users.*` join with no ORDER BY, so the rows come
    // back in the same plan order.
    let mut ids = Vec::new();
    for types in ["'StudentEnrollment', 'StudentViewEnrollment'", "'TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment'"] {
        let section = if types.starts_with("'Student") {
            "enrollments.course_section_id = $2"
        } else {
            "(enrollments.course_section_id = $2 OR NOT COALESCE(enrollments.limit_privileges_to_course_section, FALSE))"
        };
        let rows = sqlx::query(&format!(
            "SELECT users.* FROM public.users INNER JOIN public.enrollments ON users.id = enrollments.user_id \
             WHERE enrollments.course_id = $1 AND (enrollments.workflow_state<>'deleted') \
               AND enrollments.type IN ({types}) AND enrollments.workflow_state = 'active' AND {section}"
        ))
        .bind(course_id)
        .bind(section_id)
        .fetch_all(pool)
        .await?;
        for row in rows {
            ids.push(row.try_get::<i64, _>("id")?);
        }
    }
    Ok(ids)
}

pub async fn conference_course_group_user_ids(
    pool: &PgPool,
    group_id: i64,
    course_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT gm.user_id FROM public.group_memberships gm \
         INNER JOIN public.users u ON u.id = gm.user_id \
         INNER JOIN public.enrollments e ON e.user_id = gm.user_id AND e.course_id = $2 \
         LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
           AND u.workflow_state <> 'deleted' \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited', 'creation_pending') \
         ORDER BY gm.user_id",
    )
    .bind(group_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn conference_group_users(
    pool: &PgPool,
    group_id: i64,
    course_id: Option<i64>,
    exclude_user_id: i64,
) -> Result<Vec<SimpleUserRow>, Error> {
    if let Some(cid) = course_id {
        sqlx::query_as(
            "SELECT id, sortable_name FROM ( \
                 SELECT DISTINCT u.id, u.sortable_name FROM public.users u \
                 INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
                 INNER JOIN public.enrollments e ON e.user_id = u.id AND e.course_id = $2 \
                 LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
                 WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
                   AND u.workflow_state <> 'deleted' AND u.id <> $3 \
                   AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
                   AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited', 'creation_pending') \
             ) sub \
             ORDER BY sub.sortable_name COLLATE \"und-x-icu\", sub.id",
        )
        .bind(group_id)
        .bind(cid)
        .bind(exclude_user_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, sortable_name FROM ( \
                 SELECT DISTINCT u.id, u.sortable_name FROM public.users u \
                 INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
                 WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
                   AND u.workflow_state <> 'deleted' AND u.id <> $2 \
             ) sub \
             ORDER BY sub.sortable_name COLLATE \"und-x-icu\", sub.id",
        )
        .bind(group_id)
        .bind(exclude_user_id)
        .fetch_all(pool)
        .await
    }
}

/// Group row with `migration_id` and category name for `GroupsController#show` `ENV.group`.
#[derive(Clone, Debug, FromRow)]
pub struct GroupShowRow {
    pub id: i64,
    pub name: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub context_id: i64,
    pub context_type: String,
    pub max_membership: Option<i32>,
    pub is_public: Option<bool>,
    pub account_id: i64,
    pub wiki_id: Option<i64>,
    pub deleted_at: Option<NaiveDateTime>,
    pub join_level: Option<String>,
    pub default_view: Option<String>,
    pub migration_id: Option<String>,
    pub storage_quota: Option<i64>,
    pub uuid: String,
    pub root_account_id: i64,
    pub sis_source_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub stuck_sis_fields: Option<String>,
    pub group_category_id: Option<i64>,
    pub description: Option<String>,
    pub avatar_attachment_id: Option<i64>,
    pub leader_id: Option<i64>,
    pub lti_context_id: Option<String>,
    pub non_collaborative: bool,
    pub group_category_name: Option<String>,
}

pub async fn find_group_for_show(pool: &PgPool, id: i64) -> Result<Option<GroupShowRow>, Error> {
    sqlx::query_as(
        "SELECT g.id, g.name, g.workflow_state, g.created_at, g.updated_at, g.context_id, \
                g.context_type, g.max_membership, g.is_public, g.account_id, g.wiki_id, \
                g.deleted_at, g.join_level, g.default_view, g.migration_id, g.storage_quota, \
                g.uuid, g.root_account_id, g.sis_source_id, g.sis_batch_id, g.stuck_sis_fields, \
                g.group_category_id, g.description, g.avatar_attachment_id, g.leader_id, \
                g.lti_context_id, g.non_collaborative, gc.name AS group_category_name \
         FROM public.groups g \
         LEFT JOIN public.group_categories gc ON gc.id = g.group_category_id \
         WHERE g.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn group_has_active_or_scheduled_conferences(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM public.web_conferences wc \
             INNER JOIN public.web_conference_participants wcp ON wcp.web_conference_id = wc.id \
             WHERE wc.context_type = 'Group' AND wc.context_id = $1 \
               AND wc.ended_at IS NULL \
               AND (wc.started_at IS NOT NULL OR wc.start_at IS NOT NULL) \
               AND wcp.user_id = $2 \
         )",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn group_has_stream_items(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM public.stream_item_instances \
             WHERE user_id = $1 AND context_type = 'Group' AND context_id = $2 AND NOT hidden \
         )",
    )
    .bind(user_id)
    .bind(group_id)
    .fetch_one(pool)
    .await
}

pub async fn group_has_upcoming_events(
    pool: &PgPool,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Error> {
    let code = format!("group_{group_id}");
    let week = now + chrono::Duration::days(7);
    sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM public.calendar_events \
             WHERE context_code = $1 AND workflow_state = 'active' \
               AND (start_at >= $2 OR end_at >= $2) \
               AND (start_at <= $3 OR end_at <= $3) \
         )",
    )
    .bind(code)
    .bind(now)
    .bind(week)
    .fetch_one(pool)
    .await
}

pub async fn user_has_active_and_future_enrollments(
    pool: &PgPool,
    user_id: i64,
) -> Result<(bool, bool), Error> {
    sqlx::query_as(
        "SELECT \
           EXISTS ( \
             SELECT 1 FROM public.enrollments e \
             INNER JOIN public.courses c ON c.id = e.course_id \
             LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
             WHERE e.user_id = $1 AND e.workflow_state = 'active' \
               AND c.workflow_state = 'available' \
               AND COALESCE(es.state, 'active') = 'active' \
           ) AS has_active, \
           EXISTS ( \
             SELECT 1 FROM public.enrollments e \
             INNER JOIN public.courses c ON c.id = e.course_id \
             WHERE e.user_id = $1 AND e.workflow_state IN ('active', 'invited') \
               AND c.workflow_state IN ('created', 'claimed', 'available') \
           ) AS has_future",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn find_group_conference_owner(
    pool: &PgPool,
    group_id: i64,
    conf_id: i64,
) -> Result<Option<(i64, Option<i64>)>, Error> {
    sqlx::query_as(
        "SELECT id, user_id FROM public.web_conferences \
         WHERE id = $1 AND context_type = 'Group' AND context_id = $2",
    )
    .bind(conf_id)
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

/// User row for `context/roster.html.erb` (Group roster).
#[derive(Clone, Debug, FromRow)]
pub struct GroupRosterUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub pronouns: Option<String>,
    pub email: Option<String>,
}

pub async fn group_roster_members(
    pool: &PgPool,
    group_id: i64,
    course_id_filter: Option<i64>,
) -> Result<Vec<GroupRosterUserRow>, Error> {
    if let Some(cid) = course_id_filter {
        sqlx::query_as(
            "SELECT id, name, short_name, sortable_name, pronouns, email FROM ( \
                 SELECT DISTINCT u.id, u.name, u.short_name, u.sortable_name, u.pronouns, \
                        (SELECT cc.path FROM public.communication_channels cc \
                         WHERE cc.user_id = u.id AND cc.path_type = 'email' \
                           AND cc.workflow_state <> 'deleted' \
                         ORDER BY cc.position ASC, cc.id ASC LIMIT 1) AS email \
                 FROM public.users u \
                 INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
                 INNER JOIN public.enrollments e ON e.user_id = u.id AND e.course_id = $2 \
                 LEFT JOIN public.enrollment_states es ON es.enrollment_id = e.id \
                 WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
                   AND u.workflow_state <> 'deleted' \
                   AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
                   AND COALESCE(es.state, e.workflow_state) IN ('active', 'invited', 'creation_pending') \
             ) sub \
             ORDER BY sub.sortable_name COLLATE \"und-x-icu\", sub.id",
        )
        .bind(group_id)
        .bind(cid)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, name, short_name, sortable_name, pronouns, email FROM ( \
                 SELECT DISTINCT u.id, u.name, u.short_name, u.sortable_name, u.pronouns, \
                        (SELECT cc.path FROM public.communication_channels cc \
                         WHERE cc.user_id = u.id AND cc.path_type = 'email' \
                           AND cc.workflow_state <> 'deleted' \
                         ORDER BY cc.position ASC, cc.id ASC LIMIT 1) AS email \
                 FROM public.users u \
                 INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
                 WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
                   AND u.workflow_state <> 'deleted' \
             ) sub \
             ORDER BY sub.sortable_name COLLATE \"und-x-icu\", sub.id",
        )
        .bind(group_id)
        .fetch_all(pool)
        .await
    }
}

pub async fn course_participating_instructors(
    pool: &PgPool,
    course_id: i64,
    sections: Option<&[i64]>,
    admin: bool,
) -> Result<Vec<GroupRosterUserRow>, Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, pronouns, email FROM ( \
             SELECT DISTINCT u.id, u.name, u.short_name, u.sortable_name, u.pronouns, \
                    (SELECT cc.path FROM public.communication_channels cc \
                     WHERE cc.user_id = u.id AND cc.path_type = 'email' \
                       AND cc.workflow_state <> 'deleted' \
                     ORDER BY cc.position ASC, cc.id ASC LIMIT 1) AS email \
             FROM public.users u \
             INNER JOIN public.enrollments e ON e.user_id = u.id \
             WHERE e.course_id = $1 \
               AND ($2::bigint[] IS NULL OR EXISTS ( \
                   SELECT 1 FROM public.enrollments v WHERE v.course_id = e.course_id \
                   AND v.user_id = u.id AND v.course_section_id = ANY($2) \
                   AND v.workflow_state IN ('active', 'invited', 'creation_pending') \
                   AND ($3 OR v.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment')) \
               )) \
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment') \
               AND e.workflow_state = 'active' \
               AND u.workflow_state <> 'deleted' \
         ) sub \
         ORDER BY sub.sortable_name COLLATE \"und-x-icu\", sub.id",
    )
    .bind(course_id)
    .bind(sections)
    .bind(admin)
    .fetch_all(pool)
    .await
}

pub async fn user_has_section_restricted_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM public.enrollments \
             WHERE course_id = $1 AND user_id = $2 \
               AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
               AND limit_privileges_to_course_section = true \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Collaboration web writes (`CollaborationsController#destroy`)
// ---------------------------------------------------------------------------

/// Every `collaborations` column `Collaboration#as_json` emits (all but `uuid`, `type`),
/// plus the STI `type` and `uuid` the write needs.
#[derive(Clone, Debug, FromRow)]
pub struct CollaborationFullRow {
    pub id: i64,
    pub collaboration_type: Option<String>,
    pub document_id: Option<String>,
    pub user_id: Option<i64>,
    pub context_id: i64,
    pub context_type: String,
    pub url: Option<String>,
    pub uuid: Option<String>,
    pub data: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub description: Option<String>,
    pub title: String,
    pub workflow_state: String,
    pub deleted_at: Option<NaiveDateTime>,
    pub context_code: Option<String>,
    pub kind: Option<String>,
    pub resource_link_lookup_uuid: Option<String>,
    pub root_account_id: i64,
}

/// `@context.collaborations.find(id)` (any workflow_state).
pub async fn find_context_collaboration(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<CollaborationFullRow>, Error> {
    sqlx::query_as(
        "SELECT id, collaboration_type, document_id, user_id, context_id, context_type, url, uuid, \
                data, created_at, updated_at, description, title, workflow_state, deleted_at, \
                context_code, type AS kind, resource_link_lookup_uuid::text AS resource_link_lookup_uuid, \
                root_account_id \
         FROM public.collaborations \
         WHERE id = $1 AND context_type = $2 AND context_id = $3",
    )
    .bind(id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// Whether the author already has a `collaborators` row (`include_author_as_collaborator`).
pub async fn collaboration_has_author_row(pool: &PgPool, collab_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.collaborators WHERE collaboration_id = $1 AND user_id = $2)",
    )
    .bind(collab_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether the user has a `StudentViewEnrollment` (a candidate for `User#fake_student?`).
pub async fn user_has_student_view_enrollment(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE user_id = $1 AND type = 'StudentViewEnrollment')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `Collaboration#destroy` (soft delete with `save!`): sets `deleted`, then the after_save
/// hooks: `clear_stream_items_on_destroy` (`StreamItem.delete_all_for`, inline outside
/// production) and `touch_context`.
pub async fn soft_delete_collaboration(
    pool: &PgPool,
    collab_id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
    uuid: &str,
    author: Option<(i64, Option<String>)>,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    sqlx::query(
        "UPDATE collaborations SET workflow_state = 'deleted', deleted_at = $2, updated_at = $2, uuid = $3 \
         WHERE id = $1",
    )
    .bind(scope.stored(collab_id)?)
    .bind(now)
    .bind(uuid)
    .execute(&mut *scope.tx)
    .await?;
    if let Some((user_id, gmail)) = author {
        insert_collaborator_user(&mut scope.tx, collab_id, user_id, gmail.as_deref(), now).await?;
    }
    sqlx::query(
        "DELETE FROM stream_item_instances WHERE stream_item_id IN ( \
             SELECT id FROM stream_items WHERE asset_type = 'Collaboration' AND asset_id = $1)",
    )
    .bind(scope.stored(collab_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM stream_items WHERE asset_type = 'Collaboration' AND asset_id = $1")
        .bind(scope.stored(collab_id)?)
        .execute(&mut *scope.tx)
        .await?;
    let touch = match context_type {
        "Course" => "UPDATE courses SET updated_at = $2 WHERE id = $1",
        _ => "UPDATE groups SET updated_at = $2 WHERE id = $1",
    };
    sqlx::query(touch).bind(scope.stored(context_id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// `user.user_services.where(service: "google_drive").first` exists (any state).
pub async fn user_has_any_google_drive_service(pool: &PgPool, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.user_services WHERE user_id = $1 AND service = 'google_drive')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `Collaboration#touch`.
pub async fn touch_collaboration(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE collaborations SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `context.users.where(id:)` for a course: users with a non-deleted enrollment.
pub async fn course_user_exists(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments \
         WHERE course_id = $1 AND user_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Whether a `notifications` row with this name exists (`BroadcastPolicy` dispatches only then).
pub async fn notification_exists(pool: &PgPool, name: &str) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.notifications WHERE name = $1)")
        .bind(name)
        .fetch_one(pool)
        .await
}

/// The `user_ids` whose `course.membership_for_user(user)` is `active?` (the
/// first enrollment by `workflow_state` sorts `active` first).
pub async fn course_active_member_ids(pool: &PgPool, course_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments WHERE course_id = $1 AND user_id = ANY($2) AND workflow_state = 'active'",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Conference web writes (`ConferencesController#create` / `#close`)
// ---------------------------------------------------------------------------

pub struct NewConference<'a> {
    pub title: &'a str,
    pub conference_type: &'a str,
    pub class_name: &'a str,
    pub context_type: &'a str,
    pub context_id: i64,
    pub user_id: i64,
    pub description: Option<&'a str>,
    pub duration: Option<f64>,
    pub uuid: &'a str,
    pub context_code: &'a str,
    pub settings: &'a str,
    pub root_account_id: i64,
    pub now: NaiveDateTime,
}

/// The first `save`: `web_conferences` row plus `touch_context`.
pub async fn insert_web_conference(conn: &mut PgConnection, c: &NewConference<'_>) -> Result<i64, Error> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO web_conferences \
         (title, conference_type, context_id, context_type, added_user_ids, user_id, description, duration, \
          created_at, updated_at, uuid, context_code, type, settings, root_account_id) \
         VALUES ($1, $2, $3, $4, '', $5, $6, $7, $8, $8, $9, $10, $11, $12, $13) RETURNING id",
    )
    .bind(c.title)
    .bind(c.conference_type)
    .bind(c.context_id)
    .bind(c.context_type)
    .bind(c.user_id)
    .bind(c.description)
    .bind(c.duration)
    .bind(c.now)
    .bind(c.uuid)
    .bind(c.context_code)
    .bind(c.class_name)
    .bind(c.settings)
    .bind(c.root_account_id)
    .fetch_one(&mut *conn)
    .await?;
    touch_context_table(conn, c.context_type, c.context_id, c.now).await?;
    Ok(id)
}

async fn touch_context_table(conn: &mut PgConnection, context_type: &str, context_id: i64, now: NaiveDateTime) -> Result<(), Error> {
    let sql = match context_type {
        "Course" => "UPDATE courses SET updated_at = $2 WHERE id = $1",
        _ => "UPDATE groups SET updated_at = $2 WHERE id = $1",
    };
    sqlx::query(sql).bind(context_id).bind(now).execute(conn).await.map(drop)
}

/// `StreamItem.generate_all(conference, [user_id])`: one item and the author's instance
/// (`workflow_state` nil), then `User.touch_all`.
pub async fn insert_conference_stream_item(
    conn: &mut PgConnection,
    conference_id: i64,
    context_type: &str,
    context_id: i64,
    data: &str,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let item: i64 = sqlx::query_scalar(
        "INSERT INTO stream_items (data, created_at, updated_at, context_type, context_id, asset_type, asset_id) \
         VALUES ($1, $2, $2, $3, $4, 'WebConference', $5) RETURNING id",
    )
    .bind(data)
    .bind(now)
    .bind(context_type)
    .bind(context_id)
    .bind(conference_id)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO stream_item_instances (user_id, stream_item_id, hidden, workflow_state, context_type, context_id) \
         VALUES ($1, $2, false, NULL, $3, $4)",
    )
    .bind(user_id)
    .bind(item)
    .bind(context_type)
    .bind(context_id)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(user_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// `WebConference#add_user`: create the participant, or change an existing one's type.
pub async fn upsert_conference_participant(
    conn: &mut PgConnection,
    conference_id: i64,
    user_id: i64,
    participation_type: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let updated = sqlx::query(
        "UPDATE web_conference_participants SET participation_type = $3, updated_at = $4 \
         WHERE web_conference_id = $1 AND user_id = $2 AND participation_type IS DISTINCT FROM $3",
    )
    .bind(conference_id)
    .bind(user_id)
    .bind(participation_type)
    .bind(now)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM web_conference_participants WHERE web_conference_id = $1 AND user_id = $2)",
    )
    .bind(conference_id)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await?;
    if updated == 0 && !exists {
        sqlx::query(
            "INSERT INTO web_conference_participants \
             (user_id, web_conference_id, participation_type, created_at, updated_at, root_account_id) \
             VALUES ($1, $2, $3, $4, $4, $5)",
        )
        .bind(user_id)
        .bind(conference_id)
        .bind(participation_type)
        .bind(now)
        .bind(root_account_id)
        .execute(conn)
        .await?;
    }
    Ok(())
}

/// The second `save` (settings gained `invite_all`), with `touch_context`.
pub async fn update_conference_settings(
    conn: &mut PgConnection,
    conference_id: i64,
    settings: &str,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE web_conferences SET settings = $2, updated_at = $3 WHERE id = $1")
        .bind(conference_id)
        .bind(settings)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    touch_context_table(conn, context_type, context_id, now).await
}

/// `@context.user_ids` for a course: users with a non-deleted enrollment.
pub async fn course_user_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `@context.observers.pluck(:id)` for a course.
pub async fn course_observer_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e \
         WHERE e.course_id = $1 AND e.type = 'ObserverEnrollment' AND e.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `course.participating_users(user_ids)`, in the order Rails' unordered query returns them.
pub async fn course_participating_user_ids(pool: &PgPool, course_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT users.id FROM public.users WHERE users.id IN ( \
           SELECT enrollments.user_id FROM public.enrollments \
           INNER JOIN public.enrollment_states ON enrollment_states.enrollment_id = enrollments.id \
           WHERE enrollments.course_id = $1 AND enrollments.workflow_state <> 'deleted' \
             AND enrollment_states.state = 'active' AND enrollments.user_id = ANY($2))",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `group.user_ids`: users of non-deleted memberships.
pub async fn group_user_ids(pool: &PgPool, group_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT gm.user_id FROM public.group_memberships gm JOIN public.users u ON u.id = gm.user_id \
         WHERE gm.group_id = $1 AND gm.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted'",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

/// `group.participating_users_in_context(user_ids)` for a group in a course.
pub async fn group_participating_user_ids_in_course(
    pool: &PgPool,
    group_id: i64,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT users.id FROM public.users WHERE users.id IN ( \
           SELECT enrollments.user_id FROM public.enrollments \
           INNER JOIN public.enrollment_states ON enrollment_states.enrollment_id = enrollments.id \
           WHERE enrollments.course_id = $2 AND enrollments.workflow_state <> 'deleted' \
             AND enrollment_states.restricted_access = false \
             AND enrollment_states.state IN ('active', 'invited', 'pending_invited', 'pending_active') \
             AND enrollments.user_id IN ( \
               SELECT u.id FROM public.users u \
               INNER JOIN public.group_memberships gm ON gm.user_id = u.id \
               WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' AND u.workflow_state <> 'deleted' \
                 AND u.id = ANY($3)))",
    )
    .bind(group_id)
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `web_conference_participants.pluck(:user_id)` and the invitee/attendee user ids.
pub async fn conference_participants(pool: &PgPool, conference_id: i64) -> Result<Vec<(i64, Option<String>)>, Error> {
    sqlx::query_as(
        "SELECT user_id, participation_type FROM public.web_conference_participants WHERE web_conference_id = $1",
    )
    .bind(conference_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ConferenceRow {
    pub id: i64,
    pub title: String,
    pub conference_type: Option<String>,
    pub conference_key: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub started_at: Option<NaiveDateTime>,
    pub description: Option<String>,
    pub duration: Option<f64>,
    pub ended_at: Option<NaiveDateTime>,
    pub start_at: Option<crate::civil_date::WideTime>,
    pub end_at: Option<crate::civil_date::WideTime>,
    pub context_code: Option<String>,
    pub kind: Option<String>,
    pub settings: Option<String>,
    pub has_calendar_event: bool,
}

/// `@context.web_conferences.find(id)`.
pub async fn find_context_conference(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<ConferenceRow>, Error> {
    sqlx::query_as(
        "SELECT w.id, w.title, w.conference_type, w.conference_key, w.context_id, w.context_type, w.user_id, \
                w.started_at, w.description, w.duration, w.ended_at, w.start_at, w.end_at, w.context_code, \
                w.type AS kind, w.settings, \
                EXISTS(SELECT 1 FROM public.calendar_events ce WHERE ce.web_conference_id = w.id \
                       AND ce.workflow_state <> 'deleted') AS has_calendar_event \
         FROM public.web_conferences w WHERE w.id = $1 AND w.context_type = $2 AND w.context_id = $3",
    )
    .bind(id)
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// `WebConference#close`: `ended_at = now; start_at ||= started_at; end_at ||= ended_at; save`.
pub async fn close_conference(
    pool: &PgPool,
    conference_id: i64,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    sqlx::query(
        "UPDATE web_conferences SET ended_at = $2, start_at = COALESCE(start_at, started_at), \
         end_at = COALESCE(end_at, $2), updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(conference_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    touch_context_table(&mut scope.tx, context_type, context_id, now).await?;
    scope.tx.commit().await
}

/// `short_name` of the conference author.
pub async fn user_short_name(pool: &PgPool, user_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT COALESCE(short_name, name) FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `Course#short_name` (`course_code`).
pub async fn course_code(pool: &PgPool, course_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT course_code FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `GroupCategory#has_heterogenous_group?` for a course category: some group (any state)
/// with no active section that every member has a live `StudentEnrollment` in.
pub async fn category_has_heterogenous_group(pool: &PgPool, category_id: i64, course_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.groups g \
           WHERE g.group_category_id = $1 AND g.context_type = 'Course' AND NOT EXISTS ( \
             SELECT 1 FROM public.course_sections cs \
             WHERE cs.course_id = $2 AND cs.workflow_state <> 'deleted' AND NOT EXISTS ( \
               SELECT 1 FROM public.group_memberships gm JOIN public.users u ON u.id = gm.user_id \
               WHERE gm.group_id = g.id AND gm.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted' \
                 AND NOT EXISTS ( \
                   SELECT 1 FROM public.enrollments e \
                   WHERE e.course_section_id = cs.id AND e.user_id = u.id AND e.type = 'StudentEnrollment' \
                     AND e.workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')))))",
    )
    .bind(category_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `@group_category.sis_source_id = sis_id; save!` after the update renders.
pub async fn set_group_category_sis_id(pool: &PgPool, category_id: i64, sis: &str, now: NaiveDateTime) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, category_id).await?;
    let __res = {
    sqlx::query("UPDATE group_categories SET sis_source_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(category_id)?)
        .bind(sis)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Account#users is through active_account_users, not all_users.
pub async fn account_users_in_order(pool: &PgPool, account_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT users.id FROM public.users \
         INNER JOIN public.account_users ON users.id = account_users.user_id \
         WHERE account_users.account_id = $1 AND account_users.workflow_state <> 'deleted' AND users.id = ANY($2)",
    )
    .bind(account_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `course.users.where(id: user_ids)` (users with a non-deleted enrollment), ids
/// in the relation's own order: Rails' `SELECT DISTINCT users.*` has no
/// `ORDER BY`, so the order is the plan's (a hash over whole rows), and
/// `set_users` invites (and picks an auto leader) in it.
pub async fn course_users_in_order(pool: &PgPool, course_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, Error> {
    use sqlx::Row;
    let rows = sqlx::query(
        "SELECT DISTINCT users.* FROM public.users \
         INNER JOIN public.enrollments ON users.id = enrollments.user_id \
         WHERE enrollments.course_id = $1 AND (enrollments.workflow_state<>'deleted') AND users.id = ANY($2)",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    rows.iter().map(|r| r.try_get::<i64, _>("id")).collect()
}

/// `user.upcoming_events(contexts: group)` calendar events: active `group_N` events with no
/// effective context and the viewer’s appointments in this group. Rails applies the
/// one-week window and `ORDER BY start_at LIMIT 20` before removing
/// `hidden?` ones (with active child events). `(id, title, start_at)`.
pub async fn group_upcoming_calendar_events(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
    now: NaiveDateTime,
    end_at: NaiveDateTime,
) -> Result<Vec<(i64, Option<String>, Option<NaiveDateTime>)>, Error> {
    let rows: Vec<(i64, Option<String>, Option<NaiveDateTime>, bool)> = sqlx::query_as(
        "SELECT ce.id, ce.title, ce.start_at, EXISTS (SELECT 1 FROM public.calendar_events c \
                 WHERE c.parent_calendar_event_id = ce.id AND c.workflow_state <> 'deleted') AS hidden \
         FROM public.calendar_events ce \
         WHERE ((ce.context_code = $1 AND ce.effective_context_code IS NULL) \
                OR (ce.context_code = $4 AND $1 = ANY(string_to_array(ce.effective_context_code, ',')))) \
           AND ce.workflow_state <> 'deleted' \
           AND ce.start_at <= $3 AND ce.end_at >= $2 \
         ORDER BY ce.start_at LIMIT 20",
    )
    .bind(format!("group_{group_id}"))
    .bind(now)
    .bind(end_at)
    .bind(format!("user_{user_id}"))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().filter(|r| !r.3).map(|r| (r.0, r.1, r.2)).collect())
}

#[derive(Clone, Debug, FromRow)]
pub struct CurrentGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub context_name: Option<String>,
    pub course_state: Option<String>,
    pub conclude_at: Option<NaiveDateTime>,
    pub restrict_to_dates: Option<bool>,
    pub term_name: Option<String>,
    pub term_end_at: Option<NaiveDateTime>,
    /// The term has a `StudentEnrollment` override, and the first one's `end_at`.
    pub student_override: bool,
    pub student_override_end_at: Option<NaiveDateTime>,
}

/// `@current_user.current_groups` (accepted memberships in collaborative, undeleted groups)
/// with what `groups/index` shows about each context.
pub async fn user_current_groups(pool: &PgPool, user_id: i64) -> Result<Vec<CurrentGroupRow>, Error> {
    sqlx::query_as(
        "SELECT DISTINCT g.id, g.name, g.context_type, g.context_id, \
                COALESCE(c.name, a.name) AS context_name, c.workflow_state AS course_state, c.conclude_at, \
                c.restrict_enrollments_to_course_dates AS restrict_to_dates, t.name AS term_name, t.end_at AS term_end_at, \
                EXISTS (SELECT 1 FROM public.enrollment_dates_overrides o \
                 WHERE o.enrollment_term_id = t.id AND o.enrollment_type = 'StudentEnrollment') AS student_override, \
                (SELECT o.end_at FROM public.enrollment_dates_overrides o \
                 WHERE o.enrollment_term_id = t.id AND o.enrollment_type = 'StudentEnrollment' ORDER BY o.id LIMIT 1) AS student_override_end_at \
         FROM public.group_memberships gm \
         JOIN public.groups g ON g.id = gm.group_id \
         LEFT JOIN public.courses c ON g.context_type = 'Course' AND c.id = g.context_id \
         LEFT JOIN public.accounts a ON g.context_type = 'Account' AND a.id = g.context_id \
         LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id \
         WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted' \
           AND g.non_collaborative = false",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `start_at` and `end_at` a calendar event gave a conference on its first save.
pub async fn set_web_conference_dates(
    conn: &mut PgConnection,
    conference_id: i64,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
) -> Result<(), Error> {
    sqlx::query("UPDATE web_conferences SET start_at = $2, end_at = $3 WHERE id = $1")
        .bind(conference_id)
        .bind(start_at)
        .bind(end_at)
        .execute(conn)
        .await
        .map(drop)
}

/// `conference.context = context` for a conference a calendar event moves
/// (`CalendarConferencesHelper#find_or_initialize_conference`), with the
/// `context_code` `infer_conference_details` writes.
/// `conf.context = other` then a save: `attr_readonly :context_id, :context_type`
/// leaves the context, and `before_save` writes the new `context_code`.
pub async fn set_web_conference_context_code(
    conn: &mut PgConnection,
    conference_id: i64,
    context_code: &str,
) -> Result<(), Error> {
    sqlx::query("UPDATE web_conferences SET context_code = $2 WHERE id = $1")
        .bind(conference_id)
        .bind(context_code)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// A conference's users through `web_conference_participants` in the order the
/// association's own join returns them (no ORDER BY, as in Rails; the select
/// list steers the plan). `participation_type` `None` for every participant;
/// `records`: the association loads (`users.*`), else `*_ids` plucks (`users.id`).
pub async fn conference_user_ids(
    pool: &PgPool,
    conference_id: i64,
    participation_type: Option<&str>,
    records: bool,
) -> Result<Vec<i64>, Error> {
    use sqlx::Row;
    let select = if records { "users.*" } else { "users.id" };
    let filter = if participation_type.is_some() { " AND web_conference_participants.participation_type = $2" } else { "" };
    let sql = format!(
        "SELECT {select} FROM public.users INNER JOIN public.web_conference_participants \
         ON users.id = web_conference_participants.user_id \
         WHERE web_conference_participants.web_conference_id = $1{filter}"
    );
    let mut q = sqlx::query(&sql).bind(conference_id);
    if let Some(t) = participation_type {
        q = q.bind(t);
    }
    q.fetch_all(pool).await?.iter().map(|r| r.try_get::<i64, _>("id")).collect()
}

/// A later `save` of a conference a calendar event changed, with `touch_context`.
#[allow(clippy::too_many_arguments)]
pub async fn update_web_conference_fields(
    conn: &mut PgConnection,
    conference_id: i64,
    title: &str,
    description: Option<&str>,
    start_at: Option<crate::civil_date::WideTime>,
    end_at: Option<crate::civil_date::WideTime>,
    settings: &str,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
    new_plugin: Option<(&str, &str)>,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE web_conferences SET title = $2, description = $3, start_at = $4, end_at = $5, \
         settings = $6, updated_at = $7, type = COALESCE($8, type), \
         conference_type = COALESCE($9, conference_type) WHERE id = $1",
    )
    .bind(conference_id)
    .bind(title)
    .bind(description)
    .bind(start_at)
    .bind(end_at)
    .bind(settings)
    .bind(now)
    .bind(new_plugin.map(|p| p.0))
    .bind(new_plugin.map(|p| p.1))
    .execute(&mut *conn)
    .await?;
    touch_context_table(conn, context_type, context_id, now).await
}

/// `Course#users_not_in_groups(category.groups.active).count`: users with a
/// not-ended StudentEnrollment in the course and no accepted-or-invited
/// membership in the category's active groups (`None`: a new category).
/// `assign_unassigned_members`' no-op inputs: whether the category has an
/// active group, and whether it has a `current_progress` (queued or running).
pub async fn category_active_groups_and_progress(pool: &PgPool, category_id: i64) -> Result<(bool, bool), Error> {
    sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM public.groups WHERE group_category_id = $1 AND workflow_state <> 'deleted'),
                EXISTS (SELECT 1 FROM public.progresses WHERE context_type = 'GroupCategory' AND context_id = $1
                          AND workflow_state IN ('queued', 'running'))",
    )
    .bind(category_id)
    .fetch_one(pool)
    .await
}

pub async fn course_students_not_in_category_groups(pool: &PgPool, course_id: i64, category_id: Option<i64>) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COUNT(DISTINCT e.user_id) FROM public.enrollments e
         WHERE e.course_id = $1 AND e.type = 'StudentEnrollment'
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND NOT EXISTS (SELECT 1 FROM public.group_memberships gm JOIN public.groups g ON g.id = gm.group_id
                           WHERE gm.user_id = e.user_id AND g.group_category_id = $2 AND g.workflow_state <> 'deleted'
                             AND gm.workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .bind(category_id)
    .fetch_one(pool)
    .await
}

/// GroupCategory#calculate_group_count_by_membership with group_by_section.
/// Each section gets its own partially filled group.
pub async fn groups_needed_by_section(pool: &PgPool, course_id: i64, size: i64) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(CEIL(students / $2::bigint::numeric)), 0)::bigint FROM (
           SELECT COUNT(DISTINCT user_id) AS students FROM public.enrollments
           WHERE course_id = $1 AND type = 'StudentEnrollment'
             AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           GROUP BY course_section_id
         ) sections",
    )
    .bind(course_id)
    .bind(size)
    .fetch_one(pool)
    .await
}

/// `groups.active` of a category with `g.users.size` (non-deleted memberships of
/// non-deleted users), in the order Rails loads them: no `ORDER BY`.
pub async fn category_active_groups_with_sizes(
    conn: &mut PgConnection,
    category_id: i64,
) -> Result<Vec<(i64, Option<i32>, i64)>, Error> {
    sqlx::query_as(
        "SELECT g.id, g.max_membership,
                (SELECT COUNT(*) FROM public.group_memberships gm JOIN public.users u ON u.id = gm.user_id
                  WHERE gm.group_id = g.id AND gm.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted')
         FROM public.groups g WHERE g.group_category_id = $1 AND g.workflow_state <> 'deleted'",
    )
    .bind(category_id)
    .fetch_all(conn)
    .await
}

/// `context.enrollments.active_or_pending.where(type: "StudentEnrollment")
/// .distinct.count(:course_section_id)`: a course's enrollments, or those
/// whose root account is the account.
pub async fn student_section_count(conn: &mut PgConnection, context_type: &str, context_id: i64) -> Result<i64, Error> {
    let column = if context_type == "Course" { "course_id" } else { "root_account_id" };
    sqlx::query_scalar(&format!(
        "SELECT COUNT(DISTINCT course_section_id) FROM public.enrollments \
         WHERE {column} = $1 AND type = 'StudentEnrollment' \
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')"
    ))
    .bind(context_id)
    .fetch_one(conn)
    .await
}

/// `User.joins(:not_ended_enrollments)` for the section calculator.
pub async fn students_by_section(
    conn: &mut PgConnection,
    course_id: i64,
) -> Result<Vec<(i64, i64)>, Error> {
    sqlx::query_as(
        "SELECT u.id, e.course_section_id FROM public.users u
           JOIN public.enrollments e ON e.user_id = u.id
          WHERE e.course_id = $1 AND e.type = 'StudentEnrollment'
            AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(course_id)
    .fetch_all(conn)
    .await
}

/// `course.users_not_in_groups(groups)`: distinct not-ended students with no
/// live membership in `group_ids` (every student when `group_ids` is empty).
pub async fn course_users_not_in_groups(
    conn: &mut PgConnection,
    course_id: i64,
    group_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT users.id FROM public.users
         JOIN public.enrollments ON enrollments.user_id = users.id
          AND enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         WHERE enrollments.course_id = $1 AND enrollments.type = 'StudentEnrollment'
           AND (cardinality($2::bigint[]) = 0 OR NOT EXISTS (SELECT * FROM public.group_memberships gm
                WHERE gm.user_id = users.id AND gm.workflow_state <> 'deleted' AND gm.group_id = ANY($2)))",
    )
    .bind(course_id)
    .bind(group_ids)
    .fetch_all(conn)
    .await
}

/// `Group.where(id: category.groups).touch_all`.
pub async fn touch_category_groups(conn: &mut PgConnection, category_id: i64, now: NaiveDateTime) -> Result<u64, Error> {
    sqlx::query("UPDATE groups SET updated_at = $2 WHERE group_category_id = $1")
        .bind(category_id)
        .bind(now)
        .execute(conn)
        .await
        .map(|r| r.rows_affected())
}

/// Active (`workflow_state = 'accepted'`) member user ids of a group among `user_ids`.
pub async fn group_active_member_ids(pool: &PgPool, group_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.group_memberships \
         WHERE group_id = $1 AND workflow_state = 'accepted' AND user_id = ANY($2)",
    )
    .bind(group_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `Course#available? && !Course#concluded?` for `Group#context_available?`.
pub async fn course_available_and_not_concluded(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Error> {
    let row: Option<(String, Option<NaiveDateTime>, Option<bool>, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT c.workflow_state, c.conclude_at, c.restrict_enrollments_to_course_dates, t.end_at \
         FROM public.courses c LEFT JOIN public.enrollment_terms t ON t.id = c.enrollment_term_id \
         WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some((state, conclude_at, restrict, term_end)) = row else {
        return Ok(false);
    };
    if state != "available" {
        return Ok(false);
    }
    let end = if restrict.unwrap_or(false) { conclude_at } else { term_end };
    Ok(!end.is_some_and(|e| e < now))
}

/// Columns to insert a new `collaborations` row.
pub struct NewCollaboration<'a> {
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub url: Option<&'a str>,
    pub collaboration_type: &'a str,
    pub class_name: &'a str,
    pub user_id: i64,
    pub context_type: &'a str,
    pub context_id: i64,
    pub context_code: &'a str,
    pub uuid: &'a str,
    pub root_account_id: i64,
    pub now: NaiveDateTime,
}

/// Insert a `collaborations` row and touch its context.
pub async fn insert_collaboration(conn: &mut PgConnection, c: &NewCollaboration<'_>) -> Result<i64, Error> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO collaborations \
         (title, description, url, collaboration_type, type, user_id, context_type, context_id, \
          context_code, uuid, workflow_state, root_account_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'active', $11, $12, $12) \
         RETURNING id",
    )
    .bind(c.title)
    .bind(c.description)
    .bind(c.url)
    .bind((c.class_name != "ExternalToolCollaboration").then_some(c.collaboration_type))
    .bind(c.class_name)
    .bind(c.user_id)
    .bind(c.context_type)
    .bind(c.context_id)
    .bind(c.context_code)
    .bind(c.uuid)
    .bind(c.root_account_id)
    .bind(c.now)
    .fetch_one(&mut *conn)
    .await?;
    Ok(id)
}

/// Update `url` (from `generate_document`) and `updated_at`, touching context.
pub async fn update_collaboration_url(
    conn: &mut PgConnection,
    collab_id: i64,
    url: &str,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE collaborations SET url = $2, updated_at = $3 WHERE id = $1")
        .bind(collab_id)
        .bind(url)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    let sql = match context_type {
        "Course" => "UPDATE courses SET updated_at = $2 WHERE id = $1",
        _ => "UPDATE groups SET updated_at = $2 WHERE id = $1",
    };
    sqlx::query(sql).bind(context_id).bind(now).execute(conn).await.map(drop)
}

/// `generate_document` saves the permitted attributes before membership changes.
#[allow(clippy::too_many_arguments)]
pub async fn edit_collaboration(
    conn: &mut PgConnection,
    old: &CollaborationFullRow,
    title: &str,
    description: Option<&str>,
    uuid: &str,
    url: Option<&str>,
    add_author: Option<(i64, Option<&str>)>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    if old.title != title || old.description.as_deref() != description || old.url.as_deref() != url || old.uuid.is_none() {
        sqlx::query(
            "UPDATE collaborations SET title = $2, description = $3, uuid = $4, url = $5, \
                    updated_at = $6, context_code = lower(context_type) || '_' || context_id \
             WHERE id = $1",
        )
        .bind(old.id)
        .bind(title)
        .bind(description)
        .bind(uuid)
        .bind(url)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    if let Some((id, service_id)) = add_author {
        insert_collaborator_user(conn, old.id, id, service_id, now).await?;
    }
    Ok(())
}

/// `update_user_collaborators` and `update_group_collaborators` remove
/// absent ids separately. A user row's group_id (or vice versa) is NULL.
pub async fn retain_collaborators(
    conn: &mut PgConnection,
    id: i64,
    users: &[i64],
    groups: &[i64],
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "DELETE FROM collaborators WHERE collaboration_id = $1 AND ( \
            (user_id IS NOT NULL AND user_id <> ALL($2)) OR \
            (group_id IS NOT NULL AND group_id <> ALL($3)))",
    )
    .bind(id)
    .bind(users)
    .bind(groups)
    .execute(&mut *conn)
    .await?;
    let touch = match context_type {
        "Course" => "UPDATE courses SET updated_at = $2 WHERE id = $1",
        _ => "UPDATE groups SET updated_at = $2 WHERE id = $1",
    };
    sqlx::query(touch).bind(context_id).bind(now).execute(conn).await.map(drop)
}

/// `StreamItem.generate_all(collaboration, [user_id])`: one item + instance + user touch.
pub async fn insert_collaboration_stream_item(
    conn: &mut PgConnection,
    collab_id: i64,
    context_type: &str,
    context_id: i64,
    data: &str,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let item: i64 = sqlx::query_scalar(
        "INSERT INTO stream_items (data, created_at, updated_at, context_type, context_id, asset_type, asset_id) \
         VALUES ($1, $2, $2, $3, $4, 'Collaboration', $5) RETURNING id",
    )
    .bind(data)
    .bind(now)
    .bind(context_type)
    .bind(context_id)
    .bind(collab_id)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO stream_item_instances (user_id, stream_item_id, hidden, workflow_state, context_type, context_id) \
         VALUES ($1, $2, false, NULL, $3, $4)",
    )
    .bind(user_id)
    .bind(item)
    .bind(context_type)
    .bind(context_id)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(user_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// Insert a user `collaborators` row, returning its id.
pub async fn insert_collaborator_user(
    conn: &mut PgConnection,
    collab_id: i64,
    user_id: i64,
    authorized_service_user_id: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "INSERT INTO collaborators (collaboration_id, user_id, authorized_service_user_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $4) RETURNING id",
    )
    .bind(collab_id)
    .bind(user_id)
    .bind(authorized_service_user_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// Insert a group `collaborators` row, returning its id.
pub async fn insert_collaborator_group(
    conn: &mut PgConnection,
    collab_id: i64,
    group_id: i64,
    now: NaiveDateTime,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "INSERT INTO collaborators (collaboration_id, group_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $3) RETURNING id",
    )
    .bind(collab_id)
    .bind(group_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// `context.potential_collaborators.where(id: users)` user ids for a course.
pub async fn course_potential_collaborator_ids_in(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM public.users u \
         JOIN public.enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 AND e.workflow_state IN ('active', 'invited') \
           AND e.type <> 'ObserverEnrollment' \
           AND u.workflow_state <> 'deleted' AND u.id = ANY($2) \
         ORDER BY u.id",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `context.potential_collaborators.where(id: users)` user ids for a group.
pub async fn group_potential_collaborator_ids_in(
    pool: &PgPool,
    group_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM public.users u \
         JOIN public.group_memberships gm ON gm.user_id = u.id \
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
           AND u.workflow_state <> 'deleted' AND u.id = ANY($2) \
         ORDER BY u.id",
    )
    .bind(group_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active groups in a course matching `group_ids`.
pub async fn course_groups_in(pool: &PgPool, course_id: i64, group_ids: &[i64]) -> Result<Vec<i64>, Error> {
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT id FROM public.groups \
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted' AND id = ANY($2) \
         ORDER BY id",
    )
    .bind(course_id)
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

/// `User#gmail` approximation: google.com / google_drive / google_docs service address, else primary email.
pub async fn user_gmail(pool: &PgPool, user_id: i64) -> Result<Option<String>, Error> {
    let svc: Option<String> = sqlx::query_scalar(
        "SELECT cc.path FROM public.user_services us \
         JOIN public.communication_channels cc ON cc.user_id = us.user_id AND cc.path_type = 'email' AND lower(cc.path) = lower(us.service_user_id) \
         WHERE us.user_id = $1 AND us.service_domain = 'google.com' AND cc.workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    if svc.is_some() {
        return Ok(svc);
    }
    for service in ["google_drive", "google_docs"] {
        let addr: Option<String> = sqlx::query_scalar(
            "SELECT service_user_name FROM public.user_services \
             WHERE user_id = $1 AND service = $2 AND workflow_state <> 'deleted' LIMIT 1",
        )
        .bind(user_id)
        .bind(service)
        .fetch_optional(pool)
        .await?;
        if let Some(a) = addr {
            if !a.is_empty() {
                return Ok(Some(a));
            }
        }
    }
    sqlx::query_scalar(
        "SELECT path FROM public.communication_channels \
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'deleted' \
         ORDER BY position NULLS LAST, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `Course#short_name` (`course_code` if non-blank, else `name`) or `Group#name`.
pub async fn context_short_name(pool: &PgPool, context_type: &str, context_id: i64) -> Result<String, Error> {
    let s: Option<String> = match context_type {
        "Course" => {
            sqlx::query_scalar(
                "SELECT COALESCE(NULLIF(BTRIM(course_code), ''), name, '') FROM public.courses WHERE id = $1",
            )
            .bind(context_id)
            .fetch_optional(pool)
            .await?
        }
        _ => {
            sqlx::query_scalar("SELECT COALESCE(name, '') FROM public.groups WHERE id = $1")
                .bind(context_id)
                .fetch_optional(pool)
                .await?
        }
    };
    Ok(s.unwrap_or_default())
}

/// Active `collaborators.user_id` rows for `collaborator_ids` JSON method.
pub async fn collaborator_user_ids(pool: &PgPool, collab_id: i64) -> Result<Vec<Option<i64>>, Error> {
    sqlx::query_scalar("SELECT user_id FROM public.collaborators WHERE collaboration_id = $1 ORDER BY id")
        .bind(collab_id)
        .fetch_all(pool)
        .await
}

// ---------------------------------------------------------------------------
// MicrosoftSync::Group (`microsoft_sync_groups`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct MicrosoftSyncGroupRow {
    pub id: i64,
    pub course_id: i64,
    pub workflow_state: String,
    pub last_synced_at: Option<NaiveDateTime>,
    pub last_manually_synced_at: Option<NaiveDateTime>,
    pub last_error: Option<String>,
    pub root_account_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub ms_group_id: Option<String>,
    pub last_error_report_id: Option<i64>,
    pub debug_info: Option<String>,
}

const MS_SYNC_GROUP_COLS: &str = "id, course_id, workflow_state, last_synced_at, \
    last_manually_synced_at, last_error, root_account_id, created_at, updated_at, \
    ms_group_id, last_error_report_id, debug_info";

pub async fn find_microsoft_sync_group(
    pool: &PgPool,
    course_id: i64,
    include_deleted: bool,
) -> Result<Option<MicrosoftSyncGroupRow>, Error> {
    let sql = if include_deleted {
        format!("SELECT {MS_SYNC_GROUP_COLS} FROM public.microsoft_sync_groups WHERE course_id = $1 LIMIT 1")
    } else {
        format!(
            "SELECT {MS_SYNC_GROUP_COLS} FROM public.microsoft_sync_groups \
             WHERE course_id = $1 AND workflow_state <> 'deleted' LIMIT 1"
        )
    };
    sqlx::query_as(&sql).bind(course_id).fetch_optional(pool).await
}

pub async fn create_microsoft_sync_group(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<MicrosoftSyncGroupRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let mut __res: MicrosoftSyncGroupRow = {
    sqlx::query_as(&format!(
        "INSERT INTO microsoft_sync_groups \
         (course_id, workflow_state, root_account_id, created_at, updated_at) \
         VALUES ($1, 'pending', $2, $3, $3) \
         RETURNING {MS_SYNC_GROUP_COLS}"
    ))
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    __res.last_error_report_id = scope.returned_opt(__res.last_error_report_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn restore_microsoft_sync_group(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<MicrosoftSyncGroupRow, Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: MicrosoftSyncGroupRow = {
    sqlx::query_as(&format!(
        "UPDATE microsoft_sync_groups \
         SET workflow_state = 'pending', job_state = E'---\\n:restored: true\\n', \
             last_error = NULL, updated_at = $2 \
         WHERE id = $1 \
         RETURNING {MS_SYNC_GROUP_COLS}"
    ))
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    __res.last_error_report_id = scope.returned_opt(__res.last_error_report_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_microsoft_sync_group(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query(
        "UPDATE microsoft_sync_groups SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `update_unless_deleted(workflow_state: :manually_scheduled, last_manually_synced_at: now)`
/// Uses `update_all` semantics (does not touch `updated_at`).
pub async fn mark_microsoft_sync_manual_scheduled(
    conn: &mut PgConnection,
    id: i64,
    now: NaiveDateTime,
) -> Result<bool, Error> {
    let rows = sqlx::query(
        "UPDATE microsoft_sync_groups \
         SET workflow_state = 'manually_scheduled', last_manually_synced_at = $2 \
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .bind(now)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(rows > 0)
}

/// Distinct users in `course.enrollments.microsoft_sync_relevant` (capped at `limit`).
pub async fn count_microsoft_sync_relevant_users(
    pool: &PgPool,
    course_id: i64,
    owner_only: bool,
    limit: i64,
) -> Result<i64, Error> {
    let sql = if owner_only {
        "SELECT COUNT(*) FROM ( \
           SELECT DISTINCT user_id FROM public.enrollments \
           WHERE course_id = $1 \
             AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive', 'invited') \
             AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
           LIMIT $2 \
         ) t"
    } else {
        "SELECT COUNT(*) FROM ( \
           SELECT DISTINCT user_id FROM public.enrollments \
           WHERE course_id = $1 \
             AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive', 'invited') \
             AND type <> 'StudentViewEnrollment' \
           LIMIT $2 \
         ) t"
    };
    sqlx::query_scalar(sql)
        .bind(course_id)
        .bind(limit)
        .fetch_one(pool)
        .await
}

/// `Account.site_admin.account_users_for(@current_user).present?`
pub async fn is_site_admin_account_user(
    pool: &PgPool,
    site_admin_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM public.account_users \
           WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active' \
         )",
    )
    .bind(site_admin_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Read `accounts.settings` YAML for a given account id.
pub async fn account_settings_yaml(pool: &PgPool, account_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT settings FROM public.accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

/// `GoogleDocsCollaboration#authorized_service_user_id_for`.
pub async fn drive_service_id(pool: &PgPool, user_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar(
        "SELECT service_user_id FROM public.user_services
         WHERE user_id = $1 AND service = 'google_drive' ORDER BY id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// A section's `course_id`.
pub async fn section_course_id(pool: &PgPool, id: i64) -> Result<Option<i64>, Error> {
    sqlx::query_scalar("SELECT course_id FROM public.course_sections WHERE id = $1").bind(id).fetch_optional(pool).await
}

/// The attributes Rails includes when inspecting a section in a route
/// generation error. Keep their order and UTC timestamp precision.
pub async fn section_route_attributes(pool: &PgPool, id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar(
        "SELECT row_to_json(attrs)::text FROM (
            SELECT id, sis_source_id, sis_batch_id, course_id, root_account_id, enrollment_term_id,
                   name, default_section, accepting_enrollments, can_manually_enroll,
                   to_char(start_at, 'YYYY-MM-DD HH24:MI:SS.US000 +0000') AS start_at,
                   to_char(end_at, 'YYYY-MM-DD HH24:MI:SS.US000 +0000') AS end_at,
                   to_char(created_at, 'YYYY-MM-DD HH24:MI:SS.US000 +0000') AS created_at,
                   to_char(updated_at, 'YYYY-MM-DD HH24:MI:SS.US000 +0000') AS updated_at,
                   workflow_state, restrict_enrollments_to_section_dates, nonxlist_course_id,
                   stuck_sis_fields, integration_id
            FROM public.course_sections WHERE id = $1
        ) attrs",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// A conference's `uuid` (WimbaConference's room id).
pub async fn conference_uuid(pool: &PgPool, id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar("SELECT uuid FROM public.web_conferences WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn drive_collaborator(pool: &PgPool, collab: i64, user: i64) -> Result<Option<(i64, Option<String>)>, Error> {
    sqlx::query_as("SELECT id, authorized_service_user_id FROM public.collaborators WHERE collaboration_id=$1 AND user_id=$2 ORDER BY id LIMIT 1")
        .bind(collab).bind(user).fetch_optional(pool).await
}

pub async fn authorize_drive_collaborator(pool: &PgPool, row: i64, service: Option<&str>, now: NaiveDateTime) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, row).await?;
    sqlx::query("UPDATE collaborators SET authorized_service_user_id=$2, updated_at=$3 WHERE id=$1")
        .bind(scope.stored(row)?).bind(service).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn drive_members(pool: &PgPool, users: &[i64], groups: &[i64]) -> Result<Vec<i64>, Error> {
    let mut ids = users.to_vec();
    if !groups.is_empty() {
        let members: Vec<i64> = sqlx::query_scalar("SELECT DISTINCT user_id FROM public.group_memberships WHERE group_id=ANY($1)")
            .bind(groups).fetch_all(pool).await?;
        ids.extend(members);
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    Ok(ids)
}

pub async fn drive_emails(pool: &PgPool, users: &[i64], groups: &[i64]) -> Result<Vec<String>, Error> {
    let ids = drive_members(pool, users, groups).await?;
    sqlx::query_scalar(
        "SELECT s.service_user_name FROM unnest($1::bigint[]) WITH ORDINALITY AS u(id, pos)
         JOIN LATERAL (SELECT service_user_name FROM public.user_services
             WHERE user_id=u.id AND service='google_drive' ORDER BY id LIMIT 1) s ON true
         WHERE s.service_user_name IS NOT NULL ORDER BY u.pos")
        .bind(ids).fetch_all(pool).await
}

pub async fn set_drive_document(conn: &mut PgConnection, id: i64, doc: &str, url: &str, data: &str, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query("UPDATE collaborations SET document_id=$2, url=$3, data=$4, updated_at=$5 WHERE id=$1")
        .bind(id).bind(doc).bind(url).bind(data).bind(now).execute(conn).await?;
    Ok(())
}

/// CollaborationsController#content_item_visibility includes IDs from merged users.
pub async fn content_item_visibility(pool: &PgPool, users: &[String], groups: &[String]) -> Result<(Vec<i64>, Vec<i64>), Error> {
    let users = sqlx::query_scalar(
        "SELECT id FROM public.users WHERE workflow_state <> 'deleted' AND
          (lti_context_id = ANY($1) OR lti_id::text = ANY($1) OR id IN
            (SELECT user_id FROM public.user_past_lti_ids WHERE user_lti_context_id = ANY($1)))",
    ).bind(users).fetch_all(pool).await?;
    let groups = sqlx::query_scalar("SELECT id FROM public.groups WHERE lti_context_id = ANY($1)")
        .bind(groups).fetch_all(pool).await?;
    Ok((users, groups))
}

pub async fn set_content_item(conn: &mut sqlx::PgConnection, id: i64, author: i64, data: &str, lookup: Option<&str>) -> Result<(), Error> {
    sqlx::query("UPDATE collaborations SET user_id = $2, data = $3, resource_link_lookup_uuid = $4::uuid WHERE id = $1")
        .bind(id).bind(author).bind(data).bind(lookup).execute(conn).await?;
    Ok(())
}

pub async fn migrate_collaboration(pool: &PgPool, id: i64, lookup: &str, now: NaiveDateTime) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE collaborations SET resource_link_lookup_uuid = $2::uuid, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(id)?).bind(lookup).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn conference_settings(
    pool: &PgPool,
    id: i64,
) -> Result<(String, Option<String>), Error> {
    sqlx::query_as("SELECT conference_type, settings FROM web_conferences WHERE id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn fill_conference_defaults(
    tx: &mut PgConnection,
    id: i64,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE web_conferences SET context_code=lower(context_type)||'_'||context_id,
           added_user_ids=COALESCE(added_user_ids,''), updated_at=$2
         WHERE id=$1 AND (context_code IS DISTINCT FROM lower(context_type)||'_'||context_id
                          OR added_user_ids IS NULL)",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    Ok(())
}
