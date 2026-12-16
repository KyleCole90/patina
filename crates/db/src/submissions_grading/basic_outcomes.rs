//! Submission saves made directly by BasicLTI, outside Assignment#grade_student.
use super::*;
use crate::serializer_assignment_rows as records;

pub enum BasicOutcome<'a> {
    NoPoints {
        submission_type: Option<&'a str>,
        body: Option<&'a str>,
        url: Option<&'a str>,
        attachment: Option<i64>,
        submitted_at: WideTime,
        graded: bool,
    },
    Commit {
        url: &'a str,
        grade: &'a str,
        submitted_at: WideTime,
        graded_at: WideTime,
        prioritize_non_tool: bool,
        review: bool,
    },
    Reopen {
        url: &'a str,
    },
}

/// QuizzesNextSubmissionReverter orders by attempt time, then version number.
/// The initial unsubmitted version is the last resort for a first-attempt reopen.
async fn history(pool: &PgPool, id: i64) -> Result<Vec<(i32, records::Submission, Option<bool>)>, GradeError> {
    let versions = sdb::submission_versions_for_submissions(pool, &[id]).await?;
    if versions.is_empty() {
        return Ok(Vec::new());
    }
    let base = records::submissions(pool, &[id])
        .await?
        .pop()
        .ok_or(GradeError::NotFound)?;
    let mut attempts = Vec::new();
    for v in versions {
        let row = sdb::parse_submission_version_yaml(&base, v.yaml.as_deref().unwrap_or(""))
            .map_err(GradeError::BadRequest)?;
        // The serializer projection omits graded_anonymously. Reverting a
        // version restores it even when the original value was NULL.
        let anonymous = yaml::decode(v.yaml.as_deref().unwrap_or(""))
            .map_err(|e| GradeError::BadRequest(e.to_string()))?
            .get("graded_anonymously").and_then(Yaml::as_bool);
        attempts.push((v.number.unwrap_or_default(), row, anonymous));
    }
    attempts.sort_by_key(|(n, s, _)| (s.submitted_at, *n));
    Ok(attempts)
}

