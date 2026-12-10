//! Writes for `GradingPeriodSetsController` (`create`, `update`, `destroy`) and
//! `GradingPeriodsController` (`update`, `destroy`, `batch_update`).
//! Score recomputation and `SubmissionLifecycleManager` side effects go
//! through Rails' `delay_if_production`: production enqueues them onto
//! `delayed_jobs` (`canvas_queue`) in the write's transaction, and a
//! test-mode server runs them inline once it commits ([`Recomputes`]).

use axum::http::StatusCode;
use axum::response::IntoResponse;
use canvas_db::grading_config_rows::{self as rows, Group, Period, PeriodsOf};
use canvas_jobs::ruby;
use chrono::{NaiveDateTime, Timelike};
use serde_json::json;

use super::context::{Context, Kind, On, Outcome, Perms, render_json_unauthorized, unauthorized};
use super::periods::{group_rights, period_json, set_json};
use crate::api::find::find_id;
use crate::routes::calendar::tz::CalTz;
use crate::api::{ApiError, Call, Fallback, Param};

fn global_id(shard: i64, local_id: i64) -> i64 {
    shard * 10_000_000_000_000 + local_id
}

/// The recomputes one write triggers. Every one goes through
/// `delay_if_production`: production queues it inside the write's
/// transaction, and a test-mode server, like the spec harness's Rails, runs
/// it inline. Inline runs wait for the commit, since the grade calculator
/// reads the saved periods, weights and terms.
struct Recomputes {
    test_mode: bool,
    /// the inline `SubmissionLifecycleManager`'s site admin flag, read
    /// before any write
    deprioritize: bool,
    /// the runs come after the write's transaction, so score statistics
    /// read the recomputed scores rather than the ones before the request
    after_commit: bool,
    inline: Vec<Inline>,
}

enum Inline {
    /// `EnrollmentTerm#recompute_scores_for_batch` over the term's courses
    Term { term_id: i64, update_all: bool },
    /// `GradingPeriod#recompute_scores` for a course's own set
    Course { course_id: i64, update_all: bool },
}

impl Recomputes {
    async fn new(call: &Call) -> Result<Self, Fallback> {
        let test_mode = call.ctx.app.test_mode;
        let deprioritize = test_mode && {
            let site_admin = crate::site_admin::id(&call.ctx).await?;
            let flags = canvas_flags::Env {
                pool: call.ctx.app.db.default_pool(),
                registry: &call.ctx.app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: test_mode,
            };
            let target = canvas_flags::Target::account(&flags, site_admin).await?;
            flags.feature_enabled(&target, "deprioritize_section_overrides_for_nonactive_enrollments").await?
        };
        Ok(Self { test_mode, deprioritize, after_commit: false, inline: Vec::new() })
    }

    /// Hands a course to Rails, before any write, when the inline
    /// `SubmissionLifecycleManager` can't model it.
    async fn check_courses(&self, pool: &canvas_db::PgPool, course_ids: &[i64]) -> Result<(), Fallback> {
        if !self.test_mode {
            return Ok(());
        }
        for &cid in course_ids {
            if canvas_db::modules_rows::module_slm_blockers(pool, cid, &[-1]).await? {
                return Err(Fallback("grading period test_mode sync SLM edge case"));
            }
        }
        Ok(())
    }

    async fn check_terms(&self, pool: &canvas_db::PgPool, term_ids: &[i64]) -> Result<(), Fallback> {
        if !self.test_mode {
            return Ok(());
        }
        for &tid in term_ids {
            self.check_courses(pool, &rows::term_active_course_ids(pool, tid).await?).await?;
        }
        Ok(())
    }

    /// The inline runs, in the order Rails ran them.
    async fn run(self, call: &Call, now: NaiveDateTime) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        for r in self.inline {
            match r {
                Inline::Term { term_id, update_all } => {
                    for cid in rows::term_active_course_ids(pool, term_id).await.map_err(Fallback::after_write)? {
                        recompute_course_inline(call, cid, update_all, self.deprioritize, self.after_commit, now)
                            .await
                            .map_err(Fallback::after_write)?;
                    }
                }
                Inline::Course { course_id, update_all } => {
                    recompute_course_inline(call, course_id, update_all, self.deprioritize, self.after_commit, now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
            }
        }
        Ok(())
    }
}

/// `course.recompute_student_scores(update_all_grading_period_scores:)`, then
/// `SubmissionLifecycleManager.recompute_course(course)` when every period
/// score is redone, both run immediately.
async fn recompute_course_inline(
    call: &Call,
    course_id: i64,
    update_all: bool,
    deprioritize: bool,
    after_commit: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, course_id).await?;
    // Rails recomputes in the saving record's after_save, inside its
    // transaction; `update_score_statistics` reads on the secondary
    // connection, so it sees the scores from before this request
    if !after_commit {
        canvas_db::score_statistics::update(pool, course_id, now).await?;
    }
    let opts = canvas_db::grade_calculator::RecomputeOptions {
        update_all_grading_period_scores: update_all,
        score_statistics: after_commit,
        ..Default::default()
    };
    canvas_db::grade_calculator::recompute_final_score(pool, &students, course_id, now, opts).await?;
    if !update_all {
        return Ok(());
    }
    course_slm_inline(call, course_id, deprioritize, now).await
}

