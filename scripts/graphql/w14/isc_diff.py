#!/usr/bin/env python3
"""Gate 1 HTTP parity for CreateInboxSubmissionComment (twin fixtures)."""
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
DOCS = {"CreateInboxSubmissionComment": open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "isc_doc.graphql")).read()}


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
            try:
                dec = base64.b64decode(x, validate=True).decode()
                ty, _, num = dec.rpartition("-")
                if ty and num.isdigit():
                    return f"<relay:{ty}:{id_map.get(num, 'new')}>"
            except Exception:
                pass
            if x.isdigit():
                return "<new>"
            if re.fullmatch(r"(ISC|asg|manual|teacher|s1|s2|outsider) [ru]", x):
                return x[:-1] + "<side>"
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    out = walk(obj)
    # Rails loads conversationParticipantsConnection with no ORDER BY (heap
    # order, which the bulk batch's row updates move): sort that list only.
    def sort_parts(x):
        if isinstance(x, dict):
            for k, v in x.items():
                if k == "conversationParticipantsConnection" and isinstance(v, dict) and isinstance(v.get("nodes"), list):
                    v["nodes"].sort(key=lambda n: json.dumps(n.get("user", {}).get("_id")))
                sort_parts(v)
        elif isinstance(x, list):
            for v in x:
                sort_parts(v)
    return out


IC = "CreateInboxSubmissionComment"
s = str
cases = [
    ("IC:teacher_reply", "teacher_pid", IC, lambda e: {"submissionId": s(e["sub_id"]), "body": "my submission comment reply"}),
    ("IC:student_reply", "s1_pid", IC, lambda e: {"submissionId": s(e["sub_id"]), "body": "student reply"}),
    ("IC:other_student_refused", "s2_pid", IC, lambda e: {"submissionId": s(e["sub_id"]), "body": "nope"}),
    ("IC:outsider_refused", "outsider_pid", IC, lambda e: {"submissionId": s(e["sub_id"]), "body": "nope"}),
    ("IC:teacher_unposted", "teacher_pid", IC, lambda e: {"submissionId": s(e["manual_sub_id"]), "body": "unposted"}),
    ("IC:student_unposted", "s2_pid", IC, lambda e: {"submissionId": s(e["manual_sub_id"]), "body": "student on unposted"}),
    ("IC:missing", "teacher_pid", IC, lambda e: {"submissionId": "999999999", "body": "x"}),
]

def first_diff(a, b, path="$"):
    if type(a) is not type(b):
        return f"{path}: {json.dumps(a)[:200]} != {json.dumps(b)[:200]}"
    if isinstance(a, dict):
        for k in list(a.keys()) + [k for k in b.keys() if k not in a]:
            if k not in a or k not in b:
                return f"{path}.{k}: missing on one side"
            d = first_diff(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        if list(a.keys()) != list(b.keys()):
            return f"{path}: key order {list(a.keys())} != {list(b.keys())}"
        return None
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: len {len(a)} != {len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_diff(x, y, f"{path}[{i}]")
            if d:
                return d
        return None
    return None if a == b else f"{path}: {json.dumps(a)[:200]} != {json.dumps(b)[:200]}"


ok = bad = 0
for label, who, op, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], op, vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], op, vfn(u_env))
    rn, un = normalize(rb, r_env), normalize(ub, u_env)
    if rs != us or rn != un:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  FIRST:", first_diff(rn, un))
    else:
        ok += 1
        print(f"OK   {label} ({rs}) {json.dumps(rn)[:160]}")
print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
