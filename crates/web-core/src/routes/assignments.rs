//! The part of `routes::assignments` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments.rs.

pub mod api_crud;
pub mod checkpoints;
pub mod checkpoint_dates;
pub mod date_details;
pub mod destroy;
pub use destroy::DestroyPlan;
pub mod duplicate;
pub mod grading_periods;
pub mod groups_api;
pub mod moderation;
pub mod overrides;
pub mod page_assignment;
pub mod pages;
pub use pages::syllabus_view;
pub mod slm;
pub use slm::checkpoints as slm_checkpoints;
pub mod peer_review_crud;
pub use peer_review_crud::generate_peer_review_title;
pub mod resource_links;
pub mod rubric_views;
pub mod submittable;
pub mod unregistered;
pub use unregistered::{outcomes_service_settings, queue_assignment_scan};
pub mod web_actions;

pub use api_crud::{create_bare_for_rest_topic, create_for_topic, destroy_assignment_saves, publish_for_rest_topic, update_for_rest_topic, update_for_topic};
pub use duplicate::{duplicate_assignment, duplicate_assignment_in};
pub use pages::{course_inherited_string, will_paginate};
pub use pages::{insert_show_conditional_release_env, native_assignment_allowed, native_return_url};
pub use date_details::{
    apply_quiz_override_batch, check_new_topic_overrides, prepare_quiz_override_batch,
    update_discussion_overrides, validate_discussion_overrides,
};
pub use overrides::{
    PreparedOverrideSync, ZoneNow, apply_sync_assignment_overrides, prepare_sync_assignment_overrides, version_override,
};
use std::sync::OnceLock;
use canvas_flags::Env;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId};
use canvas_policy::Policy;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Timelike};

use super::courses::unauthorized;
use crate::api;
use crate::api::{Call, Fallback, Param};
use crate::policy_flags::PolicyFlags;
use crate::AppState;
use crate::routes::calendar::tz::CalTz;

/// ActiveRecord decodes serialized attributes before saving a version.
/// After a write the caller already uses [`Fallback::after_write`].
impl From<canvas_db::assignment_versions::VersionError> for Fallback {
    fn from(e: canvas_db::assignment_versions::VersionError) -> Fallback {
        use canvas_db::assignment_versions::{ColumnError, VersionError};
        match e {
            VersionError::Unsupported(ColumnError::Yaml(error)) => api::raised::yaml_err(error),
            VersionError::Unsupported(ColumnError::Mismatch { column, expected, value }) => Fallback::raised(
                "ActiveRecord::SerializationTypeMismatch",
                format!(
                    "can't load `{column}`: was supposed to be a {expected}, but was a {}. -- {}",
                    api::raised::yaml_class(&value), api::raised::ruby_inspect_yaml(&value),
                ),
            ),
            VersionError::Db(e) => e.into(),
        }
    }
}

/// Policy loader with coursework facts (`load_groups` + `coursework_facts::load`).
pub struct CwPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
    /// `Time.zone`, for the lock explanations the serializers print.
    pub zone: crate::routes::calendar::tz::CalTz,
}

