#!/usr/bin/env python3
"""Gate 1: the quiz edit page with SIS grade export on."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "sis_setup.rb")).read(),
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
    m = re.search(r'<div id="content".*?(?=<div id="right-side|$)', body, re.S)
    s = m.group(0) if m else body[:2000]
    s = re.sub(r"verifier=[^&\"]+", "verifier=V", s)
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", s)
    s = re.sub(r"\d+", "N", s)
    s = re.sub(r"\s+", " ", s)
    s = re.sub(r"\s*<", "<", s)
    s = re.sub(r">\s*", ">", s)
    return s.replace(">", ">\n")


def cases(s):
    out = [(f"edit quiz {i}", f"/courses/{s['course']}/quizzes/{q}/edit") for i, q in enumerate(s["quizzes"])]
    out.append(("edit plain", f"/courses/{s['plain']}/quizzes/{s['plain_quiz']}/edit"))
    return out


def facts(x):
    m = re.search(r'<p class="option-caption"><strong>Options</strong></p>(.*?)Shuffle Answers', x, re.S)
    return re.sub(r"\s+", " ", m.group(1)).strip() if m else "NO OPTIONS"


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rp), (_, sp) in zip(rc, sc):
    a, b = get(RAILS, rp, seed["rails"]["teacher"]), get(RUST, sp, seed["rust"]["teacher"])
    af, bf = facts(a[1]), facts(b[1])
    af, bf = re.sub(r"\d+", "N", af), re.sub(r"\d+", "N", bf)
    if a[0] == b[0] and af == bf:
        ok += 1
        print("OK  ", n, a[0], af[:160])
    else:
        print("DIFF", n, a[0], b[0])
        print("    rails:", af[:400])
        print("    rust: ", bf[:400])
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
