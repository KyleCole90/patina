#!/usr/bin/env python3
"""Gate 1 for group-category topic writes: update a root topic, duplicate it, and a
student duplicating their group topic. Rails writes to course "a", Rust to the
identical course "b"; numbers are normalized. The .sh compares the child topics."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))


def call(base, method, path, who, payload=None):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Content-Type": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[who]),
    }
    data = json.dumps(payload).encode() if payload is not None else None
    r_obj = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(r_obj, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def norm(body):
    return re.sub(r"\d+", "N", body)


CASES = [
    ("update_root_title", "PUT", "/api/v1/courses/{course}/discussion_topics/{root}", "teacher", {"title": "Root Renamed"}),
    ("duplicate_root", "POST", "/api/v1/courses/{course}/discussion_topics/{root}/duplicate", "teacher", None),
    ("create_group_topic_teacher", "POST", "/api/v1/courses/{course}/discussion_topics", "teacher", {"title": "New Set", "message": "<p>n</p>", "group_category_id": "{cat}", "published": True}),
    ("create_group_topic_student_400", "POST", "/api/v1/courses/{course}/discussion_topics", "student", {"title": "Stu Set", "message": "<p>s</p>", "group_category_id": "{cat}"}),
    ("student_duplicate_group_topic", "POST", "/api/v1/groups/{group}/discussion_topics/{gtopic}/duplicate", "student", None),
]
ok = 0
for name, method, path, who, payload in CASES:
    fa = {k: s[f"{k}_a"] for k in ("course", "root", "group", "gtopic", "cat")}
    fb = {k: s[f"{k}_b"] for k in ("course", "root", "group", "gtopic", "cat")}
    pa = json.loads(json.dumps(payload).replace("{cat}", str(fa["cat"]))) if payload else payload
    pb = json.loads(json.dumps(payload).replace("{cat}", str(fb["cat"]))) if payload else payload
    sa, ba = call(rails, method, path.format(**fa), who, pa)
    sb, bb = call(rust, method, path.format(**fb), who, pb)
    same = sa == sb and norm(ba) == norm(bb)
    ok += same
    print("SAME" if same else "DIFF", name, sa, sb)
    if not same:
        a, b = norm(ba), norm(bb)
        i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
        print("   rails:", a[max(0, i - 120):i + 200])
        print("   rust: ", b[max(0, i - 120):i + 200])
print(f"{ok} of {len(CASES)} identical")
