#!/usr/bin/env python3
"""HTTP parity diff for Wave 5 `graphql-grading` operations (POST /api/graphql)."""
import base64
import json
import sys
import urllib.error
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

HEADERS = ["content-type"]

FRAG_LTI_PROC = """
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
"""

FRAG_LTI_REPORT_COMMON = """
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
"""

FRAG_LTI_REPORT_STUDENT = """
  fragment LtiAssetReportForStudent on LtiAssetReport {
    ...LtiAssetReportCommonFields
    asset {
      attachmentName
    }
  }
""" + FRAG_LTI_REPORT_COMMON

QUERIES = {
    "GetCourseAssignmentsAssetReports": """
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
""" + FRAG_LTI_PROC + FRAG_LTI_REPORT_STUDENT,
    "LtiAssetReportsForStudent": """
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
""" + FRAG_LTI_REPORT_STUDENT + FRAG_LTI_PROC,
    "GradebookOutcomesQuery": """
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
""",
    "GradebookSubmissionsQuery": """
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
""",
    "GradebookAssignmentsQuery": """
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
""",
    "GradebookStudentQuery": """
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
""",
    "GradebookSubmissionCommentsQuery": """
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
""",
    "GetPeerReviewConfiguration": """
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
""",
    "GetAllocationRules": """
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
""",
    "GetPeerReviewAssignment": """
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
""",
    "GetReviewerSubmission": """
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
""",
    "GetStudentSubmissionComments": """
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
""",
    "GetGradeSummary": """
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
""",
    "NextSubmission": """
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
""",
    "GetAssignmentScheduledPost": """
  query GetAssignmentScheduledPost($assignmentId: ID!) {
    assignment(id: $assignmentId) {
      id: _id
      scheduledPost {
        postCommentsAt
        postGradesAt
      }
    }
  }
""",
    "GetRubric": """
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
""",
    "SpeedGraderLegacy_CommentBankItems": """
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
""",
    "AccountGradingStatusQuery": """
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
""",
    "GetAssignedStudents": """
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
""",
}

PSEUDONYMS = {
    "admin": setup["admin_pseudonym_id"],
    "teacher": setup["teacher_pseudonym_id"],
    "student1": setup["student1_pseudonym_id"],
    "student2": setup["student2_pseudonym_id"],
    "observer": setup["observer_pseudonym_id"],
    "outsider": setup["outsider_pseudonym_id"],
    None: None,
}


