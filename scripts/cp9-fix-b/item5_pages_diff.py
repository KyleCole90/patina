#!/usr/bin/env python3
"""Gate 1 HTTP parity for item 5: wiki page edit (missing & existing) html_url + refused users."""
import json, re, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U, c, ex = S["users"], S["course"], S["existing_url"]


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


def wiki_page_env(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    return json.loads(m.group(1)).get("WIKI_PAGE") if m else None


same = diff = 0
cases = [
    ("teacher_missing", "teacher", f"/courses/{c}/pages/brand-new-page/edit"),
    ("teacher_missing_titleize0", "teacher", f"/courses/{c}/pages/Custom%20Title/edit?titleize=0"),
    ("teacher_existing", "teacher", f"/courses/{c}/pages/{ex}/edit"),
    ("refused_student_missing", "student", f"/courses/{c}/pages/brand-new-page/edit"),
    ("refused_outsider_missing", "outsider", f"/courses/{c}/pages/brand-new-page/edit"),
    ("refused_unauth_missing", None, f"/courses/{c}/pages/brand-new-page/edit"),
]
for label, who, path in cases:
    a = fetch(rails, path, who)
    b = fetch(rust, path, who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[1] != b[1]:
        probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
    if a[0] == 200 and b[0] == 200:
        wa, wb = wiki_page_env(a[2]), wiki_page_env(b[2])
        if wa != wb:
            probs.append(f"WIKI_PAGE differs:\n  rails={wa}\n  rust ={wb}")
    if probs:
        diff += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        url_info = f" html_url={wiki_page_env(a[2]).get('html_url')!r}" if a[0] == 200 else ""
        same += 1
        print(f"same {label} status={a[0]}{url_info}")

print(f"{same}/{same + diff} HTTP responses identical")
sys.exit(1 if diff else 0)
