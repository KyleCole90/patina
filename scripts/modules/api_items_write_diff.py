#!/usr/bin/env python3
"""Parity diff for ContextModuleItemsApiController#create, #update, and POST .../done.
Rails writes to course A, Rust writes to course B.
Usage: api_items_write_diff.py RAILS_URL RUST_URL SETUP_JSON"""

import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))


def send(base, path, pid, body, method="POST"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(pid),
        "Accept": "application/json",
    }
    if isinstance(body, dict):
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    else:
        data = urllib.parse.urlencode(body).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
        return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()


def norm(o, c_id, m1_id, m2_id):
    if isinstance(o, dict):
        out = {}
        for k, v in o.items():
            if k in ("id", "content_id", "module_id", "created_at", "updated_at"):
                out[k] = "<N>"
            else:
                out[k] = norm(v, c_id, m1_id, m2_id)
        return out
    if isinstance(o, list):
        return [norm(x, c_id, m1_id, m2_id) for x in o]
    if isinstance(o, str):
        v = re.sub(r"/courses/" + str(c_id) + r"\b", "/courses/<C>", o)
        v = re.sub(r"/items/\d+", "/items/<I>", v)
        v = re.sub(r"/module_item_redirect/\d+", "/module_item_redirect/<I>", v)
        v = re.sub(r"/(assignments|files|quizzes)/\d+", r"/\1/<A>", v)
        v = re.sub(r"/modules/" + str(m1_id) + r"\b", "/modules/<M1>", v)
        v = re.sub(r"/modules/" + str(m2_id) + r"\b", "/modules/<M2>", v)
        return v
    return o


def run_case(label, method, path_fn, who, body_fn):
    ca, cb = s["a"], s["b"]
    pa = s["teacher_a_pid"] if who == "teacher" else s[f"{who}_pid"]
    pb = s["teacher_b_pid"] if who == "teacher" else s[f"{who}_pid"]
    a = send(rails, path_fn(ca), pa, body_fn(ca), method=method)
    b = send(rust, path_fn(cb), pb, body_fn(cb), method=method)
    try:
        ja = norm(json.loads(a[2]), ca["course"], ca["m1"], ca["m2"])
        jb = norm(json.loads(b[2]), cb["course"], cb["m1"], cb["m2"])
    except ValueError:
        ja, jb = a[2], b[2]
    if a[0] == b[0] and a[1] == b[1] and ja == jb:
        return True
    print(f"DIFF {label}\n  rails {a[0]} {a[1]} {str(ja)[:800]}\n  rust  {b[0]} {b[1]} {str(jb)[:800]}")
    return False


cases = [
    # --- CREATE ---
    ("create_asg", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"title": "Added Asg", "type": "Assignment", "content_id": c["asg3"], "indent": 1}}),
    ("create_unpub_asg", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"type": "Assignment", "content_id": c["asg2"]}}),
    ("create_page_by_url", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"title": "Page 2 Item", "type": "Page", "page_url": c["page2_url"]}}),
    ("create_page_missing_url", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"title": "Bad", "type": "Page"}}),
    ("create_page_invalid_url", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"title": "Bad", "type": "Page", "page_url": "no-such-page"}}),
    ("create_page_deleted_url", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"title": "Del", "type": "Page", "page_url": c["page_del_url"]}}),
    ("create_file", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"type": "File", "content_id": c["att1"]}}),
    ("create_quiz", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {"module_item": {"type": "Quiz", "content_id": c["quiz1"], "position": 2}}),
    ("create_ext_url_pos", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}/items", "teacher",
     lambda c: {"module_item": {"title": "Ext 2", "type": "ExternalUrl", "external_url": "https://example.org/two", "new_tab": True, "position": 1}}),
    ("create_subheader_comp_req", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}/items", "teacher",
     lambda c: {"module_item": {"title": "Sub 2", "type": "SubHeader", "indent": 2}}),
    ("create_with_comp_req", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}/items", "teacher",
     lambda c: {"module_item": {"title": "Asg Req", "type": "Assignment", "content_id": c["asg3"], "completion_requirement": {"type": "min_score", "min_score": 4}}}),
    ("create_bulk_mixed", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}/items", "teacher",
     lambda c: {"module_items": [
         {"type": "Assignment", "content_id": c["asg1"], "indent": 0},
         {"type": "Page", "page_url": "missing_url"},
         {"type": "Page", "page_url": c["page2_url"], "indent": 1},
     ]}),
    ("create_missing_param", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "teacher",
     lambda c: {}),
    ("create_student_refused", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items", "student",
     lambda c: {"module_item": {"title": "Nope", "type": "SubHeader"}}),
    # --- UPDATE ---
    ("update_title_indent", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_asg']}", "teacher",
     lambda c: {"module_item": {"title": "Asg 1 Renamed", "indent": 2}}),
    ("update_page_title", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_page']}", "teacher",
     lambda c: {"module_item": {"title": "Page One Renamed"}}),
    ("update_ext_url", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_url']}", "teacher",
     lambda c: {"module_item": {"external_url": "https://example.org/updated", "new_tab": "true"}}),
    ("update_position", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_sub']}", "teacher",
     lambda c: {"module_item": {"position": 1}}),
    ("update_comp_req_set", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_asg']}", "teacher",
     lambda c: {"module_item": {"completion_requirement": {"type": "min_score", "min_score": 3}}}),
    ("update_comp_req_clear", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_asg']}", "teacher",
     lambda c: {"module_item": {"completion_requirement": ""}}),
    ("update_unpub_sub_header", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_sub']}", "teacher",
     lambda c: {"module_item": {"published": "1"}}),
    ("update_unpub_asg_no_sub", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_asg']}", "teacher",
     lambda c: {"module_item": {"published": "0"}}),
    ("update_pub_asg", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_asg']}", "teacher",
     lambda c: {"module_item": {"published": "1"}}),
    ("update_unpub_asg_with_sub_403", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_asg_sub']}", "teacher",
     lambda c: {"module_item": {"published": "0"}}),
    ("update_move_module", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_page']}", "teacher",
     lambda c: {"module_item": {"module_id": c["m2"], "position": 2}}),
    ("update_invalid_module_id", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_sub']}", "teacher",
     lambda c: {"module_item": {"module_id": 999999}}),
    ("update_student_refused", "PUT", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m1']}/items/{c['t_sub']}", "student",
     lambda c: {"module_item": {"title": "Nope"}}),
    # --- POST .../done (_method override) ---
    ("post_done_put", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}/items/{c['t_page']}/done", "student",
     lambda c: [("_method", "put")]),
    ("post_done_delete", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}/items/{c['t_page']}/done", "student",
     lambda c: [("_method", "delete")]),
    ("post_done_outsider_refused", "POST", lambda c: f"/api/v1/courses/{c['course']}/modules/{c['m2']}/items/{c['t_page']}/done", "outsider",
     lambda c: [("_method", "put")]),
]

same = diffs = 0
for args in cases:
    if run_case(*args):
        same += 1
    else:
        diffs += 1

print(f"api_items_write responses: {same}/{same + diffs} identical")
sys.exit(1 if diffs else 0)
