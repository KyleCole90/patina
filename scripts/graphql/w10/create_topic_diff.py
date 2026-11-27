#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for CreateDiscussionTopic (twin fixtures)."""
import base64
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(__file__), "../../graphql-discussions/docs_mutations.json")))
TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


def gql_post(base_url, pid, op, doc_key, variables):
    body = json.dumps({
        "operationName": op,
        "query": DOCS[doc_key],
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


def normalize(obj, env):
    dt = ((obj.get("data") or {}).get("createDiscussionTopic") or {}).get("discussionTopic")
    new_id = dt.get("_id") if isinstance(dt, dict) else None
    att_id = env.get("t_att_id")
    att_relay = base64.b64encode(f"File-{att_id}".encode()).decode() if att_id else None

    def walk(x, key=None):
        if isinstance(x, dict):
            return {k: walk(v, k) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(v, key) for v in x]
        if isinstance(x, str):
            if new_id and key == "_id" and x == str(new_id):
                return "<new_topic_id>"
            if att_id and key == "_id" and x == str(att_id):
                return "<t_att_id>"
            if att_relay and key == "id" and x == att_relay:
                return "<relay:Attachment:t_att>"
            if key == "url":
                s = x.replace(f"/{att_id}/", "/<t_att_id>/") if att_id else x
                return re.sub(r"verifier=[A-Za-z0-9_-]+", "verifier=<VER>", s)
            if TS_RE.match(x) and key not in ("delayedPostAt", "lockAt", "todoDate"):
                return "<TS>"
            return x
        return x

    return walk(obj)


OP = "CreateDiscussionTopic"
cases = [
    ("teacher:default_published", "teacher_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Topic Default", "message": "<p>Hello topic</p>", "published": True,
    }),
    ("teacher:draft_plain", "teacher_pid", OP + "_plain", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Draft Topic", "message": "<p>Draft body</p>", "published": False,
    }),
    ("teacher:options_and_dates", "teacher_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Rich Topic", "message": "<p>Rich</p>", "published": True,
        "requireInitialPost": True, "allowRating": True, "onlyGradersCanRate": True,
        "podcastEnabled": True, "podcastHasStudentPosts": True,
        "expanded": True, "expandedLocked": True,
        "sortOrder": "asc", "sortOrderLocked": True,
        "todoDate": "2028-12-27T15:00:00Z",
        "delayedPostAt": "2028-12-20T12:00:00Z",
        "lockAt": "2028-12-30T18:00:00Z",
    }),
    ("teacher:full_anon", "teacher_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Full Anon", "message": "", "published": True,
        "anonymousState": "full_anonymity",
    }),
    ("student:partial_anon_true", "student_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Student Anon", "message": "<p>Hi</p>", "published": True,
        "anonymousState": "partial_anonymity", "isAnonymousAuthor": True,
    }),
    ("student:partial_anon_false", "student_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Student Named", "message": "<p>Hi</p>", "published": True,
        "anonymousState": "partial_anonymity", "isAnonymousAuthor": False,
    }),
    ("student:anon_refused", "student_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_no_anon_id"]), "contextType": "Course",
        "title": "No Anon", "message": "<p>No</p>", "published": True,
        "anonymousState": "full_anonymity",
    }),
    ("student:todo_refused", "student_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Bad Todo", "message": "<p>No</p>", "published": True,
        "todoDate": "2028-12-27T15:00:00Z",
    }),
    ("student:group_topic", "student_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["group_id"]), "contextType": "Group",
        "title": "Group Topic", "message": "<p>Grp</p>", "published": True,
    }),
    ("teacher:collapsed_locked_err", "teacher_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Bad Expand", "message": "<p>Err</p>", "published": True,
        "expanded": False, "expandedLocked": True,
    }),
    ("teacher:with_attachment", "teacher_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "With File", "message": "<p>File</p>", "published": True,
        "fileId": str(e["t_att_id"]),
    }),
    ("teacher:announcement", "teacher_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Ann 1", "message": "<p>News</p>", "published": True,
        "isAnnouncement": True, "locked": True,
        "specificSections": str(e["sec1_id"]),
    }),
    ("outsider:refused", "outsider_pid", OP + "_apollo", lambda e: {
        "contextId": str(e["course_id"]), "contextType": "Course",
        "title": "Nope", "message": "<p>Nope</p>", "published": True,
    }),
]

ok = bad = 0
for label, who, dk, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], OP, dk, vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], OP, dk, vfn(u_env))
    rn = normalize(rb, r_env)
    un = normalize(ub, u_env)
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
