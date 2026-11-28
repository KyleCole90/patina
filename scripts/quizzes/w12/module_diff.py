#!/usr/bin/env python3
"""Gate 1: quizzes as module items (show must_view, take, submit min_score/must_submit) Rails vs Rust."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "module_setup.rb")).read(),
                     capture_output=True, text=True).stdout
seed = json.loads(out.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=3)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, method, path, ps, form=None):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, re.sub(r"\d+", "N", r.headers.get("location") or "")


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def state(s):
    return re.sub(r":id: \d+", ":id: N", psql(
        f"select workflow_state, current, requirements_met, incomplete_requirements, completed_at is not null "
        f"from context_module_progressions where context_module_id={s['module']} and user_id={s['user']}"))


def page_lock(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode(errors="replace")
    expl = re.findall(r'<div class="lock_explanation">(.*?)</div>', b, re.S)
    li = re.search(r'"lock_info":(\{.*?\}\}?)', b)
    twin = lambda x: re.sub(r"(ModN) [RS]\b", r"\1 T", re.sub(r"\d+", "N", x))
    return r.status, [re.sub(r"\s+", " ", twin(x)).strip() for x in expl], twin(li.group(1) if li else "")


def api_create(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps), "Content-Type": "application/json"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"{}", method="POST", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(errors="replace")[:200]


def api_lock(base, path, ps):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    try:
        j = json.loads(r.read().decode(errors="replace"))
    except ValueError:
        return r.status, None
    rows = j if isinstance(j, list) else [j]
    keep = ("locked_for_user", "lock_info", "lock_explanation")
    out = json.dumps([{k: x.get(k) for k in keep} for x in rows], sort_keys=True)
    return r.status, re.sub(r"(ModN) [RS]\b", r"\1 T", re.sub(r"\d+", "N", out))


def state2(s):
    return psql(f"select workflow_state, current from context_module_progressions where context_module_id={s['module2']} and user_id={s['user']}")


def flow(base, side):
    s = seed[side]
    c, ps, u = s["course"], s["student"], s["user"]
    res = []
    res.append(("show gated quiz locked", page_lock(base, f"/courses/{c}/quizzes/{s['gated']}", ps), state2(s)))
    res.append(("api show gated quiz", api_lock(base, f"/api/v1/courses/{c}/quizzes/{s['gated']}", ps), state2(s)))
    res.append(("api create gated quiz", api_create(base, f"/api/v1/courses/{c}/quizzes/{s['gated']}/submissions", ps), state2(s)))
    res.append(("show view quiz", send(base, "GET", f"/courses/{c}/quizzes/{s['view']}", ps), state(s)))
    res.append(("show score quiz module_item_id", send(base, "GET", f"/courses/{c}/quizzes/{s['score']}?module_item_id=1", ps), state(s)))
    res.append(("take score quiz", send(base, "POST", f"/courses/{c}/quizzes/{s['score']}/take?user_id={u}", ps, {}), state(s)))
    res.append(("get take score quiz", send(base, "GET", f"/courses/{c}/quizzes/{s['score']}/take", ps)[0], state(s)))
    tok = psql(f"select validation_token from quiz_submissions where quiz_id={s['score']} and user_id={u}")
    res.append(("submit score quiz right", send(base, "POST", f"/courses/{c}/quizzes/{s['score']}/submissions?user_id={u}", ps,
                                                 {"attempt": "1", "validation_token": tok, f"question_{s['score_q'][0]}": "101"}), state(s)))
    res.append(("take submit quiz", send(base, "POST", f"/courses/{c}/quizzes/{s['submit']}/take?user_id={u}", ps, {}), state(s)))
    tok = psql(f"select validation_token from quiz_submissions where quiz_id={s['submit']} and user_id={u}")
    res.append(("submit submit quiz wrong", send(base, "POST", f"/courses/{c}/quizzes/{s['submit']}/submissions?user_id={u}", ps,
                                                  {"attempt": "1", "validation_token": tok, f"question_{s['submit_q'][0]}": "102"}), state(s)))
    res.append(("show gated quiz unlocked", page_lock(base, f"/courses/{c}/quizzes/{s['gated']}", ps), state2(s)))
    return res


r, u = flow(RAILS, "rails"), flow(RUST, "rust")
ok = 0
for a, b in zip(r, u):
    if a == b:
        ok += 1
        print("OK  ", a)
    else:
        print("DIFF", a, "\n     ", b)
print(f"\n{ok}/{len(r)} identical")
sys.exit(0 if ok == len(r) else 1)
