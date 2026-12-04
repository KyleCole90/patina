#!/usr/bin/env python3
"""Gate 1 for New Event Created on calendar event create."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, tok, q, path="/api/v1/calendar_events", method="POST"):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1"}
    if tok and tok.endswith("pid"): h["X-Canvas-Test-Pseudonym"] = str(d[tok])
    elif tok: h["Authorization"] = "Bearer " + d[tok]
    path = path.replace("COURSE", str(d["course"])).replace("EV2", str(d["ev2"])).replace("EV", str(d["ev"]))
    q = {k: v.replace("COURSE", str(d["course"])).replace("UNPUB", str(d["unpub"])) for k, v in q.items()}
    r = urllib.request.Request(f"{base}{path}", data=urllib.parse.urlencode(q).encode(), headers=h, method=method)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("course", "unpub", "teacher", "ev2", "ev"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(id|parent_event_id)":\d+', r'"\1":N', body)
    body = re.sub(r'/calendar_events/\d+', '/calendar_events/N', body)
    body = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"X"', body)
    body = re.sub(r'calendar_event_\d+', 'calendar_event_N', body)
    body = re.sub(r'event_id=\d+', 'event_id=N', body)
    return body.replace("Course a", "C").replace("Course b", "C").replace("Unpub a", "U").replace("Unpub b", "U")
base = {"calendar_event[context_code]": "course_COURSE", "calendar_event[title]": "Exam"}
cases = [("range", "tok", dict(base, **{"calendar_event[start_at]": "2026-12-03T11:00:00Z", "calendar_event[end_at]": "2026-12-03T12:30:00Z"})),
         ("point", "tok", dict(base, **{"calendar_event[start_at]": "2026-12-05T10:00:00Z", "calendar_event[end_at]": "2026-12-05T10:00:00Z"})),
         ("no time", "tok", dict(base, **{"calendar_event[title]": "Untimed"})),
         ("duplicates", "tok", dict(base, **{"calendar_event[start_at]": "2026-12-07T10:00:00Z", "calendar_event[duplicate][count]": "2",
                                              "calendar_event[duplicate][frequency]": "daily", "calendar_event[duplicate][append_iterator]": "1"})),
         ("unpublished course", "tok", {"calendar_event[context_code]": "course_UNPUB", "calendar_event[title]": "hidden"}),
         ("student unauthorized", "stok", dict(base, **{"calendar_event[title]": "nope"})),
         ("api update dates", "tok", {"calendar_event[start_at]": "2026-12-10T12:00:00Z", "calendar_event[end_at]": "2026-12-10T13:00:00Z"}, "/api/v1/calendar_events/EV", "PUT"),
         ("api update title only", "tok", {"calendar_event[title]": "renamed"}, "/api/v1/calendar_events/EV", "PUT"),
         ("web create json", "tpid", {"calendar_event[title]": "Web", "calendar_event[start_at]": "2026-12-12T10:00:00Z", "calendar_event[end_at]": "2026-12-12T11:00:00Z"}, "/courses/COURSE/calendar_events"),
         ("web update json", "tpid", {"calendar_event[start_at]": "2026-12-11T14:00:00Z", "calendar_event[end_at]": "2026-12-11T15:00:00Z"}, "/courses/COURSE/calendar_events/EV2", "PUT"),
         ("web update student", "spid", {"calendar_event[start_at]": "2026-12-11T16:00:00Z"}, "/courses/COURSE/calendar_events/EV2", "PUT"),
         ("logged out", None, dict(base, **{"calendar_event[title]": "nope"}))]
ok = 0
for name, tok, q, *pm in cases:
    a, b = req(rails, "a", tok, q, *pm), req(rust, "b", tok, q, *pm)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"], s["sides"][side]["unpub"])
