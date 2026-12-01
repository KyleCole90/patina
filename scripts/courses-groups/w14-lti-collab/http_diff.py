#!/usr/bin/env python3
"""Gate 1 for collaborations#lti_index when the course hid the External
Collaborations tab: a student is redirected to the course with the "That page
has been disabled" flash (the flash is read back from the course home);
a teacher still gets the page. Same DB for both servers.
Usage: http_diff.py SLOT"""
import http.cookiejar, os, re, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, setup, compare
HERE = os.path.dirname(os.path.abspath(__file__))

def flash_after(base, path, pseudo):
    """Follow the redirect with the session cookie and read the flash."""
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(pagediff.NoRedirect(), urllib.request.HTTPCookieProcessor(jar))
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(pseudo)}
    try:
        r = op.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    st, loc = r.status, r.headers.get("location")
    served = rust_served(r.headers)
    if not loc:
        return st, None, None, served
    try:
        r2 = op.open(urllib.request.Request(loc.replace("http://www.example.com", base), headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r2 = e
    m = re.findall(r"That page has been disabled for this course", r2.read().decode("utf-8", "replace"))
    return st, loc, len(m) > 0, served

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for name, kind, who in (("hidden student", "hidden", "student"),):
    path = f"/courses/{s[kind]['course']}/lti_collaborations"
    a, b = flash_after(RAILS, path, s[kind][who]), flash_after(RUST, path, s[kind][who])
    good = a[:3] == b[:3] and b[3]
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{name} rails={a} rust={b}")
total += 2
ok += compare("hidden teacher", f"/courses/{s['hidden']['course']}/lti_collaborations", s["hidden"]["teacher"], True)
ok += compare("visible student", f"/courses/{s['visible']['course']}/lti_collaborations", s["visible"]["student"], True)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
