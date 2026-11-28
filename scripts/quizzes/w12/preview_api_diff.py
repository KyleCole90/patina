#!/usr/bin/env python3
"""Gate 1: quiz_submissions API create with preview (a teacher's preview submission; a student's 403)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "preview_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def post(base, s, ps, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/quizzes/{s['all']}/submissions",
                                                          data=json.dumps(body).encode(), method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode(errors="replace")
    b = re.sub(r'"validation_token":"[0-9a-f]+"', '"validation_token":"V"', b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", b)
    cookie = any(c.startswith("_normandy_session=") for c in (r.headers.get_all("Set-Cookie") or []))
    return r.status, re.sub(r"\d+", "N", b), cookie


def state(s):
    return psql(f"select workflow_state, attempt, user_id is null, temporary_user_code like 'tmp_%', was_preview, "
                f"(select count(*) from quiz_submission_events where quiz_submission_id=qs.id) from quiz_submissions qs where quiz_id={s['all']} order by id")


ok = 0
cases = [("teacher preview", "teacher", {"preview": True}), ("teacher preview string", "teacher", {"preview": "1"})]
if "student" in seed["rails"]:
    cases.append(("student preview", "student", {"preview": True}))
for name, who, body in cases:
    a = (post(RAILS, seed["rails"], seed["rails"][who], body), state(seed["rails"]))
    b = (post(RUST, seed["rust"], seed["rust"][who], body), state(seed["rust"]))
    if a == b:
        ok += 1
        print("OK  ", name, str(a)[:240])
    else:
        print("DIFF", name, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
