#!/usr/bin/env python3
"""Gate 1: courses#update that invalidates enrollment states. Sends the same
PUT to a Rails course and its Rust twin, diffs status and JSON, then diffs the
enrollment_states rows (verify.rb) of both courses."""
import datetime, json, subprocess, sys, urllib.error, urllib.request

rails, rust, setup_path, verify_cmd = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
S = json.load(open(setup_path))
now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
iso = lambda d: (now + datetime.timedelta(days=d)).strftime("%Y-%m-%dT%H:%M:%SZ")

def put(base, cid, who, body):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/json",
         "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(who["pseudonym"])
    req = urllib.request.Request(f"{base}/api/v1/courses/{cid}", data=json.dumps(body).encode(), headers=h, method="PUT")
    try:
        r = urllib.request.urlopen(req, timeout=60)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

def norm(o, cid):
    if isinstance(o, dict):
        # calendar.ics embeds each course's own uuid
        return {k: (f"<{k}>" if k in ("id", "uuid", "created_at", "updated_at", "name", "calendar") else norm(v, cid)) for k, v in o.items()}
    if isinstance(o, list):
        return [norm(x, cid) for x in o]
    if isinstance(o, str):
        return o.replace(f"/courses/{cid}", "/courses/<id>").replace(f"course_{cid}", "course_<id>")
    return o

cases = [
    ("future", S["admin"], {"course": {"restrict_enrollments_to_course_dates": True, "start_at": iso(5), "end_at": iso(40)}}),
    ("past", S["admin"], {"course": {"restrict_enrollments_to_course_dates": True, "start_at": iso(-60), "end_at": iso(-30)}}),
    ("unrestrict", S["admin"], {"course": {"restrict_enrollments_to_course_dates": False}}),
    ("term_change", S["admin"], {"course": {"term_id": S["past"]}}),
    ("same_state", S["admin"], {"course": {"restrict_enrollments_to_course_dates": True, "start_at": iso(-10), "end_at": iso(60)}}),
    ("future", "teacher", {"course": {"start_at": iso(6), "end_at": iso(41)}}),
    ("past", S["outsider"], {"course": {"restrict_enrollments_to_course_dates": False}}),
]
ok = 0
for label, who, body in cases:
    a, b = S["pairs"][label]
    wa = a["teacher"] if who == "teacher" else who
    wb = b["teacher"] if who == "teacher" else who
    s1, r1 = put(rails, a["id"], wa, body)
    s2, r2 = put(rust, b["id"], wb, body)
    try:
        j1, j2 = norm(json.loads(r1), a["id"]), norm(json.loads(r2), b["id"])
    except ValueError:
        j1, j2 = r1, r2
    name = f"{label} who={'teacher' if who == 'teacher' else who['pseudonym']}"
    if s1 == s2 and j1 == j2:
        ok += 1; print(f"same {name} status={s1}")
    else:
        print(f"DIFF {name} rails={s1} rust={s2}")
        if isinstance(j1, dict) and isinstance(j2, dict):
            for k in sorted(set(j1) | set(j2)):
                if j1.get(k) != j2.get(k):
                    print(f"  {k}: R={json.dumps(j1.get(k))[:200]} X={json.dumps(j2.get(k))[:200]}")

ids = [p[i]["id"] for p in S["pairs"].values() for i in (0, 1)]
out = subprocess.run(verify_cmd.split() + [",".join(map(str, ids)), S["t0"]], capture_output=True, text=True).stdout
dumps = {d["course"]: d for d in (json.loads(l) for l in out.splitlines() if l.startswith("{"))}
total = len(cases)
for label, (a, b) in S["pairs"].items():
    total += 1
    da, db = dict(dumps[a["id"]]), dict(dumps[b["id"]])
    da.pop("course"); db.pop("course")
    if da == db:
        ok += 1; print(f"same state rows {label}: {[r['state'] for r in da['rows']]} locks={[r['lock'] for r in da['rows']]}")
    else:
        print(f"DIFF state rows {label}\n  R: {json.dumps(da)}\n  X: {json.dumps(db)}")
print(f"{ok} same, {total - ok} differ, {total} total")
