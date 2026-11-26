#!/usr/bin/env python3
"""HTTP parity diff for route group `modules`: compares Rails vs Rust on
status, headers, ETag/304, body bytes (normal + canvas-string-ids), and writes.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON"""

import json
import sys
import urllib.error
import urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedirect())


def send(base, method, path, who=None, auth_mode="session", extra=None, body=None, content_type=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who:
        if auth_mode == "token":
            h["Authorization"] = "Bearer " + s[f"{who}_tok"]
        else:
            h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_pid"])
    if content_type:
        h["Content-Type"] = content_type
    if extra:
        h.update(extra)
    data = body.encode("utf-8") if isinstance(body, str) else body
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = opener.open(req)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


c = s["course"]
pc = s["public_course"]
mc = s["master_course"]
m1, m2, m3 = s["m1"], s["m2"], s["m3"]

read_cases = []

# 1. content_tag_assignment_data (1,358 reqs) — includes assignment overrides
for who in ["teacher", "student1", "student2", "observer", "outsider", None]:
    read_cases.append(("GET", f"/courses/{c}/modules/items/assignment_info", who, "session"))
read_cases.append(("GET", f"/courses/{pc}/modules/items/assignment_info", None, "session"))

# 2. content_tag_estimated_duration_info (21 reqs)
for who in ["teacher", "student1", "outsider", None]:
    read_cases.append(("GET", f"/courses/{c}/modules/items/estimated_duration_info", who, "session"))

# 3. content_tag_master_course_info (43 reqs)
for who in ["teacher", "student1"]:
    read_cases.append(("GET", f"/courses/{c}/modules/items/master_course_info", who, "session"))
    read_cases.append(("GET", f"/courses/{mc}/modules/items/master_course_info", who, "session"))

# 4. content_tag_prerequisites_needing_finishing (14 reqs)
for who in ["student1", "teacher"]:
    read_cases.append(("GET", f"/courses/{c}/modules/{m1}/prerequisites/content_tag_{s['t_wp2']}", who, "session"))
    read_cases.append(("GET", f"/courses/{c}/modules/{m2}/prerequisites/content_tag_{s['t2_url']}", who, "session"))

# 5. progressions (297 reqs) — student2 triggers fresh progression evaluation write!
for who in ["teacher", "student1", "student2", "observer", "outsider", None]:
    read_cases.append(("GET", f"/courses/{c}/modules/progressions.json", who, "session"))
read_cases.append(("GET", f"/courses/{c}/modules/progressions.json?user_id={s['student1_id']}", "teacher", "session"))
read_cases.append(("GET", f"/courses/{c}/modules/progressions.json?user_id={s['student2_id']}", "teacher", "session"))
read_cases.append(("GET", f"/courses/{pc}/modules/progressions.json", None, "session"))

# 6. item_sequence (778 reqs)
for who in ["teacher", "student1", "observer", "outsider", None]:
    read_cases.append(("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Assignment&asset_id={s['asg1']}", who, "session"))
read_cases.extend([
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=ModuleItem&asset_id={s['t_wp1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Page&asset_id={s['wp1_url']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=File&asset_id={s['att1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Quiz&asset_id={s['quiz1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Discussion&asset_id={s['disc1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Invalid&asset_id=1", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Assignment", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Assignment&asset_id=999999", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_sequence?asset_type=Assignment&asset_id={s['asg1']}", "teacher", "token"),
])

# 7. context_modules_api#index & #show (329 + 32 reqs)
for who in ["teacher", "student1", "observer", "outsider", None]:
    read_cases.append(("GET", f"/api/v1/courses/{c}/modules", who, "session"))
    read_cases.append(("GET", f"/api/v1/courses/{c}/modules/{m1}", who, "session"))
read_cases.extend([
    ("GET", f"/api/v1/courses/{c}/modules?include[]=items", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules?include[]=items&per_page=1&page=1", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules?include[]=items&per_page=1&page=2", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules?search_term=One", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules?include[]=items&search_term=Docs", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules?student_id={s['student1_id']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m3}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m3}", "student1", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/999999", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}?include[]=items", "student1", "session"),
    ("GET", f"/api/v1/courses/{c}/modules", "teacher", "token"),
    ("GET", f"/api/v1/courses/{c}/modules", "student1", "token"),
])

# 8. context_module_items_api#index & #show (71 + 16 reqs)
for who in ["teacher", "student1", "outsider", None]:
    read_cases.append(("GET", f"/api/v1/courses/{c}/modules/{m1}/items", who, "session"))
    read_cases.append(("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_asg1']}", who, "session"))
read_cases.extend([
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items?per_page=3&page=1", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items?per_page=3&page=2", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items?search_term=Docs", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items?only[]=title&only[]=type", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_asg1']}?include[]=content_details", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_asg1']}?include[]=content_details", "student1", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_url1']}?include[]=content_details", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_wp1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_att1']}?include[]=content_details", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_tool1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_sub']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_asg_unpub']}", "student1", "session"),
    ("GET", f"/api/v1/courses/{c}/modules/{m1}/items/999999", "teacher", "session"),
])

