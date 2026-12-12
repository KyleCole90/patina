//! Rows behind the `Lti::RegistrationsController` actions wave 19 ports:
//! `check_domain_duplicates` and the registration writes.

use sqlx::PgPool;

/// `registrations_with_domain`'s joins and condition, after a scope's own
/// `WHERE` (the domain is bound as `$1`).
const DOMAIN_JOINS: &str = "LEFT OUTER JOIN public.lti_tool_configurations ON lti_tool_configurations.lti_registration_id = lti_registrations.id \
     LEFT OUTER JOIN public.lti_ims_registrations ON lti_ims_registrations.lti_registration_id = lti_registrations.id";
const DOMAIN_COND: &str = "(LOWER(public.lti_tool_configurations.domain) = $1 OR LOWER(public.lti_ims_registrations.lti_tool_configuration->>'domain') = $1) LIMIT 3";

pub type DomainHit = (i64, String, Option<String>);

/// `Lti::Registration.active.where(account:)` (plus
/// `template_registration_id: nil` without templates) with the domain.
pub async fn account_domain_hits(pool: &PgPool, account_id: i64, templates: bool, domain: &str) -> Result<Vec<DomainHit>, sqlx::Error> {
    let copies = if templates { "" } else { " AND lti_registrations.template_registration_id IS NULL" };
    let sql = format!(
        "SELECT lti_registrations.id, lti_registrations.name, lti_registrations.admin_nickname FROM public.lti_registrations {DOMAIN_JOINS} \
         WHERE lti_registrations.workflow_state != 'deleted' AND lti_registrations.account_id = $2{copies} AND {DOMAIN_COND}"
    );
    sqlx::query_as(&sql).bind(domain).bind(account_id).fetch_all(pool).await
}

const FORCED_ON: &str = "FROM public.lti_registrations INNER JOIN public.lti_registration_account_bindings \
     ON lti_registration_account_bindings.registration_id = lti_registrations.id";
const FORCED_ON_WHERE: &str = "lti_registrations.workflow_state != 'deleted' AND lti_registrations.account_id = $2 \
     AND lti_registration_account_bindings.workflow_state = 'on' AND lti_registration_account_bindings.account_id = $2";

/// `forced_on_site_admin` with the domain.
pub async fn forced_on_domain_hits(pool: &PgPool, site_admin: i64, domain: &str) -> Result<Vec<DomainHit>, sqlx::Error> {
    let sql = format!(
        "SELECT lti_registrations.id, lti_registrations.name, lti_registrations.admin_nickname {FORCED_ON} {DOMAIN_JOINS} \
         WHERE {FORCED_ON_WHERE} AND {DOMAIN_COND}"
    );
    sqlx::query_as(&sql).bind(domain).bind(site_admin).fetch_all(pool).await
}

/// `forced_on_site_admin.pluck(:id)`.
pub async fn forced_on_ids(pool: &PgPool, site_admin: i64) -> Result<Vec<i64>, sqlx::Error> {
    let sql = format!("SELECT lti_registrations.id {FORCED_ON} WHERE {}", FORCED_ON_WHERE.replace("$2", "$1"));
    sqlx::query_scalar(&sql).bind(site_admin).fetch_all(pool).await
}

/// `inherited_on_registrations`' binding pluck: registration ids of the
/// account's `on` bindings to Site Admin or cross-shard registrations.
pub async fn inherited_on_ids(pool: &PgPool, account_id: i64, site_admin: i64, ids_per_shard: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT lti_registration_account_bindings.registration_id FROM public.lti_registration_account_bindings \
         LEFT OUTER JOIN public.lti_registrations registration ON registration.id = lti_registration_account_bindings.registration_id \
         WHERE lti_registration_account_bindings.workflow_state = 'on' AND lti_registration_account_bindings.account_id = $1 \
         AND (registration.account_id = $2 OR (registration_id > $3))",
    )
    .bind(account_id)
    .bind(site_admin)
    .bind(ids_per_shard)
    .fetch_all(pool)
    .await
}

/// `Lti::Registration.where(id: ids)` with the domain (any state).
pub async fn ids_domain_hits(pool: &PgPool, ids: &[i64], domain: &str) -> Result<Vec<DomainHit>, sqlx::Error> {
    let sql = format!(
        "SELECT lti_registrations.id, lti_registrations.name, lti_registrations.admin_nickname FROM public.lti_registrations {DOMAIN_JOINS} \
         WHERE lti_registrations.id = ANY($2) AND {DOMAIN_COND}"
    );
    sqlx::query_as(&sql).bind(domain).bind(ids).fetch_all(pool).await
}

/// `[id, root_account_id]` of accounts (any state).
pub async fn accounts_roots(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, root_account_id FROM public.accounts WHERE id = ANY($1)").bind(ids).fetch_all(pool).await
}

/// `[id, account_id, root_account_id]` of courses (any state).
pub async fn courses_accounts(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT id, account_id, root_account_id FROM public.courses WHERE id = ANY($1)").bind(ids).fetch_all(pool).await
}

/// `ContextExternalTool.active.for_lti_registration(reg, root).find_by(context: root)`.
pub async fn root_account_deployment(pool: &PgPool, registration_id: i64, templates: bool, account_id: i64) -> Result<Option<i64>, sqlx::Error> {
    let col = if templates { "app_id" } else { "lti_registration_id" };
    let sql = format!(
        "SELECT id FROM public.context_external_tools WHERE workflow_state NOT IN ('deleted', 'disabled') AND {col} = $1 \
         AND context_type = 'Account' AND context_id = $2 LIMIT 1"
    );
    sqlx::query_scalar(&sql).bind(registration_id).bind(account_id).fetch_optional(pool).await
}

/// `Lti::ContextControl.primary_controls_for(deployments:).pluck(:deployment_id, :available)`.
pub async fn primary_availabilities(pool: &PgPool, deployment_ids: &[i64]) -> Result<Vec<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT lti_context_controls.deployment_id, lti_context_controls.available FROM public.lti_context_controls \
         INNER JOIN public.context_external_tools cet ON cet.id = public.lti_context_controls.deployment_id AND ( \
           (cet.context_id = public.lti_context_controls.account_id AND cet.context_type = 'Account') OR \
           (cet.context_id = public.lti_context_controls.course_id AND cet.context_type = 'Course') ) \
         WHERE lti_context_controls.deployment_id = ANY($1) AND lti_context_controls.workflow_state NOT IN ('deleted', 'deleted_with_context')",
    )
    .bind(deployment_ids)
    .fetch_all(pool)
    .await
}

/// Active controls among `(account_id, deployment_id)` pairs.
pub async fn active_account_controls(pool: &PgPool, pairs: &[(i64, i64)]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    let (a, d): (Vec<i64>, Vec<i64>) = pairs.iter().copied().unzip();
    sqlx::query_as(
        "SELECT account_id, deployment_id FROM public.lti_context_controls \
         WHERE workflow_state NOT IN ('deleted', 'deleted_with_context') \
         AND ((account_id, deployment_id) IN (SELECT unnest($1::bigint[]), unnest($2::bigint[])))",
    )
    .bind(a)
    .bind(d)
    .fetch_all(pool)
    .await
}

/// `Lti::ContextControl::TRACKED_ATTRIBUTES` of one row.
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub struct TrackedControl {
    pub id: i64,
    pub account_id: Option<i64>,
    pub course_id: Option<i64>,
    pub deployment_id: i64,
    pub available: bool,
    pub workflow_state: String,
}

/// `build_context_controls_union_query(...).pluck(*TRACKED_ATTRIBUTES)`,
/// the same SQL Rails sends (no `ORDER BY`).
pub async fn tracked_controls(
    db: impl sqlx::PgExecutor<'_>,
    account_pairs: &[(i64, i64)],
    course_pairs: &[(i64, i64)],
) -> Result<Vec<TrackedControl>, sqlx::Error> {
    let values = |pairs: &[(i64, i64)]| pairs.iter().map(|(c, d)| format!("({c}, {d})")).collect::<Vec<_>>().join(", ");
    let join = |kind: &str, pairs: &[(i64, i64)]| {
        format!(
            "SELECT lti_context_controls.* FROM public.lti_context_controls INNER JOIN (VALUES {}) AS {kind}_pairs({kind}_id, deployment_id) \
             ON public.lti_context_controls.{kind}_id = {kind}_pairs.{kind}_id::bigint AND public.lti_context_controls.deployment_id = {kind}_pairs.deployment_id::bigint",
            values(pairs)
        )
    };
    const COLS: &str = "lti_context_controls.id, lti_context_controls.account_id, lti_context_controls.course_id, \
         lti_context_controls.deployment_id, lti_context_controls.available, lti_context_controls.workflow_state";
    let sql = match (account_pairs.is_empty(), course_pairs.is_empty()) {
        (true, true) => return Ok(vec![]),
        (false, true) => format!("SELECT {COLS} FROM {}", join("account", account_pairs).replacen("SELECT lti_context_controls.* FROM ", "", 1)),
        (true, false) => format!("SELECT {COLS} FROM {}", join("course", course_pairs).replacen("SELECT lti_context_controls.* FROM ", "", 1)),
        (false, false) => format!(
            "SELECT {COLS} FROM (({}) UNION ALL ({})) AS lti_context_controls",
            join("account", account_pairs),
            join("course", course_pairs)
        ),
    };
    sqlx::query_as(&sql).fetch_all(db).await
}

