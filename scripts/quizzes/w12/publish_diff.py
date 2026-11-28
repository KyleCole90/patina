#!/usr/bin/env python3
"""Gate 1: quizzes_api#update publishing a quiz that has questions (generate_quiz_data_on_publish)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "publish_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def put(base, s):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/quizzes/{s['quiz']}",
                                                          data=json.dumps({"quiz": {"published": True}}).encode(), method="PUT", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode(errors="replace")
    try:
        j = json.loads(b)
        keep = ("published", "points_possible", "question_count", "workflow_state", "unpublishable", "quiz_type", "title")
        b = json.dumps({k: j.get(k) for k in keep}, sort_keys=True)
    except ValueError:
        pass
    return r.status, re.sub(r"\b(R|S)\b", "X", b)


def state(s):
    q = s["quiz"]
    rows = [
        psql(f"select workflow_state, published_at is not null, points_possible, question_count, unpublished_question_count, last_edited_at is null, "
             f"regexp_replace(regexp_replace(coalesce(quiz_data,''), '[0-9]{{3,}}', 'N', 'g'), '[0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}} [0-9:.]+ Z', 'T', 'g') "
             f"from quizzes where id={q}"),
        psql(f"select workflow_state, points_possible from assignments where id=(select assignment_id from quizzes where id={q})"),
        psql(f"select count(*) from versions where versionable_type='Quizzes::Quiz' and versionable_id={q}"),
    ]
    return " | ".join(rows)


a = (put(RAILS, seed["rails"]), state(seed["rails"]))
b = (put(RUST, seed["rust"]), state(seed["rust"]))
if a == b:
    print("OK   publish", str(a)[:300])
    print("\n1/1 identical")
    sys.exit(0)
print("DIFF publish\n  rails", a, "\n  rust ", b)
print("\n0/1 identical")
sys.exit(1)
