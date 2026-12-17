//! SQL queries for Wave 16 auth/admin/info/jobs_v2/rate_limiting routes.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

// ---- info.rs ----

pub async fn brand_config_variables_for_account(
    pool: &PgPool,
    account_id: i64,
) -> Option<String> {
    sqlx::query_scalar(
        "SELECT bc.variables FROM accounts a JOIN brand_configs bc ON bc.md5 = a.brand_config_md5 WHERE a.id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

pub async fn current_database_name(pool: &PgPool) -> Result<String, sqlx::Error> {
    sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await
}

pub async fn partition_table_names(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT tablename FROM pg_tables WHERE schemaname = 'public' AND \
         (tablename LIKE 'messages_%' OR tablename LIKE 'quiz_submission_events_%' OR tablename LIKE 'versions_%')",
    )
    .fetch_all(pool)
    .await
}

pub async fn version_partition_has_row(pool: &PgPool, table: &str) -> bool {
    sqlx::query_scalar(&format!("SELECT EXISTS (SELECT 1 FROM \"{table}\")"))
        .fetch_one(pool)
        .await
        .unwrap_or(true)
}

pub async fn message_url_by_id(pool: &PgPool, msg_id: i64) -> Option<String> {
    let url: Option<Option<String>> =
        sqlx::query_scalar("SELECT url FROM messages WHERE id = $1 LIMIT 1")
            .bind(msg_id)
            .fetch_optional(pool)
            .await
            .ok();
    url.flatten().filter(|s| !s.is_empty())
}

// ---- jobs_v2.rs ----

#[derive(Clone, Debug, FromRow)]
pub struct DjShardRow {
    pub id: i64,
    pub database_server_id: Option<String>,
}

pub async fn list_delayed_job_shards(pool: &PgPool) -> Result<Vec<DjShardRow>, sqlx::Error> {
    sqlx::query_as(
        r#"WITH configured AS (
             SELECT DISTINCT delayed_jobs_shard_id AS id FROM public.switchman_shards
             WHERE delayed_jobs_shard_id IS NOT NULL
           )
           SELECT id, database_server_id FROM public.switchman_shards
           WHERE id IN (SELECT id FROM configured)
              OR ("default" AND NOT EXISTS (SELECT 1 FROM configured))
           ORDER BY id"#,
    )
    .fetch_all(pool)
    .await
}

pub async fn shard_ids_block_stranded(pool: &PgPool, dj_shard_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM switchman_shards WHERE delayed_jobs_shard_id = $1 AND block_stranded = true ORDER BY id",
    )
    .bind(dj_shard_id)
    .fetch_all(pool)
    .await
}

pub async fn shard_ids_jobs_held(pool: &PgPool, dj_shard_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM switchman_shards WHERE delayed_jobs_shard_id = $1 AND jobs_held = true ORDER BY id",
    )
    .bind(dj_shard_id)
    .fetch_all(pool)
    .await
}

