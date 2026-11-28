#!/usr/bin/env python3
"""Gate 1 for `wiki_page assignment_json`: pages API in a conditional-release
course, Rails vs Rust, comparing status, headers and JSON body.
Usage: http_diff_pages_cr.py RAILS_URL RUST_URL SETUP_JSON|-"""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]


def req(base, path, token):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1"}
    if token:
        h["Authorization"] = "Bearer " + s[token]
    try:
        resp = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        resp = e
    body = resp.read()
    return resp.status, {k: resp.headers.get(k) for k in HEADERS}, json.loads(body) if body else None


c = s["course_id"]
cases = []
for who in ("teacher", "student", "other", "observer", "outsider", None):
    cases.append((who, f"/api/v1/courses/{c}/pages"))
    cases.append((who, f"/api/v1/courses/{c}/pages?include[]=body"))
    for k in ("plain", "all", "ovr", "one", "two"):
        cases.append((who, f"/api/v1/courses/{c}/pages/{s[k]}"))
    cases.append((who, f"/api/v1/courses/{c}/pages/{s['all_id']}"))
same = diffs = 0
for who, path in cases:
    a, b = req(rails, path, who), req(rust, path, who)
    if a == b:
        same += 1
    else:
        diffs += 1
        print(f"DIFF {who} {path}:\n  rails={str(a)[:600]}\n  rust ={str(b)[:600]}")


# writes, after the reads: `wiki_page[assignment]` is ignored by the API
def send(base, method, path, payload):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Content-Type": "application/json",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + s["teacher"]}
    r = urllib.request.Request(base + path, data=json.dumps(payload).encode(), headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    body = resp.read()
    return resp.status, json.loads(body) if body else None


def strip(v, side):
    t = json.dumps(v).replace(f"Linked {side}", "Linked X").replace(f"linked-{side.lower()}", "linked-x")
    d = json.loads(t)
    if isinstance(d, dict):
        d.pop("page_id", None)
    return d


asg = {"set_assignment": "1", "assignment_group_id": "", "points_possible": "5"}
for side_a, side_b in (("A", "B"),):
    a = send(rails, "POST", f"/api/v1/courses/{c}/pages", {"wiki_page": {"title": f"Linked {side_a}", "assignment": asg}})
    b = send(rust, "POST", f"/api/v1/courses/{c}/pages", {"wiki_page": {"title": f"Linked {side_b}", "assignment": asg}})
    if (a[0], strip(a[1], side_a)) == (b[0], strip(b[1], side_b)):
        same += 1
    else:
        diffs += 1
        print(f"DIFF create_with_assignment:\n  rails={str(a)[:600]}\n  rust ={str(b)[:600]}")
    ua = send(rails, "PUT", f"/api/v1/courses/{c}/pages/linked-a", {"wiki_page": {"body": "<p>x</p>", "assignment": asg}})
    ub = send(rust, "PUT", f"/api/v1/courses/{c}/pages/linked-b", {"wiki_page": {"body": "<p>x</p>", "assignment": asg}})
    if (ua[0], strip(ua[1], side_a)) == (ub[0], strip(ub[1], side_b)):
        same += 1
    else:
        diffs += 1
        print(f"DIFF update_with_assignment:\n  rails={str(ua)[:600]}\n  rust ={str(ub)[:600]}")
da = send(rails, "POST", f"/api/v1/courses/{c}/pages/{s['dup_a']}/duplicate", {})
db_ = send(rust, "POST", f"/api/v1/courses/{c}/pages/{s['dup_b']}/duplicate", {})
def dup_norm(v, side):
    # parsed and compared as values (key order aside, like the reads above); each
    # side's own ids and copy name are noise
    t = json.dumps(strip(v, side)).replace(f"Dup {side}", "Dup X").replace(f"dup-{side.lower()}", "dup-x")
    t = re.sub(r'"(id|assignment_id|discussion_topic_id|assignment_group_id)": \d+', r'"\1": 0', t)
    d = json.loads(t)
    if isinstance(d, dict) and isinstance(d.get("assignment"), dict):
        d["assignment"] = {k: x for k, x in d["assignment"].items() if k not in ("secure_params", "lti_context_id", "html_url", "speed_grader_url", "submissions_download_url", "original_assignment_id")}
    return d


if (da[0], dup_norm(da[1], "A")) == (db_[0], dup_norm(db_[1], "B")):
    same += 1
else:
    diffs += 1
    na, nb = dup_norm(da[1], "A"), dup_norm(db_[1], "B")
    print("DIFF duplicate_with_assignment", da[0], db_[0])
    for k in sorted(set(na) | set(nb)):
        if na.get(k) != nb.get(k):
            if isinstance(na.get(k), dict) and isinstance(nb.get(k), dict):
                print("   ", k, [(x, na[k].get(x), nb[k].get(x)) for x in sorted(set(na[k]) | set(nb[k])) if na[k].get(x) != nb[k].get(x)])
            else:
                print("   ", k, repr(na.get(k))[:200], "|", repr(nb.get(k))[:200])
print(f"\nHTTP parity: {same} of {same + diffs} identical")
sys.exit(1 if diffs else 0)
