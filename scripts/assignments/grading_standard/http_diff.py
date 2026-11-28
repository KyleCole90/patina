#!/usr/bin/env python3
"""Parity for assignment API creates and updates that set grading standards.
Writes go to twin courses ("rails" to Rails, "rust" to Rust), compared with ids swapped.
Usage: http_diff.py RAILS RUST FIXTURES_JSON"""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

def send(base, method, path, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(fx["teacher"]), "Content-Type": "application/x-www-form-urlencoded"}
    data = urllib.parse.urlencode(body, doseq=True).encode()
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

created = {"rails": {}, "rust": {}}
def norm(side, text):
    try:
        body = json.loads(text)
    except ValueError:
        return text
    ids = {v: f"<{k}>" for k, v in fx[side].items()}
    ids.update({v: f"<{k}>" for k, v in created[side].items()})
    def walk(v, key=None):
        if isinstance(v, dict):
            return {k: walk(x, k) for k, x in v.items()}
        if isinstance(v, list):
            return [walk(x) for x in v]
        if isinstance(v, int) and not isinstance(v, bool) and v in ids:
            return ids[v]
        if isinstance(v, str):
            if key in ("created_at", "updated_at"):
                return "T"
            if key in ("secure_params", "lti_context_id"):
                return "X"
            for n, name in ids.items():
                v = re.sub(rf"\b{n}\b", name, v)
        return v
    return walk(body)

def fdiff(a, b, p=""):
    if isinstance(a, dict) and isinstance(b, dict):
        return [d for k in sorted(set(a) | set(b)) for d in fdiff(a.get(k), b.get(k), f"{p}.{k}")]
    return [] if a == b else [f"{p}: rails={str(a)[:100]} rust={str(b)[:100]}"]

cases = [
    ("create letter_grade", "POST", "/api/v1/courses/{course}/assignments", "letter",
     {"assignment[name]": "Letter", "assignment[grading_type]": "letter_grade", "assignment[points_possible]": "10"}),
    ("create gpa_scale with standard", "POST", "/api/v1/courses/{course}/assignments", "gpa",
     {"assignment[name]": "GPA", "assignment[grading_type]": "gpa_scale", "assignment[grading_standard_id]": "{standard}"}),
    ("create unknown standard", "POST", "/api/v1/courses/{course}/assignments", "unknown",
     {"assignment[name]": "Unknown", "assignment[grading_type]": "letter_grade", "assignment[grading_standard_id]": "999999999"}),
    ("update set standard", "PUT", "/api/v1/courses/{course}/assignments/{asg}", None,
     {"assignment[grading_type]": "letter_grade", "assignment[grading_standard_id]": "{standard}"}),
    ("update unknown keeps", "PUT", "/api/v1/courses/{course}/assignments/{gpa}", None,
     {"assignment[grading_standard_id]": "999999999"}),
    ("update clear standard", "PUT", "/api/v1/courses/{course}/assignments/{asg}", None,
     {"assignment[grading_standard_id]": ""}),
    ("update to gpa_scale", "PUT", "/api/v1/courses/{course}/assignments/{letter}", None,
     {"assignment[grading_type]": "gpa_scale"}),
]
ok = n = 0
for name, method, path, save_as, body in cases:
    res = {}
    for side, base in (("rails", rails), ("rust", rust)):
        f = {**fx[side], **created[side]}
        st, txt = send(base, method, path.format(**f), {k: v.format(**f) for k, v in body.items()})
        if save_as and st == 201:
            created[side][save_as] = json.loads(txt)["id"]
        res[side] = (st, norm(side, txt))
    n += 1
    ra, rb = res["rails"], res["rust"]
    if ra == rb:
        ok += 1
        print(f"ok   {name} ({ra[0]})")
    else:
        print(f"DIFF {name}\n  " + ("; ".join(fdiff(ra[1], rb[1])[:8]) if ra[0] == rb[0] else f"status {ra[0]}/{rb[0]}"))
print(f"{ok} of {n} identical")
sys.exit(0 if ok == n else 1)
