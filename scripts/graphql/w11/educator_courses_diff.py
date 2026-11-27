#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for GetEducatorCourses."""
import json
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
S = json.load(open(sys.argv[3]))

DOC_PLAIN = """
  query GetEducatorCourses {
    allCourses {
      _id
      name
      courseCode
      sisId
      term {
        name
      }
    }
  }
"""

DOC_APOLLO = """
  query GetEducatorCourses {
    allCourses {
      _id
      name
      courseCode
      sisId
      term {
        name
        __typename
      }
      __typename
    }
  }
"""


def gql_post(base_url, pid, doc):
    body = json.dumps({"operationName": "GetEducatorCourses", "query": doc, "variables": {}}).encode()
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
    ("teacher:plain", S["teacher_pid"], DOC_PLAIN),
    ("teacher:apollo", S["teacher_pid"], DOC_APOLLO),
    ("student:plain", S["student_pid"], DOC_PLAIN),
    ("outsider:empty", S["outsider_pid"], DOC_PLAIN),
]

ok = bad = 0
for label, pid, doc in cases:
    rs, rb = gql_post(RAILS_URL, pid, doc)
    us, ub = gql_post(RUST_URL, pid, doc)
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
