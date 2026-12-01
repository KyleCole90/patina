#!/usr/bin/env python3
"""Gate 1 for RequestContext on Rust-served responses: X-Request-Context-Id,
X-Session-Id, the log_session_id cookie and X-Canvas-Meta, sent to Rails
and to Rust on the same DB. Compared: which headers and cookie are there,
that X-Session-Id equals log_session_id, the meta header's keys in order,
and the values that aren't timings, memory or per-run ids (o, n, t, p, rlr
rounded). With page views on, the page view's request_id and session_id
must be the response's X-Request-Context-Id and X-Session-Id.
Usage: request_context_diff.py [slot]"""
import json, re, sys
sys.argv = sys.argv[:1] + [sys.argv[1] if len(sys.argv) > 1 else "12"]
src = open(__file__.rsplit("/", 1)[0] + "/http_diff.py").read().split("results = {}")[0].replace('__file__.rsplit("/", 1)[0]', repr(__file__.rsplit("/", 1)[0]))
exec(src)

SETUP = r'''require "json"; Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default
u = User.create!(name: "RC"); u.register!
p = u.pseudonyms.create!(unique_id: "rc_#{SecureRandom.hex(4)}@e.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
t = u.access_tokens.create!(purpose: "rc")
c = Account.default.courses.create!(name: "RC", workflow_state: "available", is_public: true); c.enroll_student(u, enrollment_state: "active")
puts JSON.generate({uid: p.unique_id, u: u.id, token: t.full_token, c: c.id})'''
UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36"


def shape(h):
    meta = h.get("X-Canvas-Meta") or ""
    pairs = [p.split("=", 1) for p in meta.split(";") if p]
    keep = {"o", "n", "t", "p", "x"}
    vals = [(k, v if k in keep else (str(round(float(v))) if k == "rlr" else "*")) for k, v in pairs]
    cookies = h.get_all("Set-Cookie") or []
    log = next((c for c in cookies if c.startswith("log_session_id=")), None)
    sid = h.get("X-Session-Id")
    rid = h.get("X-Request-Context-Id")
    return {
        "request_id": bool(rid and re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", rid)),
        "session_id": bool(sid and re.fullmatch(r"[0-9a-f]{32}", sid)),
        "log_session_id": log and re.sub(r"=[0-9a-f]{32}", "=SID", log),
        "log_matches": bool(log and sid and log.startswith(f"log_session_id={sid};")),
        "meta": vals,
    }, rid, sid


def cases(s):
    c, html, api = s["c"], {"Accept": "text/html", "User-Agent": UA}, {"Accept": "application/json", "User-Agent": UA}
    tok = dict(api, Authorization=f"Bearer {s['token']}")
    return [
        ("anon api 401", "/api/v1/users/self", None, api),
        ("anon public course", f"/courses/{c}", None, html),
        ("cookie course", f"/courses/{c}", "ck", html),
        ("cookie api", f"/api/v1/courses/{c}", "ck", api),
        ("cookie api xhr", f"/api/v1/courses/{c}", "ck", dict(api, **{"X-Requested-With": "XMLHttpRequest"})),
        ("token api", f"/api/v1/courses/{c}", None, tok),
        ("token api 404", "/api/v1/courses/999999999", None, tok),
        ("cookie profile", "/profile/settings", "ck", html),
    ]


out = {}
for name, base in SERVERS.items():
    s = runner(SETUP)
    ck = login(SERVERS["rails"], s["uid"])
    rows = {}
    for pv in ["false", "db"]:
        runner(f'Setting.set("enable_page_views", "{pv}"); puts 1')
        for label, path, auth, hd in cases(s):
            st, h, b = req(base, "GET", path, ck if auth else None, headers=hd)
            got, rid, sid = shape(h)
            if pv == "db" and rid:
                row = runner(f'''require "json"; pv = PageView.where(request_id: {json.dumps(rid)}).first
puts JSON.generate(pv && {{sid: pv.session_id == {json.dumps(sid)}}})''')
                got["page_view"] = row
            got["served"] = "rust" if rust_served(h) else "rails"
            rows[f"pv={pv} {label}"] = (st, got)
    runner('Setting.set("enable_page_views", "false"); puts 1')
    out[name] = rows

diffs = 0
for k in out["rails"]:
    a, b = out["rails"][k], out["rust"][k]
    sa, sb = a[1].pop("served"), b[1].pop("served")
    if a == b:
        print(f"OK   {k} ({sb})")
        continue
    diffs += 1
    d = {c: (a[1].get(c), b[1].get(c)) for c in set(a[1]) | set(b[1]) if a[1].get(c) != b[1].get(c)}
    print(f"DIFF {k} ({sb}) status {a[0]}/{b[0]}: {d}")
print(f"\n{len(out['rails']) - diffs}/{len(out['rails'])} identical")
