#!/usr/bin/env python3
"""Gate 1: UpdateDiscussionEntryParticipant reportType (wave 14, twin fixtures from setup_mut.rb)."""
import base64
import json
import os
import re
import sys
import urllib.error
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
docs = json.load(open(os.path.join(os.path.dirname(__file__), "../../graphql-discussions/docs_mutations.json")))

TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
URL_ID_RE = re.compile(r"/(courses|users|groups|files|discussion_topics)/\d+")


def post_gql(base, pid, op_name, query, variables):
    h = {
        "Host": "www.example.com",
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
    }
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    payload = json.dumps({"operationName": op_name, "query": query, "variables": variables}).encode()
    req = urllib.request.Request(base + "/api/graphql", data=payload, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def norm_value(v, key=None):
    if isinstance(v, dict):
        return {k: norm_value(val, k) for k, val in v.items()}
    if isinstance(v, list):
        return [norm_value(x, key) for x in v]
    if isinstance(v, str):
        if TS_RE.match(v):
            return "<TS>"
        if key in ("htmlUrl", "url"):
            return URL_ID_RE.sub(r"/\1/<ID>", v)
        if key in ("_id", "rootEntryId", "parentId") and v.isdigit():
            return "<ID>"
        if key == "id":
            try:
                dec = base64.b64decode(v).decode()
                if "-" in dec:
                    ty, rest = dec.split("-", 1)
                    if rest.isdigit():
                        return f"<RELAY:{ty}>"
            except Exception:
                pass
    return v


def diff_json(a, b, path="$"):
    diffs = []
    if type(a) != type(b):
        diffs.append(f"{path}: type rails={type(a).__name__}({a!r}) rust={type(b).__name__}({b!r})")
        return diffs
    if isinstance(a, dict):
        ka, kb = list(a.keys()), list(b.keys())
        if set(ka) != set(kb):
            diffs.append(f"{path}: keys missing={[k for k in ka if k not in b]} extra={[k for k in kb if k not in a]}")
        for k in ka:
            if k in b:
                diffs.extend(diff_json(a[k], b[k], f"{path}.{k}"))
        if ka != kb and set(ka) == set(kb):
            diffs.append(f"{path}: key order rails={ka} rust={kb}")
    elif isinstance(a, list):
        if len(a) != len(b):
            diffs.append(f"{path}: len rails={len(a)} rust={len(b)}")
        for i, (xa, xb) in enumerate(zip(a, b)):
            diffs.extend(diff_json(xa, xb, f"{path}[{i}]"))
    elif a != b:
        diffs.append(f"{path}: rails={a!r} rust={b!r}")
    return diffs


def run_case(label, who, op_name, doc_key, vars_fn):
    q = docs[doc_key]
    r_env, u_env = setup["rails"], setup["rust"]
    r_pid = None if who is None else r_env[f"{who}_pid"]
    u_pid = None if who is None else u_env[f"{who}_pid"]
    a = post_gql(rails, r_pid, op_name, q, vars_fn(r_env))
    b = post_gql(rust, u_pid, op_name, q, vars_fn(u_env))
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    if a[1].get("content-type") != b[1].get("content-type"):
        problems.append(f"content-type rails={a[1].get('content-type')!r} rust={b[1].get('content-type')!r}")
    try:
        ja = norm_value(json.loads(a[2]))
        jb = norm_value(json.loads(b[2]))
        problems.extend(diff_json(ja, jb)[:12])
    except ValueError:
        if a[2] != b[2]:
            problems.append(f"non-json differs: rails={a[2][:200]!r} rust={b[2][:200]!r}")
    return problems


UP, AP, PL = "UpdateDiscussionEntryParticipant", "UpdateDiscussionEntryParticipant_apollo", "UpdateDiscussionEntryParticipant_plain"
cases = [
    ("Report:student:inappropriate", "student", UP, AP, lambda e: {"discussionEntryId": str(e["e1_id"]), "reportType": "inappropriate"}),
    ("Report:student:same_again", "student", UP, AP, lambda e: {"discussionEntryId": str(e["e1_id"]), "reportType": "inappropriate"}),
    ("Report:student:change_type", "student", UP, AP, lambda e: {"discussionEntryId": str(e["e1_id"]), "reportType": "other"}),
    ("Report:teacher:offensive_with_read", "teacher", UP, AP, lambda e: {"discussionEntryId": str(e["e2_id"]), "read": True, "reportType": "offensive"}),
    ("Report:student:own_entry", "student", UP, AP, lambda e: {"discussionEntryId": str(e["e2_id"]), "reportType": "other"}),
    ("Report:outsider:refused", "outsider", UP, AP, lambda e: {"discussionEntryId": str(e["e1_id"]), "reportType": "other"}),
]

ok = 0
bad = 0
for label, who, op, dk, vfn in cases:
    probs = run_case(label, who, op, dk, vfn)
    if probs:
        bad += 1
        print(f"DIFF {label}")
        for p in probs:
            print(f"  {p}")
    else:
        ok += 1

print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
