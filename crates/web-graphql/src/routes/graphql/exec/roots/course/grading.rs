//! Projections for grading objects reached through a visible Course list.
//! The parent connection has already applied row visibility and pagination.
use super::*;
mod attempts;

mod assignment_fields;
use crate::routes::graphql::ops_w31_assignments as teacher;
use crate::routes::graphql::{ops_grading as grades, ops_reads};
use canvas_db::graphql_w31_assignments as teacher_db;
use canvas_db::{graphql_grading as rows, graphql_reads as reads, serializer_assignment_rows as assignments};
use helpers::{iso8601, opt_iso8601};

mod peer_review;

fn reference(f: &Sel) -> bool {
    f.sub
        && f.args.is_empty()
        && f.children
            .iter()
            .all(|c| plain(c) && matches!(c.name.as_str(), "id" | "_id" | "__typename" | "name"))
}

fn nested(kind: &str, name: &str) -> Option<&'static str> {
    Some(match (kind, name) {
        ("Assignment" | "PeerReviewSubAssignment" | "Quiz", "submissionsConnection") => "Submission",
        ("AssignmentGroup", "assignmentsConnection") => "Assignment",
        ("Submission", "submissionHistoriesConnection") => "SubmissionHistory",
        ("Submission", "submissionQuizHistoriesConnection") => "QuizSubmission",
        ("Submission", "auditEventsConnection") => "AuditEvent",
        ("Submission", "ltiAssetReportsConnection") => "LtiAssetReport",
        ("Submission" | "SubmissionHistory", "commentsConnection") => "SubmissionComment",
        ("Submission" | "SubmissionHistory", "rubricAssessmentsConnection") => "RubricAssessment",
        ("Submission", "provisionalGradesConnection") => "ProvisionalGrade",
        _ => return None,
    })
}

