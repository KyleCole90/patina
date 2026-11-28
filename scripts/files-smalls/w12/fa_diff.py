#!/usr/bin/env python3
"""Gate 1: api_show view=true / location, preflight estimated_duration_attributes."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def req(base, method, path, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Pseudonym": str(s["teacher_p"])}
    data = None
    if body is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(body).encode()
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_14", "-Atc", q], capture_output=True, text=True).stdout.strip()
def norm(t):
    t = re.sub(r"/0000/\d+/", "/0000/<id>/", t.replace("/./", "/"))
    t = re.sub(r'"(Policy|Signature|key|success_url|uuid|updated_at|created_at|modified_at)":"[^"]*"', r'"\1":"<x>"', t)
    return re.sub(r"verifier=[A-Za-z0-9]+", "verifier=<v>", t)
h, p, ha, pa = s["horizon"], s["plain"], s["ha"], s["pa"]
cases = [
    ("GET", "view in horizon course", f"/api/v1/courses/{h}/files/{ha}?view=true", None),
    ("GET", "view in plain course", f"/api/v1/courses/{p}/files/{pa}?view=true", None),
    ("GET", "location with no association", f"/api/v1/courses/{p}/files/{pa}?include[]=enhanced_preview_url&location=whatever_12", None),
    ("POST", "preflight plain ignores duration", f"/api/v1/courses/{p}/files", {"name": "d.png", "size": "5", "content_type": "image/png", "no_redirect": "true", "estimated_duration_attributes[minutes]": "5"}),
    ("POST", "preflight horizon duration", f"/api/v1/courses/{h}/files", {"name": "d.png", "size": "5", "content_type": "image/png", "no_redirect": "true", "estimated_duration_attributes[minutes]": "5"}),
]
same = 0
for m, label, path, body in cases:
    before = psql("select count(*) from estimated_durations where attachment_id is not null")
    a = req(rails, m, path, body)
    mid = psql("select count(*) from estimated_durations where attachment_id is not null")
    b = req(rust, m, path, body)
    after = psql("select count(*) from estimated_durations where attachment_id is not null")
    durs = (int(mid) - int(before), int(after) - int(mid))
    ok = a[0] == b[0] and norm(a[1]) == norm(b[1]) and durs[0] == durs[1]
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} new durations rails/rust {durs} {a[1][:160]}" + ("" if ok else f"\n  rust {b[0]} {norm(b[1])[:400]}\n  rails {norm(a[1])[:400]}"))
print(f"{same}/{len(cases)} identical")
print("durations:", psql("select attachment_id, duration from estimated_durations where attachment_id is not null order by id desc limit 2"))
