#!/usr/bin/env python3
"""Gate 1 for w21 Commit 5 (routes/files* fallback sweep): HTTP + full DB diff."""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import gate_db
try:
    from served import served_by
except Exception:
    served_by = None

RAILS, RUST, DB, SEED = sys.argv[1:5]
S = json.load(open(SEED))
REDIS_DB = str(int(re.search(r"(\d+)$", DB).group(1)) + 1)
NOW = "2026-05-04T12:00:00.000000Z"
HEADERS = ["content-type", "location", "cache-control", "pragma", "x-robots-tag", "www-authenticate"]
MASK = {"uuid", "request_context_id", "backtrace", "hostname", "pid", "request_id", "tag", "locked_by"}

c, c_nf, g = S["course"], S["course_nofolder"], S["group"]
cf, gf, um, ul = S["cfile"], S["gfile"], S["umedia"], S["ulocked"]
t_id, s_id = S["teacher"], S["student"]
J = {"accept": "application/json"}
JPOST = {**J, "content_type": "application/json"}
q = urllib.parse.urlencode

CASES = [
    # canvadoc_session#show
    ("canvadoc show float user_id", "GET", "/api/v1/canvadoc_session?" + q({"hmac": S["float_uid_hmac"], "blob": S["float_uid_blob"]}), "teacher", J),
    ("canvadoc show str attachment_id", "GET", "/api/v1/canvadoc_session?" + q({"hmac": S["str_att_hmac"], "blob": S["str_att_blob"]}), "teacher", J),
    # canvadoc_session#create
    ("canvadoc create missing attempt", "POST", "/api/v1/canvadoc_session", "student", {**JPOST, "data": json.dumps({"submission_id": S["sub_ann"]})}),
    ("canvadoc create missing sub_id", "POST", "/api/v1/canvadoc_session", "student", {**JPOST, "data": json.dumps({"submission_attempt": "1"})}),
    ("canvadoc create non-numeric sub_id", "POST", "/api/v1/canvadoc_session", "student", {**JPOST, "data": json.dumps({"submission_attempt": "1", "submission_id": "abc"})}),
    ("canvadoc create missing sub 401", "POST", "/api/v1/canvadoc_session", "student", {**JPOST, "data": json.dumps({"submission_attempt": "1", "submission_id": 999999})}),
    ("canvadoc create no annotatable 401", "POST", "/api/v1/canvadoc_session", "student", {**JPOST, "data": json.dumps({"submission_attempt": "1", "submission_id": S["sub_no_ann"]})}),
    ("canvadoc create signed attempt", "POST", "/api/v1/canvadoc_session", "student", {**JPOST, "data": json.dumps({"submission_attempt": "-1", "submission_id": S["sub_ann"]})}),
    # rce_linked_file_instfs_ids
    ("rce_linked empty id & cm ctx", "POST", "/api/v1/rce_linked_file_instfs_ids", "teacher", {**JPOST, "data": json.dumps({"user_uuid": S["teacher_uuid"], "file_urls": ["/files/.json", f"/files/{S['cm_att']}"]})}),
    # w16_b2: image_thumbnail verifier, inline_view module tag + group
    ("image_thumbnail with verifier", "GET", f"/images/thumbnails/{cf}?verifier={S['cfile_uuid']}", None, {}),
    ("inline_view course module tag", "POST", f"/courses/{c}/files/{cf}/inline_view", "teacher", J),
    ("inline_view group access log", "POST", f"/groups/{g}/files/{gf}/inline_view", "teacher", J),
    # w16_b2_folders: create conflicting path+id, update deleted, destroy missing (HTML & XHR)
    ("web folder create path+id 400", "POST", f"/courses/{c}/folders", "teacher", {**J, "data": q({"folder[parent_folder_id]": S["sub_folder"], "folder[parent_folder_path]": "x"})}),
    ("web folder update deleted", "PUT", f"/courses/{c}/folders/{S['del_folder']}", "teacher", {**J, "data": q({"folder[name]": "StillHere"})}),
    ("web folder destroy missing 404 html", "DELETE", f"/courses/{c}/folders/999999", "teacher", {}),
    ("web folder destroy missing 404 xhr", "DELETE", f"/courses/{c}/folders/999999", "teacher", {**J, "xhr": True}),
    # w16_b2_more: update wrong ctx 404 (HTML & XHR), destroy wrong ctx 200 (matches Rails Attachment.find)
    ("web file update wrong ctx 404 html", "PUT", f"/courses/{c}/files/{gf}", "teacher", {"data": q({"attachment[display_name]": "x"})}),
    ("web file update wrong ctx 404 xhr", "PUT", f"/courses/{c}/files/{gf}", "teacher", {**J, "xhr": True, "data": q({"attachment[display_name]": "x"})}),
    ("web file destroy wrong ctx 200", "DELETE", f"/courses/{c}/files/{gf}", "teacher", J),
    # files: reset_verifier cm ctx, media_objects index nofolder
    ("reset_verifier cm ctx 401", "POST", f"/api/v1/files/{S['cm_att']}/reset_verifier", "teacher", {**JPOST, "data": "{}"}),
    ("media_objects index no root folder", "GET", f"/api/v1/courses/{c_nf}/media_attachments?exclude[]=sources", "teacher", J),
    # show_html inline redirect with module_item_id + file_preview user media + ctx_files bad aq id + bad sf_verifier
    ("show_html module_item inline redir", "GET", f"/courses/{c}/files/{cf}?module_item_id={S['mtag']}", "teacher", {"test_host": "files.example.com"}),
    ("file_preview user media", "GET", f"/users/{t_id}/files/{um}/file_preview", "teacher", {}),
    ("ctx_files aq non-numeric id", "GET", "/assessment_questions/notanid/files", "teacher", {}),
    ("show_json bad sf_verifier ignored", "GET", f"/courses/{c}/files/{cf}/download?sf_verifier=not.a.jwt", "teacher", {}),
]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, case):
    name, method, path, who, extra = case
    hd = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(S["root"]),
        "Accept": extra.get("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
    }
    if extra.get("test_host"):
        hd["X-Canvas-Test-Host"] = extra["test_host"]
    if extra.get("xhr"):
        hd["X-Requested-With"] = "XMLHttpRequest"
    if who:
        hd["X-Canvas-Test-Pseudonym"] = str(S[who + "_p"])
    data = extra.get("data", "").encode() if method in ("POST", "PUT", "PATCH") else None
    if data is not None:
        hd["Content-Type"] = extra.get("content_type", "application/x-www-form-urlencoded")
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, headers=hd, method=method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")


