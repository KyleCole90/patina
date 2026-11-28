#!/usr/bin/env python3
"""Gate 1 HTTP parity for the CreateConversation / AddConversationMessage (twin fixtures)."""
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
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "inbox_docs.json")))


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
            if re.fullmatch(r"(CV|G|teacher|s1|s2|admin|outsider) [ru]", x):
                return x[:-1] + "<side>"
            return re.sub(r"\d{3,}", "<n>", x)
        return x

    return walk(obj)


CC, AM = "CreateConversation", "AddConversationMessage"
s = str
base = {"attachmentIds": [], "bulkMessage": False, "subject": "", "groupConversation": True}
cases = [
    ("CC:course_teacher_to_students", "teacher_pid", CC, lambda e: dict(base, body="hello friends", contextCode=f"course_{e['course_id']}", recipients=[s(e["s1_id"]), s(e["s2_id"])])),
    ("CC:course_students_context", "teacher_pid", CC, lambda e: dict(base, body="hallo!", contextCode=f"course_{e['course_id']}", recipients=[f"course_{e['course_id']}_students"])),
    ("CC:course_teachers_context", "s1_pid", CC, lambda e: dict(base, body="hallo!", contextCode=f"course_{e['course_id']}", recipients=[f"course_{e['course_id']}_teachers"])),
    ("CC:private_one", "s1_pid", CC, lambda e: dict(base, body="just you", groupConversation=False, contextCode=f"course_{e['course_id']}", recipients=[s(e["teacher_id"])])),
    ("CC:private_batch", "teacher_pid", CC, lambda e: dict(base, body="each of you", groupConversation=False, contextCode=f"course_{e['course_id']}", recipients=[s(e["s1_id"]), s(e["s2_id"])])),
    ("CC:group_context", "s1_pid", CC, lambda e: dict(base, body="group hi", contextCode=f"group_{e['group_id']}", recipients=[s(e["s2_id"])])),
    ("CC:account_admin", "admin_pid", CC, lambda e: dict(base, body="sent to both of you", contextCode=f"account_{e['root_id']}", recipients=[s(e["s1_id"]), s(e["teacher_id"])])),
    ("CC:outsider_refused", "outsider_pid", CC, lambda e: dict(base, body="hack", contextCode=f"course_{e['course_id']}", recipients=[s(e["s1_id"])])),
    ("CC:bulk_fallback", "teacher_pid", CC, lambda e: dict(base, body="bulk", bulkMessage=True, contextCode=f"course_{e['course_id']}", recipients=[f"course_{e['course_id']}_students"])),
    ("AM:reply_all", "teacher_pid", AM, lambda e: {"attachmentIds": [], "body": "everybody", "includedMessages": [s(e["m2_id"]), s(e["m1_id"])], "conversationId": s(e["conv_id"]), "recipients": [s(e["s1_id"]), s(e["s2_id"])]}),
    ("AM:reply_one", "s1_pid", AM, lambda e: {"attachmentIds": [], "body": "just you and me", "includedMessages": [s(e["m1_id"])], "conversationId": s(e["conv_id"]), "recipients": [s(e["teacher_id"])]}),
    ("AM:context_code", "teacher_pid", AM, lambda e: {"attachmentIds": [], "body": "with context", "conversationId": s(e["conv_id"]), "recipients": [s(e["s2_id"])], "contextCode": f"course_{e['course_id']}"}),
    ("AM:outsider_refused", "outsider_pid", AM, lambda e: {"attachmentIds": [], "body": "hack", "conversationId": s(e["conv_id"]), "recipients": [s(e["s1_id"])]}),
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
