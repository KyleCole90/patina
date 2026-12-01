#!/usr/bin/env python3
"""Gate 1 for InstAccess token authentication, masquerading, tenant/dev-key
checks, invalid/expired tokens, and InstAccess throttle buckets + jti blocklist.

Expects `CANVAS_TEST_SERVER_NAME` (Rails) and `CANVAS_RUST_SERVER_NAME` (Rust)
running on SLOT with `inst_access_signature` configured in credentials.test.yml.
"""
import json
import os
import socket
import subprocess
import sys
import urllib.error
import urllib.request

SCRIPTS_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, SCRIPTS_DIR)
from served import rust_served

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 12
RAILS_CTR = os.environ.get("CANVAS_TEST_SERVER_NAME", f"canvas-test-server-{SLOT}-ci")
RUST_CTR = os.environ.get("CANVAS_RUST_SERVER_NAME", f"canvas-rust-test-server-{SLOT}-ci")
REDIS_DB = str(SLOT + 1)


def ip(ctr):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", ctr],
        text=True,
    ).strip()


RAILS_BASE = f"http://{ip(RAILS_CTR)}:3000"
RUST_BASE = f"http://{ip(RUST_CTR)}:3000"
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


def runner(code):
    p = subprocess.run(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_CTR, "bundle", "exec", "rails", "runner", code],
        text=True,
        capture_output=True,
    )
    if p.returncode != 0:
        raise RuntimeError(f"rails runner failed ({p.returncode}):\nSTDOUT:\n{p.stdout}\nSTDERR:\n{p.stderr}")
    return json.loads(p.stdout.strip().splitlines()[-1])


def req(base, method, path, headers=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if headers:
        h.update(headers)
    r = urllib.request.Request(base + path, method=method, headers=h)
    try:
        with urllib.request.urlopen(r, timeout=15) as resp:
            return resp.status, dict(resp.headers.items()), resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers.items()), e.read().decode("utf-8", "replace")


def hdr(headers, name):
    for k, v in headers.items():
        if k.lower() == name.lower():
            return v
    return None


