#!/usr/bin/env python3
"""Gate 1 HTTP parity for the PostAssignmentGrades / CreateAllocationRule (twin fixtures)."""
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "grades_docs.json")))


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
            if re.fullmatch(r"(PG|teacher|s1|s2|s3) [ru]", x):
                return x[:-1] + "<side>"
            x = re.sub(r"\b(PG|teacher|s1|s2|s3) [ru]\b", r"\1 <side>", x)
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


PG, AR = "PostAssignmentGrades", "CreateAllocationRule"
s = str
cases = [
    ("PG:post_all", "teacher_pid", PG, lambda e: {"assignmentId": s(e["a1_id"]), "gradedOnly": False}),
    ("PG:student_refused", "s1_pid", PG, lambda e: {"assignmentId": s(e["a1_id"]), "gradedOnly": False}),
    ("AR:assessor_rule", "teacher_pid", AR, lambda e: {"input": {"assignmentId": s(e["a2_id"]), "assessorIds": [s(e["s1_id"])], "assesseeIds": [s(e["s2_id"])], "mustReview": False, "reviewPermitted": True, "appliesToAssessor": True, "reciprocal": False}}),
    ("AR:assessee_rule_two", "teacher_pid", AR, lambda e: {"input": {"assignmentId": s(e["a2_id"]), "assessorIds": [s(e["s2_id"]), s(e["s1_id"])], "assesseeIds": [s(e["s3_id"])], "mustReview": True, "reviewPermitted": True, "appliesToAssessor": False, "reciprocal": False}}),
    ("AR:conflict_fallback", "teacher_pid", AR, lambda e: {"input": {"assignmentId": s(e["a2_id"]), "assessorIds": [s(e["s1_id"])], "assesseeIds": [s(e["s2_id"])], "mustReview": True, "reviewPermitted": True, "appliesToAssessor": True, "reciprocal": False}}),
    ("AR:student_refused", "s1_pid", AR, lambda e: {"input": {"assignmentId": s(e["a2_id"]), "assessorIds": [s(e["s3_id"])], "assesseeIds": [s(e["s2_id"])], "mustReview": False, "reviewPermitted": True, "appliesToAssessor": True, "reciprocal": False}}),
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
