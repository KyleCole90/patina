#!/usr/bin/env python3
"""Parity diff for ContextModulesApiController#create and #update.
Usage: api_modules_write_diff.py RAILS_URL RUST_URL SETUP_JSON"""

import json
import re
import sys
import urllib.error
import urllib.request

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))


def send(base, path, pid, body, method="PUT"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(pid),
        "Content-Type": "application/json",
        "Accept": "application/json",
    }
    req = urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
        return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()


def norm(o, c_id):
    if isinstance(o, dict):
        out = {}
        for k, v in o.items():
            if k in ("id", "created_at", "updated_at"):
                out[k] = "<N>"
            elif k == "prerequisite_module_ids":
                out[k] = [f"<M{i}>" for i in range(len(v))] if isinstance(v, list) else v
            elif k == "publish_warning_items" and isinstance(v, list):
                out[k] = [{**x, "id": "<N>"} for x in v]
            else:
                out[k] = norm(v, c_id)
        return out
    if isinstance(o, list):
        return [norm(x, c_id) for x in o]
    if isinstance(o, str):
        v = re.sub(r"/courses/" + str(c_id) + r"\b", "/courses/<C>", o)
        v = re.sub(r"/modules/\d+", "/modules/<M>", v)
        return v
    return o


def run(label, pair, method, path_fn, who, body_fn):
    ca, cb = (s["a"], s["b"]) if pair == "std" else (s["ha"], s["hb"])
    pa = s["teacher_a_pid"] if who == "teacher" else s["student_pid"]
    pb = s["teacher_b_pid"] if who == "teacher" else s["student_pid"]
    a = send(rails, path_fn(ca), pa, body_fn(ca), method=method)
    b = send(rust, path_fn(cb), pb, body_fn(cb), method=method)
    try:
        ja, jb = norm(json.loads(a[2]), ca["course"]), norm(json.loads(b[2]), cb["course"])
    except ValueError:
        ja, jb = a[2], b[2]
    if a[0] == b[0] and a[1] == b[1] and ja == jb:
        return True
    print(f"DIFF {label}\n  rails {a[0]} {a[1]} {str(ja)[:800]}\n  rust  {b[0]} {b[1]} {str(jb)[:800]}")
    return False


cases = [
    ("create_complex", "std", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules", "teacher",
     lambda c: {"module": {"name": "Created Complex", "unlock_at": "2027-01-15T12:00:00Z", "position": 2, "require_sequential_progress": True, "prerequisite_module_ids": [c["m1"]], "publish_final_grade": True}}),
    ("create_horizon_req_count", "hor", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules", "teacher",
     lambda c: {"module": {"name": "Horizon Mod", "requirement_count": 2}}),
    ("create_student_refused", "std", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules", "student",
     lambda c: {"module": {"name": "Nope"}}),
    ("update_attrs", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"name": "Mod 1 Renamed", "unlock_at": "2027-02-01T10:00:00Z", "require_sequential_progress": True}}),
    ("update_position", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"position": 3}}),
    ("update_position_back", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"position": 1}}),
    ("update_prereqs_set", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}", "teacher",
     lambda c: {"module": {"prerequisite_module_ids": [c["m1"]]}}),
    ("update_prereqs_keep", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}", "teacher",
     lambda c: {"module": {"name": "Mod 2 Renamed"}}),
    ("update_prereqs_clear", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}", "teacher",
     lambda c: {"module": {"prerequisite_module_ids": ""}}),
    ("update_pub_skip_tags", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"published": "1", "skip_content_tags": "true"}}),
    ("update_pub_with_tags", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"published": "1"}}),
    ("update_pub_warning", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m3']}", "teacher",
     lambda c: {"module": {"published": "1"}}),
    ("update_unpub_skip_tags", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"published": "0", "skip_content_tags": "true"}}),
    ("update_unpub_with_warning", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}", "teacher",
     lambda c: {"module": {"published": "0"}}),
    ("update_horizon_req_count", "hor", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"requirement_count": 3}}),
    ("update_std_req_count_ignored", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "teacher",
     lambda c: {"module": {"requirement_count": 3}}),
    ("update_student_refused", "std", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}", "student",
     lambda c: {"module": {"name": "Nope"}}),
]

same = diffs = 0
for args in cases:
    if run(*args):
        same += 1
    else:
        diffs += 1

print(f"api_modules_write responses: {same}/{same + diffs} identical")
sys.exit(1 if diffs else 0)
