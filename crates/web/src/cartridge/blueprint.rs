//! Blueprint / MasterCourses sync pipeline:
//! - `MasterCourses::MasterMigration#perform_exports` (+ `fail_export_with_error!`)
//! - `MasterCourses::MasterMigration.start_new_migration!`
//! - `MasterCourses::MasterTemplate#destroy_subscriptions`
//! - `MasterExportContext` for `cartridge::export` (master migration IDs, selective export,
//!   `MasterContentTag` creation, created/updated/deleted tracking, attachments & syllabus)
//! - `MasterImportContext` for `cartridge::importer` (`ChildContentTag` creation,
//!   downstream-change protection & skipped items, blueprint deletions, folder/attachment sync,
//!   syllabus tracking + versioning, `MigrationResult` & `MasterMigration#update_import_state!`,
//!   and `blueprint_content_added` / `blueprint_sync_complete` notifications).

use super::export;
use canvas_core::id::IDS_PER_SHARD;
use canvas_core::yaml::{RubyValue as R, Time as YamlTime, encode_ruby};
use canvas_db::files_store as files;
use canvas_db::master_courses::{
    self as mdb, EditType, LockType, RestrictedModel, Restrictions,
};
use canvas_db::migrations_rows as migdb;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::registry::Call;
use canvas_jobs::ruby::{
    self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions,
};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::file_store::{self as fs, md5_hex};
use canvas_web_core::routes::calendar::tz::CalTz;
use canvas_web_core::routes::migrations as yaml_settings;
use chrono::{Datelike, NaiveDateTime, TimeDelta, Timelike};
use serde_json::{Map, Value as V, json};
use sqlx::{PgPool, Row};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub const PERFORM_EXPORTS_TAG: &str = "MasterCourses::MasterMigration#perform_exports";
pub const START_NEW_MIGRATION_TAG: &str = "MasterCourses::MasterMigration.start_new_migration!";
pub const DESTROY_SUBSCRIPTIONS_TAG: &str = "MasterCourses::MasterTemplate#destroy_subscriptions";

// =========================================================================
// YAML & Setting Helpers
// =========================================================================

fn parse_yaml_entries(raw: Option<&str>) -> Vec<(R, R)> {
    let entries = yaml_settings::yaml_hash_entries(raw);
    if !entries.is_empty() {
        return entries;
    }
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    match canvas_core::yaml::decode_job(raw) {
        Ok(R::Hash(e) | R::HashWithIndifferentAccess(e)) => e,
        _ => Vec::new(),
    }
}

fn entry_get<'a>(entries: &'a [(R, R)], key: &str) -> Option<&'a R> {
    entries.iter().find_map(|(k, v)| match k {
        R::Symbol(s) | R::Str(s) if s == key => Some(v),
        _ => None,
    })
}

fn entry_set_sym(entries: &mut Vec<(R, R)>, key: &str, val: R) {
    for (k, v) in entries.iter_mut() {
        if matches!(k, R::Symbol(s) | R::Str(s) if s == key) {
            *k = R::Symbol(key.to_string());
            *v = val;
            return;
        }
    }
    entries.push((R::Symbol(key.to_string()), val));
}

fn ruby_truthy(v: Option<&R>) -> bool {
    match v {
        Some(R::Bool(b)) => *b,
        Some(R::Int(n)) => *n != 0,
        Some(R::Str(s)) => matches!(s.as_str(), "true" | "1" | "yes" | "on"),
        Some(R::Nil) | None => false,
        Some(_) => true,
    }
}

async fn setting_i64(pool: &PgPool, name: &str, default: i64) -> Result<i64, sqlx::Error> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE name = $1 LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await?;
    Ok(raw.and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(default))
}

fn parse_yaml_naive_dt(v: &R) -> Option<NaiveDateTime> {
    match v {
        R::Time(t) => chrono::NaiveDate::from_ymd_opt(t.year, u32::from(t.month), u32::from(t.day))
            .and_then(|d| {
                d.and_hms_nano_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec), t.nsec)
            })
            .and_then(|dt| dt.checked_sub_signed(TimeDelta::seconds(i64::from(t.utc_offset)))),
        R::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            entry_get(ivars, "utc").and_then(parse_yaml_naive_dt)
        }
        R::Str(s) => {
            let trimmed = s.trim();
            chrono::DateTime::parse_from_rfc3339(trimmed)
                .map(|dt| dt.naive_utc())
                .ok()
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f UTC").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S UTC").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S").ok())
        }
        _ => None,
    }
}

fn course_syllabus_updated_at(settings_raw: Option<&str>) -> Option<NaiveDateTime> {
    let entries = parse_yaml_entries(settings_raw);
    entry_get(&entries, "syllabus_updated_at").and_then(parse_yaml_naive_dt)
}

fn format_global_id(shard_id: i64, local_id: i64) -> i64 {
    if shard_id > 0 && local_id < IDS_PER_SHARD {
        shard_id * IDS_PER_SHARD + local_id
    } else {
        local_id
    }
}

async fn flag_env<'a>(env: &'a Env<'_>, root_account_id: i64) -> Result<canvas_flags::Env<'a>, sqlx::Error> {
    Ok(canvas_flags::Env {
        pool: env.pool,
        registry: env.flags,
        local: env.local,
        site_admin_id: canvas_db::accounts::special(env.pool, "site_admin")
            .await?
            .map(|a| a.id),
        domain_root_account_id: Some(root_account_id),
    })
}

fn naive_to_yaml_time(dt: NaiveDateTime) -> YamlTime {
    YamlTime {
        year: dt.year(),
        month: dt.month() as u8,
        day: dt.day() as u8,
        hour: dt.hour() as u8,
        min: dt.minute() as u8,
        sec: dt.second() as u8,
        nsec: dt.nanosecond(),
        utc: true,
        utc_offset: 0,
    }
}

async fn account_feature_enabled(
    env: &Env<'_>,
    account_id: i64,
    root_account_id: i64,
    feature: &str,
) -> Result<bool, JobError> {
    feature_enabled(env, canvas_db::feature_flags::ContextRef::Account(account_id), root_account_id, feature).await
}

/// `context.feature_enabled?(feature)` from a job.
pub(super) async fn feature_enabled(
    env: &Env<'_>,
    ctx: canvas_db::feature_flags::ContextRef,
    root_account_id: i64,
    feature: &str,
) -> Result<bool, JobError> {
    let fenv = flag_env(env, root_account_id).await?;
    if let Some(target) = canvas_flags::Target::load(&fenv, ctx)
        .await
        .map_err(|e| JobError::new(format!("flag load: {e:?}")))?
    {
        fenv.feature_enabled(&target, feature)
            .await
            .map_err(|e| JobError::new(format!("flag eval: {e:?}")))
    } else {
        Ok(false)
    }
}

pub(super) async fn site_admin_feature_enabled(
    env: &Env<'_>,
    root_account_id: i64,
    feature: &str,
) -> Result<bool, JobError> {
    let fenv = flag_env(env, root_account_id).await?;
    let Some(site_admin_id) = fenv.site_admin_id else {
        return Ok(false);
    };
    let ctx = canvas_db::feature_flags::ContextRef::Account(site_admin_id);
    if let Some(target) = canvas_flags::Target::load(&fenv, ctx)
        .await
        .map_err(|e| JobError::new(format!("flag load: {e:?}")))?
    {
        fenv.feature_enabled(&target, feature)
            .await
            .map_err(|e| JobError::new(format!("flag eval: {e:?}")))
    } else {
        Ok(false)
    }
}

// =========================================================================
// MasterExportContext (Export side of Blueprint sync)
// =========================================================================

pub struct MasterExportContext {
    pub master_migration_id: i64,
    pub master_template_id: i64,
    pub root_account_id: i64,
    pub shard_id: i64,
    pub shard_label: String,
    pub is_selective: bool,
    pub is_primary: bool,
    pub last_export_at: Option<NaiveDateTime>,
    pub history_limit: usize,
    pub export_count: usize,
    pub copy_settings: bool,
    pub export_syllabus: bool,
    pub tag_cache: HashMap<(String, i64), String>,
    pub creations: BTreeMap<String, Vec<String>>,
    pub updates: BTreeMap<String, Vec<String>>,
    pub syllabus_updated: bool,
}

impl MasterExportContext {
    pub fn migration_id_for(&self, asset_prefix: &str, local_id: i64, prepend: &str) -> String {
        let gid = format_global_id(self.shard_id, local_id);
        let key = format!("{prepend}{asset_prefix}_{gid}");
        format!(
            "mastercourse_{}_{}_{}",
            self.shard_label,
            self.master_template_id,
            md5_hex(key.as_bytes())
        )
    }

    pub fn migration_id_for_str(&self, raw: &str, prepend: &str) -> String {
        let key = format!("{prepend}{raw}");
        format!(
            "mastercourse_{}_{}_{}",
            self.shard_label,
            self.master_template_id,
            md5_hex(key.as_bytes())
        )
    }

    /// Exact port of `MasterCourses::MasterMigration#export_object?(obj, ignore_updated_at:)`.
    pub fn should_export(&self, updated_at: Option<NaiveDateTime>, ignore_updated_at: bool) -> bool {
        if !self.is_selective || self.last_export_at.is_none() || ignore_updated_at {
            return true;
        }
        let Some(cutoff) = self.last_export_at else {
            return true;
        };
        updated_at.is_none() || updated_at.unwrap() >= cutoff
    }

    /// Preload all existing `master_courses_master_content_tags` for this template.
    pub async fn load_tags(&mut self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(
            "SELECT content_type, content_id, migration_id
             FROM master_courses_master_content_tags
             WHERE master_template_id = $1",
        )
        .bind(self.master_template_id)
        .fetch_all(pool)
        .await?;
        for (ct, cid, mid) in rows {
            if let Some(m) = mid {
                self.tag_cache.insert((ct, cid), m);
            }
        }
        Ok(())
    }

    /// Exact port of `MasterTemplate#ensure_tag_on_export(obj)` + `MasterMigration#add_exported_asset(obj)`.
    /// `content_type` is ActiveRecord `base_class.name` (e.g. `"DiscussionTopic"` for `Announcement`,
    /// `"Assignment"` for `Assignment`, `"AbstractAssignment"` for `SubAssignment`), while
    /// `class_name` is `asset.class.name` (e.g. `"Announcement"`).
    pub async fn record_exported(
        &mut self,
        pool: &PgPool,
        content_type: &str,
        class_name: &str,
        content_id: i64,
        asset_prefix: &str,
        created_at: Option<NaiveDateTime>,
        now: NaiveDateTime,
    ) -> Result<String, sqlx::Error> {
        let computed = self.migration_id_for(asset_prefix, content_id, "");
        if !self.is_primary {
            return Ok(computed);
        }
        let mig_id = self
            .ensure_tag(pool, content_type, content_id, &computed, now)
            .await?;
        if self.is_selective {
            self.export_count += 1;
            if self.export_count <= self.history_limit {
                let is_created = self.last_export_at.is_none()
                    || created_at.is_some_and(|c| c >= self.last_export_at.unwrap());
                let bucket = if is_created {
                    &mut self.creations
                } else {
                    &mut self.updates
                };
                bucket
                    .entry(class_name.to_string())
                    .or_default()
                    .push(mig_id.clone());
            }
        }
        Ok(mig_id)
    }

    async fn ensure_tag(
        &mut self,
        pool: &PgPool,
        content_type: &str,
        content_id: i64,
        computed_mig_id: &str,
        now: NaiveDateTime,
    ) -> Result<String, sqlx::Error> {
        let key = (content_type.to_string(), content_id);
        if let Some(existing) = self.tag_cache.get(&key) {
            return Ok(existing.clone());
        }
        let inserted: Option<String> = sqlx::query_scalar(
            "INSERT INTO master_courses_master_content_tags
             (master_template_id, content_type, content_id, migration_id, restrictions,
              use_default_restrictions, root_account_id, created_at, updated_at)
             VALUES ($1, $2, $3, $4, NULL, false, $5, $6, $6)
             ON CONFLICT (master_template_id, content_type, content_id) DO NOTHING
             RETURNING migration_id",
        )
        .bind(self.master_template_id)
        .bind(content_type)
        .bind(content_id)
        .bind(computed_mig_id)
        .bind(self.root_account_id)
        .bind(now)
        .fetch_optional(pool)
        .await?;

        let mig_id = if let Some(m) = inserted {
            m
        } else {
            sqlx::query_scalar::<_, Option<String>>(
                "SELECT migration_id FROM master_courses_master_content_tags
                 WHERE master_template_id = $1 AND content_type = $2 AND content_id = $3
                 LIMIT 1",
            )
            .bind(self.master_template_id)
            .bind(content_type)
            .bind(content_id)
            .fetch_optional(pool)
            .await?
            .flatten()
            .unwrap_or_else(|| computed_mig_id.to_string())
        };
        self.tag_cache.insert(key, mig_id.clone());
        Ok(mig_id)
    }