/// One row `upsert_all` writes into `lti_context_controls`.
pub struct UpsertControl {
    pub account_id: Option<i64>,
    pub course_id: Option<i64>,
    pub deployment_id: i64,
    pub available: Option<bool>,
    pub registration_id: i64,
    pub app_id: Option<i64>,
    pub created_by_id: i64,
    pub updated_by_id: i64,
    pub root_account_id: Option<i64>,
    pub path: Option<String>,
}

/// `Lti::ContextControl.upsert_all(rows, unique_by: [<kind>_id, :deployment_id], returning: :id)`
/// for rows that all have `kind` (`"course"` or `"account"`) set.
pub async fn upsert_controls(db: impl sqlx::PgExecutor<'_>, kind: &str, rows: &[UpsertControl]) -> Result<Vec<i64>, sqlx::Error> {
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let other = if kind == "course" { "account" } else { "course" };
    let cols = [other, "available", "registration_id", "app_id", "workflow_state", "created_by_id", "updated_by_id", "root_account_id", "path"];
    let same = cols
        .iter()
        .map(|c| {
            let c = if *c == other { format!("{other}_id") } else { (*c).to_string() };
            format!("public.lti_context_controls.{c} IS NOT DISTINCT FROM excluded.{c}")
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    let sets = cols
        .iter()
        .map(|c| {
            let c = if *c == other { format!("{other}_id") } else { (*c).to_string() };
            format!("{c} = excluded.{c}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut qb = sqlx::QueryBuilder::new(
        "INSERT INTO public.lti_context_controls (account_id, course_id, deployment_id, available, registration_id, app_id, \
         workflow_state, created_by_id, updated_by_id, root_account_id, path, created_at, updated_at) ",
    );
    qb.push_values(rows, |mut b, r| {
        b.push_bind(r.account_id)
            .push_bind(r.course_id)
            .push_bind(r.deployment_id)
            .push_bind(r.available)
            .push_bind(r.registration_id)
            .push_bind(r.app_id)
            .push_bind("active")
            .push_bind(r.created_by_id)
            .push_bind(r.updated_by_id)
            .push_bind(r.root_account_id)
            .push_bind(r.path.clone())
            .push("CURRENT_TIMESTAMP")
            .push("CURRENT_TIMESTAMP");
    });
    qb.push(format!(
        " ON CONFLICT ({kind}_id, deployment_id) WHERE ({kind}_id IS NOT NULL) DO UPDATE SET \
         updated_at = (CASE WHEN ({same}) THEN public.lti_context_controls.updated_at ELSE CURRENT_TIMESTAMP END), {sets} RETURNING id"
    ));
    qb.build_query_scalar().fetch_all(db).await
}

/// `lti_registration_history_entries` insert inside a transaction.
pub async fn insert_control_history(
    db: impl sqlx::PgExecutor<'_>,
    root_account_id: i64,
    registration_id: i64,
    app_id: Option<i64>,
    created_by_id: i64,
    comment: Option<&str>,
    diff: &str,
    old: &str,
    new: &str,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_registration_history_entries
           (root_account_id, lti_registration_id, created_by_id, diff, update_type, comment, created_at, updated_at,
            old_context_controls, new_context_controls, app_id)
         VALUES ($1, $2, $3, $4::jsonb, 'control_edit', $5, $6, $6, $7::jsonb, $8::jsonb, $9)
         RETURNING id",
    )
    .bind(root_account_id)
    .bind(registration_id)
    .bind(created_by_id)
    .bind(diff)
    .bind(comment)
    .bind(now)
    .bind(old)
    .bind(new)
    .bind(app_id)
    .fetch_one(db)
    .await
}

/// `Lti::ContextControl.for_registration(reg, root).active.exists?(checks)`
/// with `checks` the compacted `account_id`/`course_id`/`deployment_id`.
pub async fn active_control_exists(
    pool: &PgPool,
    templates: bool,
    registration_id: i64,
    account_id: Option<i64>,
    course_id: Option<i64>,
    deployment_id: i64,
) -> Result<bool, sqlx::Error> {
    let col = if templates { "app_id" } else { "registration_id" };
    sqlx::query_scalar(&format!(
        "SELECT EXISTS(SELECT 1 FROM public.lti_context_controls WHERE {col} = $1 \
         AND workflow_state NOT IN ('deleted', 'deleted_with_context') \
         AND ($2::bigint IS NULL OR account_id = $2) AND ($3::bigint IS NULL OR course_id = $3) \
         AND deployment_id = $4 AND registration_id = $1)"
    ))
    .bind(registration_id)
    .bind(account_id)
    .bind(course_id)
    .bind(deployment_id)
    .fetch_one(pool)
    .await
}

/// `find_or_initialize_by(account_id:, course_id:, deployment_id:, registration_id:)`:
/// the existing row's id and state.
pub async fn find_control(
    pool: &PgPool,
    account_id: Option<i64>,
    course_id: Option<i64>,
    deployment_id: i64,
    registration_id: i64,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM public.lti_context_controls WHERE account_id IS NOT DISTINCT FROM $1 \
         AND course_id IS NOT DISTINCT FROM $2 AND deployment_id = $3 AND registration_id = $4 LIMIT 1",
    )
    .bind(account_id)
    .bind(course_id)
    .bind(deployment_id)
    .bind(registration_id)
    .fetch_optional(pool)
    .await
}

/// Any control on `deployment_id` for this context other than `except`
/// (the `uniqueness` validation, and `build_anchor_control`'s `exists?`).
pub async fn control_taken(
    pool: &PgPool,
    account_id: Option<i64>,
    course_id: Option<i64>,
    deployment_id: i64,
    except: Option<i64>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.lti_context_controls WHERE deployment_id = $3 \
         AND account_id IS NOT DISTINCT FROM $1 AND course_id IS NOT DISTINCT FROM $2 AND ($4::bigint IS NULL OR id <> $4))",
    )
    .bind(account_id)
    .bind(course_id)
    .bind(deployment_id)
    .bind(except)
    .fetch_one(pool)
    .await
}

/// A new `lti_context_controls` row (`save!` of a new record).
pub struct NewControl {
    pub available: Option<bool>,
    pub path: String,
    pub deployment_id: i64,
    pub registration_id: i64,
    pub account_id: Option<i64>,
    pub course_id: Option<i64>,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
    pub root_account_id: i64,
    pub app_id: Option<i64>,
}

pub async fn insert_control(db: impl sqlx::PgExecutor<'_>, c: &NewControl, now: chrono::NaiveDateTime) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_context_controls (available, path, deployment_id, registration_id, account_id, course_id, \
           created_by_id, updated_by_id, created_at, updated_at, root_account_id, app_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9, $10, $11) RETURNING id",
    )
    .bind(c.available)
    .bind(&c.path)
    .bind(c.deployment_id)
    .bind(c.registration_id)
    .bind(c.account_id)
    .bind(c.course_id)
    .bind(c.created_by_id)
    .bind(c.updated_by_id)
    .bind(now)
    .bind(c.root_account_id)
    .bind(c.app_id)
    .fetch_one(db)
    .await
}