impl<'a> CwPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
    ) -> Result<CwPerm<'a>, Fallback> {
        Self::load_with_files(call, scope, cw, None).await
    }

    /// `load`, plus files facts for `files` (a graded topic's attachment).
    pub async fn load_with_files(
        call: &'a Call,
        scope: &GroupScope,
        cw: &CourseworkScope,
        files: Option<canvas_policy::files_facts::FilesScope>,
    ) -> Result<CwPerm<'a>, Fallback> {
        Self::load_for_context(&call.ctx, scope, cw, files).await
    }

    pub async fn load_for_context(
        ctx: &'a crate::ctx::Ctx,
        scope: &GroupScope,
        cw: &CourseworkScope,
        files: Option<canvas_policy::files_facts::FilesScope>,
    ) -> Result<CwPerm<'a>, Fallback> {
        let app = &ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(ctx).await?;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(ctx.domain_root_account.id)]);
        let mut facts = match files.filter(|f| !f.attachments.is_empty()) {
            Some(mut f) => {
                f.users.extend(scope.users.iter().copied());
                f.accounts.extend(scope.accounts.iter().copied());
                f.courses.extend(scope.courses.iter().copied());
                f.groups.extend(scope.groups.iter().copied());
                canvas_policy::files_facts::load_files(pool, &f).await?
            }
            None => load_groups(pool, &scope).await?,
        };
        coursework_facts::load(pool, &mut facts, cw).await?;
        if !cw.discussion_topics.is_empty() && !scope.courses.is_empty() {
            let items: Vec<_> = cw.discussion_topics.iter().map(|&id| ("DiscussionTopic", id)).collect();
            facts.wiki.module_locks = canvas_policy::module_lock::load_module_locks(
                pool, &items, &scope.users,
            ).await?;
        }
        let zone = crate::time_parse::request_zone(ctx).await?;
        Ok(CwPerm {
            zone,
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: ctx.clock.now_naive(),
        })
    }

    /// Progression lookups may insert rows. Defer them until the serializer
    /// actually reaches a visible, gated assignment, as locked_for? does.
    pub async fn project<T>(
        &mut self,
        call: &Call,
        rows: &mut canvas_serializers::assignment::AssignmentRows,
        viewer: Option<i64>,
        mut render: impl FnMut(&Policy, &canvas_serializers::assignment::AssignmentRows)
            -> Result<T, canvas_serializers::ProjectionError>,
    ) -> Result<T, Fallback> {
        use crate::routes::modules::progression::assignment_gated_locks;
        loop {
            let result = self.ask(|p| render(p, rows)).await?;
            if let Err(canvas_serializers::ProjectionError::DiscussionLock { topic, user }) = result {
                use canvas_policy::module_lock::ModuleLockOutcome;
                let Some(drows) = rows.discussion_rows.as_deref_mut() else { return Ok(result?) };
                let lock = crate::routes::modules::progression::item_locked_deep(
                    &call.ctx, &self.facts.wiki.module_locks, "DiscussionTopic", topic, user,
                ).await?;
                drows.evaluated_locks.insert(
                    (topic, user), lock.map_or(ModuleLockOutcome::Unlocked, ModuleLockOutcome::Locked),
                );
                continue;
            }
            if let Err(canvas_serializers::ProjectionError::AttachmentLock(id)) = result {
                let locks = crate::routes::files::module_gate_locks(&call.ctx, &self.facts, id, viewer).await?;
                let loaded = &mut self.facts.files.gated_tag_locks;
                let before = loaded.len();
                loaded.extend(locks);
                if loaded.len() == before {
                    return Ok(result?);
                }
                continue;
            }
            let (Some(uid), Err(canvas_serializers::ProjectionError::AssignmentLock(id))) = (viewer, &result) else {
                return Ok(result?);
            };
            let id = *id;
            let course = rows.assignments[&id].context_id;
            let locks = assignment_gated_locks(&call.ctx, course, uid, rows, id).await?;
            let loaded = rows.module_tag_locks.get_or_insert_with(Default::default);
            let before = loaded.len();
            loaded.extend(locks);
            if loaded.len() == before {
                return Ok(result?);
            }
        }
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now, zone) = (&self.facts, self.now, &self.zone);
        Ok(self
            .flags
            .settle(&self.env, |features| {
                canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(zone), || {
                    ask(&Policy::new(facts, features, now))
                })
            })
            .await?)
    }
}

/// Strip optional `.json` suffix from a path segment.
pub fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// Switchman `find` on a numeric association. API lookups that accept SIS
/// keys use `api::find` with the owning course instead.
pub fn parse_id(raw: &str, _what: &'static str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(raw)?.unwrap_or(crate::api::find::NO_ROW))
}