    /// Exact port of `MasterMigration#detect_updated_attachments(type)`.
    pub async fn detect_updated_attachments(
        &mut self,
        pool: &PgPool,
        course_id: i64,
        now: NaiveDateTime,
    ) -> Result<(), sqlx::Error> {
        if !self.is_primary {
            return Ok(());
        }
        let rows: Vec<(i64, Option<NaiveDateTime>, Option<NaiveDateTime>)> =
            if self.is_selective {
                if let Some(cutoff) = self.last_export_at {
                    sqlx::query_as(
                        "SELECT id, created_at, updated_at FROM attachments
                         WHERE context_type = 'Course' AND context_id = $1
                           AND file_state <> 'deleted' AND updated_at > $2
                         ORDER BY id",
                    )
                    .bind(course_id)
                    .bind(cutoff)
                    .fetch_all(pool)
                    .await?
                } else {
                    sqlx::query_as(
                        "SELECT id, created_at, updated_at FROM attachments
                         WHERE context_type = 'Course' AND context_id = $1
                           AND file_state <> 'deleted'
                         ORDER BY id",
                    )
                    .bind(course_id)
                    .fetch_all(pool)
                    .await?
                }
            } else {
                sqlx::query_as(
                    "SELECT id, created_at, updated_at FROM attachments
                     WHERE context_type = 'Course' AND context_id = $1
                       AND file_state <> 'deleted'
                     ORDER BY id",
                )
                .bind(course_id)
                .fetch_all(pool)
                .await?
            };

        for (att_id, created_at, _) in rows {
            self.record_exported(
                pool,
                "Attachment",
                "Attachment",
                att_id,
                "attachment",
                created_at,
                now,
            )
            .await?;
        }
        Ok(())
    }

    pub fn detect_updated_syllabus(&mut self) {
        if self.is_primary && self.is_selective && self.export_syllabus {
            self.syllabus_updated = true;
        }
    }

    fn creations_ruby(&self) -> R {
        R::Hash(
            self.creations
                .iter()
                .map(|(k, v)| {
                    (
                        R::Str(k.clone()),
                        R::Array(v.iter().map(|s| R::Str(s.clone())).collect()),
                    )
                })
                .collect(),
        )
    }

    fn updates_ruby(&self) -> R {
        let mut entries: Vec<(R, R)> = self
            .updates
            .iter()
            .map(|(k, v)| {
                (
                    R::Str(k.clone()),
                    R::Array(v.iter().map(|s| R::Str(s.clone())).collect()),
                )
            })
            .collect();
        if self.syllabus_updated {
            entries.push((R::Str("syllabus".into()), R::Bool(true)));
        }
        R::Hash(entries)
    }
}

// =========================================================================
// Deletions Calculation (`MasterTemplate#deletions_by_type`)
// =========================================================================

async fn deletions_by_type(
    env: &Env<'_>,
    template_id: i64,
    course_id: i64,
    root_account_id: i64,
    shard_id: i64,
    shard_label: &str,
    last_export_started_at: Option<NaiveDateTime>,
) -> Result<BTreeMap<String, Vec<String>>, JobError> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Some(cutoff) = last_export_started_at else {
        return Ok(out);
    };
    let pool = env.pool;

    // Standard `CONTENT_TYPES_FOR_DELETIONS` matching `MasterTemplate#deletions_since_last_export`
    let simple_types: &[(&str, &str)] = &[
        (
            "AssessmentQuestionBank",
            "SELECT id FROM assessment_question_banks
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "AbstractAssignment",
            "SELECT id FROM assignments
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "Assignment",
            "SELECT id FROM assignments
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2 AND type='Assignment'",
        ),
        (
            "AssignmentGroup",
            "SELECT id FROM assignment_groups
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "Attachment",
            "SELECT id FROM attachments
             WHERE context_type='Course' AND context_id=$1 AND file_state='deleted' AND updated_at > $2",
        ),
        (
            "CalendarEvent",
            "SELECT id FROM calendar_events
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "CoursePace",
            "SELECT id FROM course_paces
             WHERE course_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "ContextExternalTool",
            "SELECT id FROM context_external_tools
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "ContextModule",
            "SELECT id FROM context_modules
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "DiscussionTopic",
            "SELECT id FROM discussion_topics
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "LearningOutcome",
            "SELECT id FROM learning_outcomes
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "LearningOutcomeGroup",
            "SELECT id FROM learning_outcome_groups
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "MediaTrack",
            "SELECT mt.id FROM media_tracks mt
             JOIN attachments a ON a.id = mt.attachment_id
             WHERE a.context_type='Course' AND a.context_id=$1 AND a.file_state='deleted' AND mt.updated_at > $2",
        ),
        (
            "Quizzes::Quiz",
            "SELECT id FROM quizzes
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "Rubric",
            "SELECT id FROM rubrics
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
        (
            "WikiPage",
            "SELECT id FROM wiki_pages
             WHERE context_type='Course' AND context_id=$1 AND workflow_state='deleted' AND updated_at > $2",
        ),
    ];

    for (klass, sql) in simple_types {
        let deleted_ids: Vec<i64> = sqlx::query_scalar(sql)
            .bind(course_id)
            .bind(cutoff)
            .fetch_all(pool)
            .await?;
        if deleted_ids.is_empty() {
            continue;
        }
        let mig_ids: Vec<String> = sqlx::query_scalar(
            "SELECT migration_id FROM master_courses_master_content_tags
             WHERE master_template_id = $1 AND content_type = $2
               AND content_id = ANY($3) AND migration_id IS NOT NULL",
        )
        .bind(template_id)
        .bind(*klass)
        .bind(&deleted_ids)
        .fetch_all(pool)
        .await?;
        if !mig_ids.is_empty() {
            out.insert((*klass).to_string(), mig_ids);
        }
    }

    // ContentTag special case: deleted Account-level LearningOutcome links
    let deleted_outcome_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT ct.content_id FROM content_tags ct
         JOIN learning_outcomes lo ON lo.id = ct.content_id
         WHERE ct.context_type='Course' AND ct.context_id=$1
           AND ct.workflow_state='deleted' AND ct.updated_at > $2
           AND ct.content_type='LearningOutcome' AND lo.context_type='Account'",
    )
    .bind(course_id)
    .bind(cutoff)
    .fetch_all(pool)
    .await?;
    if !deleted_outcome_ids.is_empty() {
        let mig_ids: Vec<String> = sqlx::query_scalar(
            "SELECT migration_id FROM master_courses_master_content_tags
             WHERE master_template_id = $1 AND content_type = 'LearningOutcome'
               AND content_id = ANY($2) AND migration_id IS NOT NULL",
        )
        .bind(template_id)
        .bind(&deleted_outcome_ids)
        .fetch_all(pool)
        .await?;
        if !mig_ids.is_empty() {
            out.insert("ContentTag".to_string(), mig_ids);
        }
    }

    // `deletions_for_sub_types`: `Lti::AssetProcessor`
    if account_feature_enabled(env, root_account_id, root_account_id, "lti_asset_processor").await? {
        let ap_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT ap.id FROM lti_asset_processors ap
             JOIN assignments a ON a.id = ap.assignment_id
             WHERE a.context_type='Course' AND a.context_id=$1 AND ap.workflow_state='deleted'",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
        if !ap_ids.is_empty() {
            let mig_ids: Vec<String> = ap_ids
                .into_iter()
                .map(|id| {
                    let gid = format_global_id(shard_id, id);
                    let key = format!("lti:asset_processor_{gid}");
                    format!(
                        "mastercourse_{shard_label}_{template_id}_{}",
                        md5_hex(key.as_bytes())
                    )
                })
                .collect();
            out.insert("Lti::AssetProcessor".to_string(), mig_ids);
        }
    }

    Ok(out)
}

fn deletions_to_json(dels: &BTreeMap<String, Vec<String>>) -> V {
    let mut map = Map::new();
    for (k, v) in dels {
        map.insert(k.clone(), json!(v));
    }
    V::Object(map)
}

fn deletions_to_ruby(dels: &BTreeMap<String, Vec<String>>) -> R {
    R::Hash(
        dels.iter()
            .map(|(k, v)| {
                (
                    R::Str(k.clone()),
                    R::Array(v.iter().map(|s| R::Str(s.clone())).collect()),
                )
            })
            .collect(),
    )
}

// =========================================================================
// Job Handlers
// =========================================================================

struct MasterMigrationRow {
    id: i64,
    master_template_id: i64,
    user_id: Option<i64>,
    root_account_id: Option<i64>,
    export_results: Option<String>,
    migration_settings: Option<String>,
    _workflow_state: String,
    send_notification: bool,
    created_at: NaiveDateTime,
}

async fn load_master_migration(
    pool: &PgPool,
    id: i64,
) -> Result<Option<MasterMigrationRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, master_template_id, user_id, root_account_id, export_results,
                migration_settings, workflow_state, send_notification, created_at
         FROM master_courses_master_migrations
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| MasterMigrationRow {
        id: r.get("id"),
        master_template_id: r.get("master_template_id"),
        user_id: r.get("user_id"),
        root_account_id: r.get("root_account_id"),
        export_results: r.get("export_results"),
        migration_settings: r.get("migration_settings"),
        _workflow_state: r.get("workflow_state"),
        send_notification: r.get("send_notification"),
        created_at: r.get("created_at"),
    }))
}

fn import_error(error: sqlx::Error) -> JobError {
    if let sqlx::Error::Database(db) = &error
        && db.is_foreign_key_violation()
        && let Some(pg) = db.try_downcast_ref::<sqlx::postgres::PgDatabaseError>()
    {
        let message = format!("ERROR:  {}\nDETAIL:  {}\n", pg.message(), pg.detail().unwrap_or_default());
        return JobError::raised("ActiveRecord::InvalidForeignKey", format!("PG::ForeignKeyViolation: {message}"))
            .caused_by(&JobError::raised("PG::ForeignKeyViolation", message));
    }
    error.into()
}

pub async fn fail_export_with_exception(env: &Env<'_>, id: i64, error: &JobError) -> Result<(), JobError> {
    // A missing receiver is discarded by inst-jobs without a report.
    if error.record_not_found && load_master_migration(env.pool, id).await?.is_none() {
        return Ok(());
    }
    if let Some(report) = super::importer::capture_exception(env, "master_course_migration", error).await? {
        let report_id = format_global_id(env.current_shard_id().await?, report);
        save_export_failure(env, id, "error_report_id", R::Int(report_id)).await?;
    } else {
        fail_export_with_error(env, id, &error.message).await?;
    }
    Ok(())
}

/// `MasterCourses::MasterMigration#fail_export_with_error!`
pub async fn fail_export_with_error(
    env: &Env<'_>,
    master_migration_id: i64,
    error_message: &str,
) -> Result<(), sqlx::Error> {
    save_export_failure(env, master_migration_id, "error_message", R::Str(error_message.into())).await
}

async fn save_export_failure(env: &Env<'_>, master_migration_id: i64, key: &str, value: R) -> Result<(), sqlx::Error> {
    let Some(mm) = load_master_migration(env.pool, master_migration_id).await? else {
        return Ok(());
    };
    let mut entries = parse_yaml_entries(mm.export_results.as_deref());
    entry_set_sym(&mut entries, key, value);
    let yaml = encode_ruby(&R::Hash(entries));
    sqlx::query(
        "UPDATE master_courses_master_migrations
         SET workflow_state = 'exports_failed', export_results = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(master_migration_id)
    .bind(&yaml)
    .bind(env.now())
    .execute(env.pool)
    .await?;
    Ok(())
}

/// `MasterCourses::MasterMigration#perform_exports(priority: Delayed::LOW_PRIORITY)`
pub async fn perform_exports(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected MasterCourses::MasterMigration"));
    };
    if class != "MasterCourses::MasterMigration" {
        return Err(JobError::new("Expected MasterCourses::MasterMigration"));
    }
    let mm_id = *id;
    let prio: i32 = match call.keyword("priority").or_else(|| {
        call.args.first().and_then(|v| match v {
            R::Hash(e) | R::HashWithIndifferentAccess(e) => entry_get(e, "priority"),
            _ => None,
        })
    }) {
        Some(R::Int(n)) => i32::try_from(*n).unwrap_or(priority::LOW),
        _ => priority::LOW,
    };

    let res = perform_exports_inner(env, mm_id, prio, call.shard_id).await;
    if let Err(err) = &res {
        let _ = fail_export_with_exception(env, mm_id, err).await;
    }
    res
}

