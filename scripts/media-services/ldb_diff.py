#!/usr/bin/env python3
"""Quiz submission create, answer and complete on a quiz with require_lockdown_browser set
(w16 media-services). Twins: Rails acts on a, Rust on b. Compares status and JSON with
each twin's ids replaced by names, and validation tokens masked (random)."""
import json, re, subprocess, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
NOW = "2026-11-25T12:00:00Z"


def post(base, t, path, body):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/json",
         "Authorization": f"Bearer {t['token']}", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1"}
    req = urllib.request.Request(base + path, headers=h, method="POST", data=json.dumps(body).encode())
    try:
        r = urllib.request.urlopen(req, timeout=30)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def norm(body, t, qs):
    body = re.sub(r'"validation_token":"[0-9a-f]+"', '"validation_token":"<tok>"', body)
    body = re.sub(r'"submission_id":\d+', '"submission_id":"<sub>"', body)
    for name in ("course", "quiz", "question", "user"):
        body = re.sub(rf'(?<![0-9]){t[name]}(?![0-9])', f"<{name}>", body)
    if qs:
        body = re.sub(rf'(?<![0-9]){qs}(?![0-9])', "<qs>", body)
    return body


def rows(qs):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-c",
                           f"select workflow_state, attempt, score, kept_score, fudge_points, was_preview, length(submission_data::text) "
                           f"from quiz_submissions where id = {qs}"], capture_output=True, text=True, check=True).stdout


ok, n = 0, 0
state = {}
for side, base in (("a", rails), ("b", rust)):
    t = s[side]
    st, body = post(base, t, f"/api/v1/courses/{t['course']}/quizzes/{t['quiz']}/submissions", {})
    state[side] = {"create": (st, body)}
    qs = json.loads(body)["quiz_submissions"][0] if st == 200 else {}
    state[side]["qs"] = qs.get("id")
    tok = qs.get("validation_token")
    state[side]["answer"] = post(base, t, f"/api/v1/quiz_submissions/{qs.get('id')}/questions",
                                 {"attempt": 1, "validation_token": tok, "quiz_questions": [{"id": t["question"], "answer": 1001}]})
    state[side]["answer_bad"] = post(base, t, f"/api/v1/quiz_submissions/{qs.get('id')}/questions",
                                     {"attempt": 1, "validation_token": "wrong", "quiz_questions": [{"id": t["question"], "answer": 1001}]})
    state[side]["complete"] = post(base, t, f"/api/v1/courses/{t['course']}/quizzes/{t['quiz']}/submissions/{qs.get('id')}/complete",
                                   {"attempt": 1, "validation_token": tok})
    state[side]["rows"] = rows(qs.get("id") or 0)
for step in ("create", "answer", "answer_bad", "complete", "rows"):
    n += 1
    a, b = state["a"][step], state["b"][step]
    if step == "rows":
        same = a == b
        detail = f"rails={a!r} rust={b!r}"
    else:
        na, nb = norm(a[1], s["a"], state["a"]["qs"]), norm(b[1], s["b"], state["b"]["qs"])
        same = a[0] == b[0] and na == nb
        detail = f"status {a[0]}/{b[0]}\n  rails={na[:600]}\n  rust ={nb[:600]}"
    if same: ok += 1; print(f"PASS {step} -> {b[0] if step != 'rows' else b.strip()}")
    else: print(f"FAIL {step}: {detail}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
