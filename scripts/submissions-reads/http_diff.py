#!/usr/bin/env python3
"""Gate 1 for submissions-reads: submissions_api#show for discussion checkpoint
parents and graded discussions, Rails vs Rust. Usage: http_diff.py RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error

rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

def get(base, path, tok):
    h = {"Host": "www.example.com", "Authorization": "Bearer " + s[tok]}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    try:
        body = json.loads(body)
    except Exception:
        pass
    return r.status, r.headers.get("content-type"), body

c = s["course"]
cases = []
for asg in [s["cp"], s["plain"]]:
    for uid in [s["s1"], s["s2"], s["s3"]]:
        for q in ["?include=sub_assignment_submissions", "?include[]=sub_assignment_submissions",
                  "", "?include=submission_html_comments", ".json?include[]=submission_history",
                  "?include[]=sub_assignment_submissions&exclude_response_fields[]=preview_url"]:
            cases.append(("teacher", f"/api/v1/courses/{c}/assignments/{asg}/submissions/{uid}{q}"))
    for tok, uid in [("t1", "self"), ("t1", s["s1"]), ("t2", s["s1"]), ("t3", "self")]:
        cases.append((tok, f"/api/v1/courses/{c}/assignments/{asg}/submissions/{uid}?include=sub_assignment_submissions"))

same = 0
for tok, path in cases:
    a, b = get(rails, path, tok), get(rust, path, tok)
    if a == b:
        same += 1
    else:
        print("DIFF", tok, path)
        print("  rails", a[0], json.dumps(a[2])[:1500])
        print("  rust ", b[0], json.dumps(b[2])[:1500])
print(f"{same} of {len(cases)} identical")