/// `restore_deleted_control` then `save!`: only the changed columns.
pub async fn restore_control(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    available: Option<bool>,
    updated_by_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    // `save!` writes nothing when no attribute changed
    let r = sqlx::query(
        "UPDATE public.lti_context_controls SET available = $2, updated_by_id = $3, workflow_state = 'active', updated_at = $4 \
         WHERE id = $1 AND (available IS DISTINCT FROM $2 OR updated_by_id IS DISTINCT FROM $3 OR workflow_state <> 'active')",
    )
    .bind(id)
    .bind(available)
    .bind(updated_by_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

/// `ContextExternalTool#destroy`'s `Lti::ContextControl.where(deployment_id:)
/// .update_all(workflow_state: "deleted")`: every state, no `updated_at`.
pub async fn delete_deployment_controls(db: &mut sqlx::PgConnection, deployment_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.lti_context_controls SET workflow_state = 'deleted' WHERE deployment_id = $1")
        .bind(deployment_id)
        .execute(db)
        .await?;
    Ok(())
}

pub struct ToolDefaults {
    pub url: Option<String>,
    pub domain: Option<String>,
    pub favorite: bool,
    pub settings: String,
}

pub async fn write_tool_defaults(
    db: &mut sqlx::PgConnection,
    id: i64,
    d: &ToolDefaults,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.context_external_tools SET url=$2, domain=$3, is_rce_favorite=$4, settings=$5, updated_at=$6 WHERE id=$1")
        .bind(id)
        .bind(&d.url)
        .bind(&d.domain)
        .bind(d.favorite)
        .bind(&d.settings)
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

/// The `save!` inside `ContextExternalTool#destroy` when the tool wasn't
/// deleted yet: the state, the recomputed identity hash and `updated_at`.
pub async fn mark_tool_deleted(
    db: &mut sqlx::PgConnection,
    id: i64,
    identity_hash: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.context_external_tools SET workflow_state = 'deleted', updated_at = $3, identity_hash = $2 WHERE id = $1")
        .bind(id)
        .bind(identity_hash)
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

/// An `lti_overlay_versions` row (`diff` as its jsonb text).
#[derive(Debug, sqlx::FromRow)]
pub struct OverlayVersionRow {
    pub id: i64,
    pub account_id: i64,
    pub lti_overlay_id: i64,
    pub created_by_id: Option<i64>,
    pub diff: String,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub root_account_id: i64,
    pub caused_by_reset: bool,
}

/// `overlay.lti_overlay_versions.limit(n)` (no order, as `overlay_history`
/// sends it), or `.order(created_at: :desc).limit(n)` for the registration
/// JSON's `versions`.
pub async fn overlay_versions(pool: &PgPool, overlay_id: i64, newest_first: bool, limit: i64) -> Result<Vec<OverlayVersionRow>, sqlx::Error> {
    let order = if newest_first { " ORDER BY created_at DESC" } else { "" };
    sqlx::query_as(&format!(
        "SELECT id, account_id, lti_overlay_id, created_by_id, diff::text AS diff, created_at, updated_at, root_account_id, caused_by_reset \
         FROM public.lti_overlay_versions WHERE lti_overlay_id = $1{order} LIMIT $2"
    ))
    .bind(overlay_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// `Lti::Overlay#create_version`'s `lti_overlay_versions.create!` for a
/// reset (`caused_by_reset: true`).
pub async fn insert_reset_version(
    db: &mut sqlx::PgConnection,
    account_id: i64,
    overlay_id: i64,
    created_by_id: i64,
    diff: &str,
    root_account_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO public.lti_overlay_versions (account_id, lti_overlay_id, created_by_id, diff, created_at, updated_at, root_account_id, caused_by_reset) \
         VALUES ($1, $2, $3, $4::jsonb, $5, $5, $6, TRUE)",
    )
    .bind(account_id)
    .bind(overlay_id)
    .bind(created_by_id)
    .bind(diff)
    .bind(now)
    .bind(root_account_id)
    .execute(db)
    .await?;
    Ok(())
}

/// `overlay.update!(data: {}, updated_by:)`: the changed columns and
/// `updated_at`.
pub async fn reset_overlay(db: &mut sqlx::PgConnection, id: i64, clear_data: bool, updated_by_id: i64, now: chrono::NaiveDateTime) -> Result<(), sqlx::Error> {
    let data = if clear_data { ", data = '{}'" } else { "" };
    sqlx::query(&format!("UPDATE public.lti_overlays SET updated_by_id = $2{data}, updated_at = $3 WHERE id = $1"))
        .bind(id)
        .bind(updated_by_id)
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

/// An `lti_registration_history_entries` row (jsonb columns as text).
#[derive(Debug, sqlx::FromRow)]
pub struct HistoryEntryRow {
    pub id: i64,
    pub root_account_id: i64,
    pub lti_registration_id: i64,
    pub created_by_id: Option<i64>,
    pub diff: Option<String>,
    pub update_type: Option<String>,
    pub comment: Option<String>,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub old_configuration: Option<String>,
    pub new_configuration: Option<String>,
    pub old_context_controls: Option<String>,
    pub new_context_controls: Option<String>,
}

/// `RegistrationHistoryEntry.for_lti_registration(registration, account)
/// .where(root_account:).order(created_at: :desc, id: :desc)`, the first
/// `limit` rows.
pub async fn history_entries(pool: &PgPool, registration_id: i64, templates: bool, root_account_id: i64, limit: i64) -> Result<Vec<HistoryEntryRow>, sqlx::Error> {
    let col = if templates { "app_id" } else { "lti_registration_id" };
    sqlx::query_as(&format!(
        "SELECT id, root_account_id, lti_registration_id, created_by_id, diff::text AS diff, update_type, comment, created_at, updated_at, \
         old_configuration::text AS old_configuration, new_configuration::text AS new_configuration, \
         old_context_controls::text AS old_context_controls, new_context_controls::text AS new_context_controls \
         FROM public.lti_registration_history_entries WHERE {col} = $1 AND root_account_id = $2 \
         ORDER BY created_at DESC, id DESC, created_at, id LIMIT $3"
    ))
    .bind(registration_id)
    .bind(root_account_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

#[derive(sqlx::FromRow, Clone, Debug)]
pub struct UpdateRequestRow {
    pub id: i64,
    pub root_account_id: i64,
    pub lti_registration_id: i64,
    pub uuid: Option<String>,
    pub reinstall: bool,
    pub tool_initiated: bool,
    pub comment: Option<String>,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub accepted_at: Option<chrono::NaiveDate>,
    pub rejected_at: Option<chrono::NaiveDate>,
    pub lti_ims_registration: Option<String>,
    pub canvas_lti_configuration: Option<String>,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
}

const UPDATE_REQUEST_COLS: &str = "id, root_account_id, lti_registration_id, uuid::text AS uuid, reinstall, tool_initiated, comment, \
     created_at, updated_at, accepted_at, rejected_at, lti_ims_registration::text AS lti_ims_registration, \
     canvas_lti_configuration::text AS canvas_lti_configuration, created_by_id, updated_by_id";

/// `Lti::RegistrationUpdateRequest.find_by(id:, lti_registration:)`; with
/// `active` only the pending ones.
pub async fn update_request(pool: &PgPool, id: i64, registration_id: Option<i64>, active: bool) -> Result<Option<UpdateRequestRow>, sqlx::Error> {
    let pending = if active { " AND accepted_at IS NULL AND rejected_at IS NULL" } else { "" };
    sqlx::query_as(&format!(
        "SELECT {UPDATE_REQUEST_COLS} FROM public.lti_registration_update_requests WHERE id = $1 AND ($2::bigint IS NULL OR lti_registration_id = $2){pending} LIMIT 1"
    ))
    .bind(id)
    .bind(registration_id)
    .fetch_optional(pool)
    .await
}

/// `where(lti_registration_id:).order(created_at: :desc)`, the first two
/// (to see a tie).
pub async fn newest_update_requests(pool: &PgPool, registration_id: i64) -> Result<Vec<UpdateRequestRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {UPDATE_REQUEST_COLS} FROM public.lti_registration_update_requests WHERE lti_registration_id = $1 ORDER BY created_at DESC LIMIT 2"
    ))
    .bind(registration_id)
    .fetch_all(pool)
    .await
}

/// `RegistrationUpdateRequest#most_recent?`'s query:
/// `where(lti_registration_id:).order(created_at: :desc).first`, the same
/// SQL so Postgres breaks a `created_at` tie the same way.
pub async fn most_recent_update_request(pool: &PgPool, registration_id: i64) -> Result<Option<UpdateRequestRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {UPDATE_REQUEST_COLS} FROM public.lti_registration_update_requests WHERE lti_registration_id = $1 ORDER BY created_at DESC LIMIT 1"
    ))
    .bind(registration_id)
    .fetch_optional(pool)
    .await
}

/// `Lti::RegistrationAccountBinding.active.find_by(account:, registration:)` exists.
pub async fn active_binding_exists(pool: &PgPool, registration_id: i64, account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.lti_registration_account_bindings WHERE account_id = $1 AND registration_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(account_id)
    .bind(registration_id)
    .fetch_one(pool)
    .await
}

/// `update!(rejected_at: Time.current)`: the date in the request's zone.
pub async fn reject_update_request(pool: &PgPool, id: i64, today: chrono::NaiveDate, now: chrono::NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.lti_registration_update_requests SET rejected_at = $1, updated_at = $2 WHERE id = $3")
        .bind(today)
        .bind(now)
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

/// `rab.developer_key_account_binding_id`.
pub async fn binding_dkab_id(pool: &PgPool, binding_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT developer_key_account_binding_id FROM public.lti_registration_account_bindings WHERE id = $1")
        .bind(binding_id)
        .fetch_one(pool)
        .await
}

/// A `developer_key_account_bindings` row and what its `after_update
/// :update_tools!` reads off the key.
#[derive(Debug, sqlx::FromRow)]
pub struct DkabRow {
    pub id: i64,
    pub account_id: i64,
    pub workflow_state: String,
    pub root_account_id: Option<i64>,
    pub developer_key_id: i64,
    pub key_name: Option<String>,
    pub key_account_id: Option<i64>,
    /// `developer_key.tool_configuration.present?` (any state)
    pub has_tool_configuration: bool,
}

/// DeveloperKeyAccountBinding#destroy runs set_root_account before saving.
pub async fn delete_dkab_with_root(
    db: &mut sqlx::PgConnection,
    id: i64,
    root: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.developer_key_account_bindings SET workflow_state='deleted',
        root_account_id=COALESCE(root_account_id,$2),updated_at=$3 WHERE id=$1",
    )
    .bind(id)
    .bind(root)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn dkab(pool: &PgPool, id: i64) -> Result<Option<DkabRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT b.id, b.account_id, b.workflow_state, b.root_account_id, b.developer_key_id, k.name AS key_name, k.account_id AS key_account_id, \
         EXISTS (SELECT 1 FROM public.lti_tool_configurations c WHERE c.developer_key_id = k.id) AS has_tool_configuration \
         FROM public.developer_key_account_bindings b JOIN public.developer_keys k ON k.id = b.developer_key_id WHERE b.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `registration.local_copies.find_by(template_registration:, account:)`
/// (any state): its id and state.
pub async fn local_copy(pool: &PgPool, template_id: i64, account_id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM public.lti_registrations WHERE template_registration_id = $1 AND account_id = $2 LIMIT 1",
    )
    .bind(template_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

/// Canvas::Errors.capture_exception with a string, outside the transaction.
pub async fn report_missing_copy(
    pool: &PgPool,
    category: &str,
    email: &str,
    data: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO public.error_reports (category, email, data, created_at, updated_at) VALUES ($1, $2, $3, $4, $4)")
        .bind(category)
        .bind(email)
        .bind(data)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// What `Lti::Registration#destroy_associations` reaches from a
/// registration: its `manual_configuration` (id, state), whether it has an
/// `ims_registration` or a binding not yet deleted, and its deployments in
/// any state (`app_deployments` with templates).
pub struct Associations {
    pub tool_configuration: Option<(i64, String)>,
    pub has_ims_registration: bool,
    pub has_live_binding: bool,
    pub deployment_ids: Vec<i64>,
}

pub async fn associations(pool: &PgPool, registration_id: i64, templates: bool) -> Result<Associations, sqlx::Error> {
    let tool_configuration = sqlx::query_as("SELECT id, workflow_state FROM public.lti_tool_configurations WHERE lti_registration_id = $1 LIMIT 1")
        .bind(registration_id)
        .fetch_optional(pool)
        .await?;
    let has_ims_registration = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.lti_ims_registrations WHERE lti_registration_id = $1)")
        .bind(registration_id)
        .fetch_one(pool)
        .await?;
    let has_live_binding = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.lti_registration_account_bindings WHERE registration_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(registration_id)
    .fetch_one(pool)
    .await?;
    let column = if templates { "app_id" } else { "lti_registration_id" };
    let deployment_ids = sqlx::query_scalar(&format!("SELECT id FROM public.context_external_tools WHERE {column} = $1 ORDER BY id"))
        .bind(registration_id)
        .fetch_all(pool)
        .await?;
    Ok(Associations { tool_configuration, has_ims_registration, has_live_binding, deployment_ids })
}

/// A soft delete's `save!` that changes only the state: `workflow_state`
/// `deleted` and `updated_at`. `table` is one of this module's own.
pub async fn mark_deleted(db: &mut sqlx::PgConnection, table: Deletable, id: i64, now: chrono::NaiveDateTime) -> Result<(), sqlx::Error> {
    let table = match table {
        Deletable::RegistrationAccountBinding => "lti_registration_account_bindings",
        Deletable::DeveloperKeyAccountBinding => "developer_key_account_bindings",
        Deletable::ToolConfiguration => "lti_tool_configurations",
        Deletable::Registration => "lti_registrations",
    };
    sqlx::query(&format!("UPDATE public.{table} SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1"))
        .bind(id)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

#[derive(Clone, Copy, Debug)]
pub enum Deletable {
    RegistrationAccountBinding,
    DeveloperKeyAccountBinding,
    ToolConfiguration,
    Registration,
}

// ============================================================================
// Registration services writes (create, update, install_from_template, apply,
// deployments#create)
// ============================================================================

pub struct NewRegistration<'a> {
    pub account_id: i64,
    pub root_account_id: i64,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
    pub name: &'a str,
    pub admin_nickname: Option<&'a str>,
    pub vendor: Option<&'a str>,
    pub description: Option<&'a str>,
    pub workflow_state: &'a str,
    pub lock_deploying: bool,
    pub template_registration_id: Option<i64>,
    pub internal_service: bool,
}

pub async fn insert_registration(
    db: impl sqlx::PgExecutor<'_>,
    r: &NewRegistration<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_registrations
           (account_id, root_account_id, created_by_id, updated_by_id, name, admin_nickname, vendor,
            description, workflow_state, lock_deploying, template_registration_id, internal_service,
            created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $13)
         RETURNING id",
    )
    .bind(r.account_id)
    .bind(r.root_account_id)
    .bind(r.created_by_id)
    .bind(r.updated_by_id)
    .bind(r.name)
    .bind(r.admin_nickname)
    .bind(r.vendor)
    .bind(r.description)
    .bind(r.workflow_state)
    .bind(r.lock_deploying)
    .bind(r.template_registration_id)
    .bind(r.internal_service)
    .bind(now)
    .fetch_one(db)
    .await
}

pub struct RegistrationPatch<'a> {
    pub name: &'a str,
    pub admin_nickname: Option<&'a str>,
    pub vendor: Option<&'a str>,
    pub description: Option<&'a str>,
    pub workflow_state: &'a str,
    pub lock_deploying: bool,
    pub updated_by_id: Option<i64>,
}

pub async fn update_registration(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    p: &RegistrationPatch<'_>,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.lti_registrations
         SET name = $2, admin_nickname = $3, vendor = $4, description = $5,
             workflow_state = $6, lock_deploying = $7, updated_by_id = $8, updated_at = $9
         WHERE id = $1
           AND (name IS DISTINCT FROM $2 OR admin_nickname IS DISTINCT FROM $3
                OR vendor IS DISTINCT FROM $4 OR description IS DISTINCT FROM $5
                OR workflow_state IS DISTINCT FROM $6 OR lock_deploying IS DISTINCT FROM $7
                OR updated_by_id IS DISTINCT FROM $8)",
    )
    .bind(id)
    .bind(p.name)
    .bind(p.admin_nickname)
    .bind(p.vendor)
    .bind(p.description)
    .bind(p.workflow_state)
    .bind(p.lock_deploying)
    .bind(p.updated_by_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

pub async fn update_registration_workflow_state(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    workflow_state: &str,
    updated_by_id: Option<Option<i64>>,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = match updated_by_id {
        Some(uid) => {
            sqlx::query(
                "UPDATE public.lti_registrations
                 SET workflow_state = $2, updated_by_id = $3, updated_at = $4
                 WHERE id = $1 AND (workflow_state IS DISTINCT FROM $2 OR updated_by_id IS DISTINCT FROM $3)",
            )
            .bind(id)
            .bind(workflow_state)
            .bind(uid)
            .bind(now)
            .execute(db)
            .await?
        }
        None => {
            sqlx::query(
                "UPDATE public.lti_registrations
                 SET workflow_state = $2, updated_at = $3
                 WHERE id = $1 AND workflow_state IS DISTINCT FROM $2",
            )
            .bind(id)
            .bind(workflow_state)
            .bind(now)
            .execute(db)
            .await?
        }
    };
    Ok(r.rows_affected())
}

/// Active local copy of a template registration in `account_id`.
pub async fn active_local_copy_id(
    db: impl sqlx::PgExecutor<'_>,
    template_id: i64,
    account_id: i64,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM public.lti_registrations
         WHERE template_registration_id = $1 AND account_id = $2 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(template_id)
    .bind(account_id)
    .fetch_optional(db)
    .await
}

pub struct NewLtiDeveloperKey<'a> {
    pub account_id: Option<i64>,
    pub root_account_id: i64,
    pub lti_registration_id: i64,
    pub name: Option<&'a str>,
    pub icon_url: Option<&'a str>,
    pub email: Option<&'a str>,
    pub notes: Option<&'a str>,
    pub test_cluster_only: bool,
    pub client_credentials_audience: Option<&'a str>,
    pub public_jwk: Option<&'a str>,
    pub public_jwk_url: Option<&'a str>,
    pub redirect_uris: &'a [String],
    pub oidc_initiation_url: Option<&'a str>,
    pub scopes: Option<&'a str>,
    pub visible: bool,
    pub require_scopes: bool,
    pub api_key: &'a str,
}

pub async fn insert_lti_developer_key(
    db: impl sqlx::PgExecutor<'_>,
    k: &NewLtiDeveloperKey<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.developer_keys
           (account_id, root_account_id, lti_registration_id, name, icon_url, email, notes,
            test_cluster_only, client_credentials_audience, public_jwk, public_jwk_url,
            redirect_uris, oidc_initiation_url, scopes, visible, require_scopes, api_key,
            workflow_state, is_lti_key, auto_expire_tokens, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::jsonb, $11, $12, $13, $14, $15, $16, $17,
                 'active', TRUE, TRUE, $18, $18)
         RETURNING id",
    )
    .bind(k.account_id)
    .bind(k.root_account_id)
    .bind(k.lti_registration_id)
    .bind(k.name)
    .bind(k.icon_url)
    .bind(k.email)
    .bind(k.notes)
    .bind(k.test_cluster_only)
    .bind(k.client_credentials_audience)
    .bind(k.public_jwk)
    .bind(k.public_jwk_url)
    .bind(k.redirect_uris)
    .bind(k.oidc_initiation_url)
    .bind(k.scopes)
    .bind(k.visible)
    .bind(k.require_scopes)
    .bind(k.api_key)
    .bind(now)
    .fetch_one(db)
    .await
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct DeveloperKeyFull {
    pub id: i64,
    pub account_id: Option<i64>,
    pub root_account_id: i64,
    pub email: Option<String>,
    pub notes: Option<String>,
    pub test_cluster_only: bool,
    pub client_credentials_audience: Option<String>,
    pub user_name: Option<String>,
    pub name: Option<String>,
    pub redirect_uri: Option<String>,
    pub redirect_uris: Vec<String>,
    pub icon_url: Option<String>,
    pub vendor_code: Option<String>,
    pub public_jwk: Option<String>,
    pub oidc_initiation_url: Option<String>,
    pub public_jwk_url: Option<String>,
    pub scopes: Option<String>,
    pub require_scopes: bool,
    pub is_lti_key: bool,
    pub unified_tool_id: Option<String>,
    pub workflow_state: String,
    pub has_tool_configuration: bool,
}

pub async fn developer_key_full(db: impl sqlx::PgExecutor<'_>, id: i64) -> Result<Option<DeveloperKeyFull>, sqlx::Error> {
    sqlx::query_as(
        "SELECT k.id, k.account_id, k.root_account_id, k.email, k.notes, k.test_cluster_only,
                k.client_credentials_audience, k.user_name, k.name, k.redirect_uri,
                k.redirect_uris::text[] AS redirect_uris, k.icon_url, k.vendor_code,
                k.public_jwk::text AS public_jwk, k.oidc_initiation_url, k.public_jwk_url, k.scopes,
                k.require_scopes, k.is_lti_key, k.unified_tool_id, k.workflow_state,
                (EXISTS (SELECT 1 FROM public.lti_tool_configurations c WHERE c.developer_key_id = k.id)
                 OR EXISTS (SELECT 1 FROM public.lti_ims_registrations r WHERE r.developer_key_id = k.id)) AS has_tool_configuration
         FROM public.developer_keys k WHERE k.id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

pub struct DeveloperKeyUpdate<'a> {
    pub name: Option<&'a str>,
    pub icon_url: Option<&'a str>,
    pub email: Option<&'a str>,
    pub notes: Option<&'a str>,
    pub test_cluster_only: bool,
    pub client_credentials_audience: Option<&'a str>,
    pub oidc_initiation_url: Option<&'a str>,
    pub public_jwk: Option<&'a str>,
    pub public_jwk_url: Option<&'a str>,
    pub redirect_uris: &'a [String],
    pub scopes: Option<&'a str>,
    pub require_scopes: bool,
}

pub async fn update_lti_developer_key(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    u: &DeveloperKeyUpdate<'_>,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.developer_keys
         SET name = $2, icon_url = $3, email = $4, notes = $5, test_cluster_only = $6,
             client_credentials_audience = $7, oidc_initiation_url = $8, public_jwk = $9::jsonb,
             public_jwk_url = $10, redirect_uris = $11, scopes = $12, require_scopes = $13, updated_at = $14
         WHERE id = $1
           AND (name IS DISTINCT FROM $2 OR icon_url IS DISTINCT FROM $3
                OR email IS DISTINCT FROM $4 OR notes IS DISTINCT FROM $5
                OR test_cluster_only IS DISTINCT FROM $6
                OR client_credentials_audience IS DISTINCT FROM $7
                OR oidc_initiation_url IS DISTINCT FROM $8 OR public_jwk IS DISTINCT FROM $9::jsonb
                OR public_jwk_url IS DISTINCT FROM $10 OR redirect_uris::text[] IS DISTINCT FROM $11
                OR scopes IS DISTINCT FROM $12 OR require_scopes IS DISTINCT FROM $13)",
    )
    .bind(id)
    .bind(u.name)
    .bind(u.icon_url)
    .bind(u.email)
    .bind(u.notes)
    .bind(u.test_cluster_only)
    .bind(u.client_credentials_audience)
    .bind(u.oidc_initiation_url)
    .bind(u.public_jwk)
    .bind(u.public_jwk_url)
    .bind(u.redirect_uris)
    .bind(u.scopes)
    .bind(u.require_scopes)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

pub async fn delete_active_access_tokens(db: impl sqlx::PgExecutor<'_>, developer_key_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM public.access_tokens WHERE developer_key_id = $1 AND workflow_state = 'active'")
        .bind(developer_key_id)
        .execute(db)
        .await
        .map(drop)
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct ToolConfigFull {
    pub id: i64,
    pub developer_key_id: Option<i64>,
    pub lti_registration_id: Option<i64>,
    pub unified_tool_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub domain: Option<String>,
    pub tool_id: Option<String>,
    pub privacy_level: Option<String>,
    pub target_link_uri: Option<String>,
    pub oidc_initiation_url: Option<String>,
    pub oidc_initiation_urls: String,
    pub public_jwk_url: Option<String>,
    pub public_jwk: Option<String>,
    pub custom_fields: String,
    pub scopes: Vec<String>,
    pub redirect_uris: Vec<String>,
    pub launch_settings: String,
    pub placements: String,
    pub disabled_placements: Option<Vec<String>>,
    pub workflow_state: String,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
}

const TOOL_CONFIG_FULL_COLS: &str = "id, developer_key_id, lti_registration_id, unified_tool_id, title, description, domain,
    tool_id, privacy_level, target_link_uri, oidc_initiation_url,
    oidc_initiation_urls::text AS oidc_initiation_urls, public_jwk_url,
    public_jwk::text AS public_jwk, custom_fields::text AS custom_fields,
    scopes::text[] AS scopes, redirect_uris::text[] AS redirect_uris,
    launch_settings::text AS launch_settings, placements::text AS placements,
    disabled_placements::text[] AS disabled_placements, workflow_state, created_at, updated_at";

pub async fn tool_config_for_registration(
    db: impl sqlx::PgExecutor<'_>,
    registration_id: i64,
) -> Result<Option<ToolConfigFull>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TOOL_CONFIG_FULL_COLS} FROM public.lti_tool_configurations WHERE lti_registration_id = $1 LIMIT 1"
    ))
    .bind(registration_id)
    .fetch_optional(db)
    .await
}

