#!/usr/bin/env python3
"""Gate 1: DELETE quiz report (abort) of a generated CSV: attachment and progress rows."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "report_abort_setup.rb")).read(),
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


def state(s, sid):
    return norm(" | ".join([
        psql(f"SELECT count(*) FROM attachments WHERE context_type='Quizzes::QuizStatistics' AND context_id={sid}"),
        psql(f"SELECT count(*) FROM progresses WHERE context_type='Quizzes::QuizStatistics' AND context_id={sid}"),
        psql(f"SELECT count(*) FROM quiz_statistics WHERE id={sid}"),
    ]))


ok = n = 0
for k in ("plain", "tracked"):
    rs, us = seed["rails"], seed["rust"]
    a = delete(RAILS, f"/api/v1/courses/{rs['course']}/quizzes/{rs['quiz']}/reports/{rs[k]}", rs["teacher"], "application/json")
    b = delete(RUST, f"/api/v1/courses/{us['course']}/quizzes/{us['quiz']}/reports/{us[k]}", us["teacher"], "application/json")
    for name, x, y in (("response", a, b), ("state", state(rs, rs[k]), state(us, us[k]))):
        n += 1
        if x == y:
            ok += 1
            print("OK  ", k, name, str(x)[:200])
        else:
            print("DIFF", k, name, "\n  rails", x, "\n  rust ", y)
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
