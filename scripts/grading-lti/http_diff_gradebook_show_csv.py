#!/usr/bin/env python3
"""Gate 1: GET /courses/:id/gradebook ENV after a CSV export (both gradebook versions)."""
import json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
KEYS = ("attachment", "attachment_url", "gradebook_csv_progress")


def env(base, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    req = urllib.request.Request(f"{base}/courses/{s['course_id']}/gradebook", headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode()
    served = r.headers.get("X-Served-By") or r.headers.get("x-canvas-served-by")
    m = re.search(r"ENV = (\{.*?\});\n", body, re.S)
    if not m:
        return r.status, served, body[:300]
    opts = json.loads(m.group(1)).get("GRADEBOOK_OPTIONS", {})
    out = {k: opts.get(k, "<absent>") for k in KEYS}
    txt = json.dumps(out, sort_keys=True)
    uid = s[who + "_id"]
    txt = re.sub(r'"(created_at|updated_at|modified_at)": "[^"]*"', r'"\1": "T"', txt)
    txt = re.sub(r"verifier=[\w-]+", "verifier=V", txt)
    txt = re.sub(r'"md5": "[^"]*"', '"md5": "M"', txt)
    for k in ("id", "context_id", "folder_id", "user_id", "root_account_id", "delayed_job_id"):
        txt = re.sub(rf'"{k}": "?\d+"?', lambda mm: re.sub(r"\d+", "N", mm.group(0)), txt)
    txt = re.sub(rf"/users/{uid}/files/\d+", "/users/U/files/A", txt)
    return r.status, served, txt


same = total = 0
for a, b in (("r", "u"), ("ri", "ui")):
    x, y = env(rails, a), env(rust, b)
    total += 1
    print(f"{a}: rust served-by={y[1]}")
    if (x[0], x[2]) == (y[0], y[2]):
        same += 1
    else:
        print(f"DIFF {a}\n  rails {x}\n  rust  {y}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
