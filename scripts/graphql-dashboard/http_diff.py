#!/usr/bin/env python3
"""HTTP parity diff for Wave 5 graphql-dashboard operations (POST /api/graphql).

Usage:
  http_diff.py RAILS_URL RUST_URL SETUP_JSON [--only op1,op2,...]
"""
import json
import sys
import urllib.error
import urllib.request

rails, rust, setup_path = sys.argv[1], sys.argv[2], sys.argv[3]
only_ops = None
if len(sys.argv) >= 6 and sys.argv[4] == "--only":
    only_ops = set(sys.argv[5].split(","))

setup = json.load(open(setup_path))
HEADERS = ["content-type"]

QUERIES = {
    "GetDashboardNotifications": """
  query GetDashboardNotifications {
    accountNotifications {
      id
      _id
      subject
      message
      startAt
      endAt
      accountName
      siteAdmin
      notificationType
    }
    enrollmentInvitations {
      id
      uuid
      course {
        id
        name
      }
      role {
        name
      }
      roleLabel
    }
  }
""",
    "GetUserCourseWork": """
  query GetUserCourseWork($userId: ID!, $first: Int, $after: String, $last: Int, $before: String, $courseFilter: String, $startDate: ISO8601DateTime, $endDate: ISO8601DateTime, $includeOverdue: Boolean, $includeNoDueDate: Boolean, $onlySubmitted: Boolean, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        courseWorkSubmissionsConnection(
          first: $first
          after: $after
          last: $last
          before: $before
          courseFilter: $courseFilter
          startDate: $startDate
          endDate: $endDate
          includeOverdue: $includeOverdue
          includeNoDueDate: $includeNoDueDate
          onlySubmitted: $onlySubmitted
          observedUserId: $observedUserId
        ) {
          nodes {
            _id
            cachedDueDate
            submittedAt
            late
            missing
            excused
            state
            assignment {
              _id
              name
              dueAt
              pointsPossible
              htmlUrl
              submissionTypes
              state
              published
              quiz {
                _id
                title
              }
              discussion {
                _id
                title
              }
              course {
                _id
                name
              }
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
            totalCount
          }
        }
      }
    }
  }
""",
    "GetUserCourses": """
  query GetUserCourses($userID: ID!, $horizonCourses: Boolean) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        email
        favoriteGroupsConnection {
          nodes {
            ...InboxGroup
            __typename
          }
          __typename
        }
        favoriteCoursesConnection {
          nodes {
            ...InboxCourse
            __typename
          }
          __typename
        }
        enrollments(horizonCourses: $horizonCourses) {
          ...InboxEnrollment
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxEnrollment on Enrollment {
    type
    course {
      ...InboxCourse
      __typename
    }
    concluded
    __typename
  }
  fragment InboxCourse on Course {
    _id
    courseNickname
    contextName: name
    assetString
    __typename
  }
  fragment InboxGroup on Group {
    _id
    contextName: name
    assetString
    canMessage
    __typename
  }
""",
    "GetUserAnnouncements": """
  query GetUserAnnouncements($userId: ID!, $first: Int!, $after: String, $readState: String, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        discussionParticipantsConnection(first: $first, after: $after, filter: { isAnnouncement: true, readState: $readState }, observedUserId: $observedUserId) {
          nodes {
            id
            read
            discussionTopic {
              _id
              title
              message
              createdAt
              contextName
              contextId
              isAnnouncement
              author {
                _id
                name
                avatarUrl
              }
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            startCursor
            endCursor
            totalCount
          }
        }
      }
    }
  }
""",
    "GetCourseInstructorsPaginated": """
  query GetCourseInstructorsPaginated($courseIds: [ID!]!, $first: Int, $after: String, $observedUserId: ID, $enrollmentTypes: [String!]) {
    courseInstructorsConnection(courseIds: $courseIds, first: $first, after: $after, observedUserId: $observedUserId, enrollmentTypes: $enrollmentTypes) {
      nodes {
        user {
          _id
          name
          sortableName
          shortName
          avatarUrl
          email
        }
        enrollments {
          course {
            _id
            name
            courseCode
          }
          type
          role {
            _id
            name
          }
          enrollmentState
        }
      }
      pageInfo {
        hasNextPage
        hasPreviousPage
        startCursor
        endCursor
        totalCount
      }
    }
  }
""",
    "GetUserCourseStatistics": """
  query GetUserCourseStatistics($userId: ID!, $startDate: ISO8601DateTime!, $endDate: ISO8601DateTime!, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        enrollments(currentOnly: true) {
          course {
            _id
            name
            submissionStatistics(observedUserId: $observedUserId) {
              submissionsDueCount(startDate: $startDate, endDate: $endDate)
              missingSubmissionsCount
              submissionsSubmittedCount
            }
          }
        }
      }
    }
  }
""",
    "UpdateWidgetDashboardConfig": """
  mutation UpdateWidgetDashboardConfig($widgetId: String!, $filters: JSON) {
    updateWidgetDashboardConfig(input: {widgetId: $widgetId, filters: $filters}) {
      widgetId
      filters
      errors {
        message
      }
    }
  }
""",
}

