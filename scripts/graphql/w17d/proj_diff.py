#!/usr/bin/env python3
"""graphql-d gate 1: projections the executor now plans (__typename on an
abstract field, __type)."""
import json, sys, os
sys.path.insert(0, os.path.dirname(__file__))
from lib import Run
rails, rust, S = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
R = Run(rails, rust)
CN = [
    "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { __typename ... on Course { _id name } } }",
    "query GetCourseName($courseId: ID!) { n: legacyNode(_id: $courseId, type: Course) { ... on Course { name } t: __typename } }",
    "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { __typename } }",
]
PL = [
    'query GetPreferredLanguage($discussionTopicId: ID!) { t: __type(name: "PreferredLanguageType") { enumValues { name } } legacyNode(_id: $discussionTopicId, type: Discussion) { ... on Discussion { _id } } }',
    'query GetPreferredLanguage($discussionTopicId: ID!) { legacyNode(_id: $discussionTopicId, type: Discussion) { __typename ... on Discussion { participant { preferredLanguage } } } __type(name: "PreferredLanguageType") { name } }',
]
for who in ("teacher_pid", "student_pid", "outsider_pid", None):
    pid = S[who] if who else ""
    for i, q in enumerate(CN):
        R.same(f"GetCourseName variant {i} as {who}", pid, "GetCourseName", q, {"courseId": str(S["course"])})
        R.same(f"GetCourseName variant {i} missing course as {who}", pid, "GetCourseName", q, {"courseId": "999999999"})
    for i, q in enumerate(PL):
        R.same(f"GetPreferredLanguage variant {i} as {who}", pid, "GetPreferredLanguage", q, {"discussionTopicId": str(S["topic"])})
R.done()
