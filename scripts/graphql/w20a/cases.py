#!/usr/bin/env python3
"""w20 graphql-a raw-request cases: cases.py rails rust setup.json [filter]
Each case is a raw /api/graphql request (body and content type as given),
sent to Rails then Rust as the fixture user; status and body compared."""
import json, os, re, sys, urllib.request, urllib.error
sys.path.insert(0, "/home/kyle/dev/canvas-lms/rust/scripts")
from served import rust_served
rails, rust, setup = sys.argv[1:4]
flt = sys.argv[4] if len(sys.argv) > 4 else ""
S = json.load(open(setup)); T = json.load(open(setup.replace(".json", "_tz.json")))
SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../crates/web/src/routes/graphql/")
def doc(f, name):
    src = open(SRC + f).read()
    return re.search(r'const ' + name + r': &str = r#"(.*?)"#;', src, re.S).group(1)
RS = doc("ops_wave7.rs", "DOC_READ_STATE_PLAIN"); RA = doc("ops_wave7.rs", "DOC_READ_STATE_APOLLO")
def j(o): return ("application/json", json.dumps(o))
def form(s): return ("application/x-www-form-urlencoded", s)
CASES = [
  ("readstate deleted entry", S["teacher_pid"], j({"operationName": "UpdateDiscussionEntriesReadState", "query": RS, "variables": {"discussionEntryIds": [str(T["dead_entry"])], "read": True}})),
  ("readstate missing entry", S["student_pid"], j({"operationName": "UpdateDiscussionEntriesReadState", "query": RS, "variables": {"discussionEntryIds": ["999999999"], "read": False}})),
  ("readstate deleted entry apollo", S["student_pid"], j({"operationName": "UpdateDiscussionEntriesReadState", "query": RA, "variables": {"discussionEntryIds": [str(T["dead_entry"]), "999999999"], "read": True}})),
  ("readstate relay of another type", S["student_pid"], j({"operationName": "UpdateDiscussionEntriesReadState", "query": RS, "variables": {"discussionEntryIds": ["VXNlci0x"], "read": True}})),
]
T_ = S["teacher_pid"]
for label, body in [
    ("edge no query", {"variables": {}}), ("edge null query", {"query": None}), ("edge empty query", {"query": ""}),
    ("edge blank query", {"query": "  \n "}), ("edge int query", {"query": 5}), ("edge float query", {"query": 5.5}),
    ("edge list query", {"query": ["{ __typename }"]}), ("edge bool query", {"query": True}), ("edge hash query", {"query": {"a": 1}}),
    ("edge string vars obj", {"query": "{ __typename }", "variables": "{\"a\":1}"}), ("edge string vars empty", {"query": "{ __typename }", "variables": ""}),
    ("edge string vars no query", {"variables": "x"}),
    ("edge list vars", {"query": "{ __typename }", "variables": [1, 2]}), ("edge num vars", {"query": "{ __typename }", "variables": 5}),
    ("edge bool vars", {"query": "{ __typename }", "variables": True}), ("edge list vars declared", {"query": "query Q($a: ID) { __typename }", "variables": [1]}),
    ("edge cde string vars", {"operationName": "CreateDiscussionEntry", "query": "{ __typename }", "variables": "{}"}),
    ("edge cde list vars", {"operationName": "CreateDiscussionEntry", "query": "{ __typename }", "variables": [1]}),
    ("edge cs int vars", {"operationName": "CreateSubmission", "query": "{ __typename }", "variables": 5}),
    ("edge cs float vars", {"operationName": "CreateSubmission", "query": "{ __typename }", "variables": 5.5}),
    ("edge cde true vars", {"operationName": "CreateDiscussionEntry", "query": "{ __typename }", "variables": True}),
    ("edge cde false vars", {"operationName": "CreateDiscussionEntry", "query": "{ __typename }", "variables": False}),
    ("edge cde no vars", {"operationName": "CreateDiscussionEntry", "query": "{ __typename }"}),
    ("edge cs null vars", {"operationName": "CreateSubmission", "query": "{ __typename }", "variables": None}),
]:
    CASES.append((label, T_, j(body)))
CASES += [
    ("edge form no query", T_, form("operationName=X")), ("edge form empty query", T_, form("query=")),
    ("edge form string vars", T_, form("query=%7B__typename%7D&variables=%7B%7D")),
    ("edge form list vars", T_, form("query=%7B__typename%7D&variables[]=1")),
]
def send(base, pid, ctype, body):
    h = {"Host": "www.example.com", "Content-Type": ctype, "Accept": "application/json", "X-Canvas-Test-Forgery": "0"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(f"{base}/api/graphql", data=body.encode(), method="POST", headers=h)
    try:
        with urllib.request.urlopen(req, timeout=120) as r: return r.status, r.read().decode(), r.headers
    except urllib.error.HTTPError as e: return e.code, e.read().decode(), e.headers
def norm(b):
    try: v = json.loads(b)
    except Exception: return b
    if isinstance(v, dict) and "error_report_id" in v: v["error_report_id"] = "<id>"
    return json.dumps(v)
ok = bad = served = 0
for label, pid, (ctype, body) in CASES:
    if flt not in label: continue
    rs, rb, _ = send(rails, pid, ctype, body)
    us, ub, uh = send(rust, pid, ctype, body)
    by = rust_served(uh); served += bool(by)
    if rs != us or norm(rb) != norm(ub):
        bad += 1; print(f"DIFF {label} ({'rust' if by else 'rails'}): {rs} vs {us}\n  rails {norm(rb)[:400]}\n  rust  {norm(ub)[:400]}")
    else:
        ok += 1; print(f"OK   {label} ({'rust' if by else 'rails'}) {rs} {norm(rb)[:200]}")
print(f"SUMMARY: {ok}/{ok + bad} identical, {served} served by Rust")