/// `SubmissionLifecycleManager.recompute_course(course)`, run immediately.
async fn course_slm_inline(call: &Call, course_id: i64, deprioritize: bool, now: NaiveDateTime) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (assignment_ids, _) = rows::course_active_assignments(pool, course_id).await?;
    if assignment_ids.is_empty() {
        return Ok(());
    }
    let root_account_id = rows::course_root_account_id(pool, course_id).await?.unwrap_or(0);
    canvas_db::modules_rows::recompute_slm_for_assignments(
        pool,
        course_id,
        root_account_id,
        &assignment_ids,
        false,
        deprioritize,
        now,
    )
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn enqueue_term_recompute(
    conn: &mut canvas_db::PgConnection,
    pool: &canvas_db::PgPool,
    rec: &mut Recomputes,
    term_id: i64,
    update_all_grading_period_scores: bool,
    strand_identifier: &str,
    now: NaiveDateTime,
    shard_id: Option<i64>,
) -> Result<(), Fallback> {
    if rec.test_mode {
        rec.inline.push(Inline::Term { term_id, update_all: update_all_grading_period_scores });
        return Ok(());
    }
    let ranges = rows::active_course_id_ranges(pool, term_id, 1000).await?;
    for (min_id, max_id) in ranges {
        let (job, opts) = ruby::enrollment_term_recompute_scores_for_batch(
            term_id,
            min_id,
            max_id,
            update_all_grading_period_scores,
            strand_identifier,
            shard_id,
        );
        ruby::enqueue(conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn enqueue_course_recompute(
    conn: &mut canvas_db::PgConnection,
    pool: &canvas_db::PgPool,
    rec: &mut Recomputes,
    course_id: i64,
    shard: i64,
    dates_or_workflow_state_changed: bool,
    executing_user_id: Option<i64>,
    now: NaiveDateTime,
    shard_id: Option<i64>,
) -> Result<(), Fallback> {
    if rec.test_mode {
        rec.inline.push(Inline::Course { course_id, update_all: dates_or_workflow_state_changed });
        return Ok(());
    }
    let course_gid = global_id(shard, course_id);
    let (score_job, score_opts) = ruby::course_recompute_student_scores(
        course_id,
        course_gid,
        None,
        None,
        dates_or_workflow_state_changed,
        shard_id,
    );
    ruby::enqueue(conn, &score_job, &score_opts, now)
        .await
        .map_err(Fallback::after_write)?;

    if dates_or_workflow_state_changed {
        let (assignment_ids, auditable_ids) = rows::course_active_assignments(pool, course_id).await?;
        if !assignment_ids.is_empty() {
            let (slm_job, slm_opts) = ruby::submission_lifecycle_manager_recompute_course(
                course_id,
                course_gid,
                assignment_ids,
                auditable_ids,
                false,
                executing_user_id,
                "rust:grading_periods",
                true,
                shard_id,
            );
            ruby::enqueue(conn, &slm_job, &slm_opts, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

/// `ActiveModel::Type::Boolean#cast` after `permit` (which drops `List`/`Hash`).
/// Returns `None` if omitted or dropped by `permit`, `Some(None)` if explicitly nil/blank,
/// `Some(Some(b))` if cast to a boolean.
fn bool_param(v: Option<&Param>) -> Option<Option<bool>> {
    match v {
        None | Some(Param::List(_)) | Some(Param::Hash(_)) => None,
        Some(Param::Null) => Some(None),
        Some(Param::Bool(b)) => Some(Some(*b)),
        Some(Param::Num(n)) => Some(Some(n != "0")),
        Some(Param::Str(s)) if s.is_empty() => Some(None),
        Some(Param::Str(s)) => match s.as_str() {
            "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF" => Some(Some(false)),
            _ => Some(Some(true)),
        },
    }
}

/// `ActiveModel::Type::String#cast` after `permit` (which drops `List`/`Hash`).
fn opt_string(v: Option<&Param>) -> Option<Option<String>> {
    match v {
        None | Some(Param::List(_)) | Some(Param::Hash(_)) => None,
        Some(Param::Null) => Some(None),
        Some(Param::Str(s)) => Some(Some(s.clone())),
        Some(Param::Num(n)) => Some(Some(n.clone())),
        Some(Param::Bool(b)) => Some(Some(if *b { "t" } else { "f" }.to_string())),
    }
}

#[derive(Clone, Copy, Debug)]
enum WeightVal {
    Nil,
    Num(f64),
    Invalid,
}

impl WeightVal {
    fn as_f64(self) -> Option<f64> {
        match self {
            WeightVal::Nil => None,
            WeightVal::Num(n) => Some(n),
            WeightVal::Invalid => Some(0.0),
        }
    }
}

/// `GradingPeriod#weight` cast after `permit` (which drops `List`/`Hash`).
fn opt_weight(v: Option<&Param>) -> Option<WeightVal> {
    match v {
        None | Some(Param::List(_)) | Some(Param::Hash(_)) => None,
        Some(Param::Null) => Some(WeightVal::Nil),
        Some(Param::Bool(_)) => Some(WeightVal::Invalid),
        Some(Param::Num(n)) => Some(n.parse::<f64>().map(WeightVal::Num).unwrap_or(WeightVal::Invalid)),
        Some(Param::Str(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Some(WeightVal::Nil)
            } else {
                Some(t.parse::<f64>().map(WeightVal::Num).unwrap_or(WeightVal::Invalid))
            }
        }
    }
}

/// A date param as `permit` + the time-zone-aware attribute casts it in `Time.zone`.
/// Returns `None` if omitted or ignored (`List`/`Hash`/`Num`/`Bool`), `Some(None)` if
/// cast to `nil` (`null`, blank, or unparseable string), `Some(Some(dt))` if valid.
fn parse_utc(zone: &CalTz, now: NaiveDateTime, v: Option<&Param>) -> Option<Option<NaiveDateTime>> {
    match v {
        None | Some(Param::List(_)) | Some(Param::Hash(_)) | Some(Param::Num(_)) | Some(Param::Bool(_)) => None,
        Some(Param::Null) => Some(None),
        Some(Param::Str(s)) => Some(crate::time_parse::ar_cast(zone, s, now)),
    }
}

enum TermIds {
    Ids(Vec<i64>),
    /// `@context.enrollment_terms.active.find(...)` raises `ActiveRecord::RecordNotFound` (404).
    NotFound,
    /// `find(scalar_id)` finds one `EnrollmentTerm`, then `enrollment_terms = term` raises `NoMethodError`.
    SingleScalar(i64),
}

fn parse_term_ids(call: &Call) -> Result<TermIds, Fallback> {
    let Some(v) = call.params.value("enrollment_term_ids") else {
        return Ok(TermIds::Ids(vec![]));
    };
    match v {
        Param::Null | Param::Bool(false) => Ok(TermIds::Ids(vec![])),
        Param::Bool(true) | Param::Hash(_) => Ok(TermIds::NotFound),
        Param::Str(s) => match find_id(s)? {
            Some(id) => Ok(TermIds::SingleScalar(id)),
            None => Ok(TermIds::NotFound),
        },
        Param::Num(n) => match n.parse::<i64>().ok().filter(|&x| x > 0) {
            Some(id) => Ok(TermIds::SingleScalar(id)),
            None => Ok(TermIds::NotFound),
        },
        Param::List(items) => {
            let mut ids = Vec::with_capacity(items.len());
            for item in items {
                let id = match item {
                    Param::Str(s) => {
                        if s.trim().is_empty() {
                            continue;
                        }
                        find_id(s)?
                    }
                    Param::Num(n) => n.parse::<i64>().ok().filter(|&x| x > 0),
                    _ => None,
                };
                let Some(id) = id else {
                    return Ok(TermIds::NotFound);
                };
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Ok(TermIds::Ids(ids))
        }
    }
}

async fn resolve_term_ids(pool: &canvas_db::PgPool, account_id: i64, call: &Call) -> Result<Option<Vec<i64>>, Fallback> {
    match parse_term_ids(call)? {
        TermIds::NotFound => Ok(None),
        TermIds::SingleScalar(id) => {
            let found = rows::active_terms_in_account(pool, account_id, &[id]).await?;
            if found.is_empty() {
                Ok(None)
            } else {
                Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method 'each' for an instance of EnrollmentTerm".into(),
                ))
            }
        }
        TermIds::Ids(ids) => {
            if !ids.is_empty() {
                let found = rows::active_terms_in_account(pool, account_id, &ids).await?;
                if found.len() != ids.len() {
                    return Ok(None);
                }
            }
            Ok(Some(ids))
        }
    }
}

fn trunc_min(t: NaiveDateTime) -> NaiveDateTime {
    t.with_second(0).and_then(|d| d.with_nanosecond(0)).unwrap_or(t)
}

fn no_content() -> axum::response::Response {
    StatusCode::NO_CONTENT.into_response()
}

/// `POST /api/v1/accounts/:account_id/grading_period_sets`
pub async fn sets_create(call: &Call, ctx: &Context) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !account.is_root() || !perms.grants(On::Account(account.id), "manage").await? {
        return Ok(render_json_unauthorized(call));
    }
    let set_map = match call.params.require("grading_period_set") {
        Ok(Param::Hash(h)) => h,
        Ok(v) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'permit' for {}", crate::api::raised::receiver(v)),
            ));
        }
        Err(e) => return Ok(call.error(e)),
    };
    let title = opt_string(set_map.get("title")).flatten();
    let weighted = bool_param(set_map.get("weighted")).flatten();
    let display_totals = match bool_param(set_map.get("display_totals_for_all_grading_periods")) {
        None => false,
        Some(Some(b)) => b,
        Some(None) => {
            return Err(Fallback::raised(
                "ActiveRecord::NotNullViolation",
                "PG::NotNullViolation: ERROR: null value in column \"display_totals_for_all_grading_periods\" of relation \"grading_period_groups\" violates not-null constraint".into(),
            ));
        }
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(term_ids) = resolve_term_ids(pool, account.id, call).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(shard);
    let now = call.ctx.clock.now_naive();
    let mut rec = Recomputes::new(call).await?;
    rec.check_terms(pool, &term_ids).await?;
    let mut tx = pool.begin().await?;
    let g = rows::insert_group(&mut *tx, account.id, title.as_deref(), weighted, display_totals, now).await?;
    if !term_ids.is_empty() {
        rows::set_group_terms(&mut *tx, g.id, &[], &term_ids, now).await?;
        for &tid in &term_ids {
            let strand_id = format!("EnrollmentTerm:{}", global_id(shard, tid));
            enqueue_term_recompute(&mut tx, pool, &mut rec, tid, true, &strand_id, now, shard_id).await?;
        }
    }
    tx.commit().await?;
    rec.run(call, now).await.map_err(Fallback::after_write)?;
    let rights = group_rights(&mut perms, &g)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let body = json!({ "grading_period_set": set_json(&g, vec![], &rights) });
    Ok(call.enc.render(StatusCode::CREATED, body))
}

/// `PATCH /api/v1/accounts/:account_id/grading_period_sets/:id`
pub async fn sets_update(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !account.is_root() || !perms.grants(On::Account(account.id), "manage").await? {
        return Ok(render_json_unauthorized(call));
    }
    // `GradingPeriodGroup.for(@context).find(params[:id])`
    let id = find_id(crate::api::format::api_id(raw_id)?)?;
    let pool = call.ctx.app.db.default_pool();
    let found = match id {
        Some(id) => rows::group_active(pool, id).await?,
        None => None,
    };
    let Some(g) = found.filter(|g| g.account_id == Some(account.id)) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(new_terms) = resolve_term_ids(pool, account.id, call).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let old_terms = rows::group_term_ids(pool, g.id).await?;
    let removed: Vec<i64> = old_terms.iter().copied().filter(|t| !new_terms.contains(t)).collect();
    let added: Vec<i64> = new_terms.iter().copied().filter(|t| !old_terms.contains(t)).collect();
    // `set_params` runs AFTER `enrollment_terms=` saved the terms and enqueued removed-term recomputes.
    let set_param = call.params.require("grading_period_set");
    let set_map = match set_param {
        Ok(Param::Hash(h)) => Some(h),
        Ok(_) | Err(_) => None,
    };
    if set_map.is_none() {
        if !removed.is_empty() || !added.is_empty() {
            let shard = canvas_db::default_shard_id(pool).await?;
            let shard_id = ruby::shard_id_from_default(shard);
            let group_strand_id = format!("GradingPeriodGroup:{}", global_id(shard, g.id));
            let now = call.ctx.clock.now_naive();
            let mut rec = Recomputes::new(call).await?;
            rec.check_terms(pool, &[added.as_slice(), removed.as_slice()].concat()).await?;
            let mut tx = pool.begin().await?;
            rows::set_group_terms(&mut *tx, g.id, &removed, &added, now).await?;
            for &tid in &added {
                let term_strand_id = format!("EnrollmentTerm:{}", global_id(shard, tid));
                enqueue_term_recompute(&mut tx, pool, &mut rec, tid, true, &term_strand_id, now, shard_id).await?;
            }
            for &tid in &removed {
                enqueue_term_recompute(&mut tx, pool, &mut rec, tid, true, &group_strand_id, now, shard_id).await?;
            }
            tx.commit().await?;
            rec.run(call, now).await.map_err(Fallback::after_write)?;
            return match set_param {
                Ok(v) => Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "NoMethodError",
                    message: format!("undefined method 'permit' for {}", crate::api::raised::receiver(v)),
                })),
                Err(e) => Ok(call.error(e)),
            };
        }
        return match set_param {
            Ok(v) => Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'permit' for {}", crate::api::raised::receiver(v)),
            )),
            Err(e) => Ok(call.error(e)),
        };
    }
    let set_map = set_map.expect("checked above");
    let title = match opt_string(set_map.get("title")) {
        Some(t) => t,
        None => g.title.clone(),
    };
    let weighted = match bool_param(set_map.get("weighted")) {
        Some(v) => v,
        None => g.weighted,
    };
    let display_totals = match bool_param(set_map.get("display_totals_for_all_grading_periods")) {
        None => g.display_totals_for_all_grading_periods,
        Some(Some(b)) => b,
        Some(None) => {
            return Err(Fallback::raised(
                "ActiveRecord::NotNullViolation",
                "PG::NotNullViolation: ERROR: null value in column \"display_totals_for_all_grading_periods\" of relation \"grading_period_groups\" violates not-null constraint".into(),
            ));
        }
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(shard);
    let group_strand_id = format!("GradingPeriodGroup:{}", global_id(shard, g.id));
    let now = call.ctx.clock.now_naive();
    let mut rec = Recomputes::new(call).await?;
    // only the term changes run `SubmissionLifecycleManager`
    rec.check_terms(pool, &[added.as_slice(), removed.as_slice()].concat()).await?;
    let mut tx = pool.begin().await?;
    rows::set_group_terms(&mut *tx, g.id, &removed, &added, now).await?;
    rows::update_group(&mut *tx, g.id, title.as_deref(), weighted, display_totals, now).await?;
    for &tid in &added {
        let term_strand_id = format!("EnrollmentTerm:{}", global_id(shard, tid));
        enqueue_term_recompute(&mut tx, pool, &mut rec, tid, true, &term_strand_id, now, shard_id).await?;
    }
    for &tid in &removed {
        enqueue_term_recompute(&mut tx, pool, &mut rec, tid, true, &group_strand_id, now, shard_id).await?;
    }
    // `after_save :recompute_course_scores, if: :weighted_actually_changed?`
    if weighted != g.weighted {
        if rec.test_mode {
            for &tid in &new_terms {
                enqueue_term_recompute(&mut tx, pool, &mut rec, tid, false, &group_strand_id, now, shard_id).await?;
            }
        } else {
            // production's `handle_asynchronously` queues the method itself
            let (job, opts) = ruby::grading_period_group_recompute_course_scores(g.id, global_id(shard, g.id), shard_id);
            ruby::enqueue(&mut tx, &job, &opts, now).await.map_err(Fallback::after_write)?;
        }
    }
    tx.commit().await?;
    rec.run(call, now).await.map_err(Fallback::after_write)?;
    Ok(no_content())
}

