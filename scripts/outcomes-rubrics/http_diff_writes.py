#!/usr/bin/env python3
"""Write HTTP parity diff for `outcomes-rubrics`: runs write requests against
Rails and Rust, normalizes generated IDs and timestamps, and verifies response
status, headers, and body match."""
import json, re, sys, urllib.request, urllib.error

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
NOW = setup["now"]
HEADERS = ["content-type", "cache-control", "pragma", "www-authenticate"]

def req(base, method, path, token, body=None, content_type="application/json"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = "Bearer " + setup[token]
    if body is not None and content_type:
        h["Content-Type"] = content_type
    data = body.encode() if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

def normalize(obj, id_map, parent_key=None):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("created_at", "updated_at", "assessed_at"):
                out[k] = "<TS>"
            elif k in ("id", "rubric_id", "criterion_id", "outcome_import_id", "attachment_id") and (
                isinstance(v, int) or (isinstance(v, str) and (v.isdigit() or re.fullmatch(r'\d+_\d+', v)))
            ):
                key_scope = (parent_key, k)
                if key_scope not in id_map:
                    id_map[key_scope] = {}
                scope_map = id_map[key_scope]
                out[k] = scope_map.setdefault(str(v), f"<{parent_key or 'root'}.{k}#{len(scope_map)+1}>")
            elif isinstance(v, str) and any(p in v for p in ("/outcome_groups/", "/outcomes/", "/live_assessments/", "/progress/", "/outcome_imports/")):
                s = re.sub(r'/outcome_groups/\d+', '/outcome_groups/<ID>', v)
                s = re.sub(r'/outcomes/\d+', '/outcomes/<ID>', s)
                s = re.sub(r'/live_assessments/\d+', '/live_assessments/<ID>', s)
                s = re.sub(r'/progress/\d+', '/progress/<ID>', s)
                s = re.sub(r'/outcome_imports/\d+', '/outcome_imports/<ID>', s)
                out[k] = s
            else:
                out[k] = normalize(v, id_map, k)
        return out
    if isinstance(obj, list):
        return [normalize(x, id_map, parent_key) for x in obj]
    return obj

s = setup
root, c1 = s["root_id"], s["c1_id"]
ar, cr = s["acct_root_id"], s["course_root_id"]
asub, csub = s["acct_sub_id"], s["course_sub_id"]
oa, oc1, oc2 = s["o_acct_id"], s["o_course1_id"], s["o_course2_id"]
u1, u2 = s["student1_id"], s["student2_id"]
la1 = s["la1_id"]

same = diffs = 0

def check(name, a, b, norm=True):
    global same, diffs
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"hdr {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    if a[2] or b[2]:
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
            na = normalize(ja, {}) if norm else ja
            nb = normalize(jb, {}) if norm else jb
            if na != nb:
                probs.append(f"body differs:\n    rails: {json.dumps(na)[:500]}\n    rust:  {json.dumps(nb)[:500]}")
        except ValueError:
            ja, jb = a[2], b[2]
            if a[2] != b[2]:
                probs.append(f"raw body differs:\n    rails: {a[2][:300]!r}\n    rust:  {b[2][:300]!r}")
    else:
        ja = jb = None
    if probs:
        diffs += 1
        print(f"WRITE DIFF [{name}]\n  " + "\n  ".join(probs))
    else:
        same += 1
    return ja, jb

# 1. assign_outcome_order
order_body = json.dumps([
    {"outcome_id": oc2, "position": 1},
    {"outcome_id": oc1, "position": 2},
    {"outcome_id": oa, "position": 3},
])
check("assign_outcome_order",
      req(rails, "POST", f"/api/v1/courses/{c1}/assign_outcome_order", "teacher", order_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/assign_outcome_order", "teacher", order_body),
      norm=False)

# 2. LMGB settings update
lmgb_body = json.dumps({"show_unassessed_outcomes": False, "score_display": "icon_and_label"})
check("lmgb_settings_update",
      req(rails, "PUT", f"/api/v1/courses/{c1}/learning_mastery_gradebook_settings", "teacher", lmgb_body),
      req(rust, "PUT", f"/api/v1/courses/{c1}/learning_mastery_gradebook_settings", "teacher", lmgb_body),
      norm=False)

# 3. outcome_proficiency create (valid + invalid + unauthorized)
prof_body = json.dumps({"ratings": [
    {"description": "High", "points": 4, "mastery": True, "color": "00AC18"},
    {"description": "Low", "points": 1, "mastery": False, "color": "EE0612"},
]})
check("outcome_proficiency course create",
      req(rails, "POST", f"/api/v1/courses/{c1}/outcome_proficiency", "teacher", prof_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/outcome_proficiency", "teacher", prof_body),
      norm=False)
bad_prof = json.dumps({"ratings": [{"description": "OnlyOne", "points": 1, "mastery": True, "color": "00AC18"}]})
check("outcome_proficiency invalid",
      req(rails, "POST", f"/api/v1/courses/{c1}/outcome_proficiency", "teacher", bad_prof),
      req(rust, "POST", f"/api/v1/courses/{c1}/outcome_proficiency", "teacher", bad_prof),
      norm=False)
check("outcome_proficiency unauthorized",
      req(rails, "POST", f"/api/v1/courses/{c1}/outcome_proficiency", "student1", prof_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/outcome_proficiency", "student1", prof_body),
      norm=False)

# 4. outcome_groups create subgroup, update, destroy
sg_body = json.dumps({"title": "Parity Subgroup", "description": "Created by diff"})
ja, jb = check("outcome_group create subgroup",
               req(rails, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/subgroups", "teacher", sg_body),
               req(rust, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/subgroups", "teacher", sg_body))
if isinstance(ja, dict) and isinstance(jb, dict) and "id" in ja and "id" in jb:
    r_sg, u_sg = ja["id"], jb["id"]
    upd_sg = json.dumps({"title": "Renamed Subgroup"})
    check("outcome_group update",
          req(rails, "PUT", f"/api/v1/courses/{c1}/outcome_groups/{r_sg}", "teacher", upd_sg),
          req(rust, "PUT", f"/api/v1/courses/{c1}/outcome_groups/{u_sg}", "teacher", upd_sg))
    check("outcome_group destroy",
          req(rails, "DELETE", f"/api/v1/courses/{c1}/outcome_groups/{r_sg}", "teacher"),
          req(rust, "DELETE", f"/api/v1/courses/{c1}/outcome_groups/{u_sg}", "teacher"))

# 5. outcome_groups create outcome + outcomes_api#update + unlink
oc_body = json.dumps({
    "title": "Parity New Outcome",
    "description": "Created via group link",
    "mastery_points": 3,
    "ratings": [
        {"description": "Exceeds", "points": 4},
        {"description": "Meets", "points": 3},
        {"description": "Below", "points": 1},
    ],
    "calculation_method": "highest",
})
ja, jb = check("outcome_group link create outcome",
               req(rails, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/outcomes", "teacher", oc_body),
               req(rust, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/outcomes", "teacher", oc_body))
if isinstance(ja, dict) and isinstance(jb, dict) and isinstance(ja.get("outcome"), dict) and isinstance(jb.get("outcome"), dict):
    r_oid, u_oid = ja["outcome"]["id"], jb["outcome"]["id"]
    upd_o = json.dumps({"title": "Parity Updated Outcome", "display_name": "PUO-1"})
    check("outcomes_api update",
          req(rails, "PUT", f"/api/v1/outcomes/{r_oid}", "teacher", upd_o),
          req(rust, "PUT", f"/api/v1/outcomes/{u_oid}", "teacher", upd_o))
    check("outcome_group unlink",
          req(rails, "DELETE", f"/api/v1/courses/{c1}/outcome_groups/{cr}/outcomes/{r_oid}", "teacher"),
          req(rust, "DELETE", f"/api/v1/courses/{c1}/outcome_groups/{cr}/outcomes/{u_oid}", "teacher"))

# 6. outcome_groups import subgroup
imp_body = json.dumps({"source_outcome_group_id": asub})
check("outcome_group import",
      req(rails, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/import", "teacher", imp_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/import", "teacher", imp_body))

# 7. live_assessments create + results create
la_body = json.dumps({"assessments": [{"key": "parity_check", "title": "Parity Live Check"}]})
check("live_assessments create",
      req(rails, "POST", f"/api/v1/courses/{c1}/live_assessments", "teacher", la_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/live_assessments", "teacher", la_body))
lr_body = json.dumps({"results": [{"passed": True, "user_id": u2, "assessed_at": "2026-11-23T11:00:00Z"}]})
check("live_assessments results create",
      req(rails, "POST", f"/api/v1/courses/{c1}/live_assessments/{la1}/results", "teacher", lr_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/live_assessments/{la1}/results", "teacher", lr_body))

# 8. rubrics download_rubrics (CSV)
dl_body = json.dumps({"rubric_ids": [s["rubric1_id"]]})
check("rubrics download_rubrics",
      req(rails, "POST", f"/api/v1/courses/{c1}/rubrics/download_rubrics", "teacher", dl_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/rubrics/download_rubrics", "teacher", dl_body),
      norm=False)

# 9. outcomes_academic_benchmark_import_api#create
ab_body = json.dumps({"guid": "test-guid"})
check("academic_benchmark create",
      req(rails, "POST", "/api/v1/global/outcomes_import", "site_admin", ab_body),
      req(rust, "POST", "/api/v1/global/outcomes_import", "site_admin", ab_body),
      norm=False)
check("academic_benchmark create unauthorized",
      req(rails, "POST", "/api/v1/global/outcomes_import", "outsider", ab_body),
      req(rust, "POST", "/api/v1/global/outcomes_import", "outsider", ab_body),
      norm=False)

# 10. outcome_imports_api#create (raw CSV + unauthorized)
csv_body = "vendor_guid,object_type,title\npg1,group,Parity CSV Group\n"
check("outcome_imports account create raw csv",
      req(rails, "POST", f"/api/v1/accounts/{root}/outcome_imports?import_type=instructure_csv", "admin", csv_body, "text/csv; charset=utf-8"),
      req(rust, "POST", f"/api/v1/accounts/{root}/outcome_imports?import_type=instructure_csv", "admin", csv_body, "text/csv; charset=utf-8"))
check("outcome_imports account create unauthorized",
      req(rails, "POST", f"/api/v1/accounts/{root}/outcome_imports?import_type=instructure_csv", "outsider", csv_body, "text/csv; charset=utf-8"),
      req(rust, "POST", f"/api/v1/accounts/{root}/outcome_imports?import_type=instructure_csv", "outsider", csv_body, "text/csv; charset=utf-8"),
      norm=False)

# 11. outcome_groups#import async=true (job enqueue)
imp_async = json.dumps({"source_outcome_group_id": asub, "async": True})
check("outcome_group import async",
      req(rails, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/import", "teacher", imp_async),
      req(rust, "POST", f"/api/v1/courses/{c1}/outcome_groups/{cr}/import", "teacher", imp_async))

# 12. rubrics create, update, destroy & rubric_associations create
rubric_create_body = json.dumps({
    "rubric": {
        "title": "Parity Rubric",
        "free_form_criterion_comments": "0",
        "criteria": {
            "0": {
                "description": "Quality",
                "long_description": "Overall quality",
                "points": 5,
                "ratings": {
                    "0": {"description": "Full", "points": 5},
                    "1": {"description": "Zero", "points": 0},
                },
            }
        },
    },
    "rubric_association": {
        "association_type": "Course",
        "association_id": c1,
        "purpose": "bookmark",
    },
})
check("rubrics create unauthorized",
      req(rails, "POST", f"/api/v1/courses/{c1}/rubrics", "outsider", rubric_create_body),
      req(rust, "POST", f"/api/v1/courses/{c1}/rubrics", "outsider", rubric_create_body),
      norm=False)
# Run Rails create->update->destroy before Rust so title deduplication sees identical DB state
upd_body = json.dumps({
    "rubric": {
        "title": "Parity Rubric Edited",
        "criteria": {
            "0": {
                "description": "Quality Edited",
                "points": 10,
                "ratings": {
                    "0": {"description": "Full", "points": 10},
                    "1": {"description": "None", "points": 0},
                },
            }
        },
    },
})
ra_create = req(rails, "POST", f"/api/v1/courses/{c1}/rubrics", "teacher", rubric_create_body)
rr_id = json.loads(ra_create[2])["rubric"]["id"] if ra_create[0] == 200 else 0
ra_update = req(rails, "PUT", f"/api/v1/courses/{c1}/rubrics/{rr_id}", "teacher", upd_body)
ra_destroy = req(rails, "DELETE", f"/api/v1/courses/{c1}/rubrics/{rr_id}", "teacher")

ru_create = req(rust, "POST", f"/api/v1/courses/{c1}/rubrics", "teacher", rubric_create_body)
ur_id = json.loads(ru_create[2])["rubric"]["id"] if ru_create[0] == 200 else 0
ru_update = req(rust, "PUT", f"/api/v1/courses/{c1}/rubrics/{ur_id}", "teacher", upd_body)
ru_destroy = req(rust, "DELETE", f"/api/v1/courses/{c1}/rubrics/{ur_id}", "teacher")

check("rubrics create", ra_create, ru_create)
check("rubrics update", ra_update, ru_update)
check("rubrics destroy", ra_destroy, ru_destroy)

# 12b. Web POST /courses/:id/rubrics/ trailing slash + POST _method=put/delete override
def req_web(base, method, path, pid, body=None, content_type="application/json"):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(setup[pid]),
    }
    if body is not None and content_type:
        h["Content-Type"] = content_type
    data = body.encode() if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

upd_override_body = (
    "_method=put"
    "&rubric%5Btitle%5D=Parity+Rubric+Edited"
    "&rubric%5Bcriteria%5D%5B0%5D%5Bdescription%5D=Quality+Edited"
    "&rubric%5Bcriteria%5D%5B0%5D%5Bpoints%5D=10"
    "&rubric%5Bcriteria%5D%5B0%5D%5Bratings%5D%5B0%5D%5Bdescription%5D=Full"
    "&rubric%5Bcriteria%5D%5B0%5D%5Bratings%5D%5B0%5D%5Bpoints%5D=10"
    "&rubric%5Bcriteria%5D%5B0%5D%5Bratings%5D%5B1%5D%5Bdescription%5D=None"
    "&rubric%5Bcriteria%5D%5B0%5D%5Bratings%5D%5B1%5D%5Bpoints%5D=0"
)
del_override_body = "_method=delete"
wa_c = req_web(rails, "POST", f"/courses/{c1}/rubrics/", "teacher_pid", rubric_create_body)
wa_id = json.loads(wa_c[2])["rubric"]["id"] if wa_c[0] == 200 else 0
wa_u = req_web(rails, "POST", f"/courses/{c1}/rubrics/{wa_id}", "teacher_pid", upd_override_body, "application/x-www-form-urlencoded")
wa_d = req_web(rails, "POST", f"/courses/{c1}/rubrics/{wa_id}", "teacher_pid", del_override_body, "application/x-www-form-urlencoded")

wu_c = req_web(rust, "POST", f"/courses/{c1}/rubrics/", "teacher_pid", rubric_create_body)
wu_id = json.loads(wu_c[2])["rubric"]["id"] if wu_c[0] == 200 else 0
wu_u = req_web(rust, "POST", f"/courses/{c1}/rubrics/{wu_id}", "teacher_pid", upd_override_body, "application/x-www-form-urlencoded")
wu_d = req_web(rust, "POST", f"/courses/{c1}/rubrics/{wu_id}", "teacher_pid", del_override_body, "application/x-www-form-urlencoded")

check("rubrics web create trailing slash", wa_c, wu_c)
check("rubrics web POST _method=put", wa_u, wu_u)
check("rubrics web POST _method=delete", wa_d, wu_d)

# 13. rubric_associations create (404 + unauthorized)
ra_404 = json.dumps({"rubric_association": {"rubric_id": 9999999, "association_type": "Assignment", "association_id": s["a1_id"], "purpose": "grading"}})
check("rubric_associations create 404",
      req(rails, "POST", f"/api/v1/courses/{c1}/rubric_associations", "teacher", ra_404),
      req(rust, "POST", f"/api/v1/courses/{c1}/rubric_associations", "teacher", ra_404),
      norm=False)
ra_unauth = json.dumps({"rubric_association": {"rubric_id": s["rubric1_id"], "association_type": "Assignment", "association_id": s["a1_id"], "purpose": "grading"}})
check("rubric_associations create unauthorized",
      req(rails, "POST", f"/api/v1/courses/{c1}/rubric_associations", "outsider", ra_unauth),
      req(rust, "POST", f"/api/v1/courses/{c1}/rubric_associations", "outsider", ra_unauth),
      norm=False)

print(f"{same} same, {diffs} differ (total {same + diffs})")
sys.exit(1 if diffs else 0)
