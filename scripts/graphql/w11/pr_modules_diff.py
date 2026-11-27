#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for GetCourseModulesForPeerReviews (module + DA item overrides)."""
import json
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
S = json.load(open(sys.argv[3]))

DOC_APOLLO = """
  query GetCourseModulesForPeerReviews($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      modulesConnection(first: 100, after: $cursor) {
        nodes {
          id: _id
          moduleItems {
            content {
              ... on Assignment {
                name
                _id
                peerReviews {
                  anonymousReviews
                  count
                  pointsPossible
                  __typename
                }
                peerReviewSubAssignment {
                  dueAt
                  __typename
                }
                assessmentRequestsForCurrentUser {
                  id: _id
                  anonymousId
                  available
                  createdAt
                  workflowState
                  user {
                    id: _id
                    name
                    __typename
                  }
                  anonymizedUser {
                    id: _id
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
  }
"""


def gql_post(base_url, pid, variables):
    body = json.dumps({
        "operationName": "GetCourseModulesForPeerReviews",
        "query": DOC_APOLLO,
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


cases = [
    ("teacher", S["teacher_pid"]),
    ("student1_sec1_adhoc", S["s1_pid"]),
    ("student2_sec2", S["s2_pid"]),
    ("observer_of_s1", S["obs_pid"]),
    ("outsider", S["outsider_pid"]),
]

ok = bad = 0
for label, pid in cases:
    v = {"courseId": str(S["course_id"])}
    rs, rb = gql_post(RAILS_URL, pid, v)
    us, ub = gql_post(RUST_URL, pid, v)
    if rs != us or rb != ub:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  RAILS:", json.dumps(rb, sort_keys=True))
        print("  RUST :", json.dumps(ub, sort_keys=True))
    else:
        ok += 1
        print(f"OK   {label} ({rs})")

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
