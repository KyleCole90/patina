#!/usr/bin/env python3
"""Gate 1: GET /courses/:id/quizzes/:id/managed_quiz_data (graded, anonymous survey, no submissions)."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "managed_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Requested-With": "XMLHttpRequest", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode(errors="replace")
    if os.environ.get("DUMP"):
        open(f"/tmp/w12q-managed-{base[-6:-5]}-{path.rsplit('/', 2)[-2]}.html", "w").write(b)
    b = re.sub(r"_[0-9a-f]{8}@example", "_H@example", b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", b)
    b = re.sub(r"\b(MQ \w+|MT|Zed Student|Amy Student|Bo Student|W12 MQ) [RS]\b", r"\1 X", b).replace("_r_H@", "_x_H@").replace("_s_H@", "_x_H@")
    return r.status, r.headers.get("Content-Type"), re.sub(r"\d{3,}", "N", b).split("\n")


if os.environ.get("NEG"):
    # negative control: the rust twin's pending-review submission is graded
    subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-c",
                    f"UPDATE quiz_submissions SET workflow_state='complete' WHERE quiz_id={seed['rust']['quizzes']['graded']} "
                    "AND workflow_state='pending_review'"], capture_output=True)
ok = n = 0
for k in ("graded", "survey", "empty"):
    rs, us = seed["rails"], seed["rust"]
    a = get(RAILS, f"/courses/{rs['course']}/quizzes/{rs['quizzes'][k]}/managed_quiz_data", rs["teacher"])
    b = get(RUST, f"/courses/{us['course']}/quizzes/{us['quizzes'][k]}/managed_quiz_data", us["teacher"])
    n += 1
    if a == b:
        ok += 1
        print("OK  ", k, a[0], a[1])
    else:
        print("DIFF", k, a[:2], b[:2])
        for line in list(difflib.unified_diff(a[2], b[2], "rails", "rust", lineterm="", n=1))[:50]:
            print("   ", line[:250])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
