#!/usr/bin/env python3
"""Gate 1 HTTP parity for rubric_assessments#create
(peer_review, self_assessment, learning_outcome_results, use_for_grading, provisional+LO).
Usage: http_diff_ra.py RAILS_URL RUST_URL SETUP_JSON DB"""
import json, subprocess, sys, urllib.request, urllib.error, urllib.parse

RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]

def sql(q):
    out = subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
        check=True, capture_output=True, text=True
    ).stdout
    return [line.split("|") for line in out.splitlines() if line]

def post_form(base, path, pseudonym, form):
    data = urllib.parse.urlencode(form).encode("utf-8")
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Content-Type": "application/x-www-form-urlencoded",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(pseudonym),
        "X-Canvas-Test-Now": "2026-11-27T12:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method="POST"))
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

def parse_json(body):
    if body.startswith("while(1);"):
        body = body[len("while(1);"):]
    return json.loads(body)

IGNORE_KEYS = {
    "id", "rubric_id", "rubric_association_id", "artifact_id", "association_id",
    "assignment_id", "title", "lti_id", "lti_user_id", "anonymous_id",
    "provisional_grade_id", "created_at", "updated_at", "graded_at", "submitted_at",
    "last_comment_at", "posted_at", "cached_due_date",
}

def norm(v):
    if isinstance(v, dict):
        return {k: ("<NORM>" if k in IGNORE_KEYS else norm(val)) for k, val in v.items()}
    if isinstance(v, list):
        return [norm(x) for x in v]
    return v

