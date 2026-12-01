#!/usr/bin/env python3
"""Gate 1 parity for the 21 unregistered Conferences routes (course + group):
create (api_v1), recording_ready (group), join (POST course, GET/POST group),
close (GET course, GET/POST group), settings, recording, delete_recording,
update (PUT/PATCH), destroy (DELETE).
Includes authorized user, refused user, and logged-out request.
"""
import difflib, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L

rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
L.s.update(s)


def psql(sql):
    return subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-F", "\x1f", "-c", sql],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def norm(text, side):
    for k in ("cc_main", "cc_del", "gc_main", "gc_del", "course", "group", "teacher", "student", "outsider"):
        text = re.sub(rf"(?<![0-9a-f]){s[f'{k}_{side}']}(?![0-9a-f])", f"<{k}>", text)
    text = re.sub(r"rmc_[cg](main|del)_[ab]_[0-9a-f]+", r"rmc_\1_X", text)
    text = re.sub(r"(checksum|password|createTime)=[^&]*", r"\1=<rand>", text)
    text = re.sub(r"RMCCF-[ab]", "RMCCF-X", text)
    text = re.sub(r"RMC ConfRoutes [ab]", "RMC ConfRoutes X", text)
    text = re.sub(r"RMC CF (teacher|student|outsider|group) [ab]", r"RMC CF \1 X", text)
    text = re.sub(r"RMC\+CF\+(teacher|student|outsider|group)\+[ab]", r"RMC+CF+\1+X", text)
    text = re.sub(r"CF (Course|Group) (Main|Del) [ab]", r"CF \1 \2 X", text)
    text = re.sub(r"rmccf[tso][ab]_", "rmccfX_", text)
    text = re.sub(r'"(current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id)":"[^"]*"', r'"\1":"<user>"', text)
    text = re.sub(r"ID: \d+", "ID: <id>", text)
    text = re.sub(r'"id":\d+', '"id":<id>', text)
    text = re.sub(r'/conferences/\d+', '/conferences/<id>', text)
    text = re.sub(r'"(user_ids|invitees_ids|attendees_ids)":\[([\d,<>a-z]*)\]', lambda m: f'"{m.group(1)}":{sorted(m.group(2).split(","))}', text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "<ts>", text)
    return text


