//! The part of `routes::outcomes_rubrics::callbacks` other areas use; the rest is in
//! rust/crates/web-grading/src/routes/outcomes_rubrics/callbacks.rs.

use super::common::{OutcomeCriterion, Perm};
use crate::api::{Call, Fallback, raised::db_err};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::graphql_w12_outcomes as wdb;
use canvas_db::outcomes_rubrics_rows::LearningOutcomeRow;
use canvas_jobs::progress as jprogress;
use canvas_jobs::queue::{OnConflict, priority};
use canvas_jobs::ruby::{
    self, PerformableMethod, RubyJob, RubyOptions, RubyValue, enqueue as enqueue_ruby_job, shard_id_from_default,
};
use chrono::NaiveDateTime;

/// Checks `LearningOutcome#rollup_relevant_changes?` and enqueues rollup jobs when
/// `outcomes_rollup_propagation` is enabled.
#[allow(clippy::too_many_arguments)]
pub async fn maybe_rollup_calculation(
    call: &Call,
    perm: &Perm<'_>,
    ctx: Option<(&str, i64)>,
    outcome_id: i64,
    old_method: Option<&str>,
    new_method: &str,
    old_int: Option<i16>,
    new_int: Option<i16>,
    old_data: Option<&str>,
    new_data: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut relevant = old_method != Some(new_method) || old_int != new_int;
    if !relevant && old_data != new_data {
        let old_c = OutcomeCriterion::from_yaml(old_data).ok();
        let new_c = OutcomeCriterion::from_yaml(new_data).ok();
        if let (Some(oc), Some(nc)) = (old_c, new_c) {
            let ratings_diff = oc.ratings.len() != nc.ratings.len()
                || oc
                    .ratings
                    .iter()
                    .zip(&nc.ratings)
                    .any(|(a, b)| a.description != b.description || a.points != b.points);
            if ratings_diff || oc.mastery_points != nc.mastery_points || oc.points_possible != nc.points_possible {
                relevant = true;
            }
        } else {
            relevant = true;
        }
    }
    if !relevant {
        return Ok(());
    }
    if !perm.site_admin_feature_enabled("outcomes_rollup_propagation").await? {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    match ctx {
        Some(("Course", course_id)) => enqueue_course_rollups(pool, course_id, now).await?,
        Some(("Account", account_id)) => {
            let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
            let shard_id = shard_id_from_default(default_shard);
            if perm
                .site_admin_feature_enabled("account_outcome_rollup_orchestrator")
                .await?
            {
                let mut conn = pool.acquire().await.map_err(db_err)?;
                let progress = jprogress::create(
                    &mut conn,
                    "account_outcome_rollup_orchestrator",
                    "Account",
                    account_id,
                    None,
                    now,
                )
                .await
                .map_err(db_err)?;
                jprogress::set_message(&mut conn, progress.id, "Processing outcome rollup calculations", now)
                    .await
                    .map_err(db_err)?;
                let mut opts = ruby::progress_job_options(shard_id);
                opts.priority = priority::LOW;
                opts.singleton = Some(format!("AccountOutcomeRollupOrchestrator:{}:{outcome_id}", account_id));
                opts.on_conflict = Some(OnConflict::UseEarliest);
                opts.max_attempts = 3;
                let kwargs = vec![
                    ("account_id".into(), RubyValue::Int(account_id)),
                    ("outcome_id".into(), RubyValue::Int(outcome_id)),
                ];
                ruby::progress_process_job(
                    &mut conn,
                    &progress,
                    ruby::Target::Class("Outcomes::AccountOutcomeRollupOrchestrator".into()),
                    "perform_rollup_calculation",
                    vec![],
                    kwargs,
                    opts,
                    false,
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// `LearningOutcome#propagate_changes_to_rubrics`: inline in test, delayed job in prod.
pub async fn propagate_changes_to_rubrics(
    call: &Call,
    perm: &Perm<'_>,
    outcome: &LearningOutcomeRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if !call.ctx.app.test_mode {
        let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "LearningOutcome",
            outcome.id,
            "update_associated_rubrics",
        ));
        let opts = RubyOptions {
            shard_id: shard_id_from_default(default_shard),
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await.map_err(db_err)?;
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        return Ok(());
    }
    update_outcome_rubrics(call, perm, outcome, now).await
}

/// Delayed LearningOutcome#update_associated_rubrics uses the same
/// criterion transformation as the inline outcome save.
pub async fn update_outcome_rubrics(
    call: &Call,
    perm: &Perm<'_>,
    outcome: &LearningOutcomeRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let rubrics = wdb::updateable_rubrics(pool, Some(outcome.id), None)
        .await
        .map_err(db_err)?;
    if rubrics.is_empty() {
        return Ok(());
    }
    let outcome_crit = OutcomeCriterion::from_yaml(outcome.data.as_deref()).ok();
    for rubric in &rubrics {
        let root = rubric.root_account_id.unwrap_or(call.ctx.domain_root_account.id);
        let scales = perm
            .account_feature_enabled(root, "account_level_mastery_scales")
            .await
            .map_err(Fallback::after_write)?;
        let mut ids = super::rubrics_writes::IdGen::new(rubric.id);
        update_criteria(pool, rubric, now, |criterion| {
            if criterion.get("learning_outcome_id").and_then(Yaml::as_i64) != Some(outcome.id) {
                return;
            }
            set(criterion, "description", Yaml::Str(outcome.short_description.clone()));
            set(
                criterion,
                "long_description",
                outcome.description.clone().map(Yaml::Str).unwrap_or(Yaml::Nil),
            );
            if !scales {
                let oc = outcome_crit.as_ref();
                let ratings = oc
                    .into_iter()
                    .flat_map(|oc| &oc.ratings)
                    .map(|r| (r.description.as_str(), r.points, Yaml::Str(ids.unique(None))));
                replace_scale(
                    criterion,
                    oc.and_then(|c| c.points_possible),
                    oc.and_then(|c| c.mastery_points),
                    ratings,
                );
            }
        })
        .await
        .map_err(Fallback::after_write)?;
    }
    Ok(())
}

pub fn apply_mastery_scale(
    criterion: &mut Yaml,
    scale: &super::common::ResolvedProficiency,
    ids: &mut super::rubrics_writes::IdGen,
) {
    let points = scale.ratings.first().map(|r| r.points);
    let mastery = scale.ratings.iter().find(|r| r.mastery).map(|r| r.points);
    if criterion
        .get("learning_outcome_id")
        .is_none_or(|v| matches!(v, Yaml::Nil))
    {
        return;
    }
    let matches = criterion.get("points").and_then(Yaml::as_f64) == points
        && criterion.get("mastery_points").and_then(Yaml::as_f64) == mastery
        && criterion.get("ratings").and_then(Yaml::as_array).is_some_and(|old| {
            old.len() == scale.ratings.len()
                && old.iter().zip(&scale.ratings).all(|(a, b)| {
                    a.get("description").and_then(Yaml::as_str) == Some(b.description.as_str())
                        && a.get("long_description").and_then(Yaml::as_str) == Some("")
                        && a.get("points").and_then(Yaml::as_f64) == Some(b.points)
                })
        });
    if !matches {
        let ratings = scale.ratings.iter().map(|r| {
            let old_id = r.id.to_string();
            let unique = ids.unique(Some(&old_id));
            let id = if unique == old_id {
                Yaml::Int(r.id)
            } else {
                Yaml::Str(unique)
            };
            (r.description.as_str(), r.points, id)
        });
        replace_scale(criterion, points, mastery, ratings);
    }
}

pub fn set(criterion: &mut Yaml, key: &str, value: Yaml) {
    let (Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = criterion else {
        return;
    };
    if let Some((_, slot)) = entries
        .iter_mut()
        .find(|(k, _)| matches!(k,Yaml::Symbol(s)|Yaml::Str(s) if s==key))
    {
        *slot = value;
    } else {
        entries.push((Yaml::Symbol(key.into()), value));
    }
}

pub fn replace_scale<'a>(
    criterion: &mut Yaml,
    points: Option<f64>,
    mastery: Option<f64>,
    ratings: impl Iterator<Item = (&'a str, f64, Yaml)>,
) {
    let criterion_id = criterion.get("id").cloned().unwrap_or(Yaml::Nil);
    set(criterion, "points", points.map(Yaml::Float).unwrap_or(Yaml::Nil));
    set(
        criterion,
        "mastery_points",
        mastery.map(Yaml::Float).unwrap_or(Yaml::Nil),
    );
    let values = ratings
        .map(|(desc, points, id)| {
            let description = if desc.trim().is_empty() {
                "No Description"
            } else {
                desc.trim()
            };
            Yaml::Hash(vec![
                (Yaml::Symbol("description".into()), Yaml::Str(description.into())),
                (Yaml::Symbol("long_description".into()), Yaml::Str(String::new())),
                (Yaml::Symbol("points".into()), Yaml::Float(points)),
                (Yaml::Symbol("criterion_id".into()), criterion_id.clone()),
                (Yaml::Symbol("id".into()), id),
            ])
        })
        .collect();
    set(criterion, "ratings", Yaml::Array(values));
}

pub async fn update_criteria(
    pool: &canvas_db::PgPool,
    rubric: &wdb::UpdateableRubricRow,
    now: NaiveDateTime,
    mut change: impl FnMut(&mut Yaml),
) -> Result<(), Fallback> {
    let Some(raw) = rubric.data.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(());
    };
    let Yaml::Array(mut criteria) = yaml::decode(raw).map_err(Fallback::after_write)? else {
        return Ok(());
    };
    let initial = criteria.clone();
    for criterion in &mut criteria {
        change(criterion);
    }
    if initial != criteria {
        let points = criteria
            .iter()
            .filter(|c| c.get("ignore_for_scoring").and_then(Yaml::as_bool) != Some(true))
            .filter_map(|c| c.get("points").and_then(Yaml::as_f64))
            .sum();
        let encoded = yaml::encode(&Yaml::Array(criteria));
        wdb::update_rubric_data(pool, rubric.id, &encoded, points, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

pub async fn enqueue_course_rollups(
    pool: &canvas_db::PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let student_ids = wdb::active_course_student_ids(pool, course_id).await.map_err(db_err)?;
    enqueue_student_rollups(pool, course_id, &student_ids, now).await
}

pub async fn enqueue_student_rollups(
    pool: &canvas_db::PgPool,
    course_id: i64,
    students: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let shard_id = shard_id_from_default(default_shard);
    let run_at = now + chrono::Duration::minutes(1);
    let mut conn = pool.acquire().await.map_err(db_err)?;
    for &sid in students {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("Outcomes::StudentOutcomeRollupCalculationService", "call")
                .kwarg("course_id", RubyValue::Int(course_id))
                .kwarg("student_id", RubyValue::Int(sid)),
        );
        let opts = RubyOptions {
            singleton: Some(format!("calculate_for_student:{course_id}:{sid}")),
            on_conflict: Some(OnConflict::Overwrite),
            run_at: Some(run_at),
            shard_id,
            ..RubyOptions::default()
        };
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// OutcomeProficiency#replace_ratings, including both after-commit callbacks.
pub async fn save_proficiency(
    call: &Call,
    perm: &Perm<'_>,
    ctx: &super::common::ContextObj,
    inputs: &[canvas_db::outcomes_rubrics_writes::RatingInput],
) -> Result<super::common::ResolvedProficiency, Fallback> {
    use super::common::{ContextObj, ResolvedProficiency};
    use canvas_db::{outcomes_rubrics_rows as db, outcomes_rubrics_writes as writes};
    use canvas_jobs::queue::Strand;

    let root_id = ctx.root_account_id(call.ctx.domain_root_account.id);
    let (ct, cid) = ctx.context_pair().expect("only called for a Course or an Account");
    let pool = call.ctx.app.db.default_pool();

    let mastery_scales_on = perm
        .account_feature_enabled(root_id, "account_level_mastery_scales")
        .await?;
    let prior = db::find_outcome_proficiency(pool, ct, cid, false).await?;
    let previous = match &prior {
        Some(prof) => db::proficiency_ratings(pool, prof.id).await?,
        None => vec![],
    };
    // Rating after_commit runs on update only. Newly inserted and removed
    // ratings affect the scale but do not enqueue student recalculation.
    let score_changed = previous
        .iter()
        .zip(inputs)
        .any(|(a, b)| a.points != b.points || a.mastery != b.mastery);
    let changed = prior.as_ref().is_none_or(|p| p.workflow_state != "active")
        || score_changed
        || previous.len() != inputs.len()
        || previous
            .iter()
            .zip(inputs)
            .any(|(a, b)| a.description != b.description || a.color != b.color);
    let rollup = score_changed
        && matches!(ctx, ContextObj::Course(_))
        && perm.site_admin_feature_enabled("outcomes_rollup_propagation").await?;
    if !changed && let Some(row) = prior {
        return Ok(ResolvedProficiency { row, ratings: previous });
    }
    let now = call.ctx.clock.now_naive();
    let (prof, final_ratings) =
        writes::upsert_outcome_proficiency(pool, ct, cid, root_id, inputs, now).await?;

    if rollup {
        enqueue_course_rollups(pool, cid, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if mastery_scales_on && call.ctx.app.test_mode {
        update_mastery_scales(call, perm, (ct, cid), now)
            .await
            .map_err(Fallback::after_write)?;
    } else if mastery_scales_on {
        let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
        let prof_gid = canvas_db::shards::global_id(default_shard, prof.id);
        let shard_id = shard_id_from_default(default_shard);
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "OutcomeProficiency",
            prof.id,
            "update_associated_rubrics",
        ));
        let opts = RubyOptions {
            strand: Strand::One(format!("update_rubrics_from_mastery_scales_{prof_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    Ok(ResolvedProficiency { row: prof, ratings: final_ratings })
}

pub async fn update_mastery_scales(
    call: &Call,
    perm: &Perm<'_>,
    scope: (&str, i64),
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use super::common::{ContextObj, resolved_outcome_proficiency};
    use canvas_db::outcomes_rubrics_rows as db;
    let pool = call.ctx.app.db.default_pool();
    let rubrics = wdb::updateable_rubrics(pool, None, Some(scope)).await.map_err(db_err)?;
    for rubric in &rubrics {
        let ctx = match (rubric.context_type.as_deref(), rubric.context_id) {
            (Some("Course"), Some(id)) => db::find_course(pool, id).await.map_err(db_err)?.map(ContextObj::Course),
            (Some("Account"), Some(id)) => db::find_account(pool, id)
                .await
                .map_err(db_err)?
                .map(ContextObj::Account),
            _ => None,
        };
        let Some(ctx) = ctx else { continue };
        let Some(scale) = resolved_outcome_proficiency(call, perm, &ctx)
            .await
            .map_err(Fallback::after_write)?
        else {
            continue;
        };
        let mut ids = super::rubrics_writes::IdGen::new(rubric.id);
        update_criteria(pool, rubric, now, |criterion| {
            apply_mastery_scale(criterion, &scale, &mut ids);
        })
        .await
        .map_err(Fallback::after_write)?;
    }
    Ok(())
}
