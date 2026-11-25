#!/usr/bin/env python3
"""Gate 1: final grade override in GET /api/v1/courses/:id/users and
/api/v1/courses.json, Rails vs Rust on the same DB state."""
import json, os, subprocess, sys, urllib.request, urllib.error
RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "5"))
out = subprocess.run(["docker", "exec", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", "ENCRYPTION_KEY=" + subprocess.run(["docker", "exec", f"canvas-test-server-{SLOT}", "printenv", "ENCRYPTION_KEY"], capture_output=True, text=True).stdout.strip(), "-e", f"PARALLEL_INDEX={SLOT+1}",
    "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
    "cd /usr/src/app && bin/rails runner rust/scripts/submissions-writes/fgo_setup.rb"],
    capture_output=True, text=True).stdout
s = json.loads(out.split("SEED", 1)[1].strip().splitlines()[0])
def get(base, path, tok):
    req = urllib.request.Request(base + path, headers={"Host": "www.example.com", "Authorization": f"Bearer {tok}", "Accept": "application/json"})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), r.read()
cases = []
for k in ("on", "off", "plain"):
    users = f"/api/v1/courses/{s[k]}/users?include[]=enrollments&enrollment_type[]=student"
    cases += [(f"{k} users teacher", users, s["teacher_tok"]),
              (f"{k} users student", users, s["student_tok"]),
              (f"{k} users outsider", users, s["outsider_tok"])]
cases += [("courses.json student", "/api/v1/courses.json?include[]=total_scores", s["student_tok"]),
          ("courses.json teacher", "/api/v1/courses.json?include[]=total_scores&enrollment_type=teacher", s["teacher_tok"])]
ok = 0
for name, path, tok in cases:
    get(RAILS, path, tok)  # warm-up: Rails stamps last_activity_at once
    a, b = get(RAILS, path, tok), get(RUST, path, tok)
    same = a == b
    ok += same
    print(("SAME " if same else "DIFF ") + name, a[0], b[0])
    if not same:
        print("  rails:", a[2][:600]); print("  rust: ", b[2][:600])
    elif "grades" in name or "users" in name or "courses.json" in name:
        import re
        print("  ", re.findall(rb'"(?:override_\w+|computed_\w+|current_score|final_score)":[^,}]*', a[2]))
print(f"{ok} of {len(cases)} identical")
