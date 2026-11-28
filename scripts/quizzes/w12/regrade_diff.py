#!/usr/bin/env python3
"""Gate 1: regraded quiz show pages and results."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "regrade_setup.rb")).read(),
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
    c, q = s["course"], s["quiz"]
    return [
        ("show student 1", f"/courses/{c}/quizzes/{q}", s["students"][0]),
        ("show student 2", f"/courses/{c}/quizzes/{q}", s["students"][1]),
        ("history teacher", f"/courses/{c}/quizzes/{q}/history?user_id=STUDENT", s["teacher"]),
        ("versions student 1", f"/courses/{c}/quizzes/{q}/submission_versions", s["students"][0]),
    ]


def facts(x):
    pats = [r'<div class="ui-state-warning[^"]*regraded-warning">.*?</div>', r"<span class=user-regrade-points>.*?</span> pts</span>",
            r"Original Score: [^<]*", r"This question has been regraded\.", r'<div class="user_points"[^>]*>.*?</div>',
            r'<span class="score_value">[^<]*</span>[^<]*', r'class="[^"]*regraded[^"]*"[^>]*>[^<]*']
    out = []
    flat = re.sub(r"\s+", " ", x.replace("\n", " "))
    for pt in pats:
        # the results renderer's quoting convention (as in results_diff.py)
        out += [re.sub(r"\s*([<>])\s*", r"\1", m.replace("'", '"').replace('"/>', '" />')) for m in re.findall(pt, flat)]
    return out


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
uid = lambda s: subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc",
                                f"select user_id from pseudonyms where id={s['students'][0]}"], capture_output=True, text=True).stdout.strip()
for (n, rp, rw), (_, sp, sw) in zip(rc, sc):
    rp, sp = rp.replace("STUDENT", uid(seed["rails"])), sp.replace("STUDENT", uid(seed["rust"]))
    a, b = get(RAILS, rp, rw), get(RUST, sp, sw)
    an, bn = norm(a[1]), norm(b[1])
    af, bf = facts(an), facts(bn)
    if a[0] == b[0] and af == bf and af:
        ok += 1
        print("OK  ", n, a[0], af[:4])
    else:
        print("DIFF", n, a[0], b[0])
        for line in list(difflib.unified_diff(af, bf, "rails", "rust", lineterm="", n=1))[:40]:
            print("   ", line[:250])
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
