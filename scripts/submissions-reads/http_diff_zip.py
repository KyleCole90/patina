#!/usr/bin/env python3
"""Gate 1 HTTP parity for submissions#index?zip=1."""
import json, subprocess, sys, urllib.request, urllib.error

RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]

def sql(q):
    out = subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
        check=True, capture_output=True, text=True
    ).stdout
    return [line.split("|") for line in out.splitlines() if line]

def get_json(base, path, pid):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(pid),
        "X-Canvas-Test-Now": "2026-11-27T12:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

def parse_json(body):
    if body.startswith("while(1);"):
        body = body[len("while(1);"):]
    return json.loads(body)

IGNORE = {"id", "context_id", "uuid", "created_at", "updated_at", "modified_at", "filename"}
def norm(v):
    if isinstance(v, dict):
        return {k: ("<NORM>" if k in IGNORE else norm(val)) for k, val in v.items()}
    if isinstance(v, list):
        return [norm(x) for x in v]
    return v

c = S["course"]
pr = f"/courses/{c}/assignments/{S['asg_r']}/submissions?zip=1"
pu = f"/courses/{c}/assignments/{S['asg_u']}/submissions?zip=1"

cases = [
    ("student refused 403", pr, pu, S["student"]["p"], 403),
    ("teacher triggers zip creation (JSON)", pr, pu, S["teacher"]["p"], 200),
    ("teacher polls existing zip (compile=1 JSON)", pr + "&compile=1", pu + "&compile=1", S["teacher"]["p"], 200),
]

passed = 0
for name, p1, p2, pid, exp in cases:
    sr, br = get_json(RAILS, p1, pid)
    su, bu = get_json(RUST, p2, pid)
    if sr != exp or su != exp:
        print(f"  FAIL  {name}: exp={exp} rails={sr} rust={su} | r={br[:160]} | u={bu[:160]}")
        continue
    if exp == 200:
        jr, ju = norm(parse_json(br)), norm(parse_json(bu))
        if jr != ju:
            print(f"  FAIL  {name}: JSON diff\n    R: {json.dumps(jr, sort_keys=True)}\n    U: {json.dumps(ju, sort_keys=True)}")
            continue
    passed += 1
    print(f"  PASS  {name}")

# DB check: attachment row + delayed_job row
att_r = sql(f"SELECT display_name, workflow_state, file_state, locked, user_id FROM attachments WHERE context_type='Assignment' AND context_id={S['asg_r']} AND display_name='submissions.zip'")
att_u = sql(f"SELECT display_name, workflow_state, file_state, locked, user_id FROM attachments WHERE context_type='Assignment' AND context_id={S['asg_u']} AND display_name='submissions.zip'")
dj_r = sql(f"SELECT tag, priority, queue FROM delayed_jobs WHERE tag='ContentZipper.process_attachment' ORDER BY id DESC LIMIT 1")
if att_r == att_u and len(att_u) == 1:
    passed += 1
    print(f"  PASS  DB attachment row ({att_u})")
else:
    print(f"  FAIL  DB attachment row: rails={att_r} rust={att_u}")

dj_count_u = sql("SELECT count(*) FROM delayed_jobs WHERE tag='ContentZipper.process_attachment'")
if dj_count_u and int(dj_count_u[0][0]) >= 2:
    passed += 1
    print(f"  PASS  DB ContentZipper delayed_jobs enqueued (count={dj_count_u[0][0]}, sample={dj_r})")
else:
    print(f"  FAIL  DB ContentZipper delayed_jobs: count={dj_count_u}")

total = len(cases) + 2
print(f"{passed} of {total} identical")
sys.exit(0 if passed == total else 1)