pub(in super::super) fn supported(kind: &str, f: &Sel) -> bool {
    let name = f.name.as_str();
    if kind == "SubmissionHistory" {
        return name == "rootId" || supported("Submission", f);
    }
    if matches!(kind, "AuditEvent" | "QuizSubmission" | "LtiAssetReport") {
        return f.args.is_empty();
    }
    if kind == "PeerReviewSubAssignment" {
        return objects::supported(kind, f) || supported("Assignment", f);
    }
    if kind == "AllocationRule" {
        return peer_review::rule_supported(f);
    }
    if let Some(child) = nested(kind, name) {
        let mut page = f.clone();
        page.args.retain(|(key, _)| {
            !matches!(
                (child, key.as_str()),
                ("SubmissionHistory", "filter" | "orderBy") | ("LtiAssetReport", "latest")
            )
        });
        return page.args.iter().all(|(k, _)| PAGING.contains(&k.as_str())) && connection_supported(child, &page);
    }
    if kind == "Assignment" && assignment_fields::supported(f) {
        return true;
    }
    if kind == "AssignmentGroup" && name == "gradesConnection" {
        let grade = |f: &Sel| {
            f.children.iter().all(|c| {
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "__typename" | "currentScore" | "finalScore" | "overrideScore"
                    )
            })
        };
        return f.args.iter().all(|(k, _)| PAGING.contains(&k.as_str()))
            && f.children.iter().all(|c| match c.name.as_str() {
                "nodes" => grade(c),
                "edges" => c
                    .children
                    .iter()
                    .all(|e| plain(e) || e.name == "node" && grade(e)),
                "__typename" | "pageInfo" => true,
                _ => false,
            });
    }
    if connection_type(kind, name).is_some() {
        return f.sub && f.args.iter().all(|(k, _)| PAGING.contains(&k.as_str())) && typename_only(f);
    }
    if kind == "Assignment" && name == "assessmentRequestsForUser" {
        return f.sub && typename_only(f) && matches!(f.args.as_slice(), [(k, _)] if k=="userId");
    }
    if kind == "Assignment" && name == "assessmentRequestsForCurrentUser" && f.sub && f.args.is_empty() {
        return true;
    }
    if !f.args.is_empty() {
        return false;
    }
    if kind == "Assignment" && objects::supported(kind, f) {
        return true;
    }
    if f.sub {
        return match (kind, name) {
            ("Assignment" | "Quiz", "assignedToDates") => f.children.iter().all(|c| {
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "id" | "__typename" | "dueAt" | "lockAt" | "unlockAt" | "base"
                    )
            }),
            ("SubmissionComment", "assignment" | "course") | ("RubricAssessment", "user") => reference(f),
            ("Quiz", "modules") => reference(f),
            ("RubricAssessment", "assessor") => reference(f),
            ("RubricAssessment", "rubricAssociation") => f.children.iter().all(|c| {
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "_id" | "__typename" | "hidePoints" | "hideScoreTotal" | "useForGrading"
                    )
            }),
            ("RubricAssessment", "assessmentRatings") => f.children.iter().all(|c| {
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "_id"
                            | "__typename"
                            | "comments"
                            | "description"
                            | "points"
                            | "artifactAttempt"
                            | "rubricAssessmentId"
                    )
            }),
            ("SubmissionComment", "attachments") => f
                .children
                .iter()
                .all(|c| plain(c) && matches!(c.name.as_str(), "id" | "_id" | "displayName" | "__typename")),
            ("SubmissionComment", "mediaObject") => f
                .children
                .iter()
                .all(|c| plain(c) && matches!(c.name.as_str(), "id" | "_id" | "title" | "mediaType" | "__typename")),
            ("Assignment", "checkpoints") => typename_only(f),
            ("Submission", "attachment" | "attachments" | "mediaObject") => f
                .children
                .iter()
                .all(|c| plain(c) && matches!(c.name.as_str(), "id" | "_id" | "__typename")),
            (
                "Assignment",
                "discussion"
                | "quiz"
                | "groupSet"
                | "parentAssignment"
                | "gradingStandard"
                | "postPolicy"
                | "rubric"
                | "modules"
                | "moduleItems"
                | "scheduledPost",
            ) => f
                .children
                .iter()
                .all(|c| plain(c) && matches!(c.name.as_str(), "__typename" | "id" | "_id")),
            (
                "Assignment",
                "autoGradeAssignmentIssues"
                | "autoGradeEligibility"
                | "rubricAssociation"
                | "lockInfo"
                | "anonymousStudentIdentities"
                | "scoreStatistic",
            ) => typename_only(f),
            (
                "Submission",
                "submissionDraft" | "turnitinData" | "vericiteData" | "aiGradeResult" | "subAssignmentSubmissions",
            ) => true,
            ("Submission", "assignedAssessments") => typename_only(f),
            ("Submission", "autoGradeEligibility" | "autoGradeSubmissionIssues") => true,

            ("Rubric", "rubricAssociationForContext") => f.children.iter().all(|c| {
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "__typename"
                            | "associationId"
                            | "associationType"
                            | "hidePoints"
                            | "hideScoreTotal"
                            | "hideOutcomeResults"
                            | "useForGrading"
                    )
            }),
            ("Assignment", "assignmentGroup")
            | ("Submission", "user")
            | ("PostPolicy", "course")
            | ("SubmissionComment", "author") => reference(f),
            ("Submission" | "PostPolicy", "assignment") => f.children.iter().all(|c| node_supported("Assignment", c)),
            ("Assignment", "peerReviewSubAssignment") => f.children.iter().all(|c| node_supported("PeerReviewSubAssignment", c)),
            ("Assignment", "allocationRules") => f.children.iter().all(peer_review::allocation_supported),
            ("Assignment", "peerReviews") => f.children.iter().all(|c| {
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "__typename"
                            | "enabled"
                            | "anonymousReviews"
                            | "automaticReviews"
                            | "count"
                            | "dueAt"
                            | "intraReviews"
                            | "submissionRequired"
                            | "acrossSections"
                            | "pointsPossible"
                    )
            }),
            ("Assignment", "moderatedGrading") => f.children.iter().all(|c| {
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "__typename"
                            | "enabled"
                            | "graderCount"
                            | "graderCommentsVisibleToGraders"
                            | "graderNamesVisibleToFinalGrader"
                            | "gradersAnonymousToGraders"
                    )
            }),
            ("Rubric", "criteria") => f.children.iter().all(|c| {
                if c.name == "outcome" {
                    return c.args.is_empty()
                        && c.children.iter().all(|k| {
                            plain(k)
                                && matches!(
                                    k.name.as_str(),
                                    "__typename" | "id" | "_id" | "title" | "displayName"
                                )
                        });
                }
                if c.name == "ratings" {
                    return c.args.is_empty()
                        && c.children.iter().all(|k| {
                            plain(k)
                                && matches!(
                                    k.name.as_str(),
                                    "__typename"
                                        | "_id"
                                        | "description"
                                        | "longDescription"
                                        | "points"
                                        | "rubricId"
                                )
                        });
                }
                plain(c)
                    && matches!(
                        c.name.as_str(),
                        "__typename"
                            | "_id"
                            | "description"
                            | "points"
                            | "longDescription"
                            | "criterionUseRange"
                            | "learningOutcomeId"
                            | "ignoreForScoring"
                            | "masteryPoints"
                    )
            }),
            _ => false,
        };
    }
    match kind {
        "PostPolicy" => name == "postManually",
        "Rubric" if matches!(name, "title" | "pointsPossible") => true,
        "GradingPeriod" if name == "title" => true,
        "Quiz" if matches!(name, "title" | "published" | "pointsPossible") => true,
        "Assignment" => matches!(
            name,
            "title"
                | "type"
                | "graded"
                | "muted"
                | "canUnpublish"
                | "gradedSubmissionsExist"
                | "hasMultipleDueDates"
                | "inClosedGradingPeriod"
                | "hasRubric"
                | "isNewQuiz"
                | "description"
                | "originalityReportVisibility"
                | "totalSubmissions"
                | "totalGradedSubmissions"
                | "needsGradingCount"
                | "submissionsDownloads"
                | "anonymizeStudents"
                | "gradingRole"
                | "allowProvisionalGrading"
                | "provisionalGradingLocked"
                | "rubricUpdateUrl"
                | "sisId"
                | "autoGradeAssignmentErrors"
                | "canDuplicate"
                | "supportsGradeByQuestion"
                | "gradeByQuestionEnabled"
                | "visibleToEveryone"
                | "assignmentVisibility"
                | "dueDateRequired"
                | "hasPlagiarismTool"
                | "isLockedByMasterCourse"
                | "newQuizzesAnonymousParticipants"
                | "restrictQuantitativeData"
                | "timeZoneEdited"
                | "canManageAssignTo"
                | "gradingPeriodId"
                | "assignmentType"
                | "gradingType"
                | "submissionTypes"
                | "dueAt"
                | "lockAt"
                | "unlockAt"
                | "postToSis"
                | "gradeGroupStudentsIndividually"
                | "groupCategoryId"
                | "omitFromFinalGrade"
                | "suppressAssignment"
                | "anonymousInstructorAnnotations"
                | "anonymousGrading"
                | "onlyVisibleToOverrides"
                | "importantDates"
                | "allowedAttempts"
                | "allowedExtensions"
                | "gradingStandardId"
                | "gradesPublishedAt"
                | "gradesPublished"
                | "hasSubAssignments"
                | "hasGroupCategory"
                | "gradeAsGroup"
                | "expectsSubmission"
                | "expectsExternalSubmission"
                | "nonDigitalSubmission"
                | "allowGoogleDocsSubmission"
                | "moderatedGradingEnabled"
                | "postManually"
        ),
        "Submission" => matches!(
            name,
            "late"
                | "missing"
                | "secondsLate"
                | "readState"
                | "status"
                | "statusTag"
                | "hasPostableComments"
                | "hasUnreadRubricAssessment"
                | "lastCommentedByUserAt"
                | "hasProvisionalGradeByCurrentUser"
                | "hasOriginalityReport"
                | "originalityData"
                | "submissionCommentDownloadUrl"
                | "autoGradeSubmissionErrors"
                | "hasSubAssignmentSubmissions"
                | "subAssignmentTag"
                | "previewUrl"
                | "externalToolUrl"
                | "userId"
                | "assignmentId"
                | "attempt"
                | "state"
                | "grade"
                | "score"
                | "enteredGrade"
                | "enteredScore"
                | "gradeHidden"
                | "posted"
                | "postedAt"
                | "submittedAt"
                | "gradedAt"
                | "cachedDueDate"
                | "excused"
                | "gradeMatchesCurrentSubmission"
                | "gradedAnonymously"
                | "hideGradeFromStudent"
                | "submissionStatus"
                | "gradingStatus"
                | "latePolicyStatus"
                | "submissionType"
                | "customGradeStatusId"
                | "extraAttempts"
                | "createdAt"
                | "updatedAt"
                | "groupId"
                | "proxySubmitterId"
                | "gradingPeriodId"
                | "wordCount"
                | "studentEnteredScore"
                | "redoRequest"
                | "anonymousId"
                | "body"
                | "deductedPoints"
                | "sticker"
                | "customGradeStatus"
                | "proxySubmitter"
                | "url"
                | "resourceLinkLookupUuid"
                | "feedbackForCurrentAttempt"
                | "unreadCommentCount"
                | "autoGradeResultPresent"
        ),
        "Quiz" => matches!(
            name,
            "type"
                | "quizType"
                | "anonymousSubmissions"
                | "createdAt"
                | "updatedAt"
                | "graded"
                | "canUnpublish"
                | "canDuplicate"
                | "canManageAssignTo"
                | "isLockedByMasterCourse"
        ),
        "GradingPeriod" => matches!(
            name,
            "startDate"
                | "endDate"
                | "closeDate"
                | "weight"
                | "displayTotals"
                | "isLast"
                | "isClosed"
                | "createdAt"
                | "updatedAt"
        ),
        "Rubric" => matches!(
            name,
            "criteriaCount"
                | "workflowState"
                | "hidePoints"
                | "hideScoreTotal"
                | "unassessed"
                | "canUpdateRubric"
                | "freeFormCriterionComments"
                | "buttonDisplay"
                | "ratingOrder"
                | "hasRubricAssociations"
        ),
        "SubmissionComment" => matches!(
            name,
            "comment"
                | "updatedAt"
                | "authorVisibleName"
                | "canReply"
                | "createdAt"
                | "draft"
                | "attempt"
                | "submissionId"
                | "mediaCommentId"
                | "htmlComment"
                | "read"
                | "publishable"
                | "provisional"
        ),
        "RubricAssessment" => matches!(
            name,
            "score" | "artifactAttempt" | "assessmentType" | "isCurrentUser" | "updatedAt"
        ),
        "ProvisionalGrade" => matches!(name, "grade" | "score" | "final" | "selected" | "scorerAnonymousId"),
        _ => false,
    }
}

pub(in super::super) async fn rubric_connection(
    req: &GqlRequest,
    op: &Op,
    course: Option<&CourseRow>,
    account: i64,
    root: i64,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (kind, id, path) = match course {
        Some(row) => ("Course", row.id, "course"),
        None => ("Account", account, "account"),
    };
    let rows = canvas_db::graphql_inbox_outcomes::bookmarked_rubrics_for_context(pool, kind, id, None)
        .await
        .map_err(db_err)?;
    let items = if field.children.iter().any(rich_rubric) {
        let (nodes, mut errs) = crate::routes::graphql::ops_inbox_outcomes::rubric_nodes(
            req,
            &rows,
            course.is_some(),
            id,
            account,
            root,
            course.and_then(|c| c.settings.as_deref()),
            path,
            true,
            true,
        )
        .await?;
        errors.append(&mut errs);
        rows.iter().map(|r| r.id).zip(nodes).collect()
    } else {
        rows.into_iter()
            .map(|r| (r.id, json!({"title": r.title, "pointsPossible": r.points_possible})))
            .collect()
    };
    connection(req, op, "Rubric", items, field).await
}

fn rich_rubric(f: &Sel) -> bool {
    supported("Rubric", f) || f.children.iter().any(rich_rubric)
}

fn named(kind: &str, id: i64, name: Option<String>) -> Value {
    json!({"__typename":kind,"id":helpers::encode_relay_id(kind,id),"_id":id.to_string(),"name":name})
}

