#!/usr/bin/env python3
"""Gate 1: quiz_submission_events#index for an earlier attempt (its version's started_at)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "events_hist_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def get(base, s, query=""):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/submissions/{s['qs']}/events{query}", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "T", r.read().decode(errors="replace"))
    return r.status, re.sub(r"\d+", "N", r.headers.get("link") or ""), re.sub(r"\d{3,}", "N", body)


ok = 0
for name, q in (("attempt 1", "?attempt=1"), ("attempt 2", "?attempt=2"), ("attempt 1 page 2", "?attempt=1&page=2&per_page=1")):
    a, b = get(RAILS, seed["rails"], q), get(RUST, seed["rust"], q)
    if a == b:
        ok += 1
        print("OK  ", name, a)
    else:
        print("DIFF", name, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/3 identical")
sys.exit(0 if ok == 3 else 1)
