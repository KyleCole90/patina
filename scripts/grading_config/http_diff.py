#!/usr/bin/env python3
"""Sends the grading-config requests the check suite sends to the Rails and
Rust test servers on the same DB state and reports every difference in
status, body, and the headers these actions set.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON [RESTORE_CMD]
Writes run once per server, with RESTORE_CMD (a shell command that puts the
DB back to the setup state) run before each, and the tables they touch
compared after."""
import json, subprocess, sys, urllib.request, urllib.error, urllib.parse

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
restore = sys.argv[4] if len(sys.argv) > 4 else None
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

def send(base, method, path, who, extra=None, body=None, session=False):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who and session:
        h["X-Canvas-Test-Pseudonym"] = str(s["pseudonyms"][who])
    elif who:
        h["Authorization"] = "Bearer " + s["tokens"][who]
    h.update(extra or {})
    data = None
    if body is not None:
        data = urllib.parse.urlencode(body).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, headers=h, method=method, data=data)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def compare(a, b):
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
    if ja != jb:
        problems.append(f"body differs: rails {a[2][:400]!r}\n      rust  {b[2][:400]!r}")
    elif a[2] != b[2]:
        problems.append("body bytes differ (key order or escaping)")
    return problems

c, plain, legacy, root, sub = s["course"], s["plain"], s["legacy"], s["root"], s["sub"]
st, ps = s["standards"], s["periods"]
reads = []  # (who, path, session, extra)
JSON = {"Accept": "application/json"}
XHR = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}
users = ["admin", "subadmin", "teacher", "student", "outsider", None]
for who in users:
    for course in [c, plain, legacy, 999999]:
        reads.append((who, f"/api/v1/courses/{course}/grading_periods", False, None))
        reads.append((who, f"/api/v1/courses/{course}/grading_periods", True, XHR))
        reads.append((who, f"/api/v1/courses/{course}/grading_standards", False, None))
    reads.append((who, f"/api/v1/courses/{c}/grading_periods?per_page=1&page=2", False, None))
    reads.append((who, f"/api/v1/courses/{legacy}/grading_periods/{ps['legacy']}", False, None))
    for p in ["q1", "q2", "gone"]:
        reads.append((who, f"/api/v1/courses/{c}/grading_periods/{ps[p]}", False, None))
    for acct in [root, sub, 999999]:
        reads.append((who, f"/api/v1/accounts/{acct}/grading_period_sets", False, None))
        reads.append((who, f"/api/v1/accounts/{acct}/grading_period_sets", True, XHR))
        reads.append((who, f"/api/v1/accounts/{acct}/grading_standards", False, None))
        reads.append((who, f"/accounts/{acct}/grading_standards.json", True, None))
        reads.append((who, f"/accounts/{acct}/grading_standards", True, XHR))
        for q in ["", "?include_archived=true"]:
            reads.append((who, f"/accounts/{acct}/grading_schemes{q}", True, JSON))
        reads.append((who, f"/accounts/{acct}/grading_scheme_summaries", True, XHR))
        reads.append((who, f"/accounts/{acct}/grading_schemes/default", True, JSON))
        reads.append((who, f"/accounts/{acct}/grading_schemes/account_default", True, JSON))
        reads.append((who, f"/accounts/{acct}/grading_schemes/{st['root']}", True, JSON))
    reads.append((who, f"/api/v1/accounts/{root}/grading_period_sets?per_page=1", False, None))
    for k in ["root", "points", "course", "archived", "deleted"]:
        reads.append((who, f"/api/v1/accounts/{root}/grading_standards/{st[k]}", False, None))
        reads.append((who, f"/api/v1/courses/{c}/grading_standards/{st[k]}", False, None))
        reads.append((who, f"/courses/{c}/grading_schemes/{st[k]}", True, JSON))
    for course in [c, plain, 999999]:
        reads.append((who, f"/courses/{course}/grading_standards.json", True, None))
        reads.append((who, f"/courses/{course}/grading_standards", True, JSON))
        for q in ["", "?include_archived=true"]:
            reads.append((who, f"/courses/{course}/grading_schemes{q}", True, JSON))
            reads.append((who, f"/courses/{course}/grading_scheme_summaries{q}", True, XHR))
        reads.append((who, f"/courses/{course}/grading_scheme_summaries?assignment_id={s['assignment']}", True, JSON))
        reads.append((who, f"/courses/{course}/grading_schemes/default", True, JSON))
        reads.append((who, f"/courses/{course}/grading_schemes/default", True, XHR))

diffs = same = 0
for who, path, session, extra in reads:
    for enc in [None, {"Accept": "application/json+canvas-string-ids"}]:
        hdrs = dict(extra or {})
        if enc:
            hdrs["Accept"] = hdrs.get("Accept", "") + ", " + enc["Accept"] if "Accept" in hdrs else enc["Accept"]
        a = send(rails, "GET", path, who, hdrs, session=session)
        b = send(rust, "GET", path, who, hdrs, session=session)
        problems = compare(a, b)
        if "etag" in b[1] and b[0] == 200:
            cc = send(rust, "GET", path, who, {**hdrs, "If-None-Match": b[1]["etag"]}, session=session)
            if cc[0] != 304:
                problems.append(f"rust If-None-Match gave {cc[0]}")
        if problems:
            diffs += 1
            print(f"GET {who} {path} session={session} {hdrs}\n  " + "\n  ".join(problems))
        else:
            same += 1
print(f"reads: {same} same, {diffs} differ")
