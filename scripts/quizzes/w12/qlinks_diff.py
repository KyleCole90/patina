#!/usr/bin/env python3
"""Gate 1: quiz_questions#create/update with course and user links (process_incoming_html_content)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "qlinks_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def norm(x):
    x = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?", "T", x)
    x = re.sub(r"\b(QL|QLT|W12 QL) [RS]\b", r"\1 X", x)
    return re.sub(r"\d{3,}", "N", x)


def form(s, text, ahtml):
    c = s["course"]
    return {"question[question_name]": "Links", "question[question_type]": "multiple_choice_question", "question[points_possible]": "1",
            "question[question_text]": text.format(c=c, u=s["user"]),
            "question[answers][0][answer_text]": "A", "question[answers][0][answer_weight]": "100",
            "question[answers][0][answer_html]": ahtml.format(c=c, u=s["user"]),
            "question[answers][1][answer_text]": "B", "question[answers][1][answer_weight]": "0",
            "question[answers][1][answer_comment_html]": "<p>see <a href=\"http://www.example.com/courses/{c}/pages/x\">x</a></p>".format(c=c)}


def send(base, s, method, path, f):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Requested-With": "XMLHttpRequest", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"]),
         "Content-Type": "application/x-www-form-urlencoded"}
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(f).encode(), method=method, headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, norm(r.read().decode(errors="replace"))


TEXT = '<p>Read <a href="http://www.example.com/courses/{c}/assignments">this</a>, <a href="/courses/{c}/modules">mods</a> and <a href="/users/{u}">me</a> & more</p>'
AHTML = '<p><a href="https://www.example.com/courses/{c}/discussion_topics">talk</a></p>'
ok = n = 0
for name in ("create", "update"):
    rs, us = seed["rails"], seed["rust"]
    if name == "create":
        a = send(RAILS, rs, "POST", f"/courses/{rs['course']}/quizzes/{rs['quiz']}/questions", form(rs, TEXT, AHTML))
        b = send(RUST, us, "POST", f"/courses/{us['course']}/quizzes/{us['quiz']}/questions", form(us, TEXT, AHTML))
    else:
        a = send(RAILS, rs, "PUT", f"/courses/{rs['course']}/quizzes/{rs['quiz']}/questions/{rs['qq']}", form(rs, TEXT, AHTML))
        b = send(RUST, us, "PUT", f"/courses/{us['course']}/quizzes/{us['quiz']}/questions/{us['qq']}", form(us, TEXT, AHTML))
    rows = [norm(psql(f"SELECT question_data FROM quiz_questions WHERE quiz_id={s['quiz']} ORDER BY id")) for s in (rs, us)]
    for what, x, y in (("reply", a, b), ("rows", rows[0], rows[1])):
        n += 1
        if x == y:
            ok += 1
            print("OK  ", name, what, str(x)[:150])
        else:
            print("DIFF", name, what, "\n  rails", str(x)[:2500], "\n  rust ", str(y)[:2500])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
