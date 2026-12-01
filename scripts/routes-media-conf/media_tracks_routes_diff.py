#!/usr/bin/env python3
"""Gate 1 parity for all 12 unregistered MediaTracks routes.
Covers index, show, create, destroy, update, create_asr on both
media_objects/:media_object_id and media_attachments/:attachment_id,
with authorized user, refused user, and logged-out request.
"""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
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
    for k in ("tr_en", "tr_del", "mo_id", "att", "course", "teacher", "student", "outsider"):
        text = re.sub(rf"(?<![0-9]){s[f'{k}_{side}']}(?![0-9])", f"<{k}>", text)
    text = text.replace(s[f"mid_{side}"], "<mid>")
    text = re.sub(r'"id":\d+', '"id":<id>', text)
    text = re.sub(r'/media_tracks/\d+', '/media_tracks/<id>', text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "<ts>", text)
    text = re.sub(r"(Track Video|RMC MediaTrk) [ab]", r"\1 X", text)
    return text


def req(base, side, method, path, who, accept="application/json", data=None, ct="application/x-www-form-urlencoded"):
    h = {
        "Host": "127.0.0.1:3000", "Accept": accept, "Accept-Encoding": "identity",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1",
    }
    if who is not None:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_{side}_p"])
    if data is not None:
        h["Content-Type"] = ct
    r = urllib.request.Request(base + path, method=method, headers=h, data=data)
    try:
        x = L.opener.open(r, timeout=60)
        return x.status, {k.lower(): v for k, v in x.headers.items()}, x.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


srt_es = "1\n00:00:00,000 --> 00:00:02,000\nHola\n"
srt_fr = "1\n00:00:00,000 --> 00:00:02,000\nBonjour\n"
create_es = urllib.parse.urlencode({"locale": "es", "kind": "subtitles", "content": srt_es, "exclude[]": "sources"}).encode()
create_fr = urllib.parse.urlencode({"locale": "fr", "kind": "subtitles", "content": srt_fr}).encode()
bulk_put = json.dumps([
    {"locale": "en"},
    {"locale": "pt", "kind": "subtitles", "content": "1\n00:00:00,000 --> 00:00:01,000\nOla\n"},
]).encode()
asr_form = urllib.parse.urlencode({"locale": "en"}).encode()


