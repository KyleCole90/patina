#!/usr/bin/env python3
"""HTTP parity diff for ported GraphQL operations (POST /api/graphql).

Sends identical GraphQL requests (authorized teacher, student, refused outsider,
unauthenticated, invalid/nonexistent IDs, pagination, searchTerm, unrecognized
query document fallback, and twin-course write parity for ReorderModuleItems)
to Rails and Rust and diffs status, headers, and exact JSON bytes (including
field order, nulls, Relay IDs, cursors, and error shapes).

Usage:
  http_diff.py RAILS_URL RUST_URL SETUP_JSON
"""
import json
import sys
import urllib.error
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

HEADERS = ["content-type"]

QUERIES = {
    "GetCourseTeacherQuery": """
  query GetCourseTeacherQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        name
        settings {
          showStudentOnlyModuleId
          showTeacherOnlyModuleId
        }
      }
    }
  }
""",
    "GetCourseName": """
  query GetCourseName($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        _id
        name
      }
    }
  }
""",
    "GetCourseFolders": """
  query GetCourseFolders($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        id
        name
        foldersConnection {
          nodes {
            _id
            canUpload
            fullName
            id
            name
          }
        }
      }
    }
  }
""",
    "GetAssignmentGroupsQuery": """
  query GetAssignmentGroupsQuery($courseId: ID!) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        assignmentGroupsConnection(first: 100) {
          edges {
            cursor
            node {
              _id
              id
              name
              state
            }
          }
        }
      }
    }
  }
""",
    "GetPagesQuery": """
  query GetPagesQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        pagesConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            title
            published
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
""",
    "GetDiscussionsQuery": """
  query GetDiscussionsQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        discussionsConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            title
            published
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
""",
    "GetFilesQuery": """
  query GetFilesQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        filesConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            displayName
            contentType
            size
            published
            folder {
              _id
              name
              fullName
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
""",
    "GetQuizzesQuery": """
  query GetQuizzesQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        quizzesConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            title
            pointsPossible
            published
            quizType
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
""",
    "GetAssignmentsQuery": """
  query GetAssignmentsQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        assignmentsConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            name
            pointsPossible
            submissionTypes
            dueAt
            published
            assignmentGroup {
              _id
              name
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
""",
    "GetModulesQuery": """
  query GetModulesQuery($courseId: ID!, $cursor: String) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        modulesConnection(first: 100, after: $cursor) {
          edges {
            cursor
            node {
              id
              _id
              name
              moduleItemsTotalCount
              position
              published
              unlockAt
              requirementCount
              requireSequentialProgress
              hasActiveOverrides
              prerequisites {
                id
                name
                type
              }
              completionRequirements {
                id
                type
                minScore
                minPercentage
              }
              progression {
                id
                _id
                collapsed
              }
              moduleItemsTotalCount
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
    "GetModuleItemTitlesQuery": """
  query GetModuleItemTitlesQuery($moduleId: ID!) {
    legacyNode(_id: $moduleId, type: Module) {
      ... on Module {
        moduleItemsConnection(first: 1000) {
          edges {
            node {
              _id
              id
              title
              content {
                type: __typename
                ... on Assignment {
                  isNewQuiz
                }
              }
            }
          }
        }
      }
    }
  }
""",
    "GetCourseStudentQuery": """
  query GetCourseStudentQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        name
        submissionStatistics {
          missingSubmissionsCount
          submissionsDueThisWeekCount
        }
        settings {
          showStudentOnlyModuleId
        }
      }
    }
  }
""",
    "GetPreferredLanguage": """
  query GetPreferredLanguage($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        id
        _id
        participant {
          id
          preferredLanguage
          __typename
        }
        __typename
      }
      __typename
    }
    __type(name: "PreferredLanguageType") {
      name
      enumValues {
        name
        description
        __typename
      }
      __typename
    }
  }
