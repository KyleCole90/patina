"""Gate 1: rubric_assessments#create completing a peer review with a peer review
sub assignment (PeerReview::SubmissionCreatorService). Usage: RAILS RUST SETUP_JSON DB"""
import json, subprocess, sys, urllib.request, urllib.error, urllib.parse
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def post(base, path, p, form):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="POST"))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
IGN = {"id", "rubric_id", "rubric_association_id", "artifact_id", "association_id", "assignment_id", "title", "lti_id",
       "lti_user_id", "anonymous_id", "created_at", "updated_at", "graded_at", "submitted_at", "cached_due_date", "posted_at", "url", "preview_url"}
def norm(v):
    if isinstance(v, dict):
        return {k: ("N" if k in IGN else norm(x)) for k, x in v.items()}
    if isinstance(v, list):
        return [norm(x) for x in v]
    return v
def body(b):
    b = b[9:] if b.startswith("while(1);") else b
    try: return norm(json.loads(b))
    except ValueError: return b
def rows(w):
    pr = w["pr"]
    return [
        sql(f"select string_agg(concat_ws(',', u.name, ar.workflow_state, ar.rubric_assessment_id is not null), ';' order by u.name, ar.id) from assessment_requests ar join users u on u.id = ar.user_id join submissions s on s.id = ar.asset_id where s.assignment_id = {w['a']}"),
        sql(f"select string_agg(concat_ws(',', u.name, s.workflow_state, s.submission_type, s.attempt, s.late_policy_status, (s.submitted_at = (select max(ra.created_at) from rubric_assessments ra where ra.rubric_association_id = {w['ra']} and ra.assessor_id = s.user_id))::text), ';' order by u.name) from submissions s join users u on u.id = s.user_id where s.assignment_id = {pr}"),
        sql(f"select count(*) from versions where versionable_type = 'Submission' and versionable_id in (select id from submissions where assignment_id = {pr} and workflow_state <> 'unsubmitted')"),
        sql(f"select string_agg(tag, ',' order by tag) from delayed_jobs where handler like '%Submission%' and (handler like '%{pr}%')"),
    ]
c = S["course"]
def form(uid):
    return {"rubric_assessment[user_id]": uid, "rubric_assessment[assessment_type]": "peer_review",
            "rubric_assessment[criterion_c1][points]": "10", "rubric_assessment[criterion_c1][comments]": "ok"}
cases = [
    ("count2 first review (not yet met)", "rails", "rust", S["p1"], S["s2"]),
    ("count2 second review (met -> submit)", "rails", "rust", S["p1"], S["s3"]),
    ("count2 re-assess (already submitted)", "rails", "rust", S["p1"], S["s3"]),
    ("count1 s2 reviews s3 (met)", "rails1", "rust1", S["p2"], S["s3"]),
    ("count1 s3 not assigned (refused)", "rails1", "rust1", S["p3"], S["s1"]),
]
same = total = 0
for name, wr, wu, p, uid in cases:
    a = post(RAILS, f"/courses/{c}/rubric_associations/{S[wr]['ra']}/assessments", p, form(uid))
    b = post(RUST, f"/courses/{c}/rubric_associations/{S[wu]['ra']}/assessments", p, form(uid))
    ok = a[0] == b[0] and body(a[1]) == body(b[1])
    total += 1; same += ok
    print("SAME" if ok else "DIFF", a[0], b[0], name)
    if not ok:
        print("  rails", str(body(a[1]))[:600]); print("  rust ", str(body(b[1]))[:600])
    ra, ru = rows(S[wr]), rows(S[wu])
    total += 1; same += ra == ru
    print("SAME" if ra == ru else "DIFF", "rows", ra if ra == ru else "")
    if ra != ru:
        for x, y in zip(ra, ru):
            if x != y: print("  rails", x, "\n  rust ", y)
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