/// `DELETE /api/v1/accounts/:account_id/grading_period_sets/:id`
pub async fn sets_destroy(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !account.is_root() || !perms.grants(On::Account(account.id), "manage").await? {
        return Ok(render_json_unauthorized(call));
    }
    // `GradingPeriodGroup.for(@context).find(params[:id])`
    let id = find_id(crate::api::format::api_id(raw_id)?)?;
    let pool = call.ctx.app.db.default_pool();
    let found = match id {
        Some(id) => rows::group_active(pool, id).await?,
        None => None,
    };
    let Some(g) = found.filter(|g| g.account_id == Some(account.id)) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let term_ids = rows::group_term_ids(pool, g.id).await?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(shard);
    let now = call.ctx.clock.now_naive();
    let mut rec = Recomputes::new(call).await?;
    if rec.test_mode {
        // `delay_if_production` runs the cleanup inline: the periods, the
        // terms' links, then each term's recompute
        rec.check_terms(pool, &term_ids).await?;
        rec.after_commit = true;
        let mut tx = pool.begin().await?;
        rows::soft_delete_group(&mut *tx, g.id, now).await?;
        let strand = format!("GradingPeriodGroup:{}", global_id(shard, g.id));
        for &tid in &term_ids {
            enqueue_term_recompute(&mut tx, pool, &mut rec, tid, true, &strand, now, shard_id).await?;
        }
        tx.commit().await?;
        rec.run(call, now).await.map_err(Fallback::after_write)?;
        return Ok(no_content());
    }
    let needs_recompute = rows::group_has_scores(pool, g.id).await? || rows::terms_have_active_courses(pool, &term_ids).await?;
    let mut tx = pool.begin().await?;
    if needs_recompute {
        rows::soft_delete_group_only(&mut *tx, g.id, now).await?;
        let (job, opts) = ruby::grading_period_group_cleanup_and_recompute(
            g.id,
            global_id(shard, account.id),
            None,
            shard_id,
        );
        ruby::enqueue(&mut tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    } else {
        rows::soft_delete_group(&mut *tx, g.id, now).await?;
    }
    tx.commit().await?;
    Ok(no_content())
}

/// `GradingPeriod`'s validations, in the model's order.
fn period_errors(
    title: Option<&str>,
    start_date: Option<NaiveDateTime>,
    end_date: Option<NaiveDateTime>,
    close_date: Option<NaiveDateTime>,
    weight: WeightVal,
    overlaps: bool,
) -> Vec<crate::api::error::RecordError<'static>> {
    const BLANK: &str = "can't be blank";
    let mut errors = vec![];
    if title.is_none_or(|t| t.trim().is_empty()) {
        errors.push(("title", BLANK, "blank"));
    }
    for (attr, v) in [("start_date", start_date), ("end_date", end_date), ("close_date", close_date)] {
        if v.is_none() {
            errors.push((attr, BLANK, "blank"));
        }
    }
    match weight {
        WeightVal::Invalid => errors.push(("weight", "is not a number", "not_a_number")),
        WeightVal::Num(w) if w < 0.0 => {
            errors.push(("weight", "must be greater than or equal to 0", "greater_than_or_equal_to"));
        }
        _ => {}
    }
    if let (Some(s), Some(e)) = (start_date, end_date)
        && e < s
    {
        errors.push(("end_date", "must be after start date", "must be after start date"));
    }
    if let (Some(c), Some(e)) = (close_date, end_date)
        && c < e
    {
        errors.push(("close_date", "must be on or after end date", "must be on or after end date"));
    }
    if overlaps {
        const OVERLAP: &str = "Grading period cannot overlap with existing grading periods in group";
        errors.push(("base", OVERLAP, OVERLAP));
    }
    errors
}

