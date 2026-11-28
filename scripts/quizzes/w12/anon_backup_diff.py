#!/usr/bin/env python3
"""Gate 1: quiz_submissions#backup after the taker's session ends."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "anon_backup_setup.rb")).read(),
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


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def send(base, method, path, cookie, form=None, accept="text/html", ps=None):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1"}
    if ps:
        h["X-Canvas-Test-Pseudonym"] = str(ps)
    if cookie:
        h["Cookie"] = cookie
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    sc = r.headers.get_all("Set-Cookie") or []
    new = next((c.split(";")[0] for c in sc if c.startswith("_normandy_session=")), None)
    return r.status, r.read().decode(errors="replace"), new or cookie


def flow(base, s):
    c, q = s["course"], s["quiz"]
    st, _, _ = send(base, "POST", f"/courses/{c}/quizzes/{q}/take", None, {}, ps=s["ps"])
    cookie = None
    res = [("take", st)]
    for i, ans in enumerate(("1", "2")):
        st, body, cookie = send(base, "PUT", f"/courses/{c}/quizzes/{q}/submissions/backup", cookie,
                                {"attempt": "1", f"question_{s['qq']}": ans}, accept="application/json")
        try:
            j = json.loads(body)
            body = json.dumps({k: j.get(k) for k in ("backup", "time_left", "hard_time_left")}, sort_keys=True)
        except ValueError:
            body = body[:120]
        res.append((f"backup {i}", st, body))
    res.append(("row", psql(f"select workflow_state, user_id is null, temporary_user_code is null, "
                            f"regexp_replace(submission_data, '[0-9]{{3,}}', 'N', 'g') from quiz_submissions where quiz_id={q}")))
    return res


r, u = flow(RAILS, seed["rails"]), flow(RUST, seed["rust"])
ok = 0
for a, b in zip(r, u):
    if a == b:
        ok += 1
        print("OK  ", a)
    else:
        print("DIFF", a, "\n     ", b)
print(f"\n{ok}/{len(r)} identical")
sys.exit(0 if ok == len(r) else 1)
