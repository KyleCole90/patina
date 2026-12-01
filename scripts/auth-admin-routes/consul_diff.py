#!/usr/bin/env python3
"""Gate 1 for Consul DynamicSettings: compares Rails and Rust reading the same
local Consul container on SLOT across:
1. private tree YAML (`request_throttle.yml` up_front_cost_by_path_regex)
2. fallback key order (`global/private/canvas/request_throttle.yml`)
3. config tree + prefix (`rich-content-service/app-host` in page ENV JSON)
4. private tree -> InstAccess service key loaded dynamically from Consul
5. cache retention without reset vs reload on `X-Canvas-Test-Reset`
"""
import json
import os
import re
import socket
import subprocess
import sys
import threading
import urllib.error
import urllib.request

SCRIPTS_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, SCRIPTS_DIR)
from served import rust_served

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 12
RAILS_CTR = os.environ.get("CANVAS_TEST_SERVER_NAME", f"canvas-test-server-{SLOT}-ci")
RUST_CTR = os.environ.get("CANVAS_RUST_SERVER_NAME", f"canvas-rust-test-server-{SLOT}-ci")
CONSUL_CTR = os.environ.get("CANVAS_CONSUL_NAME", f"canvas-consul-{SLOT}")
REDIS_DB = str(SLOT + 1)


def ip(ctr):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", ctr],
        text=True,
    ).strip()


RAILS_BASE = f"http://{ip(RAILS_CTR)}:3000"
RUST_BASE = f"http://{ip(RUST_CTR)}:3000"
CONSUL_BASE = f"http://{ip(CONSUL_CTR)}:8500"
REDIS_ADDR = (ip("canvas-lms-redis-1"), 6379)


def rcmd(sock, *args):
    payload = f"*{len(args)}\r\n" + "".join(f"${len(a.encode())}\r\n{a}\r\n" for a in args)
    sock.sendall(payload.encode())
    f = sock.makefile("rb")
    line = f.readline()
    if line.startswith(b"*"):
        n = int(line[1:])
        out = []
        for _ in range(max(n, 0)):
            l = f.readline()
            sz = int(l[1:])
            out.append(f.read(sz + 2)[:-2].decode() if sz >= 0 else None)
        return out
    if line.startswith(b"$"):
        sz = int(line[1:])
        return None if sz < 0 else f.read(sz + 2)[:-2].decode()
    return line[1:].strip().decode()


def redis(*args):
    s = socket.create_connection(REDIS_ADDR)
    rcmd(s, "SELECT", REDIS_DB)
    res = rcmd(s, *args)
    s.close()
    return res


def consul_put(key, value):
    r = urllib.request.Request(f"{CONSUL_BASE}/v1/kv/{key}", data=value.encode("utf-8"), method="PUT")
    with urllib.request.urlopen(r, timeout=5) as resp:
        assert resp.status == 200


def consul_delete(key, recurse=False):
    q = "?recurse=true" if recurse else ""
    r = urllib.request.Request(f"{CONSUL_BASE}/v1/kv/{key}{q}", method="DELETE")
    with urllib.request.urlopen(r, timeout=5) as resp:
        assert resp.status == 200


def peak_during(key, fn):
    stop, peak = False, [0.0]
    def poll():
        s = socket.create_connection(REDIS_ADDR)
        rcmd(s, "SELECT", REDIS_DB)
        while not stop:
            v = rcmd(s, "HGET", key, "count")
            if v:
                peak[0] = max(peak[0], float(v))
        s.close()
    t = threading.Thread(target=poll)
    t.start()
    out = fn()
    stop = True
    t.join()
    return out, peak[0]


def runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_CTR, "bundle", "exec", "rails", "runner", code],
        text=True,
        stderr=subprocess.DEVNULL,
    )
    return json.loads(out.strip().splitlines()[-1])


def req(base, method, path, headers=None, reset=True):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json"}
    if reset:
        h["X-Canvas-Test-Reset"] = "1"
    if headers:
        h.update(headers)
    r = urllib.request.Request(base + path, method=method, headers=h)
    try:
        with urllib.request.urlopen(r, timeout=15) as resp:
            return resp.status, dict(resp.headers.items()), resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers.items()), e.read().decode("utf-8", "replace")


SETUP = r'''
require "json"
require "json/jwt"
Account.clear_special_account_cache!(force: true)
Account.site_admin
root = Account.default
u = User.create!(name: "Consul User"); u.register!
p = u.pseudonyms.create!(unique_id: "consul_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
t = u.access_tokens.create!(purpose: "consul-test")
c = root.courses.create!(name: "Consul Course", workflow_state: "available")
c.enroll_teacher(u, enrollment_state: "active")
wp = c.wiki_pages.create!(title: "Consul Page", body: "hello", workflow_state: "active")

# Sign an InstAccess token with a service key that ONLY lives in Consul!
consul_jwk = JSON::JWK.new(kid: "consul-svc/1", kty: "oct", k: "consul-only-secret-32-bytes-long")
consul_ia_tok = JSON::JWT.new(
  iss: "consul-svc.instructure.com", jti: SecureRandom.uuid, iat: Time.now.to_i, exp: Time.now.to_i + 3600,
  sub: u.uuid, acct: root.uuid
).sign(consul_jwk).to_s

puts JSON.generate({
  u_id: u.id, p_id: p.id, c_id: c.id, wp_url: wp.url,
  token: t.full_token, hashed: AccessToken.hashed_token(t.full_token),
  consul_ia_tok: consul_ia_tok,
})
'''