PSEUDONYMS = {
    "student": setup["student_pseudonym_id"],
    "teacher1": setup["teacher1_pseudonym_id"],
    "observer": setup["observer_pseudonym_id"],
    "outsider": setup["outsider_pseudonym_id"],
    "w_rails": setup["w_rails_pseudonym_id"],
    "w_rust": setup["w_rust_pseudonym_id"],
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


def norm_enrollments_order(raw_bytes):
    """Rails UserCourseEnrollmentLoader has no ORDER BY when order_by/sort are empty."""
    d = json.loads(raw_bytes)
    ln = (d.get("data") or {}).get("legacyNode")
    if isinstance(ln, dict) and isinstance(ln.get("enrollments"), list):
        ln["enrollments"] = sorted(
            ln["enrollments"],
            key=lambda e: (
                (e.get("course") or {}).get("_id") or "",
                e.get("type") or "",
                str(e.get("concluded")),
            ),
        )
    return json.dumps(d, sort_keys=False).encode()


def compare(label, a, b, normalize_fn=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ba, bb = a[2], b[2]
    if normalize_fn:
        ba, bb = normalize_fn(ba), normalize_fn(bb)
    if ba != bb:
        try:
            ja, jb = json.loads(ba), json.loads(bb)
        except ValueError:
            ja, jb = ba, bb
        if ja != jb:
            problems.append(f"body differs:\n    rails: {ba[:600]!r}\n    rust:  {bb[:600]!r}")
        else:
            problems.append(f"body bytes differ (key order/escaping):\n    rails: {ba[:600]!r}\n    rust:  {bb[:600]!r}")
    return problems


sid = str(setup["student_id"])
tid = str(setup["teacher1_id"])
oid = str(setup["observer_id"])
outid = str(setup["outsider_id"])
c1 = str(setup["c1_id"])
c2 = str(setup["c2_id"])
start_d = setup["start_date"]
end_d = setup["end_date"]

read_cases = []

# 1. GetDashboardNotifications
for who in ["student", "teacher1", "observer", "outsider", None]:
    read_cases.append((f"GetDashboardNotifications:{who}", who, "GetDashboardNotifications", QUERIES["GetDashboardNotifications"], {}, None))
read_cases.append((
    "GetDashboardNotifications:unrecognized_doc",
    "student",
    "GetDashboardNotifications",
    "query GetDashboardNotifications { accountNotifications { id } }",
    {},
    None,
))

# 2. GetUserCourseWork
for who, uid in [("student", sid), ("outsider", outid), (None, sid)]:
    read_cases.append((
        f"GetUserCourseWork:{who}:default",
        who,
        "GetUserCourseWork",
        QUERIES["GetUserCourseWork"],
        {"userId": uid, "first": 4, "startDate": start_d, "endDate": end_d, "includeNoDueDate": True},
        None,
    ))
read_cases.append((
    "GetUserCourseWork:student:missing",
    "student",
    "GetUserCourseWork",
    QUERIES["GetUserCourseWork"],
    {"userId": sid, "first": 4, "includeOverdue": True},
    None,
))
read_cases.append((
    "GetUserCourseWork:student:submitted",
    "student",
    "GetUserCourseWork",
    QUERIES["GetUserCourseWork"],
    {"userId": sid, "first": 4, "onlySubmitted": True},
    None,
))
read_cases.append((
    "GetUserCourseWork:student:course_filter_and_page2",
    "student",
    "GetUserCourseWork",
    QUERIES["GetUserCourseWork"],
    {"userId": sid, "first": 2, "after": "Mg==", "courseFilter": c1, "startDate": start_d, "endDate": end_d, "includeNoDueDate": True},
    None,
))
read_cases.append((
    "GetUserCourseWork:observer",
    "observer",
    "GetUserCourseWork",
    QUERIES["GetUserCourseWork"],
    {"userId": oid, "first": 10, "startDate": start_d, "endDate": end_d, "includeNoDueDate": True, "observedUserId": sid},
    None,
))
read_cases.append((
    "GetUserCourseWork:student_asking_other_user",
    "student",
    "GetUserCourseWork",
    QUERIES["GetUserCourseWork"],
    {"userId": tid, "first": 4},
    None,
))

# 3. GetUserCourses
for who, uid in [("student", sid), ("teacher1", tid), ("outsider", outid), (None, sid)]:
    read_cases.append((
        f"GetUserCourses:{who}:default",
        who,
        "GetUserCourses",
        QUERIES["GetUserCourses"],
        {"userID": uid, "horizonCourses": False},
        norm_enrollments_order,
    ))
read_cases.append((
    "GetUserCourses:student:horizon_null",
    "student",
    "GetUserCourses",
    QUERIES["GetUserCourses"],
    {"userID": sid, "horizonCourses": None},
    norm_enrollments_order,
))

# 4. GetUserAnnouncements
for state in ["all", "unread", "read"]:
    read_cases.append((
        f"GetUserAnnouncements:student:{state}",
        "student",
        "GetUserAnnouncements",
        QUERIES["GetUserAnnouncements"],
        {"userId": sid, "first": 3, "readState": state},
        None,
    ))
read_cases.append((
    "GetUserAnnouncements:student:page2",
    "student",
    "GetUserAnnouncements",
    QUERIES["GetUserAnnouncements"],
    {"userId": sid, "first": 1, "after": "MQ==", "readState": "all"},
    None,
))
read_cases.append((
    "GetUserAnnouncements:observer",
    "observer",
    "GetUserAnnouncements",
    QUERIES["GetUserAnnouncements"],
    {"userId": oid, "first": 3, "readState": "all", "observedUserId": sid},
    None,
))
for who, uid in [("outsider", outid), (None, sid)]:
    read_cases.append((
        f"GetUserAnnouncements:{who}",
        who,
        "GetUserAnnouncements",
        QUERIES["GetUserAnnouncements"],
        {"userId": uid, "first": 3, "readState": "all"},
        None,
    ))

# 5. GetCourseInstructorsPaginated
for who in ["student", "outsider", None]:
    read_cases.append((
        f"GetCourseInstructorsPaginated:{who}:all",
        who,
        "GetCourseInstructorsPaginated",
        QUERIES["GetCourseInstructorsPaginated"],
        {"courseIds": [c1, c2], "first": 5},
        None,
    ))
read_cases.append((
    "GetCourseInstructorsPaginated:student:page2",
    "student",
    "GetCourseInstructorsPaginated",
    QUERIES["GetCourseInstructorsPaginated"],
    {"courseIds": [c1, c2], "first": 2, "after": "Mg"},
    None,
))
read_cases.append((
    "GetCourseInstructorsPaginated:student:ta_only",
    "student",
    "GetCourseInstructorsPaginated",
    QUERIES["GetCourseInstructorsPaginated"],
    {"courseIds": [c1, c2], "first": 5, "enrollmentTypes": ["TaEnrollment"]},
    None,
))
read_cases.append((
    "GetCourseInstructorsPaginated:observer",
    "observer",
    "GetCourseInstructorsPaginated",
    QUERIES["GetCourseInstructorsPaginated"],
    {"courseIds": [c1, c2], "first": 5, "observedUserId": sid},
    None,
))

# 6. GetUserCourseStatistics
for who, uid in [("student", sid), ("outsider", outid), (None, sid)]:
    read_cases.append((
        f"GetUserCourseStatistics:{who}",
        who,
        "GetUserCourseStatistics",
        QUERIES["GetUserCourseStatistics"],
        {"userId": uid, "startDate": start_d, "endDate": end_d},
        norm_enrollments_order,
    ))
read_cases.append((
    "GetUserCourseStatistics:observer",
    "observer",
    "GetUserCourseStatistics",
    QUERIES["GetUserCourseStatistics"],
    {"userId": oid, "startDate": start_d, "endDate": end_d, "observedUserId": sid},
    norm_enrollments_order,
))
read_cases.append((
    "GetUserCourseStatistics:observer_implicit_single",
    "observer",
    "GetUserCourseStatistics",
    QUERIES["GetUserCourseStatistics"],
    {"userId": oid, "startDate": start_d, "endDate": end_d},
    norm_enrollments_order,
))

same = diffs = 0
for label, who, op, q, v, norm_fn in read_cases:
    if only_ops and op not in only_ops:
        continue
    a = post_gql(rails, who, op, q, v)
    b = post_gql(rust, who, op, q, v)
    probs = compare(label, a, b, normalize_fn=norm_fn)
    if probs:
        diffs += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        same += 1

# 7. UpdateWidgetDashboardConfig (write parity on twin users + unauth + invalid)
w_same = w_diffs = 0
if not only_ops or "UpdateWidgetDashboardConfig" in only_ops:
    write_cases = [
        ("UpdateWidgetDashboardConfig:announcements", "w_rails", "w_rust", {"widgetId": "announcements-widget", "filters": {"filter": "unread"}}),
        ("UpdateWidgetDashboardConfig:course_work", "w_rails", "w_rust", {"widgetId": "course-work-combined-widget", "filters": {"selectedCourse": f"course_{c1}", "selectedDateFilter": "missing"}}),
        ("UpdateWidgetDashboardConfig:people_generic", "w_rails", "w_rust", {"widgetId": "people-widget", "filters": {"role": "TeacherEnrollment"}}),
        ("UpdateWidgetDashboardConfig:invalid_fallback", "w_rails", "w_rust", {"widgetId": "announcements-widget", "filters": {"filter": "bogus"}}),
        ("UpdateWidgetDashboardConfig:unauth", None, None, {"widgetId": "announcements-widget", "filters": {"filter": "all"}}),
    ]
    for label, who_r, who_u, vars_ in write_cases:
        a = post_gql(rails, who_r, "UpdateWidgetDashboardConfig", QUERIES["UpdateWidgetDashboardConfig"], vars_)
        b = post_gql(rust, who_u, "UpdateWidgetDashboardConfig", QUERIES["UpdateWidgetDashboardConfig"], vars_)
        probs = compare(label, a, b)
        if probs:
            w_diffs += 1
            print(f"DIFF {label}\n  " + "\n  ".join(probs))
        else:
            w_same += 1

    # Verify Rails reads back identical persisted config from both twin users!
    readback_q = "query ReadWidgetConfig($id: ID!) { legacyNode(_id: $id, type: User) { ... on User { widgetDashboardConfig } } }"
    rb_rails = post_gql(rails, "w_rails", "ReadWidgetConfig", readback_q, {"id": str(setup["w_rails_id"])})
    rb_rust = post_gql(rails, "w_rust", "ReadWidgetConfig", readback_q, {"id": str(setup["w_rust_id"])})
    def norm_cfg(raw_bytes):
        d = json.loads(raw_bytes)
        s = ((d.get("data") or {}).get("legacyNode") or {}).get("widgetDashboardConfig")
        return json.dumps(json.loads(s) if s else None, sort_keys=True).encode()
    rb_probs = compare("UpdateWidgetDashboardConfig:persisted_readback", rb_rails, rb_rust, normalize_fn=norm_cfg)
    if rb_probs:
        w_diffs += 1
        print("DIFF UpdateWidgetDashboardConfig:persisted_readback\n  " + "\n  ".join(rb_probs))
    else:
        w_same += 1

print(f"reads: {same} same, {diffs} differ | writes: {w_same} same, {w_diffs} differ | total: {same + w_same}/{same + diffs + w_same + w_diffs}")
sys.exit(1 if (diffs + w_diffs) > 0 else 0)
