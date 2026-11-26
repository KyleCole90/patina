#!/usr/bin/env python3
"""Gate 1 HTTP + DB parity for item 3: GraphQL CreateStudentSubmissionComment."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U = S["users"]

QUERY = """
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
      }
      errors {
        ...StudentAssignmentError
      }
    }
  }
  fragment StudentAssignmentError on ValidationError { attribute message }
  fragment SubmissionHtmlComment on SubmissionComment {
    _id
    attachments { ...SubmissionCommentFile }
    author { ...SubmissionCommentAuthor }
    htmlComment
    mediaObject { ...MediaObject }
    read
    updatedAt
  }
  fragment MediaObject on MediaObject {
    id _id mediaSources { ...MediaSource } mediaTracks { ...MediaTrack } mediaType title
  }
  fragment MediaSource on MediaSource { height src: url type: contentType width }
  fragment MediaTrack on MediaTrack { _id locale content kind }
  fragment SubmissionCommentAuthor on User { avatarUrl shortName }
  fragment SubmissionCommentFile on File { _id displayName id mimeClass url }
"""


def gql(base, who, sub_id, comment, attempt=1):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/json",
         "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    body = json.dumps({
        "operationName": "CreateStudentSubmissionComment",
        "query": QUERY,
        "variables": {"id": str(sub_id), "submissionAttempt": attempt, "comment": comment},
    }).encode()
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + "/api/graphql", data=body, headers=h, method="POST"), timeout=60)
        return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            return e.code, json.loads(raw)
        except ValueError:
            return e.code, raw


def norm(o):
    if isinstance(o, dict):
        return {k: ("<ID>" if k == "_id" else "<TS>" if k == "updatedAt" else "<SN>" if k == "shortName" else norm(v))
                for k, v in o.items()}
    if isinstance(o, list):
        return [norm(x) for x in o]
    return o


same = diff = 0
cases = [
    ("student_own", "s1", S["sub1"], "s2", S["sub2"], "student comment 1"),
    ("teacher_posted", "teacher", S["sub1"], "teacher", S["sub2"], "teacher comment 1"),
    ("refused_other_student", "s2", S["sub1"], "s1", S["sub2"], "snooping"),
    ("refused_outsider", "outsider", S["sub1"], "outsider", S["sub2"], "nope"),
    ("refused_unauth", None, S["sub1"], None, S["sub2"], "unauth"),
    ("missing_sub", "s1", 999999, "s2", 999999, "missing"),
]
for label, w1, sub1, w2, sub2, text in cases:
    a = gql(rails, w1, sub1, text)
    b = gql(rust, w2, sub2, text)
    na, nb = norm(a[1]), norm(b[1])
    if a[0] == b[0] and na == nb:
        same += 1
        print(f"same {label} status={a[0]}")
    else:
        diff += 1
        print(f"DIFF {label}\n  rails {a[0]} {na}\n  rust  {b[0]} {nb}")

print(f"{same}/{same + diff} HTTP responses identical")
sys.exit(1 if diff else 0)