async fn assignment(req: &GqlRequest, id: i64, sel: &Sel) -> Result<Value, Fallback> {
    assignment_fields(req, "Assignment", id, sel).await
}

async fn assignment_fields(req: &GqlRequest, kind: &str, id: i64, sel: &Sel) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let mut attrs = objects::attributes(req, kind, id, sel).await?;
    if sel
        .children
        .iter()
        .all(|c| matches!(c.name.as_str(), "id" | "_id" | "__typename") || objects::supported("Assignment", c))
    {
        return Ok(attrs);
    }
    let Some(a) = assignments::assignments(pool, &[id]).await.map_err(db_err)?.pop() else {
        return Ok(Value::Null);
    };
    let types = a.submission_types.as_deref();
    let selected = |names: &[&str]| sel.children.iter().any(|f| names.contains(&f.name.as_str()));
    if selected(&["description", "lockInfo", "originalityReportVisibility", "groupSet"]) {
        let row = reads::student_assignment(pool, id)
            .await
            .map_err(db_err)?
            .ok_or_else(|| unported(sel))?;
        // LockInfoType#lockable_module calls object.module on a Hash.
        if sel.children.iter().any(|f| f.name == "lockInfo" && f.children.iter().any(|c| c.name == "module")) {
            return Err(Fallback::raised("NoMethodError", "undefined method 'module' for an instance of Hash".into()));
        }
        let (_, admin) = ops_reads::assignment_can_read(req, &row).await?;
        let mut pending = None;
        let fields = Box::pin(ops_reads::resolve_student_assignment_node(
            req,
            &row,
            admin,
            &mut pending,
        ))
        .await?;
        if pending.is_some() {
            return Err(unported(sel));
        }
        for k in ["description", "lockInfo", "originalityReportVisibility", "groupSet"] {
            attrs[k] = fields[k].clone();
        }
        if attrs["lockInfo"]["isLocked"] == true {
            let info = &mut attrs["lockInfo"];
            info["lockedObject"] = named("Assignment", id, a.title.clone());
            if row.unlock_at.is_some_and(|at| at > req.call.ctx.clock.now_naive()) {
                info["unlockAt"] = opt_iso8601(row.unlock_at);
            } else if row.lock_at.is_some_and(|at| at < req.call.ctx.clock.now_naive()) {
                info["lockAt"] = opt_iso8601(row.lock_at);
                info["canView"] = json!(true);
            }
        }
    }
    if selected(&[
        "totalSubmissions",
        "totalGradedSubmissions",
        "needsGradingCount",
        "modules",
        "moduleItems",
        "submissionsDownloads",
        "anonymizeStudents",
    ]) {
        let row = reads::student_assignment(pool, id)
            .await
            .map_err(db_err)?
            .ok_or_else(|| unported(sel))?;
        let fields = Box::pin(teacher::teacher_fields(req, &row, json!({}))).await?;
        for k in [
            "totalSubmissions",
            "totalGradedSubmissions",
            "needsGradingCount",
            "modules",
            "moduleItems",
            "submissionsDownloads",
            "anonymizeStudents",
        ] {
            attrs[k] = fields[k].clone();
        }
    }
    for c in &sel.children {
        attrs[&c.name] = match c.name.as_str() {
            "assignmentVisibility"
            | "dueDateRequired"
            | "hasPlagiarismTool"
            | "isLockedByMasterCourse"
            | "newQuizzesAnonymousParticipants"
            | "restrictQuantitativeData"
            | "timeZoneEdited"
            | "assignedToDates"
            | "assessmentRequestsForUser"
            | "canManageAssignTo"
            | "scheduledPost"
            | "peerReviewSubAssignment"
            | "anonymousStudentIdentities"
            | "allocationRules"
            | "scoreStatistic" => Box::pin(assignment_details(req, &a, c)).await?,
            name if connection_type("Assignment", name).is_some() => Box::pin(assignment_details(req, &a, c)).await?,
            "assessmentRequestsForCurrentUser" => {
                let Some(user) = req.viewer_id() else {
                    return Err(Fallback::nil_method("assigned_submission_assessments"));
                };
                let requests = rows::assessment_requests_for_assessor_and_assignment(pool, id, a.context_id, user)
                    .await
                    .map_err(db_err)?;
                if !requests.is_empty()
                    && c.children
                        .iter()
                        .any(|f| !matches!(f.name.as_str(), "__typename" | "id" | "_id" | "workflowState"))
                {
                    return Err(unported(c));
                }
                Value::Array(requests.into_iter().map(|r|json!({"__typename":"AssessmentRequest","id":helpers::encode_relay_id("AssessmentRequest",r.id),"_id":r.id.to_string(),"workflowState":r.workflow_state})).collect())
            }
            "title" => json!(a.title),
            "type" => json!(a.kind),
            "graded" => json!(a.grading_type.as_deref() != Some("not_graded")),
            "muted" => json!(a.muted),
            "gradedSubmissionsExist" => json!(
                !canvas_db::graphql_w31_gradebook::graded_submissions_exist(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .is_empty()
            ),
            "hasMultipleDueDates" => json!(rows::submission_dates_differ(pool, id).await.map_err(db_err)?),
            "canUnpublish" => json!(
                !reads::assignment_submission_meta(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .first()
                    .is_some_and(|(_, _, has)| *has)
            ),
            "inClosedGradingPeriod" => json!(
                !assignments::assignments_in_closed_grading_period(
                    pool,
                    a.context_id,
                    &[id],
                    req.call.ctx.clock.now_naive()
                )
                .await
                .map_err(db_err)?
                .is_empty()
            ),
            "gradingPeriodId" => {
                let meta = reads::assignment_submission_meta(pool, &[id]).await.map_err(db_err)?;
                json!(
                    meta.first()
                        .and_then(|(_, ids, _)| ids
                            .first()
                            .copied()
                            .flatten()
                            .filter(|i| ids.iter().all(|x| *x == Some(*i))))
                        .map(|i| i.to_string())
                )
            }
            "hasRubric" | "rubric" | "rubricAssociation" | "rubricUpdateUrl" => {
                let row = rows::find_active_rubric_for_assignment(pool, id)
                    .await
                    .map_err(db_err)?;
                match (c.name.as_str(), row) {
                    ("hasRubric", r) => json!(r.is_some()),
                    ("rubric", Some(r)) => named("Rubric", r.rubric_id, r.rubric_title),
                    ("rubricAssociation", Some(r)) => assignment_fields::rubric(req, &a, &r, c).await?,
                    ("rubricUpdateUrl", Some(r)) => json!(format!(
                        "/courses/{}/rubric_associations/{}/assessments",
                        a.context_id, r.association_id
                    )),
                    _ => Value::Null,
                }
            }
            "isNewQuiz" | "supportsGradeByQuestion" | "gradeByQuestionEnabled" | "canDuplicate" => {
                let new = canvas_db::graphql_rows::assignment_new_quiz_flags(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .first()
                    .is_some_and(|q| q.quiz_lti);
                let classic = teacher_db::teacher_assignment(pool, id)
                    .await
                    .map_err(db_err)?
                    .is_some_and(|t| t.quiz_id.is_some());
                match c.name.as_str() {
                    "isNewQuiz" => json!(new),
                    "canDuplicate" => json!(!classic && (types != Some("external_tool") || new)),
                    _ => {
                        let supported = classic
                            || (new
                                && feature(req, None, None, "new_quizzes_grade_by_question_in_speedgrader").await?);
                        json!(
                            supported
                                && (c.name == "supportsGradeByQuestion" || attempts::grade_by_question(req).await?)
                        )
                    }
                }
            }
            "quiz" | "discussion" => {
                let t = teacher_db::teacher_assignment(pool, id)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| unported(c))?;
                if c.name == "quiz" {
                    t.quiz_id.map(|i| named("Quiz", i, None))
                } else {
                    t.topic_id.map(|i| named("Discussion", i, None))
                }
                .unwrap_or(Value::Null)
            }
            "postPolicy"
                if !ops_reads::course_rights_pair(req, a.context_id, "manage_grades", "read")
                    .await?
                    .0 =>
            {
                Value::Null
            }
            "postPolicy" => rows::assignment_policy_id(pool, id)
                .await
                .map_err(db_err)?
                .map(|i| named("PostPolicy", i, None))
                .unwrap_or(Value::Null),
            "parentAssignment" if kind == "PeerReviewSubAssignment" => continue,
            "parentAssignment" => a
                .parent_assignment_id
                .map(|i| named("Assignment", i, None))
                .unwrap_or(Value::Null),
            "gradingStandard" => a
                .grading_standard_id
                .map(|i| named("GradingStandard", i, None))
                .unwrap_or(Value::Null),
            "visibleToEveryone" => json!(!a.only_visible_to_overrides),
            "sisId" => {
                let (read, manage) = ops_reads::course_rights_pair(req, a.context_id, "read_sis", "manage_sis").await?;
                json!(if read || manage { a.sis_source_id.as_ref() } else { None })
            }
            "gradingRole" | "allowProvisionalGrading" | "provisionalGradingLocked" => {
                if a.moderated_grading && a.grades_published_at.is_none() {
                    return Err(unported(c));
                }
                let (manage, view) =
                    ops_reads::course_rights_pair(req, a.context_id, "manage_grades", "view_all_grades").await?;
                match c.name.as_str() {
                    "gradingRole" => json!((manage || view).then_some("grader")),
                    "allowProvisionalGrading" => json!("not_applicable"),
                    _ => json!(false),
                }
            }
            "autoGradeAssignmentErrors" | "autoGradeAssignmentIssues" | "autoGradeEligibility" => {
                auto_grade(req, a.context_id, c).await?
            }
            "assignmentType" => json!(match a.kind.as_str() {
                "SubAssignment" => "SUB_ASSIGNMENT",
                "PeerReviewSubAssignment" => "PEER_REVIEW_SUB_ASSIGNMENT",
                _ => "ASSIGNMENT",
            }),
            "gradingType" => json!(a.grading_type),
            "submissionTypes" => Value::Array(grades::filter_submission_types(types)),
            "dueAt" => opt_iso8601(a.due_at),
            "lockAt" => opt_iso8601(a.lock_at),
            "unlockAt" => opt_iso8601(a.unlock_at),
            "postToSis" => json!(a.post_to_sis),
            "gradeGroupStudentsIndividually" => json!(a.grade_group_students_individually),
            "groupCategoryId" => json!(a.group_category_id),
            "omitFromFinalGrade" => json!(a.omit_from_final_grade),
            "suppressAssignment" => json!(a.suppress_assignment),
            "anonymousInstructorAnnotations" => json!(a.anonymous_instructor_annotations),
            "anonymousGrading" => json!(a.anonymous_grading),
            "onlyVisibleToOverrides" => json!(a.only_visible_to_overrides),
            "importantDates" => json!(a.important_dates),
            "allowedAttempts" => json!(a.allowed_attempts.filter(|n| *n > 0)),
            "allowedExtensions" => ops_reads::allowed_extensions(a.allowed_extensions.as_deref())?,
            "gradingStandardId" => json!(a.grading_standard_id.map(|id| id.to_string())),
            "gradesPublishedAt" => opt_iso8601(a.grades_published_at),
            "gradesPublished" => json!(!a.moderated_grading || a.grades_published_at.is_some()),
            "hasSubAssignments" => json!(a.has_sub_assignments),
            "hasGroupCategory" => json!(a.group_category_id.is_some()),
            "gradeAsGroup" => {
                json!(a.group_category_id.is_some() && !a.grade_group_students_individually)
            }
            "expectsSubmission" => json!(grades::expects_submission(types)),
            "expectsExternalSubmission" => {
                json!(matches!(types, Some("on_paper" | "external_tool")))
            }
            "nonDigitalSubmission" => json!(grades::non_digital_submission(types)),
            "allowGoogleDocsSubmission" => {
                json!(types.is_some_and(|s| s.contains("online_upload")))
            }
            "moderatedGradingEnabled" => json!(a.moderated_grading),
            "postManually" => {
                let policies = rows::course_post_policies(pool, a.context_id, &[id])
                    .await
                    .map_err(db_err)?;
                json!(
                    policies
                        .iter()
                        .max_by_key(|p| p.assignment_id)
                        .is_some_and(|p| p.post_manually)
                )
            }
            "assignmentGroup" => match a.assignment_group_id {
                Some(g) => assignments::assignment_groups(pool, &[g])
                    .await
                    .map_err(db_err)?
                    .pop()
                    .map(|r| named("AssignmentGroup", g, r.name))
                    .unwrap_or(Value::Null),
                None => Value::Null,
            },
            "peerReviews" => {
                peer_review::settings(req, &a, c).await?
            }
            "moderatedGrading" => {
                let grader = if let Some(user) = a.final_grader_id {
                    canvas_db::speedgrader_rows::moderation_graders_for_assignment(pool, id).await.map_err(db_err)?
                        .into_iter().find(|g| g.user_id == user)
                } else { None };
                json!({"__typename":"ModeratedGrading","enabled":a.moderated_grading,
                "finalGrader":a.final_grader_id.map(|id| named("User", id, grader.as_ref().and_then(|g| g.user_name.clone()))),
                "finalGraderAnonymousId":grader.map(|g|g.anonymous_id),"graderCount":a.grader_count,
                "graderCommentsVisibleToGraders":a.grader_comments_visible_to_graders,"graderNamesVisibleToFinalGrader":a.grader_names_visible_to_final_grader,
                "gradersAnonymousToGraders":a.graders_anonymous_to_graders})
            }
            _ => continue,
        };
    }
    if selected(&["dueAt", "lockAt", "unlockAt"]) && !rows::assignments_with_active_overrides(pool, &[id]).await.map_err(db_err)?.is_empty() {
        teacher::apply_dates(req, a.context_id, id, &mut attrs).await?;
    }
    Ok(attrs)
}

async fn submission(req: &GqlRequest, id: i64, sel: &Sel) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let s = reads::student_submission(pool, id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(sel))?;
    let a = reads::student_assignment(pool, s.assignment_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(sel))?;
    let (_, read_grade) = ops_reads::submission_rights(req, a.context_id, a.id, &s).await?;
    submission_attributes(req, sel, &a, &s, read_grade).await
}

