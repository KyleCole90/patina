#!/usr/bin/env python3
"""Gate 1: quizzes show/edit/index in blueprint and child courses (MASTER_COURSE_DATA, BLUEPRINT_COURSES_DATA)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "blueprint_setup.rb")).read(),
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
    body = r.read().decode(errors="replace")
    if "/api/v1/" in path:
        try:
            j = json.loads(body)
            keep = ("is_master_course_master_content", "is_master_course_child_content", "restricted_by_master_course", "master_course_restrictions")
            rows = j if isinstance(j, list) else [j]
            return r.status, re.sub(r"\d+", "N", json.dumps([{k: x.get(k) for k in keep} for x in rows], sort_keys=True))
        except Exception:
            return r.status, body[:200]
    env = {}
    m = re.search(r"ENV = (\{.*?\});\n", body)
    if m:
        try:
            full = json.loads(m.group(1))
            env = {k: full.get(k) for k in ("MASTER_COURSE_DATA", "BLUEPRINT_COURSES_DATA")}
            qz = full.get("QUIZZES") or {}
            keep = ("is_master_course_master_content", "is_master_course_child_content", "restricted_by_master_course", "master_course_restrictions")
            env["QUIZZES"] = {g: sorted(json.dumps({k: x.get(k) for k in keep}, sort_keys=True) for x in (qz.get(g) or [])) for g in ("assignment", "open", "surveys")}
        except Exception:
            env = {"unparsed": True}
    return r.status, re.sub(r"\d+", "N", json.dumps(env, sort_keys=True))


def cases(s):
    t = s["teacher"]
    return [
        ("master show", f"/courses/{s['master']}/quizzes/{s['mq']}"),
        ("master show locked", f"/courses/{s['master']}/quizzes/{s['locked']}"),
        ("master edit locked", f"/courses/{s['master']}/quizzes/{s['locked']}/edit"),
        ("master index", f"/courses/{s['master']}/quizzes"),
        ("child show synced", f"/courses/{s['child']}/quizzes/{s['cq']}"),
        ("child edit unsynced", f"/courses/{s['child']}/quizzes/{s['cfree']}/edit"),
        ("child index", f"/courses/{s['child']}/quizzes"),
        ("api index master", f"/api/v1/courses/{s['master']}/quizzes"),
        ("api index child", f"/api/v1/courses/{s['child']}/quizzes"),
        ("api show child synced", f"/api/v1/courses/{s['child']}/quizzes/{s['cq']}"),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rp), (_, sp) in zip(rc, sc):
    a, b = get(RAILS, rp, seed["rails"]["teacher"]), get(RUST, sp, seed["rust"]["teacher"])
    a = (a[0], re.sub(r"(R|S)\b", "X", a[1]))
    b = (b[0], re.sub(r"(R|S)\b", "X", b[1]))
    if a == b:
        ok += 1
        print("OK  ", n, a[0], a[1][:200])
    else:
        print("DIFF", n, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
