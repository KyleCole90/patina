#!/usr/bin/env python3
"""Gate 1: a student's lock info for quizzes in an unpublished module."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "unpub_mod_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def api_lock(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    try:
        j = json.loads(r.read().decode(errors="replace"))
    except ValueError:
        return r.status, None
    rows = j if isinstance(j, list) else [j]
    keep = ("id", "locked_for_user", "lock_info", "lock_explanation")
    out = json.dumps(sorted(({k: x.get(k) for k in keep} for x in rows), key=lambda x: str(x["id"])), sort_keys=True)
    out = re.sub(r"\b(Hidden|Open|Later|UM only|UM both|UM pending) [RS]\b", r"\1 X", out)
    return r.status, re.sub(r"\d{3,}", "N", out)


def progressions(s):
    return psql(f"select m.name like 'Later%', p.workflow_state, p.current from context_module_progressions p join context_modules m "
                f"on m.id=p.context_module_id where m.context_id={s['course']} order by p.id").replace("\n", "; ")


ok = n = 0
for name, tpl in (("api show only", "/api/v1/courses/{course}/quizzes/{only}"), ("api show both", "/api/v1/courses/{course}/quizzes/{both}"),
                  ("api show pending", "/api/v1/courses/{course}/quizzes/{pending}"),
                  ("api index", "/api/v1/courses/{course}/quizzes")):
    rs, us = seed["rails"], seed["rust"]
    a = api_lock(RAILS, tpl.format(**rs), rs["student"])
    b = api_lock(RUST, tpl.format(**us), us["student"])
    a, b = (a, progressions(rs)), (b, progressions(us))
    n += 1
    if a == b:
        ok += 1
        print("OK  ", name, str(a)[:200])
    else:
        print("DIFF", name, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