async fn perform_exports_inner(
    env: &Env<'_>,
    mm_id: i64,
    prio: i32,
    job_shard_id: Option<i64>,
) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();
    let mm = load_master_migration(pool, mm_id)
        .await?
        .ok_or_else(|| JobError::not_found("MasterCourses::MasterMigration"))?;

    // 1. Transition to exporting & set exports_started_at
    sqlx::query(
        "UPDATE master_courses_master_migrations
         SET workflow_state = 'exporting', exports_started_at = $2, updated_at = $2
         WHERE id = $1",
    )
    .bind(mm.id)
    .bind(now)
    .execute(pool)
    .await?;

    let tpl_row = sqlx::query(
        "SELECT id, course_id, root_account_id, created_at
         FROM master_courses_master_templates WHERE id = $1",
    )
    .bind(mm.master_template_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| JobError::not_found("MasterCourses::MasterTemplate"))?;
    let template_id: i64 = tpl_row.get("id");
    let master_course_id: i64 = tpl_row.get("course_id");
    let template_created_at: NaiveDateTime = tpl_row.get("created_at");

    let course_row = sqlx::query(
        "SELECT id, root_account_id, settings FROM courses WHERE id = $1",
    )
    .bind(master_course_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| JobError::not_found("Course"))?;
    let root_account_id: i64 = mm
        .root_account_id
        .or_else(|| tpl_row.get("root_account_id"))
        .unwrap_or_else(|| course_row.get("root_account_id"));
    let master_course_settings: Option<String> = course_row.get("settings");

    // 2. Load active child subscriptions (rejecting deleted child courses)
    let subs: Vec<(i64, i64, bool, Option<i64>)> = sqlx::query_as(
        "SELECT cs.id, cs.child_course_id, COALESCE(cs.use_selective_copy, false), cs.root_account_id
         FROM master_courses_child_subscriptions cs
         JOIN courses c ON c.id = cs.child_course_id
         WHERE cs.master_template_id = $1
           AND cs.workflow_state = 'active'
           AND c.workflow_state <> 'deleted'
         ORDER BY cs.id ASC",
    )
    .bind(template_id)
    .fetch_all(pool)
    .await?;

    let mut export_results_entries = parse_yaml_entries(mm.export_results.as_deref());

    if subs.is_empty() {
        entry_set_sym(
            &mut export_results_entries,
            "message",
            R::Str("No child courses to export to".into()),
        );
        let er_yaml = encode_ruby(&R::Hash(export_results_entries));
        sqlx::query(
            "UPDATE master_courses_master_migrations
             SET workflow_state = 'completed', export_results = $2, updated_at = $3
             WHERE id = $1",
        )
        .bind(mm.id)
        .bind(&er_yaml)
        .bind(now)
        .execute(pool)
        .await?;
        if mm.send_notification {
            if let Some(uid) = mm.user_id {
                dispatch_blueprint_sync_complete(env, mm.id, uid, job_shard_id, now).await?;
            }
        }
        return Ok(());
    }

    // 3. Partition into up-to-date (selective) and new (full) subscriptions
    let (up_to_date_subs, new_subs): (Vec<_>, Vec<_>) =
        subs.into_iter().partition(|s| s.2);

    let last_export_started_at: Option<NaiveDateTime> = sqlx::query_scalar(
        "SELECT exports_started_at FROM master_courses_master_migrations
         WHERE master_template_id = $1 AND workflow_state = 'completed'
         ORDER BY id DESC LIMIT 1",
    )
    .bind(template_id)
    .fetch_optional(pool)
    .await?
    .flatten();

    let shard_id = env.current_shard_id().await?;
    let shard_label = if shard_id > 0 { shard_id.to_string() } else { "default".into() };
    // Switchman loads the receiver and its associations on their home
    // shard, but new ContentExport and ContentMigration records belong to
    // the shard active when inst-jobs invoked perform_exports.
    let queue_shard = match job_shard_id {
        Some(id) => id,
        None => canvas_db::default_shard_id(&env.login_pool()).await?,
    };
    let queue_pool = if shard_id == queue_shard {
        pool.clone()
    } else {
        let login = env.login_pool();
        canvas_db::shards::shard_pool(&login, queue_shard).await?.unwrap_or(login)
    };
    let queue_env = Env { pool: &queue_pool, ..*env };
    let on_queue = |id| canvas_db::shards::relative_to(id, shard_id, queue_shard);
    let export_user = mm.user_id.map(on_queue).transpose()?;
    let history_limit = setting_i64(pool, "master_courses_history_count", 150)
        .await?
        .max(0) as usize;
    let ms_entries = parse_yaml_entries(mm.migration_settings.as_deref());
    let copy_settings_override = entry_get(&ms_entries, "copy_settings").map(|v| ruby_truthy(Some(v)));
    let send_item_notifications = ruby_truthy(entry_get(&ms_entries, "send_item_notifications"));
    let publish_after_initial_sync = entry_get(&ms_entries, "publish_after_initial_sync");
    let syllabus_updated_at = course_syllabus_updated_at(master_course_settings.as_deref());

    let mut queued_cms: Vec<(i64, i64, i64)> = Vec::new(); // (cm_id, child_course_id, child_root_account_id)
    let mut failed = false;

    for (is_selective, group_subs, is_primary) in [
        (true, &up_to_date_subs, true),
        (false, &new_subs, up_to_date_subs.is_empty()),
    ] {
        if group_subs.is_empty() || failed {
            continue;
        }
        let type_sym = if is_selective { "selective" } else { "full" };
        let copy_settings = copy_settings_override.unwrap_or(!is_selective);
        let export_syllabus = !is_selective
            || syllabus_updated_at
                .is_some_and(|ts| ts > last_export_started_at.unwrap_or(template_created_at));

        let deletions = if is_selective {
            Some(
                deletions_by_type(
                    env,
                    template_id,
                    master_course_id,
                    root_account_id,
                    shard_id,
                    &shard_label,
                    last_export_started_at,
                )
                .await?,
            )
        } else {
            None
        };
        let dels_json = deletions.as_ref().map(deletions_to_json);

        // Create ContentExport row
        let ce_settings_yaml = yaml_settings::encode_settings(vec![
            (R::Str("master_migration_type".into()), R::Symbol(type_sym.into())),
            (R::Str("master_migration_id".into()), R::Str(on_queue(mm.id)?.to_string())),
            (R::Str("primary_master_migration".into()), R::Bool(is_primary)),
            (
                R::Str("selected_content".into()),
                R::HashWithIndifferentAccess(vec![
                    (R::Str("all_course_settings".into()), R::Bool(copy_settings)),
                    (R::Str("syllabus_body".into()), R::Bool(export_syllabus)),
                ]),
            ),
        ]);
        let ce_id: i64 = sqlx::query_scalar(
            "INSERT INTO content_exports
             (context_type, context_id, export_type, settings, user_id, workflow_state,
              global_identifiers, created_at, updated_at)
             VALUES ('Course', $1, 'master_course_copy', $2, $3, 'created',
               NOT EXISTS (SELECT 1 FROM content_exports
                 WHERE context_type='Course' AND context_id=$1 AND global_identifiers=false
                   AND export_type IN ('common_cartridge','course_copy','master_course_copy','qti','quizzes2')),
               $4, $4)
             RETURNING id",
        )
        .bind(on_queue(master_course_id)?)
        .bind(&ce_settings_yaml)
        .bind(export_user)
        .bind(now)
        .fetch_one(&queue_pool)
        .await?;

        let mut mctx = MasterExportContext {
            master_migration_id: mm.id,
            master_template_id: template_id,
            root_account_id,
            shard_id,
            shard_label: shard_label.clone(),
            is_selective,
            is_primary,
            last_export_at: last_export_started_at,
            history_limit,
            export_count: 0,
            copy_settings,
            export_syllabus,
            tag_cache: HashMap::new(),
            creations: BTreeMap::new(),
            updates: BTreeMap::new(),
            syllabus_updated: false,
        };
        mctx.load_tags(pool).await?;

        let export_res = canvas_jobs::worker::on_shard(
            env.login_pool(),
            queue_shard,
            export::run_content_export_with_master(
                &queue_env, ce_id, None, super::Version::V11, dels_json.as_ref(), Some((env, &mut mctx)),
            ),
        ).await?;

        // Save referenced_files metadata on ContentExport if any
        if !export_res.referenced_file_ids.is_empty() {
            let ref_rows: Vec<(i64, String)> = sqlx::query_as(
                "SELECT id, context_type FROM attachments WHERE id = ANY($1)",
            )
            .bind(&export_res.referenced_file_ids)
            .fetch_all(pool)
            .await?;
            let user_file_ids: Vec<R> = ref_rows
                .iter()
                .filter(|(_, ct)| ct == "User")
                .map(|(id, _)| R::Int(*id))
                .collect();
            let file_mig_ids: Vec<R> = export_res
                .referenced_file_ids
                .iter()
                .map(|id| R::Str(mctx.migration_id_for("attachment", *id, "")))
                .collect();
            let cur_settings: Option<String> =
                sqlx::query_scalar("SELECT settings FROM content_exports WHERE id = $1")
                    .bind(ce_id)
                    .fetch_optional(&queue_pool)
                    .await?
                    .flatten();
            let mut s_entries = parse_yaml_entries(cur_settings.as_deref());
            entry_set_sym(&mut s_entries, "referenced_user_file_ids", R::Array(user_file_ids));
            entry_set_sym(&mut s_entries, "referenced_file_migration_ids", R::Array(file_mig_ids));
            let s_yaml = yaml_settings::encode_settings(s_entries);
            sqlx::query("UPDATE content_exports SET settings = $2, updated_at = $3 WHERE id = $1")
                .bind(ce_id)
                .bind(&s_yaml)
                .bind(env.now())
                .execute(&queue_pool)
                .await?;
        }

        if export_res.workflow_state == "exported_for_course_copy" {
            if is_primary {
                mctx.detect_updated_attachments(pool, master_course_id, env.now())
                    .await?;
                mctx.detect_updated_syllabus();
            }

            let mut type_hash = vec![
                (
                    R::Symbol("subscriptions".into()),
                    R::Array(group_subs.iter().map(|s| on_queue(s.0).map(R::Int)).collect::<Result<_, _>>()?),
                ),
                (R::Symbol("content_export_id".into()), R::Int(ce_id)),
            ];
            if is_selective {
                let dels_ruby = deletions
                    .as_ref()
                    .map(deletions_to_ruby)
                    .unwrap_or_else(|| R::Hash(Vec::new()));
                type_hash.push((R::Symbol("deleted".into()), dels_ruby));
                type_hash.push((R::Symbol("created".into()), mctx.creations_ruby()));
                type_hash.push((R::Symbol("updated".into()), mctx.updates_ruby()));
            }
            entry_set_sym(&mut export_results_entries, type_sym, R::Hash(type_hash));

            // Keep the export results if building an import raises. Rails
            // saves the in-memory hash in fail_export_with_error!.
            if shard_id != queue_shard {
                sqlx::query("UPDATE master_courses_master_migrations SET export_results=$2 WHERE id=$1")
                    .bind(mm.id).bind(encode_ruby(&R::Hash(export_results_entries.clone())))
                    .execute(pool).await?;
            }

            // generate_imports
            for &(sub_id, child_course_id, _, sub_root_opt) in group_subs {
                let child_root = sub_root_opt.unwrap_or(root_account_id);
                let mut cm_ms = vec![
                    (R::Symbol("skip_import_notification".into()), R::Bool(true)),
                    (R::Symbol("hide_from_index".into()), R::Bool(true)),
                    (R::Symbol("master_course_export_id".into()), R::Int(ce_id)),
                    (R::Symbol("master_migration_id".into()), R::Int(on_queue(mm.id)?)),
                ];
                if send_item_notifications {
                    cm_ms.push((R::Symbol("send_item_notifications".into()), R::Bool(true)));
                }
                cm_ms.push((
                    R::Symbol("publish_after_completion".into()),
                    if is_selective { R::Bool(false) } else { publish_after_initial_sync.cloned().unwrap_or(R::Nil) },
                ));
                let cm_ms_yaml = yaml_settings::encode_settings(cm_ms);
                let cm_id: i64 = sqlx::query_scalar(
                    "INSERT INTO content_migrations
                     (context_type, context_id, migration_type, migration_settings,
                      child_subscription_id, source_course_id, workflow_state,
                      exported_attachment_id, user_id, root_account_id, created_at, updated_at)
                     VALUES ('Course', $1, 'master_course_import', $2, $3, $4, 'exported',
                             $5, $6, $7, $8, $8)
                     RETURNING id",
                )
                .bind(on_queue(child_course_id)?)
                .bind(&cm_ms_yaml)
                .bind(on_queue(sub_id)?)
                .bind(on_queue(master_course_id)?)
                .bind(export_res.attachment_id)
                .bind(export_user)
                .bind(on_queue(child_root)?)
                .bind(env.now())
                .fetch_one(&queue_pool)
                .await
                .map_err(import_error)?;

                sqlx::query(
                    "INSERT INTO master_courses_migration_results
                     (master_migration_id, content_migration_id, import_type, child_subscription_id,
                      state, results, root_account_id, created_at, updated_at)
                     VALUES ($1, $2, $3, $4, 'queued', NULL, $5, $6, $6)",
                )
                .bind(mm.id)
                .bind(cm_id)
                .bind(type_sym)
                .bind(sub_id)
                .bind(root_account_id)
                .bind(env.now())
                .execute(pool)
                .await?;

                queued_cms.push((cm_id, child_course_id, child_root));
            }
            let er_yaml = encode_ruby(&R::Hash(export_results_entries.clone()));
            sqlx::query(
                "UPDATE master_courses_master_migrations
                 SET export_results = $2, updated_at = $3
                 WHERE id = $1",
            )
            .bind(mm.id)
            .bind(&er_yaml)
            .bind(env.now())
            .execute(pool)
            .await?;
        } else {
            fail_export_with_error(
                env,
                mm.id,
                &format!("{type_sym} content export {ce_id} failed"),
            )
            .await?;
            failed = true;
        }
    }

    if !failed {
        let queued_now = env.now();
        let er_yaml = encode_ruby(&R::Hash(export_results_entries));
        sqlx::query(
            "UPDATE master_courses_master_migrations
             SET workflow_state = 'imports_queued', imports_queued_at = $2,
                 export_results = $3, updated_at = $2
             WHERE id = $1",
        )
        .bind(mm.id)
        .bind(queued_now)
        .bind(&er_yaml)
        .execute(pool)
        .await?;

        let hours = setting_i64(pool, "master_course_export_job_expiration_hours", 24).await?;
        let imports_expire_at = mm.created_at + TimeDelta::hours(hours);
        for (cm_id, child_course_id, child_root) in queued_cms {
            queue_master_import_cm(
                env,
                cm_id,
                child_course_id,
                child_root,
                imports_expire_at,
                prio,
                job_shard_id,
                queued_now,
            )
            .await?;
        }
    }

    Ok(())
}

