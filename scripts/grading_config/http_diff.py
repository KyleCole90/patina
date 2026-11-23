#!/usr/bin/env python3
"""Sends the grading-config requests the check suite sends to the Rails and
Rust test servers on the same DB state and reports every difference in
status, body, and the headers these actions set.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON [RESTORE_CMD]
Writes run once per server, with RESTORE_CMD (a shell command that puts the
DB back to the setup state) run before each, and the tables they touch
compared after."""
import json, os, subprocess, sys, urllib.request, urllib.error, urllib.parse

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
    if isinstance(body, dict):
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    elif body is not None:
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
for who, path, session, extra in reads if os.environ.get("READS", "1") == "1" else []:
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
if os.environ.get("READS", "1") == "1":
    print(f"reads: {same} same, {diffs} differ")

if not restore:
    sys.exit(0)

def entries(*pairs, key="grading_scheme_entry[]"):
    out = []
    for name, value in pairs:
        out += [(f"{key}[name]", name), (f"{key}[value]", value)]
    return out

def std_data(*pairs):
    out = []
    for i, (name, value) in enumerate(pairs):
        out += [(f"grading_standard[standard_data][scheme_{i}][name]", name),
                (f"grading_standard[standard_data][scheme_{i}][value]", value)]
    return out

ABCD = [("A", "90"), ("B", "80"), ("C ", "70"), ("D", "0")]
api_a, api_c = f"/api/v1/accounts/{root}/grading_standards", f"/api/v1/courses/{c}/grading_standards"
writes = [  # (method, path, who, session, body)
    ("POST", api_a, "admin", False, [("title", "acct std")] + entries(*ABCD)),
    ("POST", api_a, "teacher", False, [("title", "acct std")] + entries(*ABCD)),
    ("POST", api_c, "teacher", False, [("title", "course std")] + entries(*ABCD)),
    ("POST", api_c, "admin", False, entries(("Pass", "50.5"), ("Fail", "0"))),
    ("POST", api_a, "admin", False, [("title", "none")]),
    ("POST", api_a, "admin", False, [("title", "no zero")] + entries(("A", "90"), ("B", "10"))),
    ("POST", api_a, "admin", False, [("title", "neg")] + entries(("A", "90"), ("B", "0"), ("C", "-10"))),
    ("POST", api_a, "admin", False, [("title", "dup")] + entries(("A", "90"), ("B", "90"), ("C", "0"))),
    ("POST", api_a, "admin", False, [("title", "pts"), ("points_based", "true"), ("scaling_factor", "4")] + entries(("A", "3.6"), ("F", "0"))),
    ("POST", api_a, "admin", False, [("title", "bad scale"), ("points_based", "false"), ("scaling_factor", "2")] + entries(*ABCD)),
    ("PUT", f"{api_a}/{st['zeta']}", "admin", False, [("title", "renamed")]),
    ("PUT", f"{api_a}/{st['zeta']}", "admin", False, [("title", "rescaled")] + entries(("Hi", "75"), ("Lo", "0"))),
    ("PUT", f"{api_a}/{st['zeta']}", "admin", False, [("points_based", "false")]),
    ("PUT", f"{api_a}/{st['zeta']}", "admin", False, []),
    ("PUT", f"{api_a}/{st['zeta']}", "teacher", False, [("title", "nope")]),
    ("PUT", f"{api_a}/999999", "admin", False, [("title", "nope")]),
    ("PUT", f"{api_c}/{st['used']}", "teacher", False, entries(*ABCD)),
    ("PUT", f"{api_c}/{st['used']}", "teacher", False, [("title", "used renamed")]),
    ("PUT", f"{api_c}/{st['course']}", "teacher", False, [("title", "c2")] + entries(("X", "60"), ("Y", "0"))),
    ("DELETE", f"{api_a}/{st['zeta']}", "admin", False, None),
    ("DELETE", f"{api_a}/{st['root']}", "admin", False, None),
    ("DELETE", f"{api_a}/{st['zeta']}", "teacher", False, None),
    ("DELETE", f"{api_c}/{st['used']}", "teacher", False, None),
    ("DELETE", f"{api_c}/{st['course']}", "teacher", False, None),
    ("DELETE", f"{api_c}/999999", "teacher", False, None),
    ("POST", f"/courses/{c}/grading_standards", "teacher", True, [("grading_standard[title]", "html std")] + std_data(*ABCD)),
    ("POST", f"/courses/{c}/grading_standards", "teacher", True, [("grading_standard[title]", "html default")]),
    ("POST", f"/accounts/{root}/grading_standards", "admin", True, [("grading_standard[title]", "html acct")] + std_data(("P", "60"), ("F", "0"))),
    ("POST", f"/accounts/{root}/grading_standards", "teacher", True, [("grading_standard[title]", "html acct")]),
    ("PUT", f"/accounts/{root}/grading_standards/{st['zeta']}", "admin", True, [("grading_standard[title]", "zz")]),
    ("PUT", f"/accounts/{root}/grading_standards/{st['zeta']}", "admin", True, std_data(("P", "60"), ("F", "1"))),
    ("PUT", f"/courses/{c}/grading_standards/{st['course']}", "teacher", True, [("grading_standard[title]", "cc")] + std_data(("P", "60"), ("F", "0"))),
    ("PUT", f"/courses/{c}/grading_standards/{st['root']}", "teacher", True, [("grading_standard[title]", "cc")]),
    ("DELETE", f"/accounts/{root}/grading_standards/{st['zeta']}", "admin", True, None),
    ("DELETE", f"/courses/{c}/grading_standards/{st['course']}", "teacher", True, None),
    ("DELETE", f"/courses/{c}/grading_standards/{st['used']}", "teacher", True, None),
    ("POST", f"/courses/{c}/grading_schemes/{st['course']}/archive", "teacher", True, None),
    ("POST", f"/courses/{c}/grading_schemes/{st['archived']}/archive", "teacher", True, None),
    ("POST", f"/courses/{c}/grading_schemes/{st['root']}/archive", "teacher", True, None),
    ("POST", f"/accounts/{root}/grading_schemes/{st['root']}/archive", "admin", True, None),
    # the grading standards page sends JSON (grading-standard-collection)
    ("POST", f"/courses/{c}/grading_standards", "teacher", True,
     {"grading_standard": {"title": "json std", "data": [["A", 0.94], ["B", 0.8], ["F", 0]], "id": -1, "editing": True}}),
    ("POST", f"/accounts/{root}/grading_standards", "admin", True,
     {"grading_standard": {"title": "New Grading Scheme", "data": [["P", 0.60005], ["F", 0.0]]}}),
    ("POST", f"/courses/{c}/grading_standards", "teacher", True, {"grading_standard": {"title": "dup", "data": [["A", 0.5], ["B", 0.5]]}}),
    ("POST", f"/courses/{c}/grading_standards", "teacher", True, {"grading_standard": {"title": "json default"}}),
    ("POST", f"/accounts/{root}/grading_standards", "teacher", True, {"grading_standard": {"title": "nope", "data": [["A", 1], ["F", 0]]}}),
    ("PUT", f"/accounts/{root}/grading_standards/{st['zeta']}", "admin", True,
     {"grading_standard": {"title": "zz", "standard_data": {"scheme_0": {"name": "P", "value": 60}, "scheme_1": {"name": "F", "value": 0}}}}),
    ("PUT", f"/courses/{c}/grading_standards/{st['course']}", "teacher", True,
     {"grading_standard": {"title": "cc", "standard_data": {"scheme_0": {"name": "P", "value": 60.5}, "scheme_1": {"name": "F", "value": "0"}}}}),
    ("PUT", f"/courses/{c}/grading_standards/{st['course']}", "teacher", True, {"grading_standard": {"title": "only title"}}),
    ("PUT", f"/courses/{c}/grading_standards/{st['root']}", "teacher", True, {"grading_standard": {"title": "cc"}}),
    ("PUT", f"/courses/{c}/grading_schemes/{st['course']}", "teacher", True,
     {"title": "json", "data": [{"name": "A", "value": 0.9}, {"name": "F", "value": 0}], "points_based": False, "scaling_factor": 1}),
]

