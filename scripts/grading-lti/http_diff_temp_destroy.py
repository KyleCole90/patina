#!/usr/bin/env python3
"""Gate 1 for DELETE /api/v1/courses/:id/enrollments/:id on a temporary enrollment."""
import json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, method, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"])}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    req = urllib.request.Request(base + path, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read()


def norm(raw, eid):
    try:
        j = json.loads(raw)
    except ValueError:
        return raw
    if isinstance(j, dict):
        for k in ("updated_at", "created_at", "last_activity_at", "id", "user_id", "sis_import_id"):
            if k in j and j[k] is not None:
                j[k] = "V"
        for k in ("user", "html_url"):
            j.pop(k, None) if k == "user" else None
        if "html_url" in j:
            j["html_url"] = re.sub(r"/users/\d+", "/users/N", j["html_url"])
    return j


c = s["course_id"]
cases = [
    ("outsider", "outsider", "DELETE", "?task=delete"),
    ("anon", None, "DELETE", "?task=delete"),
    ("admin_conclude", "admin", "DELETE", ""),
    ("admin_delete", "admin", "DELETE", "?task=delete"),
]
same = 0
for name, who, m, q in cases:
    a = send(rails, m, f"/api/v1/courses/{c}/enrollments/{s['e_rails']}{q}", who)
    b = send(rust, m, f"/api/v1/courses/{c}/enrollments/{s['e_rust']}{q}", who)
    na, nb = (a[0], norm(a[1], s["e_rails"])), (b[0], norm(b[1], s["e_rust"]))
    if na != nb:
        print(f"DIFF {name}\n  rails {na}\n  rust  {nb}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
