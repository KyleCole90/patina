#!/usr/bin/env python3
"""Gate 1 parity for pass 2: observer 401 pages (dashboard-sidebar,
dashboard/stream_items), PUT /api/v1/calendar_events/assignment_:id, and
activity_stream submission items."""
import difflib, json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

s = runner(r'''
Account.site_admin
root = Account.default
tok = ->(u) { u.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token }
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("P2 Teacher"); st = mk.("P2 Student"); obs = mk.("P2 Observer"); other = mk.("P2 Other Kid")
setups = 2.times.map do
  c = Course.create!(account: root, name: "P2 101", workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(st, enrollment_state: "active")
  a = c.assignments.create!(title: "Movable", due_at: Time.utc(2040, 1, 10, 12), submission_types: "online_text_entry", workflow_state: "published")
  { c: c.id, a: a.id }
end
c0 = Course.find(setups[0][:c])
c0.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: st.id)
graded = c0.assignments.create!(title: "Graded work", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
graded.submit_homework(st, body: "my essay")
sub = graded.grade_student(st, grade: 8, grader: t).first
sub.add_comment(author: t, comment: "nice job")
puts JSON.generate(t: tok.(t), st: tok.(st), obs_pid: obs.pseudonyms.first.id, other: other.id, st_id: st.id, setups: setups)
''')

def send(base, method, path, who=None, pid=None, form=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who: h["Authorization"] = "Bearer " + s[who]
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    req = urllib.request.Request(base + path, data=data, method=method, headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode("utf-8", "replace"), rust_served(r.headers)

def norm(t):
    t = t.replace("&#x2f;", "/")
    t = re.sub(r"\s+", " ", t); t = re.sub(r">\s*<", ">\n<", t).strip()
    for pat, rep in [(r'authenticity_token" value="[^"]+"', 'X'), (r'csrf-token" content="[^"]+"', 'X'), (r'nonce="[^"]+"', 'X'), (r'"nonce":"[^"]+"', 'X'),
                     (r'"(SESSION_TIMEOUT|TIMEZONE_OFFSET|DEEP_LINKING_POST_MESSAGE_ORIGIN)":[^,]+,', '')]:
        t = re.sub(pat, rep, t)
    return t

def jnorm(t, setup=None):
    try:
        v = json.loads(t)
    except ValueError:
        return t
    ids = {str(val): f"<{k}>" for k, val in (setup or {}).items()}
    def walk(x, key=None):
        if isinstance(x, dict):
            # per-fixture values: timestamps, the course's group, the assignment's LTI id
            return {k: ("T" if k in ("created_at", "updated_at", "assignment_group_id", "lti_context_id", "secure_params") else walk(y, k))
                    for k, y in x.items()}
        if isinstance(x, list):
            return [walk(y) for y in x]
        if isinstance(x, int) and not isinstance(x, bool) and str(x) in ids:
            return ids[str(x)]
        if isinstance(x, str):
            return re.sub(r"\d+", lambda m: ids.get(m.group(0), m.group(0)), x)
        return x
    return walk(v)

def paths(a, b, pre=""):
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in sorted(set(a) | set(b)):
            out += paths(a.get(k, "<missing>"), b.get(k, "<missing>"), f"{pre}.{k}")
        if list(a) != list(b) and not out:
            out.append(f"{pre} key order")
        return out
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        return [x for i, (u, v) in enumerate(zip(a, b)) for x in paths(u, v, f"{pre}[{i}]")]
    return [] if a == b else [f"{pre}: {str(a)[:150]} vs {str(b)[:150]}"]

ok = total = 0
def report(label, same, detail, rust):
    global ok, total
    total += 1; ok += same
    print(("same " if same else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'})" + ("" if same else "\n" + detail))

for label, path in [("sidebar for another user", f"/dashboard-sidebar?observed_user_id={s['other']}"),
                    ("stream items for another user", f"/dashboard/stream_items?observed_user_id={s['other']}")]:
    (sa, ba, _), (sb, bb, rust) = send(RAILS, "GET", path, pid=s["obs_pid"]), send(RUST, "GET", path, pid=s["obs_pid"])
    same = sa == sb and norm(ba) == norm(bb) and rust
    report(label, same, f"status {sa} {sb}\n" + "\n".join(list(difflib.unified_diff(norm(ba).splitlines(), norm(bb).splitlines(), lineterm="", n=1))[:30]), rust)

a, b = s["setups"]
for label, who, start in [("teacher moves due date", "t", "2040-02-03T15:30:00Z"), ("student can't", "st", "2040-02-04T15:30:00Z"), ("teacher clears", "t", "")]:
    (sa, ba, _) = send(RAILS, "PUT", f"/api/v1/calendar_events/assignment_{a['a']}", who, form={"calendar_event[start_at]": start})
    (sb, bb, rust) = send(RUST, "PUT", f"/api/v1/calendar_events/assignment_{b['a']}", who, form={"calendar_event[start_at]": start})
    da = runner(f'x = Assignment.find({a["a"]}); puts JSON.generate([x.due_at&.iso8601, x.versions.count, x.submissions.map(&:cached_due_date).map {{ |d| d&.iso8601 }}])')
    db = runner(f'x = Assignment.find({b["a"]}); puts JSON.generate([x.due_at&.iso8601, x.versions.count, x.submissions.map(&:cached_due_date).map {{ |d| d&.iso8601 }}])')
    same = sa == sb and jnorm(ba, a) == jnorm(bb, b) and da == db and (rust or who == "st")
    report(label, same, f"status {sa} {sb}\n " + "\n ".join(paths(jnorm(ba, a), jnorm(bb, b))[:20]) + f"\n stored {da} vs {db}", rust)

for label, path in [("student activity stream", "/api/v1/users/self/activity_stream"), ("submission filter", "/api/v1/users/self/activity_stream?asset_type=Submission")]:
    (sa, ba, _), (sb, bb, rust) = send(RAILS, "GET", path, "st"), send(RUST, "GET", path, "st")
    same = sa == sb and jnorm(ba) == jnorm(bb) and rust
    report(label, same, " " + "\n ".join(paths(jnorm(ba), jnorm(bb))[:20]), rust)
print(f"{ok}/{total} same")
