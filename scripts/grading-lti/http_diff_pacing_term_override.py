#!/usr/bin/env python3
"""Gate 1 for course_pacing with term enrollment date overrides."""
import difflib, json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def get(base, path, who):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": "application/json",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read()


cid, eid = s["course_id"], s["enrollment_id"]
reqs = [
    ("teacher", f"/api/v1/courses/{cid}/pace_contexts"),
    ("teacher", f"/api/v1/courses/{cid}/course_pacing/new?context_type=Enrollment&context_id={eid}"),
    ("student", f"/api/v1/courses/{cid}/pace_contexts"),
    ("outsider", f"/api/v1/courses/{cid}/pace_contexts"),
    (None, f"/api/v1/courses/{cid}/pace_contexts"),
]

same = 0
for who, path in reqs:
    a, b = get(rails, path, who), get(rust, path, who)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    try:
        ja, jb = json.loads(a[1]), json.loads(b[1])
        if ja != jb:
            diff = list(difflib.unified_diff(
                json.dumps(ja, indent=2, sort_keys=True).splitlines(),
                json.dumps(jb, indent=2, sort_keys=True).splitlines(),
                fromfile="rails", tofile="rust", lineterm="", n=2
            ))
            probs.append("body diff:\n" + "\n".join(diff[:35]))
    except Exception:
        if a[1] != b[1]:
            probs.append(f"raw body diff: {a[1][:200]!r} vs {b[1][:200]!r}")
    if probs:
        print(f"DIFF {who} {path}\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(reqs)} identical")
sys.exit(0 if same == len(reqs) else 1)
