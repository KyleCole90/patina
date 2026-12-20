//! Wave 5 GraphQL operations owned by the `graphql-grading` worker.
//!
//! Cluster A — Asset Reports (164 cp4 reqs):
//! - `GetCourseAssignmentsAssetReports` (127)
//! - `LtiAssetReportsForStudent` (37)
//!
//! Cluster B — Gradebook Enhanced SRGB (325 cp4 reqs):
//! - `GradebookOutcomesQuery` (77)
//! - `GradebookSubmissionsQuery` (77)
//! - `GradebookAssignmentsQuery` (77)
//! - `GradebookStudentQuery` (54)
//! - `GradebookSubmissionCommentsQuery` (40)

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::feature_flags::ContextRef;
use canvas_db::gradebook_rows;
use canvas_db::grading_config_rows;
use canvas_db::graphql_grading as ggdb;
use canvas_db::graphql_modules_rows as gmdb;
use canvas_db::graphql_rows as gdb;
use canvas_db::serializer_assignment_rows::SimpleVal;
use canvas_db::submissions_rows;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, ListId, data_response, encode_relay_id, iso8601,
    opt_iso8601, paginate_connection, parse_relay_or_legacy_id, var_bool, var_i64, var_id,
    var_str,
};
use super::{GqlRequest, Outcome, flag_env};

// ============================================================================
// Constants matching Rails GraphQL schema enums
// ============================================================================

struct CheckpointSubmission {
    row: ggdb::SubAssignmentSubRow,
    entered_grade: Option<String>,
    entered_score: Option<f64>,
}

/// Checkpoints::SubAssignmentSubmissionSerializer.find_single_sub_assignment_submission.
/// A deleted submission is omitted. A checkpoint which never had a row raises.
async fn checkpoint_submissions(
    req: &GqlRequest,
    page: &super::helpers::ConnectionSlice<'_, ggdb::GradebookSubmissionRow>,
) -> Result<HashMap<(i64, i64), Vec<CheckpointSubmission>>, Fallback> {
    let by_parent = HashMap::new();
    if !req.selects_field("subAssignmentSubmissions") {
        return Ok(by_parent);
    }
    let pairs: Vec<_> = page.edges.iter()
        .filter(|(_, s)| s.asgn_has_sub_assignments)
        .map(|(_, s)| (s.assignment_id, s.user_id)).collect();
    checkpoint_rows(req, &pairs).await
}

async fn checkpoint_rows(req: &GqlRequest, pairs: &[(i64, i64)]) -> Result<HashMap<(i64, i64), Vec<CheckpointSubmission>>, Fallback> {
    use canvas_db::submissions_grading as grading;
    let pool = req.call.ctx.app.db.default_pool();
    let mut by_parent = HashMap::new();
    if pairs.is_empty() {
        return Ok(by_parent);
    }
    let (parents, users): (Vec<_>, Vec<_>) = pairs.iter().copied().unzip();
    let checkpoints = ggdb::checkpoints_for_assignments(pool, &parents)
        .await.map_err(super::raised::db_err)?;
    let rows = ggdb::sub_assignment_submissions_for_parents(pool, &parents, &users)
        .await.map_err(super::raised::db_err)?;
    let present: HashSet<_> = rows.iter().map(|r| (r.assignment_id, r.user_id)).collect();
    for (parent, user) in pairs {
        for cp in checkpoints.iter().filter(|cp| cp.parent_assignment_id == *parent) {
            if !present.contains(&(cp.id, *user)) {
                return Err(Fallback::raised(
                    "Checkpoints::SubAssignmentSubmissionSerializer::MissingSubAssignmentSubmissionError",
                    format!("Submission is missing for SubAssignment {} and user {user}", cp.id),
                ));
            }
        }
    }
    let mut schemes = HashMap::new();
    for row in rows {
        let key = (row.parent_assignment_id, row.user_id);
        if row.workflow_state == "deleted" || !pairs.contains(&key) {
            continue;
        }
        let entered_score = row.score.map(|score| score + row.points_deducted.unwrap_or_default());
        let mut entered_grade = row.grade.clone();
        if let Some(score) = entered_score.filter(|_| entered_score != row.score) {
            if !schemes.contains_key(&row.assignment_id) {
                let Some(a) = grading::load_grading_assignment(pool, row.assignment_id)
                    .await.map_err(super::raised::db_err)? else { continue };
                let Some(course) = grading::load_grading_course(pool, a.context_id)
                    .await.map_err(super::raised::db_err)? else { continue };
                let scheme = grading::resolve_grading_standard_or_default(
                    pool, &a, &course, req.call.ctx.clock.now_naive(),
                ).await.map_err(super::raised::db_err)?;
                schemes.insert(row.assignment_id, (a, scheme));
            }
            let (a, scheme) = &schemes[&row.assignment_id];
            if let Some(kind @ ("points" | "percent" | "letter_grade" | "gpa_scale")) = a.grading_type.as_deref() {
                entered_grade = Some(grading::score_to_grade(
                    score, row.grade.as_deref(), a.points_possible, kind, scheme,
                ));
            }
        }
        by_parent.entry(key).or_insert_with(Vec::new).push(CheckpointSubmission {
            row, entered_grade, entered_score,
        });
    }
    Ok(by_parent)
}

pub(super) async fn checkpoint_nodes(req: &GqlRequest, course: i64, parent: i64, user: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let pair = (parent, user);
    let children = checkpoint_rows(req, &[pair]).await?.remove(&pair).unwrap_or_default();
    let mut out = Vec::new();
    for child in children {
        let Some(row) = canvas_db::graphql_reads::student_submission(pool, child.row.id).await.map_err(super::raised::db_err)? else { continue };
        let Some(a) = canvas_db::graphql_reads::student_assignment(pool, row.assignment_id).await.map_err(super::raised::db_err)? else { continue };
        let (_, read) = super::ops_reads::submission_rights(req, course, row.assignment_id, &row).await?;
        let fields = super::ops_reads::submission_fields(req, &a, &row, read, true).await?;
        let mut value = checkpoint_fields(&child, read);
        value["__typename"] = json!("SubAssignmentSubmission");
        for key in ["late", "missing", "latePolicyStatus", "statusTag", "submittedAt", "deductedPoints"] {
            value[key] = fields[key].clone();
        }
        value["secondsLate"] = json!(fields["secondsLate"].as_f64().map(|n| n as i64));
        value["cachedDueDate"] = json!(row.cached_due_date.map(iso8601));
        value["customGradeStatusId"] = json!(row.custom_grade_status_id.map(|id| id.to_string()));
        out.push(value);
    }
    Ok(Value::Array(out))
}

fn build_sub_assignment_submission_json(
    checkpoint: &CheckpointSubmission,
    can_manage_or_view: bool,
    viewer_id: i64,
    post_manually: bool,
) -> Value {
    let sr = &checkpoint.row;
    let hidden = if sr.posted_at.is_some() {
        false
    } else {
        post_manually
            || sr.score.is_some()
            || sr.grade.is_some()
            || sr.excused
            || sr.graded_at.is_some()
            || sr.grader_id.is_some()
    };
    let can_read = can_manage_or_view || (sr.user_id == viewer_id && !hidden);
    checkpoint_fields(checkpoint, can_read)
}