def norm_loc(v):
    if not v:
        return v
    return re.sub(r"(sf_verifier|token)=[^&]+", r"\1=JWT", v)


def norm_html(s):
    s = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'UUID', s)
    s = re.sub(r'"authenticity_token":"[^"]+"', '"authenticity_token":"CSRF"', s)
    s = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', s)
    s = re.sub(r'content="[^"]+" name="csrf-token"', 'content="CSRF" name="csrf-token"', s)
    s = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', s)
    s = re.sub(r'(csrf|nonce|request_id|session_id|page_view_id|REQUEST_ID)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r"\1 U", s)
    s = re.sub(r"\s+", " ", s).strip()
    return re.sub(r"</body> </html>$", "</body>", s)


def compare(ra, rb):
    probs = []
    if ra[0] != rb[0]:
        probs.append(f"status {ra[0]} vs {rb[0]}")
    for h in HEADERS:
        va, vb = ra[1].get(h), rb[1].get(h)
        if h == "location":
            va, vb = norm_loc(va), norm_loc(vb)
        if va != vb:
            probs.append(f"{h}: {va!r} vs {vb!r}")
    ct = (ra[1].get("content-type") or "").lower()
    if "application/json" in ct:
        try:
            ja, jb = json.loads(ra[2]), json.loads(rb[2])
            if ja != jb:
                probs.append(f"json diff\n      R: {json.dumps(ja, sort_keys=True)[:500]}\n      S: {json.dumps(jb, sort_keys=True)[:500]}")
            return probs
        except Exception:
            pass
    ba, bb = norm_html(ra[2]), norm_html(rb[2])
    if ba != bb:
        i = next((i for i in range(min(len(ba), len(bb))) if ba[i] != bb[i]), min(len(ba), len(bb)))
        probs.append(f"body @{i}\n      R: {ba[max(0, i-120):i+240]!r}\n      S: {bb[max(0, i-120):i+240]!r}")
    return probs


def masked(cols, lines):
    names = [x.strip().strip('"') for x in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK]
    out = []
    for line in lines:
        f = line.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        out.append("\t".join(f))
    return sorted(out)


def full_diff(ta, tb):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        cols = ta.get(t, ("", []))[0] or tb.get(t, ("", []))[0]
        la, lb = masked(cols, ta.get(t, ("", []))[1]), masked(cols, tb.get(t, ("", []))[1])
        if la != lb:
            probs.append(f"table {t}:\n      R: {[x for x in la if x not in lb][:2]}\n      S: {[x for x in lb if x not in la][:2]}")
    return probs


only = os.environ.get("ONLY")
cases = [x for x in CASES if not only or re.search(only, x[0])]
snap = gate_db.snapshot(DB)
ok = 0
for case in cases:
    runs = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        gate_db.restore(DB, snap)
        subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", REDIS_DB, "FLUSHDB"], stdout=subprocess.DEVNULL, check=True)
        res = send(base, case)
        runs[side] = (res, gate_db.tables(DB))
    ra, ta = runs["rails"]
    rb, tb = runs["rust"]
    probs = compare(ra, rb)
    probs += full_diff(ta, tb)
    who = served_by(rb[1]) if served_by else "?"
    print(("SAME " if not probs else "DIFF ") + f"{case[0]}  {ra[0]} ({who})", flush=True)
    for p in probs:
        print("   " + p[:2000], flush=True)
    ok += not probs

print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
