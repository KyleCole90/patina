#!/usr/bin/env python3
"""Gate 1: POST /confirmations/:user_id/re_send(/:id) on twin fixtures (side a Rails, side b Rust)."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
VERBOSE = len(sys.argv) > 3
s = json.load(sys.stdin)
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a): return None
OPENER = urllib.request.build_opener(NoRedirect)
def post(base, side, who, path, ajax=True):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Content-Type": "application/x-www-form-urlencoded"}
    if ajax: h.update({"Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest"})
    if who: h["X-Canvas-Test-Pseudonym"] = str(d[who])
    r = urllib.request.Request(base + path.format(**d), data=b"", headers=h, method="POST")
    try: resp = OPENER.open(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.headers.get("Content-Type"), resp.headers.get("Location"), resp.headers.get("WWW-Authenticate"), resp.read().decode()
def norm(side, b):
    d = s["sides"][side]
    for k in sorted(d, key=lambda k: -len(str(d[k]))):
        b = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), b) if isinstance(d[k], int) else b
    return b.replace("www.example.com", "H")
R = "/confirmations/{owner}/re_send"
cases = [
    ("email channel", "owner_p", R + "/{email}"),
    ("email channel again", "owner_p", R + "/{email}"),
    ("sms channel", "owner_p", R + "/{sms}"),
    ("limit reached", "owner_p", R + "/{limit}"),
    ("bouncing", "owner_p", R + "/{bounce}"),
    ("active channel (confirm_registration, no notification)", "owner_p", R + "/{active}"),
    ("no id: default channel", "owner_p", R),
    ("another user's channel id", "owner_p", R + "/{other_cc}"),
    ("other user refused", "other_p", R + "/{email}"),
    ("unknown user", "owner_p", "/confirmations/999999999/re_send/{email}"),
    ("logged out", None, R + "/{email}"),
    ("non-xhr html", "owner_p", R + "/{email}", False),
    ("enrollment_id (fallback)", "owner_p", R + "/{email}?enrollment_id=999999999"),
]
ok = 0
for name, who, path, *rest in cases:
    ajax = rest[0] if rest else True
    a, b = post(rails, "a", who, path, ajax), post(rust, "b", who, path, ajax)
    na, nb = tuple(norm("a", str(x)) for x in a), tuple(norm("b", str(x)) for x in b)
    same = na == nb
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if VERBOSE or not same: print("   A", na[:4], na[4][:400], "\n   B", nb[:4], nb[4][:400])
print(f"{ok}/{len(cases)} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["owner"], d["other"])
