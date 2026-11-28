#!/usr/bin/env python3
"""Gate 1 for user-content: assignments_api#show descriptions, Rails vs Rust."""

import difflib
import json
import sys
import urllib.error
import urllib.request

# `secure_params` is a JWT with a fresh random jti on every call.
VOLATILE = {"secure_params"}


def get(base, path, pseudonym):
    headers = {"Host": "www.example.com", "Accept": "application/json",
               "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(base + path, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            status, raw = r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        status, raw = e.code, e.read().decode()
    try:
        body = json.loads(raw.removeprefix("while(1);"))
    except ValueError:
        body = raw
    return status, strip(body)


def strip(v):
    if isinstance(v, dict):
        return {k: strip(x) for k, x in v.items() if k not in VOLATILE}
    if isinstance(v, list):
        return [strip(x) for x in v]
    return v


def main():
    rails, rust, setup = sys.argv[1:4]
    s = json.load(open(setup))
    cid = s["course_id"]
    cases = []
    for name, aid in s["assignments"].items():
        for role in ("teacher", "student"):
            cases.append((f"{name}/{role}", f"/api/v1/courses/{cid}/assignments/{aid}", s["users"][role]))
    first = next(iter(s["assignments"].values()))
    cases.append(("outsider refused", f"/api/v1/courses/{cid}/assignments/{first}", s["users"]["outsider"]))
    cases.append(("no_verifiers", f"/api/v1/courses/{cid}/assignments/{first}?no_verifiers=1", s["users"]["teacher"]))
    sa, st = s["sub_asg_id"], s["student_id"]
    for role in ("teacher", "student"):
        who = s["users"][role]
        cases += [
            (f"assignments index/{role}", f"/api/v1/courses/{cid}/assignments?per_page=50", who),
            (f"assignment_groups/{role}", f"/api/v1/courses/{cid}/assignment_groups.json?include[]=assignments", who),
            (f"course syllabus/{role}", f"/api/v1/courses/{cid}.json?include[]=syllabus_body", who),
            (f"courses syllabus/{role}", "/api/v1/courses.json?include[]=syllabus_body", who),
            (f"submission body/{role}", f"/api/v1/courses/{cid}/assignments/{sa}/submissions/{st}.json", who),
        ]
    tid, eid, gid = s["topic_id"], s["entry_id"], s["group_id"]
    for role in ("teacher", "student"):
        who = s["users"][role]
        cases += [
            (f"topics index/{role}", f"/api/v1/courses/{cid}/discussion_topics", who),
            (f"topic show/{role}", f"/api/v1/courses/{cid}/discussion_topics/{tid}", who),
            (f"replies/{role}", f"/api/v1/courses/{cid}/discussion_topics/{tid}/entries/{eid}/replies", who),
            (f"entries/{role}", f"/api/v1/courses/{cid}/discussion_topics/{tid}/entries", who),
            (f"page show/{role}", f"/api/v1/courses/{cid}/pages/{s['page_url']}", who),
        ]
    cases.append(("endpoints page", f"/api/v1/courses/{cid}/pages/{s['endpoints_url']}", s["users"]["teacher"]))
    cases.append(("group topic/teacher", f"/api/v1/groups/{gid}/discussion_topics/{s['gtopic_id']}", s["users"]["teacher"]))
    ok = 0
    for label, path, who in cases:
        a = get(rails, path, who)
        b = get(rust, path, who)
        if a == b:
            ok += 1
            print(f"PASS {label} ({a[0]})")
            continue
        print(f"FAIL {label} rails={a[0]} rust={b[0]}")
        da = json.dumps(a[1], indent=1).splitlines()
        db = json.dumps(b[1], indent=1).splitlines()
        print("\n".join(list(difflib.unified_diff(da, db, "rails", "rust", lineterm=""))[:40]))
    print(f"{ok}/{len(cases)} identical")
    sys.exit(0 if ok == len(cases) else 1)


main()
