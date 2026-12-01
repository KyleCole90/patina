#!/usr/bin/env python3
"""Gate 1: discussion entries and replies with a multipart `attachment` file part."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
VERBOSE = len(sys.argv) > 3
s = json.load(sys.stdin)
B = "----w16boundary"
def body(fields, files):
    out = b""
    for k, v in fields:
        out += f'--{B}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
    for k, name, ct, data in files:
        out += f'--{B}\r\nContent-Disposition: form-data; name="{k}"; filename="{name}"\r\nContent-Type: {ct}\r\n\r\n'.encode() + data + b"\r\n"
    return out + f"--{B}--\r\n".encode()
def post(base, side, who, path, fields, files):
    d = s["sides"][side]
    # user files share one namespace, so each side uploads its own bytes (md5 dedupe stays within a side)
    files = [(k, n, ct, data[:-1] + side.encode() if data else data) for k, n, ct, data in files]
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": f"multipart/form-data; boundary={B}",
         "Authorization": "Bearer " + d[who]}
    url = base + path.format(**d)
    r = urllib.request.Request(url, data=body(fields, files), headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
ID_KEYS = "id|user_id|parent_id|discussion_topic_id|root_entry_id|folder_id|attachment_id|context_id|editor_id"
def norm(side, b):
    d = s["sides"][side]
    for k in ("root", "course", "closed", "topic", "top", "ctopic", "graded", "teacher", "student"):
        b = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), b)
    b = re.sub(r'"(created_at|updated_at|modified_at)":"[^"]*"', r'"\1":"T"', b)
    b = re.sub(rf'"({ID_KEYS})":\d+', r'"\1":0', b)
    b = re.sub(r'/(files|users)/\d+', r'/\1/0', b)
    b = re.sub(r'(verifier|uuid)=[A-Za-z0-9]+', r'\1=V', b)
    b = re.sub(r'"uuid":"[^"]*"', '"uuid":"U"', b)
    b = re.sub(r'"anonymous_id":"[^"]*"', '"anonymous_id":"A"', b)
    b = re.sub(r'(teacher|student|Course |Closed )[ab]', r'\1', b)
    return b
txt = ("text/plain", b"hello\n")
big = ("text/plain", b"x" * 2048)
E = "/api/v1/courses/{course}/discussion_topics/{topic}/entries.json"
cases = [
    ("teacher entry, first file (creates unfiled folder)", "ttok", E, [("message", "with file")], [("attachment", "txt.txt", *txt)]),
    ("teacher entry, same name (renamed)", "ttok", E, [("message", "again")], [("attachment", "txt.txt", *txt)]),
    ("teacher reply with file", "ttok", "/api/v1/courses/{course}/discussion_topics/{topic}/entries/{top}/replies.json", [("message", "reply")], [("attachment", "txt.txt", *txt)]),
    ("student entry with file", "stok", E, [("message", "student")], [("attachment", "s.txt", *txt)]),
    ("student, forum attachments off (no attach)", "stok", "/api/v1/courses/{closed}/discussion_topics/{ctopic}/entries.json", [("message", "closed")], [("attachment", "s.txt", *txt)]),
    ("teacher, empty file", "ttok", E, [("message", "empty")], [("attachment", "e.txt", "text/plain", b"")]),
    ("teacher, file without content type", "ttok", E, [("message", "noct")], [("attachment", "n.pdf", "application/octet-stream", b"%PDF-1")]),
    ("teacher, 2KB file (quota check, fallback)", "ttok", E, [("message", "big")], [("attachment", "big.txt", *big)]),
    ("teacher, graded topic (fallback)", "ttok", "/api/v1/courses/{course}/discussion_topics/{graded}/entries.json", [("message", "g")], [("attachment", "g.txt", *txt)]),
    ("outsider refused", "otok", E, [("message", "x")], [("attachment", "o.txt", *txt)]),
]
ok = 0
for name, who, path, fields, files in cases:
    a, b = post(rails, "a", who, path, fields, files), post(rust, "b", who, path, fields, files)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if VERBOSE: print("   A", norm("a", a[1])[:3000])
    if not same:
        x, y = norm("a", a[1]), norm("b", b[1])
        i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
        print("   at", i, x[max(0, i - 150):i + 200], "\n   vs", y[max(0, i - 150):i + 200])
print(f"{ok}/{len(cases)} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["course"], d["closed"], d["teacher"], d["student"])
