#!/usr/bin/env python3
"""Gate 1 HTTP parity for route group `audit`.
Sends requests covering all 17 audit routes (auth, course, grade_change),
pagination bookmarks, Link headers, query filters, permissions, errors,
string-id mode, and ETag/304 to Rails and Rust on the same DB state.

Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON
"""
import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]
ids = setup["ids"]
tokens = setup["tokens"]
times = setup["times"]


def get(base, path, who, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who:
        h["Authorization"] = "Bearer " + tokens[who]
    h.update(extra or {})
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def next_link_path(link_header):
    if not link_header:
        return None
    m = re.search(r'<([^>]+)>;\s*rel="next"', link_header)
    if not m:
        return None
    u = urllib.parse.urlparse(m.group(1))
    return u.path + ("?" + u.query if u.query else "")


cases = [
    # --- Authentication audit (3 routes) ---
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}"),
    ("admin", f"/api/v1/audit/authentication/users/{ids['student1']}"),
    ("stats_admin", f"/api/v1/audit/authentication/users/{ids['student1']}"),
    ("other_admin", f"/api/v1/audit/authentication/users/{ids['student1']}"),
    ("student1", f"/api/v1/audit/authentication/users/{ids['student1']}"),
    ("student1", "/api/v1/audit/authentication/users/self"),
    ("outsider", f"/api/v1/audit/authentication/users/{ids['student1']}"),
    (None, f"/api/v1/audit/authentication/users/{ids['student1']}"),
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['deleted_user']}"),
    ("site_admin", "/api/v1/audit/authentication/users/9999999"),
    ("site_admin", "/api/v1/audit/authentication/users/notarealid"),
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}?per_page=2"),
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}?start_time={times['start_after_old']}"),
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}?end_time={times['end_before_now']}"),
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}?page=2"),
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}?page=first"),
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}?page=bookmark:bad"),
    ("site_admin", f"/api/v1/audit/authentication/accounts/{ids['root']}"),
    ("admin", f"/api/v1/audit/authentication/accounts/{ids['root']}"),
    ("admin", "/api/v1/audit/authentication/accounts/self"),
    ("stats_admin", f"/api/v1/audit/authentication/accounts/{ids['root']}"),
    ("outsider", f"/api/v1/audit/authentication/accounts/{ids['root']}"),
    ("site_admin", f"/api/v1/audit/authentication/accounts/{ids['sub_account']}"),
    ("site_admin", f"/api/v1/audit/authentication/accounts/{ids['deleted_root']}"),
    ("site_admin", f"/api/v1/audit/authentication/accounts/{ids['root']}?per_page=2"),
    ("site_admin", f"/api/v1/audit/authentication/accounts/{ids['root']}?start_time={times['start_after_old']}"),
    ("site_admin", f"/api/v1/audit/authentication/accounts/{ids['root']}?end_time={times['end_before_now']}"),
    ("site_admin", f"/api/v1/audit/authentication/logins/{ids['p1']}"),
    ("admin", f"/api/v1/audit/authentication/logins/{ids['p1']}"),
    ("stats_admin", f"/api/v1/audit/authentication/logins/{ids['p1']}"),
    ("outsider", f"/api/v1/audit/authentication/logins/{ids['p1']}"),
    ("site_admin", f"/api/v1/audit/authentication/logins/{ids['deleted_pseudonym']}"),
    ("site_admin", "/api/v1/audit/authentication/logins/-1"),
    ("site_admin", f"/api/v1/audit/authentication/logins/{ids['p1']}?per_page=2"),
    ("site_admin", f"/api/v1/audit/authentication/logins/{ids['p1']}?start_time={times['start_after_old']}"),
    ("site_admin", f"/api/v1/audit/authentication/logins/{ids['p1']}?end_time={times['end_before_now']}"),
    # --- Course audit (2 routes) ---
    ("admin", f"/api/v1/audit/course/courses/{ids['course']}"),
    ("admin", f"/api/v1/audit/course/courses/{ids['course']}?per_page=2"),
    ("admin", f"/api/v1/audit/course/courses/{ids['course']}?start_time={times['start_after_old']}"),
    ("admin", f"/api/v1/audit/course/courses/{ids['course']}?end_time={times['end_before_now']}"),
    ("admin", "/api/v1/audit/course/courses/sis_course_id:audit_sis_course"),
    ("admin", f"/api/v1/audit/course/courses/{ids['copied_course']}"),
    ("admin", f"/api/v1/audit/course/courses/{ids['deleted_course']}"),
    ("admin", "/api/v1/audit/course/courses/9999999"),
    ("outsider", f"/api/v1/audit/course/courses/{ids['course']}"),
    (None, f"/api/v1/audit/course/courses/{ids['course']}"),
    ("admin", f"/api/v1/audit/course/accounts/{ids['root']}"),
    ("admin", f"/api/v1/audit/course/accounts/{ids['sub_account']}"),
    ("admin", "/api/v1/audit/course/accounts/sis_account_id:audit_sub_sis"),
    ("admin", f"/api/v1/audit/course/accounts/{ids['deleted_root']}"),
    ("outsider", f"/api/v1/audit/course/accounts/{ids['root']}"),
    # --- Grade change audit (12 routes) ---
    # Override-only & empty responses (served directly by Rust!)
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override?include[]=current_grade"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override?per_page=1"),
    ("ta_limited", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override?include[]=current_grade"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override/graders/{ids['teacher']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override/students/{ids['student1']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override/graders/{ids['teacher']}/students/{ids['student1']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course_no_override']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course_empty']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course_empty']}?start_time=&end_time=&include[]=current_grade"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['deleted_course']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}?start_time={times['future']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}?start_time={times['start_after_old']}&include[]=current_grade"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/students/{ids['student2']}?start_time={times['start_after_old']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/graders/{ids['teacher']}?start_time={times['start_after_old']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/graders/{ids['teacher']}/students/{ids['student2']}?start_time={times['start_after_old']}"),
    ("teacher", f"/api/v1/audit/grade_change/assignments/{ids['empty_asgn']}"),
    ("admin", f"/api/v1/audit/grade_change/students/{ids['student2']}?start_time={times['start_after_old']}"),
    ("admin", f"/api/v1/audit/grade_change/graders/{ids['teacher']}?start_time={times['start_after_old']}"),
    ("admin", f"/api/v1/audit/grade_change?course_id={ids['course']}&assignment_id=override&include[]=current_grade"),
    ("admin", f"/api/v1/audit/grade_change?grader_id=&student_id=&course_id=&assignment_id="),
    ("admin", f"/api/v1/audit/grade_change?grader_id=&student_id=&course_id=&assignment_id=notarealid"),
    # Auth / 404 / 403 / 401 cases across grade_change routes
    ("outsider", f"/api/v1/audit/grade_change/courses/{ids['course']}"),
    ("outsider", f"/api/v1/audit/grade_change/assignments/{ids['asgn']}"),
    ("outsider", f"/api/v1/audit/grade_change/students/{ids['student1']}"),
    ("outsider", f"/api/v1/audit/grade_change/graders/{ids['teacher']}"),
    ("teacher", f"/api/v1/audit/grade_change/students/{ids['student1']}"),
    ("teacher", f"/api/v1/audit/grade_change/graders/{ids['teacher']}"),
    ("teacher", f"/api/v1/audit/grade_change?student_id={ids['student1']}"),
    ("admin", f"/api/v1/audit/grade_change/assignments/{ids['deleted_asgn']}"),
    ("admin", f"/api/v1/audit/grade_change/students/{ids['deleted_user']}"),
    ("admin", f"/api/v1/audit/grade_change/graders/{ids['deleted_user']}"),
    ("admin", "/api/v1/audit/grade_change/courses/-1"),
    ("admin", f"/api/v1/audit/grade_change/courses/-1/assignments/{ids['asgn']}"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/{ids['deleted_asgn']}"),
    # Non-override assignment-backed events (fallback to Rails for assignments_json)
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}"),
    ("teacher", f"/api/v1/audit/grade_change/assignments/{ids['asgn']}?include[]=current_grade"),
    ("admin", f"/api/v1/audit/grade_change/students/{ids['student1']}"),
    ("admin", f"/api/v1/audit/grade_change/graders/{ids['teacher']}"),
    ("admin", f"/api/v1/audit/grade_change?course_id={ids['course']}&assignment_id={ids['asgn']}"),
]

