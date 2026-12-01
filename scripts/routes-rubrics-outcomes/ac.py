#!/usr/bin/env python3
"""Gate 1: outcome_groups_api#account_chain; was GradingSchemesJsonController create/destroy/unarchive/grouped_list/used_locations
and the PUT account_default, PATCH grading_standards. Side a -> Rails, b -> Rust."""
import json, re, sys, urllib.request, urllib.error
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
urllib.request.install_opener(urllib.request.build_opener(NoRedirect))
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def fetch(base, method, path, pid, accept):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "User-Agent": "gate1"}
    if accept == "xhr": h["Accept"] = "application/json"; h["X-Requested-With"] = "XMLHttpRequest"
    body = None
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
    x = re.sub(r'"id":\d+,"title"', '"id":G,"title"', x)
    x = re.sub(r'outcome_groups/\d+', 'outcome_groups/G', x)
    x = re.sub(r'"anonymous_id":"[^"]*"', '"anonymous_id":"M"', x)
    x = re.sub(r'"user_cache_key":"[^"]*"', '"user_cache_key":"M"', x)
    x = re.sub(r'"id":\d+,"title":"(Alpha|Zeta)"', r'"id":ASG,"title":"\1"', x)
    x = re.sub(r'"id":"\d+","title":"New"', '"id":"NEW","title":"New"', x)
    return re.sub(r'(admin|teacher|student|Sub |SubSub |Fresh |Course |Course2 )[ab]\b', r'\1X', x)
cases = []
for who in ["tp", "sp", "ap", None]:
    for path in ["/api/v1/courses/{course}/outcome_groups/account_chain", "/api/v1/accounts/{subsub}/outcome_groups/account_chain",
                 "/api/v1/accounts/{sub}/outcome_groups/account_chain", "/api/v1/courses/{course}/outcome_groups/account_chain?per_page=1&page=2",
                 "/api/v1/courses/{course}/outcome_groups/account_chain?page=0", "/api/v1/courses/999999/outcome_groups/account_chain"]:
        cases.append((f"{who} {path}", "GET", path, who, "application/json"))
cases.append(("creates root group", "GET", "/api/v1/courses/{course2}/outcome_groups/account_chain", "tp", "application/json"))
cases.append(("after create", "GET", "/api/v1/accounts/{fresh}/outcome_groups/account_chain", "ap", "application/json"))
n = ok = 0
for label, method, path, who, body in cases:
    res = {}
    for side, base, other in (("a", rails, "b"), ("b", rust, "a")):
        d = dict(s["sides"][side]); pass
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
    d = s["sides"][side]; print("IDS", side, d["sub"], d["subsub"], d["fresh"])
