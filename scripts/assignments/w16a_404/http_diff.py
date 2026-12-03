#!/usr/bin/env python3
"""Gate 1 for assignments pages whose row is missing or deleted: Rails raises
RecordNotFound and renders its 404 page. Whole documents are compared after
masking per-request values. Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON"""
import difflib, json, os, re, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
from served import rust_served

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)
HEADERS = ["content-type", "cache-control", "location", "x-frame-options", "content-security-policy"]

def fetch(base, path, who):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k: r.headers.get(k) for k in HEADERS}, r.read().decode("utf-8", "replace"), r.headers

def mask(html):
    html = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="X"', html)
    html = re.sub(r'"(AUTHENTICITY_TOKEN|REQUEST_ID|csp|ASSET_HOST)":"[^"]*"', r'"\1":"X"', html)
    html = re.sub(r'nonce="[^"]*"', 'nonce="X"', html)
    html = re.sub(r"nonce-[A-Za-z0-9+/=]+", "nonce-X", html)
    html = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", html)
    # the Rails test server here serves the optimized bundles, the Rust one the dev
    # manifest (a server setting, not the page): compare bundle names only
    html = re.sub(r"/dist/webpack-(production|dev)/([a-z_-]+?)-[0-9a-f]{16}\.js", r"/dist/webpack/\2.js", html)
    # whitespace collapsed, one tag per line
    html = re.sub(r"\s+", " ", html).replace("> <", "><")
    return html.strip().replace("><", ">\n<")

c = fx["course"]
A = f"/courses/{c}/assignments"
cases = []
for who in ("teacher", "student", "outsider", None):
    cases.append((f"show missing {who}", who, f"{A}/{fx['missing']}"))
    cases.append((f"peer_reviews missing {who}", who, f"{A}/{fx['missing']}/peer_reviews"))
    cases.append((f"peer_reviews deleted {who}", who, f"{A}/{fx['gone']}/peer_reviews"))
    cases.append((f"moderate missing {who}", who, f"{A}/{fx['missing']}/moderate"))
ok = served = 0
for name, who, path in cases:
    sx, hx, bx, _ = fetch(rails, path, who)
    sy, hy, by, raw = fetch(rust, path, who)
    by_rust = rust_served(raw)
    served += bool(by_rust)
    diffs = []
    if sx != sy: diffs.append(f"status {sx}/{sy}")
    for k in HEADERS:
        a, b = hx[k], hy[k]
        if k == "content-security-policy" and a and b:
            a, b = mask(a), mask(b)
        if a != b: diffs.append(f"header {k}: rails={a} rust={b}")
    mx, my = mask(bx), mask(by)
    if mx != my:
        d = list(difflib.unified_diff(mx.splitlines(), my.splitlines(), "rails", "rust", n=0, lineterm=""))
        diffs.append("body:\n" + "\n".join(x[:300] for x in d[:30]))
    if not diffs:
        ok += 1
        print(f"ok   {name} ({sx}) served_by_rust={by_rust}")
    else:
        print(f"DIFF {name} served_by_rust={by_rust}")
        for d in diffs[:8]: print(f"  {d}")
print(f"{ok} of {len(cases)} identical; {served} served by Rust")
sys.exit(0 if ok == len(cases) else 1)
