"""Gate 1: POST .../provisional_grades/:id/select with _method=PUT. Usage: RAILS RUST SETUP_JSON DB"""
import json, re, subprocess, sys, urllib.request, urllib.error, urllib.parse
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def post(base, path, p, form, hdr=None):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(p), **(hdr or {})}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="POST"))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def body(b, w):
    b = b[9:] if b.startswith("while(1);") else b
    for k in ("a", "g1", "g2", "sub"):
        b = re.sub(rf"\b{w[k]}\b", k.upper(), b)
    b = re.sub(r'"(selected_provisional_grade_id|provisional_grade_id)":(\d+)', r'"\1":"ID"', b)
    return b if not b.lstrip().startswith("<") else b[:0] + "HTML"
def row(w):
    return sql(f"select coalesce((select case selected_provisional_grade_id when {w['g1']} then 'g1' when {w['g2']} then 'g2' end from moderated_grading_selections where assignment_id={w['a']}), 'none')")
c = S["course"]
cases = [
    ("grader refused", S["pg"], "g1", {"_method": "PUT"}, None),
    ("moderator selects g1", S["pm"], "g1", {"_method": "put"}, None),
    ("moderator selects g2 header override", S["pm"], "g2", {}, {"X-HTTP-Method-Override": "PUT"}),
    ("student refused", S["ps"], "g2", {"_method": "PUT"}, None),
    ("bad pg id", S["pm"], None, {"_method": "PUT"}, None),
]
same = total = 0
for name, p, g, form, hdr in cases:
    res = []
    for base, w in ((RAILS, S["rails"]), (RUST, S["rust"])):
        gid = w[g] if g else 999999999
        st, b = post(base, f"/api/v1/courses/{c}/assignments/{w['a']}/provisional_grades/{gid}/select", p, form, hdr)
        res.append((st, body(b, w), row(w)))
    ok = res[0] == res[1]
    total += 1; same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][2])
    if not ok:
        print("  rails", res[0]); print("  rust ", res[1])
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
