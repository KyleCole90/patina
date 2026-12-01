#!/usr/bin/env python3
"""Gate 1: context#roster_user (profiles on) for the viewer's own profile, Rails twice vs Rust,
plus another user's (already ported) as a control. Usage: rosterown.py SLOT [-v]"""
import json, re, subprocess, sys, time, urllib.error, urllib.request
SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 8
ip = lambda n: subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
setup = json.loads(subprocess.check_output(["docker", "exec", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}", "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}",
  "canvas-lms-web-1", "bash", "-c", "cd /usr/src/app && bin/rails runner rust/scripts/discussions-users-files/rosterown_setup.rb"], stderr=subprocess.DEVNULL, text=True).strip().splitlines()[-1])
subprocess.run(["docker", "restart", f"canvas-test-server-{SLOT}"], stdout=subprocess.DEVNULL)
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
for _ in range(60):
    try: urllib.request.urlopen(RAILS + "/health_check", timeout=5); break
    except Exception: time.sleep(3)
def get(base, path, pid):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(pid)}
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=120)
    except urllib.error.HTTPError as e: r = e
    return r.status, r.read().decode("utf-8", "replace")
def n(s):
    s = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id|uuid|lti_context_id)(\\?"?\s*[:=]?\s*\\?"?|\s*X?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', s)
    s = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', s)
    s = re.sub(r'value="[A-Za-z0-9+/=%_-]{40,}"', 'value="TOKEN"', s)
    s = re.sub(r'"updated_at":"[^"]*"', '"updated_at":"T"', s)
    s = re.sub(r'\s+', ' ', s)
    s = re.sub(r'> <', '><', s)
    return s.strip()
c = setup["course"]
cases = [("TA views own profile", f"/courses/{c}/users/{setup['ta']}", setup["ta_p"]),
         ("teacher views own profile", f"/courses/{c}/users/{setup['teacher']}", setup["teacher_p"]),
         ("TA views a student (control)", f"/courses/{c}/users/{setup['student']}", setup["ta_p"]),
         ("student views own profile", f"/courses/{c}/users/{setup['student']}", setup["student_p"])]
ok = 0
for name, path, pid in cases:
    (s1, b1), (s2, b2), (s3, b3) = get(RAILS, path, pid), get(RAILS, path, pid), get(RUST, path, pid)
    x1, x2, y = n(b1), n(b2), n(b3)
    same = s1 == s3 and x1 == y; ok += same
    print("SAME" if same else "DIFF", name, s1, s3, "(rails self:", "same)" if x1 == x2 else "differs)")
    if not same:
        i = next((i for i in range(min(len(x1), len(y))) if x1[i] != y[i]), min(len(x1), len(y)))
        print("   R:", x1[max(0, i - 300):i + 400]); print("   S:", y[max(0, i - 300):i + 400])
print(f"{ok}/{len(cases)} identical")
