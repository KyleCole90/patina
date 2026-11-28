#!/usr/bin/env python3
"""Gate 1: DELETE /api/v1/courses/:id?event=conclude with enrollments, on
paired courses, then the enrollment and enrollment_state rows."""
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

P = setup["pairs"]
ok = total = 0
for label, (a, b) in P.items():
    total += 1
    s1, _, r1 = api_call(rails_url, "DELETE", f"/api/v1/courses/{a}?event=conclude", "admin")
    s2, _, r2 = api_call(rust_url, "DELETE", f"/api/v1/courses/{b}?event=conclude", "admin")
    if (s1, r1) == (s2, r2):
        ok += 1; print(f"same {label} status={s1} {r1}")
    else:
        print(f"DIFF {label} rails={s1} {r1} rust={s2} {r2}")
out = subprocess.run(verify_cmd.split() + [",".join(str(i) for p in P.values() for i in p), setup["t0"]], capture_output=True, text=True).stdout
rows = {d["course"]: d for d in (json.loads(l) for l in out.splitlines() if l.startswith("{"))}
for label, (a, b) in P.items():
    total += 1
    ra, rb = dict(rows[a]), dict(rows[b]); ra.pop("course"); rb.pop("course")
    if ra == rb:
        ok += 1; print(f"same rows {label}: {[(r['wf'], r['state'], r['lock'], r['restricted']) for r in ra['rows']]}")
    else:
        print(f"DIFF rows {label}")
        for x, y in zip(ra["rows"], rb["rows"]):
            if x != y: print(f"  R: {x}\n  X: {y}")
print(f"{ok} same, {total - ok} differ, {total} total")
