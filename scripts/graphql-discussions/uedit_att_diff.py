#!/usr/bin/env python3
"""Gate 1 HTTP parity for the UpdateDiscussionTopic remove/ungraded (twin fixtures)."""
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
DOCS = {"UpdateDiscussionTopic": open(os.path.join(HERE, "../graphql/w12/gtopic_doc.graphql")).read()}
BASE = json.load(open(os.path.join(HERE, "../graphql/w12/gtopic_vars.json")))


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
            if re.fullmatch(r"(teacher|s1|s2|UE) [ru]", x):
                return x[:-1] + "<side>"
            x = re.sub(r"\b(teacher|s1|s2|UE) [ru]\b", r"\1 <side>", x)
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


UT = "UpdateDiscussionTopic"
s = str


def base(e, key, title):
    out = json.loads(json.dumps(BASE))
    out.pop("fileId", None)
    out["discussionTopicId"] = s(e[key])
    out["title"] = title
    out["message"] = f"<p>{title} edited</p>"
    return out


def remove(e):
    out = base(e, "r1_id", "R1 ungraded")
    a = out["assignment"]
    a.pop("secureParams", None)
    a.update({"assignmentGroupId": s(e["g1_id"]), "pointsPossible": 10, "setAssignment": False})
    return out


def ungraded(e, key, title, ovs):
    out = base(e, key, title)
    out["assignment"] = None
    out["ungradedDiscussionOverrides"] = ovs
    return out


FUTURE = "2027-03-01T12:00:00Z"
OV = lambda e: [{"dueAt": None, "lockAt": FUTURE, "unlockAt": None, "unassignItem": False, "groupId": None,
                 "courseSectionId": None, "courseId": None, "studentIds": [s(e["s1_id"])], "noopId": None, "title": None}]
cases = [
    ("UE:remove_assignment", "teacher_pid", UT, remove),
    ("UE:ungraded_override", "teacher_pid", UT, lambda e: ungraded(e, "u1_id", "U1 x", OV(e))),
    ("UE:ungraded_override_removed", "teacher_pid", UT, lambda e: ungraded(e, "u2_id", "U2 x", [])),
    ("UE:post_delayed", "teacher_pid", UT, lambda e: {**ungraded(e, "u3_id", "U3 x", None), "delayedPostAt": FUTURE}),
    ("UE:past_lock", "teacher_pid", UT, lambda e: {**ungraded(e, "u4_id", "U4 x", None), "lockAt": "2025-01-01T12:00:00Z"}),
    ("UE:attach_file", "teacher_pid", UT, lambda e: {**ungraded(e, "u5_id", "U5 x", None), "fileId": s(e["att_id"])}),
    ("UE:replace_file", "teacher_pid", UT, lambda e: {**ungraded(e, "u6_id", "U6 x", None), "fileId": s(e["att2_id"])}),
    ("UE:remove_file", "teacher_pid", UT, lambda e: {**ungraded(e, "u7_id", "U7 x", None), "removeAttachment": True}),
    ("UE:keep_file", "teacher_pid", UT, lambda e: ungraded(e, "u8_id", "U8 x", None)),
    ("UE:course_file", "teacher_pid", UT, lambda e: {**ungraded(e, "u9_id", "U9 x", None), "fileId": s(e["attc_id"])}),
    ("UE:student_refused", "s1_pid", UT, lambda e: ungraded(e, "u1_id", "U1 y", [])),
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
