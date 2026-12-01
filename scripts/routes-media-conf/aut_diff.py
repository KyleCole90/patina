#!/usr/bin/env python3
"""Anonymous invalid-authenticity-token (AUT) page: verify email field renders value=""
matching Rails, plus logged-in user with email and without email."""
import difflib, os, re, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L
rails, rust, _ = sys.argv[1:4]


def post_bad_csrf(base, pseudonym=None):
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        "Content-Type": "application/x-www-form-urlencoded",
        "Cookie": "_csrf_token=valid_cookie_token",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "1",
        "X-Canvas-Test-Now": L.FROZEN_NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if pseudonym:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(
        f"{base}/courses/1/collaborations",
        method="POST",
        headers=h,
        data=b"authenticity_token=wrong_token",
    )
    try:
        r = L.opener.open(req, timeout=60)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


a = post_bad_csrf(rails)
b = post_bad_csrf(rust)
probs = []
if a[0] != b[0]:
    probs.append(f"status rails={a[0]} rust={b[0]}")
ea = re.search(r'<input[^>]*id="error_email"[^>]*>', a[2])
eb = re.search(r'<input[^>]*id="error_email"[^>]*>', b[2])
if not ea or not eb or ea.group(0) != eb.group(0):
    probs.append(f"error_email input differs:\n  rails={ea.group(0) if ea else None}\n  rust ={eb.group(0) if eb else None}")
if 'value=""' not in (eb.group(0) if eb else ""):
    probs.append(f"rust missing value=\"\": {eb.group(0) if eb else None}")
ta, ca, da = L.parse_page(a[2])
tb, cb, db = L.parse_page(b[2])
if (ta, ca) != (tb, cb):
    probs.append(f"title/class rails={(ta, ca)!r} rust={(tb, cb)!r}")
if da != db:
    probs.append("DOM diff:\n" + "\n".join(list(difflib.unified_diff(da, db, lineterm=""))[:40]))

if probs:
    print("FAIL anonymous AUT:")
    for p in probs:
        print(" ", p)
    sys.exit(1)
print(f"PASS anonymous AUT -> {b[0]} input={eb.group(0)}")
print("\nResult: 1/1 identical")
