#!/usr/bin/env python3
"""Gate 1 HTTP parity for the UpdateDiscussionTopic wave 15 (twin fixtures)."""
import base64
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "udt_docs.json")))


SERVED = []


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
            SERVED.append(rust_served(r.headers))
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        SERVED.append(False)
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
            try:
                dec = base64.b64decode(x, validate=True).decode()
                m = re.fullmatch(r"([A-Za-z]+)-(\d+)", dec)
                if m:
                    return f"relay:{m.group(1)}-{id_map.get(m.group(2), '<new>')}"
            except Exception:
                pass
            if x.isdigit():
                return "<new>"
            if re.fullmatch(r"\d{4}-\d\d-\d\dT[\d:.]+(Z|[+-]\d\d:\d\d)", x):
                return "<TS>"
            if re.fullmatch(r"(UDT|teacher|student) [ru]", x):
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
    ("UDT:ann_future_edit_dont_notify", "teacher_pid", UT, lambda e: {k: v for k, v in dict(base, discussionTopicId=s(e["a1_id"]), title="A1", message="<p>a1 EDITED</p>", delayedPostAt=e["a1_delayed"], specificSections="all").items() if k != "published"}),
    ("UDT:ann_future_cleared_notify", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["a2_id"]), title="A2", message="<p>a2</p>", delayedPostAt=None, specificSections="all", notifyUsers=True)),
    ("UDT:ann_future_unchanged_fallback", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["a3_id"]), title="A3", message="<p>a3 x</p>", delayedPostAt=e["a3_delayed"], specificSections="all")),
    ("UDT:initial_post_all_options", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t4_id"]), title="new title", message="<p>new message</p>", discussionType="not_threaded", fileId=s(e["att_id"]), delayedPostAt="2023-10-10T16:00:00Z", lockAt="2023-11-11T15:59:59Z", removeAttachment=False)),
    ("UDT:initial_post_kept", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t5_id"]), title="T5 new", message="<p>T5</p>", requireInitialPost=True)),
    # post_delayed topics (the edit page after a future-dated create)
    ("UDT:pd_edit_no_published", "teacher_pid", UT, lambda e: {k: v for k, v in dict(base, discussionTopicId=s(e["t6_id"]), title="T6 new", message="<p>T6 x</p>", delayedPostAt=e["t6_delayed"]).items() if k != "published"}),
    ("UDT:pd_published_same_date_fallback", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t7_id"]), title="T7", message="<p>T7 x</p>", delayedPostAt=e["t6_delayed"])),
    ("UDT:pd_published_new_future", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t8_id"]), title="T8", message="<p>T8 x</p>", delayedPostAt="2031-01-01T00:00:00Z")),
    ("UDT:pd_published_cleared", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t9_id"]), title="T9", message="<p>T9 x</p>")),
    ("UDT:pd_cleared_no_published_file", "teacher_pid", UT, lambda e: {k: v for k, v in dict(base, discussionTopicId=s(e["t10_id"]), title="T10", message="<p>T10 x</p>", fileId=s(e["att2_id"]), removeAttachment=False).items() if k != "published"}),
    ("UDT:pd_kept_file_fallback", "teacher_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t11_id"]), title="T11", message="<p>T11 x</p>", removeAttachment=False)),
    ("UDT:pd_student_refused", "student_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t6_id"]), title="hack", message="<p>hack</p>")),
    ("UDT:student_refused", "student_pid", UT, lambda e: dict(base, discussionTopicId=s(e["t5_id"]), title="hack", message="<p>hack</p>")),
]

PHASE = os.environ.get("PHASE", "ann")
ok = bad = 0
for label, who, op, vfn in cases:
    if label.startswith("UDT:ann_") != (PHASE == "ann"):
        continue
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
        print(f"OK   {label} ({rs}, {'rust' if SERVED[-1] else 'proxied'}) {json.dumps(rn)[:160]}")
print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
