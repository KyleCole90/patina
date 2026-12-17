use super::{Call, Env, JobError, current_state};
use canvas_db::enrollments_store as store;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, Sender};
use canvas_web_core::routes::enrollments::callbacks;

/// CourseSection#ensure_enrollments_in_correct_section runs after the
/// cross-list transaction. Only registrations that raced the move need
/// the update_attribute callbacks, and the association excludes deleted rows.
pub(super) async fn repair(env: &Env<'_>, section: i64) -> Result<(), JobError> {
    let pool = env.pool;
    let sec = store::section_by_id(pool, section)
        .await?
        .ok_or_else(|| JobError::not_found("CourseSection"))?;
    let course = store::course_by_id(pool, sec.course_id)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM public.enrollments WHERE course_section_id = $1
         AND course_id <> $2 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(section)
    .bind(course.id)
    .fetch_all(pool)
    .await?;
    for id in ids {
        let Some(e) = canvas_db::enrollment_state_rows::enrollment_with_state(pool, id).await?
        else {
            continue;
        };
        let Some(mut enrollment) = store::enrollment_in_course(pool, e.course_id, id).await? else {
            continue;
        };
        enrollment.course_id = course.id;
        let linked = if e.kind == "StudentEnrollment" {
            let term =
                store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
            let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
            callbacks::plan_linked(
                pool,
                &course,
                &enrollment,
                Some("active"),
                &e.workflow_state,
                &sec,
                term.as_ref(),
                &overrides,
                env.now(),
            )
            .await
            .map_err(|err| JobError::new(err.0))?
        } else {
            vec![]
        };
        let mut tx = pool.begin().await?;
        let changed = sqlx::query(
            "UPDATE public.enrollments SET course_id = $2, updated_at = $3
             WHERE id = $1 AND course_section_id = $4 AND course_id <> $2 AND workflow_state <> 'deleted'"
        ).bind(id).bind(course.id).bind(env.now()).bind(section).execute(&mut *tx).await?;
        if changed.rows_affected() == 0 {
            continue;
        }
        callbacks::write_linked(&mut tx, &enrollment, &e.workflow_state, &linked, env.now())
            .await?;
        tx.commit().await?;
        let stored = current_state::Stored {
            state: e.state.as_deref(),
            restricted_access: e.restricted_access,
            state_is_current: e.state_is_current,
            access_is_current: e.access_is_current,
            state_valid_until: e.state_valid_until,
        };
        current_state::current(pool, id, stored, env.now())
            .await
            .map_err(|err| JobError::new(err.0))?;
        if e.kind != "StudentViewEnrollment" {
            associations(env, e.user_id).await?;
        }
        for l in linked {
            if l.existing.is_some_and(|row| row.course_id != course.id) {
                associations(env, l.observer_id).await?;
            }
        }
    }
    Ok(())
}

async fn associations(env: &Env<'_>, user: i64) -> Result<(), JobError> {
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("User", user, "update_account_associations")
            .sender(Sender::SelfObject),
    );
    let login = env.login_pool();
    let active = match env.shard_id() {
        Some(id) => id,
        None => canvas_db::default_shard_id(&login).await?,
    };
    let shard = ruby::shard_id_from_default(active);
    if env.local {
        // delay_if_production executes the registered User method inline in test.
        return Call::parse(0, shard, &job.tag(), &job.handler())?
            .perform(env)
            .await;
    }
    let mut conn = login.acquire().await?;
    ruby::enqueue(
        &mut conn,
        &job,
        &RubyOptions {
            shard_id: shard,
            ..Default::default()
        },
        env.now(),
    )
    .await
    .map_err(|err| JobError::new(format!("{err:?}")))?;
    Ok(())
}

/// Enrollment::BatchStateUpdater.destroy_batch does not fire the ordinary
/// Enrollment#destroy callbacks. In particular, a score and its stored
/// enrollment state are retired together without recomputing the state.
pub(super) async fn delete(env: &Env<'_>, section: i64, shard: i64) -> Result<(), JobError> {
    let pool = env.pool;
    let sec = store::section_by_id(pool, section)
        .await?
        .ok_or_else(|| JobError::not_found("CourseSection"))?;
    if sec.workflow_state != "deleted" {
        return Ok(());
    }
    apply_batch(env, shard, Some(section), &[], false).await
}

pub(in crate::job_handlers) async fn destroy_batch(
    env: &Env<'_>,
    shard: i64,
    ids: &[i64],
) -> Result<(), JobError> {
    apply_batch(env, shard, None, ids, false).await
}

