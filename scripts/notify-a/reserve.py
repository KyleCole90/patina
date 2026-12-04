#!/usr/bin/env python3
"""Gate 1 for Appointment Reserved By/For User on reservations."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, tok, path, q):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1"}
    if tok: h["Authorization"] = "Bearer " + d[tok]
    for k in ("s0", "s1", "other"): path = path.replace(k.upper(), str(d[k]))
    r = urllib.request.Request(f"{base}{path}", data=urllib.parse.urlencode(q).encode(), headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("course", "unpub", "teacher", "ag", "s0", "s1", "other"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(id|user_id|context_id)":\d+', r'"\1":N', body)
    body = re.sub(r'(calendar_events|user)(/|_)\d+', r'\1\2N', body)
    body = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"X"', body)
    body = re.sub(r'event_id=\d+', 'event_id=N', body)
    return re.sub(r'(teacher|student|other)[ab]', r'\1', body).replace("Course a", "C").replace("Course b", "C")
cases = [("student reserves", "stok", "/api/v1/calendar_events/S0/reservations", {"comments": "hi"}),
         ("teacher reserves for other", "tok", "/api/v1/calendar_events/S1/reservations/OTHER", {}),
         ("student again (already reserved)", "stok", "/api/v1/calendar_events/S0/reservations", {}),
         ("student cancel_existing", "stok", "/api/v1/calendar_events/S1/reservations", {"cancel_existing": "1"}),
         ("logged out", None, "/api/v1/calendar_events/S0/reservations", {})]
ok = 0
for name, tok, path, q in cases:
    a, b = req(rails, "a", tok, path, q), req(rust, "b", tok, path, q)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["ag"])
