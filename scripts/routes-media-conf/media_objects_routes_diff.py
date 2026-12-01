#!/usr/bin/env python3
"""Gate 1 parity for all 20 unregistered MediaObjects routes.
Covers authorized, refused, and logged-out requests for every route family.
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
    for k in ("u_att", "c_att", "g_att", "course", "group", "teacher", "student", "outsider"):
        text = re.sub(rf"(?<![0-9a-f]){s[f'{k}_{side}']}(?![0-9a-f])", f"<{k}>", text)
    for k in ("u_mid", "c_mid", "g_mid", "new_mid1", "new_mid2", "new_mid3"):
        text = text.replace(s[f"{k}_{side}"], f"<{k}>")
    text = re.sub(r'"(id|attachment_id)":\d+', r'"\1":<id>', text)
    text = re.sub(r'/media_attachments_iframe/\d+', '/media_attachments_iframe/<id>', text)
    text = re.sub(r'"uuid":"[A-Za-z0-9]{40}"', '"uuid":"<uuid>"', text)
    text = re.sub(r'"(current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id)":"[^"]*"', r'"\1":"<user>"', text)
    text = re.sub(r"ID: \d+", "ID: <id>", text)
    text = re.sub(r"(User|Course|Group) (Video|Audio) [ab]", r"\1 \2 X", text)
    text = re.sub(r"RMC MediaObj [ab]", "RMC MediaObj X", text)
    text = re.sub(r"RMCMO-[ab]", "RMCMO-X", text)
    text = re.sub(r"RMC MO (teacher|student|outsider|group) [ab]", r"RMC MO \1 X", text)
    text = re.sub(r"rmcmo[tso][ab]_", "rmcmoX_", text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "<ts>", text)
    return text


def req(base, side, method, path, who, accept="application/json", data=None):
    h = {
        "Host": "127.0.0.1:3000", "Accept": accept, "Accept-Encoding": "identity",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1",
    }
    if who is not None:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_{side}_p"])
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    r = urllib.request.Request(base + path, method=method, headers=h, data=data)
    try:
        x = L.opener.open(r, timeout=60)
        return x.status, {k.lower(): v for k, v in x.headers.items()}, x.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


def build_cases(side):
    cid, gid, tid = s[f"course_{side}"], s[f"group_{side}"], s[f"teacher_{side}"]
    umid, uatt = s[f"u_mid_{side}"], s[f"u_att_{side}"]
    cmid, catt = s[f"c_mid_{side}"], s[f"c_att_{side}"]
    gmid, gatt = s[f"g_mid_{side}"], s[f"g_att_{side}"]
    q = "?exclude[]=sources&exclude[]=tracks"
    create_u1 = urllib.parse.urlencode({"context_code": f"user_{tid}", "id": s[f"new_mid1_{side}"], "type": "video", "title": "New 1"}).encode()
    create_u2 = urllib.parse.urlencode({"context_code": f"user_{tid}", "id": s[f"new_mid2_{side}"], "type": "video", "title": "New 2"}).encode()
    create_u3 = urllib.parse.urlencode({"context_code": f"user_{tid}", "id": s[f"new_mid3_{side}"], "type": "audio", "title": "New 3"}).encode()
    upd = urllib.parse.urlencode({"user_entered_title": "Renamed Title"}).encode()
    return [
        # 1. index (6 routes)
        ("GET /api/v1/media_objects logged out", "GET", f"/api/v1/media_objects{q}", None, "application/json", None),
        ("GET /api/v1/media_objects teacher", "GET", f"/api/v1/media_objects{q}", "teacher", "application/json", None),
        ("GET /api/v1/media_attachments teacher", "GET", f"/api/v1/media_attachments{q}", "teacher", "application/json", None),
        ("GET /api/v1/courses/:id/media_objects outsider refused", "GET", f"/api/v1/courses/{cid}/media_objects{q}", "outsider", "application/json", None),
        ("GET /api/v1/courses/:id/media_objects logged out", "GET", f"/api/v1/courses/{cid}/media_objects{q}", None, "application/json", None),
        ("GET /api/v1/courses/:id/media_objects teacher", "GET", f"/api/v1/courses/{cid}/media_objects{q}", "teacher", "application/json", None),
        ("GET /api/v1/courses/:id/media_attachments teacher", "GET", f"/api/v1/courses/{cid}/media_attachments{q}", "teacher", "application/json", None),
        ("GET /api/v1/groups/:id/media_objects outsider refused", "GET", f"/api/v1/groups/{gid}/media_objects{q}", "outsider", "application/json", None),
        ("GET /api/v1/groups/:id/media_objects teacher", "GET", f"/api/v1/groups/{gid}/media_objects{q}", "teacher", "application/json", None),
        ("GET /api/v1/groups/:id/media_attachments teacher", "GET", f"/api/v1/groups/{gid}/media_attachments{q}", "teacher", "application/json", None),
        # 2. create_media_object (3 routes)
        ("POST /api/v1/media_attachments outsider refused", "POST", "/api/v1/media_attachments", "outsider", "application/json", create_u1),
        ("POST /api/v1/media_attachments logged out", "POST", "/api/v1/media_attachments", None, "application/json", create_u1),
        ("POST /api/v1/media_attachments teacher", "POST", "/api/v1/media_attachments", "teacher", "application/json", create_u1),
        ("POST /media_objects teacher", "POST", "/media_objects", "teacher", "application/json", create_u2),
        ("POST /media_attachments teacher", "POST", "/media_attachments", "teacher", "application/json", create_u3),
        # 3. update_media_object (2 routes)
        ("PUT /api/v1/media_objects/:id outsider refused", "PUT", f"/api/v1/media_objects/{umid}", "outsider", "application/json", upd),
        ("PUT /api/v1/media_objects/:id logged out", "PUT", f"/api/v1/media_objects/{umid}", None, "application/json", upd),
        ("PUT /api/v1/media_objects/:id teacher", "PUT", f"/api/v1/media_objects/{umid}", "teacher", "application/json", upd),
        ("PUT /api/v1/media_attachments/:id student refused", "PUT", f"/api/v1/media_attachments/{catt}", "student", "application/json", upd),
        ("PUT /api/v1/media_attachments/:id logged out", "PUT", f"/api/v1/media_attachments/{catt}", None, "application/json", upd),
        ("PUT /api/v1/media_attachments/:id teacher", "PUT", f"/api/v1/media_attachments/{catt}", "teacher", "application/json", upd),
        # 4. redirect (2 routes)
        ("GET /media_objects/:id/redirect logged out", "GET", f"/media_objects/{umid}/redirect", None, "text/plain", None),
        ("GET /media_objects/:id/redirect teacher", "GET", f"/media_objects/{umid}/redirect", "teacher", "text/plain", None),
        ("GET /media_attachments/:id/redirect outsider refused", "GET", f"/media_attachments/{catt}/redirect", "outsider", BROWSER, None),
        ("GET /media_attachments/:id/redirect teacher", "GET", f"/media_attachments/{catt}/redirect", "teacher", "text/plain", None),
        # 5. thumbnail (2 routes)
        ("GET /media_objects/:id/thumbnail logged out", "GET", f"/media_objects/{umid}/thumbnail", None, "text/plain", None),
        ("GET /media_objects/:id/thumbnail teacher", "GET", f"/media_objects/{umid}/thumbnail", "teacher", "text/plain", None),
        ("GET /media_attachments/:id/thumbnail missing refused", "GET", "/media_attachments/999999999/thumbnail", "outsider", "application/json", None),
        ("GET /media_attachments/:id/thumbnail teacher", "GET", f"/media_attachments/{catt}/thumbnail", "teacher", "text/plain", None),
        # 6. media_object_inline (1 route)
        ("GET /media_objects/:id teacher (no query -> 401)", "GET", f"/media_objects/{umid}", "teacher", BROWSER, None),
        ("GET /media_objects/:id?media_object_id teacher (200)", "GET", f"/media_objects/{umid}?media_object_id={umid}", "teacher", BROWSER, None),
        ("GET /media_objects/:id outsider refused", "GET", f"/media_objects/{cmid}?attachment_id={catt}", "outsider", BROWSER, None),
        ("GET /media_objects/:id logged out", "GET", f"/media_objects/{umid}", None, BROWSER, None),
        # 7. immersive_view (1 route)
        ("GET /media_attachments/:id/immersive_view outsider refused", "GET", f"/media_attachments/{catt}/immersive_view", "outsider", BROWSER, None),
        ("GET /media_attachments/:id/immersive_view logged out", "GET", f"/media_attachments/{catt}/immersive_view", None, BROWSER, None),
        ("GET /media_attachments/:id/immersive_view teacher (flag off 404)", "GET", f"/media_attachments/{catt}/immersive_view", "teacher", BROWSER, None),
        # 8. show & iframe_media_player (3 routes)
        ("GET /media_objects/:id/info teacher", "GET", f"/media_objects/{umid}/info", "teacher", BROWSER, None),
        ("GET /media_objects/:id/info logged out", "GET", f"/media_objects/{umid}/info", None, "application/json", None),
        ("GET /media_objects_iframe/:id teacher", "GET", f"/media_objects_iframe/{umid}", "teacher", BROWSER, None),
        ("GET /media_objects_iframe/:id logged out", "GET", f"/media_objects_iframe/{umid}", None, "application/json", None),
        ("GET /media_objects_iframe teacher (missing id -> 401)", "GET", "/media_objects_iframe", "teacher", BROWSER, None),
        ("GET /media_objects_iframe logged out", "GET", "/media_objects_iframe", None, BROWSER, None),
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
    if "json" in ct_a or "plain" in ct_a:
        ba, bb = norm(ra[2], "a"), norm(rb[2], "b")
        if ba != bb:
            probs.append(f"body rails={ba[:250]!r} rust={bb[:250]!r}")
    elif "html" in ct_a and ra[0] in (200, 401, 404, 500):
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

# Verify DB rows for updated & created media_objects
da = psql(f"select user_entered_title, media_type from media_objects where media_id in ('{s['u_mid_a']}', '{s['new_mid1_a']}', '{s['new_mid2_a']}', '{s['new_mid3_a']}') order by title")
db = psql(f"select user_entered_title, media_type from media_objects where media_id in ('{s['u_mid_b']}', '{s['new_mid1_b']}', '{s['new_mid2_b']}', '{s['new_mid3_b']}') order by title")
if da == db:
    print("PASS db media_objects rows identical")
else:
    print(f"FAIL db media_objects:\n  rails={da!r}\n  rust ={db!r}")
    ok -= 1

print(f"\nResult: {ok}/{len(cases_a)} identical")
sys.exit(0 if ok == len(cases_a) else 1)
