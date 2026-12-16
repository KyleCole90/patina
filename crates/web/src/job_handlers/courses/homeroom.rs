//! Course#sync_homeroom_enrollments. The source association includes
//! deleted registrations, but Progress counts only nondeleted ones.
use super::{Env, JobError, db};
use canvas_db::enrollments_store as store;
use canvas_web_core::notifications_enrollment::{EnrollmentBroadcast, EnrollmentSave};
use canvas_web_core::routes::{courses::settings::resolve_inherited_bool, enrollments::callbacks};

pub(crate) async fn sync(env: &Env<'_>, id: i64, progress: Option<i64>) -> Result<(), JobError> {
    let pool = env.pool;
    let subject = db::course_by_id(pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let Some(home) = subject.homeroom_course_id else {
        return Ok(());
    };
    if subject.homeroom_course
        || !subject.sync_enrollments_from_homeroom
        || subject.sis_batch_id.is_some()
    {
        return Ok(());
    }
    let Some(home) = db::course_by_id(pool, home).await? else {
        return Ok(());
    };
    if !home.homeroom_course || home.workflow_state == "deleted" {
        return Ok(());
    }
    for account in [subject.account_id, home.account_id] {
        let chain = db::account_chain(pool, account).await?;
        if !resolve_inherited_bool(&chain, "enable_as_k5_account", false)
            .map_err(|e| JobError::new(e.0))?
            .0
        {
            return Ok(());
        }
    }
    let target = store::course_by_id(pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let ids: Vec<(i64,bool)> = sqlx::query_as(
        "SELECT id, workflow_state <> 'deleted' FROM public.enrollments WHERE course_id = $1 ORDER BY id"
    ).bind(home.id).fetch_all(pool).await?;
    let total = ids.iter().filter(|(_, visible)| *visible).count();
    if let Some(pid) = progress {
        completion(env, pid, 0, total).await?;
    }
    for (i, (source, _)) in ids.into_iter().enumerate() {
        if let Some(e) = store::enrollment_for_restore(pool, home.id, source).await? {
            copy(env, &target, &e).await?;
            if let Some(pid) = progress {
                if total == 0 {
                    return Err(JobError::new("Infinity"));
                }
                if 100 * (i + 1) / total != 100 * i / total {
                    completion(env, pid, i + 1, total).await?;
                }
            }
        }
    }
    Ok(())
}

async fn completion(env: &Env<'_>, id: i64, value: usize, total: usize) -> Result<(), JobError> {
    sqlx::query(
        "UPDATE public.progresses SET completion = $2, updated_at = $3
                 WHERE id = $1 AND completion IS DISTINCT FROM $2",
    )
    .bind(id)
    .bind(100.0 * value as f64 / total as f64)
    .bind(env.now())
    .execute(env.pool)
    .await?;
    Ok(())
}

async fn copy(
    env: &Env<'_>,
    course: &store::CourseRow,
    src: &store::EnrollmentRow,
) -> Result<(), JobError> {
    use canvas_web_core::{
        ctx::{Clock, Ctx},
        routes::users::profile_api::securish_uuid,
    };
    let pool = env.pool;
    let now = env.now();
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.enrollments WHERE course_id = $1 AND type = $2 AND user_id = $3
         AND role_id = $4 AND associated_user_id IS NOT DISTINCT FROM $5 ORDER BY id LIMIT 1",
    )
    .bind(course.id)
    .bind(&src.kind)
    .bind(src.user_id)
    .bind(src.role_id)
    .bind(src.associated_user_id)
    .fetch_optional(pool)
    .await?;
    let old = match existing {
        Some(id) => store::enrollment_for_restore(pool, course.id, id).await?,
        None => None,
    };
    let was = old.as_ref().map(|e| e.workflow_state.as_str());
    let state = src.workflow_state.as_str();
    let sec = match &old {
        Some(e) => store::section_by_id(pool, e.course_section_id)
            .await?
            .ok_or_else(|| JobError::not_found("CourseSection"))?,
        None => match store::default_section(pool, course.id).await? {
            Some(s) => s,
            None => store::create_default_section(pool, course, now).await?,
        },
    };
    let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let dates = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let (effective, start, end) =
        callbacks::own_state(src, state, course, &sec, term.as_ref(), &dates, now);
    let restricted = callbacks::restricted_access(course, &effective, &src.kind);
    let chain = store::account_chain_ids(pool, course.account_id).await?;
    let root = canvas_db::accounts::find(pool, course.root_account_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let ctx = Ctx::for_service(super::super::app(), Clock::Frozen(now.and_utc()), root);
    let mut broadcast = EnrollmentBroadcast::default();
    if store::enrollment_notifications_exist(pool).await? {
        broadcast
            .plan(
                &ctx,
                &EnrollmentSave {
                    user_id: src.user_id,
                    user_registered: canvas_db::notify_enrollment_rows::user_registered(
                        pool,
                        src.user_id,
                    )
                    .await?,
                    kind: &src.kind,
                    self_enrolled: old.as_ref().is_some_and(|e| e.self_enrolled == Some(true)),
                    course_id: course.id,
                    course_created: course.workflow_state == "created",
                    root_account_id: course.root_account_id,
                    section_id: sec.id,
                    new_record: old.is_none(),
                    was,
                    state,
                    effective: &effective,
                    re_send: false,
                },
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    let mut tx = pool.begin().await?;
    let id = match &old {
        Some(e) => e.id,
        None => {
            store::insert_enrollment(
                &mut tx,
                &store::NewEnrollment {
                    user_id: src.user_id,
                    course_id: course.id,
                    kind: &src.kind,
                    uuid: &securish_uuid(),
                    workflow_state: state,
                    course_section_id: sec.id,
                    root_account_id: course.root_account_id,
                    role_id: src.role_id,
                    associated_user_id: src.associated_user_id,
                    self_enrolled: None,
                    limit_privileges_to_course_section: false,
                    start_at: src.start_at,
                    end_at: src.end_at,
                    temporary_enrollment_source_user_id: None,
                    temporary_enrollment_pairing_id: None,
                },
                now,
            )
            .await?
        }
    };
    let dates_changed = old
        .as_ref()
        .is_none_or(|e| e.start_at != src.start_at || e.end_at != src.end_at);
    if old.is_some() || src.completed_at.is_some() {
        sqlx::query("UPDATE public.enrollments SET workflow_state=$2, start_at=$3, end_at=$4, completed_at=$5, updated_at=$6
                     WHERE id=$1 AND (workflow_state,start_at,end_at,completed_at) IS DISTINCT FROM ($2,$3,$4,$5)")
            .bind(id).bind(state).bind(src.start_at).bind(src.end_at).bind(src.completed_at).bind(now).execute(&mut *tx).await?;
    }
    if dates_changed || was != Some(state) {
        // A new registration saves its initial blank state before recalculation.
        for _ in 0..if old.is_none() { 2 } else { 1 } {
            store::upsert_enrollment_state(
                &mut tx,
                id,
                course.root_account_id,
                &effective,
                start,
                end,
                restricted,
                now,
            )
            .await?;
        }
    }
    if old.is_none() || was == Some("deleted") {
        store::ensure_user_account_associations(
            &mut tx,
            src.user_id,
            &chain,
            course.root_account_id,
            now,
        )
        .await?;
    }
    tx.commit().await?;
    callbacks::after_enrollment_saved(pool, course, id, was, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    broadcast
        .send(&ctx, id)
        .await
        .map_err(|e| JobError::new(e.0))
}
