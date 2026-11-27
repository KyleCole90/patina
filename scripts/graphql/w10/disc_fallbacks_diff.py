#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for GetDiscussionQuery/GetStudentEntriesDiscussionQuery fallback fixes."""
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
S = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(__file__), "../../graphql-discussions/docs.json")))
DOCS["GetStudentEntriesDiscussionQuery_apollo"] = """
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
            __typename
          }
          pageInfo {
            endCursor
            hasNextPage
            hasPreviousPage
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
"""


def gql_post(base_url, pid, op, doc_key, variables):
    body = json.dumps({"operationName": op, "query": DOCS[doc_key], "variables": variables}).encode()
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
    ("teacher:student_user_att", S["teacher_pid"], "GetDiscussionQuery", "GetDiscussionQuery_apollo", {
        "discussionID": str(S["att_topic_id"]), "perPage": 50,
    }),
    ("s1:ov_unlocked", S["s1_pid"], "GetDiscussionQuery", "GetDiscussionQuery_apollo", {
        "discussionID": str(S["ov_topic_id"]), "perPage": 50,
    }),
    ("s2:ov_future_locked", S["s2_pid"], "GetDiscussionQuery", "GetDiscussionQuery_apollo", {
        "discussionID": str(S["ov_topic_id"]), "perPage": 50,
    }),
    ("s1:ov_past_locked", S["s1_pid"], "GetDiscussionQuery", "GetDiscussionQuery_apollo", {
        "discussionID": str(S["locked_ov_topic_id"]), "perPage": 50,
    }),
    ("outsider:refused", S["outsider_pid"], "GetDiscussionQuery", "GetDiscussionQuery_apollo", {
        "discussionID": str(S["ov_topic_id"]), "perPage": 50,
    }),
    ("s1:student_entries_ov_unlocked", S["s1_pid"], "GetStudentEntriesDiscussionQuery", "GetStudentEntriesDiscussionQuery_apollo", {
        "discussionID": str(S["ov_topic_id"]), "perPage": 50, "discussionPageAmount": 50, "userSearchId": str(S["s1_id"]),
    }),
    ("s2:student_entries_ov_locked", S["s2_pid"], "GetStudentEntriesDiscussionQuery", "GetStudentEntriesDiscussionQuery_apollo", {
        "discussionID": str(S["ov_topic_id"]), "perPage": 50, "discussionPageAmount": 50, "userSearchId": str(S["s2_id"]),
    }),
]

ok = bad = 0
for label, pid, op, dk, vs in cases:
    if dk not in DOCS:
        print(f"SKIP {label}: missing {dk} in docs.json")
        continue
    rs, rb = gql_post(RAILS_URL, pid, op, dk, vs)
    us, ub = gql_post(RUST_URL, pid, op, dk, vs)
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
