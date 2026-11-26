#!/usr/bin/env python3
"""Gate 1 HTTP parity for item 6: classic quizzes index breadcrumb + refused users."""
import html as html_lib, json, re, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U, c = S["users"], S["course"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


opener = urllib.request.build_opener(NoRedirect())


def fetch(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("location"), r.read().decode("utf-8", "replace")


def crumbs_of(body):
    m = re.search(r'<nav id="breadcrumbs".*?</nav>', body, re.S)
    return html_lib.unescape(m.group(0)) if m else None


same = diff = 0
for label, who in [("teacher", "teacher"), ("student", "student"), ("refused_outsider", "outsider"), ("refused_unauth", None)]:
    a = fetch(rails, f"/courses/{c}/quizzes", who)
    b = fetch(rust, f"/courses/{c}/quizzes", who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[1] != b[1]:
        probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
    if a[0] == 200 and b[0] == 200:
        ca, cb = crumbs_of(a[2]), crumbs_of(b[2])
        if ca != cb:
            probs.append(f"breadcrumbs differ:\n  rails={ca}\n  rust ={cb}")
    if probs:
        diff += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        same += 1
        print(f"same {label} status={a[0]}")

print(f"{same}/{same + diff} HTTP responses identical")
sys.exit(1 if diff else 0)
