#!/usr/bin/env python3
"""media_attachments_iframe and media_attachments/:id/info (w16 media-services):
status, headers, ENV, title, DOM or JSON, plus the ErrorReport row each 500 writes."""
import difflib, json, os, re, subprocess, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "files-eportfolios"))
import page_diff_lib as L
rails, rust, setup = sys.argv[1:4]
L.s.update(json.load(open(setup)))
s = L.s
BROWSER = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"
INTEGRATION = "text/xml,application/xml,application/xhtml+xml,text/html;q=0.9,text/plain;q=0.8,image/png,*/*;q=0.5"
STRING_IDS = "application/json+canvas-string-ids, application/json"
GETJSON = "application/json, text/javascript, */*; q=0.01"
DB = os.environ.get("DB", "canvas_test_4")


def fetch(base, path, who, accept, xhr=False, method="GET", body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "User-Agent": "w16-media-diff",
         "Accept-Encoding": "identity", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": L.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1"}
    if xhr:
        h["X-Requested-With"] = "XMLHttpRequest"
    if who == "token":
        h["Authorization"] = f"Bearer {s['token']}"
    elif who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    data = None
    if body is not None:
        data = body.encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, headers=h, method=method, data=data)
    try:
        r = L.opener.open(req, timeout=30)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


def psql(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", DB, "-At", "-F", "\x1f", "-c", sql],
                          capture_output=True, text=True, check=True).stdout


def max_report():
    return int(psql("select coalesce(max(id),0) from error_reports").strip())


COLS = "category,message,subject,url,user_id,email,during_tests,user_agent,request_method,http_env,account_id,comments,zendesk_ticket_id,data"
# random per request or per Ruby process; the backtrace column is Ruby's
MASK = [(re.compile(r"^(request_id: ).*$", re.M), r"\1<rci>"), (re.compile(r"^(  hash: ).*$", re.M), r"\1<hash>"),
        (re.compile(r"^(hostname: ).*$", re.M), r"\1<host>"), (re.compile(r"^(pid: ).*$", re.M), r"\1<pid>")]


def reports_since(n):
    # the test reset header restores the DB: read the newest row written in this request
    rows = psql(f"select {COLS} from error_reports where id > {n} order by id desc limit 1").rstrip("\n")
    out = []
    for row in (rows.split("\n") if rows else []):
        for rx, rep in MASK:
            row = rx.sub(rep, row)
        out.append(row)
    return out


def norm_json(body):
    return re.sub(r'"error_report_id":\d+', '"error_report_id":<id>', re.sub(r"Unexpected error, ID: \d+", "Unexpected error, ID: <id>", body))


if "conf" in s:
    rr = f"/api/v1/courses/{s['course']}/conferences/{s['conf']}/recording_ready"
    cases = [
        ("recording_ready token", "POST " + rr, "token", "*/*", False, "signed_parameters=abc.def.ghi"),
        ("recording_ready anonymous", "POST " + rr, None, "*/*", False, "signed_parameters=abc.def.ghi"),
        ("recording_ready no body", "POST " + rr, "token", "application/json", False, None),
        ("recording_ready missing conference", f"POST /api/v1/courses/{s['course']}/conferences/999999999/recording_ready", "token", "*/*", False, "signed_parameters=x"),
    ]
