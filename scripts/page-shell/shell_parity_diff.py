#!/usr/bin/env python3
"""Gate 1 HTTP parity for page/shell.rs:
- user.time_zone in ("UTC", "Etc/UTC"), user.locale = "en"
- root.default_locale = "en", root.default_time_zone in ("UTC", "Etc/UTC")
- root.allowed_services in ("", "+analytics", "-avatars")
- refused user (outsider on course pages) + non-en/non-UTC still fall back
"""
import difflib, html.parser, json, re, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 3
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"

def container_ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name],
        text=True,
    ).strip()

RAILS = f"http://{container_ip(RAILS_C)}:3000"
RUST = f"http://{container_ip(RUST_C)}:3000"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
VOLATILE_ATTRS = {("meta", "content"): re.compile(r"^[A-Za-z0-9+/=]{40,}$")}
HEADERS = [
    "content-type", "cache-control", "pragma", "content-security-policy",
    "x-frame-options", "x-xss-protection", "x-content-type-options",
    "x-download-options", "x-permitted-cross-domain-policies",
    "referrer-policy", "strict-transport-security", "x-canvas-user-id",
]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, path, pseudonym=None):
    headers = {
        "Host": "127.0.0.1:3000",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Reset": "1",
    }
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    return r.status, hdrs, r.read().decode("utf-8", errors="replace")

def env_of(page):
    m = ENV_RE.search(page)
    return json.loads(m.group(1)) if m else None

def env_diff(a, b, path="ENV"):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:120]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:120]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
    elif a != b:
        out.append(f"{path}: rails {json.dumps(a)[:120]} rust {json.dumps(b)[:120]}")
    return out

class Tree(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.lines, self.depth, self.in_script = [], 0, None
    def handle_starttag(self, tag, attrs):
        parts = []
        for k, v in sorted(attrs):
            v = " ".join((v or "").split())
            if (tag, k) in VOLATILE_ATTRS and VOLATILE_ATTRS[(tag, k)].match(v):
                v = "<volatile>"
            parts.append(f'{k}="{v}"')
        self.lines.append("  " * self.depth + f"<{tag} {' '.join(parts)}>".replace(" >", ">"))
        if tag not in self.VOID:
            self.depth += 1
        self.in_script = tag if tag in ("script", "style") else None
    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1
    def handle_endtag(self, tag):
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
        self.in_script = None
    def handle_data(self, data):
        text = " ".join(data.split())
        if not text:
            return
        if self.in_script == "script" and "ENV = {" in text:
            text = ENV_RE.sub("\nENV = <compared as JSON>;\n", data)
            text = " ".join(text.split())
        self.lines.append("  " * self.depth + json.dumps(text)[:300])

def tree(page):
    t = Tree()
    t.feed(page)
    return t.lines

def rails_runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

setup = rails_runner(r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
root = Account.default
root.update!(default_locale: "en", default_time_zone: "Etc/UTC", allowed_services: "+analytics")
course = Course.create!(account: root, name: "Shell 101", workflow_state: "available")
course.wiki_pages.create!(title: "Home", workflow_state: "active")

def mk(name, attrs = {})
  u = User.create!(name: name)
  User.where(id: u.id).update_all(attrs.merge(features_used: "cc_prefs"))
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u.reload, p.id]
end

u_utc, p_utc = mk("utc_user", time_zone: "UTC", locale: "en")
course.enroll_student(u_utc, enrollment_state: "active")
u_etc, p_etc = mk("etc_user", time_zone: "Etc/UTC")
course.enroll_student(u_etc, enrollment_state: "active")
u_outsider, p_outsider = mk("outsider", time_zone: "UTC")
u_denver, p_denver = mk("denver_user", time_zone: "America/Denver")
course.enroll_student(u_denver, enrollment_state: "active")
u_fr, p_fr = mk("fr_user", locale: "fr")
course.enroll_student(u_fr, enrollment_state: "active")

puts JSON.generate(
  root: root.id, course: course.id,
  p_utc: p_utc, p_etc: p_etc, p_outsider: p_outsider,
  p_denver: p_denver, p_fr: p_fr
)
''')

ok = fail = served = total = 0

def check(label, path, pseudonym, expect_rust):
    global ok, fail, served, total
    total += 1
    fetch(RAILS, path, pseudonym)
    ra = fetch(RAILS, path, pseudonym)
    rb = fetch(RUST, path, pseudonym)
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    for h in HEADERS:
        if ra[1].get(h) != rb[1].get(h):
            errs.append(f"header {h}: rails={ra[1].get(h)!r} rust={rb[1].get(h)!r}")
    ea, eb = env_of(ra[2]), env_of(rb[2])
    if (ea is None) != (eb is None):
        errs.append(f"ENV presence differs: rails={ea is not None} rust={eb is not None}")
    elif ea is not None:
        errs += env_diff(ea, eb)
    hd = list(difflib.unified_diff(tree(ra[2]), tree(rb[2]), "rails", "rust", n=1, lineterm=""))
    errs += hd[2:]
    if expect_rust and not by_rust:
        errs.append("expected served by Rust, got fallback")
    if not expect_rust and by_rust:
        errs.append("expected fallback, got served by Rust")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}):\n  " + "\n  ".join(errs[:20]))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'})")

cid = setup["course"]
check("utc+en user dashboard (+analytics root)", "/", setup["p_utc"], True)
check("utc+en user course pages (+analytics root)", f"/courses/{cid}/pages", setup["p_utc"], True)
check("Etc/UTC user course pages", f"/courses/{cid}/pages", setup["p_etc"], True)
check("utc outsider refused course pages", f"/courses/{cid}/pages", setup["p_outsider"], False)
check("non-UTC user still falls back", "/", setup["p_denver"], False)
check("non-en user still falls back", "/", setup["p_fr"], False)

# Also check root allowed_services = "" and "-avatars"
rails_runner('require "json"; Account.default.update!(allowed_services: ""); puts JSON.generate(ok: true)')
check("empty allowed_services dashboard", "/", setup["p_utc"], True)
rails_runner('require "json"; Account.default.update!(allowed_services: "-avatars"); puts JSON.generate(ok: true)')
check("-avatars allowed_services course pages", f"/courses/{cid}/pages", setup["p_utc"], True)

print(f"{ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
