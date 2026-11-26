#!/usr/bin/env python3
"""Wave 10 Gate 1: full HTML + ENV diff for GET /accounts/:id/settings with site_admin impact settings."""
import difflib, json, re, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
A, U = S["accounts"], S["users"]

def fetch(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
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
            out.append(f"ENV {k}: rails={json.dumps(ea.get(k, '<absent>'))[:300]} rust={json.dumps(eb.get(k, '<absent>'))[:300]}")
    return out

def norm(html):
    html = re.sub(r"^\s*ENV = \{.*\};\s*$", "ENV = <compared separately>", html, flags=re.M)
    html = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1TOK", html)
    html = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1TOK", html)
    html = re.sub(r'nonce="[^"]*"', 'nonce="N"', html)
    html = html.replace("&#x2f;", "/")
    html = re.sub(r"\s+", " ", html)
    html = re.sub(r">\s*<", ">\n<", html)
    return html.rstrip().split("\n")

CASES = [
    ("site_admin", f"/accounts/{A['root']}/settings", "Impact settings"),
    ("site_admin", f"/accounts/{A['root_consortium']}/settings", "consortium"),
    ("site_admin", f"/accounts/{A['sub_default']}/settings", "Sub-account"),
    ("site_admin", f"/accounts/{A['sub_impact']}/settings", "subaccount"),
    ("root_admin", f"/accounts/{A['root']}/settings", None),
    ("student", f"/accounts/{A['root']}/settings", None),
    (None, f"/accounts/{A['root']}/settings", None),
]

same = diff = 0
for who, path, must_contain in CASES:
    a, b = fetch(rails, path, who), fetch(rust, path, who)
    tag = f"{path} who={who}"
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[1] != b[1]: probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
    if a[0] == 200 and b[0] == 200:
        if must_contain and must_contain not in b[2]:
            probs.append(f"missing expected text {must_contain!r}")
        if who == "root_admin" and "Impact settings" in b[2]:
            probs.append("SECURITY: non-site-admin saw Impact settings!")
        d = [l for l in difflib.unified_diff(norm(a[2]), norm(b[2]), "rails", "rust", n=0, lineterm="")]
        probs += env_diff(a[2], b[2])
        if d: probs.append("\n    ".join(x[:400] for x in d[:60]))
    if probs:
        diff += 1; print(f"DIFF {tag}\n  " + "\n  ".join(probs))
    else:
        same += 1; print(f"same {tag} status={a[0]}")

print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
