#!/usr/bin/env python3
"""Gate 1: GradingSchemesJsonController create/destroy/unarchive/grouped_list/used_locations
and the PUT account_default, PATCH grading_standards. Side a -> Rails, b -> Rust."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def fetch(base, method, path, pid, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "User-Agent": "gate1"}
    data = None
    if body is not None:
        data = json.dumps(body).encode(); h["Content-Type"] = "application/json"
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e: r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Link"), r.read().decode()
def norm(d, x):
    x = x if isinstance(x, str) else repr(x)
    if x.startswith("<!DOCTYPE"):  # an error page: compare its title
        m = re.search(r"<title>(.*?)</title>", x, re.S)
        x = "HTML " + (m.group(1).strip() if m else "?")
    keys = sorted(((k, v) for k, v in d.items() if isinstance(v, int)), key=lambda kv: -len(str(kv[1])))
    for k, v in keys: x = re.sub(rf'(?<![0-9a-fA-F]){v}(?![0-9a-fA-F])', k.upper(), x)
    x = re.sub(r'"current_user_(uuid|usage_metrics_id)":"[^"]*"', r'"current_user_\1":"M"', x)
    x = re.sub(r'"anonymous_id":"[^"]*"', '"anonymous_id":"M"', x)
    x = re.sub(r'"user_cache_key":"[^"]*"', '"user_cache_key":"M"', x)
    x = re.sub(r'"id":\d+,"title":"(Alpha|Zeta)"', r'"id":ASG,"title":"\1"', x)
    x = re.sub(r'"id":"\d+","title":"New"', '"id":"NEW","title":"New"', x)
    return re.sub(r'(admin|teacher|Sub |Course |Other )[ab]\b', r'\1X', x)
payload = {"title": "New", "points_based": False, "scaling_factor": 1.0, "data": [{"name": "A", "value": 0.9}, {"name": "F", "value": 0.0}]}
bad = {"title": "Bad", "points_based": False, "scaling_factor": 1.0, "data": [{"name": "A", "value": 0.9}]}
cases = []
for who in ["ap", "tp", None]:
    cases += [
        (f"grouped {who}", "GET", "/accounts/{acct}/grading_scheme_grouped", who, None),
        (f"grouped archived {who}", "GET", "/accounts/{acct}/grading_scheme_grouped?include_archived=true", who, None),
        (f"used courses {who}", "GET", "/accounts/{acct}/grading_schemes/{used}/used_locations", who, None),
        (f"used course asg {who}", "GET", "/accounts/{acct}/grading_schemes/{used}/used_locations/{c2}", who, None),
        (f"used accounts {who}", "GET", "/accounts/{acct}/grading_schemes/{used}/account_used_locations", who, None),
        (f"create {who}", "POST", "/accounts/{acct}/grading_schemes", who, payload),
        (f"unarchive {who}", "POST", "/accounts/{acct}/grading_schemes/{arch}/unarchive", who, None),
        (f"destroy {who}", "DELETE", "/accounts/{acct}/grading_schemes/{free}", who, None),
        (f"acct default {who}", "PUT", "/accounts/{acct}/grading_schemes/account_default", who, {"id": None}),
        (f"patch standard {who}", "PATCH", "/accounts/{acct}/grading_standards/{free}", who, {"grading_standard": {"title": "Patched"}}),
    ]
cases += [
    ("used page 2", "GET", "/accounts/{acct}/grading_schemes/{used}/used_locations?page=2&per_page=1", "ap", None),
    ("used course asg missing course", "GET", "/accounts/{acct}/grading_schemes/{used}/used_locations/999999", "ap", None),
    ("used missing", "GET", "/accounts/{acct}/grading_schemes/999999/used_locations", "ap", None),
    ("create invalid", "POST", "/accounts/{acct}/grading_schemes", "ap", bad),
    ("course create teacher", "POST", "/courses/{course}/grading_schemes", "tp", payload),
    ("unarchive active", "POST", "/accounts/{acct}/grading_schemes/{used}/unarchive", "ap", None),
    ("course unarchive", "POST", "/courses/{course}/grading_schemes/{arch}/unarchive", "tp", None),
    ("course destroy", "DELETE", "/courses/{course}/grading_schemes/{free}", "tp", None),
    ("destroy missing", "DELETE", "/accounts/{acct}/grading_schemes/999999", "ap", None),
    ("other side's scheme", "GET", "/accounts/{acct}/grading_schemes/{other_used}/used_locations", "ap", None),
]
n = ok = 0
for label, method, path, who, body in cases:
    res = {}
    for side, base, other in (("a", rails, "b"), ("b", rust, "a")):
        d = dict(s["sides"][side]); d["other_used"] = s["sides"][other]["used"]
        p = path.format(**d)
        r = fetch(base, method, p, d[who] if who else None, body)
        res[side] = tuple(norm(d, x) if x else x for x in r)
    n += 1; same = res["a"] == res["b"]; ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0])
    if not same:
        for i in range(4):
            a, b = str(res["a"][i]), str(res["b"][i])
            if a != b:
                j = next((j for j in range(min(len(a), len(b))) if a[j] != b[j]), min(len(a), len(b)))
                print("  field", i, "at", j, "rails:", repr(a[max(0, j - 100):j + 150])); print("  rust: ", repr(b[max(0, j - 100):j + 150]))
print(f"{ok}/{n} identical")
for side in "ab":
    d = s["sides"][side]; print("IDS", side, d["acct"], d["course"], d["admin"])
