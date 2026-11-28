#!/usr/bin/env python3
"""Gate 1: classic quizzes#update on a published graded quiz: due/lock date changes, a plain edit, an invalid ip_filter."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "update_dates_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0) + datetime.timedelta(seconds=2)
NOW = now.strftime("%Y-%m-%dT%H:%M:%S.000000Z")
DUE = "2030-03-11T12:00:00Z"
BAD_DUE = "2030-03-15T12:00:00Z"
LOCK = "2030-03-14T12:00:00Z"


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def put(base, path, ps, form):
    h = {"Host": "www.example.com", "Accept": "application/json, text/javascript, */*", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps),
         "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), method="PUT", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")


def state(qid):
    a = psql(f"select assignment_id from quizzes where id={qid}")
    rows = [
        psql(f"select title, due_at, lock_at, unlock_at, workflow_state, ip_filter from quizzes where id={qid}"),
        psql(f"select count(*) from versions where versionable_type='Quizzes::Quiz' and versionable_id={qid}"),
        psql(f"select due_at, lock_at, unlock_at, workflow_state, title from assignments where id={a}"),
        psql(f"select count(*), max(number) from versions where versionable_type='Assignment' and versionable_id={a}"),
        psql(f"select string_agg(coalesce(cached_due_date::text,'-') || '/' || workflow_state, ',' order by user_id) from submissions where assignment_id={a}"),
        psql(f"select string_agg(context_type || ':' || alert_type || ':' || due_at::text, ',') from scheduled_smart_alerts where context_type='Assignment' and context_id={a}"),
        psql(f"select string_agg(tag, ',' order by tag) from delayed_jobs where tag not like 'Delayed::Periodic%' and created_at > now() - interval '1 minute' and handler like '%{a}%'"),
    ]
    return re.sub(r"\b(R|S)\b", "X", " | ".join(rows))


def body_norm(b):
    try:
        j = json.loads(b)
    except ValueError:
        return b[:200]
    if isinstance(j, dict) and "quiz" in j:
        q = j["quiz"]
        return json.dumps({k: q.get(k) for k in ("due_at", "lock_at", "unlock_at", "title", "ip_filter")}, sort_keys=True)
    return json.dumps(j, sort_keys=True)


def cases(s):
    c, (q1, q2, q3, q4) = s["course"], s["quizzes"]
    side = "R" if s is seed["rails"] else "S"
    return [
        ("due date change", q1, {"quiz[due_at]": DUE, "quiz[title]": f"UD1 {side}"}),
        ("due after lock", q1, {"quiz[due_at]": BAD_DUE, "quiz[title]": f"UD1 {side}"}),
        ("lock date change", q2, {"quiz[lock_at]": LOCK, "quiz[title]": f"UD2 {side}"}),
        ("title only", q3, {"quiz[title]": f"UD3 renamed {side}"}),
        ("invalid ip filter", q4, {"quiz[ip_filter]": "7", "quiz[title]": f"UD4 {side}"}),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rq, rf), (_, sq, sf) in zip(rc, sc):
    a = put(RAILS, f"/courses/{seed['rails']['course']}/quizzes/{rq}", seed["rails"]["teacher"], rf)
    b = put(RUST, f"/courses/{seed['rust']['course']}/quizzes/{sq}", seed["rust"]["teacher"], sf)
    if os.environ.get("NEG"):
        # negative control: as if SubmissionLifecycleManager never ran for the rust twin
        psql(f"UPDATE submissions SET cached_due_date = '2030-03-10 12:00:00' WHERE assignment_id = (select assignment_id from quizzes where id={sq})")
    ra, rb = (a[0], re.sub(r"\b(R|S)\b", "X", body_norm(a[1])), state(rq)), (b[0], re.sub(r"\b(R|S)\b", "X", body_norm(b[1])), state(sq))
    if ra == rb:
        ok += 1
        print("OK  ", n, ra)
    else:
        print("DIFF", n, "\n  rails", ra, "\n  rust ", rb)
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
