#!/usr/bin/env python3
"""wave 9 gate 1: full HTML of GET /accounts/:id/settings, Rails vs Rust.
Usage: http_diff.py RAILS RUST SETUP"""
import difflib, json, re, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U = S["users"]

def fetch(base, path, who, forgery):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": "1" if forgery else "0"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try:
        r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("location"), r.read().decode("utf-8", "replace")

def env_of(html):
    m = re.search(r"^\s*ENV = (\{.*\});\s*$", html, re.M)
    return json.loads(m.group(1)) if m else {}

def env_diff(a, b):
    ea, eb = env_of(a), env_of(b)
    out = []
    for k in sorted(set(ea) | set(eb)):
        if k in ("AUTHENTICITY_TOKEN", "csrf_token", "page_view_update_url", "request_id"):
            continue
        if ea.get(k, "<absent>") != eb.get(k, "<absent>"):
            out.append(f"ENV {k}: rails={json.dumps(ea.get(k, '<absent>'))[:700]} rust={json.dumps(eb.get(k, '<absent>'))[:700]}")
    return out

def norm(html):
    html = re.sub(r"^\s*ENV = \{.*\};\s*$", "ENV = <compared separately>", html, flags=re.M)
    html = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1TOK", html)
    html = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1TOK", html)
    html = re.sub(r'nonce="[^"]*"', 'nonce="N"', html)
    html = re.sub(r'"(AUTHENTICITY_TOKEN|csrf_token)":"[^"]*"', r'"\1":"TOK"', html)
    html = re.sub(r'"(page_view_update_url|request_id|X-Request-Context-Id)":"[^"]*"', r'"\1":"X"', html)
    # layout escaping differences that are not this page's (page/ owns them)
    html = html.replace("&#x2f;", "/")
    # whitespace between tags is not compared; text whitespace is collapsed
    html = re.sub(r"\s+", " ", html)
    html = re.sub(r">\s*<", ">\n<", html)
    # the layout (page/) ends without Rails' final newline
    return html.rstrip().split("\n")

a_id, sub = S["account"], S["sub"]
CASES = [("admin", f"/accounts/{a_id}/settings", f) for f in (False, True)] + [
    ("subadmin", f"/accounts/{sub}/settings", False),
    ("student", f"/accounts/{a_id}/settings", False),
    (None, f"/accounts/{a_id}/settings", False),
]
same = diff = 0
for who, path, forgery in CASES:
    a, b = fetch(rails, path, who, forgery), fetch(rust, path, who, forgery)
    tag = f"[{S['variant']}] {path} who={who} forgery={int(forgery)}"
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[1] != b[1]: probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
    if a[0] == 200 and b[0] == 200:
        d = [l for l in difflib.unified_diff(norm(a[2]), norm(b[2]), "rails", "rust", n=0, lineterm="")]
        probs += env_diff(a[2], b[2])
        if d: probs.append("\n    ".join(x[:400] for x in d[:60]))
    if probs:
        diff += 1; print(f"DIFF {tag}\n  " + "\n  ".join(probs))
    else:
        same += 1; print(f"same {tag} status={a[0]}")
print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