/// Find an active period belonging directly to `ctx` (`inherit: false`).
async fn find_own_period(pool: &canvas_db::PgPool, ctx: &Context, raw_id: &str) -> Result<Option<(Period, Group)>, Fallback> {
    // `GradingPeriod.for(@context, inherit: false).find_by(id: params[:id])`
    let Some(id) = crate::api::find::where_id(crate::api::format::api_id(raw_id)?) else {
        return Ok(None);
    };
    let of = match &ctx.kind {
        Kind::Course(c) => PeriodsOf::Course(c.id),
        Kind::Account(a) => PeriodsOf::Account(a.id),
    };
    let periods = rows::active_periods(pool, of, false).await?;
    let Some(p) = periods.into_iter().find(|p| p.id == id) else {
        return Ok(None);
    };
    let g = rows::group(pool, p.grading_period_group_id)
        .await?
        .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'rights_status' for nil".into()))?;
    Ok(Some((p, g)))
}

/// `PUT /api/v1/courses/:course_id/grading_periods/:id`
pub async fn period_update(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let list = match call.params.require("grading_periods") {
        Ok(Param::List(l)) => l,
        Ok(Param::Hash(h)) => {
            let msg = if h.is_empty() {
                "undefined method 'permit' for nil".to_string()
            } else {
                "undefined method 'permit' for an instance of Array".to_string()
            };
            return Err(Fallback::raised("NoMethodError", msg));
        }
        Ok(Param::Str(_)) => {
            // ActiveSupport `String#first` returns a String, so `.permit` fails on it
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'permit' for an instance of String".into(),
            ));
        }
        Ok(v) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'first' for {}", crate::api::raised::receiver(v)),
            ));
        }
        Err(e) => return Ok(call.error(e)),
    };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let p_map = match list.first() {
        Some(Param::Hash(m)) => m,
        None => return Err(Fallback::raised("NoMethodError", "undefined method 'permit' for nil".into())),
        Some(v) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'permit' for {}", crate::api::raised::receiver(v)),
            ));
        }
    };
    let pool = call.ctx.app.db.default_pool();
    let Some((p, g)) = find_own_period(pool, ctx, raw_id).await? else {
        return super::context::routing_not_found(call);
    };
    let mut perms = Perms::load(call, ctx).await?;
    let rights = group_rights(&mut perms, &g).await?;
    if !rights.update {
        return Ok(unauthorized(call));
    }
    let title = match opt_string(p_map.get("title")) {
        Some(t) => t,
        None => p.title.clone(),
    };
    let start_date = match parse_utc(&zone, now, p_map.get("start_date")) {
        Some(v) => v,
        None => Some(p.start_date),
    };
    let end_date = match parse_utc(&zone, now, p_map.get("end_date")) {
        Some(v) => v,
        None => Some(p.end_date),
    };
    // `adjust_close_date_for_course_period`, then `ensure_close_date`
    let close_date = if g.course_id.is_some() {
        end_date
    } else {
        match parse_utc(&zone, now, p_map.get("close_date")) {
            Some(v) => v.or(end_date),
            None => p.close_date.or(end_date),
        }
    };
    let weight_val = match opt_weight(p_map.get("weight")) {
        Some(w) => w,
        None => p.weight.map(WeightVal::Num).unwrap_or(WeightVal::Nil),
    };
    let weight = weight_val.as_f64();
    let siblings = rows::group_active_periods(pool, g.id).await?;
    let overlaps = match (start_date, end_date) {
        (Some(start), Some(end)) => siblings.iter().filter(|s| s.id != p.id).any(|s| {
            trunc_min(s.end_date) > trunc_min(start) && trunc_min(s.start_date) < trunc_min(end)
        }),
        _ => false,
    };
    let errors = period_errors(title.as_deref(), start_date, end_date, close_date, weight_val, overlaps);
    if !errors.is_empty() {
        let body = crate::api::error::record_errors(&errors);
        return Ok(call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, body)));
    }
    let (Some(start_date), Some(end_date), Some(close_date)) = (start_date, end_date, close_date) else {
        unreachable!("period_errors requires the dates");
    };
    let dates_changed = start_date != p.start_date || end_date != p.end_date;
    let weight_changed = g.weighted == Some(true) && weight != p.weight;
    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(shard);
    let executing_user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let mut rec = Recomputes::new(call).await?;
    if dates_changed {
        match g.course_id {
            Some(cid) => rec.check_courses(pool, &[cid]).await?,
            None => rec.check_terms(pool, &rows::group_active_term_ids(pool, g.id).await?).await?,
        }
    }
    let changed = title != p.title
        || start_date != p.start_date
        || end_date != p.end_date
        || Some(close_date) != p.close_date
        || weight != p.weight;
    let mut tx = pool.begin().await?;
    let updated = if changed {
        rows::update_period(&mut *tx, p.id, title.as_deref(), start_date, end_date, close_date, weight, now).await?
    } else {
        p.clone()
    };
    if dates_changed || weight_changed {
        if let Some(cid) = g.course_id {
            enqueue_course_recompute(&mut tx, pool, &mut rec, cid, shard, dates_changed, executing_user_id, now, shard_id).await?;
        } else {
            let group_strand_id = format!("GradingPeriodGroup:{}", global_id(shard, g.id));
            for tid in rows::group_active_term_ids(pool, g.id).await? {
                enqueue_term_recompute(&mut tx, pool, &mut rec, tid, dates_changed, &group_strand_id, now, shard_id).await?;
            }
        }
    }
    tx.commit().await?;
    rec.run(call, now).await.map_err(Fallback::after_write)?;
    let body = json!({ "grading_periods": [period_json(&updated, &rights, now).map_err(Fallback::after_write)?], "meta": {} });
    Ok(call.json(body))
}

