#!/usr/bin/env python3
"""Gate 1 parity for Target 3: module_assignment_overrides#bulk_update + SLM DB state."""
import json, subprocess, sys, urllib.error, urllib.request

url, s, label = sys.argv[1], json.load(open(sys.argv[2])), sys.argv[3]

def send(method, path, body, pid):
    data = json.dumps(body).encode() if body is not None else None
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Pseudonym": str(pid)}
    req = urllib.request.Request(url + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

def snapshot_db():
    q = f"""
    SELECT json_build_object(
      'overrides', COALESCE((SELECT json_agg(json_build_object('set_type', set_type, 'set_id', set_id, 'title', title, 'ws', workflow_state) ORDER BY set_type, set_id, workflow_state) FROM public.assignment_overrides WHERE context_module_id = {s['mod']}), '[]'::json),
      'ov_students', COALESCE((SELECT json_agg(json_build_object('user_id', user_id, 'ws', workflow_state) ORDER BY user_id, workflow_state) FROM public.assignment_override_students WHERE context_module_id = {s['mod']}), '[]'::json),
      'submissions', COALESCE((SELECT json_agg(json_build_object('aid', assignment_id, 'uid', user_id, 'ws', workflow_state, 'due', cached_due_date, 'gp', grading_period_id) ORDER BY assignment_id, user_id) FROM public.submissions WHERE assignment_id IN ({s['a1']}, {s['a2']})), '[]'::json),
      'scores', COALESCE((SELECT json_agg(json_build_object('eid', enrollment_id, 'cs', current_score, 'fs', final_score, 'ws', workflow_state) ORDER BY enrollment_id, id) FROM public.scores WHERE enrollment_id IN (SELECT id FROM public.enrollments WHERE course_id = {s['course']})), '[]'::json)
    );
    """
    out = subprocess.check_output(
        ["docker", "compose", "exec", "-T", "postgres", "psql", "-U", "postgres", "-d", "canvas_test_8", "-tA", "-c", q],
        cwd="/home/kyle/dev/canvas-lms"
    ).decode().strip()
    return json.loads(out)

path = f"/api/v1/courses/{s['course']}/modules/{s['mod']}/assignment_overrides"
results = []
# 1. Refused student
results.append(("student_403", send("PUT", path, {"overrides": [{"course_section_id": s["sec1"]}]}, s["student1_pid"]), snapshot_db()))
# 2. Assign to section1 only -> s2 submissions soft-deleted, s1 kept, scores recomputed
results.append(("sec1_only", send("PUT", path, {"overrides": [{"course_section_id": s["sec1"]}]}, s["teacher_pid"]), snapshot_db()))
# 3. Switch to adhoc student2 only -> s1 soft-deleted, s2 restored!
results.append(("adhoc_s2", send("PUT", path, {"overrides": [{"student_ids": [s["s2"]]}]}, s["teacher_pid"]), snapshot_db()))
# 4. Clear overrides (everyone) -> both active again!
results.append(("clear_all", send("PUT", path, {"overrides": []}, s["teacher_pid"]), snapshot_db()))

open(f"/tmp/w11-m/t3_{label}.json", "w").write(json.dumps(results, indent=2, sort_keys=True))
print(f"t3_{label} done:", [(k, r[0]) for k, r, _ in results])
