#!/usr/bin/env python3
"""Gate 1 for RequestThrottle's cost model on Rust-served requests, sent to
Rails and to Rust on the same DB and Redis:
- the cost is weighted CPU plus DB time (weights 0/0 cost 0.0; DB weight only
  costs no more than the DB time),
- the up-front cost is reserved while a request runs (the bucket's peak
  during the request) and traded for the cost after,
- a request Rust proxies leaves only Rails' own count,
- an `inst-*` service with a site admin developer key's token gets its own
  `service_user_key:` bucket.
Usage: throttle_diff.py [slot]"""
import json, re, socket, sys, threading, time
sys.argv = sys.argv[:1] + [sys.argv[1] if len(sys.argv) > 1 else "12"]
src = open(__file__.rsplit("/", 1)[0] + "/http_diff.py").read().split("results = {}")[0].replace('__file__.rsplit("/", 1)[0]', repr(__file__.rsplit("/", 1)[0]))
exec(src)

REDIS = (ip("canvas-lms-redis-1"), 6379)


def rcmd(sock, *args):
    sock.sendall(("*%d\r\n" % len(args) + "".join("$%d\r\n%s\r\n" % (len(a.encode()), a) for a in args)).encode())
    f = sock.makefile("rb")
    line = f.readline()
    if line.startswith(b"*"):
        n = int(line[1:])
        out = []
        for _ in range(max(n, 0)):
            l = f.readline()
            out.append(f.read(int(l[1:]) + 2)[:-2].decode() if int(l[1:]) >= 0 else None)
        return out
    if line.startswith(b"$"):
        n = int(line[1:])
        return None if n < 0 else f.read(n + 2)[:-2].decode()
    return line[1:].strip().decode()


def conn():
    s = socket.create_connection(REDIS)
    rcmd(s, "SELECT", DB)
    return s


def count(key):
    s = conn()
    v = rcmd(s, "HGET", key, "count")
    s.close()
    return float(v) if v else 0.0


def peak_during(key, fn):
    """The bucket's highest count while fn runs (polled)."""
    stop, peak = False, [0.0]
    def poll():
        s = conn()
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


SETUP = r'''require "json"; Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default
u = User.create!(name: "TH"); u.register!
p = u.pseudonyms.create!(unique_id: "th_#{SecureRandom.hex(4)}@e.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
t = u.access_tokens.create!(purpose: "th")
c = Account.default.courses.create!(name: "TH", workflow_state: "available"); c.enroll_student(u, enrollment_state: "active")
puts JSON.generate({token: t.full_token, hashed: AccessToken.hashed_token(t.full_token), dk: t.global_developer_key_id, c: c.id})'''


def setting(name, value):
    v = "nil" if value is None else json.dumps(value)
    runner(f'Setting.set("request_throttle.{name}", {v}) if {v}; Setting.remove("request_throttle.{name}") unless {v}; puts 1')


out = {}
for name, base in SERVERS.items():
    redis("flushdb")
    s = runner(SETUP)
    key = f"request_throttling:token:{s['hashed']}"
    hd = {"Authorization": f"Bearer {s['token']}"}
    rows = {}
    # weights 0/0: every request costs 0.0
    setting("cpu_cost_weight", "0"); setting("db_cost_weight", "0")
    st, h, b = req(base, "GET", f"/api/v1/courses/{s['c']}", headers=hd)
    rows["weights 0/0 cost"] = (rust_served(h), st, h.get("X-Request-Cost"))
    # DB weight only: the cost is the DB time, under the request's wall time
    setting("cpu_cost_weight", "0"); setting("db_cost_weight", "1")
    t0 = time.time()
    st, h, b = req(base, "GET", f"/api/v1/courses/{s['c']}", headers=hd)
    wall = time.time() - t0
    cost = float(h.get("X-Request-Cost") or -1)
    meta_d = float(dict(p.split("=", 1) for p in (h.get("X-Canvas-Meta") or "").split(";") if "=" in p).get("d", "-1"))
    rows["db weight only"] = (rust_served(h), st, 0 < cost < wall, abs(cost - meta_d) < 0.01)
    setting("cpu_cost_weight", None); setting("db_cost_weight", None)
    # a big up-front cost: reserved while the request runs, gone after
    setting("up_front_cost", "300")
    redis("del", key)
    (st, h, b), peak = peak_during(key, lambda: req(base, "GET", f"/api/v1/courses/{s['c']}/assignments", headers=hd))
    rows["up-front reservation"] = (rust_served(h), st, peak >= 290, count(key) < 50)
    # proxied by Rust: only Rails' own reservation and cost
    redis("del", key)
    (st, h, b), peak = peak_during(key, lambda: req(base, "GET", "/api/v1/an_unported_route", headers=hd))
    rows["proxied request"] = (rust_served(h), st, 290 <= peak < 590, count(key) < 50)
    setting("up_front_cost", None)
    # an inst-* service with a site admin developer key's token
    redis("flushdb")
    st, h, b = req(base, "GET", f"/api/v1/courses/{s['c']}", headers=dict(hd, **{"User-Agent": "inst-test-service/abc123"}))
    keys = sorted(k.replace(str(s["dk"]), "DK").replace(s["hashed"], "HASH") for k in redis("keys", "request_throttling:*").split())
    rows["service user key"] = (rust_served(h), st, keys, h.get("X-Rate-Limit-Remaining") is not None)
    out[name] = rows

diffs = 0
for k in out["rails"]:
    a, b = out["rails"][k], out["rust"][k]
    by = "rust" if b[0] else "rails"
    if a[1:] == b[1:]:
        print(f"OK   {k} ({by}) {b[1:]}")
        continue
    diffs += 1
    print(f"DIFF {k} ({by}): rails {a[1:]} rust {b[1:]}")
print(f"\n{len(out['rails']) - diffs}/{len(out['rails'])} identical")