async fn submission_attributes(
    req: &GqlRequest,
    sel: &Sel,
    a: &reads::StudentAsgRow,
    s: &reads::StudentSubRow,
    read_grade: bool,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let id = s.id;
    let mut attrs = Box::pin(ops_reads::submission_fields(req, a, s, read_grade, true)).await?;
    let extra = rows::submission_node(pool, id).await.map_err(db_err)?;
    let hide_user = if s.user_id != req.user_id
        && sel
            .children
            .iter()
            .any(|f| matches!(f.name.as_str(), "user" | "userId"))
        && feature(req, None, None, "graphql_honor_anonymous_grading").await?
    {
        let t = teacher_db::teacher_assignment(pool, a.id)
            .await
            .map_err(db_err)?
            .ok_or_else(|| unported(sel))?;
        let assignment = assignments::assignments(pool, &[a.id])
            .await
            .map_err(db_err)?
            .pop()
            .ok_or_else(|| unported(sel))?;
        teacher::anonymize_students(pool, &t).await?
            || teacher::new_quizzes_anonymous_participants(t.settings.as_deref())
            || (assignment.anonymous_peer_reviews
                && !ops_reads::course_rights_pair(req, a.context_id, "view_all_grades", "read")
                    .await?
                    .0)
    } else {
        false
    };
    for c in &sel.children {
        attrs[&c.name] = match c.name.as_str() {
            "rootId" => json!(id.to_string()),
            "enrollmentsConnection" => {
                let course = Course::load(req, a.context_id).await?.ok_or_else(|| unported(c))?;
                if !course.any(req, ROSTER).await? {
                    return Err(Fallback::raised("LocalJumpError", "unexpected return".into()));
                }
                json!({"__typename":"EnrollmentConnection"})
            }
            "hasUnreadRubricAssessment" => json!(
                !reads::unread_rubric_submission_ids(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .is_empty()
            ),
            "lastCommentedByUserAt" => opt_iso8601(rows::last_comment_by(pool, id, req.user_id).await.map_err(db_err)?),
            "hasProvisionalGradeByCurrentUser" => json!(
                rows::provisional_score_by(pool, id, req.user_id)
                    .await
                    .map_err(db_err)?
            ),
            "aiGradeResult" => {
                let (manage, view) =
                    ops_reads::course_rights_pair(req, a.context_id, "manage_grades", "view_all_grades").await?;
                if manage || view {
                    attempts::ai_result(req, id, s.attempt).await?
                } else {
                    Value::Null
                }
            }
            "vericiteData"
                if s.turnitin_data.is_some()
                    && assignments::assignments(pool, &[a.id])
                        .await
                        .map_err(db_err)?
                        .first()
                        .is_some_and(|a| a.vericite_enabled) =>
            {
                attempts::vericite(req, a, s).await?
            }
            "submissionCommentDownloadUrl" => json!(format!("/submissions/{id}/comments.pdf")),
            "autoGradeSubmissionErrors" | "autoGradeSubmissionIssues" | "autoGradeEligibility" => {
                if ops_reads::flag_on_course(req, a.context_id, "project_lhotse").await? {
                    let messages = super::super::preferences::auto_grade::submission_issues(req, id).await?;
                    match c.name.as_str() {
                        "autoGradeSubmissionErrors" => json!(messages),
                        "autoGradeSubmissionIssues" => messages
                            .first()
                            .map(|m| json!({"__typename":"EligibilityIssue","level":"error","message":m}))
                            .unwrap_or_default(),
                        _ => {
                            json!({"__typename":"AutoGradeEligibility","issues":messages.iter().map(|m|json!({"__typename":"AutoGradeIssue","message":m})).collect::<Vec<_>>()})
                        }
                    }
                } else if c.name == "autoGradeSubmissionErrors" {
                    json!([])
                } else {
                    Value::Null
                }
            }
            "hasSubAssignmentSubmissions" | "subAssignmentSubmissions" if a.has_sub_assignments == Some(true) => {
                let children = grades::checkpoint_nodes(req, a.context_id, a.id, s.user_id).await?;
                if c.name == "hasSubAssignmentSubmissions" {
                    json!(children.as_array().is_some_and(|v| !v.is_empty()))
                } else {
                    children
                }
            }
            "hasSubAssignmentSubmissions" => json!(false),
            "subAssignmentTag" => json!(
                assignments::assignments(pool, &[a.id])
                    .await
                    .map_err(db_err)?
                    .first()
                    .and_then(|a| a.sub_assignment_tag.clone())
            ),
            "previewUrl" | "externalToolUrl" if s.submission_type.as_deref() == Some("basic_lti_launch") => {
                attempts::launch(req, a, s, c.name == "previewUrl").await?
            }
            "previewUrl" if s.submission_type.is_some() => {
                let path = if a.anonymous_grading == Some(true)
                    && teacher::anonymize_students(
                        pool,
                        &teacher_db::teacher_assignment(pool, a.id)
                            .await
                            .map_err(db_err)?
                            .ok_or_else(|| unported(c))?,
                    )
                    .await?
                {
                    format!(
                        "anonymous_submissions/{}",
                        extra.anonymous_id.as_deref().ok_or_else(|| unported(c))?
                    )
                } else {
                    format!("submissions/{}", s.user_id)
                };
                let version = s.attempt.map(|n| {
                    if n > 0 && s.submission_type.as_deref() != Some("online_quiz") {
                        n - 1
                    } else {
                        n
                    }
                });
                let mut url = format!(
                    "{}/courses/{}/assignments/{}/{path}?preview=1",
                    req.call.origin, a.context_id, a.id
                );
                if s.submission_type.as_deref() == Some("discussion_topic") {
                    url.push_str("&show_full_discussion_immediately=true")
                }
                if let Some(n) = version {
                    url.push_str(&format!("&version={n}"))
                }
                json!(url)
            }
            "assignmentId" => json!(a.id.to_string()),
            "assignment" => assignment(req, a.id, c).await?,
            "user" | "userId" if hide_user => Value::Null,
            "userId" => json!(s.user_id.to_string()),
            "user" => rows::user_names(pool, &[s.user_id])
                .await
                .map_err(db_err)?
                .pop()
                .map(|(i, n, _)| named("User", i, n))
                .unwrap_or(Value::Null),
            "enteredScore" => json!(
                s.score
                    .filter(|_| read_grade)
                    .map(|score| score + s.points_deducted.unwrap_or_default())
            ),
            "posted" => json!(s.posted_at.is_some()),
            "postedAt" => opt_iso8601(s.posted_at),
            "gradedAt" => opt_iso8601(extra.graded_at),
            "cachedDueDate" => opt_iso8601(s.cached_due_date),
            "excused" => json!(s.excused.unwrap_or(false)),
            "gradeMatchesCurrentSubmission" => json!(s.grade_matches_current_submission),
            "createdAt" => json!(iso8601(extra.created_at)),
            "updatedAt" => json!(iso8601(extra.updated_at)),
            "studentEnteredScore" => json!(extra.student_entered_score),
            "redoRequest" => json!(extra.redo_request),
            "anonymousId" => json!(extra.anonymous_id),
            "wordCount" => json!(
                Box::pin(super::super::preferences::auto_grade::submission_word_count(req, id))
                    .await?
                    .map(f64::from)
            ),
            "groupId" => json!(extra.group_id.map(|i| i.to_string())),
            "gradingPeriodId" => json!(extra.grading_period_id.map(|i| i.to_string())),
            "proxySubmitterId" => json!(s.proxy_submitter_id.map(|i| i.to_string())),
            "customGradeStatusId" => json!(s.custom_grade_status_id.map(|i| i.to_string())),
            _ => continue,
        }
    }
    Ok(attrs)
}

async fn feedback(
    req: &GqlRequest,
    op: &Op,
    id: i64,
    kind: &str,
    sel: &Sel,
) -> Result<Option<Vec<(i64, Value)>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let sub = rows::find_submission_for_comments(pool, id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| unported(sel))?;
    let items = match kind {
        "AuditEvent" | "QuizSubmission" | "LtiAssetReport" => {
            return attempts::related(req, op, &sub, kind, sel).await;
        }
        "SubmissionComment" => {
            grades::node_comments(
                req,
                &sub,
                sel.children.iter().any(|n| {
                    n.name == "nodes" && n.children.iter().any(|f| f.name == "authorVisibleName")
                        || n.name == "edges"
                            && n.children
                                .iter()
                                .any(|e| e.children.iter().any(|f| f.name == "authorVisibleName"))
                }),
            )
            .await?
        }
        "RubricAssessment" => {
            let ras = rows::rubric_assessments_for_submission(pool, id)
                .await
                .map_err(db_err)?;
            if ras.is_empty() {
                return Ok(Some(vec![]));
            }
            // Submission#unposted_rubric_assessments_for allows the assessor's
            // own work, or all comments without scores after comments are posted.
            let restricted = if sub.submission_posted_at.is_none() {
                let submission = reads::student_submission(pool, id)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| unported(sel))?;
                !ops_reads::submission_permission(req, sub.course_id, sub.assignment_id, &submission, "read_grade")
                    .await?
                    .0
            } else {
                false
            };
            let comments_only = restricted && sub.submission_posted_comments_at.is_some();
            let published = !restricted && sub.moderated_grading && sub.grades_published_at.is_some();
            let current = grades::rubric_assessments_for_attempt(pool, &ras, sub.submission_attempt).await?;
            let visible = grades::visible_rubric_assessments(pool, sub.assignment_id, published, current).await?;
            let mut items = vec![];
            for mut r in visible {
                if restricted && !comments_only && r.assessor_id != Some(req.user_id) {
                    continue;
                }
                let updated = rows::assessment_updated_at(pool, r.id).await.map_err(db_err)?;
                let user = if let Some(uid) = r.user_id {
                    rows::user_names(pool, &[uid])
                        .await
                        .map_err(db_err)?
                        .pop()
                        .map(|(i, n, _)| named("User", i, n))
                } else {
                    None
                };
                let assoc = if let Some(assoc_id) = r.rubric_association_id {
                    rows::rubric_association_by_id(pool, assoc_id).await.map_err(db_err)?
                } else {
                    None
                };
                let rubric = assoc.as_ref().map(|a| json!({"__typename":"RubricAssociation","_id":a.association_id.to_string(),"hidePoints":a.hide_points,"hideScoreTotal":a.hide_score_total,"useForGrading":a.use_for_grading}));
                let mut ratings = grades::build_assessment_ratings_json(&r, &Default::default(), true, true)?;
                if comments_only {
                    r.score = None;
                    if let Some(items) = ratings.as_array_mut() {
                        for item in items {
                            item["points"] = Value::Null;
                        }
                    }
                }
                let assessor = if let Some(uid) = r.assessor_id {
                    let hidden = assoc.is_some()
                        && !rows::grader_names_visible_to_final_grader(pool, sub.assignment_id)
                            .await
                            .map_err(db_err)?;
                    let peer = assoc.is_some()
                        && sub.anonymous_peer_reviews
                        && r.assessment_type.as_deref() != Some("grading");
                    if uid == req.user_id
                        || (!hidden
                            && (!peer
                                || ops_reads::course_rights_pair(req, sub.course_id, "view_all_grades", "read")
                                    .await?
                                    .0))
                    {
                        Some(named("User", uid, r.assessor_name.clone()))
                    } else {
                        None
                    }
                } else {
                    None
                };
                items.push((r.id,json!({"user":user,"assessor":assessor,"rubricAssociation":rubric,"assessmentRatings":ratings,"assessmentType":r.assessment_type,"score":r.score,"artifactAttempt":r.artifact_attempt.unwrap_or(0),
                    "updatedAt":iso8601(updated),"isCurrentUser":r.assessor_id==Some(req.user_id)})));
            }
            items
        }
        "ProvisionalGrade" if sub.moderated_grading => {
            let moderator = grades::moderator(req, &sub).await?;
            let Some(rows) = rows::provisional_nodes(pool, id, req.user_id, moderator)
                .await
                .map_err(db_err)?
            else {
                return Ok(None);
            };
            rows.into_iter()
                .map(|p| {
                    (
                        p.id,
                        json!({"grade":p.grade,"score":p.score,"final":p.is_final,
                "selected":p.selected,"scorerAnonymousId":p.anonymous_id}),
                    )
                })
                .collect()
        }
        _ => return Ok(None),
    };
    Ok(Some(items))
}

