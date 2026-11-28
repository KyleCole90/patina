#!/usr/bin/env python3
"""Gate 1: GET /api/v1/courses/:id/users/:id/progress (CourseProgress with
read_only: false) on paired courses, then the progressions it left."""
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
    for who in ("teacher", "student"):
        total += 1
        U["sa"], U["sb"] = a["student"], b["student"]
        wa, wb = (who, who) if who == "teacher" else ("sa", "sb")
        s1, _, r1 = api_call(rails_url, "GET", f"/api/v1/courses/{a['id']}/users/{a['student']['id']}/progress", wa)
        s2, _, r2 = api_call(rust_url, "GET", f"/api/v1/courses/{b['id']}/users/{b['student']['id']}/progress", wb)
        j1 = r1.replace(f"/courses/{a['id']}", "/courses/<id>"); j2 = r2.replace(f"/courses/{b['id']}", "/courses/<id>")
        try:
            j1, j2 = json.loads(j1), json.loads(j2)
        except ValueError:
            pass
        if isinstance(j1, dict) and isinstance(j2, dict):
            for j in (j1, j2):
                if j.get("next_requirement_url"):
                    j["next_requirement_url"] = "<url>"
        if s1 == s2 and j1 == j2:
            ok += 1; print(f"same {label} who={who} status={s1} {json.dumps(j1)[:120]}")
        else:
            print(f"DIFF {label} who={who} rails={s1} rust={s2}\n  R: {json.dumps(j1)[:300]}\n  X: {json.dumps(j2)[:300]}")
out = subprocess.run(verify_cmd.split() + [",".join(str(x["id"]) for p in P.values() for x in p)], capture_output=True, text=True).stdout
rows = {d["course"]: d["rows"] for d in (json.loads(l) for l in out.splitlines() if l.startswith("{"))}
for label, (a, b) in P.items():
    total += 1
    if rows[a["id"]] == rows[b["id"]]:
        ok += 1; print(f"same progressions {label}: {[(r['mod'], r['wf']) for r in rows[a['id']]]}")
    else:
        print(f"DIFF progressions {label}\n  R: {rows[a['id']]}\n  X: {rows[b['id']]}")
print(f"{ok} same, {total - ok} differ, {total} total")
