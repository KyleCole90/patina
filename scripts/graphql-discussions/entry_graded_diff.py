#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for Wave 11 CreateDiscussionEntry fallbacks."""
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
DOCS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "docs_mutations.json")))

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
                for k in ("teacher_id", "student_id", "student2_id", "student3_id", "student4_id"):
                    s = s.replace(f'data-mention="{env[k]}"', f'data-mention="<{k}>"')
                return s
            if key in ("htmlUrl", "url"):
                s = x
                for k in ("course_id", "teacher_id", "student_id", "student2_id", "student3_id", "student4_id", "student2_att_id", "student_att_id", "student4_att_id", "g_child_id", "ck_id", "ck_e1_id"):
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


def sort_subs(resp):
    """Allowed difference: Rails lists mySubAssignmentSubmissions with no
    ORDER BY (heap order); compare it sorted by tag, submission ids masked."""
    try:
        subs = resp["data"]["createDiscussionEntry"]["mySubAssignmentSubmissions"]
    except (KeyError, TypeError):
        return resp
    if isinstance(subs, list):
        for x in subs:
            x["_id"] = x["id"] = "<sub>"
        subs.sort(key=lambda x: x.get("subAssignmentTag") or "")
    return resp


OP = "CreateDiscussionEntry"
cases = [
    ("student:mention_reply", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]),
        "parentEntryId": str(e["e1_id"]),
        "message": f'<p><span class="mceNonEditable mention" data-mention="{e["teacher_id"]}">@teacher</span> replying to teacher</p>',
    }),
    ("student:script_sanitize", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]),
        "message": '<p>Safe <strong>bold</strong><script>alert(1)</script> &amp; text</p>',
    }),
    ("student:rich_html_link", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["topic_id"]),
        "message": '<p><a href="https://example.org/docs" target="_blank">Docs</a><br>Line 2</p>',
    }),
    ("student:post_first_root", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["post_first_id"]),
        "message": "<p>My initial post</p>",
    }),
    ("student:topic_with_attachment_root", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["with_att_topic_id"]),
        "message": "<p>Root on attached topic</p>",
    }),
    ("teacher:graded_topic_root", "teacher_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["graded_topic_id"]),
        "message": "<p>Teacher comment on graded discussion</p>",
    }),
    ("student2:graded_repeat_with_att", "student2_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["graded_topic_id"]),
        "message": "<p>Second graded reply with file</p>",
        "fileId": str(e["student2_att_id"]),
    }),
    ("student:graded_first_sub_with_att", "student_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["graded_topic_id"]),
        "message": "<p>First graded submission with file</p>",
        "fileId": str(e["student_att_id"]),
    }),
    ("student2:ck_reply_to_topic", "student2_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["ck_id"]), "message": "<p>ck root</p>"}),
    ("student2:ck_reply_1", "student2_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["ck_id"]), "parentEntryId": str(e["ck_e1_id"]), "message": "<p>ck reply 1</p>"}),
    ("student2:ck_reply_2", "student2_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["ck_id"]), "parentEntryId": str(e["ck_e1_id"]), "message": "<p>ck reply 2</p>"}),
    ("student3:group_child_first", "student3_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["g_child_id"]),
        "message": "<p>Group first post</p>",
    }),
    ("student4:group_child_with_att", "student4_pid", OP + "_apollo", lambda e: {
        "discussionTopicId": str(e["g_child_id"]),
        "message": "<p>Group post with file</p>",
        "fileId": str(e["student4_att_id"]),
    }),
]

ok = bad = 0
for label, who, dk, vfn in cases:
    r_env, u_env = SETUP["rails"], SETUP["rust"]
    rs, rb = gql_post(RAILS_URL, r_env[who], OP, dk, vfn(r_env))
    us, ub = gql_post(RUST_URL, u_env[who], OP, dk, vfn(u_env))
    rb, ub = sort_subs(rb), sort_subs(ub)
    rn = normalize(rb, r_env, collect_new_ids(rb))
    un = normalize(ub, u_env, collect_new_ids(ub))
    if rs != us or rn != un:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us}")
        def paths(x, p=""):
            if isinstance(x, dict):
                for k, v in x.items():
                    yield from paths(v, f"{p}.{k}")
            elif isinstance(x, list):
                for i, v in enumerate(x):
                    yield from paths(v, f"{p}[{i}]")
            else:
                yield p, x
        pa, pb = dict(paths(rn)), dict(paths(un))
        for k in sorted(set(pa) | set(pb)):
            if pa.get(k, "<missing>") != pb.get(k, "<missing>"):
                print(f"  {k}: rails={pa.get(k, '<missing>')!r} rust={pb.get(k, '<missing>')!r}")
    else:
        ok += 1
        print(f"OK   {label} ({rs})")

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