pub(super) async fn project(
    req: &GqlRequest,
    op: &Op,
    kind: &str,
    id: i64,
    mut attrs: Value,
    sel: &Sel,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    match kind {
        "Assignment" | "PeerReviewSubAssignment" => attrs = assignment_fields(req, kind, id, sel).await?,
        "AllocationRule" if attrs.is_null() => attrs = peer_review::rule(req, id).await?,
        "AssignmentGroup" => attrs = objects::attributes(req, kind, id, sel).await?,
        "Submission" => attrs = submission(req, id, sel).await?,
        "PostPolicy" => {
            let (cid, aid) = rows::policy_context(pool, id).await.map_err(db_err)?;
            for c in &sel.children {
                match c.name.as_str() {
                    "course" => {
                        if let Some(row) = canvas_db::graphql_rows::find_course(pool, cid).await.map_err(db_err)? {
                            attrs["course"] = named("Course", cid, row.name);
                        }
                    }
                    "assignment" => {
                        if let Some(aid) = aid {
                            attrs["assignment"] = assignment(req, aid, c).await?;
                        }
                    }
                    _ => (),
                }
            }
        }
        "Quiz" => {
            use canvas_db::quizzes_store as quizzes;
            if attrs["quizType"] == "quiz" {
                let q = quizzes::find_quiz_by_id(pool, id)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| unported(sel))?;
                attrs["type"] = json!("Quizzes::Quiz");
                attrs["anonymousSubmissions"] = json!(q.anonymous_submissions);
                attrs["graded"] = json!(matches!(q.quiz_type.as_deref(), Some("assignment" | "graded_survey")));
                attrs["createdAt"] = json!(iso8601(q.created_at));
                attrs["updatedAt"] = json!(iso8601(q.updated_at));
                for c in &sel.children {
                    match c.name.as_str() {
                        "canDuplicate" => attrs["canDuplicate"] = json!(false),
                        "canManageAssignTo" => {
                            attrs["canManageAssignTo"] = json!(
                                req.authenticated
                                    && ops_reads::course_rights_pair(
                                        req,
                                        q.context_id,
                                        "manage_assignments_edit",
                                        "read"
                                    )
                                    .await?
                                    .0
                            )
                        }
                        "canUnpublish" => {
                            let has_submissions =
                                quizzes::quiz_has_student_submissions(pool, id).await.map_err(db_err)?;
                            let has_grades = if let Some(aid) = q.assignment_id {
                                reads::assignment_submission_meta(pool, &[aid])
                                    .await
                                    .map_err(db_err)?
                                    .first()
                                    .is_some_and(|(_, _, has)| *has)
                            } else {
                                false
                            };
                            attrs["canUnpublish"] = json!(!has_submissions && !has_grades);
                        }
                        "modules" => {
                            let tags = quizzes::quiz_module_tags_positioned(pool, id, q.assignment_id)
                                .await
                                .map_err(db_err)?;
                            let mids: Vec<_> = tags.iter().map(|t| t.1).collect();
                            let modules = canvas_db::modules_rows::context_modules_by_ids(pool, &mids)
                                .await
                                .map_err(db_err)?;
                            attrs["modules"] =
                                Value::Array(modules.into_iter().map(|m| named("Module", m.id, m.name)).collect());
                        }
                        "isLockedByMasterCourse" => {
                            use canvas_db::master_courses as mc;
                            attrs["isLockedByMasterCourse"] = if let Some(t) =
                                mc::full_template_for(pool, q.context_id).await.map_err(db_err)?
                            {
                                json!(
                                    mc::master_content_tag_restrictions_by_content(pool, t.id, "Quizzes::Quiz", &[id])
                                        .await
                                        .map_err(db_err)?
                                        .get(&id)
                                        .is_some_and(|r| r.any_truthy())
                                )
                            } else {
                                json!(
                                    mc::child_content_restrictions(pool, q.migration_id.as_deref())
                                        .await
                                        .map_err(db_err)?
                                        .any_truthy()
                                )
                            };
                        }
                        "assignedToDates" => {
                            attrs["assignedToDates"] = attempts::quiz_dates(req, &q).await?;
                        }
                        _ => (),
                    }
                }
            } else {
                let a = assignments::assignments(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .pop()
                    .ok_or_else(|| unported(sel))?;
                let fields = assignment(req, id, sel).await?;
                for name in [
                    "canDuplicate",
                    "canManageAssignTo",
                    "canUnpublish",
                    "modules",
                    "isLockedByMasterCourse",
                    "assignedToDates",
                ] {
                    attrs[name] = fields[name].clone();
                }
                attrs["type"] = json!(a.kind);
                attrs["graded"] = json!(a.grading_type.as_deref() != Some("not_graded"));
                attrs["createdAt"] = opt_iso8601(a.created_at);
                attrs["updatedAt"] = opt_iso8601(a.updated_at);
            }
        }
        "Rubric" => {
            if let Some(criteria) = attrs["criteria"].as_array_mut() {
                for c in criteria {
                    c["_id"] = c["id"].clone();
                    if !c["outcome"].is_null()
                        && let Some(oid) = c["learningOutcomeId"].as_str().map(str::to_owned)
                    {
                        c["outcome"]["id"] =
                            json!(helpers::encode_relay_id("LearningOutcome", &oid));
                        c["outcome"]["_id"] = json!(oid);
                    }
                    if let Some(ratings) = c["ratings"].as_array_mut() {
                        for r in ratings {
                            r["_id"] = r["id"].clone();
                            r["rubricId"] = json!(id.to_string());
                        }
                    }
                }
            }
        }
        _ => (),
    }
    if kind == "AssignmentGroup" {
        for f in sel.children.iter().filter(|f| f.name == "gradesConnection") {
            attrs["gradesConnection"] = group_grades(req, op, id, f).await?;
        }
    }
    let mut out = node(kind, id, &attrs, sel);
    let mut history = None;
    if kind == "Assignment" {
        Box::pin(assignment_fields::connections(req, op, id, sel, &mut out)).await?;
    }
    for c in sel.children.iter().filter(|f| applies(f, kind)) {
        if kind == "Assignment" && c.name == "allocationRules" && !attrs[&c.name].is_null() {
            out[&c.key] = Box::pin(peer_review::allocation(req, op, id, c)).await?;
            continue;
        }
        if kind == "Assignment" && c.name == "peerReviewSubAssignment"
            && let Some(child) = attrs[&c.name]["_id"].as_str().and_then(|v| v.parse().ok())
        {
            out[&c.key] = Box::pin(project(req, op, "PeerReviewSubAssignment", child, Value::Null, c)).await?;
            continue;
        }
        let Some(child) = nested(kind, &c.name) else {
            continue;
        };
        let items = if child == "Submission" {
            let aid = if kind == "Quiz" && attrs["quizType"] == "quiz" {
                rows::quiz_node(pool, id).await.map_err(db_err)?.4
            } else {
                Some(id)
            };
            let Some(aid) = aid.filter(|_| req.authenticated) else {
                out[&c.key] = Value::Null;
                continue;
            };
            ids(teacher::submission_ids(req, aid, SUBMISSION_STATES.iter().map(|s| s.to_string()).collect()).await?)
        } else if child == "Assignment" {
            if !req.authenticated {
                return Err(Fallback::nil_method("id"));
            }
            let group = assignments::assignment_groups(pool, &[id])
                .await
                .map_err(db_err)?
                .pop()
                .ok_or_else(|| unported(c))?;
            let mut course = Course::load(req, group.context_id).await?.ok_or_else(|| unported(c))?;
            let rows = ops_modules::course_assignment_rows(req, &course.row, &mut course.facts, None).await?;
            rows.into_iter()
                .filter(|a| a.assignment_group_id == Some(id))
                .map(|a| {
                    (
                        a.id,
                        json!({"name":a.title,
                "published":a.workflow_state=="published","pointsPossible":a.points_possible}),
                    )
                })
                .collect()
        } else if child == "SubmissionHistory" {
            attempts::history(req, op, id, c, &mut history).await?
        } else if let Some(items) = feedback(req, op, id, child, c).await? {
            items
        } else {
            out[&c.key] = Value::Null;
            continue;
        };
        out[&c.key] = Box::pin(connection(req, op, child, items, c)).await?;
    }
    Ok(out)
}

