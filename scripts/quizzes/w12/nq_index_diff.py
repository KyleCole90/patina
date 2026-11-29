#!/usr/bin/env python3
"""Gate 1: quizzes#index ENV.QUIZZES with New Quizzes present (teacher and student)."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"NQ_PAGE={os.environ.get('NQ_PAGE', 'on')}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "nq_index_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")


def norm(body):
    e = re.search(r"ENV = (\{.*?\});\n", body)
    if not e:
        return body[:300].split("\n")
    env = json.loads(e.group(1))
    keep = {k: env.get(k) for k in ("QUIZZES", "FLAGS", "URLS", "PERMISSIONS")}
    s = json.dumps(keep, indent=1)
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", s)
    s = re.sub(r"\b(Classic \w+|NQ \w+) [RS]\b", r"\1 X", s)
    return re.sub(r"\d{3,}", "N", s).split("\n")


ok = n = 0
for who in ("teacher", "student"):
    rs, us = seed["rails"], seed["rust"]
    a = get(RAILS, f"/courses/{rs['course']}/quizzes", rs[who])
    b = get(RUST, f"/courses/{us['course']}/quizzes", us[who])
    af, bf = norm(a[1]), norm(b[1])
    n += 1
    if a[0] == b[0] and af == bf:
        ok += 1
        print("OK  ", who, a[0])
    else:
        print("DIFF", who, a[0], b[0])
        for line in list(difflib.unified_diff(af, bf, "rails", "rust", lineterm="", n=1))[:60]:
            print("   ", line[:250])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
