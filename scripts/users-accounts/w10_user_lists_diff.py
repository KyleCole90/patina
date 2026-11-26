#!/usr/bin/env python3
"""Wave 10 Gate 1: POST /courses/:id/user_lists.json & /accounts/:id/user_lists.json parity diff."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U = S["users"]

def post_json(base, path, who, payload):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    data = json.dumps(payload).encode("utf-8")
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method="POST"), timeout=30)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

cid, aid = S["course_id"], S["account_id"]
email, sis = S["target_email"], S["target_sis"]
CASES = [
    ("course_cc_path_teacher", f"/courses/{cid}/user_lists.json", "teacher", {"v2": True, "search_type": "cc_path", "user_list": f"{email}, unknown@example.com"}),
    ("course_cc_path_array", f"/courses/{cid}/user_lists.json", "teacher", {"v2": True, "search_type": "cc_path", "user_list": [email, "unknown@example.com"]}),
    ("course_unique_id_admin", f"/courses/{cid}/user_lists.json", "admin", {"v2": True, "search_type": "unique_id", "user_list": f"{email}, missing_login@example.com"}),
    ("course_sis_admin", f"/courses/{cid}/user_lists.json", "admin", {"v2": True, "search_type": "sis_user_id", "user_list": f"{sis}, MISSING-SIS"}),
    ("course_sis_teacher_refused", f"/courses/{cid}/user_lists.json", "teacher", {"v2": True, "search_type": "sis_user_id", "user_list": sis}),
    ("account_cc_path_admin", f"/accounts/{aid}/user_lists.json", "admin", {"v2": True, "search_type": "cc_path", "user_list": email}),
    ("course_student_refused", f"/courses/{cid}/user_lists.json", "student", {"v2": True, "search_type": "cc_path", "user_list": email}),
    ("account_student_refused", f"/accounts/{aid}/user_lists.json", "student", {"v2": True, "search_type": "cc_path", "user_list": email}),
    ("anon_refused", f"/courses/{cid}/user_lists.json", None, {"v2": True, "search_type": "cc_path", "user_list": email}),
]

same = diff = 0
for name, path, who, payload in CASES:
    sa, ba = post_json(rails, path, who, payload)
    sb, bb = post_json(rust, path, who, payload)
    try: ja, jb = json.loads(ba), json.loads(bb)
    except Exception: ja, jb = ba, bb
    probs = []
    if sa != sb: probs.append(f"status rails={sa} rust={sb}")
    if ja != jb: probs.append(f"body\n    rails={json.dumps(ja)[:400]}\n    rust ={json.dumps(jb)[:400]}")
    if probs:
        diff += 1; print(f"DIFF {name}\n  " + "\n  ".join(probs))
    else:
        same += 1; print(f"same {name} status={sa}")
print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