/// Exact port of `ContentMigration#queue_migration(MigrationPluginStub, expires_at:, priority:)`.
#[allow(clippy::too_many_arguments)]
async fn queue_master_import_cm(
    env: &Env<'_>,
    cm_id: i64,
    child_course_id: i64,
    child_root_account_id: i64,
    expires_at: NaiveDateTime,
    prio: i32,
    job_shard_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let pool = env.pool;
    let block_hours = setting_i64(pool, "content_migration_job_block_hours", 4).await?;
    let running_cutoff = now - TimeDelta::hours(block_hours);
    let blocked: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM content_migrations
            WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state IN ('created','queued','pre_processing','pre_processed','exporting','importing')
              AND id < $2
              AND started_at > $3
        )",
    )
    .bind(child_course_id)
    .bind(cm_id)
    .bind(running_cutoff)
    .fetch_one(pool)
    .await?;

    if blocked {
        sqlx::query("UPDATE content_migrations SET workflow_state = 'queued', updated_at = $2 WHERE id = $1")
            .bind(cm_id)
            .bind(now)
            .execute(pool)
            .await?;
        let delay_mins = setting_i64(pool, "content_migration_requeue_delay_minutes", 60).await?;
        let run_at = now + TimeDelta::minutes(delay_mins);
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("ContentMigration", cm_id, "queue_migration")
                .args(vec![R::Class("MasterCourses::MasterMigration::MigrationPluginStub".into())])
                .kwarg("retry_count", R::Int(1))
                .kwarg("expires_at", R::Time(naive_to_yaml_time(expires_at))),
        );
        let opts = RubyOptions {
            run_at: Some(run_at),
            shard_id: job_shard_id,
            ..RubyOptions::default()
        };
        let mut conn = env.job_tx().await?;
        ruby_jobs::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(|e| JobError::new(format!("enqueue retry queue_migration: {e:?}")))?;
        conn.commit().await?;
        return Ok(());
    }

    // MigrationPluginStub selects the import job immediately. It does not
    // set migration_settings[:import_immediately], which would leave the
    // progress record for an enclosing conversion worker to complete.
    sqlx::query("DELETE FROM migration_issues WHERE content_migration_id = $1")
        .bind(cm_id)
        .execute(pool)
        .await?;
    let raw_ms: Option<String> =
        sqlx::query_scalar("SELECT migration_settings FROM content_migrations WHERE id = $1")
            .bind(cm_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    let defaults: Option<String> = sqlx::query_scalar("SELECT settings FROM accounts WHERE id=$1")
        .bind(child_root_account_id)
        .fetch_optional(pool)
        .await?
        .flatten();
    let ms = yaml_settings::default_migration_settings(
        parse_yaml_entries(raw_ms.as_deref()), "master_course_import", Some("Course"), cm_id, defaults.as_deref(),
    );
    if yaml_settings::migration_date_errors(&ms).is_empty() {
        let ms_yaml = yaml_settings::encode_settings(ms);
        sqlx::query(
            "UPDATE content_migrations
             SET workflow_state = 'importing', migration_settings = $2, updated_at = $3
             WHERE id = $1",
        )
        .bind(cm_id)
        .bind(&ms_yaml)
        .bind(now)
        .execute(pool)
        .await?;
    }

    let shard_id_num = env.current_shard_id().await?;
    let acct_gid = format_global_id(shard_id_num, child_root_account_id);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("ContentMigration", cm_id, "import_content")
            .permanent_fail_cb("fail_with_error!"),
    );
    let opts = RubyOptions {
        priority: prio,
        max_attempts: 1,
        expires_at: Some(expires_at),
        strand: Strand::N(
            "migrations:import_content".into(),
            Some(format!("master_course_{acct_gid}")),
        ),
        shard_id: job_shard_id,
        ..RubyOptions::default()
    };
    let mut conn = env.job_tx().await?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|e| JobError::new(format!("enqueue import_content: {e:?}")))?;
    conn.commit().await?;
    Ok(())
}

/// `MasterCourses::MasterMigration.start_new_migration!(master_template, user, opts = {})`
pub async fn start_new_migration(
    env: &Env<'_>,
    call: &Call,
) -> Result<(), JobError> {
    let [
        R::ActiveRecord { class: tpl_cls, id: tpl_id },
        user_arg,
        rest @ ..,
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Expected master_template and user"));
    };
    if tpl_cls != "MasterCourses::MasterTemplate" {
        return Err(JobError::new("Expected MasterCourses::MasterTemplate"));
    }
    let user_id: Option<i64> = match user_arg {
        R::ActiveRecord { class, id } if class == "User" => Some(*id),
        R::Nil => None,
        _ => return Err(JobError::new("Expected User")),
    };
    let opts_entries: Vec<(R, R)> = match rest {
        [R::Hash(e) | R::HashWithIndifferentAccess(e)] => e.clone(),
        _ => Vec::new(),
    };
    let get_opt = |k: &str| {
        call.keyword(k).or_else(|| entry_get(&opts_entries, k))
    };
    let retry_later = ruby_truthy(get_opt("retry_later"));
    let prio: i32 = match get_opt("priority") {
        Some(R::Int(n)) => i32::try_from(*n).unwrap_or(priority::LOW),
        _ => priority::LOW,
    };

    let pool = env.pool;
    let now = env.now();
    let hours = setting_i64(pool, "master_course_export_job_expiration_hours", 24).await?;
    let mut tx = pool.begin().await?;
    let tpl = sqlx::query(
        "SELECT id, course_id, root_account_id, active_migration_id
         FROM master_courses_master_templates WHERE id = $1 FOR UPDATE",
    )
    .bind(tpl_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| JobError::not_found("MasterCourses::MasterTemplate"))?;
    let course_id: i64 = tpl.get("course_id");
    let active_id: Option<i64> = tpl.get("active_migration_id");
    let root_account_id: i64 = match tpl.get::<Option<i64>, _>("root_account_id") {
        Some(id) => id,
        None => sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_one(&mut *tx)
            .await?,
    };

    let still_running = if let Some(aid) = active_id {
        let row: Option<(String, NaiveDateTime)> = sqlx::query_as(
            "SELECT workflow_state, created_at FROM master_courses_master_migrations WHERE id = $1",
        )
        .bind(aid)
        .fetch_optional(&mut *tx)
        .await?;
        row.is_some_and(|(ws, created_at)| {
            matches!(ws.as_str(), "created" | "queued" | "exporting" | "imports_queued")
                && created_at > now - TimeDelta::hours(hours)
        })
    } else {
        false
    };

    if still_running {
        tx.commit().await?;
        if retry_later {
            let shard_num = canvas_db::default_shard_id(pool).await?;
            let gid = format_global_id(shard_num, *tpl_id);
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class("MasterCourses::MasterMigration", "start_new_migration!")
                    .args(call.args.clone()),
            );
            let opts = RubyOptions {
                singleton: Some(format!("retry_start_master_migration_{gid}")),
                run_at: Some(now + TimeDelta::minutes(10)),
                shard_id: call.shard_id,
                ..RubyOptions::default()
            };
            let mut conn = pool.acquire().await?;
            ruby_jobs::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(|e| JobError::new(format!("retry start_new_migration: {e:?}")))?;
            return Ok(());
        }
        return Err(JobError::new(
            "cannot start new migration while another one is running",
        ));
    }

    let comment = match get_opt("comment") {
        Some(R::Str(s)) => Some(s.clone()),
        _ => None,
    };
    let send_notification = ruby_truthy(get_opt("send_notification"));
    let mut ms_entries = Vec::new();
    for key in ["copy_settings", "send_item_notifications", "publish_after_initial_sync"] {
        if let Some(v) = get_opt(key) {
            entry_set_sym(&mut ms_entries, key, R::Bool(ruby_truthy(Some(v))));
        }
    }
    let ms_yaml = encode_ruby(&R::Hash(ms_entries));

    let mm_id: i64 = sqlx::query_scalar(
        "INSERT INTO master_courses_master_migrations
         (master_template_id, user_id, root_account_id, workflow_state,
          comment, send_notification, migration_settings, export_results, created_at, updated_at)
         VALUES ($1, $2, $3, 'queued', $4, $5, $6, '--- {}\n', $7, $7)
         RETURNING id",
    )
    .bind(tpl_id)
    .bind(user_id)
    .bind(root_account_id)
    .bind(comment.as_deref())
    .bind(send_notification)
    .bind(&ms_yaml)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE master_courses_master_templates
         SET active_migration_id = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(tpl_id)
    .bind(mm_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let shard_num = canvas_db::default_shard_id(pool).await?;
    let acct_gid = format_global_id(shard_num, root_account_id);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("MasterCourses::MasterMigration", mm_id, "perform_exports")
            .kwarg("priority", R::Int(i64::from(prio)))
            .sender(if env.local { canvas_jobs::ruby::Sender::SelfObject } else { canvas_jobs::ruby::Sender::Bypass })
            .permanent_fail_cb("fail_export_with_error!"),
    );
    let opts = RubyOptions {
        priority: prio,
        max_attempts: 1,
        expires_at: Some(now + TimeDelta::hours(hours)),
        strand: Strand::N("master_course_exports".into(), Some(acct_gid.to_string())),
        shard_id: call.shard_id,
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|e| JobError::new(format!("enqueue perform_exports: {e:?}")))?;
    Ok(())
}

/// `MasterCourses::MasterTemplate#destroy_subscriptions`
pub async fn destroy_subscriptions(
    env: &Env<'_>,
    call: &Call,
) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected MasterCourses::MasterTemplate"));
    };
    if class != "MasterCourses::MasterTemplate" {
        return Err(JobError::new("Expected MasterCourses::MasterTemplate"));
    }
    let shard_label = match env.current_shard_id().await? {
        0 => "default".to_string(),
        id => id.to_string(),
    };
    mdb::destroy_subscriptions_for_template(env.pool, *id, &shard_label, env.now()).await?;
    Ok(())
}

// =========================================================================
// MasterImportContext (Import side of Blueprint sync)
// =========================================================================

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkippedItem {
    MigId(String),
    Syllabus,
}

#[derive(Clone, Debug)]
pub struct ChildTagInfo {
    pub id: i64,
    pub migration_id: Option<String>,
    pub downstream_changes: Vec<String>,
}

pub struct MasterImportContext {
    pub child_subscription_id: i64,
    pub master_template_id: i64,
    pub master_migration_id: i64,
    pub root_account_id: i64,
    pub shard_id: i64,
    pub shard_label: String,
    pub restrictions: HashMap<String, Restrictions>,
    pub child_tags: HashMap<(String, i64), ChildTagInfo>,
    pub skipped_items: BTreeSet<SkippedItem>,
}

