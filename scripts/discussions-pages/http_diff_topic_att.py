#!/usr/bin/env python3
"""Gate 1 for `discussion_topic#update` on topics with an attachment: each
case sends the same PUT to Rails (topic A) and Rust (topic B), then compares
status, headers and JSON with the pair's ids normalized, and the saved rows.
Usage: http_diff_topic_att.py RAILS_URL RUST_URL SETUP_JSON|-"""
import json, os, subprocess, sys, urllib.parse, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
HEADERS = ["content-type", "cache-control", "pragma", "www-authenticate", "location"]
DB = os.environ.get("CANVAS_DATABASE_TEST", "canvas_test_10")
c = s["course_id"]


def put(base, topic, token, form, method="PUT"):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1",
         "Content-Type": "application/x-www-form-urlencoded"}
    if token:
        h["Authorization"] = "Bearer " + s[token]
    data = urllib.parse.urlencode(form).encode()
    r = urllib.request.Request(f"{base}/api/v1/courses/{c}/discussion_topics/{topic}", data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    body = resp.read()
    return resp.status, {k: resp.headers.get(k) for k in HEADERS}, json.loads(body) if body else None


def rows(p):
    q = (f"SELECT t.title, t.message, t.workflow_state, t.locked, t.podcast_enabled, t.discussion_type, "
         f"a.locked, a.workflow_state FROM discussion_topics t JOIN attachments a ON a.id = t.attachment_id "
         f"WHERE t.id = {p['topic']}")
    return subprocess.run(["psql", "-h", "postgres", "-U", "postgres", "-At", DB, "-c", q],
                          capture_output=True, text=True, env={**os.environ, "PGPASSWORD": os.environ["POSTGRES_PASSWORD"]}).stdout


def norm(v, p):
    t = json.dumps(v, sort_keys=True)
    for k in ("topic", "att"):
        t = t.replace(str(p[k]), k.upper())
    return t.replace(p["uuid"], "UUID")


CASES = {
    "title": ("teacher", {"title": "New title"}),
    "message": ("teacher", {"message": "<p>new</p>"}),
    "podcast": ("teacher", {"podcast_has_student_posts": "1"}),
    "type": ("teacher", {"discussion_type": "threaded"}),
    "unpublish": ("teacher", {"published": "false"}),
    "lock": ("teacher", {"locked": "true"}),
    "student": ("student", {"title": "x"}),
    "outsider": ("outsider", {"title": "x"}),
    "anon": (None, {"title": "x"}),
    # destroy re-syncs the file's lock: a deleted topic locks it only by its dates
    "destroy": ("teacher", None),
    "destroy_locked": ("teacher", None),
}
same = diffs = 0
for name, (who, form) in CASES.items():
    pr, pu = s["pairs"][name]["rails"], s["pairs"][name]["rust"]
    m = "DELETE" if form is None else "PUT"
    a, b = put(rails, pr["topic"], who, form or {}, m), put(rust, pu["topic"], who, form or {}, m)
    na, nb = norm(a, pr), norm(b, pu)
    ra, rb = rows(pr), rows(pu)
    if na == nb and ra == rb:
        same += 1
    else:
        diffs += 1
        print(f"DIFF {name}:\n  rails={na[:800]}\n  rust ={nb[:800]}\n  rows {ra!r} vs {rb!r}")
print(f"\nHTTP parity: {same} of {same + diffs} identical")
sys.exit(1 if diffs else 0)
