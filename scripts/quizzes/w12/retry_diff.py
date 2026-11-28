#!/usr/bin/env python3
"""Gate 1: quiz_submissions API create retrying a finished first attempt."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "retry_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def post(base, s):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["student"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/submissions",
                                                          data=b"{}", method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode(errors="replace")
    b = re.sub(r'"validation_token":"[0-9a-f]+"', '"validation_token":"V"', b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", b)
    return r.status, re.sub(r"\d+", "N", b)


def state(s):
    q = s["qs"]
    rows = [
        psql(f"select workflow_state, attempt, score, kept_score, started_at is not null, finished_at is null, "
             f"regexp_replace(regexp_replace(coalesce(quiz_data,''), '[0-9]{{3,}}', 'N', 'g'), '\\d{{4}}-\\d\\d-\\d\\d[ T][0-9:.]+( Z| UTC)?', 'T', 'g'), "
             f"submission_data from quiz_submissions where id={q}"),
        psql(f"select count(*) from versions where versionable_type='Quizzes::QuizSubmission' and versionable_id={q}"),
        psql(f"select string_agg(event_type || '@' || attempt, ',' order by id) from quiz_submission_events where quiz_submission_id={q}"),
    ]
    # the twins were published a second or so apart
    return re.sub(r"(utc|time): N-\d+-\d+ [0-9:]+\.N Z", r"\1: T", " | ".join(rows))


ok = 0
for name in ("retry", "retry again (no attempts left)"):
    a, b = (post(RAILS, seed["rails"]), state(seed["rails"])), (post(RUST, seed["rust"]), state(seed["rust"]))
    if a == b:
        ok += 1
        print("OK  ", name, str(a)[:300])
    else:
        print("DIFF", name, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/2 identical")
sys.exit(0 if ok == 2 else 1)
