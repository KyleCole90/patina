#!/usr/bin/env python3
"""Gate 1: assignment[group_category_id] on PUT discussion_topics/:id (graded and ungraded topics)."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def put(base, side, topic, cat, who):
    d = s["sides"][side]
    payload = {"assignment": {"group_category_id": str(d["cat"]) if cat else ""}}
    method, form = "PUT", False
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded" if form else "application/json",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d[who]}
    r = urllib.request.Request(f"{base}/api/v1/courses/{d['course']}/discussion_topics/{d[topic]}", data=(urllib.parse.urlencode(payload) if form else json.dumps(payload)).encode(), headers=h, method=method)
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("course", "plain", "replied", "ungraded", "cat"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(created_at|updated_at|last_reply_at|posted_at|modified_at)":"[^"]*"', r'"\1":"T"', body)
    body = re.sub(r'"(assignment_id|id|user_id|assignment_group_id|author_id|editor_id|error_report_id|discussion_topic_id|course_id|group_category_id)":\d+', r'"\1":0', body)
    body = re.sub(r'/(assignments|users)/\d+', r'/\1/0', body)
    body = re.sub(r'assignment_id=\d+', 'assignment_id=0', body)
    # twin fixtures: the children's and groups' ids
    body = re.sub(r'"topic_children":\[[\d,]*\]', '"topic_children":[N]', body)
    body = re.sub(r'"group_id":\d+', '"group_id":0', body)
    body = re.sub(r'(teacher|Course )[ab]', r'\1', body)
    # twin fixtures: each side's feed code, file and folder
    body = re.sub(r'enrollment_[A-Za-z0-9]+\.rss', 'enrollment_F.rss', body)
    body = re.sub(r'"folder_id":\d+', '"folder_id":0', body)
    body = re.sub(r'/files/\d+/', '/files/0/', body)
    body = re.sub(r'(verifier|uuid)=[A-Za-z0-9]+', r'\1=V', body)
    body = re.sub(r'"(uuid|anonymous_id)":"[^"]*"', r'"\1":"U"', body)
    # twin fixtures: per-assignment lti uuids and the JWT signed over them
    body = re.sub(r'"secure_params":"[^"]*"', '"secure_params":"J"', body)
    body = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', body)
    return body
G = lambda side: s["sides"][side]["cat"]
cases = [("student refused", "plain", "GCAT", "stok"),
         ("teacher groups the graded topic", "plain", "GCAT", "tok"),
         ("same category again", "plain", "GCAT", "tok"),
         ("teacher groups the ungraded topic with a file", "ungraded", "GCAT", "tok"),
         ("topic with replies (fallback)", "replied", "GCAT", "tok"),
         ("empty category (fallback)", "replied", "", "tok")]
ok = 0
for name, topic, cat, who in cases:
    a, b = put(rails, "a", topic, cat, who), put(rust, "b", topic, cat, who)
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
