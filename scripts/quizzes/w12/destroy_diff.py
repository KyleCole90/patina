#!/usr/bin/env python3
"""Gate 1: web quizzes#destroy of a graded quiz (html redirect and json), with the rows it changes."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "destroy_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def psql(sql):
    return subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-At", f"canvas_test_{SLOT}", "-c", sql],
                          capture_output=True, text=True).stdout.strip()


def delete(base, path, ps, accept):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    if "json" in accept:
        h["X-Requested-With"] = "XMLHttpRequest"
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=b"", method="DELETE", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode(errors="replace")
    return r.status, norm(re.sub(r"https?://[^/\"]+", "", r.headers.get("Location") or "")), body


def norm(x):
    x = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", x)
    x = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?(Z|\+00)?", "T", x)
    x = re.sub(r"\b(Gone (html|json)|DT|DS\d|Keep|W12 Destroy) [RS]\b", r"\1 X", x)
    return re.sub(r"\d{3,}", "N", x)


def state(s, q):
    c = s["course"]
    rows = [
        psql(f"SELECT workflow_state, deleted_at IS NOT NULL FROM quizzes WHERE id={q}"),
        psql(f"SELECT a.workflow_state, a.title FROM assignments a JOIN quizzes q ON q.assignment_id=a.id WHERE q.id={q}"),
        psql(f"SELECT s.workflow_state, count(*) FROM submissions s JOIN quizzes q ON q.assignment_id=s.assignment_id "
             f"WHERE q.id={q} GROUP BY 1 ORDER BY 1"),
        psql(f"SELECT v.yaml FROM versions v JOIN quizzes q ON q.assignment_id=v.versionable_id "
             f"WHERE v.versionable_type='Assignment' AND q.id={q} ORDER BY v.number"),
        psql(f"SELECT current_score, final_score FROM scores sc JOIN enrollments e ON e.id=sc.enrollment_id "
             f"WHERE e.course_id={c} AND e.type='StudentEnrollment' AND sc.course_score ORDER BY e.id"),
        psql(f"SELECT content_type, workflow_state FROM content_tags WHERE context_id={c} AND context_type='Course' ORDER BY id"),
    ]
    return norm(" | ".join(r.replace("\n", "; ") for r in rows))


ok = 0
n = 0
for i, accept in enumerate(("text/html", "application/json")):
    rs, us = seed["rails"], seed["rust"]
    a = delete(RAILS, f"/courses/{rs['course']}/quizzes/{rs['quizzes'][i]}", rs["teacher"], accept)
    b = delete(RUST, f"/courses/{us['course']}/quizzes/{us['quizzes'][i]}", us["teacher"], accept)
    if os.environ.get("DUMP"):
        open(f"/tmp/w12q-destroy-{i}-rails.txt", "w").write(a[2])
        open(f"/tmp/w12q-destroy-{i}-rust.txt", "w").write(b[2])
    for name, x, y in (("response", (a[0], a[1], norm(a[2])), (b[0], b[1], norm(b[2]))),
                       ("state", state(rs, rs["quizzes"][i]), state(us, us["quizzes"][i]))):
        n += 1
        if x == y:
            ok += 1
            print("OK  ", accept, name, str(x)[:200])
        else:
            print("DIFF", accept, name, "\n  rails", x, "\n  rust ", y)
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
