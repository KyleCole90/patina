//! BasicLTI::QuizzesNextLtiResponse. An attempt is identified by its launch URL.
use super::*;

pub(super) async fn replace(
    call: &ServiceCall,
    tool: &db::ExternalToolRow,
    req: &Asked<'_>,
    res: &mut LtiResponse,
    root: i64,
    asg: &lgp::Assignment,
    user: i64,
    wrote: &mut bool,
) -> Result<bool, Fallback> {
    res.body = Some("<replaceResultResponse/>".into());
    let data = |field: &str| req.css(&format!("resultRecord > result > resultData > {field}"));
    let metadata = data("text").and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let reopen = metadata
        .as_ref()
        .and_then(|v| v.get("reopened"))
        .is_some_and(|v| !v.is_null() && v != false);
    let score = |field: &str| {
        req.css(&format!("resultRecord > result > {field} > textString"))
            .as_deref()
            .and_then(ruby_float_parse)
    };
    let raw = score("resultTotalScore");
    let fraction = score("resultScore");
    let pass_fail = asg.grading_type.as_deref() == Some("pass_fail");
    if !reopen && raw.is_none() {
        let Some(n) = fraction else {
            res.report_failure("no_score", "No score given");
            return Ok(true);
        };
        if !(0.0..=1.0).contains(&n) {
            res.report_failure("bad_score", "Score is not between 0 and 1");
            return Ok(true);
        }
    }
    if asg.points_possible.is_none() && !pass_fail {
        res.report_failure("no_points_possible", "Assignment has no points possible.");
        return Ok(true);
    }
    let zone = super::super::ags_line_items::service_zone(call, root).await?;
    let now = call.now_naive();
    let parse = |s: Option<&str>| -> Result<_, Fallback> {
        Ok(match s.filter(|s| !s.trim().is_empty()) {
            Some(t) => crate::time_parse::zone_parse(&zone, t, now)?.unwrap_or_else(|| now.into()),
            None => now.into(),
        })
    };
    let submitted_at = parse(req.css("submissionDetails > submittedAt").as_deref())?;
    let graded_at = parse(metadata.as_ref().and_then(|v| v.get("graded_at")?.as_str()))?;
    let existing = lgp::submission(&call.pool, asg.id, user, true).await?;
    if existing
        .as_ref()
        .is_some_and(|s| s.workflow_state == "deleted")
    {
        res.report_failure(
            "submission_deleted",
            "Submission is deleted and cannot be modified.",
        );
        return Ok(true);
    }
    let Some(url) = data("ltiLaunchUrl")
        .or_else(|| data("url"))
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(reopen);
    };
    let grade;
    let op = if reopen {
        if existing.is_none() {
            return Ok(true);
        }
        sg::BasicOutcome::Reopen { url: &url }
    } else {
        grade = if pass_fail {
            if raw.or(fraction).unwrap_or_default() > 0.0 {
                "pass".to_string()
            } else {
                "fail".to_string()
            }
        } else if let Some(n) = raw {
            crate::throttle::ruby_float(n)
        } else {
            format!("{}%", fraction.unwrap_or_default() * 100.0)
        };
        sg::BasicOutcome::Commit {
            url: &url,
            grade: &grade,
            submitted_at,
            graded_at,
            prioritize_non_tool: req
                .css("submissionDetails > prioritizeNonToolGrade")
                .is_some(),
            review: req
                .css("submissionDetails > needsAdditionalReview")
                .is_some(),
        }
    };
    let checkpoints = checkpoints_enabled(call, root).await?;
    let result = with_actions(
        call,
        root,
        sg::save_basic_outcome(
            &call.pool,
            asg.id,
            user,
            -tool.id,
            op,
            asg.post_manually.unwrap_or(false),
            checkpoints,
            call.request_id.as_deref().unwrap_or("MISSING"),
            now,
        ),
    )
    .await?;
    *wrote = true;
    match result {
        Ok(_) => (),
        Err(sg::GradeError::BadRequest(message)) => {
            res.report_failure(
                if reopen {
                    "submission_revert_failed"
                } else {
                    "submission_save_failed"
                },
                &message,
            );
        }
        Err(e) => return Err(Fallback::after_write(grade_err(e))),
    }
    Ok(true)
}
