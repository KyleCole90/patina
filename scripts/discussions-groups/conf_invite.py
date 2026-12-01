#!/usr/bin/env python3
"""Gate 1: creating a calendar event with a conference with a Web Conference Invitation."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, q):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d["tok"], "Content-Type": "application/json"}
    body = json.dumps({"calendar_event": {"context_code": f"course_{d['course']}", "title": "API Test", **q}}).encode()
    r = urllib.request.Request(base + "/api/v1/calendar_events.json", data=body, headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    body = re.sub(rf"(?<!\d){d['course']}(?!\d)", "C", body)
    body = re.sub(r'"(id|conference_key|uuid|join_url|url|html_url|created_at|updated_at)":("[^"]*"|\d+)', r'"\1":0', body)
    body = re.sub(r'/(calendar_events|conferences)/\d+', r'/\1/0', body)
    body = re.sub(r'event_id=\d+', 'event_id=0', body)
    # twin setup user ids: student then teacher on both sides (checked by hand)
    body = re.sub(r'"users":\[[\d,]*\]', lambda m: '"users":[' + ",".join("N" for _ in m.group(0).split(",")) + "]", body)
    return re.sub(r'(teacher|student)[ab]', r'\1', body).replace("Course a", "X").replace("Course b", "X")
cases = [("event with BBB conference", {"web_conference": {"conference_type": "BigBlueButton", "title": "BBB Conference"}})]
ok = 0
for name, q in cases:
    a, b = req(rails, "a", q), req(rust, "b", q)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
