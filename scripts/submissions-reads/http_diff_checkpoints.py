#!/usr/bin/env python3
"""Gate 1: students/submissions on discussion checkpoint parents, Rails vs Rust.
Usage: http_diff_checkpoints.py RAILS RUST SETUP_JSON"""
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
    # grouped: Rails loads each student's submissions without ORDER BY; sort by id
    if isinstance(body, list):
        for g in body:
            if isinstance(g, dict) and isinstance(g.get("submissions"), list):
                g["submissions"].sort(key=lambda x: x.get("id", 0))
    return r.status, r.headers.get("content-type"), r.headers.get("link"), body

def walk(x, y, path=""):
    if type(x) != type(y) or not isinstance(x, (dict, list)):
        if x != y:
            print("   ", path, json.dumps(x)[:300], "|", json.dumps(y)[:300])
        return
    if isinstance(x, dict):
        for k in sorted(set(x) | set(y)):
            if (k in x) != (k in y):
                print("   ", path + "/" + k, "only in", "rails" if k in x else "rust")
            walk(x.get(k), y.get(k), path + "/" + k)
    else:
        if len(x) != len(y):
            print("   ", path, "len", len(x), len(y))
        for i, (u, v) in enumerate(zip(x, y)):
            walk(u, v, f"{path}[{i}]")

c = s["course"]
rf = ("assignment_id attachments attempt cached_due_date custom_grade_status_id entered_grade "
      "entered_score excused grade grade_matches_current_submission grading_period_id id late "
      "late_policy_status missing points_deducted posted_at proxy_submitter proxy_submitter_id "
      "redo_request score seconds_late sticker submission_type submitted_at user_id workflow_state").split()
gb = (f"/api/v1/courses/{c}/students/submissions?include%5B%5D=sub_assignment_submissions"
      "&exclude_response_fields%5B%5D=preview_url&exclude_response_fields%5B%5D=external_tool_url"
      "&exclude_response_fields%5B%5D=url&grouped=1&"
      + "&".join("response_fields%5B%5D=" + f for f in rf))
ids = "".join(f"&student_ids%5B%5D={s[k]}" for k in ["s1", "s2", "s3"])
cases = [
    ("teacher", gb + ids + "&per_page=100"),
    ("teacher", gb + f"&student_ids%5B%5D={s['s1']}&per_page=100"),
    ("ta", gb + ids + "&per_page=100"),
    ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&per_page=50&include[]=sub_assignment_submissions"),
    ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all"),
    ("t1", f"/api/v1/courses/{c}/students/submissions?per_page=50&include[]=sub_assignment_submissions"),
    ("t2", f"/api/v1/courses/{c}/students/submissions?per_page=50&include[]=sub_assignment_submissions"),
    ("t2", f"/api/v1/courses/{c}/students/submissions"),
    ("t1", gb + ids + "&per_page=100"),
    ("out", f"/api/v1/courses/{c}/students/submissions?per_page=50&include[]=sub_assignment_submissions"),
]

same = 0
for tok, path in cases:
    a, b = get(rails, path, tok), get(rust, path, tok)
    if a == b:
        same += 1
    else:
        print("DIFF", tok, path[:120], a[:2], b[:2])
        if a[2] != b[2]:
            import re
            for x, y in zip(re.split(r"[&,]", a[2] or ""), re.split(r"[&,]", b[2] or "")):
                if x != y:
                    print("    link", x, "|", y)
            print("    tails", (a[2] or "")[-260:], "|", (b[2] or "")[-260:])
        walk(a[3], b[3])
print(f"{same} of {len(cases)} identical")
