#!/usr/bin/env python3
"""Gate 1: quiz question create/update whose HTML links a course file (process_incoming, associations, AQ translate)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "qfiles_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def norm(x, s):
    x = x.replace(s["uuid"], "UUID")
    x = re.sub(r"verifier=[A-Za-z0-9]+", "verifier=V", x)
    x = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", x)
    x = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?", "T", x)
    x = re.sub(r"\b(QF|QFT|W12 QF) [RS]\b", r"\1 X", x)
    return re.sub(r"\d{3,}", "N", x)


def send(base, s, method, path, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=json.dumps(body).encode(), method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, norm(r.read().decode(errors="replace"), s)


def state(s):
    return norm(" | ".join(x.replace("\n", "; ") for x in [
        psql(f"SELECT question_data FROM quiz_questions WHERE quiz_id={s['quiz']} ORDER BY id"),
        psql(f"SELECT aq.question_data, (SELECT count(*) FROM versions v WHERE v.versionable_type='AssessmentQuestion' AND v.versionable_id=aq.id) "
             f"FROM assessment_questions aq JOIN quiz_questions qq ON qq.assessment_question_id=aq.id WHERE qq.quiz_id={s['quiz']} ORDER BY qq.id"),
        psql(f"SELECT context_type, attachment_id = {s['file']}, user_id IS NOT NULL FROM attachment_associations aa JOIN quiz_questions qq "
             f"ON aa.context_type='Quizzes::QuizQuestion' AND aa.context_id=qq.id WHERE qq.quiz_id={s['quiz']} ORDER BY aa.id"),
        psql(f"SELECT context_type, root_attachment_id = {s['file']}, filename, display_name, workflow_state, file_state, content_type, size, "
             f"md5 IS NOT NULL, cloned_item_id = (SELECT cloned_item_id FROM attachments WHERE id={s['file']}), "
             f"migration_id = 'i' || md5('attachment_{s['file']}'), folder_id IS NULL, user_id IS NULL, root_account_id IS NOT NULL, "
             f"length(uuid), namespace, need_notify, locked, category, visibility_level, could_be_locked, encoding, position, usage_rights_id, "
             f"deleted_at, lock_at, unlock_at, media_entry_id, instfs_uuid, modified_at IS NULL, viewed_at, word_count, only_visible_to_overrides, created_at = updated_at "
             f"FROM attachments WHERE context_type='AssessmentQuestion' AND context_id IN (SELECT assessment_question_id FROM quiz_questions "
             f"WHERE quiz_id={s['quiz']}) ORDER BY id"),
        psql(f"SELECT ci.original_item_type, ci.original_item_id = {s['file']} FROM cloned_items ci JOIN attachments a ON a.cloned_item_id = ci.id WHERE a.id={s['file']}"),
        psql(f"SELECT aq.updated_at >= aq.created_at, aq.workflow_state FROM assessment_questions aq JOIN quiz_questions qq ON qq.assessment_question_id=aq.id WHERE qq.quiz_id={s['quiz']} ORDER BY qq.id"),
        psql(f"SELECT cloned_item_id IS NOT NULL FROM attachments WHERE id={s['file']}"),
    ]), s)


def link(s):
    return f"<a href='http://www.example.com/courses/{s['course']}/files/{s['file']}/download?verifier={s['uuid']}'>Link</a>"


ok = n = 0
for name in ("update", "create", "text_update", "text_create"):
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        s = seed[side]
        q = {"question_text": link(s), "answers": [{"answer_text": "A", "answer_weight": 100, "answer_html": link(s)}, {"answer_text": "B"}]}
        if name == "update":
            r = send(base, s, "PUT", f"/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/questions/{s['qq']}", {"question": q})
        elif name == "text_update":
            r = send(base, s, "PUT", f"/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/questions/{s['tq']}", {"question": {"question_text": link(s)}})
        elif name == "text_create":
            r = send(base, s, "POST", f"/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/questions",
                     {"question": {"question_text": link(s), "question_type": "text_only_question", "question_name": "T"}})
        else:
            q.update({"question_name": "New", "question_type": "multiple_choice_question", "points_possible": 1})
            r = send(base, s, "POST", f"/api/v1/courses/{s['course']}/quizzes/{s['quiz']}/questions", {"question": q})
        res.append((r, state(s)))
    for what, x, y in (("reply", res[0][0], res[1][0]), ("rows", res[0][1], res[1][1])):
        n += 1
        if x == y:
            ok += 1
            print("OK  ", name, what, str(x)[:int(os.environ.get("OKW", "150"))])
        else:
            print("DIFF", name, what, "\n  rails", str(x)[:int(os.environ.get("W", "3000"))], "\n  rust ", str(y)[:int(os.environ.get("W", "3000"))])
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
