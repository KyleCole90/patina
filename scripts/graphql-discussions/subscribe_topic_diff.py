#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for subscribeToDiscussionTopic."""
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
DOCS = json.load(open(os.path.join(os.path.dirname(__file__), "docs_mutations.json")))
TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")


def gql_post(base_url, pid, doc_key, variables):
    body = json.dumps({
        "operationName": "subscribeToDiscussionTopic",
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
    for ty in ("Discussion", "DiscussionTopic", "DiscussionTopicParticipant", "User", "Section"):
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
            if key in ("_id", "contextId") and x in id_map:
                return id_map[x]
            if key == "id":
                try:
                    dec = base64.b64decode(x).decode()
                    if dec.split("-")[0] in ("DiscussionTopicParticipant", "DiscussionParticipant", "Section"):
                        return f"<relay:{dec.split('-')[0]}>"
                except Exception:
                    pass
            if key == "_id" and x.isdigit():
                return "<id>"
            if key == "htmlUrl":
                s = x
                for k in ("course_id", "teacher_id", "student_id", "outsider_id"):
                    s = s.replace(f"/{env[k]}/", f"/<{k}>/").replace(f"/{env[k]}", f"/<{k}>")
                return s
            return x
        return x

    return walk(obj)


cases = [
    ("student_sub_apollo", "student_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": True}),
    ("student_sub_again", "student_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": True}),
    ("student_unsub_apollo", "student_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": False}),
    ("student_unsub_plain", "student_pid", "subscribeToDiscussionTopic_plain",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": False}),
    ("teacher_unsub_own", "teacher_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": False}),
    ("teacher_resub_own", "teacher_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": True}),
    ("student_held_refused", "student_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["held_id"]), "subscribed": True}),
    ("student_held_unsub", "student_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["held_id"]), "subscribed": False}),
    ("student_ann_sub", "student_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["ann_id"]), "subscribed": True}),
    ("student_relay_id", "student_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": base64.b64encode(f"Discussion-{e['topic_id']}".encode()).decode(), "subscribed": True}),
    ("outsider_refused", "outsider_pid", "subscribeToDiscussionTopic_apollo",
     lambda e: {"discussionTopicId": str(e["topic_id"]), "subscribed": True}),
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
