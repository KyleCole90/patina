#!/usr/bin/env python3
"""Gate 1 for `discussion_topics#show` when the user can't read the topic:
status, headers and Location must match, and the flash each side's cookie
carries must render on Rails' topic list.
Usage: http_diff_show_redirect.py RAILS_URL RUST_URL SETUP_JSON|-"""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]
HEADERS = ["content-type", "cache-control", "pragma", "location"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def get(base, path, who, cookie=None):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    if cookie:
        h["Cookie"] = cookie
    try:
        r = OPENER.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode("utf-8", "replace")
    cookies = [sc.split(";", 1)[0] for sc in (r.headers.get_all("Set-Cookie") or [])]
    sess = next((x for x in cookies if x.startswith("_normandy_session=")), None)
    return r.status, {k: r.headers.get(k) for k in HEADERS}, body, sess


def flash(cookie, who):
    _, _, body, _ = get(rails, f"/courses/{c}/discussion_topics", who, cookie)
    return sorted(set(re.findall(r"You do not have access to the requested \w+\.", body)))


CASES = [("student", "unpublished"), ("student", "ann_future"), ("student", "ann_locked"),
         ("student", "published"), ("teacher", "unpublished")]
ok = 0
for who, t in CASES:
    path = f"/courses/{c}/discussion_topics/{s['topics'][t]}"
    a, b = get(rails, path, who), get(rust, path, who)
    same = a[0] == b[0] and a[1] == b[1]
    fa = fb = None
    if a[0] == 302:
        fa, fb = flash(a[3], who), flash(b[3], who)
        same = same and fa == fb and fa
    ok += bool(same)
    print("SAME" if same else "DIFF", who, t, a[0], b[0], a[1] if not same else "", b[1] if not same else "", fa, fb)
print(f"{ok} of {len(CASES)} identical")