# Also follow page 2 bookmarks dynamically from Rails' Link header!
bookmark_follow = [
    ("site_admin", f"/api/v1/audit/authentication/users/{ids['student1']}?per_page=2"),
    ("site_admin", f"/api/v1/audit/authentication/accounts/{ids['root']}?per_page=2"),
    ("site_admin", f"/api/v1/audit/authentication/logins/{ids['p1']}?per_page=2"),
    ("admin", f"/api/v1/audit/course/courses/{ids['course']}?per_page=2"),
    ("teacher", f"/api/v1/audit/grade_change/courses/{ids['course']}/assignments/override?per_page=1"),
]
for who, path in bookmark_follow:
    _, hdrs, _ = get(rails, path, who)
    nxt = next_link_path(hdrs.get("link"))
    if nxt:
        cases.append((who, nxt))
        _, hdrs2, _ = get(rails, nxt, who)
        nxt2 = next_link_path(hdrs2.get("link"))
        if nxt2:
            cases.append((who, nxt2))

def normalize_linked(obj):
    """Rails fetches linked collections via `WHERE id IN (...)` with no ORDER BY,
    so Postgres scan order is non-deterministic. Rust orders deterministically by id.
    Sort each `linked` array by id (preserving per-object key order!) for comparison."""
    if not isinstance(obj, dict) or not isinstance(obj.get("linked"), dict):
        return obj
    out = dict(obj)
    linked = {}
    for k, v in obj["linked"].items():
        if isinstance(v, list):
            linked[k] = sorted(v, key=lambda x: str(x.get("id", "")) if isinstance(x, dict) else str(x))
        else:
            linked[k] = v
    out["linked"] = linked
    return out


