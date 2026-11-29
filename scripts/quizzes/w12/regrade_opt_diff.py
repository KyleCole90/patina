#!/usr/bin/env python3
"""Gate 1: quiz_questions#update with regrade_option (the regrade rows and the reply)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "regrade_opt_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def put(base, s, option):
    form = {"question[question_name]": "MC", "question[question_type]": "multiple_choice_question", "question[points_possible]": "1",
            "question[question_text]": "<p>Pick</p>", "question[answers][0][id]": "11", "question[answers][0][answer_text]": "A",
            "question[answers][0][answer_weight]": "0", "question[answers][1][id]": "12", "question[answers][1][answer_text]": "B",
            "question[answers][1][answer_weight]": "100", "question[regrade_option]": option}
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"]), "Content-Type": "application/x-www-form-urlencoded"}
    req = urllib.request.Request(f"{base}/courses/{s['course']}/quizzes/{s['quiz']}/questions/{s['qq']}",
                                 data=urllib.parse.urlencode(form).encode(), method="PUT", headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, re.sub(r"\d{3,}", "N", re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", r.read().decode(errors="replace")))


def rows(s):
    return psql(f"SELECT r.quiz_version, r.user_id IS NOT NULL, qr.regrade_option, count(*) OVER () FROM quiz_regrades r "
                f"JOIN quiz_question_regrades qr ON qr.quiz_regrade_id = r.id WHERE r.quiz_id = {s['quiz']} ORDER BY qr.id")


ok = n = 0
for opt in ("current_correct_only", "full_credit", "bogus"):
    a, b = put(RAILS, seed["rails"], opt), put(RUST, seed["rust"], opt)
    for name, x, y in (("reply", a, b), ("rows", rows(seed["rails"]), rows(seed["rust"]))):
        n += 1
        if x == y:
            ok += 1
            print("OK  ", opt, name, str(x)[:150])
        else:
            print("DIFF", opt, name, "\n  rails", str(x)[:int(os.environ.get("W", "600"))], "\n  rust ", str(y)[:int(os.environ.get("W", "600"))])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
