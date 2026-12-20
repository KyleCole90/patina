//! `Lti::AssetProcessorTiiMigrationWorker#perform` (LTI 2.0 Turnitin CPF -> LTI 1.3 Asset Processor migration).
use super::service;
use crate::job_handlers::Call;
use canvas_core::id::IDS_PER_SHARD;
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{files_store as files, lti_rows};
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::file_store::{self, LocalStore};
use canvas_web_core::routes::auth::otp_mail;
use canvas_web_core::routes::lti::{authorize, crypto, settings};
use canvas_web_core::{canvas_http, security_yml};
use chrono::{DateTime, NaiveDateTime};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

const TII_TOOL_VENDOR_CODE: &str = "turnitin.com";
const TII_TOOL_PRODUCT_CODE: &str = "turnitin-lti";
const MIGRATED_ASSET_REPORT_TYPE: &str = "originality_report";
const TRUSTED_MIGRATION_DOMAINS: &[&str] = &[
    "turnitin.com",
    "turnitin.dev",
    "turnitin.net",
    "turnitin.org",
    "turnitinuk.com",
];
const PROGRESS_UPDATE_BATCH_SIZE: usize = 50;
const PROGRESS_UPDATE_THRESHOLD: usize = 1000;
const PROGRESS_TAG: &str = "lti_tii_ap_migration";

const PRIORITY_GOOD: i32 = 0;
const PRIORITY_NOT_TIME_CRITICAL: i32 = 1;
const PRIORITY_SEMI_TIME_CRITICAL: i32 = 3;
const PRIORITY_TIME_CRITICAL: i32 = 5;

const PROGRESS_PROCESSED: &str = "Processed";
const PROGRESS_PROCESSING: &str = "Processing";
const PROGRESS_FAILED: &str = "Failed";
const PROGRESS_NOT_READY: &str = "NotReady";

#[derive(Clone, Default)]
struct ProxyResult {
    errors: Vec<String>,
    warnings: Vec<String>,
    cet_creation_failed: bool,
}

#[derive(Default)]
struct MigrationResults {
    proxies: BTreeMap<i64, ProxyResult>,
    coordinator_id: Option<i64>,
    fatal_error: Option<String>,
    error_report_ids: Vec<i64>,
    migration_report_attachment_id: Option<i64>,
    migration_report_url: Option<String>,
    email_error: bool,
    actl_errors: HashMap<i64, Vec<String>>,
    actl_warnings: HashMap<i64, Vec<String>>,
}

impl MigrationResults {
    fn init_proxy(&mut self, tp_id: i64) {
        self.proxies.entry(tp_id).or_default();
    }

    fn add_proxy_error(&mut self, tp_id: i64, msg: String) {
        tracing::error!(tool_proxy_id = tp_id, "{msg}");
        self.proxies.entry(tp_id).or_default().errors.push(msg);
    }

    fn add_proxy_warning(&mut self, tp_id: i64, msg: String) {
        tracing::warn!(tool_proxy_id = tp_id, "{msg}");
        let w = &mut self.proxies.entry(tp_id).or_default().warnings;
        if !w.contains(&msg) {
            w.push(msg);
        }
    }

    fn add_actl_error(&mut self, actl_id: i64, msg: String) {
        let v = self.actl_errors.entry(actl_id).or_default();
        if !v.contains(&msg) {
            v.push(msg);
        }
    }

    fn add_actl_warning(&mut self, actl_id: i64, msg: String) {
        let v = self.actl_warnings.entry(actl_id).or_default();
        if !v.contains(&msg) {
            v.push(msg);
        }
    }

    fn any_error_occurred(&self) -> bool {
        self.fatal_error.is_some()
            || self.proxies.values().any(|p| !p.errors.is_empty())
            || !self.actl_errors.is_empty()
    }

    fn report_error_messages(&self, tp_id: Option<i64>, actl_id: Option<i64>) -> Vec<String> {
        let Some(tpid) = tp_id else {
            return vec!["Missing tool proxy".to_string()];
        };
        let mut msgs = self
            .proxies
            .get(&tpid)
            .map(|p| p.errors.clone())
            .unwrap_or_default();
        if let Some(aid) = actl_id {
            if let Some(ae) = self.actl_errors.get(&aid) {
                msgs.extend(ae.iter().cloned());
            }
        }
        msgs
    }

    fn report_warning_messages(&self, tp_id: Option<i64>, actl_id: Option<i64>) -> Vec<String> {
        let mut msgs = tp_id
            .and_then(|tpid| self.proxies.get(&tpid))
            .map(|p| p.warnings.clone())
            .unwrap_or_default();
        if let Some(aid) = actl_id {
            if let Some(aw) = self.actl_warnings.get(&aid) {
                msgs.extend(aw.iter().cloned());
            }
        }
        msgs
    }

    fn to_ruby_yaml(&self) -> String {
        let mut proxy_entries = Vec::with_capacity(self.proxies.len());
        for (&tp_id, pr) in &self.proxies {
            let mut inner = vec![
                (
                    Y::Symbol("errors".into()),
                    Y::Array(pr.errors.iter().map(|s| Y::Str(s.clone())).collect()),
                ),
                (
                    Y::Symbol("warnings".into()),
                    Y::Array(pr.warnings.iter().map(|s| Y::Str(s.clone())).collect()),
                ),
            ];
            if pr.cet_creation_failed {
                inner.push((Y::Symbol("cet_creation_failed".into()), Y::Bool(true)));
            }
            proxy_entries.push((Y::Int(tp_id), Y::Hash(inner)));
        }
        let mut top = vec![
            (Y::Symbol("proxies".into()), Y::Hash(proxy_entries)),
            (
                Y::Symbol("coordinator_id".into()),
                self.coordinator_id.map_or(Y::Nil, Y::Int),
            ),
        ];
        if let Some(ref f) = self.fatal_error {
            top.push((Y::Symbol("fatal_error".into()), Y::Str(f.clone())));
        }
        if !self.error_report_ids.is_empty() {
            top.push((
                Y::Symbol("error_report_ids".into()),
                Y::Array(self.error_report_ids.iter().copied().map(Y::Int).collect()),
            ));
        }
        if let Some(att_id) = self.migration_report_attachment_id {
            top.push((
                Y::Symbol("migration_report_attachment_id".into()),
                Y::Int(att_id),
            ));
        }
        if let Some(ref url) = self.migration_report_url {
            top.push((Y::Symbol("migration_report_url".into()), Y::Str(url.clone())));
        }
        if self.email_error {
            top.push((Y::Symbol("email_error".into()), Y::Bool(true)));
        }
        yaml::encode(&Y::Hash(top))
    }
}

#[derive(Clone)]
struct ToolProxyRow {
    id: i64,
    context_type: String,
    context_id: i64,
    guid: String,
    raw_data: Value,
    migrated_to_context_external_tool_id: Option<i64>,
    subscription_id: Option<String>,
}

struct ActlRow {
    id: i64,
    assignment_id: i64,
    tool_resource_type_code: String,
    assignment_title: Option<String>,
    course_id: i64,
    course_account_id: i64,
    account_name: String,
    turnitin_settings: Option<String>,
    root_account_id: i64,
}

struct DevKeyInfo {
    id: i64,
    lti_registration_id: Option<i64>,
}

struct DeploymentRow {
    id: i64,
    context_type: String,
    context_id: i64,
    developer_key_id: Option<i64>,
}

struct OriginalityReportRow {
    id: i64,
    submission_id: i64,
    attachment_id: Option<i64>,
    originality_score: Option<f64>,
    workflow_state: String,
    submission_time: Option<NaiveDateTime>,
    updated_at: NaiveDateTime,
    _submission_group_id: Option<i64>,
    submission_submitted_at: Option<NaiveDateTime>,
    submission_attempt: Option<i32>,
    submission_root_account_id: i64,
    lti_link_resource_url: Option<String>,
}

fn receiver_ivar<'a>(call: &'a Call, name: &str) -> Option<&'a R> {
    let R::Object { ivars, .. } = &call.receiver else {
        return None;
    };
    let with_at = format!("@{name}");
    ivars.iter().find_map(|(k, v)| match k {
        R::Str(s) | R::Symbol(s) if s == name || s == &with_at => Some(v),
        _ => None,
    })
}

fn ruby_csv_row(fields: &[String]) -> String {
    let mut out = String::new();
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if f.is_empty() {
            out.push_str("\"\"");
        } else if f.contains(',') || f.contains('"') || f.contains('\n') || f.contains('\r') {
            out.push('"');
            for ch in f.chars() {
                if ch == '"' {
                    out.push_str("\"\"");
                } else {
                    out.push(ch);
                }
            }
            out.push('"');
        } else {
            out.push_str(f);
        }
    }
    out.push('\n');
    out
}

fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn default_host() -> String {
    if let Some(yaml) = otp_mail::config_file("domain") {
        if let Some(d) = yaml["domain"].as_str().filter(|s| !s.is_empty()) {
            return d.to_string();
        }
    }
    std::env::var("RAILS_HOST_WITH_PORT")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

fn global_id(id: i64, shard_id: i64, default_shard: i64) -> i64 {
    if id > IDS_PER_SHARD || shard_id == default_shard {
        id
    } else {
        shard_id * IDS_PER_SHARD + id
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let account_id = match receiver_ivar(call, "account") {
        Some(R::ActiveRecord { id, .. }) => *id,
        _ => return Err(JobError::new("Expected @account on AssetProcessorTiiMigrationWorker")),
    };
    let email = match receiver_ivar(call, "email") {
        Some(R::Str(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    };
    let coordinator_id = match receiver_ivar(call, "coordinator_id") {
        Some(R::Int(id)) => Some(*id),
        Some(R::Str(s)) => s.parse().ok(),
        _ => None,
    };
    let progress_id = match call.field("progress").or_else(|| call.args.first()) {
        Some(R::ActiveRecord { id, .. }) => *id,
        Some(R::Int(id)) => *id,
        _ => return Err(JobError::new("Expected Progress argument")),
    };

    let pool = env.pool;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let active_shard = env.shard_id().or(call.shard_id).unwrap_or(default_shard);

    let (account_name, account_root_id, _account_settings): (String, i64, Option<String>) =
        sqlx::query_as(
            "SELECT name, COALESCE(NULLIF(root_account_id, 0), id), settings
             FROM accounts WHERE id = $1",
        )
        .bind(account_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;

    let root_settings: Option<String> =
        sqlx::query_scalar("SELECT settings FROM accounts WHERE id = $1")
            .bind(account_root_id)
            .fetch_optional(pool)
            .await?
            .flatten();

    let progress_user_id: Option<i64> =
        sqlx::query_scalar("SELECT user_id FROM progresses WHERE id = $1")
            .bind(progress_id)
            .fetch_optional(pool)
            .await?
            .flatten();

    let mut results = MigrationResults {
        coordinator_id,
        ..Default::default()
    };
    let mut migrated_tool_proxies: Vec<ToolProxyRow> = Vec::new();
    let mut csv_content: Option<String> = None;

    let dk = resolve_tii_developer_key(pool, root_settings.as_deref()).await?;
    if let Some(ref dev_key) = dk {
        let sub_ids = sub_account_ids(pool, account_id).await?;
        let actls = load_actls_for_account(pool, &sub_ids).await?;
        let total = actls.len();
        let mut prog_state = ProgressTracker::new(progress_id, total);
        prog_state.calculate_completion(pool, 0, env.now()).await?;

        let mut csv = ruby_csv_row(&[
            "Account ID".into(),
            "Account Name".into(),
            "Assignment ID".into(),
            "Assignment Name".into(),
            "Course ID".into(),
            "Tool Proxy ID".into(),
            "Lti 1.3 Tool ID".into(),
            "Asset Processor Migration".into(),
            "Asset Report Migration".into(),
            "Number of Reports Migrated".into(),
            "Error Message".into(),
            "Warnings".into(),
        ]);

        let has_course_proxies = has_course_level_tii_proxies(pool, account_id).await?;
        let batch_size = if total > PROGRESS_UPDATE_THRESHOLD {
            PROGRESS_UPDATE_BATCH_SIZE
        } else {
            1
        };
        let mut pending_completion = 0usize;
        let mut tp_cache: HashMap<(i64, String), Option<ToolProxyRow>> = HashMap::new();

        for actl in &actls {
            let mut subaccount_toolproxy = false;
            let mut ap_status = "failed";
            let mut report_status = "failed";
            let mut reports_count = 0usize;
            let mut ap_cet_id: Option<i64> = None;

            let cache_ctx_id = if has_course_proxies {
                actl.course_id
            } else {
                actl.course_account_id
            };
            let cache_key = (cache_ctx_id, actl.tool_resource_type_code.clone());
            let mut tp_opt = if let Some(cached) = tp_cache.get(&cache_key) {
                cached.clone()
            } else {
                let loaded = associated_tool_proxy(
                    pool,
                    actl.course_id,
                    actl.course_account_id,
                    &actl.tool_resource_type_code,
                )
                .await?;
                tp_cache.insert(cache_key.clone(), loaded.clone());
                loaded
            };

            let mut skip_after_tp_check = false;
            let tp_in_acc = match &tp_opt {
                Some(tp) => proxy_in_account(pool, tp, account_id).await?,
                None => false,
            };
            if !tp_in_acc {
                subaccount_toolproxy = true;
                skip_after_tp_check = true;
            }

            if !skip_after_tp_check {
                let tp = tp_opt.as_mut().unwrap();
                results.init_proxy(tp.id);
                if !results.proxies[&tp.id].cet_creation_failed {
                    let mut proceed = true;
                    if tp.migrated_to_context_external_tool_id.is_none() {
                        migrate_tool_proxy(
                            env,
                            tp,
                            dev_key,
                            account_root_id,
                            progress_user_id,
                            active_shard,
                            default_shard,
                            &mut results,
                        )
                        .await;
                        // Reload migrated_to_context_external_tool_id
                        let reloaded: Option<i64> = sqlx::query_scalar(
                            "SELECT migrated_to_context_external_tool_id
                             FROM lti_tool_proxies WHERE id = $1",
                        )
                        .bind(tp.id)
                        .fetch_optional(pool)
                        .await?
                        .flatten();
                        tp.migrated_to_context_external_tool_id = reloaded;
                        // Update cache entry too!
                        tp_cache.insert(cache_key.clone(), Some(tp.clone()));
                        let has_errs = !results.proxies[&tp.id].errors.is_empty();
                        if has_errs || tp.migrated_to_context_external_tool_id.is_none() {
                            results.proxies.entry(tp.id).or_default().cet_creation_failed = true;
                            let g = global_id(tp.id, active_shard, default_shard);
                            results.add_proxy_error(
                                tp.id,
                                format!("Tool creation failed for Tool Proxy ID={g}"),
                            );
                            proceed = false;
                        } else if !migrated_tool_proxies.iter().any(|m| m.id == tp.id) {
                            migrated_tool_proxies.push(tp.clone());
                        }
                    }

                    if proceed {
                        match create_asset_processor_from_actl(
                            pool,
                            actl,
                            tp,
                            active_shard,
                            default_shard,
                            env.now(),
                            &mut results,
                        )
                        .await
                        {
                            Ok((st, Some((ap_id, cet_id)))) => {
                                ap_status = st;
                                ap_cet_id = Some(cet_id);
                                match migrate_reports(pool, actl, ap_id, env.now(), &mut results)
                                    .await
                                {
                                    Ok((rst, cnt)) => {
                                        report_status = rst;
                                        reports_count = cnt;
                                    }
                                    Err(e) => {
                                        capture_exception(pool, &e, env.now(), &mut results).await;
                                        results.add_actl_error(
                                            actl.id,
                                            format!(
                                                "Failed to migrate reports for ACTL ID={}: {e}",
                                                actl.id
                                            ),
                                        );
                                        report_status = "failed";
                                        reports_count = 0;
                                    }
                                }
                            }
                            Ok((st, None)) => {
                                ap_status = st;
                            }
                            Err(e) => {
                                capture_exception(pool, &e, env.now(), &mut results).await;
                                results.add_actl_error(
                                    actl.id,
                                    format!("Unexpected error migrating ACTL ID={}", actl.id),
                                );
                            }
                        }
                    }
                }
            }

            pending_completion += 1;
            if pending_completion >= batch_size {
                prog_state
                    .increment_completion(pool, pending_completion, env.now())
                    .await?;
                pending_completion = 0;
            }
            if !subaccount_toolproxy {
                let tp_id = tp_opt.as_ref().map(|t| t.id);
                csv.push_str(&ruby_csv_row(&[
                    actl.course_account_id.to_string(),
                    actl.account_name.clone(),
                    actl.assignment_id.to_string(),
                    actl.assignment_title.clone().unwrap_or_default(),
                    actl.course_id.to_string(),
                    tp_id.map(|id| id.to_string()).unwrap_or_default(),
                    ap_cet_id.map(|id| id.to_string()).unwrap_or_default(),
                    ap_status.to_string(),
                    report_status.to_string(),
                    reports_count.to_string(),
                    results.report_error_messages(tp_id, Some(actl.id)).join(", "),
                    results
                        .report_warning_messages(tp_id, Some(actl.id))
                        .join(", "),
                ]));
            }
        }
        if pending_completion > 0 {
            prog_state
                .increment_completion(pool, pending_completion, env.now())
                .await?;
        }

        // migrate_orphan_proxies(csv)
        let orphans = load_tii_orphan_proxies(pool, account_id).await?;
        for mut tp in orphans {
            let already_migrated = migrated_tool_proxies.iter().any(|m| m.id == tp.id);
            let already_in_results = results.proxies.contains_key(&tp.id);
            if !already_migrated && !already_in_results {
                results.init_proxy(tp.id);
                results.add_proxy_warning(
                    tp.id,
                    "This tool proxy was not associated with any assignment".to_string(),
                );
                migrate_tool_proxy(
                    env,
                    &mut tp,
                    dev_key,
                    account_root_id,
                    progress_user_id,
                    active_shard,
                    default_shard,
                    &mut results,
                )
                .await;
                let reloaded: Option<i64> = sqlx::query_scalar(
                    "SELECT migrated_to_context_external_tool_id
                     FROM lti_tool_proxies WHERE id = $1",
                )
                .bind(tp.id)
                .fetch_optional(pool)
                .await?
                .flatten();
                tp.migrated_to_context_external_tool_id = reloaded;
                if results.proxies[&tp.id].errors.is_empty()
                    && tp.migrated_to_context_external_tool_id.is_some()
                {
                    migrated_tool_proxies.push(tp.clone());
                }
            }
            // Mirrors Ruby's `ensure` block: runs whenever `@results[:proxies][tp.id]` is present!
            if results.proxies.contains_key(&tp.id) {
                let (proxy_acc_id, proxy_acc_name, course_id_str) = if tp.context_type == "Course" {
                    let row: (i64, String) = sqlx::query_as(
                        "SELECT a.id, a.name
                         FROM courses c
                         JOIN accounts a ON a.id = c.account_id
                         WHERE c.id = $1",
                    )
                    .bind(tp.context_id)
                    .fetch_one(pool)
                    .await?;
                    (row.0, row.1, tp.context_id.to_string())
                } else {
                    let name: String =
                        sqlx::query_scalar("SELECT name FROM accounts WHERE id = $1")
                            .bind(tp.context_id)
                            .fetch_one(pool)
                            .await?;
                    (tp.context_id, name, String::new())
                };
                csv.push_str(&ruby_csv_row(&[
                    proxy_acc_id.to_string(),
                    proxy_acc_name,
                    String::new(),
                    String::new(),
                    course_id_str,
                    tp.id.to_string(),
                    tp.migrated_to_context_external_tool_id
                        .map(|id| id.to_string())
                        .unwrap_or_default(),
                    String::new(),
                    String::new(),
                    "0".to_string(),
                    results.report_error_messages(Some(tp.id), None).join(", "),
                    results.report_warning_messages(Some(tp.id), None).join(", "),
                ]));
            }
        }

        csv_content = Some(csv);
    } else {
        tracing::error!("LTI 1.3 Developer key for Turnitin Asset Processor not found");
        results.fatal_error = Some("LTI 1.3 Developer key not found".to_string());
    }

    // save_migration_report
    if let Some(ref csv) = csv_content {
        let filename = format!("tii_ap_migration_report_{progress_id}.csv");
        let att_id = save_csv_attachment(
            env,
            account_id,
            account_root_id,
            &filename,
            csv.as_bytes(),
            active_shard,
        )
        .await?;
        let url = report_download_url(att_id, account_id);
        results.migration_report_attachment_id = Some(att_id);
        results.migration_report_url = Some(url);
    }

    // Clean up subscriptions for migrated tool proxies (`tp.delete_subscription`).
    // In OSS `Services::LiveEventsSubscriptionService.available?` is false, so
    // `delete_subscription` clears `subscription_id` when non-null.
    for tp in &migrated_tool_proxies {
        if tp.subscription_id.is_some() {
            sqlx::query("UPDATE lti_tool_proxies SET subscription_id = NULL WHERE id = $1")
                .bind(tp.id)
                .execute(pool)
                .await?;
        }
    }

    // @progress.set_results(@results.except(:actl_errors, :actl_warnings))
    let results_yaml = results.to_ruby_yaml();
    sqlx::query("UPDATE progresses SET results = $2, updated_at = $3 WHERE id = $1")
        .bind(progress_id)
        .bind(&results_yaml)
        .bind(env.now())
        .execute(pool)
        .await?;

    if let Some(coord_id) = coordinator_id {
        check_and_send_consolidated_email(
            env,
            coord_id,
            account_root_id,
            active_shard,
            &mut results,
        )
        .await;
    } else if let Some(ref to) = email {
        if let Some(ref download_url) = results.migration_report_url {
            let subject = "Turnitin Asset Processor Migration Report".to_string();
            let body = if results.any_error_occurred() {
                format!(
                    "The Turnitin migration from LTI 2.0 to LTI 1.3 Asset Processor on account {account_name} has completed with errors. \
                     Click here to download the report: {download_url}"
                )
            } else {
                format!(
                    "The Turnitin migration from LTI 2.0 to LTI 1.3 Asset Processor on account {account_name} has completed successfully.\n\n\
                     Click here to download the report: {download_url}"
                )
            };
            if let Err(e) = send_plain_email(env, account_root_id, to, &subject, &body).await {
                capture_exception(pool, &e, env.now(), &mut results).await;
                results.email_error = true;
            }
        }
    }

    if results.any_error_occurred() {
        tracing::info!("TII Asset Processor migration completed with errors");
        sqlx::query(
            "UPDATE progresses SET workflow_state = 'failed', updated_at = $2 WHERE id = $1",
        )
        .bind(progress_id)
        .bind(env.now())
        .execute(pool)
        .await?;
    } else {
        tracing::info!("TII Asset Processor migration completed successfully");
        sqlx::query(
            "UPDATE progresses
             SET workflow_state = 'completed', completion = 100.0, updated_at = $2
             WHERE id = $1",
        )
        .bind(progress_id)
        .bind(env.now())
        .execute(pool)
        .await?;
    }

    Ok(())
}

struct ProgressTracker {
    id: i64,
    total: usize,
    current: usize,
    completion: f64,
    last_updated: NaiveDateTime,
}

impl ProgressTracker {
    fn new(id: i64, total: usize) -> Self {
        Self {
            id,
            total,
            current: 0,
            completion: 0.0,
            last_updated: NaiveDateTime::default(),
        }
    }

    async fn calculate_completion(
        &mut self,
        pool: &canvas_db::PgPool,
        current: usize,
        now: NaiveDateTime,
    ) -> Result<(), sqlx::Error> {
        self.current = current;
        let val = if self.total == 0 {
            f64::NAN
        } else {
            100.0 * (self.current as f64) / (self.total as f64)
        };
        self.completion = val;
        self.last_updated = now;
        sqlx::query("UPDATE progresses SET completion = $2, updated_at = $3 WHERE id = $1")
            .bind(self.id)
            .bind(val)
            .bind(now)
            .execute(pool)
            .await?;
        Ok(())
    }

    async fn increment_completion(
        &mut self,
        pool: &canvas_db::PgPool,
        inc: usize,
        now: NaiveDateTime,
    ) -> Result<(), sqlx::Error> {
        self.current += inc;
        let new_val = if self.total == 0 {
            f64::NAN
        } else {
            100.0 * (self.current as f64) / (self.total as f64)
        };
        let elapsed = (now - self.last_updated).num_seconds();
        if (new_val as i64) != (self.completion as i64) || elapsed > 15 {
            self.completion = new_val;
            self.last_updated = now;
            sqlx::query(
                "UPDATE progresses SET completion = $2, updated_at = $3 WHERE id = $1",
            )
            .bind(self.id)
            .bind(new_val)
            .bind(now)
            .execute(pool)
            .await?;
        } else {
            self.completion = new_val;
        }
        Ok(())
    }
}

async fn resolve_tii_developer_key(
    pool: &canvas_db::PgPool,
    root_settings_yaml: Option<&str>,
) -> Result<Option<DevKeyInfo>, sqlx::Error> {
    let from_acct = root_settings_yaml.and_then(|raw| {
        let val = yaml::decode(raw).ok()?;
        let Y::Hash(entries) = val else { return None };
        entries.into_iter().find_map(|(k, v)| match k {
            Y::Symbol(s) | Y::Str(s) if s == "turnitin_asset_processor_client_id" => match v {
                Y::Str(s) if !s.trim().is_empty() => Some(s),
                Y::Int(n) => Some(n.to_string()),
                Y::BigInt(n) => Some(n.to_string()),
                _ => None,
            },
            _ => None,
        })
    });
    let dk_str = match from_acct {
        Some(s) => Some(s),
        None => canvas_db::settings::get(pool, "turnitin_asset_processor_client_id")
            .await?
            .filter(|s| !s.trim().is_empty()),
    };
    let Some(dk_id) = dk_str.and_then(|s| s.trim().parse::<i64>().ok()) else {
        return Ok(None);
    };
    let row: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, lti_registration_id FROM developer_keys WHERE id = $1")
            .bind(dk_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(id, lti_registration_id)| DevKeyInfo {
        id,
        lti_registration_id,
    }))
}

async fn sub_account_ids(pool: &canvas_db::PgPool, account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE subs AS (
             SELECT id FROM accounts WHERE id = $1
             UNION ALL
             SELECT a.id FROM accounts a
             JOIN subs s ON a.parent_account_id = s.id
             WHERE a.workflow_state <> 'deleted'
         )
         SELECT id FROM subs",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

async fn load_actls_for_account(
    pool: &canvas_db::PgPool,
    sub_ids: &[i64],
) -> Result<Vec<ActlRow>, sqlx::Error> {
    let rows: Vec<(
        i64,
        i64,
        String,
        Option<String>,
        i64,
        i64,
        String,
        Option<String>,
        i64,
    )> = sqlx::query_as(
        "SELECT actl.id, actl.assignment_id, actl.tool_resource_type_code,
                a.title, a.context_id, c.account_id, acc.name, a.turnitin_settings, a.root_account_id
         FROM assignment_configuration_tool_lookups actl
         JOIN assignments a ON a.id = actl.assignment_id
         JOIN courses c ON c.id = a.context_id
         JOIN accounts acc ON acc.id = c.account_id
         WHERE actl.tool_vendor_code = $1
           AND actl.tool_product_code = $2
           AND actl.tool_type = 'Lti::MessageHandler'
           AND c.account_id = ANY($3)
           AND a.workflow_state <> 'deleted'
           AND c.workflow_state <> 'deleted'
         ORDER BY actl.id ASC",
    )
    .bind(TII_TOOL_VENDOR_CODE)
    .bind(TII_TOOL_PRODUCT_CODE)
    .bind(sub_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                assignment_id,
                tool_resource_type_code,
                assignment_title,
                course_id,
                course_account_id,
                account_name,
                turnitin_settings,
                root_account_id,
            )| ActlRow {
                id,
                assignment_id,
                tool_resource_type_code,
                assignment_title,
                course_id,
                course_account_id,
                account_name,
                turnitin_settings,
                root_account_id,
            },
        )
        .collect())
}

async fn has_course_level_tii_proxies(
    pool: &canvas_db::PgPool,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1
             FROM lti_tool_proxies tp
             JOIN lti_product_families pf ON pf.id = tp.product_family_id
             JOIN courses c ON c.id = tp.context_id AND tp.context_type = 'Course'
             WHERE pf.vendor_code = $1
               AND pf.product_code = $2
               AND tp.workflow_state = 'active'
               AND c.account_id = $3
               AND c.workflow_state <> 'deleted'
         )",
    )
    .bind(TII_TOOL_VENDOR_CODE)
    .bind(TII_TOOL_PRODUCT_CODE)
    .bind(account_id)
    .fetch_one(pool)
    .await
}

async fn account_chain_ids(pool: &canvas_db::PgPool, start_account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let mut chain = Vec::new();
    let mut cur = Some(start_account_id);
    while let Some(id) = cur {
        if chain.contains(&id) {
            break;
        }
        chain.push(id);
        cur = sqlx::query_scalar("SELECT parent_account_id FROM accounts WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .flatten();
    }
    Ok(chain)
}

fn yaml_to_json(v: Y) -> Value {
    match v {
        Y::Nil => Value::Null,
        Y::Bool(b) => Value::Bool(b),
        Y::Int(n) => Value::from(n),
        Y::BigInt(n) => Value::Number(n.number()),
        Y::Float(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        Y::Str(s) | Y::Symbol(s) => Value::String(s),
        Y::Array(items) => Value::Array(items.into_iter().map(yaml_to_json).collect()),
        Y::Hash(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let key = match k {
                    Y::Str(s) | Y::Symbol(s) => s,
                    Y::Int(n) => n.to_string(),
                    Y::BigInt(n) => n.to_string(),
                    Y::Bool(b) => b.to_string(),
                    _ => continue,
                };
                m.insert(key, yaml_to_json(val));
            }
            Value::Object(m)
        }
        Y::BigDecimal(s) => Value::String(s),
        _ => Value::Null,
    }
}

fn parse_raw_data(raw: Option<&str>) -> Value {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Value::Null;
    };
    if s.starts_with('{') || s.starts_with('[') {
        if let Ok(v) = serde_json::from_str::<Value>(s) {
            return v;
        }
    }
    if let Ok(y) = yaml::decode(s) {
        return yaml_to_json(y);
    }
    serde_json::from_str::<Value>(s).unwrap_or(Value::Null)
}

async fn associated_tool_proxy(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_account_id: i64,
    resource_type_code: &str,
) -> Result<Option<ToolProxyRow>, sqlx::Error> {
    let account_ids = account_chain_ids(pool, course_account_id).await?;
    let mut values_parts = vec![format!("('Course', {course_id}::bigint, 0)")];
    for (idx, aid) in account_ids.iter().enumerate() {
        values_parts.push(format!("('Account', {aid}::bigint, {})", idx + 1));
    }
    let values_sql = values_parts.join(", ");
    let sql = format!(
        "SELECT tp.id, tp.context_type, tp.context_id, tp.guid, tp.raw_data,
                tp.migrated_to_context_external_tool_id, tp.subscription_id,
                bindings.enabled AS binding_enabled
         FROM lti_tool_proxies tp
         JOIN (
             SELECT DISTINCT ON (x.ordering, b.tool_proxy_id) b.tool_proxy_id, b.enabled, x.ordering
             FROM lti_tool_proxy_bindings b
             INNER JOIN (VALUES {values_sql}) AS x(context_type, context_id, ordering)
               ON b.context_type = x.context_type AND b.context_id = x.context_id
             WHERE (b.context_type = 'Course' AND b.context_id = $1)
                OR (b.context_type = 'Account' AND b.context_id = ANY($2))
             ORDER BY b.tool_proxy_id, x.ordering
         ) bindings ON tp.id = bindings.tool_proxy_id
         JOIN lti_product_families pf ON pf.id = tp.product_family_id
         JOIN lti_resource_handlers rh ON rh.tool_proxy_id = tp.id
         WHERE tp.workflow_state = 'active'
           AND pf.vendor_code = $3
           AND pf.product_code = $4
           AND rh.resource_type_code = $5
         ORDER BY bindings.ordering ASC, tp.id DESC"
    );
    let rows: Vec<(
        i64,
        String,
        i64,
        String,
        Option<String>,
        Option<i64>,
        Option<String>,
        bool,
    )> = sqlx::query_as(&sql)
        .bind(course_id)
        .bind(&account_ids)
        .bind(TII_TOOL_VENDOR_CODE)
        .bind(TII_TOOL_PRODUCT_CODE)
        .bind(resource_type_code)
        .fetch_all(pool)
        .await?;
    for (id, context_type, context_id, guid, raw_data, migrated, sub_id, enabled) in rows {
        if !enabled {
            return Ok(None);
        }
        let parsed = parse_raw_data(raw_data.as_deref());
        return Ok(Some(ToolProxyRow {
            id,
            context_type,
            context_id,
            guid,
            raw_data: parsed,
            migrated_to_context_external_tool_id: migrated,
            subscription_id: sub_id,
        }));
    }
    Ok(None)
}

async fn load_tii_orphan_proxies(
    pool: &canvas_db::PgPool,
    account_id: i64,
) -> Result<Vec<ToolProxyRow>, sqlx::Error> {
    let rows: Vec<(
        i64,
        String,
        i64,
        String,
        Option<String>,
        Option<i64>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT tp.id, tp.context_type, tp.context_id, tp.guid, tp.raw_data,
                tp.migrated_to_context_external_tool_id, tp.subscription_id
         FROM lti_tool_proxies tp
         JOIN lti_product_families pf ON pf.id = tp.product_family_id
         LEFT JOIN courses c ON c.id = tp.context_id AND tp.context_type = 'Course'
         WHERE pf.vendor_code = $1
           AND pf.product_code = $2
           AND tp.workflow_state = 'active'
           AND tp.migrated_to_context_external_tool_id IS NULL
           AND ((tp.context_type = 'Account' AND tp.context_id = $3)
                OR (tp.context_type = 'Course' AND c.account_id = $3 AND c.workflow_state <> 'deleted'))
         ORDER BY tp.id ASC",
    )
    .bind(TII_TOOL_VENDOR_CODE)
    .bind(TII_TOOL_PRODUCT_CODE)
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, context_type, context_id, guid, raw_data, migrated, subscription_id)| {
                let parsed = parse_raw_data(raw_data.as_deref());
                ToolProxyRow {
                    id,
                    context_type,
                    context_id,
                    guid,
                    raw_data: parsed,
                    migrated_to_context_external_tool_id: migrated,
                    subscription_id,
                }
            },
        )
        .collect())
}

