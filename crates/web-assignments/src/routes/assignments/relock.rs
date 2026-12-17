//! `AbstractAssignment#run_if_overrides_changed!`'s `relock_modules!`: the
//! modules holding the assignment lock their students' progressions again and,
//! as `delay_if_production` runs it outside production, re-evaluate them inline
//! (`evaluate_all_progressions`), following modules that list them as prerequisites.

use canvas_db::assignments_submittable as sdb;
use canvas_db::modules_rows as mdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::CourseId;
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};
use crate::routes::modules::ModPerm;

/// The modules to relock, checked before the override is written.
pub(super) async fn plan(call: &Call, assignment_id: i64) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    Ok(sdb::modules_tagging_assignment(pool, assignment_id).await?)
}

/// `relock_progressions` for each module, `student_ids` limiting the lock.
pub(super) async fn apply(call: &Call, course_id: i64, mods: &[i64], student_ids: Option<&[i64]>, now: NaiveDateTime) -> Result<(), Fallback> {
    if mods.is_empty() {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = mdb::find_course(pool, course_id).await? else {
        return Ok(());
    };
    let all = mdb::course_modules(pool, course_id, true).await?;
    let (shard_opt, default_shard) = if call.ctx.app.test_mode {
        (None, 0i64)
    } else {
        let ds = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
        (canvas_jobs::ruby::shard_id_from_default(ds), ds)
    };
    let to_gid = |id: i64| canvas_db::shards::global_id(default_shard, id);
    let mut relocked: Vec<i64> = Vec::new();
    let mut queue: Vec<i64> = mods.to_vec();
    queue.reverse();
    while let Some(id) = queue.pop() {
        if relocked.contains(&id) {
            continue;
        }
        relocked.push(id);
        if sdb::lock_module_progressions(pool, id, student_ids).await? > 0 {
            if call.ctx.app.test_mode {
                evaluate_all(call, &course, id, now).await.map_err(Fallback::after_write)?;
            } else {
                let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
                let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                    canvas_jobs::ruby::PerformableMethod::on_record(
                        "ContextModule",
                        id,
                        "evaluate_all_progressions",
                    ),
                );
                let opts = canvas_jobs::ruby::RubyOptions {
                    strand: canvas_jobs::queue::Strand::N(
                        "evaluate_module_progressions".into(),
                        Some(to_gid(course.id).to_string()),
                    ),
                    singleton: Some(format!("evaluate_module_progressions:{}", to_gid(id))),
                    shard_id: shard_opt,
                    ..canvas_jobs::ruby::RubyOptions::default()
                };
                canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        // `context.context_modules.each { |mod| mod.relock_progressions if is_prerequisite_for?(mod) }`, depth first
        let mut next = Vec::new();
        for m in &all {
            let prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref()).map_err(crate::api::raised::stored_yaml).map_err(Fallback::after_write)?;
            if prereqs.iter().any(|p| p.kind == "context_module" && p.id == id) {
                next.push(m.id);
            }
        }
        queue.extend(next.into_iter().rev());
    }
    Ok(())
}

/// `ContextModule#evaluate_all_progressions`.
async fn evaluate_all(call: &Call, course: &mdb::CourseRow, module_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(cm) = mdb::context_modules_by_ids(pool, &[module_id]).await?.into_iter().next() else {
        return Ok(());
    };
    let scope = GroupScope { courses: vec![CourseId(course.id)], ..Default::default() };
    let mut perm = ModPerm::load(call, scope, None, &[cm.id], &[]).await?;
    for prog in mdb::stale_module_progressions(pool, cm.id).await? {
        let Some(uid) = prog.user_id else {
            continue;
        };
        if mdb::concluded_enrollment_user(pool, course.id, uid).await? {
            if prog.current != Some(true) {
                // write-safety: marks current; Rails' rerun finds it current
                mdb::mark_progression_current(pool, prog.id).await?;
            }
            continue;
        }
        crate::routes::modules::progression::evaluate_existing(pool, &mut perm, course, &cm, prog, now).await?;
    }
    Ok(())
}
