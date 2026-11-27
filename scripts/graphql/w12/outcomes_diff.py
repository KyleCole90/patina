#!/usr/bin/env python3
"""Gate 1 HTTP parity for the outcome management mutations (twin fixtures)."""
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "outcomes_docs.json")))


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
            if re.fullmatch(r"(OC|OC sub) [ru]", x):
                return x[:-1] + "<side>"
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


R = [{"description": "Exceeds Mastery", "points": 4}, {"description": "Mastery", "points": 3},
     {"description": "Near Mastery", "points": 2}, {"description": "Below Mastery", "points": 1},
     {"description": "No Evidence", "points": 0}]
UL, CL, CG = "UpdateLearningOutcome", "CreateLearningOutcome", "CreateLearningOutcomeGroup"
MV, DL, FD = "MoveOutcomeLinks", "DeleteOutcomeLinks", "SetOutcomeFriendlyDescription"
s = str
cases = [
    ("UL:title_no_data", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o2_id"]), "title": "Edited Title"}}),
    ("UL:title_with_data", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o1_id"]), "title": "Edited O1"}}),
    ("UL:ratings_one", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o3_id"]), "title": "outcome 0", "masteryPoints": 3, "ratings": [{"description": "Rockin", "points": 3}]}}),
    ("UL:ratings_three", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o4_id"]), "title": "outcome 0", "masteryPoints": 3, "ratings": [{"description": "Rockin", "points": 3}, {"description": "Lame", "points": 0}, {"description": "new", "points": 5}]}}),
    ("UL:description", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o5_id"]), "title": "outcome 0", "description": "<p>long description</p>"}}),
    ("UL:std_decaying", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o6_id"]), "title": "outcome 0", "calculationMethod": "standard_decaying_average", "calculationInt": 55}}),
    ("UL:n_mastery", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o7_id"]), "title": "outcome 0", "calculationMethod": "n_mastery", "calculationInt": 5}}),
    ("UL:student_refused", "student_pid", UL, lambda e: {"input": {"id": s(e["o1_id"]), "title": "Hack"}}),
    ("UL:account_admin", "admin_pid", UL, lambda e: {"input": {"id": s(e["ao1_id"]), "title": "Edited AO1"}}),
    ("UL:bad_int_fallback", "teacher_pid", UL, lambda e: {"input": {"id": s(e["o2_id"]), "title": "x", "calculationMethod": "n_mastery", "calculationInt": 50}}),
    ("CL:ratings", "teacher_pid", CL, lambda e: {"input": {"groupId": s(e["g1_id"]), "title": "Test Outcome", "displayName": "", "description": "", "calculationMethod": "weighted_average", "calculationInt": 65, "masteryPoints": 3, "ratings": R}}),
    ("CL:html_desc", "teacher_pid", CL, lambda e: {"input": {"groupId": s(e["g2_id"]), "title": "Outcome", "displayName": "", "description": "<p>Standard Desc</p>", "calculationMethod": "weighted_average", "calculationInt": 65, "masteryPoints": 3, "ratings": R}}),
    ("CL:account", "admin_pid", CL, lambda e: {"input": {"groupId": s(e["ag_id"]), "title": "Acct Outcome", "displayName": "AO", "description": "", "calculationMethod": "decaying_average", "calculationInt": 65, "masteryPoints": 3, "ratings": R}}),
    ("CL:student_refused", "student_pid", CL, lambda e: {"input": {"groupId": s(e["g1_id"]), "title": "Hack"}}),
    ("CG:course", "teacher_pid", CG, lambda e: {"input": {"id": s(e["croot_id"]), "title": "New group"}}),
    ("CG:account", "admin_pid", CG, lambda e: {"input": {"id": s(e["ag_id"]), "title": "New group", "description": "<b>d</b>"}}),
    ("CG:student_refused", "student_pid", CG, lambda e: {"input": {"id": s(e["croot_id"]), "title": "Hack"}}),
    ("MV:one", "teacher_pid", MV, lambda e: {"input": {"groupId": s(e["g2_id"]), "outcomeLinkIds": [s(e["l1_id"])]}}),
    ("MV:two_and_missing", "teacher_pid", MV, lambda e: {"input": {"groupId": s(e["g2_id"]), "outcomeLinkIds": [s(e["l2_id"]), s(e["l3_id"]), "999999999"]}}),
    ("MV:student_refused", "student_pid", MV, lambda e: {"input": {"groupId": s(e["g1_id"]), "outcomeLinkIds": [s(e["l1_id"])]}}),
    ("DL:native_last_link", "teacher_pid", DL, lambda e: {"input": {"ids": [s(e["l9_id"])]}}),
    ("DL:other_link_kept", "teacher_pid", DL, lambda e: {"input": {"ids": [s(e["l8b_id"])]}}),
    ("DL:student_refused", "student_pid", DL, lambda e: {"input": {"ids": [s(e["l7_id"])]}}),
    ("DL:four_and_missing", "teacher_pid", DL, lambda e: {"input": {"ids": [s(e["l4_id"]), s(e["l5_id"]), s(e["l6_id"]), s(e["l7_id"]), "999999998"]}}),
    ("DL:account", "admin_pid", DL, lambda e: {"input": {"ids": [s(e["al2_id"])]}}),
    ("FD:new_course", "teacher_pid", FD, lambda e: {"input": {"outcomeId": s(e["o1_id"]), "description": "Friendly Desc", "contextId": s(e["course_id"]), "contextType": "Course"}}),
    ("FD:edit_existing", "teacher_pid", FD, lambda e: {"input": {"outcomeId": s(e["o10_id"]), "description": "FD - Edited", "contextId": s(e["course_id"]), "contextType": "Course"}}),
    ("FD:account", "admin_pid", FD, lambda e: {"input": {"outcomeId": s(e["ao1_id"]), "description": "Acct FD", "contextId": s(e["sub_id"]), "contextType": "Account"}}),
    ("FD:student_refused", "student_pid", FD, lambda e: {"input": {"outcomeId": s(e["o1_id"]), "description": "x", "contextId": s(e["course_id"]), "contextType": "Course"}}),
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
