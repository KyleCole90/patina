#!/usr/bin/env python3
"""Gate 1: GET quiz questions with course file links in question and answer HTML (api_user_content)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "qhtml_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode(errors="replace")
    b = re.sub(r"verifier=[^&\"\\]+", "verifier=V", b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", b)
    return r.status, re.sub(r"\d{3,}", "N", b)


ok = n = 0
for name, suffix in (("index", ""), ("index plain_html", "?include[]=plain_html"), ("show", "/{qq}")):
    rs, us = seed["rails"], seed["rust"]
    paths = []
    for s in (rs, us):
        p = f"/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/questions"
        if "{qq}" in suffix:
            first = json.loads(urllib.request.urlopen(urllib.request.Request((RAILS if s is rs else RUST) + p, headers={
                "Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Pseudonym": str(s["teacher"])})).read())[0]["id"]
            p += f"/{first}"
        else:
            p += suffix
        paths.append(p)
    a, b = get(RAILS, paths[0], rs["teacher"]), get(RUST, paths[1], us["teacher"])
    n += 1
    if a == b:
        ok += 1
        print("OK  ", name, a[0], a[1][:100], "| rewritten" if "data-api-endpoint" in a[1] else "| plain")
    else:
        print("DIFF", name, "\n  rails", a[1][:1500], "\n  rust ", b[1][:1500])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