def extract_rce_host(html):
    m = re.search(r'"RICH_CONTENT_APP_HOST"\s*:\s*("[^"]*"|null)', html)
    return json.loads(m.group(1)) if m else "NOT_FOUND"


s = runner(SETUP)
results = {}

for side, base in [("rails", RAILS_BASE), ("rust", RUST_BASE)]:
    rows = {}
    for k in (
        "config/canvas/test/rich-content-service/app-host",
        "config/canvas/rich-content-service/app-host",
        "global/config/canvas/test/rich-content-service/app-host",
        "global/config/canvas/rich-content-service/app-host",
    ):
        consul_delete(k)
    redis("FLUSHDB")
    tok_key = f"request_throttling:token:{s['hashed']}"
    auth_h = {"Authorization": f"Bearer {s['token']}"}
    quiz_path = f"/courses/{s['c_id']}/quizzes"

    # 1. Private tree YAML: up_front_cost_by_path_regex from private/canvas/test/request_throttle.yml
    redis("DEL", tok_key)
    (st, h, _), peak = peak_during(tok_key, lambda: req(base, "GET", f"/api/v1/courses/{s['c_id']}/assignments", auth_h, reset=True))
    rows["private tree up_front_cost"] = (rust_served(h), st, peak >= 340)

    # 2. Config tree + prefix: config/canvas/test/rich-content-service/app-host
    consul_put("config/canvas/test/rich-content-service/app-host", "http://rce-from-consul.test")
    st, h, body = req(base, "GET", quiz_path, {
        "Accept": "text/html",
        "X-Canvas-Test-Pseudonym": str(s["p_id"]),
    }, reset=True)
    rows["config tree rich-content-service app-host"] = (rust_served(h), st, extract_rce_host(body))

    # 3. Cache retention without reset, then refresh with reset
    consul_put("config/canvas/test/rich-content-service/app-host", "http://rce-updated.test")
    st1, h1, b1 = req(base, "GET", quiz_path, {
        "Accept": "text/html",
        "X-Canvas-Test-Pseudonym": str(s["p_id"]),
    }, reset=False)
    st2, h2, b2 = req(base, "GET", quiz_path, {
        "Accept": "text/html",
        "X-Canvas-Test-Pseudonym": str(s["p_id"]),
    }, reset=True)
    rows["cache retained then refreshed on reset"] = (
        rust_served(h1) and rust_served(h2),
        extract_rce_host(b1),
        extract_rce_host(b2),
    )

    # 4. Env-less fallback (`config/canvas/rich-content-service/app-host`) when env key absent
    consul_delete("config/canvas/test/rich-content-service/app-host")
    consul_put("config/canvas/rich-content-service/app-host", "http://rce-envless.test")
    st, h, body = req(base, "GET", quiz_path, {
        "Accept": "text/html",
        "X-Canvas-Test-Pseudonym": str(s["p_id"]),
    }, reset=True)
    rows["env-less fallback app-host"] = (rust_served(h), st, extract_rce_host(body))

    # 5. Global fallback (`global/config/canvas/rich-content-service/app-host`) when service keys absent
    consul_delete("config/canvas/rich-content-service/app-host")
    consul_put("global/config/canvas/rich-content-service/app-host", "http://rce-global.test")
    st, h, body = req(base, "GET", quiz_path, {
        "Accept": "text/html",
        "X-Canvas-Test-Pseudonym": str(s["p_id"]),
    }, reset=True)
    rows["global fallback app-host"] = (rust_served(h), st, extract_rce_host(body))

    # 6. Private tree -> InstAccess service key ONLY in Consul
    st, h, b = req(base, "GET", "/api/v1/users/self", {
        "Authorization": f"Bearer {s['consul_ia_tok']}",
    }, reset=True)
    rows["consul inst_access_service_keys.yml"] = (rust_served(h), st, json.loads(b).get("id"))

    results[side] = rows

diffs = 0
not_rust = 0
for k in results["rails"]:
    ra = results["rails"][k][1:]
    by_rust = results["rust"][k][0]
    ru = results["rust"][k][1:]
    if not by_rust:
        not_rust += 1
    if ra == ru:
        print(f"OK   [{('rust' if by_rust else 'PROXY')}] {k}: {ru}")
    else:
        diffs += 1
        print(f"DIFF [{('rust' if by_rust else 'PROXY')}] {k}\n  rails: {ra}\n  rust : {ru}")

total = len(results["rails"])
print(f"\nConsul Gate 1: {total - diffs}/{total} identical ({total - not_rust}/{total} served by Rust)")
sys.exit(1 if diffs or not_rust else 0)
