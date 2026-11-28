#!/usr/bin/env python3
"""Gate 1 HTTP parity for the UpdateDiscussionTopic graded (twin fixtures)."""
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
HERE = os.path.dirname(os.path.abspath(__file__))
DOCS = {"UpdateDiscussionTopic": open(os.path.join(HERE, "gtopic_doc.graphql")).read()}
BASE = json.load(open(os.path.join(HERE, "gtopic_vars.json")))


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
            try:
                dec = base64.b64decode(x, validate=True).decode()
                if re.fullmatch(r"[A-Za-z]+-\d+", dec):
                    t, i = dec.split("-")
                    return f"{t}:" + walk(i)
            except Exception:
                pass
            if x in id_map:
                return id_map[x]
            if x.isdigit():
                return "<new>"
            if re.fullmatch(r"(teacher|s1|s2|GT) [ru]", x):
                return x[:-1] + "<side>"
            x = re.sub(r"\b(teacher|s1|s2|GT) [ru]\b", r"\1 <side>", x)
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


UT = "UpdateDiscussionTopic"
s = str


def v(e, i, title=None, message=None, **asg):
    out = json.loads(json.dumps(BASE))
    out.pop("fileId", None)
    out["discussionTopicId"] = s(e[f"t{i}_id"])
    out["title"] = title if title is not None else f"T{i} edited"
    out["message"] = message if message is not None else f"<p>T{i} edited body</p>"
    a = out["assignment"]
    a.pop("secureParams", None)
    a["assignmentGroupId"] = s(e["g1_id"])
    a.update(asg)
    return out


FUTURE = "2027-03-01T12:00:00Z"
cases = [
    ("UT:plain_edit", "teacher_pid", UT, lambda e: v(e, 1)),
    ("UT:points_group", "teacher_pid", UT, lambda e: v(e, 2, pointsPossible=15, assignmentGroupId=s(e["g2_id"]))),
    ("UT:due_date", "teacher_pid", UT, lambda e: v(e, 3, dueAt=FUTURE)),
    ("UT:post_to_sis", "teacher_pid", UT, lambda e: v(e, 4, postToSis=True, dueAt=FUTURE)),
    ("UT:adhoc_override", "teacher_pid", UT, lambda e: v(e, 5, onlyVisibleToOverrides=True, assignmentOverrides=[{
        "dueAt": FUTURE, "lockAt": None, "unlockAt": None, "unassignItem": False, "groupId": None,
        "courseSectionId": None, "courseId": None, "studentIds": [s(e["s1_id"])], "noopId": None, "title": None}])),
    ("UT:no_change", "teacher_pid", UT, lambda e: v(e, 6, title="T6", message="<p>T6 body</p>")),
    ("UT:override_moved", "teacher_pid", UT, lambda e: v(e, 7, onlyVisibleToOverrides=True, assignmentOverrides=[{
        "dueAt": FUTURE, "lockAt": None, "unlockAt": None, "unassignItem": False, "groupId": None,
        "courseSectionId": None, "courseId": None, "studentIds": [s(e["s1_id"])], "noopId": None, "title": None}])),
    ("UT:override_removed", "teacher_pid", UT, lambda e: v(e, 8, assignmentOverrides=None)),
    ("UT:in_module", "teacher_pid", UT, lambda e: v(e, 9)),
    ("UT:student_refused", "s1_pid", UT, lambda e: v(e, 6)),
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
