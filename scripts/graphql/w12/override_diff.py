#!/usr/bin/env python3
"""Gate 1 HTTP parity for the SetOverrideScore (twin fixtures)."""
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "override_docs.json")))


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
            if re.fullmatch(r"OS [ru]", x):
                return x[:-1] + "<side>"
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


OS = "SetOverrideScore"
s = str
cases = [
    ("OS:set_multi_enrollment", "teacher_pid", OS, lambda e: {"input": {"enrollmentId": s(e["e1_id"]), "overrideScore": 90}}),
    ("OS:same_again", "teacher_pid", OS, lambda e: {"input": {"enrollmentId": s(e["e1_id"]), "overrideScore": 90}}),
    ("OS:change_existing", "teacher_pid", OS, lambda e: {"input": {"enrollmentId": s(e["e2_id"]), "overrideScore": 72.5}}),
    ("OS:clear", "teacher_pid", OS, lambda e: {"input": {"enrollmentId": s(e["e2_id"]), "overrideScore": None}}),
    ("OS:student_refused", "student_pid", OS, lambda e: {"input": {"enrollmentId": s(e["e1_id"]), "overrideScore": 100}}),
    ("OS:not_found", "teacher_pid", OS, lambda e: {"input": {"enrollmentId": "999999999", "overrideScore": 100}}),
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