def post_gql(base, who, op_name, query, variables):
    h = {
        "Host": "www.example.com",
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
    }
    pid = PSEUDONYMS[who]
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    payload = json.dumps({
        "operationName": op_name,
        "query": query,
        "variables": variables,
    }).encode()
    req = urllib.request.Request(base + "/api/graphql", data=payload, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def norm_unordered_submissions(raw_bytes):
    # CourseType#submissions_connection has no ORDER BY when order_by is empty.
    d = json.loads(raw_bytes)
    c = (d.get("data") or {}).get("course")
    if isinstance(c, dict):
        sc = c.get("submissionsConnection")
        if isinstance(sc, dict) and isinstance(sc.get("nodes"), list):
            sc["nodes"] = sorted(sc["nodes"], key=lambda n: int(n["id"]))
    return json.dumps(d, sort_keys=False).encode()


def norm_unordered_grade_summary(raw_bytes):
    # AssignmentGroupType#grades_connection builds Score rows without ORDER BY.
    d = json.loads(raw_bytes)
    ln = (d.get("data") or {}).get("legacyNode")
    if isinstance(ln, dict):
        agc = ln.get("assignmentGroupsConnection")
        if isinstance(agc, dict) and isinstance(agc.get("nodes"), list):
            for grp in agc["nodes"]:
                gc = grp.get("gradesConnection") if isinstance(grp, dict) else None
                if isinstance(gc, dict) and isinstance(gc.get("nodes"), list):
                    gc["nodes"] = sorted(
                        gc["nodes"],
                        key=lambda n: json.dumps(n, sort_keys=True),
                    )
    return json.dumps(d, sort_keys=False).encode()


def compare(label, a, b, normalize_fn=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ba, bb = a[2], b[2]
    if normalize_fn and a[0] == 200 and b[0] == 200:
        ba = normalize_fn(ba)
        bb = normalize_fn(bb)
    if ba != bb:
        problems.append(
            f"body differs:\n    rails: {ba.decode('utf-8', 'replace')[:600]}\n    rust:  {bb.decode('utf-8', 'replace')[:600]}"
        )
    return problems


cid = str(setup["course_id"])
unpub_cid = str(setup["unpub_course_id"])
pr_cid = str(setup["pr_course_id"])
s1 = str(setup["student1_id"])
s2 = str(setup["student2_id"])
sub1 = str(setup["submission1_id"])
sub2 = str(setup["submission2_id"])
a1 = str(setup["assignment1_id"])
pr_a = str(setup["pr_assignment_id"])

cases = []

# 1. GetCourseAssignmentsAssetReports
for who in ["teacher", "student1", "student2", "observer", "outsider", None]:
    cases.append((f"GetCourseAssignmentsAssetReports:{who}:s1", who, "GetCourseAssignmentsAssetReports",
                  QUERIES["GetCourseAssignmentsAssetReports"],
                  {"courseID": cid, "gradingPeriodID": None, "studentId": s1, "after": None}, None))
cases.append(("GetCourseAssignmentsAssetReports:observer:s2_unobserved", "observer", "GetCourseAssignmentsAssetReports",
              QUERIES["GetCourseAssignmentsAssetReports"],
              {"courseID": cid, "gradingPeriodID": None, "studentId": s2, "after": None}, None))
cases.append(("GetCourseAssignmentsAssetReports:teacher:unpub_course", "teacher", "GetCourseAssignmentsAssetReports",
              QUERIES["GetCourseAssignmentsAssetReports"],
              {"courseID": unpub_cid, "gradingPeriodID": None, "studentId": s1, "after": None}, None))
cases.append(("GetCourseAssignmentsAssetReports:student1:unpub_course", "student1", "GetCourseAssignmentsAssetReports",
              QUERIES["GetCourseAssignmentsAssetReports"],
              {"courseID": unpub_cid, "gradingPeriodID": None, "studentId": s1, "after": None}, None))
cases.append(("GetCourseAssignmentsAssetReports:teacher:missing_course", "teacher", "GetCourseAssignmentsAssetReports",
              QUERIES["GetCourseAssignmentsAssetReports"],
              {"courseID": "99999999", "gradingPeriodID": None, "studentId": s1, "after": None}, None))

# 2. LtiAssetReportsForStudent
for who in ["teacher", "student1", "student2", "observer", "outsider", None]:
    cases.append((f"LtiAssetReportsForStudent:{who}:sub1", who, "LtiAssetReportsForStudent",
                  QUERIES["LtiAssetReportsForStudent"], {"submissionId": sub1}, None))
cases.append(("LtiAssetReportsForStudent:student1:sub2", "student1", "LtiAssetReportsForStudent",
              QUERIES["LtiAssetReportsForStudent"], {"submissionId": sub2}, None))
cases.append(("LtiAssetReportsForStudent:teacher:missing", "teacher", "LtiAssetReportsForStudent",
              QUERIES["LtiAssetReportsForStudent"], {"submissionId": "99999999"}, None))

# 3. GradebookOutcomesQuery
for who in ["teacher", "student1", "outsider", None]:
    cases.append((f"GradebookOutcomesQuery:{who}:cid", who, "GradebookOutcomesQuery",
                  QUERIES["GradebookOutcomesQuery"], {"courseId": cid, "cursor": None}, None))
cases.append(("GradebookOutcomesQuery:teacher:pr_cid_empty", "teacher", "GradebookOutcomesQuery",
              QUERIES["GradebookOutcomesQuery"], {"courseId": pr_cid, "cursor": None}, None))
cases.append(("GradebookOutcomesQuery:teacher:missing", "teacher", "GradebookOutcomesQuery",
              QUERIES["GradebookOutcomesQuery"], {"courseId": "99999999", "cursor": None}, None))

# 4. GradebookSubmissionsQuery
for who in ["teacher", "student1", "outsider", None]:
    cases.append((f"GradebookSubmissionsQuery:{who}:cid", who, "GradebookSubmissionsQuery",
                  QUERIES["GradebookSubmissionsQuery"], {"courseId": cid, "cursor": None}, norm_unordered_submissions))
cases.append(("GradebookSubmissionsQuery:teacher:pr_cid", "teacher", "GradebookSubmissionsQuery",
              QUERIES["GradebookSubmissionsQuery"], {"courseId": pr_cid, "cursor": None}, norm_unordered_submissions))

# 5. GradebookAssignmentsQuery
for who in ["teacher", "student1", "outsider", None]:
    cases.append((f"GradebookAssignmentsQuery:{who}:cid", who, "GradebookAssignmentsQuery",
                  QUERIES["GradebookAssignmentsQuery"], {"courseId": cid, "cursor": None}, None))
cases.append(("GradebookAssignmentsQuery:teacher:pr_cid", "teacher", "GradebookAssignmentsQuery",
              QUERIES["GradebookAssignmentsQuery"], {"courseId": pr_cid, "cursor": None}, None))

# 6. GradebookStudentQuery
for who in ["teacher", "student1", "student2", "outsider", None]:
    cases.append((f"GradebookStudentQuery:{who}:s1", who, "GradebookStudentQuery",
                  QUERIES["GradebookStudentQuery"], {"courseId": cid, "userId": s1, "cursor": None}, norm_unordered_submissions))
cases.append(("GradebookStudentQuery:teacher:pr_s1", "teacher", "GradebookStudentQuery",
              QUERIES["GradebookStudentQuery"], {"courseId": pr_cid, "userId": s1, "cursor": None}, norm_unordered_submissions))

# 7. GradebookSubmissionCommentsQuery
for who in ["teacher", "student1", "student2", "outsider", None]:
    cases.append((f"GradebookSubmissionCommentsQuery:{who}:sub1", who, "GradebookSubmissionCommentsQuery",
                  QUERIES["GradebookSubmissionCommentsQuery"], {"courseId": cid, "submissionId": sub1}, None))
cases.append(("GradebookSubmissionCommentsQuery:teacher:sub2_empty", "teacher", "GradebookSubmissionCommentsQuery",
              QUERIES["GradebookSubmissionCommentsQuery"], {"courseId": cid, "submissionId": sub2}, None))

# 8. GetPeerReviewConfiguration
for who in ["teacher", "student1", "outsider", None]:
    cases.append((f"GetPeerReviewConfiguration:{who}:pr_a", who, "GetPeerReviewConfiguration",
                  QUERIES["GetPeerReviewConfiguration"], {"assignmentId": pr_a}, None))
cases.append(("GetPeerReviewConfiguration:teacher:normal_a1", "teacher", "GetPeerReviewConfiguration",
              QUERIES["GetPeerReviewConfiguration"], {"assignmentId": a1}, None))

# 9. GetAllocationRules
for who in ["teacher", "student1", "outsider", None]:
    cases.append((f"GetAllocationRules:{who}:pr_a", who, "GetAllocationRules",
                  QUERIES["GetAllocationRules"], {"assignmentId": pr_a, "after": None, "searchTerm": None}, None))
cases.append(("GetAllocationRules:teacher:search", "teacher", "GetAllocationRules",
              QUERIES["GetAllocationRules"], {"assignmentId": pr_a, "after": None, "searchTerm": "Student"}, None))
cases.append(("GetAllocationRules:teacher:search_nomatch", "teacher", "GetAllocationRules",
              QUERIES["GetAllocationRules"], {"assignmentId": pr_a, "after": None, "searchTerm": "Zzzzz"}, None))
cases.append(("GetAllocationRules:teacher:normal_a1", "teacher", "GetAllocationRules",
              QUERIES["GetAllocationRules"], {"assignmentId": a1, "after": None, "searchTerm": None}, None))


def relay_id(ty, lid):
    return base64.b64encode(f"{ty}-{lid}".encode()).decode()


root_aid = str(setup["root_account_id"])
teacher_uid = str(setup["teacher_id"])
pr_sub1 = str(setup["pr_sub1_id"])
pr_sub2 = str(setup["pr_sub2_id"])

# 10. GetPeerReviewAssignment
for who in ["teacher", "student1", "student2", "outsider", None]:
    cases.append((f"GetPeerReviewAssignment:{who}:pr_a", who, "GetPeerReviewAssignment",
                  QUERIES["GetPeerReviewAssignment"], {"assignmentId": pr_a, "userId": s1}, None))
cases.append(("GetPeerReviewAssignment:student1:normal_a1", "student1", "GetPeerReviewAssignment",
              QUERIES["GetPeerReviewAssignment"], {"assignmentId": a1, "userId": s1}, None))

# 11. GetReviewerSubmission
for who in ["teacher", "student1", "student2", "outsider", None]:
    cases.append((f"GetReviewerSubmission:{who}:pr_s1", who, "GetReviewerSubmission",
                  QUERIES["GetReviewerSubmission"], {"assignmentId": pr_a, "userId": s1}, None))
cases.append(("GetReviewerSubmission:student2:pr_s2", "student2", "GetReviewerSubmission",
              QUERIES["GetReviewerSubmission"], {"assignmentId": pr_a, "userId": s2}, None))

# 12. GetStudentSubmissionComments
for who in ["teacher", "student1", "student2", "outsider", None]:
    cases.append((f"GetStudentSubmissionComments:{who}:sub1", who, "GetStudentSubmissionComments",
                  QUERIES["GetStudentSubmissionComments"],
                  {"submissionId": relay_id("Submission", sub1), "submissionAttempt": 1, "cursor": None, "peerReview": False}, None))
cases.append(("GetStudentSubmissionComments:student1:peerReview", "student1", "GetStudentSubmissionComments",
              QUERIES["GetStudentSubmissionComments"],
              {"submissionId": relay_id("Submission", sub1), "submissionAttempt": 1, "cursor": None, "peerReview": True}, None))

# 13. GetGradeSummary
for who in ["teacher", "student1", "student2", "observer", "outsider", None]:
    cases.append((f"GetGradeSummary:{who}:cid", who, "GetGradeSummary",
                  QUERIES["GetGradeSummary"], {"courseID": cid, "studentId": s1}, norm_unordered_grade_summary))

# 14. NextSubmission
for who in ["teacher", "student1", "student2", "outsider", None]:
    cases.append((f"NextSubmission:{who}:sub1", who, "NextSubmission",
                  QUERIES["NextSubmission"], {"submissionID": relay_id("Submission", sub1)}, None))

# 15. GetAssignmentScheduledPost
for who in ["teacher", "student1", "outsider", None]:
    cases.append((f"GetAssignmentScheduledPost:{who}:a1", who, "GetAssignmentScheduledPost",
                  QUERIES["GetAssignmentScheduledPost"], {"assignmentId": a1}, None))
cases.append(("GetAssignmentScheduledPost:teacher:a2_none", "teacher", "GetAssignmentScheduledPost",
              QUERIES["GetAssignmentScheduledPost"], {"assignmentId": str(setup["assignment2_id"])}, None))

# 16. GetRubric
for who in ["teacher", "student1", "student2", "outsider", None]:
    cases.append((f"GetRubric:{who}:pr_sub2", who, "GetRubric",
                  QUERIES["GetRubric"],
                  {"assignmentLid": pr_a, "submissionID": pr_sub2, "courseID": pr_cid, "submissionAttempt": 1}, None))

# 17. SpeedGraderLegacy_CommentBankItems
cases.append(("CommentBankItems:teacher:all", "teacher", "SpeedGraderLegacy_CommentBankItems",
              QUERIES["SpeedGraderLegacy_CommentBankItems"],
              {"userId": teacher_uid, "query": None, "first": 10, "after": None}, None))
cases.append(("CommentBankItems:teacher:search", "teacher", "SpeedGraderLegacy_CommentBankItems",
              QUERIES["SpeedGraderLegacy_CommentBankItems"],
              {"userId": teacher_uid, "query": "thesis", "first": 10, "after": None}, None))
cases.append(("CommentBankItems:student1:self_empty", "student1", "SpeedGraderLegacy_CommentBankItems",
              QUERIES["SpeedGraderLegacy_CommentBankItems"],
              {"userId": s1, "query": None, "first": 10, "after": None}, None))
cases.append(("CommentBankItems:unauth", None, "SpeedGraderLegacy_CommentBankItems",
              QUERIES["SpeedGraderLegacy_CommentBankItems"],
              {"userId": teacher_uid, "query": None, "first": 10, "after": None}, None))

# 18. AccountGradingStatusQuery
for who in ["admin", "teacher", "outsider", None]:
    cases.append((f"AccountGradingStatusQuery:{who}:root", who, "AccountGradingStatusQuery",
                  QUERIES["AccountGradingStatusQuery"], {"accountId": root_aid}, None))

# 19. GetAssignedStudents
for who in ["teacher", "student1", "outsider", None]:
    cases.append((f"GetAssignedStudents:{who}:pr_a", who, "GetAssignedStudents",
                  QUERIES["GetAssignedStudents"], {"assignmentId": pr_a, "filter": {}}, None))
cases.append(("GetAssignedStudents:teacher:search", "teacher", "GetAssignedStudents",
              QUERIES["GetAssignedStudents"], {"assignmentId": pr_a, "filter": {"searchTerm": "One"}}, None))

same = diffs = 0
for label, who, op, q, v, nfn in cases:
    a = post_gql(rails, who, op, q, v)
    b = post_gql(rust, who, op, q, v)
    probs = compare(label, a, b, normalize_fn=nfn)
    if probs:
        diffs += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"graphql-grading parity: {same}/{same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs > 0 else 0)
