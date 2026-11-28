#!/usr/bin/env python3
"""Gate 1: ActionController::BadRequest paths (enrollments role not found,
custom column bulk_update with non-hash column_data)."""
import json, subprocess, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, method, path, body=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Pseudonym": str(s["teacher_p"])}
    if body is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=body, headers=h, method=method))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def reports():
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", "select count(*) from error_reports"], capture_output=True, text=True).stdout.strip()


c = s["course_id"]
cases = [("GET", f"/api/v1/courses/{c}/enrollments?role[]=NoSuchRole", None),
         ("GET", f"/api/v1/courses/{c}/enrollments?role[]=StudentEnrollment&role[]=Nope", None),
         ("PUT", f"/api/v1/courses/{c}/custom_gradebook_column_data", b"column_data[]="),
         ("PUT", f"/api/v1/courses/{c}/custom_gradebook_column_data", b"column_data[]=x&column_data[]=y")]
same = 0
for m, p, body in cases:
    r0 = reports(); a = send(rails, m, p, body); r1 = reports(); b = send(rust, m, p, body); r2 = reports()
    da, db = int(r1) - int(r0), int(r2) - int(r1)
    if (a, da) != (b, db):
        print(f"DIFF {m} {p} {body}\n  rails {a} error_reports+{da}\n  rust  {b} error_reports+{db}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
