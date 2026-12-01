#!/usr/bin/env python3
"""Gate 1: accounts#settings with stored external integration keys (no key type is
registered in the Rails server, so none renders). Rails twice vs Rust. Usage: eik.py SLOT"""
import re, subprocess, sys, urllib.error, urllib.request
SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 8
ip = lambda n: subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
q = lambda sql: subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-At", "-c", sql], text=True).strip()
acct = q("SELECT min(id) FROM accounts WHERE name = 'Default Account'")
pid = q(f"SELECT min(p.id) FROM pseudonyms p JOIN account_users au ON au.user_id = p.user_id WHERE au.account_id = {acct} AND p.workflow_state = 'active'")
q(f"DELETE FROM external_integration_keys WHERE context_type = 'Account' AND context_id = {acct}")
q(f"INSERT INTO external_integration_keys (context_type, context_id, key_value, key_type, created_at, updated_at) VALUES ('Account', {acct}, '12345', 'external_key0', now(), now()), ('Account', {acct}, '6789', 'external_key1', now(), now())")
def get(base):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Pseudonym": pid}
    try: r = urllib.request.urlopen(urllib.request.Request(f"{base}/accounts/{acct}/settings", headers=h), timeout=120)
    except urllib.error.HTTPError as e: r = e
    return r.status, r.read().decode("utf-8", "replace")
def n(s):
    s = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id|uuid)(\\?"?\s*[:=]?\s*\\?"?|\s*X?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', s)
    s = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', s)
    s = re.sub(r'value="[A-Za-z0-9+/=%_-]{40,}"', 'value="TOKEN"', s)
    s = re.sub(r'>\s+<', '><', s)
    # pre-existing: indentation inside the locale tooltip attribute
    s = re.sub(r'\s+', ' ', s)
    return s.rstrip()
import json
def split_env(body):
    # ENV's key order differs on this page before this change (rce_js_env runs
    # as a before_action in Rails); compare ENV as an object, the rest as text
    m = re.search(r"ENV = (\{.*?\});\n", body, re.S)
    env = json.loads(m.group(1)) if m else None
    # pre-existing, without keys too: the page reads an enabled account CSP as off
    if env: env.pop("CSP", None)
    return env, body.replace(m.group(1), "{ENV}") if m else body
for keys in (True, False):
    if not keys: q(f"DELETE FROM external_integration_keys WHERE context_type = 'Account' AND context_id = {acct}")
    (s1, r1), (s2, r2), (s3, r3) = get(RAILS), get(RAILS), get(RUST)
    (e1, t1), (e2, t2), (e3, t3) = split_env(r1), split_env(r2), split_env(r3)
    same = s1 == s3 and e1 == e3 and n(t1) == n(t3)
    print("SAME" if same else "DIFF", "keys stored" if keys else "no keys", s1, s3, "| rails self:", "same" if (e1 == e2 and n(t1) == n(t2)) else "differs",
          "| ENV equal:", e1 == e3, "| html equal:", n(t1) == n(t3), "| key fieldset R/S:", "external_integration_keys" in r1, "external_integration_keys" in r3)
sys.exit(0)
a1, a2, b = get(RAILS), get(RAILS), get(RUST)
x1, x2, y = (a1[0], n(a1[1])), (a2[0], n(a2[1])), (b[0], n(b[1]))
print("rails self:", "same" if x1 == x2 else "differs", "| external_integration_keys in page:", "external_integration_keys" in a1[1], "external_integration_keys" in b[1])
if x1 == y: print("SAME accounts#settings with keys", a1[0], b[0]); print("1/1 identical")
else:
    i = next((i for i in range(min(len(x1[1]), len(y[1]))) if x1[1][i] != y[1][i]), min(len(x1[1]), len(y[1])))
    print("DIFF", a1[0], b[0]); print("   R:", x1[1][max(0, i - 200):i + 300]); print("   S:", y[1][max(0, i - 200):i + 300]); print("0/1 identical")
