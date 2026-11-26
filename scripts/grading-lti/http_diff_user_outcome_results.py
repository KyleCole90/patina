#!/usr/bin/env python3
"""Gate 1 for outcomes#user_outcome_results (teacher, root admin, subaccount admin, refused)."""
import difflib, json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "location"]
KNOWN_ENV_OMITTED = {"NEW_USER_TUTORIALS", "NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT"}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def send(base, path, who):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": "text/html",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def extract_right_side(html: str) -> str:
    m = re.search(r'<aside id="right-side"[^>]*>(.*?)</aside>', html, re.S)
    return re.sub(r"\s+", " ", m.group(1)).strip() if m else ""


path = f"/courses/{s['course_id']}/outcomes/users/{s['student_id']}"
reqs = ["teacher", "admin", "sub_admin", "student", "outsider", None]

same = 0
for who in reqs:
    a, b = send(rails, path, who), send(rust, path, who)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}")
    if a[0] == 200 and b[0] == 200:
        ra, rb = extract_right_side(a[2].decode()), extract_right_side(b[2].decode())
        if ra != rb:
            diff = list(difflib.unified_diff(ra.split(">"), rb.split(">"), fromfile="rails", tofile="rust", lineterm="", n=1))
            probs.append("right_side diff:\n" + "\n".join(diff[:30]))
    if probs:
        print(f"DIFF {who} {path}\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(reqs)} identical")
sys.exit(0 if same == len(reqs) else 1)