fn parse_downstream_changes(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    match canvas_core::yaml::decode(s) {
        Ok(canvas_core::yaml::Value::Array(arr)) => arr
            .into_iter()
            .filter_map(|v| match v {
                canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => Some(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn encode_downstream_changes(cols: &[String]) -> String {
    let arr = R::Array(cols.iter().map(|c| R::Str(c.clone())).collect());
    encode_ruby(&arr)
}

impl MasterImportContext {
    pub async fn load(
        env: &Env<'_>,
        child_subscription_id: i64,
        master_migration_id: i64,
        root_account_id: i64,
    ) -> Result<Self, JobError> {
        let pool = env.pool;
        let master_template_id: i64 = sqlx::query_scalar(
            "SELECT master_template_id FROM master_courses_child_subscriptions WHERE id = $1",
        )
        .bind(child_subscription_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found("MasterCourses::ChildSubscription"))?;

        let shard_id = env.current_shard_id().await?;
        let shard_label = if shard_id > 0 { shard_id.to_string() } else { "default".into() };

        // Preload master restrictions (`master_template.preload_restrictions!`)
        let r_rows: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT migration_id, restrictions
             FROM master_courses_master_content_tags
             WHERE master_template_id = $1 AND migration_id IS NOT NULL",
        )
        .bind(master_template_id)
        .fetch_all(pool)
        .await?;
        let mut restrictions = HashMap::with_capacity(r_rows.len());
        for (mid, raw) in r_rows {
            if let Some(m) = mid {
                restrictions.insert(m, Restrictions::parse_or_empty(raw.as_deref()));
            }
        }

        // Preload child content tags (`master_course_subscription.load_tags!`)
        let ct_rows: Vec<(i64, String, i64, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, content_type, content_id, migration_id, downstream_changes
             FROM master_courses_child_content_tags
             WHERE child_subscription_id = $1",
        )
        .bind(child_subscription_id)
        .fetch_all(pool)
        .await?;
        let mut child_tags = HashMap::with_capacity(ct_rows.len());
        for (id, ct, cid, mig_id, dc) in ct_rows {
            let index_type = if ct == "Assignment" {
                "AbstractAssignment".to_string()
            } else {
                ct
            };
            child_tags.insert(
                (index_type, cid),
                ChildTagInfo {
                    id,
                    migration_id: mig_id,
                    downstream_changes: parse_downstream_changes(dc.as_deref()),
                },
            );
        }

        Ok(Self {
            child_subscription_id,
            master_template_id,
            master_migration_id,
            root_account_id,
            shard_id,
            shard_label,
            restrictions,
            child_tags,
            skipped_items: BTreeSet::new(),
        })
    }

    pub fn migration_id_for(&self, asset_prefix: &str, local_id: i64) -> String {
        let gid = format_global_id(self.shard_id, local_id);
        let key = format!("{asset_prefix}_{gid}");
        format!(
            "mastercourse_{}_{}_{}",
            self.shard_label,
            self.master_template_id,
            md5_hex(key.as_bytes())
        )
    }

    pub fn restrictions_for(&self, mig_id: &str) -> Restrictions {
        self.restrictions
            .get(mig_id)
            .cloned()
            .unwrap_or_else(Restrictions::empty)
    }

    /// `MasterCourses::ChildSubscription#content_tag_for(content)` — finds or creates the
    /// `master_courses_child_content_tags` row and caches it.
    pub async fn ensure_child_tag(
        &mut self,
        pool: &PgPool,
        content_type: &str,
        content_id: i64,
        mig_id: Option<&str>,
        now: NaiveDateTime,
    ) -> Result<ChildTagInfo, sqlx::Error> {
        let index_type = if content_type == "Assignment" {
            "AbstractAssignment"
        } else {
            content_type
        };
        let key = (index_type.to_string(), content_id);
        if let Some(existing) = self.child_tags.get(&key) {
            return Ok(existing.clone());
        }
        // Check DB in case of race or pre-existing row
        let existing_db: Option<(i64, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, migration_id, downstream_changes
             FROM master_courses_child_content_tags
             WHERE content_type = $1 AND content_id = $2
             LIMIT 1",
        )
        .bind(content_type)
        .bind(content_id)
        .fetch_optional(pool)
        .await?;
        let info = if let Some((id, m, dc)) = existing_db {
            ChildTagInfo {
                id,
                migration_id: m,
                downstream_changes: parse_downstream_changes(dc.as_deref()),
            }
        } else {
            let inserted: Option<i64> = sqlx::query_scalar(
                "INSERT INTO master_courses_child_content_tags
                 (child_subscription_id, content_type, content_id, migration_id,
                  downstream_changes, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, NULL, $5, $6, $6)
                 ON CONFLICT (content_type, content_id) DO NOTHING
                 RETURNING id",
            )
            .bind(self.child_subscription_id)
            .bind(content_type)
            .bind(content_id)
            .bind(mig_id)
            .bind(self.root_account_id)
            .bind(now)
            .fetch_optional(pool)
            .await?;
            let id = match inserted {
                Some(id) => id,
                None => sqlx::query_scalar(
                    "SELECT id FROM master_courses_child_content_tags
                     WHERE content_type = $1 AND content_id = $2 LIMIT 1",
                )
                .bind(content_type)
                .bind(content_id)
                .fetch_one(pool)
                .await?,
            };
            ChildTagInfo {
                id,
                migration_id: mig_id.map(str::to_string),
                downstream_changes: Vec::new(),
            }
        };
        self.child_tags.insert(key, info.clone());
        Ok(info)
    }

    /// Exact port of `MasterCourses::Restrictor#check_before_overwriting_child_content_on_import`.
    /// Given the columns whose incoming value differs from the current DB value (`proposed_changed_cols`),
    /// returns the set of columns that MUST be preserved (not overwritten) due to unlocked downstream
    /// changes, clears overwritten locked columns from `downstream_changes`, and records skipped items.
    #[allow(clippy::too_many_arguments)]
    pub async fn protected_columns_on_update(
        &mut self,
        pool: &PgPool,
        model: RestrictedModel,
        content_type: &str,
        content_id: i64,
        mig_id: &str,
        proposed_changed_cols: &[&str],
        was_deleted: bool,
        now: NaiveDateTime,
    ) -> Result<HashSet<&'static str>, sqlx::Error> {
        if !mdb::is_child_content(Some(mig_id)) {
            return Ok(HashSet::new());
        }
        let mut tag = self
            .ensure_child_tag(pool, content_type, content_id, Some(mig_id), now)
            .await?;
        if tag.downstream_changes.is_empty() {
            return Ok(HashSet::new());
        }

        let restrictions = self.restrictions_for(mig_id);
        let mut to_restore: HashSet<&'static str> = HashSet::new();
        let mut tag_dirty = false;

        for &(lock_type, cols) in model.restricted_column_settings() {
            let changed_in_cat: Vec<String> = tag
                .downstream_changes
                .iter()
                .filter(|c| cols.contains(&c.as_str()))
                .cloned()
                .collect();
            if !changed_in_cat.is_empty() {
                if restrictions.is_locked(lock_type) || restrictions.has_all() {
                    tag.downstream_changes
                        .retain(|c| !changed_in_cat.contains(c));
                    tag_dirty = true;
                } else {
                    for &col in cols {
                        if proposed_changed_cols.contains(&col) {
                            to_restore.insert(col);
                        }
                    }
                }
            }
        }

        let state_col = if model == RestrictedModel::Attachment {
            "file_state"
        } else {
            "workflow_state"
        };
        if was_deleted
            && proposed_changed_cols.contains(&state_col)
            && tag.downstream_changes.iter().any(|c| c == "manually_deleted")
        {
            if restrictions.editing_restricted(model, EditType::Any) {
                tag.downstream_changes.retain(|c| c != "manually_deleted");
                tag_dirty = true;
            } else {
                to_restore.insert(state_col);
            }
        }

        if tag_dirty {
            let dc_yaml = encode_downstream_changes(&tag.downstream_changes);
            sqlx::query(
                "UPDATE master_courses_child_content_tags
                 SET downstream_changes = $2, updated_at = $3
                 WHERE id = $1",
            )
            .bind(tag.id)
            .bind(&dc_yaml)
            .bind(now)
            .execute(pool)
            .await?;
            let index_type = if content_type == "Assignment" {
                "AbstractAssignment".to_string()
            } else {
                content_type.to_string()
            };
            self.child_tags.insert((index_type, content_id), tag.clone());
        }

        if !to_restore.is_empty() {
            let skip_mid = tag.migration_id.unwrap_or_else(|| mig_id.to_string());
            self.skipped_items.insert(SkippedItem::MigId(skip_mid));
        }

        Ok(to_restore)
    }

    pub async fn should_skip_deletion(
        &mut self,
        pool: &PgPool,
        model: RestrictedModel,
        content_type: &str,
        content_id: i64,
        mig_id: &str,
        now: NaiveDateTime,
    ) -> Result<bool, sqlx::Error> {
        let tag = self
            .ensure_child_tag(pool, content_type, content_id, Some(mig_id), now)
            .await?;
        let restrictions = self.restrictions_for(mig_id);
        let skip = !tag.downstream_changes.is_empty()
            && !restrictions.editing_restricted(model, EditType::Any);
        if skip {
            let skip_mid = tag.migration_id.unwrap_or_else(|| mig_id.to_string());
            self.skipped_items.insert(SkippedItem::MigId(skip_mid));
        }
        Ok(skip)
    }

    pub async fn is_course_pace_duration_skipped(
        &mut self,
        pool: &PgPool,
        pace_id: i64,
        mig_id: &str,
        now: NaiveDateTime,
    ) -> Result<bool, sqlx::Error> {
        let tag = self
            .ensure_child_tag(pool, "CoursePace", pace_id, Some(mig_id), now)
            .await?;
        let restrictions = self.restrictions_for(mig_id);
        let locked = restrictions.is_locked(LockType::Content) || restrictions.has_all();
        Ok(tag.downstream_changes.iter().any(|c| c == "duration") && !locked)
    }

    pub async fn has_downstream_change(
        &mut self,
        pool: &PgPool,
        content_type: &str,
        content_id: i64,
        mig_id: Option<&str>,
        col: &str,
        now: NaiveDateTime,
    ) -> Result<bool, sqlx::Error> {
        let tag = self
            .ensure_child_tag(pool, content_type, content_id, mig_id, now)
            .await?;
        Ok(tag.downstream_changes.iter().any(|c| c == col))
    }

    pub fn add_skipped_mig_id(&mut self, mig_id: &str) {
        self.skipped_items.insert(SkippedItem::MigId(mig_id.to_string()));
    }

    pub fn add_skipped_syllabus(&mut self) {
        self.skipped_items.insert(SkippedItem::Syllabus);
    }

    /// Exact port of `ContentMigration#process_master_deletions`.
    pub async fn process_deletions(
        &mut self,
        env: &Env<'_>,
        course_id: i64,
        deletions: &V,
        deferred_only: bool,
        now: NaiveDateTime,
    ) -> Result<(), JobError> {
        let pool = env.pool;
        let Some(map) = deletions.as_object() else {
            return Ok(());
        };
        let skip_mod_dc = site_admin_feature_enabled(
            env,
            self.root_account_id,
            "skip_blueprint_module_downstream_changes",
        )
        .await?;

        for (kind, ids_val) in map {
            let is_deferred = matches!(kind.as_str(), "LearningOutcome" | "AssignmentGroup");
            if is_deferred != deferred_only {
                continue;
            }
            let mig_ids: Vec<String> = ids_val
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            if mig_ids.is_empty() {
                continue;
            }

            if kind == "Lti::AssetProcessor" {
                if !account_feature_enabled(
                    env,
                    self.root_account_id,
                    self.root_account_id,
                    "lti_asset_processor",
                )
                .await?
                {
                    continue;
                }
                let rows: Vec<(i64, String, i64)> = sqlx::query_as(
                    "SELECT ap.id, ap.migration_id, ap.assignment_id
                     FROM lti_asset_processors ap
                     JOIN assignments a ON a.id = ap.assignment_id
                     WHERE a.context_type='Course' AND a.context_id=$1
                       AND ap.workflow_state <> 'deleted' AND ap.migration_id = ANY($2)",
                )
                .bind(course_id)
                .bind(&mig_ids)
                .fetch_all(pool)
                .await?;
                for (ap_id, ap_mid, asgn_id) in rows {
                    let am: Option<String> = sqlx::query_scalar(
                        "SELECT migration_id FROM assignments WHERE id = $1",
                    )
                    .bind(asgn_id)
                    .fetch_optional(pool)
                    .await?
                    .flatten();
                    if let Some(amid) = am {
                        if self
                            .should_skip_deletion(
                                pool,
                                RestrictedModel::Assignment,
                                "Assignment",
                                asgn_id,
                                &amid,
                                now,
                            )
                            .await?
                        {
                            self.add_skipped_mig_id(&ap_mid);
                            continue;
                        }
                    }
                    sqlx::query(
                        "UPDATE lti_asset_processors SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                    )
                    .bind(ap_id)
                    .bind(now)
                    .execute(pool)
                    .await?;
                }
                continue;
            }

            let (model, content_type, select_sql, delete_sql): (
                RestrictedModel,
                &str,
                &str,
                &str,
            ) = match kind.as_str() {
                "Assignment" | "AbstractAssignment" => (
                    RestrictedModel::Assignment,
                    "Assignment",
                    "SELECT id, migration_id FROM assignments WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE assignments SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "AssignmentGroup" => (
                    RestrictedModel::AssignmentGroup,
                    "AssignmentGroup",
                    "SELECT id, migration_id FROM assignment_groups WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE assignment_groups SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "Attachment" => (
                    RestrictedModel::Attachment,
                    "Attachment",
                    "SELECT id, migration_id FROM attachments WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE attachments SET file_state='deleted', deleted_at=$2, updated_at=$2 WHERE id=$1",
                ),
                "CalendarEvent" => (
                    RestrictedModel::CalendarEvent,
                    "CalendarEvent",
                    "SELECT id, migration_id FROM calendar_events WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE calendar_events SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "CoursePace" => (
                    RestrictedModel::CoursePace,
                    "CoursePace",
                    "SELECT id, migration_id FROM course_paces WHERE course_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE course_paces SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "ContextExternalTool" => (
                    RestrictedModel::ContextExternalTool,
                    "ContextExternalTool",
                    "SELECT id, migration_id FROM context_external_tools WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE context_external_tools SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "ContextModule" => (
                    RestrictedModel::ContextModule,
                    "ContextModule",
                    "SELECT id, migration_id FROM context_modules WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE context_modules SET workflow_state='deleted', deleted_at=$2, updated_at=$2 WHERE id=$1",
                ),
                "DiscussionTopic" | "Announcement" => (
                    RestrictedModel::DiscussionTopic,
                    "DiscussionTopic",
                    "SELECT id, migration_id FROM discussion_topics WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE discussion_topics SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "Quizzes::Quiz" => (
                    RestrictedModel::Quiz,
                    "Quizzes::Quiz",
                    "SELECT id, migration_id FROM quizzes WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE quizzes SET workflow_state='deleted', deleted_at=$2, updated_at=$2 WHERE id=$1",
                ),
                "WikiPage" => (
                    RestrictedModel::WikiPage,
                    "WikiPage",
                    "SELECT id, migration_id FROM wiki_pages WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE wiki_pages SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "LearningOutcome" => (
                    RestrictedModel::LearningOutcome,
                    "LearningOutcome",
                    "SELECT id, migration_id FROM learning_outcomes WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE learning_outcomes SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "LearningOutcomeGroup" => (
                    RestrictedModel::LearningOutcomeGroup,
                    "LearningOutcomeGroup",
                    "SELECT id, migration_id FROM learning_outcome_groups WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE learning_outcome_groups SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                "AssessmentQuestionBank" => (
                    RestrictedModel::AssessmentQuestionBank,
                    "AssessmentQuestionBank",
                    "SELECT id, migration_id FROM assessment_question_banks WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted' AND migration_id = ANY($2)",
                    "UPDATE assessment_question_banks SET workflow_state='deleted', updated_at=$2 WHERE id=$1",
                ),
                _ => continue,
            };

            let items: Vec<(i64, String)> = sqlx::query_as(select_sql)
                .bind(course_id)
                .bind(&mig_ids)
                .fetch_all(pool)
                .await?;

            for (item_id, mid) in items {
                let mut skip = self
                    .should_skip_deletion(pool, model, content_type, item_id, &mid, now)
                    .await?;
                if !skip && kind == "AssignmentGroup" {
                    let has_active: bool = sqlx::query_scalar(
                        "SELECT EXISTS (
                            SELECT 1 FROM assignments
                            WHERE assignment_group_id = $1 AND workflow_state <> 'deleted'
                        )",
                    )
                    .bind(item_id)
                    .fetch_one(pool)
                    .await?;
                    if has_active {
                        skip = true;
                        self.add_skipped_mig_id(&mid);
                    }
                }
                if !skip && kind == "LearningOutcome" {
                    let has_results: bool = sqlx::query_scalar(
                        "SELECT EXISTS (
                            SELECT 1 FROM learning_outcome_results
                            WHERE learning_outcome_id = $1 AND workflow_state <> 'deleted'
                              AND context_type = 'Course' AND context_id = $2
                        )",
                    )
                    .bind(item_id)
                    .bind(course_id)
                    .fetch_one(pool)
                    .await?;
                    if has_results {
                        skip = true;
                        self.add_skipped_mig_id(&mid);
                    }
                }
                if skip {
                    continue;
                }

                if matches!(kind.as_str(), "Attachment" | "Assignment" | "DiscussionTopic" | "WikiPage" | "Quizzes::Quiz") {
                    let ct_type = if kind == "Announcement" { "DiscussionTopic" } else { kind.as_str() };
                    let del_ct_ids: Vec<i64> = sqlx::query_scalar(
                        "UPDATE content_tags SET workflow_state='deleted', updated_at=$3
                         WHERE content_type=$1 AND content_id=$2 AND workflow_state<>'deleted'
                         RETURNING id",
                    )
                    .bind(ct_type)
                    .bind(item_id)
                    .bind(now)
                    .fetch_all(pool)
                    .await?;
                    if !del_ct_ids.is_empty() && kind == "Assignment" {
                        for ctid in del_ct_ids {
                            if let Some(info) = self
                                .child_tags
                                .get_mut(&("ContentTag".to_string(), ctid))
                            {
                                if !info.downstream_changes.iter().any(|c| c == "manually_deleted") {
                                    info.downstream_changes.push("manually_deleted".to_string());
                                    let dc_yaml = encode_downstream_changes(&info.downstream_changes);
                                    sqlx::query(
                                        "UPDATE master_courses_child_content_tags
                                         SET downstream_changes = $2, updated_at = $3
                                         WHERE id = $1",
                                    )
                                    .bind(info.id)
                                    .bind(&dc_yaml)
                                    .bind(now)
                                    .execute(pool)
                                    .await?;
                                }
                            }
                        }
                    }
                }
                let _ = skip_mod_dc;
                sqlx::query(delete_sql)
                    .bind(item_id)
                    .bind(now)
                    .execute(pool)
                    .await?;
            }
        }
        Ok(())
    }

    /// Exact port of `MasterCourses::FolderHelper.update_folder_names_and_states`.
    pub async fn update_folder_names_and_states(
        &self,
        env: &Env<'_>,
        dest_course_id: i64,
        source_course_id: i64,
        now: NaiveDateTime,
    ) -> Result<(), JobError> {
        let pool = env.pool;
        let cutoff: Option<NaiveDateTime> = sqlx::query_scalar(
            "SELECT imports_completed_at FROM master_courses_master_migrations
             WHERE master_template_id = $1 AND workflow_state = 'completed'
             ORDER BY id DESC LIMIT 1",
        )
        .bind(self.master_template_id)
        .fetch_optional(pool)
        .await?
        .flatten();
        let Some(cutoff_time) = cutoff else {
            return Ok(());
        };

        let src_folders: Vec<(i64, String, String, Option<bool>, Option<NaiveDateTime>, Option<NaiveDateTime>, Option<i64>, Option<i64>)> =
            sqlx::query_as(
                "SELECT id, name, workflow_state, locked, lock_at, unlock_at, cloned_item_id, parent_folder_id
                 FROM folders
                 WHERE context_type='Course' AND context_id=$1
                   AND updated_at > $2 AND cloned_item_id IS NOT NULL",
            )
            .bind(source_course_id)
            .bind(cutoff_time)
            .fetch_all(pool)
            .await?;

        for (_sf_id, s_name, s_ws, s_locked, s_lock_at, s_unlock_at, cloned_item_id, _s_parent) in src_folders {
            let Some(cid) = cloned_item_id else { continue };
            let dest: Option<(i64, String, String, Option<bool>, Option<NaiveDateTime>, Option<NaiveDateTime>)> =
                sqlx::query_as(
                    "SELECT id, name, workflow_state, locked, lock_at, unlock_at
                     FROM folders
                     WHERE context_type='Course' AND context_id=$1
                       AND workflow_state <> 'deleted' AND cloned_item_id = $2
                     LIMIT 1",
                )
                .bind(dest_course_id)
                .bind(cid)
                .fetch_optional(pool)
                .await?;
            if let Some((df_id, d_name, d_ws, d_locked, d_lock_at, d_unlock_at)) = dest {
                if d_name != s_name
                    || d_ws != s_ws
                    || d_locked != s_locked
                    || d_lock_at != s_lock_at
                    || d_unlock_at != s_unlock_at
                {
                    sqlx::query(
                        "UPDATE folders
                         SET name=$2, workflow_state=$3, locked=$4, lock_at=$5, unlock_at=$6, updated_at=$7
                         WHERE id=$1",
                    )
                    .bind(df_id)
                    .bind(&s_name)
                    .bind(&s_ws)
                    .bind(s_locked)
                    .bind(s_lock_at)
                    .bind(s_unlock_at)
                    .bind(now)
                    .execute(pool)
                    .await?;
                }
            }
        }
        Ok(())
    }

    /// Exact port of `ContentMigration#copy_attachments_for_migration` for blueprint syncs:
    /// respects selective export `updated_at >= last_export_at`, uses `mastercourse_...` `migration_id`,
    /// respects `ChildContentTag.downstream_changes` & `MasterContentTag.restrictions`,
    /// creates `ChildContentTag` for cloned attachments, and invalidates locked folder cache.
    pub async fn copy_master_attachments(
        &mut self,
        env: &Env<'_>,
        store: &fs::LocalStore,
        source_export_id: i64,
        dest_course_id: i64,
        attachment_paths: &mut HashMap<String, String>,
        attachments_map: &mut HashMap<String, i64>,
        imported_attachments: &mut Vec<i64>,
        now: NaiveDateTime,
    ) -> Result<(), JobError> {
        let pool = env.pool;
        let ce_row: Option<(i64, Option<String>)> = sqlx::query_as(
            "SELECT context_id, settings FROM content_exports WHERE id = $1 AND context_type = 'Course'",
        )
        .bind(source_export_id)
        .fetch_optional(pool)
        .await?;
        let Some((source_course_id, ce_settings_raw)) = ce_row else {
            return Ok(());
        };

        let ce_entries = parse_yaml_entries(ce_settings_raw.as_deref());
        let is_selective = matches!(
            entry_get(&ce_entries, "master_migration_type"),
            Some(R::Symbol(s) | R::Str(s)) if s == "selective"
        );
        let last_export_at: Option<NaiveDateTime> = if is_selective {
            sqlx::query_scalar(
                "SELECT exports_started_at FROM master_courses_master_migrations
                 WHERE master_template_id = $1 AND workflow_state = 'completed'
                 ORDER BY id DESC LIMIT 1",
            )
            .bind(self.master_template_id)
            .fetch_optional(pool)
            .await?
            .flatten()
        } else {
            None
        };

        // Preload existing referenced file paths for selective export link resolution
        if is_selective {
            if let Some(R::Array(mids)) = entry_get(&ce_entries, "referenced_file_migration_ids") {
                let mig_list: Vec<String> = mids
                    .iter()
                    .filter_map(|v| match v {
                        R::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                if !mig_list.is_empty() {
                    let existing_refs: Vec<(i64, Option<String>, Option<String>, Option<String>)> =
                        sqlx::query_as(
                            "SELECT a.id, a.migration_id, a.display_name, f.full_name
                             FROM attachments a
                             LEFT JOIN folders f ON f.id = a.folder_id
                             WHERE a.context_type='Course' AND a.context_id=$1
                               AND a.migration_id = ANY($2)",
                        )
                        .bind(dest_course_id)
                        .bind(&mig_list)
                        .fetch_all(pool)
                        .await?;
                    for (aid, mid, dn, fnm) in existing_refs {
                        if let Some(m) = mid {
                            attachments_map.insert(m.clone(), aid);
                            let rel = folder_rel_path(fnm.as_deref(), dn.as_deref().unwrap_or(""));
                            attachment_paths.insert(rel, m);
                        }
                    }
                }
            }
        }

        self.update_folder_names_and_states(env, dest_course_id, source_course_id, now)
            .await?;

        let dest_root_folder_id =
            ensure_course_root_folder(pool, dest_course_id, self.root_account_id, now).await?;

        let src_folders: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, full_name FROM folders
             WHERE context_type='Course' AND context_id=$1 AND workflow_state<>'deleted'",
        )
        .bind(source_course_id)
        .fetch_all(pool)
        .await?;
        let src_folder_map: HashMap<i64, String> = src_folders.into_iter().collect();

        let src_atts: Vec<files::AttachmentRow> = sqlx::query_as(
            "SELECT * FROM attachments
             WHERE context_type='Course' AND context_id=$1 AND file_state<>'deleted'
             ORDER BY id",
        )
        .bind(source_course_id)
        .fetch_all(pool)
        .await?;

        for att in src_atts {
            // Selective export filter: `source_export.export_object?(file)`
            if is_selective {
                if let Some(cutoff) = last_export_at {
                    if att.updated_at.is_some_and(|u| u < cutoff) {
                        continue;
                    }
                }
            }
            let mig_key = self.migration_id_for("attachment", att.id);
            let target_folder_id = if let Some(fid) = att.folder_id {
                if let Some(full_name) = src_folder_map.get(&fid) {
                    let rel = full_name
                        .strip_prefix("course files/")
                        .or_else(|| full_name.strip_prefix("course files"))
                        .unwrap_or("");
                    if rel.is_empty() {
                        dest_root_folder_id
                    } else {
                        ensure_course_folder_path(
                            pool,
                            dest_course_id,
                            self.root_account_id,
                            dest_root_folder_id,
                            rel,
                            now,
                        )
                        .await?
                    }
                } else {
                    dest_root_folder_id
                }
            } else {
                dest_root_folder_id
            };

            let export_path = folder_rel_path(
                att.folder_id.and_then(|fid| src_folder_map.get(&fid)).map(String::as_str),
                att.display_name.as_deref().or(att.filename.as_deref()).unwrap_or(""),
            );
            attachment_paths.insert(export_path, mig_key.clone());

            let root_att_id = att.root_attachment_id.unwrap_or(att.id);
            let existing: Option<files::AttachmentRow> = sqlx::query_as(
                "SELECT * FROM attachments
                 WHERE context_type='Course' AND context_id=$1 AND migration_id=$2
                 ORDER BY CASE WHEN file_state <> 'deleted' THEN 0 ELSE 1 END, id ASC
                 LIMIT 1",
            )
            .bind(dest_course_id)
            .bind(&mig_key)
            .fetch_optional(pool)
            .await?;

            let final_id = if let Some(ex) = existing {
                let mut changed_cols: Vec<&str> = Vec::new();
                if ex.display_name != att.display_name {
                    changed_cols.push("display_name");
                }
                if ex.folder_id != Some(target_folder_id) {
                    changed_cols.push("folder_id");
                }
                if ex.locked != att.locked {
                    changed_cols.push("locked");
                }
                if ex.lock_at != att.lock_at {
                    changed_cols.push("lock_at");
                }
                if ex.unlock_at != att.unlock_at {
                    changed_cols.push("unlock_at");
                }
                let was_deleted = ex.file_state.as_deref() == Some("deleted");
                if was_deleted && att.file_state.as_deref() != Some("deleted") {
                    changed_cols.push("file_state");
                }
                let protected = self
                    .protected_columns_on_update(
                        pool,
                        RestrictedModel::Attachment,
                        "Attachment",
                        ex.id,
                        &mig_key,
                        &changed_cols,
                        was_deleted,
                        now,
                    )
                    .await?;

                let new_display_name = if protected.contains("display_name") {
                    ex.display_name.clone()
                } else {
                    att.display_name.clone()
                };
                let new_folder_id = if protected.contains("folder_id") {
                    ex.folder_id
                } else {
                    Some(target_folder_id)
                };
                let new_locked = if protected.contains("locked") {
                    ex.locked
                } else {
                    att.locked
                };
                let new_lock_at = if protected.contains("lock_at") {
                    ex.lock_at
                } else {
                    att.lock_at
                };
                let new_unlock_at = if protected.contains("unlock_at") {
                    ex.unlock_at
                } else {
                    att.unlock_at
                };
                let new_file_state = if protected.contains("file_state") {
                    ex.file_state.clone()
                } else {
                    att.file_state.clone()
                };

                sqlx::query(
                    "UPDATE attachments
                     SET folder_id=$2, display_name=$3, locked=$4, lock_at=$5, unlock_at=$6,
                         file_state=COALESCE($7, file_state), instfs_uuid=COALESCE($8, instfs_uuid),
                         updated_at=$9,
                         root_account_id=COALESCE(root_account_id,$10)
                     WHERE id=$1",
                )
                .bind(ex.id)
                .bind(new_folder_id)
                .bind(&new_display_name)
                .bind(new_locked)
                .bind(new_lock_at)
                .bind(new_unlock_at)
                .bind(&new_file_state)
                .bind(&att.instfs_uuid)
                .bind(now)
                .bind(crate::job_handlers::attachment_root(pool, self.root_account_id).await?)
                .execute(pool)
                .await?;
                ex.id
            } else {
                let fname = att.filename.as_deref().unwrap_or("file");
                let att_root = crate::job_handlers::attachment_root(pool, self.root_account_id).await?;
                let mut new_row = files::insert_attachment_at_position(
                    pool,
                    &files::NewAttachment {
                        context_type: "Course",
                        context_id: dest_course_id,
                        root_account_id: att_root,
                        folder_id: Some(target_folder_id),
                        user_id: att.user_id,
                        filename: fname,
                        display_name: att.display_name.as_deref().unwrap_or(fname),
                        content_type: att
                            .content_type
                            .as_deref()
                            .unwrap_or("application/octet-stream"),
                        uuid: &fs::generate_uuid(),
                        locked: att.locked.unwrap_or(false),
                        file_state: att.file_state.as_deref().unwrap_or("available"),
                        workflow_state: "processed",
                        category: att.category.as_str(),
                        namespace: Some(att.namespace.as_deref().unwrap_or(&format!("account_{att_root}"))),
                        size: att.size,
                        md5: att.md5.as_deref(),
                        now,
                    },
                    None,
                )
                .await?;
                sqlx::query(
                    "UPDATE attachments
                     SET root_attachment_id=$2, migration_id=$3, instfs_uuid=$4,
                         lock_at=$5, unlock_at=$6, updated_at=$7
                     WHERE id=$1",
                )
                .bind(new_row.id)
                .bind(root_att_id)
                .bind(&mig_key)
                .bind(&att.instfs_uuid)
                .bind(att.lock_at)
                .bind(att.unlock_at)
                .bind(now)
                .execute(pool)
                .await?;
                new_row.root_attachment_id = Some(root_att_id);
                new_row.instfs_uuid = att.instfs_uuid.clone();
                if new_row.instfs_uuid.is_none()
                    && store.read_attachment(pool, &new_row, now).await.is_err()
                {
                    if let Ok(bytes) = store.read_attachment(pool, &att, now).await {
                        let _ = store.store_attachment(pool, &new_row, &bytes, now).await;
                    }
                }
                self.ensure_child_tag(pool, "Attachment", new_row.id, Some(&mig_key), now)
                    .await?;
                new_row.id
            };
            attachments_map.insert(mig_key, final_id);
            imported_attachments.push(final_id);
        }

        // copy_attachments_for_migration always opens the destination
        // media folder, even when the export references no user files.
        files::get_or_create_unique_folder(
            pool, "Course", dest_course_id, self.root_account_id, "media", "Uploaded Media", now,
        ).await?;

        // Invalidate `locked_folder_ids_for_master_courses` cache key
        let gid = format_global_id(self.shard_id, dest_course_id);
        let key = format!("locked_folder_ids_for_master_courses/{gid}");
        canvas_web_core::throttle::redis(crate::job_handlers::app(), &["DEL", &key]).await;

        Ok(())
    }

    /// Exact port of `CourseContentImporter.import_syllabus_from_migration` +
    /// `Course#handle_syllabus_master_template_tracking` + `syllabus_versioning`.
    /// Returns `Ok(true)` if `syllabus_body` was updated, `Ok(false)` if skipped/unchanged.
    pub async fn import_master_syllabus(
        &mut self,
        env: &Env<'_>,
        course_id: i64,
        new_syllabus: &str,
        migration_user_id: Option<i64>,
        now: NaiveDateTime,
    ) -> Result<bool, JobError> {
        let pool = env.pool;
        let row = sqlx::query(
            "SELECT syllabus_body, settings, account_id, root_account_id FROM courses WHERE id = $1",
        )
        .bind(course_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
        let old_body: Option<String> = row.get("syllabus_body");
        let old_settings: Option<String> = row.get("settings");
        let account_id: i64 = row.get("account_id");
        let root_account_id: i64 = row.get("root_account_id");

        if old_body.as_deref() == Some(new_syllabus) {
            return Ok(false);
        }

        let mut settings_entries = parse_yaml_entries(old_settings.as_deref());
        let mut syl_tpl_id = match entry_get(&settings_entries, "syllabus_master_template_id") {
            Some(R::Int(n)) => Some(*n),
            Some(R::Str(s)) => s.parse::<i64>().ok(),
            _ => None,
        };
        let old_blank = old_body.as_deref().is_none_or(|s| s.trim().is_empty());
        if syl_tpl_id.is_none() && old_blank {
            syl_tpl_id = Some(self.master_template_id);
            // `add_setting` casts with `val.to_s`
            entry_set_sym(
                &mut settings_entries,
                "syllabus_master_template_id",
                R::Str(self.master_template_id.to_string()),
            );
        }

        let syllabus_versioning =
            account_feature_enabled(env, account_id, root_account_id, "syllabus_versioning")
                .await?;

        // Check if syllabus was modified downstream:
        // 1. `syllabus_master_template_id` cleared (or != master_template_id)
        // 2. When `syllabus_versioning` is enabled, also check `ChildContentTag` downstream_changes on Course
        let mut skip = syl_tpl_id != Some(self.master_template_id);
        if !skip && syllabus_versioning {
            let tag = self
                .ensure_child_tag(pool, "Course", course_id, None, now)
                .await?;
            if tag.downstream_changes.iter().any(|c| c == "syllabus_body") {
                skip = true;
            }
        }
        if skip {
            self.add_skipped_syllabus();
            return Ok(false);
        }

        // Update syllabus_updated_at in settings YAML too
        entry_set_sym(
            &mut settings_entries,
            "syllabus_updated_at",
            R::Time(naive_to_yaml_time(now)),
        );
        let new_settings_yaml = encode_ruby(&R::Hash(settings_entries));

        let mut tx = pool.begin().await?;
        sqlx::query(
            "UPDATE courses SET syllabus_body = $2, settings = $3, updated_at = $4 WHERE id = $1",
        )
        .bind(course_id)
        .bind(new_syllabus)
        .bind(&new_settings_yaml)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        if syllabus_versioning {
            canvas_web_core::routes::courses::writes::save_syllabus_versions_in(
                &mut tx,
                course_id,
                old_body.as_deref(),
                migration_user_id.unwrap_or(0),
                &["syllabus_body"],
                now,
                &CalTz::utc(),
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
        }
        tx.commit().await?;

        Ok(true)
    }
}

fn folder_rel_path(folder_full_name: Option<&str>, display_name: &str) -> String {
    let dir = folder_full_name
        .map(|fp| {
            fp.strip_prefix("course files/")
                .or_else(|| fp.strip_prefix("course files"))
                .unwrap_or(fp)
        })
        .unwrap_or("");
    if dir.is_empty() {
        display_name.to_string()
    } else {
        format!("{dir}/{display_name}")
    }
}

async fn ensure_course_root_folder(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM folders
         WHERE context_type='Course' AND context_id=$1 AND parent_folder_id IS NULL
           AND workflow_state<>'deleted'
         ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }
    sqlx::query_scalar(
        "INSERT INTO folders
         (name, full_name, context_type, context_id, workflow_state, root_account_id, created_at, updated_at)
         VALUES ('course files', 'course files', 'Course', $1, 'visible', $2, $3, $3)
         RETURNING id",
    )
    .bind(course_id)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

async fn ensure_course_folder_path(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    root_folder_id: i64,
    rel_path: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut parent = root_folder_id;
    let mut full = String::from("course files");
    for seg in rel_path.split('/').filter(|s| !s.is_empty()) {
        full.push('/');
        full.push_str(seg);
        if let Some(id) = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM folders
             WHERE context_type='Course' AND context_id=$1 AND parent_folder_id=$2
               AND name=$3 AND workflow_state<>'deleted'
             LIMIT 1",
        )
        .bind(course_id)
        .bind(parent)
        .bind(seg)
        .fetch_optional(pool)
        .await?
        {
            parent = id;
        } else {
            parent = sqlx::query_scalar(
                "INSERT INTO folders
                 (name, full_name, context_type, context_id, parent_folder_id,
                  workflow_state, root_account_id, created_at, updated_at)
                 VALUES ($1, $2, 'Course', $3, $4, 'visible', $5, $6, $6)
                 RETURNING id",
            )
            .bind(seg)
            .bind(&full)
            .bind(course_id)
            .bind(parent)
            .bind(root_account_id)
            .bind(now)
            .fetch_one(pool)
            .await?;
        }
    }
    Ok(parent)
}

// =========================================================================
// MasterMigration#update_import_state! & Broadcast Notifications
// =========================================================================

/// Exact port of `MasterCourses::MasterMigration#update_import_state!(import_migration, state)`
/// plus `ContentMigration` `:blueprint_content_added` and `MasterMigration` `:blueprint_sync_complete`
/// broadcast dispatch.
pub async fn update_import_state(
    env: &Env<'_>,
    cm_id: i64,
    cm_course_id: i64,
    master_migration_id: i64,
    state_str: &str,
    skipped_items: &BTreeSet<SkippedItem>,
    job_shard_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let pool = env.pool;
    let Some(mm) = load_master_migration(pool, master_migration_id).await? else {
        return Ok(());
    };

    // 1. Broadcast `:blueprint_content_added` on ContentMigration when transitioned to `imported`
    if state_str == "completed" && mm.send_notification {
        dispatch_blueprint_content_added(env, cm_id, cm_course_id, job_shard_id, now).await?;
    }

    // 2. Update `master_courses_migration_results` row
    let res_row: Option<(i64, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT id, import_type, child_subscription_id, results
         FROM master_courses_migration_results
         WHERE master_migration_id = $1 AND content_migration_id = $2
         LIMIT 1",
    )
    .bind(master_migration_id)
    .bind(cm_id)
    .fetch_optional(pool)
    .await?;

    if let Some((res_id, import_type, child_sub_id, raw_results)) = res_row {
        let mut r_entries = parse_yaml_entries(raw_results.as_deref());
        if !skipped_items.is_empty() {
            let arr: Vec<R> = skipped_items
                .iter()
                .map(|item| match item {
                    SkippedItem::MigId(m) => R::Str(m.clone()),
                    SkippedItem::Syllabus => R::Symbol("syllabus".into()),
                })
                .collect();
            entry_set_sym(&mut r_entries, "skipped", R::Array(arr));
        }
        let r_yaml = (!r_entries.is_empty()).then(|| encode_ruby(&R::Hash(r_entries)));
        sqlx::query(
            "UPDATE master_courses_migration_results
             SET state = $2, results = $3, updated_at = $4
             WHERE id = $1",
        )
        .bind(res_id)
        .bind(state_str)
        .bind(&r_yaml)
        .bind(now)
        .execute(pool)
        .await?;

        if state_str == "completed" && import_type == "full" {
            sqlx::query(
                "UPDATE master_courses_child_subscriptions
                 SET use_selective_copy = true, updated_at = $2
                 WHERE id = $1 AND workflow_state = 'active' AND use_selective_copy = false",
            )
            .bind(child_sub_id)
            .bind(now)
            .execute(pool)
            .await?;
        }
    }

    // 3. Check if all migration_results for this master_migration are finished (`completed` or `failed`)
    let still_pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM master_courses_migration_results
            WHERE master_migration_id = $1 AND state NOT IN ('completed', 'failed')
        )",
    )
    .bind(master_migration_id)
    .fetch_one(pool)
    .await?;

    if !still_pending {
        let mut tx = pool.begin().await?;
        let cur_ws: Option<String> = sqlx::query_scalar(
            "SELECT workflow_state FROM master_courses_master_migrations WHERE id = $1 FOR UPDATE",
        )
        .bind(master_migration_id)
        .fetch_optional(&mut *tx)
        .await?;

        let mut transitioned_to_completed = false;
        if cur_ws.as_deref() == Some("imports_queued") {
            let any_failed: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM master_courses_migration_results
                    WHERE master_migration_id = $1 AND state <> 'completed'
                )",
            )
            .bind(master_migration_id)
            .fetch_one(&mut *tx)
            .await?;

            if any_failed {
                sqlx::query(
                    "UPDATE master_courses_master_migrations
                     SET workflow_state = 'imports_failed', updated_at = $2
                     WHERE id = $1",
                )
                .bind(master_migration_id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "UPDATE master_courses_master_migrations
                     SET workflow_state = 'completed', imports_completed_at = $2, updated_at = $2
                     WHERE id = $1",
                )
                .bind(master_migration_id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
                transitioned_to_completed = true;
            }
        }
        tx.commit().await?;

        if transitioned_to_completed && mm.send_notification {
            if let Some(uid) = mm.user_id {
                dispatch_blueprint_sync_complete(env, master_migration_id, uid, job_shard_id, now)
                    .await?;
            }
        }
    }

    Ok(())
}

async fn dispatch_blueprint_sync_complete(
    env: &Env<'_>,
    master_migration_id: i64,
    user_id: i64,
    shard_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let Some(notif) =
        canvas_db::notify_store::notification_by_name(env.pool, "Blueprint Sync Complete").await?
    else {
        return Ok(());
    };
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("DelayedNotification", "process").args(vec![
            R::ActiveRecord {
                class: "MasterCourses::MasterMigration".into(),
                id: master_migration_id,
            },
            R::ActiveRecord {
                class: "Notification".into(),
                id: notif.id,
            },
            R::Array(vec![R::Str(format!("user_{user_id}"))]),
            R::Nil,
        ]),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id,
        ..RubyOptions::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|e| JobError::new(format!("enqueue blueprint_sync_complete: {e:?}")))?;
    Ok(())
}

