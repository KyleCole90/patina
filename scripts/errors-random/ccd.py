#!/usr/bin/env python3
"""Gate 1: PUT custom_gradebook_column_data with no column data (BadRequest + ErrorReport).
Side a goes to Rails, b to Rust. error_report_id is masked in the body; the rows are compared by ccd_rows.sh."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def fetch(base, method, path, pid, body=b"", ctype="application/x-www-form-urlencoded"):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "User-Agent": "gate1"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    if ctype: h["Content-Type"] = ctype
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=body, headers=h, method=method))
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode()
    return r.status, r.headers.get("Content-Type"), re.sub(r'"error_report_id":\d+', '"error_report_id":N', b)
cases = [
    ("empty body", "PUT", b"", "application/x-www-form-urlencoded", "tp"),
    ("empty column_data list", "PUT", b"column_data[]=", "application/x-www-form-urlencoded", "tp"),
    ("other params", "PUT", b"foo=bar&column_data=x", "application/x-www-form-urlencoded", "tp"),
    ("logged out", "PUT", b"", "application/x-www-form-urlencoded", None),
]
n = ok = 0
for label, m, body, ct, who in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = s["sides"][side]
        res[side] = fetch(base, m, f"/api/v1/courses/{d['course']}/custom_gradebook_column_data", d[who] if who else None, body, ct)
    n += 1; same = res["a"] == res["b"]; ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0], "" if same else f"\n  {res['a']}\n  {res['b']}")
print(f"{ok}/{n} identical")
for side in "ab": print("IDS", side, s["sides"][side]["user"], s["sides"][side]["course"])