pub fn param_to_bool(p: &Param) -> bool {
    match p {
        Param::Bool(b) => *b,
        Param::Null => false,
        _ => match p.text().map(str::to_ascii_lowercase).as_deref() {
            None => false,
            Some("yes" | "y" | "true" | "t" | "on" | "1") => true,
            Some("no" | "n" | "false" | "f" | "off" | "0" | "") => false,
            Some(other) => other.trim().parse::<i64>().unwrap_or(0) != 0,
        },
    }
}

pub fn param_to_f64(p: &Param) -> Option<f64> {
    p.text()?.trim().parse::<f64>().ok()
}

pub fn param_to_i32(p: &Param) -> Option<i32> {
    p.text()?.trim().parse::<i32>().ok()
}

/// `Time.zone` for an assignment write (`set_time_zone`: the user's zone, else
/// the root account's default; the course's zone does not enter) and its
/// `Time.zone.name` through `rails_preferred_zone`.
pub async fn assignment_zone(call: &Call) -> Result<(CalTz, String), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user_tz = match call.ctx.login.as_ref() {
        Some(l) => canvas_db::users::profile(pool, l.user.id).await?.and_then(|u| u.time_zone),
        None => None,
    };
    let request_tz = match user_tz {
        Some(tz) => Some(tz),
        None => canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?.and_then(|a| a.default_time_zone),
    };
    let zone = CalTz::resolve(request_tz.as_deref())?;
    let name = match request_tz.as_deref() {
        _ if zone.is_utc() => "UTC".to_string(),
        Some(tz) if tz.contains('/') => crate::routes::calendar::tz::rails_preferred_name(&zone.iana),
        Some(tz) => tz.to_string(),
        None => "UTC".to_string(),
    };
    Ok((zone, name))
}

pub fn iso8601_regex() -> &'static regex::Regex {
    static ISO: OnceLock<regex::Regex> = OnceLock::new();
    ISO.get_or_init(|| {
        regex::Regex::new(
            r"^[0-9]{4}-(1[0-2]|0[1-9])-(3[0-1]|0[1-9]|[1-2][0-9])T(2[0-3]|[0-1][0-9]):[0-5][0-9]:(60|[0-5][0-9])(\.[0-9]+)?(Z|[+-](2[0-3]|[0-1][0-9]):[0-5][0-9])?$",
        )
        .expect("ISO8601_REGEX")
    })
}

/// An API date param: `Api::ISO8601_REGEX` (offset optional), then the
/// attribute cast, `Time.zone.parse`, to the nanosecond as Ruby holds it.
/// `None` when either refuses it.
pub fn parse_api_time(zone: &CalTz, raw: &str, now: NaiveDateTime) -> Option<NaiveDateTime> {
    if raw.contains('\n') {
        let matched = raw.split('\n').find(|line| iso8601_regex().is_match(line))?;
        return crate::time_parse::chrono_zone_parse(zone, matched, now).ok().flatten();
    }
    if !iso8601_regex().is_match(raw) {
        return None;
    }
    crate::time_parse::chrono_zone_parse(zone, raw, now).ok().flatten()
}

/// `assignment_dates_valid?` over `keys` (in Rails' order): each present value
/// that isn't `Api::ISO8601_REGEX` adds `assignment[<key>]`'s error. `None`
/// when all are valid.
pub fn invalid_assignment_dates<'a>(
    value: impl Fn(&str) -> Option<&'a Param>,
    keys: &[&str],
) -> Option<serde_json::Value> {
    let mut errors = serde_json::Map::new();
    for &key in keys {
        let valid = match value(key) {
            None | Some(Param::Null) | Some(Param::Bool(false)) => true,
            Some(Param::List(v)) if v.is_empty() => true,
            Some(Param::Hash(h)) if h.is_empty() => true,
            Some(p) => match p.text() {
                Some(raw) => raw.trim().is_empty() || raw.split('\n').any(|line| iso8601_regex().is_match(line)),
                None => false,
            },
        };
        if valid {
            continue;
        }
        let msg = format!("Invalid datetime for {key}");
        let attr = format!("assignment[{key}]");
        errors.insert(attr.clone(), serde_json::json!([{ "attribute": attr, "type": msg, "message": msg }]));
    }
    (!errors.is_empty()).then(|| serde_json::json!({ "errors": errors }))
}