else:
  att, plain = s["att"], s["plain"]
  cases = [
    ("iframe teacher", f"/media_attachments_iframe/{att}?embedded=true&type=video", "user", BROWSER, False),
    ("iframe teacher no params", f"/media_attachments_iframe/{att}", "user", BROWSER, False),
    ("iframe curl accept", f"/media_attachments_iframe/{att}", "user", "*/*", False),
    # the files pages' preview fetch: no Accept header of its own
    ("info teacher fetch", f"/media_attachments/{att}/info", "user", "*/*", False),
    # falls back (an unmodeled format): Rails sees the Rust proxy's address
    ("info teacher text (proxied)", f"/media_attachments/{att}/info", "user", "text/plain", False),
    ("info teacher html", f"/media_attachments/{att}/info", "user", BROWSER, False),
    # the files pages' CanvasStudioPlayer fetch (defaultFetchOptions)
    ("info teacher string-ids xhr", f"/media_attachments/{att}/info", "user", STRING_IDS, True),
    ("info teacher getJSON", f"/media_attachments/{att}/info", "user", GETJSON, True),
    ("info teacher json", f"/media_attachments/{att}/info", "user", "application/json", False),
    ("iframe outsider refused", f"/media_attachments_iframe/{att}?embedded=true&type=video", "outsider", BROWSER, False),
    ("info outsider refused", f"/media_attachments/{att}/info", "outsider", BROWSER, False),
    ("iframe no media entry", f"/media_attachments_iframe/{plain}?embedded=true", "user", BROWSER, False),
    ("iframe anonymous", f"/media_attachments_iframe/{att}?embedded=true&type=video", None, BROWSER, False),
    ("iframe missing", "/media_attachments_iframe/999999999", "user", BROWSER, False),
    ("media_download", f"/users/{s['user_id']}/media_download?entryId=54321&redirect=1&type=mp4", "user", INTEGRATION, False),
    ("media_download browser", f"/users/{s['user_id']}/media_download?entryId=54321&redirect=1&type=mp4", "user", BROWSER, False),
    ("media_download anonymous", f"/users/{s['user_id']}/media_download?entryId=54321&redirect=1&type=mp4", None, BROWSER, False),
    ("kaltura_session token", "POST /api/v1/services/kaltura_session", "token", "*/*", False),
    ("kaltura_session json token", "POST /api/v1/services/kaltura_session", "token", "application/json", False),
    ("kaltura_session token form body", "POST /api/v1/services/kaltura_session", "token", "*/*", False, "include_upload_config=1"),
    ("kaltura_session anonymous", "POST /api/v1/services/kaltura_session", None, "*/*", False),
  ]
ok = 0
for label, path, who, accept, xhr, *rest in cases:
    body = rest[0] if rest else None
    probs = []
    method = "GET"
    if path.startswith("POST "):
        method, path = "POST", path[5:]
    n = max_report()
    a = fetch(rails, path, who, accept, xhr, method, body)
    ra = reports_since(n)
    n = max_report()
    b = fetch(rust, path, who, accept, xhr, method, body)
    rb = reports_since(n)
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    # the API layer's responses don't send Rails' default security headers
    # (pre-existing in every Rust API handler); compare the rest
    hds = ["content-type", "location"] if path.startswith("/api/") else L.HTML_HEADERS + ["content-security-policy", "location"]
    for hd in hds:
        if a[1].get(hd) != b[1].get(hd): probs.append(f"header {hd}: rails={a[1].get(hd)!r} rust={b[1].get(hd)!r}")
    if "json" in (a[1].get("content-type") or ""):
        if norm_json(a[2]) != norm_json(b[2]): probs.append(f"JSON rails={a[2][:300]!r} rust={b[2][:300]!r}")
    else:
        ea, eb = L.env_of(a[2]), L.env_of(b[2])
        probs += L.env_diff(ea, eb) if ea is not None and eb is not None else ([] if ea == eb else ["ENV missing on one side"])
        ta, ca, da = L.parse_page(a[2]); tb, cb, db = L.parse_page(b[2])
        if (ta, ca) != (tb, cb): probs.append(f"title/body class rails={(ta, ca)!r} rust={(tb, cb)!r}")
        if da != db: probs.append("DOM diff:\n" + "\n".join(list(difflib.unified_diff(da, db, lineterm=""))[:40]))
    if "(proxied)" in label:
        rb = [re.sub(r"^REMOTE_ADDR: .*$", "REMOTE_ADDR: <proxy>", r, flags=re.M) for r in rb]
        ra = [re.sub(r"^REMOTE_ADDR: .*$", "REMOTE_ADDR: <proxy>", r, flags=re.M) for r in ra]
    if ra != rb:
        probs.append("ErrorReport rows differ:\n" + "\n".join(difflib.unified_diff(
            "\n".join(ra).split("\n"), "\n".join(rb).split("\n"), "rails", "rust", lineterm="")))
    if probs: print(f"FAIL {label} -> rails {a[0]}:"); [print("  ", p) for p in probs[:15]]
    else: ok += 1; print(f"PASS {label} -> {b[0]} ({len(rb)} report lines)")
print(f"\nResult: {ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