/// `DELETE /api/v1/courses/:course_id/grading_periods/:id` and
/// `DELETE /api/v1/accounts/:account_id/grading_periods/:id`
pub async fn period_destroy(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let Some((p, g)) = find_own_period(pool, ctx, raw_id).await? else {
        return super::context::routing_not_found(call);
    };
    let mut perms = Perms::load(call, ctx).await?;
    let rights = group_rights(&mut perms, &g).await?;
    if !rights.delete {
        return Ok(unauthorized(call));
    }
    let siblings = rows::group_active_periods(pool, g.id).await?;
    let last_legacy = g.course_id.is_some() && g.workflow_state == "active" && siblings.iter().all(|s| s.id == p.id);
    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(shard);
    let executing_user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let mut rec = Recomputes::new(call).await?;
    match g.course_id {
        Some(cid) => rec.check_courses(pool, &[cid]).await?,
        None => rec.check_terms(pool, &rows::group_active_term_ids(pool, g.id).await?).await?,
    }
    let mut tx = pool.begin().await?;
    rows::soft_delete_period(&mut *tx, p.id, now).await?;
    rows::soft_delete_period_scores(&mut *tx, p.id).await?;
    if let Some(cid) = g.course_id {
        enqueue_course_recompute(&mut tx, pool, &mut rec, cid, shard, true, executing_user_id, now, shard_id).await?;
        if last_legacy && rec.test_mode {
            // the group's inline cleanup: no active period or score is
            // left, so only its immediate recompute writes
            rows::soft_delete_group_only(&mut *tx, g.id, now).await?;
            rec.inline.push(Inline::Course { course_id: cid, update_all: true });
        } else if last_legacy {
            rows::soft_delete_group_only(&mut *tx, g.id, now).await?;
            let root_acct = rows::course_root_account_id(pool, cid).await?.unwrap_or(0);
            let (job, opts) = ruby::grading_period_group_cleanup_and_recompute(
                g.id,
                global_id(shard, root_acct),
                None,
                shard_id,
            );
            ruby::enqueue(&mut tx, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    } else {
        let group_strand_id = format!("GradingPeriodGroup:{}", global_id(shard, g.id));
        for tid in rows::group_active_term_ids(pool, g.id).await? {
            enqueue_term_recompute(&mut tx, pool, &mut rec, tid, true, &group_strand_id, now, shard_id).await?;
        }
    }
    tx.commit().await?;
    rec.run(call, now).await.map_err(Fallback::after_write)?;
    Ok(no_content())
}

/// `PATCH /api/v1/grading_period_sets/:set_id/grading_periods/batch_update`
pub async fn batch_update(call: &Call, raw_set_id: &str) -> Outcome {
    // `GradingPeriodGroup.active.where(id: params[:set_id])` and `.find(params.fetch(:set_id))`
    // both cast via `where_id` (`2.xml` and `2abc` match set 2, probed on Rails).
    let raw_set_id = crate::api::format::api_segment(raw_set_id)?;
    let set_id = crate::api::find::where_id(raw_set_id);
    let pool = call.ctx.app.db.default_pool();
    let found = match set_id {
        Some(id) => rows::group_active(pool, id).await?,
        None => None,
    };
    let Some(g) = found else {
        return Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "message": "Page not found" }))));
    };
    let Some(account_id) = g.account_id else {
        return Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "message": "Page not found" }))));
    };
    let Some(ctx) = super::context::load_context(call, super::context::Which::Account, &account_id.to_string()).await? else {
        return Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "message": "Page not found" }))));
    };
    crate::after_write::note_context(ctx.type_name(), ctx.id());
    let mut perms = Perms::load(call, &ctx).await?;
    if !perms.grants(On::Account(account_id), "manage_grades").await? {
        return Ok(unauthorized(call));
    }
    let items = match call.params.require("grading_periods") {
        Ok(Param::List(l)) => l,
        Ok(v) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'map' for {}", crate::api::raised::receiver(v)),
            ));
        }
        Err(e) => return Ok(call.error(e)),
    };
    let rights = group_rights(&mut perms, &g).await?;
    save_batch(call, &g, &rights, items, None).await
}