SETUP = r'''
require "json"
require "json/jwt"
Account.clear_special_account_cache!(force: true)
site_admin = Account.site_admin
root = Account.default
u1 = User.create!(name: "InstAccess User"); u1.register!
u1.pseudonyms.create!(unique_id: "ia_u1_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
u2 = User.create!(name: "InstAccess Admin"); u2.register!
u2.pseudonyms.create!(unique_id: "ia_u2_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
root.account_users.create!(user: u2)
u_del = User.create!(name: "Deleted User"); u_del.register!; u_del.destroy!
c1 = root.courses.create!(name: "IA Course", workflow_state: "available")
c1.enroll_student(u1, enrollment_state: "active")
oauth_tok = u1.access_tokens.create!(purpose: "ia-plain")

dk_on = DeveloperKey.create!(name: "IA Key On", account: root, workflow_state: "active")
DeveloperKeyAccountBinding.find_or_initialize_by(developer_key: dk_on, account: root).update!(workflow_state: "on")
dk_off = DeveloperKey.create!(name: "IA Key Off", account: root, workflow_state: "active")
DeveloperKeyAccountBinding.find_or_initialize_by(developer_key: dk_off, account: root).update!(workflow_state: "off")

# Ensure InstAccess configured from mounted credentials.test.yml
InstAccessSupport.configure_inst_access!
raise "InstAccess not configured" unless InstAccess.configured?

rsa_valid = InstAccess::Token.for_user(
  user_uuid: u1.uuid, account_uuid: root.uuid,
  client_id: dk_on.global_id.to_s, instructure_service: true
).to_unencrypted_token_string

rsa_valid_non_svc = InstAccess::Token.for_user(
  user_uuid: u1.uuid, account_uuid: root.uuid,
  client_id: dk_on.global_id.to_s, instructure_service: false
).to_unencrypted_token_string

jti_blocked = "11111111-2222-3333-4444-555555555555"
rsa_blocked_jti = JSON::JWT.new(
  iss: InstAccess::Token::ISSUER, jti: jti_blocked, iat: Time.now.to_i, exp: Time.now.to_i + 3600,
  sub: u1.uuid, acct: root.uuid
).sign(InstAccess.config.signing_key).to_s

rsa_expired = JSON::JWT.new(
  iss: InstAccess::Token::ISSUER, jti: SecureRandom.uuid, iat: Time.now.to_i - 7200, exp: Time.now.to_i - 60,
  sub: u1.uuid, acct: root.uuid
).sign(InstAccess.config.signing_key).to_s

# Tamper signature
parts = rsa_valid.split(".")
rsa_bad_sig = "#{parts[0]}.#{parts[1]}.#{"A" * 342}"

# Oct service key
oct_jwk = JSON::JWK.new(kid: "new-quizzes/main", kty: "oct", k: "astringthatisactually32byteslong")
oct_valid = JSON::JWT.new(
  iss: "quiz-api.instructure.com", jti: SecureRandom.uuid, iat: Time.now.to_i, exp: Time.now.to_i + 3600,
  sub: u1.uuid, acct: root.uuid
).sign(oct_jwk).to_s
oct_bad = "#{oct_valid.split(".")[0..1].join(".")}.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"

# RSA JWK service key (same RSA keypair registered under kid svc-rsa/1)
rsa_svc_jwk = InstAccess.config.signing_key.to_jwk(kid: "svc-rsa/1")
rsa_svc_valid = JSON::JWT.new(
  iss: "rsa-svc.instructure.com", jti: SecureRandom.uuid, iat: Time.now.to_i, exp: Time.now.to_i + 3600,
  sub: u1.uuid, acct: root.uuid
).sign(InstAccess.config.signing_key, :RS256).tap { |j| j.header[:kid] = "svc-rsa/1" }
# Re-sign with kid in header
jwt_r = JSON::JWT.new(
  iss: "rsa-svc.instructure.com", jti: SecureRandom.uuid, iat: Time.now.to_i, exp: Time.now.to_i + 3600,
  sub: u1.uuid, acct: root.uuid
)
jwt_r.header[:kid] = "svc-rsa/1"
rsa_svc_valid = jwt_r.sign(InstAccess.config.signing_key, :RS256).to_s

# Masquerade tokens
masq_valid = InstAccess::Token.for_user(
  user_uuid: u1.uuid, account_uuid: root.uuid,
  real_user_uuid: u2.uuid, real_user_shard_id: Shard.current.id
).to_unencrypted_token_string

masq_missing_real = InstAccess::Token.for_user(
  user_uuid: u1.uuid, account_uuid: root.uuid,
  real_user_uuid: "00000000-0000-0000-0000-000000000000", real_user_shard_id: Shard.current.id
).to_unencrypted_token_string

# Deleted user, bad dev key, wrong tenant
tok_deleted_user = InstAccess::Token.for_user(user_uuid: u_del.uuid, account_uuid: root.uuid).to_unencrypted_token_string
tok_dk_off = InstAccess::Token.for_user(user_uuid: u1.uuid, account_uuid: root.uuid, client_id: dk_off.global_id.to_s).to_unencrypted_token_string
tok_wrong_tenant = InstAccess::Token.for_user(user_uuid: u1.uuid, account_uuid: "wrong-tenant-uuid").to_unencrypted_token_string

puts JSON.generate({
  u1_id: u1.id, u2_id: u2.id, c1_id: c1.id,
  dk_on_gid: dk_on.global_id.to_s,
  oauth_tok: oauth_tok.full_token,
  rsa_valid: rsa_valid,
  rsa_valid_hash: AccessToken.hashed_token(rsa_valid),
  rsa_valid_non_svc: rsa_valid_non_svc,
  rsa_valid_non_svc_hash: AccessToken.hashed_token(rsa_valid_non_svc),
  jti_blocked: jti_blocked,
  rsa_blocked_jti: rsa_blocked_jti,
  rsa_expired: rsa_expired,
  rsa_bad_sig: rsa_bad_sig,
  oct_valid: oct_valid,
  oct_bad: oct_bad,
  rsa_svc_valid: rsa_svc_valid,
  masq_valid: masq_valid,
  masq_missing_real: masq_missing_real,
  tok_deleted_user: tok_deleted_user,
  tok_dk_off: tok_dk_off,
  tok_wrong_tenant: tok_wrong_tenant,
})
'''


def set_feature(flag, state):
    code = f'Account.site_admin.{"enable" if state else "disable"}_feature!(:{flag}); puts "1"'
    runner(code)


def set_setting(key, val):
    v = "nil" if val is None else json.dumps(val)
    code = f'if {v}; Setting.set({json.dumps(key)}, {v}); else; Setting.remove({json.dumps(key)}); end; puts "1"'
    runner(code)


def normalize_resp(st, h, b):
    try:
        body = json.loads(b)
    except Exception:
        body = b
    meta = hdr(h, "x-canvas-meta") or ""
    meta_keys = sorted(p.split("=", 1)[0] for p in meta.split(";") if "=" in p)
    has_at_dk = ("at" in meta_keys, "dk" in meta_keys)
    return {
        "status": st,
        "www_auth": hdr(h, "www-authenticate"),
        "user_id": hdr(h, "x-canvas-user-id"),
        "real_user_id": hdr(h, "x-canvas-real-user-id"),
        "has_at_dk": has_at_dk,
        "body": body,
    }


s = runner(SETUP)
results = {}

