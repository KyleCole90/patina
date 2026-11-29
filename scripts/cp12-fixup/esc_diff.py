#!/usr/bin/env python3
"""Gate 1, cp12 fixup escaping: GET pages from Rails and Rust, diff bodies."""
import json, re, sys, difflib, urllib.request, urllib.error
rails, rust, setup = sys.argv[1:4]
S = json.load(open(setup))
PAGES = ["/courses/{c}/rubrics", "/courses/{c}/rubrics/{r}", "/courses/{c}", "/courses/{c}/assignments/{a}"]
def get(base, path):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(S["t"])}
    try:
        x = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        x = e
    return x.status, x.read().decode()
def norm(t):
    t = re.sub(r'(authenticity_token|csrf_token|CSRF_TOKEN)[^,<>]{0,10}["\']?[:=]\s*["\'][^"\']+["\']', r'\1=TOK', t)
    t = re.sub(r'"(request_id|session_id|DEEP_LINKING_POST_MESSAGE_ORIGIN|PENDO_APP_ID)":"[^"]*"', r'"\1":"X"', t)
    t = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z', 'TS', t)
    t = re.sub(r'>\s+<', '><', t)
    t = re.sub(r'\s+', ' ', t)
    return t.replace('><', '>\n<')
same = 0
for p in PAGES:
    path = p.format(**S)
    (sa, a), (sb, b) = get(rails, path), get(rust, path)
    a, b = norm(a), norm(b)
    print(f"{path}: rails {sa} rust {sb} x2f rails={a.count('&#x2f;')} rust={b.count('&#x2f;')} gt-in-range rails={'to &gt;' in a} rust={'to &gt;' in b}")
    d = [l for l in difflib.unified_diff(a.splitlines(), b.splitlines(), lineterm="", n=0) if not l.startswith(("---", "+++", "@@"))]
    if sa == sb and not d:
        same += 1
    else:
        print("\n".join(x[:240] for x in d[:20]))
print(f"{same}/{len(PAGES)} identical")
