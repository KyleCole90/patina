#!/usr/bin/env python3
"""Gate 1 for context#roster_user with profiles on (`context/new_roster_user`),
with avatars off and on: a teacher viewing a student (bio and title), a
concluded student, the TA and an observer; the TA viewing the teacher; a
classmate viewing the student (report link), and the same on profile#show
(served with avatars off). A viewer's own page stays on Rails and isn't
compared: Rails creates the profile-pics folder on the first visit. Same
DB for both servers; diffs status, headers, page DOM and ENV.
Usage: http_diff.py SLOT"""
import os, sys
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import setup, compare
pagediff.TEST_HOST = "localhost:3000"
HERE = os.path.dirname(os.path.abspath(__file__))

ok = total = 0
for mode in ("plain", "avatars"):
    s = setup(f"{HERE}/setup.rb", mode)
    for name, who, target, served in [("teacher student", "teacher", "student_id", True), ("teacher concluded", "teacher", "classmate_id", True),
                                      ("teacher ta", "teacher", "ta_id", True), ("teacher observer", "teacher", "observer_id", True),
                                      ("ta teacher", "ta", "teacher_id", True), ("peer student", "peer", "student_id", True)]:
        total += 1
        ok += compare(f"{mode} {name}", f"/courses/{s['course']}/users/{s[target]}", s[who], served)
    # profile#show for another user shares the form (report link for a peer)
    total += 1
    ok += compare(f"{mode} profile#show peer", f"/about/{s['student_id']}", s["peer"], mode == "plain")
    if mode == "avatars":
        # a peer who reported the picture: `session["reported_<id>"]`, made on Rails
        import re, urllib.parse, urllib.request
        h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(s["peer"])}
        r0 = pagediff.opener.open(urllib.request.Request(f"{pagediff.RAILS}/courses/{s['course']}/users/{s['student_id']}", headers=h), timeout=60)
        cookies = {c.split(";")[0].split("=", 1)[0]: c.split(";")[0] for c in r0.headers.get_all("Set-Cookie") or []}
        tok = re.search(r'"AUTHENTICITY_TOKEN":"([^"]+)"', r0.read().decode())
        h.update({"Cookie": "; ".join(cookies.values()), "Accept": "application/json"})
        data = urllib.parse.urlencode({"authenticity_token": tok.group(1)} if tok else {}).encode()
        r = pagediff.opener.open(urllib.request.Request(f"{pagediff.RAILS}/images/users/{s['student_id']}/report", data=data, headers=h, method="POST"), timeout=60)
        for c in r.headers.get_all("Set-Cookie") or []:
            cookies[c.split(";")[0].split("=", 1)[0]] = c.split(";")[0]
        cookie = "; ".join(cookies.values())
        orig = pagediff.get
        def get_reported(base, path, who):
            hh = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(who), "Cookie": cookie,
                  "X-Canvas-Test-Host": pagediff.TEST_HOST}
            try:
                rr = pagediff.opener.open(urllib.request.Request(base + path, headers=hh), timeout=60)
            except urllib.error.HTTPError as e:
                rr = e
            served = rust_served(rr.headers)
            return rr.status, {k: rr.headers.get(k) for k in pagediff.HEADERS}, rr.read().decode("utf-8", "replace"), served
        pagediff.get = get_reported
        total += 1
        good = compare("avatars peer after reporting", f"/courses/{s['course']}/users/{s['student_id']}", s["peer"], True)
        ok += good
        body = get_reported(pagediff.RAILS, f"/courses/{s['course']}/users/{s['student_id']}", s["peer"])[2]
        print("  reported notice on Rails:", "avatar_is_reported" in body)
        pagediff.get = orig
print(f"{ok}/{total} identical")
sys.exit(ok != total)