def first_diff(a, b, path="$"):
    if (
        isinstance(a, (int, float)) and not isinstance(a, bool)
        and isinstance(b, (int, float)) and not isinstance(b, bool)
    ):
        if a != b:
            return f"{path}: rails={a!r} != rust={b!r}"
        return ""
    if type(a) != type(b):
        return f"{path}: type {type(a).__name__}({a!r}) != {type(b).__name__}({b!r})"
    if isinstance(a, dict):
        ka, kb = set(a.keys()), set(b.keys())
        if ka != kb:
            return f"{path}: keys only_rails={sorted(ka - kb)} only_rust={sorted(kb - ka)}"
        for k in sorted(ka):
            d = first_diff(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        return ""
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: len rails={len(a)} != rust={len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_diff(x, y, f"{path}[{i}]")
            if d:
                return d
        return ""
    if a != b:
        return f"{path}: rails={a!r} != rust={b!r}"
    return ""

c = S["course"]
s1 = S["s1"]["id"]
R, U = S["rails"], S["rust"]

cases = [
    ("peer_review student s2 assesses s1",
     f"/courses/{c}/rubric_associations/{R['ra_pr']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_pr']}/assessments",
     S["s2"]["p"],
     {
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "peer_review",
         "rubric_assessment[criterion_c1][points]": "10",
         "rubric_assessment[criterion_c1][comments]": "Nice peer essay",
     }, 200),
    ("peer_review unauthorized student s3 refused",
     f"/courses/{c}/rubric_associations/{R['ra_pr']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_pr']}/assessments",
     S["s3"]["p"],
     {
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "peer_review",
         "rubric_assessment[criterion_c1][points]": "10",
     }, 403),
    ("peer_review outsider refused",
     f"/courses/{c}/rubric_associations/{R['ra_pr']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_pr']}/assessments",
     S["out"]["p"],
     {
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "peer_review",
         "rubric_assessment[criterion_c1][points]": "10",
     }, 403),
    ("self_assessment student s1 assesses self",
     f"/courses/{c}/rubric_associations/{R['ra_sa']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_sa']}/assessments",
     S["s1"]["p"],
     {
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "self_assessment",
         "rubric_assessment[criterion_c1][points]": "8",
         "rubric_assessment[criterion_c1][comments]": "Self reflection",
     }, 200),
    ("self_assessment duplicate by s1 refused",
     f"/courses/{c}/rubric_associations/{R['ra_sa']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_sa']}/assessments",
     S["s1"]["p"],
     {
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "self_assessment",
         "rubric_assessment[criterion_c1][points]": "10",
     }, 403),
    ("grading with LO + use_for_grading creates outcome_result & grades submission",
     f"/courses/{c}/rubric_associations/{R['ra_lo']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_lo']}/assessments",
     S["teacher"]["p"],
     {
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "grading",
         "rubric_assessment[criterion_clo1][points]": "4",
         "rubric_assessment[criterion_clo1][comments]": "Meets outcome",
     }, 200),
    ("grading with LO + use_for_grading updates outcome_result & regrades submission",
     f"/courses/{c}/rubric_associations/{R['ra_lo']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_lo']}/assessments",
     S["teacher"]["p"],
     {
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "grading",
         "rubric_assessment[criterion_clo1][points]": "5",
         "rubric_assessment[criterion_clo1][comments]": "Exceeds outcome",
     }, 200),
    ("provisional_grade with learning outcome (no outcome_result)",
     f"/courses/{c}/rubric_associations/{R['ra_mod']}/assessments",
     f"/courses/{c}/rubric_associations/{U['ra_mod']}/assessments",
     S["teacher"]["p"],
     {
         "provisional": "true",
         "rubric_assessment[user_id]": s1,
         "rubric_assessment[assessment_type]": "provisional_grade",
         "rubric_assessment[criterion_clo1][points]": "3",
         "rubric_assessment[criterion_clo1][comments]": "Provisional check",
     }, 200),
]

passed = 0
for name, pr, pu, tok, form, exp in cases:
    sr, br = post_form(RAILS, pr, tok, form)
    su, bu = post_form(RUST, pu, tok, form)
    err = ""
    if sr != exp or su != exp:
        err = f"status exp={exp} rails={sr} rust={su} | r={br[:160]} | u={bu[:160]}"
    elif sr == 200:
        err = first_diff(norm(parse_json(br)), norm(parse_json(bu)))
    if not err:
        passed += 1
        print(f"  PASS  {name}")
    else:
        print(f"  FAIL  {name}: {err[:400]}")

# DB side-effect parity: assessment_requests completed, submission graded, learning_outcome_results identical
ar_r = sql(f"SELECT workflow_state, rubric_assessment_id IS NOT NULL FROM assessment_requests WHERE rubric_association_id = {R['ra_pr']} AND user_id = {s1}")
ar_u = sql(f"SELECT workflow_state, rubric_assessment_id IS NOT NULL FROM assessment_requests WHERE rubric_association_id = {U['ra_pr']} AND user_id = {s1}")
sub_r = sql(f"SELECT score, grade, published_score, published_grade, workflow_state, grade_matches_current_submission FROM submissions WHERE assignment_id = {R['asg_lo']} AND user_id = {s1}")
sub_u = sql(f"SELECT score, grade, published_score, published_grade, workflow_state, grade_matches_current_submission FROM submissions WHERE assignment_id = {U['asg_lo']} AND user_id = {s1}")
lor_r = sql(f"SELECT score, possible, percent, mastery, original_score, original_possible, original_mastery, attempt, hide_points, hidden, workflow_state FROM learning_outcome_results WHERE association_type='RubricAssociation' AND association_id={R['ra_lo']} AND user_id={s1}")
lor_u = sql(f"SELECT score, possible, percent, mastery, original_score, original_possible, original_mastery, attempt, hide_points, hidden, workflow_state FROM learning_outcome_results WHERE association_type='RubricAssociation' AND association_id={U['ra_lo']} AND user_id={s1}")
lor_mod_r = sql(f"SELECT count(*) FROM learning_outcome_results WHERE association_type='RubricAssociation' AND association_id={R['ra_mod']}")
lor_mod_u = sql(f"SELECT count(*) FROM learning_outcome_results WHERE association_type='RubricAssociation' AND association_id={U['ra_mod']}")

db_checks = [
    ("DB assessment_request completed", ar_r, ar_u),
    ("DB submission graded via use_for_grading", sub_r, sub_u),
    ("DB learning_outcome_result row", lor_r, lor_u),
    ("DB provisional has 0 outcome_results", lor_mod_r, lor_mod_u),
]
for name, a, b in db_checks:
    if a == b:
        passed += 1
        print(f"  PASS  {name} ({a})")
    else:
        print(f"  FAIL  {name}: rails={a} != rust={b}")

total = len(cases) + len(db_checks)
print(f"{passed} of {total} identical")
sys.exit(0 if passed == total else 1)
