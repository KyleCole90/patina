#!/usr/bin/env python3
"""Gate 1 HTTP parity for the UpdateSubmissionScore (twin fixtures)."""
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
DOCS = {"UpdateSubmissionScore": open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "score_doc.graphql")).read()}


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
            if re.fullmatch(r"(teacher|s1|s2) [ru]", x):
                return x[:-1] + "<side>"
            x = re.sub(r"\b(teacher|s1|s2) [ru]\b", r"\1 <side>", x)
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


US = "UpdateSubmissionScore"
s = str
cases = [
    ("US:plain_submitted", "teacher_pid", US, lambda e: {"submissionId": s(e["p_s1"]), "score": 7}),
    ("US:plain_unsubmitted", "teacher_pid", US, lambda e: {"submissionId": s(e["p_s2"]), "score": 5}),
    ("US:plain_rescore", "teacher_pid", US, lambda e: {"submissionId": s(e["p_s1"]), "score": 9}),
    ("US:ck_reply_to_topic", "teacher_pid", US, lambda e: {"submissionId": s(e["rtt_s1"]), "score": 4}),
    ("US:ck_reply_to_entry", "teacher_pid", US, lambda e: {"submissionId": s(e["rte_s2"]), "score": 3}),
    ("US:ck_unsubmitted", "teacher_pid", US, lambda e: {"submissionId": s(e["rte_s1"]), "score": 2}),
    ("US:student_refused", "s1_pid", US, lambda e: {"submissionId": s(e["p_s2"]), "score": 1}),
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
