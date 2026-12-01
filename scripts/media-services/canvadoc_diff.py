#!/usr/bin/env python3
"""POST /api/v1/canvadoc_session (w16 media-services). Twin students: Rails acts on a's
submission, Rust on b's. Compares status and JSON (launch ids masked: SecureRandom), and
the annotation context rows each side wrote (ids and launch ids masked)."""
import json, re, subprocess, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))


def post(base, token, body):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/json",
         "Authorization": f"Bearer {token}", "X-Canvas-Test-Reset": "1"}
    req = urllib.request.Request(base + "/api/v1/canvadoc_session", headers=h, method="POST", data=json.dumps(body).encode())
    try:
        r = urllib.request.urlopen(req, timeout=30)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def rows(sub):
    out = subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-c",
                          f"select attachment_id, root_account_id, length(launch_id), submission_attempt, created_at = updated_at "
                          f"from canvadocs_annotation_contexts where submission_id = {sub} order by id"],
                         capture_output=True, text=True, check=True).stdout
    return out


def norm(body):
    return re.sub(r'"annotation_context_launch_id":"[0-9a-f]{40}"', '"annotation_context_launch_id":"<launch>"', body)


cases = [
    ("draft creates", "draft", "sub", "token"),
    ("draft finds", "draft", "sub", "token"),
    ("attempt without annotations", "1", "sub", "token"),
    ("attempt as number", 1, "sub", "token"),
    ("no attempts left", "draft", "limited", "token"),
    ("teacher (proxied)", "draft", "sub", "teacher_token"),
]
ok = 0
launch = {}
for label, attempt, sub, tok in cases:
    ta = s["teacher_token"] if tok == "teacher_token" else s["token_a"]
    tb = s["teacher_token"] if tok == "teacher_token" else s["token_b"]
    a = post(rails, ta, {"submission_attempt": attempt, "submission_id": s[f"{sub}_a"]})
    b = post(rust, tb, {"submission_attempt": attempt, "submission_id": s[f"{sub}_b"]})
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    if norm(a[1]) != norm(b[1]): probs.append(f"body rails={a[1]!r} rust={b[1]!r}")
    ra, rb = rows(s[f"{sub}_a"]), rows(s[f"{sub}_b"])
    if ra != rb: probs.append(f"rows rails={ra!r} rust={rb!r}")
    if label == "draft creates" and a[0] == 200 and b[0] == 200:
        launch = {"a": json.loads(a[1])["annotation_context_launch_id"], "b": json.loads(b[1])["annotation_context_launch_id"]}
    if label == "draft finds" and a[0] == 200 and b[0] == 200:
        if json.loads(b[1])["annotation_context_launch_id"] != launch.get("b"): probs.append("rust made a second context")
        if json.loads(a[1])["annotation_context_launch_id"] != launch.get("a"): probs.append("rails made a second context")
    if probs: print(f"FAIL {label}:"); [print("  ", p) for p in probs]
    else: ok += 1; print(f"PASS {label} -> {b[0]}")
print(f"\nResult: {ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
