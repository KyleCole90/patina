#!/usr/bin/env python3
"""Gate 1: teacher preview flow (POST/GET take?preview, backup, record_answer, submit) Rails vs Rust."""
import datetime, difflib, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "preview_setup.rb")).read(),
                     capture_output=True, text=True).stdout
seed = json.loads(out.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=3)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, method, path, ps, cookie, form=None, accept="text/html"):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1",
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
    return r.status, r.headers.get("location") or "", r.read().decode(errors="replace"), sess


def norm(s, side):
    t = seed[side]
    s = re.sub(r'(authenticity_token" value=")[^"]+', r"\1X", s)
    s = re.sub(r'"(csrf|CSRF)[^"]*":"[^"]*"', '"csrf":"X"', s)
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z?", "T", s)
    s = re.sub(r'name="validation_token" value="[0-9a-f]+"', 'name="validation_token" value="V"', s)
    s = re.sub(r"(All|One) (R|S)\b", r"\1", s)
    s = s.replace("PT R", "PT").replace("PT S", "PT").replace("W12 Preview R", "W12 Preview").replace("W12 Preview S", "W12 Preview")
    s = re.sub(r"\d+", "N", s)
    s = re.sub(r"\s+", " ", s)
    s = re.sub(r"\s*<", "<", s)
    s = re.sub(r">\s*", ">", s)
    return s.replace(">", ">\n")


def take_body(body):
    m = re.search(r'<div id="content".*?<div id="right-side', body, re.S)
    env = re.search(r"ENV = (\{.*?\});\n", body)
    return (m.group(0) if m else body[:3000]), (env.group(1) if env else "")


def flow(base, side):
    s = seed[side]
    c, ps = s["course"], s["teacher"]
    res = []
    for kind in ("all", "one"):
        q, qids = s[kind], s[kind + "_q"]
        st, loc, _, cookie = send(base, "POST", f"/courses/{c}/quizzes/{q}/take?preview=1", ps, None, {})
        res.append((f"{kind} POST take preview", st, norm(loc, side), cookie is not None))
        st, loc, body, _ = send(base, "GET", f"/courses/{c}/quizzes/{q}/take?preview=1", ps, cookie)
        content, env = take_body(body)
        res.append((f"{kind} GET take preview", st, norm(content, side)))
        res.append((f"{kind} GET take preview ENV", norm(env, side)))
        if kind == "one":
            st, loc, body, _ = send(base, "POST", f"/courses/{c}/quizzes/{q}/submissions/0/record_answer?next_question_path=" +
                                    urllib.parse.quote(f"/courses/{c}/quizzes/{q}/take/questions/{qids[1]}?preview=true") + f"&user_id={s['user']}",
                                    ps, cookie, {"attempt": "1", "preview": "1", f"question_{qids[0]}": "101", "last_question_id": str(qids[0])})
            res.append(("one record_answer preview", st, norm(loc, side)))
            st, loc, body, _ = send(base, "GET", f"/courses/{c}/quizzes/{q}/take/questions/{qids[1]}?preview=true", ps, cookie)
            content, env = take_body(body)
            res.append(("one GET question preview", st, norm(content, side)))
        else:
            st, loc, body, _ = send(base, "PUT", f"/courses/{c}/quizzes/{q}/submissions/backup?user_id={s['user']}&preview=1", ps, cookie,
                                    {"attempt": "1", f"question_{qids[0]}": "101"}, accept="application/json")
            res.append(("all backup preview", st, norm(body, side)))
        st, loc, body, _ = send(base, "POST", f"/courses/{c}/quizzes/{q}/submissions?user_id={s['user']}", ps, cookie,
                                {"attempt": "1", "preview": "1", f"question_{qids[1]}": "hello"})
        res.append((f"{kind} submit preview", st, norm(loc, side)))
        # the redirect target: `show?preview=1` with the finished preview submission
        st, loc, body, _ = send(base, "GET", f"/courses/{c}/quizzes/{q}?preview=1", ps, cookie)
        content, _env = take_body(body)
        rs = re.search(r'id="right-side".*?(?=</aside>|<footer|$)', body, re.S)
        res.append((f"{kind} GET show preview", st, norm(content, side)))
        res.append((f"{kind} GET show preview right side", norm(rs.group(0) if rs else "", side)))
        st, loc, body, _ = send(base, "GET", f"/courses/{c}/quizzes/{q}", ps, cookie)
        content, _env = take_body(body)
        res.append((f"{kind} GET show teacher", st, norm(content, side)))
        rows = subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc",
                               f"select workflow_state, score, kept_score, attempt, user_id is null, temporary_user_code like 'tmp_%', was_preview, "
                               f"(select count(*) from versions where versionable_type='Quizzes::QuizSubmission' and versionable_id=qs.id), "
                               f"(select count(*) from quiz_submission_snapshots where quiz_submission_id=qs.id), "
                               f"(select count(*) from quiz_submission_events where quiz_submission_id=qs.id), "
                               f"(select count(*) from submissions where assignment_id=(select assignment_id from quizzes where id={q}) and workflow_state<>'unsubmitted'), "
                               f"regexp_replace(submission_data, '[0-9]{{3,}}', 'N', 'g') "
                               f"from quiz_submissions qs where quiz_id={q}"], capture_output=True, text=True).stdout.strip()
        res.append((f"{kind} rows", rows))
    return res


r, u = flow(RAILS, "rails"), flow(RUST, "rust")
json.dump([r, u], open("/tmp/w12q-pv.json", "w"))
ok = 0
for a, b in zip(r, u):
    if a == b:
        ok += 1
        print("OK  ", a[0])
    else:
        print("DIFF", a[0])
        for line in list(difflib.unified_diff(json.dumps(a, indent=0).split("\\n"), json.dumps(b, indent=0).split("\\n"), "rails", "rust", lineterm="", n=2))[:60]:
            print("   ", line[:300])
print(f"\n{ok}/{len(r)} identical")
sys.exit(0 if ok == len(r) else 1)
