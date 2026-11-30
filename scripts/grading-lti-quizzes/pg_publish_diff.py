"""Known, not compared: Rails also writes a RubricAssessment version on each save; Rust's
rubric_assessments#create and publish never did (pre-existing; see w14 report).
Gate 1: POST .../provisional_grades/publish with an outcome-aligned rubric
assessment (learning_outcome_results written). Usage: RAILS RUST SETUP_JSON DB"""
import json, re, subprocess, sys, urllib.request, urllib.error
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def post(base, path, p):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/json", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"{}", headers=h, method="POST"))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def rows(w):
    ra = sql(f"select string_agg(concat_ws(',', ra.score, ra.hide_points, ra.assessment_type, ra.user_id = s.user_id, ra.data is not null), ';' order by ra.id) from rubric_assessments ra join submissions s on s.id = ra.artifact_id where ra.artifact_type = 'Submission' and s.id = {w['sub']}")
    lor = sql(f"""select string_agg(concat_ws(',', r.score, r.possible, r.mastery, r.percent, r.attempt, r.original_score, r.original_possible, r.original_mastery,
      r.title ~ ', PP ', r.hide_points, r.hidden, r.workflow_state, r.artifact_type, r.artifact_id = (select max(id) from rubric_assessments where artifact_type='Submission' and artifact_id={w['sub']}),
      r.context_type, r.association_type, r.submitted_at = s.submitted_at, r.user_uuid is not null, r.assessed_at is not null, r.root_account_id is not null,
      (select count(*) from versions v where v.versionable_type = 'LearningOutcomeResult' and v.versionable_id = r.id)), ';' order by r.id)
      from learning_outcome_results r join submissions s on s.id = {w['sub']} where r.association_id = {w['assoc']} and r.association_type = 'RubricAssociation'""")
    vers = sql(f"select string_agg(v.number || ':' || v.yaml, '|' order by v.id) from versions v join learning_outcome_results r on r.id = v.versionable_id where v.versionable_type = 'LearningOutcomeResult' and r.association_id = {w['assoc']} and r.association_type = 'RubricAssociation'")
    sub = sql(f"select concat_ws(',', score, grade, workflow_state, grader_id is not null) from submissions where id = {w['sub']}")
    return [ra, lor, sub, vnorm(vers)]
IDK = ("id", "context_id", "context_code", "association_id", "content_tag_id", "learning_outcome_id", "user_id",
       "artifact_id", "title", "user_uuid", "root_account_id")
def vnorm(v):
    out = []
    for line in v.splitlines():
        k = line.split(":", 1)[0]
        if k in IDK:
            line = k + ": X"
        line = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+ Z", "TIME", line)
        out.append(line)
    return "\n".join(out)
def body(b):
    b = b[9:] if b.startswith("while(1);") else b
    return re.sub(r"\d{3,}", "N", b)
c = S["course"]
same = total = 0
cases = [(k, S["pta"], w) for k, w in S["worlds"].items() if k == "plain"] + [(k, S["pt"], w) for k, w in S["worlds"].items()]
for name, p, w in cases:
    res = []
    for base, x in ((RAILS, w["rails"]), (RUST, w["rust"])):
        st, b = post(base, f"/api/v1/courses/{c}/assignments/{x['a']}/provisional_grades/publish", p)
        res.append((st, body(b), rows(x)))
    who = "ta (refused)" if p == S["pta"] else "teacher"
    ok = res[0] == res[1]
    total += 1; same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, who, res[0][2])
    if not ok:
        print("  rails", res[0]); print("  rust ", res[1])
# rubric_assessments#create grading (non-moderated) through the same tracker: new, then update
def assess(base, x, pts):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(S["pt"])}
    import urllib.parse
    form = {"rubric_assessment[user_id]": S["student"], "rubric_assessment[assessment_type]": "grading",
            f"rubric_assessment[criterion_{x['c0']}][points]": pts, f"rubric_assessment[criterion_{x['c1']}][points]": "5"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + f"/courses/{c}/rubric_associations/{x['assoc']}/assessments",
                                   data=urllib.parse.urlencode(form).encode(), headers=h, method="POST"))
    except urllib.error.HTTPError as e:
        r = e
    return r.status
for name, pts in (("create new", "3"), ("create update", "1")):
    res = []
    for base, x in ((RAILS, S["plain"]["rails"]), (RUST, S["plain"]["rust"])):
        res.append((assess(base, x, pts), rows(x)))
    ok = res[0] == res[1]
    total += 1; same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][1][:3])
    if not ok:
        print("  rails", res[0]); print("  rust ", res[1])
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