""",
    "GradebookSectionsQuery": """
  query GradebookSectionsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      sectionsConnection(first: 100, after: $cursor) {
        nodes {
          id: _id
          name
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
""",
    "GradebookAssignmentGroupsQuery": """
  query GradebookAssignmentGroupsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      assignmentGroupsConnection(after: $cursor, first: 100) {
        nodes {
          id: _id
          name
          groupWeight
          rules {
            dropHighest
            dropLowest
          }
          sisId
          state
          position
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
""",
    "Selective_Release_GetStudentsQuery": """
  query Selective_Release_GetStudentsQuery($courseId: ID!, $cursor: String) {
    __typename
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        id
        name
        enrollmentsConnection(
          filter: {types: StudentEnrollment, states: [invited, active]}
          first: 100
          after: $cursor
        ) {
          edges {
            cursor
            node {
              user {
                id: _id
                name
                sisId
              }
            }
          }
        }
      }
    }
  }
""",
    "GetGroupQuery": """
  query GetGroupQuery($groupId: ID!) {
    legacyNode(_id: $groupId, type: Group) {
      ...EditV2Group
      __typename
    }
  }
  fragment EditV2Group on Group {
    _id
    id
    name
    __typename
  }
""",
    "GetModuleItemsQuery": """
  query GetModuleItemsQuery($moduleId: ID!, $cursor: String, $first: Int) {
    legacyNode(_id: $moduleId, type: Module) {
      ... on Module {
        moduleItemsConnection(first: $first, after: $cursor) {
          edges {
            cursor
            node {
              _id
              id
              url
              moduleItemUrl
              title
              published
              indent
              newTab
              position
              masterCourseRestrictions {
                content
                points
                availabilityDates
                settings
                dueDates
                all
              }
              content {
                ... on Assignment {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  graded
                  dueAt(applyOverrides: false)
                  lockAt(applyOverrides: false)
                  unlockAt(applyOverrides: false)
                  isNewQuiz
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  assignmentOverrides(first: 100) {
                    edges {
                      cursor
                      node {
                        _id
                        dueAt
                        lockAt
                        unlockAt
                        set {
                          ... on AdhocStudents {
                            students {
                              id
                            }
                          }
                          ... on Course {
                            courseId: id
                          }
                          ... on Group {
                            groupId: id
                          }
                          ... on Section {
                            sectionId: id
                          }
                        }
                      }
                    }
                  }
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on Discussion {
                  _id
                  id
                  title
                  type: __typename
                  lockAt
                  todoDate
                  discussionType
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                  replyToEntryRequiredCount
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                  checkpoints {
                    dueAt(applyOverrides: true)
                    name
                    tag
                    assignedToDates {
                      id
                      dueAt
                      unlockAt
                      lockAt
                      title
                      base
                      set {
                        id
                        type
                      }
                    }
                  }
                  assignment {
                    _id
                    dueAt(applyOverrides: false)
                    assignmentOverrides(first: 100) {
                      edges {
                        cursor
                        node {
                          _id
                          dueAt
                          lockAt
                          unlockAt
                          set {
                            ... on AdhocStudents {
                              students {
                                id
                              }
                            }
                            ... on Course {
                              courseId: id
                            }
                            ... on Group {
                              groupId: id
                            }
                            ... on Section {
                              sectionId: id
                            }
                          }
                        }
                      }
                    }
                  }
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
                }
                ... on File {
                  _id
                  id
                  title: displayName
                  type: __typename
                  contentType
                  size
                  thumbnailUrl
                  url
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  fileState
                  locked
                  lockAt
                  unlockAt
                  graded
                }
                ... on Page {
                  _id
                  id
                  title
                  canUnpublish
                  type: __typename
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                }
                ... on Quiz {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on ExternalUrl {
                  title
                  type: __typename
                  canUnpublish
                  newTab
                  graded
                }
                ... on ModuleExternalTool {
                  title
                  type: __typename
                  canUnpublish
                  graded
                }
                ... on ExternalTool {
                  type: __typename
                  canUnpublish
                  graded
                }
                ... on SubHeader {
                  title
                  type: __typename
                }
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
    "GetCourseQuery": """
  query GetCourseQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ...EditV2Course
      __typename
    }
  }
  fragment EditV2Course on Course {
    _id
    id
    name
    groupSets {
      ...EditV2GroupSet
      __typename
    }
    assignmentGroupsConnection {
      nodes {
        ...EditV2AssignmentGroup
        __typename
      }
      __typename
    }
    assignmentGroups {
      ...EditV2AssignmentGroup
      __typename
    }
    usersConnection(filter: {enrollmentTypes: StudentEnrollment, enrollmentStates: active}) {
      nodes {
        _id
        name
        __typename
      }
      __typename
    }
    groupSetsConnection {
      nodes {
        ...EditV2GroupSet
        __typename
      }
      __typename
    }
    sectionsConnection {
      nodes {
        _id
        name
        __typename
      }
      __typename
    }
    __typename
  }
  fragment EditV2AssignmentGroup on AssignmentGroup {
    _id
    id
    name
    __typename
  }
  fragment EditV2GroupSet on GroupSet {
    _id
    id
    name
    groups {
      ...EditV2Group
      __typename
    }
    __typename
  }
  fragment EditV2Group on Group {
    _id
    id
    name
    __typename
  }
""",
    "GetStudentEntriesDiscussionQuery": """
  query GetStudentEntriesDiscussionQuery(
    $discussionID: ID!
    $perPage: Int!
    $discussionPageAmount: Int!
    $userSearchId: String
    $cursor: String
  ) {
    legacyNode(_id: $discussionID, type: Discussion) {
      ... on Discussion {
        discussionEntriesConnection(userSearchId: $userSearchId, first: $perPage, after: $cursor) {
          nodes {
            _id
            rootEntryId
            rootEntryPageNumber(perPage: $discussionPageAmount)
          }
          pageInfo {
            endCursor
            hasNextPage
            hasPreviousPage
            startCursor
          }
        }
      }
    }
  }
""",
    "GetModuleItemsStudentQuery": """
  query GetModuleItemsStudentQuery($moduleId: ID!, $cursor: String, $first: Int) {
    legacyNode(_id: $moduleId, type: Module) {
      ... on Module {
        moduleItemsConnection(first: $first, after: $cursor) {
          edges {
            cursor
            node {
              _id
              id
              url
              title
              published
              newTab
              indent
              position
              masteryPaths {
                locked
                chooseUrl
                awaitingChoice
                stillProcessing
                assignmentSetCount
              }
              content {
                ... on Assignment {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  isNewQuiz
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on Discussion {
                  _id
                  id
                  title
                  type: __typename
                  lockAt
                  todoDate
                  discussionType
                  graded
                  replyToEntryRequiredCount
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                  checkpoints {
                    dueAt(applyOverrides: true)
                    name
                    tag
                  }
                }
                ... on File {
                  _id
                  id
                  title: displayName
                  type: __typename
                  contentType
                  size
                  thumbnailUrl
                  url
                }
                ... on Page {
                  _id
                  id
                  title
                  type: __typename
                }
                ... on Quiz {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on ExternalUrl {
                  title
                  type: __typename
                  url
                  newTab
                }
                ... on ModuleExternalTool {
                  title
                  type: __typename
                  url
                }
                ... on ExternalTool {
                  type: __typename
                  url
                }
                ... on SubHeader {
                  title
                  type: __typename
                }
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
    "GradebookEnrollmentsQuery": """
  query GradebookEnrollmentsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      enrollmentsConnection(
        first: 100
        after: $cursor
        filter: {
          states: [active, invited, completed]
          types: [StudentEnrollment, StudentViewEnrollment]
        }
      ) {
        nodes {
          user {
            id: _id
            name
            sortableName
          }
          courseSectionId
          state
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
""",
    "GetDiscussionTopicEntryCount": """
  query GetDiscussionTopicEntryCount($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        _id
        entryCounts {
          repliesCount
          __typename
        }
        __typename
      }
      __typename
    }
  }
""",
    "GetCourseUserQuery": """
  query GetCourseUserQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        ...DiscussionPostCourse
        __typename
      }
      __typename
    }
  }
  fragment DiscussionPostCourse on Course {
    _id
    id
    name
    usersConnection {
      nodes {
        _id
        id
        name
        __typename
      }
      __typename
    }
    __typename
  }
""",
    "SpeedGraderLegacy_CommentBankItemsCount": """
  query SpeedGraderLegacy_CommentBankItemsCount($userId: ID!) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        commentBankItemsConnection {
          pageInfo {
            totalCount
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
""",
    "SpeedGrader_LtiAssetProcessorsQuery": """
  query SpeedGrader_LtiAssetProcessorsQuery($assignmentId: ID!) {
    assignment(id: $assignmentId) {
      ltiAssetProcessorsConnection {
        nodes { ...LtiAssetProcessorFragment }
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
""",
    "SpeedGrader_LtiAssetReportsQuery": """
  query SpeedGrader_LtiAssetReportsQuery($assignmentId: ID!, $studentUserId: ID, $studentAnonymousId: ID) {
    submission(assignmentId: $assignmentId, userId: $studentUserId, anonymousId: $studentAnonymousId) {
      ltiAssetReportsConnection(first: 100) {
        nodes {
          ...LtiAssetReportCommonFields
        }
        pageInfo {
          hasNextPage
        }
      }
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
""",
    "GetModulesStudentQuery": """
  query GetModulesStudentQuery($courseId: ID!, $cursor: String) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        modulesConnection(first: 100, after: $cursor) {
          edges {
            cursor
            node {
              id
              _id
              name
              position
              published
              unlockAt
              requirementCount
              requireSequentialProgress
              prerequisites {
                id
                name
                type
              }
              completionRequirements {
                id
                type
                minScore
                minPercentage
              }
              progression {
                id
                _id
                workflowState
                collapsed
                completedAt
                completed
                locked
                unlocked
                started
                currentPosition
                requirementsMet {
                  id
                  minPercentage
                  minScore
                  score
                  type
                }
                incompleteRequirements {
                  id
                  minPercentage
                  minScore
                  score
                  type
                }
              }
              submissionStatistics {
                latestDueAt
                missingAssignmentCount
              }
              moduleItemsTotalCount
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
    "ReorderModuleItems": """
  mutation ReorderModuleItems($input: ReorderModuleItemsInput!) {
    reorderModuleItems(input: $input) {
      module {
        id
        name
        moduleItems {
          id
          title
          position
        }
      }
      oldModule {
        id
        name
        moduleItems {
          id
          title
          position
        }
      }
      errors {
        attribute
        message
      }
    }
  }
""",
}

PSEUDONYMS = {
    "teacher": setup["teacher_pseudonym_id"],
    "student": setup["student_pseudonym_id"],
    "outsider": setup["outsider_pseudonym_id"],
    None: None,
}


def post_gql(base, who, op_name, query, variables, extra_headers=None):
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
    if extra_headers:
        h.update(extra_headers)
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


def norm_500(raw_bytes):
    try:
        d = json.loads(raw_bytes)
        if isinstance(d, dict) and "error_report_id" in d:
            d["error_report_id"] = "<ERR_ID>"
            return json.dumps(d, sort_keys=False).encode()
    except ValueError:
        pass
    return raw_bytes


def compare(label, a, b, normalize_fn=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ba, bb = a[2], b[2]
    if a[0] >= 500 and b[0] >= 500:
        ba, bb = norm_500(ba), norm_500(bb)
    if normalize_fn:
        ba, bb = normalize_fn(ba), normalize_fn(bb)
    if ba != bb:
        try:
            ja, jb = json.loads(ba), json.loads(bb)
        except ValueError:
            ja, jb = ba, bb
        if ja != jb:
            problems.append(f"body differs:\n    rails: {ba[:400]!r}\n    rust:  {bb[:400]!r}")
        else:
            problems.append(f"body bytes differ (key order/escaping):\n    rails: {ba[:400]!r}\n    rust:  {bb[:400]!r}")
    return problems


cid = str(setup["course_id"])
unpub_cid = str(setup["unpub_course_id"])
m1 = str(setup["module1_id"])
m2 = str(setup["module2_id"])
d1 = str(setup["discussion1_id"])

read_cases = []

# Course-level queries: teacher, student, outsider (must be refused/null!), unpub course, missing course, unauthenticated
for op in [
    "GetCourseTeacherQuery",
    "GetCourseName",
    "GetCourseFolders",
    "GetAssignmentGroupsQuery",
    "GetCourseStudentQuery",
    "GradebookSectionsQuery",
    "GradebookAssignmentGroupsQuery",
    "Selective_Release_GetStudentsQuery",
    "GetCourseQuery",
    "GradebookEnrollmentsQuery",
    "GetCourseUserQuery",
]:
    for who in ["teacher", "student", "outsider", None]:
        read_cases.append((f"{op}:{who}:course", who, op, QUERIES[op], {"courseId": cid}))
    read_cases.append((f"{op}:student:unpub", "student", op, QUERIES[op], {"courseId": unpub_cid}))
    read_cases.append((f"{op}:teacher:missing", "teacher", op, QUERIES[op], {"courseId": "999999"}))

# Searchable + paginated course item queries
for op, term in [
    ("GetPagesQuery", "Welcome"),
    ("GetDiscussionsQuery", "General"),
    ("GetFilesQuery", "syllabus"),
    ("GetQuizzesQuery", "Quiz"),
    ("GetAssignmentsQuery", "Essay"),
]:
    for who in ["teacher", "student", "outsider", None]:
        read_cases.append((f"{op}:{who}:all", who, op, QUERIES[op], {"courseId": cid, "searchTerm": None, "after": None}))
    read_cases.append((f"{op}:teacher:search", "teacher", op, QUERIES[op], {"courseId": cid, "searchTerm": term, "after": None}))
    read_cases.append((f"{op}:teacher:after1", "teacher", op, QUERIES[op], {"courseId": cid, "searchTerm": None, "after": "MQ"}))
    read_cases.append((f"{op}:student:unpub", "student", op, QUERIES[op], {"courseId": unpub_cid, "searchTerm": None, "after": None}))

# GetModulesQuery
for who in ["teacher", "outsider", None]:
    read_cases.append((f"GetModulesQuery:{who}", who, "GetModulesQuery", QUERIES["GetModulesQuery"], {"courseId": cid, "cursor": None}))
read_cases.append(("GetModulesQuery:teacher:after1", "teacher", "GetModulesQuery", QUERIES["GetModulesQuery"], {"courseId": cid, "cursor": "MQ"}))
read_cases.append(("GetModulesQuery:student:unpub", "student", "GetModulesQuery", QUERIES["GetModulesQuery"], {"courseId": unpub_cid, "cursor": None}))

# GetModuleItemTitlesQuery
for who in ["teacher", "outsider", None]:
    read_cases.append((f"GetModuleItemTitlesQuery:{who}:m1", who, "GetModuleItemTitlesQuery", QUERIES["GetModuleItemTitlesQuery"], {"moduleId": m1}))
read_cases.append(("GetModuleItemTitlesQuery:teacher:m2", "teacher", "GetModuleItemTitlesQuery", QUERIES["GetModuleItemTitlesQuery"], {"moduleId": m2}))
read_cases.append(("GetModuleItemTitlesQuery:teacher:missing", "teacher", "GetModuleItemTitlesQuery", QUERIES["GetModuleItemTitlesQuery"], {"moduleId": "999999"}))

# GetPreferredLanguage
for who in ["teacher", "outsider", None]:
    read_cases.append((f"GetPreferredLanguage:{who}:d1", who, "GetPreferredLanguage", QUERIES["GetPreferredLanguage"], {"discussionTopicId": d1}))

# GetGroupQuery
grp = str(setup["group_id"])
for who in ["teacher", "student", "outsider", None]:
    read_cases.append((f"GetGroupQuery:{who}:grp", who, "GetGroupQuery", QUERIES["GetGroupQuery"], {"groupId": grp}))
read_cases.append(("GetGroupQuery:teacher:missing", "teacher", "GetGroupQuery", QUERIES["GetGroupQuery"], {"groupId": "999999"}))

# GetModuleItemsQuery
for who in ["teacher", "outsider", None]:
    read_cases.append((f"GetModuleItemsQuery:{who}:m1", who, "GetModuleItemsQuery", QUERIES["GetModuleItemsQuery"], {"moduleId": m1, "cursor": None, "first": 50}))
read_cases.append(("GetModuleItemsQuery:teacher:m1_after1", "teacher", "GetModuleItemsQuery", QUERIES["GetModuleItemsQuery"], {"moduleId": m1, "cursor": "MQ", "first": 2}))
read_cases.append(("GetModuleItemsQuery:teacher:m2", "teacher", "GetModuleItemsQuery", QUERIES["GetModuleItemsQuery"], {"moduleId": m2, "cursor": None, "first": 50}))
read_cases.append(("GetModuleItemsQuery:teacher:missing", "teacher", "GetModuleItemsQuery", QUERIES["GetModuleItemsQuery"], {"moduleId": "999999", "cursor": None, "first": 50}))

# GetModuleItemsStudentQuery
for who in ["student", "outsider", None]:
    read_cases.append((f"GetModuleItemsStudentQuery:{who}:m1", who, "GetModuleItemsStudentQuery", QUERIES["GetModuleItemsStudentQuery"], {"moduleId": m1, "cursor": None, "first": 50}))
read_cases.append(("GetModuleItemsStudentQuery:student:m1_after1", "student", "GetModuleItemsStudentQuery", QUERIES["GetModuleItemsStudentQuery"], {"moduleId": m1, "cursor": "MQ", "first": 2}))
read_cases.append(("GetModuleItemsStudentQuery:student:unpub_m2", "student", "GetModuleItemsStudentQuery", QUERIES["GetModuleItemsStudentQuery"], {"moduleId": m2, "cursor": None, "first": 50}))

# GetStudentEntriesDiscussionQuery
sid = str(setup["student_id"])
for who in ["teacher", "student", "outsider", None]:
    read_cases.append((f"GetStudentEntriesDiscussionQuery:{who}:d1", who, "GetStudentEntriesDiscussionQuery", QUERIES["GetStudentEntriesDiscussionQuery"], {"discussionID": d1, "perPage": 20, "discussionPageAmount": 10, "userSearchId": sid, "cursor": None}))
read_cases.append(("GetStudentEntriesDiscussionQuery:teacher:all", "teacher", "GetStudentEntriesDiscussionQuery", QUERIES["GetStudentEntriesDiscussionQuery"], {"discussionID": d1, "perPage": 2, "discussionPageAmount": 1, "userSearchId": None, "cursor": None}))

# GetDiscussionTopicEntryCount
for who in ["teacher", "student", "outsider", None]:
    read_cases.append((f"GetDiscussionTopicEntryCount:{who}:d1", who, "GetDiscussionTopicEntryCount", QUERIES["GetDiscussionTopicEntryCount"], {"discussionTopicId": d1}))

# SpeedGraderLegacy_CommentBankItemsCount
tid = str(setup["teacher_id"])
read_cases.append(("CommentBankCount:teacher:self", "teacher", "SpeedGraderLegacy_CommentBankItemsCount", QUERIES["SpeedGraderLegacy_CommentBankItemsCount"], {"userId": tid}))
read_cases.append(("CommentBankCount:student:other", "student", "SpeedGraderLegacy_CommentBankItemsCount", QUERIES["SpeedGraderLegacy_CommentBankItemsCount"], {"userId": tid}))
read_cases.append(("CommentBankCount:unauth", None, "SpeedGraderLegacy_CommentBankItemsCount", QUERIES["SpeedGraderLegacy_CommentBankItemsCount"], {"userId": tid}))

# SpeedGrader_LtiAssetProcessorsQuery & Reports
a1_id = str(setup["assignment1_id"])
for who in ["teacher", "student", "outsider", None]:
    read_cases.append((f"LtiAssetProcessors:{who}", who, "SpeedGrader_LtiAssetProcessorsQuery", QUERIES["SpeedGrader_LtiAssetProcessorsQuery"], {"assignmentId": a1_id}))
    read_cases.append((f"LtiAssetReports:{who}", who, "SpeedGrader_LtiAssetReportsQuery", QUERIES["SpeedGrader_LtiAssetReportsQuery"], {"assignmentId": a1_id, "studentUserId": sid, "studentAnonymousId": None}))

# GetModulesStudentQuery
for who in ["student", "teacher", "outsider", None]:
    read_cases.append((f"GetModulesStudentQuery:{who}", who, "GetModulesStudentQuery", QUERIES["GetModulesStudentQuery"], {"courseId": cid, "cursor": None}))
read_cases.append(("GetModulesStudentQuery:student:unpub", "student", "GetModulesStudentQuery", QUERIES["GetModulesStudentQuery"], {"courseId": unpub_cid, "cursor": None}))

# Safety check: unrecognized query text for a ported operation MUST fall back and still match Rails!
read_cases.append((
    "GetCourseName:unrecognized_doc_fallback",
    "teacher",
    "GetCourseName",
    "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { _id name state } } }",
    {"courseId": cid},
))

# New Quizzes (quiz_lti via content_tags + context_external_tools) parity
nq_cid = str(setup["nq_course_id"])
nq_mid = str(setup["nq_module_id"])
read_cases.append(("GetQuizzesQuery:teacher:nq_fallback", "teacher", "GetQuizzesQuery", QUERIES["GetQuizzesQuery"], {"courseId": nq_cid, "searchTerm": None, "after": None}))
read_cases.append(("GetModuleItemsQuery:teacher:nq_item", "teacher", "GetModuleItemsQuery", QUERIES["GetModuleItemsQuery"], {"moduleId": nq_mid, "cursor": None, "first": 50}))
read_cases.append(("GetModuleItemTitlesQuery:teacher:nq_item", "teacher", "GetModuleItemTitlesQuery", QUERIES["GetModuleItemTitlesQuery"], {"moduleId": nq_mid}))

same = diffs = 0
for label, who, op, q, v in read_cases:
    a = post_gql(rails, who, op, q, v)
    b = post_gql(rust, who, op, q, v)
    probs = compare(label, a, b)
    if probs:
        diffs += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        same += 1

# Write parity: ReorderModuleItems on twin courses + refused student/outsider
wr = setup["write_rails"]
wu = setup["write_rust"]


def norm_write(raw_bytes):
    d = json.loads(raw_bytes)
    rm = (d.get("data") or {}).get("reorderModuleItems")
    if isinstance(rm, dict):
        for k in ("module", "oldModule"):
            m = rm.get(k)
            if isinstance(m, dict):
                m["id"] = "<MOD_ID>"
                for it in m.get("moduleItems") or []:
                    it["id"] = "<ITEM_ID>"
    return json.dumps(d, sort_keys=False).encode()


write_cases = [
    # Unauthorized student must be refused ("not found")
    ("ReorderModuleItems:student_refused", "student",
     {"input": {"courseId": str(wr["course_id"]), "moduleId": str(wr["mod_a"]), "itemIds": [str(wr["items"][2])], "targetPosition": 1}},
     {"input": {"courseId": str(wu["course_id"]), "moduleId": str(wu["mod_a"]), "itemIds": [str(wu["items"][2])], "targetPosition": 1}}),
    # Reorder within same module: move item 3 to position 1
    ("ReorderModuleItems:same_module", "teacher",
     {"input": {"courseId": str(wr["course_id"]), "moduleId": str(wr["mod_a"]), "itemIds": [str(wr["items"][2])], "targetPosition": 1}},
     {"input": {"courseId": str(wu["course_id"]), "moduleId": str(wu["mod_a"]), "itemIds": [str(wu["items"][2])], "targetPosition": 1}}),
    # Move item from mod_a to mod_b
    ("ReorderModuleItems:cross_module", "teacher",
     {"input": {"courseId": str(wr["course_id"]), "moduleId": str(wr["mod_b"]), "oldModuleId": str(wr["mod_a"]), "itemIds": [str(wr["items"][0])], "targetPosition": 1}},
     {"input": {"courseId": str(wu["course_id"]), "moduleId": str(wu["mod_b"]), "oldModuleId": str(wu["mod_a"]), "itemIds": [str(wu["items"][0])], "targetPosition": 1}}),
    # Validation error: nonexistent item id
    ("ReorderModuleItems:missing_item", "teacher",
     {"input": {"courseId": str(wr["course_id"]), "moduleId": str(wr["mod_a"]), "itemIds": ["999999"], "targetPosition": 1}},
     {"input": {"courseId": str(wu["course_id"]), "moduleId": str(wu["mod_a"]), "itemIds": ["999999"], "targetPosition": 1}}),
]

w_same = w_diffs = 0
for label, who, vr, vu in write_cases:
    a = post_gql(rails, who, "ReorderModuleItems", QUERIES["ReorderModuleItems"], vr)
    b = post_gql(rust, who, "ReorderModuleItems", QUERIES["ReorderModuleItems"], vu)
    probs = compare(label, a, b, normalize_fn=norm_write)
    if probs:
        w_diffs += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        w_same += 1

print(f"reads: {same} same, {diffs} differ | writes: {w_same} same, {w_diffs} differ | total: {same + w_same}/{same + diffs + w_same + w_diffs}")
sys.exit(1 if (diffs + w_diffs) > 0 else 0)
