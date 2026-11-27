#!/usr/bin/env python3
"""Gate 1: PUT /api/v1/courses/:id/quizzes/:id with date-only due/lock/unlock ("fancy midnight")."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "dates_setup.rb")).read(),
                     capture_output=True, text=True).stdout
seed = json.loads(out.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def put(base, path, ps, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=json.dumps(body).encode(), method="PUT", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode()
    try:
        j = json.loads(b)
        if isinstance(j, dict):
            j = {k: j.get(k) for k in ("due_at", "lock_at", "unlock_at", "title", "errors", "status")}
    except Exception:
        j = b[:200]
    return r.status, j


def cases(s):
    c, q = s["course"], s["quizzes"]
    p = lambda i: f"/api/v1/courses/{c}/quizzes/{q[i]}"
    return [
        ("due+lock+unlock date-only", p(0), s["teacher"], {"quiz": {"due_at": "Sat, 17 Mar 2018", "lock_at": "Sat, 17 Mar 2018", "unlock_at": "Fri, 16 Mar 2018"}}),
        ("due date-only", p(1), s["teacher"], {"quiz": {"due_at": "Sat, 17 Mar 2018"}}),
        ("lock date-only", p(2), s["teacher"], {"quiz": {"lock_at": "Sun, 18 Mar 2018"}}),
        ("iso date-only", p(3), s["teacher"], {"quiz": {"due_at": "2018-03-20"}}),
        ("student refused", p(3), s["student"], {"quiz": {"due_at": "2018-03-21"}}),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rp, rw, b), (_, sp, sw, _) in zip(rc, sc):
    a, z = put(RAILS, rp, rw, b), put(RUST, sp, sw, b)
    a = json.loads(re.sub(r"D\d (R|S)", "D", json.dumps(a)))
    z = json.loads(re.sub(r"D\d (R|S)", "D", json.dumps(z)))
    if a == z:
        ok += 1
        print("OK  ", n, a)
    else:
        print("DIFF", n, a, z)
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
