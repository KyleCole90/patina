#!/usr/bin/env python3
"""Gate 1 parity for the 8 unregistered Collaborations routes:
- DELETE /api/v1/{courses,groups}/:id/collaborations/:id
- GET /{courses,groups}/:id/lti_collaborations/*all
- PUT/PATCH /{courses,groups}/:id/collaborations/:id
Includes authorized user, refused user, and logged-out request for each group.
"""
import difflib, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L

rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
L.s.update(s)
BROWSER = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"


def psql(sql):
    return subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-F", "\x1f", "-c", sql],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def norm(text, side):
    for k in ("cc_upd", "cc_del", "gc_upd", "gc_del", "course", "group", "teacher", "student", "outsider"):
        text = re.sub(rf"(?<![0-9a-f]){s[f'{k}_{side}']}(?![0-9a-f])", f"<{k}>", text)
    text = re.sub(r'"(current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id)":"[^"]*"', r'"\1":"<user>"', text)
    text = re.sub(r"ID: \d+", "ID: <id>", text)
    text = re.sub(r"RMCCR-[ab]", "RMCCR-X", text)
    text = re.sub(r"RMC CollabRoutes [ab]", "RMC CollabRoutes X", text)
    text = re.sub(r"RMC CR (teacher|student|outsider|group) [ab]", r"RMC CR \1 X", text)
    text = re.sub(r"CR (Course|Group) (Upd|Del) [ab]", r"CR \1 \2 X", text)
    text = re.sub(r"doc_[cg][ud]_[ab]", "doc_X", text)
    text = re.sub(r"rmccr[tso][ab]_", "rmccrX_", text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "<ts>", text)
    text = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?", "<ts>", text)
    return text


def req(base, side, method, path, who, accept="application/json", data=None, xhr=False):
    h = {
        "Host": "127.0.0.1:3000", "Accept": accept, "Accept-Encoding": "identity",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1",
    }
    if who is not None:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_{side}_p"])
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    if xhr:
        h["X-Requested-With"] = "XMLHttpRequest"
    r = urllib.request.Request(base + path, method=method, headers=h, data=data)
    try:
        x = L.opener.open(r, timeout=60)
        return x.status, {k.lower(): v for k, v in x.headers.items()}, x.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


form = urllib.parse.urlencode({"collaboration[title]": "Updated", "collaboration[description]": "D", "user[]": ""}).encode()

def build_cases(side):
    cid, gid = s[f"course_{side}"], s[f"group_{side}"]
    ccu, ccd = s[f"cc_upd_{side}"], s[f"cc_del_{side}"]
    gcu, gcd = s[f"gc_upd_{side}"], s[f"gc_del_{side}"]
    return [
        # lti_collaborations/*all (course & group)
        ("course lti_collab/*all teacher", "GET", f"/courses/{cid}/lti_collaborations/foo/bar", "teacher", BROWSER, None, False),
        ("course lti_collab/*all outsider refused", "GET", f"/courses/{cid}/lti_collaborations/foo", "outsider", BROWSER, None, False),
        ("course lti_collab/*all logged out", "GET", f"/courses/{cid}/lti_collaborations/foo", None, BROWSER, None, False),
        ("group lti_collab/*all teacher", "GET", f"/groups/{gid}/lti_collaborations/sub/1", "teacher", BROWSER, None, False),
        ("group lti_collab/*all outsider refused", "GET", f"/groups/{gid}/lti_collaborations/sub", "outsider", BROWSER, None, False),
        ("group lti_collab/*all logged out", "GET", f"/groups/{gid}/lti_collaborations/sub", None, BROWSER, None, False),
        # PUT & PATCH collaborations update (course & group)
        ("course PUT collab student refused", "PUT", f"/courses/{cid}/collaborations/{ccu}", "student", BROWSER, form, False),
        ("course PUT collab logged out", "PUT", f"/courses/{cid}/collaborations/{ccu}", None, BROWSER, form, False),
        ("course PUT collab teacher xhr", "PUT", f"/courses/{cid}/collaborations/{ccu}", "teacher", BROWSER, form, True),
        ("course PATCH collab teacher xhr", "PATCH", f"/courses/{cid}/collaborations/{ccu}", "teacher", BROWSER, form, True),
        ("group PUT collab student refused", "PUT", f"/groups/{gid}/collaborations/{gcu}", "student", BROWSER, form, False),
        ("group PUT collab logged out", "PUT", f"/groups/{gid}/collaborations/{gcu}", None, BROWSER, form, False),
        ("group PUT collab teacher xhr", "PUT", f"/groups/{gid}/collaborations/{gcu}", "teacher", BROWSER, form, True),
        ("group PATCH collab teacher xhr", "PATCH", f"/groups/{gid}/collaborations/{gcu}", "teacher", BROWSER, form, True),
        # API v1 DELETE collaborations (course & group)
        ("api course DELETE collab student refused", "DELETE", f"/api/v1/courses/{cid}/collaborations/{ccd}", "student", "application/json", None, False),
        ("api course DELETE collab logged out", "DELETE", f"/api/v1/courses/{cid}/collaborations/{ccd}", None, "application/json", None, False),
        ("api course DELETE collab teacher", "DELETE", f"/api/v1/courses/{cid}/collaborations/{ccd}", "teacher", "application/json", None, False),
        ("api group DELETE collab student refused", "DELETE", f"/api/v1/groups/{gid}/collaborations/{gcd}", "student", "application/json", None, False),
        ("api group DELETE collab logged out", "DELETE", f"/api/v1/groups/{gid}/collaborations/{gcd}", None, "application/json", None, False),
        ("api group DELETE collab teacher", "DELETE", f"/api/v1/groups/{gid}/collaborations/{gcd}", "teacher", "application/json", None, False),
    ]

