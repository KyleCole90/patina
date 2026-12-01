#!/usr/bin/env python3
"""Gate 1: GET /users/:id/files/:id with Accept: application/json (files#show render_attachment json)."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
VERBOSE = len(sys.argv) > 3
s = json.load(sys.stdin)
def get(base, side, who, path):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(d[who])
    r = urllib.request.Request(base + path.format(**d), headers=h)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.headers.get("Content-Type"), resp.headers.get("X-Robots-Tag"), resp.read().decode()
def norm(side, b):
    d = s["sides"][side]
    for k in ("txt_uuid", "pdf_uuid"):
        b = b.replace(d[k], k.upper())
    for k in ("user", "txt", "pdf", "course"):
        b = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), b)
    b = re.sub(r'"(created_at|updated_at|modified_at)":"[^"]*"', r'"\1":"T"', b)
    b = re.sub(r'"(folder_id)":\d+', r'"\1":0', b)
    b = re.sub(r'(owner|other|C )[ab]', r'\1', b)
    b = re.sub(r'"size":\d+', '"size":N', b)
    return b
cases = [
    ("owner, text file with verifier", "tp", "/users/{user}/files/{txt}?verifier={txt_uuid}"),
    ("owner, text file again (view_score 2)", "tp", "/users/{user}/files/{txt}?verifier={txt_uuid}"),
    ("owner, pdf without verifier", "tp", "/users/{user}/files/{pdf}"),
    ("another user with verifier (fallback)", "op", "/users/{user}/files/{txt}?verifier={txt_uuid}"),
    ("logged out with verifier (fallback)", None, "/users/{user}/files/{txt}?verifier={txt_uuid}"),
    ("owner, missing file (fallback)", "tp", "/users/{user}/files/999999999"),
]
ok = 0
for name, who, path in cases:
    a, b = get(rails, "a", who, path), get(rust, "b", who, path)
    a = (*a[:3], norm("a", a[3])); b = (*b[:3], norm("b", b[3]))
    # the 404 page differs between two Rails runs (request ids): status only
    same = (a[0] == b[0]) if "missing" in name else a == b
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if VERBOSE: print("   A", a[:3], a[3][:2500])
    if not same: print("   B", b[:3], b[3][:2500])
print(f"{ok}/{len(cases)} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["user"], d["txt"], d["pdf"])
