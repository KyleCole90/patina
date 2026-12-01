#!/usr/bin/env python3
"""Gate 1: courses#show with the user's own pending invitation (auto-accept
when previews are off). Paired Rails/Rust courses; compares the page (ids
normalized), the accepted enrollment rows, and the decoded session keys."""
import difflib, html.parser, json, re, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 9
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(RC)}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
subprocess.run(["docker", "cp", __file__.rsplit("/", 1)[0] + "/../../page-auth/decode_session.rb", f"{RC}:/tmp/decode_session.rb"], check=True)

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

# kind: auto | preview | assignment | two_sections | name_html
def setup(kind, tag):
    return runner(f'''
Account.site_admin
root = Account.default
root.settings[:allow_invitation_previews] = {"true" if kind == "preview" else "false"}; root.save!
mk = ->(n) {{ u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{{n.parameterize}}#{{rand(10**8)}}@example.com", account: root); u }}
t = mk.("Invite Teacher"); s = mk.("Invite Student")
name = {json.dumps("Invite <b>&</b> 101" if kind == "name_html" else "Invite 101")}
c = Course.create!(account: root, name: name, course_code: "INV", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
e = c.enroll_student(s, enrollment_state: "{kind}" == "member" ? "active" : "invited")
c.enroll_student(s, section: c.course_sections.create!(name: "B"), allow_multiple_enrollments: true) if "{kind}" == "two_sections"
c.assignments.create!(title: "hw") if "{kind}" == "assignment"
s.update_column(:updated_at, 1.hour.ago)
puts JSON.generate(course_uuid: c.uuid, course: c.id, student: s.id, pseudonym: s.pseudonyms.first.id, teacher: t.id, enrollment: e.id, uuid: e.uuid, uuids: Enrollment.where(user_id: s.id).pluck(:uuid))
''')

def state(ids):
    return runner(f'''
e = Enrollment.find({ids["enrollment"]}); es = e.enrollment_state
puts JSON.generate(ws: e.workflow_state, es: es.state, lv: es.lock_version, rest: es.restricted_access, touched: User.find({ids["student"]}).updated_at > 10.minutes.ago,
  all: Enrollment.where(course_id: {ids["course"]}, user_id: {ids["student"]}).order(:id).pluck(:workflow_state))
''')

def seed(ids):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids["pseudonym"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{RAILS}/profile/settings", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return [v.split(";")[0] for v in (r.headers.get_all("Set-Cookie") or []) if v.startswith("_normandy_session=")][0]

def get(base, ids, cookie=None, query=""):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids["pseudonym"])}
    if cookie:
        h["Cookie"] = cookie
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/courses/{ids['course']}{query.replace('<course_uuid>', ids['course_uuid']).replace('<uuid>', ids['uuid'])}", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    cookies = [v.split(";")[0] for v in (r.headers.get_all("Set-Cookie") or []) if v.startswith("_normandy_session=")]
    return r.status, r.read().decode(), rust_served(r.headers), cookies

def session_keys(cookies, ids):
    out = []
    for c in cookies:
        d = subprocess.run(["docker", "exec", "-i", RC, "ruby", "/tmp/decode_session.rb"], input=c.split("=", 1)[1] + "\n", text=True, capture_output=True).stdout.strip()
        d = re.sub(r'"(session_id|_csrf_token|permissions_key)" => "[^"]*"', r'"\1" => "<x>"', d)
        for k in ("enrollment", "course", "student", "teacher", "pseudonym"):
            d = re.sub(rf"(?<!\d){ids[k]}(?!\d)", f"<{k}>", d)
        d = d.replace(ids["course_uuid"], "<course_uuid>")
        for i, u in enumerate(ids["uuids"]):
            d = d.replace(u, "<uuid>" if u == ids["uuid"] else f"<uuid{i}>")
        out.append(d)
    return out

