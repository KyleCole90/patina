"""Gate 1 for assignment updates: the same PUT to each server's own copy of a case,
then compare status, body and rows (assignment, tag, resource link, line item, peer
review sub-assignment). Ids, uuids and secure_params are masked; timestamps compare as
"changed by this request" or not. Usage: RAILS RUST SETUP_JSON DB"""
import json, re, subprocess, sys, time, urllib.request, urllib.error
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def put(base, path, p, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/json", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=h, method="PUT"), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def rows(a, since):
    q = lambda s: sql(s.replace("{a}", str(a)).replace("SINCE", since))
    return [
        q("select concat_ws(',', title, points_possible, peer_reviews, submission_types, workflow_state, updated_at >= 'SINCE') from assignments where id = {a}"),
        q("select concat_ws(',', url, new_tab, content_type, content_id is not null, workflow_state) from content_tags where context_type = 'Assignment' and context_id = {a} and tag_type = 'context_module' is not true"),
        q("select string_agg(concat_ws(',', custom::text, url, title, workflow_state, updated_at >= 'SINCE'), ';' order by id) from lti_resource_links where context_type = 'Assignment' and context_id = {a}"),
        q("select string_agg(concat_ws(',', label, score_maximum, start_date_time, end_date_time, coupled, updated_at >= 'SINCE'), ';' order by id) from lti_line_items where assignment_id = {a}"),
        q("select string_agg(concat_ws(',', workflow_state, points_possible), ';') from assignments where parent_assignment_id = {a} and type = 'PeerReviewSubAssignment'"),
    ]
def norm(b):
    b = b[9:] if b.startswith("while(1);") else b
    b = re.sub(r'"secure_params":"[^"]*"', '"secure_params":X', b)
    b = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', "UUID", b)
    b = re.sub(r'"resource_link_id":"[0-9a-f]{40}"', '"resource_link_id":X', b)
    b = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', "TIME", b)
    return re.sub(r"\d{3,}", "N", b)
tag13 = {"url": "http://lti13testtool.docker/launch", "new_tab": None, "external_data": None, "resource_link_id": "f3bb7b7d99a158db5e58633d6f34592ca58b2938",
         "resource_link_title": None, "content_type": "ContextExternalTool", "content_id": "TOOL13",
         "custom_params": {"lti_assignment_id": "$com.instructure.Assignment.lti.id"}}
edit = {"external_data": "", "custom_params": "", "title": "", "line_item": "", "link_settings": {"selection_width": "", "selection_height": ""},
        "url": "http://lti13testtool.docker/launch", "content_type": "", "content_id": "", "new_tab": "1"}
cases = [
    ("plain: edit form new_tab, blank custom", "plain", "t", {"name": "plain", "points_possible": 10, "submission_types": ["external_tool"], "external_tool_tag_attributes": edit}),
    ("custom: publish, same custom", "custom", "t", {"name": "custom params", "published": True, "submission_types": ["external_tool"], "external_tool_tag_attributes": tag13}),
    ("points: 10 to 5, same custom", "points", "t", {"name": "custom params", "points_possible": 5, "submission_types": ["external_tool"], "external_tool_tag_attributes": tag13}),
    ("retitle: title, dates, new custom and title", "retitle", "t", {"name": "renamed", "due_at": "2027-02-01T18:00:00Z", "unlock_at": "2027-01-01T18:00:00Z",
        "submission_types": ["external_tool"], "external_tool_tag_attributes": dict(tag13, custom_params={"a": "b", "n": 3}, title="Link title")}),
    ("refused: student", "refused", "s", {"name": "x", "submission_types": ["external_tool"], "external_tool_tag_attributes": edit}),
    ("pr: peer review assignment to a 1.1 tool", "pr", "t", {"name": "PR", "submission_types": ["external_tool"], "peer_reviews": True,
        "external_tool_tag_attributes": {"url": "http://www.example.com/tool", "new_tab": "0", "content_type": "", "content_id": ""}}),
]
same = 0
for name, k, p, body in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        a = S[side]["a"][k]
        since = sql("select now()::timestamp")
        time.sleep(0.01)
        sent = json.loads(json.dumps(body).replace("TOOL13", str(S[side]["tool13"])))
        course = S[side]["course_pr" if k == "pr" else "course"]
        st, b = put(base, f"/api/v1/courses/{course}/assignments/{a}", S[side][p], {"assignment": sent})
        res.append((st, norm(b), rows(a, since)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][2])
    if not ok:
        print("  rails", res[0][0], res[0][2]); print("  rust ", res[1][0], res[1][2])
        if res[0][1] != res[1][1]:
            import difflib
            print("\n".join(list(difflib.unified_diff(re.split(r'(?<=,)', res[0][1]), re.split(r'(?<=,)', res[1][1]), "rails", "rust", lineterm="", n=1))[:60]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
