#!/usr/bin/env python3
"""Gate 1 for page_views rows with enable_page_views=db: the same GETs on
Rails and on Rust, then each server's rows compared column by column.
Masked: id/request_id, timestamps, render_time (timings), url host,
and context_id/session_id/developer_key_id to presence (per-run ids)."""
import json, sys
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402
sys.argv = sys.argv[:1] + [sys.argv[1] if len(sys.argv) > 1 else "12"]
src = open(__file__.rsplit("/", 1)[0] + "/http_diff.py").read().split("results = {}")[0].replace('__file__.rsplit("/", 1)[0]', repr(__file__.rsplit("/", 1)[0]))
exec(src)
COLS = ["user_id", "url", "context_id", "context_type", "asset_id", "asset_type", "controller", "action", "interaction_seconds",
        "user_request", "participated", "summarized", "account_id", "real_user_id", "http_method", "remote_ip", "developer_key_id", "session_id", "user_agent"]
paths = sys.argv[2:] if len(sys.argv) > 2 else []
cases = ["/api/v1/users/self", "/api/v1/courses", "/api/v1/users/self/profile"]
out = {}
for name, base in SERVERS.items():
    u = runner(r'''require "json"; Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default
Setting.set("enable_page_views", "db")
u = User.create!(name: "PV"); u.register!
p = u.pseudonyms.create!(unique_id: "pv_#{SecureRandom.hex(4)}@e.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
t = u.access_tokens.create!(purpose: "pv")
puts JSON.generate({uid: p.unique_id, u: u.id, token: t.full_token})''')
    ck = login(SERVERS["rails"], u["uid"])
    s, h, b = req(SERVERS["rails"], "GET", "/api/v1/users/self?warm=1", ck, headers={"X-Requested-With": "XMLHttpRequest"}); ck = jar(ck, h)
    rows = {}
    for path in cases:
        for auth in ["cookie", "token"]:
            hd = {"User-Agent": "pv-diff"}
            if auth == "token":
                hd["Authorization"] = f"Bearer {u['token']}"
            s, h, b = req(base, "GET", path, ck if auth == "cookie" else None, headers=hd)
            served = "rails" if (not rust_served(h)) else "rust"
            got = runner(f'''require "json"; pv = PageView.where(user_id: {u["u"]}).order(:created_at).last
puts JSON.generate(pv ? pv.attributes.slice(*{json.dumps(COLS)}).merge("count" => PageView.where(user_id: {u["u"]}).count) : nil)''')
            if got:
                got["url"] = got["url"].split("3000", 1)[-1]
                got["user_id"] = got["user_id"] == u["u"]
                # each server's run makes its own rows, so ids differ
                got["context_id"] = got["context_id"] is not None
                got["session_id"] = got["session_id"] is not None
                got["developer_key_id"] = got["developer_key_id"] is not None
            rows[f"{path} {auth}"] = (served, s, got)
    runner('Setting.set("enable_page_views", "false"); puts 1')
    out[name] = rows
diffs = 0
for k in out["rails"]:
    a, b = out["rails"][k], out["rust"][k]
    if a[2] == b[2] and a[1] == b[1]:
        print(f"OK   {k} ({b[0]})")
        continue
    diffs += 1
    cols = {c: (a[2] or {}).get(c), } if False else None
    d = {c: ((a[2] or {}).get(c), (b[2] or {}).get(c)) for c in set((a[2] or {}) | (b[2] or {})) if (a[2] or {}).get(c) != (b[2] or {}).get(c)}
    print(f"DIFF {k} ({b[0]}) status {a[1]}/{b[1]}: {d}")
print(f"\n{len(out['rails']) - diffs}/{len(out['rails'])} identical")