async fn dispatch_blueprint_content_added(
    env: &Env<'_>,
    cm_id: i64,
    course_id: i64,
    shard_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let Some(notif) =
        canvas_db::notify_store::notification_by_name(env.pool, "Blueprint Content Added").await?
    else {
        return Ok(());
    };
    // `context.participating_admins`: active TeacherEnrollment, TaEnrollment, DesignerEnrollment
    let admin_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
         WHERE course_id = $1
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
           AND workflow_state = 'active'
         ORDER BY user_id",
    )
    .bind(course_id)
    .fetch_all(env.pool)
    .await?;
    if admin_ids.is_empty() {
        return Ok(());
    }
    let keys: Vec<R> = admin_ids
        .into_iter()
        .map(|uid| R::Str(format!("user_{uid}")))
        .collect();
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("DelayedNotification", "process").args(vec![
            R::ActiveRecord {
                class: "ContentMigration".into(),
                id: cm_id,
            },
            R::ActiveRecord {
                class: "Notification".into(),
                id: notif.id,
            },
            R::Array(keys),
            R::Nil,
        ]),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        shard_id,
        ..RubyOptions::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|e| JobError::new(format!("enqueue blueprint_content_added: {e:?}")))?;
    Ok(())
}

/// Ensure submissions exist for all enrolled students on a published assignment
/// and its active sub_assignments (mirrors `AssignmentImporter.create_missing_sub_assignment_submissions`
/// and `Assignment#create_submissions`).
pub async fn ensure_checkpoint_submissions(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    parent_assignment_id: i64,
    sub_assignment_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let student_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
         WHERE course_id = $1
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state IN ('active', 'invited', 'creation_pending', 'completed')
         ORDER BY user_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if student_ids.is_empty() {
        return Ok(());
    }
    if !sub_assignment_ids.is_empty() {
        use canvas_db::submissions_grading as grade;
        // The first checkpoint creates its aggregate parent. Rails versions
        // the parent before the checkpoint that caused it to be created.
        let visible = canvas_db::modules_rows::visible_students_for_assignment(
            pool,
            course_id,
            &student_ids,
            parent_assignment_id,
        )
        .await?;
        let mut inserted = false;
        for &aid in sub_assignment_ids {
            for &uid in student_ids.iter().filter(|&uid| visible.contains(uid)) {
                if grade::load_submission_any_state(pool, aid, uid).await?.is_some() {
                    continue;
                }
                let row =
                    grade::find_or_create_submission_full(pool, course_id, aid, uid, root_account_id, now)
                        .await?;
                sqlx::query(
                    "UPDATE submissions s SET cached_due_date=a.due_at
                     FROM assignments a WHERE s.id=$1 AND a.id=s.assignment_id",
                )
                .bind(row.id)
                .execute(pool)
                .await?;
                if grade::load_submission_any_state(pool, parent_assignment_id, uid)
                    .await?
                    .is_none()
                {
                    let parent = grade::find_or_create_submission_full(
                        pool,
                        course_id,
                        parent_assignment_id,
                        uid,
                        root_account_id,
                        now,
                    )
                    .await?;
                    sqlx::query("UPDATE submissions SET excused=false WHERE id=$1")
                        .bind(parent.id)
                        .execute(pool)
                        .await?;
                    let parent = grade::load_submission_by_id(pool, parent.id)
                        .await?
                        .ok_or(sqlx::Error::RowNotFound)?;
                    grade::version_empty_submission(pool, &parent, now).await?;
                }
                let row = grade::load_submission_by_id(pool, row.id)
                    .await?
                    .ok_or(sqlx::Error::RowNotFound)?;
                grade::version_empty_submission(pool, &row, now).await?;
                inserted = true;
            }
        }
        if inserted {
            canvas_db::submission_callbacks::touch_graders(pool, course_id, now).await?;
        }
        canvas_db::grade_calculator::recompute_final_score(
            pool,
            &student_ids,
            course_id,
            now,
            Default::default(),
        )
        .await?;
        return Ok(());
    }
    let mut inserted = 0;
    for &uid in &student_ids {
        inserted += sqlx::query(
            "INSERT INTO submissions
                 (assignment_id, user_id, course_id, root_account_id, workflow_state,
                  grade_matches_current_submission, created_at, updated_at, lti_id)
                 VALUES ($1, $2, $3, $4, 'unsubmitted', TRUE, $5, $5, gen_random_uuid()::text)
                 ON CONFLICT (assignment_id, user_id) DO NOTHING",
        )
        .bind(parent_assignment_id)
        .bind(uid)
        .bind(course_id)
        .bind(root_account_id)
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
    }
    if inserted > 0 {
        // Submission after_save :touch_graders
        canvas_db::submission_callbacks::touch_graders(pool, course_id, now).await?;
    }
    Ok(())
}