for side, base in [("rails", RAILS_BASE), ("rust", RUST_BASE)]:
    set_feature("enforce_service_token_tenant_matching", False)
    redis("FLUSHDB")
    rows = {}

    cases = [
        ("rsa valid self", f"/api/v1/users/self", {"Authorization": f"Bearer {s['rsa_valid']}"}),
        ("rsa valid course", f"/api/v1/courses/{s['c1_id']}", {"Authorization": f"Bearer {s['rsa_valid']}"}),
        ("oct service key valid", f"/api/v1/users/self", {"Authorization": f"Bearer {s['oct_valid']}"}),
        ("rsa jwk service key valid", f"/api/v1/users/self", {"Authorization": f"Bearer {s['rsa_svc_valid']}"}),
        ("masquerade valid", f"/api/v1/users/self", {"Authorization": f"Bearer {s['masq_valid']}"}),
        ("masquerade same as_user_id", f"/api/v1/users/self?as_user_id={s['u1_id']}", {"Authorization": f"Bearer {s['masq_valid']}"}),
        ("masquerade change denied", f"/api/v1/users/self?as_user_id={s['u2_id']}", {"Authorization": f"Bearer {s['masq_valid']}"}),
        ("masquerade missing real user", f"/api/v1/users/self", {"Authorization": f"Bearer {s['masq_missing_real']}"}),
        ("rsa bad signature", f"/api/v1/users/self", {"Authorization": f"Bearer {s['rsa_bad_sig']}"}),
        ("oct bad signature", f"/api/v1/users/self", {"Authorization": f"Bearer {s['oct_bad']}"}),
        ("rsa expired", f"/api/v1/users/self", {"Authorization": f"Bearer {s['rsa_expired']}"}),
        ("deleted user", f"/api/v1/users/self", {"Authorization": f"Bearer {s['tok_deleted_user']}"}),
        ("developer key off", f"/api/v1/users/self", {"Authorization": f"Bearer {s['tok_dk_off']}"}),
        ("wrong tenant flag off", f"/api/v1/users/self", {"Authorization": f"Bearer {s['tok_wrong_tenant']}"}),
        ("plain oauth token still works", f"/api/v1/users/self", {"Authorization": f"Bearer {s['oauth_tok']}"}),
    ]
    for label, path, hd in cases:
        st, h, b = req(base, "GET", path, hd)
        rows[label] = (rust_served(h), normalize_resp(st, h, b))

    # Wrong tenant with feature flag ON
    set_feature("enforce_service_token_tenant_matching", True)
    st, h, b = req(base, "GET", "/api/v1/users/self", {"Authorization": f"Bearer {s['tok_wrong_tenant']}"})
    rows["wrong tenant flag on"] = (rust_served(h), normalize_resp(st, h, b))
    set_feature("enforce_service_token_tenant_matching", False)

    # Throttle bucket: InstAccess service token + inst-* UA -> service_user_key:<client_id>
    redis("FLUSHDB")
    st, h, b = req(base, "GET", f"/api/v1/courses/{s['c1_id']}", {
        "Authorization": f"Bearer {s['rsa_valid']}",
        "User-Agent": "inst-quiz-api/1a2b3c",
    })
    keys = sorted(k.replace(s["dk_on_gid"], "DK_ON").replace(s["rsa_valid_hash"], "HASH")
                  for k in (redis("KEYS", "request_throttling:*") or []))
    rows["throttle inst service bucket"] = (rust_served(h), {
        "status": st,
        "keys": keys,
        "has_rlr": hdr(h, "x-rate-limit-remaining") is not None,
    })

    # Throttle bucket: non-service InstAccess token with inst-* UA -> token:<hash>
    redis("FLUSHDB")
    st, h, b = req(base, "GET", f"/api/v1/courses/{s['c1_id']}", {
        "Authorization": f"Bearer {s['rsa_valid_non_svc']}",
        "User-Agent": "inst-quiz-api/1a2b3c",
    })
    keys = sorted(k.replace(s["dk_on_gid"], "DK_ON").replace(s["rsa_valid_non_svc_hash"], "HASH")
                  for k in (redis("KEYS", "request_throttling:*") or []))
    rows["throttle non-service falls to token bucket"] = (rust_served(h), {
        "status": st,
        "keys": keys,
    })

    # Throttle jti blocklist (seeded in request_throttle.blocklist before server boot)
    redis("FLUSHDB")
    st, h, b = req(base, "GET", f"/api/v1/courses/{s['c1_id']}", {
        "Authorization": f"Bearer {s['rsa_blocked_jti']}",
    })
    rows["throttle jti blocklisted"] = (rust_served(h), {
        "status": st,
        "rlr": hdr(h, "x-rate-limit-remaining"),
        "body": b,
    })

    results[side] = rows

diffs = 0
not_rust = 0
for k in results["rails"]:
    ra = results["rails"][k][1]
    by_rust, ru = results["rust"][k]
    if not by_rust:
        not_rust += 1
    if ra == ru:
        print(f"OK   [{('rust' if by_rust else 'PROXY')}] {k}")
    else:
        diffs += 1
        print(f"DIFF [{('rust' if by_rust else 'PROXY')}] {k}\n  rails: {ra}\n  rust : {ru}")

total = len(results["rails"])
print(f"\nInstAccess Gate 1: {total - diffs}/{total} identical ({total - not_rust}/{total} served by Rust)")
sys.exit(1 if diffs or not_rust else 0)