pub struct ToolConfigWrite<'a> {
    pub developer_key_id: Option<i64>,
    pub lti_registration_id: i64,
    pub unified_tool_id: Option<&'a str>,
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub domain: Option<&'a str>,
    pub tool_id: Option<&'a str>,
    pub privacy_level: Option<&'a str>,
    pub target_link_uri: Option<&'a str>,
    pub oidc_initiation_url: Option<&'a str>,
    pub oidc_initiation_urls: &'a str,
    pub public_jwk_url: Option<&'a str>,
    pub public_jwk: Option<&'a str>,
    pub custom_fields: &'a str,
    pub scopes: &'a [String],
    pub redirect_uris: &'a [String],
    pub launch_settings: &'a str,
    pub placements: &'a str,
}

pub async fn insert_tool_config(
    db: impl sqlx::PgExecutor<'_>,
    c: &ToolConfigWrite<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_tool_configurations
           (developer_key_id, lti_registration_id, unified_tool_id, title, description, domain, tool_id,
            privacy_level, target_link_uri, oidc_initiation_url, oidc_initiation_urls, public_jwk_url,
            public_jwk, custom_fields, scopes, redirect_uris, launch_settings, placements,
            workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::jsonb, $12, $13::jsonb, $14::jsonb,
                 $15, $16, $17::jsonb, $18::jsonb, 'active', $19, $19)
         RETURNING id",
    )
    .bind(c.developer_key_id)
    .bind(c.lti_registration_id)
    .bind(c.unified_tool_id)
    .bind(c.title)
    .bind(c.description)
    .bind(c.domain)
    .bind(c.tool_id)
    .bind(c.privacy_level)
    .bind(c.target_link_uri)
    .bind(c.oidc_initiation_url)
    .bind(c.oidc_initiation_urls)
    .bind(c.public_jwk_url)
    .bind(c.public_jwk)
    .bind(c.custom_fields)
    .bind(c.scopes)
    .bind(c.redirect_uris)
    .bind(c.launch_settings)
    .bind(c.placements)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn update_tool_config(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    c: &ToolConfigWrite<'_>,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.lti_tool_configurations
         SET title = $2, description = $3, domain = $4, tool_id = $5, privacy_level = $6,
             target_link_uri = $7, oidc_initiation_url = $8, oidc_initiation_urls = $9::jsonb,
             public_jwk_url = $10, public_jwk = $11::jsonb, custom_fields = $12::jsonb,
             scopes = $13, redirect_uris = $14, launch_settings = $15::jsonb,
             placements = $16::jsonb, updated_at = $17
         WHERE id = $1
           AND (title IS DISTINCT FROM $2 OR description IS DISTINCT FROM $3
                OR domain IS DISTINCT FROM $4 OR tool_id IS DISTINCT FROM $5
                OR privacy_level IS DISTINCT FROM $6 OR target_link_uri IS DISTINCT FROM $7
                OR oidc_initiation_url IS DISTINCT FROM $8 OR oidc_initiation_urls IS DISTINCT FROM $9::jsonb
                OR public_jwk_url IS DISTINCT FROM $10 OR public_jwk IS DISTINCT FROM $11::jsonb
                OR custom_fields IS DISTINCT FROM $12::jsonb OR scopes::text[] IS DISTINCT FROM $13
                OR redirect_uris::text[] IS DISTINCT FROM $14 OR launch_settings IS DISTINCT FROM $15::jsonb
                OR placements IS DISTINCT FROM $16::jsonb)",
    )
    .bind(id)
    .bind(c.title)
    .bind(c.description)
    .bind(c.domain)
    .bind(c.tool_id)
    .bind(c.privacy_level)
    .bind(c.target_link_uri)
    .bind(c.oidc_initiation_url)
    .bind(c.oidc_initiation_urls)
    .bind(c.public_jwk_url)
    .bind(c.public_jwk)
    .bind(c.custom_fields)
    .bind(c.scopes)
    .bind(c.redirect_uris)
    .bind(c.launch_settings)
    .bind(c.placements)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