pub async fn first_active_account_domain(conn: &mut sqlx::PgConnection) -> Option<String> {
    // Account domains are supplied by the hosted Canvas plugin.
    if !sqlx::query_scalar::<_, bool>("SELECT to_regclass('account_domains') IS NOT NULL")
        .fetch_one(&mut *conn).await.ok()? {
        return None;
    }
    sqlx::query_scalar(
        "SELECT ad.host FROM accounts a
         JOIN account_domains ad ON ad.account_id = a.id AND ad.workflow_state = 'active'
         WHERE a.parent_account_id IS NULL AND a.workflow_state = 'active'
         ORDER BY a.id ASC, ad.id ASC LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await
    .ok()
    .flatten()
}

pub struct DjClusterCounts {
    pub queued: i64,
    pub running: i64,
    pub future: i64,
    pub blocked: i64,
}

pub async fn delayed_job_cluster_counts(
    conn: &mut sqlx::PgConnection,
    now: NaiveDateTime,
    on_hold_locked_by: &str,
) -> Result<DjClusterCounts, sqlx::Error> {
    let queued: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM delayed_jobs WHERE run_at <= now() AND (locked_by IS NULL OR locked_by = $1)",
    )
    .bind(on_hold_locked_by)
    .fetch_one(&mut *conn)
    .await?;
    let running: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM delayed_jobs WHERE locked_at IS NOT NULL AND locked_by IS NOT NULL AND locked_by <> $1",
    )
    .bind(on_hold_locked_by)
    .fetch_one(&mut *conn)
    .await?;
    let future: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM delayed_jobs WHERE run_at > $1 AND locked_by IS NULL",
    )
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    let blocked: i64 = sqlx::query_scalar(
        "SELECT
           COALESCE((SELECT SUM(cnt) FROM (SELECT COUNT(id) AS cnt FROM delayed_jobs WHERE strand IS NOT NULL GROUP BY strand HAVING NOT BOOL_OR(next_in_strand)) s), 0)::bigint
         + COALESCE((SELECT SUM(cnt) FROM (SELECT COUNT(id) AS cnt FROM delayed_jobs WHERE strand IS NULL AND singleton IS NOT NULL GROUP BY singleton HAVING NOT BOOL_OR(next_in_strand)) g), 0)::bigint
         + (SELECT COUNT(*) FROM delayed_jobs WHERE strand IS NULL AND singleton IS NULL AND next_in_strand = false)::bigint",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(DjClusterCounts { queued, running, future, blocked })
}

pub async fn stuck_strands(conn: &mut sqlx::PgConnection) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT strand, COUNT(*)::bigint AS count
         FROM delayed_jobs
         WHERE strand IS NOT NULL
         GROUP BY strand
         HAVING NOT BOOL_OR(next_in_strand)
         ORDER BY strand ASC",
    )
    .fetch_all(&mut *conn)
    .await
}

pub async fn stuck_singletons(conn: &mut sqlx::PgConnection) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT singleton, COUNT(*)::bigint AS count
         FROM delayed_jobs
         WHERE strand IS NULL AND singleton IS NOT NULL
         GROUP BY singleton
         HAVING NOT BOOL_OR(next_in_strand)
         ORDER BY singleton ASC",
    )
    .fetch_all(&mut *conn)
    .await
}

