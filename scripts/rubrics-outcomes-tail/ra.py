#!/usr/bin/env python3
"""Gate 1: rubric_assessments (create, update, destroy, remind, export) across all 20 routes."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)

def fetch(base, method, path, pid, body=None, accept="application/json"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "User-Agent": "gate1"}
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Content-Disposition"), r.read().decode()

def norm(d, x, csv_sort=False):
    x = x if isinstance(x, str) else repr(x)
    if x.startswith("<!DOCTYPE"):
        m = re.search(r"<title>(.*?)</title>", x, re.S)
        x = "HTML " + (m.group(1).strip() if m else "?")
    elif x.startswith("{") or x.startswith("["):
        try:
            x = json.dumps(json.loads(x), sort_keys=True, separators=(",", ":"))
        except Exception:
            pass
    keys = sorted(((k, v) for k, v in d.items() if isinstance(v, int)), key=lambda kv: -len(str(kv[1])))
    for k, v in keys:
        x = re.sub(rf'(?<![0-9a-fA-F]){v}(?![0-9a-fA-F])', k.upper(), x)
    # Normalize newly created IDs in JSON responses
    x = re.sub(r'"id":\d+', '"id":ID', x)
    x = re.sub(r'"rubric_assessment_id":\d+', '"rubric_assessment_id":RAID', x)
    x = re.sub(r'"anonymous_id":"[^"]*"', '"anonymous_id":"M"', x)
    x = re.sub(r'"lti_id":"[^"]*"', '"lti_id":"LTI"', x)
    x = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', 'TIME', x)
    x = re.sub(r'\b(teacher1|teacher2|student1|student2|student3|admin|Course|Sub|R1|RAcct|A1|ADel|AAnon|ANoRub|Alpha, Student|Beta, Student|Gamma, Student) [ab]\b', r'\1 X', x)
    x = re.sub(r'C[ab]\b', 'CX', x)
    if csv_sort and "\n" in x:
        lines = x.splitlines()
        if len(lines) > 2:
            x = "\n".join([lines[0]] + sorted(lines[1:]))
    return x

def ra_body(uid, atype="grading", p1=5, p2=4, c1="nice"):
    return {
        "rubric_assessment": {
            "user_id": str(uid),
            "assessment_type": atype,
            "criterion_c1": {"points": str(p1), "comments": c1},
            "criterion_c2": {"points": str(p2), "comments": "solid"},
        }
    }

cases = [
    # 1. API create: logged out, student unauthorized, teacher create (grades submission + outcome)
    ("api create logged out", "POST", "/api/v1/courses/{course}/rubric_associations/{g1}/rubric_assessments", None, lambda d: ra_body(d["s1"])),
    ("api create student 403", "POST", "/api/v1/courses/{course}/rubric_associations/{g1}/rubric_assessments", "s3p", lambda d: ra_body(d["s1"])),
    ("api create teacher ok", "POST", "/api/v1/courses/{course}/rubric_associations/{g1}/rubric_assessments", "t1p", lambda d: ra_body(d["s1"], "grading", 5, 4, "first")),
    # 2. API update & Course PUT/PATCH update
    ("api update student 403", "PUT", "/api/v1/courses/{course}/rubric_associations/{g1}/rubric_assessments/{created_ra}", "s3p", lambda d: ra_body(d["s1"], "grading", 3, 3, "nope")),
    ("api update teacher2 ok", "PUT", "/api/v1/courses/{course}/rubric_associations/{g1}/rubric_assessments/{created_ra}", "t2p", lambda d: {"rubric_assessment": {"assessment_type": "grading", "criterion_c1": {"points": "4", "comments": "updated"}, "criterion_c2": {"points": "5", "comments": "great"}}}),
    ("course put update ok", "PUT", "/courses/{course}/rubric_associations/{g1}/assessments/{created_ra}", "t1p", lambda d: {"rubric_assessment": {"assessment_type": "grading", "criterion_c1": {"points": "5", "comments": "put"}, "criterion_c2": {"points": "3", "comments": "ok"}}}),
    ("course patch update ok", "PATCH", "/courses/{course}/rubric_associations/{g1}/assessments/{created_ra}", "t1p", lambda d: {"rubric_assessment": {"assessment_type": "grading", "criterion_c1": {"points": "5", "comments": "patch"}, "criterion_c2": {"points": "5", "comments": "top"}}}),
    # 3. Assignment /rubric/assessments create, put, patch, delete
    ("asgn create missing assoc 404", "POST", "/courses/{course}/assignments/{a1}/rubric/assessments", "t1p", lambda d: ra_body(d["s2"])),
    ("asgn create with assoc ok", "POST", "/courses/{course}/assignments/{a1}/rubric/assessments?rubric_association_id={g1}", "t1p", lambda d: ra_body(d["s2"], "grading", 5, 2, "asgn")),
    ("asgn put with assoc ok", "PUT", "/courses/{course}/assignments/{a1}/rubric/assessments/{created_ra2}?rubric_association_id={g1}", "t1p", lambda d: {"rubric_assessment": {"assessment_type": "grading", "criterion_c1": {"points": "3", "comments": "aput"}, "criterion_c2": {"points": "4", "comments": "ok"}}}),
    ("asgn patch with assoc ok", "PATCH", "/courses/{course}/assignments/{a1}/rubric/assessments/{created_ra2}?rubric_association_id={g1}", "t1p", lambda d: {"rubric_assessment": {"assessment_type": "grading", "criterion_c1": {"points": "4", "comments": "apatch"}, "criterion_c2": {"points": "4", "comments": "ok"}}}),
    # 4. Export: logged out, student 403, no-rubric 400, anon 400, filter=all/completed/non-completed
    ("export logged out", "GET", "/courses/{course}/assignments/{a1}/rubric/assessments/export", None, None),
    ("export student 403", "GET", "/courses/{course}/assignments/{a1}/rubric/assessments/export", "s1p", None),
    ("export no rubric 400", "GET", "/courses/{course}/assignments/{a_norub}/rubric/assessments/export", "t1p", None),
    ("export anon 400", "GET", "/courses/{course}/assignments/{a_anon}/rubric/assessments/export", "t1p", None),
    ("export all csv", "GET", "/courses/{course}/assignments/{a1}/rubric/assessments/export", "t1p", None),
    ("export completed csv", "GET", "/courses/{course}/assignments/{a1}/rubric/assessments/export?filter=completed", "t1p", None),
    ("export non-completed csv", "GET", "/courses/{course}/assignments/{a1}/rubric/assessments/export?filter=non-completed", "t1p", None),
    # 5. Remind: logged out, student 403, missing 404, teacher ok
    ("remind logged out", "POST", "/courses/{course}/rubric_associations/{g1}/remind/{ar1}", None, None),
    ("remind student 403", "POST", "/courses/{course}/rubric_associations/{g1}/remind/{ar1}", "s1p", None),
    ("remind missing 404", "POST", "/courses/{course}/rubric_associations/{g1}/remind/999999", "t1p", None),
    ("remind teacher ok", "POST", "/courses/{course}/rubric_associations/{g1}/remind/{ar1}", "t1p", None),
    # 6. Destroy: logged out, student 403, missing 404, API delete, course delete, assignment delete
    ("api delete logged out", "DELETE", "/api/v1/courses/{course}/rubric_associations/{g_del}/rubric_assessments/{ra_del1}", None, None),
    ("api delete student 403", "DELETE", "/api/v1/courses/{course}/rubric_associations/{g_del}/rubric_assessments/{ra_del1}", "s1p", None),
    ("api delete ok (with LOR)", "DELETE", "/api/v1/courses/{course}/rubric_associations/{g_del}/rubric_assessments/{ra_del1}", "t1p", None),
    ("course delete ok", "DELETE", "/courses/{course}/rubric_associations/{g_del}/assessments/{ra_del2}", "t1p", None),
    ("asgn delete missing assoc 404", "DELETE", "/courses/{course}/assignments/{a_del}/rubric/assessments/{ra_del3}", "t1p", None),
    ("asgn delete ok", "DELETE", "/courses/{course}/assignments/{a_del}/rubric/assessments/{ra_del3}?rubric_association_id={g_del}", "t1p", None),
    # 7. Account context: logged out, missing, create/update/patch missing, destroy teacher 403, destroy admin ok
    ("acct create missing 404", "POST", "/accounts/{acct}/rubric_associations/999999/assessments", "ap", lambda d: ra_body(d["s1"])),
    ("acct update unauthorized", "PUT", "/accounts/{acct}/rubric_associations/{b_acct}/assessments/{ra_acct}", "s1p", lambda d: ra_body(d["s1"])),
    ("acct patch unauthorized", "PATCH", "/accounts/{acct}/rubric_associations/{b_acct}/assessments/{ra_acct}", "s1p", lambda d: ra_body(d["s1"])),
    ("acct delete teacher 403", "DELETE", "/accounts/{acct}/rubric_associations/{b_acct}/assessments/{ra_acct}", "t1p", None),
    ("acct delete admin ok", "DELETE", "/accounts/{acct}/rubric_associations/{b_acct}/assessments/{ra_acct}", "ap", None),
    # 8. User context: missing, create/update/patch missing, destroy unauthorized (User never grants manage_rubrics)
    ("user create missing 404", "POST", "/users/{t1}/rubric_associations/999999/assessments", "t1p", lambda d: ra_body(d["s1"])),
    ("user update unauthorized", "PUT", "/users/{t1}/rubric_associations/{b_user}/assessments/{ra_user}", "s1p", lambda d: ra_body(d["s1"])),
    ("user patch unauthorized", "PATCH", "/users/{t1}/rubric_associations/{b_user}/assessments/{ra_user}", "s1p", lambda d: ra_body(d["s1"])),
    ("user delete 403", "DELETE", "/users/{t1}/rubric_associations/{b_user}/assessments/{ra_user}", "t1p", None),
]

created = {"a": {}, "b": {}}
n = ok = 0
for label, method, path, who, body_fn in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = dict(s["sides"][side])
        d.update(created[side])
        p = path.format(**d)
        body = body_fn(d) if callable(body_fn) else body_fn
        raw = fetch(base, method, p, d[who] if who else None, body)
        if label == "api create teacher ok" and raw[0] == 200:
            created[side]["created_ra"] = json.loads(raw[3])["id"]
        if label == "asgn create with assoc ok" and raw[0] == 200:
            created[side]["created_ra2"] = json.loads(raw[3])["id"]
        res[side] = (raw[0],) + tuple(norm(d, x, csv_sort=(i == 3 and "csv" in label)) if x else x for i, x in enumerate(raw[1:], 1))
    n += 1
    same = res["a"] == res["b"]
    ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0])
    if not same:
        for i in range(4):
            a, b = str(res["a"][i]), str(res["b"][i])
            if a != b:
                j = next((j for j in range(min(len(a), len(b))) if a[j] != b[j]), min(len(a), len(b)))
                print(f"  field {i} at {j}\n    rails: {a[max(0, j - 80):j + 260]!r}\n    rust:  {b[max(0, j - 80):j + 260]!r}")
# Same-course read-only order parity check on export (exact byte-for-byte including row order, 3x)
da = s["sides"]["a"]
for flt in ("", "?filter=completed", "?filter=non-completed"):
    p = f"/courses/{da['course']}/assignments/{da['a1']}/rubric/assessments/export{flt}"
    rails_runs = [fetch(rails, "GET", p, da["t1p"]) for _ in range(3)]
    rust_runs = [fetch(rust, "GET", p, da["t1p"]) for _ in range(3)]
    n += 1
    same = len(set(rails_runs)) == 1 and len(set(rust_runs)) == 1 and rails_runs[0] == rust_runs[0]
    ok += same
    print("SAME" if same else "DIFF", f"export same-course 3x {flt or 'all'}", rails_runs[0][0], rust_runs[0][0])
    if not same:
        print(f"  rails: {rails_runs[0][3]!r}\n  rust:  {rust_runs[0][3]!r}")
print(f"{ok}/{n} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["course"], d["a1"], d["a_del"], d["g1"], d["g_del"], d["ar1"])
