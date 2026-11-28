"""Gate 1: submissions_clear_unread and mark_submission_item_read with an
invalid item, Rails vs Rust (twin courses; the content participation rows and
count are compared after each write)."""
import json, re, subprocess, sys, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_5",
                           "-tA", "-c", q], capture_output=True, text=True).stdout.strip()
def state(c):
    cp = sql(f"select string_agg(content_item || ':' || workflow_state || ':' || coalesce(root_account_id::text,'-'), ',' "
             f"order by content_id, content_item) from content_participations where user_id={c['u']}")
    cnt = sql(f"select unread_count from content_participation_counts where user_id={c['u']} and context_id={c['course']}")
    return cp, cnt
def put(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(who), "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "X-Canvas-Test-Reset": "1"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"", headers=h, method="PUT"))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def norm(t, c):
    for k in ("course", "section", "a", "u"):
        t = t.replace(str(c[k]), k.upper())
    return re.sub(r"\b\d{4,}\b", "N", t)
cases = [
    (lambda c: c["s"], lambda c: f"/api/v1/courses/{c['course']}/assignments/{c['a']}/submissions/{c['u']}/read/_invalid_"),
    (lambda c: c["t"], lambda c: f"/api/v1/courses/{c['course']}/submissions/{c['u']}/clear_unread"),
    (lambda c: s["admin"], lambda c: f"/api/v1/sections/{c['section']}/submissions/{c['u']}/clear_unread"),
    (lambda c: s["admin"], lambda c: f"/api/v1/courses/{c['course']}/submissions/999999999/clear_unread"),
    (lambda c: s["admin"], lambda c: f"/api/v1/courses/{c['course']}/submissions/{c['u']}/clear_unread"),
]
same = 0
for who, path in cases:
    a, b = s["a"], s["b"]
    x, y = put(rails, path(a), who(a)), put(rust, path(b), who(b))
    xs, ys = state(a), state(b)
    ok = (x[0], norm(x[1], a), xs) == (y[0], norm(y[1], b), ys); same += ok
    print("SAME" if ok else "DIFF", x[0], y[0], path(a).split("/", 4)[-1], xs)
    if not ok:
        print("  rails:", x[0], norm(x[1], a)[:400], xs); print("  rust: ", y[0], norm(y[1], b)[:400], ys)
print(f"{same} of {len(cases)} identical")