pub struct ImsRegistrationUpdate<'a> {
    pub client_name: &'a str,
    pub jwks_uri: &'a str,
    pub initiate_login_uri: &'a str,
    pub redirect_uris: &'a [String],
    pub lti_tool_configuration: &'a str,
    pub scopes: &'a [String],
    pub logo_uri: Option<&'a str>,
    pub client_uri: Option<&'a str>,
    pub tos_uri: Option<&'a str>,
    pub policy_uri: Option<&'a str>,
}

pub async fn update_ims_registration(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    u: &ImsRegistrationUpdate<'_>,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.lti_ims_registrations
         SET client_name = $2, jwks_uri = $3, initiate_login_uri = $4, redirect_uris = $5,
             lti_tool_configuration = $6::jsonb, scopes = $7, logo_uri = $8,
             client_uri = $9, tos_uri = $10, policy_uri = $11, updated_at = $12
         WHERE id = $1",
    )
    .bind(id)
    .bind(u.client_name)
    .bind(u.jwks_uri)
    .bind(u.initiate_login_uri)
    .bind(u.redirect_uris)
    .bind(u.lti_tool_configuration)
    .bind(u.scopes)
    .bind(u.logo_uri)
    .bind(u.client_uri)
    .bind(u.tos_uri)
    .bind(u.policy_uri)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

