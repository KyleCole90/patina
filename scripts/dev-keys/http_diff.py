#!/usr/bin/env python3
"""Sends the dev-keys requests the check suite sends (and their edge cases)
to the Rails and Rust test servers and reports every difference in status,
the headers the API layer owns, and body.

Reads run on one DB state against both servers. Writes run as one sequence
per server, each on a fresh copy of the same state (http_setup.rb), and
compare the responses and the resulting developer_keys and
developer_key_account_bindings rows, with ids, api keys and times
normalized. Usage: http_diff.py RAILS_URL RUST_URL   (rust/scripts/dev-keys/http_diff.sh)"""
import json, re, subprocess, sys, urllib.request, urllib.error, urllib.parse

rails, rust = sys.argv[1], sys.argv[2]
SLOT = "6"
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]


def setup():
    out = subprocess.run(
        ["docker", "exec", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}",
         "canvas-lms-web-1", "bash", "-c", "cd /usr/src/app && bin/rails runner rust/scripts/dev-keys/http_setup.rb"],
        capture_output=True, text=True, check=True).stdout
    return json.loads(out.strip().splitlines()[-1])


def psql(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}",
                           "-AtF", "\t", "-c", sql], capture_output=True, text=True, check=True).stdout


def send(base, s, method, path, who=None, session=None, form=None, body=None, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who:
        h["Authorization"] = "Bearer " + s[who]
    if session:
        h["X-Canvas-Test-Pseudonym"] = str(s[session + "_pseudonym"])
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    h.update(extra or {})
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def compare(label, a, b, norm=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            va, vb = a[1].get(h), b[1].get(h)
            if norm:
                va, vb = norm[0](va or ""), norm[1](vb or "")
            if va != vb:
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
    ta, tb = a[2].decode(errors="replace"), b[2].decode(errors="replace")
    if norm:
        ta, tb = norm[0](ta), norm[1](tb)
    try:
        ja, jb = json.loads(ta or "null"), json.loads(tb or "null")
    except ValueError:
        ja, jb = ta, tb
    if ja != jb:
        at = next((i for i, (x, y) in enumerate(zip(ta, tb)) if x != y), min(len(ta), len(tb)))
        problems.append(f"body differs at {at}: rails {ta[max(0, at - 150):at + 250]!r}\n      rust  {tb[max(0, at - 150):at + 250]!r}")
    elif ta != tb:
        problems.append("body bytes differ (key order or escaping)")
    if problems:
        print(f"{label}\n  " + "\n  ".join(problems))
    return not problems


def reads(s):
    sa, root, sub, other = s["site_admin"], s["root"], s["sub"], s["other"]
    cases = []
    for who in ["siteadmin", "admin", "subadmin", "otheradmin", "nokeys", "plain", None]:
        for acct in ["self", "site_admin", "default", root, sub, other, sa, 999999]:
            cases.append((who, f"/api/v1/accounts/{acct}/developer_keys"))
            cases.append((who, f"/api/v1/accounts/{acct}/scopes?group_by=resource_name"))
        cases.append((who, f"/api/v1/accounts/{root}/developer_keys?inherited=true"))
        cases.append((who, f"/api/v1/accounts/{root}/developer_keys/lookup_utids?redirect_uris%5B%5D=http%3A%2F%2Fexample.com&sources%5B%5D=partner_provided"))
    for who in ["siteadmin", "admin"]:
        for acct in [root, sa, "self"]:
            for q in ["", "?inherited=true", "?per_page=5&page=2", "?per_page=3&page=9", f"?id={s['rk1']}", "?id=abc",
                      "?inherited=1&page=2&per_page=3", "?inherited=true&page=2&per_page=10?inherited=true", "?page=0",
                      "?per_page=100", "?inherited="]:
                cases.append((who, f"/api/v1/accounts/{acct}/developer_keys{q}"))
            cases.append((who, f"/api/v1/accounts/{acct}/developer_keys.json"))
            cases.append((who, f"/api/v1/accounts/{acct}/scopes"))
            for q in ["", "?redirect_uris=", "?redirect_uris=http://a", "?redirect_uris%5B%5D=&sources%5B%5D=manual"]:
                cases.append((who, f"/api/v1/accounts/{acct}/developer_keys/lookup_utids{q}"))
    same = diffs = 0
    for who, path in cases:
        for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
            a, b = send(rails, s, "GET", path, who, extra=extra), send(rust, s, "GET", path, who, extra=extra)
            ok = compare(f"GET {who} {path} {extra or ''}", a, b)
            if ok and "etag" in b[1]:
                c = send(rust, s, "GET", path, who, extra={**(extra or {}), "If-None-Match": b[1]["etag"]})
                if c[0] != 304:
                    print(f"GET {who} {path}: rust If-None-Match gave {c[0]}")
                    ok = False
            same += ok
            diffs += not ok
    # the session path the UI takes
    for who in ["siteadmin", "admin"]:
        for path in [f"/api/v1/accounts/{root}/developer_keys", f"/api/v1/accounts/{root}/developer_keys?inherited=true",
                     f"/api/v1/accounts/{root}/scopes?group_by=resource_name"]:
            a, b = send(rails, s, "GET", path, session=who), send(rust, s, "GET", path, session=who)
            ok = compare(f"GET session {who} {path}", a, b)
            same += ok
            diffs += not ok
    return same, diffs


def writes(base, s):
    """One write sequence; returns each response and the final rows."""
    sa, root, sub, other = s["site_admin"], s["root"], s["sub"], s["other"]
    g = lambda k: str(s[k])  # shard 0: global id == local id
    out = []
    start = psql("SELECT now() AT TIME ZONE 'utc'").strip()
    w = lambda *a, **k: out.append((f"{a[0]} {a[1]} {k.get('who') or k.get('session')}", send(base, s, *a, **k)))
    # create
    w("POST", f"/api/v1/accounts/{sa}/developer_keys.json", who="siteadmin", form={"developer_key[name]": "cool tool", "developer_key[icon_url]": ""})
    w("POST", f"/api/v1/accounts/self/developer_keys", who="admin", form={"developer_key[name]": "form key", "developer_key[redirect_uris]": "http://a.example\nhttp://b/",
                                                                           "developer_key[scopes][]": "url:GET|/api/v1/accounts/:account_id/scopes", "developer_key[visible]": "false"})
    w("POST", f"/api/v1/accounts/{root}/developer_keys", session="admin", body={"developer_key": {
        "name": "Cool Tool", "email": "admin@example.com", "redirect_uris": "http://example.com", "icon_url": "/images/delete.png",
        "require_scopes": True, "scopes": ["url:GET|/api/v1/courses/:course_id/assignment_groups", "url:GET|/api/v1/courses/:course_id/assignment_groups"]}})
    w("POST", f"/api/v1/accounts/{root}/developer_keys", session="admin", body={"developer_key": {"name": "bad", "scopes": ["nope"]}})
    w("POST", f"/api/v1/accounts/{root}/developer_keys", session="admin", body={"developer_key": {"name": "bad uri", "redirect_uris": ["example.com"]}})
    w("POST", f"/api/v1/accounts/{root}/developer_keys", session="admin", body={"developer_key": {}})
    w("POST", f"/api/v1/accounts/{root}/developer_keys", who="plain", form={"developer_key[name]": "x"})
    w("POST", f"/api/v1/accounts/{sa}/developer_keys.json", form={"developer_key[name]": "x"})
    w("POST", f"/api/v1/accounts/{sub}/developer_keys", who="admin", form={"developer_key[name]": "sub"})
    w("POST", f"/api/v1/accounts/{other}/developer_keys", who="siteadmin", form={"developer_key[name]": "other"})
    w("POST", f"/api/v1/accounts/{root}/developer_keys", session="admin", body={"developer_key": {"name": "csrf"}}, extra={"X-Canvas-Test-Forgery": "1"})
    # update
    w("PUT", f"/api/v1/developer_keys/{g('rk1')}.json", who="admin", form={"developer_key[name]": "cool tool"})
    st, _, key = send(base, s, "GET", f"/api/v1/accounts/{root}/developer_keys?id={g('rk1')}", session="admin")
    edited = {**json.loads(key)[0], "name": "Cooler Tool", "email": "admins@example.com", "redirect_uris": "http://b/",
              "icon_url": "/images/add.png", "scopes": ["url:GET|/api/v1/courses/:course_id/assignment_groups", "bogus"], "require_scopes": True}
    w("PUT", f"/api/v1/developer_keys/{g('rk1')}", session="admin", body={"developer_key": edited})
    w("PUT", f"/api/v1/developer_keys/{g('rk1')}", session="admin", body={"developer_key": edited})
    w("PUT", f"/api/v1/developer_keys/{g('rk5')}", session="admin", body={"developer_key": {"event": "deactivate"}})
    w("PUT", f"/api/v1/developer_keys/{g('rk3')}", session="admin", body={"developer_key": {"event": "activate"}})
    w("PUT", f"/api/v1/developer_keys/{g('rk3')}", session="admin", body={"developer_key": {"event": "activate"}})
    w("PUT", f"/api/v1/developer_keys/{g('sa1')}", session="siteadmin", body={"developer_key": {"visible": True}})
    w("PUT", f"/api/v1/developer_keys/{g('sa1')}", session="admin", body={"developer_key": {"visible": False}})
    w("PUT", f"/api/v1/developer_keys/{g('sa2')}", who="siteadmin", form={"developer_key[notes]": "", "developer_key[redirect_uri]": " "})
    w("PUT", f"/api/v1/developer_keys/{g('rk4')}", who="admin", form={"developer_key[name]": "gone"})
    w("PUT", f"/api/v1/developer_keys/999999", who="admin", form={"developer_key[name]": "gone"})
    w("PUT", f"/api/v1/developer_keys/{g('rk2')}.json", form={"developer_key[name]": "x"})
    w("PUT", f"/api/v1/developer_keys/{g('rk2')}", who="admin", form={"developer_key[require_scopes]": ""})
    # bindings
    b = lambda acct, key: f"/api/v1/accounts/{acct}/developer_keys/{key}/developer_key_account_bindings"
    on = lambda st: {"developer_key_account_binding": {"workflow_state": st}}
    w("POST", b(root, g("rk1")), session="admin", body=on("on"))
    w("POST", b(root, g("rk1")), session="admin", body=on("on"))
    w("POST", b(sa, g("sa1")), session="siteadmin", body=on("on"))
    w("POST", b("site_admin", g("sa3")), session="siteadmin", body=on("allow"))
    w("POST", b(root, g("sa3")), session="admin", body=on("off"))
    w("POST", b(root, g("sa3")), who="admin", form={"developer_key_account_binding[workflow_state]": "on"})
    w("POST", b(root, g("sa5")), session="admin", body=on("on"))
    w("POST", b(root, g("ok1")), session="admin", body=on("on"))
    w("POST", b(sub, g("rk1")), session="subadmin", body=on("on"))
    w("POST", b(root, g("rk1")), session="plain", body=on("on"))
    w("POST", b(root, g("rk1")), body=on("on"))
    w("POST", b(root, g("rk1")), session="admin", body=on("bogus"))
    w("POST", b(root, "999999"), session="admin", body=on("on"))
    w("POST", b(sa, g("default_key")), session="siteadmin", body=on("on"))
    # destroy
    w("DELETE", f"/api/v1/developer_keys/{g('rk5')}.json", who="admin")
    w("DELETE", f"/api/v1/developer_keys/{g('sa2')}", session="siteadmin")
    w("DELETE", f"/api/v1/developer_keys/{g('rk5')}", who="admin")
    w("DELETE", f"/api/v1/developer_keys/{g('rk2')}", who="plain")
    w("DELETE", f"/api/v1/developer_keys/{g('default_key')}", who="siteadmin")
    # last: deactivating the default key turns off every token it issued
    w("PUT", f"/api/v1/developer_keys/{g('default_key')}", who="siteadmin", form={"developer_key[event]": "deactivate"})
    rows = psql(f"""SELECT 'key', 'k' || k.id, 'a' || k.account_id, 'a' || k.root_account_id, k.name, k.email, k.icon_url, k.notes, k.redirect_uri,
                     k.redirect_uris, k.scopes, k.visible, k.auto_expire_tokens, k.require_scopes, k.workflow_state,
                     length(k.api_key), k.updated_at > '{start}'
                   FROM developer_keys k ORDER BY k.id;
                   SELECT 'binding', 'a' || b.account_id, 'k' || b.developer_key_id, b.workflow_state, 'a' || b.root_account_id,
                     b.updated_at > '{start}', b.created_at > '{start}'
                   FROM developer_key_account_bindings b ORDER BY b.developer_key_id, b.account_id""")
    return out, rows


TAGS = {"account_id": "a", "developer_key_id": "k", "root_account_id": "a", "user_id": "u"}


def normalizer(s):
    """Rewrites one run's text so the other run's can match it: tokens, api
    keys and times masked, and each id replaced by its kind (account, key,
    binding) and the order it first appears in. Both runs make the same
    requests in the same order on the same setup."""
    seen = {}

    def tag(kind, n):
        return seen.setdefault((kind, str(n)), f"<{kind}{sum(1 for k in seen if k[0] == kind)}>")

    def walk(v, kind="k"):
        if isinstance(v, dict):
            own = "b" if "developer_key_id" in v else kind
            return {k: (tag(own if k == "id" else TAGS[k], x) if isinstance(x, (int, str)) and (k == "id" or k in TAGS) and str(x).isdigit()
                        else walk(x)) for k, x in v.items()}
        if isinstance(v, list):
            return [walk(x) for x in v]
        return v

    def norm(text):
        for tok in s.values():
            if isinstance(tok, str):
                text = text.replace(tok, "<token>")
        text = re.sub(r'"api_key":"[^"]*"', '"api_key":"<key>"', text)
        text = re.sub(r'"error_report_id":\d+', '"error_report_id":0', text)
        text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "<t>", text)
        try:
            return json.dumps(walk(json.loads(text)))
        except ValueError:
            # rows: ids carry a kind prefix (k123, a45, b6)
            return re.sub(r"\b([akb])(\d+)\b", lambda m: tag(m.group(1), m.group(2)), text)
    return norm


def main():
    s = setup()
    same, diffs = reads(s)
    print(f"reads: {same} same, {diffs} differ")
    results = {}
    for name, base in [("rails", rails), ("rust", rust)]:
        st = setup()
        results[name] = (st, *writes(base, st))
    (sa_, out_a, rows_a), (sb_, out_b, rows_b) = results["rails"], results["rust"]
    na, nb = normalizer(sa_), normalizer(sb_)
    wsame = wdiff = 0
    for (label, a), (_, b) in zip(out_a, out_b):
        ok = compare(f"{label}", a, b, norm=(na, nb))
        wsame += ok
        wdiff += not ok
    ra, rb = na(rows_a), nb(rows_b)
    if ra != rb:
        wdiff += 1
        import difflib
        print("rows differ:\n" + "\n".join(difflib.unified_diff(ra.splitlines(), rb.splitlines(), "rails", "rust", lineterm="")))
    else:
        wsame += 1
    print(f"writes: {wsame} same, {wdiff} differ ({len(out_a)} requests + final rows)")


main()