class Dom(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}
    def __init__(self, targets=("content", "right-side", "breadcrumbs", "section-tabs", "flash_message_holder", "flashalert_message_holder")):
        super().__init__(convert_charrefs=True)
        self.targets, self.lines, self.depth, self.cap = set(targets), [], 0, None
    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if self.cap is None and a.get("id") in self.targets:
            self.cap = self.depth
        if self.cap is not None:
            parts = []
            for k, v in sorted(attrs):
                v = " ".join((v or "").split())
                if k == "value" and a.get("name") == "authenticity_token":
                    v = "<csrf>"
                parts.append(f'{k}="{v}"')
            self.lines.append("  " * (self.depth - self.cap) + f"<{tag} {' '.join(parts)}>")
        if tag not in self.VOID:
            self.depth += 1
    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1
    def handle_endtag(self, tag):
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
            if self.cap is not None and self.depth == self.cap:
                self.cap = None
    def handle_data(self, data):
        t = " ".join(data.split())
        if self.cap is not None and t:
            self.lines.append("  " * (self.depth - self.cap) + t)

def dom(t):
    d = Dom(); d.feed(t); return d.lines


def norm(body, ids):
    for k in ("enrollment", "course", "student", "teacher", "pseudonym"):
        body = re.sub(rf"(?<!\d){ids[k]}(?!\d)", f"<{k}>", body)
    body = body.replace(ids["uuid"], "<uuid>").replace(ids["course_uuid"], "<course_uuid>")
    body = re.sub(r'(authenticity_token"?\s*(?:value=|:)\s*)"[^"]*"', r'\1"<csrf>"', body)
    body = re.sub(r'"(?:csp|request_id|LOCALE_TRANSLATION_FILE|DOMAIN_ROOT_ACCOUNT_UUID|current_user_global_id|session_id|current_user_id|TIMEZONE_[A-Z_]*|CONTEXT_[A-Z_]*_UUID)":\s*("[^"]*"|\d+)', "", body)
    body = re.sub(r"\b\d{10,}\b", "<gid>", body)
    body = re.sub(r"\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[^\"<]*", "<time>", body)
    lines = dom(body)
    m = re.search(r'flash_notices[^\n]*|"notices":\s*\[[^\]]*\]', body)
    return lines + [m.group(0) if m else "no notices"]

ok = total = 0
for kind, query, expect_rust in [("auto", "", True), ("name_html", "", True), ("preview", "", True), ("assignment", "", False), ("two_sections", "", False),
                                 ("auto", "?invitation=<uuid>", True), ("member", "?invitation=nonexistent", True), ("member", "?verification=<course_uuid>", True),
                                 ("member", "?verification=wrong", True), ("auto", "?verification=<course_uuid>", True), ("member", "?embed=1", True)]:
    kind_q = kind + query
    a_ids, b_ids = setup(kind, "rails"), setup(kind, "rust")
    seed_a, seed_b = seed(a_ids), seed(b_ids)
    (sa, ba, _, ca), (sb, bb, rust, cb) = get(RAILS, a_ids, seed_a, query), get(RUST, b_ids, seed_b, query)
    da, db = state(a_ids), state(b_ids)
    ka, kb = session_keys(ca, a_ids), session_keys(cb, b_ids)
    la, lb = norm(ba, a_ids), norm(bb, b_ids)
    checks = [("status", sa == sb), ("body", la == lb), ("db", da == db), ("session", ka == kb), ("served", rust == expect_rust)]
    # a second visit, with the session each side wrote
    # a browser resends the cookie it holds: the one just written, else the seed
    (sa2, ba2, _, ca2), (sb2, bb2, rust2, cb2) = get(RAILS, a_ids, ca[0] if ca else seed_a), get(RUST, b_ids, cb[0] if cb else seed_b)
    checks.append(("revisit", sa2 == sb2 and norm(ba2, a_ids) == norm(bb2, b_ids) and session_keys(ca2, a_ids) == session_keys(cb2, b_ids)))
    for name, good in checks:
        total += 1; ok += good
    bad = [n for n, g in checks if not g]
    print(("same " if not bad else "DIFF ") + f"{kind_q} ({'rust' if rust else 'fallback'}, revisit {'rust' if rust2 else 'fallback'}) db={db} {bad}")
    if "body" in bad:
        print("\n".join(list(difflib.unified_diff(la, lb, lineterm="", n=0))[:40]))
    if "session" in bad or "db" in bad:
        print("  rails", da, ka, "\n  rust ", db, kb)

