#!/usr/bin/env python3
"""Gate 1 parity for Target 7: create complex, reorder, item_redirect, mark_done/not_done/read, tool url, add_item."""
import json, sys, urllib.error, urllib.parse, urllib.request

url, s, label = sys.argv[1], json.load(open(sys.argv[2])), sys.argv[3]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None
opener = urllib.request.build_opener(NoRedirect())

def send(method, path, body, pid, ct="application/json"):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "Accept": "application/json", "X-Canvas-Test-Pseudonym": str(pid)}
    data = None
    if body is not None:
        h["Content-Type"] = ct
        data = body.encode() if isinstance(body, str) else json.dumps(body).encode()
    req = urllib.request.Request(url + path, data=data, headers=h, method=method)
    try:
        r = opener.open(req)
        return r.status, r.headers.get("Location"), r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.read().decode()

def jparse(raw):
    try:
        return json.loads(raw)
    except Exception:
        return raw

def scrub(v):
    if isinstance(v, dict):
        return {k: scrub(val) for k, val in v.items() if k not in ("created_at", "updated_at", "id", "context_module_id", "content_id", "html_url", "url")}
    if isinstance(v, list):
        return [scrub(x) for x in v]
    return v

c, m1, m2 = s["course"], s["m1"], s["m2"]
out = {}
# 1. context_modules#create complex params (unlock_at, publish_final_grade, prerequisites) + refused student
out["create_student_refused"] = send("POST", f"/courses/{c}/modules", {"context_module": {"name": "Nope"}}, s["student1_pid"])[0]
st, _, body = send("POST", f"/courses/{c}/modules", {
    "context_module": {
        "name": "Complex Mod",
        "unlock_at": "2027-01-15T12:00:00Z",
        "publish_final_grade": "1",
        "requirement_count": "1",
        "prerequisites": f"module_{m1}"
    }
}, s["teacher_pid"])
out["create_complex"] = (st, scrub(jparse(body)))

# 2. item_redirect (student with no progression yet!) + outsider refused
st, loc, _ = send("GET", f"/courses/{c}/modules/items/{s['t1']}", None, s["student1_pid"])
out["item_redirect_stu"] = (st, loc.replace(url, "") if loc else None)
out["item_redirect_out"] = send("GET", f"/courses/{c}/modules/items/{s['t1']}", None, s["outsider_pid"])[0]

# 3. mark_item_read (locked m2 item -> 403, unlocked m1 item -> 200 OK)
out["mark_read_locked"] = (lambda r: (r[0], jparse(r[2])))(send("POST", f"/api/v1/courses/{c}/modules/{m2}/items/{s['t3']}/mark_read", {}, s["student1_pid"]))
out["mark_read_ok"] = (lambda r: (r[0], jparse(r[2])))(send("POST", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t2']}/mark_read", {}, s["student1_pid"]))

# 4. mark_as_done & mark_as_not_done + refused outsider
out["mark_done_out"] = send("PUT", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t1']}/done", {}, s["outsider_pid"])[0]
out["mark_done_ok"] = (lambda r: (r[0], jparse(r[2])))(send("PUT", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t1']}/done", {}, s["student1_pid"]))
out["mark_not_done_ok"] = (lambda r: (r[0], jparse(r[2])))(send("DELETE", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t1']}/done", {}, s["student1_pid"]))

# 5. module_items_api: create external_url missing + update external_tool same-host url
st, _, body = send("POST", f"/api/v1/courses/{c}/modules/{m1}/items", {"module_item": {"type": "ExternalUrl", "title": "No URL"}}, s["teacher_pid"])
out["api_ext_url_missing"] = (st, scrub(jparse(body)))
st, _, body = send("PUT", f"/api/v1/courses/{c}/modules/{m1}/items/{s['t_tool']}", {"module_item": {"external_url": "https://tool.example.com/launch?b=2"}}, s["teacher_pid"])
j = jparse(body)
out["api_tool_url_update"] = (st, j.get("external_url") if isinstance(j, dict) else j)

# 6. add_item url normalization + module_links_default_new_tab
st, _, body = send("POST", f"/courses/{c}/modules/{m1}/items", urllib.parse.urlencode({
    "item[type]": "external_url", "item[title]": "Bare URL", "item[url]": "example.org/test", "item[new_tab]": "1"
}), s["teacher_pid"], ct="application/x-www-form-urlencoded")
j = jparse(body)
out["add_item_norm_tab"] = (st, j.get("url") if isinstance(j, dict) else j, j.get("new_tab") if isinstance(j, dict) else None)

# 7. context_modules#reorder (swap m2 before m1 -> m2's prereq on m1 gets dropped!) + refused student
out["reorder_student_refused"] = send("POST", f"/courses/{c}/modules/reorder", {"order": f"{m2},{m1}"}, s["student1_pid"])[0]
st, _, body = send("POST", f"/courses/{c}/modules/reorder", {"order": f"{m2},{m1}"}, s["teacher_pid"])
j = jparse(body)
out["reorder_ok"] = (st, [(x.get("name"), x.get("position"), x.get("prerequisites")) for x in j] if isinstance(j, list) else j)

open(f"/tmp/w11-m/t7_{label}.json", "w").write(json.dumps(out, indent=2, sort_keys=True))
print(f"t7_{label} done:", {k: (v[0] if isinstance(v, (list, tuple)) else v) for k, v in out.items()})
