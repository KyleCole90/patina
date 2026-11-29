#!/usr/bin/env python3
"""Gate 1: a student's GET quizzes/assignment_overrides with differentiation tag and group overrides."""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "difftag_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])


def get(base, s):
    q = urllib.parse.urlencode({"quiz_assignment_overrides[][quiz_ids][]": s["quiz"]})
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s["student"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/quizzes/assignment_overrides?{q}", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", r.read().decode(errors="replace"))
    return r.status, re.sub(r"\d{3,}", "N", b)


ok = n = 0
for i, name in enumerate(("tags allowed", "tags not allowed")):
    a, b = get(RAILS, seed["rails"][i]), get(RUST, seed["rust"][i])
    n += 1
    if a == b:
        ok += 1
        print("OK  ", name, a)
    else:
        print("DIFF", name, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
