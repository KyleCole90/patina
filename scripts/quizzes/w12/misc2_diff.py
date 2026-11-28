#!/usr/bin/env python3
"""Gate 1: quizzes#edit with unsaved title/due_at params, and the headless quiz_submissions#update redirect."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "misc2_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, method, path, ps, form=None):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    if data:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("location") or "", r.read().decode(errors="replace")


def n(x):
    return re.sub(r"\d+", "N", re.sub(r"\b(R|S)\b", "X", x))


def edit_facts(body):
    out = re.findall(r'<input[^>]*name="quiz\[title\]"[^>]*>', body)
    out += re.findall(r'<input[^>]*name="quiz\[due_at\]"[^>]*>', body)
    m = re.search(r"ENV = (\{.*?\});\n", body)
    env = json.loads(m.group(1)) if m else {}
    q = env.get("QUIZ") or {}
    out.append(json.dumps({k: q.get(k) for k in ("title", "due_at")}, sort_keys=True))
    out += re.findall(r"<title>[^<]*</title>", body)
    return [n(x) for x in out]


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def read_state(s):
    return psql(f"select string_agg(content_item || ':' || workflow_state, ',' order by content_item) from content_participations "
                f"where content_type='Submission' and content_id={s['submission']} and user_id={s['user']}") + " | " + psql(
        f"select string_agg(content_type || ':' || unread_count, ',') from content_participation_counts where context_id={s['course']} and user_id={s['user']}")


def cases(s):
    c, q = s["course"], s["quiz"]
    return [
        ("edit title + empty due_at", "GET", f"/courses/{c}/quizzes/{q}/edit?due_at=&points_possible=5&title=Retest%201", None),
        ("edit title only", "GET", f"/courses/{c}/quizzes/{q}/edit?title=Unnamed+Quiz", None),
        ("update headless", "PUT", f"/courses/{c}/quizzes/{q}/submissions/{s['qs']}",
         {"headless": "1", "hide_student_name": "0", "submission_version_number": str(s["version"]), f"question_score_{s['qq']}": "1"}),
        ("history as the student (mark_read)", "GET", f"/courses/{c}/quizzes/{q}/history?quiz_submission_id={s['qs']}", None),
        ("update headless no hide", "PUT", f"/courses/{c}/quizzes/{q}/submissions/{s['qs']}",
         {"headless": "1", "submission_version_number": str(s["version"]), f"question_score_{s['qq']}": "0"}),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (name, m, rp, rf), (_, _, sp, sf) in zip(rc, sc):
    who = "student" if "student" in name else "teacher"
    a, b = send(RAILS, m, rp, seed["rails"][who], rf), send(RUST, m, sp, seed["rust"][who], sf)
    if who == "student":
        ra, rb = (a[0], read_state(seed["rails"])), (b[0], read_state(seed["rust"]))
    else:
        ra = (a[0], n(a[1]), edit_facts(a[2]) if m == "GET" else [])
        rb = (b[0], n(b[1]), edit_facts(b[2]) if m == "GET" else [])
    if ra == rb:
        ok += 1
        print("OK  ", name, ra)
    else:
        print("DIFF", name, "\n  rails", ra, "\n  rust ", rb)
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