pub async fn ims_unified_tool_id(db: impl sqlx::PgExecutor<'_>, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT unified_tool_id FROM public.lti_ims_registrations WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
        .map(Option::flatten)
}

pub async fn accept_update_request(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    today: chrono::NaiveDate,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.lti_registration_update_requests SET accepted_at = $1, updated_at = $2 WHERE id = $3")
        .bind(today)
        .bind(now)
        .bind(id)
        .execute(db)
        .await
        .map(drop)
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct RegBindingState {
    pub id: i64,
    pub workflow_state: String,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
    pub developer_key_account_binding_id: Option<i64>,
}

pub async fn find_reg_binding(
    db: impl sqlx::PgExecutor<'_>,
    registration_id: i64,
    account_id: i64,
) -> Result<Option<RegBindingState>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, created_by_id, updated_by_id, developer_key_account_binding_id
         FROM public.lti_registration_account_bindings
         WHERE registration_id = $1 AND account_id = $2 LIMIT 1",
    )
    .bind(registration_id)
    .bind(account_id)
    .fetch_optional(db)
    .await
}

pub async fn insert_reg_binding(
    db: impl sqlx::PgExecutor<'_>,
    registration_id: i64,
    account_id: i64,
    root_account_id: i64,
    created_by_id: Option<i64>,
    updated_by_id: Option<i64>,
    workflow_state: &str,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_registration_account_bindings
           (registration_id, account_id, root_account_id, created_by_id, updated_by_id,
            workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7)
         RETURNING id",
    )
    .bind(registration_id)
    .bind(account_id)
    .bind(root_account_id)
    .bind(created_by_id)
    .bind(updated_by_id)
    .bind(workflow_state)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn update_reg_binding(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    created_by_id: Option<i64>,
    updated_by_id: Option<i64>,
    workflow_state: &str,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.lti_registration_account_bindings
         SET created_by_id = $2, updated_by_id = $3, workflow_state = $4, updated_at = $5
         WHERE id = $1
           AND (created_by_id IS DISTINCT FROM $2 OR updated_by_id IS DISTINCT FROM $3
                OR workflow_state IS DISTINCT FROM $4)",
    )
    .bind(id)
    .bind(created_by_id)
    .bind(updated_by_id)
    .bind(workflow_state)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

pub async fn set_reg_binding_dkab_id(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    dkab_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.lti_registration_account_bindings
         SET developer_key_account_binding_id = $2, updated_at = $3
         WHERE id = $1 AND developer_key_account_binding_id IS DISTINCT FROM $2",
    )
    .bind(id)
    .bind(dkab_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

pub async fn find_dkab_for(
    db: impl sqlx::PgExecutor<'_>,
    developer_key_id: i64,
    account_id: i64,
) -> Result<Option<DkabRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT b.id, b.account_id, b.workflow_state, b.root_account_id, b.developer_key_id,
                k.name AS key_name, k.account_id AS key_account_id,
                (EXISTS (SELECT 1 FROM public.lti_tool_configurations c WHERE c.developer_key_id = k.id)
                 OR EXISTS (SELECT 1 FROM public.lti_ims_registrations r WHERE r.developer_key_id = k.id)) AS has_tool_configuration
         FROM public.developer_key_account_bindings b
         JOIN public.developer_keys k ON k.id = b.developer_key_id
         WHERE b.developer_key_id = $1 AND b.account_id = $2 LIMIT 1",
    )
    .bind(developer_key_id)
    .bind(account_id)
    .fetch_optional(db)
    .await
}

pub async fn insert_dkab(
    db: impl sqlx::PgExecutor<'_>,
    developer_key_id: i64,
    account_id: i64,
    root_account_id: i64,
    workflow_state: &str,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.developer_key_account_bindings
           (developer_key_id, account_id, root_account_id, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         RETURNING id",
    )
    .bind(developer_key_id)
    .bind(account_id)
    .bind(root_account_id)
    .bind(workflow_state)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn update_dkab_state(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    workflow_state: &str,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.developer_key_account_bindings
         SET workflow_state = $2, updated_at = $3
         WHERE id = $1 AND workflow_state IS DISTINCT FROM $2",
    )
    .bind(id)
    .bind(workflow_state)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct OverlayState {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub updated_by_id: Option<i64>,
    pub data: String,
}

pub async fn find_overlay(
    db: impl sqlx::PgExecutor<'_>,
    registration_id: i64,
    account_id: i64,
) -> Result<Option<OverlayState>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, updated_by_id, data::text AS data
         FROM public.lti_overlays
         WHERE registration_id = $1 AND account_id = $2 LIMIT 1",
    )
    .bind(registration_id)
    .bind(account_id)
    .fetch_optional(db)
    .await
}

pub async fn insert_overlay(
    db: impl sqlx::PgExecutor<'_>,
    registration_id: i64,
    account_id: i64,
    root_account_id: i64,
    updated_by_id: Option<i64>,
    data_json: &str,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_overlays
           (registration_id, account_id, root_account_id, updated_by_id, data, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5::jsonb, 'active', $6, $6)
         RETURNING id",
    )
    .bind(registration_id)
    .bind(account_id)
    .bind(root_account_id)
    .bind(updated_by_id)
    .bind(data_json)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn update_overlay(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    updated_by_id: Option<i64>,
    data_json: &str,
    now: chrono::NaiveDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "UPDATE public.lti_overlays
         SET updated_by_id = $2, data = $3::jsonb, updated_at = $4
         WHERE id = $1 AND (updated_by_id IS DISTINCT FROM $2 OR data IS DISTINCT FROM $3::jsonb)",
    )
    .bind(id)
    .bind(updated_by_id)
    .bind(data_json)
    .bind(now)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

pub async fn insert_overlay_version(
    db: impl sqlx::PgExecutor<'_>,
    account_id: i64,
    overlay_id: i64,
    created_by_id: Option<i64>,
    diff_json: &str,
    root_account_id: i64,
    caused_by_reset: bool,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_overlay_versions
           (account_id, lti_overlay_id, created_by_id, diff, created_at, updated_at, root_account_id, caused_by_reset)
         VALUES ($1, $2, $3, $4::jsonb, $5, $5, $6, $7)
         RETURNING id",
    )
    .bind(account_id)
    .bind(overlay_id)
    .bind(created_by_id)
    .bind(diff_json)
    .bind(now)
    .bind(root_account_id)
    .bind(caused_by_reset)
    .fetch_one(db)
    .await
}

pub struct NewLtiDeployment<'a> {
    pub context_type: &'a str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub tool_id: Option<&'a str>,
    pub url: Option<&'a str>,
    pub domain: Option<&'a str>,
    pub consumer_key: &'a str,
    pub shared_secret: &'a str,
    pub workflow_state: &'a str,
    pub settings: Option<&'a str>,
    pub not_selectable: bool,
    pub identity_hash: &'a str,
    pub lti_version: &'a str,
    pub unified_tool_id: Option<&'a str>,
    pub developer_key_id: Option<i64>,
    pub lti_registration_id: i64,
    pub app_id: Option<i64>,
}

