#!/usr/bin/env python3
"""Gate 1 for Appointment Group Published on appointment group create."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, tok, q):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1"}
    if tok: h["Authorization"] = "Bearer " + d[tok]
    body = urllib.parse.urlencode([(k, v.replace("COURSE", str(d["course"])).replace("UNPUB", str(d["unpub"]))) for k, v in q]).encode()
    r = urllib.request.Request(f"{base}/api/v1/appointment_groups", data=body, headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("course", "unpub", "teacher"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(id|appointment_group_id)":\d+', r'"\1":N', body)
    body = re.sub(r'(appointment_groups?|calendar_events)(/|_)\d+', r'\1\2N', body)
    body = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"X"', body)
    body = re.sub(r'event_id=\d+', 'event_id=N', body)
    return body.replace("Course a", "C").replace("Course b", "C").replace("Unpub a", "U").replace("Unpub b", "U")
slot = lambda i, a, b: [(f"appointment_group[new_appointments][{i}][]", a), (f"appointment_group[new_appointments][{i}][]", b)]
base = [("appointment_group[context_codes][]", "course_COURSE"), ("appointment_group[title]", "Office \"hours\"")]
cases = [("publish one day", "tok", base + [("appointment_group[publish]", "1")] + slot(0, "2026-12-03T10:00:00Z", "2026-12-03T11:00:00Z")),
         ("publish range + ppa", "tok", base + [("appointment_group[publish]", "1"), ("appointment_group[participants_per_appointment]", "2")]
            + slot(0, "2026-12-03T10:00:00Z", "2026-12-03T11:00:00Z") + slot(1, "2027-01-05T10:00:00Z", "2027-01-05T11:00:00Z")),
         ("unpublished group", "tok", base + slot(0, "2026-12-04T10:00:00Z", "2026-12-04T11:00:00Z")),
         ("unpublished course", "tok", [("appointment_group[context_codes][]", "course_UNPUB"), ("appointment_group[title]", "x"), ("appointment_group[publish]", "1")] + slot(0, "2026-12-04T10:00:00Z", "2026-12-04T11:00:00Z")),
         ("student", "stok", base + [("appointment_group[publish]", "1")]),
         ("logged out", None, base + [("appointment_group[publish]", "1")])]
ok = 0
for name, tok, q in cases:
    a, b = req(rails, "a", tok, q), req(rust, "b", tok, q)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"], s["sides"][side]["unpub"])
