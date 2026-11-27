#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for GetStudentSubmissionComments (attachments + media)."""
import base64
import json
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
S = json.load(open(sys.argv[3]))

DOC_APOLLO = """
  query GetStudentSubmissionComments($submissionId: ID!, $submissionAttempt: Int!, $cursor: String, $peerReview: Boolean = false) {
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
"""


def gql_post(base_url, pid, variables):
    body = json.dumps({
        "operationName": "GetStudentSubmissionComments",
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


relay_sid = base64.b64encode(f"Submission-{S['sub_id']}".encode()).decode()
v = {"submissionId": relay_sid, "submissionAttempt": 1, "peerReview": False}
cases = [
    ("student:comments", S["student_pid"], v),
    ("teacher:comments", S["teacher_pid"], v),
    ("outsider:refused", S["outsider_pid"], v),
]

ok = bad = 0
for label, pid, vars_ in cases:
    rs, rb = gql_post(RAILS_URL, pid, vars_)
    us, ub = gql_post(RUST_URL, pid, vars_)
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
