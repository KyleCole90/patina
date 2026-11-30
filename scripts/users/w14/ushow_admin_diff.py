#!/usr/bin/env python3
"""Wave 14 gate 1 (users#show of account admins), from wave 13: GET /accounts/:id/users/:id (users#show in an account
context), Rails vs Rust, same DB state. PROBE=1 diffs Rails' /users/:id
against its account-context page instead."""
import os
import difflib, json, re, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
P = S["pseudonyms"]

def fetch(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try: r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return r.status, r.headers.get("location"), r.read().decode("utf-8", "replace")

def sort_policies(html):
    # Allowed: Rails builds PASSWORD_POLICIES from `Account.root_accounts` with
    # no ORDER BY, so its key order is heap order; compare it with sorted keys.
    def fix(m):
        obj = json.loads(m.group(1))
        return '"PASSWORD_POLICIES":' + json.dumps(dict(sorted(obj.items())), separators=(",", ":"))
    return re.sub(r'"PASSWORD_POLICIES":(\{(?:[^{}]|\{[^{}]*\})*\})', fix, html)

def norm(html):
    html = sort_policies(html)
    # Allowed: Rails skips these when the action never called js_env before the
    # layout (statistics doesn't); the shared Rust layout always emits them.
    # Both are no-ops: consent state null vs undefined, and merging {} into ENV.
    html = re.sub(r"<script type=\"text/javascript\">\s*window.CANVAS_COOKIE_CONSENT_STATE = null;\s*</script>", "", html)
    html = re.sub(r"<script>\s*Object.assign\(\s*ENV,\s*\{\}\s*\)\s*</script>", "", html)
    html = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1TOK", html)
    html = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1TOK", html)
    html = re.sub(r'nonce="[^"]*"', 'nonce="N"', html)
    html = re.sub(r'"(AUTHENTICITY_TOKEN|csrf_token)":"[^"]*"', r'"\1":"TOK"', html)
    html = re.sub(r'"(page_view_update_url|request_id|X-Request-Context-Id)":"[^"]*"', r'"\1":"X"', html)
    html = html.replace("&#x2f;", "/")
    # Allowed: the shared crumb escapes an apostrophe as &#x27;, Rails as &#39;
    html = html.replace("&#x27;", "&#39;")
    html = re.sub(r"\s+", " ", html)
    html = re.sub(r">\s*<", ">\n<", html)
    return html.rstrip().split("\n")

A = S["account"]
CASES = [(w, f"{pre}/users/{S[t]}") for pre in (f"/accounts/{A}", "") for w, t in [("admin","admin"),("admin","subadmin"),("admin","roleadmin"),("admin","deladmin"),("roleadmin","roleadmin"),("roleadmin","admin"),("teacher","admin"),("admin","student"),("siteadmin","student"),("siteadmin","admin")]]
def env_of(html):
    i = html.find("ENV = {")
    if i < 0: return {}
    obj, _ = json.JSONDecoder().raw_decode(html[i + 6:])
    return obj

same = 0
for who, path in CASES:
    a = fetch(rails, path.replace(f"/accounts/{A}", "") if os.environ.get("PROBE") else path, who)
    b = fetch(rails if os.environ.get("PROBE") else rust, path, who)
    na, nb = norm(a[2]), norm(b[2])
    ok = a[0] == b[0] and a[1] == b[1] and na == nb
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{who} {path}: {a[0]}/{b[0]}")
    if not ok:
        print(f"  loc {a[1]} / {b[1]}")
        ea, eb = env_of(a[2]), env_of(b[2])
        for k in sorted(set(ea) | set(eb)):
            if k == "FEATURES" and isinstance(ea.get(k), dict) and isinstance(eb.get(k), dict):
                for fk in sorted(set(ea[k]) | set(eb[k])):
                    if ea[k].get(fk, "<absent>") != eb[k].get(fk, "<absent>"):
                        print(f"  ENV FEATURES.{fk}: rails={ea[k].get(fk, '<absent>')} rust={eb[k].get(fk, '<absent>')}")
                continue
            if k not in ("AUTHENTICITY_TOKEN", "csrf_token", "page_view_update_url", "request_id") and ea.get(k, "<absent>") != eb.get(k, "<absent>"):
                print(f"  ENV {k}: rails={json.dumps(ea.get(k, '<absent>'))[:300]} rust={json.dumps(eb.get(k, '<absent>'))[:300]}")
        for x, y in zip([l for l in na if "ENV = " in l], [l for l in nb if "ENV = " in l]):
            if x != y:
                i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
                print("  ENV line differs at", i, repr(x[max(0, i - 120):i + 120]), "|", repr(y[max(0, i - 120):i + 120]))
        na = [l for l in na if "ENV = " not in l]; nb = [l for l in nb if "ENV = " not in l]
        for l in list(difflib.unified_diff(na, nb, "rails", "rust", lineterm="", n=1))[:int(os.environ.get("DIFFLINES", "80"))]: print("  " + l[:300])
print(f"{same}/{len(CASES)} identical")
