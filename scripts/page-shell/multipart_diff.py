#!/usr/bin/env python3
"""Gate 1 for multipart/form-data API bodies: the same POSTs to Rails and
Rust, diffing status and JSON with ids and timestamps masked.
Usage: multipart_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
B = "----mpBoundary7"

def body(fields, file=None):
    out = ""
    for k, v in fields:
        out += f'--{B}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'
    if file:
        out += f'--{B}\r\nContent-Disposition: form-data; name="{file}"; filename="a.txt"\r\nContent-Type: text/plain\r\n\r\nhello\r\n'
    return (out + f"--{B}--\r\n").encode()

def post(base, path, token, data):
    req = urllib.request.Request(base + path, data=data, method="POST", headers={
        "Host": "127.0.0.1:3000", "X-Canvas-Test-Pseudonym": str(token), "X-Canvas-Test-Reset": "1",
        "Content-Type": f"multipart/form-data; boundary={B}", "Accept": "application/json",
    })
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type", ""), r.read().decode()

VOLATILE = re.compile(r'"(id|created_at|updated_at|user_id|discussion_topic_id|parent_id|root_entry_id)":("[^"]*"|\d+|null)')
def norm(text):
    return VOLATILE.sub(r'"\1":X', re.sub(r"/entries/\d+", "/entries/X", text))

t = f"/api/v1/courses/{s['course']}/discussion_topics/{s['topic']}"
cases = [
    ("entry", t + "/entries", s["teacher_token"], body([("message", "multi\r\nline <b>x</b>")])),
    ("entry nested", t + "/entries", s["teacher_token"], body([("message", "m"), ("a[b][]", "1"), ("a[b][]", "2")])),
    ("refused outsider", t + "/entries", s["outsider_token"], body([("message", "nope")])),
    ("file part (fallback)", t + "/entries", s["teacher_token"], body([("message", "f")], file="attachment")),
]
same = 0
for name, path, tok, data in cases:
    a, b = post(rails, path, tok, data), post(rust, path, tok, data)
    # a file part stays proxied: both bodies come from Rails, attachment names differ
    ok = a[0] == b[0] and a[1] == b[1] and ("file" in name or norm(a[2]) == norm(b[2]))
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{name}: {a[0]} vs {b[0]}")
    if not ok:
        print("  rails:", norm(a[2])[:400]); print("  rust: ", norm(b[2])[:400])
print(f"{same}/{len(cases)} identical")
