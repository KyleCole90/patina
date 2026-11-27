#!/usr/bin/env python3
"""Parity for assignments#show/#edit MASTER_COURSE_DATA and date_details in blueprint courses.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON"""
import json, re, sys, urllib.error, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)

def fetch(base, path, who, accept):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, r.headers.get("Location"), r.headers.get("x-canvas-served-by"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.headers.get("x-canvas-served-by"), e.read().decode("utf-8", "replace")

VOLATILE = ("AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "current_user_roles")
def extract_env(html):
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    if not m:
        return None
    d = json.loads(m.group(1))
    for k in VOLATILE:
        d.pop(k, None)
    if isinstance(d.get("ASSIGNMENT"), dict):
        d["ASSIGNMENT"].pop("secure_params", None)
    d.pop("ASSIGNMENT_SECURE_PARAMS", None)
    return d

cases = []
for c, keys in (("master", ["m_lock", "m_free", "m_dates", "m_untagged"]),
                ("child", ["c_lock", "c_free", "c_dates", "c_own", "c_orphan"]),
                ("plain", ["p_own"])):
    for k in keys:
        cid, aid = fx[c], fx[k]
        cases += [(f"{k} show teacher", "teacher", f"/courses/{cid}/assignments/{aid}", "html"),
                  (f"{k} edit teacher", "teacher", f"/courses/{cid}/assignments/{aid}/edit", "html"),
                  (f"{k} date_details teacher", "teacher", f"/api/v1/courses/{cid}/assignments/{aid}/date_details", "json")]
cases += [("cr_trigger edit teacher", "teacher", f"/courses/{fx['cr_child']}/assignments/{fx['cr_trigger']}/edit", "html"),
          ("cr_trigger show teacher", "teacher", f"/courses/{fx['cr_child']}/assignments/{fx['cr_trigger']}", "html")]
cases += [("c_lock show student", "student", f"/courses/{fx['child']}/assignments/{fx['c_lock']}", "html"),
          ("c_lock edit student refused", "student", f"/courses/{fx['child']}/assignments/{fx['c_lock']}/edit", "html"),
          ("c_lock date_details student refused", "student", f"/api/v1/courses/{fx['child']}/assignments/{fx['c_lock']}/date_details", "json"),
          ("m_lock show outsider refused", "outsider", f"/courses/{fx['master']}/assignments/{fx['m_lock']}", "html"),
          ("m_lock edit outsider refused", "outsider", f"/courses/{fx['master']}/assignments/{fx['m_lock']}/edit", "html")]

ok = 0
for name, who, path, kind in cases:
    accept = "text/html" if kind == "html" else "application/json"
    sx, lx, _, bx = fetch(rails, path, who, accept)
    sy, ly, served, by = fetch(rust, path, who, accept)
    diffs = []
    if sx != sy: diffs.append(f"status {sx}/{sy}")
    if lx != ly: diffs.append(f"loc {lx}/{ly}")
    if not diffs and sx == 200:
        if kind == "html":
            ex, ey = extract_env(bx), extract_env(by)
            for k in sorted(set(ex or {}) | set(ey or {})):
                if (ex or {}).get(k) != (ey or {}).get(k):
                    diffs.append(f"ENV[{k}] rails={str((ex or {}).get(k))[:300]} rust={str((ey or {}).get(k))[:300]}")
        elif json.loads(bx) != json.loads(by):
            diffs.append(f"body rails={bx[:400]} rust={by[:400]}")
    if not diffs:
        ok += 1
        print(f"ok   {name} ({sx})")
    else:
        print(f"DIFF {name}:")
        for d in diffs[:8]: print(f"  {d}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
