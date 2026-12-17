//! Apply the pace selected by the publisher, including enrollment-specific
//! republishing when a section or student moves to another pace.
use super::{Call, Clock, Env, JobError, R};
use canvas_db::{
    accounts, assignment_versions as versions, assignments_store as store, checkpoint_writes as cp,
    modules_rows, pacing_rows as db,
};
use canvas_web_core::{
    Ctx, api,
    routes::{assignments, calendar::tz::CalTz},
};
use chrono::{NaiveDateTime, TimeDelta, Timelike};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected course pace"));
    };
    let pool = env.pool;
    let course: i64 = sqlx::query_scalar("SELECT course_id FROM course_paces WHERE id=$1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    let pace = db::find_course_pace(pool, course, *id)
        .await?
        .ok_or_else(|| JobError::new("Course pace is deleted"))?;
    if pace.workflow_state == "deleted" {
        return Err(JobError::new("Course pace is deleted"));
    }
    let root = accounts::find(pool, pace.root_account_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let service = api::Call {
        ctx: Ctx::for_service(
            super::super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        ),
        params: Default::default(),
        enc: Default::default(),
        origin: "http://localhost".into(),
    };
    let explicit = match call.keyword("enrollment_ids") {
        Some(R::Array(list)) => Some(
            list.iter()
                .filter_map(|v| match v {
                    R::Int(i) => Some(*i),
                    R::Str(s) => s.parse().ok(),
                    _ => None,
                })
                .collect::<std::collections::HashSet<_>>(),
        ),
        _ => None,
    };
    let paces = db::course_paces_not_deleted(pool, course).await?;
    let enrollments = db::active_student_enrollments_in_course(pool, course).await?;
    let mut touched = std::collections::BTreeSet::new();
    for e in enrollments {
        let selected = if let Some(ids) = &explicit {
            ids.contains(&e.id)
        } else if let Some(student) = pace.user_id {
            student == e.user_id
        } else {
            !paces.iter().any(|p| p.user_id == Some(e.user_id))
                && match pace.course_section_id {
                    Some(s) => s == e.course_section_id,
                    None => !paces
                        .iter()
                        .any(|p| p.course_section_id == Some(e.course_section_id)),
                }
        };
        if !selected {
            continue;
        }
        let (dates, zone) =
            canvas_web_modules::routes::pacing::pace_assignment_dates(&service, &pace, &e, true)
                .await
                .map_err(|e| JobError::new(e.0))?;
        for (aid, due) in dates {
            if set_date(env, pace.root_account_id, aid, e.user_id, due, &zone).await? {
                touched.insert(aid);
            }
        }
    }
    modules_rows::recompute_slm_for_assignments(
        pool,
        course,
        pace.root_account_id,
        &touched.into_iter().collect::<Vec<_>>(),
        true,
        false,
        env.now(),
    )
    .await?;
    sqlx::query(
        "UPDATE course_paces SET workflow_state='active',published_at=$2,updated_at=$2 WHERE id=$1",
    )
    .bind(id)
    .bind(env.now())
    .execute(pool)
    .await?;
    Ok(())
}

async fn set_date(
    env: &Env<'_>,
    root: i64,
    aid: i64,
    student: i64,
    due: NaiveDateTime,
    zone: &CalTz,
) -> Result<bool, JobError> {
    let pool = env.pool;
    let now = env.now();
    if sqlx::query_scalar::<_, bool>(
        "SELECT only_visible_to_overrides FROM assignments WHERE id=$1",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await?
    .unwrap_or(true)
    {
        return Ok(false);
    }
    let overrides = store::direct_active_overrides_for_assignment(pool, aid).await?;
    if overrides
        .iter()
        .any(|o| o.set_type.as_deref() == Some("Noop") && o.set_id == Some(1))
    {
        return Ok(false);
    }
    let mut current = None;
    let mut target = None;
    for row in overrides
        .iter()
        .filter(|o| o.set_type.as_deref() == Some("ADHOC") && o.due_at_overridden)
    {
        let students = cp::override_student_ids(pool, row.id).await?;
        if students.contains(&student) {
            if row.due_at == Some(due) {
                return Ok(false);
            }
            current = Some((row, students.len()));
        }
        if row.due_at.is_some_and(|d| {
            d >= due.with_nanosecond(0).unwrap() && d <= due + TimeDelta::microseconds(1)
        }) {
            target = Some(row.id)
        }
    }
    let old = current
        .filter(|(_, len)| *len == 1 && target.is_none())
        .map(|(o, _)| o);
    let dest = if let Some(id) = target {
        id
    } else {
        let (all_day, all_day_date) =
            assignments::all_day_interpretation(Some(due), None, false, None);
        let input = store::OverrideWrite {
            assignment_id: aid,
            assignment_version: versions::max_version_number(pool, "Assignment", aid).await?,
            quiz_id: store::find_quiz_for_assignment(pool, aid)
                .await?
                .map(|q| q.0),
            quiz_version: None,
            root_account_id: Some(root),
            set_type: "ADHOC",
            set_id: None,
            title: old.map_or("Course Pacing", |o| o.title.as_str()),
            due_at_overridden: true,
            due_at: Some(due),
            all_day: Some(all_day),
            all_day_date,
            unlock_at_overridden: old.is_some_and(|o| o.unlock_at_overridden),
            unlock_at: old.and_then(|o| o.unlock_at),
            lock_at_overridden: old.is_some_and(|o| o.lock_at_overridden),
            lock_at: old.and_then(|o| o.lock_at),
            unassign_item: false,
            student_ids: None,
            now,
        };
        let before = if let Some(o) = old {
            Some(
                assignments::overrides::override_attrs(pool, o.id)
                    .await
                    .map_err(|e| JobError::new(e.0))?,
            )
        } else {
            None
        };
        let row = if let Some(o) = old {
            store::update_assignment_override(pool, o.id, &input).await?
        } else {
            store::create_assignment_override(pool, &input).await?
        };
        let precise = versions::yaml_time(due.with_nanosecond(999_999_999).unwrap_or(due));
        assignments::version_override(
            pool,
            row.id,
            before.as_ref().map(|v| (v, &["due_at"][..])),
            zone,
            &[("due_at", precise)],
            now,
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
        row.id
    };
    if old.is_none() {
        let moved=sqlx::query("UPDATE assignment_override_students SET assignment_override_id=$1,workflow_state='active',updated_at=$4 WHERE assignment_id=$2 AND user_id=$3").bind(dest).bind(aid).bind(student).bind(now).execute(pool).await?;
        if moved.rows_affected() == 0 {
            cp::insert_override_students(pool, aid, dest, &[student], root, now).await?;
        }
        if let Some((o, 1)) = current {
            sqlx::query("UPDATE assignment_overrides SET workflow_state='deleted',updated_at=$2 WHERE id=$1").bind(o.id).bind(now).execute(pool).await?;
        }
    }
    Ok(true)
}
