#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for CreateStudentSubmissionComment (peer review)."""
import json
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))

DOC_APOLLO = """
  mutation CreateStudentSubmissionComment(
    $id: ID!
    $submissionAttempt: Int!
    $comment: String!
    $fileIds: [ID!]
    $mediaObjectId: ID
    $mediaObjectType: String
    $reviewerSubmissionId: ID
  ) {
    createSubmissionComment(
      input: {
        submissionId: $id
        attempt: $submissionAttempt
        comment: $comment
        fileIds: $fileIds
        mediaObjectId: $mediaObjectId
        mediaObjectType: $mediaObjectType
        reviewerSubmissionId: $reviewerSubmissionId
      }
    ) {
      submissionComment {
        ...SubmissionHtmlComment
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

TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


def gql_post(base_url, pid, variables):
    body = json.dumps({
        "operationName": "CreateStudentSubmissionComment",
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


def norm(x, key=None):
    if isinstance(x, dict):
        return {k: norm(v, k) for k, v in x.items()}
    if isinstance(x, list):
        return [norm(v, key) for v in x]
    if isinstance(x, str):
        if TS_RE.match(x):
            return "<TS>"
        if key == "_id" and x.isdigit():
            return "<ID>"
    return x


cases = [
    ("s1:pr_first_comment_no_rubric", "s1_pid", lambda e: {
        "id": str(e["sub2_id"]), "submissionAttempt": 1,
        "comment": "Great work on attempt 1", "reviewerSubmissionId": str(e["sub1_id"]),
    }),
    ("s1:pr_second_comment_same_ar", "s1_pid", lambda e: {
        "id": str(e["sub2_id"]), "submissionAttempt": 1,
        "comment": "Followup note", "reviewerSubmissionId": str(e["sub1_id"]),
    }),
    ("s1:pr_anonymous", "s1_pid", lambda e: {
        "id": str(e["a2_sub2_id"]), "submissionAttempt": 1,
        "comment": "Anon review", "reviewerSubmissionId": str(e["a2_sub1_id"]),
    }),
    ("s1:pr_with_rubric", "s1_pid", lambda e: {
        "id": str(e["a3_sub2_id"]), "submissionAttempt": 1,
        "comment": "Rubric comment", "reviewerSubmissionId": str(e["a3_sub1_id"]),
    }),
    ("s1:pr_completes_2nd_ar_sub_asgn", "s1_pid", lambda e: {
        "id": str(e["sub3_id"]), "submissionAttempt": 1,
        "comment": "Second peer review done", "reviewerSubmissionId": str(e["sub1_id"]),
    }),
    ("outsider:refused", "outsider_pid", lambda e: {
        "id": str(e["sub2_id"]), "submissionAttempt": 1,
        "comment": "Unauthorized", "reviewerSubmissionId": str(e["sub1_id"]),
    }),
]

ok = bad = 0
for label, who, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], vfn(u_env))
    if rs != us or norm(rb) != norm(ub):
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  RAILS:", json.dumps(norm(rb), sort_keys=True))
        print("  RUST :", json.dumps(norm(ub), sort_keys=True))
    else:
        ok += 1
        print(f"OK   {label} ({rs})")

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
