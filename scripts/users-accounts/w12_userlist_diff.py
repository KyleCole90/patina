#!/usr/bin/env python3
"""Wave 12 Gate 1: POST user_lists (UserListV2 with UserList::Parsing), Rails vs Rust."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U, AID, CID = S["users"], S["account_id"], S["course_id"]

def req(base, path, who, payload):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": "0", "Content-Type": "application/json"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=json.dumps(payload).encode(), headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return r.status, r.read().decode("utf-8", "replace")

RFC = '"Admin User" <admin@example.com>, "User, Other" <other@example.com>; Jane Q <missing@example.com>\n<nobody@example.com>\n\n(801) 555-1234, plain_login, \'Single\' <s@example.com>, a@b@c.com, bob @x.com'
ARR = ['"Admin User" <admin@example.com>', "  other@example.com ", "Missing Person <mp@example.com>", "8015551234", "weird\tlogin", "student@example.com"]
CASES = [
    ("v2 str unique_id course", f"/courses/{CID}/user_lists.json", "admin", {"v2": True, "search_type": "unique_id", "user_list": RFC}),
    ("v2 str cc_path account", f"/accounts/{AID}/user_lists.json", "admin", {"v2": True, "search_type": "cc_path", "user_list": '"Admin User" <admin@example.com>, Other <OTHER@example.com>, gone@example.com'}),
    ("v2 arr unique_id course", f"/courses/{CID}/user_lists.json", "admin", {"v2": True, "search_type": "unique_id", "user_list": ARR}),
    ("v2 arr cc_path course", f"/courses/{CID}/user_lists.json", "admin", {"v2": True, "search_type": "cc_path", "user_list": ["Student <student@example.com>", "x@y.com"]}),
    ("v2 dup addresses", f"/courses/{CID}/user_lists.json", "admin", {"v2": True, "search_type": "unique_id", "user_list": "gone@example.com, gone@example.com"}),
    ("v2 refused student", f"/courses/{CID}/user_lists.json", "student", {"v2": True, "search_type": "unique_id", "user_list": RFC}),
    ("v2 anon", f"/courses/{CID}/user_lists.json", None, {"v2": True, "search_type": "unique_id", "user_list": RFC}),
]
same = 0
for tag, path, who, payload in CASES:
    a, b = req(rails, path, who, payload), req(rust, path, who, payload)
    def j(x):
        try: return json.loads(x[1])
        except ValueError: return x[1][:300]
    ok = a[0] == b[0] and j(a) == j(b)
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{tag}: {a[0]}/{b[0]}")
    if not ok: print(f"  rails={json.dumps(j(a))[:1500]}\n  rust ={json.dumps(j(b))[:1500]}")
print(f"{same}/{len(CASES)} identical")
