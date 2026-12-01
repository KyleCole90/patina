#!/usr/bin/env python3
"""Gate 1 parity for GET / while some course has a started web conference:
the user dashboard lists no conferences, so Rust serves it."""
import difflib, json, re, subprocess, sys, urllib.error, urllib.request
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
u = User.create!(name: "Conf Student"); p = u.pseudonyms.create!(unique_id: "conf#{rand(10**8)}@example.com", account: root)
c = Course.create!(account: root, name: "Conf 101", workflow_state: "available"); c.enroll_student(u, enrollment_state: "active")
t = User.create!(name: "Conf Teacher"); c.enroll_teacher(t, enrollment_state: "active")
PluginSetting.create!(name: "wimba", settings: { domain: "wimba.test" }) unless PluginSetting.where(name: "wimba").exists?
conf = c.web_conferences.create!(conference_type: "Wimba", title: "Live now", user: t)
conf.add_attendee(u); conf.update_columns(started_at: 5.minutes.ago)
puts JSON.generate(pid: p.id)
''')

def get(base):
    req = urllib.request.Request(base + "/", headers={"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s["pid"])})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    h = {k.lower(): v for k, v in r.headers.items()}
    return r.status, r.read().decode("utf-8", "replace"), rust_served(h)

def norm(t):
    t = t.replace("&#x2f;", "/")
    t = re.sub(r"\s+", " ", t)
    t = re.sub(r">\s*<", ">\n<", t).strip()
    for pat, rep in [(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="X"'), (r'csrf-token" content="[^"]+"', 'csrf-token" content="X"'),
                     (r'nonce="[^"]+"', 'nonce="X"'), (r'"nonce":"[^"]+"', '"nonce":"X"'), (r'"(SESSION_TIMEOUT|TIMEZONE_OFFSET|DEEP_LINKING_POST_MESSAGE_ORIGIN)":[^,]+,', '')]:
        t = re.sub(pat, rep, t)
    return t

(sa, ba, _), (sb, bb, rust) = get(RAILS), get(RUST)
same = sa == sb and norm(ba) == norm(bb) and rust
print(("same " if same else "DIFF ") + f"dashboard with a live conference ({'rust' if rust else 'fallback'}, {sb})")
if not same:
    print("\n".join(list(difflib.unified_diff(norm(ba).splitlines(), norm(bb).splitlines(), lineterm="", n=1))[:40]))
print(f"{int(same)}/1 same")
