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
    pub available: bool,
    pub registration_id: i64,
    pub app_id: Option<i64>,
    pub created_by_id: i64,
    pub updated_by_id: i64,
    pub root_account_id: i64,
    pub path: String,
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
    app_id: i64,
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
    pub available: bool,
    pub path: String,
    pub deployment_id: i64,
    pub registration_id: i64,
    pub account_id: Option<i64>,
    pub course_id: Option<i64>,
    pub created_by_id: Option<i64>,
    pub updated_by_id: Option<i64>,
    pub root_account_id: i64,
    pub app_id: i64,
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
    available: bool,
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
    sqlx::query_as("SELECT id, workflow_state FROM public.lti_registrations WHERE template_registration_id = $1 AND account_id = $2 LIMIT 1")
        .bind(template_id)
        .bind(account_id)
        .fetch_optional(pool)
        .await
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
