#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for getCoursePeopleQuery."""
import json
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
S = json.load(open(sys.argv[3]))

DOC_PLAIN = """
  query getCoursePeopleQuery(
    $courseId: ID!,
    $searchTerm: String,
    $enrollmentRoleIds: [ID!],
    $sortField: CourseUsersSortFieldType!,
    $sortDirection: CourseUsersSortDirectionType,
    $enrollmentsSortField: EnrollmentsSortFieldType!,
    $enrollmentsSortDirection: EnrollmentsSortDirectionType
  ) {
    course(id: $courseId) {
      usersConnection(
        filter: {
          searchTerm: $searchTerm
          enrollmentRoleIds: $enrollmentRoleIds
          excludeTestStudents: true
        }
        sort: {
          field: $sortField,
          direction: $sortDirection
        }
      ) {
        nodes {
          name
          _id
          sisId
          avatarUrl
          pronouns
          loginId
          enrollments(
            courseId: $courseId,
            excludeConcluded: true,
            sort: {
              field: $enrollmentsSortField,
              direction: $enrollmentsSortDirection
            }
          ) {
            _id
            type
            state
            lastActivityAt
            totalActivityTime
            canBeRemoved
            sisRole
            htmlUrl
            associatedUser {
              _id
              name
            }
            section {
              _id
              name
            }
          }
        }
      }
    }
  }
"""

DOC_APOLLO = """
  query getCoursePeopleQuery(
    $courseId: ID!,
    $searchTerm: String,
    $enrollmentRoleIds: [ID!],
    $sortField: CourseUsersSortFieldType!,
    $sortDirection: CourseUsersSortDirectionType,
    $enrollmentsSortField: EnrollmentsSortFieldType!,
    $enrollmentsSortDirection: EnrollmentsSortDirectionType
  ) {
    course(id: $courseId) {
      usersConnection(
        filter: {
          searchTerm: $searchTerm
          enrollmentRoleIds: $enrollmentRoleIds
          excludeTestStudents: true
        }
        sort: {
          field: $sortField,
          direction: $sortDirection
        }
      ) {
        nodes {
          name
          _id
          sisId
          avatarUrl
          pronouns
          loginId
          enrollments(
            courseId: $courseId,
            excludeConcluded: true,
            sort: {
              field: $enrollmentsSortField,
              direction: $enrollmentsSortDirection
            }
          ) {
            _id
            type
            state
            lastActivityAt
            totalActivityTime
            canBeRemoved
            sisRole
            htmlUrl
            associatedUser {
              _id
              name
              __typename
            }
            section {
              _id
              name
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
"""


def gql_post(base_url, pid, doc, variables):
    body = json.dumps({
        "operationName": "getCoursePeopleQuery",
        "query": doc,
        "variables": variables,
    }).encode()
    req = urllib.request.Request(
        f"{base_url}/api/graphql",
        data=body,
        method="POST",
        headers={
            "Host": "www.example.com",
            "Content-Type": "application/json",
            "Accept": "application/json",
            "X-Canvas-Test-Reset": "1",
            "X-Canvas-Test-Forgery": "0",
            "X-Canvas-Test-Pseudonym": str(pid),
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode())


def norm_host(obj, host):
    s = json.dumps(obj, sort_keys=True)
    return json.loads(s.replace(host, "http://<HOST>"))


cid = str(S["course_id"])
cases = [
    ("teacher:name_asc_apollo", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "name", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:name_desc_plain", S["teacher_pid"], DOC_PLAIN, {
        "courseId": cid, "sortField": "name", "sortDirection": "desc",
        "enrollmentsSortField": "section_name", "enrollmentsSortDirection": "desc",
    }),
    ("teacher:sort_role", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "role", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:sort_last_activity", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "last_activity_at", "sortDirection": "asc",
        "enrollmentsSortField": "last_activity_at", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:sort_total_activity", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "total_activity_time", "sortDirection": "desc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:sort_section_name", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "section_name", "sortDirection": "asc",
        "enrollmentsSortField": "section_name", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:sort_sis_id", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "sis_id", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:sort_login_id", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "login_id", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:filter_role", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "enrollmentRoleIds": [str(S["student_role_id"])],
        "sortField": "name", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("teacher:search_name", S["teacher_pid"], DOC_APOLLO, {
        "courseId": cid, "searchTerm": "Charlie",
        "sortField": "name", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("student:view", S["student_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "name", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
    ("outsider:refused", S["outsider_pid"], DOC_APOLLO, {
        "courseId": cid, "sortField": "name", "sortDirection": "asc",
        "enrollmentsSortField": "role", "enrollmentsSortDirection": "asc",
    }),
]

ok = bad = 0
for label, pid, doc, variables in cases:
    rs, rb = gql_post(RAILS_URL, pid, doc, variables)
    us, ub = gql_post(RUST_URL, pid, doc, variables)
    rn = norm_host(rb, RAILS_URL)
    un = norm_host(ub, RUST_URL)
    if rs != us or rn != un:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  RAILS:", json.dumps(rn, sort_keys=True))
        print("  RUST :", json.dumps(un, sort_keys=True))
    else:
        ok += 1
        print(f"OK   {label} ({rs})")

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
