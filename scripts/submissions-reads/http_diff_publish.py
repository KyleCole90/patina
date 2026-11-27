#!/usr/bin/env python3
"""Gate 1 HTTP parity for provisional_grades#publish (score recomputation + comments + rubrics)."""
import json, subprocess, sys, urllib.request, urllib.error

RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]

def sql(q):
    out = subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
        check=True, capture_output=True, text=True
    ).stdout
    return [line.split("|") for line in out.splitlines() if line]

def post(base, path, tok):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Authorization": "Bearer " + tok,
        "X-Canvas-Test-Now": "2026-11-27T12:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"", headers=h, method="POST"))
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

R, U = S["rails"], S["rust"]
p_r = f"/api/v1/courses/{R['course']}/assignments/{R['asg']}/provisional_grades/publish"
p_u = f"/api/v1/courses/{U['course']}/assignments/{U['asg']}/provisional_grades/publish"

cases = [
    ("non-final grader refused", p_r, p_u, S["grader2"]["t"], 403),
    ("student refused", p_r, p_u, S["s1"]["t"], 403),
    ("final grader publishes provisional grades", p_r, p_u, S["final_grader"]["t"], 200),
    ("re-publish refused 400", p_r, p_u, S["final_grader"]["t"], 400),
]

passed = 0
for name, pr, pu, tok, exp in cases:
    sr, br = post(RAILS, pr, tok)
    su, bu = post(RUST, pu, tok)
    if sr == exp and su == exp and json.loads(br) == json.loads(bu):
        passed += 1
        print(f"  PASS  {name}")
    else:
        print(f"  FAIL  {name}: rails=({sr}, {br[:160]}) rust=({su}, {bu[:160]})")

# DB side-effect checks
checks = [
    ("DB submissions scores/grades",
     sql(f"SELECT user_id, score, grade, published_score, published_grade, workflow_state, grader_id, grade_matches_current_submission FROM submissions WHERE assignment_id={R['asg']} ORDER BY user_id"),
     sql(f"SELECT user_id, score, grade, published_score, published_grade, workflow_state, grader_id, grade_matches_current_submission FROM submissions WHERE assignment_id={U['asg']} ORDER BY user_id")),
    ("DB enrollment scores recomputed",
     sql(f"SELECT e.user_id, sc.current_score, sc.final_score FROM scores sc JOIN enrollments e ON e.id = sc.enrollment_id WHERE e.course_id={R['course']} AND sc.grading_period_id IS NULL ORDER BY e.user_id"),
     sql(f"SELECT e.user_id, sc.current_score, sc.final_score FROM scores sc JOIN enrollments e ON e.id = sc.enrollment_id WHERE e.course_id={U['course']} AND sc.grading_period_id IS NULL ORDER BY e.user_id")),
    ("DB published comments copied",
     sql(f"SELECT comment, author_id FROM submission_comments WHERE submission_id={R['sub1']} AND provisional_grade_id IS NULL ORDER BY id"),
     sql(f"SELECT comment, author_id FROM submission_comments WHERE submission_id={U['sub1']} AND provisional_grade_id IS NULL ORDER BY id")),
    ("DB published rubric assessment copied",
     sql(f"SELECT score, assessment_type, assessor_id FROM rubric_assessments WHERE artifact_type='Submission' AND artifact_id={R['sub1']} ORDER BY id"),
     sql(f"SELECT score, assessment_type, assessor_id FROM rubric_assessments WHERE artifact_type='Submission' AND artifact_id={U['sub1']} ORDER BY id")),
    ("DB grades_published_at set",
     sql(f"SELECT grades_published_at IS NOT NULL FROM assignments WHERE id={R['asg']}"),
     sql(f"SELECT grades_published_at IS NOT NULL FROM assignments WHERE id={U['asg']}")),
]
for name, a, b in checks:
    if a == b:
        passed += 1
        print(f"  PASS  {name} ({a})")
    else:
        print(f"  FAIL  {name}: rails={a} != rust={b}")

total = len(cases) + len(checks)
print(f"{passed} of {total} identical")
sys.exit(0 if passed == total else 1)
