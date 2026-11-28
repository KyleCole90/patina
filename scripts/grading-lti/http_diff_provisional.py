#!/usr/bin/env python3
"""Gate 1: gradebooks#update_submission with provisional grades (moderated grading)."""
import json, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


def post(base, who, data):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    req = urllib.request.Request(f"{base}/courses/{s['course_id']}/gradebook/update_submission",
                                 data=urllib.parse.urlencode(data).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


VOL = {"id", "created_at", "updated_at", "graded_at", "user_id", "provisional_grade_id", "anonymous_id", "lti_id", "cached_due_date", "posted_at", "submitted_at"}


def norm(b):
    try:
        j = json.loads(b)
    except ValueError:
        return b

    def walk(x):
        if isinstance(x, dict):
            return {k: ("V" if k in VOL and v is not None else walk(v)) for k, v in x.items()}
        if isinstance(x, list):
            return [walk(i) for i in x]
        return x
    return walk(j)


def state(uid, aid):
    return (q(f"select count(*), string_agg(coalesce(grade,'-')||'/'||coalesce(score::text,'-')||'/'||final::text||'/'||coalesce(graded_anonymously::text,'-'), ',' order by id) from moderated_grading_provisional_grades pg join submissions su on su.id=pg.submission_id where su.user_id={uid} and su.assignment_id={aid}"),
            q(f"select coalesce(grade,'-'), coalesce(score::text,'-'), workflow_state, coalesce(grader_id::text,'-') from submissions where user_id={uid} and assignment_id={aid}"))


def graders(aid):
    return q(f"select count(*), sum(case when slot_taken then 1 else 0 end) from moderation_graders where assignment_id={aid}")


a, p = s["asg_id"], s["pct_id"]
cases = [
    ("admin_moderator_full", "admin", s["full_id"], [("submission[grade]", "11"), ("submission[provisional]", "true"), ("submission[graded_anonymously]", "true")]),
    ("moderator_custom_full", "final", s["full_id"], [("submission[grade]", "12"), ("submission[provisional]", "true"), ("submission[graded_anonymously]", "true"), ("originator", "speed_grader")]),
    ("provisional_new", "grader", a, [("submission[grade]", "7"), ("submission[provisional]", "true")]),
    ("provisional_update", "grader", a, [("submission[grade]", "8"), ("submission[provisional]", "true")]),
    ("provisional_percent", "grader", p, [("submission[grade]", "55"), ("submission[provisional]", "true")]),
    ("provisional_anon_true", "grader", p, [("submission[grade]", "60"), ("submission[provisional]", "true"), ("submission[graded_anonymously]", "true"), ("originator", "speed_grader")]),
    ("admin_moderator_percent", "admin", p, [("submission[grade]", "45"), ("submission[provisional]", "true")]),
    ("provisional_score_points", "grader", a, [("submission[score]", "6.5"), ("submission[provisional]", "true"), ("submission[graded_anonymously]", "false")]),
    ("provisional_score_percent", "grader", p, [("submission[score]", "4.25"), ("submission[provisional]", "true")]),
    ("provisional_anon_false", "grader", p, [("submission[grade]", "65"), ("submission[provisional]", "true"), ("submission[graded_anonymously]", "false")]),
    ("provisional_other_grader_limit", "other", a, [("submission[grade]", "6"), ("submission[provisional]", "true")]),
    ("provisional_invalid", "grader", p, [("submission[grade]", "abc"), ("submission[provisional]", "true")]),
    ("moderator_provisional", "final", p, [("submission[grade]", "70"), ("submission[provisional]", "true")]),
    ("moderator_final_new_grader", "final", a, [("submission[grade]", "9"), ("submission[provisional]", "true"), ("submission[final]", "true")]),
    ("moderator_final", "final", p, [("submission[grade]", "75"), ("submission[provisional]", "true"), ("submission[final]", "true")]),
    ("grader_final_ignored", "grader", p, [("submission[grade]", "50"), ("submission[provisional]", "true"), ("submission[final]", "true")]),
    ("provisional_final", "final", a, [("submission[grade]", "9"), ("submission[provisional]", "true"), ("submission[final]", "true")]),
    ("provisional_student", "student", a, [("submission[grade]", "9"), ("submission[provisional]", "true")]),
]
same, total = 0, 0
for name, who, aid, extra in cases:
    res = {}
    for t, base in (("r", rails), ("u", rust)):
        uid = s["twins"][t]
        ident = ("submission[anonymous_id]", s["anon"][t]) if aid == s["full_id"] else ("submission[user_id]", uid)
        st, b = post(base, who, [("submission[assignment_id]", aid), ident] + extra)
        res[t] = ((st, norm(b)), state(uid, aid))
    g = graders(aid)
    total += 1
    if res["r"] != res["u"]:
        print(f"DIFF {name}")

        def d(x, y, path=""):
            if isinstance(x, dict) and isinstance(y, dict):
                for k in sorted(set(x) | set(y)):
                    if x.get(k) != y.get(k):
                        d(x.get(k), y.get(k), f"{path}.{k}")
            elif isinstance(x, (list, tuple)) and isinstance(y, (list, tuple)) and len(x) == len(y):
                for i, (u, v) in enumerate(zip(x, y)):
                    if u != v:
                        d(u, v, f"{path}[{i}]")
            else:
                print(f"  {path}: rails={json.dumps(x)[:300]} rust={json.dumps(y)[:300]}")
        d(res["r"], res["u"])
    else:
        same += 1
    print(f"  {name}: moderation_graders(count,slots)={g}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
