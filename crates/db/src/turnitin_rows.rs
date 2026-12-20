//! What `Submission#resubmit_to_turnitin` reads and writes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Debug, FromRow)]
pub struct TurnitinSubmission {
    pub id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
    pub excused: Option<bool>,
    pub attempt: Option<i32>,
    pub group_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
    pub turnitin_data: Option<String>,
}

pub async fn submission(pool: &PgPool, id: i64) -> Result<Option<TurnitinSubmission>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type, excused, attempt, group_id, attachment_id, attachment_ids, turnitin_data \
         FROM submissions WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Submission#attachments`: attachments linked via `attachment_associations` whose
/// ids appear in `attachment_ids_for_version`.
pub async fn submission_attachments(pool: &PgPool, submission_id: i64, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.content_type FROM attachments a \
         WHERE a.id IN ( \
           SELECT aa.attachment_id FROM attachment_associations aa \
           WHERE aa.context_type = 'Submission' AND aa.context_id = $1 AND aa.attachment_id = ANY($2) \
         )",
    )
    .bind(submission_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `assignment.vericite_enabled?`.
pub async fn assignment_vericite_enabled(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT COALESCE(vericite_enabled, false) FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
        .map(|v| v.unwrap_or(false))
}

#[derive(Debug, FromRow)]
pub struct ExternalToolTagRow {
    pub content_id: Option<i64>,
    pub content_type: Option<String>,
    pub url: Option<String>,
}

/// `assignment.external_tool_tag`: active `content_tags` with `content_type = 'ContextExternalTool'`.
pub async fn assignment_external_tool_tag(pool: &PgPool, assignment_id: i64) -> Result<Option<ExternalToolTagRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT content_id, content_type, url FROM content_tags \
         WHERE context_type = 'Assignment' AND context_id = $1 \
           AND content_type = 'ContextExternalTool' AND workflow_state <> 'deleted' \
         ORDER BY id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// One account of a course's chain: `turnitin_account_id`, whether a shared secret is
/// stored, `settings`, and its parent.
#[derive(Debug, FromRow)]
pub struct TurnitinAccount {
    pub turnitin_account_id: Option<String>,
    pub has_secret: bool,
    pub turnitin_host: Option<String>,
    pub settings: Option<String>,
    pub parent_account_id: Option<i64>,
}

pub async fn account(pool: &PgPool, id: i64) -> Result<Option<TurnitinAccount>, sqlx::Error> {
    sqlx::query_as(
        "SELECT turnitin_account_id, COALESCE(turnitin_crypted_secret, '') <> '' AS has_secret, turnitin_host, settings, parent_account_id \
         FROM accounts WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Canvas::Plugin.find(:vericite).enabled?`: an enabled setting.
pub async fn vericite_enabled(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM plugin_settings WHERE name = 'vericite' AND disabled IS NOT TRUE)")
        .fetch_one(pool)
        .await
}

/// The `save`: `turnitin_data` (when it changed) and `updated_at`, then
/// `touch_user` and `delete_ignores` (`submitting` and non-permanent `grading` ignores).
#[allow(clippy::too_many_arguments)]
pub async fn save(
    pool: &PgPool,
    submission_id: i64,
    turnitin_data: Option<&str>,
    user_id: i64,
    assignment_id: i64,
    has_submission_or_excused: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    if let Some(data) = turnitin_data {
        sqlx::query("UPDATE submissions SET turnitin_data = $2, updated_at = $3 WHERE id = $1")
            .bind(scope.stored(submission_id)?)
            .bind(data)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    if has_submission_or_excused {
        sqlx::query(
            "DELETE FROM ignores WHERE asset_type = 'Assignment' AND asset_id = $1 AND user_id = $2 AND purpose = 'submitting'",
        )
        .bind(scope.stored(assignment_id)?)
        .bind(scope.stored(user_id)?)
        .execute(&mut *scope.tx)
        .await?;
        let any_needs_grading: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM submissions
                WHERE assignment_id = $1
                  AND submission_type IS NOT NULL
                  AND (excused = FALSE OR excused IS NULL)
                  AND (workflow_state = 'pending_review'
                       OR (workflow_state IN ('submitted', 'graded')
                           AND (score IS NULL OR grade_matches_current_submission = FALSE)))
             )",
        )
        .bind(scope.stored(assignment_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
        if !any_needs_grading {
            sqlx::query(
                "DELETE FROM ignores
                 WHERE asset_type = 'Assignment' AND asset_id = $1
                   AND purpose = 'grading' AND permanent = FALSE",
            )
            .bind(scope.stored(assignment_id)?)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1").bind(scope.stored(user_id)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    VeriCite,
    Turnitin,
}

/// Course#turnitin_settings stops at the first ancestor with credentials,
/// even if that ancestor has disabled Turnitin.
pub async fn turnitin_settings(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    Ok(enabled_account(pool, id).await?.is_some())
}

pub async fn enabled_account(pool: &PgPool, mut id: i64) -> Result<Option<TurnitinAccount>, sqlx::Error> {
    use canvas_core::yaml::{self, Value as Y};
    let mut visited = std::collections::HashSet::new();
    while visited.insert(id) {
        let Some(a) = account(pool, id).await? else { break };
        if a.turnitin_account_id.as_deref().is_some_and(|v| !v.trim().is_empty()) && a.has_secret {
            let entries = match a.settings.as_deref().and_then(|v| yaml::decode(v).ok()) {
                Some(Y::Hash(items) | Y::HashWithIndifferentAccess(items)) => items,
                _ => return Ok(None),
            };
            let enabled = entries.iter().any(|(k, v)| {
                matches!(k, Y::Symbol(key) | Y::Str(key) if key == "enable_turnitin")
                    && !matches!(v, Y::Nil | Y::Bool(false))
            });
            return Ok(enabled.then_some(a));
        }
        let Some(parent) = a.parent_account_id else { break };
        id = parent;
    }
    Ok(None)
}

pub async fn service(pool: &PgPool, account: i64) -> Result<Option<Service>, sqlx::Error> {
    Ok(if vericite_enabled(pool).await? {
        Some(Service::VeriCite)
    } else if turnitin_settings(pool, account).await? {
        Some(Service::Turnitin)
    } else {
        None
    })
}

#[derive(FromRow)]
struct Webhook {
    product_code: String,
    vendor_code: String,
    resource_type_code: String,
    id: i64,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
    name: Option<String>,
    context_type: String,
    context_id: i64,
    subscription_id: Option<String>,
}

/// AssignmentConfigurationToolLookup#webhook_info takes the first proxy
/// in course, parent, root order. A disabled binding masks its ancestors.
pub async fn webhook_info(
    pool: &PgPool,
    assignment: i64,
    course: i64,
    account: i64,
) -> Result<Option<canvas_core::yaml::Value>, sqlx::Error> {
    use crate::assignment_versions::yaml_time;
    use canvas_core::yaml::Value as Y;
    let chain: Vec<_> = crate::lti_rows::account_chain(pool, account)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let proxy = sqlx::query_as::<_, Webhook>(
        "WITH lookup AS (SELECT * FROM assignment_configuration_tool_lookups
                         WHERE assignment_id = $1 LIMIT 1),
         candidates AS (
           SELECT l.tool_product_code AS product_code, l.tool_vendor_code AS vendor_code,
                  l.tool_resource_type_code AS resource_type_code, p.id, p.created_at, p.updated_at,
                  p.name, p.context_type, p.context_id, p.subscription_id, b.enabled
             FROM lookup l JOIN lti_product_families f
               ON f.vendor_code = l.tool_vendor_code AND f.product_code = l.tool_product_code
             JOIN lti_tool_proxies p ON p.product_family_id = f.id
             JOIN lti_resource_handlers r ON r.tool_proxy_id = p.id
               AND r.resource_type_code = l.tool_resource_type_code
             JOIN lti_tool_proxy_bindings b ON b.tool_proxy_id = p.id
            WHERE p.workflow_state = 'active' AND
              ((b.context_type = 'Course' AND b.context_id = $2)
               OR (b.context_type = 'Account' AND b.context_id = ANY($3)))
            ORDER BY CASE WHEN b.context_type = 'Course' THEN 0
                     ELSE array_position($3::bigint[], b.context_id) END, p.id DESC LIMIT 1)
         SELECT * FROM candidates WHERE enabled",
    )
    .bind(assignment)
    .bind(course)
    .bind(&chain)
    .fetch_optional(pool)
    .await?;
    Ok(proxy.map(|p| {
        let key = |s: &str| Y::Symbol(s.to_owned());
        Y::Hash(vec![
            (key("product_code"), Y::Str(p.product_code)),
            (key("vendor_code"), Y::Str(p.vendor_code)),
            (key("resource_type_code"), Y::Str(p.resource_type_code)),
            (key("tool_proxy_id"), Y::Int(p.id)),
            (key("tool_proxy_created_at"), yaml_time(p.created_at)),
            (key("tool_proxy_updated_at"), yaml_time(p.updated_at)),
            (key("tool_proxy_name"), p.name.map_or(Y::Nil, Y::Str)),
            (key("tool_proxy_context_type"), Y::Str(p.context_type)),
            (key("tool_proxy_context_id"), Y::Int(p.context_id)),
            (key("subscription_id"), p.subscription_id.map_or(Y::Nil, Y::Str)),
        ])
    }))
}

/// SupportHelpers::Tii uses the assignment timestamp for the two
/// settings errors, the submission timestamp for everything else.
pub async fn broken_assignments(pool: &PgPool, pattern: &str, after: crate::civil_date::WideTime) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM assignments WHERE updated_at > $1::text::timestamp AND turnitin_settings LIKE $2")
        .bind(after.pg_literal())
        .bind(pattern)
        .fetch_all(pool)
        .await
}

#[derive(FromRow)]
pub struct Repair {
    pub updated_at: NaiveDateTime,
    pub id: i64,
    pub assignment_id: i64,
    pub account_id: i64,
    pub course_id: i64,
    pub turnitin_enabled: bool,
    pub turnitin_data: String,
}

/// Keep the relation unordered like Rails. Processing order determines
/// which submission gets the first version and follow-up job IDs.
pub async fn broken_submissions(
    pool: &PgPool,
    assignment: Option<i64>,
    after: crate::civil_date::WideTime,
    before: NaiveDateTime,
    patterns: &[&str],
) -> Result<Vec<Repair>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.updated_at, s.id, s.assignment_id, c.account_id, c.id AS course_id,
                COALESCE(a.turnitin_enabled, false) AS turnitin_enabled, s.turnitin_data
           FROM submissions s JOIN assignments a ON a.id = s.assignment_id
           JOIN courses c ON c.id = a.context_id AND a.context_type = 'Course'
          WHERE s.updated_at > $1::text::timestamp AND s.updated_at < $2 AND s.turnitin_data LIKE ANY($3)
            AND ($4::bigint IS NULL OR s.assignment_id = $4)",
    )
    .bind(after.pg_literal())
    .bind(before)
    .bind(patterns)
    .bind(assignment)
    .fetch_all(pool)
    .await
}

#[derive(FromRow)]
pub struct TurnitinAssignment {
    pub lti_context_id: Option<String>,
    pub id: i64,
    pub title: String,
    pub course_id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub name: String,
    pub time_zone: Option<String>,
    pub course_tii_id: Option<i64>,
    pub assignment_tii_id: Option<i64>,
    pub turnitin_settings: Option<String>,
}

pub async fn repair_assignment(pool: &PgPool, id: i64) -> Result<Option<TurnitinAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, c.lti_context_id, COALESCE(a.title, '') AS title, c.id AS course_id, c.account_id, c.root_account_id,
                COALESCE(c.name, '') AS name, c.time_zone, c.turnitin_id AS course_tii_id,
                a.turnitin_id AS assignment_tii_id, a.turnitin_settings
         FROM assignments a JOIN courses c ON c.id = a.context_id
         WHERE a.context_type = 'Course' AND a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// TurnitinID#generate_turnitin_id! persists the shard-stable ID on first use.
pub async fn ensure_course_tii_id(pool: &PgPool, id: i64, global: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE courses SET turnitin_id = $2, updated_at = $3 WHERE id = $1 AND turnitin_id IS NULL")
        .bind(scope.stored(id)?).bind(global).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The settings saves and the first turnitin_id save touch the same parents.
pub async fn save_repair(
    pool: &PgPool, id: i64, tii_id: Option<i64>, settings: Option<&str>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let (course, group): (i64, Option<i64>) = sqlx::query_as(
        "UPDATE assignments SET turnitin_id = COALESCE(turnitin_id,$2),
         turnitin_settings = COALESCE($3,turnitin_settings), updated_at = $4
         WHERE id = $1 RETURNING context_id, assignment_group_id",
    ).bind(scope.stored(id)?).bind(scope.stored_opt(tii_id)?).bind(settings).bind(now).fetch_one(&mut *scope.tx).await?;
    sqlx::query("UPDATE assignment_groups SET updated_at = $2 WHERE id = $1")
        .bind(group).bind(now).execute(&mut *scope.tx).await?;
    sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
        .bind(course).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// Replacing the original file on a persisted attachment preserves its
/// workflow state and modified_at. Return whether to infer encoding.
pub async fn replace_original_file(
    pool: &PgPool,
    id: i64,
    user_id: i64,
    filename: &str,
    display_name: &str,
    content_type: &str,
    size: i64,
    md5: &str,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query_scalar(
        "UPDATE attachments SET user_id = COALESCE(user_id, $2),
         filename = $3, display_name = $4, content_type = $5,
         size = $6, md5 = $7, updated_at = $8 WHERE id = $1
         RETURNING encoding IS NULL AND content_type LIKE '%text%'
             AND context_type IS DISTINCT FROM 'SisBatch'",
    )
    .bind(scope.stored(id)?).bind(scope.stored(user_id)?).bind(filename).bind(display_name)
    .bind(content_type).bind(size).bind(md5).bind(now)
    .fetch_one(&mut *scope.tx).await

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}
