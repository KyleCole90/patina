#!/usr/bin/env python3
"""Gate 1: GET /api/v1/courses/:id/enrollments with numeric pagination
(`pagination_override_key_list`) and bookmarked pagination for other keys."""
import json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, path, tok):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Authorization": "Bearer " + s["tokens"][tok]}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    try:
        body = json.loads(body)
    except ValueError:
        pass
    return r.status, r.headers.get("Link"), body


c = s["course_id"]
cases = [(f"/api/v1/courses/{c}/enrollments?page=1&per_page=1", "listed"),
         (f"/api/v1/courses/{c}/enrollments?page=2&per_page=1", "listed"),
         (f"/api/v1/courses/{c}/enrollments?page=3&per_page=2", "listed"),
         (f"/api/v1/courses/{c}/enrollments?page=9&per_page=2", "listed"),
         (f"/api/v1/courses/{c}/enrollments?page=0", "listed"),
         (f"/api/v1/courses/{c}/enrollments?type[]=StudentEnrollment&per_page=3", "listed"),
         (f"/api/v1/courses/{c}/enrollments?per_page=2", "plain")]
same = 0
for p, tok in cases:
    a, b = send(rails, p, tok), send(rust, p, tok)
    if a != b:
        print(f"DIFF {p} {tok}\n  rails {json.dumps(a)[:700]}\n  rust  {json.dumps(b)[:700]}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
