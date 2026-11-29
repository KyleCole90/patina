#!/usr/bin/env python3
"""Gate 1 HTTP parity for the UpdateDiscussionTopic checkpoints (twin fixtures)."""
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
            if re.fullmatch(r"(teacher|s1|s2|GC) [ru]", x):
                return x[:-1] + "<side>"
            x = re.sub(r"\b(teacher|s1|s2|GC) [ru]\b", r"\1 <side>", x)
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


UT = "UpdateDiscussionTopic"
s = str


def ck(e, i, title, rtt, rte, rtt_pts=5, rte_pts=4, replies=2):
    out = json.loads(json.dumps(BASE))
    out.pop("fileId", None)
    out["discussionTopicId"] = s(e[f"t{i}_id"])
    out["title"] = title
    out["message"] = f"<p>K{i} body</p>"
    a = out["assignment"]
    a.pop("secureParams", None)
    for k in ["pointsPossible", "dueAt", "lockAt", "unlockAt", "assignmentOverrides"]:
        a.pop(k, None)
    a.update({"assignmentGroupId": s(e["g1_id"]), "forCheckpoints": True})
    out["checkpoints"] = [
        {"checkpointLabel": "reply_to_topic", "pointsPossible": rtt_pts, "dates": [{"type": "everyone", "dueAt": rtt, "unlockAt": None, "lockAt": None}], "repliesRequired": replies},
        {"checkpointLabel": "reply_to_entry", "pointsPossible": rte_pts, "dates": [{"type": "everyone", "dueAt": rte, "unlockAt": None, "lockAt": None}], "repliesRequired": replies},
    ]
    return out


D1, D2 = "2027-02-01T12:00:00Z", "2027-02-08T12:00:00Z"


def adhoc(e, due):
    return {"type": "override", "dueAt": due, "setType": "ADHOC", "studentIds": [int(e["s1_id"])], "unlockAt": None, "lockAt": None}


def ckd(e, i, title, rtt_dates, rte_dates, only_visible):
    out = ck(e, i, title, None, None)
    out["assignment"]["onlyVisibleToOverrides"] = only_visible
    out["checkpoints"][0]["dates"] = rtt_dates
    out["checkpoints"][1]["dates"] = rte_dates
    return out


def plain(e, i, title):
    out = ck(e, i, title, None, None)
    out["assignment"].update({"forCheckpoints": False, "pointsPossible": 9, "dueAt": None, "lockAt": None, "unlockAt": None, "assignmentOverrides": [], "onlyVisibleToOverrides": False})
    out["checkpoints"] = []
    out["setCheckpoints"] = False
    return out


EV = lambda due: {"type": "everyone", "dueAt": due, "unlockAt": None, "lockAt": None}
cases = [
    ("KU:new_dates_points", "teacher_pid", UT, lambda e: ck(e, 1, "K1", "2027-04-01T12:00:00Z", "2027-04-05T12:00:00Z", 6, 3, 3)),
    ("KU:title_only", "teacher_pid", UT, lambda e: ck(e, 2, "K2 renamed", D1, D2)),
    ("KU:no_change", "teacher_pid", UT, lambda e: ck(e, 3, "K3", D1, D2)),
    ("KU:adhoc_replace", "teacher_pid", UT, lambda e: ckd(e, 4, "K4", [adhoc(e, "2027-04-01T12:00:00Z")], [adhoc(e, D2)], True)),
    ("KU:add_adhoc", "teacher_pid", UT, lambda e: ckd(e, 5, "K5", [EV(D1), adhoc(e, "2027-04-01T12:00:00Z")], [EV(D2), adhoc(e, D2)], False)),
    ("KU:set_checkpoints_true", "teacher_pid", UT, lambda e: {**ck(e, 2, "K2 again", D1, D2), "setCheckpoints": True}),
    ("KU:convert", "teacher_pid", UT, lambda e: ck(e, 7, "K7", "2027-04-01T12:00:00Z", "2027-04-05T12:00:00Z", 6, 3, 3)),
    ("KU:delete", "teacher_pid", UT, lambda e: plain(e, 8, "K8")),
    ("KU:delete_with_overrides", "teacher_pid", UT, lambda e: plain(e, 9, "K9")),
    ("KU:ungraded_to_checkpointed", "teacher_pid", UT, lambda e: ck(e, 10, "K10", "2027-04-01T12:00:00Z", "2027-04-05T12:00:00Z", 6, 3, 3)),
    ("KU:ungraded_to_graded", "teacher_pid", UT, lambda e: {k: v for k, v in plain(e, 11, "K11").items() if k != "setCheckpoints"}),
    ("KU:remove_checkpointed", "teacher_pid", UT, lambda e: {**{k: v for k, v in plain(e, 12, "K12").items() if k != "setCheckpoints"}, "assignment": {**plain(e, 12, "K12")["assignment"], "setAssignment": False}}),
    ("KU:drop_overrides", "teacher_pid", UT, lambda e: ckd(e, 6, "K6", [EV(D1)], [EV(D2)], False)),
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
