#!/usr/bin/env python3
"""Gate 1: gradebooks#show unauthorized HTML (render_course_unauthorized)."""
import json, re, sys, urllib.error, urllib.request
sys.path.insert(0, "/home/kyle/dev/canvas-lms/rust/scripts/page-shell")

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def norm(b):
    b = ENV_RE.sub("\nENV = <E>;\n", b)
    b = re.sub(r"<!--.*?-->", "", b, flags=re.S)
    b = b.replace("&#x2f;", "/")
    b = re.sub(r'(name="csrf-token" content=|name="authenticity_token" value=)"[^"]+"', r'\1"CSRF"', b)
    b = re.sub(r"\s+", " ", re.sub(r">\s+", ">", re.sub(r"\s+<", "<", b))).strip()
    return b


def get(base, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "text/html",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    try:
        r = opener.open(urllib.request.Request(f"{base}/courses/{s['course_id']}/gradebook", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode()
    m = ENV_RE.search(body)
    env = json.loads(m.group(1)) if m else None
    return r.status, r.headers.get("Location"), env, norm(body)


same = 0
whos = ["s", "o", "ob"]
for who in whos:
    a, b = get(rails, who), get(rust, who)
    if a == b:
        same += 1
        continue
    print(f"DIFF {who} status {a[0]} {b[0]} loc {a[1]} {b[1]}")
    if a[2] != b[2] and a[2] and b[2]:
        for k in sorted(set(a[2]) | set(b[2])):
            if a[2].get(k) != b[2].get(k):
                print(f"  ENV[{k}] rails={str(a[2].get(k))[:200]} rust={str(b[2].get(k))[:200]}")
    if a[3] != b[3]:
        i = next((i for i in range(min(len(a[3]), len(b[3]))) if a[3][i] != b[3][i]), min(len(a[3]), len(b[3])))
        print("  rails:", a[3][max(0, i - 150):i + 200]); print("  rust: ", b[3][max(0, i - 150):i + 200])
print(f"{same} of {len(whos)} identical")
sys.exit(0 if same == len(whos) else 1)
