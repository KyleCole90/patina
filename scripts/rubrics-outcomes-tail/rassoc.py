#!/usr/bin/env python3
"""Gate 1: Batch 2 — rubric_associations create/update/destroy (course, api, account, assignment, user) + /users/:id/rubrics + auditable destroy."""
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
        # Strip dynamic nonces/tokens/env if full HTML comparison is needed; check title + key markers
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
    x = re.sub(r'"rubric_id":\d+', '"rubric_id":RID', x)
    x = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', 'TIME', x)
    x = re.sub(r'\b(teacher1|student1|admin|Course|Course2|Sub|R1|R2|ROther|RAcct|A1|A2|AAnon) [ab]\b', r'\1 X', x)
    x = re.sub(r'C2?[ab]\b', 'CX', x)
    return x

cases = [
    # 1. API & Course rubric_associations#update (PUT/PATCH)
    ("api assoc put logged out", "PUT", "/api/v1/courses/{course}/rubric_associations/{g1}", None, lambda d: {"rubric_association": {"use_for_grading": True}}, "application/json"),
    ("api assoc put student 403", "PUT", "/api/v1/courses/{course}/rubric_associations/{g1}", "s1p", lambda d: {"rubric_association": {"use_for_grading": True}}, "application/json"),
    ("api assoc put teacher ok", "PUT", "/api/v1/courses/{course}/rubric_associations/{g1}", "t1p", lambda d: {"rubric_association": {"use_for_grading": True, "hide_score_total": False}}, "application/json"),
    ("course assoc put teacher ok", "PUT", "/courses/{course}/rubric_associations/{g1}", "t1p", lambda d: {"rubric_association": {"use_for_grading": False, "hide_score_total": True}}, "application/json"),
    ("course assoc patch teacher ok", "PATCH", "/courses/{course}/rubric_associations/{g1}", "t1p", lambda d: {"rubric_association": {"use_for_grading": True, "hide_score_total": False}}, "application/json"),
    # 2. Account rubric_associations create/update (POST/PUT/PATCH)
    ("acct assoc post teacher 403", "POST", "/accounts/{acct}/rubric_associations", "t1p", lambda d: {"rubric_association": {"rubric_id": d["r_acct"], "association_type": "Account", "association_id": d["acct"], "purpose": "bookmark"}}, "application/json"),
    ("acct assoc put admin ok", "PUT", "/accounts/{acct}/rubric_associations/{b_acct}", "ap", lambda d: {"rubric_association": {"title": "Updated Acct"}}, "application/json"),
    ("acct assoc patch admin ok", "PATCH", "/accounts/{acct}/rubric_associations/{b_acct}", "ap", lambda d: {"rubric_association": {"title": "Patched Acct"}}, "application/json"),
    # 3. Assignment /rubric create, put, patch, delete
    ("asgn rubric post student 403", "POST", "/courses/{course}/assignments/{a2}/rubric", "s1p", lambda d: {"rubric_association": {"rubric_id": d["r2"], "association_type": "Assignment", "association_id": d["a2"], "purpose": "grading"}}, "application/json"),
    ("asgn rubric post teacher ok", "POST", "/courses/{course}/assignments/{a2}/rubric", "t1p", lambda d: {"rubric_association": {"rubric_id": d["r2"], "association_type": "Assignment", "association_id": d["a2"], "purpose": "grading", "use_for_grading": False}}, "application/json"),
    ("asgn rubric put teacher ok", "PUT", "/courses/{course}/assignments/{a2}/rubric?id={created_ra}", "t1p", lambda d: {"rubric_association": {"hide_score_total": True}}, "application/json"),
    ("asgn rubric patch teacher ok", "PATCH", "/courses/{course}/assignments/{a2}/rubric?id={created_ra}", "t1p", lambda d: {"rubric_association": {"hide_score_total": False}}, "application/json"),
    ("asgn rubric delete teacher ok", "DELETE", "/courses/{course}/assignments/{a2}/rubric?id={created_ra}", "t1p", None, "application/json"),
    # 4. Auditable (anonymous/moderated) assignment destroy!
    ("auditable assoc delete ok", "DELETE", "/courses/{course}/rubric_associations/{g_anon}", "t1p", None, "application/json"),
    # 5. User rubric_associations (POST/PUT/PATCH/DELETE)
    ("user assoc post logged out", "POST", "/users/{t1}/rubric_associations", None, lambda d: {"rubric_association": {"rubric_id": d["r2"]}}, "application/json"),
    ("user assoc post unauthorized", "POST", "/users/{t1}/rubric_associations", "t1p", lambda d: {"rubric_association": {"rubric_id": d["r2"]}}, "application/json"),
    ("user assoc put unauthorized", "PUT", "/users/{t1}/rubric_associations/{b_user}", "t1p", lambda d: {"rubric_association": {"title": "Nope"}}, "application/json"),
    ("user assoc patch unauthorized", "PATCH", "/users/{t1}/rubric_associations/{b_user}", "t1p", lambda d: {"rubric_association": {"title": "Nope"}}, "application/json"),
    ("user assoc delete unauthorized", "DELETE", "/users/{t1}/rubric_associations/{b_user}", "t1p", None, "application/json"),
    # 6. /users/:id/rubrics (GET index, GET show, POST, PUT, PATCH, DELETE)
    ("user rubrics index logged out", "GET", "/users/{t1}/rubrics", None, None, "text/html"),
    ("user rubrics index other user 401", "GET", "/users/{t1}/rubrics", "s1p", None, "text/html"),
    ("user rubrics index self 200", "GET", "/users/{t1}/rubrics", "t1p", None, "text/html"),
    ("user rubrics show other user 401", "GET", "/users/{t1}/rubrics/{r2}", "s1p", None, "text/html"),
    ("user rubrics show missing 404", "GET", "/users/{t1}/rubrics/999999", "t1p", None, "text/html"),
    ("user rubrics show self 200", "GET", "/users/{t1}/rubrics/{r2}", "t1p", None, "text/html"),
    ("user rubrics post unauthorized", "POST", "/users/{t1}/rubrics", "t1p", lambda d: {"rubric": {"title": "X"}}, "application/json"),
    ("user rubrics put unauthorized", "PUT", "/users/{t1}/rubrics/{r2}", "t1p", lambda d: {"rubric": {"title": "X"}}, "application/json"),
    ("user rubrics patch unauthorized", "PATCH", "/users/{t1}/rubrics/{r2}", "t1p", lambda d: {"rubric": {"title": "X"}}, "application/json"),
    ("user rubrics delete unauthorized", "DELETE", "/users/{t1}/rubrics/{r2}", "t1p", None, "application/json"),
]

created = {"a": {}, "b": {}}
n = ok = 0
for label, method, path, who, body_fn, accept in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = dict(s["sides"][side])
        d.update(created[side])
        p = path.format(**d)
        body = body_fn(d) if callable(body_fn) else body_fn
        raw = fetch(base, method, p, d[who] if who else None, body, accept)
        if label == "asgn rubric post teacher ok" and raw[0] == 200:
            created[side]["created_ra"] = json.loads(raw[3])["rubric_association"]["id"]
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
    print("IDS", side, d["course"], d["acct"], d["a1"], d["a2"], d["a_anon"])
