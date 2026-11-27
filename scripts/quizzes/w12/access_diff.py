#!/usr/bin/env python3
"""Gate 1 for w12 quizzes: access-code quiz take (POST/GET) and submit with the session cookie."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))


def runner(script, env=None):
    args = ["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1",
            "-e", f"PARALLEL_INDEX={SLOT + 1}", "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}"]
    for k, v in (env or {}).items():
        args += ["-e", f"{k}={v}"]
    args += [f"canvas-test-server-{SLOT}", "bash", "-c", "cd /usr/src/app && bin/rails runner -"]
    return subprocess.run(args, input=open(os.path.join(HERE, script)).read(), capture_output=True, text=True).stdout


seed = json.loads(runner("access_setup.rb").split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=3)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, method, path, ps, cookie, form=None):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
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
    sess = next((c.split(";")[0] for c in sc if c.startswith("_normandy_session=")), None)
    return r.status, re.sub(r"\d+", "N", r.headers.get("location") or ""), r.read().decode(errors="replace"), sess


def flow(base, s):
    c, q, ps = s["course"], s["quiz"], s["student"]
    out = []
    st, loc, body, _ = send(base, "POST", f"/courses/{c}/quizzes/{q}/take?user_id={s['user']}", ps, None, {"access_code": "wrong"})
    out.append(("POST take wrong code", st, loc, "access_code" in body))
    st, loc, body, cookie = send(base, "POST", f"/courses/{c}/quizzes/{q}/take?user_id={s['user']}", ps, None, {"access_code": "sesame"})
    out.append(("POST take right code", st, loc, cookie is not None))
    st, loc, body, _ = send(base, "GET", f"/courses/{c}/quizzes/{q}/take", ps, cookie)
    out.append(("GET take with session code", st, loc, "submit_quiz_form" in body))
    st, loc, body, _ = send(base, "GET", f"/courses/{c}/quizzes/{q}/take", ps, None)
    out.append(("GET take without session code", st, loc, "submit_quiz_form" in body))
    tok = runner_token(s)
    st, loc, body, c2 = send(base, "POST", f"/courses/{c}/quizzes/{q}/submissions?user_id={s['user']}", ps, cookie,
                             {"attempt": "1", "validation_token": tok, f"question_{s['qq']}": "11"})
    out.append(("submit clears session code", st, loc, c2 is not None))
    st, loc, body, _ = send(base, "GET", f"/courses/{c}/quizzes/{q}/take", ps, c2)
    out.append(("GET take after submit", st, loc, "submit_quiz_form" in body))
    return out


def runner_token(s):
    o = subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc",
                        f"select validation_token from quiz_submissions where quiz_id={s['quiz']} and user_id={s['user']}"],
                       capture_output=True, text=True).stdout.strip()
    return o


r, u = flow(RAILS, seed["rails"]), flow(RUST, seed["rust"])
ok = 0
for a, b in zip(r, u):
    if a == b:
        ok += 1
        print("OK  ", a)
    else:
        print("DIFF", a, b)
for side in ("rails", "rust"):
    s = seed[side]
    print(side, subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc",
          f"select workflow_state, score, attempt from quiz_submissions where quiz_id={s['quiz']}"], capture_output=True, text=True).stdout.strip())
print(f"\n{ok}/{len(r)} identical")
sys.exit(0 if ok == len(r) else 1)
