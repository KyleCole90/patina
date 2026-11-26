#!/usr/bin/env python3
"""Gate 1 for points-based grading standard creation (GradingStandardsApiController#create)."""
import difflib, json, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def encode_form(body):
    pairs = []
    for k, v in body.items():
        if k == "grading_scheme_entry":
            for row in v:
                pairs.append(("grading_scheme_entry[][name]", str(row["name"])))
                pairs.append(("grading_scheme_entry[][value]", str(row["value"])))
        elif isinstance(v, bool):
            pairs.append((k, "true" if v else "false"))
        else:
            pairs.append((k, str(v)))
    return urllib.parse.urlencode(pairs).encode()


def post(base, path, who, body):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": "application/json",
        "Content-Type": "application/x-www-form-urlencoded",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    req = urllib.request.Request(base + path, data=encode_form(body), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read()


def norm(raw):
    d = json.loads(raw)
    if isinstance(d, dict) and "id" in d:
        d = dict(d)
        d["id"] = "ID"
    return d


payload_10 = {
    "title": "Points 10",
    "points_based": True,
    "scaling_factor": 10.0,
    "grading_scheme_entry": [
        {"name": "A", "value": "9"},
        {"name": "B", "value": "8"},
        {"name": "C", "value": "7"},
        {"name": "D", "value": "0"},
    ],
}
payload_4 = {
    "title": "Points 4",
    "points_based": True,
    "scaling_factor": 4.0,
    "grading_scheme_entry": [
        {"name": "Exceeds", "value": "3.5"},
        {"name": "Meets", "value": "2.5"},
        {"name": "Below", "value": "0"},
    ],
}
payload_bad = {
    "title": "Missing Zero",
    "points_based": True,
    "scaling_factor": 10.0,
    "grading_scheme_entry": [{"name": "A", "value": "9"}],
}

reqs = [
    ("admin", f"/api/v1/accounts/{s['root_id']}/grading_standards", payload_10),
    ("teacher", f"/api/v1/courses/{s['course_id']}/grading_standards", payload_4),
    ("teacher", f"/api/v1/courses/{s['course_id']}/grading_standards", payload_bad),
    ("student", f"/api/v1/courses/{s['course_id']}/grading_standards", payload_4),
    (None, f"/api/v1/courses/{s['course_id']}/grading_standards", payload_4),
]

same = 0
for who, path, body in reqs:
    a, b = post(rails, path, who, body), post(rust, path, who, body)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    na, nb = norm(a[1]), norm(b[1])
    if na != nb:
        diff = list(difflib.unified_diff(
            json.dumps(na, indent=2, sort_keys=True).splitlines(),
            json.dumps(nb, indent=2, sort_keys=True).splitlines(),
            fromfile="rails", tofile="rust", lineterm="", n=2
        ))
        probs.append("body diff:\n" + "\n".join(diff[:30]))
    if probs:
        print(f"DIFF {who} {path} ({body['title']})\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(reqs)} identical")
sys.exit(0 if same == len(reqs) else 1)
