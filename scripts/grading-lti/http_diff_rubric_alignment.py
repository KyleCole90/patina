#!/usr/bin/env python3
"""Gate 1 for Rubric alignment in outcome_rollups + rubric_assessment_json style=full."""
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


cid, rid, sid = s["course_id"], s["rubric_id"], s["student_id"]
reqs = [
    ("teacher", f"/api/v1/courses/{cid}/outcome_rollups?include[]=outcomes&include[]=outcomes.alignments"),
    ("student", f"/api/v1/courses/{cid}/outcome_rollups?user_ids[]={sid}&include[]=outcomes&include[]=outcomes.alignments"),
    ("outsider", f"/api/v1/courses/{cid}/outcome_rollups?include[]=outcomes&include[]=outcomes.alignments"),
    ("teacher", f"/api/v1/courses/{cid}/rubrics/{rid}?include[]=assessments&style=full"),
    ("teacher", f"/api/v1/courses/{cid}/rubrics/{rid}?include[]=graded_assessments&style=full"),
    ("student", f"/api/v1/courses/{cid}/rubrics/{rid}?include[]=assessments&style=full"),
    (None, f"/api/v1/courses/{cid}/rubrics/{rid}?include[]=assessments&style=full"),
]

same = 0
for who, path in reqs:
    a, b = get(rails, path, who), get(rust, path, who)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    ja, jb = json.loads(a[1]), json.loads(b[1])
    if ja != jb:
        diff = list(difflib.unified_diff(
            json.dumps(ja, indent=2, sort_keys=True).splitlines(),
            json.dumps(jb, indent=2, sort_keys=True).splitlines(),
            fromfile="rails", tofile="rust", lineterm="", n=2
        ))
        probs.append("body diff:\n" + "\n".join(diff[:40]))
    if probs:
        print(f"DIFF {who} {path}\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(reqs)} identical")
sys.exit(0 if same == len(reqs) else 1)