pub fn parse_iso8601_utc(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    if let Ok(dt) = DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%z") {
        return Some(dt.naive_utc());
    }
    if let Ok(dt) = DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %Z") {
        return Some(dt.naive_utc());
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        return Some(dt);
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(dt);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0);
    }
    None
}

/// `CanvasTime.fancy_midnight` in UTC: `00:00:00` becomes `23:59:59`.
pub fn fancy_midnight(dt: NaiveDateTime) -> NaiveDateTime {
    if dt.hour() == 0 && dt.minute() == 0 && dt.second() == 0 && dt.nanosecond() == 0 {
        // `end_of_day`, stored to the microsecond
        dt.date().and_hms_micro_opt(23, 59, 59, 999_999).unwrap_or(dt)
    } else {
        dt
    }
}

/// [`fancy_midnight`] as Ruby holds it until the save: `end_of_day` to the
/// nanosecond. Versions record this value; the column keeps [`micros`] of it.
pub fn fancy_midnight_mem(dt: NaiveDateTime) -> NaiveDateTime {
    if dt.hour() == 0 && dt.minute() == 0 && dt.second() == 0 && dt.nanosecond() == 0 {
        dt.date().and_hms_nano_opt(23, 59, 59, 999_999_999).unwrap_or(dt)
    } else {
        dt
    }
}

/// A datetime column's precision: truncated to the microsecond.
pub fn micros(dt: NaiveDateTime) -> NaiveDateTime {
    dt.with_nanosecond(dt.nanosecond() / 1000 * 1000).unwrap_or(dt)
}

/// `AbstractAssignment.all_day_interpretation` in UTC.
pub fn all_day_interpretation(
    due_at: Option<NaiveDateTime>,
    due_at_was: Option<NaiveDateTime>,
    all_day_was: bool,
    all_day_date_was: Option<NaiveDate>,
) -> (bool, Option<NaiveDate>) {
    match due_at {
        Some(d) => {
            if Some(d) == due_at_was {
                (all_day_was, all_day_date_was)
            } else {
                (d.hour() == 23 && d.minute() == 59, Some(d.date()))
            }
        }
        None => (false, None),
    }
}

/// Assignment#interpret_due_date keeps the local calendar date, even for
/// a timed assignment. Preserve a previously stored flag on unchanged dates.
pub fn wide_all_day(
    due_at: Option<crate::time_parse::WideTime>,
    due_at_was: Option<crate::time_parse::WideTime>,
    all_day_was: bool,
    date_was: Option<crate::time_parse::CivilDate>,
) -> (bool, Option<crate::time_parse::CivilDate>) {
    match due_at {
        Some(d) if Some(d) == due_at_was => (all_day_was, date_was),
        Some(d) => (d.representative.hour() == 23 && d.representative.minute() == 59, Some(d.ruby_date())),
        None => (false, None),
    }
}

pub fn singularize_en(name: &str) -> String {
    if let Some(stem) = name.strip_suffix("ies") {
        if stem.len() > 1 {
            return format!("{stem}y");
        }
    }
    if let Some(stem) = name.strip_suffix("zes") {
        if stem.ends_with('z') {
            return stem.to_string();
        }
    }
    if let Some(stem) = name.strip_suffix('s') {
        if !stem.ends_with('s') && !stem.is_empty() {
            return stem.to_string();
        }
    }
    name.to_string()
}

/// Generate a random UUIDv4 string without extra crate dependencies.
pub fn random_uuid_v4() -> Result<String, Fallback> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("getrandom");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    ))
}

pub use crate::security_yml::assignment_key as jwt_encryption_key;

pub fn encryption_key(call: &Call) -> Result<&str, Fallback> {
    Ok(call.ctx.app.encryption_keys.current())
}