pub(in super::super) fn root_kind(kind: &str) -> bool {
    matches!(
        kind,
        "Assignment" | "PeerReviewSubAssignment" | "AllocationRule" | "AssignmentGroup" | "Submission" | "PostPolicy" | "Quiz" | "GradingPeriod" | "Rubric"
    )
}

/// The loader in roots::resolve has already checked read access.
pub(in super::super) async fn root(
    req: &GqlRequest,
    op: &Op,
    kind: &str,
    id: i64,
    sel: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let attrs = match kind {
        "Rubric" => {
            let Some(r) = canvas_db::outcomes_rubrics_writes::find_rubric_full(pool, id)
                .await
                .map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            let course = if r.context_type == "Course" {
                canvas_db::graphql_rows::find_course(pool, r.context_id)
                    .await
                    .map_err(db_err)?
            } else {
                None
            };
            let (mut nodes, mut errs) = crate::routes::graphql::ops_inbox_outcomes::rubric_nodes(
                req,
                std::slice::from_ref(&r),
                course.is_some(),
                r.context_id,
                course.as_ref().map_or(r.context_id, |c| c.account_id),
                r.root_account_id.unwrap_or(r.context_id),
                course.as_ref().and_then(|c| c.settings.as_deref()),
                "rubric",
                true,
                true,
            )
            .await?;
            errors.append(&mut errs);
            nodes.pop().unwrap_or(Value::Null)
        }
        "PostPolicy" => json!({"postManually":rows::policy_manual(pool,id).await.map_err(db_err)?}),
        "Quiz" => {
            let q = canvas_db::graphql_rows::module_item_quizzes(pool, &[id])
                .await
                .map_err(db_err)?
                .pop()
                .ok_or_else(|| unported(sel))?;
            json!({"quizType":"quiz","title":q.title,"pointsPossible":q.points_possible,"published":q.workflow_state=="available"})
        }
        "GradingPeriod" => {
            let group = rows::period_group(pool, id).await.map_err(db_err)?;
            let periods = rows::grading_periods_for_group(pool, group).await.map_err(db_err)?;
            let last = periods
                .iter()
                .max_by(|a, b| a.end_date.cmp(&b.end_date).then_with(|| b.id.cmp(&a.id)))
                .map(|p| p.id);
            let p = periods.iter().find(|p| p.id == id).ok_or_else(|| unported(sel))?;
            let mut attrs = grades::build_grading_period_json(p, last, true);
            attrs["isClosed"] = json!(p.close_date.is_some_and(|date| req.call.ctx.clock.now_naive() > date));
            attrs
        }
        _ => Value::Null,
    };
    super::connection_node(req, op, kind, id, sel, &attrs).await
}

