#!/usr/bin/env python3
"""Gate 1 for gradebooks#show with post_grades LTI tools."""
import difflib, json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "location"]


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


KNOWN_ENV_OMITTED = {"NEW_USER_TUTORIALS", "NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT"}


def extract_env(html: str):
    m = re.search(r"ENV = (\{.*?\});\n", html)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in KNOWN_ENV_OMITTED:
        env.pop(k, None)
    return env


reqs = [
    ("teacher", f"/courses/{s['c_basic']}/gradebook"),
    ("admin", f"/courses/{s['c_basic']}/gradebook"),
    ("teacher", f"/courses/{s['c_many']}/gradebook"),
    ("student", f"/courses/{s['c_basic']}/gradebook"),
    ("outsider", f"/courses/{s['c_basic']}/gradebook"),
    (None, f"/courses/{s['c_basic']}/gradebook"),
]

same = 0
for who, path in reqs:
    a, b = send(rails, path, who), send(rust, path, who)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}")
    if a[0] == 200 and b[0] == 200:
        ea, eb = extract_env(a[2].decode()), extract_env(b[2].decode())
        if ea != eb:
            sa = json.dumps(ea, indent=2, sort_keys=False).splitlines()
            sb = json.dumps(eb, indent=2, sort_keys=False).splitlines()
            diff = list(difflib.unified_diff(sa, sb, fromfile="rails", tofile="rust", lineterm="", n=2))
            probs.append("ENV diff:\n" + "\n".join(diff[:50]))
    if probs:
        print(f"DIFF {who} {path}\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(reqs)} identical")
sys.exit(0 if same == len(reqs) else 1)