async fn proxy_in_account(
    pool: &canvas_db::PgPool,
    tp: &ToolProxyRow,
    account_id: i64,
) -> Result<bool, sqlx::Error> {
    if tp.context_type == "Account" {
        Ok(tp.context_id == account_id)
    } else if tp.context_type == "Course" {
        let acc_id: Option<i64> =
            sqlx::query_scalar("SELECT account_id FROM courses WHERE id = $1")
                .bind(tp.context_id)
                .fetch_optional(pool)
                .await?;
        Ok(acc_id == Some(account_id))
    } else {
        Ok(false)
    }
}

async fn find_tii_asset_processor_deployments(
    pool: &canvas_db::PgPool,
    context_type: &str,
    context_id: i64,
    dk_id: i64,
) -> Result<Vec<DeploymentRow>, sqlx::Error> {
    let account_ids = if context_type == "Account" {
        account_chain_ids(pool, context_id).await?
    } else {
        let course_acc: Option<i64> =
            sqlx::query_scalar("SELECT account_id FROM courses WHERE id = $1")
                .bind(context_id)
                .fetch_optional(pool)
                .await?;
        match course_acc {
            Some(aid) => account_chain_ids(pool, aid).await?,
            None => Vec::new(),
        }
    };
    let rows: Vec<(i64, String, i64, Option<i64>)> = if context_type == "Course" {
        sqlx::query_as(
            "SELECT DISTINCT cet.id, cet.context_type, cet.context_id, cet.developer_key_id
             FROM context_external_tools cet
             JOIN context_external_tool_placements p ON p.context_external_tool_id = cet.id
             WHERE cet.workflow_state <> 'deleted'
               AND cet.developer_key_id = $1
               AND p.placement_type = 'ActivityAssetProcessor'
               AND ((cet.context_type = 'Course' AND cet.context_id = $2)
                    OR (cet.context_type = 'Account' AND cet.context_id = ANY($3)))
             ORDER BY cet.id ASC",
        )
        .bind(dk_id)
        .bind(context_id)
        .bind(&account_ids)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT DISTINCT cet.id, cet.context_type, cet.context_id, cet.developer_key_id
             FROM context_external_tools cet
             JOIN context_external_tool_placements p ON p.context_external_tool_id = cet.id
             WHERE cet.workflow_state <> 'deleted'
               AND cet.developer_key_id = $1
               AND p.placement_type = 'ActivityAssetProcessor'
               AND cet.context_type = 'Account'
               AND cet.context_id = ANY($2)
             ORDER BY cet.id ASC",
        )
        .bind(dk_id)
        .bind(&account_ids)
        .fetch_all(pool)
        .await?
    };
    Ok(rows
        .into_iter()
        .map(|(id, context_type, context_id, developer_key_id)| DeploymentRow {
            id,
            context_type,
            context_id,
            developer_key_id,
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
async fn migrate_tool_proxy(
    env: &Env<'_>,
    tp: &mut ToolProxyRow,
    dev_key: &DevKeyInfo,
    root_account_id: i64,
    progress_user_id: Option<i64>,
    active_shard: i64,
    default_shard: i64,
    results: &mut MigrationResults,
) {
    let pool = env.pool;
    let g_tp = global_id(tp.id, active_shard, default_shard);
    let deployments = match find_tii_asset_processor_deployments(
        pool,
        &tp.context_type,
        tp.context_id,
        dev_key.id,
    )
    .await
    {
        Ok(d) => d,
        Err(e) => {
            capture_exception(pool, &e.to_string(), env.now(), results).await;
            results.add_proxy_error(
                tp.id,
                format!("Unexpected error when migrating Tool Proxy ID={g_tp}: {e}"),
            );
            return;
        }
    };
    let mut matching: Vec<&DeploymentRow> = deployments
        .iter()
        .filter(|d| d.context_type == tp.context_type && d.context_id == tp.context_id)
        .collect();

    if matching.len() > 1 {
        let ids: Vec<String> = deployments.iter().map(|d| d.id.to_string()).collect();
        results.add_proxy_error(
            tp.id,
            format!("Multiple TII AP deployments found in context. {}", ids.join(", ")),
        );
        return;
    }

    let created_dep: Option<DeploymentRow>;
    let dep = if matching.is_empty() {
        let Some(reg_id) = dev_key.lti_registration_id else {
            results.add_proxy_error(
                tp.id,
                format!(
                    "Unexpected error creating deployment for Tool Proxy ID={g_tp}: undefined method 'new_external_tool' for nil"
                ),
            );
            return;
        };
        let svc = match service(env, root_account_id).await {
            Ok(s) => s,
            Err(e) => {
                results.add_proxy_error(
                    tp.id,
                    format!("Unexpected error creating deployment for Tool Proxy ID={g_tp}: {}", e.message),
                );
                return;
            }
        };
        match canvas_web_lti::routes::lti::create_registration_external_tool(
            &svc,
            reg_id,
            &tp.context_type,
            tp.context_id,
            root_account_id,
            progress_user_id,
        )
        .await
        {
            Ok(dep_id) => {
                created_dep = Some(DeploymentRow {
                    id: dep_id,
                    context_type: tp.context_type.clone(),
                    context_id: tp.context_id,
                    developer_key_id: Some(dev_key.id),
                });
                created_dep.as_ref().unwrap()
            }
            Err(err_msg) => {
                capture_exception(pool, &err_msg, env.now(), results).await;
                results.add_proxy_error(
                    tp.id,
                    format!("Unexpected error creating deployment for Tool Proxy ID={g_tp}: {err_msg}"),
                );
                return;
            }
        }
    } else {
        matching.remove(0)
    };

    // tii_tp_migration(tool_proxy, dep)
    let endpoint = match extract_migration_endpoint(pool, tp).await {
        Ok(Some(ep)) => ep,
        Ok(None) => {
            results.add_proxy_error(
                tp.id,
                format!("Failed to extract migration endpoint from Tool Proxy ID={g_tp}"),
            );
            return;
        }
        Err(e) => {
            capture_exception(pool, &e, env.now(), results).await;
            results.add_proxy_error(
                tp.id,
                format!("Failed to extract migration endpoint from Tool Proxy ID={g_tp}"),
            );
            return;
        }
    };

    if call_tii_migration_endpoint(
        env,
        tp,
        dep,
        &endpoint,
        active_shard,
        default_shard,
        results,
    )
    .await
    {
        if let Err(e) = sqlx::query(
            "UPDATE lti_tool_proxies SET migrated_to_context_external_tool_id = $1 WHERE id = $2",
        )
        .bind(dep.id)
        .bind(tp.id)
        .execute(pool)
        .await
        {
            capture_exception(pool, &e.to_string(), env.now(), results).await;
            results.add_proxy_error(
                tp.id,
                format!("Unexpected error when migrating Tool Proxy ID={g_tp}: {e}"),
            );
        }
    }
}

async fn extract_migration_endpoint(
    pool: &canvas_db::PgPool,
    tp: &ToolProxyRow,
) -> Result<Option<String>, String> {
    let Some(endpoint) = tp
        .raw_data
        .get("tool_profile")
        .and_then(|p| p.get("service_offered"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|s| s.get("endpoint"))
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    let (scheme, rest) = endpoint
        .split_once("://")
        .ok_or_else(|| format!("Invalid URI: {endpoint}"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let host = match host_port.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host_port,
    };
    if host.is_empty() {
        return Ok(None);
    }
    let extra_raw = canvas_db::settings::get(pool, "asset_processor_tii_migration_extra_domains")
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let trusted = TRUSTED_MIGRATION_DOMAINS
        .iter()
        .copied()
        .chain(
            extra_raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        )
        .any(|d| host == d || host.ends_with(&format!(".{d}")));
    if !trusted {
        tracing::error!(host, "Invalid migration endpoint host; must be a trusted Turnitin domain");
        return Ok(None);
    }
    Ok(Some(format!("{scheme}://{host}/api/migrate")))
}

async fn context_lti_context_id(
    env: &Env<'_>,
    context_type: &str,
    context_id: i64,
    shard: i64,
) -> Result<String, String> {
    let table = if context_type == "Course" {
        "courses"
    } else {
        "accounts"
    };
    let stored: Option<String> = sqlx::query_scalar(&format!(
        "SELECT lti_context_id FROM {table} WHERE id = $1"
    ))
    .bind(context_id)
    .fetch_optional(env.pool)
    .await
    .map_err(|e| e.to_string())?
    .flatten();
    if let Some(id) = stored.filter(|s| !s.is_empty()) {
        return Ok(id);
    }
    let app = crate::job_handlers::app();
    canvas_web_core::routes::lti::notice_handlers::save_opaque_id(
        env.pool,
        app.encryption_keys.current(),
        shard,
        context_type,
        context_id,
        env.now(),
    )
    .await
    .map_err(|e| format!("{e:?}"))
}

async fn call_tii_migration_endpoint(
    env: &Env<'_>,
    tp: &ToolProxyRow,
    dep: &DeploymentRow,
    migration_endpoint: &str,
    active_shard: i64,
    default_shard: i64,
    results: &mut MigrationResults,
) -> bool {
    let pool = env.pool;
    let g_tp = global_id(tp.id, active_shard, default_shard);
    let host = default_host();
    let pns_url = format!("http://{host}/api/lti/notice-handlers/{}", dep.id);
    let issuer = security_yml::lti_iss()
        .unwrap_or("https://canvas.instructure.com")
        .to_string();
    let dk_id = dep.developer_key_id.unwrap_or(0);
    let client_id = global_id(dk_id, active_shard, default_shard).to_string();

    let opaque = match context_lti_context_id(env, &dep.context_type, dep.context_id, active_shard).await {
        Ok(o) => o,
        Err(e) => {
            capture_exception(pool, &e, env.now(), results).await;
            results.add_proxy_error(
                tp.id,
                format!("Exception during migration for Tool Proxy ID={g_tp}: {e}"),
            );
            return false;
        }
    };
    let deployment_id = settings::deployment_id(dep.id, &opaque);

    let payload = json!({
        "deployment_id": deployment_id,
        "issuer": issuer,
        "client_id": client_id,
        "tool_proxy_id": tp.guid,
        "platform_notification_service_url": pns_url,
    });
    let payload_str = payload.to_string();

    let jwt = match generate_migration_jwt(env, &issuer, &client_id).await {
        Ok(j) => j,
        Err(e) => {
            capture_exception(pool, &e, env.now(), results).await;
            results.add_proxy_error(
                tp.id,
                format!("Exception during migration for Tool Proxy ID={g_tp}: {e}"),
            );
            return false;
        }
    };

    let auth_header = format!("Bearer {jwt}");
    let headers = [
        ("Authorization", auth_header.as_str()),
        ("Content-Type", "application/json"),
    ];
    let mut attempts = 0;
    let max_attempts = 2;
    loop {
        attempts += 1;
        let outcome: Result<(), String> = match canvas_http::service_request(
            "POST",
            migration_endpoint,
            &headers,
            payload_str.as_bytes(),
        )
        .await
        {
            Ok(resp) if (200..300).contains(&resp.status) => Ok(()),
            Ok(resp) => {
                let body = String::from_utf8_lossy(&resp.body);
                Err(format!(
                    "Migration request failed for Tool Proxy ID={g_tp}: HTTP {} - {body}",
                    resp.status
                ))
            }
            Err(e) => Err(format!("{e:?}")),
        };
        match outcome {
            Ok(()) => return true,
            Err(msg) => {
                if attempts < max_attempts {
                    tracing::warn!(
                        "Migration failed for Tool Proxy ID={g_tp}: {msg} - Retrying in 2 seconds (attempt {attempts}/{max_attempts})"
                    );
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                capture_exception(pool, &msg, env.now(), results).await;
                results.add_proxy_error(
                    tp.id,
                    format!("Exception during migration for Tool Proxy ID={g_tp}: {msg}"),
                );
                return false;
            }
        }
    }
}

async fn generate_migration_jwt(
    env: &Env<'_>,
    issuer: &str,
    client_id: &str,
) -> Result<String, String> {
    let raw = authorize::present_key_raw(env.pool, env.local)
        .await
        .ok_or_else(|| "Missing LTI present key".to_string())?;
    let jwk: Map<String, Value> =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid JWK JSON: {e}"))?;
    let now = env.now().and_utc().timestamp();
    let claims = json!({
        "iss": issuer,
        "aud": client_id,
        "iat": now,
        "exp": now + 300,
        "scope": "https://turnitin.com/cpf/migrate/deployment",
    });
    crypto::sign_jwt_rs256_jwk(&claims, &jwk).ok_or_else(|| "Failed to sign RS256 JWS".to_string())
}

async fn create_asset_processor_from_actl(
    pool: &canvas_db::PgPool,
    actl: &ActlRow,
    tp: &ToolProxyRow,
    active_shard: i64,
    default_shard: i64,
    now: NaiveDateTime,
    results: &mut MigrationResults,
) -> Result<(&'static str, Option<(i64, i64)>), String> {
    let g_tp = global_id(tp.id, active_shard, default_shard);
    let Some(cet_id) = tp.migrated_to_context_external_tool_id else {
        results.add_actl_error(
            actl.id,
            format!(
                "Cannot create Asset Processor for ACTL ID={} as Tool Proxy ID={g_tp} has not been migrated to LTI 1.3",
                actl.id
            ),
        );
        return Ok(("failed", None));
    };

    let g_asgn = global_id(actl.assignment_id, active_shard, default_shard);
    let migration_id = format!("cpf_{}_{g_asgn}", tp.guid);

    let existing: Option<(i64, i64)> = sqlx::query_as(
        "SELECT id, context_external_tool_id
         FROM lti_asset_processors
         WHERE assignment_id = $1 AND migration_id = $2 AND workflow_state = 'active'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(actl.assignment_id)
    .bind(&migration_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    if let Some((ap_id, existing_cet_id)) = existing {
        return Ok(("existing", Some((ap_id, existing_cet_id))));
    }

    let proxy_id = tp
        .raw_data
        .get("custom")
        .and_then(|c| c.get("proxy_instance_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    if proxy_id.is_none() {
        results.add_proxy_warning(
            tp.id,
            format!("No proxy_instance_id found in Tool Proxy ID={g_tp}"),
        );
    }

    let mut custom_map = Map::new();
    if let Some(pid) = proxy_id {
        custom_map.insert("proxy_instance_id".into(), Value::String(pid.to_string()));
    }
    custom_map.insert("migrated_from_cpf".into(), Value::String("true".into()));
    custom_map.insert("tii_app_key".into(), Value::String("cpf-migrated".into()));

    // Validate CET root_account matches assignment root_account (Lti::AssetProcessor#validate_associations)
    let cet_root: Option<i64> = sqlx::query_scalar(
        "SELECT root_account_id FROM context_external_tools WHERE id = $1",
    )
    .bind(cet_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    if cet_root != Some(actl.root_account_id) {
        let msg = "Validation failed: Context external tool context external tool's root account is not the same as assignment's root account".to_string();
        capture_exception(pool, &msg, now, results).await;
        results.add_actl_error(
            actl.id,
            format!("Failed to create Asset Processor for ACTL ID={}: {msg}", actl.id),
        );
        return Ok(("failed", None));
    }

    let ap_id: i64 = sqlx::query_scalar(
        "INSERT INTO lti_asset_processors
         (custom, assignment_id, context_external_tool_id, workflow_state, root_account_id, migration_id, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4, $5, $6, $6)
         RETURNING id",
    )
    .bind(Value::Object(custom_map))
    .bind(actl.assignment_id)
    .bind(cet_id)
    .bind(actl.root_account_id)
    .bind(&migration_id)
    .bind(now)
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;

    Ok(("created", Some((ap_id, cet_id))))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AssetKey {
    Attachment(i64, i64),
    Attempt(i64, i32),
}

async fn migrate_reports(
    pool: &canvas_db::PgPool,
    actl: &ActlRow,
    ap_id: i64,
    now: NaiveDateTime,
    results: &mut MigrationResults,
) -> Result<(&'static str, usize), String> {
    let raw_rows: Vec<(
        i64,
        i64,
        Option<i64>,
        Option<f64>,
        String,
        Option<NaiveDateTime>,
        NaiveDateTime,
        Option<i64>,
        Option<NaiveDateTime>,
        Option<i32>,
        i64,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT r.id, r.submission_id, r.attachment_id, r.originality_score, r.workflow_state,
                r.submission_time, r.updated_at,
                s.group_id, s.submitted_at, s.attempt, s.root_account_id,
                l.resource_url
         FROM originality_reports r
         JOIN submissions s ON s.id = r.submission_id
         LEFT JOIN lti_links l
           ON l.linkable_type = 'OriginalityReport' AND l.linkable_id = r.id
         WHERE s.assignment_id = $1
         ORDER BY r.created_at DESC, r.id DESC",
    )
    .bind(actl.assignment_id)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;

    // Group by [submission.group_id || submission_id, attachment_id] taking first (most recent).
    let mut seen_groups: HashSet<(i64, Option<i64>)> = HashSet::new();
    let mut reports: Vec<OriginalityReportRow> = Vec::new();
    for r in raw_rows {
        let gkey = (r.7.unwrap_or(r.1), r.2);
        if seen_groups.insert(gkey) {
            reports.push(OriginalityReportRow {
                id: r.0,
                submission_id: r.1,
                attachment_id: r.2,
                originality_score: r.3,
                workflow_state: r.4,
                submission_time: r.5,
                updated_at: r.6,
                _submission_group_id: r.7,
                submission_submitted_at: r.8,
                submission_attempt: r.9,
                submission_root_account_id: r.10,
                lti_link_resource_url: r.11,
            });
        }
    }

    let reports_count = reports.len();
    let stale_sub_ids: Vec<i64> = reports
        .iter()
        .filter(|r| r.attachment_id.is_none() && r.submission_submitted_at != r.submission_time)
        .map(|r| r.submission_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let version_cache = build_version_attempt_cache(pool, &stale_sub_ids).await?;

    let report_keys: Vec<(&OriginalityReportRow, Option<AssetKey>)> = reports
        .iter()
        .map(|r| {
            let key = if let Some(att_id) = r.attachment_id {
                Some(AssetKey::Attachment(r.submission_id, att_id))
            } else {
                let attempt = if r.submission_submitted_at == r.submission_time {
                    r.submission_attempt
                } else {
                    r.submission_time
                        .and_then(|t| version_cache.get(&(r.submission_id, t)).copied())
                };
                attempt.map(|a| AssetKey::Attempt(r.submission_id, a))
            };
            (r, key)
        })
        .collect();

    // batch_find_or_create_assets
    let sub_ids: Vec<i64> = reports
        .iter()
        .map(|r| r.submission_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let existing_assets: Vec<(i64, i64, Option<i64>, Option<i32>, String, i64)> = if sub_ids.is_empty()
    {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT id, submission_id, attachment_id, submission_attempt, workflow_state, root_account_id
             FROM lti_assets WHERE submission_id = ANY($1)",
        )
        .bind(&sub_ids)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?
    };

    #[derive(Clone)]
    struct AssetInfo {
        id: i64,
        deleted: bool,
        root_account_id: i64,
    }
    let mut asset_cache: HashMap<AssetKey, AssetInfo> = HashMap::new();
    for (id, sid, att_id, sub_att, ws, raid) in existing_assets {
        let key = if let Some(aid) = att_id {
            Some(AssetKey::Attachment(sid, aid))
        } else {
            sub_att.map(|a| AssetKey::Attempt(sid, a))
        };
        if let Some(k) = key {
            asset_cache.insert(
                k,
                AssetInfo {
                    id,
                    deleted: ws == "deleted",
                    root_account_id: raid,
                },
            );
        }
    }

    let mut inserted_keys: HashSet<AssetKey> = HashSet::new();
    for (r, key_opt) in &report_keys {
        let Some(key) = key_opt else { continue };
        if asset_cache.contains_key(key) || !inserted_keys.insert(key.clone()) {
            continue;
        }
        let sub_attempt = match key {
            AssetKey::Attachment(_, _) => None,
            AssetKey::Attempt(_, a) => Some(*a),
        };
        let new_id: i64 = sqlx::query_scalar(
            "INSERT INTO lti_assets
             (uuid, submission_id, root_account_id, workflow_state, created_at, updated_at, attachment_id, submission_attempt)
             VALUES ($1::uuid, $2, $3, 'active', $4, $4, $5, $6)
             RETURNING id",
        )
        .bind(uuid_v4())
        .bind(r.submission_id)
        .bind(r.submission_root_account_id)
        .bind(now)
        .bind(r.attachment_id)
        .bind(sub_attempt)
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())?;
        asset_cache.insert(
            key.clone(),
            AssetInfo {
                id: new_id,
                deleted: false,
                root_account_id: r.submission_root_account_id,
            },
        );
    }

    // batch_migrate_asset_reports
    let visible_to_owner = parse_s_view_report(actl.turnitin_settings.as_deref());
    let asset_ids: Vec<i64> = asset_cache
        .values()
        .map(|a| a.id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let existing_reports: Vec<(i64, i64, NaiveDateTime)> = if asset_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT id, lti_asset_id, timestamp
             FROM lti_asset_reports
             WHERE lti_asset_processor_id = $1
               AND lti_asset_id = ANY($2)
               AND report_type = $3
               AND workflow_state = 'active'",
        )
        .bind(ap_id)
        .bind(&asset_ids)
        .bind(MIGRATED_ASSET_REPORT_TYPE)
        .fetch_all(pool)
        .await
        .map_err(|e| e.to_string())?
    };
    let existing_by_asset: HashMap<i64, (i64, NaiveDateTime)> = existing_reports
        .into_iter()
        .map(|(id, aid, ts)| (aid, (id, ts)))
        .collect();

    struct NewAssetReport {
        lti_asset_id: i64,
        extensions: Value,
        timestamp: NaiveDateTime,
        result: Option<String>,
        priority: i32,
        processing_progress: &'static str,
        indication_alt: Option<&'static str>,
        indication_color: Option<&'static str>,
        root_account_id: i64,
    }
    let mut to_delete_ids: Vec<i64> = Vec::new();
    let mut to_insert: Vec<NewAssetReport> = Vec::new();
    let mut successful_count = 0usize;

    for (r, key_opt) in &report_keys {
        let asset = key_opt.as_ref().and_then(|k| asset_cache.get(k));
        let Some(asset) = asset else {
            results.add_actl_error(
                actl.id,
                format!("Cannot find Lti::Asset for CPF report ID={}", r.id),
            );
            continue;
        };
        if asset.deleted {
            results.add_actl_warning(
                actl.id,
                format!("Lti::Asset for CPF report ID={} is soft-deleted; skipping", r.id),
            );
            continue;
        }
        let ts = r.updated_at;
        if let Some(&(existing_id, existing_ts)) = existing_by_asset.get(&asset.id) {
            if existing_ts > ts {
                successful_count += 1;
                continue;
            }
            to_delete_ids.push(existing_id);
        }
        let (ind_color, ind_alt) = calc_indications(r.originality_score);
        let custom_sourcedid = extract_custom_sourcedid(r.lti_link_resource_url.as_deref());
        if custom_sourcedid.as_deref().is_none_or(str::is_empty) {
            results.add_actl_warning(actl.id, "No custom_sourcedid found on report".to_string());
        }
        let ext = json!({
            "https://www.instructure.com/legacy_custom_sourcedid": custom_sourcedid,
            "migrated_from": r.id,
        });
        let result_str = r.originality_score.map(|s| {
            if s.is_finite() && s.fract() == 0.0 {
                format!("{s:.1}%")
            } else {
                format!("{s}%")
            }
        });
        to_insert.push(NewAssetReport {
            lti_asset_id: asset.id,
            extensions: ext,
            timestamp: ts,
            result: result_str,
            priority: priority_from_report(&r.workflow_state, r.originality_score),
            processing_progress: progress_from_report(&r.workflow_state),
            indication_alt: ind_alt,
            indication_color: ind_color,
            root_account_id: asset.root_account_id,
        });
        successful_count += 1;
    }

    if !to_delete_ids.is_empty() || !to_insert.is_empty() {
        let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
        if !to_delete_ids.is_empty() {
            sqlx::query(
                "UPDATE lti_asset_reports
                 SET workflow_state = 'deleted', updated_at = $2
                 WHERE id = ANY($1)",
            )
            .bind(&to_delete_ids)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
        for row in to_insert {
            sqlx::query(
                "INSERT INTO lti_asset_reports
                 (lti_asset_id, lti_asset_processor_id, report_type, title, extensions,
                  timestamp, result, priority, processing_progress, visible_to_owner,
                  indication_alt, indication_color, workflow_state, root_account_id,
                  created_at, updated_at)
                 VALUES ($1, $2, $3, 'Turnitin Similarity', $4, $5, $6, $7, $8, $9, $10, $11, 'active', $12, $13, $13)",
            )
            .bind(row.lti_asset_id)
            .bind(ap_id)
            .bind(MIGRATED_ASSET_REPORT_TYPE)
            .bind(row.extensions)
            .bind(row.timestamp)
            .bind(row.result)
            .bind(row.priority)
            .bind(row.processing_progress)
            .bind(visible_to_owner)
            .bind(row.indication_alt)
            .bind(row.indication_color)
            .bind(row.root_account_id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        }
        tx.commit().await.map_err(|e| e.to_string())?;
    }

    let status = if successful_count == 0 && reports_count > 0 {
        "failed"
    } else if successful_count == reports_count {
        "success"
    } else {
        "partially_failed"
    };
    Ok((status, successful_count))
}

async fn build_version_attempt_cache(
    pool: &canvas_db::PgPool,
    submission_ids: &[i64],
) -> Result<HashMap<(i64, NaiveDateTime), i32>, String> {
    if submission_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT versionable_id, yaml
         FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
    .map_err(|e| e.to_string())?;
    let mut cache = HashMap::new();
    for (sub_id, yaml_opt) in rows {
        let Some(raw) = yaml_opt else { continue };
        let Ok(Y::Hash(entries)) = yaml::decode(&raw) else {
            continue;
        };
        let mut submitted_at: Option<NaiveDateTime> = None;
        let mut attempt: Option<i32> = None;
        for (k, v) in entries {
            let key = match k {
                Y::Str(s) | Y::Symbol(s) => s,
                _ => continue,
            };
            if key == "submitted_at" {
                submitted_at = match v {
                    Y::Str(s) => parse_yaml_timestamp(&s),
                    _ => None,
                };
            } else if key == "attempt" {
                attempt = match v {
                    Y::Int(n) => Some(n as i32),
                    _ => None,
                };
            }
        }
        if let (Some(ts), Some(att)) = (submitted_at, attempt) {
            cache.entry((sub_id, ts)).or_insert(att);
        }
    }
    Ok(cache)
}

fn parse_yaml_timestamp(s: &str) -> Option<NaiveDateTime> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f Z",
        "%Y-%m-%d %H:%M:%S%.f %:z",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S Z",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s.trim(), fmt) {
            return Some(dt);
        }
    }
    None
}

fn parse_s_view_report(raw: Option<&str>) -> bool {
    let Some(text) = raw else { return false };
    let Ok(Y::Hash(entries)) = yaml::decode(text) else {
        return false;
    };
    entries.into_iter().any(|(k, v)| {
        matches!(k, Y::Symbol(ref s) | Y::Str(ref s) if s == "s_view_report")
            && matches!(v, Y::Str(ref val) if val == "1")
    })
}

fn priority_from_report(workflow_state: &str, score: Option<f64>) -> i32 {
    if workflow_state == "error" {
        PRIORITY_TIME_CRITICAL
    } else if workflow_state == "scored" {
        match score {
            Some(s) if s >= 75.0 => PRIORITY_TIME_CRITICAL,
            Some(s) if s >= 50.0 => PRIORITY_SEMI_TIME_CRITICAL,
            Some(s) if s >= 25.0 => PRIORITY_NOT_TIME_CRITICAL,
            _ => PRIORITY_GOOD,
        }
    } else {
        PRIORITY_GOOD
    }
}

fn progress_from_report(workflow_state: &str) -> &'static str {
    match workflow_state {
        "pending" => PROGRESS_PROCESSING,
        "error" => PROGRESS_FAILED,
        "scored" => PROGRESS_PROCESSED,
        _ => PROGRESS_NOT_READY,
    }
}

fn calc_indications(score: Option<f64>) -> (Option<&'static str>, Option<&'static str>) {
    let Some(s) = score else {
        return (None, None);
    };
    if s == 0.0 {
        (Some("#00AC18"), Some("No matching content found"))
    } else if s < 25.0 {
        (Some("#00AC18"), Some("Low similarity - acceptable"))
    } else if s < 50.0 {
        (Some("#FC5E13"), Some("Medium similarity - review recommended"))
    } else if s < 75.0 {
        (Some("#EE0612"), Some("High similarity - attention needed"))
    } else {
        (
            Some("#8B1A1A"),
            Some("Very high similarity - immediate attention required"),
        )
    }
}

fn extract_custom_sourcedid(resource_url: Option<&str>) -> Option<String> {
    let url = resource_url?;
    let (_, query) = url.split_once('?')?;
    let query = query.split('#').next().unwrap_or(query);
    form_urlencoded::parse(query.as_bytes()).find_map(|(k, v)| {
        if k == "custom_sourcedid" {
            Some(v.into_owned())
        } else {
            None
        }
    })
}

fn report_download_url(attachment_id: i64, account_id: i64) -> String {
    let host = default_host();
    format!("http://{host}/accounts/{account_id}/files/{attachment_id}/download")
}

async fn save_csv_attachment(
    env: &Env<'_>,
    account_id: i64,
    root_account_id: i64,
    filename: &str,
    bytes: &[u8],
    shard: i64,
) -> Result<i64, JobError> {
    let pool = env.pool;
    let now = env.now();
    let store = LocalStore::from_env(env.local).map_err(|e| JobError::new(format!("{e:?}")))?;
    let folder =
        files::get_or_create_unfiled_folder(pool, "Account", account_id, root_account_id, now)
            .await?;
    let att_root = crate::job_handlers::attachment_root(pool, root_account_id).await?;
    let att = files::insert_attachment(
        pool,
        &files::NewAttachment {
            context_type: "Account",
            context_id: account_id,
            root_account_id: att_root,
            folder_id: Some(folder.id),
            user_id: None,
            filename,
            display_name: filename,
            content_type: "text/csv",
            uuid: &canvas_web_core::ctx::random_alnum(40),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(bytes.len() as i64),
            md5: Some(&file_store::md5_hex(bytes)),
            now,
        },
    )
    .await?;
    store
        .write(att.id, filename, bytes)
        .map_err(|e| JobError::new(format!("write csv attachment: {e:?}")))?;
    let mut tx = pool.begin().await?;
    file_store::enqueue_infer_encoding(&mut tx, att.id, shard, now)
        .await
        .map_err(|e| JobError::new(format!("enqueue infer_encoding: {e:?}")))?;
    tx.commit().await?;
    lti_rows::touch_context(pool, "Account", account_id, now).await?;
    Ok(att.id)
}

async fn send_plain_email(
    env: &Env<'_>,
    root_account_id: i64,
    to: &str,
    subject: &str,
    body: &str,
) -> Result<(), String> {
    let svc = service(env, root_account_id)
        .await
        .map_err(|e| e.message)?;
    otp_mail::deliver(
        &svc.ctx,
        otp_mail::Mail {
            to: to.to_string(),
            subject: subject.to_string(),
            text: body.to_string(),
            html: None,
            auto_generated: false,
        },
    )
    .await
    .map_err(|e| format!("{e:?}"))
}

fn yaml_map_get<'a>(entries: &'a [(Y, Y)], key: &str) -> Option<&'a Y> {
    entries
        .iter()
        .find_map(|(k, v)| matches!(k, Y::Symbol(s) | Y::Str(s) if s == key).then_some(v))
}

fn yaml_str(v: Option<&Y>) -> Option<String> {
    match v {
        Some(Y::Str(s)) if !s.is_empty() => Some(s.clone()),
        Some(Y::Int(n)) => Some(n.to_string()),
        Some(Y::BigInt(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn yaml_int(v: Option<&Y>) -> Option<i64> {
    match v {
        Some(Y::Int(n)) => Some(*n),
        Some(Y::Str(s)) => s.parse().ok(),
        _ => None,
    }
}

async fn check_and_send_consolidated_email(
    env: &Env<'_>,
    coordinator_id: i64,
    root_account_id: i64,
    shard: i64,
    results: &mut MigrationResults,
) {
    let pool = env.pool;
    let outcome: Result<(), String> = async {
        let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
        let coord_row: Option<(i64, Option<String>)> = sqlx::query_as(
            "SELECT id, results FROM progresses WHERE id = $1 FOR UPDATE",
        )
        .bind(coordinator_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        let Some((_, coord_results_raw)) = coord_row else {
            return Ok(());
        };
        let mut coord_entries = match coord_results_raw
            .as_deref()
            .and_then(|s| yaml::decode(s).ok())
        {
            Some(Y::Hash(m)) => m,
            _ => Vec::new(),
        };
        if matches!(yaml_map_get(&coord_entries, "report_created"), Some(Y::Bool(true))) {
            return Ok(());
        }

        let mig_rows: Vec<(i64, i64, String, Option<String>)> = sqlx::query_as(
            "SELECT id, context_id, workflow_state, results
             FROM progresses
             WHERE tag = $1
             ORDER BY id ASC",
        )
        .bind(PROGRESS_TAG)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        struct MigInfo {
            context_id: i64,
            workflow_state: String,
            attachment_id: Option<i64>,
        }
        let mut all_migrations: Vec<MigInfo> = Vec::new();
        for (_pid, ctx_id, ws, raw) in mig_rows {
            let Some(Y::Hash(entries)) = raw.as_deref().and_then(|s| yaml::decode(s).ok()) else {
                continue;
            };
            if yaml_int(yaml_map_get(&entries, "coordinator_id")) == Some(coordinator_id) {
                all_migrations.push(MigInfo {
                    context_id: ctx_id,
                    workflow_state: ws,
                    attachment_id: yaml_int(yaml_map_get(&entries, "migration_report_attachment_id")),
                });
            }
        }
        if all_migrations.is_empty() {
            return Ok(());
        }
        let all_complete = all_migrations.iter().all(|m| {
            let pending = matches!(
                m.workflow_state.as_str(),
                "queued" | "running" | "waiting_for_external_tool"
            );
            !pending || m.attachment_id.is_some()
        });
        if !all_complete {
            return Ok(());
        }

        all_migrations.sort_by_key(|m| m.context_id);
        let store = LocalStore::from_env(env.local).map_err(|e| format!("{e:?}"))?;
        let mut consolidated = String::new();
        let mut header_written = false;
        for m in &all_migrations {
            let Some(att_id) = m.attachment_id else { continue };
            let fname: Option<String> =
                sqlx::query_scalar("SELECT filename FROM attachments WHERE id = $1")
                    .bind(att_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            let Some(fname) = fname else { continue };
            let Ok(bytes) = store.read(att_id, &fname) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let lines: Vec<&str> = text.split('\n').collect();
            if let Some(first) = lines.first() {
                if !header_written {
                    consolidated.push_str(first);
                    consolidated.push('\n');
                    header_written = true;
                }
            }
            for line in lines.iter().skip(1) {
                if !line.trim().is_empty() {
                    consolidated.push_str(line);
                    consolidated.push('\n');
                }
            }
        }

        let bulk_id = yaml_str(yaml_map_get(&coord_entries, "bulk_migration_id")).unwrap_or_default();
        let email = yaml_str(yaml_map_get(&coord_entries, "email"));
        let filename = format!("tii_ap_bulk_migration_report_{bulk_id}.csv");

        // Save consolidated attachment inside a separate write or via pool (no deadlock: different tables)
        let att_id = save_csv_attachment_in_tx(
            &mut tx,
            env,
            root_account_id,
            root_account_id,
            &filename,
            consolidated.as_bytes(),
            shard,
        )
        .await?;
        let download_url = report_download_url(att_id, root_account_id);

        if let Some(ref to) = email {
            let any_failed = all_migrations.iter().any(|m| m.workflow_state == "failed");
            let count = all_migrations.len();
            let subject = "Turnitin Asset Processor Bulk Migration Report";
            let body = if any_failed {
                format!(
                    "The bulk Turnitin migration from LTI 2.0 to LTI 1.3 Asset Processor has completed with some failures.\n\n\
                     Migrated {count} account(s). Some migrations failed - please review the report for details.\n\n\
                     Click here to download the consolidated report: {download_url}"
                )
            } else {
                format!(
                    "The bulk Turnitin migration from LTI 2.0 to LTI 1.3 Asset Processor has completed successfully.\n\n\
                     Migrated {count} account(s).\n\n\
                     Click here to download the consolidated report: {download_url}"
                )
            };
            if let Err(e) = send_plain_email(env, root_account_id, to, subject, &body).await {
                tracing::error!("Failed to send consolidated migration report email: {e}");
            }
        }

        coord_entries.retain(|(k, _)| {
            !matches!(k, Y::Symbol(s) | Y::Str(s) if s == "report_created" || s == "consolidated_report_url")
        });
        coord_entries.push((Y::Symbol("report_created".into()), Y::Bool(true)));
        coord_entries.push((
            Y::Symbol("consolidated_report_url".into()),
            Y::Str(download_url),
        ));
        let encoded = yaml::encode(&Y::Hash(coord_entries));
        sqlx::query(
            "UPDATE progresses
             SET results = $2, workflow_state = 'completed', completion = 100.0, updated_at = $3
             WHERE id = $1",
        )
        .bind(coordinator_id)
        .bind(&encoded)
        .bind(env.now())
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;

        tx.commit().await.map_err(|e| e.to_string())?;
        Ok(())
    }
    .await;

    if let Err(e) = outcome {
        capture_exception(pool, &e, env.now(), results).await;
        tracing::error!("Failed to check and send consolidated email: {e}");
    }
}

async fn save_csv_attachment_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    env: &Env<'_>,
    account_id: i64,
    root_account_id: i64,
    filename: &str,
    bytes: &[u8],
    shard: i64,
) -> Result<i64, String> {
    let now = env.now();
    let store = LocalStore::from_env(env.local).map_err(|e| format!("{e:?}"))?;
    let folder = files::get_or_create_unfiled_folder(
        env.pool,
        "Account",
        account_id,
        root_account_id,
        now,
    )
    .await
    .map_err(|e| e.to_string())?;
    let att_root = crate::job_handlers::attachment_root(env.pool, root_account_id).await.map_err(|e| e.to_string())?;
    let att = files::insert_attachment(
        env.pool,
        &files::NewAttachment {
            context_type: "Account",
            context_id: account_id,
            root_account_id: att_root,
            folder_id: Some(folder.id),
            user_id: None,
            filename,
            display_name: filename,
            content_type: "text/csv",
            uuid: &canvas_web_core::ctx::random_alnum(40),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(bytes.len() as i64),
            md5: Some(&file_store::md5_hex(bytes)),
            now,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    store
        .write(att.id, filename, bytes)
        .map_err(|e| format!("write consolidated csv: {e:?}"))?;
    file_store::enqueue_infer_encoding(tx, att.id, shard, now)
        .await
        .map_err(|e| format!("enqueue infer_encoding: {e:?}"))?;
    lti_rows::touch_context(env.pool, "Account", account_id, now)
        .await
        .map_err(|e| e.to_string())?;
    Ok(att.id)
}

async fn capture_exception(
    pool: &canvas_db::PgPool,
    message: &str,
    now: NaiveDateTime,
    results: &mut MigrationResults,
) {
    let inserted: Result<i64, _> = sqlx::query_scalar(
        "INSERT INTO error_reports (subject, category, message, created_at, updated_at)
         VALUES ($1, 'tii_migration', $2, $3, $3)
         RETURNING id",
    )
    .bind(message.chars().take(255).collect::<String>())
    .bind(message)
    .bind(now)
    .fetch_one(pool)
    .await;
    if let Ok(err_id) = inserted {
        results.error_report_ids.push(err_id);
    }
}
