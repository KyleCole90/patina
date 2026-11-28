#!/usr/bin/env python3
"""Gate 1 for discussion_entry#add_entry and #add_reply: compares status and JSON
across identical topic pairs (t_a on Rails, t_b on Rust), including refused users."""
import json, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]


def post(base, path, who, payload, method="POST"):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Content-Type": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[who]),
    }
    data = json.dumps(payload).encode("utf-8")
    r_obj = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(r_obj, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode("utf-8", "replace")


def norm(raw):
    try:
        d = json.loads(raw)
    except ValueError:
        return raw
    if isinstance(d, dict):
        for k in ("id", "parent_id", "root_entry_id", "created_at", "updated_at"):
            if k in d and d[k] is not None:
                d[k] = f"<{k}>"
    return d


CASES = [
    ("add_entry_teacher", f"/api/v1/courses/{c}/discussion_topics/{s['t_a']}/entries",
     f"/api/v1/courses/{c}/discussion_topics/{s['t_b']}/entries", "teacher", {"message": "<p>Hello <b>world</b></p>"}),
    ("add_entry_student", f"/api/v1/courses/{c}/discussion_topics/{s['t_a']}/entries",
     f"/api/v1/courses/{c}/discussion_topics/{s['t_b']}/entries", "student", {"message": "Student entry <script>bad()</script>"}),
    ("add_entry_graded_student_first", f"/api/v1/courses/{c}/discussion_topics/{s['g_a']}/entries",
     f"/api/v1/courses/{c}/discussion_topics/{s['g_b']}/entries", "student", {"message": "<p>graded</p>"}),
    ("add_entry_outsider_403", f"/api/v1/courses/{c}/discussion_topics/{s['t_a']}/entries",
     f"/api/v1/courses/{c}/discussion_topics/{s['t_b']}/entries", "outsider", {"message": "nope"}),
    ("add_reply_student", f"/api/v1/courses/{c}/discussion_topics/{s['t_a']}/entries/{s['e_a']}/replies",
     f"/api/v1/courses/{c}/discussion_topics/{s['t_b']}/entries/{s['e_b']}/replies", "student", {"message": "<p>Reply text</p>"}),
    ("add_reply_rip_403", f"/api/v1/courses/{c}/discussion_topics/{s['rip_a']}/entries/{s['rip_ea']}/replies",
     f"/api/v1/courses/{c}/discussion_topics/{s['rip_b']}/entries/{s['rip_eb']}/replies", "student", {"message": "blocked"}),
    ("add_reply_missing_404", f"/api/v1/courses/{c}/discussion_topics/{s['t_a']}/entries/9999999/replies",
     f"/api/v1/courses/{c}/discussion_topics/{s['t_b']}/entries/9999999/replies", "student", {"message": "missing"}),
    # graded and differentiated (section override): teacher entries, then a student's first
    ("add_entry_da_teacher", f"/api/v1/courses/{c}/discussion_topics/{s['da_a']}/entries",
     f"/api/v1/courses/{c}/discussion_topics/{s['da_b']}/entries", "teacher", {"message": "<p>teacher da</p>"}),
    ("add_entry_da_student", f"/api/v1/courses/{c}/discussion_topics/{s['da_a']}/entries",
     f"/api/v1/courses/{c}/discussion_topics/{s['da_b']}/entries", "student", {"message": "<p>student da</p>"}),
    # PUT: an entry edit with `plaintext_message` (format_message of plain text)
    ("update_plaintext", f"/api/v1/courses/{c}/discussion_topics/{s['t_a']}/entries/{s['e_a']}",
     f"/api/v1/courses/{c}/discussion_topics/{s['t_b']}/entries/{s['e_b']}", "teacher", {"plaintext_message": "i had a spleling error"}),
    ("update_plaintext_lines", f"/api/v1/courses/{c}/discussion_topics/{s['t_a']}/entries/{s['e_a']}",
     f"/api/v1/courses/{c}/discussion_topics/{s['t_b']}/entries/{s['e_b']}", "teacher", {"plaintext_message": "two\nlines"}),
]

ok = 0
for name, pa, pb, who, payload in CASES:
    m = "PUT" if name.startswith("update_") else "POST"
    sa, ba = post(rails, pa, who, payload, m)
    sb, bb = post(rust, pb, who, payload, m)
    diffs = []
    if sa != sb:
        diffs.append(f"status {sa} != {sb}")
    try:
        ja, jb = norm(ba), norm(bb)
        if ja != jb:
            diffs.append(f"JSON rails={ja!r} rust={jb!r}")
    except Exception as e:
        diffs.append(f"parse err {e}: rails={ba[:120]!r} rust={bb[:120]!r}")
    same = not diffs
    ok += bool(same)
    print("SAME" if same else "DIFF", name, sa, sb, "; ".join(diffs))

print(f"{ok} of {len(CASES)} identical")
sys.exit(0 if ok == len(CASES) else 1)
