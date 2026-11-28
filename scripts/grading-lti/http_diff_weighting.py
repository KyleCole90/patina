#!/usr/bin/env python3
"""Gate 1: course update that changes group_weighting_scheme recomputes scores."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


def put(base, tw, form, api=True):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(tw["p"])}
    path = f"/api/v1/courses/{tw['course_id']}" if api else f"/courses/{tw['course_id']}"
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="PUT")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode()
    b = re.sub(r"feeds/calendars/course_[A-Za-z0-9]+", "feeds/calendars/course_F", b)
    return r.status, re.sub(r"\d{4,}", "N", re.sub(r'"(created_at|updated_at|start_at|uuid|[a-z_]*uuid)":"[^"]*"', r'"\1":"T"', b))


def scores(cid):
    return q(f"""select string_agg(x, '|' order by x) from (
      select concat_ws(',', u.name, case when sc.assignment_group_id is not null then 'group:'||ag.name
             when sc.grading_period_id is not null then 'period' else 'course' end,
             sc.course_score, sc.current_score, sc.final_score, sc.unposted_current_score, sc.unposted_final_score,
             sc.override_score, sc.workflow_state,
             (select calculation_details::text from score_metadata m where m.score_id = sc.id)) x
      from scores sc join enrollments e on e.id = sc.enrollment_id join users u on u.id = e.user_id
      left join assignment_groups ag on ag.id = sc.assignment_group_id
      where e.course_id = {cid}) t""")


cases = [("plain", {"course[apply_assignment_group_weights]": "true"}),
         ("gp", {"course[apply_assignment_group_weights]": "true"}),
         ("plain", {"course[group_weighting_scheme]": "equal"}),
         ("gp", {"course[apply_assignment_group_weights]": "false"})]
same = total = 0
for kind, form in cases:
    r, u = s[f"{kind}_r"], s[f"{kind}_u"]
    a, b = put(rails, r, form), put(rust, u, form)
    total += 2
    same += a == b
    if a != b:
        print(f"DIFF {kind} {form} response\n  rails {a[0]} {a[1][:600]}\n  rust  {b[0]} {b[1][:600]}")
    x, y = scores(r["course_id"]), scores(u["course_id"])
    same += x == y
    if x != y:
        print(f"DIFF {kind} {form} scores\n  rails {x[:900]}\n  rust  {y[:900]}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
