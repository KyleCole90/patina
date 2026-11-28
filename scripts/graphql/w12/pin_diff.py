#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for Update/Delete/Restore discussion entry mutations."""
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
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../graphql-discussions/docs_mutations.json")))
TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


def gql_post(base_url, pid, op, doc_key, variables):
    body = json.dumps({"operationName": op, "query": DOCS[doc_key], "variables": variables}).encode()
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
    for ty in ("DiscussionEntry", "DiscussionTopic", "User", "Attachment", "File", "AnonymousUser"):
        for k, v in env.items():
            if isinstance(v, int):
                relay_map[base64.b64encode(f"{ty}-{v}".encode()).decode()] = f"<relay:{ty}:{k}>"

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
            if key == "_id" and x.isdigit():
                return "<ver_id>"
            if key == "id":
                try:
                    dec = base64.b64decode(x).decode()
                    if dec.startswith("DiscussionEntryVersion-"):
                        return "<relay:DiscussionEntryVersion>"
                except Exception:
                    pass
            if key in ("htmlUrl", "url"):
                s = x
                for k in ("course_id", "teacher_id", "student_id", "outsider_id", "s_att_id"):
                    s = s.replace(f"/{env[k]}/", f"/<{k}>/").replace(f"/{env[k]}", f"/<{k}>")
                s = re.sub(r"verifier=[A-Za-z0-9_-]+", "verifier=<VER>", s)
                return re.sub(r"location=discussion_entry_\d+", "location=discussion_entry_<ID>", s)
            return x
        return x

    return walk(obj)


UE = "UpdateDiscussionEntry"
DE = "DeleteDiscussionEntry"
RE = "RestoreDeletedDiscussionEntry"
cases = [
    ("UE:student:edit_msg_apollo", "student_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e2_id"]), "message": "<p>Edited reply</p>", "quotedEntryId": str(e["e1_id"]),
    }),
    ("UE:student:add_attachment", "student_pid", UE, UE + "_plain", lambda e: {
        "discussionEntryId": str(e["e2_id"]), "message": "<p>Edited reply</p>", "fileId": str(e["s_att_id"]),
    }),
    ("UE:student:remove_attachment", "student_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e2_id"]), "removeAttachment": True,
    }),
    ("UE:teacher:pin_thread", "teacher_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e1_id"]), "pinType": "thread",
    }),
    ("UE:teacher:unpin", "teacher_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e1_id"]), "pinType": None,
    }),
    ("UE:teacher:pin_again", "teacher_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e1_id"]), "pinType": "thread",
    }),
    ("UE:teacher:unpin_none", "teacher_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e1_id"]), "pinType": "none",
    }),
    ("UE:student:pin_refused", "student_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e2_id"]), "pinType": "reply",
    }),
    ("UE:student:edit_other_refused", "student_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e1_id"]), "message": "<p>Hack</p>",
    }),
    ("UE:outsider:refused", "outsider_pid", UE, UE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e1_id"]), "message": "<p>Hack</p>",
    }),
    ("DE:student:delete_own", "student_pid", DE, DE + "_apollo", lambda e: {
        "id": str(e["e3_id"]),
    }),
    ("DE:outsider:refused", "outsider_pid", DE, DE + "_apollo", lambda e: {
        "id": str(e["e1_id"]),
    }),
    ("RE:teacher:restore", "teacher_pid", RE, RE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e3_id"]),
    }),
    ("RE:teacher:not_deleted_err", "teacher_pid", RE, RE + "_plain", lambda e: {
        "discussionEntryId": str(e["e3_id"]),
    }),
    ("RE:outsider:refused", "outsider_pid", RE, RE + "_apollo", lambda e: {
        "discussionEntryId": str(e["e3_id"]),
    }),
]

ok = bad = 0
for label, who, op, dk, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], op, dk, vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], op, dk, vfn(u_env))
    rn = normalize(rb, r_env)
    un = normalize(ub, u_env)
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
