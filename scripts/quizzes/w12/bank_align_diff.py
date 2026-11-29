#!/usr/bin/env python3
"""Gate 1: question_banks#update with assessment_question_bank[alignments] (add, change, clear)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "bank_align_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def norm(x):
    x = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", x)
    x = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?", "T", x)
    x = re.sub(r"\b(Bank \d|Outcome \d|BT|W12 BA) [RS]\b", r"\1 X", x)
    return re.sub(r"\d{3,}", "N", x)


def put(base, s, i, form):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Requested-With": "XMLHttpRequest", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"]),
         "Content-Type": "application/x-www-form-urlencoded"}
    req = urllib.request.Request(f"{base}/courses/{s['course']}/question_banks/{s['banks'][i]}", data=urllib.parse.urlencode(form).encode(),
                                 method="PUT", headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode(errors="replace")
    try:
        # the alignments come from an unordered association read (heap order in Rails too)
        j = json.loads(body)
        al = j["assessment_question_bank"]["learning_outcome_alignments"]
        al.sort(key=lambda a: a["content_tag"]["learning_outcome"]["short_description"])
        body = json.dumps(j, separators=(",", ":"))
    except (ValueError, KeyError, TypeError):
        pass
    if os.environ.get("DUMP"):
        open(f"/tmp/w12q-ba-{base[-6:-5]}-{i}.json", "w").write(body)
    return r.status, norm(body)


def state(s, i):
    touched = psql(f"SELECT updated_at = '{NOW[:19]}' FROM courses WHERE id={s['course']}")
    return touched + " | " + norm(psql(f"SELECT title, tag, tag_type, mastery_score, workflow_state, context_code, comments, position, root_account_id IS NOT NULL, "
                     f"learning_outcome_id = ANY(ARRAY{s['outcomes']}), content_type, context_type FROM content_tags "
                     f"WHERE content_type='AssessmentQuestionBank' AND content_id={s['banks'][i]} ORDER BY id").replace("\n", "; "))


def cases(s):
    o1, o2 = s["outcomes"]
    return [
        (0, "add two", [("assessment_question_bank[title]", "Bank 1 X"), (f"assessment_question_bank[alignments][{o1}]", "0.5"),
                        (f"assessment_question_bank[alignments][{o2}]", "")]),
        (1, "change and add", [(f"assessment_question_bank[alignments][{o1}]", "0.9"), (f"assessment_question_bank[alignments][{o2}]", "0.4")]),
        (2, "clear", [("assessment_question_bank[alignments]", "")]),
    ]


if os.environ.get("NEG"):
    # negative control: the rust twin's second outcome is unlinked from the course
    psql(f"UPDATE content_tags SET workflow_state='deleted' WHERE tag_type='learning_outcome_association' "
         f"AND content_id={seed['rust']['outcomes'][1]}")
ok = n = 0
for (i, name, rf), (_, _, uf) in zip(cases(seed["rails"]), cases(seed["rust"])):
    a, b = put(RAILS, seed["rails"], i, rf), put(RUST, seed["rust"], i, uf)
    for what, x, y in (("reply", a, b), ("rows", state(seed["rails"], i), state(seed["rust"], i))):
        n += 1
        if x == y:
            ok += 1
            print("OK  ", name, what, str(x)[:180])
        else:
            print("DIFF", name, what, "\n  rails", str(x)[:int(os.environ.get("W", "1500"))], "\n  rust ", str(y)[:int(os.environ.get("W", "1500"))])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