fn checkpoint_fields(checkpoint: &CheckpointSubmission, can_read: bool) -> Value {
    let sr = &checkpoint.row;
    let mut m = Map::new();
    m.insert(
        "grade".into(),
        if can_read {
            sr.grade.clone().map(Value::String).unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    m.insert(
        "score".into(),
        if can_read {
            json_f64(sr.score)
        } else {
            Value::Null
        },
    );
    m.insert(
        "publishedGrade".into(),
        if can_read {
            sr.published_grade
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    m.insert(
        "publishedScore".into(),
        if can_read {
            json_f64(sr.published_score)
        } else {
            Value::Null
        },
    );
    m.insert("assignmentId".into(), Value::String(sr.assignment_id.to_string()));
    m.insert(
        "gradeMatchesCurrentSubmission".into(),
        sr.grade_matches_current_submission
            .map(Value::Bool)
            .unwrap_or(Value::Null),
    );
    m.insert(
        "subAssignmentTag".into(),
        Value::String(sr.sub_assignment_tag.clone()),
    );
    m.insert(
        "enteredGrade".into(),
        if can_read {
            checkpoint.entered_grade.clone().map(Value::String).unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    m.insert(
        "enteredScore".into(),
        if can_read {
            json_f64(checkpoint.entered_score)
        } else {
            Value::Null
        },
    );
    m.insert("excused".into(), Value::Bool(sr.excused));
    Value::Object(m)
}

pub(super) fn build_grading_period_json(
    gp: &ggdb::GradingPeriodRow,
    last_id: Option<i64>,
    with_typename: bool,
) -> Value {
    let mut m = Map::new();
    m.insert("_id".into(), Value::String(gp.id.to_string()));
    m.insert("createdAt".into(), Value::String(iso8601(gp.created_at)));
    m.insert("displayTotals".into(), Value::Bool(gp.group_display_totals));
    m.insert("closeDate".into(), opt_iso8601(gp.close_date));
    m.insert(
        "title".into(),
        gp.title.clone().map(Value::String).unwrap_or(Value::Null),
    );
    m.insert(
        "weight".into(),
        if gp.group_weighted {
            json_f64(gp.weight)
        } else {
            Value::Null
        },
    );
    m.insert("isLast".into(), Value::Bool(last_id == Some(gp.id)));
    m.insert(
        "id".into(),
        Value::String(encode_relay_id("GradingPeriod", gp.id)),
    );
    m.insert("startDate".into(), opt_iso8601(gp.start_date));
    m.insert("updatedAt".into(), Value::String(iso8601(gp.updated_at)));
    m.insert("endDate".into(), opt_iso8601(gp.end_date));
    if with_typename {
        m.insert("__typename".into(), Value::String("GradingPeriod".into()));
    }
    Value::Object(m)
}

/// Exact order from `app/graphql/types/assignment_submission_type.rb` (`Types::SUBMISSION_TYPES`).
const SUBMISSION_TYPES: &[&str] = &[
    "ams",
    "attendance",
    "basic_lti_launch",
    "discussion_topic",
    "external_tool",
    "media_recording",
    "none",
    "not_graded",
    "on_paper",
    "online_quiz",
    "online_text_entry",
    "online_upload",
    "online_url",
    "peer_review",
    "student_annotation",
    "wiki_page",
];

pub(super) const ALLOWED_GRADING_TYPES: &[&str] = &[
    "points",
    "percent",
    "letter_grade",
    "gpa_scale",
    "pass_fail",
    "not_graded",
];

// ============================================================================
// Canonical GraphQL documents
// ============================================================================

const DOC_COURSE_ASSIGNMENTS_ASSET_REPORTS_PLAIN: &str = r#"
  query GetCourseAssignmentsAssetReports(
    $courseID: ID!
    $gradingPeriodID: ID
    $studentId: ID!
    $after: String
  ) {
    legacyNode(_id: $courseID, type: Course) {
      ... on Course {
        assignmentsConnection(
          filter: {gradingPeriodId: $gradingPeriodID, userId: $studentId}
          after: $after
        ) {
          nodes {
            _id
            name
            ltiAssetProcessorsConnection {
              nodes { ...LtiAssetProcessorFragment }
            }
            submissionsConnection(filter: {userId: $studentId, includeUnsubmitted: true}) {
              nodes {
                _id
                submissionType
                ltiAssetReportsConnection(first: 10, latest: true) {
                  nodes { ...LtiAssetReportForStudent }
                }
              }
            }
          }
          pageInfo {
            endCursor
            hasPreviousPage
            hasNextPage
            startCursor
          }
        }
      }
    }
  }
  fragment LtiAssetProcessorFragment on LtiAssetProcessor {
    _id
    title
    iconOrToolIconUrl
    externalTool {
      _id
      name
      labelFor(placement: ActivityAssetProcessor)
    }
  }
  fragment LtiAssetReportForStudent on LtiAssetReport {
    ...LtiAssetReportCommonFields
    asset {
      attachmentName
    }
  }
  fragment LtiAssetReportCommonFields on LtiAssetReport {
    _id
    comment
    errorCode
    indicationAlt
    indicationColor
    launchUrlPath
    priority
    processingProgress
    processorId
    resubmitAvailable
    result
    resultTruncated
    title
    asset {
      attachmentId,
      submissionAttempt,
      discussionEntryVersion {
        _id
        messageIntro
        createdAt
      }
    }
  }
"#;

const DOC_COURSE_ASSIGNMENTS_ASSET_REPORTS_APOLLO: &str = r#"
  query GetCourseAssignmentsAssetReports(
    $courseID: ID!
    $gradingPeriodID: ID
    $studentId: ID!
    $after: String
  ) {
    legacyNode(_id: $courseID, type: Course) {
      ... on Course {
        assignmentsConnection(
          filter: {gradingPeriodId: $gradingPeriodID, userId: $studentId}
          after: $after
        ) {
          nodes {
            _id
            name
            ltiAssetProcessorsConnection {
              nodes {
                ...LtiAssetProcessorFragment
                __typename
              }
              __typename
            }
            submissionsConnection(filter: {userId: $studentId, includeUnsubmitted: true}) {
              nodes {
                _id
                submissionType
                ltiAssetReportsConnection(first: 10, latest: true) {
                  nodes {
                    ...LtiAssetReportForStudent
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            __typename
          }
          pageInfo {
            endCursor
            hasPreviousPage
            hasNextPage
            startCursor
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment LtiAssetProcessorFragment on LtiAssetProcessor {
    _id
    title
    iconOrToolIconUrl
    externalTool {
      _id
      name
      labelFor(placement: ActivityAssetProcessor)
      __typename
    }
    __typename
  }
  fragment LtiAssetReportForStudent on LtiAssetReport {
    ...LtiAssetReportCommonFields
    asset {
      attachmentName
      __typename
    }
    __typename
  }
  fragment LtiAssetReportCommonFields on LtiAssetReport {
    _id
    comment
    errorCode
    indicationAlt
    indicationColor
    launchUrlPath
    priority
    processingProgress
    processorId
    resubmitAvailable
    result
    resultTruncated
    title
    asset {
      attachmentId
      submissionAttempt
      discussionEntryVersion {
        _id
        messageIntro
        createdAt
        __typename
      }
      __typename
    }
    __typename
  }
"#;

const DOC_LTI_ASSET_REPORTS_FOR_STUDENT_PLAIN: &str = r#"
  query LtiAssetReportsForStudent($submissionId: ID!) {
    submission(id: $submissionId) {
      ltiAssetReportsConnection(first: 100) {
        nodes { ...LtiAssetReportForStudent }
        pageInfo {
          hasNextPage
        }
      }
      assignment {
        name
        ltiAssetProcessorsConnection {
          nodes { ...LtiAssetProcessorFragment }
        }
      }
    }
  }
  fragment LtiAssetReportForStudent on LtiAssetReport {
    ...LtiAssetReportCommonFields
    asset {
      attachmentName
    }
  }
  fragment LtiAssetReportCommonFields on LtiAssetReport {
    _id
    comment
    errorCode
    indicationAlt
    indicationColor
    launchUrlPath
    priority
    processingProgress
    processorId
    resubmitAvailable
    result
    resultTruncated
    title
    asset {
      attachmentId,
      submissionAttempt,
      discussionEntryVersion {
        _id
        messageIntro
        createdAt
      }
    }
  }
  fragment LtiAssetProcessorFragment on LtiAssetProcessor {
    _id
    title
    iconOrToolIconUrl
    externalTool {
      _id
      name
      labelFor(placement: ActivityAssetProcessor)
    }
  }
"#;

const DOC_LTI_ASSET_REPORTS_FOR_STUDENT_APOLLO: &str = r#"
  query LtiAssetReportsForStudent($submissionId: ID!) {
    submission(id: $submissionId) {
      ltiAssetReportsConnection(first: 100) {
        nodes {
          ...LtiAssetReportForStudent
          __typename
        }
        pageInfo {
          hasNextPage
          __typename
        }
        __typename
      }
      assignment {
        name
        ltiAssetProcessorsConnection {
          nodes {
            ...LtiAssetProcessorFragment
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment LtiAssetReportForStudent on LtiAssetReport {
    ...LtiAssetReportCommonFields
    asset {
      attachmentName
      __typename
    }
    __typename
  }
  fragment LtiAssetReportCommonFields on LtiAssetReport {
    _id
    comment
    errorCode
    indicationAlt
    indicationColor
    launchUrlPath
    priority
    processingProgress
    processorId
    resubmitAvailable
    result
    resultTruncated
    title
    asset {
      attachmentId
      submissionAttempt
      discussionEntryVersion {
        _id
        messageIntro
        createdAt
        __typename
      }
      __typename
    }
    __typename
  }
  fragment LtiAssetProcessorFragment on LtiAssetProcessor {
    _id
    title
    iconOrToolIconUrl
    externalTool {
      _id
      name
      labelFor(placement: ActivityAssetProcessor)
      __typename
    }
    __typename
  }
"#;

const DOC_GRADEBOOK_OUTCOMES: &str = r#"
  query GradebookOutcomesQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      rootOutcomeGroup {
        outcomes(first: 100, after: $cursor) {
          nodes {
            ... on LearningOutcome {
              id: _id
              assessed
              calculationInt
              calculationMethod
              description
              displayName
              masteryPoints
              pointsPossible
              title
              ratings {
                mastery
                points
                description
              }
            }
          }
          pageInfo {
            hasNextPage
            endCursor
          }
        }
      }
    }
  }
"#;

const DOC_GRADEBOOK_SUBMISSIONS: &str = r#"
  query GradebookSubmissionsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      submissionsConnection(
        after: $cursor
        first: 100
        filter: {
          states: [graded, pending_review, submitted, ungraded, unsubmitted]
          includePeerReviewSubmissions: true
        }
      ) {
        nodes {
          grade
          id: _id
          score
          assignmentId
          redoRequest
          submittedAt
          userId
          state
          gradingPeriodId
          excused
          subAssignmentSubmissions {
            grade
            score
            publishedGrade
            publishedScore
            assignmentId
            gradeMatchesCurrentSubmission
            subAssignmentTag
            enteredGrade
            enteredScore
            excused
          }
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_GRADEBOOK_ASSIGNMENTS: &str = r#"
  query GradebookAssignmentsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      assignmentsConnection(after: $cursor, first: 100, filter: {gradingPeriodId: null}) {
        nodes {
          anonymizeStudents
          assignmentGroupId
          gradingType
          id: _id
          name
          omitFromFinalGrade
          pointsPossible
          position
          submissionTypes
          dueAt
          groupCategoryId
          gradeGroupStudentsIndividually
          allowedAttempts
          anonymousGrading
          courseId
          gradesPublished
          htmlUrl
          moderatedGrading: moderatedGradingEnabled
          postManually
          published
          hasSubmittedSubmissions
          inClosedGradingPeriod
          checkpoints {
            unlockAt
            lockAt
            dueAt
            name
            pointsPossible
            tag
          }
          peerReviewSubAssignment {
            anonymizeStudents
            assignmentGroupId
            gradingType
            id: _id
            name
            omitFromFinalGrade
            pointsPossible
            position
            submissionTypes
            dueAt
            groupCategoryId
            gradeGroupStudentsIndividually
            allowedAttempts
            anonymousGrading
            courseId
            gradesPublished
            htmlUrl
            moderatedGrading: moderatedGradingEnabled
            postManually
            published
            hasSubmittedSubmissions
            inClosedGradingPeriod
          }
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_GRADEBOOK_STUDENT: &str = r#"
  query GradebookStudentQuery($courseId: ID!, $userId: ID!, $cursor: String) {
    course(id: $courseId) {
      usersConnection(
        first: 1
        filter: {
          enrollmentTypes: [StudentEnrollment, StudentViewEnrollment]
          enrollmentStates: [active, invited, completed]
          userIds: [$userId]
        }
      ) {
        nodes {
          enrollments(courseId: $courseId) {
            id: _id
            grades {
              unpostedCurrentGrade
              unpostedCurrentScore
              unpostedFinalGrade
              unpostedFinalScore
            }
            section {
              id: _id
              name
            }
          }
          id: _id
          loginId
          name
        }
      }
      submissionsConnection(
        first: 100
        after: $cursor
        studentIds: [$userId]
        filter: {
          states: [graded, pending_review, submitted, ungraded, unsubmitted]
          includePeerReviewSubmissions: true
        }
      ) {
        nodes {
          grade
          id: _id
          score
          enteredScore
          assignmentId
          submissionType
          submittedAt
          state
          sticker
          proxySubmitter
          excused
          late
          latePolicyStatus
          missing
          userId
          cachedDueDate
          gradingPeriodId
          deductedPoints
          enteredGrade
          gradeMatchesCurrentSubmission
          customGradeStatus
          subAssignmentSubmissions {
            grade
            score
            publishedGrade
            publishedScore
            assignmentId
            gradeMatchesCurrentSubmission
            subAssignmentTag
            enteredGrade
            enteredScore
            excused
          }
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_GRADEBOOK_SUBMISSION_COMMENTS: &str = r#"
  query GradebookSubmissionCommentsQuery($courseId: ID!, $submissionId: ID!) {
    submission(id: $submissionId) {
      commentsConnection(first: 100) {
        nodes {
          id: _id
          htmlComment
          mediaObject {
            id: _id
            mediaDownloadUrl
          }
          attachments {
            id: _id
            displayName
            mimeClass
            url
          }
          author {
            name
            id: _id
            avatarUrl
            htmlUrl(courseId: $courseId)
          }
          updatedAt
        }
      }
    }
  }
"#;

struct GradingHashes {
    course_assignments_asset_reports_plain: String,
    course_assignments_asset_reports_apollo: String,
    lti_asset_reports_for_student_plain: String,
    lti_asset_reports_for_student_apollo: String,
    gradebook_outcomes: String,
    gradebook_submissions: String,
    gradebook_assignments: String,
    gradebook_student: String,
    gradebook_submission_comments: String,
    peer_review_config_plain: String,
    peer_review_config_apollo: String,
    allocation_rules_plain: String,
    allocation_rules_apollo: String,
    peer_review_assignment_plain: String,
    peer_review_assignment_apollo: String,
    reviewer_submission_plain: String,
    reviewer_submission_apollo: String,
    student_submission_comments_plain: String,
    student_submission_comments_apollo: String,
    grade_summary_plain: String,
    grade_summary_apollo: String,
    next_submission_plain: String,
    next_submission_apollo: String,
    assignment_scheduled_post: String,
    get_rubric_plain: String,
    get_rubric_apollo: String,
    comment_bank_items_plain: String,
    comment_bank_items_apollo: String,
    account_grading_status_plain: String,
    account_grading_status_apollo: String,
    assigned_students_plain: String,
    assigned_students_apollo: String,
    mark_submission_comments_read_plain: String,
    mark_submission_comments_read_apollo: String,
}

const DOC_MARK_SUBMISSION_COMMENTS_READ_PLAIN: &str = r#"
  mutation MarkSubmissionCommentsRead($commentIds: [ID!]!, $submissionId: ID!) {
    markSubmissionCommentsRead(
      input: {submissionCommentIds: $commentIds, submissionId: $submissionId}
    ) {
      submissionComments {
        _id
      }
      errors {
        ...StudentAssignmentError
      }
    }
  }
  fragment StudentAssignmentError on ValidationError {
    attribute
    message
  }
"#;

const DOC_MARK_SUBMISSION_COMMENTS_READ_APOLLO: &str = r#"
  mutation MarkSubmissionCommentsRead($commentIds: [ID!]!, $submissionId: ID!) {
    markSubmissionCommentsRead(
      input: {submissionCommentIds: $commentIds, submissionId: $submissionId}
    ) {
      submissionComments {
        _id
        __typename
      }
      errors {
        ...StudentAssignmentError
        __typename
      }
      __typename
    }
  }
  fragment StudentAssignmentError on ValidationError {
    attribute
    message
    __typename
  }
"#;

const DOC_PEER_REVIEW_CONFIG_PLAIN: &str = r#"
  query GetPeerReviewConfiguration($assignmentId: ID!) {
    assignment(id: $assignmentId) {
      hasGroupCategory
      peerReviews {
        acrossSections
        anonymousReviews
        count
        submissionRequired
        intraReviews
      }
      peerReviewSubAssignment {
        pointsPossible
      }
    }
  }
"#;

const DOC_PEER_REVIEW_CONFIG_APOLLO: &str = r#"
  query GetPeerReviewConfiguration($assignmentId: ID!) {
    assignment(id: $assignmentId) {
      hasGroupCategory
      peerReviews {
        acrossSections
        anonymousReviews
        count
        submissionRequired
        intraReviews
        __typename
      }
      peerReviewSubAssignment {
        pointsPossible
        __typename
      }
      __typename
    }
  }
"#;

const DOC_ALLOCATION_RULES_PLAIN: &str = r#"
  query GetAllocationRules($assignmentId: ID!, $after: String, $searchTerm: String) {
    assignment(id: $assignmentId) {
      peerReviews {
        count
      }
      allocationRules {
        rulesConnection(first: 20, after: $after, filter: { searchTerm: $searchTerm }) {
          nodes {
            _id
            mustReview
            reviewPermitted
            appliesToAssessor
            assessor {
              _id
              name
              peerReviewStatus {
                mustReviewCount
                completedReviewsCount
              }
            }
            assessee {
              _id
              name
              peerReviewStatus {
                mustReviewCount
                completedReviewsCount
              }
            }
          }
          pageInfo {
            hasNextPage
            endCursor
          }
        }
        count(filter: { searchTerm: $searchTerm })
      }
    }
  }
"#;

const DOC_ALLOCATION_RULES_APOLLO: &str = r#"
  query GetAllocationRules($assignmentId: ID!, $after: String, $searchTerm: String) {
    assignment(id: $assignmentId) {
      peerReviews {
        count
        __typename
      }
      allocationRules {
        rulesConnection(first: 20, after: $after, filter: { searchTerm: $searchTerm }) {
          nodes {
            _id
            mustReview
            reviewPermitted
            appliesToAssessor
            assessor {
              _id
              name
              peerReviewStatus {
                mustReviewCount
                completedReviewsCount
                __typename
              }
              __typename
            }
            assessee {
              _id
              name
              peerReviewStatus {
                mustReviewCount
                completedReviewsCount
                __typename
              }
              __typename
            }
            __typename
          }
          pageInfo {
            hasNextPage
            endCursor
            __typename
          }
          __typename
        }
        count(filter: { searchTerm: $searchTerm })
        __typename
      }
      __typename
    }
  }
"#;

const DOC_PEER_REVIEW_ASSIGNMENT_PLAIN: &str = r#"
  query GetPeerReviewAssignment($assignmentId: ID!, $userId: ID!) {
    assignment(id: $assignmentId) {
      _id
      name
      dueAt
      description
      expectsSubmission
      nonDigitalSubmission
      pointsPossible
      courseId
      peerReviews {
        count
        submissionRequired
        pointsPossible
        anonymousReviews
      }
      peerReviewSubAssignment {
        dueAt
        unlockAt
        lockAt
      }
      submissionsConnection(filter: {userId: $userId}) {
        nodes {
          _id
          submittedAt
        }
      }
      assessmentRequestsForCurrentUser {
        _id
        available
        workflowState
        createdAt
        rubricAssessment {
          _id
          assessmentRatings {
            _id
            criterion {
              _id
            }
            comments
            commentsHtml
            description
            points
          }
        }
        anonymousId
        anonymizedUser {
          _id
          displayName: shortName
        }
        submission {
          _id
          id
          attempt
          body
          submissionType
          url
          submittedAt
          mediaObject {
            _id
            mediaType
            title
          }
          attachments {
            _id
            displayName
            mimeClass
            size
            thumbnailUrl
            submissionPreviewUrl
            url
          }
          user {
            _id
          }
          anonymousId
        }
      }
      rubric {
        _id
        title
        criteria {
          _id
          description
          longDescription
          points
          criterionUseRange
          ratings {
            _id
            description
            longDescription
            points
          }
          ignoreForScoring
          masteryPoints
          learningOutcomeId
        }
        freeFormCriterionComments
        hideScoreTotal
        pointsPossible
        ratingOrder
        buttonDisplay
      }
      rubricAssociation {
        _id
        hidePoints
        hideScoreTotal
        useForGrading
      }
    }
  }
"#;

const DOC_PEER_REVIEW_ASSIGNMENT_APOLLO: &str = r#"
  query GetPeerReviewAssignment($assignmentId: ID!, $userId: ID!) {
    assignment(id: $assignmentId) {
      _id
      name
      dueAt
      description
      expectsSubmission
      nonDigitalSubmission
      pointsPossible
      courseId
      peerReviews {
        count
        submissionRequired
        pointsPossible
        anonymousReviews
        __typename
      }
      peerReviewSubAssignment {
        dueAt
        unlockAt
        lockAt
        __typename
      }
      submissionsConnection(filter: {userId: $userId}) {
        nodes {
          _id
          submittedAt
          __typename
        }
        __typename
      }
      assessmentRequestsForCurrentUser {
        _id
        available
        workflowState
        createdAt
        rubricAssessment {
          _id
          assessmentRatings {
            _id
            criterion {
              _id
              __typename
            }
            comments
            commentsHtml
            description
            points
            __typename
          }
          __typename
        }
        anonymousId
        anonymizedUser {
          _id
          displayName: shortName
          __typename
        }
        submission {
          _id
          id
          attempt
          body
          submissionType
          url
          submittedAt
          mediaObject {
            _id
            mediaType
            title
            __typename
          }
          attachments {
            _id
            displayName
            mimeClass
            size
            thumbnailUrl
            submissionPreviewUrl
            url
            __typename
          }
          user {
            _id
            __typename
          }
          anonymousId
          __typename
        }
        __typename
      }
      rubric {
        _id
        title
        criteria {
          _id
          description
          longDescription
          points
          criterionUseRange
          ratings {
            _id
            description
            longDescription
            points
            __typename
          }
          ignoreForScoring
          masteryPoints
          learningOutcomeId
          __typename
        }
        freeFormCriterionComments
        hideScoreTotal
        pointsPossible
        ratingOrder
        buttonDisplay
        __typename
      }
      rubricAssociation {
        _id
        hidePoints
        hideScoreTotal
        useForGrading
        __typename
      }
      __typename
    }
  }
"#;

const DOC_REVIEWER_SUBMISSION_PLAIN: &str = r#"
  query GetReviewerSubmission($assignmentId: ID!, $userId: ID!) {
    submission(assignmentId: $assignmentId, userId: $userId) {
      _id
      id
      attempt
      assignedAssessments {
        assetId
        workflowState
        assetSubmissionType
      }
      rubricAssessmentsConnection(filter: {forAttempt: 0}) {
        nodes {
          _id
          assessmentType
          score
          assessor {
            _id
          }
          assessmentRatings {
            _id
            criterion {
              _id
            }
            comments
            commentsHtml
            description
            points
          }
        }
      }
    }
  }
"#;

const DOC_REVIEWER_SUBMISSION_APOLLO: &str = r#"
  query GetReviewerSubmission($assignmentId: ID!, $userId: ID!) {
    submission(assignmentId: $assignmentId, userId: $userId) {
      _id
      id
      attempt
      assignedAssessments {
        assetId
        workflowState
        assetSubmissionType
        __typename
      }
      rubricAssessmentsConnection(filter: {forAttempt: 0}) {
        nodes {
          _id
          assessmentType
          score
          assessor {
            _id
            __typename
          }
          assessmentRatings {
            _id
            criterion {
              _id
              __typename
            }
            comments
            commentsHtml
            description
            points
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_STUDENT_SUBMISSION_COMMENTS_PLAIN: &str = r#"
  query GetStudentSubmissionComments(
    $submissionId: ID!
    $submissionAttempt: Int!
    $cursor: String
    $peerReview: Boolean = false
  ) {
    submissionComments: node(id: $submissionId) {
      ... on Submission {
        commentsConnection(
          last: 20
          before: $cursor
          filter: {forAttempt: $submissionAttempt, peerReview: $peerReview}
        ) {
          pageInfo {
            startCursor
            hasPreviousPage
          }
          nodes {
            ...SubmissionHtmlComment
          }
        }
      }
    }
  }
  fragment SubmissionHtmlComment on SubmissionComment {
    _id
    attachments {
      ...SubmissionCommentFile
    }
    author {
      ...SubmissionCommentAuthor
    }
    htmlComment
    mediaObject {
      ...MediaObject
    }
    read
    updatedAt
  }
  fragment MediaObject on MediaObject {
    id
    _id
    mediaSources {
      ...MediaSource
    }
    mediaTracks {
      ...MediaTrack
    }
    mediaType
    title
  }
  fragment MediaSource on MediaSource {
    height
    src: url
    type: contentType
    width
  }
  fragment MediaTrack on MediaTrack {
    _id
    locale
    content
    kind
  }
  fragment SubmissionCommentAuthor on User {
    avatarUrl
    shortName
  }
  fragment SubmissionCommentFile on File {
    _id
    displayName
    id
    mimeClass
    url
  }
"#;

const DOC_STUDENT_SUBMISSION_COMMENTS_APOLLO: &str = r#"
  query GetStudentSubmissionComments(
    $submissionId: ID!
    $submissionAttempt: Int!
    $cursor: String
    $peerReview: Boolean = false
  ) {
    submissionComments: node(id: $submissionId) {
      ... on Submission {
        commentsConnection(
          last: 20
          before: $cursor
          filter: {forAttempt: $submissionAttempt, peerReview: $peerReview}
        ) {
          pageInfo {
            startCursor
            hasPreviousPage
            __typename
          }
          nodes {
            ...SubmissionHtmlComment
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment SubmissionHtmlComment on SubmissionComment {
    _id
    attachments {
      ...SubmissionCommentFile
      __typename
    }
    author {
      ...SubmissionCommentAuthor
      __typename
    }
    htmlComment
    mediaObject {
      ...MediaObject
      __typename
    }
    read
    updatedAt
    __typename
  }
  fragment MediaObject on MediaObject {
    id
    _id
    mediaSources {
      ...MediaSource
      __typename
    }
    mediaTracks {
      ...MediaTrack
      __typename
    }
    mediaType
    title
    __typename
  }
  fragment MediaSource on MediaSource {
    height
    src: url
    type: contentType
    width
    __typename
  }
  fragment MediaTrack on MediaTrack {
    _id
    locale
    content
    kind
    __typename
  }
  fragment SubmissionCommentAuthor on User {
    avatarUrl
    shortName
    __typename
  }
  fragment SubmissionCommentFile on File {
    _id
    displayName
    id
    mimeClass
    url
    __typename
  }
"#;

const DOC_GRADE_SUMMARY_PLAIN: &str = r#"
  query GetGradeSummary($courseID: ID!, $studentId: ID!) {
    legacyNode(_id: $courseID, type: Course) {
      ... on Course {
        id
        name
        applyGroupWeights
        assignmentGroupsConnection {
          nodes {
            ...AssignmentGroup
          }
        }
        gradingStandard {
          ...GradingStandard
        }
        gradingPeriodsConnection {
          nodes {
            ...GradingPeriod
          }
        }
        relevantGradingPeriodGroup {
          ...GradingPeriodGroup
        }
        usersConnection(filter: {userIds: [$studentId]}) {
          nodes {
            enrollments(courseId: $courseID) {
              grades {
                overrideGrade
              }
            }
          }
        }
      }
    }
  }
  fragment AssignmentGroup on AssignmentGroup {
    _id
    name
    groupWeight
    position
    rules {
      dropHighest
      dropLowest
      neverDrop {
        _id
        name
      }
    }
    gradesConnection {
      nodes {
        currentGrade
        currentScore
        overrideGrade
        overrideScore
      }
    }
  }
  fragment GradingStandard on GradingStandard {
    data {
      letterGrade
      baseValue
    }
    title
  }
  fragment GradingPeriod on GradingPeriod {
    _id
    createdAt
    displayTotals
    closeDate
    title
    weight
    isLast
    id
    startDate
    updatedAt
    endDate
  }
  fragment GradingPeriodGroup on GradingPeriodGroup {
    createdAt
    displayTotals
    enrollmentTermIds
    _id
    id
    title
    updatedAt
    weighted
    gradingPeriodsConnection {
      nodes {
        ...GradingPeriod
      }
    }
  }
"#;

const DOC_GRADE_SUMMARY_APOLLO: &str = r#"
  query GetGradeSummary($courseID: ID!, $studentId: ID!) {
    legacyNode(_id: $courseID, type: Course) {
      ... on Course {
        id
        name
        applyGroupWeights
        assignmentGroupsConnection {
          nodes {
            ...AssignmentGroup
            __typename
          }
          __typename
        }
        gradingStandard {
          ...GradingStandard
          __typename
        }
        gradingPeriodsConnection {
          nodes {
            ...GradingPeriod
            __typename
          }
          __typename
        }
        relevantGradingPeriodGroup {
          ...GradingPeriodGroup
          __typename
        }
        usersConnection(filter: {userIds: [$studentId]}) {
          nodes {
            enrollments(courseId: $courseID) {
              grades {
                overrideGrade
                __typename
              }
              __typename
            }
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment AssignmentGroup on AssignmentGroup {
    _id
    name
    groupWeight
    position
    rules {
      dropHighest
      dropLowest
      neverDrop {
        _id
        name
        __typename
      }
      __typename
    }
    gradesConnection {
      nodes {
        currentGrade
        currentScore
        overrideGrade
        overrideScore
        __typename
      }
      __typename
    }
    __typename
  }
  fragment GradingStandard on GradingStandard {
    data {
      letterGrade
      baseValue
      __typename
    }
    title
    __typename
  }
  fragment GradingPeriod on GradingPeriod {
    _id
    createdAt
    displayTotals
    closeDate
    title
    weight
    isLast
    id
    startDate
    updatedAt
    endDate
    __typename
  }
  fragment GradingPeriodGroup on GradingPeriodGroup {
    createdAt
    displayTotals
    enrollmentTermIds
    _id
    id
    title
    updatedAt
    weighted
    gradingPeriodsConnection {
      nodes {
        ...GradingPeriod
        __typename
      }
      __typename
    }
    __typename
  }
"#;

const DOC_NEXT_SUBMISSION_PLAIN: &str = r#"
  query NextSubmission($submissionID: ID!) {
    node(id: $submissionID) {
      ... on Submission {
        submissionHistoriesConnection(filter: {includeCurrentSubmission: false}, first: 100) {
          nodes {
            ...SubmissionHistory
          }
        }
      }
    }
  }
  fragment SubmissionHistory on SubmissionHistory {
    ...SubmissionInterface
  }
  fragment SubmissionInterface on SubmissionInterface {
    attachment {
      ...SubmissionFile
    }
    attachments {
      ...SubmissionFile
    }
    attempt
    body
    deductedPoints
    enteredGrade
    gradedAnonymously
    hideGradeFromStudent
    extraAttempts
    grade
    gradeHidden
    gradingStatus
    customGradeStatus
    latePolicyStatus
    mediaObject {
      ...MediaObject
    }
    originalityData
    proxySubmitter
    resourceLinkLookupUuid
    score
    state
    sticker
    submissionDraft {
      ...SubmissionDraft
    }
    submissionStatus
    submissionType
    submittedAt
    turnitinData {
      ...TurnitinData
    }
    feedbackForCurrentAttempt
    unreadCommentCount
    url
    assignedAssessments {
      ...AssessmentRequest
    }
  }
  fragment MediaObject on MediaObject {
    id
    _id
    mediaSources {
      ...MediaSource
    }
    mediaTracks {
      ...MediaTrack
    }
    mediaType
    title
  }
  fragment MediaSource on MediaSource {
    height
    src: url
    type: contentType
    width
  }
  fragment MediaTrack on MediaTrack {
    _id
    locale
    content
    kind
  }
  fragment SubmissionFile on File {
    _id
    displayName
    id
    mimeClass
    submissionPreviewUrl(submissionId: $submissionID)
    size
    thumbnailUrl
    url
  }
  fragment SubmissionDraft on SubmissionDraft {
    _id
    activeSubmissionType
    attachments {
      ...SubmissionDraftFile
    }
    body(rewriteUrls: false)
    externalTool {
      ...ExternalTool
    }
    ltiLaunchUrl
    mediaObject {
      ...MediaObject
    }
    meetsMediaRecordingCriteria
    meetsAssignmentCriteria
    meetsBasicLtiLaunchCriteria
    meetsTextEntryCriteria
    meetsUploadCriteria
    meetsUrlCriteria
    meetsStudentAnnotationCriteria
    resourceLinkLookupUuid
    url
  }
  fragment ExternalTool on ExternalTool {
    _id
    description
    name
    settings {
      iconUrl
    }
  }
  fragment SubmissionDraftFile on File {
    _id
    displayName
    mimeClass
    thumbnailUrl
  }
  fragment AssessmentRequest on AssessmentRequest {
    anonymizedUser {
      _id
      displayName: shortName
    }
    anonymousId
    workflowState
    assetSubmissionType
    assetId
  }
  fragment TurnitinData on TurnitinData {
    reportUrl
    score
    status
    state
  }
"#;

const DOC_NEXT_SUBMISSION_APOLLO: &str = r#"
  query NextSubmission($submissionID: ID!) {
    node(id: $submissionID) {
      ... on Submission {
        submissionHistoriesConnection(filter: {includeCurrentSubmission: false}, first: 100) {
          nodes {
            ...SubmissionHistory
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment SubmissionHistory on SubmissionHistory {
    ...SubmissionInterface
    __typename
  }
  fragment SubmissionInterface on SubmissionInterface {
    attachment {
      ...SubmissionFile
      __typename
    }
    attachments {
      ...SubmissionFile
      __typename
    }
    attempt
    body
    deductedPoints
    enteredGrade
    gradedAnonymously
    hideGradeFromStudent
    extraAttempts
    grade
    gradeHidden
    gradingStatus
    customGradeStatus
    latePolicyStatus
    mediaObject {
      ...MediaObject
      __typename
    }
    originalityData
    proxySubmitter
    resourceLinkLookupUuid
    score
    state
    sticker
    submissionDraft {
      ...SubmissionDraft
      __typename
    }
    submissionStatus
    submissionType
    submittedAt
    turnitinData {
      ...TurnitinData
      __typename
    }
    feedbackForCurrentAttempt
    unreadCommentCount
    url
    assignedAssessments {
      ...AssessmentRequest
      __typename
    }
    __typename
  }
  fragment MediaObject on MediaObject {
    id
    _id
    mediaSources {
      ...MediaSource
      __typename
    }
    mediaTracks {
      ...MediaTrack
      __typename
    }
    mediaType
    title
    __typename
  }
  fragment MediaSource on MediaSource {
    height
    src: url
    type: contentType
    width
    __typename
  }
  fragment MediaTrack on MediaTrack {
    _id
    locale
    content
    kind
    __typename
  }
  fragment SubmissionFile on File {
    _id
    displayName
    id
    mimeClass
    submissionPreviewUrl(submissionId: $submissionID)
    size
    thumbnailUrl
    url
    __typename
  }
  fragment SubmissionDraft on SubmissionDraft {
    _id
    activeSubmissionType
    attachments {
      ...SubmissionDraftFile
      __typename
    }
    body(rewriteUrls: false)
    externalTool {
      ...ExternalTool
      __typename
    }
    ltiLaunchUrl
    mediaObject {
      ...MediaObject
      __typename
    }
    meetsMediaRecordingCriteria
    meetsAssignmentCriteria
    meetsBasicLtiLaunchCriteria
    meetsTextEntryCriteria
    meetsUploadCriteria
    meetsUrlCriteria
    meetsStudentAnnotationCriteria
    resourceLinkLookupUuid
    url
    __typename
  }
  fragment ExternalTool on ExternalTool {
    _id
    description
    name
    settings {
      iconUrl
      __typename
    }
    __typename
  }
  fragment SubmissionDraftFile on File {
    _id
    displayName
    mimeClass
    thumbnailUrl
    __typename
  }
  fragment AssessmentRequest on AssessmentRequest {
    anonymizedUser {
      _id
      displayName: shortName
      __typename
    }
    anonymousId
    workflowState
    assetSubmissionType
    assetId
    __typename
  }
  fragment TurnitinData on TurnitinData {
    reportUrl
    score
    status
    state
    __typename
  }
"#;

const DOC_ASSIGNMENT_SCHEDULED_POST: &str = r#"
  query GetAssignmentScheduledPost($assignmentId: ID!) {
    assignment(id: $assignmentId) {
      id: _id
      scheduledPost {
        postCommentsAt
        postGradesAt
      }
    }
  }
"#;

const DOC_GET_RUBRIC_PLAIN: &str = r#"
  query GetRubric(
    $assignmentLid: ID!
    $submissionID: ID!
    $courseID: ID!
    $submissionAttempt: Int!
  ) {
    assignment: legacyNode(_id: $assignmentLid, type: Assignment) {
      ... on Assignment {
        rubric {
          ...Rubric
        }
        rubricAssociation {
          ...RubricAssociation
        }
      }
    }
    submission(id: $submissionID) {
      id
      autoGradeResultPresent
      rubricAssessmentsConnection(filter: {forAttempt: $submissionAttempt}) {
        nodes {
          ...RubricAssessment
        }
      }
    }
  }
  fragment Rubric on Rubric {
    criteria {
      ...RubricCriterion
    }
    _id
    free_form_criterion_comments: freeFormCriterionComments
    hide_score_total: hideScoreTotal
    points_possible: pointsPossible
    ratingOrder
    title
    button_display: buttonDisplay
  }
  fragment RubricCriterion on RubricCriterion {
    _id
    criterion_use_range: criterionUseRange
    description
    ignore_for_scoring: ignoreForScoring
    long_description: longDescription
    mastery_points: masteryPoints
    outcome {
      _id
    }
    points
    ratings {
      ...RubricRating
    }
  }
  fragment RubricRating on RubricRating {
    _id
    description
    long_description: longDescription
    points
    rubricId
  }
  fragment RubricAssessment on RubricAssessment {
    _id
    artifactAttempt
    assessment_type: assessmentType
    assessor {
      _id
      name
      shortName
      enrollments(courseId: $courseID) {
        type
      }
    }
    data: assessmentRatings {
      ...RubricAssessmentRating
    }
    rubric_association: rubricAssociation {
      ...RubricAssociation
    }
    score
  }
  fragment RubricAssessmentRating on RubricAssessmentRating {
    _id
    criterion {
      _id
    }
    comments
    comments_html: commentsHtml
    description
    outcome {
      _id
    }
    points
    artifactAttempt
    rubricAssessmentId
  }
  fragment RubricAssociation on RubricAssociation {
    _id
    hide_points: hidePoints
    hide_score_total: hideScoreTotal
    use_for_grading: useForGrading
  }
"#;

const DOC_GET_RUBRIC_APOLLO: &str = r#"
  query GetRubric(
    $assignmentLid: ID!
    $submissionID: ID!
    $courseID: ID!
    $submissionAttempt: Int!
  ) {
    assignment: legacyNode(_id: $assignmentLid, type: Assignment) {
      ... on Assignment {
        rubric {
          ...Rubric
          __typename
        }
        rubricAssociation {
          ...RubricAssociation
          __typename
        }
        __typename
      }
      __typename
    }
    submission(id: $submissionID) {
      id
      autoGradeResultPresent
      rubricAssessmentsConnection(filter: {forAttempt: $submissionAttempt}) {
        nodes {
          ...RubricAssessment
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment Rubric on Rubric {
    criteria {
      ...RubricCriterion
      __typename
    }
    _id
    free_form_criterion_comments: freeFormCriterionComments
    hide_score_total: hideScoreTotal
    points_possible: pointsPossible
    ratingOrder
    title
    button_display: buttonDisplay
    __typename
  }
  fragment RubricCriterion on RubricCriterion {
    _id
    criterion_use_range: criterionUseRange
    description
    ignore_for_scoring: ignoreForScoring
    long_description: longDescription
    mastery_points: masteryPoints
    outcome {
      _id
      __typename
    }
    points
    ratings {
      ...RubricRating
      __typename
    }
    __typename
  }
  fragment RubricRating on RubricRating {
    _id
    description
    long_description: longDescription
    points
    rubricId
    __typename
  }
  fragment RubricAssessment on RubricAssessment {
    _id
    artifactAttempt
    assessment_type: assessmentType
    assessor {
      _id
      name
      shortName
      enrollments(courseId: $courseID) {
        type
        __typename
      }
      __typename
    }
    data: assessmentRatings {
      ...RubricAssessmentRating
      __typename
    }
    rubric_association: rubricAssociation {
      ...RubricAssociation
      __typename
    }
    score
    __typename
  }
  fragment RubricAssessmentRating on RubricAssessmentRating {
    _id
    criterion {
      _id
      __typename
    }
    comments
    comments_html: commentsHtml
    description
    outcome {
      _id
      __typename
    }
    points
    artifactAttempt
    rubricAssessmentId
    __typename
  }
  fragment RubricAssociation on RubricAssociation {
    _id
    hide_points: hidePoints
    hide_score_total: hideScoreTotal
    use_for_grading: useForGrading
    __typename
  }
"#;

const DOC_COMMENT_BANK_ITEMS_PLAIN: &str = r#"
  query SpeedGraderLegacy_CommentBankItems(
    $userId: ID!
    $query: String
    $first: Int
    $after: String
  ) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        commentBankItemsConnection(query: $query, first: $first, after: $after) {
          nodes {
            comment
            _id
          }
          pageInfo {
            hasNextPage
            endCursor
          }
        }
      }
    }
  }
"#;

const DOC_COMMENT_BANK_ITEMS_APOLLO: &str = r#"
  query SpeedGraderLegacy_CommentBankItems(
    $userId: ID!
    $query: String
    $first: Int
    $after: String
  ) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        commentBankItemsConnection(query: $query, first: $first, after: $after) {
          nodes {
            comment
            _id
            __typename
          }
          pageInfo {
            hasNextPage
            endCursor
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_ACCOUNT_GRADING_STATUS_PLAIN: &str = r#"
  query AccountGradingStatusQuery($accountId: ID!) {
    account(id: $accountId) {
      customGradeStatusesConnection(first: 3) {
        nodes {
          color
          id: _id
          name
          icon
        }
      }
      standardGradeStatusesConnection(first: 6) {
        nodes {
          color
          id: _id
          name
        }
      }
    }
  }
"#;

const DOC_ACCOUNT_GRADING_STATUS_APOLLO: &str = r#"
  query AccountGradingStatusQuery($accountId: ID!) {
    account(id: $accountId) {
      customGradeStatusesConnection(first: 3) {
        nodes {
          color
          id: _id
          name
          icon
          __typename
        }
        __typename
      }
      standardGradeStatusesConnection(first: 6) {
        nodes {
          color
          id: _id
          name
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_ASSIGNED_STUDENTS_PLAIN: &str = r#"
  query GetAssignedStudents($assignmentId: ID!, $filter: AssignedStudentsFilter) {
    assignment(id: $assignmentId) {
      assignedStudents(filter: $filter) {
        nodes {
          _id
          name
          peerReviewStatus {
            mustReviewCount
            completedReviewsCount
          }
        }
      }
    }
  }
"#;

const DOC_ASSIGNED_STUDENTS_APOLLO: &str = r#"
  query GetAssignedStudents($assignmentId: ID!, $filter: AssignedStudentsFilter) {
    assignment(id: $assignmentId) {
      assignedStudents(filter: $filter) {
        nodes {
          _id
          name
          peerReviewStatus {
            mustReviewCount
            completedReviewsCount
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static GradingHashes {
    static H: OnceLock<GradingHashes> = OnceLock::new();
    H.get_or_init(|| GradingHashes {
        course_assignments_asset_reports_plain: doc_hash(
            DOC_COURSE_ASSIGNMENTS_ASSET_REPORTS_PLAIN,
        ),
        course_assignments_asset_reports_apollo: doc_hash(
            DOC_COURSE_ASSIGNMENTS_ASSET_REPORTS_APOLLO,
        ),
        lti_asset_reports_for_student_plain: doc_hash(DOC_LTI_ASSET_REPORTS_FOR_STUDENT_PLAIN),
        lti_asset_reports_for_student_apollo: doc_hash(DOC_LTI_ASSET_REPORTS_FOR_STUDENT_APOLLO),
        gradebook_outcomes: doc_hash(DOC_GRADEBOOK_OUTCOMES),
        gradebook_submissions: doc_hash(DOC_GRADEBOOK_SUBMISSIONS),
        gradebook_assignments: doc_hash(DOC_GRADEBOOK_ASSIGNMENTS),
        gradebook_student: doc_hash(DOC_GRADEBOOK_STUDENT),
        gradebook_submission_comments: doc_hash(DOC_GRADEBOOK_SUBMISSION_COMMENTS),
        peer_review_config_plain: doc_hash(DOC_PEER_REVIEW_CONFIG_PLAIN),
        peer_review_config_apollo: doc_hash(DOC_PEER_REVIEW_CONFIG_APOLLO),
        allocation_rules_plain: doc_hash(DOC_ALLOCATION_RULES_PLAIN),
        allocation_rules_apollo: doc_hash(DOC_ALLOCATION_RULES_APOLLO),
        peer_review_assignment_plain: doc_hash(DOC_PEER_REVIEW_ASSIGNMENT_PLAIN),
        peer_review_assignment_apollo: doc_hash(DOC_PEER_REVIEW_ASSIGNMENT_APOLLO),
        reviewer_submission_plain: doc_hash(DOC_REVIEWER_SUBMISSION_PLAIN),
        reviewer_submission_apollo: doc_hash(DOC_REVIEWER_SUBMISSION_APOLLO),
        student_submission_comments_plain: doc_hash(DOC_STUDENT_SUBMISSION_COMMENTS_PLAIN),
        student_submission_comments_apollo: doc_hash(DOC_STUDENT_SUBMISSION_COMMENTS_APOLLO),
        grade_summary_plain: doc_hash(DOC_GRADE_SUMMARY_PLAIN),
        grade_summary_apollo: doc_hash(DOC_GRADE_SUMMARY_APOLLO),
        next_submission_plain: doc_hash(DOC_NEXT_SUBMISSION_PLAIN),
        next_submission_apollo: doc_hash(DOC_NEXT_SUBMISSION_APOLLO),
        assignment_scheduled_post: doc_hash(DOC_ASSIGNMENT_SCHEDULED_POST),
        get_rubric_plain: doc_hash(DOC_GET_RUBRIC_PLAIN),
        get_rubric_apollo: doc_hash(DOC_GET_RUBRIC_APOLLO),
        comment_bank_items_plain: doc_hash(DOC_COMMENT_BANK_ITEMS_PLAIN),
        comment_bank_items_apollo: doc_hash(DOC_COMMENT_BANK_ITEMS_APOLLO),
        account_grading_status_plain: doc_hash(DOC_ACCOUNT_GRADING_STATUS_PLAIN),
        account_grading_status_apollo: doc_hash(DOC_ACCOUNT_GRADING_STATUS_APOLLO),
        assigned_students_plain: doc_hash(DOC_ASSIGNED_STUDENTS_PLAIN),
        assigned_students_apollo: doc_hash(DOC_ASSIGNED_STUDENTS_APOLLO),
        mark_submission_comments_read_plain: doc_hash(DOC_MARK_SUBMISSION_COMMENTS_READ_PLAIN),
        mark_submission_comments_read_apollo: doc_hash(DOC_MARK_SUBMISSION_COMMENTS_READ_APOLLO),
    })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    match req.op_name {
        "GetCourseAssignmentsAssetReports" => {
            if req.doc_hash == h.course_assignments_asset_reports_plain {
                Some(resolver!(course_assignments_asset_reports, false))
            } else if req.doc_hash == h.course_assignments_asset_reports_apollo {
                Some(resolver!(course_assignments_asset_reports, true))
            } else {
                None
            }
        }
        "LtiAssetReportsForStudent" => {
            if req.doc_hash == h.lti_asset_reports_for_student_plain {
                Some(resolver!(lti_asset_reports_for_student, false))
            } else if req.doc_hash == h.lti_asset_reports_for_student_apollo {
                Some(resolver!(lti_asset_reports_for_student, true))
            } else {
                None
            }
        }
        "GradebookOutcomesQuery" => Some(if req.doc_hash == h.gradebook_outcomes {
            resolver!(gradebook_outcomes)
        } else {
            return None
        }),
        "GradebookSubmissionsQuery" => Some(if req.doc_hash == h.gradebook_submissions {
            resolver!(gradebook_submissions)
        } else {
            return None
        }),
        "GradebookAssignmentsQuery" => Some(if req.doc_hash == h.gradebook_assignments {
            resolver!(gradebook_assignments)
        } else {
            return None
        }),
        "GradebookStudentQuery" => Some(if req.doc_hash == h.gradebook_student {
            resolver!(gradebook_student)
        } else {
            return None
        }),
        "GradebookSubmissionCommentsQuery" => {
            Some(if req.doc_hash == h.gradebook_submission_comments {
                resolver!(gradebook_submission_comments)
            } else {
                return None
            })
        }
        "GetPeerReviewConfiguration" => {
            if req.doc_hash == h.peer_review_config_plain {
                Some(resolver!(peer_review_configuration, false))
            } else if req.doc_hash == h.peer_review_config_apollo {
                Some(resolver!(peer_review_configuration, true))
            } else {
                None
            }
        }
        "GetAllocationRules" => {
            if req.doc_hash == h.allocation_rules_plain {
                Some(resolver!(allocation_rules, false))
            } else if req.doc_hash == h.allocation_rules_apollo {
                Some(resolver!(allocation_rules, true))
            } else {
                None
            }
        }
        "GetPeerReviewAssignment" => {
            if req.doc_hash == h.peer_review_assignment_plain {
                Some(resolver!(peer_review_assignment, false))
            } else if req.doc_hash == h.peer_review_assignment_apollo {
                Some(resolver!(peer_review_assignment, true))
            } else {
                None
            }
        }
        "GetReviewerSubmission" => {
            if req.doc_hash == h.reviewer_submission_plain {
                Some(resolver!(reviewer_submission, false))
            } else if req.doc_hash == h.reviewer_submission_apollo {
                Some(resolver!(reviewer_submission, true))
            } else {
                None
            }
        }
        "GetStudentSubmissionComments" => {
            if req.doc_hash == h.student_submission_comments_plain {
                Some(resolver!(student_submission_comments, false))
            } else if req.doc_hash == h.student_submission_comments_apollo {
                Some(resolver!(student_submission_comments, true))
            } else {
                None
            }
        }
        "GetGradeSummary" => {
            if req.doc_hash == h.grade_summary_plain {
                Some(resolver!(grade_summary, false))
            } else if req.doc_hash == h.grade_summary_apollo {
                Some(resolver!(grade_summary, true))
            } else {
                None
            }
        }
        "NextSubmission" => {
            if req.doc_hash == h.next_submission_plain {
                Some(resolver!(next_submission, false))
            } else if req.doc_hash == h.next_submission_apollo {
                Some(resolver!(next_submission, true))
            } else {
                None
            }
        }
        "GetAssignmentScheduledPost" => Some(if req.doc_hash == h.assignment_scheduled_post {
            resolver!(assignment_scheduled_post)
        } else {
            return None
        }),
        "GetRubric" => {
            if req.doc_hash == h.get_rubric_plain {
                Some(resolver!(get_rubric, false))
            } else if req.doc_hash == h.get_rubric_apollo {
                Some(resolver!(get_rubric, true))
            } else {
                None
            }
        }
        "SpeedGraderLegacy_CommentBankItems" => {
            if req.doc_hash == h.comment_bank_items_plain {
                Some(resolver!(comment_bank_items, false))
            } else if req.doc_hash == h.comment_bank_items_apollo {
                Some(resolver!(comment_bank_items, true))
            } else {
                None
            }
        }
        "AccountGradingStatusQuery" => {
            if req.doc_hash == h.account_grading_status_plain {
                Some(resolver!(account_grading_status, false))
            } else if req.doc_hash == h.account_grading_status_apollo {
                Some(resolver!(account_grading_status, true))
            } else {
                None
            }
        }
        "GetAssignedStudents" => {
            if req.doc_hash == h.assigned_students_plain {
                Some(resolver!(assigned_students, false))
            } else if req.doc_hash == h.assigned_students_apollo {
                Some(resolver!(assigned_students, true))
            } else {
                None
            }
        }
        "MarkSubmissionCommentsRead" => {
            if req.doc_hash == h.mark_submission_comments_read_plain {
                Some(resolver!(mark_submission_comments_read, false))
            } else if req.doc_hash == h.mark_submission_comments_read_apollo {
                Some(resolver!(mark_submission_comments_read, true))
            } else {
                None
            }
        }
        _ => None,
    }
}

// ============================================================================
// Shared helpers
// ============================================================================

fn null_field(req: &GqlRequest, field: &str) -> Outcome {
    let mut data = Map::new();
    data.insert(field.into(), Value::Null);
    Ok(req.call.json(data_response(data)))
}

fn parse_legacy_id(raw: &str) -> Option<i64> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<i64>().ok()
    } else {
        None
    }
}

fn grants_any(
    policy: &Policy<'_>,
    course: &canvas_policy::facts::Course,
    user: Option<UserId>,
    rights: &[&str],
) -> bool {
    rights.iter().any(|r| policy.grants(course, user, r))
}

pub(super) async fn course_feature_enabled(env: &Env<'_>, course_id: i64, flag: &str) -> Result<bool, Fallback> {
    let Some(target) = Target::load(env, ContextRef::Course(course_id))
        .await
        .map_err(super::raised::db_err)?
    else {
        return Ok(false);
    };
    Ok(env.feature_enabled(&target, flag).await.unwrap_or(false))
}

pub(super) fn json_f64(v: Option<f64>) -> Value {
    match v {
        Some(n) => json!(n),
        None => Value::Null,
    }
}

pub(super) fn filter_submission_types(raw: Option<&str>) -> Vec<Value> {
    let Some(s) = raw.filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let present: HashSet<&str> = s.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    SUBMISSION_TYPES
        .iter()
        .filter(|&&t| present.contains(t))
        .map(|&t| Value::String(t.to_string()))
        .collect()
}

pub(super) fn expects_submission(submission_types: Option<&str>) -> bool {
    let Some(st) = submission_types.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    !matches!(st, "on_paper" | "external_tool" | "none" | "not_graded" | "wiki_page")
}

fn submission_late(s: &ggdb::GradebookSubmissionRow) -> bool {
    if s.excused || s.custom_grade_status_id.is_some() {
        return false;
    }
    if let Some(lps) = s.late_policy_status.as_deref().filter(|v| !v.is_empty()) {
        return lps == "late";
    }
    match (s.submitted_at, s.cached_due_date) {
        (Some(sub_at), Some(due)) => sub_at > due,
        _ => false,
    }
}

fn submission_missing(s: &ggdb::GradebookSubmissionRow, now: NaiveDateTime) -> bool {
    if s.excused || s.custom_grade_status_id.is_some() {
        return false;
    }
    if s.grader_id.is_some() && s.late_policy_status.as_deref().is_none_or(str::is_empty) {
        return false;
    }
    if let Some(lps) = s.late_policy_status.as_deref().filter(|v| !v.is_empty()) {
        return lps == "missing";
    }
    if s.submitted_at.is_some() {
        return false;
    }
    let past_due = s.cached_due_date.is_some_and(|due| now > due);
    if !past_due {
        return false;
    }
    s.cached_quiz_lti || s.asgn_quiz_lti || expects_submission(s.asgn_submission_types.as_deref())
}

fn hide_grade_from_student(s: &ggdb::GradebookSubmissionRow, post_manually: bool) -> bool {
    if post_manually {
        s.posted_at.is_none()
    } else {
        let graded_or_resubmitted = s.workflow_state == "graded"
            || (s.workflow_state == "submitted" && s.graded_at.is_some());
        graded_or_resubmitted && s.posted_at.is_none()
    }
}

fn parse_outcome_criterion(data: Option<&str>) -> Result<(Option<f64>, Option<f64>, Vec<Value>), Fallback> {
    let default_ratings = || {
        vec![
            json!({"mastery": false, "points": 5.0, "description": "Exceeds Expectations"}),
            json!({"mastery": false, "points": 3.0, "description": "Meets Expectations"}),
            json!({"mastery": false, "points": 0.0, "description": "Does Not Meet Expectations"}),
        ]
    };
    let Some(raw) = data.filter(|s| !s.trim().is_empty()) else {
        return Ok((Some(3.0), Some(5.0), default_ratings()));
    };
    let doc = crate::api::raised::yaml(raw)?;
    let Some(crit) = doc.get("rubric_criterion") else {
        return Ok((Some(3.0), Some(5.0), default_ratings()));
    };
    let mastery_points = crit.get("mastery_points").and_then(Yaml::as_f64);
    let points_possible = crit.get("points_possible").and_then(Yaml::as_f64);
    let mut ratings = Vec::new();
    if let Some(arr) = crit.get("ratings").and_then(Yaml::as_array) {
        for r in arr {
            let mastery = r.get("mastery").and_then(Yaml::as_bool).unwrap_or(false);
            let points = r.get("points").and_then(Yaml::as_f64).unwrap_or(0.0);
            let description = r
                .get("description")
                .and_then(Yaml::as_str)
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null);
            let mut rm = Map::new();
            rm.insert("mastery".into(), Value::Bool(mastery));
            rm.insert("points".into(), json!(points));
            rm.insert("description".into(), description);
            ratings.push(Value::Object(rm));
        }
    }
    Ok((mastery_points, points_possible, ratings))
}

// ============================================================================
// 1. GetCourseAssignmentsAssetReports
// ============================================================================

async fn course_assignments_asset_reports(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_course_id) = var_id(&req.variables, "courseID") else {
        return super::variables::required_variable(req, "courseID");
    };
    let Some(raw_student_id) = var_id(&req.variables, "studentId") else {
        return super::variables::required_variable(req, "studentId");
    };
    let Some(course_id) = parse_legacy_id(&raw_course_id) else {
        return null_field(req, "legacyNode");
    };
    let student_id_opt = parse_legacy_id(&raw_student_id);
    // an `ID`, already coerced; non-numeric casts to 0 in SQL (`where(grading_period_id:)`)
    let grading_period_id = match var_id(&req.variables, "gradingPeriodID") {
        None => None,
        Some(s) if s.is_empty() => None,
        Some(s) => Some(parse_legacy_id(&s).unwrap_or(0)),
    };
    let after = var_str(&req.variables, "after");

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "legacyNode");
    };

    let mut users = vec![UserId(req.user_id)];
    if let Some(sid) = student_id_opt
        && sid != req.user_id
    {
        users.push(UserId(sid));
    }
    let scope = GroupScope {
        users,
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (
        can_read_course,
        can_read_roster,
        can_admin_vis,
        can_admin_or_manage_grades,
        can_manage_or_view_grades,
        can_read_grades,
        scoped_can_see_unpublished,
        scoped_is_teacher_role,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false, false, false, false, false, false);
            };
            let cur = Some(UserId(req.user_id));
            let stu = student_id_opt.map(UserId);
            let r = p.grants(c, cur, "read");
            let rr = p.grants(c, cur, "read_roster");
            let adm = grants_any(
                &p,
                c,
                cur,
                &[
                    "read_as_admin",
                    "view_all_grades",
                    "manage_grades",
                    "manage_students",
                    "allow_course_admin_actions",
                ],
            );
            let amg = grants_any(&p, c, cur, &["read_as_admin", "manage_grades"]);
            let mvg = grants_any(&p, c, cur, &["manage_grades", "view_all_grades"]);
            let rg = p.grants(c, cur, "read_grades");
            let unpub = grants_any(
                &p,
                c,
                stu,
                &[
                    "read_as_admin",
                    "manage_assignments_add",
                    "manage_assignments_edit",
                    "manage_assignments_delete",
                ],
            );
            let teacher = grants_any(
                &p,
                c,
                stu,
                &[
                    "read_as_admin",
                    "manage_grades",
                    "manage_assignments_add",
                    "manage_assignments_edit",
                    "manage_assignments_delete",
                    "manage_course_content_add",
                    "manage_course_content_edit",
                    "manage_course_content_delete",
                ],
            );
            (r, rr, adm, amg, mvg, rg, unpub, teacher)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read_course {
        return null_field(req, "legacyNode");
    }

    let Some(student_id) = student_id_opt else {
        return Ok(req.call.error(crate::api::ApiError::NotFound));
    };
    if student_id != req.user_id
        && !ggdb::user_exists(pool, student_id)
            .await
            .map_err(super::raised::db_err)?
    {
        return Ok(req.call.error(crate::api::ApiError::NotFound));
    }

    let is_observer_of_student = if student_id != req.user_id && !can_admin_or_manage_grades {
        ggdb::observer_can_view_student(pool, course.id, req.user_id, student_id)
            .await
            .map_err(super::raised::db_err)?
    } else {
        false
    };
    let can_read_scoped =
        student_id == req.user_id || can_admin_or_manage_grades || is_observer_of_student;

    let assignments = if !can_read_scoped {
        Vec::new()
    } else {
        let hide_in_gb = if let Some(sa_id) = env.site_admin_id {
            let sa_target = Target::account(&env, sa_id)
                .await
                .map_err(super::raised::db_err)?;
            env.feature_enabled(&sa_target, "hide_zero_point_quizzes_option")
                .await
                .unwrap_or(false)
        } else {
            false
        };

        let mut list = ggdb::course_assignments_for_asset_reports(
            pool,
            course.id,
            !scoped_can_see_unpublished,
            hide_in_gb,
            grading_period_id,
        )
        .await
        .map_err(super::raised::db_err)?;

        if !scoped_is_teacher_role
            && ggdb::course_includes_user(pool, course.id, student_id)
                .await
                .map_err(super::raised::db_err)?
        {
            if list.iter().any(|a| a.only_visible_to_overrides)
                || ggdb::course_has_module_or_cr_overrides(pool, course.id)
                    .await
                    .map_err(super::raised::db_err)?
            {
                // `AssignmentVisibilityService`: module overrides reach quizzes and
                // graded discussions through their own module items
                let visible_ids = canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course.id, &[student_id])
                    .await
                    .map_err(super::raised::db_err)?;
                list.retain(|a| visible_ids.contains(&a.id));
            }
        }
        list
    };

    let page = paginate_connection(&assignments, None, after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_asgn_ids: Vec<i64> = page.edges.iter().map(|(_, a)| a.id).collect();

    let root_target = Target::account(&env, course.root_account_id)
        .await
        .map_err(super::raised::db_err)?;
    let lti_enabled = env
        .feature_enabled(&root_target, "lti_asset_processor")
        .await
        .unwrap_or(false);
    let lti_disc_enabled = if lti_enabled {
        env.feature_enabled(&root_target, "lti_asset_processor_discussions")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let mut subs_by_asgn: HashMap<i64, Vec<ggdb::AssetReportSubmissionRow>> = HashMap::new();
    if !page_asgn_ids.is_empty() {
        let is_part_obs = if !can_manage_or_view_grades {
            ggdb::is_participating_observer(pool, course.id, req.user_id)
                .await
                .map_err(super::raised::db_err)?
        } else {
            false
        };

        let can_see_student_subs = if can_manage_or_view_grades || is_part_obs {
            let vis = super::helpers::EnrollmentVisibility::load(
                pool,
                course.id,
                req.user_id,
                can_read_roster,
                can_admin_vis,
            )
            .await?;
            gdb::course_current_user_enrollments(pool, course.id)
                .await
                .map_err(super::raised::db_err)?
                .into_iter()
                .any(|e| {
                    e.id == student_id
                        && vis.user_scope_admits(
                            e.course_section_id,
                            &e.enrollment_type,
                            &e.workflow_state,
                            e.id,
                        )
                })
        } else if can_read_grades {
            student_id == req.user_id
        } else {
            false
        };

        if can_see_student_subs {
            let subs =
                ggdb::submissions_for_assignments_and_user(pool, &page_asgn_ids, student_id)
                    .await
                    .map_err(super::raised::db_err)?;
            for s in subs {
                subs_by_asgn.entry(s.assignment_id).or_default().push(s);
            }
        }
    }

    let mut processors = if lti_enabled {
        super::assets::processors(req, &page_asgn_ids, with_typename, false).await?
    } else {
        HashMap::new()
    };
    let submission_ids: Vec<i64> = subs_by_asgn.values().flatten().map(|s| s.id).collect();
    let rows = if lti_enabled {
        canvas_db::graphql_reads::lti_asset_reports_for_submissions(pool, &submission_ids, !can_manage_or_view_grades)
            .await.map_err(super::raised::db_err)?
    } else {
        Vec::new()
    };
    let mut reports = HashMap::<i64, Vec<_>>::new();
    for row in &rows {
        reports.entry(row.submission_id).or_default().push(row);
    }

    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, a)| {
            let proc_conn = if !lti_enabled {
                Value::Null
            } else {
                super::assets::processor_connection(processors.remove(&a.id), with_typename)
            };

            let sub_nodes: Vec<Value> = subs_by_asgn
                .get(&a.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
                .iter()
                .map(|s| {
                    let disc_blocked = s.submission_type.as_deref() == Some("discussion_topic")
                        && !lti_disc_enabled;
                    let reports_conn = if !lti_enabled || disc_blocked {
                        Value::Null
                    } else {
                        super::assets::reports(
                            reports.get(&s.id).into_iter().flatten().copied(),
                            !can_manage_or_view_grades, super::assets::View::Course, with_typename,
                        )
                    };

                    let mut sm = Map::new();
                    sm.insert("_id".into(), Value::String(s.id.to_string()));
                    sm.insert(
                        "submissionType".into(),
                        s.submission_type
                            .clone()
                            .map(Value::String)
                            .unwrap_or(Value::Null),
                    );
                    sm.insert("ltiAssetReportsConnection".into(), reports_conn);
                    if with_typename {
                        sm.insert("__typename".into(), Value::String("Submission".into()));
                    }
                    Value::Object(sm)
                })
                .collect();

            let mut sub_conn = Map::new();
            sub_conn.insert("nodes".into(), Value::Array(sub_nodes));
            if with_typename {
                sub_conn.insert(
                    "__typename".into(),
                    Value::String("SubmissionConnection".into()),
                );
            }

            let mut am = Map::new();
            am.insert("_id".into(), Value::String(a.id.to_string()));
            am.insert(
                "name".into(),
                a.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            am.insert("ltiAssetProcessorsConnection".into(), proc_conn);
            am.insert("submissionsConnection".into(), Value::Object(sub_conn));
            if with_typename {
                am.insert("__typename".into(), Value::String("Assignment".into()));
            }
            Value::Object(am)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    pi.insert("hasPreviousPage".into(), Value::Bool(page.has_previous_page));
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "startCursor".into(),
        page.start_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    if with_typename {
        pi.insert("__typename".into(), Value::String("PageInfo".into()));
    }

    let mut a_conn = Map::new();
    a_conn.insert("nodes".into(), Value::Array(nodes));
    a_conn.insert("pageInfo".into(), Value::Object(pi));
    if with_typename {
        a_conn.insert(
            "__typename".into(),
            Value::String("AssignmentConnection".into()),
        );
    }

    let mut course_obj = Map::new();
    course_obj.insert("assignmentsConnection".into(), Value::Object(a_conn));
    if with_typename {
        course_obj.insert("__typename".into(), Value::String("Course".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(course_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 2. LtiAssetReportsForStudent
// ============================================================================

async fn lti_asset_reports_for_student(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_sub_id) = var_id(&req.variables, "submissionId") else {
        return super::variables::required_variable(req, "submissionId");
    };
    let sub_id = match super::helpers::root_id_arg(req, &raw_sub_id, "Submission", "submission").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = ggdb::find_submission_with_assignment_for_lti(pool, sub_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "submission");
    };
    if row.assignment_context_type != "Course" {
        return null_field(req, "submission");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(row.assignment_context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        submissions: vec![row.submission_id],
        assignments: vec![row.assignment_id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read_sub, is_grader) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let s_read = facts
                .coursework
                .submissions
                .get(&row.submission_id)
                .is_some_and(|s| p.grants(s, u, "read"));
            let g = facts
                .courses
                .get(&CourseId(row.assignment_context_id))
                .is_some_and(|c| {
                    p.grants(c, u, "manage_grades") || p.grants(c, u, "view_all_grades")
                });
            (s_read, g)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read_sub {
        return null_field(req, "submission");
    }

    let root_target = Target::account(&env, row.assignment_root_account_id)
        .await
        .map_err(super::raised::db_err)?;
    let lti_enabled = env
        .feature_enabled(&root_target, "lti_asset_processor")
        .await
        .unwrap_or(false);
    let disc_blocked = row.submission_type.as_deref() == Some("discussion_topic")
        && !env
            .feature_enabled(&root_target, "lti_asset_processor_discussions")
            .await
            .unwrap_or(false);

    let reports_conn = if !lti_enabled || disc_blocked {
        Value::Null
    } else {
        let rows = canvas_db::graphql_reads::lti_asset_reports_for_submissions(pool, &[row.submission_id], !is_grader)
            .await.map_err(super::raised::db_err)?;
        super::assets::reports(rows.iter(), !is_grader, super::assets::View::Student, with_typename)
    };

    let proc_conn = if lti_enabled {
        let mut processors = super::assets::processors(req, &[row.assignment_id], with_typename, false).await?;
        super::assets::processor_connection(processors.remove(&row.assignment_id), with_typename)
    } else {
        Value::Null
    };

    let mut asgn_obj = Map::new();
    asgn_obj.insert(
        "name".into(),
        row.assignment_title
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    asgn_obj.insert("ltiAssetProcessorsConnection".into(), proc_conn);
    if with_typename {
        asgn_obj.insert("__typename".into(), Value::String("Assignment".into()));
    }

    let mut sub_obj = Map::new();
    sub_obj.insert("ltiAssetReportsConnection".into(), reports_conn);
    sub_obj.insert("assignment".into(), Value::Object(asgn_obj));
    if with_typename {
        sub_obj.insert("__typename".into(), Value::String("Submission".into()));
    }

    let mut data = Map::new();
    data.insert("submission".into(), Value::Object(sub_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 3. GradebookOutcomesQuery
// ============================================================================

pub(super) async fn gradebook_outcomes(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let cursor = var_str(&req.variables, "cursor");

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "course");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "course");
    }

    let root_group_id = ggdb::find_course_root_outcome_group_id(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
    let rows = if let Some(root_group_id) = root_group_id {
        ggdb::course_root_group_outcomes(pool, root_group_id)
            .await
            .map_err(super::raised::db_err)?
    } else {
        Vec::new()
    };

    let root_target = Target::account(&env, course.root_account_id)
        .await
        .map_err(super::raised::db_err)?;
    let account_mastery_scales = env
        .feature_enabled(&root_target, "account_level_mastery_scales")
        .await
        .unwrap_or(false);

    let page = paginate_connection(&rows, Some(100), cursor, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, o) in page.edges {
        let mut m = Map::new();
        m.insert("id".into(), Value::String(o.id.to_string()));
        m.insert("assessed".into(), Value::Bool(o.assessed));
        if account_mastery_scales {
            m.insert("calculationInt".into(), Value::Null);
            m.insert("calculationMethod".into(), Value::Null);
            m.insert(
                "description".into(),
                o.description.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert(
                "displayName".into(),
                o.display_name.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("masteryPoints".into(), Value::Null);
            m.insert("pointsPossible".into(), Value::Null);
            m.insert("title".into(), Value::String(o.short_description.clone()));
            m.insert("ratings".into(), Value::Null);
        } else {
            let (mastery_points, points_possible, ratings) =
                parse_outcome_criterion(o.data.as_deref())?;
            m.insert(
                "calculationInt".into(),
                o.calculation_int.map(|v| json!(v)).unwrap_or(Value::Null),
            );
            m.insert(
                "calculationMethod".into(),
                o.calculation_method
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            m.insert(
                "description".into(),
                o.description.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert(
                "displayName".into(),
                o.display_name.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("masteryPoints".into(), json_f64(mastery_points));
            m.insert("pointsPossible".into(), json_f64(points_possible));
            m.insert("title".into(), Value::String(o.short_description.clone()));
            m.insert("ratings".into(), Value::Array(ratings));
        }
        nodes.push(Value::Object(m));
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut outcomes = Map::new();
    outcomes.insert("nodes".into(), Value::Array(nodes));
    outcomes.insert("pageInfo".into(), Value::Object(pi));

    if root_group_id.is_none() {
        // `course.root_outcome_group` is `find_or_create_root(course, true)`:
        // Rails creates the (empty) root group. Last, so nothing falls back after it.
        super::ops_inbox_outcomes::find_or_create_root_outcome_group(
            req,
            Some(("Course", course.id)),
            course.name.as_deref().unwrap_or("ROOT"),
            course.root_account_id,
        )
        .await?;
    }

    let mut rog = Map::new();
    rog.insert("outcomes".into(), Value::Object(outcomes));
    let mut c_obj = Map::new();
    c_obj.insert("rootOutcomeGroup".into(), Value::Object(rog));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(c_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 4. GradebookSubmissionsQuery
// ============================================================================

pub(super) async fn gradebook_submissions(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let cursor = var_str(&req.variables, "cursor");

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "course");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_manage_grades, can_view_all_grades, can_read_grades) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false, false);
            };
            let u = Some(UserId(req.user_id));
            (
                p.grants(c, u, "read"),
                p.grants(c, u, "manage_grades"),
                p.grants(c, u, "view_all_grades"),
                p.grants(c, u, "read_grades"),
            )
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "course");
    }
    let can_manage_or_view = can_manage_grades || can_view_all_grades;

    let allowed_user_ids = if can_manage_or_view {
        // `CourseVisibleStudentUserIdsLoader`; managing or viewing grades is an admin right
        let vis = super::helpers::EnrollmentVisibility::load(pool, course.id, req.user_id, false, true).await?;
        let mut ids = vis.visible_student_user_ids(pool, course.id).await?;
        ids.sort_unstable();
        ids.dedup();
        ids
    } else if can_read_grades {
        vec![req.user_id]
    } else {
        Vec::new()
    };

    let include_pr =
        course_feature_enabled(&env, course.id, "peer_review_allocation_and_grading").await?;

    let rows = ggdb::gradebook_course_submissions(pool, course.id, &allowed_user_ids, include_pr)
        .await
        .map_err(super::raised::db_err)?;
    let page = submission_page(pool, course.id, &allowed_user_ids, include_pr, cursor, &rows).await?;

    let sub_asgn_subs_map = checkpoint_submissions(req, &page).await?;
    let honor_anon = if let Some(sa_id) = env.site_admin_id {
        let sa_target = Target::account(&env, sa_id)
            .await
            .map_err(super::raised::db_err)?;
        env.feature_enabled(&sa_target, "graphql_honor_anonymous_grading")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let page_asgn_ids: Vec<i64> = page
        .edges
        .iter()
        .map(|(_, s)| s.assignment_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let anon_check_ids: Vec<i64> = if honor_anon {
        page.edges
            .iter()
            .filter(|(_, s)| s.asgn_anonymous_grading && !s.asgn_moderated_grading)
            .map(|(_, s)| s.assignment_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect()
    } else {
        Vec::new()
    };
    let unposted_anon: HashSet<i64> = ggdb::unposted_anonymous_assignment_ids(pool, &anon_check_ids)
        .await
        .map_err(super::raised::db_err)?
        .into_iter()
        .collect();

    let (course_post_manually, asgn_post_manually) = if !can_manage_or_view && !page_asgn_ids.is_empty() {
        let pps = ggdb::course_post_policies(pool, course.id, &page_asgn_ids)
            .await
            .map_err(super::raised::db_err)?;
        let mut c_pm = false;
        let mut map = HashMap::new();
        for pp in pps {
            match pp.assignment_id {
                Some(aid) => {
                    map.insert(aid, pp.post_manually);
                }
                None => c_pm = pp.post_manually,
            }
        }
        (c_pm, map)
    } else {
        (false, HashMap::new())
    };

    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, s)| {
            let anonymize = s.asgn_anonymous_grading
                && (if s.asgn_moderated_grading {
                    s.asgn_grades_published_at.is_none()
                } else {
                    unposted_anon.contains(&s.assignment_id)
                });
            let hide_user = honor_anon
                && ((s.user_id != req.user_id
                    && (anonymize || super::helpers::anonymous_participants(s.asgn_settings.as_deref())))
                    || (s.asgn_anonymous_peer_reviews
                        && s.user_id != req.user_id
                        && !can_view_all_grades));
            let pm = asgn_post_manually
                .get(&s.assignment_id)
                .copied()
                .unwrap_or(course_post_manually);
            let can_read_grade =
                can_manage_or_view || (s.user_id == req.user_id && !hide_grade_from_student(s, pm));

            let mut m = Map::new();
            m.insert(
                "grade".into(),
                if can_read_grade {
                    s.grade.clone().map(Value::String).unwrap_or(Value::Null)
                } else {
                    Value::Null
                },
            );
            m.insert("id".into(), Value::String(s.id.to_string()));
            m.insert(
                "score".into(),
                if can_read_grade {
                    json_f64(s.score)
                } else {
                    Value::Null
                },
            );
            m.insert("assignmentId".into(), Value::String(s.assignment_id.to_string()));
            m.insert(
                "redoRequest".into(),
                s.redo_request.map(Value::Bool).unwrap_or(Value::Null),
            );
            m.insert("submittedAt".into(), opt_iso8601(s.submitted_at));
            m.insert(
                "userId".into(),
                if hide_user {
                    Value::Null
                } else {
                    Value::String(s.user_id.to_string())
                },
            );
            m.insert("state".into(), Value::String(s.workflow_state.clone()));
            m.insert(
                "gradingPeriodId".into(),
                s.grading_period_id
                    .map(|id| Value::String(id.to_string()))
                    .unwrap_or(Value::Null),
            );
            m.insert("excused".into(), Value::Bool(s.excused));
            let sub_asgn_val = if s.asgn_has_sub_assignments {
                let list = sub_asgn_subs_map
                    .get(&(s.assignment_id, s.user_id))
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                Value::Array(
                    list.iter()
                        .map(|sr| build_sub_assignment_submission_json(sr, can_manage_or_view, req.user_id, pm))
                        .collect(),
                )
            } else {
                Value::Null
            };
            m.insert("subAssignmentSubmissions".into(), sub_asgn_val);
            Value::Object(m)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut c_obj = Map::new();
    c_obj.insert("submissionsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(c_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 5. GradebookAssignmentsQuery
// ============================================================================

async fn gradebook_assignments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let cursor = var_str(&req.variables, "cursor");

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "course");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_see_unpublished, is_teacher_role) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false);
            };
            let u = Some(UserId(req.user_id));
            let r = p.grants(c, u, "read");
            let unpub = grants_any(
                &p,
                c,
                u,
                &[
                    "read_as_admin",
                    "manage_assignments_add",
                    "manage_assignments_edit",
                    "manage_assignments_delete",
                ],
            );
            let teacher = grants_any(
                &p,
                c,
                u,
                &[
                    "read_as_admin",
                    "manage_grades",
                    "manage_assignments_add",
                    "manage_assignments_edit",
                    "manage_assignments_delete",
                    "manage_course_content_add",
                    "manage_course_content_edit",
                    "manage_course_content_delete",
                ],
            );
            (r, unpub, teacher)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "course");
    }

    // `filter: {gradingPeriodId: null}` lists every assignment; grading periods
    // only feed `inClosedGradingPeriod`.
    let has_grading_periods = ggdb::course_has_active_grading_periods(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;

    let hide_in_gb = if let Some(sa_id) = env.site_admin_id {
        let sa_target = Target::account(&env, sa_id)
            .await
            .map_err(super::raised::db_err)?;
        env.feature_enabled(&sa_target, "hide_zero_point_quizzes_option")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let mut rows = ggdb::gradebook_course_assignments(pool, course.id, !can_see_unpublished, hide_in_gb)
        .await
        .map_err(super::raised::db_err)?;

    if !is_teacher_role
        && (rows.iter().any(|a| a.only_visible_to_overrides)
            || ggdb::course_has_module_or_cr_overrides(pool, course.id)
                .await
                .map_err(super::raised::db_err)?)
    {
        // `DifferentiableAssignment.scope_filter`: the viewer and, for an
        // observer, their students; module overrides reach quizzes and
        // graded discussions through their own module items
        if let Some(ids) = super::ops_modules::da_filter_user_ids(req, &facts, course.id).await? {
            let visible_ids = canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course.id, &ids)
                .await
                .map_err(super::raised::db_err)?;
            rows.retain(|a| visible_ids.contains(&a.id));
        }
    }

    let page = paginate_connection(&rows, Some(100), cursor, None, None, DEFAULT_MAX_PAGE_SIZE);

    // `AbstractAssignment#in_closed_grading_period?` for the page.
    let closed_gp_ids: HashSet<i64> = if has_grading_periods {
        let cw_scope = CourseworkScope {
            assignments: page.edges.iter().map(|(_, a)| a.id).collect(),
            ..Default::default()
        };
        coursework_facts::load(pool, &mut facts, &cw_scope)
            .await
            .map_err(super::raised::db_err)?;
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                page.edges
                    .iter()
                    .filter(|(_, a)| {
                        facts
                            .coursework
                            .assignments
                            .get(&a.id)
                            .is_some_and(|pa| p.assignment_in_closed_grading_period(pa))
                    })
                    .map(|(_, a)| a.id)
                    .collect()
            })
            .await
            .map_err(super::raised::db_err)?
    } else {
        HashSet::new()
    };

    let pr_enabled =
        course_feature_enabled(&env, course.id, "peer_review_allocation_and_grading").await?;
    let acct_target = Target::account(&env, course.account_id)
        .await
        .map_err(super::raised::db_err)?;
    let checkpoints_enabled = env
        .feature_enabled(&acct_target, "discussion_checkpoints")
        .await
        .unwrap_or(false);

    let cp_parent_ids: Vec<i64> = if checkpoints_enabled {
        page.edges
            .iter()
            .filter(|(_, a)| a.has_sub_assignments)
            .map(|(_, a)| a.id)
            .collect()
    } else {
        Vec::new()
    };
    let cp_rows = ggdb::checkpoints_for_assignments(pool, &cp_parent_ids)
        .await
        .map_err(super::raised::db_err)?;
    let cp_ids: Vec<i64> = cp_rows.iter().map(|c| c.id).collect();
    let cp_with_ov: HashSet<i64> = ggdb::assignments_with_active_overrides(pool, &cp_ids)
        .await
        .map_err(super::raised::db_err)?
        .into_iter()
        .collect();
    let cp_ov_dates: HashMap<i64, (Option<crate::time_parse::WideTime>, Option<crate::time_parse::WideTime>, Option<crate::time_parse::WideTime>)> =
        if !cp_with_ov.is_empty() {
            let cw_scope = CourseworkScope {
                assignments: cp_with_ov.iter().copied().collect(),
                ..Default::default()
            };
            coursework_facts::load(pool, &mut facts, &cw_scope)
                .await
                .map_err(super::raised::db_err)?;
            flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    let u = Some(UserId(req.user_id));
                    let mut m = HashMap::new();
                    for &cid in &cp_with_ov {
                        if let Some(a) = facts.coursework.assignments.get(&cid) {
                            m.insert(cid, p.assignment_overridden_dates(a, u));
                        }
                    }
                    m
                })
                .await
                .map_err(super::raised::db_err)?
        } else {
            HashMap::new()
        };
    let mut cps_by_parent: HashMap<i64, Vec<Value>> = HashMap::new();
    for cp in &cp_rows {
        let (unlock_at, lock_at, due_at) = cp_ov_dates
            .get(&cp.id)
            .copied()
            .unwrap_or((cp.unlock_at.map(Into::into), cp.lock_at.map(Into::into), cp.due_at.map(Into::into)));
        let mut cm = Map::new();
        cm.insert("unlockAt".into(), opt_iso8601(unlock_at));
        cm.insert("lockAt".into(), opt_iso8601(lock_at));
        cm.insert("dueAt".into(), opt_iso8601(due_at));
        cm.insert(
            "name".into(),
            cp.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        cm.insert("pointsPossible".into(), json!(cp.points_possible));
        cm.insert("tag".into(), Value::String(cp.sub_assignment_tag.clone()));
        cps_by_parent
            .entry(cp.parent_assignment_id)
            .or_default()
            .push(Value::Object(cm));
    }

    let pr_parent_ids: Vec<i64> = if pr_enabled {
        page.edges
            .iter()
            .filter(|(_, a)| a.peer_reviews)
            .map(|(_, a)| a.id)
            .collect()
    } else {
        Vec::new()
    };
    let pr_subs = ggdb::peer_review_sub_assignments_for_parents(pool, &pr_parent_ids)
        .await
        .map_err(super::raised::db_err)?;
    let pr_sub_by_parent: HashMap<i64, &ggdb::GradebookAssignmentRow> = pr_subs
        .iter()
        .filter_map(|s| s.parent_assignment_id.map(|pid| (pid, s)))
        .collect();

    let mut all_ids: Vec<i64> = page.edges.iter().map(|(_, a)| a.id).collect();
    for s in &pr_subs {
        all_ids.push(s.id);
    }

    // Resolve overridden `dueAt` for assignments/sub-assignments with active overrides.
    let with_overrides: Vec<i64> = ggdb::assignments_with_active_overrides(pool, &all_ids)
        .await
        .map_err(super::raised::db_err)?;
    let overridden_due: HashMap<i64, Option<crate::time_parse::WideTime>> = if !with_overrides.is_empty() {
        let missing_ids: Vec<i64> = with_overrides
            .iter()
            .copied()
            .filter(|id| !facts.coursework.assignments.contains_key(id))
            .collect();
        if !missing_ids.is_empty() {
            let ov_scope = CourseworkScope {
                assignments: missing_ids,
                ..Default::default()
            };
            coursework_facts::load(pool, &mut facts, &ov_scope)
                .await
                .map_err(super::raised::db_err)?;
        }
        let u = Some(UserId(req.user_id));
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                with_overrides
                    .iter()
                    .filter_map(|&id| {
                        facts
                            .coursework
                            .assignments
                            .get(&id)
                            .map(|af| (id, p.assignment_overridden_dates(af, u).2))
                    })
                    .collect()
            })
            .await
            .map_err(super::raised::db_err)?
    } else {
        HashMap::new()
    };

    let submitted_ids: HashSet<i64> = ggdb::assignments_with_submitted_submissions(pool, &all_ids)
        .await
        .map_err(super::raised::db_err)?
        .into_iter()
        .collect();

    let anon_ids: Vec<i64> = page
        .edges
        .iter()
        .map(|(_, a)| *a)
        .chain(pr_subs.iter())
        .filter(|a| a.anonymous_grading && !a.moderated_grading)
        .map(|a| a.id)
        .collect();
    let unposted_anon: HashSet<i64> = ggdb::unposted_anonymous_assignment_ids(pool, &anon_ids)
        .await
        .map_err(super::raised::db_err)?
        .into_iter()
        .collect();

    let pps = ggdb::course_post_policies(pool, course.id, &all_ids)
        .await
        .map_err(super::raised::db_err)?;
    let mut course_pm = false;
    let mut asgn_pm: HashMap<i64, bool> = HashMap::new();
    for pp in pps {
        match pp.assignment_id {
            Some(aid) => {
                asgn_pm.insert(aid, pp.post_manually);
            }
            None => course_pm = pp.post_manually,
        }
    }

    let origin = &req.call.origin;
    let build_asgn = |a: &ggdb::GradebookAssignmentRow, is_pr_sub: bool| -> Map<String, Value> {
        let grades_published = !a.moderated_grading || a.grades_published_at.is_some();
        let anonymize_students = a.anonymous_grading
            && (if a.moderated_grading {
                !grades_published
            } else {
                unposted_anon.contains(&a.id)
            });
        let grading_type = a
            .grading_type
            .as_deref()
            .filter(|gt| ALLOWED_GRADING_TYPES.contains(gt))
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null);
        let url_id = if is_pr_sub {
            a.parent_assignment_id.unwrap_or(a.id)
        } else {
            a.id
        };
        let post_manually = asgn_pm.get(&a.id).copied().unwrap_or(course_pm);

        let mut m = Map::new();
        m.insert("anonymizeStudents".into(), Value::Bool(anonymize_students));
        m.insert(
            "assignmentGroupId".into(),
            a.assignment_group_id
                .map(|id| Value::String(id.to_string()))
                .unwrap_or(Value::Null),
        );
        m.insert("gradingType".into(), grading_type);
        m.insert("id".into(), Value::String(a.id.to_string()));
        m.insert(
            "name".into(),
            a.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        m.insert(
            "omitFromFinalGrade".into(),
            Value::Bool(a.omit_from_final_grade),
        );
        m.insert("pointsPossible".into(), json_f64(a.points_possible));
        m.insert(
            "position".into(),
            a.position.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        m.insert(
            "submissionTypes".into(),
            Value::Array(filter_submission_types(a.submission_types.as_deref())),
        );
        let eff_due_at = overridden_due.get(&a.id).copied().unwrap_or(a.due_at.map(Into::into));
        m.insert("dueAt".into(), opt_iso8601(eff_due_at));
        m.insert(
            "groupCategoryId".into(),
            a.group_category_id.map(|id| json!(id)).unwrap_or(Value::Null),
        );
        m.insert(
            "gradeGroupStudentsIndividually".into(),
            Value::Bool(a.grade_group_students_individually),
        );
        m.insert(
            "allowedAttempts".into(),
            a.allowed_attempts
                .filter(|&n| n > 0)
                .map(|n| json!(n))
                .unwrap_or(Value::Null),
        );
        m.insert("anonymousGrading".into(), Value::Bool(a.anonymous_grading));
        m.insert("courseId".into(), Value::String(a.context_id.to_string()));
        m.insert("gradesPublished".into(), Value::Bool(grades_published));
        m.insert(
            "htmlUrl".into(),
            Value::String(format!("{origin}/courses/{}/assignments/{url_id}", a.context_id)),
        );
        m.insert("moderatedGrading".into(), Value::Bool(a.moderated_grading));
        m.insert("postManually".into(), Value::Bool(post_manually));
        m.insert("published".into(), Value::Bool(a.workflow_state == "published"));
        m.insert(
            "hasSubmittedSubmissions".into(),
            Value::Bool(submitted_ids.contains(&a.id)),
        );
        m.insert("inClosedGradingPeriod".into(), Value::Bool(closed_gp_ids.contains(&a.id)));
        m
    };

    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, a)| {
            let mut m = build_asgn(a, false);
            m.insert(
                "checkpoints".into(),
                if checkpoints_enabled {
                    Value::Array(cps_by_parent.get(&a.id).cloned().unwrap_or_default())
                } else {
                    Value::Null
                },
            );
            let pr_val = if pr_enabled && a.peer_reviews {
                pr_sub_by_parent
                    .get(&a.id)
                    .map(|sub| Value::Object(build_asgn(sub, true)))
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            m.insert("peerReviewSubAssignment".into(), pr_val);
            Value::Object(m)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut c_obj = Map::new();
    c_obj.insert("assignmentsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(c_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 6. GradebookStudentQuery
// ============================================================================

async fn gradebook_student(req: &GqlRequest) -> Outcome {
    let Some(raw_course_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let Some(raw_user_id) = var_id(&req.variables, "userId") else {
        return super::variables::required_variable(req, "userId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_course_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    // `usersConnection(filter: {userIds:})` and `submissionsConnection(studentIds:)`
    // each prepare `[$userId]` once the course resolves
    let student = super::helpers::list_id(&raw_user_id, "User");
    let cursor = var_str(&req.variables, "cursor");

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "course");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (
        can_read,
        can_read_roster,
        can_admin_vis,
        can_manage_grades,
        can_view_all_grades,
        can_read_grades,
        can_view_user_logins,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false, false, false, false, false);
            };
            let u = Some(UserId(req.user_id));
            (
                p.grants(c, u, "read"),
                p.grants(c, u, "read_roster"),
                grants_any(
                    &p,
                    c,
                    u,
                    &[
                        "read_as_admin",
                        "view_all_grades",
                        "manage_grades",
                        "manage_students",
                        "allow_course_admin_actions",
                    ],
                ),
                p.grants(c, u, "manage_grades"),
                p.grants(c, u, "view_all_grades"),
                p.grants(c, u, "read_grades"),
                p.grants(c, u, "view_user_logins"),
            )
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "course");
    }
    let student_id = match student {
        ListId::Id(id) => id,
        ListId::WrongType => return Err(super::helpers::prepared_list_error()),
        ListId::InvalidInput => {
            let doc = &req.raw_query;
            let errors: Vec<Value> = ["usersConnection", "submissionsConnection"]
                .iter()
                .map(|f| super::helpers::invalid_input_error(doc, &["course", f], &raw_user_id))
                .collect();
            return Ok(req.call.json(json!({
                "errors": errors,
                "data": {"course": {"usersConnection": null, "submissionsConnection": null}},
            })));
        }
    };
    let can_manage_or_view = can_manage_grades || can_view_all_grades;
    let can_users_conn = can_read_roster || can_manage_or_view || student_id == req.user_id;
    let vis = super::helpers::EnrollmentVisibility::load(
        pool,
        course.id,
        req.user_id,
        can_read_roster,
        can_admin_vis,
    )
    .await?;

    // `EnrollmentType#grades` defaults to the current grading period's score,
    // or `course_score: true` (`None`) when outside any grading period.
    let current_gp: Option<i64> = if ggdb::course_has_active_grading_periods(pool, course.id)
        .await
        .map_err(super::raised::db_err)?
    {
        canvas_db::dashboard_rows::current_grading_period_ids_for_courses(pool, &[course.id], now)
            .await
            .map_err(super::raised::db_err)?
            .get(&course.id)
            .copied()
            .flatten()
    } else {
        None
    };

    // Resolve grading standard (`course.grading_standard_or_default`) and whether `grading_standard_enabled?`
    let gs_course_row = ggdb::course_grading_standard_row(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
    let restrict_qd = course_has_restrict_quantitative_data(pool, course.id, course.account_id).await?;
    let course_concluded = course.workflow_state == "completed";
    let mut effective_gs_id = gs_course_row.as_ref().and_then(|r| r.grading_standard_id);
    if effective_gs_id.is_none() && !course_concluded {
        let acct_chain = grading_config_rows::account_chain(pool, course.account_id)
            .await
            .map_err(super::raised::db_err)?;
        for acct in acct_chain {
            if let Some(gsid) = acct.grading_standard_id {
                effective_gs_id = Some(gsid);
                break;
            }
        }
    }
    let grading_standard_enabled = effective_gs_id.is_some();
    let (gs_scheme, gs_points_based, gs_scaling_factor): (Vec<(String, f64)>, bool, f64) =
        if let Some(gsid) = effective_gs_id.filter(|&id| id > 0) {
            match grading_config_rows::standard(pool, gsid)
                .await
                .map_err(super::raised::db_err)?
            {
                Some(std_row) => match parse_standard_data_local(std_row.data.as_deref(), std_row.version) {
                    Some(parsed) => (parsed, std_row.points_based, std_row.scaling_factor),
                    None => (
                        DEFAULT_GRADING_SCHEME
                            .iter()
                            .map(|(k, v)| ((*k).to_string(), *v))
                            .collect(),
                        false,
                        100.0,
                    ),
                },
                None => (
                    DEFAULT_GRADING_SCHEME
                        .iter()
                        .map(|(k, v)| ((*k).to_string(), *v))
                        .collect(),
                    false,
                    100.0,
                ),
            }
        } else {
            (
                DEFAULT_GRADING_SCHEME
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), *v))
                    .collect(),
                false,
                100.0,
            )
        };
    let score_to_grade_val = |score: Option<f64>| -> Value {
        if !(grading_standard_enabled || restrict_qd) {
            return Value::Null;
        }
        match score.and_then(|sc| {
            grading_config_rows::score_to_grade(&gs_scheme, gs_points_based, gs_scaling_factor, sc)
        }) {
            Some(g) => Value::String(g),
            None => Value::Null,
        }
    };

    // Part 1: usersConnection
    let student_visible_in_users_conn = if !can_users_conn {
        false
    } else if vis.student_sections().is_some() {
        gdb::course_current_user_enrollments(pool, course.id)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .any(|e| {
                e.id == student_id
                    && vis.user_scope_admits(
                        e.course_section_id,
                        &e.enrollment_type,
                        &e.workflow_state,
                        e.id,
                    )
            })
    } else {
        true
    };
    let users_conn_val = if !student_visible_in_users_conn {
        if !can_users_conn {
            Value::Null
        } else {
            let mut conn = Map::new();
            conn.insert("nodes".into(), Value::Array(vec![]));
            Value::Object(conn)
        }
    } else if let Some(user_name) =
        ggdb::student_matches_gradebook_user_filter(pool, course.id, student_id)
            .await
            .map_err(super::raised::db_err)?
    {
        let enrollments = ggdb::gradebook_student_enrollments(pool, course.id, student_id)
            .await
            .map_err(super::raised::db_err)?;
        let gp_scores: Option<HashMap<i64, (Option<f64>, Option<f64>)>> = match current_gp {
            Some(gp) => {
                let ids: Vec<i64> = enrollments.iter().map(|e| e.enrollment_id).collect();
                Some(
                    canvas_db::graphql_reads::grading_period_scores(pool, &ids, gp)
                        .await
                        .map_err(super::raised::db_err)?
                        .into_iter()
                        .map(|(e, c, f)| (e, (c, f)))
                        .collect(),
                )
            }
            None => None,
        };
        let login_id = if can_view_user_logins {
            ggdb::user_login_id_in_root_account(pool, student_id, course.root_account_id)
                .await
                .map_err(super::raised::db_err)?
        } else {
            None
        };

        // Can read enrollment grades: self or manage_grades/view_all_grades
        let can_read_enr_grades = student_id == req.user_id || can_manage_or_view;
        let enr_vals: Vec<Value> = enrollments
            .into_iter()
            .filter(|e| {
                student_id == req.user_id
                    || ((can_read_roster || can_manage_or_view)
                        && vis.admits(
                            e.section_id,
                            &e.enrollment_type,
                            e.limit_privileges_to_course_section,
                            student_id,
                        ))
            })
            .map(|e| {
                let mut e = e;
                let mut missing_gp_score = false;
                if let Some(m) = &gp_scores {
                    match m.get(&e.enrollment_id) {
                        Some(&(c, f)) => {
                            e.unposted_current_score = c;
                            e.unposted_final_score = f;
                        }
                        None => missing_gp_score = true,
                    }
                }
                let grades_val = if can_read_enr_grades && missing_gp_score {
                    Value::Null
                } else if can_read_enr_grades {
                    let mut g = Map::new();
                    g.insert(
                        "unpostedCurrentGrade".into(),
                        score_to_grade_val(e.unposted_current_score),
                    );
                    g.insert("unpostedCurrentScore".into(), json_f64(e.unposted_current_score));
                    g.insert(
                        "unpostedFinalGrade".into(),
                        score_to_grade_val(e.unposted_final_score),
                    );
                    g.insert("unpostedFinalScore".into(), json_f64(e.unposted_final_score));
                    Value::Object(g)
                } else {
                    Value::Null
                };
                let mut sec = Map::new();
                sec.insert("id".into(), Value::String(e.section_id.to_string()));
                sec.insert("name".into(), Value::String(e.section_name));

                let mut em = Map::new();
                em.insert("id".into(), Value::String(e.enrollment_id.to_string()));
                em.insert("grades".into(), grades_val);
                em.insert("section".into(), Value::Object(sec));
                Value::Object(em)
            })
            .collect();

        let mut u_obj = Map::new();
        u_obj.insert("enrollments".into(), Value::Array(enr_vals));
        u_obj.insert("id".into(), Value::String(student_id.to_string()));
        u_obj.insert(
            "loginId".into(),
            login_id.map(Value::String).unwrap_or(Value::Null),
        );
        u_obj.insert(
            "name".into(),
            user_name.map(Value::String).unwrap_or(Value::Null),
        );
        let mut conn = Map::new();
        conn.insert("nodes".into(), Value::Array(vec![Value::Object(u_obj)]));
        Value::Object(conn)
    } else {
        let mut conn = Map::new();
        conn.insert("nodes".into(), Value::Array(vec![]));
        Value::Object(conn)
    };

    // Part 2: submissionsConnection
    let allowed_user_ids: Vec<i64> = if can_manage_or_view {
        let all_stu = vis.visible_student_user_ids(pool, course.id).await?;
        if all_stu.contains(&student_id) {
            vec![student_id]
        } else {
            Vec::new()
        }
    } else if can_read_grades && student_id == req.user_id {
        vec![req.user_id]
    } else {
        Vec::new()
    };

    let include_pr =
        course_feature_enabled(&env, course.id, "peer_review_allocation_and_grading").await?;

    let rows = ggdb::gradebook_course_submissions(pool, course.id, &allowed_user_ids, include_pr)
        .await
        .map_err(super::raised::db_err)?;
    let page = submission_page(pool, course.id, &allowed_user_ids, include_pr, cursor, &rows).await?;

    let sub_asgn_subs_map = checkpoint_submissions(req, &page).await?;
    // Precompute `Submission#entered_grade` for rows with late policy deductions.
    let mut entered_grade_map: HashMap<i64, Option<String>> = HashMap::new();
    let mut asgn_gs_cache: HashMap<i64, canvas_db::submissions_grading::GradingStandardData> =
        HashMap::new();
    let course_gs_data: Option<canvas_db::submissions_grading::GradingStandardData> =
        if page
            .edges
            .iter()
            .any(|(_, s)| s.points_deducted.is_some_and(|d| d != 0.0))
        {
            if let Some(gsid) = effective_gs_id.filter(|&id| id > 0) {
                grading_config_rows::standard(pool, gsid)
                    .await
                    .map_err(super::raised::db_err)?
                    .and_then(|r| {
                        canvas_db::submissions_grading::GradingStandardData::from_yaml(
                            r.data.as_deref(),
                            r.version,
                            r.points_based,
                            r.scaling_factor,
                        )
                    })
            } else {
                None
            }
        } else {
            None
        };
    let default_gs_data = canvas_db::submissions_grading::GradingStandardData::default_scheme();
    for (_, s) in &page.edges {
        let entered_score = s.score.map(|sc| sc + s.points_deducted.unwrap_or(0.0));
        if s.points_deducted.is_some_and(|d| d != 0.0) && s.score != entered_score {
            let gt = s.asgn_grading_type.as_deref().unwrap_or("");
            if matches!(gt, "points" | "percent" | "letter_grade" | "gpa_scale") {
                let eg = match entered_score {
                    None => None,
                    Some(es) => {
                        let gs_ref = if matches!(gt, "letter_grade" | "gpa_scale") {
                            if let Some(ags_id) = s.asgn_grading_standard_id.filter(|&id| id > 0) {
                                if !asgn_gs_cache.contains_key(&ags_id) {
                                    if let Some(r) = grading_config_rows::standard(pool, ags_id)
                                        .await
                                        .map_err(super::raised::db_err)?
                                        && let Some(d) = canvas_db::submissions_grading::GradingStandardData::from_yaml(
                                            r.data.as_deref(),
                                            r.version,
                                            r.points_based,
                                            r.scaling_factor,
                                        )
                                    {
                                        asgn_gs_cache.insert(ags_id, d);
                                    }
                                }
                                asgn_gs_cache
                                    .get(&ags_id)
                                    .or(course_gs_data.as_ref())
                                    .unwrap_or(&default_gs_data)
                            } else {
                                course_gs_data.as_ref().unwrap_or(&default_gs_data)
                            }
                        } else {
                            &default_gs_data
                        };
                        Some(canvas_db::submissions_grading::score_to_grade(
                            es,
                            s.grade.as_deref(),
                            s.asgn_points_possible,
                            gt,
                            gs_ref,
                        ))
                    }
                };
                entered_grade_map.insert(s.id, eg);
            }
        }
    }

    let honor_anon = if let Some(sa_id) = env.site_admin_id {
        let sa_target = Target::account(&env, sa_id)
            .await
            .map_err(super::raised::db_err)?;
        env.feature_enabled(&sa_target, "graphql_honor_anonymous_grading")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let page_asgn_ids: Vec<i64> = page
        .edges
        .iter()
        .map(|(_, s)| s.assignment_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let anon_check_ids: Vec<i64> = if honor_anon {
        page.edges
            .iter()
            .filter(|(_, s)| s.asgn_anonymous_grading && !s.asgn_moderated_grading)
            .map(|(_, s)| s.assignment_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect()
    } else {
        Vec::new()
    };
    let unposted_anon: HashSet<i64> = ggdb::unposted_anonymous_assignment_ids(pool, &anon_check_ids)
        .await
        .map_err(super::raised::db_err)?
        .into_iter()
        .collect();

    let (course_post_manually, asgn_post_manually) = if !can_manage_or_view && !page_asgn_ids.is_empty() {
        let pps = ggdb::course_post_policies(pool, course.id, &page_asgn_ids)
            .await
            .map_err(super::raised::db_err)?;
        let mut c_pm = false;
        let mut map = HashMap::new();
        for pp in pps {
            match pp.assignment_id {
                Some(aid) => {
                    map.insert(aid, pp.post_manually);
                }
                None => c_pm = pp.post_manually,
            }
        }
        (c_pm, map)
    } else {
        (false, HashMap::new())
    };

    let sub_nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, s)| {
            let anonymize = s.asgn_anonymous_grading
                && (if s.asgn_moderated_grading {
                    s.asgn_grades_published_at.is_none()
                } else {
                    unposted_anon.contains(&s.assignment_id)
                });
            let hide_user = honor_anon
                && ((s.user_id != req.user_id
                    && (anonymize || super::helpers::anonymous_participants(s.asgn_settings.as_deref())))
                    || (s.asgn_anonymous_peer_reviews
                        && s.user_id != req.user_id
                        && !can_view_all_grades));
            let pm = asgn_post_manually
                .get(&s.assignment_id)
                .copied()
                .unwrap_or(course_post_manually);
            let can_read_grade =
                can_manage_or_view || (s.user_id == req.user_id && !hide_grade_from_student(s, pm));

            let entered_score = s.score.map(|sc| sc + s.points_deducted.unwrap_or(0.0));
            let mut m = Map::new();
            m.insert(
                "grade".into(),
                if can_read_grade {
                    s.grade.clone().map(Value::String).unwrap_or(Value::Null)
                } else {
                    Value::Null
                },
            );
            m.insert("id".into(), Value::String(s.id.to_string()));
            m.insert(
                "score".into(),
                if can_read_grade {
                    json_f64(s.score)
                } else {
                    Value::Null
                },
            );
            m.insert(
                "enteredScore".into(),
                if can_read_grade {
                    json_f64(entered_score)
                } else {
                    Value::Null
                },
            );
            m.insert("assignmentId".into(), Value::String(s.assignment_id.to_string()));
            m.insert(
                "submissionType".into(),
                s.submission_type
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            m.insert("submittedAt".into(), opt_iso8601(s.submitted_at));
            m.insert("state".into(), Value::String(s.workflow_state.clone()));
            m.insert(
                "sticker".into(),
                if can_read_grade {
                    s.sticker.clone().map(Value::String).unwrap_or(Value::Null)
                } else {
                    Value::Null
                },
            );
            m.insert(
                "proxySubmitter".into(),
                s.proxy_submitter_short_name
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            m.insert("excused".into(), Value::Bool(s.excused));
            m.insert("late".into(), Value::Bool(submission_late(s)));
            m.insert(
                "latePolicyStatus".into(),
                s.late_policy_status
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            m.insert("missing".into(), Value::Bool(submission_missing(s, now)));
            m.insert(
                "userId".into(),
                if hide_user {
                    Value::Null
                } else {
                    Value::String(s.user_id.to_string())
                },
            );
            m.insert("cachedDueDate".into(), opt_iso8601(s.cached_due_date));
            m.insert(
                "gradingPeriodId".into(),
                s.grading_period_id
                    .map(|id| Value::String(id.to_string()))
                    .unwrap_or(Value::Null),
            );
            m.insert(
                "deductedPoints".into(),
                if can_read_grade {
                    json_f64(s.points_deducted)
                } else {
                    Value::Null
                },
            );
            m.insert(
                "enteredGrade".into(),
                if can_read_grade {
                    entered_grade_map
                        .get(&s.id)
                        .cloned()
                        .unwrap_or_else(|| s.grade.clone())
                        .map(Value::String)
                        .unwrap_or(Value::Null)
                } else {
                    Value::Null
                },
            );
            m.insert(
                "gradeMatchesCurrentSubmission".into(),
                s.grade_matches_current_submission
                    .map(Value::Bool)
                    .unwrap_or(Value::Null),
            );
            m.insert(
                "customGradeStatus".into(),
                Value::String(s.custom_grade_status_name.clone().unwrap_or_default()),
            );
            let sub_asgn_val = if s.asgn_has_sub_assignments {
                let list = sub_asgn_subs_map
                    .get(&(s.assignment_id, s.user_id))
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                Value::Array(
                    list.iter()
                        .map(|sr| build_sub_assignment_submission_json(sr, can_manage_or_view, req.user_id, pm))
                        .collect(),
                )
            } else {
                Value::Null
            };
            m.insert("subAssignmentSubmissions".into(), sub_asgn_val);
            Value::Object(m)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut subs_conn = Map::new();
    subs_conn.insert("nodes".into(), Value::Array(sub_nodes));
    subs_conn.insert("pageInfo".into(), Value::Object(pi));

    let mut c_obj = Map::new();
    c_obj.insert("usersConnection".into(), users_conn_val);
    c_obj.insert("submissionsConnection".into(), Value::Object(subs_conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(c_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 7. GradebookSubmissionCommentsQuery
// ============================================================================

pub(super) async fn comment_author(
    req: &GqlRequest, sid: i64, comment: &canvas_db::submissions_rows::SubmissionCommentRow,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = ggdb::find_submission_for_comments(pool, sid).await.map_err(super::raised::db_err)? else {
        return Ok(Value::Null);
    };
    let access = load_comment_access(req, &sub).await?;
    let Some(author) = comment.author_id else { return Ok(Value::Null) };
    if !access.author_visible(req.user_id, &sub, author, comment.anonymous.unwrap_or(false)) {
        return Ok(Value::Null);
    }
    let user = canvas_db::users_rows::find_user(pool, author).await.map_err(super::raised::db_err)?;
    Ok(user.map_or(Value::Null, |u| json!({
        "__typename":"User", "_id":author.to_string(), "id":super::helpers::encode_relay_id("User",author),
        "name":u.name, "shortName":u.short_name.or_else(||u.name.clone())
    })))
}

pub(super) async fn comment_read(req: &GqlRequest, sid: i64, cid: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let sub = ggdb::find_submission_for_comments(pool, sid).await.map_err(super::raised::db_err)?.ok_or(Fallback::NOT_FOUND)?;
    let comments = ggdb::submission_comments_for_submission(pool, sid, req.user_id).await.map_err(super::raised::db_err)?;
    Ok(submission_read(req, &sub, &comments).await?
        || !ggdb::viewed_submission_comment_ids(pool, req.user_id, &[cid]).await.map_err(super::raised::db_err)?.is_empty())
}

async fn submission_read(
    req: &GqlRequest, sub: &ggdb::SubmissionForCommentsRow, comments: &[ggdb::SubmissionCommentRow],
) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    // `Submission#read?(current_user)`
    let part_state = ggdb::submission_participation_state(pool, sub.submission_id, req.user_id)
        .await
        .map_err(super::raised::db_err)?;
    let sub_is_read = if let Some(st) = part_state.filter(|s| !s.is_empty()) {
        st == "read"
    } else if sub.submission_posted_at.is_none() {
        true
    } else if sub.submission_grade.is_some() || sub.submission_score.is_some() {
        false
    } else {
        !comments.iter().any(|c| {
            !c.draft
                && !c.hidden
                && !c.teacher_only_comment
                && c.author_id != Some(sub.submission_user_id)
        })
    };

    Ok(sub_is_read)
}

struct CommentAccess {
    comments: Vec<ggdb::SubmissionCommentRow>,
    rights: CommentRights,
    viewer_can_grade: bool,
    grader_authors: HashMap<i64, bool>,
    anonymize_students: bool,
}

impl CommentAccess {
    /// SubmissionCommentType#author checks moderation before
    /// SubmissionComment#can_read_author? checks anonymity and rights.
    fn can_read_author(&self, viewer: i64, sub: &ggdb::SubmissionForCommentsRow, comment: &ggdb::SubmissionCommentRow) -> bool {
        let Some(author) = comment.author_id else { return false };
        self.author_visible(viewer, sub, author, comment.anonymous)
    }

    fn author_visible(&self, viewer: i64, sub: &ggdb::SubmissionForCommentsRow, author: i64, anonymous: bool) -> bool {
        if sub.moderated_grading && viewer != sub.submission_user_id {
            return false;
        }
        if author != viewer && author == sub.submission_user_id && self.anonymize_students {
            return false;
        }
        author == viewer || (!anonymous && !sub.anonymous_peer_reviews)
            || self.viewer_can_grade || self.grader_authors.get(&author).copied().unwrap_or(false)
    }
}

async fn load_comment_access(req: &GqlRequest, sub: &ggdb::SubmissionForCommentsRow) -> Result<CommentAccess, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let raw_comments = ggdb::submission_comments_for_submission(pool, sub.submission_id, req.user_id)
        .await
        .map_err(super::raised::db_err)?;

    let mut scope_users: Vec<UserId> = vec![UserId(req.user_id)];
    for c in &raw_comments {
        if let Some(aid) = c.author_id {
            if !scope_users.contains(&UserId(aid)) {
                scope_users.push(UserId(aid));
            }
        }
    }

    let scope = GroupScope {
        users: scope_users,
        courses: vec![CourseId(sub.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        submissions: vec![sub.submission_id],
        assignments: vec![sub.assignment_id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (rights, can_view_all_grades, author_view_all_map) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let c_ref = facts.courses.get(&CourseId(sub.course_id));
            let vag = c_ref.is_some_and(|c| p.grants(c, u, "view_all_grades"));
            let mut amap = HashMap::new();
            if let Some(c) = c_ref {
                for cm in &raw_comments {
                    if let Some(aid) = cm.author_id {
                        amap.entry(aid)
                            .or_insert_with(|| p.grants(c, Some(UserId(aid)), "view_all_grades"));
                    }
                }
            }
            (submission_comment_rights(&p, &facts, sub, UserId(req.user_id)), vag, amap)
        })
        .await
        .map_err(super::raised::db_err)?;

    let anonymize_students = sub.anonymous_grading
        && !ggdb::unposted_anonymous_assignment_ids(pool, &[sub.assignment_id])
            .await.map_err(super::raised::db_err)?.is_empty();
    Ok(CommentAccess {
        comments: raw_comments, rights, anonymize_students,
        viewer_can_grade: can_view_all_grades, grader_authors: author_view_all_map,
    })
}

struct CommentRights {
    comment: bool,
    read: bool,
    read_grade: bool,
    read_all_comments: bool,
}

fn submission_comment_rights(
    p: &Policy,
    facts: &canvas_policy::facts::Facts,
    sub: &ggdb::SubmissionForCommentsRow,
    viewer: UserId,
) -> CommentRights {
    let u = Some(viewer);
    let submission = facts.coursework.submissions.get(&sub.submission_id);
    let assignment = facts.coursework.assignments.get(&sub.assignment_id);
    CommentRights {
        comment: submission.is_some_and(|s| p.grants(s, u, "comment")),
        read: submission.is_some_and(|s| p.grants(s, u, "read")),
        read_grade: submission.is_some_and(|s| p.submission_user_can_read_grade(s, u, false)),
        read_all_comments: assignment.is_some_and(|a| if sub.moderated_grading {
            p.permits_moderation(a, u)
        } else {
            p.grants(a, u, "update")
        }),
    }
}

/// Both documents use SubmissionInterface#comments_connection with no
/// drafts or provisional comments. It applies the association scope before
/// checking each comment's read permission and paginating.
async fn visible_submission_comments<'a>(
    req: &GqlRequest,
    sub: &ggdb::SubmissionForCommentsRow,
    rights: &CommentRights,
    comments: &'a [ggdb::SubmissionCommentRow],
    attempt: i32,
    peer_review: bool,
) -> Result<Vec<&'a ggdb::SubmissionCommentRow>, Fallback> {
    use super::raised::db_err;
    let pool = req.call.ctx.app.db.default_pool();
    let viewer = req.user_id;
    let owner = viewer == sub.submission_user_id;
    let student = rights.read_grade && canvas_db::graphql_w12_writes::participating_student(pool, sub.course_id, viewer)
        .await.map_err(db_err)?;
    let student_or_observer = owner || (!rights.read_all_comments
        && canvas_db::graphql_dashboard::observed_students_in_courses(pool, viewer, &[sub.course_id])
            .await.map_err(db_err)?.iter().any(|(_, user)| *user == sub.submission_user_id));
    Ok(comments.iter().filter(|c| {
        if c.draft || (c.hidden && (!rights.read_grade || student)) {
            return false;
        }
        let matches_attempt = if attempt <= 1 {
            matches!(c.attempt, None | Some(0) | Some(1))
        } else {
            c.attempt == Some(attempt)
        };
        if !matches_attempt || (peer_review && c.author_id != Some(viewer)) {
            return false;
        }
        if c.author_id == Some(viewer) || rights.read_all_comments || c.assessment_recipient
            || (owner && sub.pending_external_review)
        {
            return true;
        }
        if student_or_observer {
            return sub.submission_posted_comments_at.is_some() || (!c.hidden && sub.submission_posted_at.is_some());
        }
        if !sub.moderated_grading {
            return rights.read_grade;
        }
        crate::routes::speedgrader::common::provisional_grader_can_view_comment(
            sub.grader_comments_visible_to_graders,
            sub.grades_published_at.is_some(),
            c.author_id,
            sub.submission_user_id,
            sub.final_grader_id,
            sub.grader_id,
        )
    }).collect())
}

async fn gradebook_submission_comments(req: &GqlRequest) -> Outcome {
    let Some(raw_course_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let Some(raw_sub_id) = var_id(&req.variables, "submissionId") else {
        return super::variables::required_variable(req, "submissionId");
    };
    let course_id_var = parse_relay_or_legacy_id(&raw_course_id, "Course").ok();
    let sub_id = match super::helpers::root_id_arg(req, &raw_sub_id, "Submission", "submission").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = ggdb::find_submission_for_comments(pool, sub_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "submission");
    };

    let access = load_comment_access(req, &sub).await?;
    if !access.rights.read {
        return null_field(req, "submission");
    }
    let env = flag_env(&req.call).await?;
    let visible = visible_submission_comments(req, &sub, &access.rights, &access.comments, sub.submission_attempt.unwrap_or(0), false).await?;

    let page = paginate_connection(&visible, Some(100), None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut all_att_ids: Vec<i64> = Vec::new();
    let mut all_media_ids: Vec<String> = Vec::new();
    for (_, c) in &page.edges {
        if let Some(raw_ids) = c.attachment_ids.as_deref() {
            for part in raw_ids.split(',') {
                if let Ok(id) = part.trim().parse::<i64>()
                    && id > 0
                {
                    all_att_ids.push(id);
                }
            }
        }
        if let Some(mid) = c.media_comment_id.as_deref().filter(|s| !s.is_empty()) {
            all_media_ids.push(mid.to_string());
        }
    }
    all_att_ids.sort_unstable();
    all_att_ids.dedup();
    all_media_ids.sort();
    all_media_ids.dedup();

    let att_map: HashMap<i64, ggdb::CommentAttachmentRow> = if !all_att_ids.is_empty() {
        let rows = ggdb::comment_attachments_for_assignment(pool, sub.assignment_id, &all_att_ids)
            .await
            .map_err(super::raised::db_err)?;
        rows.into_iter().map(|a| (a.id, a)).collect()
    } else {
        HashMap::new()
    };
    let disable_verifier = if !att_map.is_empty() {
        let acct_target = Target::account(&env, sub.root_account_id)
            .await
            .map_err(super::raised::db_err)?;
        env.feature_enabled(&acct_target, "disable_adding_uuid_verifier_in_api")
            .await
            .unwrap_or(false)
    } else {
        false
    };
    let media_map: HashMap<String, ggdb::CommentMediaObjectRow> = if !all_media_ids.is_empty() {
        ggdb::media_objects_by_media_ids(pool, &all_media_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|mo| (mo.media_id.clone(), mo))
            .collect()
    } else {
        HashMap::new()
    };

    let origin = &req.call.origin;
    let mut nodes: Vec<Value> = Vec::with_capacity(page.edges.len());
    let mut comment_errors: Vec<Value> = Vec::new();
    for (idx, (_, c)) in page.edges.into_iter().enumerate() {
        let can_read_author = access.can_read_author(req.user_id, &sub, c);
        let author_val = if can_read_author {
            let aid = c.author_id.unwrap();
            let avatar_url = super::helpers::resolve_avatar_url(
                req,
                aid,
                c.author_avatar_image_url.as_deref(),
                c.author_avatar_image_source.as_deref(),
                c.author_avatar_state.as_deref(),
                false,
            )
            .await?;
            let mut au = Map::new();
            au.insert(
                "name".into(),
                c.author_name.clone().map(Value::String).unwrap_or(Value::Null),
            );
            au.insert("id".into(), Value::String(aid.to_string()));
            au.insert(
                "avatarUrl".into(),
                avatar_url.map(Value::String).unwrap_or(Value::Null),
            );
            let html_url_val = match course_id_var {
                Some(cid_v) => Value::String(format!("{origin}/courses/{cid_v}/users/{aid}")),
                None => {
                    if let Some((line, column)) = super::helpers::field_path_pos(
                        &req.raw_query,
                        &["submission", "commentsConnection", "nodes", "author", "htmlUrl"],
                    ) {
                        if let Some(msg) = super::helpers::invalid_input_message(&raw_course_id) {
                            comment_errors.push(json!({
                                "message": msg,
                                "locations": [{"line": line, "column": column}],
                                "path": ["submission", "commentsConnection", "nodes", idx, "author", "htmlUrl"],
                            }));
                        }
                    }
                    Value::Null
                }
            };
            au.insert("htmlUrl".into(), html_url_val);
            Value::Object(au)
        } else {
            Value::Null
        };

        let raw_comment = c.comment.as_deref().unwrap_or("");
        let html_comment = if raw_comment.contains('<') || raw_comment.contains('&') {
            crate::user_content::sanitize(raw_comment)?
        } else {
            raw_comment.to_string()
        };

        let mut att_vals = Vec::new();
        if let Some(raw_ids) = c.attachment_ids.as_deref() {
            for part in raw_ids.split(',') {
                if let Ok(aid) = part.trim().parse::<i64>()
                    && let Some(att) = att_map.get(&aid)
                {
                    let mut url = format!("{origin}/files/{}/download?download_frd=1", att.id);
                    if !disable_verifier
                        && let Some(uuid) = att.uuid.as_deref().filter(|s| !s.is_empty())
                    {
                        url.push_str("&verifier=");
                        url.push_str(uuid);
                    }
                    let mut fm = Map::new();
                    fm.insert("id".into(), Value::String(att.id.to_string()));
                    fm.insert(
                        "displayName".into(),
                        att.display_name
                            .clone()
                            .or_else(|| att.filename.clone())
                            .map(Value::String)
                            .unwrap_or(Value::Null),
                    );
                    fm.insert(
                        "mimeClass".into(),
                        Value::String(
                            canvas_serializers::attachment::mime_class(att.content_type.as_deref())
                                .to_string(),
                        ),
                    );
                    fm.insert("url".into(), Value::String(url));
                    att_vals.push(Value::Object(fm));
                }
            }
        }

        let media_val = c
            .media_comment_id
            .as_deref()
            .and_then(|mid| media_map.get(mid))
            .map(|mo| {
                let mut mm = Map::new();
                mm.insert("id".into(), Value::String(mo.media_id.clone()));
                let url = mo.attachment_id.map(|id| format!("{origin}/files/{id}/download?download_frd=1"));
                mm.insert("mediaDownloadUrl".into(), json!(url));
                Value::Object(mm)
            })
            .unwrap_or(Value::Null);

        let mut m = Map::new();
        m.insert("id".into(), Value::String(c.id.to_string()));
        m.insert("htmlComment".into(), Value::String(html_comment));
        m.insert("mediaObject".into(), media_val);
        m.insert("attachments".into(), Value::Array(att_vals));
        m.insert("author".into(), author_val);
        m.insert("updatedAt".into(), Value::String(iso8601(c.updated_at)));
        nodes.push(Value::Object(m));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    let mut sub_obj = Map::new();
    sub_obj.insert("commentsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("submission".into(), Value::Object(sub_obj));
    if comment_errors.is_empty() {
        Ok(req.call.json(data_response(data)))
    } else {
        let mut body = Map::new();
        body.insert("errors".into(), Value::Array(comment_errors));
        body.insert("data".into(), Value::Object(data));
        Ok(req.call.json(Value::Object(body)))
    }
}

// ============================================================================
// 8. GetPeerReviewConfiguration
// ============================================================================

async fn peer_review_configuration(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return super::variables::required_variable(req, "assignmentId");
    };
    let asgn_id = match super::helpers::root_id_arg(req, &raw_aid, "Assignment", "assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = ggdb::find_assignment_for_peer_review_config(pool, asgn_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "assignment");
    };
    if asgn.type_name.as_deref() != Some("Assignment") || asgn.context_type != "Course" {
        return null_field(req, "assignment");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![asgn.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .assignments
                .get(&asgn.id)
                .is_some_and(|a| p.grants(a, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "assignment");
    }

    let pr_alloc_enabled =
        course_feature_enabled(&env, asgn.context_id, "peer_review_allocation_and_grading").await?;

    let mut pr_obj = Map::new();
    pr_obj.insert(
        "acrossSections".into(),
        if pr_alloc_enabled {
            asgn.peer_review_across_sections
                .map(Value::Bool)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    pr_obj.insert(
        "anonymousReviews".into(),
        asgn.anonymous_peer_reviews
            .map(Value::Bool)
            .unwrap_or(Value::Null),
    );
    pr_obj.insert(
        "count".into(),
        asgn.peer_review_count
            .map(|c| json!(c))
            .unwrap_or(Value::Null),
    );
    pr_obj.insert(
        "submissionRequired".into(),
        if pr_alloc_enabled {
            asgn.peer_review_submission_required
                .map(Value::Bool)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    pr_obj.insert(
        "intraReviews".into(),
        asgn.intra_group_peer_reviews
            .map(Value::Bool)
            .unwrap_or(Value::Null),
    );
    if with_typename {
        pr_obj.insert("__typename".into(), Value::String("PeerReviews".into()));
    }

    let pr_sub_val = if pr_alloc_enabled && asgn.peer_reviews == Some(true) {
        if let Some(pts) = ggdb::find_peer_review_sub_assignment_points(pool, asgn.id)
            .await
            .map_err(super::raised::db_err)?
        {
            let mut sm = Map::new();
            sm.insert("pointsPossible".into(), json_f64(pts));
            if with_typename {
                sm.insert(
                    "__typename".into(),
                    Value::String("PeerReviewSubAssignment".into()),
                );
            }
            Value::Object(sm)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    let mut a_obj = Map::new();
    a_obj.insert(
        "hasGroupCategory".into(),
        Value::Bool(asgn.group_category_id.is_some()),
    );
    a_obj.insert("peerReviews".into(), Value::Object(pr_obj));
    a_obj.insert("peerReviewSubAssignment".into(), pr_sub_val);
    if with_typename {
        a_obj.insert("__typename".into(), Value::String("Assignment".into()));
    }

    let mut data = Map::new();
    data.insert("assignment".into(), Value::Object(a_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 9. GetAllocationRules
// ============================================================================

async fn allocation_rules(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return super::variables::required_variable(req, "assignmentId");
    };
    let asgn_id = match super::helpers::root_id_arg(req, &raw_aid, "Assignment", "assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let after = var_str(&req.variables, "after");
    let search_term = var_str(&req.variables, "searchTerm").filter(|s| !s.is_empty());
    let short_search_term = search_term.is_some_and(|t| t.chars().count() < 2);

    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = ggdb::find_assignment_for_peer_review_config(pool, asgn_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "assignment");
    };
    if asgn.type_name.as_deref() != Some("Assignment") || asgn.context_type != "Course" {
        return null_field(req, "assignment");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![asgn.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read, can_grade) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let Some(a) = facts.coursework.assignments.get(&asgn.id) else {
                return (false, false);
            };
            (p.grants(a, u, "read"), p.grants(a, u, "grade"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "assignment");
    }

    let pr_alloc_enabled =
        course_feature_enabled(&env, asgn.context_id, "peer_review_allocation_and_grading").await?;

    let mut pr_obj = Map::new();
    pr_obj.insert(
        "count".into(),
        asgn.peer_review_count
            .map(|c| json!(c))
            .unwrap_or(Value::Null),
    );
    if with_typename {
        pr_obj.insert("__typename".into(), Value::String("PeerReviews".into()));
    }

    let mut alloc_errors: Vec<Value> = Vec::new();
    let alloc_rules_val = if can_grade && pr_alloc_enabled && asgn.peer_reviews == Some(true) {
        if short_search_term {
            for field in ["rulesConnection", "count"] {
                let mut err = Map::new();
                err.insert(
                    "message".into(),
                    Value::String("search term must be at least 2 characters".into()),
                );
                if let Some((line, column)) = super::helpers::field_path_pos(
                    &req.raw_query,
                    &["assignment", "allocationRules", field],
                ) {
                    err.insert(
                        "locations".into(),
                        json!([{ "line": line, "column": column }]),
                    );
                }
                err.insert(
                    "path".into(),
                    json!(["assignment", "allocationRules", field]),
                );
                alloc_errors.push(Value::Object(err));
            }
            let mut ar_obj = Map::new();
            ar_obj.insert("rulesConnection".into(), Value::Null);
            ar_obj.insert("count".into(), Value::Null);
            if with_typename {
                ar_obj.insert(
                    "__typename".into(),
                    Value::String("AssignmentAllocationRules".into()),
                );
            }
            Value::Object(ar_obj)
        } else {
        let rules = ggdb::active_allocation_rules(pool, asgn.id, search_term)
            .await
            .map_err(super::raised::db_err)?;
        let total_count = rules.len() as i64;
        let page = paginate_connection(&rules, Some(20), after, None, None, DEFAULT_MAX_PAGE_SIZE);

        let mut user_ids: HashSet<i64> = HashSet::new();
        for (_, r) in &page.edges {
            if let Some(id) = r.assessor_id {
                user_ids.insert(id);
            }
            if let Some(id) = r.assessee_id {
                user_ids.insert(id);
            }
        }
        let uid_vec: Vec<i64> = user_ids.into_iter().collect();
        let must_map: HashMap<i64, i64> =
            ggdb::peer_review_must_review_counts(pool, asgn.id, &uid_vec)
                .await
                .map_err(super::raised::db_err)?
                .into_iter()
                .collect();
        let comp_map: HashMap<i64, i64> =
            ggdb::peer_review_completed_counts(pool, asgn.id, &uid_vec)
                .await
                .map_err(super::raised::db_err)?
                .into_iter()
                .collect();

        let make_user = |uid: Option<i64>, name: Option<&str>| -> Value {
            let Some(id) = uid else {
                return Value::Null;
            };
            let mut status = Map::new();
            status.insert(
                "mustReviewCount".into(),
                json!(must_map.get(&id).copied().unwrap_or(0)),
            );
            status.insert(
                "completedReviewsCount".into(),
                json!(comp_map.get(&id).copied().unwrap_or(0)),
            );
            if with_typename {
                status.insert(
                    "__typename".into(),
                    Value::String("PeerReviewStatus".into()),
                );
            }
            let mut u = Map::new();
            u.insert("_id".into(), Value::String(id.to_string()));
            u.insert(
                "name".into(),
                name.map(|s| Value::String(s.to_string()))
                    .unwrap_or(Value::Null),
            );
            u.insert("peerReviewStatus".into(), Value::Object(status));
            if with_typename {
                u.insert("__typename".into(), Value::String("User".into()));
            }
            Value::Object(u)
        };

        let nodes: Vec<Value> = page
            .edges
            .into_iter()
            .map(|(_, r)| {
                let mut m = Map::new();
                m.insert("_id".into(), Value::String(r.id.to_string()));
                m.insert("mustReview".into(), Value::Bool(r.must_review));
                m.insert("reviewPermitted".into(), Value::Bool(r.review_permitted));
                m.insert("appliesToAssessor".into(), Value::Bool(r.applies_to_assessor));
                m.insert(
                    "assessor".into(),
                    make_user(r.assessor_id, r.assessor_name.as_deref()),
                );
                m.insert(
                    "assessee".into(),
                    make_user(r.assessee_id, r.assessee_name.as_deref()),
                );
                if with_typename {
                    m.insert("__typename".into(), Value::String("AllocationRule".into()));
                }
                Value::Object(m)
            })
            .collect();

        let mut pi = Map::new();
        pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
        pi.insert(
            "endCursor".into(),
            page.end_cursor.map(Value::String).unwrap_or(Value::Null),
        );
        if with_typename {
            pi.insert("__typename".into(), Value::String("PageInfo".into()));
        }

        let mut conn = Map::new();
        conn.insert("nodes".into(), Value::Array(nodes));
        conn.insert("pageInfo".into(), Value::Object(pi));
        if with_typename {
            conn.insert(
                "__typename".into(),
                Value::String("AllocationRuleConnection".into()),
            );
        }

        let mut ar_obj = Map::new();
        ar_obj.insert("rulesConnection".into(), Value::Object(conn));
        ar_obj.insert("count".into(), json!(total_count));
        if with_typename {
            ar_obj.insert(
                "__typename".into(),
                Value::String("AssignmentAllocationRules".into()),
            );
        }
        Value::Object(ar_obj)
        }
    } else {
        Value::Null
    };

    let mut a_obj = Map::new();
    a_obj.insert("peerReviews".into(), Value::Object(pr_obj));
    a_obj.insert("allocationRules".into(), alloc_rules_val);
    if with_typename {
        a_obj.insert("__typename".into(), Value::String("Assignment".into()));
    }

    let mut data = Map::new();
    data.insert("assignment".into(), Value::Object(a_obj));
    if alloc_errors.is_empty() {
        Ok(req.call.json(data_response(data)))
    } else {
        let mut body = Map::new();
        body.insert("errors".into(), Value::Array(alloc_errors));
        body.insert("data".into(), Value::Object(data));
        Ok(req.call.json(Value::Object(body)))
    }
}

// ============================================================================
// Shared helpers for Batch 2 (Rubrics, AssessmentRatings, GradingStandards)
// ============================================================================

pub(super) struct ParsedRubricRating {
    pub(super) id: String,
    pub(super) description: String,
    pub(super) long_description: Option<String>,
    pub(super) points: f64,
}

pub(super) struct ParsedRubricCriterion {
    pub(super) id: String,
    pub(super) description: Option<String>,
    pub(super) long_description: Option<String>,
    pub(super) points: Option<f64>,
    pub(super) mastery_points: Option<f64>,
    pub(super) learning_outcome_id: Option<String>,
    pub(super) ignore_for_scoring: bool,
    pub(super) criterion_use_range: bool,
    pub(super) ratings: Option<Vec<ParsedRubricRating>>,
}

fn yaml_as_id_str(v: &Yaml) -> Option<String> {
    match v {
        Yaml::Str(s) | Yaml::Symbol(s) => Some(s.clone()),
        Yaml::Int(n) => Some(n.to_string()),
        Yaml::BigInt(n) => Some(n.to_string()),
        _ => None,
    }
}

/// GraphQL::Types::Float.coerce_result uses Ruby #to_f, including
/// String's numeric prefix and zero for an empty or non-numeric string.
fn yaml_as_opt_f64(v: &Yaml) -> Result<Option<f64>, Fallback> {
    use crate::api::raised::{ruby_inspect_yaml, yaml_class};
    match v {
        Yaml::Nil => Ok(None),
        Yaml::Str(s) => Ok(Some(crate::routes::outcomes_rubrics::ruby_to_f(s))),
        Yaml::BigDecimal(s) => yaml::parse_bigdecimal(s).map(Some).map_err(|_| {
            Fallback::raised("TypeError", "load failed: invalid character in the marshaled string".into())
        }),
        Yaml::Int(_) | Yaml::Float(_) => Ok(v.as_f64()),
        _ => {
            let target = match v {
                Yaml::Bool(_) | Yaml::Symbol(_) => ruby_inspect_yaml(v),
                _ => format!("an instance of {}", yaml_class(v)),
            };
            Err(Fallback::raised("NoMethodError", format!("undefined method 'to_f' for {target}")))
        }
    }
}

/// Explicit RubricCriterionType methods read object[:key]. GraphQL's
/// default field reader also tries a string key.
fn criterion_field<'a>(v: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    match v {
        Yaml::HashWithIndifferentAccess(_) => v.get(key),
        Yaml::Hash(fields) => fields.iter().find_map(|(k, value)| {
            matches!(k, Yaml::Symbol(s) if s == key).then_some(value)
        }),
        _ => None,
    }
}

fn yaml_as_truthy(v: &Yaml) -> bool {
    !matches!(v, Yaml::Nil | Yaml::Bool(false))
}

pub(super) fn parse_rubric_criteria(data: Option<&str>) -> Result<Vec<ParsedRubricCriterion>, Fallback> {
    Ok(rubric_criteria(data, "rubric.criteria", false)?.unwrap_or_default())
}

pub(super) fn rubric_criteria(data: Option<&str>, path: &str, count: bool) -> Result<Option<Vec<ParsedRubricCriterion>>, Fallback> {
    use crate::api::raised::{ruby_inspect_yaml, yaml_class};
    let Some(raw) = data.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let cleaned = raw.replace(": !str ", ": ");
    let doc = crate::api::raised::yaml(&cleaned)?;
    let Some(arr) = doc.as_array() else {
        // Rubric#data is untyped. A Hash iterates as [key, value]
        // pairs, which lack the id method requested by the query.
        if let Some(pairs) = doc.as_hash() {
            let Some((key, value)) = pairs.first() else { return Ok(Some(vec![])) };
            let pair = format!("[{}, {}]", ruby_inspect_yaml(key), ruby_inspect_yaml(value));
            return Err(Fallback::raised("RuntimeError", format!(
                "              Failed to implement LegacyIDInterface._id, tried:\n\n              - `Types::RubricCriterionType#_id`, which did not exist\n              - `Array#id`, which did not exist\n              - Looking up hash key `:id` or `\"id\"` on `{pair}`, but it wasn't a Hash\n\n              To implement this field, define one of the methods above (and check for typos), or supply a `fallback_value`.\n"
            )));
        }
        return match doc {
            Yaml::Nil => Ok(None),
            // CourseRubricsQuery resolves criteriaCount before criteria.
            Yaml::Str(_) if count => Err(Fallback::raised(
                "ArgumentError", "wrong number of arguments (given 0, expected 1+)".into(),
            )),
            _ if count => Err(Fallback::raised(
                "NoMethodError", format!("undefined method 'count' for an instance of {}", yaml_class(&doc)),
            )),
            _ => Err(Fallback::raised(
                "GraphQL::Execution::Interpreter::ListResultFailedError",
                format!(
                    "Failed to build a GraphQL list result for field `Rubric.criteria` at path `{path}`.\nExpected `{}` ({}) to implement `.each` to satisfy the GraphQL return type `[RubricCriterion!]!`.\n caused by undefined method 'each' for an instance of {}",
                    ruby_inspect_yaml(&doc), yaml_class(&doc), yaml_class(&doc),
                ),
            )),
        };
    };
    let mut out = Vec::with_capacity(arr.len());
    for c in arr {
        let id = c.get("id").and_then(yaml_as_id_str).unwrap_or_default();
        let description = c.get("description").and_then(Yaml::as_str).map(str::to_string);
        let long_description = c
            .get("long_description")
            .and_then(Yaml::as_str)
            .map(str::to_string);
        let points = match c.get("points") {
            Some(v) => yaml_as_opt_f64(v)?,
            None => None,
        };
        let mastery_points = match c.get("mastery_points") {
            Some(v) => yaml_as_opt_f64(v)?,
            None => None,
        };
        let learning_outcome_id = c.get("learning_outcome_id").and_then(yaml_as_id_str);
        let ignore_for_scoring = criterion_field(c, "ignore_for_scoring").is_some_and(yaml_as_truthy);
        let criterion_use_range = criterion_field(c, "criterion_use_range").is_some_and(yaml_as_truthy);
        let mut ratings = Vec::new();
        let ratings_input = criterion_field(c, "ratings").and_then(Yaml::as_array);
        if let Some(rarr) = ratings_input {
            for r in rarr {
                let rid = r.get("id").and_then(yaml_as_id_str).unwrap_or_default();
                let rdesc = r
                    .get("description")
                    .and_then(Yaml::as_str)
                    .unwrap_or("")
                    .to_string();
                let rldesc = r
                    .get("long_description")
                    .and_then(Yaml::as_str)
                    .map(str::to_string);
                let rpts = match r.get("points") {
                    Some(v) => yaml_as_opt_f64(v)?.unwrap_or(0.0),
                    None => 0.0,
                };
                ratings.push(ParsedRubricRating {
                    id: rid,
                    description: rdesc,
                    long_description: rldesc,
                    points: rpts,
                });
            }
        }
        out.push(ParsedRubricCriterion {
            id,
            description,
            long_description,
            points,
            mastery_points,
            learning_outcome_id,
            ignore_for_scoring,
            criterion_use_range,
            ratings: ratings_input.map(|_| ratings),
        });
    }
    Ok(Some(out))
}

fn simple_val_opt_str(pairs: &[(String, SimpleVal)], key: &str) -> Option<String> {
    pairs.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
        SimpleVal::Str(s) => Some(s.clone()),
        SimpleVal::Int(n) => Some(n.to_string()),
        _ => None,
    })
}

/// `Submission#rubric_assessments_for_attempt`: self assessments and those for
/// `effective_attempt` as they are, else the latest version whose model is for
/// it (`assessment.versions.find { |v| v.model.artifact_attempt == attempt }`).
/// `RubricAssessmentType#assessor` without `read_assessor` on a moderated
/// assignment: `User.new(name: "Grader N")`. Its null `_id` nulls `assessor`
/// with an error at `path`; an assessor without a slot-taking grader raises
/// (`anonymize_grader_identity(nil)`).
async fn anonymized_assessor_error(
    req: &GqlRequest,
    assignment_id: i64,
    assessor_id: i64,
    fields: &[&str],
    path: Vec<Value>,
) -> Result<Option<Value>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let graders = ggdb::slot_taking_moderation_grader_ids(pool, assignment_id)
        .await
        .map_err(super::raised::db_err)?;
    if !graders.contains(&assessor_id) {
        return Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()));
    }
    let mut at = fields.to_vec();
    at.push("_id");
    let Some((line, column)) = super::helpers::field_path_pos(&req.raw_query, &at) else {
        return Ok(None);
    };
    let mut path = path;
    path.push(json!("_id"));
    Ok(Some(json!({
        "message": "Cannot return null for non-nullable field User._id",
        "locations": [{"line": line, "column": column}],
        "path": path,
    })))
}

/// `Submission#visible_rubric_assessments_for` without provisional ones: none
/// unless the assignment's `rubric_association` is active, then only its
/// assessments; published moderated grades keep the selected grading one.
pub(super) async fn visible_rubric_assessments(
    pool: &canvas_db::PgPool,
    assignment_id: i64,
    moderated_published: bool,
    mut ras: Vec<ggdb::RubricAssessmentRow>,
) -> Result<Vec<ggdb::RubricAssessmentRow>, Fallback> {
    let target = ggdb::assignment_grading_association(pool, assignment_id)
        .await
        .map_err(super::raised::db_err)?
        .filter(|(_, active)| *active)
        .map(|(id, _)| id);
    ras.retain(|a| target.is_some() && a.rubric_association_id == target);
    if moderated_published {
        let selected = ras.iter().position(|a| a.assessment_type.as_deref() == Some("grading"));
        ras = selected.map(|i| ras.swap_remove(i)).into_iter().collect();
    }
    Ok(ras)
}

pub(super) async fn rubric_assessments_for_attempt(
    pool: &canvas_db::PgPool,
    ras: &[ggdb::RubricAssessmentRow],
    effective_attempt: Option<i32>,
) -> Result<Vec<ggdb::RubricAssessmentRow>, Fallback> {
    let stale: Vec<i64> = ras
        .iter()
        .filter(|ra| ra.artifact_attempt != effective_attempt && ra.assessment_type.as_deref() != Some("self_assessment"))
        .map(|ra| ra.id)
        .collect();
    let versions = ggdb::rubric_assessment_version_yamls(pool, &stale).await.map_err(super::raised::db_err)?;
    let mut out = Vec::with_capacity(ras.len());
    let mut from_versions = Vec::new();
    for ra in ras {
        if !stale.contains(&ra.id) {
            out.push(ra.clone());
            continue;
        }
        for (_, raw) in versions.iter().filter(|(id, _)| *id == ra.id) {
            let model = version_model(raw)?;
            if model.artifact_attempt == effective_attempt {
                from_versions.push(out.len());
                out.push(model);
                break;
            }
        }
    }
    // a version model loads its `assessor` by id
    let assessor_ids: Vec<i64> = from_versions.iter().filter_map(|&i| out[i].assessor_id).collect();
    let names = ggdb::user_names(pool, &assessor_ids).await.map_err(super::raised::db_err)?;
    for &i in &from_versions {
        if let Some((_, name, short)) = names.iter().find(|(id, _, _)| Some(*id) == out[i].assessor_id) {
            out[i].assessor_name = name.clone();
            out[i].assessor_short_name = short.clone();
        }
    }
    Ok(out)
}

/// `SimplyVersioned::Version#model` of a `RubricAssessment`: a new record
/// given each attribute the version's YAML stored.
fn version_model(raw: &str) -> Result<ggdb::RubricAssessmentRow, Fallback> {
    let unmodeled = |what: &str| crate::api::raised::yaml_err(yaml::Error::Unsupported(what.into()));
    let doc = crate::api::raised::yaml(raw)?;
    let int = |key: &str| -> Result<Option<i64>, Fallback> {
        match doc.get(key) {
            None | Some(Yaml::Nil) => Ok(None),
            Some(Yaml::Int(n)) => Ok(Some(*n)),
            Some(_) => Err(unmodeled(key)),
        }
    };
    let text = |key: &str| -> Result<Option<String>, Fallback> {
        match doc.get(key) {
            None | Some(Yaml::Nil) => Ok(None),
            Some(Yaml::Str(s)) => Ok(Some(s.clone())),
            Some(_) => Err(unmodeled(key)),
        }
    };
    let score = match doc.get("score") {
        None | Some(Yaml::Nil) => None,
        Some(v) => Some(v.as_f64().ok_or_else(|| unmodeled("score"))?),
    };
    let data = match doc.get("data") {
        None | Some(Yaml::Nil) => None,
        Some(v @ Yaml::Array(_)) => Some(yaml::encode(v)),
        Some(_) => return Err(unmodeled("data")),
    };
    Ok(ggdb::RubricAssessmentRow {
        id: int("id")?.ok_or_else(|| unmodeled("id"))?,
        user_id: int("user_id")?,
        rubric_id: int("rubric_id")?,
        rubric_association_id: int("rubric_association_id")?,
        score,
        data,
        assessment_type: text("assessment_type")?,
        assessor_id: int("assessor_id")?,
        assessor_name: None,
        assessor_short_name: None,
        artifact_attempt: int("artifact_attempt")?.map(|n| n as i32),
    })
}

pub(super) fn build_assessment_ratings_json(
    ra: &ggdb::RubricAssessmentRow,
    criterion_ids: &HashSet<String>,
    include_rubric_query_fields: bool,
    with_typename: bool,
) -> Result<Value, Fallback> {
    if ra.data.is_none() {
        return Ok(Value::Null);
    }
    let parsed = submissions_rows::parse_rubric_assessment_data(ra.data.as_deref())
        .map_err(|e| crate::api::raised::yaml_err(canvas_core::yaml::Error::Unsupported(e)))?;
    let mut out = Vec::with_capacity(parsed.len());
    for item in parsed {
        let crit_val = match item.criterion_id.as_deref() {
            Some(cid) if criterion_ids.contains(cid) => {
                let mut cm = Map::new();
                cm.insert("_id".into(), Value::String(cid.to_string()));
                if with_typename {
                    cm.insert("__typename".into(), Value::String("RubricCriterion".into()));
                }
                Value::Object(cm)
            }
            _ => Value::Null,
        };
        let comments_html = simple_val_opt_str(&item.raw_pairs, "comments_html");
        let description = simple_val_opt_str(&item.raw_pairs, "description");
        let outcome_id = simple_val_opt_str(&item.raw_pairs, "learning_outcome_id");

        let mut m = Map::new();
        m.insert(
            "_id".into(),
            item.rating_id.map(Value::String).unwrap_or(Value::Null),
        );
        m.insert("criterion".into(), crit_val);
        m.insert(
            "comments".into(),
            item.comments.map(Value::String).unwrap_or(Value::Null),
        );
        if include_rubric_query_fields {
            m.insert(
                "comments_html".into(),
                comments_html.map(Value::String).unwrap_or(Value::Null),
            );
            m.insert(
                "description".into(),
                description.map(Value::String).unwrap_or(Value::Null),
            );
            m.insert(
                "outcome".into(),
                match outcome_id {
                    Some(oid) => {
                        let mut om = Map::new();
                        om.insert("_id".into(), Value::String(oid));
                        if with_typename {
                            om.insert("__typename".into(), Value::String("LearningOutcome".into()));
                        }
                        Value::Object(om)
                    }
                    None => Value::Null,
                },
            );
            m.insert("points".into(), json_f64(item.points));
            m.insert(
                "artifactAttempt".into(),
                json!(ra.artifact_attempt.unwrap_or(0)),
            );
            m.insert("rubricAssessmentId".into(), Value::String(ra.id.to_string()));
        } else {
            m.insert(
                "commentsHtml".into(),
                comments_html.map(Value::String).unwrap_or(Value::Null),
            );
            m.insert(
                "description".into(),
                description.map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("points".into(), json_f64(item.points));
        }
        if with_typename {
            m.insert(
                "__typename".into(),
                Value::String("RubricAssessmentRating".into()),
            );
        }
        out.push(Value::Object(m));
    }
    Ok(Value::Array(out))
}

pub(super) fn non_digital_submission(submission_types: Option<&str>) -> bool {
    matches!(
        submission_types.unwrap_or("").trim(),
        "on_paper" | "none" | "not_graded" | ""
    )
}

fn html_needs_user_content_rewrite(s: &str) -> bool {
    s.contains("/files/")
        || s.contains("data-api-endpoint")
        || s.contains("instructure_file_link")
        || s.contains("media_comment")
        || s.contains("$CANVAS_")
        || s.contains("<img")
        || s.contains("<a ")
}

pub(super) async fn course_has_restrict_quantitative_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    account_id: i64,
) -> Result<bool, Fallback> {
    if let Some(gs_row) = ggdb::course_grading_standard_row(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    {
        if let Some(ref raw_s) = gs_row.settings {
            if let Ok(doc) = yaml::decode(raw_s) {
                if doc
                    .get("restrict_quantitative_data")
                    .and_then(Yaml::as_bool)
                    .unwrap_or(false)
                {
                    return Ok(true);
                }
            }
        }
    }
    let acct_settings = gradebook_rows::account_chain_settings(pool, account_id)
        .await
        .map_err(super::raised::db_err)?;
    for (_, raw_s) in acct_settings {
        if let Some(ref s) = raw_s {
            if let Ok(doc) = yaml::decode(s) {
                if doc
                    .get("restrict_quantitative_data")
                    .and_then(Yaml::as_bool)
                    .unwrap_or(false)
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

pub(super) const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

pub(super) fn parse_standard_data_local(raw: Option<&str>, version: Option<i32>) -> Option<Vec<(String, f64)>> {
    let ver = version.unwrap_or(1);
    if ver != 1 && ver != 2 {
        return None;
    }
    let val = yaml::decode(raw?).ok()?;
    let rows = val.as_array()?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let pair = row.as_array()?;
        if pair.len() != 2 {
            return None;
        }
        let name = pair[0].as_str()?.to_string();
        let v = match &pair[1] {
            Yaml::Int(n) => *n as f64,
            Yaml::Float(f) => *f,
            Yaml::BigDecimal(s) => yaml::parse_bigdecimal(s).ok()?,
            _ => return None,
        };
        if !v.is_finite() {
            return None;
        }
        out.push((name, v));
    }
    if ver == 1 && !out.is_empty() {
        for i in 0..out.len() - 1 {
            out[i].1 = out[i + 1].1 + 0.01;
        }
        out.last_mut().expect("non-empty").1 = 0.0;
    }
    Some(out)
}

async fn rubric_effective_hide_points(
    req: &GqlRequest,
    env: &Env<'_>,
    facts: &canvas_policy::facts::Facts,
    now: NaiveDateTime,
    course_id: i64,
    base_hide_points: bool,
) -> Result<bool, Fallback> {
    if base_hide_points {
        return Ok(true);
    }
    let pool = req.call.ctx.app.db.default_pool();
    let Some(cr) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return Ok(false);
    };
    let root_target = Target::account(env, cr.root_account_id)
        .await
        .map_err(super::raised::db_err)?;
    if !env
        .feature_enabled(&root_target, "restrict_quantitative_data")
        .await
        .unwrap_or(false)
    {
        return Ok(false);
    }
    if !course_has_restrict_quantitative_data(pool, cr.id, cr.account_id).await? {
        return Ok(false);
    }
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let is_account_admin = flags
        .settle(env, |f| {
            let p = Policy::new(facts, f, now);
            facts
                .accounts
                .get(&AccountId(cr.account_id))
                .is_some_and(|a| p.grants(a, Some(UserId(req.user_id)), "manage"))
        })
        .await
        .map_err(super::raised::db_err)?;
    Ok(!is_account_admin)
}

// ============================================================================
// 10. GetPeerReviewAssignment
// ============================================================================

/// What `FileType#submission_preview_url`'s `get_canvadoc_url` shares across
/// a peer review assignment's files, once `Canvadocs.enabled?`.
struct PeerReviewPreviews {
    iwork: bool,
    anonymous_instructor_annotations: Value,
    enrollment_type: Value,
    user_global_id: i64,
    hmac_key: String,
}

async fn peer_review_previews(
    req: &GqlRequest,
    asgn: &ggdb::PeerReviewAssignmentDetailRow,
    read_as_admin: bool,
    can_manage_grades: bool,
) -> Result<Option<PeerReviewPreviews>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if canvas_db::canvadoc_rows::canvadocs_settings(pool).await.map_err(super::raised::db_err)?.is_none() {
        return Ok(None);
    }
    // `assignment.anonymous_instructor_annotations && course.grants_right?(:manage_grades)`
    let anonymous_instructor_annotations =
        match canvas_db::canvadoc_rows::anonymous_instructor_annotations(pool, asgn.id).await.map_err(super::raised::db_err)? {
            Some(true) => Value::Bool(can_manage_grades),
            Some(false) => Value::Bool(false),
            None => Value::Null,
        };
    // `CoursesHelper.user_type`
    let enrollment_type =
        match canvas_db::canvadoc_rows::first_enrollment_type(pool, asgn.context_id, req.user_id).await.map_err(super::raised::db_err)? {
            Some(t) => {
                let t = t.replace("Enrollment", "").to_ascii_lowercase();
                Value::String(if matches!(t.as_str(), "studentview" | "observer") { "student".into() } else { t })
            }
            None if read_as_admin => Value::String("admin".into()),
            None => Value::Null,
        };
    Ok(Some(PeerReviewPreviews {
        iwork: super::ops_reads::flag_on(req, asgn.root_account_id, "docviewer_enable_iwork_files").await?,
        anonymous_instructor_annotations,
        enrollment_type,
        user_global_id: crate::routes::speedgrader::common::global_id(pool, req.user_id).await?,
        hmac_key: req.call.ctx.app.encryption_keys.current().clone(),
    }))
}

/// `SubmissionInterface#attachments` on a peer review: `FileType` with
/// `url`'s reviewer download routes and `submission_preview_url`.
#[allow(clippy::too_many_arguments)]
async fn peer_review_files(
    req: &GqlRequest,
    asgn: &ggdb::PeerReviewAssignmentDetailRow,
    ar: &ggdb::AssessmentRequestDetailRow,
    ids: &[i64],
    reviewer: bool,
    can_read_sub: bool,
    previews: Option<&PeerReviewPreviews>,
    with_typename: bool,
) -> Result<Result<Vec<Value>, usize>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let rows: HashMap<i64, gmdb::ModuleItemFileRow> = gmdb::module_item_files(pool, ids)
        .await
        .map_err(super::raised::db_err)?
        .into_iter()
        .map(|f| (f.id, f))
        .collect();
    // IDLoader returns nil for a permanently removed attachment. The
    // list is nullable but its elements are not, so bubble to attachments.
    if let Some(index) = ids.iter().position(|id| !rows.contains_key(id)) {
        return Ok(Err(index));
    }
    // `attachment_access_blocked?`: a submission `:read` grant overrides a lock
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await.map_err(super::raised::db_err)?.map(|a| a.id);
    let lock_exempt = match site_admin {
        Some(sa) if can_read_sub => super::ops_reads::flag_on(req, sa, "peer_reviewer_locked_file_access").await?,
        _ => false,
    };
    let mut built = super::ops_modules::file_content(req, &rows, lock_exempt).await?;
    // `thumbnail_url` checks `locked_for?` alone
    let mut thumbs = if lock_exempt { Some(super::ops_modules::module_file_content(req, &rows).await?) } else { None };
    let canvadoc = match previews {
        Some(_) if can_read_sub => canvas_db::canvadoc_rows::canvadoc_attachments(pool, ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|a| (a.id, a))
            .collect(),
        _ => HashMap::new(),
    };
    let origin = req.call.origin.as_str();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let (f, m) = (&rows[id], built.remove(id).unwrap_or_default());
        let blocked = m.get("url").is_some_and(Value::is_null);
        let url = if blocked {
            Value::Null
        } else if reviewer {
            let base = format!("{origin}/courses/{}/assignments/{}", asgn.context_id, asgn.id);
            if asgn.anonymous_peer_reviews == Some(true) {
                let Some(anon) = ar.sub_anonymous_id.as_deref() else {
                    return Err(Fallback::raised("ActionController::UrlGenerationError", format!(
                        "No route matches {{action: \"show\", anonymous_id: nil, assignment_id: {}, controller: \"submissions/anonymous_downloads\", course_id: {}, download: {id}}}",
                        asgn.id, asgn.context_id,
                    )));
                };
                Value::String(format!("{base}/anonymous_submissions/{anon}?download={id}"))
            } else {
                Value::String(format!("{base}/submissions/{}?download={id}", ar.sub_user_id))
            }
        } else {
            m.get("url").cloned().unwrap_or(Value::Null)
        };
        let preview = match (previews, canvadoc.get(id)) {
            (Some(p), Some(a)) if !blocked && crate::routes::submissions::canvadoc_links::canvadocable(a, p.iwork) => {
                use crate::routes::submissions::canvadoc_links::uri_escape;
                // `preview_params`: `opts.merge(user_id:, attachment_id:, type:).to_json`
                let blob = format!(
                    "{{\"anonymous_instructor_annotations\":{},\"submission_id\":{},\"enable_annotations\":true,\"enrollment_type\":{},\"user_id\":{},\"attachment_id\":{id},\"type\":\"canvadoc\"}}",
                    p.anonymous_instructor_annotations, ar.asset_id, p.enrollment_type, p.user_global_id,
                );
                let hmac = crate::routes::lti::crypto::hmac_sha1_hex(&blob, &p.hmac_key);
                Value::String(format!("/api/v1/canvadoc_session?blob={}&hmac={}", uri_escape(&blob), uri_escape(&hmac)))
            }
            _ => Value::Null,
        };
        let mut v = Map::new();
        v.insert("_id".into(), Value::String(id.to_string()));
        v.insert("displayName".into(), f.display_name.clone().map(Value::String).unwrap_or(Value::Null));
        v.insert("mimeClass".into(), Value::String(canvas_serializers::attachment::mime_class(f.content_type.as_deref()).into()));
        v.insert("size".into(), m.get("size").cloned().unwrap_or(Value::Null));
        let thumb = match thumbs.as_mut() {
            Some(t) => t.remove(id).and_then(|mut t| t.remove("thumbnailUrl")),
            None => m.get("thumbnailUrl").cloned(),
        };
        v.insert("thumbnailUrl".into(), thumb.unwrap_or(Value::Null));
        v.insert("submissionPreviewUrl".into(), preview);
        v.insert("url".into(), url);
        if with_typename {
            v.insert("__typename".into(), Value::String("File".into()));
        }
        out.push(Value::Object(v));
    }
    Ok(Ok(out))
}

async fn peer_review_assignment(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return super::variables::required_variable(req, "assignmentId");
    };
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return super::variables::required_variable(req, "userId");
    };
    let asgn_id = match super::helpers::root_id_arg(req, &raw_aid, "Assignment", "assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    // `SubmissionSearchFilterInput.userId` has no prepare: `SubmissionSearch`
    // does `where(user_id: raw)`, so a relay id finds nothing
    let target_uid = crate::api::find::where_id(&raw_uid).unwrap_or(crate::api::find::NO_ROW);

    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = ggdb::find_peer_review_assignment_detail(pool, asgn_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "assignment");
    };
    if asgn.type_name.as_deref() != Some("Assignment") || asgn.context_type != "Course" {
        return null_field(req, "assignment");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![asgn.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_read_roster, can_admin_vis, can_manage_or_view, can_view_all_grades, can_read_grades) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let a_read = facts
                .coursework
                .assignments
                .get(&asgn.id)
                .is_some_and(|a| p.grants(a, u, "read"));
            let (rr, adm, mv, vag, rg) = facts
                .courses
                .get(&CourseId(asgn.context_id))
                .map(|c| {
                    (
                        p.grants(c, u, "read_roster"),
                        grants_any(
                            &p,
                            c,
                            u,
                            &[
                                "read_as_admin",
                                "view_all_grades",
                                "manage_grades",
                                "manage_students",
                                "allow_course_admin_actions",
                            ],
                        ),
                        grants_any(&p, c, u, &["manage_grades", "view_all_grades"]),
                        p.grants(c, u, "view_all_grades"),
                        p.grants(c, u, "read_grades"),
                    )
                })
                .unwrap_or((false, false, false, false, false));
            (a_read, rr, adm, mv, vag, rg)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "assignment");
    }

    let pr_alloc_enabled =
        course_feature_enabled(&env, asgn.context_id, "peer_review_allocation_and_grading").await?;
    let pr_sub = if pr_alloc_enabled && asgn.peer_reviews == Some(true) {
        ggdb::find_peer_review_sub_assignment_dates(pool, asgn.id)
            .await
            .map_err(super::raised::db_err)?
    } else {
        None
    };

    let mut ov_check_ids = vec![asgn.id];
    if let Some(ref ps) = pr_sub {
        ov_check_ids.push(ps.id);
    }
    let with_overrides = ggdb::assignments_with_active_overrides(pool, &ov_check_ids)
        .await
        .map_err(super::raised::db_err)?;
    let (eff_asgn_due_at, eff_pr_dates) = if !with_overrides.is_empty() {
        if let Some(ref ps) = pr_sub {
            if with_overrides.contains(&ps.id) {
                let extra_scope = CourseworkScope {
                    assignments: vec![ps.id],
                    ..Default::default()
                };
                coursework_facts::load(pool, &mut facts, &extra_scope)
                    .await
                    .map_err(super::raised::db_err)?;
            }
        }
        let u = Some(UserId(req.user_id));
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let adue = if with_overrides.contains(&asgn.id) {
                    facts
                        .coursework
                        .assignments
                        .get(&asgn.id)
                        .map(|a| p.assignment_overridden_dates(a, u).2)
                        .unwrap_or(asgn.due_at.map(Into::into))
                } else {
                    asgn.due_at.map(Into::into)
                };
                let prd = pr_sub.as_ref().map(|ps| {
                    if with_overrides.contains(&ps.id) {
                        facts
                            .coursework
                            .assignments
                            .get(&ps.id)
                            .map(|a| p.assignment_overridden_dates(a, u))
                            .unwrap_or((ps.unlock_at.map(Into::into), ps.lock_at.map(Into::into), ps.due_at.map(Into::into)))
                    } else {
                        (ps.unlock_at.map(Into::into), ps.lock_at.map(Into::into), ps.due_at.map(Into::into))
                    }
                });
                (adue, prd)
            })
            .await
            .map_err(super::raised::db_err)?
    } else {
        (
            asgn.due_at.map(Into::into),
            pr_sub.as_ref().map(|ps| (ps.unlock_at.map(Into::into), ps.lock_at.map(Into::into), ps.due_at.map(Into::into))),
        )
    };

    // `AssignmentType#description`: `low_level_locked_for?(check_policies: true)`
    let me = Some(UserId(req.user_id));
    let (read_as_admin, paces, unlock_at, lock_at, could_be_locked, can_manage_grades, quiz_visible) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let c = facts.courses.get(&CourseId(asgn.context_id));
            let (u, l, cbl) = match facts.coursework.assignments.get(&asgn.id) {
                Some(a) => {
                    let (u, l, _) = p.assignment_overridden_dates(a, me);
                    (u, l, a.could_be_locked)
                }
                None => (asgn.unlock_at.map(Into::into), asgn.lock_at.map(Into::into), false),
            };
            (
                c.is_some_and(|c| p.grants(c, me, "read_as_admin")),
                c.is_some_and(|c| c.settings.truthy("enable_course_paces")),
                u,
                l,
                cbl,
                c.is_some_and(|c| p.grants(c, me, "manage_grades")),
                c.is_some_and(|c| c.is_public || p.grants(c, me, "participate_as_student")),
            )
        })
        .await
        .map_err(super::raised::db_err)?;
    let mut touch_unlock = None;
    let desc_val = match asgn.description.as_deref() {
        None => Value::Null,
        Some(d) if d.trim().is_empty() => Value::Null,
        Some(d) => {
            let hidden = if read_as_admin {
                false
            } else {
                touch_unlock = unlock_at.and_then(|t| t.naive()).filter(|u| *u > now && *u < now + chrono::TimeDelta::hours(1));
                if !paces && unlock_at.is_some_and(|u| u > now.into()) {
                    true
                } else if could_be_locked
                    && super::ops_reads::assignment_module_locked(req, asgn.context_id, asgn.id, req.user_id).await?
                {
                    true
                } else if !paces && lock_at.is_some_and(|l| l < now.into()) {
                    false
                } else {
                    let kind = match asgn.submission_types.as_deref() {
                        Some("discussion_topic") => "DiscussionTopic",
                        Some("wiki_page") if facts.courses.get(&CourseId(asgn.context_id))
                            .is_some_and(|c| c.settings.truthy("conditional_release")) => "WikiPage",
                        Some("online_quiz") => "Quizzes::Quiz",
                        _ => "",
                    };
                    match ggdb::peer_review_submittable(pool, asgn.id, kind, req.user_id).await? {
                        Some((id, true)) => {
                            super::ops_reads::item_module_locked(req, asgn.context_id, kind, id, req.user_id).await?
                                || (kind == "Quizzes::Quiz" && !quiz_visible)
                        }
                        _ => false,
                    }
                }
            };
            if hidden {
                Value::Null
            } else {
                let location = format!("assignment_{}", asgn.id);
                let c = crate::user_content::Content {
                    ctx_type: "Course",
                    ctx_id: asgn.context_id,
                    media_ctx: Some(("courses", asgn.context_id)),
                    location: Some(&location),
                    viewer: Some(req.user_id),
                    is_public: false,
                };
                Value::String(crate::user_content::rewrite(&req.call, d, &c).await?)
            }
        }
    };

    // SubmissionsConnection for userId
    let user_subs = if can_manage_or_view || (can_read_grades && target_uid == req.user_id) {
        let can_see_target = if can_manage_or_view {
            let vis = super::helpers::EnrollmentVisibility::load(
                pool,
                asgn.context_id,
                req.user_id,
                can_read_roster,
                can_admin_vis,
            )
            .await?;
            gdb::course_current_user_enrollments(pool, asgn.context_id)
                .await
                .map_err(super::raised::db_err)?
                .into_iter()
                .any(|e| {
                    e.id == target_uid
                        && vis.user_scope_admits(
                            e.course_section_id,
                            &e.enrollment_type,
                            &e.workflow_state,
                            e.id,
                        )
                })
        } else {
            true
        };
        if !can_see_target {
            Vec::new()
        } else {
            ggdb::assignment_user_submissions_brief(pool, asgn.id, target_uid)
                .await
                .map_err(super::raised::db_err)?
        }
    } else {
        Vec::new()
    };

    let sub_page = paginate_connection(&user_subs, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let sub_nodes: Vec<Value> = sub_page
        .edges
        .into_iter()
        .map(|(_, s)| {
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(s.id.to_string()));
            m.insert("submittedAt".into(), opt_iso8601(s.submitted_at));
            if with_typename {
                m.insert("__typename".into(), Value::String("Submission".into()));
            }
            Value::Object(m)
        })
        .collect();
    let mut sub_conn = Map::new();
    sub_conn.insert("nodes".into(), Value::Array(sub_nodes));
    if with_typename {
        sub_conn.insert(
            "__typename".into(),
            Value::String("SubmissionConnection".into()),
        );
    }

    // Rubric & RubricAssociation
    let rubric_row = ggdb::find_active_rubric_for_assignment(pool, asgn.id)
        .await
        .map_err(super::raised::db_err)?;
    let mut criterion_ids: HashSet<String> = HashSet::new();
    let (rubric_val, rubric_assoc_val) = if let Some(ref rr) = rubric_row {
        let effective_hide_points = rubric_effective_hide_points(
            req,
            &env,
            &facts,
            now,
            asgn.context_id,
            rr.hide_points,
        )
        .await?;
        let criteria = parse_rubric_criteria(rr.rubric_data.as_deref())?;
        for c in &criteria {
            criterion_ids.insert(c.id.clone());
        }
        let crit_vals: Vec<Value> = criteria
            .iter()
            .map(|c| {
                let r_vals: Vec<Value> = c
                    .ratings
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(|r| {
                        let mut rm = Map::new();
                        rm.insert("_id".into(), Value::String(r.id.clone()));
                        rm.insert("description".into(), Value::String(r.description.clone()));
                        rm.insert(
                            "longDescription".into(),
                            r.long_description
                                .clone()
                                .map(Value::String)
                                .unwrap_or(Value::Null),
                        );
                        rm.insert("points".into(), json!(r.points));
                        if with_typename {
                            rm.insert("__typename".into(), Value::String("RubricRating".into()));
                        }
                        Value::Object(rm)
                    })
                    .collect();
                let mut cm = Map::new();
                cm.insert("_id".into(), Value::String(c.id.clone()));
                cm.insert(
                    "description".into(),
                    c.description
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                cm.insert(
                    "longDescription".into(),
                    c.long_description
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                cm.insert("points".into(), json_f64(c.points));
                cm.insert("criterionUseRange".into(), Value::Bool(c.criterion_use_range));
                cm.insert("ratings".into(), c.ratings.as_ref().map_or(Value::Null, |_| Value::Array(r_vals)));
                cm.insert("ignoreForScoring".into(), Value::Bool(c.ignore_for_scoring));
                cm.insert("masteryPoints".into(), json_f64(c.mastery_points));
                cm.insert(
                    "learningOutcomeId".into(),
                    c.learning_outcome_id
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                if with_typename {
                    cm.insert("__typename".into(), Value::String("RubricCriterion".into()));
                }
                Value::Object(cm)
            })
            .collect();

        let mut rub = Map::new();
        rub.insert("_id".into(), Value::String(rr.rubric_id.to_string()));
        rub.insert(
            "title".into(),
            rr.rubric_title
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        rub.insert("criteria".into(), Value::Array(crit_vals));
        rub.insert(
            "freeFormCriterionComments".into(),
            Value::Bool(rr.free_form_criterion_comments),
        );
        rub.insert(
            "hideScoreTotal".into(),
            Value::Bool(rr.rubric_hide_score_total),
        );
        rub.insert("pointsPossible".into(), json_f64(rr.points_possible));
        rub.insert(
            "ratingOrder".into(),
            Value::String(
                rr.rating_order
                    .clone()
                    .unwrap_or_else(|| "descending".to_string()),
            ),
        );
        rub.insert(
            "buttonDisplay".into(),
            Value::String(
                rr.button_display
                    .clone()
                    .unwrap_or_else(|| "points".to_string()),
            ),
        );
        if with_typename {
            rub.insert("__typename".into(), Value::String("Rubric".into()));
        }

        let mut ra_obj = Map::new();
        ra_obj.insert("_id".into(), Value::String(rr.association_id.to_string()));
        ra_obj.insert("hidePoints".into(), Value::Bool(effective_hide_points));
        ra_obj.insert("hideScoreTotal".into(), Value::Bool(rr.hide_score_total));
        ra_obj.insert("useForGrading".into(), Value::Bool(rr.use_for_grading));
        if with_typename {
            ra_obj.insert("__typename".into(), Value::String("RubricAssociation".into()));
        }

        (Value::Object(rub), Value::Object(ra_obj))
    } else {
        (Value::Null, Value::Null)
    };

    // AssessmentRequestsForCurrentUser
    let ars = ggdb::assessment_requests_for_assessor_and_assignment(
        pool,
        asgn.id,
        asgn.context_id,
        req.user_id,
    )
    .await
    .map_err(super::raised::db_err)?;

    let ra_ids: Vec<i64> = ars.iter().filter_map(|a| a.rubric_assessment_id).collect();
    let ra_map: HashMap<i64, ggdb::RubricAssessmentRow> =
        ggdb::rubric_assessments_by_ids(pool, &ra_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();

    let honor_anon = if let Some(sa_id) = env.site_admin_id {
        let sa_target = Target::account(&env, sa_id)
            .await
            .map_err(super::raised::db_err)?;
        env.feature_enabled(&sa_target, "graphql_honor_anonymous_grading")
            .await
            .unwrap_or(false)
    } else {
        false
    };
    let anonymize_students = if honor_anon && asgn.anonymous_grading {
        if asgn.moderated_grading {
            asgn.grades_published_at.is_none()
        } else {
            !ggdb::unposted_anonymous_assignment_ids(pool, &[asgn.id])
                .await
                .map_err(super::raised::db_err)?
                .is_empty()
        }
    } else {
        false
    };

    let non_dig = non_digital_submission(asgn.submission_types.as_deref());
    let is_anon_pr = asgn.anonymous_peer_reviews == Some(true);
    let mut ar_vals = Vec::with_capacity(ars.len());
    let mut file_errors = Vec::new();
    let mut previews = None;
    for ar in &ars {
        let media_val = match ar.sub_media_comment_id.as_deref().filter(|m| !m.is_empty()) {
            Some(mid) => match ggdb::media_object_by_media_id(pool, mid).await.map_err(super::raised::db_err)? {
                Some((id, media_type, title)) => {
                    let mut m = Map::new();
                    m.insert("_id".into(), Value::String(id.to_string()));
                    m.insert(
                        "mediaType".into(),
                        media_type.filter(|t| matches!(t.as_str(), "audio" | "video")).map(Value::String).unwrap_or(Value::Null),
                    );
                    m.insert("title".into(), title.map(Value::String).unwrap_or(Value::Null));
                    if with_typename {
                        m.insert("__typename".into(), Value::String("MediaObject".into()));
                    }
                    Value::Object(m)
                }
                None => Value::Null,
            },
            None => Value::Null,
        };
        // `attachment_ids_for_version`
        let mut att_ids: Vec<i64> = ar
            .sub_attachment_ids
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(|id| super::ops_wave7::ruby_integer_cast(id).unwrap_or(0))
            .collect();
        att_ids.retain(|id| *id != 0);
        att_ids.extend(ar.sub_attachment_id);
        let mut seen = HashSet::new();
        att_ids.retain(|id| seen.insert(*id));
        let attachments_val = if att_ids.is_empty() {
            Value::Array(Vec::new())
        } else {
            // the submission's `:read`: its owner, a grader, or a peer reviewer
            // past the reviewer's own submission
            let reviewer = asgn.workflow_state == "published" && asgn.peer_reviews == Some(true);
            let assessor_submitted = non_dig || ar.assessor_sub_submission_type.is_some();
            let reviewer_reads = reviewer
                && if pr_alloc_enabled {
                    asgn.peer_review_submission_required != Some(true) || assessor_submitted
                } else {
                    assessor_submitted
                };
            let can_read_sub = ar.sub_user_id == req.user_id || can_manage_or_view || reviewer_reads;
            if previews.is_none() {
                previews = Some(peer_review_previews(req, &asgn, read_as_admin, can_manage_grades).await?);
            }
            match peer_review_files(req, &asgn, ar, &att_ids, reviewer, can_read_sub, previews.as_ref().and_then(Option::as_ref), with_typename).await? {
                Ok(files) => Value::Array(files),
                Err(index) => {
                    let path = ["assignment", "assessmentRequestsForCurrentUser", "submission", "attachments"];
                    let (line, column) = super::helpers::field_path_pos(&req.raw_query, &path).unwrap_or_default();
                    file_errors.push(json!({
                        "message": "Cannot return null for non-nullable element of type 'File' for Submission.attachments",
                        "locations": [{"line": line, "column": column}],
                        "path": [path[0], path[1], ar_vals.len(), path[2], path[3], index]
                    }));
                    Value::Null
                }
            }
        };
        let rewritten_body = match ar.sub_body.as_deref() {
            Some(b) if html_needs_user_content_rewrite(b) => {
                let loc = format!("assignment_{}", asgn.id);
                let c = crate::user_content::Content {
                    ctx_type: "Course",
                    ctx_id: asgn.context_id,
                    media_ctx: Some(("courses", asgn.context_id)),
                    location: Some(&loc),
                    viewer: Some(req.user_id),
                    is_public: false,
                };
                Some(crate::user_content::rewrite(&req.call, b, &c).await?)
            }
            Some(b) => Some(b.to_string()),
            None => None,
        };
        let asset_submitted = non_dig || ar.sub_submission_type.is_some();
        let available = if !asset_submitted {
            false
        } else if pr_alloc_enabled && asgn.peer_review_submission_required != Some(true) {
            true
        } else {
            non_dig || ar.assessor_sub_submission_type.is_some()
        };

        let ra_val = match ar.rubric_assessment_id.and_then(|id| ra_map.get(&id)) {
            Some(ra) => {
                let ratings =
                    build_assessment_ratings_json(ra, &criterion_ids, false, with_typename)?;
                let mut m = Map::new();
                m.insert("_id".into(), Value::String(ra.id.to_string()));
                m.insert("assessmentRatings".into(), ratings);
                if with_typename {
                    m.insert("__typename".into(), Value::String("RubricAssessment".into()));
                }
                Value::Object(m)
            }
            None => Value::Null,
        };

        let anon_id_val = if is_anon_pr {
            ar.sub_anonymous_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };

        let anon_user_val = if is_anon_pr {
            Value::Null
        } else {
            let mut u = Map::new();
            u.insert("_id".into(), Value::String(ar.user_id.to_string()));
            u.insert(
                "displayName".into(),
                ar.user_short_name
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            if with_typename {
                u.insert("__typename".into(), Value::String("User".into()));
            }
            Value::Object(u)
        };

        let hide_sub_user = honor_anon
            && ar.sub_user_id != req.user_id
            && (anonymize_students || (is_anon_pr && !can_view_all_grades));
        let sub_user_val = if hide_sub_user {
            Value::Null
        } else {
            let mut u = Map::new();
            u.insert("_id".into(), Value::String(ar.sub_user_id.to_string()));
            if with_typename {
                u.insert("__typename".into(), Value::String("User".into()));
            }
            Value::Object(u)
        };

        let mut sm = Map::new();
        sm.insert("_id".into(), Value::String(ar.asset_id.to_string()));
        sm.insert(
            "id".into(),
            Value::String(encode_relay_id("Submission", ar.asset_id)),
        );
        sm.insert("attempt".into(), json!(ar.sub_attempt.unwrap_or(0)));
        sm.insert(
            "body".into(),
            rewritten_body.map(Value::String).unwrap_or(Value::Null),
        );
        sm.insert(
            "submissionType".into(),
            ar.sub_submission_type
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        sm.insert(
            "url".into(),
            ar.sub_url.clone().map(Value::String).unwrap_or(Value::Null),
        );
        sm.insert("submittedAt".into(), opt_iso8601(ar.sub_submitted_at));
        sm.insert("mediaObject".into(), media_val);
        sm.insert("attachments".into(), attachments_val);
        sm.insert("user".into(), sub_user_val);
        sm.insert(
            "anonymousId".into(),
            ar.sub_anonymous_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        if with_typename {
            sm.insert("__typename".into(), Value::String("Submission".into()));
        }

        let mut arm = Map::new();
        arm.insert("_id".into(), Value::String(ar.id.to_string()));
        arm.insert("available".into(), Value::Bool(available));
        arm.insert("workflowState".into(), Value::String(ar.workflow_state.clone()));
        arm.insert("createdAt".into(), Value::String(iso8601(ar.created_at)));
        arm.insert("rubricAssessment".into(), ra_val);
        arm.insert("anonymousId".into(), anon_id_val);
        arm.insert("anonymizedUser".into(), anon_user_val);
        arm.insert("submission".into(), Value::Object(sm));
        if with_typename {
            arm.insert(
                "__typename".into(),
                Value::String("AssessmentRequest".into()),
            );
        }
        ar_vals.push(Value::Object(arm));
    }

    let mut pr_obj = Map::new();
    pr_obj.insert(
        "count".into(),
        asgn.peer_review_count
            .map(|c| json!(c))
            .unwrap_or(Value::Null),
    );
    pr_obj.insert(
        "submissionRequired".into(),
        if pr_alloc_enabled {
            asgn.peer_review_submission_required
                .map(Value::Bool)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    pr_obj.insert(
        "pointsPossible".into(),
        if pr_alloc_enabled && asgn.peer_reviews == Some(true) {
            json_f64(pr_sub.as_ref().and_then(|s| s.points_possible))
        } else {
            Value::Null
        },
    );
    pr_obj.insert(
        "anonymousReviews".into(),
        asgn.anonymous_peer_reviews
            .map(Value::Bool)
            .unwrap_or(Value::Null),
    );
    if with_typename {
        pr_obj.insert("__typename".into(), Value::String("PeerReviews".into()));
    }

    let pr_sub_val = match eff_pr_dates {
        Some((unlock_at, lock_at, due_at)) => {
            let mut sm = Map::new();
            sm.insert("dueAt".into(), opt_iso8601(due_at));
            sm.insert("unlockAt".into(), opt_iso8601(unlock_at));
            sm.insert("lockAt".into(), opt_iso8601(lock_at));
            if with_typename {
                sm.insert(
                    "__typename".into(),
                    Value::String("PeerReviewSubAssignment".into()),
                );
            }
            Value::Object(sm)
        }
        None => Value::Null,
    };

    let mut a_obj = Map::new();
    a_obj.insert("_id".into(), Value::String(asgn.id.to_string()));
    a_obj.insert(
        "name".into(),
        asgn.title.clone().map(Value::String).unwrap_or(Value::Null),
    );
    a_obj.insert("dueAt".into(), opt_iso8601(eff_asgn_due_at));
    a_obj.insert("description".into(), desc_val);
    a_obj.insert(
        "expectsSubmission".into(),
        Value::Bool(expects_submission(asgn.submission_types.as_deref())),
    );
    a_obj.insert("nonDigitalSubmission".into(), Value::Bool(non_dig));
    a_obj.insert("pointsPossible".into(), json_f64(asgn.points_possible));
    a_obj.insert("courseId".into(), Value::String(asgn.context_id.to_string()));
    a_obj.insert("peerReviews".into(), Value::Object(pr_obj));
    a_obj.insert("peerReviewSubAssignment".into(), pr_sub_val);
    a_obj.insert("submissionsConnection".into(), Value::Object(sub_conn));
    a_obj.insert(
        "assessmentRequestsForCurrentUser".into(),
        Value::Array(ar_vals),
    );
    a_obj.insert("rubric".into(), rubric_val);
    a_obj.insert("rubricAssociation".into(), rubric_assoc_val);
    if with_typename {
        a_obj.insert("__typename".into(), Value::String("Assignment".into()));
    }

    // `touch_on_unlock_if_necessary`, after every read
    if let Some(u) = touch_unlock {
        super::ops_reads::touch_on_unlock(pool, asgn.id, u, now).await?;
    }
    let mut data = Map::new();
    data.insert("assignment".into(), Value::Object(a_obj));
    if !file_errors.is_empty() {
        return Ok(req.call.json(json!({"errors": file_errors, "data": data})));
    }
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 11. GetReviewerSubmission
// ============================================================================

async fn reviewer_submission(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return super::variables::required_variable(req, "assignmentId");
    };
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return super::variables::required_variable(req, "userId");
    };
    let asgn_id = match super::helpers::root_id_arg(req, &raw_aid, "Assignment", "submission").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let target_uid = match super::helpers::root_id_arg(req, &raw_uid, "User", "submission").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = ggdb::find_reviewer_submission(pool, asgn_id, target_uid)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "submission");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(sub.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        submissions: vec![sub.id],
        assignments: vec![sub.assignment_id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read_sub, can_view_all_grades, can_read_grade) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let sf = facts.coursework.submissions.get(&sub.id);
            let sr = sf.is_some_and(|s| p.grants(s, u, "read"));
            let vag = facts
                .courses
                .get(&CourseId(sub.course_id))
                .is_some_and(|c| p.grants(c, u, "view_all_grades"));
            (sr, vag, sf.is_some_and(|s| p.grants(s, u, "read_grade")))
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read_sub {
        return null_field(req, "submission");
    }

    // `GraphQLNodeLoader`: SubmissionByAssignmentAndUser anonymous check
    if sub.user_id != req.user_id {
        let honor_anon = if let Some(sa_id) = env.site_admin_id {
            let sa_target = Target::account(&env, sa_id)
                .await
                .map_err(super::raised::db_err)?;
            env.feature_enabled(&sa_target, "graphql_honor_anonymous_grading")
                .await
                .unwrap_or(false)
        } else {
            false
        };
        if honor_anon {
            let anon = sub.anonymous_grading
                && (if sub.moderated_grading {
                    sub.grades_published_at.is_none()
                } else {
                    !ggdb::unposted_anonymous_assignment_ids(pool, &[sub.assignment_id])
                        .await
                        .map_err(super::raised::db_err)?
                        .is_empty()
                });
            if anon || (sub.anonymous_peer_reviews && !can_view_all_grades) {
                return null_field(req, "submission");
            }
        }
    }

    let assigned = ggdb::assigned_assessments_for_submission(pool, sub.id)
        .await
        .map_err(super::raised::db_err)?;
    let assigned_vals: Vec<Value> = assigned
        .into_iter()
        .map(|a| {
            let mut m = Map::new();
            m.insert("assetId".into(), Value::String(a.asset_id.to_string()));
            m.insert("workflowState".into(), Value::String(a.workflow_state));
            m.insert(
                "assetSubmissionType".into(),
                a.asset_submission_type
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            if with_typename {
                m.insert("__typename".into(), Value::String("AssessmentRequest".into()));
            }
            Value::Object(m)
        })
        .collect();

    let ras = ggdb::rubric_assessments_for_submission(pool, sub.id)
        .await
        .map_err(super::raised::db_err)?;

    let mut criterion_ids: HashSet<String> = HashSet::new();
    let has_active_ra = if !ras.is_empty() {
        if let Some(rr) = ggdb::find_active_rubric_for_assignment(pool, sub.assignment_id)
            .await
            .map_err(super::raised::db_err)?
        {
            for c in parse_rubric_criteria(rr.rubric_data.as_deref())? {
                criterion_ids.insert(c.id);
            }
            true
        } else {
            false
        }
    } else {
        false
    };

    // filter: {forAttempt: 0} -> effective_attempt = None
    let moderated_published =
        sub.moderated_grading && sub.grades_published_at.is_some() && (sub.posted_at.is_some() || can_read_grade);
    let matched_owned = visible_rubric_assessments(
        pool,
        sub.assignment_id,
        moderated_published,
        rubric_assessments_for_attempt(pool, &ras, None).await?,
    )
    .await?;
    let matched_ras: Vec<&ggdb::RubricAssessmentRow> = matched_owned.iter().collect();

    let page = paginate_connection(&matched_ras, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut ra_nodes = Vec::with_capacity(page.edges.len());
    let mut errors = Vec::new();
    for (idx, (_, ra)) in page.edges.into_iter().enumerate() {
        // `provisional_grader_names_hidden?`
        let can_read_assessor = if ra.assessor_id == Some(req.user_id) {
            true
        } else if has_active_ra && !sub.grader_names_visible_to_final_grader {
            false
        } else if ra.assessment_type.as_deref() == Some("grading") {
            true
        } else if !(has_active_ra && sub.anonymous_peer_reviews) {
            true
        } else {
            can_view_all_grades
        };

        let assessor_val = if can_read_assessor {
            match ra.assessor_id {
                Some(aid) => {
                    let mut u = Map::new();
                    u.insert("_id".into(), Value::String(aid.to_string()));
                    if with_typename {
                        u.insert("__typename".into(), Value::String("User".into()));
                    }
                    Value::Object(u)
                }
                None => Value::Null,
            }
        } else if let (true, Some(aid)) = (sub.moderated_grading, ra.assessor_id) {
            let path = vec![json!("submission"), json!("rubricAssessmentsConnection"), json!("nodes"), json!(idx), json!("assessor")];
            errors.extend(
                anonymized_assessor_error(
                    req, sub.assignment_id, aid, &["submission", "rubricAssessmentsConnection", "nodes", "assessor"], path,
                )
                .await?,
            );
            Value::Null
        } else {
            Value::Null
        };

        let ratings_val =
            build_assessment_ratings_json(ra, &criterion_ids, false, with_typename)?;
        let mut rm = Map::new();
        rm.insert("_id".into(), Value::String(ra.id.to_string()));
        rm.insert(
            "assessmentType".into(),
            Value::String(
                ra.assessment_type
                    .clone()
                    .unwrap_or_else(|| "grading".to_string()),
            ),
        );
        rm.insert("score".into(), json_f64(ra.score));
        rm.insert("assessor".into(), assessor_val);
        rm.insert("assessmentRatings".into(), ratings_val);
        if with_typename {
            rm.insert("__typename".into(), Value::String("RubricAssessment".into()));
        }
        ra_nodes.push(Value::Object(rm));
    }

    let mut ra_conn = Map::new();
    ra_conn.insert("nodes".into(), Value::Array(ra_nodes));
    if with_typename {
        ra_conn.insert(
            "__typename".into(),
            Value::String("RubricAssessmentConnection".into()),
        );
    }

    let mut s_obj = Map::new();
    s_obj.insert("_id".into(), Value::String(sub.id.to_string()));
    s_obj.insert(
        "id".into(),
        Value::String(encode_relay_id("Submission", sub.id)),
    );
    s_obj.insert("attempt".into(), json!(sub.attempt.unwrap_or(0)));
    s_obj.insert("assignedAssessments".into(), Value::Array(assigned_vals));
    s_obj.insert("rubricAssessmentsConnection".into(), Value::Object(ra_conn));
    if with_typename {
        s_obj.insert("__typename".into(), Value::String("Submission".into()));
    }

    let mut data = Map::new();
    data.insert("submission".into(), Value::Object(s_obj));
    if errors.is_empty() {
        return Ok(req.call.json(data_response(data)));
    }
    let mut body = Map::new();
    body.insert("errors".into(), Value::Array(errors));
    body.insert("data".into(), Value::Object(data));
    Ok(req.call.json(Value::Object(body)))
}

// ============================================================================
// 12. GetStudentSubmissionComments
// ============================================================================

async fn student_submission_comments(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_sid) = var_id(&req.variables, "submissionId") else {
        return super::variables::required_variable(req, "submissionId");
    };
    let Some(for_attempt) = var_i64(&req.variables, "submissionAttempt") else {
        return super::variables::required_variable(req, "submissionAttempt");
    };
    let cursor = var_str(&req.variables, "cursor");
    let peer_review = var_bool(&req.variables, "peerReview").unwrap_or(false);

    let sub_id = match super::helpers::node_id(req, &raw_sid, "Submission", "submissionComments", with_typename).await {
        Ok(Some(id)) => id,
        Ok(None) => return null_field(req, "submissionComments"),
        Err(out) => return out,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = ggdb::find_submission_for_comments(pool, sub_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "submissionComments");
    };
    let access = load_comment_access(req, &sub).await?;
    if !access.rights.read {
        return null_field(req, "submissionComments");
    }
    let env = flag_env(&req.call).await?;
    let now = req.call.ctx.clock.now_naive();
    let visible = visible_submission_comments(req, &sub, &access.rights, &access.comments, for_attempt as i32, peer_review).await?;

    let page = paginate_connection(&visible, None, None, Some(20), cursor, DEFAULT_MAX_PAGE_SIZE);
    let mut all_att_ids: Vec<i64> = Vec::new();
    let mut all_media_ids: Vec<String> = Vec::new();
    for (_, c) in &page.edges {
        if let Some(raw_ids) = c.attachment_ids.as_deref() {
            for part in raw_ids.split(',') {
                let s = part.trim();
                if let Ok(id) = s.parse::<i64>() {
                    if id > 0 {
                        all_att_ids.push(id);
                    }
                }
            }
        }
        if let Some(mid) = c.media_comment_id.as_deref().filter(|s| !s.is_empty()) {
            all_media_ids.push(mid.to_string());
        }
    }
    all_att_ids.sort_unstable();
    all_att_ids.dedup();
    all_media_ids.sort();
    all_media_ids.dedup();

    let att_map: HashMap<i64, ggdb::CommentAttachmentRow> = if !all_att_ids.is_empty() {
        let rows = ggdb::comment_attachments_for_assignment(pool, sub.assignment_id, &all_att_ids)
            .await
            .map_err(super::raised::db_err)?;
        rows.into_iter().map(|a| (a.id, a)).collect()
    } else {
        HashMap::new()
    };
    // `FileType#url`: nil when `attachment_access_blocked?(comment)`, that is
    // `locked_for?(current_user, check_policies: true)`
    let mut blocked_atts: HashSet<i64> = HashSet::new();
    for id in att_map.keys() {
        if super::ops_discussions::attachment_locked_for_user(req, *id, now).await? {
            blocked_atts.insert(*id);
        }
    }

    let disable_verifier = if !att_map.is_empty() {
        let acct_target = Target::account(&env, sub.root_account_id)
            .await
            .map_err(super::raised::db_err)?;
        env.feature_enabled(&acct_target, "disable_adding_uuid_verifier_in_api")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let media_map = super::media::load(req, &all_media_ids, super::media::Fragment::Submission, with_typename).await?;

    let sub_is_read = submission_read(req, &sub, &access.comments).await?;
    let viewed_ids: HashSet<i64> = if !sub_is_read && !page.edges.is_empty() {
        let cids: Vec<i64> = page.edges.iter().map(|(_, c)| c.id).collect();
        ggdb::viewed_submission_comment_ids(pool, req.user_id, &cids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, c) in page.edges {
        let can_read_author = access.can_read_author(req.user_id, &sub, c);
        let author_val = if can_read_author && let Some(aid) = c.author_id {
            let avatar_url = super::helpers::resolve_avatar_url(
                req,
                aid,
                c.author_avatar_image_url.as_deref(),
                c.author_avatar_image_source.as_deref(),
                c.author_avatar_state.as_deref(),
                false,
            )
            .await?;
            let mut am = Map::new();
            am.insert(
                "avatarUrl".into(),
                avatar_url.map(Value::String).unwrap_or(Value::Null),
            );
            am.insert(
                "shortName".into(),
                c.author_short_name
                    .clone()
                    .or_else(|| c.author_name.clone())
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            if with_typename {
                am.insert("__typename".into(), Value::String("User".into()));
            }
            Value::Object(am)
        } else {
            Value::Null
        };

        let mut att_vals = Vec::new();
        if let Some(raw_ids) = c.attachment_ids.as_deref() {
            for part in raw_ids.split(',') {
                if let Ok(aid) = part.trim().parse::<i64>() {
                    if let Some(att) = att_map.get(&aid) {
                        let mut url = format!(
                            "{}/files/{}/download?download_frd=1",
                            req.call.origin, att.id
                        );
                        if !disable_verifier {
                            if let Some(uuid) = att.uuid.as_deref().filter(|s| !s.is_empty()) {
                                url.push_str("&verifier=");
                                url.push_str(uuid);
                            }
                        }
                        let mut fm = Map::new();
                        fm.insert("_id".into(), Value::String(att.id.to_string()));
                        fm.insert(
                            "displayName".into(),
                            att.display_name
                                .clone()
                                .or_else(|| att.filename.clone())
                                .map(Value::String)
                                .unwrap_or(Value::Null),
                        );
                        fm.insert("id".into(), Value::String(encode_relay_id("File", att.id)));
                        fm.insert(
                            "mimeClass".into(),
                            Value::String(
                                canvas_serializers::attachment::mime_class(
                                    att.content_type.as_deref(),
                                )
                                .to_string(),
                            ),
                        );
                        fm.insert(
                            "url".into(),
                            if blocked_atts.contains(&att.id) { Value::Null } else { Value::String(url) },
                        );
                        if with_typename {
                            fm.insert("__typename".into(), Value::String("File".into()));
                        }
                        att_vals.push(Value::Object(fm));
                    }
                }
            }
        }

        let media_val = c
            .media_comment_id
            .as_deref()
            .and_then(|mid| media_map.get(mid))
            .cloned()
            .unwrap_or(Value::Null);

        // `Sanitize.clean((object.comment || "").to_s, CanvasSanitize::SANITIZE)`
        let html_comment = crate::user_content::sanitize(c.comment.as_deref().unwrap_or(""))?;

        let mut cm = Map::new();
        cm.insert("_id".into(), Value::String(c.id.to_string()));
        cm.insert("attachments".into(), Value::Array(att_vals));
        cm.insert("author".into(), author_val);
        cm.insert("htmlComment".into(), Value::String(html_comment));
        cm.insert("mediaObject".into(), media_val);
        cm.insert(
            "read".into(),
            Value::Bool(sub_is_read || viewed_ids.contains(&c.id)),
        );
        cm.insert("updatedAt".into(), Value::String(iso8601(c.updated_at)));
        if with_typename {
            cm.insert(
                "__typename".into(),
                Value::String("SubmissionComment".into()),
            );
        }
        nodes.push(Value::Object(cm));
    }

    let mut pi = Map::new();
    pi.insert(
        "startCursor".into(),
        page.start_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    pi.insert("hasPreviousPage".into(), Value::Bool(page.has_previous_page));
    if with_typename {
        pi.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }

    let mut conn = Map::new();
    conn.insert("pageInfo".into(), Value::Object(pi));
    conn.insert("nodes".into(), Value::Array(nodes));
    if with_typename {
        conn.insert(
            "__typename".into(),
            Value::String("SubmissionCommentConnection".into()),
        );
    }

    let mut sub_obj = Map::new();
    sub_obj.insert("commentsConnection".into(), Value::Object(conn));
    if with_typename {
        sub_obj.insert("__typename".into(), Value::String("Submission".into()));
    }

    let mut data = Map::new();
    data.insert("submissionComments".into(), Value::Object(sub_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 13. GetGradeSummary
// ============================================================================

async fn grade_summary(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_course_id) = var_id(&req.variables, "courseID") else {
        return super::variables::required_variable(req, "courseID");
    };
    let Some(raw_student_id) = var_id(&req.variables, "studentId") else {
        return super::variables::required_variable(req, "studentId");
    };
    let Some(course_id) = parse_legacy_id(&raw_course_id) else {
        return null_field(req, "legacyNode");
    };
    // `usersConnection(filter: {userIds: [$studentId]})` prepares it once
    // the course resolves
    let student = super::helpers::list_id(&raw_student_id, "User");

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "legacyNode");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_read_roster, can_admin_vis, can_manage_or_view, can_manage_or_admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false, false, false);
            };
            let u = Some(UserId(req.user_id));
            (
                p.grants(c, u, "read"),
                p.grants(c, u, "read_roster"),
                grants_any(
                    &p,
                    c,
                    u,
                    &[
                        "read_as_admin",
                        "view_all_grades",
                        "manage_grades",
                        "manage_students",
                        "allow_course_admin_actions",
                    ],
                ),
                grants_any(&p, c, u, &["manage_grades", "view_all_grades"]),
                grants_any(&p, c, u, &["manage_grades", "read_as_admin"]),
            )
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "legacyNode");
    }
    let student_id = match student {
        ListId::Id(id) => Some(id),
        ListId::WrongType => return Err(super::helpers::prepared_list_error()),
        // `Invalid input` on `usersConnection`, which is null
        ListId::InvalidInput => None,
    };

    let rel_gpg = ggdb::course_relevant_grading_period_group(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
    let course_gps = ggdb::course_grading_periods(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;

    let vis = super::helpers::EnrollmentVisibility::load(
        pool,
        course.id,
        req.user_id,
        can_read_roster,
        can_admin_vis,
    )
    .await?;

    let weighting_scheme = ggdb::course_group_weighting_scheme(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
    let apply_group_weights = weighting_scheme.as_deref() == Some("percent");

    // Resolve grading standard (`course.grading_standard_or_default`) and whether `grading_standard_enabled?`
    let gs_course_row = ggdb::course_grading_standard_row(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
    let restrict_qd = course_has_restrict_quantitative_data(pool, course.id, course.account_id).await?;
    let course_concluded = course.workflow_state == "completed";

    let mut effective_gs_id = gs_course_row.as_ref().and_then(|r| r.grading_standard_id);
    if effective_gs_id.is_none() && !course_concluded {
        let acct_chain = grading_config_rows::account_chain(pool, course.account_id)
            .await
            .map_err(super::raised::db_err)?;
        for acct in acct_chain {
            if let Some(gsid) = acct.grading_standard_id {
                effective_gs_id = Some(gsid);
                break;
            }
        }
    }
    let grading_standard_enabled = effective_gs_id.is_some();

    let (gs_title, gs_scheme, gs_points_based, gs_scaling_factor): (
        Option<String>,
        Vec<(String, f64)>,
        bool,
        f64,
    ) = if let Some(gsid) = effective_gs_id.filter(|&id| id > 0) {
        match grading_config_rows::standard(pool, gsid)
            .await
            .map_err(super::raised::db_err)?
        {
            Some(std_row) => match parse_standard_data_local(std_row.data.as_deref(), std_row.version) {
                Some(parsed) => (
                    std_row.title,
                    parsed,
                    std_row.points_based,
                    std_row.scaling_factor,
                ),
                None => (
                    Some("Default Grading Scheme".to_string()),
                    DEFAULT_GRADING_SCHEME
                        .iter()
                        .map(|(k, v)| ((*k).to_string(), *v))
                        .collect(),
                    false,
                    100.0,
                ),
            },
            None => (
                Some("Default Grading Scheme".to_string()),
                DEFAULT_GRADING_SCHEME
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), *v))
                    .collect(),
                false,
                100.0,
            ),
        }
    } else {
        (
            Some("Default Grading Scheme".to_string()),
            DEFAULT_GRADING_SCHEME
                .iter()
                .map(|(k, v)| ((*k).to_string(), *v))
                .collect(),
            false,
            100.0,
        )
    };

    let score_to_grade_val = |score: Option<f64>| -> Value {
        if !(grading_standard_enabled || restrict_qd) {
            return Value::Null;
        }
        match score.and_then(|sc| {
            grading_config_rows::score_to_grade(&gs_scheme, gs_points_based, gs_scaling_factor, sc)
        }) {
            Some(g) => Value::String(g),
            None => Value::Null,
        }
    };

    // AssignmentGroupsConnection
    let groups = ggdb::grade_summary_assignment_groups(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
    let ag_page = paginate_connection(&groups, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let ag_ids: Vec<i64> = ag_page.edges.iter().map(|(_, g)| g.id).collect();

    let only_user = if can_manage_or_admin {
        None
    } else {
        Some(req.user_id)
    };
    let ag_scores = ggdb::assignment_group_scores_for_course(pool, course.id, &ag_ids, only_user)
        .await
        .map_err(super::raised::db_err)?;
    let mut scores_by_ag: HashMap<i64, Vec<&ggdb::AssignmentGroupScoreRow>> = HashMap::new();
    for sc in &ag_scores {
        if vis.admits(
            sc.course_section_id,
            &sc.enrollment_type,
            sc.limit_privileges_to_course_section,
            sc.user_id,
        ) {
            scores_by_ag.entry(sc.assignment_group_id).or_default().push(sc);
        }
    }

    // Parse never_drop IDs across all groups on page
    let mut never_drop_all_ids: Vec<i64> = Vec::new();
    let mut parsed_rules: Vec<(Option<i64>, Option<i64>, Vec<i64>)> = Vec::new();
    for (_, g) in &ag_page.edges {
        let mut drop_highest = None;
        let mut drop_lowest = None;
        let mut never_drop = Vec::new();
        if let Some(ref raw_r) = g.rules {
            for line in raw_r.split('\n') {
                if let Some((k, v)) = line.split_once(':') {
                    match k {
                        "drop_highest" => drop_highest = v.trim().parse::<i64>().ok(),
                        "drop_lowest" => drop_lowest = v.trim().parse::<i64>().ok(),
                        "never_drop" => {
                            if let Ok(aid) = v.trim().parse::<i64>() {
                                never_drop.push(aid);
                                never_drop_all_ids.push(aid);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        parsed_rules.push((drop_highest, drop_lowest, never_drop));
    }

    let nd_titles: HashMap<i64, Option<String>> =
        ggdb::assignment_titles_by_ids(pool, &never_drop_all_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .collect();

    let mut ag_nodes = Vec::with_capacity(ag_page.edges.len());
    for ((_, g), (drop_highest, drop_lowest, never_drop)) in
        ag_page.edges.into_iter().zip(parsed_rules.into_iter())
    {
        let nd_val = if never_drop.is_empty() {
            Value::Null
        } else {
            let items: Vec<Value> = never_drop
                .into_iter()
                .filter_map(|aid| {
                    nd_titles.get(&aid).map(|title| {
                        let mut am = Map::new();
                        am.insert("_id".into(), Value::String(aid.to_string()));
                        am.insert(
                            "name".into(),
                            title.clone().map(Value::String).unwrap_or(Value::Null),
                        );
                        if with_typename {
                            am.insert("__typename".into(), Value::String("Assignment".into()));
                        }
                        Value::Object(am)
                    })
                })
                .collect();
            Value::Array(items)
        };

        let mut rules_obj = Map::new();
        rules_obj.insert(
            "dropHighest".into(),
            drop_highest.map(|n| json!(n)).unwrap_or(Value::Null),
        );
        rules_obj.insert(
            "dropLowest".into(),
            drop_lowest.map(|n| json!(n)).unwrap_or(Value::Null),
        );
        rules_obj.insert("neverDrop".into(), nd_val);
        if with_typename {
            rules_obj.insert(
                "__typename".into(),
                Value::String("AssignmentGroupRules".into()),
            );
        }

        let sc_list = scores_by_ag
            .get(&g.id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let sc_page = paginate_connection(sc_list, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
        let grade_nodes: Vec<Value> = sc_page
            .edges
            .into_iter()
            .map(|(_, sc)| {
                let ov_grade = if sc.override_score.is_some() {
                    score_to_grade_val(sc.override_score.or(sc.final_score))
                } else {
                    Value::Null
                };
                let mut gm = Map::new();
                gm.insert("currentGrade".into(), score_to_grade_val(sc.current_score));
                gm.insert("currentScore".into(), json_f64(sc.current_score));
                gm.insert("overrideGrade".into(), ov_grade);
                gm.insert("overrideScore".into(), json_f64(sc.override_score));
                if with_typename {
                    gm.insert("__typename".into(), Value::String("Grades".into()));
                }
                Value::Object(gm)
            })
            .collect();
        let mut grades_conn = Map::new();
        grades_conn.insert("nodes".into(), Value::Array(grade_nodes));
        if with_typename {
            grades_conn.insert("__typename".into(), Value::String("GradesConnection".into()));
        }

        let mut agm = Map::new();
        agm.insert("_id".into(), Value::String(g.id.to_string()));
        agm.insert(
            "name".into(),
            g.name.clone().map(Value::String).unwrap_or(Value::Null),
        );
        agm.insert("groupWeight".into(), json_f64(g.group_weight));
        agm.insert(
            "position".into(),
            g.position.map(|p| json!(p)).unwrap_or(Value::Null),
        );
        agm.insert("rules".into(), Value::Object(rules_obj));
        agm.insert("gradesConnection".into(), Value::Object(grades_conn));
        if with_typename {
            agm.insert("__typename".into(), Value::String("AssignmentGroup".into()));
        }
        ag_nodes.push(Value::Object(agm));
    }

    let mut ag_conn = Map::new();
    ag_conn.insert("nodes".into(), Value::Array(ag_nodes));
    if with_typename {
        ag_conn.insert(
            "__typename".into(),
            Value::String("AssignmentGroupConnection".into()),
        );
    }

    // GradingStandard
    let gs_data_vals: Vec<Value> = gs_scheme
        .iter()
        .map(|(letter, base)| {
            let mut dm = Map::new();
            dm.insert("letterGrade".into(), Value::String(letter.clone()));
            dm.insert("baseValue".into(), json!(base));
            if with_typename {
                dm.insert(
                    "__typename".into(),
                    Value::String("GradingStandardItem".into()),
                );
            }
            Value::Object(dm)
        })
        .collect();
    let mut gs_obj = Map::new();
    gs_obj.insert("data".into(), Value::Array(gs_data_vals));
    gs_obj.insert(
        "title".into(),
        gs_title.map(Value::String).unwrap_or(Value::Null),
    );
    if with_typename {
        gs_obj.insert("__typename".into(), Value::String("GradingStandard".into()));
    }

    // GradingPeriodsConnection (`GradingPeriod.for(course).order(:start_date)`)
    let gp_page = paginate_connection(&course_gps, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let course_gp_last_id = course_gps
        .iter()
        .max_by(|a, b| a.end_date.cmp(&b.end_date).then_with(|| b.id.cmp(&a.id)))
        .map(|gp| gp.id);
    let gp_nodes: Vec<Value> = gp_page
        .edges
        .into_iter()
        .map(|(_, gp)| build_grading_period_json(gp, course_gp_last_id, with_typename))
        .collect();
    let mut gp_conn = Map::new();
    gp_conn.insert("nodes".into(), Value::Array(gp_nodes));
    if with_typename {
        gp_conn.insert(
            "__typename".into(),
            Value::String("GradingPeriodConnection".into()),
        );
    }

    let rel_gpg_val = match rel_gpg {
        Some(ref gpg) => {
            let gpg_periods = ggdb::grading_periods_for_group(pool, gpg.id)
                .await
                .map_err(super::raised::db_err)?;
            let term_ids = ggdb::enrollment_term_ids_for_group(pool, gpg.id)
                .await
                .map_err(super::raised::db_err)?;
            let gpg_last_id = gpg_periods
                .iter()
                .max_by(|a, b| a.end_date.cmp(&b.end_date).then_with(|| b.id.cmp(&a.id)))
                .map(|gp| gp.id);
            let gpg_gp_page =
                paginate_connection(&gpg_periods, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
            let gpg_gp_nodes: Vec<Value> = gpg_gp_page
                .edges
                .into_iter()
                .map(|(_, gp)| build_grading_period_json(gp, gpg_last_id, with_typename))
                .collect();
            let mut gpg_gp_conn = Map::new();
            gpg_gp_conn.insert("nodes".into(), Value::Array(gpg_gp_nodes));
            if with_typename {
                gpg_gp_conn.insert(
                    "__typename".into(),
                    Value::String("GradingPeriodConnection".into()),
                );
            }
            let mut gm = Map::new();
            gm.insert("createdAt".into(), Value::String(iso8601(gpg.created_at)));
            gm.insert(
                "displayTotals".into(),
                Value::Bool(gpg.display_totals_for_all_grading_periods),
            );
            gm.insert(
                "enrollmentTermIds".into(),
                Value::Array(
                    term_ids
                        .into_iter()
                        .map(|tid| Value::String(tid.to_string()))
                        .collect(),
                ),
            );
            gm.insert("_id".into(), Value::String(gpg.id.to_string()));
            gm.insert(
                "id".into(),
                Value::String(encode_relay_id("GradingPeriodGroup", gpg.id)),
            );
            gm.insert(
                "title".into(),
                gpg.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            gm.insert("updatedAt".into(), Value::String(iso8601(gpg.updated_at)));
            gm.insert("weighted".into(), Value::Bool(gpg.weighted));
            gm.insert(
                "gradingPeriodsConnection".into(),
                Value::Object(gpg_gp_conn),
            );
            if with_typename {
                gm.insert(
                    "__typename".into(),
                    Value::String("GradingPeriodGroup".into()),
                );
            }
            Value::Object(gm)
        }
        None => Value::Null,
    };

    // Current grading period (`GradingPeriod.current_period_for(course)`):
    // `start_date < now && now <= end_date`
    let current_gp_id = course_gps
        .iter()
        .find(|gp| {
            gp.start_date.is_some_and(|sd| sd < now) && gp.end_date.is_some_and(|ed| now <= ed)
        })
        .map(|gp| gp.id);

    // UsersConnection
    let mut errors = Vec::new();
    let student_id = match student_id {
        Some(id) => id,
        None => {
            errors.push(
                super::helpers::invalid_input_error(&req.raw_query, &["legacyNode", "usersConnection"], &raw_student_id),
            );
            crate::api::find::NO_ROW
        }
    };
    let can_users_conn = can_read_roster || can_manage_or_view || student_id == req.user_id;
    let student_in_users_conn = if !errors.is_empty() || !can_users_conn {
        false
    } else if vis.student_sections().is_some() {
        gdb::course_current_user_enrollments(pool, course.id)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .any(|e| {
                e.id == student_id
                    && vis.user_scope_admits(
                        e.course_section_id,
                        &e.enrollment_type,
                        &e.workflow_state,
                        e.id,
                    )
            })
    } else {
        ggdb::course_user_has_enrollment_for_users_conn(pool, course.id, student_id)
            .await
            .map_err(super::raised::db_err)?
    };
    let users_conn_val = if !errors.is_empty() || !can_users_conn {
        Value::Null
    } else if student_in_users_conn {
        let ov_rows = ggdb::user_course_override_score_rows_for_period(
            pool,
            course.id,
            student_id,
            current_gp_id,
        )
        .await
        .map_err(super::raised::db_err)?;
        let can_read_enr_grades = student_id == req.user_id || can_manage_or_view;
        let enrs: Vec<Value> = ov_rows
            .into_iter()
            .filter(|r| {
                student_id == req.user_id
                    || vis.admits(
                        r.course_section_id,
                        &r.enrollment_type,
                        r.limit_privileges_to_course_section,
                        student_id,
                    )
            })
            .map(|r| {
                let ov = r.override_score;
                let grades_val = if can_read_enr_grades {
                    let mut g = Map::new();
                    g.insert(
                        "overrideGrade".into(),
                        if ov.is_some() {
                            score_to_grade_val(ov)
                        } else {
                            Value::Null
                        },
                    );
                    if with_typename {
                        g.insert("__typename".into(), Value::String("Grades".into()));
                    }
                    Value::Object(g)
                } else {
                    Value::Null
                };
                let mut em = Map::new();
                em.insert("grades".into(), grades_val);
                if with_typename {
                    em.insert("__typename".into(), Value::String("Enrollment".into()));
                }
                Value::Object(em)
            })
            .collect();
        let mut u_obj = Map::new();
        u_obj.insert("enrollments".into(), Value::Array(enrs));
        if with_typename {
            u_obj.insert("__typename".into(), Value::String("User".into()));
        }
        let mut uconn = Map::new();
        uconn.insert("nodes".into(), Value::Array(vec![Value::Object(u_obj)]));
        if with_typename {
            uconn.insert("__typename".into(), Value::String("UserConnection".into()));
        }
        Value::Object(uconn)
    } else {
        let mut uconn = Map::new();
        uconn.insert("nodes".into(), Value::Array(vec![]));
        if with_typename {
            uconn.insert("__typename".into(), Value::String("UserConnection".into()));
        }
        Value::Object(uconn)
    };

    let mut c_obj = Map::new();
    c_obj.insert(
        "id".into(),
        Value::String(encode_relay_id("Course", course.id)),
    );
    c_obj.insert(
        "name".into(),
        course.name.map(Value::String).unwrap_or(Value::Null),
    );
    c_obj.insert("applyGroupWeights".into(), Value::Bool(apply_group_weights));
    c_obj.insert("assignmentGroupsConnection".into(), Value::Object(ag_conn));
    c_obj.insert("gradingStandard".into(), Value::Object(gs_obj));
    c_obj.insert("gradingPeriodsConnection".into(), Value::Object(gp_conn));
    c_obj.insert("relevantGradingPeriodGroup".into(), rel_gpg_val);
    c_obj.insert("usersConnection".into(), users_conn_val);
    if with_typename {
        c_obj.insert("__typename".into(), Value::String("Course".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(c_obj));
    let mut body = data_response(data);
    if !errors.is_empty() {
        // graphql-ruby puts `errors` first
        body = json!({"errors": errors, "data": body["data"].take()});
    }
    Ok(req.call.json(body))
}

// ============================================================================
// 14. NextSubmission
// ============================================================================

pub(super) fn omit_typenames(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|key, _| key != "__typename");
            for (key, child) in fields {
                if key != "originalityData" {
                    omit_typenames(child);
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(omit_typenames),
        _ => {}
    }
}

/// SubmissionType#submission_histories_connection delegates the interface
/// fields to the version model. Association-backed fields still belong to
/// the current submission. A draft only belongs to its own attempt.
async fn submission_history_nodes(
    req: &GqlRequest,
    sub: &ggdb::SubmissionForCommentsRow,
    facts: &canvas_policy::facts::Facts,
    with_typename: bool,
) -> Result<Vec<Value>, Fallback> {
    use super::raised::db_err;
    use canvas_db::graphql_reads as rdb;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(assignment) = rdb::student_assignment(pool, sub.assignment_id).await.map_err(db_err)?
        else { return Err(Fallback::nil_method("context")) };
    let mut nodes = vec![];
    for SubmissionVersion { row, can_read_grade, .. } in history_rows(req, sub, facts, false).await?.into_iter().take(100) {
        let mut node = super::ops_reads::student_submission_json(req, &assignment, &row, can_read_grade).await?;
        if let Some(fields) = node.as_object_mut() {
            fields.retain(|key, _| !matches!(key.as_str(), "id" | "_id" | "autoGradeResultPresent"));
            fields.insert("__typename".into(), json!("SubmissionHistory"));
        }
        if !with_typename {
            omit_typenames(&mut node);
        }
        nodes.push(node);
    }
    Ok(nodes)
}

pub(super) struct SubmissionVersion {
    pub row: canvas_db::graphql_reads::StudentSubRow,
    pub can_read_grade: bool,
    pub graded_at: Option<chrono::NaiveDateTime>,
    pub version_id: Option<i64>,
    pub updated_at: Option<Value>,
}

async fn history_rows(
    req: &GqlRequest,
    sub: &ggdb::SubmissionForCommentsRow,
    facts: &canvas_policy::facts::Facts,
    include_current: bool,
) -> Result<Vec<SubmissionVersion>, Fallback> {
    use super::raised::db_err;
    use canvas_db::graphql_reads as rdb;
    let pool = req.call.ctx.app.db.default_pool();
    let id = sub.submission_id;
    let versions = submissions_rows::submission_versions_for_submissions(pool, &[id]).await.map_err(db_err)?;
    if !include_current && versions.len() < 2 {
        return Ok(vec![]);
    }
    let Some(base) = canvas_db::serializer_assignment_rows::submissions(pool, &[id]).await.map_err(db_err)?.pop()
        else { return Ok(vec![]) };
    let mut history = canvas_serializers::submissions_ext::submission_history(&base, &versions)?;
    if !include_current { history.pop(); }
    if history.is_empty() {
        return Ok(vec![]);
    }
    let Some(current) = rdb::student_submission(pool, id).await.map_err(db_err)? else { return Ok(vec![]) };
    let statuses = if history.iter().any(|(s, _)| s.custom_grade_status_id.is_some()) {
        ggdb::account_custom_grade_statuses(pool, sub.root_account_id).await.map_err(db_err)?
    } else {
        vec![]
    };
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let mut nodes = vec![];
    for (model, version) in history.into_iter().filter(|(s, _)| {
        matches!(s.workflow_state.as_str(), "deleted" | "graded" | "pending_review" | "submitted" | "ungraded" | "unsubmitted")
    }) {
        let Some(mut policy_row) = facts.coursework.submissions.get(&id).cloned() else { break };
        policy_row.workflow_state.clone_from(&model.workflow_state);
        policy_row.submission_type.clone_from(&model.submission_type);
        policy_row.score = model.score;
        policy_row.submitted_at = model.submitted_at;
        policy_row.graded_at = model.graded_at;
        policy_row.posted_at = model.posted_at;
        policy_row.excused = model.excused == Some(true);
        policy_row.grade_matches_current_submission = model.grade_matches_current_submission;
        let can_read_grade = flags.settle(&env, |f| {
            Policy::new(facts, f, now).submission_user_can_read_grade(&policy_row, Some(UserId(req.user_id)), false)
        }).await.map_err(db_err)?;
        // Two GraphQL-only attributes are absent from the REST version model.
        let attrs = version.and_then(|v| v.yaml.as_deref()).map(crate::api::raised::yaml).transpose()?;
        let row = rdb::StudentSubRow {
            attempt: model.attempt,
            body: model.body,
            grade: model.grade,
            score: model.score,
            points_deducted: model.points_deducted,
            graded_anonymously: attrs.as_ref().and_then(|a| a.get("graded_anonymously")?.as_bool()),
            extra_attempts: model.extra_attempts,
            workflow_state: model.workflow_state,
            custom_grade_status_id: model.custom_grade_status_id,
            custom_status_name: statuses.iter().find(|status| Some(status.id) == model.custom_grade_status_id)
                .map(|status| status.name.clone()),
            late_policy_status: model.late_policy_status,
            media_comment_id: model.media_comment_id,
            attachment_id: model.attachment_id,
            attachment_ids: model.attachment_ids,
            proxy_submitter_id: model.proxy_submitter_id,
            resource_link_lookup_uuid: attrs.as_ref().and_then(|a| a.get("resource_link_lookup_uuid")?.as_str()).map(str::to_owned),
            sticker: model.sticker,
            submission_type: model.submission_type,
            submitted_at: model.submitted_at,
            turnitin_data: model.turnitin_data,
            url: model.url,
            posted_at: model.posted_at,
            posted_comments_at: model.posted_comments_at,
            excused: model.excused,
            grade_matches_current_submission: model.grade_matches_current_submission,
            cached_due_date: model.cached_due_date,
            cached_quiz_lti: Some(model.cached_quiz_lti),
            seconds_late_override: model.seconds_late_override,
            grader_id: model.grader_id,
            has_drafts: current.has_drafts && current.attempt == model.attempt,
            ..current.clone()
        };
        let updated_at = attrs.as_ref().and_then(|v| v.get("updated_at"))
            .map(crate::api::raised::yaml_json_utc).transpose()?;
        nodes.push(SubmissionVersion {
            row, can_read_grade, graded_at: model.graded_at,
            version_id: version.map(|v| v.id), updated_at,
        });
    }
    Ok(nodes)
}

pub(super) async fn submission_versions(req: &GqlRequest, sub: &ggdb::SubmissionForCommentsRow)
    -> Result<Vec<SubmissionVersion>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(req.user_id), UserId(sub.submission_user_id)],
        courses: vec![CourseId(sub.course_id)], ..Default::default()
    };
    let mut facts = load_groups(pool, &scope).await.map_err(super::raised::db_err)?;
    let cw = CourseworkScope { submissions: vec![sub.submission_id], assignments: vec![sub.assignment_id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(super::raised::db_err)?;
    history_rows(req, sub, &facts, true).await
}

async fn next_submission(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_sid) = var_id(&req.variables, "submissionID") else {
        return super::variables::required_variable(req, "submissionID");
    };
    let sub_id = match super::helpers::node_id(req, &raw_sid, "Submission", "node", with_typename).await {
        Ok(Some(id)) => id,
        Ok(None) => return null_field(req, "node"),
        Err(out) => return out,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = ggdb::find_submission_for_comments(pool, sub_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "node");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(sub.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        submissions: vec![sub.submission_id],
        assignments: vec![sub.assignment_id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .submissions
                .get(&sub.submission_id)
                .is_some_and(|s| p.grants(s, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "node");
    }

    let nodes = submission_history_nodes(req, &sub, &facts, with_typename).await?;
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    if with_typename {
        conn.insert(
            "__typename".into(),
            Value::String("SubmissionHistoryConnection".into()),
        );
    }
    let mut s_obj = Map::new();
    s_obj.insert("submissionHistoriesConnection".into(), Value::Object(conn));
    if with_typename {
        s_obj.insert("__typename".into(), Value::String("Submission".into()));
    }

    let mut data = Map::new();
    data.insert("node".into(), Value::Object(s_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 15. GetAssignmentScheduledPost
// ============================================================================

async fn assignment_scheduled_post(req: &GqlRequest) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return super::variables::required_variable(req, "assignmentId");
    };
    let asgn_id = match super::helpers::root_id_arg(req, &raw_aid, "Assignment", "assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = ggdb::find_assignment_for_peer_review_config(pool, asgn_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "assignment");
    };
    if asgn.type_name.as_deref() != Some("Assignment") || asgn.context_type != "Course" {
        return null_field(req, "assignment");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![asgn.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_manage_grades) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let ar = facts
                .coursework
                .assignments
                .get(&asgn.id)
                .is_some_and(|a| p.grants(a, u, "read"));
            let mg = facts
                .courses
                .get(&CourseId(asgn.context_id))
                .is_some_and(|c| p.grants(c, u, "manage_grades"));
            (ar, mg)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "assignment");
    }

    let sp_val = if can_manage_grades {
        if let Some(sp) = ggdb::find_scheduled_post_for_assignment(pool, asgn.id)
            .await
            .map_err(super::raised::db_err)?
        {
            let mut sm = Map::new();
            sm.insert(
                "postCommentsAt".into(),
                Value::String(iso8601(sp.post_comments_at)),
            );
            sm.insert(
                "postGradesAt".into(),
                Value::String(iso8601(sp.post_grades_at)),
            );
            Value::Object(sm)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    let mut a_obj = Map::new();
    a_obj.insert("id".into(), Value::String(asgn.id.to_string()));
    a_obj.insert("scheduledPost".into(), sp_val);

    let mut data = Map::new();
    data.insert("assignment".into(), Value::Object(a_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 16. GetRubric
// ============================================================================

async fn get_rubric(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentLid") else {
        return super::variables::required_variable(req, "assignmentLid");
    };
    let Some(raw_sid) = var_id(&req.variables, "submissionID") else {
        return super::variables::required_variable(req, "submissionID");
    };
    let Some(raw_cid) = var_id(&req.variables, "courseID") else {
        return super::variables::required_variable(req, "courseID");
    };
    let Some(sub_attempt) = var_i64(&req.variables, "submissionAttempt") else {
        return super::variables::required_variable(req, "submissionAttempt");
    };
    // `assignment: legacyNode(...)` is null for an id `IDLoader` loads nil for
    let asgn_id = super::helpers::loader_id(req, &raw_aid, "Assignment").await?;
    let sub_id_opt = parse_relay_or_legacy_id(&raw_sid, "Submission").ok();
    let course_id_var = parse_relay_or_legacy_id(&raw_cid, "Course").ok();

    let pool = req.call.ctx.app.db.default_pool();
    let asgn = match asgn_id {
        Some(id) => ggdb::find_assignment_for_peer_review_config(pool, id)
            .await
            .map_err(super::raised::db_err)?,
        None => None,
    };
    let sub = match sub_id_opt {
        Some(sid) => ggdb::find_submission_for_comments(pool, sid)
            .await
            .map_err(super::raised::db_err)?,
        None => None,
    };

    let mut course_ids = Vec::new();
    if let Some(ref a) = asgn {
        if a.context_type == "Course" {
            course_ids.push(CourseId(a.context_id));
        }
    }
    if let Some(ref s) = sub {
        if !course_ids.contains(&CourseId(s.course_id)) {
            course_ids.push(CourseId(s.course_id));
        }
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: course_ids,
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let mut cw_scope = CourseworkScope::default();
    if let Some(ref a) = asgn {
        cw_scope.assignments.push(a.id);
    }
    if let Some(ref s) = sub {
        cw_scope.submissions.push(s.submission_id);
        if !cw_scope.assignments.contains(&s.assignment_id) {
            cw_scope.assignments.push(s.assignment_id);
        }
    }
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read_asgn, can_read_sub, can_view_all_grades, can_read_grade) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let ar = asgn.as_ref().is_some_and(|a| {
                a.type_name.as_deref() == Some("Assignment")
                    && facts
                        .coursework
                        .assignments
                        .get(&a.id)
                        .is_some_and(|af| p.grants(af, u, "read"))
            });
            let sr = sub.as_ref().is_some_and(|s| {
                facts
                    .coursework
                    .submissions
                    .get(&s.submission_id)
                    .is_some_and(|sf| p.grants(sf, u, "read"))
            });
            let vag = sub.as_ref().is_some_and(|s| {
                facts
                    .courses
                    .get(&CourseId(s.course_id))
                    .is_some_and(|c| p.grants(c, u, "view_all_grades"))
            });
            let rg = sub.as_ref().is_some_and(|s| {
                facts
                    .coursework
                    .submissions
                    .get(&s.submission_id)
                    .is_some_and(|sf| p.grants(sf, u, "read_grade"))
            });
            (ar, sr, vag, rg)
        })
        .await
        .map_err(super::raised::db_err)?;

    let mut criterion_ids: HashSet<String> = HashSet::new();
    let mut active_rubric_assoc: Option<ggdb::RubricAssociationWithRubricRow> = None;

    let asgn_val = if let (true, Some(a)) = (can_read_asgn, asgn.as_ref()) {
        let rr_opt = ggdb::find_active_rubric_for_assignment(pool, a.id)
            .await
            .map_err(super::raised::db_err)?;
        let (rubric_val, assoc_val) = if let Some(ref rr) = rr_opt {
            let effective_hide_points = rubric_effective_hide_points(
                req,
                &env,
                &facts,
                now,
                a.context_id,
                rr.hide_points,
            )
            .await?;
            let criteria = parse_rubric_criteria(rr.rubric_data.as_deref())?;
            for c in &criteria {
                criterion_ids.insert(c.id.clone());
            }
            let crit_vals: Vec<Value> = criteria
                .iter()
                .map(|c| {
                    let r_vals: Vec<Value> = c
                        .ratings
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .map(|r| {
                            let mut rm = Map::new();
                            rm.insert("_id".into(), Value::String(r.id.clone()));
                            rm.insert("description".into(), Value::String(r.description.clone()));
                            rm.insert(
                                "long_description".into(),
                                r.long_description
                                    .clone()
                                    .map(Value::String)
                                    .unwrap_or(Value::Null),
                            );
                            rm.insert("points".into(), json!(r.points));
                            rm.insert("rubricId".into(), Value::String(rr.rubric_id.to_string()));
                            if with_typename {
                                rm.insert("__typename".into(), Value::String("RubricRating".into()));
                            }
                            Value::Object(rm)
                        })
                        .collect();
                    let mut cm = Map::new();
                    cm.insert("_id".into(), Value::String(c.id.clone()));
                    cm.insert(
                        "criterion_use_range".into(),
                        Value::Bool(c.criterion_use_range),
                    );
                    cm.insert(
                        "description".into(),
                        c.description
                            .clone()
                            .map(Value::String)
                            .unwrap_or(Value::Null),
                    );
                    cm.insert(
                        "ignore_for_scoring".into(),
                        Value::Bool(c.ignore_for_scoring),
                    );
                    cm.insert(
                        "long_description".into(),
                        c.long_description
                            .clone()
                            .map(Value::String)
                            .unwrap_or(Value::Null),
                    );
                    cm.insert("mastery_points".into(), json_f64(c.mastery_points));
                    cm.insert(
                        "outcome".into(),
                        match c.learning_outcome_id {
                            Some(ref oid) => {
                                let mut om = Map::new();
                                om.insert("_id".into(), Value::String(oid.clone()));
                                if with_typename {
                                    om.insert(
                                        "__typename".into(),
                                        Value::String("LearningOutcome".into()),
                                    );
                                }
                                Value::Object(om)
                            }
                            None => Value::Null,
                        },
                    );
                    cm.insert("points".into(), json_f64(c.points));
                    cm.insert("ratings".into(), c.ratings.as_ref().map_or(Value::Null, |_| Value::Array(r_vals)));
                    if with_typename {
                        cm.insert("__typename".into(), Value::String("RubricCriterion".into()));
                    }
                    Value::Object(cm)
                })
                .collect();

            let mut rub = Map::new();
            rub.insert("criteria".into(), Value::Array(crit_vals));
            rub.insert("_id".into(), Value::String(rr.rubric_id.to_string()));
            rub.insert(
                "free_form_criterion_comments".into(),
                Value::Bool(rr.free_form_criterion_comments),
            );
            rub.insert(
                "hide_score_total".into(),
                Value::Bool(rr.rubric_hide_score_total),
            );
            rub.insert("points_possible".into(), json_f64(rr.points_possible));
            rub.insert(
                "ratingOrder".into(),
                Value::String(
                    rr.rating_order
                        .clone()
                        .unwrap_or_else(|| "descending".to_string()),
                ),
            );
            rub.insert(
                "title".into(),
                rr.rubric_title
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            rub.insert(
                "button_display".into(),
                Value::String(
                    rr.button_display
                        .clone()
                        .unwrap_or_else(|| "points".to_string()),
                ),
            );
            if with_typename {
                rub.insert("__typename".into(), Value::String("Rubric".into()));
            }

            let mut ra_m = Map::new();
            ra_m.insert("_id".into(), Value::String(rr.association_id.to_string()));
            ra_m.insert("hide_points".into(), Value::Bool(effective_hide_points));
            ra_m.insert("hide_score_total".into(), Value::Bool(rr.hide_score_total));
            ra_m.insert("use_for_grading".into(), Value::Bool(rr.use_for_grading));
            if with_typename {
                ra_m.insert("__typename".into(), Value::String("RubricAssociation".into()));
            }

            (Value::Object(rub), Value::Object(ra_m))
        } else {
            (Value::Null, Value::Null)
        };
        active_rubric_assoc = rr_opt;

        let mut am = Map::new();
        am.insert("rubric".into(), rubric_val);
        am.insert("rubricAssociation".into(), assoc_val);
        if with_typename {
            am.insert("__typename".into(), Value::String("Assignment".into()));
        }
        Value::Object(am)
    } else {
        Value::Null
    };

    let (sub_val, sub_errors) = if let (true, Some(s)) = (can_read_sub, sub.as_ref()) {
        // `provisional_grader_names_hidden?` (an anonymized assessor below)
        let names_hidden = !ggdb::grader_names_visible_to_final_grader(pool, s.assignment_id)
                .await
                .map_err(super::raised::db_err)?;
        let auto_grade = ggdb::submission_has_auto_grade_result(
            pool,
            s.submission_id,
            s.submission_attempt,
        )
        .await
        .map_err(super::raised::db_err)?;

        let ras = ggdb::rubric_assessments_for_submission(pool, s.submission_id)
            .await
            .map_err(super::raised::db_err)?;

        if criterion_ids.is_empty() && !ras.is_empty() {
            if let Some(rr) = ggdb::find_active_rubric_for_assignment(pool, s.assignment_id)
                .await
                .map_err(super::raised::db_err)?
            {
                for c in parse_rubric_criteria(rr.rubric_data.as_deref())? {
                    criterion_ids.insert(c.id);
                }
                active_rubric_assoc = Some(rr);
            }
        }

        let effective_attempt = if sub_attempt == 0 {
            None
        } else {
            Some(sub_attempt as i32)
        };
        // a moderated grade hidden from the viewer keeps every assessment
        let moderated_published = s.moderated_grading
            && s.grades_published_at.is_some()
            && (s.submission_posted_at.is_some() || can_read_grade);
        let matched_owned = visible_rubric_assessments(
            pool,
            s.assignment_id,
            moderated_published,
            rubric_assessments_for_attempt(pool, &ras, effective_attempt).await?,
        )
        .await?;
        let matched: Vec<&ggdb::RubricAssessmentRow> = matched_owned.iter().collect();

        let page = paginate_connection(&matched, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
        let assessor_ids: Vec<i64> = page
            .edges
            .iter()
            .filter_map(|(_, ra)| ra.assessor_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let enr_types_rows = match course_id_var {
            Some(cid_v) => ggdb::user_course_enrollment_types(pool, cid_v, &assessor_ids)
                .await
                .map_err(super::raised::db_err)?,
            None => Vec::new(),
        };
        let readers = match course_id_var {
            Some(cid_v) => enrollment_readable_users(req, cid_v, &assessor_ids).await?,
            None => HashSet::new(),
        };
        let mut enr_by_user: HashMap<i64, Vec<String>> = HashMap::new();
        for (uid, ty) in enr_types_rows {
            if readers.contains(&uid) {
                enr_by_user.entry(uid).or_default().push(ty);
            }
        }

        let mut ra_nodes = Vec::with_capacity(page.edges.len());
        let mut ra_errors: Vec<Value> = Vec::new();
        for (ra_idx, (_, ra)) in page.edges.into_iter().enumerate() {
            let can_read_assessor = ra.assessor_id == Some(req.user_id)
                || (!(active_rubric_assoc.is_some() && names_hidden)
                    && (ra.assessment_type.as_deref() == Some("grading")
                        || !(active_rubric_assoc.is_some() && s.anonymous_peer_reviews)
                        || can_view_all_grades));

            let assessor_val = if can_read_assessor {
                match ra.assessor_id {
                    Some(aid) => {
                        if course_id_var.is_none() {
                            // `enrollments` is non-null, so invalid `courseID` bubbles `assessor` to null
                            if let Some((line, column)) = super::helpers::field_path_pos(
                                &req.raw_query,
                                &["submission", "rubricAssessmentsConnection", "nodes", "assessor", "enrollments"],
                            ) {
                                if let Some(msg) = super::helpers::invalid_input_message(&raw_cid) {
                                    ra_errors.push(json!({
                                        "message": msg,
                                        "locations": [{"line": line, "column": column}],
                                        "path": ["submission", "rubricAssessmentsConnection", "nodes", ra_idx, "assessor", "enrollments"],
                                    }));
                                }
                            }
                            Value::Null
                        } else {
                        let enrs: Vec<Value> = enr_by_user
                            .get(&aid)
                            .map(|v| v.as_slice())
                            .unwrap_or(&[])
                            .iter()
                            .map(|ty| {
                                let mut em = Map::new();
                                em.insert("type".into(), Value::String(ty.clone()));
                                if with_typename {
                                    em.insert(
                                        "__typename".into(),
                                        Value::String("Enrollment".into()),
                                    );
                                }
                                Value::Object(em)
                            })
                            .collect();
                        let mut um = Map::new();
                        um.insert("_id".into(), Value::String(aid.to_string()));
                        um.insert(
                            "name".into(),
                            ra.assessor_name
                                .clone()
                                .map(Value::String)
                                .unwrap_or(Value::Null),
                        );
                        um.insert(
                            "shortName".into(),
                            ra.assessor_short_name
                                .clone()
                                .map(Value::String)
                                .unwrap_or(Value::Null),
                        );
                        um.insert("enrollments".into(), Value::Array(enrs));
                        if with_typename {
                            um.insert("__typename".into(), Value::String("User".into()));
                        }
                        Value::Object(um)
                        }
                    }
                    None => Value::Null,
                }
            } else if let (true, Some(aid)) = (s.moderated_grading, ra.assessor_id) {
                let path = vec![json!("submission"), json!("rubricAssessmentsConnection"), json!("nodes"), json!(ra_idx), json!("assessor")];
                ra_errors.extend(
                    anonymized_assessor_error(
                        req, s.assignment_id, aid, &["submission", "rubricAssessmentsConnection", "nodes", "assessor"], path,
                    )
                    .await?,
                );
                Value::Null
            } else {
                Value::Null
            };

            // another association than the active one (deleted, or replaced):
            // its own flags, and its own rubric's criteria for the ratings
            let mut own_criteria = None;
            let assoc_val = match (&active_rubric_assoc, ra.rubric_association_id) {
                (Some(rr), Some(raid)) if rr.association_id == raid => {
                    let mut m = Map::new();
                    m.insert("_id".into(), Value::String(rr.association_id.to_string()));
                    m.insert("hide_points".into(), Value::Bool(rr.hide_points));
                    m.insert("hide_score_total".into(), Value::Bool(rr.hide_score_total));
                    m.insert("use_for_grading".into(), Value::Bool(rr.use_for_grading));
                    if with_typename {
                        m.insert(
                            "__typename".into(),
                            Value::String("RubricAssociation".into()),
                        );
                    }
                    Value::Object(m)
                }
                (_, None) => Value::Null,
                (_, Some(raid)) => match ggdb::rubric_association_by_id(pool, raid).await.map_err(super::raised::db_err)? {
                    None => Value::Null,
                    Some(own) => {
                        own_criteria = Some(
                            parse_rubric_criteria(own.rubric_data.as_deref())?
                                .into_iter()
                                .map(|c| c.id)
                                .collect::<HashSet<_>>(),
                        );
                        let mut m = Map::new();
                        m.insert("_id".into(), Value::String(own.association_id.to_string()));
                        m.insert("hide_points".into(), Value::Bool(own.hide_points));
                        m.insert("hide_score_total".into(), Value::Bool(own.hide_score_total));
                        m.insert("use_for_grading".into(), Value::Bool(own.use_for_grading));
                        if with_typename {
                            m.insert("__typename".into(), Value::String("RubricAssociation".into()));
                        }
                        Value::Object(m)
                    }
                },
            };

            let ratings_val = build_assessment_ratings_json(
                ra,
                own_criteria.as_ref().unwrap_or(&criterion_ids),
                true,
                with_typename,
            )?;
            let mut rm = Map::new();
            rm.insert("_id".into(), Value::String(ra.id.to_string()));
            rm.insert(
                "artifactAttempt".into(),
                json!(ra.artifact_attempt.unwrap_or(0)),
            );
            rm.insert(
                "assessment_type".into(),
                Value::String(
                    ra.assessment_type
                        .clone()
                        .unwrap_or_else(|| "grading".to_string()),
                ),
            );
            rm.insert("assessor".into(), assessor_val);
            rm.insert("data".into(), ratings_val);
            rm.insert("rubric_association".into(), assoc_val);
            rm.insert("score".into(), json_f64(ra.score));
            if with_typename {
                rm.insert("__typename".into(), Value::String("RubricAssessment".into()));
            }
            ra_nodes.push(Value::Object(rm));
        }

        let mut ra_conn = Map::new();
        ra_conn.insert("nodes".into(), Value::Array(ra_nodes));
        if with_typename {
            ra_conn.insert(
                "__typename".into(),
                Value::String("RubricAssessmentConnection".into()),
            );
        }

        let mut sm = Map::new();
        sm.insert(
            "id".into(),
            Value::String(encode_relay_id("Submission", s.submission_id)),
        );
        sm.insert("autoGradeResultPresent".into(), Value::Bool(auto_grade));
        sm.insert("rubricAssessmentsConnection".into(), Value::Object(ra_conn));
        if with_typename {
            sm.insert("__typename".into(), Value::String("Submission".into()));
        }
        (Value::Object(sm), ra_errors)
    } else {
        let mut errs = Vec::new();
        // a relay id of another type prepares to an ExecutionError value that
        // finds nothing; only a non-base64 id raises `Invalid input`
        if sub_id_opt.is_none() && super::helpers::relay_id_invalid_input(&raw_sid) {
            errs.push(super::helpers::invalid_input_error(&req.raw_query, &["submission"], &raw_sid));
        }
        (Value::Null, errs)
    };

    let mut data = Map::new();
    data.insert("assignment".into(), asgn_val);
    data.insert("submission".into(), sub_val);
    if sub_errors.is_empty() {
        Ok(req.call.json(data_response(data)))
    } else {
        let mut body = Map::new();
        body.insert("errors".into(), Value::Array(sub_errors));
        body.insert("data".into(), Value::Object(data));
        Ok(req.call.json(Value::Object(body)))
    }
}

// ============================================================================
// 17. SpeedGraderLegacy_CommentBankItems
// ============================================================================

async fn comment_bank_items(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return super::variables::required_variable(req, "userId");
    };
    let Some(uid) = parse_legacy_id(&raw_uid) else {
        return null_field(req, "legacyNode");
    };
    if uid != req.user_id {
        let pool = req.call.ctx.app.db.default_pool();
        if !ggdb::user_exists(pool, uid)
            .await
            .map_err(super::raised::db_err)?
            || !super::helpers::user_node_visible(req, uid).await?
        {
            return null_field(req, "legacyNode");
        }
        let mut user_obj = Map::new();
        user_obj.insert("commentBankItemsConnection".into(), Value::Null);
        if with_typename {
            user_obj.insert("__typename".into(), Value::String("User".into()));
        }
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Object(user_obj));
        return Ok(req.call.json(data_response(data)));
    }

    let query = var_str(&req.variables, "query");
    let first = var_i64(&req.variables, "first");
    let after = var_str(&req.variables, "after");

    let pool = req.call.ctx.app.db.default_pool();
    let items = ggdb::user_comment_bank_items(pool, uid, query)
        .await
        .map_err(super::raised::db_err)?;
    let page = paginate_connection(&items, first, after, None, None, DEFAULT_MAX_PAGE_SIZE);

    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, item)| {
            let mut m = Map::new();
            m.insert(
                "comment".into(),
                Value::String(item.comment.clone().unwrap_or_default()),
            );
            m.insert("_id".into(), Value::String(item.id.to_string()));
            if with_typename {
                m.insert("__typename".into(), Value::String("CommentBankItem".into()));
            }
            Value::Object(m)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    if with_typename {
        pi.insert("__typename".into(), Value::String("TotalCountPageInfo".into()));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));
    if with_typename {
        conn.insert(
            "__typename".into(),
            Value::String("CommentBankItemConnection".into()),
        );
    }

    let mut u_obj = Map::new();
    u_obj.insert("commentBankItemsConnection".into(), Value::Object(conn));
    if with_typename {
        u_obj.insert("__typename".into(), Value::String("User".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(u_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 18. AccountGradingStatusQuery
// ============================================================================

async fn account_grading_status(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "accountId") else {
        return super::variables::required_variable(req, "accountId");
    };
    let acct_id = match super::helpers::root_id_arg(req, &raw_aid, "Account", "account").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };

    let pool = req.call.ctx.app.db.default_pool();
    let Some(acct) = grading_config_rows::account(pool, acct_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "account");
    };
    let root_id = acct.root_id();

    let mut accounts = vec![AccountId(acct.id)];
    if root_id != acct.id {
        accounts.push(AccountId(root_id));
    }
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        accounts,
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read_acct, can_manage_root) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let r = facts
                .accounts
                .get(&AccountId(acct.id))
                .is_some_and(|a| p.grants(a, u, "read"));
            let m = facts
                .accounts
                .get(&AccountId(root_id))
                .is_some_and(|a| p.grants(a, u, "manage"));
            (r, m)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read_acct {
        return null_field(req, "account");
    }

    let flag_enabled = if let Some(sa_id) = env.site_admin_id {
        let sa_target = Target::account(&env, sa_id)
            .await
            .map_err(super::raised::db_err)?;
        env.feature_enabled(&sa_target, "custom_gradebook_statuses")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let (custom_val, standard_val) = if flag_enabled && can_manage_root {
        let custom_rows = ggdb::account_custom_grade_statuses(pool, acct.id)
            .await
            .map_err(super::raised::db_err)?;
        let c_page =
            paginate_connection(&custom_rows, Some(3), None, None, None, DEFAULT_MAX_PAGE_SIZE);
        let c_nodes: Vec<Value> = c_page
            .edges
            .into_iter()
            .map(|(_, r)| {
                let mut m = Map::new();
                m.insert("color".into(), Value::String(r.color.clone()));
                m.insert("id".into(), Value::String(r.id.to_string()));
                m.insert("name".into(), Value::String(r.name.clone()));
                m.insert(
                    "icon".into(),
                    r.icon.clone().map(Value::String).unwrap_or(Value::Null),
                );
                if with_typename {
                    m.insert(
                        "__typename".into(),
                        Value::String("CustomGradeStatus".into()),
                    );
                }
                Value::Object(m)
            })
            .collect();
        let mut c_conn = Map::new();
        c_conn.insert("nodes".into(), Value::Array(c_nodes));
        if with_typename {
            c_conn.insert(
                "__typename".into(),
                Value::String("CustomGradeStatusConnection".into()),
            );
        }

        let std_rows = ggdb::account_standard_grade_statuses(pool, acct.id)
            .await
            .map_err(super::raised::db_err)?;
        let s_page =
            paginate_connection(&std_rows, Some(6), None, None, None, DEFAULT_MAX_PAGE_SIZE);
        let s_nodes: Vec<Value> = s_page
            .edges
            .into_iter()
            .map(|(_, r)| {
                let mut m = Map::new();
                m.insert("color".into(), Value::String(r.color.clone()));
                m.insert("id".into(), Value::String(r.id.to_string()));
                m.insert("name".into(), Value::String(r.status_name.clone()));
                if with_typename {
                    m.insert(
                        "__typename".into(),
                        Value::String("StandardGradeStatus".into()),
                    );
                }
                Value::Object(m)
            })
            .collect();
        let mut s_conn = Map::new();
        s_conn.insert("nodes".into(), Value::Array(s_nodes));
        if with_typename {
            s_conn.insert(
                "__typename".into(),
                Value::String("StandardGradeStatusConnection".into()),
            );
        }
        (Value::Object(c_conn), Value::Object(s_conn))
    } else {
        (Value::Null, Value::Null)
    };

    let mut a_obj = Map::new();
    a_obj.insert("customGradeStatusesConnection".into(), custom_val);
    a_obj.insert("standardGradeStatusesConnection".into(), standard_val);
    if with_typename {
        a_obj.insert("__typename".into(), Value::String("Account".into()));
    }

    let mut data = Map::new();
    data.insert("account".into(), Value::Object(a_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 19. GetAssignedStudents
// ============================================================================

async fn assigned_students(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_aid) = var_id(&req.variables, "assignmentId") else {
        return super::variables::required_variable(req, "assignmentId");
    };
    let asgn_id = match super::helpers::root_id_arg(req, &raw_aid, "Assignment", "assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let search_term: Option<String> = req
        .variables
        .get("filter")
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("searchTerm"))
        .and_then(|v| v.as_str())
        .map(|s| {
            s.chars()
                .filter(|c| !c.is_whitespace() && *c != ',')
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());

    let pool = req.call.ctx.app.db.default_pool();
    let Some(asgn) = ggdb::find_peer_review_assignment_detail(pool, asgn_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "assignment");
    };
    if asgn.type_name.as_deref() != Some("Assignment") || asgn.context_type != "Course" {
        return null_field(req, "assignment");
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(asgn.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![asgn.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let (can_read, can_grade, can_manage_grades, everyone) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let a = facts.coursework.assignments.get(&asgn.id);
            let ar = a.is_some_and(|a| p.grants(a, u, "read"));
            let ag = a.is_some_and(|a| p.grants(a, u, "grade"));
            let mg = facts
                .courses
                .get(&CourseId(asgn.context_id))
                .is_some_and(|c| p.grants(c, u, "manage_grades"));
            (ar, ag, mg, a.is_some_and(|a| p.assignment_visible_to_everyone(a)))
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "assignment");
    }

    let students_conn_val = if !can_manage_grades {
        Value::Null
    } else {
        // `apply_enrollment_visibility(participating_students_by_date, current_user)`;
        // `manage_grades` is an admin right
        let vis = super::helpers::EnrollmentVisibility::load(pool, asgn.context_id, req.user_id, false, true).await?;
        let mut students =
            ggdb::assigned_students_for_course(pool, asgn.context_id, search_term.as_deref(), vis.student_sections())
                .await
                .map_err(super::raised::db_err)?;
        if !everyone {
            let ids: Vec<_> = students.iter().map(|(id, _)| *id).collect();
            let visible = canvas_db::modules_rows::visible_students_for_assignment(pool, asgn.context_id, &ids, asgn.id)
                .await.map_err(super::raised::db_err)?;
            students.retain(|(id, _)| visible.contains(id));
        }
        let page = paginate_connection(&students, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
        // `UserType#peer_review_status`: nil unless the user can grade, the
        // course has the allocation flag, and the assignment has peer reviews.
        let show_status = can_grade
            && asgn.peer_reviews == Some(true)
            && course_feature_enabled(&env, asgn.context_id, "peer_review_allocation_and_grading").await?;
        let uids: Vec<i64> = page.edges.iter().map(|(_, (id, _))| *id).collect();
        let must_map: HashMap<i64, i64> =
            ggdb::peer_review_must_review_counts(pool, asgn.id, &uids)
                .await
                .map_err(super::raised::db_err)?
                .into_iter()
                .collect();
        let comp_map: HashMap<i64, i64> =
            ggdb::peer_review_completed_counts(pool, asgn.id, &uids)
                .await
                .map_err(super::raised::db_err)?
                .into_iter()
                .collect();

        let nodes: Vec<Value> = page
            .edges
            .into_iter()
            .map(|(_, (id, name))| {
                let mut status = Map::new();
                status.insert(
                    "mustReviewCount".into(),
                    json!(must_map.get(id).copied().unwrap_or(0)),
                );
                status.insert(
                    "completedReviewsCount".into(),
                    json!(comp_map.get(id).copied().unwrap_or(0)),
                );
                if with_typename {
                    status.insert(
                        "__typename".into(),
                        Value::String("PeerReviewStatus".into()),
                    );
                }
                let mut um = Map::new();
                um.insert("_id".into(), Value::String(id.to_string()));
                um.insert(
                    "name".into(),
                    name.clone().map(Value::String).unwrap_or(Value::Null),
                );
                um.insert("peerReviewStatus".into(), if show_status { Value::Object(status) } else { Value::Null });
                if with_typename {
                    um.insert("__typename".into(), Value::String("User".into()));
                }
                Value::Object(um)
            })
            .collect();

        let mut conn = Map::new();
        conn.insert("nodes".into(), Value::Array(nodes));
        if with_typename {
            conn.insert("__typename".into(), Value::String("UserConnection".into()));
        }
        Value::Object(conn)
    };

    let mut a_obj = Map::new();
    a_obj.insert("assignedStudents".into(), students_conn_val);
    if with_typename {
        a_obj.insert("__typename".into(), Value::String("Assignment".into()));
    }

    let mut data = Map::new();
    data.insert("assignment".into(), Value::Object(a_obj));
    Ok(req.call.json(data_response(data)))
}

/// Provisional grades rewrite submissions. With no ORDER BY in Rails
/// the database plan can depend on LIMIT and OFFSET. Read just the
/// requested page in that order and attach the preloaded rows by ID.
async fn submission_page<'a>(
    pool: &canvas_db::PgPool,
    course_id: i64,
    user_ids: &[i64],
    include_pr: bool,
    cursor: Option<&str>,
    rows: &'a [ggdb::GradebookSubmissionRow],
) -> Result<super::helpers::ConnectionSlice<'a, ggdb::GradebookSubmissionRow>, Fallback> {
    let mut page = paginate_connection(rows, Some(100), cursor, None, None, DEFAULT_MAX_PAGE_SIZE);
    // Rails' connection has no ORDER BY: its page comes in the plan's order.
    if let Some(&(start, _)) = page.edges.first() {
        let order = ggdb::rails_order_submission_ids(pool, course_id, user_ids, include_pr, start - 1)
            .await.map_err(super::raised::db_err)?;
        let by_id: HashMap<_, _> = rows.iter().map(|s| (s.id, s)).collect();
        page.edges = order.into_iter().enumerate().filter_map(|(i, id)| {
            by_id.get(&id).map(|row| (start + i, *row))
        }).collect();
        page.start_cursor = page.edges.first().map(|(i, _)| super::helpers::encode_cursor(*i));
        page.end_cursor = page.edges.last().map(|(i, _)| super::helpers::encode_cursor(*i));
    }
    Ok(page)
}

// ============================================================================
// MarkSubmissionCommentsRead (`Mutations::MarkSubmissionCommentsRead`)
// ============================================================================

async fn mark_submission_comments_read(req: &GqlRequest, with_typename: bool) -> Outcome {
    let raw_comment_ids: Vec<String> = match req.variables.get("commentIds") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        _ => return super::variables::required_variable(req, "commentIds"),
    };
    let Some(raw_sub_id) = var_id(&req.variables, "submissionId") else {
        return super::variables::required_variable(req, "submissionId");
    };

    // Prepare `submission_comment_ids` first (schema argument order).
    // `relay_or_legacy_ids_prepare_func` rescues `InvalidIDError` on the first
    // wrong-type id and returns a `GraphQL::ExecutionError`; `InvalidInput`
    // raises immediately during argument preparation.
    let mut comment_ids = Vec::with_capacity(raw_comment_ids.len());
    let mut comments_wrong_type = false;
    for raw in &raw_comment_ids {
        match super::helpers::prepare_relay_or_legacy_id(raw, "SubmissionComment") {
            super::helpers::Prepared::Id(t) => {
                if let Some(id) = crate::api::find::where_id(&t) {
                    comment_ids.push(id);
                }
            }
            super::helpers::Prepared::WrongType => {
                comments_wrong_type = true;
                break;
            }
            super::helpers::Prepared::InvalidInput => {
                return super::helpers::path_invalid_input(req, &["markSubmissionCommentsRead"], raw);
            }
        }
    }

    // Prepare `submission_id` (`InvalidInput` raises before resolver runs).
    let sub_id = match super::helpers::prepared_find_id(
        req,
        &raw_sub_id,
        "Submission",
        "markSubmissionCommentsRead",
    ) {
        Ok(id) => id,
        Err(out) => return out,
    };

    // Inside a mutation InputObject, a `WrongType` prepare error becomes a
    // `GraphQL::ExecutionError` value passed to `where(id:)`, matching no rows.
    if comments_wrong_type {
        comment_ids.clear();
    }

    let pool = req.call.ctx.app.db.default_pool();
    let Some(sub) = ggdb::find_submission_for_mark_read(pool, sub_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return super::helpers::root_field_error(req, "markSubmissionCommentsRead", "not found");
    };

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(sub.course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        assignments: vec![sub.assignment_id],
        submissions: vec![sub.id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read_comments = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .submissions
                .get(&sub.id)
                .is_some_and(|s| p.grants(s, Some(UserId(req.user_id)), "read_comments"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read_comments {
        return super::helpers::root_field_error(req, "markSubmissionCommentsRead", "not found");
    }

    let input_sc_ids = ggdb::submission_comment_ids_for_mark_read(pool, sub.id, &comment_ids)
        .await
        .map_err(super::raised::db_err)?;
    let created_vsc_ids: HashSet<i64> =
        ggdb::viewed_submission_comment_ids(pool, req.user_id, &comment_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .collect();

    let mut seen = HashSet::new();
    let mut wrote = false;
    for &sc_id in &input_sc_ids {
        if !created_vsc_ids.contains(&sc_id) && seen.insert(sc_id) {
            if wrote {
                ggdb::insert_viewed_submission_comment(pool, req.user_id, sc_id, now)
                    .await
                    .map_err(Fallback::after_write)?;
            } else {
                ggdb::insert_viewed_submission_comment(pool, req.user_id, sc_id, now)
                    .await
                    .map_err(super::raised::db_err)?;
                wrote = true;
            }
        }
    }

    let out_ids = if wrote {
        ggdb::submission_comment_ids_where(pool, &input_sc_ids)
            .await
            .map_err(Fallback::after_write)?
    } else {
        ggdb::submission_comment_ids_where(pool, &input_sc_ids)
            .await
            .map_err(super::raised::db_err)?
    };
    let comments: Vec<Value> = out_ids
        .into_iter()
        .map(|id| {
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(id.to_string()));
            if with_typename {
                m.insert("__typename".into(), Value::String("SubmissionComment".into()));
            }
            Value::Object(m)
        })
        .collect();

    let mut payload = Map::new();
    payload.insert("submissionComments".into(), Value::Array(comments));
    payload.insert("errors".into(), Value::Null);
    if with_typename {
        payload.insert(
            "__typename".into(),
            Value::String("MarkSubmissionCommentsReadPayload".into()),
        );
    }
    let mut data = Map::new();
    data.insert("markSubmissionCommentsRead".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `UserType#enrollments` keeps the viewer's own enrollments and those the
/// viewer can `:read`. `Enrollment#set_policy` grants `:read` by the
/// enrollment's user and course only, so the answer is per user.
pub(super) async fn enrollment_readable_users(req: &GqlRequest, course_id: i64, users: &[i64]) -> Result<HashSet<i64>, Fallback> {
    let me = UserId(req.user_id);
    if users.iter().all(|u| *u == req.user_id) {
        return Ok(users.iter().copied().collect());
    }
    let pool = req.call.ctx.app.db.default_pool();
    let mut scope_users: Vec<UserId> = users.iter().map(|u| UserId(*u)).collect();
    scope_users.push(me);
    let scope = GroupScope { users: scope_users, courses: vec![CourseId(course_id)], ..Default::default() };
    let facts = load_groups(pool, &scope).await.map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            users
                .iter()
                .copied()
                .filter(|u| {
                    *u == req.user_id
                        || facts.group_facts.enrollments.values().any(|e| {
                            e.course == CourseId(course_id) && e.user == UserId(*u) && p.grants(e, Some(me), "read")
                        })
                })
                .collect()
        })
        .await
        .map_err(super::raised::db_err)
}

/// Default SubmissionInterface comment scope and moderation visibility.
async fn comment_name(req: &GqlRequest, sub: &ggdb::SubmissionForCommentsRow, access: &CommentAccess, comment: &ggdb::SubmissionCommentRow) -> Result<String, Fallback> {
    use super::raised::db_err;
    let Some(id) = comment.author_id else { return Ok("Someone".into()) };
    let name = || comment.author_short_name.clone().or_else(|| comment.author_name.clone()).unwrap_or_default();
    if id == req.user_id || (!sub.moderated_grading && access.can_read_author(req.user_id, sub, comment)) {
        return Ok(name());
    }
    let pool = req.call.ctx.app.db.default_pool();
    if sub.moderated_grading && id != sub.submission_user_id {
        let (manage, view) = super::ops_reads::course_rights_pair(req, sub.course_id, "manage_grades", "view_all_grades").await?;
        if manage || view {
            let visible = if sub.grades_published_at.is_some() {
                true
            } else if sub.final_grader_id == Some(req.user_id) {
                ggdb::grader_names_visible_to_final_grader(pool, sub.assignment_id).await.map_err(db_err)?
            } else {
                access.rights.read_all_comments || (sub.grader_comments_visible_to_graders &&
                    canvas_db::serializer_assignment_rows::assignments(pool, &[sub.assignment_id]).await.map_err(db_err)?
                    .first().is_some_and(|a| a.graders_anonymous_to_graders != Some(true)))
            };
            if visible { return Ok(name()) }
        }
        let graders = ggdb::slot_taking_moderation_grader_ids(pool, sub.assignment_id).await.map_err(db_err)?;
        let index = graders.iter().position(|&uid| uid == id)
            .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()))?;
        return Ok(format!("Grader {}", index + 1));
    }
    if sub.moderated_grading && (!sub.anonymous_grading || sub.grades_published_at.is_some()) { return Ok(name()) }
    let students = submissions_rows::anonymous_student_identities(pool, sub.assignment_id).await.map_err(db_err)?;
    Ok(students.iter().position(|&(uid, _)| uid == id).map(|i| format!("Student {}", i + 1))
        .unwrap_or_else(|| "Anonymous Student".into()))
}

pub(super) async fn node_comments(
    req: &GqlRequest,
    sub: &ggdb::SubmissionForCommentsRow,
    visible_name: bool,
) -> Result<Vec<(i64, Value)>, Fallback> {
    let access = load_comment_access(req, sub).await?;
    if !access.rights.read {
        return Ok(Vec::new());
    }
    let visible = visible_submission_comments(
        req, sub, &access.rights, &access.comments, sub.submission_attempt.unwrap_or(0), false,
    ).await?;
    if visible.is_empty() {
        return Ok(Vec::new());
    }
    let pool = req.call.ctx.app.db.default_pool();
    let read = submission_read(req, sub, &access.comments).await?;
    let ids = visible.iter().map(|c| c.id).collect::<Vec<_>>();
    let viewed = ggdb::viewed_submission_comment_ids(pool, req.user_id, &ids).await.map_err(super::raised::db_err)?;
    let course = canvas_db::graphql_rows::find_course(pool, sub.course_id).await.map_err(super::raised::db_err)?
        .map(|c| json!({"__typename":"Course","id":encode_relay_id("Course",c.id),"_id":c.id.to_string(),"name":c.name}));
    let assignment = canvas_db::graphql_reads::student_assignment(pool, sub.assignment_id).await.map_err(super::raised::db_err)?
        .map(|a| json!({"__typename":"Assignment","id":encode_relay_id("Assignment",a.id),"_id":a.id.to_string(),"name":a.title}));
    let can_reply = access.rights.comment && !canvas_db::notify_store::course_concluded(
        pool, sub.course_id, req.call.ctx.clock.now_naive(),
    ).await.map_err(super::raised::db_err)?;
    let mut items = Vec::new();
    for c in visible {
        let author = if access.can_read_author(req.user_id, sub, c) {
            c.author_id.map(|id| json!({"_id": id.to_string(), "id": encode_relay_id("User", id),
                "name": c.author_name, "__typename": "User"}))
        } else {
            None
        };
        let html = crate::user_content::sanitize(c.comment.as_deref().unwrap_or(""))?;
        let visible_author = if visible_name {
            Some(comment_name(req, sub, &access, c).await?)
        } else { None };
        let ids: Vec<i64> = c.attachment_ids.as_deref().unwrap_or_default().split(',')
            .filter_map(|id| id.trim().parse().ok()).collect();
        let files = ggdb::comment_attachments_for_assignment(pool, sub.assignment_id, &ids)
            .await.map_err(super::raised::db_err)?;
        let attachments: Vec<_> = ids.iter().filter_map(|id| files.iter().find(|f| f.id == *id))
            .map(|f| json!({"__typename":"File","id":encode_relay_id("File",f.id),"_id":f.id.to_string(),"displayName":f.display_name}))
            .collect();
        let media = match c.media_comment_id.as_deref() {
            Some(mid) => ggdb::media_object_by_media_id(pool, mid).await.map_err(super::raised::db_err)?
                .map(|(id, ty, title)| json!({"__typename":"MediaObject","id":encode_relay_id("MediaObject",id),"_id":id.to_string(),"mediaType":ty,"title":title})),
            None => None,
        };
        // submission_comments_for_submission excludes provisional copies.
        items.push((c.id, json!({"htmlComment":html,"course":course,"assignment":assignment,
            "authorVisibleName":visible_author,"canReply":can_reply,"updatedAt":iso8601(c.updated_at),
            "attachments":attachments,"mediaObject":media,"read":read || viewed.contains(&c.id),"publishable":c.draft && c.author_id == Some(req.user_id),
            "provisional":false,"comment": super::ops_reads::plain_comment(c.comment.as_deref()), "createdAt": iso8601(c.created_at),
            "mediaCommentId": c.media_comment_id, "draft": c.draft, "attempt": c.attempt.unwrap_or(0),
            "submissionId": sub.submission_id.to_string(), "author": author})));
    }
    Ok(items)
}

pub(super) async fn moderator(req: &GqlRequest, sub: &ggdb::SubmissionForCommentsRow) -> Result<bool, Fallback> {
    Ok(load_comment_access(req, sub).await?.rights.read_all_comments)
}