def req(base, side, method, path, who, accept="application/json", data=None, now=None):
    h = {
        "Host": "127.0.0.1:3000", "Accept": accept, "Accept-Encoding": "identity",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": now or L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1",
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


create_form = urllib.parse.urlencode({
    "web_conference[title]": "API Created Conf",
    "web_conference[conference_type]": "BigBlueButton",
    "web_conference[duration]": "60",
    "web_conference[description]": "api desc",
    "user[all]": "0",
}).encode()
update_form = urllib.parse.urlencode({
    "web_conference[title]": "Updated Title",
    "web_conference[description]": "Updated Desc",
    "web_conference[duration]": "90",
    "user[all]": "0",
}).encode()

def build_cases(side):
    cid, gid = s[f"course_{side}"], s[f"group_{side}"]
    ccm, ccd = s[f"cc_main_{side}"], s[f"cc_del_{side}"]
    gcm, gcd = s[f"gc_main_{side}"], s[f"gc_del_{side}"]
    return [
        # 1. API v1 create (course + group)
        ("api course create student refused", "POST", f"/api/v1/courses/{cid}/conferences", "student", "application/json", create_form),
        ("api course create logged out", "POST", f"/api/v1/courses/{cid}/conferences", None, "application/json", create_form),
        ("api course create teacher", "POST", f"/api/v1/courses/{cid}/conferences", "teacher", "application/json", create_form),
        ("api group create outsider refused", "POST", f"/api/v1/groups/{gid}/conferences", "outsider", "application/json", create_form),
        ("api group create logged out", "POST", f"/api/v1/groups/{gid}/conferences", None, "application/json", create_form),
        ("api group create teacher", "POST", f"/api/v1/groups/{gid}/conferences", "teacher", "application/json", create_form),
        # 2. recording_ready (group)
        ("group recording_ready bad jwt", "POST", f"/api/v1/groups/{gid}/conferences/{gcm}/recording_ready", None, "application/json",
         urllib.parse.urlencode({"signed_parameters": "bad.jwt.tok"}).encode()),
        ("group recording_ready wrong meeting_id", "POST", f"/api/v1/groups/{gid}/conferences/{gcm}/recording_ready", None, "application/json",
         urllib.parse.urlencode({"signed_parameters": s[f"jwt_wrong_{side}"]}).encode()),
        ("group recording_ready valid jwt", "POST", f"/api/v1/groups/{gid}/conferences/{gcm}/recording_ready", None, "application/json",
         urllib.parse.urlencode({"signed_parameters": s[f"jwt_ok_{side}"]}).encode()),
        # 3. settings (course + group)
        ("course settings student refused", "GET", f"/courses/{cid}/conferences/{ccm}/settings", "student", "text/html", None),
        ("course settings logged out", "GET", f"/courses/{cid}/conferences/{ccm}/settings", None, "text/html", None),
        ("course settings teacher", "GET", f"/courses/{cid}/conferences/{ccm}/settings", "teacher", "text/html", None),
        ("group settings outsider refused", "GET", f"/groups/{gid}/conferences/{gcm}/settings", "outsider", "text/html", None),
        ("group settings logged out", "GET", f"/groups/{gid}/conferences/{gcm}/settings", None, "text/html", None),
        ("group settings teacher", "GET", f"/groups/{gid}/conferences/{gcm}/settings", "teacher", "text/html", None),
        # 4. recording GET (course + group)
        ("course recording outsider refused", "GET", f"/courses/{cid}/conferences/{ccm}/recording?recording_id=rec-1", "outsider", "application/json", None),
        ("course recording logged out", "GET", f"/courses/{cid}/conferences/{ccm}/recording?recording_id=rec-1", None, "application/json", None),
        ("course recording teacher json", "GET", f"/courses/{cid}/conferences/{ccm}/recording?recording_id=rec-1", "teacher", "application/json", None),
        ("group recording outsider refused", "GET", f"/groups/{gid}/conferences/{gcm}/recording?recording_id=rec-1", "outsider", "application/json", None),
        ("group recording logged out", "GET", f"/groups/{gid}/conferences/{gcm}/recording?recording_id=rec-1", None, "application/json", None),
        ("group recording teacher json", "GET", f"/groups/{gid}/conferences/{gcm}/recording?recording_id=rec-1", "teacher", "application/json", None),
        # 5. delete_recording DELETE (course + group)
        ("course delete_recording student refused", "DELETE", f"/courses/{cid}/conferences/{ccm}/recording?recording_id=rec-1", "student", "application/json", None),
        ("course delete_recording logged out", "DELETE", f"/courses/{cid}/conferences/{ccm}/recording?recording_id=rec-1", None, "application/json", None),
        ("course delete_recording teacher json", "DELETE", f"/courses/{cid}/conferences/{ccm}/recording?recording_id=rec-1", "teacher", "application/json", None),
        ("group delete_recording outsider refused", "DELETE", f"/groups/{gid}/conferences/{gcm}/recording?recording_id=rec-1", "outsider", "application/json", None),
        ("group delete_recording logged out", "DELETE", f"/groups/{gid}/conferences/{gcm}/recording?recording_id=rec-1", None, "application/json", None),
        ("group delete_recording teacher json", "DELETE", f"/groups/{gid}/conferences/{gcm}/recording?recording_id=rec-1", "teacher", "application/json", None),
        # 6. join (POST course, GET/POST group)
        ("course POST join outsider refused", "POST", f"/courses/{cid}/conferences/{ccm}/join", "outsider", "text/html", b""),
        ("course POST join logged out", "POST", f"/courses/{cid}/conferences/{ccm}/join", None, "text/html", b""),
        ("course POST join teacher", "POST", f"/courses/{cid}/conferences/{ccm}/join", "teacher", "text/html", b""),
        ("group GET join outsider refused", "GET", f"/groups/{gid}/conferences/{gcm}/join", "outsider", "text/html", None),
        ("group GET join logged out", "GET", f"/groups/{gid}/conferences/{gcm}/join", None, "text/html", None),
        ("group GET join teacher", "GET", f"/groups/{gid}/conferences/{gcm}/join", "teacher", "text/html", None),
        ("group POST join teacher", "POST", f"/groups/{gid}/conferences/{gcm}/join", "teacher", "text/html", b""),
        # 7. update (PUT/PATCH course + group)
        ("course PUT update student refused", "PUT", f"/courses/{cid}/conferences/{ccm}", "student", "application/json", update_form),
        ("course PUT update logged out", "PUT", f"/courses/{cid}/conferences/{ccm}", None, "application/json", update_form),
        ("course PUT update teacher", "PUT", f"/courses/{cid}/conferences/{ccm}", "teacher", "application/json", update_form),
        ("course PATCH update teacher", "PATCH", f"/courses/{cid}/conferences/{ccm}", "teacher", "application/json", update_form),
        ("group PUT update outsider refused", "PUT", f"/groups/{gid}/conferences/{gcm}", "outsider", "application/json", update_form),
        ("group PUT update logged out", "PUT", f"/groups/{gid}/conferences/{gcm}", None, "application/json", update_form),
        ("group PUT update teacher", "PUT", f"/groups/{gid}/conferences/{gcm}", "teacher", "application/json", update_form),
        ("group PATCH update teacher", "PATCH", f"/groups/{gid}/conferences/{gcm}", "teacher", "application/json", update_form),
        # 8. close (GET course, GET/POST group)
        ("course GET close student refused", "GET", f"/courses/{cid}/conferences/{ccm}/close", "student", "application/json", None),
        ("course GET close logged out", "GET", f"/courses/{cid}/conferences/{ccm}/close", None, "application/json", None),
        ("course GET close teacher", "GET", f"/courses/{cid}/conferences/{ccm}/close", "teacher", "application/json", None),
        ("group GET close outsider refused", "GET", f"/groups/{gid}/conferences/{gcm}/close", "outsider", "application/json", None),
        ("group GET close logged out", "GET", f"/groups/{gid}/conferences/{gcm}/close", None, "application/json", None),
        ("group POST close teacher", "POST", f"/groups/{gid}/conferences/{gcm}/close", "teacher", "application/json", b""),
        ("group GET close already closed", "GET", f"/groups/{gid}/conferences/{gcm}/close", "teacher", "application/json", None, "2026-11-25T12:05:00Z"),
        # 9. destroy (DELETE course + group)
        ("course DELETE student refused", "DELETE", f"/courses/{cid}/conferences/{ccd}", "student", "application/json", None),
        ("course DELETE logged out", "DELETE", f"/courses/{cid}/conferences/{ccd}", None, "application/json", None),
        ("course DELETE teacher", "DELETE", f"/courses/{cid}/conferences/{ccd}", "teacher", "application/json", None),
        ("group DELETE outsider refused", "DELETE", f"/groups/{gid}/conferences/{gcd}", "outsider", "application/json", None),
        ("group DELETE logged out", "DELETE", f"/groups/{gid}/conferences/{gcd}", None, "application/json", None),
        ("group DELETE teacher", "DELETE", f"/groups/{gid}/conferences/{gcd}", "teacher", "application/json", None),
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
        probs.append(f"location rails={norm(ra[1].get('location') or '', 'a')!r} rust={norm(rb[1].get('location') or '', 'b')!r}")
    ct_a = (ra[1].get("content-type") or "").split(";")[0]
    ct_b = (rb[1].get("content-type") or "").split(";")[0]
    if ct_a != ct_b:
        probs.append(f"content-type rails={ct_a!r} rust={ct_b!r}")
    if "json" in ct_a:
        ba, bb = norm(ra[2], "a"), norm(rb[2], "b")
        if ba != bb:
            probs.append(f"json rails={ba[:250]!r} rust={bb[:250]!r}")
    elif "html" in ct_a and ra[0] in (200, 401):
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

# Check DB state for updated/closed/recording_ready/deleted conferences
da = psql(f"select title, description, duration, recording_ready, ended_at is not null from web_conferences where id in ({s['cc_main_a']}, {s['gc_main_a']}) order by id")
db = psql(f"select title, description, duration, recording_ready, ended_at is not null from web_conferences where id in ({s['cc_main_b']}, {s['gc_main_b']}) order by id")
del_a = psql(f"select count(*) from web_conferences where id in ({s['cc_del_a']}, {s['gc_del_a']})")
del_b = psql(f"select count(*) from web_conferences where id in ({s['cc_del_b']}, {s['gc_del_b']})")
if da == db and del_a == del_b == "0":
    print(f"PASS db state identical (deleted count=0)")
else:
    print(f"FAIL db state:\n  rails={da!r} del={del_a}\n  rust ={db!r} del={del_b}")
    ok -= 1

print(f"\nResult: {ok}/{len(cases_a)} identical")
sys.exit(0 if ok == len(cases_a) else 1)
