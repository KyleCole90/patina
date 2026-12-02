#!/usr/bin/env python3
"""Gate 1: Batch 3 — outcomes HTML + outcome_groups HTML + enqueue_outcome_rollup_calculation + global account_chain."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)

class NoRedir(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw):
        return None
opener = urllib.request.build_opener(NoRedir)

def fetch(base, method, path, pid, body=None, accept="application/json"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "User-Agent": "gate1"}
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Location"), r.read().decode("utf-8", "replace")

def norm(d, x):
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
    x = re.sub(r'"id":\d+', '"id":ID', x)
    x = re.sub(r'"error_report_id":\d+', '"error_report_id":ERID', x)
    x = re.sub(r'"user_uuid":"[^"]*"', '"user_uuid":"UUID"', x)
    x = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', 'TIME', x)
    x = re.sub(r'\b(teacher1|student1|admin|Course|Sub|A1|AO|CO|CODel|AODel|CG|AG|Res|Acct Outcome|Course Outcome|Course Del|Acct Del) [ab]\b', r'\1 X', x)
    x = re.sub(r'C[ab]\b', 'CX', x)
    return x

cases = [
    # 1. Global account_chain
    ("global account_chain logged out", "GET", "/api/v1/global/outcome_groups/account_chain", None, None, "application/json"),
    ("global account_chain teacher 500", "GET", "/api/v1/global/outcome_groups/account_chain", "t1p", None, "application/json"),
    # 2. Enqueue outcome rollup calculation (feature flag off -> 204)
    ("enqueue rollup logged out", "POST", "/api/v1/enqueue_outcome_rollup_calculation", None, None, "application/json"),
    ("enqueue rollup flag off 204", "POST", "/api/v1/enqueue_outcome_rollup_calculation", "t1p", lambda d: {"course_id": d["course"], "student_uuid": d["s1_uuid"]}, "application/json"),
    # 3. OutcomeGroups HTML writes (course & account)
    ("course og post student 403", "POST", "/courses/{course}/outcome_groups", "s1p", lambda d: {"learning_outcome_group": {"title": "New CG"}}, "application/json"),
    ("course og post teacher ok", "POST", "/courses/{course}/outcome_groups", "t1p", lambda d: {"learning_outcome_group": {"title": "New CG", "description": "desc"}}, "application/json"),
    ("course og put teacher ok", "PUT", "/courses/{course}/outcome_groups/{cg}", "t1p", lambda d: {"learning_outcome_group": {"title": "Upd CG"}}, "application/json"),
    ("course og patch teacher ok", "PATCH", "/courses/{course}/outcome_groups/{cg}", "t1p", lambda d: {"learning_outcome_group": {"title": "Patch CG"}}, "application/json"),
    ("course og delete teacher ok", "DELETE", "/courses/{course}/outcome_groups/{cg}", "t1p", None, "application/json"),
    ("acct og post teacher 403", "POST", "/accounts/{acct}/outcome_groups", "t1p", lambda d: {"learning_outcome_group": {"title": "New AG"}}, "application/json"),
    ("acct og post admin ok", "POST", "/accounts/{acct}/outcome_groups", "ap", lambda d: {"learning_outcome_group": {"title": "New AG", "description": "adesc"}}, "application/json"),
    ("acct og put admin ok", "PUT", "/accounts/{acct}/outcome_groups/{ag}", "ap", lambda d: {"learning_outcome_group": {"title": "Upd AG"}}, "application/json"),
    ("acct og patch admin ok", "PATCH", "/accounts/{acct}/outcome_groups/{ag}", "ap", lambda d: {"learning_outcome_group": {"title": "Patch AG"}}, "application/json"),
    ("acct og delete admin ok", "DELETE", "/accounts/{acct}/outcome_groups/{ag}", "ap", None, "application/json"),
    # 4. Outcomes HTML reads & redirects (course & account)
    ("course outcome details student ok", "GET", "/courses/{course}/outcomes/{co}/details", "s1p", None, "application/json"),
    ("acct outcome details admin ok", "GET", "/accounts/{acct}/outcomes/{ao}/details", "ap", None, "application/json"),
    ("course outcome results ok", "GET", "/courses/{course}/outcomes/{co}/results", "t1p", None, "application/json"),
    ("acct outcome results ok", "GET", "/accounts/{acct}/outcomes/{ao}/results", "ap", None, "application/json"),
    ("course outcome result redirect", "GET", "/courses/{course}/outcomes/{co}/results/{lor}", "t1p", None, "text/html"),
    ("course outcome alignment redirect", "GET", "/courses/{course}/outcomes/{co}/alignments/{al}", "t1p", None, "text/html"),
    ("course outcome list student 403", "GET", "/courses/{course}/outcomes/list", "s1p", None, "application/json"),
    ("course outcome list teacher ok", "GET", "/courses/{course}/outcomes/list", "t1p", None, "application/json"),
    ("acct outcome list admin ok", "GET", "/accounts/{acct}/outcomes/list", "ap", None, "application/json"),
    ("acct outcome show admin ok", "GET", "/accounts/{acct}/outcomes/{ao}", "ap", None, "text/html"),
    ("acct user outcome results ok", "GET", "/accounts/{acct}/outcomes/users/{s1}", "ap", None, "text/html"),
    ("user outcomes 500 error report", "GET", "/users/{t1}/outcomes", "t1p", None, "text/html"),
    # 5. Outcomes HTML writes (create, update, patch, destroy, add_outcome, align, remove_alignment)
    ("course outcome post student 403", "POST", "/courses/{course}/outcomes", "s1p", lambda d: {"learning_outcome": {"short_description": "N", "title": "N"}}, "application/json"),
    ("course outcome post teacher ok", "POST", "/courses/{course}/outcomes", "t1p", lambda d: {"learning_outcome": {"short_description": "NewCO", "title": "New Course Outcome"}}, "application/json"),
    ("course outcome put teacher ok", "PUT", "/courses/{course}/outcomes/{co_del}", "t1p", lambda d: {"learning_outcome": {"title": "Upd CO"}}, "application/json"),
    ("course outcome patch teacher ok", "PATCH", "/courses/{course}/outcomes/{co_del}", "t1p", lambda d: {"learning_outcome": {"title": "Patch CO"}}, "application/json"),
    ("course outcome delete teacher ok", "DELETE", "/courses/{course}/outcomes/{co_del}", "t1p", None, "application/json"),
    ("course add_outcome teacher ok", "POST", "/courses/{course}/outcomes/add_outcome", "t1p", lambda d: {"learning_outcome_id": d["ao"], "learning_outcome_group_id": d["course_root_og"]}, "application/json"),
    ("course align teacher ok", "POST", "/courses/{course}/outcomes/{ao}/alignments", "t1p", lambda d: {"asset_string": f"assignment_{d['a1']}"}, "application/json"),
    ("course remove_alignment ok", "DELETE", "/courses/{course}/outcomes/{co}/alignments/{al}", "t1p", None, "application/json"),
    ("acct outcome post admin ok", "POST", "/accounts/{acct}/outcomes", "ap", lambda d: {"learning_outcome": {"short_description": "NewAO", "title": "New Acct Outcome"}}, "application/json"),
    ("acct outcome put admin ok", "PUT", "/accounts/{acct}/outcomes/{ao_del}", "ap", lambda d: {"learning_outcome": {"title": "Upd AO"}}, "application/json"),
    ("acct outcome patch admin ok", "PATCH", "/accounts/{acct}/outcomes/{ao_del}", "ap", lambda d: {"learning_outcome": {"title": "Patch AO"}}, "application/json"),
    ("acct outcome delete admin ok", "DELETE", "/accounts/{acct}/outcomes/{ao_del}", "ap", None, "application/json"),
    ("acct add_outcome admin ok", "POST", "/accounts/{acct}/outcomes/add_outcome", "ap", lambda d: {"learning_outcome_id": d["ao"], "learning_outcome_group_id": d["acct_root_og"]}, "application/json"),
]

n = ok = 0
for label, method, path, who, body_fn, accept in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = dict(s["sides"][side])
        p = path.format(**d)
        body = body_fn(d) if callable(body_fn) else body_fn
        raw = fetch(base, method, p, d[who] if who else None, body, accept)
        res[side] = (raw[0],) + tuple(norm(d, x) if x else x for x in raw[1:])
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
print(f"{ok}/{n} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["course"], d["acct"])
