#!/usr/bin/env python3
"""Gate 1 for Event Date Changed on calendar event updates."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, ev, q):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d["tok"]}
    r = urllib.request.Request(f"{base}/api/v1/calendar_events/{d[ev]}?" + urllib.parse.urlencode(q), data=b"", headers=h, method="PUT")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("course", "s0", "s1", "s2", "single", "same"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(created_at|series_uuid)":"[^"]*"', r'"\1":"X"', body)
    return body.replace("Course a", "C").replace("Course b", "C")
cases = [("one in series (no message)", "s1", {"calendar_event[start_at]": "2026-12-01T00:20:00Z", "which": "one"}),
         ("all in series", "s1", {"calendar_event[start_at]": "2026-12-01T00:16:00Z", "calendar_event[title]": "a new title", "which": "all"}),
         ("single event range", "single", {"calendar_event[start_at]": "2026-12-03T11:00:00Z", "calendar_event[end_at]": "2026-12-03T12:30:00Z"}),
         ("single event point", "same", {"calendar_event[start_at]": "2026-12-05T10:00:00Z", "calendar_event[end_at]": "2026-12-05T10:00:00Z"}),
         ("title only", "single", {"calendar_event[title]": "renamed"})]
ok = 0
for name, ev, q in cases:
    a, b = req(rails, "a", ev, q), req(rust, "b", ev, q)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
