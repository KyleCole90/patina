#!/usr/bin/env python3
"""Gate 1 for the wave 12 groups-collab tail: API error formats, group update members,
bookmarked conferences#for_user, unauthorized/tab-disabled/concluded HTML pages."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup, slot = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
s = json.load(open(setup))
HDRS = ["content-type", "cache-control", "pragma", "location", "link"]
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
OPENER = urllib.request.build_opener(NoRedirect())

def send(base, method, path, who, form=None, html=False):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    h["Accept"] = "text/html,application/xhtml+xml" if html else "application/json"
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    data = None
    if form is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(form, doseq=True).encode()
    r = urllib.request.Request(base + path, method=method, headers=h, data=data)
    try:
        x = OPENER.open(r, timeout=60)
    except urllib.error.HTTPError as e:
        x = e
    return x.status if hasattr(x, "status") else x.code, {k.lower(): v for k, v in x.headers.items()}, x.read().decode("utf-8", "replace")

def psql(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{slot}",
                           "-AtF", "\t", "-c", sql], capture_output=True, text=True, check=True).stdout

def norm(t):
    t = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', 'TS', t)
    t = t.replace("_rails", "_SIDE").replace("_rust", "_SIDE").replace(" rails", " SIDE").replace(" rust", " SIDE")
    t = re.sub(r'(authenticity_token|csrf)[^&"]*', r'\1', t)
    return t

def html_view(body):
    m = ENV_RE.search(body)
    env = json.loads(m.group(1)) if m else None
    for k in ("csrf_token", "SETTINGS", "current_user_roles"):
        pass
    title = re.search(r"<title>(.*?)</title>", body, re.S)
    content = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*</div>', body, re.S)
    main = re.search(r'id="unauthorized_message".*?</div>', body, re.S)
    left = 'id="left-side"' in body and 'id="section-tabs"' in body
    import html as _h
    crumbs = [_h.unescape(c) for c in re.findall(r'<li[^>]*>\s*<a href="([^"]*)"[^>]*><span class="ellipsible">', body)]
    seg = body[body.find('id="content"'):]
    # stop before the layout's trailer (`StudentTray__Container`, iframes, ENV merge script)
    cut = seg.find("StudentTray__Container")
    seg = seg[:cut] if cut > 0 else seg
    right = body[body.find('id="right-side"'):] if 'id="right-side"' in body else ""
    right = right[: right.find("</aside>")] if "</aside>" in right else right
    import html as _h
    # entity-decoded: the shared layout writes `/` as `&#x2f;` in attributes
    squash = lambda t: norm(_h.unescape(re.sub(r">\s+<", "><", re.sub(r"\s+", " ", t)).strip()))
    return {"content": squash(seg), "right": squash(right), "title": title.group(1).strip() if title else None, "unauth": norm(main.group(0)) if main else None,
            "left_tabs": left, "crumbs": [norm(c) for c in crumbs],
            "env_keys": sorted(env.keys()) if env else None,
            "env_ctx": (env or {}).get("context_asset_string"),
            "body_class": re.search(r'<body class="([^"]*)"', body).group(1) if '<body class="' in body else None}

def view(status, h, body, html):
    hh = {k: (norm(h[k]) if k in h else None) for k in HDRS}
    if html:
        hh["sets_session"] = "set-cookie" in h
    if html and "text/html" in (h.get("content-type") or "") and body.strip():
        return status, hh, html_view(body)
    return status, hh, norm(body)

def show_diff(a, b):
    for i, name in ((1, "hdr"), (2, "body")):
        x, y = a[i], b[i]
        if isinstance(x, dict) and isinstance(y, dict):
            for k in sorted(set(x) | set(y)):
                if x.get(k) != y.get(k):
                    vx, vy = json.dumps(x.get(k)), json.dumps(y.get(k))
                    j = next((j for j in range(min(len(vx), len(vy))) if vx[j] != vy[j]), min(len(vx), len(vy)))
                    print(f"  {name}.{k}: rails ...{vx[max(0, j - 200):j + 300]}")
                    print(f"  {' ' * len(name)} {' ' * len(k)}  rust  ...{vy[max(0, j - 200):j + 300]}")
        elif x != y or type(x) != type(y):
            print(f"  {name}: rails {str(x)[:600]}\n        rust  {str(y)[:600]}")

g = lambda k: s[k]
CASES = [
    # API
    ("PUT", f"/api/v1/groups/{g('comm')}", "mod", {"is_public": "false"}, False),
    ("POST", f"/api/v1/group_categories/sis_group_category_id:gcsis_{g('tag')}/groups", "admin", {"sis_group_id": f"gsis_{g('tag')}"}, False),
    ("POST", f"/api/v1/accounts/{g('root')}/group_categories", "admin", {"name": "acct ss", "enable_self_signup": "1", "create_group_count": "3"}, False),
    ("PUT", f"/api/v1/group_categories/{g('het')}", "teacher", {"self_signup": "restricted"}, False),
    ("POST", f"/api/v1/courses/{g('course')}/group_categories/bulk_manage_differentiation_tag", "teacher",
     {"group_category[id]": str(g("tags")), "operations[create][][name]": ["new tag"]}, False),
    ("GET", f"/api/v1/groups/{g('comm')}/users", "member", None, False),
    ("GET", f"/api/v1/groups/{g('comm')}/users.json", "admin", None, False),
    ("GET", "/api/v1/conferences.json?per_page=2", "s1", None, False),
    ("GET", f"/api/v1/groups/{g('comm')}.json?include[]=tabs", "member", None, False),
    ("GET", f"/api/v1/groups/{g('upc_group')}?include[]=tabs&include[]=users", "s1", None, False),
    # HTML
    ("GET", f"/groups/{g('other_group')}", "s1", None, True),
    ("GET", f"/groups/{g('other_group')}/users", "s1", None, True),
    ("GET", f"/groups/{g('other_group')}/conferences", "s1", None, True),
    ("GET", f"/groups/{g('other_group')}/collaborations", "s1", None, True),
    ("GET", f"/courses/{g('course')}/groups", "member", None, True),
    ("GET", f"/courses/{g('lti_course')}/lti_collaborations", "s1", None, True),
    ("GET", f"/groups/{g('concluded_group')}", "s1", None, True),
    ("GET", f"/groups/{g('concluded_group')}", "teacher", None, True),
    ("GET", f"/groups/{g('upc_group')}", "s1", None, True),
    ("GET", "/groups", "s1", None, True),
    ("GET", "/groups", "teacher", None, True),
]
ok = 0
first_page = {}
for method, path, who, form, html in CASES:
    out = {}
    for side, base in (("rails", rails), ("rust", rust)):
        st, h, b = send(base, method, path, who, form, html)
        out[side] = view(st, h, b, html)
        if path.startswith("/api/v1/conferences"):
            first_page[side] = h.get("link", "")
    same = out["rails"] == out["rust"]
    ok += same
    print(("SAME " if same else "DIFF ") + f"{method} {path} as {who} -> {out['rails'][0]}/{out['rust'][0]}")
    if not same:
        show_diff(out["rails"], out["rust"])
        if out["rails"][1] == out["rust"][1] and out["rails"][2] == out["rust"][2]:
            print("  (status or tuple shape)", out["rails"][0], out["rust"][0], type(out["rails"][2]), type(out["rust"][2]))
# follow the bookmarked next page from the Rails Link header on both servers
nxt = re.search(r'<[^>]*?(/api/v1/conferences[^>]*)>; rel="next"', first_page.get("rails", ""))
n_cases = len(CASES)
if nxt:
    n_cases += 1
    path = nxt.group(1).replace("http://www.example.com", "")
    a, b = (view(*send(base, "GET", path, "s1"), False) for base in (rails, rust))
    ok += a == b
    print(("SAME " if a == b else "DIFF ") + f"GET {path} (next page) -> {a[0]}/{b[0]}")
    if a != b:
        print("  rails:", a); print("  rust: ", b)
# writes, twin fixtures: members update and sis_group_category_id
W = [("PUT", "/api/v1/groups/{mg}", "teacher", lambda: {"members[]": [str(s["s1_id"]), str(s["s2_id"])]}),
     ("PUT", "/api/v1/group_categories/{sisupd}", "admin", lambda: {"name": "renamed {side} " + s["tag"], "sis_group_category_id": "SISX_{side}_" + s["tag"]})]
for method, tmpl, who, mk in W:
    out = {}
    for side, base in (("rails", rails), ("rust", rust)):
        path = tmpl.format(mg=s[f"mg_{side}"], sisupd=s[f"sisupd_{side}"])
        form = {k: (v.replace("{side}", side) if isinstance(v, str) else v) for k, v in mk().items()}
        st, h, b = send(base, method, path, who, form)
        b = re.sub(r'"id":\d+', '"id":ID', b).replace(f"SISX_{side}", "SISX").replace(f"Members {side}", "Members SIDE").replace(f"renamed {side}", "renamed SIDE")
        b = re.sub(r'"(group_category_id|leader_id)":\d+', r'"\1":ID', b)
        out[side] = view(st, h, b, False)
    n_cases += 1
    same = out["rails"] == out["rust"]
    ok += same
    print(("SAME " if same else "DIFF ") + f"{method} {tmpl} as {who} -> {out['rails'][0]}/{out['rust'][0]}")
    if not same:
        for side in ("rails", "rust"):
            print(f"  {side}: {out[side][2][:1500]}")
def state(side):
    m = psql(f"select u.name, gm.workflow_state from group_memberships gm join users u on u.id=gm.user_id where gm.group_id={s['mg_' + side]} order by u.name")
    c = psql(f"select name, sis_source_id from group_categories where id={s['sisupd_' + side]}").replace(f"SISX_{side}", "SISX").replace(f" {side}", " SIDE")
    return m + c
sr, su = state("rails"), state("rust")
print("DB state", "SAME" if sr == su else "DIFF")
print(sr if sr == su else "rails:\n" + sr + "\nrust:\n" + su)
print(f"{ok}/{n_cases} identical")
sys.exit(0 if ok == n_cases and sr == su else 1)
