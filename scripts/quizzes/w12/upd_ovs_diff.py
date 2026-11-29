#!/usr/bin/env python3
"""Gate 1: classic quizzes#update (the edit form's ajax save) with quiz[assignment_overrides]."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "upd_ovs_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def existing_override(q):
    return psql(f"SELECT id FROM assignment_overrides WHERE quiz_id={q} AND workflow_state='active' ORDER BY id LIMIT 1")


def form(s, kind):
    q = s["quizzes"].get(kind)
    f = [("quiz[title]", f"UO {kind} X"), ("quiz[due_at]", "2026-12-20T12:00:00.000Z"), ("quiz[unlock_at]", ""), ("quiz[lock_at]", ""),
         ("quiz[only_visible_to_overrides]", "false"), ("quiz[notify_of_update]", "0")]
    if kind == "sis_nodue":
        f = [(k, "" if k == "quiz[due_at]" else v) for k, v in f]
    if kind in ("req_blank", "req_ok"):
        f += [("post_to_sis", "1"), ("quiz[assignment_overrides][0][student_ids][]", str(s["students"][0])),
              ("quiz[assignment_overrides][0][due_at]", "" if kind == "req_blank" else "Thu, 24 Dec 2026 05:59:59 GMT"),
              ("quiz[assignment_overrides][0][unlock_at]", ""), ("quiz[assignment_overrides][0][lock_at]", "")]
    elif kind in ("create", "sis"):
        f += [("quiz[assignment_overrides][0][student_ids][]", str(s["students"][1])), ("quiz[assignment_overrides][0][title]", "1 student"),
              ("quiz[assignment_overrides][0][due_at]", "Thu, 24 Dec 2026 05:59:59 GMT"), ("quiz[assignment_overrides][0][unlock_at]", ""),
              ("quiz[assignment_overrides][0][lock_at]", "")]
    elif kind == "update":
        f += [("quiz[assignment_overrides][0][id]", existing_override(q)), ("quiz[assignment_overrides][0][student_ids][]", str(s["students"][0])),
              ("quiz[assignment_overrides][0][due_at]", "Fri, 25 Dec 2026 05:59:59 GMT"), ("quiz[assignment_overrides][0][unlock_at]", ""),
              ("quiz[assignment_overrides][0][lock_at]", ""), ("quiz[assignment_overrides][1][course_section_id]", str(s["section"])),
              ("quiz[assignment_overrides][1][due_at]", "Sat, 26 Dec 2026 05:59:59 GMT"), ("quiz[assignment_overrides][1][unlock_at]", ""),
              ("quiz[assignment_overrides][1][lock_at]", "")]
    elif kind == "clear":
        f += [("quiz[assignment_overrides]", "false")]
    return f


def put(base, s, kind):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Requested-With": "XMLHttpRequest", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"]),
         "Content-Type": "application/x-www-form-urlencoded"}
    course, quiz = (s["req_course"], s["req_quiz"]) if kind.startswith("req") else (s["course"], s["quizzes"][kind])
    req = urllib.request.Request(f"{base}/courses/{course}/quizzes/{quiz}", data=urllib.parse.urlencode(form(s, kind)).encode(),
                                 method="PUT", headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    flash = any("_normandy_session" in c for c in (r.headers.get_all("Set-Cookie") or []))
    return r.status, norm(r.read().decode(errors="replace"))


def norm(x):
    x = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", x)
    x = re.sub(r"\b(UO \w+|UT|US\d|Sec|W12 UO( SIS| REQ)?) [RSX]\b", r"\1 X", x)
    x = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?(?=\D)", lambda m: m.group(0) if m.group(0).startswith("2026-12-2") else "T", x)
    return re.sub(r"\d{3,}", "N", x)


def state(s, kind):
    q = s["req_quiz"] if kind.startswith("req") else s["quizzes"][kind]
    return norm(" | ".join(r.replace("\n", "; ") for r in [
        psql(f"SELECT set_type, title, due_at, due_at_overridden, unlock_at_overridden, lock_at_overridden, all_day, workflow_state, "
             f"quiz_version, assignment_version, assignment_id IS NOT NULL, (SELECT count(*) FROM assignment_override_students aos "
             f"WHERE aos.assignment_override_id = o.id AND aos.workflow_state='active') FROM assignment_overrides o WHERE quiz_id={q} ORDER BY id"),
        psql(f"SELECT s.user_id = ANY(ARRAY{s['students']}), s.cached_due_date, s.workflow_state FROM submissions s JOIN quizzes z ON "
             f"z.assignment_id = s.assignment_id WHERE z.id={q} ORDER BY s.user_id"),
        psql(f"SELECT count(*) FROM versions v JOIN quizzes z ON z.assignment_id=v.versionable_id AND v.versionable_type='Assignment' WHERE z.id={q}"),
    ]))


ok = n = 0
for kind in ("create", "update", "clear", "sis", "sis_nodue", "req_blank", "req_ok"):
    a, b = put(RAILS, seed["rails"], kind), put(RUST, seed["rust"], kind)
    for name, x, y in (("reply", a, b), ("state", state(seed["rails"], kind), state(seed["rust"], kind))):
        n += 1
        if x == y:
            ok += 1
            print("OK  ", kind, name, str(x)[:160])
        else:
            print("DIFF", kind, name, "\n  rails", str(x)[:int(os.environ.get("W", "900"))], "\n  rust ", str(y)[:int(os.environ.get("W", "900"))])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
