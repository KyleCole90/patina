#!/usr/bin/env python3
"""Gate 1: DELETE courses/:id/test_student (reset the test student) in student view."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a): return None
OPENER = urllib.request.build_opener(NoRedirect)
def fetch(base, method, path, pid, cookie=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Pseudonym": str(pid)}
    if cookie: h["Cookie"] = cookie
    try: r = OPENER.open(urllib.request.Request(base + path, headers=h, method=method))
    except urllib.error.HTTPError as e: r = e
    sc = [c.split(";", 1)[0] for c in (r.headers.get_all("Set-Cookie") or []) if c.startswith("_normandy_session=")]
    return r.status, r.headers.get("Location"), (sc[0] if sc else None), r.read().decode("utf-8", "replace")
def run(base, side):
    d = s["sides"][side]
    # student view's session comes from Rails for both sides
    _, _, ck, _ = fetch(rails, "POST", f"/courses/{d['course']}/student_view", d["tp"])
    st, loc, sc, _ = fetch(base, "DELETE", f"/courses/{d['course']}/test_student", d["tp"], ck)
    shown = None
    if sc:
        # the next page (Rails for both): the notice, and acting as the new test student
        _, _, _, body = fetch(rails, "GET", f"/courses/{d['course']}", d["tp"], sc)
        shown = ("The test student has been reset successfully." in body, "Test Student" in body)
    loc = (loc or "").replace(str(d["course"]), "C")
    return st, loc, shown
a, b = run(rails, "a"), run(rust, "b")
same = a == b
print("SAME" if same else "DIFF", "reset test student", a, b)
print(f"{int(same)}/1 identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
