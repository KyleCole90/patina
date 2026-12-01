#!/usr/bin/env python3
"""Gate 1: POST /api/v1/courses/:id/discussion_topics/:id/duplicate for graded and checkpointed topics."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
VERBOSE = len(sys.argv) > 3
s = json.load(sys.stdin)
def post(base, side, who, topic):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(d[who])}
    r = urllib.request.Request(f"{base}/api/v1/courses/{d['course']}/discussion_topics/{d[topic]}/duplicate", data=b"{}", headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, b):
    d = s["sides"][side]
    # `assignment.sub_assignments` has no ORDER BY: checkpoints come in each side's
    # heap order, which differs between twin fixtures, so sort that one list
    try:
        j = json.loads(b)
        def walk(x):
            if isinstance(x, dict):
                for k, v in x.items():
                    if k == "checkpoints" and isinstance(v, list): v.sort(key=lambda c: c.get("tag") or "")
                    walk(v)
            elif isinstance(x, list):
                for v in x: walk(v)
        walk(j)
        b = json.dumps(j, separators=(",", ":"), ensure_ascii=False)
    except ValueError:
        pass
    for k in ("course", "cp", "plain", "ungraded", "other"):
        b = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), b)
    b = re.sub(r'"(id|assignment_id|user_id|author_id|assignment_group_id|discussion_topic_id|course_id|editor_id|duplicate_of_id|original_assignment_id|parent_assignment_id)":\d+', r'"\1":0', b)
    b = re.sub(r'/(assignments|users|discussion_topics)/\d+', r'/\1/0', b)
    b = re.sub(r'assignment_id=\d+', 'assignment_id=0', b)
    b = re.sub(r'enrollment_[A-Za-z0-9]+\.rss', 'enrollment_F.rss', b)
    b = re.sub(r'"(lti_context_id|secure_params|uuid|anonymous_id)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'(teacher|student|Course )[ab]', r'\1', b)
    return b
cases = [
    ("student refused", "student_p", "cp"),
    ("teacher duplicates the checkpointed topic", "teacher_p", "cp"),
    ("teacher duplicates it again (Copy 2)", "teacher_p", "cp"),
    ("teacher duplicates a plain graded topic", "teacher_p", "plain"),
    ("teacher duplicates an ungraded topic", "teacher_p", "ungraded"),
]
ok = 0
for name, who, topic in cases:
    a, b = post(rails, "a", who, topic), post(rust, "b", who, topic)
    na, nb = norm("a", a[1]), norm("b", b[1])
    same = a[0] == b[0] and na == nb
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if VERBOSE: print("   A", na[:1500])
    if not same:
        try:
            ja, jb = json.loads(na), json.loads(nb)
            for k in sorted(set(ja) | set(jb)):
                if ja.get(k) != jb.get(k): print("   ", k, str(ja.get(k))[:400], "|", str(jb.get(k))[:400])
        except Exception:
            i = next((i for i in range(min(len(na), len(nb))) if na[i] != nb[i]), min(len(na), len(nb)))
            print("   at", i, na[max(0, i - 150):i + 200], "\n   vs", nb[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab":
    print("IDS", side, s["sides"][side]["course"])
