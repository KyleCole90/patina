//! Gradebook::FinalGradeOverrides.process_bulk_update
use super::{Perms, db};
use crate::AppState;
use canvas_core::yaml;
use canvas_db::{graphql_w12_writes as scores, submissions_grading as grades};
use canvas_jobs::{
    progress,
    registry::Call,
    ruby::RubyValue as R,
    worker::{Env, JobError},
};
use chrono::Timelike;
use std::collections::HashSet;

pub(super) fn field<'a>(row: &'a R, name: &str) -> Option<&'a R> {
    let items = match row {
        R::Struct {
            fields: entries, ..
        }
        | R::Hash(entries)
        | R::HashWithIndifferentAccess(entries) => entries,
        _ => return None,
    };
    items
        .iter()
        .find_map(|(key, v)| matches!(key,R::Str(s)|R::Symbol(s) if s==name).then_some(v))
}

pub(super) fn id(v: &R) -> i64 {
    match v {
        R::Int(i) => *i,
        R::Str(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

pub(super) fn number(v: &R) -> Result<Option<f64>, ()> {
    let value = match v {
        R::Nil => return Ok(None),
        R::Str(s) if s.trim().is_empty() => return Ok(None),
        R::Str(s) => s.trim().parse().map_err(|_| ())?,
        R::Int(i) => *i as f64,
        R::Float(x) => *x,
        R::BigDecimal(s) => yaml::parse_bigdecimal(s).map_err(|_| ())?,
        _ => return Err(()),
    };
    value.is_finite().then_some(Some(value)).ok_or(())
}

pub async fn update_overrides(app: &AppState, env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new("Invalid final grade override payload");
    let [
        R::ActiveRecord {
            class: p,
            id: progress,
        },
        R::ActiveRecord {
            class: c,
            id: course,
        },
        R::ActiveRecord {
            class: u,
            id: teacher,
        },
        R::Array(updates),
        period,
    ] = call.args.as_slice()
    else {
        return Err(invalid());
    };
    if p != "Progress" || c != "Course" || u != "User" {
        return Err(invalid());
    }
    let period = match period {
        R::Nil => None,
        R::ActiveRecord { class, id } if class == "GradingPeriod" => Some(*id),
        _ => return Err(invalid()),
    };
    let pool = env.pool;
    let now = env.now();
    let course = db::find_course_by_id(pool, *course)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let mut perms = Perms::for_user(app, &course, Some(*teacher), course.root_account_id, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let visibility = perms
        .visibility_filter(pool, course.id, *teacher)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let visible: HashSet<_> =
        db::visible_student_user_ids(pool, course.id, false, true, &visibility)
            .await?
            .into_iter()
            .collect();
    let statuses = perms
        .site_admin_flag("custom_gradebook_statuses")
        .await
        .map_err(|e| JobError::new(e.0))?;
    let scheme = if let Some(id) = course.grading_standard_id {
        let info = grades::load_grading_course(pool, course.id)
            .await?
            .ok_or_else(|| JobError::not_found("Course"))?;
        Some(grades::resolve_grading_standard_id_or_default(pool, Some(id), &info, now).await?)
    } else {
        None
    };
    let grade = |value: Option<f64>| {
        value.and_then(|score| scheme.as_ref().map(|gs| gs.score_to_grade(score)))
    };
    let mut seen = HashSet::new();
    let mut errors = Vec::new();
    for row in updates {
        let student = field(row, "student_id").ok_or_else(invalid)?;
        let error = |reason: &str| {
            R::Hash(vec![
                (R::Symbol("student_id".into()), student.clone()),
                (R::Symbol("error".into()), R::Symbol(reason.into())),
            ])
        };
        let uid = id(student);
        if uid <= 0 {
            errors.push(error("invalid_student_id"));
            continue;
        }
        if !visible.contains(&uid) {
            continue;
        }
        // Once a student is visible update their other sections as well.
        for enrollment in scores::active_student_enrollment_ids(pool, course.id, uid).await? {
            let Some(score) = scores::find_score(pool, enrollment, period).await? else {
                errors.push(error("failed_to_update"));
                continue;
            };
            if let Some(value) = field(row, "override_score") {
                let Ok(value) = number(value) else {
                    errors.push(error("failed_to_update"));
                    continue;
                };
                if score.override_score != value {
                    scores::set_override_score(pool, score.id, value, now).await?;
                    if !seen.contains(&uid) {
                        let mut tx = canvas_db::shards::begin_translated(pool, score.id).await?;
                        let table =
                            canvas_db::auditors::ensure_grade_change_partition(&mut tx, now)
                                .await?;
                        sqlx::query(&format!("INSERT INTO {table}
                            (uuid,account_id,root_account_id,context_id,context_type,event_type,excused_before,excused_after,
                             graded_anonymously,grader_id,grade_before,grade_after,score_before,score_after,student_id,
                             request_id,submission_version_number,created_at,grading_period_id)
                            VALUES ($1,$2,$3,$4,'Course','grade_change',false,false,false,$5,$6,$7,$8,$9,$10,$11,0,$12,$13)"))
                            .bind(grades::generate_uuid_v4()).bind(course.account_id).bind(course.root_account_id).bind(course.id)
                            .bind(teacher).bind(grade(score.override_score)).bind(grade(value)).bind(score.override_score).bind(value)
                            .bind(uid).bind(call.job_id.to_string()).bind(now.with_nanosecond(0).unwrap_or(now)).bind(period).execute(&mut *tx).await?;
                        tx.commit().await?;
                    }
                }
            }
            if statuses && let Some(status) = field(row, "override_status_id") {
                let status = (*status != R::Nil).then(|| id(status));
                sqlx::query("UPDATE scores SET custom_grade_status_id=$2,updated_at=$3 WHERE id=$1
                    AND custom_grade_status_id IS DISTINCT FROM $2 AND ($2::bigint IS NULL OR EXISTS
                      (SELECT FROM custom_grade_statuses WHERE id=$2 AND root_account_id=$4 AND workflow_state='active'))")
                    .bind(score.id).bind(status).bind(now).bind(course.root_account_id).execute(pool).await?;
            }
            seen.insert(uid);
        }
    }
    let result = yaml::encode_ruby(&R::Hash(vec![(
        R::Symbol("errors".into()),
        R::Array(errors),
    )]));
    let mut conn = pool.acquire().await?;
    progress::set_results(&mut conn, *progress, &result, now).await?;
    Ok(())
}
