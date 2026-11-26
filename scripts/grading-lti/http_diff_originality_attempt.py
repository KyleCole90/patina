#!/usr/bin/env python3
"""Gate 1 for originality_report creation/update with attempt param (online_text_entry)."""
import difflib, json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def post(base, aid, sid, token, body):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": "application/json",
        "Content-Type": "application/json",
    }
    if token:
        h["Authorization"] = f"Bearer {token}"
    path = f"/api/lti/assignments/{aid}/submissions/{sid}/originality_report"
    req = urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read()


def norm(raw):
    d = json.loads(raw)
    if isinstance(d, dict):
        d = dict(d)
        for k in ("id", "submission_time"):
            if k in d and d[k] is not None:
                d[k] = f"<{k}>"
    return d


cases = [
    ("create attempt 1", s["jwt_ok"], {"originality_report": {"originality_score": 15, "attempt": 1}}),
    ("update attempt 1", s["jwt_ok"], {"originality_report": {"originality_score": 25, "attempt": 1}}),
    ("create attempt 2", s["jwt_ok"], {"originality_report": {"originality_score": 40, "attempt": 2}}),
    ("missing attempt 99", s["jwt_ok"], {"originality_report": {"originality_score": 10, "attempt": 99}}),
    ("unassociated tool refused", s["jwt_bad"], {"originality_report": {"originality_score": 10, "attempt": 1}}),
    ("unauthenticated refused", None, {"originality_report": {"originality_score": 10, "attempt": 1}}),
]

same = 0
for label, tok, body in cases:
    a = post(rails, s["a_rails"], s["s_rails"], tok, body)
    b = post(rust, s["a_rust"], s["s_rust"], tok, body)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    na, nb = norm(a[1]), norm(b[1])
    if na != nb:
        diff = list(difflib.unified_diff(
            json.dumps(na, indent=2, sort_keys=True).splitlines(),
            json.dumps(nb, indent=2, sort_keys=True).splitlines(),
            fromfile="rails", tofile="rust", lineterm="", n=2
        ))
        probs.append("body diff:\n" + "\n".join(diff[:30]))
    if label == "create attempt 1" and b[0] == 201:
        b_ts = json.loads(b[1]).get("submission_time")
        if b_ts != s["v2_ts"]:
            probs.append(f"submission_time mismatch: expected {s['v2_ts']!r}, got {b_ts!r}")
    if probs:
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