pub async fn default_shard_meta(
    pool: &PgPool,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, database_server_id FROM switchman_shards WHERE \"default\" = true LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

// ---- rate_limiting.rs ----

#[derive(Clone, Debug, FromRow)]
pub struct OAuthClientConfigRow {
    pub id: i64,
    #[sqlx(rename = "type")]
    pub client_type: String,
    pub identifier: String,
    pub client_name: Option<String>,
    pub comment: Option<String>,
    pub root_account_id: i64,
    pub throttle_maximum: Option<i32>,
    pub throttle_high_water_mark: Option<i32>,
    pub throttle_outflow: Option<i32>,
    pub throttle_upfront_cost: Option<i32>,
    pub updated_by_id: i64,
    pub updated_by_name: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn list_oauth_client_configs(
    pool: &PgPool,
    account_id: i64,
    order_by: &str,
    asc: bool,
) -> Result<Vec<OAuthClientConfigRow>, sqlx::Error> {
    let dir = if asc { "ASC" } else { "DESC" };
    let order_sql = match order_by {
        "updated_by" => format!("u.name {dir}, c.id {dir}"),
        "type" => format!("c.type {dir}, c.id {dir}"),
        "identifier" => format!("c.identifier {dir}, c.id {dir}"),
        "client_name" => format!("c.client_name {dir}, c.id {dir}"),
        "throttle_high_water_mark" => format!("c.throttle_high_water_mark {dir}, c.id {dir}"),
        "throttle_outflow" => format!("c.throttle_outflow {dir}, c.id {dir}"),
        "comment" => format!("c.comment {dir}, c.id {dir}"),
        "updated_at" => format!("c.updated_at {dir}, c.id {dir}"),
        _ => format!("c.created_at {dir}, c.id {dir}"),
    };
    let join_kind = if order_by == "updated_by" { "INNER JOIN" } else { "LEFT JOIN" };
    let sql = format!(
        "SELECT c.id, c.type, c.identifier, c.client_name, c.comment, c.root_account_id, \
         c.throttle_maximum, c.throttle_high_water_mark, c.throttle_outflow, c.throttle_upfront_cost, \
         c.updated_by_id, u.name AS updated_by_name, c.workflow_state, c.created_at, c.updated_at \
         FROM oauth_client_configs c {join_kind} users u ON u.id = c.updated_by_id \
         WHERE c.root_account_id = $1 AND c.workflow_state = 'active' \
         ORDER BY {order_sql}"
    );
    sqlx::query_as(&sql).bind(account_id).fetch_all(pool).await
}

pub async fn find_oauth_client_config(
    pool: &PgPool,
    account_id: i64,
    id: i64,
) -> Result<Option<OAuthClientConfigRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.id, c.type, c.identifier, c.client_name, c.comment, c.root_account_id, \
         c.throttle_maximum, c.throttle_high_water_mark, c.throttle_outflow, c.throttle_upfront_cost, \
         c.updated_by_id, u.name AS updated_by_name, c.workflow_state, c.created_at, c.updated_at \
         FROM oauth_client_configs c LEFT JOIN users u ON u.id = c.updated_by_id \
         WHERE c.root_account_id = $1 AND c.id = $2",
    )
    .bind(account_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn oauth_client_config_exists(
    pool: &PgPool,
    account_id: i64,
    client_type: &str,
    identifier: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM oauth_client_configs WHERE root_account_id = $1 AND type = $2 AND identifier = $3)",
    )
    .bind(account_id)
    .bind(client_type)
    .bind(identifier)
    .fetch_one(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_oauth_client_config(
    pool: &PgPool,
    client_type: &str,
    identifier: &str,
    client_name: Option<&str>,
    comment: Option<&str>,
    account_id: i64,
    max: Option<i32>,
    hwm: Option<i32>,
    outflow: Option<i32>,
    updated_by_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO oauth_client_configs \
         (type, identifier, client_name, comment, root_account_id, throttle_maximum, \
          throttle_high_water_mark, throttle_outflow, updated_by_id, workflow_state, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'active', $10, $10) RETURNING id",
    )
    .bind(client_type)
    .bind(identifier)
    .bind(client_name)
    .bind(comment)
    .bind(account_id)
    .bind(max)
    .bind(hwm)
    .bind(outflow)
    .bind(updated_by_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_oauth_client_config(
    pool: &PgPool,
    id: i64,
    account_id: i64,
    max: Option<i32>,
    hwm: Option<i32>,
    outflow: Option<i32>,
    client_name: Option<&str>,
    comment: Option<&str>,
    updated_by_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE oauth_client_configs \
         SET throttle_maximum = $1, throttle_high_water_mark = $2, throttle_outflow = $3, \
             client_name = $4, comment = $5, updated_by_id = $6, updated_at = $7 \
         WHERE id = $8 AND root_account_id = $9",
    )
    .bind(max)
    .bind(hwm)
    .bind(outflow)
    .bind(client_name)
    .bind(comment)
    .bind(updated_by_id)
    .bind(now)
    .bind(id)
    .bind(account_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn soft_delete_oauth_client_config(
    pool: &PgPool,
    id: i64,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE oauth_client_configs SET workflow_state = 'deleted', updated_at = $1 \
         WHERE id = $2 AND root_account_id = $3",
    )
    .bind(now)
    .bind(id)
    .bind(account_id)
    .execute(pool)
    .await?;
    Ok(())
}


// ---- Batch 3: accounts_extra.rs, providers_extra.rs, saml.rs ----

/// User.course_creating_{student,teacher}_enrollment_accounts. The
/// controller concatenates the student accounts before the teacher ones.
pub async fn enrolled_course_accounts_for_creation(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT c.account_id, e.root_account_id, e.type IN ('TeacherEnrollment','DesignerEnrollment') AS teacher
         FROM enrollments e JOIN courses c ON c.id = e.course_id
         JOIN accounts r ON r.id = e.root_account_id
         WHERE e.user_id = $1 AND e.workflow_state = 'active'
           AND ((e.type IN ('StudentEnrollment','ObserverEnrollment') AND r.settings LIKE '%students_can_create_courses: true%')
             OR (e.type IN ('TeacherEnrollment','DesignerEnrollment') AND r.settings LIKE '%teachers_can_create_courses: true%'))
         ORDER BY teacher, c.account_id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn self_creation_roots_without_enrollments(
    pool: &PgPool, user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT a.id FROM users u JOIN accounts a ON a.id = ANY(u.root_account_ids)
          WHERE u.id = $1 AND a.settings LIKE '%no_enrollments_can_create_courses: true%'
            AND NOT EXISTS (SELECT 1 FROM enrollments e WHERE e.user_id = u.id
                             AND e.root_account_id = a.id AND e.workflow_state = 'active')
          ORDER BY a.id",
    )
    .bind(user_id).fetch_all(pool).await
}

pub async fn course_account_id_by_uuid(
    pool: &PgPool,
    uuid: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT account_id FROM courses WHERE uuid = $1 LIMIT 1")
        .bind(uuid)
        .fetch_optional(pool)
        .await
}

pub async fn canvas_auth_self_registration(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<(Option<bool>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT jit_provisioning, auth_filter
         FROM authentication_providers
         WHERE account_id = $1 AND auth_type = 'canvas' AND workflow_state <> 'deleted'
         ORDER BY position ASC NULLS LAST, id ASC
         LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ModEpRow {
    pub id: i64,
    pub user_id: i64,
    pub user_short_name: Option<String>,
    pub name: Option<String>,
    pub uuid: Option<String>,
    pub public: Option<bool>,
    pub spam_status: Option<String>,
}

pub async fn list_moderation_eportfolios(
    pool: &PgPool,
    account_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<ModEpRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, u.short_name AS user_short_name, e.name, e.uuid, e.public, e.spam_status
         FROM eportfolios e
         JOIN users u ON u.id = e.user_id AND u.workflow_state NOT IN ('deleted')
         JOIN user_account_associations uaa ON uaa.user_id = e.user_id AND uaa.account_id = $1
         WHERE e.workflow_state = 'active'
           AND e.spam_status IN ('flagged_as_possible_spam', 'marked_as_spam', 'marked_as_safe')
           AND EXISTS (
             SELECT 1 FROM eportfolios e2
             WHERE e2.user_id = u.id
               AND e2.spam_status IN ('flagged_as_possible_spam', 'marked_as_spam')
           )
         ORDER BY
           CASE e.spam_status
             WHEN 'flagged_as_possible_spam' THEN 0
             WHEN 'marked_as_spam' THEN 1
             WHEN 'marked_as_safe' THEN 2
             ELSE 3
           END,
           e.public DESC NULLS LAST,
           e.updated_at DESC
         LIMIT $2 OFFSET $3",
    )
    .bind(account_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

pub async fn latest_progressive_report_snapshot(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT data FROM report_snapshots
         WHERE account_id = $1 AND report_type = 'counts_progressive_detailed'
         ORDER BY id DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_restore_state(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<(String, Option<bool>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT workflow_state, (deleted_at IS NOT NULL AND workflow_state = 'deleted' AND name = 'Deleted User') FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn pseudonym_for_restoration(
    pool: &PgPool,
    user_id: i64,
    account_id: i64,
) -> Result<Option<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state FROM pseudonyms
         WHERE user_id = $1 AND account_id = $2
         ORDER BY CASE WHEN workflow_state = 'deleted' THEN 0 ELSE 1 END, updated_at DESC, id DESC
         LIMIT 1",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await
}

pub async fn has_active_pseudonym_in_account(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pseudonyms WHERE account_id = $1 AND user_id = $2 AND workflow_state = 'active')",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn restore_user_and_pseudonym(
    pool: &PgPool,
    target_uid: i64,
    pseudonym_id: i64,
    account_id: i64,
    restore_user_row: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    if restore_user_row {
        sqlx::query("UPDATE users SET workflow_state = 'registered', updated_at = $2 WHERE id = $1")
            .bind(target_uid)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE pseudonyms SET workflow_state = 'active', deleted_at = NULL, updated_at = $2 WHERE id = $1")
        .bind(pseudonym_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO user_account_associations (user_id, account_id, root_account_id, depth, created_at, updated_at)
         VALUES ($1, $2, $2, 0, $3, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(target_uid)
    .bind(account_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn find_auth_provider_any_state(
    pool: &PgPool,
    account_id: i64,
    ap_id: i64,
) -> Result<Option<crate::auth_rows::AuthProviderRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, auth_type, workflow_state, position, auth_port, auth_host, auth_base,
                auth_username, auth_crypted_password, auth_password_salt, auth_over_tls, log_in_url,
                log_out_url, identifier_format, certificate_fingerprint, entity_id, auth_filter,
                requested_authn_context, login_attribute, idp_entity_id, parent_registration,
                jit_provisioning, metadata_uri, settings::text AS settings, internal_ca,
                verify_tls_cert_opt_in, created_at, updated_at
         FROM authentication_providers
         WHERE account_id = $1 AND id = $2
         LIMIT 1",
    )
    .bind(account_id)
    .bind(ap_id)
    .fetch_optional(pool)
    .await
}

pub async fn restore_auth_provider(
    pool: &PgPool,
    account_id: i64,
    ap_id: i64,
    now: NaiveDateTime,
) -> Result<crate::auth_rows::AuthProviderRow, sqlx::Error> {
    let next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM authentication_providers
         WHERE account_id = $1 AND workflow_state = 'active'",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
    .unwrap_or(1);
    { let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?; let mut __r: crate::auth_rows::AuthProviderRow = sqlx::query_as(
        "UPDATE authentication_providers
         SET workflow_state = 'active', position = $3, updated_at = $4
         WHERE id = $1 AND account_id = $2
         RETURNING id, account_id, auth_type, workflow_state, position, auth_port, auth_host, auth_base,
                   auth_username, auth_crypted_password, auth_password_salt, auth_over_tls, log_in_url,
                   log_out_url, identifier_format, certificate_fingerprint, entity_id, auth_filter,
                   requested_authn_context, login_attribute, idp_entity_id, parent_registration,
                   jit_provisioning, metadata_uri, settings::text AS settings, internal_ca,
                   verify_tls_cert_opt_in, created_at, updated_at",
    )
    .bind(scope.stored(ap_id)?)
    .bind(scope.stored(account_id)?)
    .bind(next_pos)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?; __r.id = scope.returned(__r.id)?; __r.account_id = scope.returned(__r.account_id)?; scope.tx.commit().await?; Ok(__r) }
}

pub async fn active_account_domain_hosts(pool: &PgPool, root_id: i64) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT host FROM account_domains WHERE account_id = $1 AND workflow_state = 'active' ORDER BY id ASC",
    )
    .bind(root_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

pub async fn update_account_settings_raw(
    pool: &PgPool,
    account_id: i64,
    encoded: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE accounts SET settings = $1 WHERE id = $2")
        .bind(encoded)
        .bind(account_id)
        .execute(pool)
        .await?;
    Ok(())
}
