#!/usr/bin/env python3
"""Gate 1 for `browser_supported?` on Rust-served layout pages: the session's
browser_key / browser_supported writes and the unsupported browser notice,
sent to Rails and to Rust on the same DB. Compared per case: status, the
session keys the response writes (session_id as "equals X-Session-Id"),
and ENV.notices. Usage: browser_key_diff.py [slot]"""
import json, re, sys
sys.argv = sys.argv[:1] + [sys.argv[1] if len(sys.argv) > 1 else "12"]
src = open(__file__.rsplit("/", 1)[0] + "/http_diff.py").read().split("results = {}")[0].replace('__file__.rsplit("/", 1)[0]', repr(__file__.rsplit("/", 1)[0]))
exec(src)

CHROME = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36"
OLD_FF = "Mozilla/5.0 (X11; Linux x86_64; rv:80.0) Gecko/20100101 Firefox/80.0"
OLD_SAFARI = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/13.1 Safari/605.1.15"
SETUP = r'''require "json"; Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default
u = User.create!(name: "BK"); u.register!
p = u.pseudonyms.create!(unique_id: "bk_#{SecureRandom.hex(4)}@e.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
c = Account.default.courses.create!(name: "BK", workflow_state: "available", is_public: true); c.enroll_student(u, enrollment_state: "active")
puts JSON.generate({uid: p.unique_id, c: c.id})'''


def session(h):
    c = next((x.split(";", 1)[0].split("=", 1)[1] for x in h.get_all("Set-Cookie") or [] if x.startswith("_normandy_session=")), None)
    if c is None:
        return None
    out = subprocess.run(["docker", "exec", "-i", RC, "ruby", "/tmp/decode_session.rb"], input=c + "\n", text=True, capture_output=True).stdout
    keys = dict(re.findall(r'"(browser_key|browser_supported|session_id)" => ("[^"]*"|\w+)', out))
    if "session_id" in keys:
        keys["session_id"] = "X-Session-Id" if keys["session_id"].strip('"') == h.get("X-Session-Id") else keys["session_id"]
    return keys


def notices(body):
    m = re.search(r'"notices":(\[.*?\])(?:,"|})', body)
    return m and json.loads(m.group(1))


out = {}
for name, base in SERVERS.items():
    s = runner(SETUP)
    rows = {}
    ck = login(SERVERS["rails"], s["uid"])  # Rails' login resets the browser keys
    for label, ua, extra in [("chrome", CHROME, ""), ("chrome again", CHROME, ""), ("old firefox", OLD_FF, ""),
                             ("old firefox dismissed", OLD_FF, "; unsupported_browser_dismissed=1"), ("old safari", OLD_SAFARI, "")]:
        st, h, b = req(base, "GET", "/profile/settings", ck + extra, headers={"Accept": "text/html", "User-Agent": ua})
        rows[label] = (rust_served(h), st, session(h), notices(b))
        ck = jar(ck, h)
    st, h, b = req(base, "GET", f"/courses/{s['c']}", None, headers={"Accept": "text/html", "User-Agent": CHROME})
    rows["anonymous public course"] = (rust_served(h), st, session(h), notices(b))
    out[name] = rows

diffs = 0
for k in out["rails"]:
    a, b = out["rails"][k], out["rust"][k]
    by = "rust" if b[0] else "rails"
    if a[1:] == b[1:]:
        print(f"OK   {k} ({by})")
        continue
    diffs += 1
    print(f"DIFF {k} ({by}): rails {a[1:]} rust {b[1:]}")
print(f"\n{len(out['rails']) - diffs}/{len(out['rails'])} identical")
