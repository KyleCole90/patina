#!/usr/bin/env python3
"""Gate 1: locking and unlocking graded topics through PUT discussion_topics/:id."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def put(base, side, topic, payload, method="PUT", form=False):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded" if form else "application/json",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d["tok"]}
    r = urllib.request.Request(f"{base}/api/v1/courses/{d['course']}/discussion_topics/{d[topic]}", data=(urllib.parse.urlencode(payload) if form else json.dumps(payload)).encode(), headers=h, method=method)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("course", "past", "nodue", "future"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(created_at|updated_at|last_reply_at|posted_at)":"[^"]*"', r'"\1":"T"', body)
    body = re.sub(r'"(assignment_id|id|user_id|assignment_group_id|author_id|editor_id|error_report_id|discussion_topic_id|course_id)":\d+', r'"\1":0', body)
    body = re.sub(r'/(assignments|users)/\d+', r'/\1/0', body)
    body = re.sub(r'assignment_id=\d+', 'assignment_id=0', body)
    body = re.sub(r'(teacher|Course )[ab]', r'\1', body)
    # twin fixtures: per-assignment lti uuids and the JWT signed over them
    body = re.sub(r'"secure_params":"[^"]*"', '"secure_params":"J"', body)
    body = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', body)
    return body
cases = [("lock past-due", "past", {"locked": True}), ("unlock past-due", "past", {"locked": False}),
         ("lock no due date", "nodue", {"locked": "true"}), ("lock future due (500, fallback)", "future", {"locked": True}),
         ("lock with assignment params (fallback)", "nodue", {"locked": True, "assignment": {"points_possible": 5}}),
         ("form POST _method=put", "past", {"_method": "put", "locked": "false"}, "POST", True),
         ("json POST _method=put (404)", "past", {"_method": "put", "locked": True}, "POST"),
         ("form POST without _method (404)", "past", {"locked": "true"}, "POST", True)]
ok = 0
for name, topic, p, *m in cases:
    a, b = put(rails, "a", topic, p, *m), put(rust, "b", topic, p, *m)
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
            print("   at", i, x[max(0, i - 100):i + 150], "\n   vs", y[max(0, i - 100):i + 150])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["course"])
