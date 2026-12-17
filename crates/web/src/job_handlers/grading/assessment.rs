//! RubricAssessmentCSVImporter indexes columns by the last " - " separator.
//! Like the Rails hash, the last row for each student replaces earlier rows.
use super::{Call, Env, JobError, R, bulk, csv};
use canvas_core::yaml::{self, Value};
use canvas_db::{assignments_store, speedgrader_rows as speed, submissions_grading as grades};
use canvas_web_grading::routes::gradebook::grading_scope;
use serde_json::json;

fn ratings(headers: &csv::Row, row: &csv::Row, criteria: &[Value], hidden: bool, free: bool) -> R {
    let mut ratings = Vec::new();
    for criterion in criteria {
        let Some(id) = criterion.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(name) = criterion.get("description").and_then(Value::as_str) else {
            continue;
        };
        let cell = |suffix: &str| {
            let i = headers.iter().rposition(|h| {
                h.as_deref().and_then(|s| s.rsplit_once(" - ")) == Some((name, suffix))
            })?;
            row.get(i)?.as_deref()
        };
        let rating = cell("Rating");
        let points = if hidden {
            criterion
                .get("ratings")
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .find(|r| {
                    rating.is_some() && r.get("description").and_then(Value::as_str) == rating
                })
                .and_then(|r| r.get("points")?.as_f64())
                .map(|v| v.to_string())
        } else {
            cell("Points").map(str::to_owned)
        };
        let mut fields = Vec::new();
        for (key, value) in [
            ("points", points.as_deref()),
            ("comments", cell("Comments")),
            ("description", if free { None } else { rating }),
        ] {
            if let Some(v) = value {
                fields.push((R::Str(key.into()), R::Str(v.into())))
            }
        }
        ratings.push((R::Str(id.into()), R::HashWithIndifferentAccess(fields)));
    }
    R::HashWithIndifferentAccess(ratings)
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Expected assessment import"));
    };
    let pool = env.pool;
    let (cid,aid,teacher,attachment):(i64,i64,i64,i64)=sqlx::query_as("SELECT course_id,assignment_id,user_id,attachment_id FROM rubric_assessment_imports WHERE id=$1").bind(id).fetch_optional(pool).await?.ok_or_else(||JobError::not_found("RubricAssessmentImport"))?;
    let a = grades::load_grading_assignment(pool, aid)
        .await?
        .filter(|a| a.context_id == cid)
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let scope = grading_scope(super::super::app(), env, cid, teacher, true).await?;
    let manual = assignments_store::assignment_post_manually(pool, cid, aid).await?;
    let assoc = speed::active_rubric_association_for_assignment(pool, aid)
        .await?
        .ok_or_else(|| JobError::not_found("RubricAssociation"))?;
    let rubric = speed::find_rubric(pool, assoc.rubric_id)
        .await?
        .ok_or_else(|| JobError::not_found("Rubric"))?;
    let data = yaml::decode(rubric.data.as_deref().unwrap_or("[]"))
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    let criteria = data.as_array().unwrap_or_default();
    let input = csv::load(env, attachment).await?;
    let mut by_student = indexmap::IndexMap::new();
    if let Some(headers) = input.first() {
        let col = headers
            .iter()
            .position(|h| h.as_deref() == Some("Student Id"));
        for row in &input[1..] {
            let key = col
                .and_then(|idx| row.get(idx))
                .and_then(Option::as_deref)
                .unwrap_or_default();
            by_student.insert(
                key,
                ratings(
                    headers,
                    row,
                    criteria,
                    assoc.hide_points.unwrap_or(false),
                    rubric.free_form_criterion_comments.unwrap_or(false),
                ),
            );
        }
    }
    sqlx::query(
        "UPDATE rubric_assessment_imports SET workflow_state='importing',updated_at=$2 WHERE id=$1",
    )
    .bind(id)
    .bind(env.now())
    .execute(pool)
    .await?;
    let mut errors = Vec::new();
    let count = by_student.len();
    let mut failed = count == 0;
    if failed {
        errors.push(
            json!({"message":"The file is empty or does not contain valid assessment data."}),
        );
    }
    let request = call.job_id.to_string();
    for (idx, (raw, assessment)) in by_student.into_iter().enumerate() {
        let uid = raw.trim().parse::<i64>().unwrap_or_default();
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1)")
            .bind(uid)
            .fetch_one(pool)
            .await?;
        if !exists {
            errors.push(json!({"message":format!("Student with ID {raw} not found.")}));
            continue;
        }
        if !scope.manage_grades
            && !speed::incomplete_assessment_request_assessor_ids(pool, assoc.id, uid)
                .await?
                .contains(&teacher)
        {
            errors.push(json!({"message":format!("Student ID {raw} unauthorized for assessment"),"exception":"RubricImporterErrors::UnauthorizedError"}));
            continue;
        }
        if grades::load_submission_any_state(pool, aid, uid)
            .await?
            .is_none()
        {
            super::capture::capture(
                env,
                "rubric_assessments_import",
                "Artifact required for assessing",
                Vec::new(),
            )
            .await?;
            errors = vec![
                json!({"message":"An error occurred while importing rubrics.","exception":"Artifact required for assessing"}),
            ];
            failed = true;
            break;
        }
        bulk::rubric(
            env,
            &scope,
            &a,
            uid,
            teacher,
            manual,
            &assessment,
            &request,
            true,
        )
        .await?;
        sqlx::query("UPDATE rubric_assessment_imports SET progress=$2,updated_at=$3 WHERE id=$1")
            .bind(id)
            .bind(((idx + 1) * 100 / count) as i32)
            .bind(env.now())
            .execute(pool)
            .await?;
    }
    let state = if failed {
        "failed"
    } else if errors.is_empty() {
        "succeeded"
    } else {
        "succeeded_with_errors"
    };
    sqlx::query("UPDATE rubric_assessment_imports SET workflow_state=$2,progress=CASE WHEN $2='failed' THEN progress ELSE 100 END,error_count=$3,error_data=$4::text::json,updated_at=$5 WHERE id=$1")
        .bind(id).bind(state).bind(errors.len() as i32).bind(serde_json::Value::Array(errors).to_string()).bind(env.now()).execute(pool).await?;
    Ok(())
}