def db_state():
    return subprocess.run(restore.replace("restore", "state"), shell=True, check=True, capture_output=True, text=True).stdout

def norm(body):
    try:
        v = json.loads(body or b"null")
    except ValueError:
        return body
    def walk(x):
        if isinstance(x, dict):
            return {k: ("<time>" if k in ("created_at", "updated_at") and x[k] else walk(x[k])) for k in x}
        if isinstance(x, list):
            return [walk(i) for i in x]
        return x
    return walk(v)

wdiffs = wsame = 0
for method, path, who, session, body in writes:
    extra = {"Accept": "application/json"} if session else None
    out = []
    for base in (rails, rust):
        subprocess.run(restore, shell=True, check=True)
        r = send(base, method, path, who, extra, body, session=session)
        out.append((r, db_state()))
    (a, da), (b, dbs) = out
    problems = [p for p in compare(a, b) if not p.startswith("body")]
    if norm(a[2]) != norm(b[2]):
        problems.append(f"body differs: rails {a[2][:400]!r}\n      rust  {b[2][:400]!r}")
    if da != dbs:
        problems.append("db differs:\n" + "\n".join(f"      - {l}" for l in set(da.splitlines()) - set(dbs.splitlines()))
                        + "\n" + "\n".join(f"      + {l}" for l in set(dbs.splitlines()) - set(da.splitlines())))
    if os.environ.get("SHOW"):
        print(f"{method} {who} {path} -> {a[0]} {a[2][:300]!r}")
    if problems:
        wdiffs += 1
        print(f"{method} {who} {path}\n  " + "\n  ".join(problems))
    else:
        wsame += 1
subprocess.run(restore, shell=True, check=True)
print(f"writes: {wsame} same, {wdiffs} differ")
