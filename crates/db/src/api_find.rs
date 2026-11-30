//! `Api.relation_for_sis_mapping` lookups that `api_find` runs for a
//! non-numeric id.

use sqlx::PgPool;

/// `api_find(Course, "<column>:<value>")` within `root_account_id`, for the
/// `SIS_MAPPINGS["courses"]` columns scoped to an account (at most two ids).
pub async fn course_id_by(pool: &PgPool, column: CourseColumn, value: &str, root_account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let col = match column {
        CourseColumn::SisSourceId => "sis_source_id",
        CourseColumn::IntegrationId => "integration_id",
        CourseColumn::LtiContextId => "lti_context_id",
        CourseColumn::Uuid => "uuid",
    };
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
    };
    sqlx::query_scalar(&sql).bind(value).bind(root_account_id).fetch_all(pool).await
}
