#!/usr/bin/env python3
"""Gate 1: POST /courses/:id/gradebook_csv (rows + enqueued generate_csv job)."""
import os, json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{os.environ.get('SLOT','8')}",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


def post(base, who, form):
    js = isinstance(form, dict)
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    req = urllib.request.Request(f"{base}/courses/{s['course_id']}/gradebook_csv", data=(json.dumps(form) if js else urllib.parse.urlencode(form)).encode(), headers={**h, **({"Content-Type": "application/json"} if js else {})}, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def rows(uid):
    att = q(f"select row_to_json(t) from (select context_type, root_account_id, filename, display_name, content_type, file_state, workflow_state, category, namespace, locked, size, md5, position, (folder_id is not null) as has_folder, user_id, could_be_locked, media_entry_id, visibility_level from attachments where context_type='User' and context_id={uid} order by id) t")
    fol = q(f"select string_agg(name||'/'||coalesce(parent_folder_id::text,'-')::text, ',' order by id) from (select f.name, (f.parent_folder_id is not null)::text as parent_folder_id from folders f where context_type='User' and context_id={uid}) x")
    prog = q(f"select row_to_json(t) from (select context_type, tag, completion, workflow_state, message, (delayed_job_id is not null) dj from progresses where user_id={uid} order by id) t")
    gc = q(f"select count(*) from gradebook_csvs where user_id={uid} and attachment_id is not null and progress_id is not null")
    pid = q(f"select id from progresses where user_id={uid} order by id desc limit 1")
    aid = q(f"select id from attachments where context_type='User' and context_id={uid} order by id desc limit 1")
    dj = q(f"select row_to_json(t) from (select priority, queue, max_attempts, strand, singleton, tag, handler from delayed_jobs where id::text = (select delayed_job_id from progresses where id={pid or 0})) t")
    for v, k in ((pid, "PID"), (aid, "AID"), (str(uid), "UID"), (str(s["course_id"]), "CID")):
        if v:
            dj = re.sub(rf"\b{v}\b", k, dj)
    return att, fol, prog, gc, dj


def norm(b, uid):
    try:
        j = json.loads(b)
    except ValueError:
        return b
    if isinstance(j, dict):
        for k in ("attachment_id", "progress_id"):
            if k in j:
                j[k] = "V"
    return j


cases = [
    ("student", "s", []),
    ("plain", None, []),
    ("first_last", None, [("show_student_first_last_name", "true")]),
    # what GradebookExportManager posts
    ("json_ui", None, {"grading_period_id": None, "show_student_first_last_name": False, "current_view": False,
                       "assignment_order": [str(s["asg"])], "student_order": [str(s["s_id"]) if "s_id" in s else "1", "2"]}),
    ("json_view", None, {"grading_period_id": "0", "current_view": True, "student_order": [3, "4"]}),
    ("params", None, [("grading_period_id", "0"), ("student_order", "name"), ("current_view", "x"), ("assignment_order[]", str(s["asg"]))]),
]
same = total = 0
for name, who, form in cases:
    if who == "s":
        a, b = post(rails, "s", form), post(rust, "s", form)
        total += 1
        same += a == b
        print(("" if a == b else "DIFF ") + f"{name}: {a[0]} {b[0]}")
        continue
    ra, ru = post(rails, "r", form), post(rust, "u", form)
    total += 2
    if (ra[0], norm(ra[1], 0)) == (ru[0], norm(ru[1], 0)):
        same += 1
    else:
        print(f"DIFF {name} response\n  rails {ra}\n  rust  {ru}")
    xr, xu = rows(s["r_id"]), rows(s["u_id"])
    if xr == xu:
        same += 1
    else:
        print(f"DIFF {name} rows")
        for i, (p, q2) in enumerate(zip(xr, xu)):
            if p != q2:
                print(f"  [{i}] rails {p[:900]}\n      rust  {q2[:900]}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