def build_cases(side):
    mid, att = s[f"mid_{side}"], s[f"att_{side}"]
    tren, trdel = s[f"tr_en_{side}"], s[f"tr_del_{side}"]
    return [
        # 1. index (2 routes)
        ("GET api media_objects/:id/media_tracks logged out", "GET", f"/api/v1/media_objects/{mid}/media_tracks", None, "application/json", None, None),
        ("GET api media_objects/:id/media_tracks teacher", "GET", f"/api/v1/media_objects/{mid}/media_tracks?include[]=content&include[]=webvtt_content", "teacher", "application/json", None, None),
        ("GET api media_attachments/:id/media_tracks outsider refused", "GET", f"/api/v1/media_attachments/{att}/media_tracks", "outsider", "application/json", None, None),
        ("GET api media_attachments/:id/media_tracks logged out", "GET", f"/api/v1/media_attachments/{att}/media_tracks", None, "application/json", None, None),
        ("GET api media_attachments/:id/media_tracks teacher", "GET", f"/api/v1/media_attachments/{att}/media_tracks?include[]=webvtt_content", "teacher", "application/json", None, None),
        # 2. show (2 routes)
        ("GET media_objects/:id/media_tracks/:tid logged out", "GET", f"/media_objects/{mid}/media_tracks/{tren}", None, "text/plain", None, None),
        ("GET media_objects/:id/media_tracks/:tid teacher", "GET", f"/media_objects/{mid}/media_tracks/{tren}", "teacher", "text/plain", None, None),
        ("GET media_attachments/:id/media_tracks/:tid outsider refused", "GET", f"/media_attachments/{att}/media_tracks/{tren}", "outsider", "application/json", None, None),
        ("GET media_attachments/:id/media_tracks/:tid teacher", "GET", f"/media_attachments/{att}/media_tracks/{tren}", "teacher", "text/plain", None, None),
        # 3. create (2 routes)
        ("POST media_objects/:id/media_tracks student refused", "POST", f"/media_objects/{mid}/media_tracks", "student", "application/json", create_es, "application/x-www-form-urlencoded"),
        ("POST media_objects/:id/media_tracks logged out", "POST", f"/media_objects/{mid}/media_tracks", None, "application/json", create_es, "application/x-www-form-urlencoded"),
        ("POST media_objects/:id/media_tracks teacher", "POST", f"/media_objects/{mid}/media_tracks", "teacher", "application/json", create_es, "application/x-www-form-urlencoded"),
        ("POST media_attachments/:id/media_tracks student refused", "POST", f"/media_attachments/{att}/media_tracks", "student", "application/json", create_fr, "application/x-www-form-urlencoded"),
        ("POST media_attachments/:id/media_tracks logged out", "POST", f"/media_attachments/{att}/media_tracks", None, "application/json", create_fr, "application/x-www-form-urlencoded"),
        ("POST media_attachments/:id/media_tracks teacher", "POST", f"/media_attachments/{att}/media_tracks", "teacher", "application/json", create_fr, "application/x-www-form-urlencoded"),
        # 4. destroy (2 routes)
        ("DELETE media_attachments/:id/media_tracks/:tid student refused", "DELETE", f"/media_attachments/{att}/media_tracks/{trdel}", "student", "application/json", None, None),
        ("DELETE media_attachments/:id/media_tracks/:tid logged out", "DELETE", f"/media_attachments/{att}/media_tracks/{trdel}", None, "application/json", None, None),
        ("DELETE media_attachments/:id/media_tracks/:tid teacher", "DELETE", f"/media_attachments/{att}/media_tracks/{trdel}", "teacher", "application/json", None, None),
        ("DELETE media_objects/:id/media_tracks/:tid student refused", "DELETE", f"/media_objects/{mid}/media_tracks/{tren}", "student", "application/json", None, None),
        ("DELETE media_objects/:id/media_tracks/:tid logged out", "DELETE", f"/media_objects/{mid}/media_tracks/{tren}", None, "application/json", None, None),
        # 5. update (2 routes)
        ("PUT api media_attachments/:id/media_tracks student refused", "PUT", f"/api/v1/media_attachments/{att}/media_tracks", "student", "application/json", bulk_put, "application/json"),
        ("PUT api media_attachments/:id/media_tracks logged out", "PUT", f"/api/v1/media_attachments/{att}/media_tracks", None, "application/json", bulk_put, "application/json"),
        ("PUT api media_attachments/:id/media_tracks teacher", "PUT", f"/api/v1/media_attachments/{att}/media_tracks?include[]=webvtt_content", "teacher", "application/json", bulk_put, "application/json"),
        ("PUT api media_objects/:id/media_tracks student refused", "PUT", f"/api/v1/media_objects/{mid}/media_tracks", "student", "application/json", bulk_put, "application/json"),
        ("PUT api media_objects/:id/media_tracks logged out", "PUT", f"/api/v1/media_objects/{mid}/media_tracks", None, "application/json", bulk_put, "application/json"),
        ("PUT api media_objects/:id/media_tracks teacher", "PUT", f"/api/v1/media_objects/{mid}/media_tracks?include[]=webvtt_content", "teacher", "application/json", bulk_put, "application/json"),
        # 6. create_asr (2 routes — flag off returns 404)
        ("POST api media_objects/:id/asr student refused", "POST", f"/api/v1/media_objects/{mid}/asr", "student", "application/json", asr_form, "application/x-www-form-urlencoded"),
        ("POST api media_objects/:id/asr logged out", "POST", f"/api/v1/media_objects/{mid}/asr", None, "application/json", asr_form, "application/x-www-form-urlencoded"),
        ("POST api media_objects/:id/asr teacher (flag off 404)", "POST", f"/api/v1/media_objects/{mid}/asr", "teacher", "application/json", asr_form, "application/x-www-form-urlencoded"),
        ("POST api media_attachments/:id/asr student refused", "POST", f"/api/v1/media_attachments/{att}/asr", "student", "application/json", asr_form, "application/x-www-form-urlencoded"),
        ("POST api media_attachments/:id/asr logged out", "POST", f"/api/v1/media_attachments/{att}/asr", None, "application/json", asr_form, "application/x-www-form-urlencoded"),
        ("POST api media_attachments/:id/asr teacher (flag off 404)", "POST", f"/api/v1/media_attachments/{att}/asr", "teacher", "application/json", asr_form, "application/x-www-form-urlencoded"),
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
    if probs:
        print(f"FAIL {label}:")
        for p in probs[:10]:
            print(" ", p)
    else:
        ok += 1
        print(f"PASS {label} -> {rb[0]}")

da = psql(f"select locale, kind, workflow_state, webvtt_content from media_tracks where media_object_id = {s['mo_id_a']} order by locale")
db = psql(f"select locale, kind, workflow_state, webvtt_content from media_tracks where media_object_id = {s['mo_id_b']} order by locale")
if da == db:
    print(f"PASS db media_tracks identical")
else:
    print(f"FAIL db media_tracks:\n  rails={da!r}\n  rust ={db!r}")
    ok -= 1

print(f"\nResult: {ok}/{len(cases_a)} identical")
sys.exit(0 if ok == len(cases_a) else 1)
