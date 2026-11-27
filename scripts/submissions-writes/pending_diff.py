"""Gate 1: files#create_pending intents, Rails vs Rust. Usage: RAILS RUST SETUP_JSON
Each server creates its own pending attachment, so ids, uuids and signed
policies differ; they are masked, and the created rows are compared instead."""
import json, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_5",
                           "-tA", "-c", q], capture_output=True, text=True).stdout.strip()
last = [None]
def req(base, who, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(s[who]), "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest"}
    data = urllib.parse.urlencode(form).encode()
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + "/files/pending", data=data, headers=h, method="POST"))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode()
    row = sql("select a.context_type, a.context_id, a.file_state, a.workflow_state, a.display_name, f.full_name, a.user_id "
              "from attachments a left join folders f on f.id=a.folder_id order by a.id desc limit 1")
    if row == last[0]:
        row = "(no new attachment)"
    else:
        last[0] = row
    masked = re.sub(r'"(Signature|Policy|key)":"[^"]*"', r'"\1":"X"', body)
    masked = re.sub(r'quota_exemption=[0-9a-f]+', 'quota_exemption=X', masked)
    masked = re.sub(r'\d{3,}', 'N', masked)
    return r.status, masked, row
c = s["course"]; me = s["s1"]
F = lambda **kw: {f"attachment[{k}]": v for k, v in kw.items()}
base = dict(filename="a.txt", content_type="text/plain", size="10", on_duplicate="rename")
cases = [
    ("t1", F(context_code=f"course_{c}", asset_string=f"assignment_{s['up']}", intent="submit", **base)),
    ("t1", F(context_code=f"user_{me}", asset_string=f"assignment_{s['up']}", intent="submit", **base)),
    ("t1", F(context_code=f"course_{c}", asset_string=f"assignment_{s['txt']}", intent="submit", **base)),  # :nothing
    ("out", F(context_code=f"course_{c}", asset_string=f"assignment_{s['up']}", intent="submit", **base)),  # refused
    ("t1", F(context_code=f"user_{me}", asset_string=f"assignment_{s['gd']}", intent="submit", **base)),
    ("out", F(context_code=f"user_{s['oid']}", asset_string=f"assignment_{s['gd']}", intent="submit", **base)),  # refused
    ("t1", F(context_code=f"course_{c}", asset_string="undefined", intent="attach_discussion_file", **base)),
    ("teacher", F(context_code=f"course_{c}", asset_string="undefined", intent="attach_discussion_file", **base)),
    ("t1", F(context_code=f"course_{s['locked']}", asset_string="undefined", intent="attach_discussion_file", **base)),  # refused
    ("out", F(context_code=f"course_{c}", intent="attach_discussion_file", **base)),  # refused
    ("t1", F(context_code=f"user_{me}", intent="submissions_zip_upload", **base)),
    ("teacher", F(context_code=f"user_{s['tid']}", intent="submissions_zip_upload", **base)),
    ("t1", F(context_code=f"user_{s['tid']}", intent="submissions_zip_upload", **base)),  # refused
    ("t1", F(context_code=f"user_{me}", asset_string="undefined", intent="upload", **base)),
    ("t1", F(context_code=f"user_{me}", intent="submit", **base)),
]
same = 0
for who, form in cases:
    x = req(rails, who, form); last[0] = None
    y = req(rust, who, form); last[0] = None
    ok = x == y; same += ok
    print("SAME" if ok else "DIFF", x[0], y[0], who, form.get("attachment[intent]"), form["attachment[context_code]"], form.get("attachment[asset_string]"), "|", x[2])
    if not ok:
        print("  rails:", x[1][:500], x[2]); print("  rust: ", y[1][:500], y[2])
print(f"{same} of {len(cases)} identical")
