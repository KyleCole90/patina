#!/usr/bin/env python3
"""Gate 1: POST /api/v1/courses/:id/restore/:version on paired courses:
status and course JSON, then the body, settings and versions."""
import subprocess
import http.cookiejar, json, sys, urllib.error, urllib.parse, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
verify_cmd = sys.argv[4]
U = setup["users"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None

def api_call(base, method, path, who, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.build_opener(NoRedirect).open(req, timeout=30)
        return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.read().decode("utf-8", "replace")

def norm(obj, cid=None):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("id", "uuid", "created_at", "updated_at", "self_enrollment_code"):
                out[k] = f"<{k}>"
            elif k == "calendar" and isinstance(v, dict) and "ics" in v:
                out[k] = {"ics": "<ics>"}
            elif k == "sis_course_id" and isinstance(v, str) and v.startswith("NEW-"):
                out[k] = "<sis>"
            else:
                out[k] = norm(v, cid)
        return out
    if isinstance(obj, list):
        return [norm(x, cid) for x in obj]
    if isinstance(obj, str) and cid is not None:
        return obj.replace(f"/courses/{cid}", "/courses/<id>")
    return obj

P = setup["pairs"]
ok = total = 0
for label, who, ver in [("restore", "teacher", 1), ("same", "teacher", 1), ("restore", "student", 1), ("same", "teacher", 9)]:
    total += 1
    a, b = P[label]
    s1, _, r1 = api_call(rails_url, "POST", f"/api/v1/courses/{a}/restore/{ver}", who, {})
    s2, _, r2 = api_call(rust_url, "POST", f"/api/v1/courses/{b}/restore/{ver}", who, {})
    try:
        j1, j2 = norm(json.loads(r1), a), norm(json.loads(r2), b)
        for j in (j1, j2):
            if isinstance(j, dict):
                j.pop("calendar", None)
    except ValueError:
        j1, j2 = r1, r2
    if s1 == s2 and j1 == j2:
        ok += 1; print(f"same {label} who={who} v{ver} status={s1}")
    else:
        print(f"DIFF {label} who={who} v{ver} rails={s1} rust={s2}\n  R: {json.dumps(j1)[:300]}\n  X: {json.dumps(j2)[:300]}")
out = subprocess.run(verify_cmd.split() + [",".join(str(i) for p in P.values() for i in p)], capture_output=True, text=True).stdout
rows = {d["course"]: d for d in (json.loads(l) for l in out.splitlines() if l.startswith("{"))}
import difflib
for label, (a, b) in P.items():
    total += 1
    ra, rb = dict(rows[a]), dict(rows[b]); ra.pop("course"); rb.pop("course")
    if ra == rb:
        ok += 1; print(f"same rows {label}: body={ra['body']!r} versions={[v[0] for v in ra['versions']]}")
    else:
        print(f"DIFF rows {label} body R={ra['body']!r} X={rb['body']!r} settings_eq={ra['settings']==rb['settings']}")
        for va, vb in zip(ra["versions"], rb["versions"]):
            if va != vb: print("\n".join(list(difflib.unified_diff(va[1].splitlines(), vb[1].splitlines(), lineterm="", n=0))[2:20]))
        if len(ra["versions"]) != len(rb["versions"]): print(f"  version count R={len(ra['versions'])} X={len(rb['versions'])}")
print(f"{ok} same, {total - ok} differ, {total} total")
