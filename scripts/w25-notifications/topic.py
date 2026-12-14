#!/usr/bin/env python3
"""Gate 1 for New Discussion Topic / New Announcement broadcasts."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, who, method, path, q):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(d[who])
    path = re.sub(r"\{(\w+)\}", lambda m: str(d[m.group(1)]), path)
    q = [(k, re.sub(r"\{(\w+)\}", lambda m: str(d[m.group(1)]), v)) for k, v in q]
    r = urllib.request.Request(f"{base}{path}", data=urllib.parse.urlencode(q).encode(), headers=h, method=method)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in sorted(d, key=lambda k: -len(str(d[k]))):
        if isinstance(d[k], int): body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(id|user_id|root_topic_id|assignment_id|context_id|position|discussion_topic_id|root_account_id)":\d+', r'"\1":N', body)
    body = re.sub(r'"(created_at|updated_at|last_reply_at|posted_at|delayed_post_at|lock_at|todo_date)":"[^"]*"', r'"\1":"X"', body)
    body = re.sub(r'(discussion_topics|announcements|users|files|courses|groups)/\d+', r'\1/N', body)
    body = re.sub(r'"(uuid|lti_context_id|anonymous_id)":"[^"]*"', r'"\1":"U"', body)
    body = re.sub(r'\b(teacher|ta|designer|stone|sttwo)[ab]\b', r'\1', body)
    return re.sub(r'\b(Course|Group|Draft|S1|S2|Cat) [ab]\b', r'\1', body)
T = "/api/v1/courses/{course}/discussion_topics"
cases = [
    ("section-specific topic", "tp", "POST", T, [("title", "Sec"), ("message", "<p>hello</p>"), ("published", "true"), ("specific_sections", "{s1}")]),
    ("locked topic (admins only)", "tp", "POST", T, [("title", "Locked"), ("message", "<p>x</p>"), ("published", "true"), ("lock_at", "2026-11-20T00:00:00Z")]),
    ("locked announcement", "tp", "POST", T, [("title", "Ann"), ("message", "<p>a</p>"), ("is_announcement", "true"), ("lock_at", "2026-11-20T00:00:00Z")]),
    ("group topic", "tp", "POST", "/api/v1/groups/{group}/discussion_topics", [("title", "Grp"), ("message", "<p>g</p>"), ("published", "true")]),
    ("publish section draft", "tp", "PUT", T + "/{draft}", [("published", "true")]),
    ("student creates", "sp", "POST", T, [("title", "No"), ("message", "x"), ("published", "true"), ("specific_sections", "{s1}")]),
    ("student announcement refused", "sp", "POST", T, [("title", "No"), ("message", "x"), ("is_announcement", "true")]),
    ("logged out", None, "POST", T, [("title", "No"), ("message", "x"), ("published", "true")]),
]
ok = 0
for name, who, method, path, q in cases:
    a, b = req(rails, "a", who, method, path, q), req(rust, "b", who, method, path, q)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, side)
