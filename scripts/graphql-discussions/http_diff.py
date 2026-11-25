#!/usr/bin/env python3
"""HTTP parity diff for Wave 5 graphql-discussions operations (POST /api/graphql).

Usage:
  http_diff.py RAILS_URL RUST_URL SETUP_JSON
"""
import json
import os
import sys
import urllib.error
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
docs = json.load(open(os.path.join(os.path.dirname(__file__), "docs.json")))

HEADERS = ["content-type"]

PSEUDONYMS = {
    "teacher": setup["teacher_pseudonym_id"],
    "student": setup["student_pseudonym_id"],
    "student2": setup["student2_pseudonym_id"],
    "outsider": setup["outsider_pseudonym_id"],
    None: None,
}


def post_gql(base, who, op_name, query, variables):
    h = {
        "Host": "www.example.com",
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
    }
    pid = PSEUDONYMS[who]
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    payload = json.dumps({
        "operationName": op_name,
        "query": query,
        "variables": variables,
    }).encode()
    req = urllib.request.Request(base + "/api/graphql", data=payload, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def diff_json(a, b, path="$"):
    diffs = []
    if type(a) != type(b):
        diffs.append(f"{path}: type rails={type(a).__name__}({a!r}) rust={type(b).__name__}({b!r})")
        return diffs
    if isinstance(a, dict):
        ka, kb = list(a.keys()), list(b.keys())
        if set(ka) != set(kb):
            missing = [k for k in ka if k not in b]
            extra = [k for k in kb if k not in a]
            diffs.append(f"{path}: keys missing={missing} extra={extra}")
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


def compare(label, a, b, normalize_fn=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ba, bb = a[2], b[2]
    if normalize_fn:
        ba, bb = normalize_fn(ba), normalize_fn(bb)
    if a[0] == 500 and b[0] == 500:
        # Rails generates a fresh auto-increment error_report_id per 500 response.
        try:
            ja, jb = json.loads(ba), json.loads(bb)
            if isinstance(ja, dict) and isinstance(jb, dict) and "error_report_id" in ja and "error_report_id" in jb:
                ja["error_report_id"] = "<id>"
                jb["error_report_id"] = "<id>"
                ba, bb = json.dumps(ja).encode(), json.dumps(jb).encode()
        except ValueError:
            pass
    if ba != bb:
        try:
            ja, jb = json.loads(ba), json.loads(bb)
            d = diff_json(ja, jb)
            if d:
                problems.extend(d[:12])
            else:
                problems.append("json equal but bytes differ")
        except ValueError:
            problems.append(f"non-json differs: rails={ba[:200]!r} rust={bb[:200]!r}")
    return problems


d_basic = str(setup["d_basic_id"])
d_graded = str(setup["d_graded_id"])
d_unpub = str(setup["d_unpub_id"])
ann = str(setup["ann_id"])
d_initial = str(setup["d_initial_id"])
d_group_root = str(setup["d_group_root_id"])
d_group_child = str(setup["d_group_child_id"])
d_section = str(setup["d_section_id"])
e1 = str(setup["e1_id"])
e2 = str(setup["e2_id"])
e3 = str(setup["e3_id"])
sid = str(setup["student_id"])

cases = []

# 1. GetDiscussionQuery (plain + apollo + pin_apollo)
for variant_key in ["GetDiscussionQuery_plain", "GetDiscussionQuery_apollo", "GetDiscussionQuery_pin_apollo"]:
    q = docs[variant_key]
    for who in ["teacher", "student", "outsider", None]:
        cases.append((
            f"{variant_key}:{who}:basic",
            who,
            "GetDiscussionQuery",
            q,
            {"discussionID": d_basic, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None},
        ))

q_disc = docs["GetDiscussionQuery_apollo"]
cases.extend([
    ("GetDiscussionQuery:teacher:basic_paginated", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_basic, "page": None, "perPage": 1, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:basic_page2", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_basic, "page": "MQ", "perPage": 1, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:basic_search", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_basic, "page": None, "perPage": 20, "searchTerm": "Teacher", "rootEntries": False, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student:basic_unread", "student", "GetDiscussionQuery", q_disc,
     {"discussionID": d_basic, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": False, "userSearchId": None, "filter": "unread", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:basic_deleted", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_basic, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": False, "userSearchId": None, "filter": "deleted", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:basic_user_search", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_basic, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": False, "userSearchId": sid, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:graded", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_graded, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student:graded", "student", "GetDiscussionQuery", q_disc,
     {"discussionID": d_graded, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:unpub", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_unpub, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student:unpub_refused", "student", "GetDiscussionQuery", q_disc,
     {"discussionID": d_unpub, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:ann", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": ann, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student:ann", "student", "GetDiscussionQuery", q_disc,
     {"discussionID": ann, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:initial_post", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_initial, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student:initial_post_gated", "student", "GetDiscussionQuery", q_disc,
     {"discussionID": d_initial, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:group_root", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_group_root, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student:group_child", "student", "GetDiscussionQuery", q_disc,
     {"discussionID": d_group_child, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:section", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": d_section, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student:section_allowed", "student", "GetDiscussionQuery", q_disc,
     {"discussionID": d_section, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:student2:section_refused", "student2", "GetDiscussionQuery", q_disc,
     {"discussionID": d_section, "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
    ("GetDiscussionQuery:teacher:missing", "teacher", "GetDiscussionQuery", q_disc,
     {"discussionID": "9999999", "page": None, "perPage": 20, "searchTerm": None, "rootEntries": True, "userSearchId": None, "filter": "all", "unreadBefore": None}),
])

# 2. GetDiscussionTopicForEdit (plain + apollo)
for variant_key in ["GetDiscussionTopicForEdit_plain", "GetDiscussionTopicForEdit_apollo"]:
    q = docs[variant_key]
    for who in ["teacher", "student", "outsider", None]:
        cases.append((f"{variant_key}:{who}:basic", who, "GetDiscussionTopicForEdit", q, {"discussionTopicId": d_basic}))

q_edit = docs["GetDiscussionTopicForEdit_apollo"]
for label, tid in [("graded", d_graded), ("unpub", d_unpub), ("ann", ann), ("group_root", d_group_root), ("section", d_section), ("missing", "9999999")]:
    cases.append((f"GetDiscussionTopicForEdit:teacher:{label}", "teacher", "GetDiscussionTopicForEdit", q_edit, {"discussionTopicId": tid}))

# 3. GetDiscussionSubentriesQuery (plain + apollo)
for variant_key in ["GetDiscussionSubentriesQuery_plain", "GetDiscussionSubentriesQuery_apollo"]:
    q = docs[variant_key]
    for who in ["teacher", "student", "outsider", None]:
        cases.append((f"{variant_key}:{who}:e1", who, "GetDiscussionSubentriesQuery", q,
                      {"discussionEntryID": e1, "after": None, "before": None, "first": 10, "last": None, "relativeEntryId": None, "includeRelativeEntry": None, "beforeRelativeEntry": None}))

q_sub = docs["GetDiscussionSubentriesQuery_apollo"]
cases.append(("GetDiscussionSubentriesQuery:teacher:nested_e3", "teacher", "GetDiscussionSubentriesQuery", q_sub,
              {"discussionEntryID": e3, "after": None, "before": None, "first": 10, "last": None, "relativeEntryId": None, "includeRelativeEntry": None, "beforeRelativeEntry": None}))
cases.append(("GetDiscussionSubentriesQuery:teacher:missing", "teacher", "GetDiscussionSubentriesQuery", q_sub,
              {"discussionEntryID": "9999999", "after": None, "before": None, "first": 10, "last": None, "relativeEntryId": None, "includeRelativeEntry": None, "beforeRelativeEntry": None}))

# 4. GetDiscussionEntryAllRootEntriesQuery (plain + apollo)
for variant_key in ["GetDiscussionEntryAllRootEntriesQuery_plain", "GetDiscussionEntryAllRootEntriesQuery_apollo"]:
    q = docs[variant_key]
    for who in ["teacher", "student", "outsider", None]:
        cases.append((f"{variant_key}:{who}:e1", who, "GetDiscussionEntryAllRootEntriesQuery", q, {"discussionEntryID": e1}))

q_all = docs["GetDiscussionEntryAllRootEntriesQuery_apollo"]
cases.append(("GetDiscussionEntryAllRootEntriesQuery:teacher:non_root_e3", "teacher", "GetDiscussionEntryAllRootEntriesQuery", q_all, {"discussionEntryID": e3}))
cases.append(("GetDiscussionEntryAllRootEntriesQuery:teacher:missing", "teacher", "GetDiscussionEntryAllRootEntriesQuery", q_all, {"discussionEntryID": "9999999"}))

same = diffs = 0
for label, who, op, q, v in cases:
    a = post_gql(rails, who, op, q, v)
    b = post_gql(rust, who, op, q, v)
    probs = compare(label, a, b)
    if probs:
        diffs += 1
        print(f"DIFF {label}")
        for p in probs:
            print(f"  {p}")
    else:
        same += 1

print(f"SUMMARY: {same}/{same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs > 0 else 0)