/// Where Rails calls `Course#recompute_student_scores`.
#[derive(Clone, Copy)]
pub enum RecomputeFrom {
    /// a controller action, outside any transaction
    Controller,
    /// a model's after_save, inside the save's transaction: the inline
    /// `update_score_statistics` reads on the secondary connection and sees
    /// the scores from before the request
    AfterSave,
}

/// `Course#recompute_student_scores` with its default arguments. It goes
/// through `delay_if_production`: a test-mode server recomputes inline (as
/// the spec harness's Rails server does), and production queues the
/// `recompute_student_scores:<course>` singleton job.
pub async fn recompute_student_scores(
    test_mode: bool,
    pool: &canvas_db::PgPool,
    course_id: i64,
    from: RecomputeFrom,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if test_mode {
        // `recompute_student_scores_without_send_later`: every
        // `admin_visible_student_enrollments` user
        let mut students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, course_id).await?;
        let after_save = matches!(from, RecomputeFrom::AfterSave);
        // Inline from a login-shard request, `GradeCalculator#enrollments_by_user`
        // re-relativizes the course-relative ids, so a remote course's own
        // users find no enrollment and keep their old scores
        let course_shard = canvas_core::id::GlobalId(course_id).shard();
        if !after_save && course_shard != 0 {
            students.retain(|&u| canvas_core::id::GlobalId(u).shard() != course_shard);
        }
        if after_save {
            canvas_db::score_statistics::update(pool, course_id, now).await?;
        }
        let opts = canvas_db::grade_calculator::RecomputeOptions { score_statistics: !after_save, ..Default::default() };
        canvas_db::grade_calculator::recompute_final_score(pool, &students, course_id, now, opts).await?;
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    // the singleton names the course's global id
    let cgid = canvas_core::id::GlobalId(course_id);
    let (local_course, job_shard) = if cgid.shard() == 0 {
        (course_id, default_shard)
    } else {
        (cgid.local(), cgid.shard())
    };
    let shard_id = canvas_jobs::ruby::shard_id_from_default(job_shard);
    let course_gid = canvas_db::shards::global_id(default_shard, course_id);
    let (job, opts) =
        canvas_jobs::ruby::course_recompute_student_scores(local_course, course_gid, None, None, true, shard_id);
    let mut tx = canvas_db::shards::job_transaction(pool).await?;
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(())
}

