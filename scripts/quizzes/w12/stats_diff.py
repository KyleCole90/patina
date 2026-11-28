#!/usr/bin/env python3
"""Gate 1: quiz statistics API (student + item analysis) and the quiz_statistics rows it creates."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "stats_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(sql):
    return subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-At", f"canvas_test_{SLOT}", "-c", sql],
                          capture_output=True, text=True).stdout.strip()


def get(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")


def norm_str(x):
    x = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "T", x)
    x = re.sub(r"\b(S\d|ST) [RS]\b", r"\1 X", x)
    x = re.sub(r"^[0-9a-f]{32}$", "MD5", x)
    return re.sub(r"\d{3,}", "N", x)


def walk(v):
    if isinstance(v, dict):
        # the twins' real attempt durations differ
        return {norm_str(k): ("D" if k == "duration_average" else walk(x)) for k, x in v.items()}
    if isinstance(v, list):
        return [walk(x) for x in v]
    if isinstance(v, str):
        return norm_str(v)
    if isinstance(v, int) and not isinstance(v, bool) and v >= 100:
        return "N"
    return v


def norm(body):
    try:
        return json.dumps(walk(json.loads(body)), indent=1).split("\n")
    except ValueError:
        return body.split("\n")


def state(s):
    return psql(f"SELECT report_type, includes_all_versions, includes_sis_ids, anonymous, count(*) FROM quiz_statistics "
                f"WHERE quiz_id={s['quiz']} GROUP BY 1,2,3,4 ORDER BY 1,2,3,4").replace("\n", "; ")


def cases(s):
    base = f"/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/statistics"
    return [
        ("index", base),
        ("index all_versions", base + "?all_versions=1"),
        ("index section", base + f"?section_ids[]={s['section2']}"),
        ("index again", base),
    ]


if os.environ.get("NEG"):
    # negative control: one rust-twin attempt scores a point higher
    psql(f"UPDATE quiz_submissions SET score = score + 1, kept_score = kept_score + 1 WHERE id = "
         f"(SELECT min(id) FROM quiz_submissions WHERE quiz_id = {seed['rust']['quiz']} AND score > 0)")
ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rp), (_, sp) in zip(rc, sc):
    a, b = get(RAILS, rp, seed["rails"]["teacher"]), get(RUST, sp, seed["rust"]["teacher"])
    an, bn = norm(a[1]), norm(b[1])
    ast, bst = state(seed["rails"]), state(seed["rust"])
    if os.environ.get("DUMP"):
        open(f"/tmp/w12q-stats-{n.replace(' ', '_')}-rails.json", "w").write(a[1])
        open(f"/tmp/w12q-stats-{n.replace(' ', '_')}-rust.json", "w").write(b[1])
    if a[0] == b[0] and an == bn and ast == bst:
        ok += 1
        print("OK  ", n, a[0], ast)
    else:
        print("DIFF", n, a[0], b[0], "|", ast, "|", bst)
        for line in list(difflib.unified_diff(an, bn, "rails", "rust", lineterm="", n=2))[:80]:
            print("   ", line[:250])
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
