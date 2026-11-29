#!/usr/bin/env python3
"""Gate 1: POST quizzes/:id/submission_users/message (the batch, its message and the queued deliver)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "managed_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[-3000:])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def post(base, s, quiz, conv):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"])}
    body = json.dumps({"conversations": [conv]}).encode()
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/quizzes/{quiz}/submission_users/message",
                                                          data=body, method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")


def last_batch(s):
    row = psql(f"SELECT b.id, b.workflow_state, b.recipient_ids, b.tags, b.context_type, b.context_id = {s['course']}, b.subject, b.\"group\", "
               f"m.body, m.context_type, m.generated, m.automated, m.conversation_id IS NULL, m.root_account_ids FROM conversation_batches b "
               f"JOIN conversation_messages m ON m.id = b.root_conversation_message_id ORDER BY b.id DESC LIMIT 1")
    parts = row.split("|")
    names = []
    for uid in (parts[2].split(",") if parts[2] else []):
        names.append(psql(f"SELECT name FROM users WHERE id={uid}"))
    job = psql(f"SELECT tag, strand IS NULL, queue FROM delayed_jobs WHERE handler LIKE '%ConversationBatch%' AND handler LIKE '%{parts[0]}%' ORDER BY id DESC LIMIT 1")
    parts[2] = ",".join(names)
    return re.sub(r"\b(Zed|Amy|Bo) Student [RS]\b", r"\1", re.sub(r"\d{3,}", "N", "|".join(parts[1:]))) + " || " + job


ok = n = 0
for name, quiz, conv in (("all", "graded", {"body": "Hello all", "subject": "Hi"}),
                         ("submitted", "graded", {"body": "Done!", "recipients": "submitted"}),
                         ("unsubmitted", "survey", {"body": "Please take it", "subject": "Reminder", "recipients": "unsubmitted"})):
    rs, us = seed["rails"], seed["rust"]
    a = post(RAILS, rs, rs["quizzes"][quiz], conv) + (last_batch(rs),)
    b = post(RUST, us, us["quizzes"][quiz], conv) + (last_batch(us),)
    n += 1
    if a == b:
        ok += 1
        print("OK  ", name, a)
    else:
        print("DIFF", name, "\n  rails", a, "\n  rust ", b)
print(f"\n{ok}/{n} identical")
sys.exit(0 if ok == n else 1)
