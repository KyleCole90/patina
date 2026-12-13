//! `Api.relation_for_sis_mapping` lookups that `api_find` runs for a
//! non-numeric id.

use sqlx::PgPool;

/// `api_find(Course, "<column>:<value>")` within `root_account_id`, for the
/// `SIS_MAPPINGS["courses"]` columns scoped to an account (at most two ids).
pub async fn course_id_by(pool: &PgPool, column: CourseColumn, value: &str, root_account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let col = column.name();
    let ids: Vec<i64> = sqlx::query_scalar(&format!(
        "SELECT id FROM public.courses WHERE {col} = $1 AND root_account_id = $2 ORDER BY id LIMIT 2"
    ))
    .bind(value)
    .bind(root_account_id)
    .fetch_all(pool)
    .await?;
    Ok(ids)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CourseColumn {
    SisSourceId,
    IntegrationId,
    LtiContextId,
    Uuid,
}

impl CourseColumn {
    fn name(self) -> &'static str {
        match self {
            Self::SisSourceId => "sis_source_id",
            Self::IntegrationId => "integration_id",
            Self::LtiContextId => "lti_context_id",
            Self::Uuid => "uuid",
        }
    }
}


/// `Api.map_ids` appends the results of one unordered pluck, even for a
/// mixture of SIS, integration, LTI and UUID identifiers.
pub async fn mapped_course_ids(
    pool: &PgPool,
    root_account_id: i64,
    columns: &[(CourseColumn, Vec<String>)],
) -> Result<Vec<i64>, sqlx::Error> {
    if columns.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = sqlx::QueryBuilder::new("SELECT id FROM public.courses WHERE root_account_id = ");
    q.push_bind(root_account_id).push(" AND (");
    for (index, (column, ids)) in columns.iter().enumerate() {
        if index > 0 {
            q.push(" OR ");
        }
        q.push(column.name()).push(" = ANY(").push_bind(ids).push(")");
    }
    q.push(")").build_query_scalar().fetch_all(pool).await
}

/// The `locale` of an active course (for `infer_locale`'s first source).
pub async fn course_locale(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT locale FROM public.courses WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    .flatten())
}

/// The `SIS_MAPPINGS["users"]` columns `api_find(User, "<column>:<value>")`
/// can look up without `user_past_lti_ids`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserColumn {
    SisUserId,
    SisLoginId,
    SisIntegrationId,
    LtiContextId,
    LtiId,
    Uuid,
    /// `lti_user_id`: the user's `lti_context_id` or a past one.
    LtiUserId,
}

/// `api_find(User, "<column>:<value>")` within `root_account_id` (at most two
/// ids). Pseudonym columns join the user's non-deleted logins in that root
/// account; the user columns aren't scoped to an account, and the user's
/// own `workflow_state` isn't checked, as in Rails.
pub async fn user_id_by(pool: &PgPool, column: UserColumn, value: &str, root_account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let scoped = |cond: &str| {
        format!(
            "SELECT DISTINCT u.id FROM public.users u
             JOIN public.pseudonyms p ON p.user_id = u.id AND p.workflow_state <> 'deleted'
             WHERE p.account_id = $2 AND {cond} ORDER BY u.id LIMIT 2"
        )
    };
    let unscoped = |col: &str| format!("SELECT id FROM public.users WHERE {col} = $1 AND $2::bigint IS NOT NULL ORDER BY id LIMIT 2");
    let sql = match column {
        UserColumn::SisUserId => scoped("p.sis_user_id = $1"),
        UserColumn::SisLoginId => scoped("LOWER(p.unique_id) = LOWER($1)"),
        UserColumn::SisIntegrationId => scoped("p.integration_id = $1"),
        UserColumn::LtiContextId => unscoped("lti_context_id"),
        UserColumn::LtiId => unscoped("lti_id"),
        UserColumn::Uuid => unscoped("uuid"),
        UserColumn::LtiUserId => "SELECT DISTINCT u.id FROM public.users u
             LEFT JOIN public.user_past_lti_ids p ON p.user_id = u.id
             WHERE (u.lti_context_id = $1 OR p.user_lti_context_id = $1) AND $2::bigint IS NOT NULL
             ORDER BY u.id LIMIT 2"
            .to_string(),
    };
    sqlx::query_scalar(&sql).bind(value).bind(root_account_id).fetch_all(pool).await
}

/// A `SIS_MAPPINGS` table whose lookups are plain columns of that table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SisTable {
    Accounts,
    Groups,
}

/// `api_find(Account or Group, "<name>:<value>")` within `root_account_id`
/// (at most two ids, lowest first). `Ok(None)` when `name` isn't one of the
/// table's lookups, so the relation is `none`.
pub async fn sis_id_by(
    pool: &PgPool,
    table: SisTable,
    name: &str,
    value: &str,
    root_account_id: i64,
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    // (column, scoped to the root account)
    let (tbl, col, scoped) = match (table, name) {
        (SisTable::Accounts, "sis_account_id") => ("accounts", "sis_source_id", true),
        (SisTable::Accounts, "sis_integration_id") => ("accounts", "integration_id", true),
        (SisTable::Accounts, "lti_context_id") => ("accounts", "lti_context_id", false),
        (SisTable::Accounts, "uuid") => ("accounts", "uuid", false),
        (SisTable::Groups, "sis_group_id") => ("groups", "sis_source_id", true),
        (SisTable::Groups, "lti_context_id") => ("groups", "lti_context_id", true),
        _ => return Ok(None),
    };
    let scope = if scoped { "root_account_id = $2" } else { "$2::bigint IS NOT NULL" };
    let ids: Vec<i64> =
        sqlx::query_scalar(&format!("SELECT id FROM public.{tbl} WHERE {col} = $1 AND {scope} ORDER BY id LIMIT 2"))
            .bind(value)
            .bind(root_account_id)
            .fetch_all(pool)
            .await?;
    Ok(Some(ids))
}

/// Assignment lookups can be scoped to a course before matching a SIS id.
pub enum AssignmentKey {
    Sis(String),
    Lti(String),
}

pub async fn assignment_id_by(
    pool: &PgPool,
    key: AssignmentKey,
    root_account_id: i64,
    course: Option<i64>,
    active: bool,
) -> Result<Option<i64>, sqlx::Error> {
    let mut query = sqlx::QueryBuilder::<sqlx::Postgres>::new(
        "SELECT id FROM public.assignments WHERE type = 'Assignment'",
    );
    match key {
        AssignmentKey::Sis(value) => {
            query.push(" AND root_account_id = ").push_bind(root_account_id)
                .push(" AND sis_source_id = ").push_bind(value);
        }
        AssignmentKey::Lti(value) => {
            query.push(" AND root_account_id = ").push_bind(root_account_id)
                .push(" AND lti_context_id::text = ").push_bind(value);
        }
    }
    if let Some(id) = course {
        query.push(" AND context_type = 'Course' AND context_id = ").push_bind(id);
    }
    if active {
        query.push(" AND workflow_state <> 'deleted'");
    }
    query.push(" ORDER BY id LIMIT 1").build_query_scalar().fetch_optional(pool).await
}