pub async fn insert_lti_deployment(
    db: impl sqlx::PgExecutor<'_>,
    t: &NewLtiDeployment<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.context_external_tools
           (context_type, context_id, root_account_id, name, description, tool_id, url, domain,
            consumer_key, shared_secret, workflow_state, settings, not_selectable,
            allow_membership_service_access, is_rce_favorite, identity_hash, lti_version,
            unified_tool_id, developer_key_id, lti_registration_id, app_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, FALSE, FALSE,
                 $14, $15, $16, $17, $18, $19, $20, $20)
         RETURNING id",
    )
    .bind(t.context_type)
    .bind(t.context_id)
    .bind(t.root_account_id)
    .bind(t.name)
    .bind(t.description)
    .bind(t.tool_id)
    .bind(t.url)
    .bind(t.domain)
    .bind(t.consumer_key)
    .bind(t.shared_secret)
    .bind(t.workflow_state)
    .bind(t.settings)
    .bind(t.not_selectable)
    .bind(t.identity_hash)
    .bind(t.lti_version)
    .bind(t.unified_tool_id)
    .bind(t.developer_key_id)
    .bind(t.lti_registration_id)
    .bind(t.app_id)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn insert_control_opt_app(
    db: impl sqlx::PgExecutor<'_>,
    available: bool,
    path: &str,
    deployment_id: i64,
    registration_id: i64,
    account_id: Option<i64>,
    course_id: Option<i64>,
    created_by_id: Option<i64>,
    updated_by_id: Option<i64>,
    root_account_id: i64,
    app_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_context_controls (available, path, deployment_id, registration_id, account_id, course_id, \
           created_by_id, updated_by_id, created_at, updated_at, root_account_id, app_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9, $10, $11) RETURNING id",
    )
    .bind(available)
    .bind(path)
    .bind(deployment_id)
    .bind(registration_id)
    .bind(account_id)
    .bind(course_id)
    .bind(created_by_id)
    .bind(updated_by_id)
    .bind(now)
    .bind(root_account_id)
    .bind(app_id)
    .fetch_one(db)
    .await
}

pub async fn insert_history_entry_tx(
    db: impl sqlx::PgExecutor<'_>,
    h: &crate::lti_gates_rows::NewHistoryEntry<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_registration_history_entries
           (root_account_id, lti_registration_id, created_by_id, diff, update_type, comment, created_at, updated_at,
            old_configuration, new_configuration, old_context_controls, new_context_controls, app_id)
         VALUES ($1, $2, $3, $4::jsonb, $5, $6, $7, $7, $8::jsonb, $9::jsonb, $10::jsonb, $11::jsonb, $12)
         RETURNING id",
    )
    .bind(h.root_account_id)
    .bind(h.lti_registration_id)
    .bind(h.created_by_id)
    .bind(h.diff)
    .bind(h.update_type)
    .bind(h.comment)
    .bind(now)
    .bind(h.old_configuration)
    .bind(h.new_configuration)
    .bind(h.old_context_controls)
    .bind(h.new_context_controls)
    .bind(h.app_id)
    .fetch_one(db)
    .await
}

// ============================================================================
// Batch 3 & 4 helpers: tool_configurations_api, dynamic_registration, destroy,
// history pagination, NavigationCache
// ============================================================================

#[derive(Clone, Debug, sqlx::FromRow)]
struct ImsWithMeta {
    id: i64,
    lti_tool_configuration: String,
    developer_key_id: i64,
    redirect_uris: Vec<String>,
    initiate_login_uri: String,
    client_name: String,
    jwks_uri: String,
    logo_uri: Option<String>,
    contacts: Vec<String>,
    client_uri: Option<String>,
    policy_uri: Option<String>,
    tos_uri: Option<String>,
    scopes: Vec<String>,
    created_at: chrono::NaiveDateTime,
    updated_at: chrono::NaiveDateTime,
    guid: Option<String>,
    lti_registration_id: Option<i64>,
    registration_url: Option<String>,
    workflow_state: String,
    root_account_id: i64,
}

impl ImsWithMeta {
    fn into_parts(self) -> (crate::dev_keys_lti::ImsRegistration, String, i64) {
        (
            crate::dev_keys_lti::ImsRegistration {
                id: self.id,
                lti_tool_configuration: self.lti_tool_configuration,
                developer_key_id: self.developer_key_id,
                redirect_uris: self.redirect_uris,
                initiate_login_uri: self.initiate_login_uri,
                client_name: self.client_name,
                jwks_uri: self.jwks_uri,
                logo_uri: self.logo_uri,
                contacts: self.contacts,
                client_uri: self.client_uri,
                policy_uri: self.policy_uri,
                tos_uri: self.tos_uri,
                scopes: self.scopes,
                created_at: self.created_at,
                updated_at: self.updated_at,
                guid: self.guid,
                lti_registration_id: self.lti_registration_id,
                registration_url: self.registration_url,
            },
            self.workflow_state,
            self.root_account_id,
        )
    }
}

const IMS_META_COLS: &str = "id, lti_tool_configuration::text AS lti_tool_configuration, developer_key_id,
    redirect_uris::text[] AS redirect_uris, initiate_login_uri, client_name, jwks_uri, logo_uri,
    contacts::text[] AS contacts, client_uri, policy_uri, tos_uri, scopes::text[] AS scopes,
    created_at, updated_at, guid, lti_registration_id, registration_url,
    COALESCE(workflow_state, 'active') AS workflow_state, root_account_id";

pub async fn tool_config_for_dk(
    db: impl sqlx::PgExecutor<'_>,
    developer_key_id: i64,
) -> Result<Option<ToolConfigFull>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {TOOL_CONFIG_FULL_COLS} FROM public.lti_tool_configurations WHERE developer_key_id = $1 LIMIT 1"
    ))
    .bind(developer_key_id)
    .fetch_optional(db)
    .await
}

pub async fn ims_for_dk(
    db: impl sqlx::PgExecutor<'_>,
    developer_key_id: i64,
) -> Result<Option<(crate::dev_keys_lti::ImsRegistration, String)>, sqlx::Error> {
    let row: Option<ImsWithMeta> = sqlx::query_as(&format!(
        "SELECT {IMS_META_COLS} FROM public.lti_ims_registrations WHERE developer_key_id = $1 LIMIT 1"
    ))
    .bind(developer_key_id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| {
        let (ims, ws, _) = r.into_parts();
        (ims, ws)
    }))
}

pub async fn ims_by_id(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
) -> Result<Option<(crate::dev_keys_lti::ImsRegistration, String, i64)>, sqlx::Error> {
    let row: Option<ImsWithMeta> = sqlx::query_as(&format!(
        "SELECT {IMS_META_COLS} FROM public.lti_ims_registrations WHERE id = $1 LIMIT 1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(ImsWithMeta::into_parts))
}

pub async fn ims_by_guid(
    db: impl sqlx::PgExecutor<'_>,
    guid: &str,
) -> Result<Option<(crate::dev_keys_lti::ImsRegistration, String, i64)>, sqlx::Error> {
    let row: Option<ImsWithMeta> = sqlx::query_as(&format!(
        "SELECT {IMS_META_COLS} FROM public.lti_ims_registrations WHERE guid = $1 LIMIT 1"
    ))
    .bind(guid)
    .fetch_optional(db)
    .await?;
    Ok(row.map(ImsWithMeta::into_parts))
}

pub async fn registration_full_any_state(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
) -> Result<Option<crate::lti_gates_rows::RegistrationFull>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.id, r.internal_service, r.account_id, r.root_account_id, r.created_by_id, r.updated_by_id,
                r.name, r.admin_nickname, r.vendor, r.workflow_state, r.created_at, r.updated_at, r.description,
                r.template_registration_id, r.lock_deploying,
                (SELECT u.name FROM public.users u WHERE u.id = r.created_by_id) AS created_by_name,
                (SELECT u.name FROM public.users u WHERE u.id = r.updated_by_id) AS updated_by_name
         FROM public.lti_registrations r WHERE r.id = $1 LIMIT 1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn update_request_by_uuid(
    db: impl sqlx::PgExecutor<'_>,
    uuid: &str,
) -> Result<Option<UpdateRequestRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {UPDATE_REQUEST_COLS} FROM public.lti_registration_update_requests WHERE uuid::text = $1 LIMIT 1"
    ))
    .bind(uuid)
    .fetch_optional(db)
    .await
}

pub struct ImsRegistrationInsert<'a> {
    pub lti_tool_configuration: &'a str,
    pub developer_key_id: i64,
    pub lti_registration_id: Option<i64>,
    pub redirect_uris: &'a [String],
    pub initiate_login_uri: &'a str,
    pub client_name: &'a str,
    pub jwks_uri: &'a str,
    pub logo_uri: Option<&'a str>,
    pub contacts: &'a [String],
    pub client_uri: Option<&'a str>,
    pub policy_uri: Option<&'a str>,
    pub tos_uri: Option<&'a str>,
    pub scopes: &'a [String],
    pub root_account_id: i64,
    pub guid: Option<&'a str>,
    pub unified_tool_id: Option<&'a str>,
    pub registration_url: Option<&'a str>,
}

