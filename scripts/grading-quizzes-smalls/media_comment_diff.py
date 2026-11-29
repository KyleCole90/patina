"""Gate 1: submission_json media_comment, Rails vs Rust. Usage: RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def req(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(s[who]), "X-Canvas-Test-Domain-Root-Account": str(s["root"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    try: body = json.loads(body)
    except Exception: pass
    return r.status, body
c, a = s["course"], s["a"]
cases = [
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s1']}"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s2']}"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions?include[]=submission_history"),
    ("t1", f"/api/v1/courses/{c}/assignments/{a}/submissions/self"),
    ("t1", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s2']}"),  # refused
    ("out", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s1']}"),  # refused
    ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions.json?include[]=submission_comments"),
    ("teacher", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s1']}.json?include[]=submission_comments"),
    ("t1", f"/api/v1/courses/{c}/assignments/{a}/submissions/self?include[]=submission_comments"),
    ("t2", f"/api/v1/courses/{c}/assignments/{a}/submissions/{s['s1']}?include[]=submission_comments"),  # refused
    ("teacher", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&include[]=submission_comments"),
]
def walk(x, y, path=""):
    if type(x) != type(y) or not isinstance(x, (dict, list)):
        if x != y:
            print("   ", path, json.dumps(x)[:300], "|", json.dumps(y)[:300])
        return
    if isinstance(x, dict):
        if list(x) != list(y):
            print("   ", path, "key order differs", [k for k in x if k not in y], [k for k in y if k not in x])
        for k in sorted(set(x) | set(y)):
            walk(x.get(k), y.get(k), f"{path}.{k}")
    else:
        if len(x) != len(y):
            print("   ", path, "len", len(x), len(y))
        for i, (a, b) in enumerate(zip(x, y)):
            walk(a, b, f"{path}[{i}]")
same = 0
for who, p in cases:
    x, y = req(rails, p, who), req(rust, p, who)
    ok = x == y; same += ok
    print("SAME" if ok else "DIFF", x[0], y[0], who, p)
    if not ok:
        walk(x[1], y[1])
    elif isinstance(x[1], dict) and "media_comment" in x[1]:
        print("  ", json.dumps(x[1]["media_comment"]))
print(f"{same} of {len(cases)} identical")
