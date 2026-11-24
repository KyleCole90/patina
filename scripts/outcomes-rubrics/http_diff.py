#!/usr/bin/env python3
"""HTTP parity diff for the `outcomes-rubrics` route group: sends read requests
to Rails and Rust on identical DB state and compares status, relevant headers,
ETag/304, and exact JSON body bytes.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import json, sys, urllib.request, urllib.error

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]
NOW = setup["now"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def get(base, path, token, extra=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = "Bearer " + setup[token]
    h.update(extra or {})
    r = urllib.request.Request(base + path, headers=h, method="GET")
    try:
        resp = opener.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

s = setup
root = s["root_id"]
sub = s["sub_acct_id"]
c1, c2 = s["c1_id"], s["c2_id"]
sec1 = s["sec1_id"]
u1, u2 = s["student1_id"], s["student2_id"]
gr, ar, cr = s["global_root_id"], s["acct_root_id"], s["course_root_id"]
asub, csub = s["acct_sub_id"], s["course_sub_id"]
oa, oc1, oc2 = s["o_acct_id"], s["o_course1_id"], s["o_course2_id"]
r1, ra = s["rubric1_id"], s["rubric_acct_id"]
oi_ok, oi_fail = s["oi_ok_id"], s["oi_fail_id"]
la1 = s["la1_id"]

cases = [
    # 1. outcome_results#rollups (API + HTML route)
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?include[]=courses&include[]=outcomes&include[]=outcomes.alignments&include[]=outcome_groups&include[]=outcome_links&include[]=outcome_paths&include[]=users"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?exclude[]=missing_user_rollups&exclude[]=missing_outcome_rollups"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?outcome_ids[]={oa}&student_ids[]={u1}"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?sort_by=student&sort_order=desc"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?sort_by=outcome&sort_outcome_id={oa}&sort_order=asc"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?add_defaults=true&include[]=outcomes"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?per_page=1&page=1"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_rollups?per_page=1&page=2"),
    ("student1", f"/api/v1/courses/{c1}/outcome_rollups"),
    ("outsider", f"/api/v1/courses/{c1}/outcome_rollups"),
    (None, f"/api/v1/courses/{c1}/outcome_rollups"),
    ("teacher", f"/courses/{c1}/outcome_rollups"),
    ("teacher", f"/courses/{c1}/outcome_rollups?include[]=outcomes&include[]=users"),
    ("teacher", f"/courses/{c1}/outcome_rollups.csv"),
    ("outsider", f"/courses/{c1}/outcome_rollups.csv"),
    # 2. outcome_results#mastery_distribution
    ("teacher", f"/api/v1/courses/{c1}/outcome_mastery_distribution"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_mastery_distribution?section_id={sec1}"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_mastery_distribution?include[]=alignment_distributions"),
    ("student1", f"/api/v1/courses/{c1}/outcome_mastery_distribution"),
    ("outsider", f"/api/v1/courses/{c1}/outcome_mastery_distribution"),
    # 3. outcome_results#index
    ("teacher", f"/api/v1/courses/{c1}/outcome_results"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_results?include[]=alignments&include[]=outcomes&include[]=users"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_results?user_ids[]={u1}&outcome_ids[]={oa}"),
    ("student1", f"/api/v1/courses/{c1}/outcome_results"),
    ("outsider", f"/api/v1/courses/{c1}/outcome_results"),
    # 4. outcome_results#contributing_scores
    ("teacher", f"/api/v1/courses/{c1}/outcomes/{oa}/contributing_scores"),
    ("teacher", f"/api/v1/courses/{c1}/outcomes/{oa}/contributing_scores?user_ids[]={u1}&show_unpublished_assignments=true"),
    ("student1", f"/api/v1/courses/{c1}/outcomes/{oa}/contributing_scores"),
    ("outsider", f"/api/v1/courses/{c1}/outcomes/{oa}/contributing_scores"),
    # 5. outcome_groups_api#redirect
    ("teacher", f"/api/v1/courses/{c1}/root_outcome_group"),
    ("admin", f"/api/v1/accounts/{root}/root_outcome_group"),
    ("admin", "/api/v1/global/root_outcome_group"),
    ("outsider", f"/api/v1/courses/{c1}/root_outcome_group"),
    (None, "/api/v1/global/root_outcome_group"),
    # 6. outcome_groups_api#index & link_index
    ("teacher", f"/api/v1/courses/{c1}/outcome_groups"),
    ("admin", f"/api/v1/accounts/{root}/outcome_groups"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_group_links"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_group_links?outcome_style=full"),
    ("admin", f"/api/v1/accounts/{root}/outcome_group_links"),
    ("admin", f"/api/v1/accounts/{root}/outcome_group_links?outcome_style=full"),
    # 7. outcome_groups_api#show, outcomes, subgroups
    ("teacher", f"/api/v1/courses/{c1}/outcome_groups/{cr}"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_groups/{csub}"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_groups/9999999"),
    ("admin", f"/api/v1/accounts/{root}/outcome_groups/{ar}"),
    ("admin", f"/api/v1/accounts/{root}/outcome_groups/{asub}"),
    ("admin", f"/api/v1/global/outcome_groups/{gr}"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_groups/{cr}/outcomes"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_groups/{cr}/outcomes?outcome_style=full"),
    ("admin", f"/api/v1/accounts/{root}/outcome_groups/{asub}/outcomes?outcome_style=full"),
    ("admin", f"/api/v1/global/outcome_groups/{gr}/outcomes"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_groups/{cr}/subgroups"),
    ("admin", f"/api/v1/accounts/{root}/outcome_groups/{ar}/subgroups"),
    ("admin", f"/api/v1/global/outcome_groups/{gr}/subgroups"),
    # 8. outcomes_api#show & outcome_alignments
    ("teacher", f"/api/v1/outcomes/{oa}"),
    ("teacher", f"/api/v1/outcomes/{oc1}?add_defaults=true"),
    ("admin", f"/api/v1/outcomes/{oa}"),
    ("student1", f"/api/v1/outcomes/{oc1}"),
    ("outsider", f"/api/v1/outcomes/{oc1}"),
    ("teacher", "/api/v1/outcomes/9999999"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_alignments"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_alignments?student_id={u1}"),
    ("student1", f"/api/v1/courses/{c1}/outcome_alignments?student_id={u1}"),
    ("outsider", f"/api/v1/courses/{c1}/outcome_alignments"),
    # 9. outcome_imports_api#show & created_group_ids
    ("admin", f"/api/v1/accounts/{root}/outcome_imports/latest"),
    ("admin", f"/api/v1/accounts/{root}/outcome_imports/{oi_ok}"),
    ("admin", f"/api/v1/accounts/{root}/outcome_imports/{oi_fail}"),
    ("admin", f"/api/v1/accounts/{root}/outcome_imports/9999999"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_imports/latest"),
    ("outsider", f"/api/v1/courses/{c1}/outcome_imports/latest"),
    ("admin", f"/api/v1/accounts/{root}/outcome_imports/{oi_ok}/created_group_ids"),
    ("admin", f"/api/v1/accounts/{root}/outcome_imports/{oi_fail}/created_group_ids"),
    ("admin", f"/api/v1/accounts/{root}/outcome_imports/9999999/created_group_ids"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_imports/latest/created_group_ids"),
    # 10. outcome_proficiency_api#show
    ("admin", f"/api/v1/accounts/{root}/outcome_proficiency"),
    ("teacher", f"/api/v1/courses/{c1}/outcome_proficiency"),
    ("student1", f"/api/v1/courses/{c1}/outcome_proficiency"),
    ("outsider", f"/api/v1/courses/{c1}/outcome_proficiency"),
    # 11. rubrics_api#index, show, used_locations, upload_status
    ("teacher", f"/api/v1/courses/{c1}/rubrics"),
    ("admin", f"/api/v1/accounts/{root}/rubrics"),
    ("outsider", f"/api/v1/courses/{c1}/rubrics"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/{r1}"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/{r1}?include[]=assessments&include[]=associations&style=full"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/{r1}?include[]=graded_assessments&style=comments_only"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/{r1}?include[]=assignment_associations"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/{r1}?include[]=bogus"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/9999999"),
    ("admin", f"/api/v1/accounts/{root}/rubrics/{ra}"),
    ("admin", f"/api/v1/accounts/{root}/rubrics/{ra}?include[]=account_associations"),
    ("outsider", f"/api/v1/courses/{c1}/rubrics/{r1}"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/{r1}/used_locations"),
    ("admin", f"/api/v1/accounts/{root}/rubrics/{ra}/used_locations"),
    ("teacher", f"/api/v1/courses/{c1}/rubrics/upload/9999999"),
    ("admin", f"/api/v1/accounts/{root}/rubrics/upload/9999999"),
    # 12. learning_mastery_gradebook_settings & lmgb_user_details
    ("teacher", f"/api/v1/courses/{c1}/learning_mastery_gradebook_settings"),
    ("student1", f"/api/v1/courses/{c1}/learning_mastery_gradebook_settings"),
    ("outsider", f"/api/v1/courses/{c1}/learning_mastery_gradebook_settings"),
    ("teacher", f"/api/v1/courses/{c1}/users/{u1}/lmgb_user_details"),
    ("student1", f"/api/v1/courses/{c1}/users/{u1}/lmgb_user_details"),
    ("outsider", f"/api/v1/courses/{c1}/users/{u1}/lmgb_user_details"),
    # 13. live_assessments
    ("teacher", f"/api/v1/courses/{c1}/live_assessments"),
    ("student1", f"/api/v1/courses/{c1}/live_assessments"),
    ("teacher", f"/api/v1/courses/{c1}/live_assessments/{la1}/results"),
    ("student1", f"/api/v1/courses/{c1}/live_assessments/{la1}/results"),
    # 14. outcomes_academic_benchmark_import_api
    ("site_admin", "/api/v1/global/outcomes_import/available"),
    ("outsider", "/api/v1/global/outcomes_import/available"),
    ("site_admin", "/api/v1/global/outcomes_import/migration_status/999999"),
    ("outsider", "/api/v1/global/outcomes_import/migration_status/999999"),
]

diffs = same = 0
for who, path in cases:
    for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        a, b = get(rails, path, who, extra), get(rust, path, who, extra)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails={a[0]} rust={b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag rails={a[1].get('etag')} rust={b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        except ValueError:
            ja, jb = a[2], b[2]
        if ja != jb:
            problems.append(f"body differs:\n    rails: {a[2][:500]!r}\n    rust:  {b[2][:500]!r}")
        elif a[2] != b[2]:
            problems.append(f"body bytes differ (key order/escaping):\n    rails: {a[2][:300]!r}\n    rust:  {b[2][:300]!r}")
        if "etag" in b[1] and b[0] == 200:
            c = get(rust, path, who, {**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                problems.append(f"rust If-None-Match gave {c[0]}")
        if problems:
            diffs += 1
            print(f"DIFF {who} {path} {extra or ''}\n  " + "\n  ".join(problems))
        else:
            same += 1

print(f"{same} same, {diffs} differ (total {same + diffs})")
sys.exit(1 if diffs else 0)
