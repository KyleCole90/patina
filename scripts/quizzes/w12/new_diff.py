#!/usr/bin/env python3
"""Gate 1: quizzes#new (POST) with title, due_at (ISO and date-only) and assignment_group_id."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "new_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def post(base, s, query, xhr):
    h = {"Host": "www.example.com", "Accept": "application/json" if xhr else "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"])}
    if xhr:
        h["X-Requested-With"] = "XMLHttpRequest"
    try:
        r = OPENER.open(urllib.request.Request(f"{base}/courses/{s['course']}/quizzes/new{query}", data=b"", method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode(errors="replace") if xhr else ""
    return r.status, re.sub(r"\d+", "N", (r.headers.get("location") or "") + body)


def state(s):
    q = psql(f"select quiz_type, workflow_state, assignment_id is null, title, due_at, assignment_group_id = {s['group']}, "
             f"(select count(*) from versions where versionable_type='Quizzes::Quiz' and versionable_id=quizzes.id) "
             f"from quizzes where context_id={s['course']} order by id desc limit 1")
    return re.sub(r"\b(R|S)\b", "X", q) + " | asg " + psql(f"select count(*) from assignments where context_id={s['course']}")


def cases(s):
    return [
        ("plain", "", False),
        ("title, ISO due_at, group", f"?title=Quick&due_at=2030-05-01T10:00:00Z&assignment_group_id={s['group']}", False),
        ("xhr date-only due_at", f"?due_at=2030-05-01&assignment_group_id={s['group']}", True),
        ("name param", "?name=Named", True),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rq, rx), (_, sq, sx) in zip(rc, sc):
    a = (post(RAILS, seed["rails"], rq, rx), state(seed["rails"]))
    b = (post(RUST, seed["rust"], sq, sx), state(seed["rust"]))
    if a == b:
        ok += 1
        print("OK  ", n, a)
    else:
        print("DIFF", n, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
