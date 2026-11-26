#!/usr/bin/env python3
"""Parity for API assignment create/update with harmless EditView complex params.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON NOW"""
import json, sys, urllib.error, urllib.request

rails, rust, fx, now = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]

def send(base, method, path, who, payload):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Content-Type": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    data = json.dumps(payload).encode("utf-8")
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
        return r.status, json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw

def norm(obj):
    if not isinstance(obj, dict):
        return obj
    d = dict(obj)
    for k in (
        "id",
        "position",
        "created_at",
        "updated_at",
        "html_url",
        "submissions_download_url",
        "speed_grader_url",
        "lti_context_id",
        "secure_params",
    ):
        if k in d and d[k] is not None:
            d[k] = f"<{k}>"
    return d

cid = fx["course_id"]
agid = fx["ag_id"]
cases = [
    ("create_peer_review_inactive", "POST", f"/api/v1/courses/{cid}/assignments", f"/api/v1/courses/{cid}/assignments", "teacher", {
        "assignment": {
            "name": "EditView Create PR Off",
            "assignment_group_id": agid,
            "points_possible": 15,
            "submission_types": ["online_text_entry"],
            "peer_reviews": False,
            "peer_review": {"points_possible": 0, "grading_type": "points"},
            "notify_of_update": True,
            "published": True,
        }
    }),
    ("update_peer_review_inactive", "PUT", f"/api/v1/courses/{cid}/assignments/{fx['asg_rails']}", f"/api/v1/courses/{cid}/assignments/{fx['asg_rust']}", "teacher", {
        "assignment": {
            "name": "EditView Updated",
            "points_possible": 20,
            "peer_reviews": False,
            "peer_review": {"points_possible": 0, "grading_type": "points"},
            "notify_of_update": True,
        }
    }),
    ("student_create_refused", "POST", f"/api/v1/courses/{cid}/assignments", f"/api/v1/courses/{cid}/assignments", "student", {
        "assignment": {"name": "Nope", "peer_reviews": False, "peer_review": {"points_possible": 0}}
    }),
    ("student_update_refused", "PUT", f"/api/v1/courses/{cid}/assignments/{fx['asg_rails']}", f"/api/v1/courses/{cid}/assignments/{fx['asg_rust']}", "student", {
        "assignment": {"name": "Nope", "peer_reviews": False, "peer_review": {"points_possible": 0}}
    }),
]

ok = 0
for name, method, p_rails, p_rust, who, payload in cases:
    sx, bx = send(rails, method, p_rails, who, payload)
    sy, by = send(rust, method, p_rust, who, payload)
    nx, ny = norm(bx), norm(by)
    if sx == sy and nx == ny:
        ok += 1
    else:
        print(f"DIFF {name}: status {sx}/{sy}")
        if isinstance(nx, dict) and isinstance(ny, dict):
            for k in sorted(set(nx) | set(ny)):
                if nx.get(k) != ny.get(k):
                    print(f"  [{k}] rails={nx.get(k)!r} rust={ny.get(k)!r}")
        else:
            print(f"  rails={str(nx)[:300]}\n  rust ={str(ny)[:300]}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
