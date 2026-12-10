#!/usr/bin/env python3
"""Gate 1 for w21 files: HTTP + full public DB diff on both servers."""
import base64, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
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
HEADERS = ["content-type", "location", "cache-control", "pragma", "x-robots-tag", "www-authenticate", "content-disposition"]
MASK = {"uuid", "request_context_id", "backtrace", "hostname", "pid", "request_id"}

c, f, a, stu = S["course"], S["root_folder"], S["assignment"], S["student"]
pdf, png, png_u = S["pdf"], S["png"], S["png_uuid"]
chtml, chtml_u = S["course_html"], S["course_html_uuid"]
instfs, mod_pdf, uhtml, updf = S["instfs_att"], S["mod_pdf"], S["user_html"], S["user_pdf"]
pub_png, assign_att = S["pub_png"], S["assign_att"]
aq, aq_att, aq_u = S["aq"], S["aq_att"], S["aq_att_uuid"]
t_id, o_id = S["teacher"], S["other"]
exp_sf, val_sf, instfs_sf = S["expired_sf"], S["valid_sf"], S["instfs_sf"]

JSON_HDR = {"accept": "application/json"}
FILES_HOST = {"host": "files-test.host", "test_host": "files-test.host"}
APP_HOST = {"host": "test.host", "test_host": "files-test.host"}

CANVADOC_ON_SQL = (
    "INSERT INTO public.plugin_settings (id, name, settings, disabled, created_at, updated_at) "
    "VALUES (900001, 'canvadocs', E'---\\napi_key: test-key\\nbase_url: http://canvadocs.test\\n', false, '2026-05-04 12:00:00', '2026-05-04 12:00:00');"
)

