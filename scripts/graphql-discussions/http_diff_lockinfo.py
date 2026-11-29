#!/usr/bin/env python3
"""Gate 1 for discussion_topic lock_info on assignments with overrides
(assignment_groups with include[]=discussion_topic): status and JSON body."""
import json, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
c = s["course_id"]
Q = ("exclude_assignment_submission_types%5B%5D=wiki_page&exclude_response_fields%5B%5D=description"
     "&exclude_response_fields%5B%5D=rubric&include%5B%5D=assignments&include%5B%5D=discussion_topic"
     "&include%5B%5D=checkpoints&override_assignment_dates=true&per_page=50")


def get(base, path, who):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s[who])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, json.loads(r.read().decode() or "null")


ok = 0
cases = [(f"{who}{sfx}", f"/api/v1/courses/{c}/assignment_groups?{Q}{extra}", who)
         for who in ("s1", "s2", "s3", "observer", "teacher")
         for sfx, extra in (("", ""), ("_all_dates", "&include%5B%5D=all_dates"))]
for name, path, who in cases:
    a, b = get(rails, path, who), get(rust, path, who)
    same = a == b
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        print("  rails:", json.dumps(a[1])[:1500])
        print("  rust :", json.dumps(b[1])[:1500])
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