cases_a, cases_b = build_cases("a"), build_cases("b")
ok = 0
for ca, cb in zip(cases_a, cases_b):
    label = ca[0]
    ra = req(rails, "a", *ca[1:])
    rb = req(rust, "b", *cb[1:])
    probs = []
    if ra[0] != rb[0]:
        probs.append(f"status rails={ra[0]} rust={rb[0]}")
    if norm(ra[1].get("location") or "", "a") != norm(rb[1].get("location") or "", "b"):
        probs.append(f"location rails={ra[1].get('location')!r} rust={rb[1].get('location')!r}")
    ct_a = (ra[1].get("content-type") or "").split(";")[0]
    ct_b = (rb[1].get("content-type") or "").split(";")[0]
    if ct_a != ct_b:
        probs.append(f"content-type rails={ct_a!r} rust={ct_b!r}")
    if "json" in ct_a:
        ba, bb = norm(ra[2], "a"), norm(rb[2], "b")
        if ba != bb:
            probs.append(f"json rails={ba[:200]!r} rust={bb[:200]!r}")
    elif ra[0] == 200 or ra[0] == 401:
        na, nb = norm(ra[2], "a"), norm(rb[2], "b")
        ea, eb = L.env_of(na), L.env_of(nb)
        if ea is not None and eb is not None:
            probs += L.env_diff(ea, eb)
        ta, xa, da = L.parse_page(na)
        tb, xb, db = L.parse_page(nb)
        if (ta, xa) != (tb, xb):
            probs.append(f"title/class rails={(ta, xa)!r} rust={(tb, xb)!r}")
        if da != db:
            probs.append("DOM diff:\n" + "\n".join(list(difflib.unified_diff(da, db, lineterm=""))[:25]))
    if probs:
        print(f"FAIL {label}:")
        for p in probs[:10]:
            print(" ", p)
    else:
        ok += 1
        print(f"PASS {label} -> {rb[0]}")

# Check DB state for deleted collaborations
da = psql(f"select workflow_state, deleted_at is not null from collaborations where id in ({s['cc_del_a']}, {s['gc_del_a']}) order by id")
db = psql(f"select workflow_state, deleted_at is not null from collaborations where id in ({s['cc_del_b']}, {s['gc_del_b']}) order by id")
if da == db:
    print(f"PASS db deleted rows: {db!r}")
else:
    print(f"FAIL db deleted rows:\n  rails={da!r}\n  rust ={db!r}")
    ok -= 1

print(f"\nResult: {ok}/{len(cases_a)} identical")
sys.exit(0 if ok == len(cases_a) else 1)
