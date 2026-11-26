#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for CreateDiscussionEntry (twin fixtures)."""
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
            return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode())


def make_id_map(env):
    """Map fixture-specific IDs and relay IDs to canonical tokens."""
    m = {}
    for k, v in env.items():
        if isinstance(v, int):
            m[str(v)] = f"<{k}>"
    return m


def normalize(obj, env, created_ids):
    """Normalize dynamic created entry/version IDs, fixture IDs, and timestamps."""
    id_map = make_id_map(env)
    # Build relay ID map for known fixture IDs + newly created IDs
    relay_map = {}
    for ty in ("DiscussionEntry", "DiscussionTopic", "Discussion", "User", "Attachment", "File", "DiscussionEntryVersion", "AnonymousUser"):
        for k, v in env.items():
            if isinstance(v, int):
                relay_map[base64.b64encode(f"{ty}-{v}".encode()).decode()] = f"<relay:{ty}:{k}>"
        for idx, cid in enumerate(created_ids):
            relay_map[base64.b64encode(f"{ty}-{cid}".encode()).decode()] = f"<relay:{ty}:new_{idx}>"

    def walk(x, key=None, parent_type=None):
        if isinstance(x, dict):
            pt = x.get("__typename")
            return {k: walk(v, k, pt) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(v, key, parent_type) for v in x]
        if isinstance(x, str):
            if TS_RE.match(x):
                return "<TS>"
            if x in relay_map:
                return relay_map[x]
            if key in ("_id", "rootEntryId", "parentId") and x in id_map:
                return id_map[x]
            if key == "_id" and x.isdigit():
                iv = int(x)
                if iv in created_ids:
                    return f"<new_{created_ids.index(iv)}>"
            if key == "id":
                if parent_type == "AnonymousUser":
                    return "<ANON_ID>"
                try:
                    dec = base64.b64decode(x).decode()
                    if "-" in dec:
                        ty, raw = dec.split("-", 1)
                        if raw.isdigit() and int(raw) in created_ids:
                            return f"<relay:{ty}:new_{created_ids.index(int(raw))}>"
                        if ty in ("DiscussionEntryVersion", "AnonymousUser"):
                            return f"<relay:{ty}:DYNAMIC>"
                except Exception:
                    pass
            if key == "shortName" and x.startswith("Anonymous "):
                return "Anonymous <BASE36>"
            if key == "htmlUrl" or key == "url":
                s = x
                for k in ("course_id", "teacher_id", "student_id", "outsider_id", "att_id"):
                    if k in env:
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
    ("student:root_apollo", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]), "message": "<p>Hello world</p>",
    }),
    ("teacher:root_plain", "teacher_pid", OP + "_plain", lambda e: {
        "discussionTopicId": str(e["topic_id"]), "message": "Plain root reply",
    }),
    ("student:nested_reply", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]), "message": "<p>Nested reply</p>",
        "parentEntryId": str(e["e1_id"]),
    }),
    ("student:quoted_reply", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]), "message": "<p>With quote</p>",
        "parentEntryId": str(e["e1_id"]), "quotedEntryId": str(e["e1_id"]),
    }),
    ("student:with_attachment", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]), "message": "<p>With file</p>",
        "parentEntryId": str(e["e1_id"]), "fileId": str(e["att_id"]),
    }),
    ("student:anonymous_reply", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["anon_topic_id"]), "message": "<p>Secret</p>",
        "isAnonymousAuthor": True,
    }),
    ("student:locked_refused", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["locked_topic_id"]), "message": "<p>Should fail</p>",
    }),
    ("student:attach_refused", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["no_att_topic_id"]), "message": "<p>No attach</p>",
        "fileId": str(e["att_id"]),
    }),
    ("outsider:refused", "outsider_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]), "message": "<p>Intruder</p>",
    }),
    ("student:not_threaded_reply", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["not_threaded_id"]), "message": "<p>Bad thread</p>",
        "parentEntryId": str(e["nt_e1_id"]),
    }),
    ("student:html_sanitize_fallback", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]), "message": "<p>With <script>alert(1)</script> tag</p>",
    }),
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
        print(f"OK   {label} ({rs})")

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
