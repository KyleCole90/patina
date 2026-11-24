#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for `lti` write endpoints (POST/PUT/DELETE) + security negative controls.
Runs each write against Rails and Rust separately (using distinct resource keys or fresh DB)
and compares status, headers, and response JSON.
Usage: http_diff_writes.py RAILS_URL RUST_URL SETUP_JSON"""
import json, sys, urllib.error, urllib.parse, urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "cache-control", "pragma", "www-authenticate"]

def req(base, method, path, token=None, raw_auth=None, body=None, content_type="application/json"):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if token:
        h["Authorization"] = "Bearer " + setup["tokens"][token]
    elif raw_auth:
        h["Authorization"] = raw_auth
    if content_type and body is not None:
        h["Content-Type"] = content_type
    data = body.encode() if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

def strip_volatile(obj, keys):
    if isinstance(obj, dict):
        return {k: strip_volatile(v, keys) for k, v in obj.items() if k not in keys}
    if isinstance(obj, list):
        return [strip_volatile(x, keys) for x in obj]
    return obj

s = setup
c = s["course_id"]
root = s["root_id"]
atool = s["account_tool_id"]
asgn = s["assignment_id"]
subm = s["submission_id"]
att = s["attachment_id"]
tp_auth = "Bearer " + s["rails_tp_jwt"]
lim_auth = "Bearer " + s["rails_limited_jwt"]

same = diffs = 0
VOLATILE = {"id", "created_at", "updated_at", "deployment_id", "tool_id", "lti_id"}

def compare(name, a, b, volatile=VOLATILE):
    global same, diffs
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        ja, jb = strip_volatile(ja, volatile), strip_volatile(jb, volatile)
        if ja != jb:
            probs.append(f"json differs:\n      rails: {json.dumps(ja)[:400]}\n      rust : {json.dumps(jb)[:400]}")
    except ValueError:
        if a[2] != b[2]:
            probs.append(f"body differs: rails={a[2][:200]!r} rust={b[2][:200]!r}")
    if probs:
        diffs += 1
        print(f"DIFF {name}\n  " + "\n  ".join(probs))
    else:
        same += 1

# 1. external_tools#create (course) + security negative control (student forbidden)
payload = json.dumps({
    "name": "Diff Created Tool",
    "consumer_key": "k_diff",
    "shared_secret": "s_diff",
    "url": "https://diff.example.com/launch",
    "privacy_level": "public",
    "custom_fields": {"x": "1"},
})
compare("POST course external_tools (student 403)",
        req(rails, "POST", f"/api/v1/courses/{c}/external_tools", "student", body=payload),
        req(rust, "POST", f"/api/v1/courses/{c}/external_tools", "student", body=payload))

ra = req(rails, "POST", f"/api/v1/courses/{c}/external_tools", "teacher", body=payload)
rb = req(rust, "POST", f"/api/v1/courses/{c}/external_tools", "teacher", body=payload)
compare("POST course external_tools (teacher 200)", ra, rb)

# 2. external_tools#update & #destroy on the created tools
if ra[0] == 200 and rb[0] == 200:
    ida = json.loads(ra[2])["id"]
    idb = json.loads(rb[2])["id"]
    upd = json.dumps({"name": "Diff Updated Tool", "privacy_level": "name_only"})
    compare("PUT course external_tools (student 403)",
            req(rails, "PUT", f"/api/v1/courses/{c}/external_tools/{ida}", "student", body=upd),
            req(rust, "PUT", f"/api/v1/courses/{c}/external_tools/{idb}", "student", body=upd))
    compare("PUT course external_tools (teacher 200)",
            req(rails, "PUT", f"/api/v1/courses/{c}/external_tools/{ida}", "teacher", body=upd),
            req(rust, "PUT", f"/api/v1/courses/{c}/external_tools/{idb}", "teacher", body=upd))
    compare("DELETE course external_tools (teacher 200)",
            req(rails, "DELETE", f"/api/v1/courses/{c}/external_tools/{ida}", "teacher"),
            req(rust, "DELETE", f"/api/v1/courses/{c}/external_tools/{idb}", "teacher"))

# 3. external_tools mark/unmark RCE favorite (account)
compare("POST rce_favorites (student 403)",
        req(rails, "POST", f"/api/v1/accounts/{root}/external_tools/rce_favorites/{atool}", "student"),
        req(rust, "POST", f"/api/v1/accounts/{root}/external_tools/rce_favorites/{atool}", "student"))
compare("POST rce_favorites (admin 200)",
        req(rails, "POST", f"/api/v1/accounts/{root}/external_tools/rce_favorites/{atool}", "admin"),
        req(rust, "POST", f"/api/v1/accounts/{root}/external_tools/rce_favorites/{atool}", "admin"))
compare("DELETE rce_favorites (admin 200)",
        req(rails, "DELETE", f"/api/v1/accounts/{root}/external_tools/rce_favorites/{atool}", "admin"),
        req(rust, "DELETE", f"/api/v1/accounts/{root}/external_tools/rce_favorites/{atool}", "admin"))

# 4. originality_reports_api create + update + security refusal
rep_payload = json.dumps({
    "originality_report": {
        "originality_score": 42.0,
        "originality_report_url": "https://tool2.example.com/reports/new",
        "file_id": att,
        "workflow_state": "scored",
    }
})
compare("POST originality_reports (limited token 401)",
        req(rails, "POST", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report", raw_auth=lim_auth, body=rep_payload),
        req(rust, "POST", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report", raw_auth=lim_auth, body=rep_payload))
ora = req(rails, "POST", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report", raw_auth=tp_auth, body=rep_payload)
orb = req(rust, "POST", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report", raw_auth=tp_auth, body=rep_payload)
compare("POST originality_reports (valid token 200)", ora, orb, volatile={"id", "originality_report_file_id"})

if ora[0] == 200 and orb[0] == 200:
    rida = json.loads(ora[2])["id"]
    ridb = json.loads(orb[2])["id"]
    upd_rep = json.dumps({"originality_report": {"originality_score": 55.5}})
    compare("PUT originality_reports (valid token 200)",
            req(rails, "PUT", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report/{rida}", raw_auth=tp_auth, body=upd_rep),
            req(rust, "PUT", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report/{ridb}", raw_auth=tp_auth, body=upd_rep),
            volatile={"id", "originality_report_file_id"})

print(f"\nWRITES TOTAL: {same} same, {diffs} differ")
sys.exit(1 if diffs else 0)