# 9. module_assignment_overrides#index (65 reqs)
for who in ["teacher", "student1", None]:
    read_cases.append(("GET", f"/api/v1/courses/{c}/modules/{m2}/assignment_overrides", who, "session"))
read_cases.append(("GET", f"/api/v1/courses/{c}/modules/{m1}/assignment_overrides", "teacher", "session"))
read_cases.append(("GET", f"/api/v1/courses/{c}/modules/999999/assignment_overrides", "teacher", "session"))

# 10. conditional_release/rules#index & #show (24 + 4 reqs)
for who in ["teacher", "student1", "outsider", None]:
    read_cases.append(("GET", f"/api/v1/courses/{c}/mastery_paths/rules", who, "session"))
read_cases.extend([
    ("GET", f"/api/v1/courses/{c}/mastery_paths/rules?include[]=all", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/rules?active=true", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/rules?trigger_assignment_id={s['asg1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/rules/{s['rule1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/rules/{s['rule1']}?include[]=all", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/rules/999999", "teacher", "session"),
])

# 11. redirects (item_redirect, api redirect)
for tid in [s["t_asg1"], s["t_wp1"], s["t_att1"], s["t_disc1"], s["t_quiz1"]]:
    read_cases.append(("GET", f"/courses/{c}/modules/items/{tid}", "teacher", "session"))
read_cases.extend([
    ("GET", f"/api/v1/courses/{c}/module_item_redirect/{s['t_url1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_redirect/{s['t_asg1']}", "teacher", "session"),
    ("GET", f"/api/v1/courses/{c}/module_item_redirect/{s['t3_url']}", "student1", "session"),
])

# 12. Validation / auth error parity on write endpoints (no DB mutation)
error_cases = [
    ("POST", f"/api/v1/courses/{c}/modules", "student1", "session", json.dumps({"module": {"name": "Nope"}}), "application/json"),
    ("POST", f"/api/v1/courses/{c}/modules", "teacher", "session", json.dumps({}), "application/json"),
    ("POST", f"/api/v1/courses/{c}/modules", "teacher", "session", json.dumps({"module": {"name": ""}}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules", "teacher", "session", json.dumps({}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules", "teacher", "session", json.dumps({"event": "bogus"}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules", "teacher", "session", json.dumps({"event": "delete"}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules", "teacher", "session", json.dumps({"event": "delete", "module_ids": [999999]}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules", "student1", "session", json.dumps({"event": "delete", "module_ids": [m1]}), "application/json"),
    ("POST", f"/api/v1/courses/{c}/modules/{m1}/items", "teacher", "session", json.dumps({}), "application/json"),
    ("POST", f"/api/v1/courses/{c}/modules/{m1}/items", "student1", "session", json.dumps({"module_item": {"type": "SubHeader", "title": "x"}}), "application/json"),
    ("POST", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_asg1']}/select_mastery_path", "student1", "session", json.dumps({}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules/{m2}/assignment_overrides", "teacher", "session", json.dumps({"overrides": "not_array"}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules/{m2}/assignment_overrides", "teacher", "session", json.dumps({"overrides": [{}]}), "application/json"),
    ("PUT", f"/api/v1/courses/{c}/modules/{m2}/assignment_overrides", "teacher", "session", json.dumps({"overrides": [{"course_section_id": 1, "student_ids": [1]}]}), "application/json"),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/stats/students_per_range", "teacher", "session", None, None),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/stats/students_per_range", "student1", "session", None, None),
    ("GET", f"/api/v1/courses/{c}/mastery_paths/stats/student_details?trigger_assignment={s['asg1']}", "teacher", "session", None, None),
    # Web write auth & validation parity (no DB mutation)
    ("POST", f"/courses/{c}/modules", "student1", "session", "context_module[name]=Nope", "application/x-www-form-urlencoded"),
    ("POST", f"/courses/{c}/modules/", "student1", "session", "context_module[name]=Nope", "application/x-www-form-urlencoded"),
    ("PUT", f"/courses/{c}/modules/{m1}", "student1", "session", "context_module[name]=Nope", "application/x-www-form-urlencoded"),
    ("POST", f"/courses/{c}/modules/{m1}/items", "student1", "session", "item[type]=SubHeader&item[title]=Nope", "application/x-www-form-urlencoded"),
    ("PUT", f"/courses/{c}/modules/items/{s['t_sub']}", "student1", "session", "content_tag[title]=Nope", "application/x-www-form-urlencoded"),
    ("POST", f"/courses/{c}/modules/items/{s['t_sub']}", "student1", "session", "_method=put&content_tag[title]=Nope", "application/x-www-form-urlencoded"),
    ("POST", f"/courses/{c}/modules/{m1}/reorder", "student1", "session", f"order={s['t_sub']}", "application/x-www-form-urlencoded"),
]

diffs = 0
same = 0


def check_pair(label, a, b, allow_order_path=None):
    global diffs, same
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if a[0] == 200 and ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
    except ValueError:
        ja, jb = a[2], b[2]

    if allow_order_path == "item_sequence" and isinstance(ja, dict) and isinstance(jb, dict):
        # Rails `needed_tags.values.map(&:context_module).uniq` comes from `WHERE id IN (...)` without ORDER BY
        ja_n = {**ja, "modules": sorted(ja.get("modules", []), key=lambda x: x["id"])}
        jb_n = {**jb, "modules": sorted(jb.get("modules", []), key=lambda x: x["id"])}
        if ja_n != jb_n:
            problems.append(f"body differs: rails {a[2][:400]!r}\n      rust  {b[2][:400]!r}")
    elif allow_order_path == "progressions" and isinstance(ja, list) and isinstance(jb, list):
        # Rails `context_module_progressions` has no ORDER BY: compare as sets
        key = lambda x: json.dumps(x, sort_keys=True)
        if sorted(ja, key=key) != sorted(jb, key=key):
            problems.append(f"body differs: rails {a[2][:400]!r}\n      rust  {b[2][:400]!r}")
    elif ja != jb:
        problems.append(f"body differs: rails {a[2][:400]!r}\n      rust  {b[2][:400]!r}")
    elif a[2] != b[2] and allow_order_path not in ("item_sequence", "progressions"):
        problems.append(f"body bytes differ (key order/escaping):\n      rails {a[2][:300]!r}\n      rust  {b[2][:300]!r}")
    if problems:
        diffs += 1
        print(f"DIFF {label}\n  " + "\n  ".join(problems))
    else:
        same += 1


for method, path, who, mode in read_cases:
    norm = "item_sequence" if "module_item_sequence" in path else ("progressions" if "progressions.json" in path else None)
    for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        a = send(rails, method, path, who, mode, extra)
        b = send(rust, method, path, who, mode, extra)
        check_pair(f"{method} {path} who={who} mode={mode} extra={extra}", a, b, allow_order_path=norm)
        if b[0] == 200 and "etag" in b[1]:
            c304 = send(rust, method, path, who, mode, {**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c304[0] != 304:
                diffs += 1
                print(f"DIFF 304 {path} who={who}: got {c304[0]}")

for method, path, who, mode, body, ct in error_cases:
    a = send(rails, method, path, who, mode, body=body, content_type=ct)
    b = send(rust, method, path, who, mode, body=body, content_type=ct)
    check_pair(f"{method} {path} who={who} body={body}", a, b)

# 13. Write parity checks (collapse, collapse_all, create module, delete rule)
write_same = 0
write_diffs = 0


def norm_dynamic(obj):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("id", "position", "created_at", "updated_at", "lock_version", "evaluated_at", "delayed_job_id"):
                out[k] = "<NORM>"
            elif k == "items_url" and isinstance(v, str):
                out[k] = "/api/v1/courses/<C>/modules/<M>/items"
            else:
                out[k] = norm_dynamic(v)
        return out
    if isinstance(obj, list):
        return [norm_dynamic(x) for x in obj]
    return obj


# collapse true then false (on m1 for teacher)
for val in ["true", "false"]:
    a = send(rails, "POST", f"/courses/{c}/modules/{m1}/collapse", "teacher", "session",
             extra={"Accept": "application/json"}, body=f"collapse={val}",
             content_type="application/x-www-form-urlencoded")
    b = send(rust, "POST", f"/courses/{c}/modules/{m1}/collapse", "teacher", "session",
             extra={"Accept": "application/json"}, body=f"collapse={val}",
             content_type="application/x-www-form-urlencoded")
    ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
    if a[0] == b[0] and ja == jb:
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF collapse={val}: rails=({a[0]}, {str(ja)[:300]}) rust=({b[0]}, {str(jb)[:300]})")

# collapse_all_modules
a = send(rails, "POST", f"/courses/{c}/collapse_all_modules", "teacher", "session",
         body="collapse=false", content_type="application/x-www-form-urlencoded")
b = send(rust, "POST", f"/courses/{c}/collapse_all_modules", "teacher", "session",
         body="collapse=false", content_type="application/x-www-form-urlencoded")
if a[0] == b[0] == 204:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF collapse_all: rails={a[0]} rust={b[0]}")

# create module via API
a = send(rails, "POST", f"/api/v1/courses/{c}/modules", "teacher", "session",
         body=json.dumps({"module": {"name": "Created Module"}}), content_type="application/json")
b = send(rust, "POST", f"/api/v1/courses/{c}/modules", "teacher", "session",
         body=json.dumps({"module": {"name": "Created Module"}}), content_type="application/json")
ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
if a[0] == b[0] == 200 and ja == jb:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF create module: rails=({a[0]}, {ja}) rust=({b[0]}, {jb})")

# delete conditional_release rule
a = send(rails, "DELETE", f"/api/v1/courses/{c}/mastery_paths/rules/{s['rule_del_rails']}", "teacher", "session")
b = send(rust, "DELETE", f"/api/v1/courses/{c}/mastery_paths/rules/{s['rule_del_rust']}", "teacher", "session")
if a[0] == b[0] == 200 and a[2] == b[2]:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF delete rule: rails=({a[0]}, {a[2]}) rust=({b[0]}, {b[2]})")

# relock module (teacher 200 + student1 refused)
for who in ["student1", "teacher"]:
    a = send(rails, "PUT", f"/api/v1/courses/{c}/modules/{s['m_relock']}/relock", who, "session")
    b = send(rust, "PUT", f"/api/v1/courses/{c}/modules/{s['m_relock']}/relock", who, "session")
    if a[0] == b[0] and norm_dynamic(json.loads(a[2])) == norm_dynamic(json.loads(b[2])):
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF relock who={who}: rails=({a[0]}, {a[2][:300]}) rust=({b[0]}, {b[2][:300]})")

# destroy module via API & web (plus student1 refused)
a = send(rails, "DELETE", f"/api/v1/courses/{c}/modules/{s['m_del_api_rails']}", "student1", "session")
b = send(rust, "DELETE", f"/api/v1/courses/{c}/modules/{s['m_del_api_rust']}", "student1", "session")
if a[0] == b[0] and a[2] == b[2]:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF destroy mod student1: rails={a[0]} rust={b[0]}")

for label, p_rails, p_rust, extra in [
    ("api_destroy_mod", f"/api/v1/courses/{c}/modules/{s['m_del_api_rails']}", f"/api/v1/courses/{c}/modules/{s['m_del_api_rust']}", None),
    ("web_destroy_mod", f"/courses/{c}/modules/{s['m_del_web_rails']}", f"/courses/{c}/modules/{s['m_del_web_rust']}", {"Accept": "application/json"}),
    ("api_destroy_item", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_del_api_rails']}", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_del_api_rust']}", None),
    ("web_remove_item", f"/courses/{c}/modules/items/{s['t_del_web_rails']}", f"/courses/{c}/modules/items/{s['t_del_web_rust']}", {"Accept": "application/json"}),
]:
    a = send(rails, "DELETE", p_rails, "teacher", "session", extra=extra)
    b = send(rust, "DELETE", p_rust, "teacher", "session", extra=extra)
    ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
    for d in (ja, jb):
        if isinstance(d, dict):
            for k in ("name", "title", "deleted_at", "html_url", "url"):
                if k in d:
                    d[k] = "<NORM>"
            for inner_k in ("context_module", "content_tag"):
                if isinstance(d.get(inner_k), dict):
                    for k in ("name", "title", "deleted_at"):
                        if k in d[inner_k]:
                            d[inner_k][k] = "<NORM>"
    if a[0] == b[0] == 200 and ja == jb:
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF {label}: rails=({a[0]}, {ja}) rust=({b[0]}, {jb})")

# batch_update sync publish + async=true Progress
a = send(rails, "PUT", f"/api/v1/courses/{c}/modules", "teacher", "session",
         body=json.dumps({"event": "publish", "skip_content_tags": True, "module_ids": [s["m_batch_rails"]]}),
         content_type="application/json")
b = send(rust, "PUT", f"/api/v1/courses/{c}/modules", "teacher", "session",
         body=json.dumps({"event": "publish", "skip_content_tags": True, "module_ids": [s["m_batch_rust"]]}),
         content_type="application/json")
if a[0] == b[0] == 200 and json.loads(a[2]).get("progress") is None and json.loads(b[2]).get("progress") is None \
        and json.loads(a[2]).get("completed") == [s["m_batch_rails"]] and json.loads(b[2]).get("completed") == [s["m_batch_rust"]]:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF batch_update sync: rails=({a[0]}, {a[2]}) rust=({b[0]}, {b[2]})")

a = send(rails, "PUT", f"/api/v1/courses/{c}/modules", "teacher", "session",
         body=json.dumps({"event": "unpublish", "async": True, "module_ids": [s["m_batch_rails"]]}),
         content_type="application/json")
b = send(rust, "PUT", f"/api/v1/courses/{c}/modules", "teacher", "session",
         body=json.dumps({"event": "unpublish", "async": True, "module_ids": [s["m_batch_rust"]]}),
         content_type="application/json")
ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
if a[0] == b[0] == 200 and ja == jb:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF batch_update async: rails=({a[0]}, {ja}) rust=({b[0]}, {jb})")

# module_assignment_overrides#bulk_update (returns 204 No Content)
ov_body = json.dumps({"overrides": [{"course_section_id": s["sec1_id"]}, {"student_ids": [s["student2_id"]]}]})
a = send(rails, "PUT", f"/api/v1/courses/{c}/modules/{s['m_ov_rails']}/assignment_overrides", "teacher", "session",
         body=ov_body, content_type="application/json")
b = send(rust, "PUT", f"/api/v1/courses/{c}/modules/{s['m_ov_rust']}/assignment_overrides", "teacher", "session",
         body=ov_body, content_type="application/json")
if a[0] == b[0] == 204 and a[2] == b[2]:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF overrides bulk_update: rails=({a[0]}, {a[2]!r}) rust=({b[0]}, {b[2]!r})")

# Wave 7: the new-module form's JSON body (blank/default extras), slash path
form_body = json.dumps({"context_module": {"unlock_at": None, "prerequisites": "", "completion_requirements": {},
                        "requirement_count": "", "require_sequential_progress": False,
                        "publish_final_grade": False, "name": "FormCreated"}})
a = send(rails, "POST", f"/courses/{c}/modules/", "teacher", "session", extra={"Accept": "application/json"},
         body=form_body, content_type="application/json")
b = send(rust, "POST", f"/courses/{c}/modules/", "teacher", "session", extra={"Accept": "application/json"},
         body=form_body, content_type="application/json")
ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
if a[0] == b[0] == 200 and ja == jb:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF web_create_form_json: rails=({a[0]}, {str(ja)[:300]}) rust=({b[0]}, {str(jb)[:300]})")

# Wave 5 web writes parity: create_module, trailing-slash create, update_module, _method=put/delete, add_item, update_item, reorder_items
for label, path in [("web_create_mod", f"/courses/{c}/modules"), ("web_create_mod_slash", f"/courses/{c}/modules/")]:
    a = send(rails, "POST", path, "teacher", "session", extra={"Accept": "application/json"},
             body="context_module[name]=WebCreated", content_type="application/x-www-form-urlencoded")
    b = send(rust, "POST", path, "teacher", "session", extra={"Accept": "application/json"},
             body="context_module[name]=WebCreated", content_type="application/x-www-form-urlencoded")
    ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
    if a[0] == b[0] == 200 and ja == jb:
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF {label}: rails=({a[0]}, {str(ja)[:300]}) rust=({b[0]}, {str(jb)[:300]})")

for label, method, body in [
    ("web_update_mod", "PUT", "context_module[name]=RenamedMod"),
    ("web_update_mod_override", "POST", "_method=put&context_module[name]=RenamedMod2"),
]:
    a = send(rails, method, f"/courses/{c}/modules/{s['m_upd_web_rails']}", "teacher", "session",
             extra={"Accept": "application/json"}, body=body, content_type="application/x-www-form-urlencoded")
    b = send(rust, method, f"/courses/{c}/modules/{s['m_upd_web_rust']}", "teacher", "session",
             extra={"Accept": "application/json"}, body=body, content_type="application/x-www-form-urlencoded")
    ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
    if a[0] == b[0] == 200 and ja == jb:
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF {label}: rails=({a[0]}, {str(ja)[:300]}) rust=({b[0]}, {str(jb)[:300]})")

# POST /modules/:id _method=delete
a = send(rails, "POST", f"/courses/{c}/modules/{s['m_del_ov_rails']}", "teacher", "session",
         extra={"Accept": "application/json"}, body="_method=delete", content_type="application/x-www-form-urlencoded")
b = send(rust, "POST", f"/courses/{c}/modules/{s['m_del_ov_rust']}", "teacher", "session",
         extra={"Accept": "application/json"}, body="_method=delete", content_type="application/x-www-form-urlencoded")
ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
for d in (ja, jb):
    if isinstance(d.get("context_module"), dict):
        d["context_module"]["name"] = "<NORM>"
        d["context_module"]["deleted_at"] = "<NORM>"
if a[0] == b[0] == 200 and ja == jb:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF web_del_mod_override: rails=({a[0]}, {ja}) rust=({b[0]}, {jb})")

# web add_item (SubHeader & ExternalUrl)
for label, body in [
    ("web_add_subheader", "item[type]=SubHeader&item[title]=NewHeader&item[indent]=1"),
    ("web_add_exturl", "item[type]=ExternalUrl&item[title]=Ext&item[url]=https://example.org/new&item[new_tab]=true"),
]:
    a = send(rails, "POST", f"/courses/{c}/modules/{m1}/items", "teacher", "session",
             extra={"Accept": "application/json"}, body=body, content_type="application/x-www-form-urlencoded")
    b = send(rust, "POST", f"/courses/{c}/modules/{m1}/items", "teacher", "session",
             extra={"Accept": "application/json"}, body=body, content_type="application/x-www-form-urlencoded")
    ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
    for d in (ja, jb):
        if isinstance(d.get("content_tag"), dict):
            d["content_tag"]["publishable_id"] = "<NORM>"
    if a[0] == b[0] == 200 and ja == jb:
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF {label}: rails=({a[0]}, {str(ja)[:350]}) rust=({b[0]}, {str(jb)[:350]})")

# web update_item (PUT and POST _method=put) + POST _method=delete
for label, method, body in [
    ("web_update_item_put", "PUT", "content_tag[title]=UpdatedLink&content_tag[indent]=2&content_tag[new_tab]=true"),
    ("web_update_item_override", "POST", "_method=put&content_tag[title]=UpdatedLink2&content_tag[indent]=1"),
]:
    a = send(rails, method, f"/courses/{c}/modules/items/{s['t_upd_web_rails']}", "teacher", "session",
             extra={"Accept": "application/json"}, body=body, content_type="application/x-www-form-urlencoded")
    b = send(rust, method, f"/courses/{c}/modules/items/{s['t_upd_web_rust']}", "teacher", "session",
             extra={"Accept": "application/json"}, body=body, content_type="application/x-www-form-urlencoded")
    ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
    for d in (ja, jb):
        if isinstance(d.get("content_tag"), dict):
            d["content_tag"]["url"] = "<NORM>"
    if a[0] == b[0] == 200 and ja == jb:
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF {label}: rails=({a[0]}, {str(ja)[:350]}) rust=({b[0]}, {str(jb)[:350]})")

a = send(rails, "POST", f"/courses/{c}/modules/items/{s['t_del_ov_rails']}", "teacher", "session",
         extra={"Accept": "application/json"}, body="_method=delete", content_type="application/x-www-form-urlencoded")
b = send(rust, "POST", f"/courses/{c}/modules/items/{s['t_del_ov_rust']}", "teacher", "session",
         extra={"Accept": "application/json"}, body="_method=delete", content_type="application/x-www-form-urlencoded")
ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
for d in (ja, jb):
    if isinstance(d.get("content_tag"), dict):
        d["content_tag"]["title"] = "<NORM>"
if a[0] == b[0] == 200 and ja == jb:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF web_del_item_override: rails=({a[0]}, {ja}) rust=({b[0]}, {jb})")

# web reorder_items
a = send(rails, "POST", f"/courses/{c}/modules/{s['m_reord_rails']}/reorder", "teacher", "session",
         extra={"Accept": "application/json"}, body=f"order={s['t_reord_r2']},{s['t_reord_r1']}",
         content_type="application/x-www-form-urlencoded")
b = send(rust, "POST", f"/courses/{c}/modules/{s['m_reord_rust']}/reorder", "teacher", "session",
         extra={"Accept": "application/json"}, body=f"order={s['t_reord_u2']},{s['t_reord_u1']}",
         content_type="application/x-www-form-urlencoded")
# positions are normalized below; compare (position, title minus R/U prefix) first
def _order(raw):
    tags = json.loads(raw).get("context_module", {}).get("content_tags", [])
    return [(t["content_tag"]["position"], t["content_tag"]["title"][1:]) for t in tags]
if _order(a[2]) != _order(b[2]):
    write_diffs += 1
    print(f"WRITE DIFF web_reorder_items order: rails={_order(a[2])} rust={_order(b[2])}")
ja, jb = norm_dynamic(json.loads(a[2])), norm_dynamic(json.loads(b[2]))
for d in (ja, jb):
    if isinstance(d.get("context_module"), dict):
        d["context_module"]["name"] = "<NORM>"
        for tag in d["context_module"].get("content_tags", []):
            inner = tag.get("content_tag") if isinstance(tag, dict) else None
            if isinstance(inner, dict):
                inner["context_module_id"] = "<NORM>"
                inner["title"] = "<NORM>"
if a[0] == b[0] == 200 and ja == jb:
    write_same += 1
else:
    write_diffs += 1
    print(f"WRITE DIFF web_reorder_items: rails=({a[0]}, {str(ja)[:350]}) rust=({b[0]}, {str(jb)[:350]})")
    ra, ru = ja.get("context_module", {}), jb.get("context_module", {})
    for k in sorted(set(ra) | set(ru)):
        if ra.get(k) != ru.get(k):
            x, y = ra.get(k), ru.get(k)
            if k == "content_tags" and isinstance(x, list) and isinstance(y, list):
                for i, (p, q) in enumerate(zip(x, y)):
                    p, q = p.get("content_tag", p), q.get("content_tag", q)
                    for kk in sorted(set(p) | set(q)):
                        if p.get(kk) != q.get(kk):
                            print(f"  tag[{i}].{kk}: rails={p.get(kk)!r} rust={q.get(kk)!r}")
                print(f"  tag counts rails={len(x)} rust={len(y)}")
            else:
                print(f"  key {k}: rails={str(x)[:600]} rust={str(y)[:600]}")

# HTML index + items_html + bulk_items_html status & auth parity
for path in [f"/courses/{c}/modules", f"/courses/{c}/modules/", f"/courses/{c}/modules/{m1}/items_html", f"/courses/{c}/modules/bulk_items_html?module_ids[]={m1}"]:
    for who in ["teacher", "student1", "outsider", None]:
        a = send(rails, "GET", path, who, "session", extra={"Accept": "text/html"})
        b = send(rust, "GET", path, who, "session", extra={"Accept": "text/html"})
        if a[0] == b[0] and (a[1].get("location") == b[1].get("location")):
            write_same += 1
        else:
            write_diffs += 1
            print(f"HTML DIFF GET {path} who={who}: rails=({a[0]}, loc={a[1].get('location')}) rust=({b[0]}, loc={b[1].get('location')})")


# wave 8: web update_module with the tray's JSON body (prereqs, requirements, counts)
def tray_body(side, extra):
    t = lambda k: s[f"t_tray_{k}_{side}"]
    body = {"context_module": {
        "unlock_at": None,
        "prerequisites": f"module_{s['m1']},module_{s['m3']},module_{s['m_del_ov_rails']},module_999999",
        "completion_requirements": {
            str(t("asg")): {"type": "min_score", "min_score": "7.5", "min_percentage": ""},
            str(t("page")): {"type": "must_view", "min_score": "", "min_percentage": ""},
            str(t("sub")): {"type": "must_submit", "min_score": "", "min_percentage": ""},
            "999999": {"type": "must_view"},
        },
        "requirement_count": "",
        "require_sequential_progress": True,
        "publish_final_grade": False,
    }}
    body["context_module"].update(extra)
    return json.dumps(body)

def swap_ids(text, side):
    return text.replace(f"Upd Tray {side}", "Upd Tray").replace(f"Hdr {side}", "Hdr")

for label, extra in [
    ("tray_full", {}),
    ("tray_again_same", {}),
    ("tray_one_named", {"requirement_count": "1", "name": "Tray Renamed", "publish_final_grade": True,
                        "completion_requirements": {}}),
    ("tray_unlock", {"unlock_at": "2031-02-03T04:05:06.000Z"}),
    ("tray_unlock_offset", {"unlock_at": "2031-02-03T04:05:06-07:00"}),
    ("tray_clear", {"prerequisites": "", "completion_requirements": {}, "require_sequential_progress": False}),
]:
    a = send(rails, "PUT", f"/courses/{c}/modules/{s['m_tray_rails']}", "teacher", "session",
             extra={"Accept": "application/json"}, body=tray_body("rails", extra), content_type="application/json")
    b = send(rust, "PUT", f"/courses/{c}/modules/{s['m_tray_rust']}", "teacher", "session",
             extra={"Accept": "application/json"}, body=tray_body("rust", extra), content_type="application/json")
    ja = norm_dynamic(json.loads(swap_ids(a[2].decode() if isinstance(a[2], bytes) else a[2], "rails")))
    jb = norm_dynamic(json.loads(swap_ids(b[2].decode() if isinstance(b[2], bytes) else b[2], "rust")))
    for d in (ja, jb):
        for t in (d.get("context_module") or {}).get("content_tags", []):
            t.get("content_tag", {}).pop("position", None)
            t.get("content_tag", {}).pop("context_module_id", None)
    if a[0] == b[0] == 200 and ja == jb:
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF {label}: rails=({a[0]}, {ja}) rust=({b[0]}, {jb})")

# refused: a student cannot update a module (JSON and HTML)
for acc in ("application/json", "text/html"):
    a = send(rails, "PUT", f"/courses/{c}/modules/{s['m_tray_rails']}", "student1", "session",
             extra={"Accept": acc}, body=tray_body("rails", {}), content_type="application/json")
    b = send(rust, "PUT", f"/courses/{c}/modules/{s['m_tray_rails']}", "student1", "session",
             extra={"Accept": acc}, body=tray_body("rails", {}), content_type="application/json")
    if a[0] == b[0] and a[0] in (401, 403, 302):
        write_same += 1
    else:
        write_diffs += 1
        print(f"WRITE DIFF tray_student {acc}: rails={a[0]} rust={b[0]}")

print(f"reads: {same} same, {diffs} differ | writes: {write_same} same, {write_diffs} differ")
sys.exit(1 if (diffs or write_diffs) else 0)
