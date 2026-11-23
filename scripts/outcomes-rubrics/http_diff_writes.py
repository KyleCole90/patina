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
            elif k == "id" and isinstance(v, (int, str)) and str(v).isdigit():
                out[k] = id_map.setdefault((parent_key, str(v)), f"<{parent_key or 'ID'}{len(id_map)+1}>")
            elif isinstance(v, str) and any(p in v for p in ("/outcome_groups/", "/outcomes/", "/live_assessments/")):
                s = re.sub(r'/outcome_groups/\d+', '/outcome_groups/<ID>', v)
                s = re.sub(r'/outcomes/\d+', '/outcomes/<ID>', s)
                s = re.sub(r'/live_assessments/\d+', '/live_assessments/<ID>', s)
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

print(f"{same} same, {diffs} differ (total {same + diffs})")
sys.exit(1 if diffs else 0)
