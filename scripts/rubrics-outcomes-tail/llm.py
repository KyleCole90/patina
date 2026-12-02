#!/usr/bin/env python3
"""Gate 1: Batch 5 — POST /courses/:id/rubrics/llm_criteria & llm_regenerate_criteria."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)

def fetch(base, method, path, pid, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "User-Agent": "gate1"}
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.read().decode("utf-8", "replace")

def norm(d, x):
    x = x if isinstance(x, str) else repr(x)
    if x.startswith("{") or x.startswith("["):
        try:
            x = json.dumps(json.loads(x), sort_keys=True, separators=(",", ":"))
        except Exception:
            pass
    x = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', 'TIME', x)
    keys = sorted(((k, v) for k, v in d.items() if isinstance(v, int)), key=lambda kv: -len(str(kv[1])))
    for k, v in keys:
        x = re.sub(rf'(?<![0-9a-fA-F]){v}(?![0-9a-fA-F])', k.upper(), x)
    x = re.sub(r'"id":\d+', '"id":ID', x)
    x = re.sub(r'/api/v1/progress/\d+', '/api/v1/progress/ID', x)
    return x

sample_criteria = {
    "0": {
        "id": "c1",
        "description": "Thesis",
        "long_description": "Clear thesis",
        "points": 50,
        "ratings": [
            {"id": "r1", "criterion_id": "c1", "description": "Good", "long_description": "", "points": 50},
            {"id": "r2", "criterion_id": "c1", "description": "Bad", "long_description": "", "points": 0},
        ],
    }
}

cases = [
    ("llm_criteria logged out", "POST", "/courses/{course}/rubrics/llm_criteria", None, lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}}),
    ("llm_criteria flag off 403", "POST", "/courses/{course_off}/rubrics/llm_criteria", "t1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a_off"]}}),
    ("llm_criteria student 403", "POST", "/courses/{course}/rubrics/llm_criteria", "s1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}}),
    ("llm_criteria no assoc 403", "POST", "/courses/{course}/rubrics/llm_criteria", "t1p", lambda d: {}),
    ("llm_criteria bad count 400", "POST", "/courses/{course}/rubrics/llm_criteria", "t1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}, "generate_options": {"criteria_count": 9}}),
    ("llm_criteria bad points 400", "POST", "/courses/{course}/rubrics/llm_criteria", "t1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}, "generate_options": {"total_points": 0}}),
    ("llm_criteria teacher ok", "POST", "/courses/{course}/rubrics/llm_criteria", "t1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}, "generate_options": {"criteria_count": 4, "rating_count": 3, "total_points": 100, "use_range": "false"}}),
    ("llm_regen logged out", "POST", "/courses/{course}/rubrics/llm_regenerate_criteria", None, lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}, "criteria": sample_criteria}),
    ("llm_regen student 403", "POST", "/courses/{course}/rubrics/llm_regenerate_criteria", "s1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}, "criteria": sample_criteria}),
    ("llm_regen empty criteria 400", "POST", "/courses/{course}/rubrics/llm_regenerate_criteria", "t1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}}),
    ("llm_regen teacher ok", "POST", "/courses/{course}/rubrics/llm_regenerate_criteria", "t1p", lambda d: {"rubric_association": {"association_type": "Assignment", "association_id": d["a1"]}, "criteria": sample_criteria, "regenerate_options": {"criterion_id": "c1", "additional_user_prompt": "Make clearer"}, "generate_options": {"criteria_count": 4, "rating_count": 3, "total_points": 100}}),
]

n = ok = 0
for label, method, path, who, body_fn in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = dict(s["sides"][side])
        p = path.format(**d)
        body = body_fn(d) if callable(body_fn) else body_fn
        raw = fetch(base, method, p, d[who] if who else None, body)
        res[side] = (raw[0],) + tuple(norm(d, x) if x else x for x in raw[1:])
    n += 1
    same = res["a"] == res["b"]
    ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0])
    if not same:
        for i in range(3):
            a, b = str(res["a"][i]), str(res["b"][i])
            if a != b:
                j = next((j for j in range(min(len(a), len(b))) if a[j] != b[j]), min(len(a), len(b)))
                print(f"  field {i} at {j}\n    rails: {a[max(0, j - 80):j + 260]!r}\n    rust:  {b[max(0, j - 80):j + 260]!r}")
print(f"{ok}/{n} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["a1"])