diffs = same = 0
linked_order_diffs = 0
for who, path in cases:
    for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        a, b = get(rails, path, who, extra), get(rust, path, who, extra)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails {a[0]} rust {b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        except ValueError:
            ja, jb = a[2], b[2]
        if a[2] == b[2]:
            pass
        elif isinstance(ja, dict) and isinstance(jb, dict):
            na, nb = normalize_linked(ja), normalize_linked(jb)
            sa = json.dumps(na, separators=(",", ":"), ensure_ascii=False)
            sb = json.dumps(nb, separators=(",", ":"), ensure_ascii=False)
            if sa == sb:
                linked_order_diffs += 1
            else:
                problems.append(f"body differs:\n  rails {a[2][:400]!r}\n  rust  {b[2][:400]!r}")
        elif ja != jb:
            problems.append(f"body differs:\n  rails {a[2][:400]!r}\n  rust  {b[2][:400]!r}")
        else:
            problems.append(f"body bytes differ (key order/escaping):\n  rails {a[2][:400]!r}\n  rust  {b[2][:400]!r}")
        if "etag" in b[1]:
            c = get(rust, path, who, {**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                problems.append(f"rust If-None-Match gave {c[0]}")
        if problems:
            diffs += 1
            print(f"DIFF {who} {path} {extra or ''}\n  " + "\n  ".join(problems))
        else:
            same += 1

print(f"{same} same, {diffs} differ (linked unordered-SQL order normalized: {linked_order_diffs})")
sys.exit(1 if diffs else 0)
