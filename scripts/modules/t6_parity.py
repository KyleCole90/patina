#!/usr/bin/env python3
"""Gate 1 parity for Target 6: conditional_release rules create/update + stats."""
import json, sys, urllib.error, urllib.request

url, s, label = sys.argv[1], json.load(open(sys.argv[2])), sys.argv[3]

def send(method, path, body, pid):
    data = json.dumps(body).encode() if body is not None else None
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Pseudonym": str(pid)}
    req = urllib.request.Request(url + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
        return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw

def scrub(v):
    if isinstance(v, dict):
        return {k: scrub(val) for k, val in v.items() if k not in ("created_at", "updated_at", "id", "rule_id", "scoring_range_id", "assignment_set_id")}
    if isinstance(v, list):
        return [scrub(x) for x in v]
    return v

base = f"/api/v1/courses/{s['course']}/mastery_paths"
out = {}
# 1. Refused student create
out["student_create_403"] = send("POST", f"{base}/rules", {"trigger_assignment_id": s["trig"]}, s["student1_pid"])
# 2. Invalid scoring range 400
out["bad_range_400"] = send("POST", f"{base}/rules", {"trigger_assignment_id": s["trig"], "scoring_ranges": [{"foo": 3}]}, s["teacher_pid"])
# 3. Other course trigger 400
out["other_trig_400"] = send("POST", f"{base}/rules", {"trigger_assignment_id": s["other_asg"]}, s["teacher_pid"])
# 4. Create valid nested rule
st, created = send("POST", f"{base}/rules", {
    "trigger_assignment_id": s["trig"],
    "scoring_ranges": [
        {"lower_bound": 0.7, "upper_bound": 1.0, "assignment_sets": [{"assignment_set_associations": [{"assignment_id": s["a1"]}]}]},
        {"lower_bound": 0.0, "upper_bound": 0.7, "assignment_sets": [{"assignment_set_associations": [{"assignment_id": s["a2"]}]}]},
    ]
}, s["teacher_pid"])
out["create_ok"] = (st, scrub(created))
rid = created["id"]
# 5. Stats students_per_range (teacher & refused student)
out["stats_spr_403"] = send("GET", f"{base}/stats/students_per_range?trigger_assignment={s['trig']}", None, s["student1_pid"])
st, spr = send("GET", f"{base}/stats/students_per_range?trigger_assignment={s['trig']}", None, s["teacher_pid"])
out["stats_spr"] = (st, scrub(spr))
st, spr_t = send("GET", f"{base}/stats/students_per_range?trigger_assignment={s['trig']}&include[]=trends", None, s["teacher_pid"])
out["stats_spr_trends"] = (st, scrub(spr_t))
st, sd = send("GET", f"{base}/stats/student_details?trigger_assignment={s['trig']}&student_id={s['s1']}", None, s["teacher_pid"])
out["stats_sd"] = (st, scrub(sd))
# 6. Update nested rule (update range 1, delete range 2, add a3)
sr0 = created["scoring_ranges"][0]
as0 = sr0["assignment_sets"][0]
st, updated = send("PUT", f"{base}/rules/{rid}", {
    "trigger_assignment_id": s["trig"],
    "scoring_ranges": [
        {"id": sr0["id"], "lower_bound": 0.8, "upper_bound": 1.0,
         "assignment_sets": [{"id": as0["id"], "assignment_set_associations": [{"assignment_id": s["a3"]}, {"id": as0["assignment_set_associations"][0]["id"], "assignment_id": s["a1"]}]}]}
    ]
}, s["teacher_pid"])
out["update_ok"] = (st, scrub(updated))

open(f"/tmp/w11-m/t6_{label}.json", "w").write(json.dumps(out, indent=2, sort_keys=True))
print(f"t6_{label} done:", {k: v[0] for k, v in out.items()})
