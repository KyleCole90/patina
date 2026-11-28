#!/usr/bin/env python3
"""Gate 1: quizzes_api jsonapi index/create, quizzes#show not-visible redirect, history not-visible notice."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "misc_setup.rb")).read(),
                     capture_output=True, text=True)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def show_then_index(base, s):
    """The not-counting notice shows on the page and again on the next one."""
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["s2"])}
    r = OPENER.open(urllib.request.Request(f"{base}/courses/{s['course']}/quizzes/{s['hidden']}", headers=h))
    first = r.read().decode(errors="replace")
    cookie = next((c.split(";")[0] for c in (r.headers.get_all("Set-Cookie") or []) if c.startswith("_normandy_session=")), None)
    if cookie:
        h["Cookie"] = cookie
    r2 = OPENER.open(urllib.request.Request(f"{base}/courses/{s['course']}/quizzes", headers=h))
    return r.status, notices(first), r2.status, notices(r2.read().decode(errors="replace"))


def send(base, method, path, ps, accept="application/json", body=None, ctype=None):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    data = None
    if isinstance(body, str):
        data = body.encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    elif body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = ctype or "application/json"
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("location") or "", r.headers.get("link") or "", r.read().decode(errors="replace")


def norm(s):
    s = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", s)
    s = re.sub(r"(Q\d|Hidden|MT|MS\d|W12 Misc) (R|S)\b", r"\1", s)
    return re.sub(r"\d+", "N", s)


def notices(body):
    m = re.search(r'"notices":(\[.*?\])', body)
    return m.group(1) if m else None


def cases(s):
    c = s["course"]
    jsonapi = "application/vnd.api+json"
    return [
        ("jsonapi index teacher", lambda b: send(b, "GET", f"/api/v1/courses/{c}/quizzes?per_page=2", s["teacher"], jsonapi)),
        ("jsonapi index student", lambda b: send(b, "GET", f"/api/v1/courses/{c}/quizzes", s["s1"], jsonapi)),
        ("jsonapi create", lambda b: send(b, "POST", f"/api/v1/courses/{c}/quizzes", s["teacher"], jsonapi,
                                          "quizzes[][title]=New+JSONAPI&quizzes[][quiz_type]=practice_quiz")),
        ("show hidden, no submission", lambda b: send(b, "GET", f"/courses/{c}/quizzes/{s['hidden']}", s["s1"], "text/html")[:2]),
        ("edit with student submissions", lambda b: (lambda r: (r[0], notices(r[3]), "student_submissions_warning" in r[3],
                                                                 re.search(r'"REGRADE_OPTIONS":(\{[^}]*\})', r[3]).group(1) if '"REGRADE_OPTIONS"' in r[3] else None))(
            send(b, "GET", f"/courses/{c}/quizzes/{s['hidden']}/edit", s["teacher"], "text/html"))),
        ("show hidden, with submission, then index", lambda b: show_then_index(b, s)),
        ("take unpublished as student", lambda b: (lambda r: (r[0], re.findall(r'<div id="unauthorized_message".*?</div>', re.sub(r"\s+", " ", r[3]))))(
            send(b, "GET", f"/courses/{c}/quizzes/{s['draft']}/take", s["s1"], "text/html"))),
        ("edit as student", lambda b: (lambda r: (r[0], re.findall(r'<div id="unauthorized_message".*?</div>', re.sub(r"\s+", " ", r[3])),
                                                  re.findall(r"<title>[^<]*</title>", r[3]), 'class="active"' in r[3] and "quizzes" in r[3]))(
            send(b, "GET", f"/courses/{c}/quizzes/{s['hidden']}/edit", s["s1"], "text/html"))),
        ("history hidden, with submission", lambda b: (lambda r: (r[0], notices(r[3])))(
            send(b, "GET", f"/courses/{c}/quizzes/{s['hidden']}/history?quiz_submission_id={s['qs']}", s["s2"], "text/html"))),
    ]


ok = 0
rc, sc = cases(seed["rails"]), cases(seed["rust"])
for (n, rf), (_, sf) in zip(rc, sc):
    a, b = norm(json.dumps(rf(RAILS))), norm(json.dumps(sf(RUST)))
    if a == b:
        ok += 1
        print("OK  ", n, a[:160])
    else:
        print("DIFF", n, "\n  rails", a[:1500], "\n  rust ", b[:1500])
print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
