#!/usr/bin/env python3
"""Gate 1: POST /courses/:id/gradebook/submissions_upload/:assignment_id (zip upload)."""
import io, json, re, subprocess, sys, urllib.error, urllib.request, uuid, zipfile

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


def zipbytes():
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w") as z:
        z.writestr("student_1_2_3.txt", "hello")
    return b.getvalue()


def post(base, who, with_file=True, name="subs.zip"):
    bnd = uuid.uuid4().hex
    parts = []
    if with_file:
        parts.append(f'--{bnd}\r\nContent-Disposition: form-data; name="submissions_zip"; filename="{name}"\r\nContent-Type: application/zip\r\n\r\n'.encode() + zipbytes() + b"\r\n")
    parts.append(f'--{bnd}\r\nContent-Disposition: form-data; name="authenticity_token"\r\n\r\nx\r\n'.encode())
    body = b"".join(parts) + f"--{bnd}--\r\n".encode()
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Content-Type": f"multipart/form-data; boundary={bnd}",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    req = urllib.request.Request(f"{base}/courses/{s['course_id']}/gradebook/submissions_upload/{s['asg']}", data=body, headers=h, method="POST")
    try:
        r = urllib.request.build_opener(NR).open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location")


def rows(uid):
    att = q(f"select row_to_json(t) from (select context_type, root_account_id, filename, display_name, content_type, file_state, workflow_state, category, namespace, size, md5, (folder_id is not null) f, user_id from attachments where context_type='User' and context_id={uid} order by id) t")
    prog = q(f"select row_to_json(t) from (select context_type, tag, workflow_state, (delayed_job_id is not null) dj from progresses where user_id={uid} order by id) t")
    pid = q(f"select id from progresses where user_id={uid} order by id desc limit 1")
    aid = q(f"select id from attachments where context_type='User' and context_id={uid} order by id desc limit 1")
    dj = q(f"select row_to_json(t) from (select priority, queue, max_attempts, strand, handler from delayed_jobs where id::text = (select delayed_job_id from progresses where id={pid or 0})) t")
    for v, k in ((pid, "PID"), (aid, "AID"), (str(uid), "UID")):
        if v:
            dj = re.sub(rf"\b{v}\b", k, dj)
    return att, prog, dj


same = total = 0
a, b = post(rails, "s"), post(rust, "s")
total += 1; same += a == b
print(("" if a == b else "DIFF ") + f"student {a} {b}")
a, b = post(rails, "r", with_file=False), post(rust, "u", with_file=False)
total += 1; same += a == b
print(("" if a == b else "DIFF ") + f"no file {a} {b}")
a, b = post(rails, "r", name="my subs.zip"), post(rust, "u", name="my subs.zip")
total += 2
same += a == b
if a != b:
    print(f"DIFF upload {a} {b}")
xr, xu = rows(s["r_id"]), rows(s["u_id"])
if xr == xu:
    same += 1
else:
    for i, (p, q2) in enumerate(zip(xr, xu)):
        if p != q2:
            print(f"DIFF rows[{i}]\n  rails {p[:900]}\n  rust  {q2[:900]}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
