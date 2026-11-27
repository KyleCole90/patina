#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for UpdateDiscussionEntriesReadState (multi-id)."""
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
DOCS = json.load(open(os.path.join(os.path.dirname(__file__), "../../graphql-discussions/docs_mutations.json")))
TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


def gql_post(base_url, pid, doc_key, variables):
    body = json.dumps({
        "operationName": "UpdateDiscussionEntriesReadState",
        "query": DOCS[doc_key],
        "variables": variables,
    }).encode()
    req = urllib.request.Request(
        f"{base_url}/api/graphql",
        data=body,
        method="POST",
        headers={
            "Host": "www.example.com",
            "Content-Type": "application/json",
            "Accept": "application/json",
            "X-Canvas-Test-Reset": "1",
            "X-Canvas-Test-Forgery": "0",
            "X-Canvas-Test-Pseudonym": str(pid),
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode())


def normalize(obj, env):
    id_map = {str(v): f"<{k}>" for k, v in env.items() if isinstance(v, int)}
    relay_map = {}
    for ty in ("DiscussionEntry", "DiscussionTopic", "User"):
        for k, v in env.items():
            if isinstance(v, int):
                relay_map[base64.b64encode(f"{ty}-{v}".encode()).decode()] = f"<relay:{ty}:{k}>"

    def walk(x, key=None):
        if isinstance(x, dict):
            return {k: walk(v, k) for k, v in x.items()}
        if isinstance(x, list):
            items = [walk(v, key) for v in x]
            if key == "discussionEntries":
                items.sort(key=lambda d: d.get("_id", "") if isinstance(d, dict) else "")
            return items
        if isinstance(x, str):
            if TS_RE.match(x):
                return "<TS>"
            if x in relay_map:
                return relay_map[x]
            if key in ("_id", "rootEntryId", "parentId") and x in id_map:
                return id_map[x]
            if key == "htmlUrl":
                s = x
                for k in ("course_id", "teacher_id", "student_id", "outsider_id"):
                    s = s.replace(f"/{env[k]}/", f"/<{k}>/").replace(f"/{env[k]}", f"/<{k}>")
                return s
            return x
        return x

    return walk(obj)


cases = [
    ("multi_mark_read_apollo", "student_pid", "UpdateDiscussionEntriesReadState_apollo",
     lambda e: {"discussionEntryIds": [str(e["e1_id"]), str(e["e2_id"]), str(e["e3_id"])], "read": True}),
    ("multi_mark_unread_plain", "student_pid", "UpdateDiscussionEntriesReadState_plain",
     lambda e: {"discussionEntryIds": [str(e["e2_id"]), str(e["e3_id"])], "read": False}),
    ("outsider_refused", "outsider_pid", "UpdateDiscussionEntriesReadState_apollo",
     lambda e: {"discussionEntryIds": [str(e["e1_id"]), str(e["e2_id"])], "read": True}),
]

ok = bad = 0
for label, pid_key, doc_key, vars_fn in cases:
    rs, rb = gql_post(RAILS_URL, SETUP["rails"][pid_key], doc_key, vars_fn(SETUP["rails"]))
    us, ub = gql_post(RUST_URL, SETUP["rust"][pid_key], doc_key, vars_fn(SETUP["rust"]))
    rn = normalize(rb, SETUP["rails"])
    un = normalize(ub, SETUP["rust"])
    if rs != us or rn != un:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  RAILS:", json.dumps(rn, sort_keys=True))
        print("  RUST :", json.dumps(un, sort_keys=True))
    else:
        ok += 1
        print(f"OK   {label} ({rs})")

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
