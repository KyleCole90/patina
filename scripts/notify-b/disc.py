#!/usr/bin/env python3
"""Gate 1 for discussion broadcasts: entries, replies, topic and announcement create."""
import datetime, json, os, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
KEYS = ("draft", "course", "unpub", "group", "topic", "first", "ann", "gtopic", "teacher", "s1", "s2", "outsider")
def req(base, side, tok, path, q, step, method="POST"):
    d = s["sides"][side]
    # one minute per case: entries made under one frozen clock tie on created_at
    now = (datetime.datetime.fromisoformat(s["now"].replace("Z", "+00:00")) + datetime.timedelta(minutes=step)).isoformat()
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": now, "X-Canvas-Test-Time-Frozen": "1"}
    if tok: h["Authorization"] = "Bearer " + d[tok]
    for k in KEYS: path = path.replace("{" + k + "}", str(d[k]))
    r = urllib.request.Request(f"{base}{path}", data=urllib.parse.urlencode(q).encode(), headers=h, method=method)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode(), resp.headers
def norm(side, body):
    d = s["sides"][side]
    # ids that differ between the twins: anonymous ids (base 36 user ids) and row ids
    body = re.sub(r'"anonymous_id":"[0-9a-z]+"', '"anonymous_id":"X"', body)
    body = re.sub(r'"(id|parent_id|root_entry_id|discussion_topic_id|position)":\d+', r'"\1":N', body)
    for k in KEYS:
        body = re.sub(rf"(?<![\d-]){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'(entries|users|discussion_topics|entry_id=|entry-)/?\d+', r'\1N', body)
    body = re.sub(r'"(created_at|updated_at|posted_at|last_reply_at|uuid|lti_id)":"[^"]*"', r'"\1":"X"', body)
    body = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', body)
    return re.sub(r'(teacher|sone|stwo|outsider)[ab]\b', r'\1', body).replace(" a\"", "\"").replace(" b\"", "\"")
C, G = "/api/v1/courses/{course}", "/api/v1/groups/{group}"
cases = [
    ("s1 entry on topic", "s1tok", C + "/discussion_topics/{topic}/entries", {"message": "<p>my take</p>"}),
    ("s2 reply to first", "s2tok", C + "/discussion_topics/{topic}/entries/{first}/replies", {"message": "<p>more</p>"}),
    ("teacher entry on topic", "tok", C + "/discussion_topics/{topic}/entries", {"message": "<p>noted</p>"}),
    ("s1 entry on announcement", "s1tok", C + "/discussion_topics/{ann}/entries", {"message": "<p>thanks</p>"}),
    ("teacher entry on own announcement", "tok", C + "/discussion_topics/{ann}/entries", {"message": "<p>you are welcome</p>"}),
    ("s2 entry on group topic", "s2tok", G + "/discussion_topics/{gtopic}/entries", {"message": "<p>group</p>"}),
    ("outsider entry (401)", "otok", C + "/discussion_topics/{topic}/entries", {"message": "<p>x</p>"}),
    ("logged out entry", None, C + "/discussion_topics/{topic}/entries", {"message": "<p>x</p>"}),
    ("teacher creates topic", "tok", C + "/discussion_topics", {"title": "Week 2", "message": "<p>discuss</p>", "published": "true"}),
    ("teacher creates draft topic", "tok", C + "/discussion_topics", {"title": "Draft", "message": "<p>later</p>"}),
    ("teacher creates announcement", "tok", C + "/discussion_topics", {"title": "Exam", "message": "<p>friday</p>", "is_announcement": "true"}),
    ("delayed announcement", "tok", C + "/discussion_topics", {"title": "Soon", "message": "<p>soon</p>", "is_announcement": "true", "delayed_post_at": "2026-12-01T00:00:00Z"}),
    ("announcement in unpublished course", "tok", "/api/v1/courses/{unpub}/discussion_topics", {"title": "Quiet", "message": "<p>shh</p>", "is_announcement": "true"}),
    ("s1 creates topic", "s1tok", C + "/discussion_topics", {"title": "Student topic", "message": "<p>q</p>"}),
    ("outsider creates topic (401)", "otok", C + "/discussion_topics", {"title": "No", "message": "<p>no</p>"}),
    ("PUT s1 publishes draft (401)", "s1tok", C + "/discussion_topics/{draft}", {"published": "true"}),
    ("PUT logged out", None, C + "/discussion_topics/{draft}", {"published": "true"}),
    ("PUT teacher publishes draft", "tok", C + "/discussion_topics/{draft}", {"published": "true", "message": "<p>plan v2</p>"}),
    ("PUT teacher edits active topic", "tok", C + "/discussion_topics/{topic}", {"message": "<p>hello again</p>"}),
]
ok = 0
for step, (name, tok, path, q) in enumerate(cases):
    m = "PUT" if name.startswith("PUT") else "POST"
    a, b = req(rails, "a", tok, path, q, step, m), req(rust, "b", tok, path, q, step, m)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, side, s["sides"][side]["course"])
