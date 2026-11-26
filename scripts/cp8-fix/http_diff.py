#!/usr/bin/env python3
"""cp8 gate 1: authenticity_token inputs on pages Rust renders, with forgery
protection on and off, plus refused users. Usage: http_diff.py RAILS RUST SETUP"""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U, c, sec, acct, c2 = S["users"], S["course"], S["section"], S["account"], S["empty_course"]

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

CASES = [
    ("teacher", f"/courses/{c}/sections/{sec}"),
    ("student", f"/courses/{c}/sections/{sec}"),
    ("outsider", f"/courses/{c}/sections/{sec}"),
    ("admin", f"/accounts/{acct}/terms"),
    ("teacher", f"/accounts/{acct}/terms"),
    ("teacher", f"/courses/{c}"),
    ("student", f"/courses/{c}"),
    ("outsider", f"/courses/{c}"),
    ("teacher", f"/courses/{c2}"),
    ("student", f"/courses/{c2}"),
    ("teacher", f"/courses/{c}/modules"),
    ("student", f"/courses/{c}/modules"),
    ("outsider", f"/courses/{c}/modules"),
]
same = diff = 0
for forgery in (True, False):
    for who, path in CASES:
        a, b = fetch(rails, path, who, forgery), fetch(rust, path, who, forgery)
        ta, tb = a[2].count('name="authenticity_token"'), b[2].count('name="authenticity_token"')
        probs = []
        if a[0] != b[0]:
            probs.append(f"status rails={a[0]} rust={b[0]}")
        if a[1] != b[1]:
            probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
        if ta != tb:
            probs.append(f"authenticity_token inputs rails={ta} rust={tb}")
        tag = f"{path} who={who} forgery={int(forgery)}"
        if probs:
            diff += 1; print(f"DIFF {tag}\n  " + "\n  ".join(probs))
        else:
            same += 1; print(f"same {tag} status={a[0]} tokens={ta}")
print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