#[allow(dead_code)]
fn _keep_migdb_import(_: &migdb::ContentMigrationRow) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_id_matches_rails_default_shard() {
        let ctx = MasterExportContext {
            master_migration_id: 1,
            master_template_id: 42,
            root_account_id: 1,
            shard_id: 0,
            shard_label: "default".into(),
            is_selective: false,
            is_primary: true,
            last_export_at: None,
            history_limit: 150,
            export_count: 0,
            copy_settings: true,
            export_syllabus: true,
            tag_cache: HashMap::new(),
            creations: BTreeMap::new(),
            updates: BTreeMap::new(),
            syllabus_updated: false,
        };
        let mid = ctx.migration_id_for("assignment", 123, "");
        assert_eq!(
            mid,
            format!(
                "mastercourse_default_42_{}",
                md5_hex(b"assignment_123")
            )
        );
        let prep = ctx.migration_id_for("discussion_topic", 9, "meta");
        assert_eq!(
            prep,
            format!(
                "mastercourse_default_42_{}",
                md5_hex(b"metadiscussion_topic_9")
            )
        );
    }

    #[test]
    fn migration_id_uses_global_id_on_numbered_shard() {
        let ctx = MasterExportContext {
            master_migration_id: 1,
            master_template_id: 7,
            root_account_id: 1,
            shard_id: 2,
            shard_label: "2".into(),
            is_selective: false,
            is_primary: true,
            last_export_at: None,
            history_limit: 150,
            export_count: 0,
            copy_settings: true,
            export_syllabus: true,
            tag_cache: HashMap::new(),
            creations: BTreeMap::new(),
            updates: BTreeMap::new(),
            syllabus_updated: false,
        };
        let mid = ctx.migration_id_for("wiki_page", 55, "");
        let expected_asset = format!("wiki_page_{}", 2 * IDS_PER_SHARD + 55);
        assert_eq!(
            mid,
            format!(
                "mastercourse_2_7_{}",
                md5_hex(expected_asset.as_bytes())
            )
        );
    }

    #[test]
    fn selective_should_export_respects_cutoff() {
        let t1 = NaiveDateTime::parse_from_str("2026-12-17 10:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
        let t0 = NaiveDateTime::parse_from_str("2026-12-17 09:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
        let t2 = NaiveDateTime::parse_from_str("2026-12-17 11:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
        let ctx = MasterExportContext {
            master_migration_id: 1,
            master_template_id: 1,
            root_account_id: 1,
            shard_id: 0,
            shard_label: "default".into(),
            is_selective: true,
            is_primary: true,
            last_export_at: Some(t1),
            history_limit: 150,
            export_count: 0,
            copy_settings: false,
            export_syllabus: false,
            tag_cache: HashMap::new(),
            creations: BTreeMap::new(),
            updates: BTreeMap::new(),
            syllabus_updated: false,
        };
        assert!(!ctx.should_export(Some(t0), false));
        assert!(ctx.should_export(Some(t1), false));
        assert!(ctx.should_export(Some(t2), false));
        assert!(ctx.should_export(None, false));
        assert!(ctx.should_export(Some(t0), true));
    }
}