#[allow(clippy::too_many_arguments)]
pub async fn save_basic_outcome(
    pool: &PgPool,
    assignment: i64,
    user: i64,
    grader: i64,
    outcome: BasicOutcome<'_>,
    post_manually: bool,
    checkpoints: bool,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<i64, GradeError> {
    let asg = load_grading_assignment(pool, assignment)
        .await?
        .ok_or(GradeError::NotFound)?;
    let course = load_grading_course(pool, asg.context_id)
        .await?
        .ok_or(GradeError::NotFound)?;
    let gs = resolve_grading_standard_or_default(pool, &asg, &course, now).await?;
    let late = load_late_policy(pool, course.id).await?;
    let mut sub =
        find_or_create_submission_full(pool, course.id, assignment, user, asg.root_account_id, now)
            .await?;
    let mut opts = SaveOpts {
        post_manually,
        discussion_checkpoints_enabled: checkpoints,
        request_id,
        ..Default::default()
    };
    let save =
        async |before: &SubmissionFullRow, row: &mut SubmissionFullRow, options: &SaveOpts<'_>| {
            save_submission_with_callbacks(
                pool,
                &course,
                &asg,
                &gs,
                late.as_ref(),
                before,
                row,
                options,
                now,
            )
            .await
        };
    let mut before = sub.clone();
    match outcome {
        BasicOutcome::NoPoints {
            submission_type,
            body,
            url,
            attachment,
            submitted_at,
            graded,
        } => {
            sub.submission_type = submission_type.map(str::to_owned);
            sub.body = body.map(str::to_owned);
            sub.url = url.map(str::to_owned);
            sub.attachment_ids = attachment.map(|id| id.to_string());
            sub.submitted_at = Some(submitted_at);
            sub.grader_id = graded.then_some(grader);
            opts.loaded_version_leading = Some(&[]);
            save(&before, &mut sub, &opts).await?;
            dispatch_instructor_notice(&course, &asg, &before, &sub, None, now);
        }
        BasicOutcome::Commit {
            url,
            grade,
            submitted_at,
            graded_at,
            prioritize_non_tool,
            review,
        } => {
            if grading_period_is_closed(pool, sub.grading_period_id, now).await? {
                return Ok(sub.id);
            }
            let versions = history(pool, sub.id).await?;
            let (grade, score) = compute_grade_and_score(
                Some(grade),
                None,
                asg.points_possible,
                asg.grading_type_str(),
                &gs,
                false,
            );
            let new_attempt = sub.url.as_deref() != Some(url);
            let review_done = !review && sub.workflow_state == "pending_review";
            if !new_attempt
                && !review_done
                && grade == sub.grade
                && (score == sub.score
                    || score
                        .zip(sub.score)
                        .is_some_and(|(a, b)| (a - b).abs() < 0.000001))
                && versions.iter().any(|(_, v, _)| v.url.as_deref() == Some(url))
            {
                return Ok(sub.id);
            }
            if versions.is_empty() {
                opts.loaded_version_leading = Some(&["workflow_state", "grade"]);
                opts.versioning = Versioning::Explicit;
                save(&before, &mut sub, &opts).await?;
                before = sub.clone();
            }
            if new_attempt {
                sub.submission_type = Some("basic_lti_launch".into());
                sub.submitted_at = Some(submitted_at);
                sub.graded_at = Some(graded_at);
                sub.grade_matches_current_submission = Some(false);
                sub.workflow_state = "submitted".into();
                opts.versioning = Versioning::Disabled;
                save(&before, &mut sub, &opts).await?;
                dispatch_instructor_notice(&course, &asg, &before, &sub, None, now);
                opts.already_sent_to_stream =
                    crate::submission_callbacks::sends_to_stream(&sub, now);
                before = sub.clone();
                opts.versioning = Versioning::Explicit;
                if !versions.is_empty() {
                    opts.loaded_version_leading = Some(&[
                        "submission_type",
                        "submitted_at",
                        "graded_at",
                        "grade_matches_current_submission",
                        "workflow_state",
                        "url",
                        "grade",
                    ]);
                }
            } else {
                opts.versioning = Versioning::Save;
                opts.loaded_version_leading = Some(&[
                    "grade",
                    "score",
                    "graded_at",
                    "grade_matches_current_submission",
                    "grader_id",
                    "workflow_state",
                    "url",
                ]);
            }
            if !(prioritize_non_tool && sub.grader_id.is_some_and(|id| id > 0)) {
                sub.grade = grade;
                sub.score = score;
                sub.graded_at = Some(graded_at);
                sub.grade_matches_current_submission = Some(true);
                sub.grader_id = Some(grader);
                if !post_manually && sub.posted_at.is_none() {
                    sub.posted_at = sub.submitted_at;
                }
                if review {
                    sub.workflow_state = "pending_review".into();
                } else if review_done {
                    sub.workflow_state = "submitted".into();
                }
            }
            sub.url = Some(url.into());
            save(&before, &mut sub, &opts).await?;
        }
        BasicOutcome::Reopen { url } => {
            let versions = history(pool, sub.id).await?;
            let mut target = false;
            let mut prior = None;
            for (n, v, anonymous) in &versions {
                if *n == 1 && v.submitted_at.is_none() {
                    prior = Some((v, *anonymous));
                }
                if v.score.is_some() && v.url.as_deref().is_some_and(|u| !u.trim().is_empty()) {
                    if v.url.as_deref() == Some(url) {
                        target = true;
                    } else {
                        prior = Some((v, *anonymous));
                    }
                }
            }
            if !target {
                return Ok(sub.id);
            }
            opts.loaded_version_leading = Some(&[
                "score",
                "graded_at",
                "grade_matches_current_submission",
                "grader_id",
                "submission_type",
                "workflow_state",
                "url",
                "grade",
            ]);
            if sub.url.as_deref() != Some(url) {
                opts.versioning = Versioning::Explicit;
                sub.url = Some(url.into());
            }
            sub.score = None;
            sub.graded_at = sub.submitted_at;
            sub.grade_matches_current_submission = Some(false);
            sub.grader_id = Some(grader);
            sub.submission_type = None;
            save(&before, &mut sub, &opts).await?;
            // All three saves share Rails' @already_sent_to_stream. The masking
            // version is the one sent before revert_to_version changes the row.
            opts.already_sent_to_stream = crate::submission_callbacks::sends_to_stream(&sub, now);
            if let Some((v, anonymous)) = prior {
                before = sub.clone();
                opts.versioning = Versioning::Explicit;
                save(&before, &mut sub, &opts).await?;
                opts.graded_anonymously_set = true;
                sub.graded_anonymously = anonymous;
                sub.score = v.score;
                sub.grader_id = v.grader_id;
                sub.graded_at = v.graded_at.map(Into::into);
                sub.submitted_at = v.submitted_at.map(Into::into);
                sub.url.clone_from(&v.url);
                sub.body.clone_from(&v.body);
                sub.submission_type.clone_from(&v.submission_type);
                sub.workflow_state.clone_from(&v.workflow_state);
                sub.grade_matches_current_submission = v.grade_matches_current_submission;
                sub.posted_at = v.posted_at.map(Into::into);
                sub.attempt = v.attempt;
                sub.excused = Some(v.excused.unwrap_or(false));
                sub.points_deducted = v.points_deducted;
                sub.late_policy_status.clone_from(&v.late_policy_status);
                sub.seconds_late_override = v.seconds_late_override;
                sub.custom_grade_status_id = v.custom_grade_status_id;
                sub.sticker.clone_from(&v.sticker);
                opts.versioning = Versioning::Save;
                save(&before, &mut sub, &opts).await?;
                if before.posted_at.is_some() && sub.posted_at.is_none() {
                    crate::assignments_store::hide_submission_stream_items(
                        pool, course.id, &[sub.id], &[sub.user_id], now,
                    ).await?;
                    grade_calculator::recompute_final_score(
                        pool, &[sub.user_id], course.id, now, RecomputeOptions::default(),
                    ).await?;
                    update_muted_status(pool, assignment, course.id, now).await?;
                }
            }
        }
    }
    Ok(sub.id)
}