CASES = [
    # Commit 1: attachment preview_url (canvadoc) — disabled & enabled
    ("folder files preview_url off teacher", "GET", f"/api/v1/folders/{f}/files?include[]=preview_url", "teacher", JSON_HDR),
    ("folder files preview_url off student", "GET", f"/api/v1/folders/{f}/files?include[]=preview_url", "student", JSON_HDR),
    ("folder files preview_url off other", "GET", f"/api/v1/folders/{f}/files?include[]=preview_url", "other", JSON_HDR),
    ("folder files preview_url off anon", "GET", f"/api/v1/folders/{f}/files?include[]=preview_url", None, JSON_HDR),
    ("submission preview_url off teacher", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}", "teacher", JSON_HDR),
    ("submission preview_url off student", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}", "student", JSON_HDR),
    ("submission preview_url on teacher", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}", "teacher", {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("submission preview_url on student", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}", "student", {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("submission preview_url on admin", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}", "admin", {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("submission preview_url on + doc_id teacher", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}?include[]=canvadoc_document_id", "teacher", {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("submission preview_url on other", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}", "other", {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("submission preview_url on anon", "GET", f"/api/v1/courses/{c}/assignments/{a}/submissions/{stu}", None, {**JSON_HDR, "sql": CANVADOC_ON_SQL}),

    # Commit 2: module-prerequisite file locks
    ("c2 mod lock locked student", "GET", f"/courses/{c}/files/{mod_pdf}", "student", {}),
    ("c2 mod lock unlocked student2", "GET", f"/courses/{c}/files/{mod_pdf}", "student2", {}),
    ("c2 mod lock teacher", "GET", f"/courses/{c}/files/{mod_pdf}", "teacher", {}),
    ("c2 mod lock other", "GET", f"/courses/{c}/files/{mod_pdf}", "other", {}),
    ("c2 mod lock anon", "GET", f"/courses/{c}/files/{mod_pdf}", None, {}),

    # Commit 2: files#show HTML/JSON, file_preview, rce_linked with Canvadocs ON
    ("c2 show html canvadoc on teacher", "GET", f"/courses/{c}/files/{pdf}", "teacher", {"sql": CANVADOC_ON_SQL}),
    ("c2 show html canvadoc on student", "GET", f"/courses/{c}/files/{pdf}", "student", {"sql": CANVADOC_ON_SQL}),
    ("c2 show json canvadoc on teacher", "GET", f"/users/{t_id}/files/{updf}", "teacher", {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("c2 show json canvadoc on other", "GET", f"/users/{t_id}/files/{updf}", "other", {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("c2 show json canvadoc on anon", "GET", f"/users/{t_id}/files/{updf}", None, {**JSON_HDR, "sql": CANVADOC_ON_SQL}),
    ("c2 file_preview canvadoc on teacher", "GET", f"/courses/{c}/files/{pdf}/file_preview", "teacher", {"sql": CANVADOC_ON_SQL}),
    ("c2 file_preview canvadoc on student", "GET", f"/courses/{c}/files/{pdf}/file_preview", "student", {"sql": CANVADOC_ON_SQL}),
    ("c2 rce_linked canvadoc on teacher", "POST", "/api/v1/rce_linked_file_instfs_ids", "teacher", {
        **JSON_HDR, "sql": CANVADOC_ON_SQL, "content_type": "application/json",
        "data": json.dumps({"html": f'<a href="/courses/{c}/files/{instfs}">x</a> <a href="/courses/{c}/files/{pdf}">y</a>'}),
    }),

    # Commit 2: files#reorder HTML
    ("c2 reorder html teacher", "POST", f"/courses/{c}/files/reorder", "teacher", {"data": f"order={png},{pdf}&folder_id={f}"}),
    ("c2 reorder html student", "POST", f"/courses/{c}/files/reorder", "student", {"data": f"order={png},{pdf}&folder_id={f}"}),
    ("c2 reorder html anon", "POST", f"/courses/{c}/files/reorder", None, {"data": f"order={png},{pdf}&folder_id={f}"}),

    # Commit 2: inline wrap redirect
    ("c2 inline wrap teacher", "GET", f"/users/{t_id}/files/{uhtml}/download?wrap=1", "teacher", {}),
    ("c2 inline wrap other", "GET", f"/users/{t_id}/files/{uhtml}/download?wrap=1", "other", {}),
    ("c2 inline wrap anon", "GET", f"/users/{t_id}/files/{uhtml}/download?wrap=1", None, {}),

    # Commit 2: expired sf_verifier on files domain
    ("c2 expired sf_verifier files domain", "GET", f"/courses/{c}/files/{pdf}/download?sf_verifier={exp_sf}", "teacher", FILES_HOST),

    # Commit 2: instfs safe-domain redirect & direct instfs download
    ("c2 instfs safer redirect teacher", "GET", f"/courses/{c}/files/{instfs}/download?inline=1", "teacher", APP_HOST),
    ("c2 instfs direct files host teacher", "GET", f"/courses/{c}/files/{instfs}/download?inline=1&sf_verifier={instfs_sf}", "teacher", FILES_HOST),
    ("c2 instfs direct files host other", "GET", f"/courses/{c}/files/{instfs}/download?inline=1", "other", FILES_HOST),
    ("c2 instfs direct files host anon", "GET", f"/courses/{c}/files/{instfs}/download?inline=1", None, FILES_HOST),

    # Commit 2: Assignment context attachment download
    ("c2 assignment att teacher", "GET", f"/assignments/{a}/files/{assign_att}/download", "teacher", APP_HOST),
    ("c2 assignment att owner student", "GET", f"/assignments/{a}/files/{assign_att}/download", "student", APP_HOST),
    ("c2 assignment att direct files host teacher", "GET", f"/files/{assign_att}/download", "teacher", FILES_HOST),
    ("c2 assignment att anon", "GET", f"/assignments/{a}/files/{assign_att}/download", None, APP_HOST),

    # Commit 2: AssessmentQuestion attachment download
    ("c2 aq att teacher", "GET", f"/assessment_questions/{aq}/files/{aq_att}/download?verifier={aq_u}", "teacher", APP_HOST),
    ("c2 aq att anon with verifier", "GET", f"/assessment_questions/{aq}/files/{aq_att}/download?verifier={aq_u}", None, APP_HOST),
    ("c2 aq att anon no verifier", "GET", f"/assessment_questions/{aq}/files/{aq_att}/download", None, APP_HOST),

    # Commit 2: logged-out mismatched user download with verifier (files_spec[1:13])
    ("c2 mismatched user download anon verifier", "GET", f"/users/{o_id}/files/{png}/download?verifier={png_u}", None, APP_HOST),

    # Commit 2: logged-out mismatched user HTML show inline redirect (files_spec[1:18])
    ("c2 mismatched user show html anon verifier", "GET", f"/users/{o_id}/files/{chtml}?verifier={chtml_u}", None, {"host": "files-test.host", "test_host": "test.host"}),

    # Commit 2: bare /files/:id?sf_verifier=... public-to-auth course (files_spec[1:16])
    ("c2 bare show sf_verifier other", "GET", f"/files/{pub_png}?sf_verifier={val_sf}", "other", {}),
    ("c2 bare show sf_verifier anon", "GET", f"/files/{pub_png}?sf_verifier={val_sf}", None, {}),
]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def exec_sql(sql):
    subprocess.run(
        ["docker", "exec", "-i", gate_db.PG, "psql", "-U", "postgres", "-d", DB, "-q", "-v", "ON_ERROR_STOP=1"],
        input=sql, text=True, stdout=subprocess.DEVNULL, check=True,
    )


def send(base, case):
    name, method, path, who, extra = case
    hd = {
        "Host": extra.get("host", "www.example.com"),
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(S["root"]),
        "Accept": extra.get("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
    }
    if extra.get("test_host"):
        hd["X-Canvas-Test-Host"] = extra["test_host"]
    if who:
        hd["X-Canvas-Test-Pseudonym"] = str(S[who + "_p"])
    if extra.get("xhr"):
        hd["X-Requested-With"] = "XMLHttpRequest"
        hd["Accept"] = "application/json, text/javascript, */*; q=0.01"
    data = extra.get("data", "").encode() if method in ("POST", "PUT", "PATCH") else None
    if data is not None:
        hd["Content-Type"] = extra.get("content_type", "application/x-www-form-urlencoded")
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, headers=hd, method=method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")


def norm_jwt(m):
    key, tok = m.group(1), m.group(2)
    parts = tok.split(".")
    if len(parts) != 3:
        return m.group(0)
    try:
        pad = "=" * (-len(parts[1]) % 4)
        claims = json.loads(base64.urlsafe_b64decode(parts[1] + pad))
        if "jti" in claims:
            claims["jti"] = "JTI"
        if key == "token" and "iat" in claims and "exp" in claims:
            # InstFS consistent_iat uses Ruby String#hash (per-process random seed) in [now - 43200, now]
            iat, exp = claims["iat"], claims["exp"]
            if exp - iat == 86400 and 1777896000 - 43200 <= iat <= 1777896000:
                claims["iat"] = "IAT"
                claims["exp"] = "IAT+86400"
        return f"{key}=JWT({json.dumps(claims, sort_keys=True)})"
    except Exception:
        return f"{key}=JWT"


def norm(b):
    if b is None:
        return None
    b = re.sub(r"(sf_verifier|token)=([A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)", norm_jwt, b)
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id|REQUEST_ID)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r"\1 U", b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r"Unexpected error, ID: \d+", "Unexpected error, ID: N", b)
    b = re.sub(r'"error_report_id":\s*\d+', '"error_report_id":N', b)
    b = re.sub(r'name="error\[id\]" value="\d+"|data-error-id="\d+"', "ERRID", b)
    return re.sub(r"\s+", " ", b).strip()


MASK_TABLE = {"context_module_progressions": {"created_at", "updated_at"}}


def masked(cols, lines, table=""):
    names = [x.strip().strip('"') for x in cols.split(",")]
    idx = [i for i, n in enumerate(names) if n in MASK or n in MASK_TABLE.get(table, ())]
    out = []
    for line in lines:
        f = line.split("\t")
        for i in idx:
            if i < len(f):
                f[i] = "M"
        if "data" in names:
            i = names.index("data")
            if i < len(f):
                f[i] = re.sub(r"(hostname|pid|request_id|session_id|REMOTE_ADDR|HTTP_X_FORWARDED_FOR|request_context_id): [^\\]*", r"\1: M", f[i])
                f[i] = re.sub(r"hash: -?\d+", "hash: H", f[i])
        out.append("\t".join(f))
    return sorted(out)


def full_diff(ta, tb):
    probs = []
    for t in sorted(set(ta) | set(tb)):
        cols = ta.get(t, ("", []))[0] or tb.get(t, ("", []))[0]
        la, lb = masked(cols, ta.get(t, ("", []))[1], t), masked(cols, tb.get(t, ("", []))[1], t)
        if la != lb:
            probs.append(f"table {t}:\n      R: {[x for x in la if x not in lb][:2]}\n      S: {[x for x in lb if x not in la][:2]}")
    return probs


def main():
    only = os.environ.get("ONLY")
    cases = [x for x in CASES if not only or re.search(only, x[0])]
    snap = gate_db.snapshot(DB)
    ok = 0
    for case in cases:
        runs = []
        for base in (RAILS, RUST):
            gate_db.restore(DB, snap, REDIS_DB)
            if case[4].get("sql"):
                exec_sql(case[4]["sql"])
            res = send(base, case)
            runs.append((res, gate_db.tables(gate_db.snapshot(DB))))
        (a, ta), (b, tb) = runs
        probs = []
        if a[0] != b[0]:
            probs.append(f"status {a[0]} vs {b[0]}")
        for k in HEADERS:
            if norm(a[1].get(k)) != norm(b[1].get(k)):
                probs.append(f"{k}: {a[1].get(k)!r} vs {b[1].get(k)!r}")
        x, y = norm(a[2]), norm(b[2])
        if x != y:
            i = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), min(len(x), len(y)))
            probs.append(f"body\n      R: {x[max(0, i - 200):i + 300]}\n      S: {y[max(0, i - 200):i + 300]}")
        probs += full_diff(ta, tb)
        who = f" ({served_by(b[1])})" if served_by else ""
        print(("SAME " if not probs else "DIFF ") + case[0] + f" [{a[0]}]{who}", flush=True)
        for p in probs:
            print("   " + p[:2500], flush=True)
        ok += not probs
    gate_db.restore(DB, snap, REDIS_DB)
    print(f"{ok} of {len(cases)} identical")
    if ok != len(cases):
        sys.exit(1)


main()