pub async fn insert_ims_registration(
    db: impl sqlx::PgExecutor<'_>,
    r: &ImsRegistrationInsert<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_ims_registrations
           (lti_tool_configuration, developer_key_id, lti_registration_id, redirect_uris,
            initiate_login_uri, client_name, jwks_uri, logo_uri, contacts, client_uri,
            policy_uri, tos_uri, scopes, root_account_id, guid, unified_tool_id,
            registration_url, workflow_state, created_at, updated_at)
         VALUES ($1::jsonb, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, 'active', $18, $18)
         RETURNING id",
    )
    .bind(r.lti_tool_configuration)
    .bind(r.developer_key_id)
    .bind(r.lti_registration_id)
    .bind(r.redirect_uris)
    .bind(r.initiate_login_uri)
    .bind(r.client_name)
    .bind(r.jwks_uri)
    .bind(r.logo_uri)
    .bind(r.contacts)
    .bind(r.client_uri)
    .bind(r.policy_uri)
    .bind(r.tos_uri)
    .bind(r.scopes)
    .bind(r.root_account_id)
    .bind(r.guid)
    .bind(r.unified_tool_id)
    .bind(r.registration_url)
    .bind(now)
    .fetch_one(db)
    .await
}

pub struct UpdateRequestInsert<'a> {
    pub root_account_id: i64,
    pub lti_registration_id: i64,
    pub uuid: Option<&'a str>,
    pub lti_ims_registration: &'a str,
    pub created_by_id: Option<i64>,
    pub accepted_at: Option<chrono::NaiveDate>,
}

pub async fn insert_update_request(
    db: impl sqlx::PgExecutor<'_>,
    r: &UpdateRequestInsert<'_>,
    now: chrono::NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO public.lti_registration_update_requests
           (root_account_id, lti_registration_id, uuid, lti_ims_registration, created_by_id,
            accepted_at, reinstall, tool_initiated, created_at, updated_at)
         VALUES ($1, $2, $3::uuid, $4::jsonb, $5, $6, FALSE, FALSE, $7, $7)
         RETURNING id",
    )
    .bind(r.root_account_id)
    .bind(r.lti_registration_id)
    .bind(r.uuid)
    .bind(r.lti_ims_registration)
    .bind(r.created_by_id)
    .bind(r.accepted_at)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn link_dk_and_ims_to_registration(
    db: &mut sqlx::PgConnection,
    dk_id: i64,
    ims_id: i64,
    reg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.developer_keys SET lti_registration_id = $2, updated_at = $3 WHERE id = $1")
        .bind(dk_id)
        .bind(reg_id)
        .bind(now)
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE public.lti_ims_registrations SET lti_registration_id = $2, updated_at = $3 WHERE id = $1")
        .bind(ims_id)
        .bind(reg_id)
        .bind(now)
        .execute(&mut *db)
        .await?;
    Ok(())
}

pub async fn update_dk_scopes_only(
    db: impl sqlx::PgExecutor<'_>,
    dk_id: i64,
    scopes: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.developer_keys SET scopes = $2, updated_at = $3 WHERE id = $1")
        .bind(dk_id)
        .bind(scopes)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

pub async fn root_deployment_any_state(
    db: impl sqlx::PgExecutor<'_>,
    registration_id: i64,
    templates: bool,
    account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let sql = if templates {
        "SELECT id FROM public.context_external_tools
         WHERE workflow_state <> 'deleted' AND context_type = 'Account' AND context_id = $2
           AND lti_registration_id = $1
         LIMIT 1"
    } else {
        "SELECT t.id FROM public.context_external_tools t
         INNER JOIN public.developer_keys k ON k.id = t.developer_key_id
         WHERE t.workflow_state <> 'deleted' AND t.context_type = 'Account' AND t.context_id = $2
           AND k.lti_registration_id = $1
         LIMIT 1"
    };
    sqlx::query_scalar(sql)
        .bind(registration_id)
        .bind(account_id)
        .fetch_optional(db)
        .await
}

pub async fn deployment_for_account_and_dk(
    db: impl sqlx::PgExecutor<'_>,
    account_id: i64,
    developer_key_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.context_external_tools
         WHERE context_type = 'Account' AND context_id = $1 AND developer_key_id = $2
         LIMIT 1",
    )
    .bind(account_id)
    .bind(developer_key_id)
    .fetch_optional(db)
    .await
}

pub async fn soft_delete_ims_by_id(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.lti_ims_registrations SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

pub async fn soft_delete_tool_config_by_id(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.lti_tool_configurations SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

pub async fn soft_delete_tool_configs_for_reg(
    db: impl sqlx::PgExecutor<'_>,
    reg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.lti_tool_configurations SET workflow_state = 'deleted', updated_at = $2
         WHERE lti_registration_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(reg_id)
    .bind(now)
    .execute(db)
    .await
    .map(drop)
}

pub async fn soft_delete_ims_for_reg(
    db: impl sqlx::PgExecutor<'_>,
    reg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.lti_ims_registrations SET workflow_state = 'deleted', updated_at = $2
         WHERE lti_registration_id = $1 AND COALESCE(workflow_state, 'active') <> 'deleted'",
    )
    .bind(reg_id)
    .bind(now)
    .execute(db)
    .await
    .map(drop)
}

pub async fn active_dkabs_for_key(
    db: impl sqlx::PgExecutor<'_>,
    dk_id: i64,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id FROM public.developer_key_account_bindings
         WHERE developer_key_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(dk_id)
    .fetch_all(db)
    .await
}

pub async fn soft_delete_dkab(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.developer_key_account_bindings SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

pub async fn soft_delete_developer_key(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.developer_keys SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

pub async fn soft_delete_reg_bindings_for_reg(
    db: impl sqlx::PgExecutor<'_>,
    reg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE public.lti_registration_account_bindings SET workflow_state = 'deleted', updated_at = $2
         WHERE registration_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(reg_id)
    .bind(now)
    .execute(db)
    .await
    .map(drop)
}

pub async fn soft_delete_registration(
    db: impl sqlx::PgExecutor<'_>,
    id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.lti_registrations SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(db)
        .await
        .map(drop)
}

pub async fn deployment_ids_for_reg(
    db: impl sqlx::PgExecutor<'_>,
    reg_id: i64,
    templates: bool,
) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    let sql = if templates {
        "SELECT id, context_id, context_type FROM public.context_external_tools
         WHERE lti_registration_id = $1 AND workflow_state <> 'deleted'"
    } else {
        "SELECT t.id, t.context_id, t.context_type FROM public.context_external_tools t
         INNER JOIN public.developer_keys k ON k.id = t.developer_key_id
         WHERE k.lti_registration_id = $1 AND t.workflow_state <> 'deleted'"
    };
    sqlx::query_as(sql).bind(reg_id).fetch_all(db).await
}

pub async fn bindings_for_any_state(
    db: impl sqlx::PgExecutor<'_>,
    reg_id: i64,
    account_id: i64,
) -> Result<Vec<crate::lti_gates_rows::BindingRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, registration_id, workflow_state, created_at, updated_at,
                created_by_id, updated_by_id, developer_key_account_binding_id
         FROM public.lti_registration_account_bindings
         WHERE registration_id = $1 AND account_id = $2",
    )
    .bind(reg_id)
    .bind(account_id)
    .fetch_all(db)
    .await
}

pub async fn account_updated_at(
    db: impl sqlx::PgExecutor<'_>,
    account_id: i64,
) -> Result<Option<chrono::NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar("SELECT updated_at FROM public.accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(db)
        .await
}

pub async fn history_entries_after(
    pool: &PgPool,
    registration_id: i64,
    templates: bool,
    root_account_id: i64,
    after_id: i64,
    limit: i64,
) -> Result<Vec<HistoryEntryRow>, sqlx::Error> {
    let sql = if templates {
        "SELECT id, root_account_id, lti_registration_id, created_by_id, diff::text AS diff,
                update_type, comment, created_at, updated_at, old_configuration::text AS old_configuration,
                new_configuration::text AS new_configuration, old_context_controls::text AS old_context_controls,
                new_context_controls::text AS new_context_controls, app_id
         FROM public.lti_registration_history_entries
         WHERE lti_registration_id = $1 AND root_account_id = $2 AND id < $3
         ORDER BY id DESC LIMIT $4"
    } else {
        "SELECT id, root_account_id, lti_registration_id, created_by_id, diff::text AS diff,
                update_type, comment, created_at, updated_at, old_configuration::text AS old_configuration,
                new_configuration::text AS new_configuration, old_context_controls::text AS old_context_controls,
                new_context_controls::text AS new_context_controls, app_id
         FROM public.lti_registration_history_entries
         WHERE lti_registration_id = $1 AND ($2 = $2) AND id < $3
         ORDER BY id DESC LIMIT $4"
    };
    sqlx::query_as(sql)
        .bind(registration_id)
        .bind(root_account_id)
        .bind(after_id)
        .bind(limit)
        .fetch_all(pool)
        .await
}
