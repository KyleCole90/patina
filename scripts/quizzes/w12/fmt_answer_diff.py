#!/usr/bin/env python3
"""Gate 1: quiz_submission_questions#formatted_answer for numeric and non-numeric answers."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "fmt_answer_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])


def get(base, s, ans):
    q = urllib.parse.urlencode({"answer": ans, "validation_token": s["token"], "attempt": s["attempt"]})
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s["student"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/quiz_submissions/{s['qs']}/questions/{s['qq']}/formatted_answer?{q}", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")


ok = n = 0
for ans in ("abcd", "99.9000000", "12", "-0.50", "x.y", "--", "  "):
    a, b = get(RAILS, seed["rails"], ans), get(RUST, seed["rust"], ans)
    n += 1
    if a == b:
        ok += 1
        print("OK  ", repr(ans), a)
    else:
        print("DIFF", repr(ans), a, b)
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
