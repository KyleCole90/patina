"""Regrade version-count parity: grade the same submission N times on each server."""
import json, subprocess, sys, urllib.request, urllib.parse
rails, rust, setup = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def put(base, path, data):
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(data).encode(), method="PUT",
        headers={"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(setup["tpseudo"]), "X-Canvas-Test-Domain-Root-Account": str(setup["root"]), "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"})
    try:
        r = urllib.request.urlopen(req); return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e: return e.code, e.read()[:200]
def versions(asg, uid):
    a = f"(select id from assignments where id={asg} or parent_assignment_id={asg})"
    sql = ("select (select string_agg(s.assignment_id::text || ':' || (select count(*) from versions v where v.versionable_id=s.id and v.versionable_type='Submission'), ',' order by s.assignment_id) "
           f"from submissions s where s.user_id={uid} and s.assignment_id in {a}), "
           f"(select count(*) from submission_versions where user_id={uid} and assignment_id in {a})")
    out = subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_5", "-tA", "-c", sql],
        capture_output=True, text=True).stdout.strip()
    # assignment ids differ per student only by key; keep the counts
    vs, sv = out.split("|")
    return [x.split(":")[1] for x in vs.split(",")], sv
c = setup["course"]; s = setup["studs"]
cases = [("plain", {"submission[posted_grade]": g}) for g in ("5", "6", "6")] + \
        [("text", {"submission[posted_grade]": g}) for g in ("5", "7", "7")] + \
        [("text", {"comment[text_comment]": "nice"})] + \
        [("text", {"submission[late_policy_status]": "missing"})] + \
        [("cp", {"submission[posted_grade]": "4", "sub_assignment_tag": "reply_to_topic"})] + \
        [("cp", {"submission[posted_grade]": "5", "sub_assignment_tag": "reply_to_topic"})] + \
        [("cp", {"submission[posted_grade]": "5", "sub_assignment_tag": "reply_to_entry"})] + \
        [("cp", {"submission[posted_grade]": "6", "sub_assignment_tag": "reply_to_entry"})] + \
        [("plain", {"submission[excuse]": "1"})] + \
        [("plain", {"submission[posted_grade]": "4"})]
ok = 0
for i, (key, data) in enumerate(cases):
    res = []
    for base, uid in ((rails, s[0]), (rust, s[1])):
        st, _ = put(base, f"/api/v1/courses/{c}/assignments/{setup[key]}/submissions/{uid}", data)
        res.append((st, versions(setup[key], uid)))
    same = res[0] == res[1]; ok += same
    print(("SAME " if same else "DIFF ") + f"{i} {key} {data} rails={res[0]} rust={res[1]}")
print(f"{ok}/{len(cases)} identical")
