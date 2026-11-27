"""Gate 1: grade_student on quiz submissions, Rails vs Rust.
Each server grades its own twin student; the response and the quiz submission
row and its versions' YAML are compared with ids and times masked."""
import json, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_5",
                           "-tA", "-c", q], capture_output=True, text=True).stdout.strip()
def put(base, asg, uid, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(s["teacher"]), "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "X-Canvas-Test-Reset": "1"}
    req = urllib.request.Request(f"{base}/api/v1/courses/{s['course']}/assignments/{asg}/submissions/{uid}",
                                 data=urllib.parse.urlencode(form).encode(), headers=h, method="PUT")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def mask(t, uid):
    t = t.replace(str(uid), "UID")
    t = re.sub(r"\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d+)?( ?Z| UTC|Z)?", "T", t)
    t = re.sub(r"(validation_token|uuid|lti_id|anonymous_id): \S+", r"\1: X", t)
    t = re.sub(r'"(id|quiz_submission_id|submission_id|root_account_id)": ?\d+', r'"\1":N', t)
    return re.sub(r"\b\d{3,}\b", "N", t)
def state(uid, asg):
    qs = sql(f"select score, kept_score, fudge_points, manually_scored, workflow_state, has_seen_results from quiz_submissions "
             f"where user_id={uid} order by id desc limit 1")
    vers = sql(f"select string_agg(v.yaml, '\n=====\n' order by v.number) from versions v join quiz_submissions q on q.id=v.versionable_id "
               f"and v.versionable_type='Quizzes::QuizSubmission' where q.user_id={uid}")
    sub = sql(f"select score, grade, workflow_state from submissions where user_id={uid} and assignment_id={asg}")
    return qs, mask(vers, uid), sub
cases = [("plain", {"submission[posted_grade]": "50"}), ("plain", {"submission[posted_grade]": "20"}),
         ("essay", {"submission[posted_grade]": "8"}), ("high", {"submission[posted_grade]": "1"}),
         ("high", {"submission[posted_grade]": "45"})]
same = 0
for key, form in cases:
    res = []
    for base, side in ((rails, "a"), (rust, "b")):
        uid = s[f"{key}_{side}"]
        st, body = put(base, s[key], uid, form)
        res.append((st, mask(body, uid), state(uid, s[key])))
    ok = res[0] == res[1]; same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], key, form, res[0][2][0], "|", res[0][2][2])
    if not ok:
        for i, name in ((0, "rails"), (1, "rust")):
            print(f"  {name}: {res[i][0]} {res[i][2][0]} {res[i][2][2]}")
        if res[0][1] != res[1][1]:
            print("  body rails:", res[0][1][:400]); print("  body rust: ", res[1][1][:400])
        if res[0][2][1] != res[1][2][1]:
            import difflib
            print("\n".join(difflib.unified_diff(res[0][2][1].splitlines(), res[1][2][1].splitlines(), "rails", "rust", lineterm="", n=1)))
print(f"{same} of {len(cases)} identical")
