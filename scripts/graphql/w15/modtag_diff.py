#!/usr/bin/env python3
"""Gate 1 parity for CreateDiscussionEntry on module topics (wave 15)."""
import base64
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
import json
import os
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../graphql-discussions/docs_mutations.json")))

TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


SERVED = []


def gql_post(base_url, pid, op, doc_key, variables):
    body = json.dumps({
        "operationName": op,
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
            SERVED.append(rust_served(r.headers))
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        SERVED.append(False)
        return e.code, json.loads(e.read().decode())


def normalize(obj, env, created_ids):
    id_map = {str(v): f"<{k}>" for k, v in env.items() if isinstance(v, int)}
    relay_map = {}
    for ty in ("DiscussionEntry", "DiscussionTopic", "Discussion", "User", "Attachment", "File", "DiscussionEntryVersion", "AnonymousUser"):
        for k, v in env.items():
            if isinstance(v, int):
                relay_map[base64.b64encode(f"{ty}-{v}".encode()).decode()] = f"<relay:{ty}:{k}>"
        for idx, cid in enumerate(created_ids):
            relay_map[base64.b64encode(f"{ty}-{cid}".encode()).decode()] = f"<relay:{ty}:new_{idx}>"

    def walk(x, key=None):
        if isinstance(x, dict):
            return {k: walk(v, k) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(v, key) for v in x]
        if isinstance(x, str):
            if TS_RE.match(x):
                return "<TS>"
            if x in relay_map:
                return relay_map[x]
            if key in ("_id", "rootEntryId", "parentId") and x in id_map:
                return id_map[x]
            if key == "_id" and x.isdigit() and int(x) in created_ids:
                return f"<new_{created_ids.index(int(x))}>"
            if key == "id":
                try:
                    dec = base64.b64decode(x).decode()
                    if "-" in dec:
                        ty, raw = dec.split("-", 1)
                        if raw.isdigit() and int(raw) in created_ids:
                            return f"<relay:{ty}:new_{created_ids.index(int(raw))}>"
                        if ty == "DiscussionEntryVersion":
                            return f"<relay:{ty}:DYNAMIC>"
                except Exception:
                    pass
            if key == "message":
                s = x
                for k in ("teacher_id", "student_id"):
                    s = s.replace(f'data-mention="{env[k]}"', f'data-mention="<{k}>"')
                return s
            if key in ("htmlUrl", "url"):
                s = x
                for k in ("course_id", "teacher_id", "student_id"):
                    s = s.replace(f"/{env[k]}/", f"/<{k}>/").replace(f"/{env[k]}", f"/<{k}>")
                s = re.sub(r"verifier=[A-Za-z0-9_-]+", "verifier=<VER>", s)
                s = re.sub(r"location=discussion_entry_\d+", "location=discussion_entry_<NEW>", s)
                return s
            return x
        return x

    return walk(obj)


def collect_new_ids(resp):
    ids = []
    de = ((resp.get("data") or {}).get("createDiscussionEntry") or {}).get("discussionEntry")
    if isinstance(de, dict):
        if de.get("_id") and str(de["_id"]).isdigit():
            ids.append(int(de["_id"]))
        for v in de.get("discussionEntryVersions") or []:
            if v.get("_id") and str(v["_id"]).isdigit():
                ids.append(int(v["_id"]))
    return ids


OP = "CreateDiscussionEntry"
cases = [
    ("student:graded_no_module", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["loose_topic_id"]), "message": "<p>loose reply</p>"}),
    ("student:graded_module_contribute", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["graded_topic_id"]), "message": "<p>graded module reply</p>"}),
    ("student:plain_module_contribute", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["plain_id"]), "message": "<p>plain module reply</p>"}),
    ("student:view_only_requirement", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["view_id"]), "message": "<p>view module reply</p>"}),
    ("teacher:graded_module_root", "teacher_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["graded_topic_id"]), "message": "<p>teacher reply</p>"}),
]

ok = bad = 0
for label, who, dk, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], OP, dk, vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], OP, dk, vfn(u_env))
    rn = normalize(rb, r_env, collect_new_ids(rb))
    un = normalize(ub, u_env, collect_new_ids(ub))
    if rs != us or rn != un:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        print("  RAILS:", json.dumps(rn, sort_keys=True))
        print("  RUST :", json.dumps(un, sort_keys=True))
    else:
        ok += 1
        print(f"OK   {label} ({rs}, {'rust' if SERVED[-1] else 'proxied'})")

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
