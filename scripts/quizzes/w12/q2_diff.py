#!/usr/bin/env python3
"""Gate 1: POST content_exports export_type=quizzes2 with newquizzes_on_quiz_page (quizzes2_build_assignment)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "q2_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")
W = int(os.environ.get("W", "3000"))


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


import hashlib
KEYS = []


def norm(x):
    for k in KEYS:
        x = x.replace(k, "KEY")
    x = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", x)
    x = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d(:?\d\d)?)?", "T", x)
    x = re.sub(r"\b(Q2T|Q2S|W12 Q2) [RS]\b", r"\1 X", x)
    x = re.sub(r'"secure_params":"[^"]*"', '"secure_params":"JWT"', x)
    x = re.sub(r"[A-Za-z0-9]{40}", "TOKEN", x)
    return re.sub(r"\d{3,}", "N", x)


def send(base, s, path):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"", method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, norm(r.read().decode(errors="replace"))


def rows(s):
    c = s["course"]
    qs = [
        f"SELECT export_type, workflow_state, settings, progress, user_id IS NOT NULL, global_identifiers FROM content_exports WHERE context_id={c} AND context_type='Course' ORDER BY id",
        f"SELECT tag, completion, workflow_state, message, user_id IS NOT NULL, delayed_job_id IS NOT NULL FROM progresses WHERE context_type='ContentExport' AND context_id IN (SELECT id FROM content_exports WHERE context_id={c}) ORDER BY id",
        f"SELECT name, position, workflow_state, group_weight FROM assignment_groups WHERE context_id={c} ORDER BY id",
        f"SELECT a.title, a.points_possible, a.workflow_state, a.submission_types, a.settings, a.migrate_from_id IS NOT NULL, a.duplication_started_at IS NOT NULL, a.position, g.name, a.lti_context_id IS NOT NULL, a.peer_reviews, a.post_to_sis, a.only_visible_to_overrides, a.grading_type, a.muted, a.anonymous_grading, a.root_account_id IS NOT NULL, a.description, a.due_at, a.unlock_at, a.lock_at, a.all_day, a.migration_id FROM assignments a LEFT JOIN assignment_groups g ON g.id=a.assignment_group_id WHERE a.context_id={c} ORDER BY a.id",
        f"SELECT v.number, v.yaml FROM versions v JOIN assignments a ON v.versionable_type='Assignment' AND v.versionable_id=a.id WHERE a.context_id={c} ORDER BY v.id",
        f"SELECT s.workflow_state, s.submission_type, s.cached_due_date FROM submissions s JOIN assignments a ON a.id=s.assignment_id WHERE a.context_id={c} ORDER BY s.id",
        f"SELECT p.post_manually FROM post_policies p WHERE p.course_id={c} ORDER BY p.id",
        f"SELECT tag, strand, singleton, max_attempts, priority, run_at IS NOT NULL, regexp_replace(handler, 'ContentExport [0-9]+', 'ContentExport X') FROM delayed_jobs WHERE handler ~ ('ContentExport (' || (SELECT string_agg(id::text, '|') FROM content_exports WHERE context_id={c} AND context_type='Course') || ')\\n') ORDER BY id",
        f"SELECT content_type, tag_type, url FROM content_tags WHERE context_id={c} AND context_type='Course' ORDER BY id",
        f"SELECT count(*) FROM quizzes WHERE context_id={c}",
        f"SELECT tag, workflow_state, completion FROM progresses WHERE context_type='Course' AND context_id={c} ORDER BY id",
        f"SELECT tag, regexp_replace(singleton, '[0-9]+', 'N') FROM delayed_jobs WHERE singleton ~ ('[^0-9]0*{c}$') OR singleton ~ ('0{c}$') ORDER BY id",
    ]
    return [norm(psql(q).replace("\n", "; ")) for q in qs]


for side in seed.values():
    for k in ("quiz", "quiz2"):
        KEYS.append("g" + hashlib.md5(f"quizzes:quiz_{side[k]}".encode()).hexdigest())
ok = n = 0
for name, inc, key in (("migrated_quiz", "migrated_quiz", "quiz"), ("migrated_assignment", "migrated_assignment", "quiz2"), ("plain", None, "quiz")):
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        s = seed[side]
        p = f"/api/v1/courses/{s['course']}/content_exports?export_type=quizzes2&quiz_id={s[key]}"
        if inc:
            p += f"&include[]={inc}"
        res.append((send(base, s, p), rows(s)))
    pairs = [("reply", res[0][0], res[1][0])] + [(f"rows{i}", a, b) for i, (a, b) in enumerate(zip(res[0][1], res[1][1]))]
    for what, x, y in pairs:
        n += 1
        if x == y:
            ok += 1
            print("OK  ", name, what, str(x)[:150])
        else:
            print("DIFF", name, what, "\n  rails", str(x)[:W], "\n  rust ", str(y)[:W])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