fn typename_only(f: &Sel) -> bool {
    f.sub && f.children.iter().all(|c| plain(c) && c.name == "__typename")
}

/// A request for only the connection type still checks whether it resolves to nil.
fn connection_type(kind: &str, name: &str) -> Option<&'static str> {
    Some(match (kind, name) {
        ("Assignment", "assignmentOverrides" | "assignmentTargetConnection") => "AssignmentOverrideConnection",
        ("Assignment", "assignedStudents") => "UserConnection",
        ("Assignment", "ltiAssetProcessorsConnection") => "LtiAssetProcessorConnection",
        ("Assignment", "mySubAssignmentSubmissionsConnection" | "groupSubmissionsConnection") => "SubmissionConnection",
        ("Assignment", "graderIdentitiesConnection") => "GraderIdentityConnection",
        ("AssignmentGroup", "gradesConnection") => "GradesConnection",
        ("Submission", "enrollmentsConnection") => "EnrollmentConnection",
        ("Submission", "auditEventsConnection") => "AuditEventConnection",
        ("Submission", "submissionHistoriesConnection") => "SubmissionHistoryConnection",
        ("Submission", "submissionQuizHistoriesConnection") => "QuizSubmissionConnection",
        ("Submission", "ltiAssetReportsConnection") => "LtiAssetReportConnection",
        _ => return None,
    })
}

async fn auto_grade(req: &GqlRequest, cid: i64, c: &Sel) -> Result<Value, Fallback> {
    if ops_reads::flag_on_course(req, cid, "project_lhotse").await? {
        return Err(unported(c));
    }
    Ok(if c.name.ends_with("Errors") {
        json!([])
    } else {
        Value::Null
    })
}

async fn assignment_right(req: &GqlRequest, a: &assignments::Assignment, right: &str) -> Result<bool, Fallback> {
    let row = reads::student_assignment(req.call.ctx.app.db.default_pool(), a.id)
        .await
        .map_err(db_err)?;
    match row {
        None => Ok(false),
        Some(row) => Ok(ops_reads::assignment_permission(req, &row, right).await?.0),
    }
}

