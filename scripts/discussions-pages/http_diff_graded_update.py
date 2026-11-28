#!/usr/bin/env python3
"""Gate 1 for updating a graded topic with `assignment` params: each case PUTs
the same change to Rails (topic a) and Rust (topic b), compares the JSON with
ids normalized, and prints the pairs for the .sh to compare DB rows and versions.
Usage: http_diff_graded_update.py RAILS_URL RUST_URL SETUP_JSON|-"""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]


def put(base, tid, payload):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1",
         "Authorization": "Bearer " + s["teacher"]}
    r = urllib.request.Request(f"{base}/api/v1/courses/{c}/discussion_topics/{tid}", data=json.dumps(payload).encode(), headers=h, method="PUT")
    try:
        resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, json.loads(resp.read() or b"null")


def norm(v, ids):
    t = json.dumps(v)
    for i in ids:
        t = re.sub(rf"\b{i}\b", "0", t)
    t = re.sub(r'"(id|assignment_id|discussion_topic_id|assignment_group_id)": \d+', r'"\1": 0', t)
    t = re.sub(r'G (points|title|publish|due|plain_title|plain_message|add_form|add)( X)? ?[AB]?', 'G', t)
    return strip(json.loads(t))


def strip(v):
    # setup noise: each side's rows were created at different instants and list positions;
    # secure_params is a per-call random JWT
    if isinstance(v, dict):
        return {k: strip(x) for k, x in v.items() if k not in ("position", "created_at", "lti_context_id", "secure_params", "posted_at")}
    if isinstance(v, list):
        return [strip(x) for x in v]
    return v


cases = [
    ("points", {"assignment": {"points_possible": 12}}),
    ("title", {"title": "G title X", "message": "<p>new</p>", "assignment": {"points_possible": 5}}),
    ("publish", {"assignment": {"points_possible": 7, "grading_type": "pass_fail"}}),
    ("due", {"assignment": {"due_at": "2026-12-01T18:00:00Z"}}),
    # no `assignment` params: the topic save only syncs into its assignment
    ("plain_title", {"title": "G plain_title X"}),
    ("plain_message", {"message": "<p>only the message</p>"}),
    # ungraded topics gaining an assignment: bare create, then update_api_assignment
    ("add", {"assignment": {"set_assignment": True, "points_possible": 10}}),
    ("add_form", {"assignment": {"set_assignment": "1", "points_possible": "8", "assignment_group_id": str(s["group_id"]), "grading_type": "points"}}),
]
ok, ids = 0, []
for k, payload in cases:
    ta, tb = s["pairs"][k]
    a, b = put(rails, ta, payload), put(rust, tb, payload)
    pa = [ta] + ([a[1]["assignment_id"]] if isinstance(a[1], dict) and a[1].get("assignment_id") else [])
    pb = [tb] + ([b[1]["assignment_id"]] if isinstance(b[1], dict) and b[1].get("assignment_id") else [])
    same = a[0] == b[0] and norm(a[1], pa) == norm(b[1], pb)
    ok += same
    print("SAME" if same else "DIFF", k, a[0], b[0])
    if not same:
        na, nb = norm(a[1], pa), norm(b[1], pb)
        if isinstance(na, dict) and isinstance(nb, dict):
            for x in sorted(set(na) | set(nb)):
                if na.get(x) != nb.get(x):
                    va, vb = na.get(x), nb.get(x)
                    if isinstance(va, dict) and isinstance(vb, dict):
                        print("   ", x, [(y, va.get(y), vb.get(y)) for y in sorted(set(va) | set(vb)) if va.get(y) != vb.get(y)][:8])
                    else:
                        print("   ", x, str(va)[:200], "|", str(vb)[:200])
        else:
            print("   ", str(a)[:300], "\n   ", str(b)[:300])
    ids.append(f"{ta}:{tb}")
print(f"{ok} of {len(cases)} identical")
print("IDS " + " ".join(ids))
