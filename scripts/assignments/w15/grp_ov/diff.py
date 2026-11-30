#!/usr/bin/env python3
"""Gate 1 HTTP parity for the UpdateDiscussionTopic group categories/ungraded (twin fixtures)."""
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
HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../graphql/w12")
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
            if re.fullmatch(r"(teacher|s1|s2|GC) [ru]", x):
                return x[:-1] + "<side>"
            x = re.sub(r"\b(teacher|s1|s2|GC) [ru]\b", r"\1 <side>", x)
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


def graded(e, key, title):
    out = base(e, key, title)
    a = out["assignment"]
    a.pop("secureParams", None)
    a.update({"assignmentGroupId": s(e["g1_id"]), "pointsPossible": 10})
    out["groupCategoryId"] = s(e["gc_id"])
    return out


def ungraded(e, key, title, ovs):
    out = base(e, key, title)
    out["assignment"] = None
    out["ungradedDiscussionOverrides"] = ovs
    return out


FUTURE = "2027-03-01T12:00:00Z"
GOV = lambda e, gid: [{"dueAt": FUTURE, "lockAt": None, "unlockAt": None, "unassignItem": False, "groupId": s(e[gid]),
                       "courseSectionId": None, "courseId": None, "studentIds": None, "noopId": None, "title": None}]
def gov(e, gid, title, only=True):
    out = graded(e, "gt4_id", title)
    out["assignment"]["assignmentOverrides"] = GOV(e, gid)
    out["assignment"]["onlyVisibleToOverrides"] = only
    return out
cases = [
    ("GO:student_refused", "s1_pid", UT, lambda e: gov(e, "gr1_id", "GT4 s")),
    ("GO:set_category_with_group_override", "teacher_pid", UT, lambda e: gov(e, "gr1_id", "GT4 x")),
    ("GO:existing_category_second_group", "teacher_pid", UT, lambda e: gov(e, "gr2_id", "GT4 y")),
    ("GO:grouped_topic_group_override", "teacher_pid", UT, lambda e: {**graded(e, "gt3_id", "GT3 x"), "assignment": {**graded(e, "gt3_id", "GT3 x")["assignment"], "assignmentOverrides": GOV(e, "gr1_id")}}),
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