async fn assignment_details(req: &GqlRequest, a: &assignments::Assignment, c: &Sel) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let id = a.id;
    let cid = a.context_id;
    let Some(course) = Course::load(req, cid).await? else {
        return Ok(Value::Null);
    };
    let name = c.name.as_str();
    if let Some(typ) = connection_type("Assignment", name) {
        let visible = match name {
            "assignedStudents" => course.any(req, &["manage_grades"]).await?,
            "assignmentTargetConnection" => course.any(req, MANAGE_ASSIGNMENTS).await?,
            "mySubAssignmentSubmissionsConnection" => req.authenticated && a.kind == "Assignment",
            "groupSubmissionsConnection" => a.group_category_id.is_some() && req.authenticated,
            "graderIdentitiesConnection" if a.moderated_grading => true,
            "graderIdentitiesConnection" => false,
            _ => true,
        };
        return Ok(if visible {
            json!({"__typename":typ})
        } else {
            Value::Null
        });
    }
    Ok(match name {
        "assessmentRequestsForUser" => {
            if !assignment_right(req, a, "grade").await? {
                return Ok(Value::Null);
            }
            let Some((_, arg)) = c.args.first() else {
                return Err(unported(c));
            };
            let input = match arg {
                async_graphql_value::Value::Variable(v) => req.variables.get(v.as_str()).cloned(),
                _ => arg.clone().into_json().ok(),
            };
            let Some(user) = input.and_then(|v| {
                v.as_str()
                    .and_then(|s| helpers::parse_relay_or_legacy_id(s, "User").ok())
                    .or_else(|| v.as_i64())
            }) else {
                return Ok(Value::Null);
            };
            if !rows::user_exists(pool, user).await.map_err(db_err)? {
                return Ok(Value::Null);
            }
            let requests = rows::assessment_requests_for_assessor_and_assignment(pool, id, cid, user)
                .await
                .map_err(db_err)?;
            json!(
                requests
                    .iter()
                    .map(|_| json!({"__typename":"AssessmentRequest"}))
                    .collect::<Vec<_>>()
            )
        }
        "dueDateRequired" => json!(
            a.post_to_sis
                && crate::routes::quizzes::common::due_date_required_for_account(&req.call, course.row.account_id)
                    .await?
        ),
        "newQuizzesAnonymousParticipants" => json!(teacher::new_quizzes_anonymous_participants(a.settings.as_deref())),
        "timeZoneEdited" => json!(
            canvas_db::speedgrader_rows::assignment_by_id(pool, id)
                .await
                .map_err(db_err)?
                .and_then(|a| a.time_zone_edited)
                .unwrap_or_default()
        ),
        "hasPlagiarismTool" => {
            let chain = canvas_db::lti_rows::account_chain(pool, course.row.account_id)
                .await
                .map_err(db_err)?
                .into_iter()
                .map(|a| a.id)
                .collect::<Vec<_>>();
            json!(
                canvas_db::speedgrader_rows::non_migrated_plagiarism_tool_name(pool, id, cid, &chain)
                    .await
                    .map_err(db_err)?
                    .is_some()
            )
        }
        "restrictQuantitativeData" => json!(assignment_fields::restricted(req, &course).await?),
        "isLockedByMasterCourse" => {
            use canvas_db::master_courses as mc;
            if let Some(t) = mc::full_template_for(pool, cid).await.map_err(db_err)? {
                json!(
                    mc::master_content_tag_restrictions_by_content(pool, t.id, "Assignment", &[id])
                        .await
                        .map_err(db_err)?
                        .get(&id)
                        .is_some_and(|r| r.any_truthy())
                )
            } else {
                json!(
                    mc::child_content_restrictions(pool, a.migration_id.as_deref())
                        .await
                        .map_err(db_err)?
                        .any_truthy()
                )
            }
        }
        "assignmentVisibility"
            if course.any(req, &["read_as_admin", "manage_grades"]).await?
                || course.any(req, MANAGE_ASSIGNMENTS).await? =>
        {
            if a.only_visible_to_overrides {
                return Err(unported(c));
            }
            json!([])
        }
        "assignedToDates" => assignment_fields::dates(req, a, c).await?,
        "canManageAssignTo" => json!(assignment_right(req, a, "manage_assign_to").await?),
        "scheduledPost" if course.any(req, &["manage_grades"]).await? => {
            rows::find_scheduled_post_for_assignment(pool, id)
                .await
                .map_err(db_err)?
                .map(|p| json!({"__typename":"ScheduledPost","_id":p.id.to_string(),"postCommentsAt":iso8601(p.post_comments_at),"postGradesAt":iso8601(p.post_grades_at)}))
                .unwrap_or(Value::Null)
        }
        "peerReviewSubAssignment" | "allocationRules"
            if a.kind == "Assignment" && a.peer_reviews && ops_reads::flag_on_course(req, cid, "peer_review_allocation_and_grading").await? =>
        {
            if name == "allocationRules" {
                if !assignment_right(req, a, "grade").await? {
                    return Ok(Value::Null);
                }
                json!({"__typename":"AssignmentAllocationRules"})
            } else {
                rows::peer_review_sub_assignments_for_parents(pool, &[id])
                    .await
                    .map_err(db_err)?
                    .first()
                    .map(|r| named("Assignment", r.id, None))
                    .unwrap_or(Value::Null)
            }
        }
        "anonymousStudentIdentities" if course.any(req, &["manage_grades"]).await? => {
            let students = teacher_db::anonymous_students(pool, id).await.map_err(db_err)?;
            Value::Array(students.into_iter().enumerate().map(|(i, anon)| json!({
                "__typename":"AnonymousStudentIdentity","anonymousId":anon,"position":i+1,"name":format!("Student {}",i+1)
            })).collect())
        }
        "scoreStatistic" => {
            if !req.authenticated {
                return Err(Fallback::nil_method("id"));
            }
            let Some(stat) = reads::score_statistics(pool, &[id]).await.map_err(db_err)?.pop() else {
                return Ok(Value::Null);
            };
            if !a.points_possible.is_some_and(|p| p > 0.) {
                return Ok(Value::Null);
            }
            if !course.any(req, &["read_as_admin"]).await? {
                if stat.count < 5 || setting_true(&course.row, "hide_distribution_graphs") {
                    return Ok(Value::Null);
                }
                let Some(sid) = teacher_db::submission_owner(pool, id, req.user_id)
                    .await
                    .map_err(db_err)?
                else {
                    return Ok(Value::Null);
                };
                if !reads::student_submission(pool, sid)
                    .await
                    .map_err(db_err)?
                    .is_some_and(|s| s.score.is_some() && s.posted_at.is_some())
                {
                    return Ok(Value::Null);
                }
            }
            json!({"__typename":"AssignmentScoreStatistic","count":stat.count,"minimum":stat.minimum,"maximum":stat.maximum,
                "lowerQ":stat.lower_q,"upperQ":stat.upper_q,"mean":stat.mean,"median":stat.median})
        }
        _ => Value::Null,
    })
}

/// AssignmentGroupType#grades_connection applies enrollment visibility
/// first, then limits non-graders to their own scores.
async fn group_grades(req: &GqlRequest, op: &Op, id: i64, f: &Sel) -> Result<Value, Fallback> {
    if !req.authenticated {
        return Err(Fallback::nil_method("[]"));
    }
    let pool = req.call.ctx.app.db.default_pool();
    let group = assignments::assignment_groups(pool, &[id])
        .await
        .map_err(db_err)?
        .pop()
        .ok_or_else(|| unported(f))?;
    let cid = group.context_id;
    let course = Course::load(req, cid).await?.ok_or_else(|| unported(f))?;
    let roster = course.any(req, &["read_roster"]).await?;
    let grader = course.any(req, &["manage_grades", "read_as_admin"]).await?;
    let admin = grader
        || course
            .any(
                req,
                &[
                    "view_all_grades",
                    "manage_students",
                    "allow_course_admin_actions",
                ],
            )
            .await?;
    let visibility =
        helpers::EnrollmentVisibility::load(pool, cid, req.user_id, roster, admin).await?;
    let scores = rows::assignment_group_scores_for_course(
        pool,
        cid,
        &[id],
        (!grader).then_some(req.user_id),
    )
    .await
    .map_err(db_err)?;
    let items = scores.into_iter()
        .filter(|s| visibility.admits(s.course_section_id, &s.enrollment_type, s.limit_privileges_to_course_section, s.user_id))
        .map(|s| json!({"__typename":"Grades", "currentScore":s.current_score, "finalScore":s.final_score, "overrideScore":s.override_score}))
        .collect::<Vec<_>>();
    Ok(super::super::people::page(req, op, "Grades", &items, f))
}
