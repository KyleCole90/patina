#!/usr/bin/env python3
"""Gate 1 for w20 files: each case runs on the same seeded DB against Rails
and against Rust; status, headers, body and the full `public` DB diff must
match. Usage: gate1.py RAILS_URL RUST_URL DB SEED_JSON  (ONLY=regex)."""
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
HEADERS = ["content-type", "location", "cache-control", "pragma", "x-robots-tag", "www-authenticate", "content-disposition"]
MASK = {"uuid", "request_context_id", "backtrace", "hostname", "pid", "request_id"}


def q(**kw):
    return "?" + urllib.parse.urlencode(kw)


def cd(name):
    return q(blob=S["cd"][name]["blob"], hmac=S["cd"][name]["hmac"])


c, h = S["course"], S["hidden_tab"]
CASES = [
    # content_imports#intro / #index
    ("imports teacher", "GET", f"/courses/{c}/imports", "teacher", {}),
    ("imports student", "GET", f"/courses/{c}/imports", "student", {}),
    ("imports other", "GET", f"/courses/{c}/imports", "other", {}),
    ("imports logged out", "GET", f"/courses/{c}/imports", None, {}),
    ("imports list admin", "GET", f"/courses/{c}/imports/list", "admin", {}),
    ("imports list logged out", "GET", f"/courses/{c}/imports/list?x=1", None, {}),
    ("imports missing course", "GET", "/courses/0/imports", "teacher", {}),
    ("imports non-numeric course", "GET", "/courses/abc/imports", "teacher", {}),
    ("imports deleted course", "GET", f"/courses/{S['gone']}/imports", "teacher", {}),
    # migration_issues#create: no such action
    ("migration_issues create teacher", "POST", f"/api/v1/courses/{c}/content_migrations/{S['cm']}/migration_issues", "teacher", {}),
    ("migration_issues create logged out", "POST", f"/api/v1/courses/{c}/content_migrations/{S['cm']}/migration_issues", None, {}),
    ("migration_issues create users", "POST", f"/api/v1/users/self/content_migrations/1/migration_issues", "student", {}),
    # canvadoc_sessions#show
    ("canvadoc show no params", "GET", "/api/v1/canvadoc_session", "teacher", {}),
    ("canvadoc show no hmac logged out", "GET", "/api/v1/canvadoc_session?blob=x", None, {}),
    ("canvadoc show bad hmac", "GET", "/api/v1/canvadoc_session?blob=%7B%7D&hmac=abc", "teacher", {}),
    ("canvadoc show ok", "GET", "/api/v1/canvadoc_session" + cd("teacher_ok"), "teacher", {}),
    ("canvadoc show other user", "GET", "/api/v1/canvadoc_session" + cd("teacher_ok"), "student", {}),
    ("canvadoc show logged out with user blob", "GET", "/api/v1/canvadoc_session" + cd("teacher_ok"), None, {}),
    ("canvadoc show anon blob", "GET", "/api/v1/canvadoc_session" + cd("anon_ok"), None, {}),
    ("canvadoc show anon blob logged in", "GET", "/api/v1/canvadoc_session" + cd("anon_ok"), "teacher", {}),
    ("canvadoc show missing attachment", "GET", "/api/v1/canvadoc_session" + cd("teacher_missing"), "teacher", {}),
    ("canvadoc show nil attachment", "GET", "/api/v1/canvadoc_session" + cd("teacher_nil_att"), "teacher", {}),
    ("canvadoc show wrong type", "GET", "/api/v1/canvadoc_session" + cd("wrong_type"), "teacher", {}),
    # services_api#start_kaltura_session on /dashboard/comment_session
    ("comment_session teacher", "POST", "/dashboard/comment_session", "teacher", {}),
    ("comment_session xhr", "POST", "/dashboard/comment_session", "teacher", {"xhr": True}),
    ("comment_session logged out", "POST", "/dashboard/comment_session", None, {}),
    # files#react_files refusals
    ("react_files other", "GET", f"/courses/{c}/files", "other", {}),
    ("react_files hidden tab teacher", "GET", f"/courses/{h}/files", "teacher", {}),
    ("react_files hidden tab student", "GET", f"/courses/{h}/files", "student", {}),
    ("react_files hidden tab folder path", "GET", f"/courses/{h}/files/folder/x", "student", {}),
    # media controllers' render_unauthorized_action / RecordNotFound (HTML)
    ("media redirect missing object", "GET", "/media_objects/m-nope/redirect", "teacher", {}),
    ("media redirect missing object logged out", "GET", "/media_objects/m-nope/redirect", None, {}),
    ("media redirect attachment not media", "GET", f"/media_attachments/{S['plain']}/redirect", "teacher", {}),
    ("media redirect attachment other", "GET", f"/media_attachments/{S['media_att']}/redirect", "other", {}),
    ("media thumbnail attachment not media", "GET", f"/media_attachments/{S['plain']}/thumbnail", "teacher", {}),
    ("media thumbnail missing attachment", "GET", "/media_attachments/0/thumbnail", None, {}),
    ("media iframe missing attachment", "GET", "/media_attachments_iframe/0", "teacher", {}),
    ("media iframe not media", "GET", f"/media_attachments_iframe/{S['plain']}", "student", {}),
    ("media iframe not media logged out", "GET", f"/media_attachments_iframe/{S['plain']}", None, {}),
    ("media track other", "GET", f"/media_attachments/{S['media_att']}/media_tracks/1", "other", {}),
    ("media track missing", "GET", f"/media_objects/{S['mo']}/media_tracks/0", "teacher", {}),
    ("media track missing by attachment", "GET", f"/media_attachments/{S['media_att']}/media_tracks/0", "student", {}),
    # bare files#show RecordNotFound
    ("bare show missing", "GET", "/files/0", "teacher", {}),
    ("bare show missing logged out", "GET", "/files/0", None, {}),
    ("bare download missing", "GET", "/files/0/download", "student", {}),
    ("bare download missing logged out", "GET", "/files/0/download", None, {}),
    ("user file json missing", "GET", f"/users/{S['teacher']}/files/0", "teacher", {"accept": "application/json"}),
    ("user file json missing xhr", "GET", f"/users/{S['teacher']}/files/0", "teacher", {"accept": "application/json", "xhr": True}),
    ("inline_view missing", "POST", f"/courses/{c}/files/0/inline_view", "student", {}),
    ("inline_view missing xhr", "POST", f"/courses/{c}/files/0/inline_view", "student", {"xhr": True}),
    ("inline_view missing logged out", "POST", f"/courses/{c}/files/0/inline_view", None, {}),
    ("folder show missing", "GET", f"/courses/{c}/folders/0", "teacher", {}),
    ("folder show missing logged out", "GET", f"/courses/{c}/folders/0", None, {}),
    ("folder show missing xhr", "GET", f"/courses/{c}/folders/0", "teacher", {"xhr": True}),
    ("reorder missing folder", "POST", f"/courses/{c}/files/reorder", "teacher", {"accept": "application/json", "data": "folder_id=0"}),
    ("reorder missing folder xhr", "POST", f"/courses/{c}/files/reorder", "teacher", {"xhr": True, "data": "folder_id=0"}),
    # files#show HTML, locked files
    ("show plain student", "GET", f"/courses/{c}/files/{S['plain']}", "student", {}),
    ("show manual lock student", "GET", f"/courses/{c}/files/{S['manual']}", "student", {}),
    ("show manual lock teacher", "GET", f"/courses/{c}/files/{S['manual']}", "teacher", {}),
    ("show locked folder student", "GET", f"/courses/{c}/files/{S['in_locked']}", "student", {}),
    ("show unlock_at student", "GET", f"/courses/{c}/files/{S['future']}", "student", {}),
    ("show lock_at student", "GET", f"/courses/{c}/files/{S['past']}", "student", {}),
    ("show unpublished module student", "GET", f"/courses/{c}/files/{S['in_unpub']}", "student", {}),
    ("show future module student", "GET", f"/courses/{c}/files/{S['in_future']}", "student", {}),
    ("show manual lock module_item_id", "GET", f"/courses/{c}/files/{S['manual']}?module_item_id=1", "student", {}),
    # not found pages
    ("download missing file teacher", "GET", f"/courses/{c}/files/0/download", "teacher", {}),
    ("download missing file student", "GET", f"/courses/{c}/files/0/download?download_frd=1", "student", {}),
    ("download missing file logged out", "GET", f"/courses/{c}/files/0/download", None, {}),
    ("thumbnail missing", "GET", "/images/thumbnails/show/0/abc", "teacher", {}),
    ("thumbnail non-numeric", "GET", "/images/thumbnails/show/abc/abc", None, {}),
]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, case):
    name, method, path, who, extra = case
    hd = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
          "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Domain-Root-Account": str(S["root"]),
          "Accept": extra.get("accept", "text/html,application/xhtml+xml,*/*;q=0.8")}
    if who:
        hd["X-Canvas-Test-Pseudonym"] = str(S[who + "_p"])
    if extra.get("xhr"):
        hd["X-Requested-With"] = "XMLHttpRequest"
        hd["Accept"] = "application/json, text/javascript, */*; q=0.01"
    data = extra.get("data", "").encode() if method == "POST" else None
    if data is not None:
        hd["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = OPENER.open(urllib.request.Request(base + path, data=data, headers=hd, method=method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")


def norm(b):
    if b is None:
        return None
    b = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id|REQUEST_ID)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r"\1 U", b)
    b = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', b)
    b = re.sub(r"Unexpected error, ID: \d+", "Unexpected error, ID: N", b)
    b = re.sub(r'"error_report_id":\s*\d+', '"error_report_id":N', b)
    b = re.sub(r'name="error\[id\]" value="\d+"|data-error-id="\d+"', "ERRID", b)
    # the sf_verifier JWT carries a random jti
    b = re.sub(r"sf_verifier=[\w.-]+", "sf_verifier=JWT", b)
    return re.sub(r"\s+", " ", b).strip()


# `create_and_ignore_on_duplicate` writes the database's NOW(), not the
# request's frozen clock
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
                # Mime::Type#hash is per Ruby process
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


main()
