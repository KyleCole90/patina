#!/usr/bin/env python3
"""Gate 1: enrollments API create stores a 40-char CanvasSlug uuid."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


def post(base, tw, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(s["admin_p"])}
    req = urllib.request.Request(f"{base}/api/v1/courses/{tw['course_id']}/enrollments",
                                 data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode()
    b = re.sub(r'"(created_at|updated_at|last_activity_at|start_at|end_at)":"[^"]*"', r'"\1":"T"', b)
    b = re.sub(r'"name":"EN S [ru]"', '"name":"EN S"', b).replace("en_s_r@", "en_s@").replace("en_s_u@", "en_s@")
    for k in ("course_id", "user_id"):
        b = b.replace(str(tw[k]), k.upper())
    return r.status, re.sub(r"\b\d{4,}\b", "N", b)


def uuid_shape(tw):
    return q(f"select string_agg(length(uuid)::text || ':' || (uuid ~ '^[A-Za-z0-9]+$')::text, ',') from enrollments where course_id={tw['course_id']}")


same = total = 0
for name, form in [("student", {"enrollment[type]": "StudentEnrollment", "enrollment[enrollment_state]": "active"})]:
    total += 2
    a, b = post(rails, s["r"], {**form, "enrollment[user_id]": s["r"]["user_id"]}), post(rust, s["u"], {**form, "enrollment[user_id]": s["u"]["user_id"]})
    same += a == b
    if a != b:
        print(f"DIFF {name} response\n  rails {a[0]} {a[1][:700]}\n  rust  {b[0]} {b[1][:700]}")
    x, y = uuid_shape(s["r"]), uuid_shape(s["u"])
    same += x == y
    print(f"{name} uuid shape rails={x} rust={y}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
