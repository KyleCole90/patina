#!/usr/bin/env python3
"""Gate 1 HTTP parity for the UpdateDiscussionTopic (twin fixtures)."""
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "topic_docs.json")))


def gql_post(base_url, pid, op, variables):
    body = json.dumps({"operationName": op, "query": DOCS[op], "variables": variables}).encode()
    req = urllib.request.Request(
        f"{base_url}/api/graphql", data=body, method="POST",
        headers={
            "Host": "www.example.com", "Content-Type": "application/json",
            "Accept": "application/json", "X-Canvas-Test-Reset": "1",
            "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(pid),
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode())


def normalize(obj, env):
    id_map = {str(v): f"<{k}>" for k, v in env.items() if isinstance(v, int)}

    def walk(x):
        if isinstance(x, dict):
            return {k: walk(v) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(v) for v in x]
        if isinstance(x, str):
            if x in id_map:
                return id_map[x]
            if x.isdigit():
                return "<new>"
            if re.fullmatch(r"(UT|teacher|student) [ru]", x):
                return x[:-1] + "<side>"
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


UT = "UpdateDiscussionTopic"
s = str
base = {"podcastEnabled": False, "discussionType": "threaded", "podcastHasStudentPosts": False, "published": True,
        "delayedPostAt": None, "lockAt": None, "assignment": None, "checkpoints": [], "groupCategoryId": None,
        "locked": False, "requireInitialPost": False, "todoDate": None, "allowRating": False, "onlyGradersCanRate": False,
        "expanded": False, "expandedLocked": False, "sortOrder": "desc", "sortOrderLocked": False,
        "onlyVisibleToOverrides": False, "ungradedDiscussionOverrides": None, "removeAttachment": True, "notifyUsers": False}
cases = [
    ("UT:edit_title_message", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t1_id"]), title="new title", message="<p>new message</p>")),
    ("UT:past_delayed_expanded", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t2_id"]), title="My New Test Topic", message="<p>replying to topic</p>", delayedPostAt="2023-12-27T08:00:00Z", expanded=True, sortOrder="asc")),
    ("UT:options_no_content_change", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t3_id"]), title="T3", message="<p>T3 body</p>", allowRating=True, sortOrderLocked=True, discussionType="not_threaded")),
    ("UT:not_threaded_with_replies", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t4_id"]), title="T4", message="<p>T4 body</p>", discussionType="not_threaded")),
    ("UT:announcement_fallback", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t5_id"]), title="A5", message="<p>ann edit</p>", specificSections="all")),
    ("UT:group_category_fallback", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t6_id"]), title="T6", message="<p>T6 body</p>", groupCategoryId=s(e["gc_id"]), specificSections="all")),
    ("UT:student_refused", "student_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t1_id"]), title="hack", message="<p>hack</p>")),
]

ok = bad = 0
for label, who, op, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], op, vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], op, vfn(u_env))
    rn, un = normalize(rb, r_env), normalize(ub, u_env)
    if rs != us or rn != un:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  RAILS:", json.dumps(rn, sort_keys=True))
        print("  RUST :", json.dumps(un, sort_keys=True))
    else:
        ok += 1
        print(f"OK   {label} ({rs}) {json.dumps(rn)[:160]}")
print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
