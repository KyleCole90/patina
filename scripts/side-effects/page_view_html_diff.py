#!/usr/bin/env python3
"""Gate 1 for page views with enable_page_views=db (as production sets it:
a `settings` row): HTML pages, API GETs, an asset access, a 404, and the
interaction-seconds PUT, sent to Rails and to Rust on the same DB. Each
server's newest page_views row for the user is compared column by column.
Masked: request_id, timestamps, render_time (timings), url host; ids that
differ per run are compared by what they point to (context and asset
access by type and code). Usage: page_view_html_diff.py [slot]"""
import json, re, sys
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402
sys.argv = sys.argv[:1] + [sys.argv[1] if len(sys.argv) > 1 else "12"]
src = open(__file__.rsplit("/", 1)[0] + "/http_diff.py").read().split("results = {}")[0].replace('__file__.rsplit("/", 1)[0]', repr(__file__.rsplit("/", 1)[0]))
exec(src)

COLS = ["url", "context_type", "asset_id", "asset_type", "controller", "action", "interaction_seconds", "user_request",
        "participated", "summarized", "account_id", "real_user_id", "http_method", "remote_ip", "developer_key_id", "user_agent"]
SETUP = r'''require "json"; Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default
Setting.set("enable_page_views", "db")
u = User.create!(name: "PV"); u.register!
p = u.pseudonyms.create!(unique_id: "pv_#{SecureRandom.hex(4)}@e.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
t = u.access_tokens.create!(purpose: "pv")
c = Account.default.courses.create!(name: "PV", workflow_state: "available"); c.enroll_student(u, enrollment_state: "active")
pg = c.wiki_pages.create!(title: "PV page", body: "hi", workflow_state: "active")
a = c.assignments.create!(title: "PV asg", workflow_state: "published")
d = c.discussion_topics.create!(title: "PV topic", message: "m", workflow_state: "active")
g = c.groups.create!(name: "PV group"); g.add_user(u, "accepted")
puts JSON.generate({uid: p.unique_id, u: u.id, token: t.full_token, c: c.id, pg: pg.url, a: a.id, d: d.id, g: g.id})'''


def cases(s):
    c, html, api = s["c"], {"Accept": "text/html"}, {"Accept": "application/json"}
    return [
        ("dashboard", "/", html), ("course home", f"/courses/{c}", html),
        ("assignments index", f"/courses/{c}/assignments", html), ("assignment show", f"/courses/{c}/assignments/{s['a']}", html),
        ("modules", f"/courses/{c}/modules", html), ("wiki page", f"/courses/{c}/pages/{s['pg']}", html),
        ("discussion", f"/courses/{c}/discussion_topics/{s['d']}", html), ("group home", f"/groups/{s['g']}", html),
        ("profile settings", "/profile/settings", html), ("calendar", "/calendar", html),
        ("course 404", "/courses/999999999", html),
        ("api course", f"/api/v1/courses/{c}", api), ("api assignments", f"/api/v1/courses/{c}/assignments", api),
        ("api self", "/api/v1/users/self", api), ("api group", f"/api/v1/groups/{s['g']}", api),
        ("api group users", f"/api/v1/groups/{s['g']}/users", api), ("api own profile", "/api/v1/users/self/profile", api),
        ("profile show", "/profile", html), ("communication", "/profile/communication", html),
    ]


def newest(uid, after):
    return runner(f'''require "json"
pv = PageView.where(user_id: {uid}).where.not(request_id: {json.dumps(after)}).order(:created_at).last
if pv
  h = pv.attributes.slice(*{json.dumps(COLS)})
  h["context"] = pv.context_id && (pv.context_type + ":" + pv.context.try(:name).to_s)
  h["asset"] = pv.asset_user_access_id && AssetUserAccess.find(pv.asset_user_access_id).asset_code.sub(/_\\d+\\z/, "_N")
  h["session"] = !pv.session_id.nil?
  h["render_time"] = !pv.render_time.nil?
  h["request_id"] = pv.request_id
end
puts JSON.generate(h)''')


out = {}
for name, base in SERVERS.items():
    s = runner(SETUP)
    ck = login(SERVERS["rails"], s["uid"])
    s2, h, b = req(SERVERS["rails"], "GET", "/api/v1/users/self?warm=1", ck, headers={"X-Requested-With": "XMLHttpRequest"}); ck = jar(ck, h)
    seen = runner(f'require "json"; puts JSON.generate(PageView.where(user_id: {s["u"]}).pluck(:request_id))')
    rows = {}
    for label, path, hd in cases(s):
        for auth in (["cookie", "token"] if path.startswith("/api/") else ["cookie"]):
            hd2 = dict(hd, **{"User-Agent": "pv-diff"})
            if auth == "token":
                hd2["Authorization"] = f"Bearer {s['token']}"
            st, h, body = req(base, "GET", path, ck if auth == "cookie" else None, headers=hd2)
            served = "rails" if (not rust_served(h)) else "rust"
            got = newest(s["u"], seen)
            if got:
                seen.append(got.pop("request_id"))
                got["url"] = re.sub(r"\d+", "N", got["url"].split("3000", 1)[-1])
            rows[f"{label} {auth}"] = (served, st, got)
            if label == "course home" and auth == "cookie":
                upd = re.search(r'"page_view_update_url":"([^"]+)"', body)
                if upd:
                    url = upd.group(1).replace("\\u0026", "&")
                    st2, h2, b2 = req(base, "PUT", url, ck, b"interaction_seconds=17",
                                      {"X-Requested-With": "XMLHttpRequest", "Content-Type": "application/x-www-form-urlencoded"})
                    pv_id = url.split("/page_views/")[1].split("?")[0]
                    secs = runner(f'require "json"; pv = PageView.where(request_id: {json.dumps(pv_id)}).first; puts JSON.generate(pv && [pv.interaction_seconds, pv.updated_at > pv.created_at])')
                    rows["interaction PUT"] = ("rails" if (not rust_served(h2)) else "rust", st2,
                                               {"body": b2, "row": secs, "next_url": h2.get("X-Canvas-Page-View-Update-Url") is not None})
                else:
                    rows["interaction PUT"] = (served, None, "no page_view_update_url in page")
    st, h, body = req(base, "POST", f"/api/v1/courses/{s['c']}/discussion_topics/{s['d']}/entries", None,
                      b"message=hello", {"Authorization": f"Bearer {s['token']}", "Content-Type": "application/x-www-form-urlencoded", "User-Agent": "pv-diff"})
    got = newest(s["u"], seen)
    if got:
        got.pop("request_id")
        got["url"] = re.sub(r"\d+", "N", got["url"].split("3000", 1)[-1])
    rows["entry POST token (participate)"] = ("rails" if (not rust_served(h)) else "rust", st, got)
    runner('Setting.set("enable_page_views", "false"); puts 1')
    out[name] = rows

diffs = 0
for k in out["rails"]:
    a, b = out["rails"][k], out["rust"].get(k, (None, None, None))
    if a[1:] == b[1:]:
        print(f"OK   {k} ({b[0]})")
        continue
    diffs += 1
    if isinstance(a[2], dict) and isinstance(b[2], dict):
        d = {c: (a[2].get(c), b[2].get(c)) for c in set(a[2]) | set(b[2]) if a[2].get(c) != b[2].get(c)}
    else:
        d = (a[2], b[2])
    print(f"DIFF {k} ({b[0]}) status {a[1]}/{b[1]}: {d}")
print(f"\n{len(out['rails']) - diffs}/{len(out['rails'])} identical")