/// Enqueue `SubmissionLifecycleManager.recompute_course` onto `delayed_jobs` (`canvas_queue`).
/// `AbstractAssignment#refresh_course_content_participation_counts`, once per
/// save that triggers it: a queued Progress and its singleton job.
pub async fn refresh_participation_counts(
    pool: &canvas_db::PgPool,
    course_id: i64,
    times: usize,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if times == 0 {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let cgid = canvas_core::id::GlobalId(course_id);
    let gid = canvas_db::shards::global_id(default_shard, course_id);
    let (local_course, job_shard) = if cgid.shard() == 0 {
        (course_id, default_shard)
    } else {
        (cgid.local(), cgid.shard())
    };
    for _ in 0..times {
        let mut scope = canvas_db::shards::WriteScope::for_parent(pool, course_id)
            .await
            .map_err(Fallback::after_write)?;
        let progress = canvas_jobs::progress::create(
            &mut scope.tx,
            "refresh_content_participation_counts",
            "Course",
            local_course,
            None,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        let local_pid = progress.id;
        scope.tx.commit().await.map_err(Fallback::after_write)?;

        let mut opts = canvas_jobs::ruby::progress_job_options(
            canvas_jobs::ruby::shard_id_from_default(job_shard),
        );
        opts.singleton = Some(format!("refresh_content_participation_counts:{gid}"));
        if opts.queue.is_empty() {
            opts.queue = "canvas_queue".into();
        }
        let pm = canvas_jobs::ruby::PerformableMethod::new(
            canvas_jobs::ruby::Target::ActiveRecord { class: "Course".into(), id: local_course },
            "refresh_content_participation_counts",
        )
        .arg(canvas_jobs::ruby::RubyValue::ActiveRecord { class: "Progress".into(), id: local_pid });
        let job = canvas_jobs::ruby::RubyJob::ProgressWork { progress_id: local_pid, method: pm };

        let mut jtx = canvas_db::shards::job_transaction(pool)
            .await
            .map_err(Fallback::after_write)?;
        let result = canvas_jobs::ruby::enqueue(&mut jtx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        jtx.commit().await.map_err(Fallback::after_write)?;

        if let Some(job_id) = result.id().map(|id| id.to_string()) {
            let mut scope = canvas_db::shards::WriteScope::for_parent(pool, course_id)
                .await
                .map_err(Fallback::after_write)?;
            canvas_db::gradebook_rows::set_progress_delayed_job_id(
                &mut scope.tx,
                local_pid,
                &job_id,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
            scope.tx.commit().await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

/// `AbstractAssignment#destroy` calls `refresh_course_content_participation_counts`
/// after `save!` exits `self.shard.activate`, so `Progress` is created on
/// `course`'s shard while `Delayed::Job.enqueue` runs on `Shard.default`.
pub(crate) async fn refresh_participation_counts_from_destroy(
    pool: &canvas_db::PgPool,
    course_id: i64,
    times: usize,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if times == 0 {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let cgid = canvas_core::id::GlobalId(course_id);
    let gid = canvas_db::shards::global_id(default_shard, course_id);
    let local_course = if cgid.shard() == 0 { course_id } else { cgid.local() };
    let job_course_id = if cgid.shard() == 0 { course_id } else { gid };
    for _ in 0..times {
        let mut scope = canvas_db::shards::WriteScope::for_parent(pool, course_id)
            .await
            .map_err(Fallback::after_write)?;
        let progress = canvas_jobs::progress::create(
            &mut scope.tx,
            "refresh_content_participation_counts",
            "Course",
            local_course,
            None,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        let local_pid = progress.id;
        let global_pid = scope.returned(local_pid).map_err(Fallback::after_write)?;
        scope.tx.commit().await.map_err(Fallback::after_write)?;

        let mut opts = canvas_jobs::ruby::progress_job_options(
            canvas_jobs::ruby::shard_id_from_default(default_shard),
        );
        opts.singleton = Some(format!("refresh_content_participation_counts:{gid}"));
        if opts.queue.is_empty() {
            opts.queue = "canvas_queue".into();
        }
        let job_pid = if cgid.shard() == 0 { local_pid } else { global_pid };
        let pm = canvas_jobs::ruby::PerformableMethod::new(
            canvas_jobs::ruby::Target::ActiveRecord { class: "Course".into(), id: job_course_id },
            "refresh_content_participation_counts",
        )
        .arg(canvas_jobs::ruby::RubyValue::ActiveRecord { class: "Progress".into(), id: job_pid });
        let job = canvas_jobs::ruby::RubyJob::ProgressWork { progress_id: job_pid, method: pm };

        let mut jtx = canvas_db::shards::job_transaction(pool)
            .await
            .map_err(Fallback::after_write)?;
        let result = canvas_jobs::ruby::enqueue(&mut jtx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        jtx.commit().await.map_err(Fallback::after_write)?;

        if let Some(job_id) = result.id().map(|id| id.to_string()) {
            let mut scope = canvas_db::shards::WriteScope::for_parent(pool, course_id)
                .await
                .map_err(Fallback::after_write)?;
            canvas_db::gradebook_rows::set_progress_delayed_job_id(
                &mut scope.tx,
                local_pid,
                &job_id,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
            scope.tx.commit().await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

pub async fn refresh_participation_counts_in(
    conn: &mut canvas_db::PgConnection,
    default_shard: i64,
    course_id: i64,
    times: usize,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let gid = canvas_db::shards::global_id(default_shard, course_id);
    for _ in 0..times {
        let progress = canvas_jobs::progress::create(conn, "refresh_content_participation_counts", "Course", course_id, None, now)
            .await
            .map_err(Fallback::after_write)?;
        let mut opts = canvas_jobs::ruby::progress_job_options(canvas_jobs::ruby::shard_id_from_default(default_shard));
        opts.singleton = Some(format!("refresh_content_participation_counts:{gid}"));
        canvas_jobs::ruby::progress_process_job(
            conn,
            &progress,
            canvas_jobs::ruby::Target::ActiveRecord { class: "Course".into(), id: course_id },
            "refresh_content_participation_counts",
            vec![],
            vec![],
            opts,
            false,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }
    Ok(())
}

pub async fn enqueue_slm_recompute(
    pool: &canvas_db::PgPool,
    course_id: i64,
    assignment_ids: Vec<i64>,
    update_grades: bool,
    executing_user_id: Option<i64>,
    caller: &str,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if assignment_ids.is_empty() {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let cgid = canvas_core::id::GlobalId(course_id);
    let (local_course, job_shard) = if cgid.shard() == 0 {
        (course_id, default_shard)
    } else {
        (cgid.local(), cgid.shard())
    };
    let shard_id = canvas_jobs::ruby::shard_id_from_default(job_shard);
    let local_asgs: Vec<i64> = assignment_ids
        .into_iter()
        .map(|id| {
            let g = canvas_core::id::GlobalId(id);
            if g.shard() == job_shard { g.local() } else { id }
        })
        .collect();
    let local_exec = executing_user_id
        .map(|uid| canvas_db::shards::relative_to(uid, default_shard, job_shard))
        .transpose()?;
    let (job, opts) = canvas_jobs::ruby::submission_lifecycle_manager_recompute_course(
        local_course,
        canvas_db::shards::global_id(default_shard, course_id),
        local_asgs,
        Vec::new(),
        update_grades,
        local_exec,
        caller,
        true,
        shard_id,
    );
    let mut tx = canvas_db::shards::job_transaction(pool).await?;
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(())
}

/// A new assignment's save callbacks. Its `SubmissionLifecycleManager` runs
/// inline in test mode (`delay_if_production`) and is queued otherwise;
/// [`NewAssignmentSave::plan`] resolves the SLM feature flag before any write.
pub struct NewAssignmentSave {
    pub has_students: bool,
    pub deprioritize_nonactive: bool,
}

impl NewAssignmentSave {
    pub async fn plan(call: &Call, course_id: i64, caller: &'static str) -> Result<Self, Fallback> {
        Self::plan_for(&call.ctx.app, course_id, caller, async {
            let scope = GroupScope { courses: vec![CourseId(course_id)], ..GroupScope::default() };
            let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
            perm
                .ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
                .await
        }).await
    }

    /// Middleware imports run outside a controller and supply their own
    /// feature-flag environment. Read it lazily on the inline SLM path.
    pub async fn plan_for(
        app: &AppState, course_id: i64, _caller: &'static str,
        deprioritize: impl std::future::Future<Output = Result<bool, Fallback>>,
    ) -> Result<Self, Fallback> {
        let pool = app.db.default_pool();
        let has_students = canvas_db::assignments_store::course_has_student_enrollments(pool, course_id).await?;
        // recompute runs LatePolicyApplicator for the new assignment too.
        let deprioritize_nonactive = has_students && app.test_mode && deprioritize.await?;
        Ok(Self { has_students, deprioritize_nonactive })
    }

    /// `touch_assignment_group`, `touch_context`, the default post policy, the
    /// participation counts refresh, and its students' submissions.
    pub async fn after_create(
        &self,
        call: &Call,
        course_id: i64,
        root_account_id: i64,
        assignment_id: i64,
        executing_user_id: Option<i64>,
        caller: &str,
        now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        self.after_create_for(&call.ctx.app, course_id, root_account_id, assignment_id, executing_user_id, caller, now).await
    }

    pub async fn after_create_for(
        &self, app: &AppState, course_id: i64, root_account_id: i64, assignment_id: i64,
        executing_user_id: Option<i64>, caller: &str, now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        self.after_create_with_state(app, course_id, root_account_id, assignment_id, executing_user_id, caller, now, false).await
    }

    /// A published assignment starts at the column default, so Rails skips
    /// workflow_change_refresh_content_partication_counts on the first save.
    pub async fn after_create_with_state(
        &self, app: &AppState, course_id: i64, root_account_id: i64, assignment_id: i64,
        executing_user_id: Option<i64>, caller: &str, now: NaiveDateTime, published: bool,
    ) -> Result<(), Fallback> {
        let pool = app.db.default_pool();
        canvas_db::assignments_store::touch_assignment_group_of(pool, assignment_id, now).await?;
        canvas_db::assignments_store::touch_course(pool, course_id, now).await?;
        canvas_db::assignments_store::create_default_post_policy(pool, course_id, assignment_id, root_account_id, now).await?;
        self.refresh_students_for(app, course_id, root_account_id, assignment_id, executing_user_id, caller, now, !published).await
    }

    /// Creation and restore both refresh participation and student submissions.
    pub async fn refresh_students(
        &self,
        call: &Call,
        course_id: i64,
        root_account_id: i64,
        assignment_id: i64,
        executing_user_id: Option<i64>,
        caller: &str,
        now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        self.refresh_students_for(&call.ctx.app, course_id, root_account_id, assignment_id, executing_user_id, caller, now, true).await
    }

    pub async fn refresh_students_for(
        &self, app: &AppState, course_id: i64, root_account_id: i64, assignment_id: i64,
        executing_user_id: Option<i64>, caller: &str, now: NaiveDateTime, workflow_changed: bool,
    ) -> Result<(), Fallback> {
        let pool = app.db.default_pool();
        if workflow_changed {
            refresh_participation_counts(pool, course_id, 1, now).await?;
        }
        if !self.has_students {
            return Ok(());
        }
        if app.test_mode {
            // `update_cached_due_dates`: `SubmissionLifecycleManager.recompute(self, update_grades: true)`
            slm::recompute(
                pool,
                &slm::SlmRun {
                    course_id,
                    root_account_id,
                    assignment_ids: &[assignment_id],
                    update_grades: true,
                    deprioritize_nonactive: self.deprioritize_nonactive,
                    checkpoints: false,
                    executing_user: executing_user_id,
                    late_policy: true,
                },
                now,
            )
            .await?;
            return Ok(());
        }
        enqueue_slm_recompute(pool, course_id, vec![assignment_id], false, executing_user_id, caller, now).await
    }
}

/// `AbstractAssignment#update_submissions_later` on a new online quiz.
/// When unmuting the assignment saved the points change, the just-graded
/// attempts also ran `update_student_submissions` on a separate instance.
pub async fn sync_new_quiz_points(
    call: &Call, course_id: i64, assignment_id: i64, now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::submissions_grading as sg;
    let pool = call.ctx.app.db.default_pool();
    if !call.ctx.app.test_mode {
        api_crud::enqueue_update_submissions(pool, "Assignment", assignment_id, now).await?;
        return recompute_student_scores(false, pool, course_id, RecomputeFrom::AfterSave, now).await;
    }
    let post_manually = canvas_db::assignments_store::assignment_post_manually(pool, course_id, assignment_id).await?;
    let ids = canvas_db::assignments_store::assignment_submission_ids(pool, assignment_id).await?;
    for id in &ids {
        if let Some(row) = sg::load_submission_by_id(pool, *id).await?.filter(|s| s.graded()) {
            // The assignment's new points don't change the points grade.
            // Its explicit version is the one written by the outer save.
            canvas_db::submission_callbacks::send_to_stream(pool, &row, &["score", "grade"], now).await?;
        }
    }
    recompute_student_scores(true, pool, course_id, RecomputeFrom::AfterSave, now).await?;
    for id in ids {
        sg::resave_submission(pool, id, post_manually, false, &call.ctx.request_id(), now)
            .await.map_err(Fallback::after_write)?;
    }
    Ok(())
}