pub(in crate::job_handlers) async fn restore_callbacks(
    env: &Env<'_>,
    shard: i64,
    ids: &[i64],
) -> Result<(), JobError> {
    apply_batch(env, shard, None, ids, true).await
}

async fn apply_batch(
    env: &Env<'_>,
    shard: i64,
    section: Option<i64>,
    selection: &[i64],
    restoring: bool,
) -> Result<(), JobError> {
    use canvas_db::groups_collab_store as groups;
    use canvas_jobs::ruby::RubyValue as R;
    use canvas_web_core::routes::{assignments::overrides, calendar::tz::CalTz};
    let pool = env.pool;
    let mut cursor = 0i64;
    loop {
        let mut tx = pool.begin().await?;
        let rows: Vec<(i64,i64,i64,String,String,i64)> = sqlx::query_as(
            "SELECT id,course_id,user_id,type,workflow_state,course_section_id FROM public.enrollments
              WHERE (($1::bigint IS NULL AND id=ANY($3)) OR (course_section_id=$1 AND workflow_state <> 'deleted'))
              AND id>$2 ORDER BY id LIMIT 1000 FOR UPDATE")
            .bind(section).bind(cursor).bind(selection).fetch_all(&mut *tx).await?;
        let Some(last) = rows.last() else { break };
        cursor = last.0;
        let ids: Vec<_> = rows.iter().map(|e| e.0).collect();
        let mut users: Vec<_> = rows.iter().map(|e| e.2).collect();
        users.sort_unstable();
        users.dedup();
        let courses: std::collections::BTreeSet<_> = rows.iter().map(|e| e.1).collect();
        let now = env.now();
        if !restoring {
            sqlx::query("UPDATE public.enrollments SET workflow_state = 'deleted', updated_at = $2 WHERE id = ANY($1)")
            .bind(&ids).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE public.enrollment_states SET state = 'deleted', state_valid_until = NULL, updated_at = $2,
            lock_version = COALESCE(lock_version,0) + 1 WHERE enrollment_id = ANY($1)")
            .bind(&ids).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE public.scores SET workflow_state = 'deleted', updated_at = $2 WHERE id IN
            (SELECT id FROM public.scores WHERE enrollment_id = ANY($1) ORDER BY assignment_group_id NULLS FIRST, enrollment_id FOR UPDATE)")
            .bind(&ids).bind(now).execute(&mut *tx).await?;
            for course in &courses {
                let affected: Vec<i64> = sqlx::query_scalar(
                "UPDATE public.group_memberships gm SET workflow_state = 'deleted', updated_at = $3
                 FROM public.groups g WHERE g.id = gm.group_id AND g.context_type = 'Course'
                   AND g.context_id = $1 AND gm.workflow_state <> 'deleted' AND gm.user_id = ANY($2)
                   AND NOT EXISTS (SELECT FROM public.enrollments e WHERE e.course_id = $1
                       AND e.user_id = gm.user_id AND e.workflow_state <> 'deleted')
                 RETURNING g.id",
            )
            .bind(course)
            .bind(&users)
            .bind(now)
            .fetch_all(&mut *tx)
            .await?;
                if !affected.is_empty() {
                    let leaders: Vec<(i64,Option<String>)> = sqlx::query_as(
                    "SELECT g.id, gc.auto_leader FROM public.groups g LEFT JOIN public.group_categories gc
                     ON gc.id = g.group_category_id WHERE g.id = ANY($1) AND g.leader_id = ANY($2)"
                ).bind(&affected).bind(&users).fetch_all(&mut *tx).await?;
                    for (group, auto) in leaders {
                        groups::sync_group_leadership(
                            &mut tx,
                            group,
                            auto.as_deref(),
                            now.and_utc().timestamp_micros() as u64,
                            now,
                        )
                        .await?;
                    }
                    // Group.joins(:group_memberships) excludes the newly deleted
                    // memberships, so only a leader change touches the group.
                }
                sqlx::query("UPDATE public.calendar_events ce SET workflow_state = 'deleted', updated_at = $3
                WHERE effective_context_code = $4 AND workflow_state = 'locked' AND parent_calendar_event_id IS NOT NULL
                  AND end_at >= $3 AND context_type = 'User' AND context_id = ANY($2)
                  AND NOT EXISTS (SELECT FROM public.enrollments e WHERE e.course_id = $1
                     AND e.user_id = ce.context_id AND e.workflow_state = 'active')")
                .bind(course).bind(&users).bind(now).bind(format!("course_{course}")).execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
        for course_id in courses {
            let course = store::course_by_id(pool, course_id)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?;
            let mut students = Vec::new();
            for (id, _, user, _, was, section_id) in rows
                .iter()
                .filter(|e| e.1 == course_id && callbacks::is_student(&e.3))
            {
                let sec = store::section_by_id(pool, *section_id)
                    .await?
                    .ok_or_else(|| JobError::not_found("CourseSection"))?;
                students.push(*user);
                let e = store::enrollment_for_restore(pool, course_id, *id)
                    .await?
                    .ok_or_else(|| JobError::not_found("Enrollment"))?;
                let term =
                    store::term_by_id(pool, course.root_account_id, course.enrollment_term_id)
                        .await?;
                let dates = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
                let target = if restoring { was.as_str() } else { "deleted" };
                let linked = callbacks::plan_linked(
                    pool,
                    &course,
                    &e,
                    (!restoring).then_some(was.as_str()),
                    target,
                    &sec,
                    term.as_ref(),
                    &dates,
                    now,
                )
                .await
                .map_err(|err| JobError::new(err.0))?;
                if !linked.is_empty() {
                    let mut tx = pool.begin().await?;
                    callbacks::write_linked(&mut tx, &e, target, &linked, now).await?;
                    tx.commit().await?;
                }
            }
            if !restoring {
                let removed: Vec<(i64,i64)> = sqlx::query_as(
                "UPDATE public.assignment_override_students s SET workflow_state = 'deleted', updated_at = $3
                 FROM public.assignments a WHERE a.id = s.assignment_id AND a.context_type = 'Course'
                 AND a.context_id = $1 AND s.workflow_state <> 'deleted' AND s.user_id = ANY($2)
                 AND NOT EXISTS (SELECT FROM public.enrollments e WHERE e.user_id = s.user_id
                     AND e.course_id = $1 AND e.workflow_state <> 'deleted')
                 RETURNING s.assignment_override_id, s.user_id"
            ).bind(course_id).bind(&users).bind(now).fetch_all(pool).await?;
                for (ov, user) in removed {
                    if let Some(assignment) =
                        store::adhoc_override_left_empty(pool, ov, user).await?
                    {
                        overrides::destroy_override_rows(
                            pool,
                            ov,
                            assignment,
                            &overrides::RELOADED_DESTROY_LEAD,
                            &CalTz::utc(),
                            now,
                        )
                        .await
                        .map_err(|err| JobError::new(err.0))?;
                    }
                }
            }
            let assignments =
                canvas_db::courses_rows::course_active_assignment_ids(pool, course_id).await?;
            for assignment in &assignments {
                invalidate(shard, "assignments", *assignment, "needs_grading").await;
            }
            if !students.is_empty() {
                canvas_db::modules_rows::recompute_slm_for_users(
                    pool,
                    course_id,
                    course.root_account_id,
                    &assignments,
                    &students,
                    now,
                )
                .await?;
                let admins: Vec<i64> = sqlx::query_scalar(
                    "SELECT DISTINCT user_id FROM public.enrollments WHERE course_id = $1 AND workflow_state = 'active'
                     AND type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment')"
                ).bind(course_id).fetch_all(pool).await?;
                for admin in admins {
                    invalidate(shard, "users", admin, "todo_list").await;
                }
            }
        }
        sqlx::query("UPDATE public.users SET updated_at = $2 WHERE id = ANY($1)")
            .bind(&users)
            .bind(now)
            .execute(pool)
            .await?;
        for &user in &users {
            invalidate(shard, "users", user, "enrollments").await;
        }
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("User", "update_account_associations")
                .arg(R::Array(users.into_iter().map(R::Int).collect())),
        );
        Call::parse(0, Some(shard), &job.tag(), &job.handler())?
            .perform(env)
            .await?;
    }
    Ok(())
}

async fn invalidate(shard: i64, table: &str, id: i64, name: &str) {
    let gid = if id < canvas_core::id::IDS_PER_SHARD {
        shard * canvas_core::id::IDS_PER_SHARD + id
    } else {
        id
    };
    let key = format!("{{cache_register/{table}/{gid}}}/{name}");
    canvas_web_core::throttle::redis(super::super::app(), &["DEL", &key]).await;
}