def post(base, ids, cookie, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids["pseudonym"]),
         "Content-Type": "application/x-www-form-urlencoded", "Referer": f"http://www.example.com/courses/{ids['course']}"}
    if cookie:
        h["Cookie"] = cookie
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    data = "&".join(f"{k}={v}" for k, v in form.items()).replace("<uuid>", ids["uuid"]).encode()
    try:
        r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(f"{base}/courses/{ids['course']}/enrollment_invitation", data=data, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    cookies = [v.split(";")[0] for v in (r.headers.get_all("Set-Cookie") or []) if v.startswith("_normandy_session=")]
    loc = (r.headers.get("Location") or "").replace(str(ids["course"]), "<course>")
    return r.status, loc, rust_served(r.headers), cookies

# the banner's buttons (previews on), and a direct post with previews off
for kind, form, first_get in [("preview", {"invitation": "<uuid>", "accept": "Accept"}, True),
                              ("preview", {"invitation": "<uuid>", "reject": "Decline"}, True),
                              ("auto", {"invitation": "<uuid>", "reject": "Decline"}, False),
                              ("auto", {"invitation": "<uuid>", "accept": "Accept"}, False),
                              ("assignment", {"invitation": "<uuid>", "accept": "Accept"}, False)]:
    a_ids, b_ids = setup(kind, "rails"), setup(kind, "rust")
    ca, cb = seed(a_ids), seed(b_ids)
    if first_get:
        # the preview page's session, from Rails for both (the banner GET itself is gated above)
        _, _, _, c1 = get(RAILS, a_ids, ca); _, _, _, c2 = get(RAILS, b_ids, cb)
        ca, cb = (c1 or [None])[0], (c2 or [None])[0]
    (sa, la, _, xa), (sb, lb, rust, xb) = post(RAILS, a_ids, ca, form), post(RUST, b_ids, cb, form)
    da, db = state(a_ids), state(b_ids)
    ka, kb = session_keys(xa, a_ids), session_keys(xb, b_ids)
    checks = [("status", sa == sb), ("location", la == lb), ("db", da == db), ("session", ka == kb), ("served", rust == (kind != "assignment"))]
    # the redirect's page: the flash renders and the invitation keys clear
    (sa3, ba3, _, ya), (sb3, bb3, rust3, yb) = get(RAILS, a_ids, (xa or [None])[0]), get(RUST, b_ids, (xb or [None])[0])
    n3a, n3b = norm(ba3, a_ids), norm(bb3, b_ids)
    checks.append(("follow", sa3 == sb3 and n3a == n3b and session_keys(ya, a_ids) == session_keys(yb, b_ids)))
    if n3a != n3b:
        print("\n".join(list(difflib.unified_diff(n3a, n3b, lineterm="", n=0))[:30]))
    if session_keys(ya, a_ids) != session_keys(yb, b_ids):
        print("  follow rails", session_keys(ya, a_ids), "\n  follow rust ", session_keys(yb, b_ids))
    for name, good in checks:
        total += 1; ok += good
    bad = [n for n, g in checks if not g]
    print(("same " if not bad else "DIFF ") + f"POST {kind} {list(form)[-1]} ({'rust' if rust else 'fallback'}, follow {'rust' if rust3 else 'fallback'}) {sa} {la} db={db} {bad}")
    if bad:
        print("  rails", sa, la, da, ka, "\n  rust ", sb, lb, db, kb)
print(f"{ok}/{total}")