/// `PATCH /api/v1/courses/:course_id/grading_periods/batch_update`
pub async fn course_batch_update(call: &Call, ctx: &Context) -> Outcome {
    let Kind::Course(course) = &ctx.kind else { unreachable!("course route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(On::Course(course.id), "manage_grades").await? {
        return Ok(unauthorized(call));
    }
    let pool = call.ctx.app.db.default_pool();
    // `@context.grading_period_groups.active.first_or_create`
    if let Some(g) = rows::course_first_active_group(pool, course.id).await? {
        let items = grading_periods_list(call).map_err(|m| Fallback::raised("NoMethodError", m))?;
        let rights = group_rights(&mut perms, &g).await?;
        return save_batch(call, &g, &rights, items, Some(course.id)).await;
    }
    let rec = Recomputes::new(call).await?;
    rec.check_courses(pool, &[course.id]).await?;
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut tx = pool.begin().await?;
    rows::insert_course_group(&mut *tx, course.id, now).await?;
    // `recache_grading_period`: the new group's course
    let executing_user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let inline = enqueue_course_slm(&mut tx, pool, &rec, course.id, shard, executing_user_id, now).await?;
    tx.commit().await?;
    if inline {
        course_slm_inline(call, course.id, rec.deprioritize, now).await.map_err(Fallback::after_write)?;
    }
    // the new group has no periods: a period id is `find`'s 404, and a new
    // period needs the root account's `manage`, which a course set lacks
    let items = grading_periods_list(call).map_err(|m| {
        Fallback::after_write(crate::after_write::RubyError { class: "NoMethodError", message: m })
    })?;
    for item in items {
        let Param::Hash(m) = item else {
            let (class, message) = index_error(item);
            return Err(Fallback::after_write(crate::after_write::RubyError { class, message }));
        };
        if m.get("id").is_some_and(|v| !v.blank()) {
            return Ok(call.error(ApiError::NotFound));
        }
    }
    if !items.is_empty() {
        return Ok(unauthorized(call));
    }
    let Some(page) = crate::api::Page::from_params(&call.params, 0) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let rights = super::periods::GroupRights { read: true, update: true, delete: true, create: false };
    super::periods::paginated_json(call, &page, &[], &rights, course.id, now).map_err(Fallback::after_write)
}

/// `params[:grading_periods].map`: the error message when it isn't a list.
fn grading_periods_list(call: &Call) -> Result<&[Param], String> {
    match call.params.value("grading_periods") {
        Some(Param::List(l)) => Ok(l),
        None => Err("undefined method 'map' for nil".to_string()),
        Some(v) => Err(format!("undefined method 'map' for {}", crate::api::raised::receiver(v))),
    }
}

/// `period_params[:id]` on an item that isn't a hash.
fn index_error(v: &Param) -> (&'static str, String) {
    match v {
        Param::Str(_) | Param::Num(_) | Param::List(_) => ("TypeError", "no implicit conversion of Symbol into Integer".into()),
        other => ("NoMethodError", format!("undefined method '[]' for {}", crate::api::raised::receiver(other))),
    }
}

/// `SubmissionLifecycleManager.recompute_course(course)`: queued in
/// production, run once the write commits in test mode (`true`).
async fn enqueue_course_slm(
    conn: &mut canvas_db::PgConnection,
    pool: &canvas_db::PgPool,
    rec: &Recomputes,
    course_id: i64,
    shard: i64,
    executing_user_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    if rec.test_mode {
        return Ok(true);
    }
    let (assignment_ids, auditable_ids) = rows::course_active_assignments(pool, course_id).await?;
    if !assignment_ids.is_empty() {
        let (slm_job, slm_opts) = ruby::submission_lifecycle_manager_recompute_course(
            course_id,
            global_id(shard, course_id),
            assignment_ids,
            auditable_ids,
            false,
            executing_user_id,
            "rust:grading_periods",
            true,
            ruby::shard_id_from_default(shard),
        );
        ruby::enqueue(conn, &slm_job, &slm_opts, now).await.map_err(Fallback::after_write)?;
    }
    Ok(false)
}

/// `find_or_build_periods`, the rights checks, the validations and the
/// saves, shared by the set's and the course's `batch_update`. `course` is
/// the course whose (paginated) periods the course route renders.
async fn save_batch(call: &Call, g: &Group, rights: &super::periods::GroupRights, items: &[Param], course: Option<i64>) -> Outcome {
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let pool = call.ctx.app.db.default_pool();
    let existing = rows::group_active_periods(pool, g.id).await?;
    struct Entry {
        id: Option<i64>,
        title: Option<String>,
        start_date: Option<NaiveDateTime>,
        end_date: Option<NaiveDateTime>,
        close_date: Option<NaiveDateTime>,
        weight: WeightVal,
        dates_or_state_changed: bool,
        weight_changed: bool,
    }
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let Param::Hash(m) = item else {
            let (class, message) = index_error(item);
            return Err(Fallback::raised(class, message));
        };
        let pid = match m.get("id") {
            None | Some(Param::Null) | Some(Param::Bool(false)) => None,
            Some(Param::Str(s)) if s.trim().is_empty() => None,
            // `grading_periods.active.find(period_params[:id])`: an id `find` can't
            // cast is its `RecordNotFound`, as 0 (no period's id) is below
            Some(Param::Str(s)) => Some(find_id(s)?.unwrap_or(0)),
            Some(Param::Num(n)) => Some(n.parse::<i64>().ok().filter(|&x| x > 0).unwrap_or(0)),
            Some(v) => if v.blank() { None } else { Some(0) },
        };
        let old = match pid {
            Some(id) => match existing.iter().find(|p| p.id == id) {
                Some(old) => Some(old),
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        let title = match opt_string(m.get("title")) {
            Some(t) => t,
            None => old.and_then(|o| o.title.clone()),
        };
        let start_date = match parse_utc(&zone, now, m.get("start_date")) {
            Some(v) => v,
            None => old.map(|o| o.start_date),
        };
        let end_date = match parse_utc(&zone, now, m.get("end_date")) {
            Some(v) => v,
            None => old.map(|o| o.end_date),
        };
        // `adjust_close_date_for_course_period`, then `ensure_close_date`
        let close_date = if g.course_id.is_some() {
            end_date
        } else {
            match parse_utc(&zone, now, m.get("close_date")) {
                Some(v) => v.or(end_date),
                None => old.and_then(|o| o.close_date).or(end_date),
            }
        };
        let weight = match opt_weight(m.get("weight")) {
            Some(w) => w,
            None => old.and_then(|o| o.weight).map(WeightVal::Num).unwrap_or(WeightVal::Nil),
        };
        let (dates_or_state_changed, weight_changed) = match old {
            Some(o) => (
                start_date != Some(o.start_date) || end_date != Some(o.end_date),
                g.weighted == Some(true) && weight.as_f64() != o.weight,
            ),
            None => (true, false),
        };
        entries.push(Entry {
            id: pid,
            title,
            start_date,
            end_date,
            close_date,
            weight,
            dates_or_state_changed,
            weight_changed,
        });
    }
    // `batch_update_rights?`, once every period is found or built
    if entries.iter().any(|e| if e.id.is_none() { !rights.create } else { !rights.update }) {
        return Ok(unauthorized(call));
    }
    // `no_overlapping_for_new_periods_validation_errors`: sorts by start_date
    // and compares neighbours' minutes (`ArgumentError` / `NoMethodError` on nil dates).
    if entries.len() > 1 {
        if entries.iter().any(|e| e.start_date.is_none()) {
            let msg = if entries[0].start_date.is_none() && entries[1].start_date.is_some() {
                "comparison of NilClass with ActiveSupport::TimeWithZone failed"
            } else {
                "comparison of ActiveSupport::TimeWithZone with nil failed"
            };
            return Err(Fallback::raised("ArgumentError", msg.into()));
        }
    }
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| entries[i].start_date);
    let mut flagged = vec![];
    for pair in order.windows(2) {
        let (first, second) = (&entries[pair[0]], &entries[pair[1]]);
        let Some(first_end) = first.end_date else {
            return Err(Fallback::raised("NoMethodError", "undefined method 'change' for nil".into()));
        };
        if second.start_date.map(trunc_min) < Some(trunc_min(first_end)) {
            flagged.push(pair[1]);
        }
    }
    // the pair check skips the model's own overlap validation, so it runs
    // only for a lone period
    let model_errors = |e: &Entry| {
        let overlaps = entries.len() == 1
            && match (e.start_date, e.end_date) {
                (Some(start), Some(end)) => existing.iter().filter(|s| Some(s.id) != e.id).any(|s| {
                    trunc_min(s.end_date) > trunc_min(start) && trunc_min(s.start_date) < trunc_min(end)
                }),
                _ => false,
            };
        period_errors(e.title.as_deref(), e.start_date, e.end_date, e.close_date, e.weight, overlaps)
    };
    // `validation_errors` reruns `invalid?` on every period, which clears the
    // pair check's errors from the same `errors` objects before rendering
    let mut listed: Vec<serde_json::Value> = flagged
        .iter()
        .map(|&i| crate::api::error::record_errors(&model_errors(&entries[i])))
        .collect();
    for e in &entries {
        let errs = model_errors(e);
        if !errs.is_empty() {
            listed.push(crate::api::error::record_errors(&errs));
        }
    }
    if !listed.is_empty() {
        return Ok(call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": listed }))));
    }
    // `paginate_for(periods)` after the saves: its 404 rolls them back
    let page = match course {
        Some(_) => match crate::api::Page::from_params(&call.params, entries.len()) {
            Some(page) => Some(page),
            None => return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND))),
        },
        None => None,
    };
    let root_account_id = rows::group_root_account_id(pool, g.id).await?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(shard);
    let active_terms = rows::group_active_term_ids(pool, g.id).await?;
    let group_strand_id = format!("GradingPeriodGroup:{}", global_id(shard, g.id));
    let executing_user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut rec = Recomputes::new(call).await?;
    if entries.iter().any(|e| e.dates_or_state_changed) {
        match g.course_id {
            Some(cid) => rec.check_courses(pool, &[cid]).await?,
            None => rec.check_terms(pool, &active_terms).await?,
        }
    }
    let mut tx = pool.begin().await?;
    let mut saved = Vec::with_capacity(entries.len());
    for e in entries {
        // `period_errors` found every one of these present
        let (Some(title), Some(start_date), Some(end_date), Some(close_date)) =
            (e.title.as_deref(), e.start_date, e.end_date, e.close_date)
        else {
            unreachable!("validated above");
        };
        let p = match e.id {
            Some(id) => rows::update_period(&mut *tx, id, Some(title), start_date, end_date, close_date, e.weight.as_f64(), now).await?,
            None => rows::insert_period(&mut *tx, g.id, root_account_id, title, start_date, end_date, close_date, e.weight.as_f64(), now).await?,
        };
        if e.dates_or_state_changed || e.weight_changed {
            match g.course_id {
                Some(cid) => {
                    enqueue_course_recompute(&mut tx, pool, &mut rec, cid, shard, e.dates_or_state_changed, executing_user_id, now, shard_id)
                        .await?
                }
                None => {
                    for &tid in &active_terms {
                        enqueue_term_recompute(&mut tx, pool, &mut rec, tid, e.dates_or_state_changed, &group_strand_id, now, shard_id)
                            .await?;
                    }
                }
            }
        }
        saved.push(p);
    }
    tx.commit().await?;
    rec.run(call, now).await.map_err(Fallback::after_write)?;
    let (Some(cid), Some(page)) = (course, page) else {
        let saved = saved.iter().map(|p| period_json(p, rights, now)).collect::<Result<Vec<_>, _>>().map_err(Fallback::after_write)?;
        return Ok(call.json(json!({ "grading_periods": saved })));
    };
    super::periods::paginated_json(call, &page, page.slice(&saved), rights, cid, now).map_err(Fallback::after_write)
}
