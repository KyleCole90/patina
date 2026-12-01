#!/usr/bin/env python3
"""Gate 1 for student view on courses#show and the course roster (a
teacher session after POST /courses/:id/student_view, made on Rails and
sent to both; also on a K-5 subject), and the K-5 subject home with ?embed and logged out (public course).
Same DB for both servers; diffs status, headers, page DOM and ENV.
Usage: http_diff.py SLOT"""
import os, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

s = setup(f"{HERE}/setup.rb")

def student_view_cookie(course):
    # the teacher's session after student_view (redirects to the course)
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"])}
    r0 = pagediff.opener.open(urllib.request.Request(f"{RAILS}/courses/{course}", headers=h), timeout=60)
    cookies = {c.split(";")[0].split("=", 1)[0]: c.split(";")[0] for c in r0.headers.get_all("Set-Cookie") or []}
    body = r0.read().decode()
    import re
    tok = re.search(r'name="authenticity_token" value="([^"]+)"', body) or re.search(r'"AUTHENTICITY_TOKEN":"([^"]+)"', body)
    h["Cookie"] = "; ".join(cookies.values())
    data = ("authenticity_token=" + urllib.request.quote(tok.group(1)) if tok else "").encode()
    try:
        r = pagediff.opener.open(urllib.request.Request(f"{RAILS}/courses/{course}/student_view", data=data, headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    for c in r.headers.get_all("Set-Cookie") or []:
        cookies[c.split(";")[0].split("=", 1)[0]] = c.split(";")[0]
    return "; ".join(cookies.values()), r.status

cookie, st = student_view_cookie(s['course'])
print("student_view POST", st)
orig_get = pagediff.get
def get_sv(base, path, who):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(s["teacher"]), "Cookie": cookie}
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, {k: r.headers.get(k) for k in pagediff.HEADERS}, r.read().decode("utf-8", "replace"), served

ok = total = 0
# the session really is student view: Rails' page has the leave button
sv_body = get_sv(RAILS, f"/courses/{s['course']}", None)[2]
total += 1
ok += "Leave Student View" in sv_body
print("student view session", "Leave Student View" in sv_body)
pagediff.get = get_sv
for name, path in [("student view home", f"/courses/{s['course']}"), ("student view roster", f"/courses/{s['course']}/users")]:
    total += 1
    ok += compare(name, path, None, True, layout_gap=path.endswith("/users"))
cookie, st = student_view_cookie(s["k5"])
total += 1
ok += compare("student view k5 subject", f"/courses/{s['k5']}", None, True)
pagediff.get = orig_get
for name, q, who in [("k5 teacher embed", "?embed=1", "teacher"), ("k5 teacher embed true", "?embed=true", "teacher"),
                     ("k5 teacher embed 0", "?embed=0", "teacher"), ("k5 student embed", "?embed=1", "student"),
                     ("k5 logged out (public)", "", None)]:
    total += 1
    ok += compare(name, f"/courses/{s['k5']}{q}", s[who] if who else None, True)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
