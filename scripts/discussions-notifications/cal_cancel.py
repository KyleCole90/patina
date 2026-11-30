#!/usr/bin/env python3
"""Gate 1 for deleting reservations (Appointment Canceled By User)."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, method, path, q, who):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d[who]}
    url = base + path.format(**d) + ("?" + urllib.parse.urlencode(q) if q else "")
    r = urllib.request.Request(url, data=None, headers=h, method=method)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("r1", "r2", "r3", "r4", "r5", "slot", "course"):
        body = re.sub(rf"\b{d[k]}\b", k.upper(), body)
    body = re.sub(r'"(id|appointment_group_id|parent_event_id|effective_context_code|context_code)":"?[a-z_]*\d+"?', r'"\1":0', body)
    body = re.sub(r'appointment_group_\d+|user_\d+|course_\d+', 'X', body)
    body = re.sub(r'/(appointment_groups|calendar_events|users|courses)/\d+', r'/\1/0', body)
    body = re.sub(r'(me|teacher|other)[ab]\b', r'\1', body).replace("Course a", "C").replace("Course b", "C")
    body = re.sub(r'"created_at":"[^"]*"', '"created_at":"T"', body)  # twin setup stamps
    body = re.sub(r'event_id=\d+', 'event_id=0', body)
    return body
cases = [("cancel with reason", "DELETE", "/api/v1/calendar_events/{r1}", {"cancel_reason": "Too busy"}, "mtok"),
         ("cancel without reason", "DELETE", "/api/v1/calendar_events/{r2}", {}, "mtok"),
         ("student past (403)", "DELETE", "/api/v1/calendar_events/{r3}", {}, "mtok"),
         ("teacher deletes past", "DELETE", "/api/v1/calendar_events/{r3}", {}, "ttok"),
         ("teacher deletes other's", "DELETE", "/api/v1/calendar_events/{r4}", {}, "ttok"),
         ("reserve cancel_existing", "POST", "/api/v1/calendar_events/{slot}/reservations", {"cancel_existing": "1"}, "mtok")]
ok = 0
for name, m, p, q, who in cases:
    a, b = req(rails, "a", m, p, q, who), req(rust, "b", m, p, q, who)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        try:
            ja, jb = json.loads(norm("a", a[1])), json.loads(norm("b", b[1]))
            for k in sorted(set(ja) | set(jb)):
                if ja.get(k) != jb.get(k): print("   ", k, str(ja.get(k))[:300], "|", str(jb.get(k))[:300])
        except Exception:
            x, y = norm("a", a[1]), norm("b", b[1])
            i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
            print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
