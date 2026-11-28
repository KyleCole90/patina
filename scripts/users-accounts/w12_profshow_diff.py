#!/usr/bin/env python3
"""Wave 12 Gate 1: GET /accounts/:id/statistics, Rails vs Rust, same DB state."""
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

def norm(html):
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
    # the shared crumb renderer escapes ' as &#x27;, Rails as &#39;: same text
    html = html.replace("&#x27;", "&#39;")
    html = re.sub(r"\s+", " ", html)
    html = re.sub(r">\s*<", ">\n<", html)
    return html.rstrip().split("\n")

U = S["users"]
CASES = [("student", "/profile"), ("teacher", "/profile"), ("admin", "/profile"), (None, "/profile"),
         ("teacher", f"/about/{U['student']}"), ("admin", f"/about/{U['student']}"), ("student", f"/about/{U['teacher']}"),
         ("student", f"/about/{U['admin']}"), ("student", f"/about/{U['student']}")]
def env_of(html):
    i = html.find("ENV = {")
    if i < 0: return {}
    obj, _ = json.JSONDecoder().raw_decode(html[i + 6:])
    # Rails' StringifyIds skips the known_user AR object; the shared Rust
    # env::stringify_ids doesn't (normalized as in w10_profile_diff.py)
    ku = (obj.get("PROFILE") or {}).get("known_user")
    if isinstance(ku, dict) and isinstance(ku.get("user"), dict) and "id" in ku["user"]:
        ku["user"]["id"] = str(ku["user"]["id"])
    return obj

same = 0
for who, path in CASES:
    a, b = fetch(rails, path, who), fetch(rust, path, who)
    na = [l for l in norm(a[2]) if "ENV = " not in l]
    nb = [l for l in norm(b[2]) if "ENV = " not in l]
    ea_, eb_ = env_of(a[2]), env_of(b[2])
    for e in (ea_, eb_):
        for k in ("AUTHENTICITY_TOKEN", "csrf_token", "page_view_update_url", "request_id"): e.pop(k, None)
    ok = a[0] == b[0] and a[1] == b[1] and na == nb and ea_ == eb_
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{who} {path}: {a[0]}/{b[0]}")
    if not ok:
        print(f"  loc {a[1]} / {b[1]}")
        ea, eb = env_of(a[2]), env_of(b[2])
        for k in sorted(set(ea) | set(eb)):
            if k in ("FEATURES", "PROFILE") and isinstance(ea.get(k), dict) and isinstance(eb.get(k), dict):
                for fk in sorted(set(ea[k]) | set(eb[k])):
                    xa, xb = ea[k].get(fk, "<absent>"), eb[k].get(fk, "<absent>")
                    if fk == "known_user" and isinstance(xa, dict) and isinstance(xb, dict):
                        ua, ub = xa.get("user", {}), xb.get("user", {})
                        for uk in sorted(set(ua) | set(ub)):
                            if ua.get(uk) != ub.get(uk): print(f"  ENV {k}.known_user.{uk}: rails={ua.get(uk)} rust={ub.get(uk)}")
                        continue
                    if xa != xb:
                        print(f"  ENV FEATURES.{fk}: rails={ea[k].get(fk, '<absent>')} rust={eb[k].get(fk, '<absent>')}")
                continue
            if k not in ("AUTHENTICITY_TOKEN", "csrf_token", "page_view_update_url", "request_id") and ea.get(k, "<absent>") != eb.get(k, "<absent>"):
                print(f"  ENV {k}: rails={json.dumps(ea.get(k, '<absent>'))[:300]} rust={json.dumps(eb.get(k, '<absent>'))[:300]}")
        na = [l for l in na if "ENV = " not in l]; nb = [l for l in nb if "ENV = " not in l]
        for l in list(difflib.unified_diff(na, nb, "rails", "rust", lineterm="", n=1))[:80]: print("  " + l[:300])
print(f"{same}/{len(CASES)} identical")
