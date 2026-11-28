#!/usr/bin/env python3
"""Gate 1: outstanding_quiz_submissions#grade (grade_by_ids) on an overdue timed attempt."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "outstanding_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def post(base, s, ids):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"]), "Content-Type": "application/x-www-form-urlencoded"}
    data = urllib.parse.urlencode([("quiz_submission_ids[]", i) for i in ids]).encode()
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/outstanding_quiz_submissions",
                                                          data=data, method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")


def state(s):
    q = s["qs"]
    rows = [
        psql(f"select workflow_state, score, kept_score, finished_at = end_at, (finished_at is not null), submission_id is not null, "
             f"regexp_replace(submission_data, '[0-9]{{3,}}', 'N', 'g') from quiz_submissions where id={q}"),
        psql(f"select count(*) from versions where versionable_type='Quizzes::QuizSubmission' and versionable_id={q}"),
        psql(f"select count(*) from quiz_submission_snapshots where quiz_submission_id={q}"),
        psql(f"select count(*) from quiz_submission_events where quiz_submission_id={q}"),
        psql(f"select workflow_state, score, grade, submitted_at is not null, submission_type, attempt, (select count(*) from versions where versionable_type='Submission' and versionable_id=s.id) "
             f"from submissions s where assignment_id={s['assignment']} and user_id={s['user']}"),
        psql(f"select string_agg(tag, ',' order by tag) from delayed_jobs where handler like '%{s['assignment']}%' or handler like '%Submission%{s['user']}%'"),
    ]
    return " | ".join(rows)


ok = 0
cases = [("grade missing id", lambda s: [0]), ("grade outstanding", lambda s: [s["qs"]]), ("grade again", lambda s: [s["qs"]])]
for name, ids in cases:
    a, b = post(RAILS, seed["rails"], ids(seed["rails"])), post(RUST, seed["rust"], ids(seed["rust"]))
    ra, rb = (a[0], a[1], state(seed["rails"])), (b[0], b[1], state(seed["rust"]))
    if ra == rb:
        ok += 1
        print("OK  ", name, ra)
    else:
        print("DIFF", name, "\n  rails", ra, "\n  rust ", rb)
print(f"\n{ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
