#!/usr/bin/env python3
"""Gate 1: rce_linked_file_instfs_ids, Rails vs Rust."""
import json, sys, urllib.error, urllib.parse, urllib.request

rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))


def post(base, who, pairs):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    req = urllib.request.Request(base + "/api/v1/rce_linked_file_instfs_ids",
                                 data=urllib.parse.urlencode(pairs).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req, timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), r.read().decode()


c, o, t = s["course"], s["other"], s["teacher"]
urls = lambda *u: [("file_urls[]", x) for x in u]
cases = [
    ("admin course files", "admin", [("user_uuid", s["teacher_uuid"])] + urls(
        f"/courses/{c}/files/{s['doc']}?wrap=1", f"/courses/{c}/files/{s['image']}/preview",
        f"/media_attachments_iframe/{s['media']}?type=video&amp;embedded=true",
        f"/media_attachments_iframe/{s['diff']}?type=video&amp;embedded=true",
        f"/courses/{c}/files/{s['hidden']}")),
    ("admin user files", "admin", [("user_uuid", s["teacher_uuid"])] + urls(
        f"/users/{t}/files/{s['user_doc']}/preview", f"/files/{s['user_doc']}/download?download_frd=1",
        f"http://example.canvas.edu/files/{s['user_doc']}")),
    ("display name", "admin", [("user_uuid", s["teacher_uuid"]), ("include_display_name", "true")] + urls(
        f"/files/{s['doc']}", f"/courses/{o}/files/{s['doc']}")),
    ("deleted -> 422", "admin", [("user_uuid", s["teacher_uuid"])] + urls(f"/courses/{c}/files/{s['gone']}")),
    ("replaced follows", "admin", [("user_uuid", s["teacher_uuid"])] + urls(f"/courses/{c}/files/{s['old_doc']}?wrap=1")),
    ("bad urls", "admin", [("user_uuid", s["teacher_uuid"])] + urls(
        "/courseles?wrap=1", "https://really-bad-url@", f"/media_attachments_iframe/{s['media']}")),
    ("too many", "admin", [("user_uuid", s["teacher_uuid"])] + urls(*[f"/courses/{c}/files/{i}" for i in range(101)])),
    ("no urls -> 400", "admin", [("user_uuid", s["teacher_uuid"])]),
    ("teacher self", "teacher", [("user_uuid", s["teacher_uuid"])] + urls(f"/courses/{c}/files/{s['doc']}")),
    ("student for teacher refused", "student", [("user_uuid", s["teacher_uuid"])] + urls(f"/courses/{c}/files/{s['doc']}")),
    ("student self no manage", "student", [("user_uuid", s["student_uuid"])] + urls(f"/courses/{c}/files/{s['doc']}")),
    ("unknown uuid", "admin", [("user_uuid", "nope")] + urls(f"/courses/{c}/files/{s['doc']}")),
    ("anonymous", None, [("user_uuid", s["teacher_uuid"])] + urls(f"/courses/{c}/files/{s['doc']}")),
]
same = 0
for label, who, pairs in cases:
    a, b = post(rails, who, pairs), post(rust, who, pairs)
    ok = a[0] == b[0] and a[1] == b[1] and (json.loads(a[2]) if a[2].strip() else a[2]) == (json.loads(b[2]) if b[2].strip() else b[2])
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[2][:160]}" + ("" if ok else f"\n   rust {b[0]} {b[1]} {b[2][:300]}\n   rails ct {a[1]}"))
print(f"{same}/{len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
