#!/usr/bin/env python3
"""Gate 1 HTTP parity for unregistered GET /api/session (404 HTML & XHR JSON)."""
import json, re, subprocess, sys, urllib.error, urllib.request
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

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, path, pseudonym=None, accept="*/*", xhr=False):
    headers = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    if xhr:
        headers["X-Requested-With"] = "XMLHttpRequest"
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    return r.status, hdrs, r.read().decode("utf-8", errors="replace")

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
u = User.create!(name: "Teacher")
u.pseudonyms.create!(unique_id: "teacher@example.com", account: root)
User.update_all(features_used: "cc_prefs")
puts JSON.generate(p1: u.pseudonym.id)
''')

ok = fail = served = total = 0

def check(label, pseudonym=None, accept="*/*", xhr=False, expect_rust=True):
    global ok, fail, served, total
    total += 1
    if pseudonym is not None and not xhr:
        fetch(RAILS, "/api/session", pseudonym=pseudonym, accept=accept, xhr=xhr)
    ra = fetch(RAILS, "/api/session", pseudonym=pseudonym, accept=accept, xhr=xhr)
    rb = fetch(RUST, "/api/session", pseudonym=pseudonym, accept=accept, xhr=xhr)
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected rust, got fallback")
    if xhr:
        ja, jb = json.loads(ra[2]), json.loads(rb[2])
        if ja != jb:
            errs.append(f"json differs rails={ja} rust={jb}")
    elif by_rust:
        ma, mb = ENV_RE.search(ra[2]), ENV_RE.search(rb[2])
        if not ma or not mb:
            errs.append("missing ENV")
        else:
            ea, eb = json.loads(ma.group(1)), json.loads(mb.group(1))
            for k in sorted(set(ea) | set(eb)):
                if ea.get(k) != eb.get(k):
                    errs.append(f"ENV.{k}: rails={ea.get(k)!r} rust={eb.get(k)!r}")
        for needle in ['<title>Page Not Found</title>', '<div id="not_found_root"></div>', '<h1>Page Not Found</h1>', "not_found_index"]:
            if (needle in ra[2]) != (needle in rb[2]):
                errs.append(f"html mismatch on {needle!r}")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs[:6]))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, status={rb[0]})")

check("authed fetch */*", setup["p1"], accept="*/*", xhr=False, expect_rust=True)
check("authed browser text/html", setup["p1"], accept="text/html,application/xhtml+xml", xhr=False, expect_rust=True)
check("authed XHR JSON", setup["p1"], accept="application/json", xhr=True, expect_rust=True)
check("anonymous XHR JSON (refused/unauth)", None, accept="application/json", xhr=True, expect_rust=True)
check("anonymous HTML (fallback)", None, accept="text/html", xhr=False, expect_rust=False)

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
