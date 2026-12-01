#!/usr/bin/env python3
"""Gate 1 parity for GET / with course invitations (shared/_dashboard_invitation):
one invitation renders in Rust; two (no ORDER BY in Rails) fall back."""
import difflib, json, re, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

s = runner(r"""
Account.site_admin
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
a = mk.("Invited Student"); b = mk.("Invited TA"); c = mk.("Custom Role Invitee"); d = mk.("Twice Invited")
active = Course.create!(account: root, name: "Home Base", workflow_state: "available")
[a, b, c, d].each { |u| active.enroll_student(u, enrollment_state: "active") }
c1 = Course.create!(account: root, name: "Invite <101>", workflow_state: "available")
c1.enroll_student(a)
sec = c1.course_sections.create!(name: "Evening")
c1.enroll_ta(b, section: sec)
role = root.roles.create!(name: "Grader Helper #{rand(10**6)}", base_role_type: "TaEnrollment")
c1.enroll_user(c, "TaEnrollment", role: role)
c2 = Course.create!(account: root, name: "Second", workflow_state: "available")
c1.enroll_student(d); c2.enroll_student(d)
puts JSON.generate(a: a.pseudonyms.first.id, b: b.pseudonyms.first.id, c: c.pseudonyms.first.id, d: d.pseudonyms.first.id)
""")

def get(base, who):
    req = urllib.request.Request(base + "/", headers={"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[who])})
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

ok = total = 0
for who, label, expect_rust in [("a", "student invitation", True), ("b", "TA in a named section", True), ("c", "custom role", True), ("d", "two invitations", False)]:
    total += 1
    (sa, ba, _), (sb, bb, rust) = get(RAILS, who), get(RUST, who)
    same = sa == sb and norm(ba) == norm(bb) and rust == expect_rust
    ok += same
    print(("same " if same else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {sb})")
    if not same:
        print("\n".join(list(difflib.unified_diff(norm(ba).splitlines(), norm(bb).splitlines(), lineterm="", n=1))[:40]))
print(f"{ok}/{total} same")
