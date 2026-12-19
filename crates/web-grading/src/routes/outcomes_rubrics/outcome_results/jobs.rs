//! Delayed rollup calculations use the same scoring and service conversion as the gradebook.
use super::super::common::ResolvedProficiency;
use super::*;
use canvas_db::feature_flags::ContextRef;
use canvas_jobs::{
    queue::{OnConflict, Strand, priority},
    registry::Call as Job,
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R},
    worker::{Env, JobError},
};

fn keyword(call: &Job, key: &str) -> Result<i64, JobError> {
    match call.keyword(key) {
        Some(R::Int(id)) => Ok(*id),
        _ => Err(JobError::new(format!("missing keyword: {key}"))),
    }
}

async fn account(env: &Env<'_>, call: &Job) -> Result<(), JobError> {
    let [
        R::ActiveRecord {
            class,
            id: progress,
        },
    ] = call.args.as_slice()
    else {
        return Err(JobError::new("Missing progress"));
    };
    if class != "Progress" {
        return Err(JobError::new("Invalid progress"));
    }
    let account = keyword(call, "account_id")?;
    let outcome = keyword(call, "outcome_id")?;
    let owner:Option<i64>=sqlx::query_scalar("SELECT a.id FROM accounts a JOIN learning_outcomes o ON o.context_id=a.id AND o.context_type='Account' WHERE a.id=$1 AND o.id=$2").bind(account).bind(outcome).fetch_optional(env.pool).await?;
    if owner.is_none() {
        return Err(JobError::new(format!(
            "Outcome {outcome} does not belong to account {account} or its hierarchy"
        )));
    }
    let courses:Vec<i64>=sqlx::query_scalar("WITH RECURSIVE tree(id) AS (
      SELECT $1::bigint UNION SELECT a.id FROM accounts a JOIN tree t ON t.id=a.parent_account_id
    ) SELECT DISTINCT c.id FROM courses c JOIN tree t ON t.id=c.account_id
      JOIN content_tags l ON l.context_type='Course' AND l.context_id=c.id
      WHERE c.workflow_state<>'deleted' AND l.workflow_state='active' AND l.tag_type='learning_outcome_association'
      AND l.content_type='LearningOutcome' AND l.content_id=$2 ORDER BY c.id")
        .bind(account).bind(outcome).fetch_all(env.pool).await?;
    let count = courses.len();
    if count == 0 {
        return Ok(());
    }
    let shard = canvas_db::default_shard_id(env.pool).await?;
    let mut conn = env.pool.acquire().await?;
    for (idx, batch) in courses.chunks(50).enumerate() {
        for &course in batch {
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class(
                    "Outcomes::CourseOutcomeRollupCalculationService",
                    "call",
                )
                .kwarg("course_id", R::Int(course))
                .kwarg("outcome_id", R::Int(outcome))
                .sender(if env.local { ruby::Sender::SelfObject } else { ruby::Sender::Bypass }),
            );
            let global = canvas_db::shards::global_id(shard, course);
            let now = env.now();
            let opts = RubyOptions {
                priority: priority::LOW,
                max_attempts: 3,
                run_at: Some(now + chrono::TimeDelta::minutes(1)),
                shard_id: ruby::shard_id_from_default(shard),
                strand: Strand::N(format!("outcome_rollup_course_{global}"), None),
                singleton: Some(format!("calculate_for_course_outcome:{course}:{outcome}")),
                on_conflict: Some(OnConflict::Overwrite),
                ..Default::default()
            };
            if let Err(e) = ruby::enqueue(&mut conn, &job, &opts, now).await {
                tracing::warn!(course,outcome,error=?e,"could not schedule outcome rollup");
            }
        }
        let done = idx * 50 + batch.len();
        let pct = (done as f64 / count as f64 * 1000.0).round() / 10.0;
        sqlx::query("UPDATE progresses SET completion=$2,message=$3,updated_at=$4 WHERE id=$1")
            .bind(progress)
            .bind(pct)
            .bind(format!("Processed {done}/{count} courses ({pct:.1}%)"))
            .bind(env.now())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

async fn scales(env: &Env<'_>, course: &CourseRow) -> Result<MasteryScaleOpts, JobError> {
    let pool = env.pool;
    let mut method = db::find_outcome_calculation_method(pool, "Course", course.id).await?;
    let mut prof = db::find_outcome_proficiency(pool, "Course", course.id, true).await?;
    for id in db::account_chain_ids(pool, course.account_id).await? {
        if method.is_none() {
            method = db::find_outcome_calculation_method(pool, "Account", id).await?;
        }
        if prof.is_none() {
            prof = db::find_outcome_proficiency(pool, "Account", id, true).await?;
        }
    }
    let root = course.root_account_id;
    let method = match method {
        Some(m) => m,
        None => {
            writes::find_or_create_default_outcome_calculation_method(
                pool,
                "Account",
                root,
                root,
                env.now(),
            )
            .await?
        }
    };
    let (row, ratings) = match prof {
        Some(row) => {
            let ratings = db::proficiency_ratings(pool, row.id).await?;
            (row, ratings)
        }
        None => {
            writes::find_or_create_default_outcome_proficiency(
                pool,
                "Account",
                root,
                root,
                env.now(),
            )
            .await?
        }
    };
    Ok(MasteryScaleOpts {
        calculation_method: Some(method.calculation_method),
        calculation_int: method.calculation_int,
        proficiency: Some(ResolvedProficiency { row, ratings }),
    })
}

pub async fn rollup_job(env: &Env<'_>, call: &Job) -> Result<(), JobError> {
    if call.method == "perform_rollup_calculation" {
        return account(env, call).await;
    }
    let cid = keyword(call, "course_id")?;
    let pool = env.pool;
    let course = db::find_course(pool, cid)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let mut students = db::course_all_students(pool, cid, None).await?;
    let mut ids: Vec<_> = db::context_outcome_links(pool, "Course", cid)
        .await?
        .into_iter()
        .filter_map(|l| l.content_id)
        .collect();
    let single = call.tag == "Outcomes::StudentOutcomeRollupCalculationService.call";
    let target = if single {
        let uid = keyword(call, "student_id")?;
        students.retain(|s| s.id == uid);
        if students.is_empty() {
            return Err(JobError::new(format!(
                "Invalid course_id ({cid}) or student_id ({uid})"
            )));
        }
        uid
    } else {
        let oid = keyword(call, "outcome_id")?;
        if !ids.contains(&oid) {
            return Err(JobError::new(format!(
                "Outcome {oid} is not linked to course {cid}"
            )));
        }
        if students.is_empty() {
            return Ok(());
        }
        ids = vec![oid];
        oid
    };
    let uids: Vec<_> = students.iter().map(|s| s.id).collect();
    let outcomes = db::outcomes_by_ids(pool, &ids).await?;
    let mut results =
        db::find_outcome_results_for_course(pool, cid, &uids, &ids, false, false,
        crate::api::locale::collation(crate::api::locale::current()),
    ).await?;
    let flags = canvas_flags::Env {
        pool,
        registry: env.flags,
        site_admin_id: canvas_db::accounts::special(pool, "site_admin")
            .await?
            .map(|a| a.id),
        domain_root_account_id: None,
        local: env.local,
    };
    let root =
        canvas_flags::Target::existing(&flags, ContextRef::Account(course.root_account_id)).await?;
    let decay = flags
        .feature_enabled(&root, "outcomes_new_decaying_average_calculation")
        .await?;
    let assignments = db::quiz_lti_assignments(pool, cid, None).await?;
    let scale = if (!results.is_empty() || !assignments.is_empty())
        && flags
            .feature_enabled(&root, "account_level_mastery_scales")
            .await?
    {
        Some(scales(env, &course).await?)
    } else {
        None
    };
    if !assignments.is_empty() && !outcomes.is_empty() {
        let service = service_rows(
            pool,
            &course,
            &students,
            &outcomes,
            &assignments,
            scale.as_ref(),
            env.now(),
            env.local,
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
        results.extend(service);
    }
    if single && results.is_empty() {
        return Ok(());
    }
    let mut grouped: HashMap<_, Vec<_>> = HashMap::new();
    let mut order = Vec::new();
    for result in &results {
        if let (Some(uid), Some(oid), Some(_)) =
            (result.user_id, result.learning_outcome_id, result.score)
        {
            if !grouped.contains_key(&(uid, oid)) {
                order.push((uid, oid));
            }
            grouped.entry((uid, oid)).or_default().push(result);
        }
    }
    let mut keep = Vec::new();
    let mut tx = canvas_db::shards::begin_translated(pool, cid).await?;
    for (uid, oid) in order {
        let Some(outcome) = outcomes.iter().find(|o| o.id == oid) else {
            continue;
        };
        let score = compute_rollup_score(outcome, &grouped[&(uid, oid)], scale.as_ref(), decay)
            .map_err(|e| JobError::new(e.0))?;
        if single {
            keep.push(oid)
        }
        let Some(value) = score.score else { continue };
        if !single {
            keep.push(uid)
        }
        sqlx::query("INSERT INTO outcome_rollups (root_account_id,course_id,user_id,outcome_id,calculation_method,aggregate_score,submitted_at,title,hide_points,results_count,last_calculated_at,workflow_state,created_at,updated_at)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'active',$11,$11)
            ON CONFLICT (course_id,user_id,outcome_id) DO UPDATE SET calculation_method=$5,aggregate_score=$6,submitted_at=$7,title=$8,hide_points=$9,results_count=$10,last_calculated_at=$11,workflow_state='active',updated_at=$11")
            .bind(course.root_account_id).bind(cid).bind(uid).bind(oid).bind(&outcome.calculation_method).bind(value)
            .bind(score.submitted_at).bind(score.title).bind(score.hide_points).bind(score.count as i32).bind(env.now()).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE outcome_rollups SET workflow_state='deleted' WHERE course_id=$1 AND workflow_state='active' AND
        (($2 AND user_id=$3 AND outcome_id<>ALL($4)) OR (NOT $2 AND outcome_id=$3 AND user_id<>ALL($4) AND ($5 OR user_id=ANY($6))))")
        .bind(cid).bind(single).bind(target).bind(&keep).bind(results.is_empty()).bind(&uids).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
