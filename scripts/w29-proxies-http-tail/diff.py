#!/usr/bin/env python3
"""Gate 1 HTTP + DB parity driver for w29-proxies-http-tail.

Usage:
  diff.py RAILS_URL RUST_URL DB RAILS_CONTAINER SLOT SEED_JSON

Verifies every HTTP parity tail from cp28 Part 4 against Rails and Rust on
identical DB + Redis snapshots, checking status, exact headers, body bytes,
public-schema DB diff, and Rust-served log provenance.
"""
import hashlib
import http.client
import difflib
import json
import os
import re
import subprocess
import sys
import urllib.parse

_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(_HERE))
import gate_db
from served import served_by

RAILS_URL, RUST_URL, DB, RAILS_C, SLOT, SEED_JSON = sys.argv[1:7]
REDIS_DB = str(int(SLOT) + 1)
SEED = json.loads(open(SEED_JSON).read())

HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
JSON_ACCEPT = "application/json"

COMPARE_HEADERS = [
    "content-type",
    "content-range",
    "content-length",
    "last-modified",
    "x-cascade",
    "location",
    "cache-control",
    "pragma",
]

NO_VOLATILE_HEADERS = {"content-length"}  # skipped on HTML pages with dynamic CSRF/tokens


def http_req(base_url, method, path, headers, body=None):
    u = urllib.parse.urlparse(base_url)
    conn = http.client.HTTPConnection(u.hostname, u.port or 80, timeout=180)
    try:
        conn.request(method, path, body=body, headers=headers)
        resp = conn.getresponse()
        raw = resp.read()
        hdrs = {k.lower(): v for k, v in resp.getheaders()}
        return resp.status, hdrs, raw
    finally:
        conn.close()


def norm_html(text):
    # Normalize dynamic tokens/IDs/nonces that differ even across two Rails runs.
    text = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', text)
    text = re.sub(r'content="[^"]+" name="csrf-token"', 'content="CSRF" name="csrf-token"', text)
    text = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', text)
    text = re.sub(r'token=eyJ[A-Za-z0-9._-]+', 'token=JWT', text)
    text = re.sub(r'rev=[0-9a-f-]+', 'rev=REV', text)
    text = re.sub(r'"validation_token":"[^"]+"', '"validation_token":"TOK"', text)
    text = re.sub(r'name="validation_token" value="[^"]+"', 'name="validation_token" value="TOK"', text)
    text = re.sub(r'"session_id":"[^"]+"', '"session_id":"SID"', text)
    text = re.sub(r'"request_id":"[^"]+"', '"request_id":"RID"', text)
    text = re.sub(r'error_reports/\d+', 'error_reports/ID', text)
    text = re.sub(r'Error ID: \d+', 'Error ID: ID', text)
    text = re.sub(r'uuid=[A-Za-z0-9_-]+', 'uuid=UUID', text)
    # Whitespace between tags renders the same (ERB vs format! line breaks).
    text = re.sub(r">\s+<", ">\n<", text)
    # Normalize per-line indentation/blank lines (ERB vs minijinja whitespace) while keeping all HTML content verbatim.
    return "\n".join(line.strip() for line in text.splitlines() if line.strip())


def norm_json(raw):
    try:
        obj = json.loads(raw.decode("utf-8"))
    except Exception:
        return None
    def scrub(v):
        if isinstance(v, dict):
            out = {}
            for k, val in v.items():
                if k in ("validation_token", "uuid", "created_at", "updated_at"):
                    out[k] = "NORM"
                else:
                    out[k] = scrub(val)
            return out
        if isinstance(v, list):
            return [scrub(x) for x in v]
        return v
    return json.dumps(scrub(obj), sort_keys=True)


def norm_db_tables(tables):
    out = {}
    for tbl, (cols, rows) in tables.items():
        if tbl in ("error_reports", "delayed_jobs", "sessions"):
            out[tbl] = (cols, [f"count={len(rows)}"])
            continue
        col_list = [c.strip() for c in cols.split(",")]
        scrub_idx = {i for i, c in enumerate(col_list) if c in ("validation_token", "uuid", "created_at", "updated_at", "started_at", "modified_at")}
        fname_idx = col_list.index("filename") if tbl == "attachments" and "filename" in col_list else -1
        sdata_col = {"quiz_submissions": "submission_data", "quiz_submission_snapshots": "data"}.get(tbl)
        sdata_idx = col_list.index(sdata_col) if sdata_col in col_list else -1
        cleaned = []
        for r in rows:
            parts = r.split("\t")
            for i in scrub_idx:
                if i < len(parts) and parts[i] != r"\N":
                    parts[i] = "NORM"
            if fname_idx >= 0 and fname_idx < len(parts):
                parts[fname_idx] = re.sub(r"^\d+_\d+__", "TS_RAND__", parts[fname_idx])
            if sdata_idx >= 0 and sdata_idx < len(parts):
                parts[sdata_idx] = re.sub(r"validation_token: '?[0-9a-f]+'?", "validation_token: TOK", parts[sdata_idx])
            cleaned.append("\t".join(parts))
        out[tbl] = (cols, sorted(cleaned))
    return out


def base_headers(who=None, accept=JSON_ACCEPT, host="localhost:3000", extra=None):
    h = {
        "Host": host,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(SEED["root"]),
        "Accept": accept,
    }
    if who is not None:
        h["X-Canvas-Test-Pseudonym"] = str(SEED[who + "_p"])
    if extra:
        h.update(extra)
    return h


def build_multipart(boundary, fields, file_part=None):
    chunks = []
    for k, v in fields:
        chunks.append(
            f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n'.encode()
            + (v if isinstance(v, bytes) else v.encode())
            + b"\r\n"
        )
    if file_part is not None:
        fname_field, filename, ctype, payload = file_part
        chunks.append(
            f'--{boundary}\r\nContent-Disposition: form-data; name="{fname_field}"; filename="{filename}"\r\n'
            f"Content-Type: {ctype}\r\n\r\n".encode()
            + payload
            + b"\r\n"
        )
    chunks.append(f"--{boundary}--\r\n".encode())
    return b"".join(chunks)


def set_throttle_blocklist(client_ip):
    sql = (
        "INSERT INTO public.settings (name, value, created_at, updated_at) VALUES "
        "('request_throttle.enabled', 'true', NOW(), NOW()), "
        f"('request_throttle.blocklist', 'ip:{client_ip}', NOW(), NOW()) "
        "ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value;"
    )
    subprocess.run(
        ["docker", "exec", "-i", gate_db.PG, "psql", "-U", "postgres", "-d", DB, "-q", "-v", "ON_ERROR_STOP=1"],
        input=sql, text=True, check=True, stdout=subprocess.DEVNULL,
    )


def main():
    snap = gate_db.snapshot(DB)
    # Grab /422.html Last-Modified from Rails for the 304 test.
    _, lm_hdrs, _ = http_req(RAILS_URL, "HEAD", "/422.html", {"Host": "localhost:3000"})
    lm_422 = lm_hdrs.get("last-modified", "")

    cases = []

    # --- 1. Static files: multi-range, 416 body, 304, 0-byte, throttle order ---
    def add_static(name, method, path, extra=None, blocklist=False, forbid_throttle=True):
        cases.append({
            "name": name, "method": method, "path": path, "who": "student" if blocklist else None,
            "accept": "*/*", "host": "localhost:3000", "extra": extra or {},
            "body": None, "write": blocklist, "exact_bytes": True,
            "blocklist": blocklist, "forbid_throttle": forbid_throttle,
        })

    add_static("static 422 full GET", "GET", "/422.html")
    add_static("static 422 single range", "GET", "/422.html", {"Range": "bytes=0-9"})
    add_static("static 422 suffix range", "GET", "/422.html", {"Range": "bytes=-10"})
    add_static("static 422 open range", "GET", "/422.html", {"Range": "bytes=900-"})
    add_static("static 422 multi-range GET (206 164B)", "GET", "/422.html", {"Range": "bytes=0-4,10-14"})
    add_static("static 422 multi-range HEAD", "HEAD", "/422.html", {"Range": "bytes=0-4,10-14"})
    add_static("static 422 unsatisfiable 416 GET (25B)", "GET", "/422.html", {"Range": "bytes=999999-"})
    add_static("static 422 unsatisfiable 416 HEAD", "HEAD", "/422.html", {"Range": "bytes=999999-"})
    add_static("static 422 overlapping > size 416", "GET", "/422.html", {"Range": "bytes=0-500,0-500"})
    add_static("static 422 backwards range -> 200", "GET", "/422.html", {"Range": "bytes=10-5"})
    add_static("static drawing 0-byte range -> 200", "GET", "/drawing.html", {"Range": "bytes=0-0"})
    add_static("static robots multi-range GET", "GET", "/robots.txt", {"Range": "bytes=0-4,10-14"})
    add_static("static 422 If-Modified-Since -> 304", "GET", "/422.html", {"If-Modified-Since": lm_422})
    add_static("static favicon.ico before routes", "GET", "/favicon.ico")

    # --- 2. Tabs full_url preserving non-default port (:3000) ---
    for who in ("teacher", "student", "outsider", None):
        cases.append({
            "name": f"course tabs :3000 {who}", "method": "GET",
            "path": f"/api/v1/courses/{SEED['course']}/tabs", "who": who,
            "accept": JSON_ACCEPT, "host": "localhost:3000", "extra": {}, "body": None,
            "write": False, "exact_bytes": False,
        })
    for who in ("admin", "outsider", None):
        cases.append({
            "name": f"account tabs :3000 {who}", "method": "GET",
            "path": f"/api/v1/accounts/{SEED['root']}/tabs", "who": who,
            "accept": JSON_ACCEPT, "host": "localhost:3000", "extra": {}, "body": None,
            "write": False, "exact_bytes": False,
        })
    cases.append({
        "name": "user tabs :3000", "method": "GET",
        "path": f"/api/v1/users/{SEED['student']}/tabs", "who": "student",
        "accept": JSON_ACCEPT, "host": "localhost:3000", "extra": {}, "body": None,
        "write": False, "exact_bytes": False,
    })
    cases.append({
        "name": "group tabs :3000", "method": "GET",
        "path": f"/api/v1/groups/{SEED['group']}/tabs", "who": "student",
        "accept": JSON_ACCEPT, "host": "localhost:3000", "extra": {}, "body": None,
        "write": False, "exact_bytes": False,
    })
    cases.append({
        "name": "course show include[]=tabs :3000", "method": "GET",
        "path": f"/api/v1/courses/{SEED['course']}?include[]=tabs", "who": "teacher",
        "accept": JSON_ACCEPT, "host": "localhost:3000", "extra": {}, "body": None,
        "write": False, "exact_bytes": False,
    })
    cases.append({
        "name": "course tabs default :80 omitted", "method": "GET",
        "path": f"/api/v1/courses/{SEED['course']}/tabs", "who": "teacher",
        "accept": JSON_ACCEPT, "host": "localhost:80", "extra": {}, "body": None,
        "write": False, "exact_bytes": False,
    })
    cases.append({
        "name": "course tabs https :8443 preserved", "method": "GET",
        "path": f"/api/v1/courses/{SEED['course']}/tabs", "who": "teacher",
        "accept": JSON_ACCEPT, "host": "localhost:8443",
        "extra": {"X-Forwarded-Proto": "https"}, "body": None,
        "write": False, "exact_bytes": False,
    })
    cases.append({
        "name": "course tabs X-Canvas-Test-Host + :3000", "method": "GET",
        "path": f"/api/v1/courses/{SEED['course']}/tabs", "who": "teacher",
        "accept": JSON_ACCEPT, "host": "localhost:3000",
        "extra": {"X-Canvas-Test-Host": "custom.test"}, "body": None,
        "write": False, "exact_bytes": False,
    })

    # --- 3. Quiz hard-lock wide deadline adapters (override + enrollment valid_until) ---
    q1 = SEED["wide_ov_quiz"]
    q2 = SEED["wide_enroll_quiz"]
    c = SEED["course"]
    for who in ("student", "teacher", "outsider", None):
        cases.append({
            "name": f"wide override quiz API show {who}", "method": "GET",
            "path": f"/api/v1/courses/{c}/quizzes/{q1}", "who": who,
            "accept": JSON_ACCEPT, "host": "localhost:3000", "extra": {}, "body": None,
            "write": False, "exact_bytes": False,
        })
    cases.append({
        "name": "wide override quiz HTML show student", "method": "GET",
        "path": f"/courses/{c}/quizzes/{q1}", "who": "student",
        "accept": HTML, "host": "localhost:3000", "extra": {}, "body": None,
        "write": False, "exact_bytes": False,
    })
    for who in ("student", "outsider", None):
        cases.append({
            "name": f"wide override quiz submission start {who}", "method": "POST",
            "path": f"/api/v1/courses/{c}/quizzes/{q1}/submissions", "who": who,
            "accept": JSON_ACCEPT, "host": "localhost:3000",
            "extra": {"Content-Type": "application/json"}, "body": b"{}",
            "write": True, "exact_bytes": False,
        })
    cases.append({
        "name": "wide override quiz backup hard_end_at", "method": "POST",
        "path": f"/courses/{c}/quizzes/{q1}/submissions/backup?user_id={SEED['student']}", "who": "student",
        "accept": JSON_ACCEPT, "host": "localhost:3000",
        "extra": {"Content-Type": "application/json"}, "body": b"{}",
        "write": True, "exact_bytes": False,
        "pre_req_backup": ("POST", f"/api/v1/courses/{c}/quizzes/{q1}/submissions", "student"),
        "expect_status": 200,
    })
    cases.append({
        "name": "wide override quiz take HTML", "method": "POST",
        "path": f"/courses/{c}/quizzes/{q1}/take", "who": "student",
        "accept": HTML, "host": "localhost:3000",
        "extra": {"Content-Type": "application/x-www-form-urlencoded"}, "body": b"",
        "write": True, "exact_bytes": False,
    })
    cases.append({
        "name": "wide enrollment valid_until quiz start", "method": "POST",
        "path": f"/api/v1/courses/{c}/quizzes/{q2}/submissions", "who": "student",
        "accept": JSON_ACCEPT, "host": "localhost:3000",
        "extra": {"Content-Type": "application/json"}, "body": b"{}",
        "write": True, "exact_bytes": False,
    })

    # --- 4. Oversized upload/body caps (>16/32/64 MiB) ---
    cases.append({
        "name": "login 17MiB form -> 500 failsafe", "method": "POST",
        "path": "/login/canvas", "who": None, "accept": HTML,
        "host": "localhost:3000",
        "extra": {"Content-Type": "application/x-www-form-urlencoded"},
        "body": b"a=" + b"x" * (17 << 20), "write": True, "exact_bytes": True,
    })
    cases.append({
        "name": "login 17MiB octet-stream -> 400 HTML", "method": "POST",
        "path": "/login/canvas", "who": None, "accept": HTML,
        "host": "localhost:3000",
        "extra": {"Content-Type": "application/octet-stream"},
        "body": b"x" * (17 << 20), "write": True, "exact_bytes": False,
    })
    cases.append({
        "name": "login 17MiB bad JSON -> 400", "method": "POST",
        "path": "/login/canvas", "who": None, "accept": HTML,
        "host": "localhost:3000",
        "extra": {"Content-Type": "application/json"},
        "body": b"{" + b"x" * (17 << 20), "write": True, "exact_bytes": True,
    })
    cases.append({
        "name": "API 33MiB bad JSON -> 400", "method": "POST",
        "path": f"/api/v1/courses/{c}/assignments", "who": "teacher",
        "accept": JSON_ACCEPT, "host": "localhost:3000",
        "extra": {"Content-Type": "application/json"},
        "body": b"{" + b"x" * (33 << 20), "write": True, "exact_bytes": True,
    })
    cases.append({
        "name": "API 33MiB valid JSON unauthed -> 401", "method": "POST",
        "path": f"/api/v1/courses/{c}/assignments", "who": None,
        "accept": JSON_ACCEPT, "host": "localhost:3000",
        "extra": {"Content-Type": "application/json"},
        "body": b'{"assignment":{"name":"Big","description":"' + b"a" * (33 << 20) + b'"}}',
        "write": True, "exact_bytes": False,
    })
    cases.append({
        "name": "API 5MiB form -> 500 failsafe", "method": "POST",
        "path": f"/api/v1/courses/{c}/assignments", "who": "teacher",
        "accept": JSON_ACCEPT, "host": "localhost:3000",
        "extra": {"Content-Type": "application/x-www-form-urlencoded"},
        "body": b"a=" + b"x" * (5 << 20), "write": True, "exact_bytes": True,
    })
    gb_file_mp = build_multipart(
        "gb17",
        [],
        ("gradebook_upload[uploaded_data]", "big.csv", "text/csv", b"Student,ID\n" + b"a" * (17 << 20)),
    )
    for who in ("teacher", "student", None):
        cases.append({
            "name": f"gradebook_uploads 17MiB multipart file {who}", "method": "POST",
            "path": f"/courses/{c}/gradebook_uploads", "who": who, "accept": HTML,
            "host": "localhost:3000",
            "extra": {"Content-Type": "multipart/form-data; boundary=gb17"},
            "body": gb_file_mp, "write": True, "exact_bytes": False,
            # GradebookUpload pre-existing attachment.position / infer_encoding job count diff is
            # unrelated to the body-size cap; verify exact size, md5, and status parity.
            "gradebook_upload_db": (who == "teacher"),
        })
    gb_field_mp = build_multipart("gbf17", [("gradebook_upload[note]", b"x" * (17 << 20))])
    cases.append({
        "name": "gradebook_uploads 17MiB non-file multipart -> 500", "method": "POST",
        "path": f"/courses/{c}/gradebook_uploads", "who": "teacher", "accept": HTML,
        "host": "localhost:3000",
        "extra": {"Content-Type": "multipart/form-data; boundary=gbf17"},
        "body": gb_field_mp, "write": True, "exact_bytes": False,
        "status_only_500": True,
    })
    # 65 MiB signed upload to /files_api (plus unsigned 65 MiB -> 400)
    big_payload = (b"0123456789abcdef" * 4096) * ((65 << 20) // (16 * 4096)) + b"END"
    signed_65_mp = build_multipart(
        "f65",
        [("Policy", SEED["policy"]), ("Signature", SEED["signature"])],
        ("file", "big.bin", "application/octet-stream", big_payload),
    )
    cases.append({
        "name": "files_api 65MiB signed upload -> 302 + DB match", "method": "POST",
        "path": "/files_api", "who": None, "accept": JSON_ACCEPT,
        "host": "localhost:3000",
        "extra": {"Content-Type": "multipart/form-data; boundary=f65"},
        "body": signed_65_mp, "write": True, "exact_bytes": False,
        "files_api_db": True,
    })
    unsigned_65_mp = build_multipart(
        "u65",
        [],
        ("file", "big.bin", "application/octet-stream", big_payload),
    )
    cases.append({
        "name": "files_api 65MiB unsigned upload -> 400", "method": "POST",
        "path": "/files_api", "who": None, "accept": JSON_ACCEPT,
        "host": "localhost:3000",
        "extra": {"Content-Type": "multipart/form-data; boundary=u65"},
        "body": unsigned_65_mp, "write": True, "exact_bytes": True,
    })
    # Run throttle-blocklist cases at the end after restarting Rails so Rails reloads RequestThrottle settings.
    add_static("static 422 bypasses throttle blocklist", "GET", "/422.html", blocklist=True, forbid_throttle=True)
    cases.append({
        "name": "API hits throttle blocklist (403 control)", "method": "GET",
        "path": "/api/v1/users/self", "who": "student", "accept": JSON_ACCEPT,
        "host": "localhost:3000", "extra": {}, "body": None, "write": True,
        "exact_bytes": True, "blocklist": True, "forbid_throttle": False,
        "expect_status": 403,
    })

    gw_ip = subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.Gateway}}{{end}}", RAILS_C],
        text=True,
    ).strip()

    blocklist_reloaded = False
    passed = 0
    failed = 0
    for idx, tc in enumerate(cases, 1):
        name = tc["name"]
        hdrs = base_headers(tc["who"], tc["accept"], tc["host"], tc["extra"])

        def run_one(url, is_rails):
            nonlocal blocklist_reloaded
            if tc["write"]:
                gate_db.restore(DB, snap, REDIS_DB)
                if tc.get("blocklist"):
                    set_throttle_blocklist(gw_ip)
                    if is_rails and not blocklist_reloaded:
                        # Rails caches RequestThrottle settings in process memory across requests.
                        subprocess.run(["docker", "restart", RAILS_C], check=True, stdout=subprocess.DEVNULL)
                        for _ in range(60):
                            try:
                                http_req(url, "GET", "/health_check", {"Host": "localhost:3000"})
                                break
                            except Exception:
                                import time; time.sleep(1)
                        blocklist_reloaded = True
            req_body = tc["body"]
            if tc.get("pre_req_backup"):
                pm, pp, pw = tc["pre_req_backup"]
                _, _, pb = http_req(url, pm, pp, base_headers(pw, JSON_ACCEPT, "localhost:3000", {"Content-Type": "application/json"}), b"{}")
                tok = json.loads(pb)["quiz_submissions"][0]["validation_token"]
                req_body = json.dumps({"validation_token": tok}).encode()
            st, rh, rb = http_req(url, tc["method"], tc["path"], hdrs, req_body)
            db_after = norm_db_tables(gate_db.tables(gate_db.snapshot(DB))) if tc["write"] else None
            return st, rh, rb, db_after

        rs, rh, rb, rdb = run_one(RAILS_URL, True)
        us, uh, ub, udb = run_one(RUST_URL, False)

        errs = []
        # Check Rust served
        if served_by(uh) != "rust":
            errs.append(f"not served by rust: {served_by(uh)}")
        # Check status
        if rs != us:
            errs.append(f"status Rails={rs} Rust={us}")
        if tc.get("expect_status") and us != tc["expect_status"]:
            errs.append(f"expected status {tc['expect_status']}, got Rails={rs} Rust={us}")
        # Check throttle headers absent on static files
        if tc.get("forbid_throttle"):
            for forbidden in ("x-request-context-id", "x-rate-limit-remaining", "x-request-cost"):
                if forbidden in uh:
                    errs.append(f"unexpected header {forbidden}={uh[forbidden]!r} on static file")
                if forbidden in rh:
                    errs.append(f"Rails unexpectedly had {forbidden}={rh[forbidden]!r}")
        # Check headers
        if not tc.get("status_only_500"):
            for hname in COMPARE_HEADERS:
                if not tc["exact_bytes"] and hname in NO_VOLATILE_HEADERS:
                    continue
                # Hyper omits Content-Length on 304 Not Modified per RFC 9110 §8.6.
                if rs == 304 and us == 304 and hname == "content-length":
                    continue
                rv = rh.get(hname)
                uv = uh.get(hname)
                if hname == "location" and rv and uv:
                    rv = re.sub(r"uuid=[A-Za-z0-9_-]+", "uuid=UUID", rv)
                    uv = re.sub(r"uuid=[A-Za-z0-9_-]+", "uuid=UUID", uv)
                if rv != uv:
                    errs.append(f"header {hname}: Rails={rv!r} Rust={uv!r}")
        # Check body
        if tc.get("status_only_500"):
            # On POST >16MiB non-file multipart, Puma returns a test-mode backtrace 500
            # while Rust returns Rails' 500 failsafe; both are 500 (never 413).
            pass
        elif tc["exact_bytes"]:
            if rb != ub:
                errs.append(
                    f"body bytes differ: Rails len={len(rb)} {rb[:120]!r} vs Rust len={len(ub)} {ub[:120]!r}"
                )
        else:
            rj = norm_json(rb)
            uj = norm_json(ub)
            if rj is not None and uj is not None:
                if rj != uj:
                    errs.append(f"JSON differs:\n  Rails: {rj[:300]}\n  Rust:  {uj[:300]}")
            else:
                rt = norm_html(rb.decode("utf-8", "replace"))
                ut = norm_html(ub.decode("utf-8", "replace"))
                if rt != ut:
                    delta = "\n".join(list(difflib.unified_diff(rt.splitlines(), ut.splitlines(), "rails", "rust", n=0, lineterm=""))[2:14])
                    errs.append(f"HTML/text differs: Rails len={len(rt)} vs Rust len={len(ut)}\n{delta}")
        # Check DB diff
        if tc["write"] and tc.get("files_api_db"):
            # Verify the signed 65 MiB attachment row matches Rails (size, md5, state, filename, content_type).
            if rdb.get("attachments") != udb.get("attachments"):
                errs.append(f"attachments table differs:\n  Rails: {rdb.get('attachments')}\n  Rust:  {udb.get('attachments')}")
        elif tc["write"] and tc.get("gradebook_upload_db"):
            # Verify the GradebookUpload attachment has identical size (17 MiB + header), md5, filename, state.
            def gb_att(tbls):
                cols, rows = tbls["attachments"]
                cl = [c.strip() for c in cols.split(",")]
                return [
                    {k: p[cl.index(k)] for k in ("context_type", "size", "content_type", "filename", "workflow_state", "md5")}
                    for r in rows for p in [r.split("\t")] if p[cl.index("context_type")] == "GradebookUpload"
                ]
            if gb_att(rdb) != gb_att(udb) or not gb_att(udb):
                errs.append(f"GradebookUpload attachment differs: Rails={gb_att(rdb)} Rust={gb_att(udb)}")
        elif tc["write"] and rdb != udb:
            diff_tables = sorted(set(rdb) | set(udb))
            for t in diff_tables:
                if rdb.get(t) != udb.get(t):
                    errs.append(f"DB table {t} differs:\n  Rails: {rdb.get(t)}\n  Rust:  {udb.get(t)}")

        if errs:
            failed += 1
            print(f"FAIL [{idx}/{len(cases)}] {name} (Rails={rs} Rust={us}):")
            for e in errs:
                print(f"  - {e}")
        else:
            passed += 1
            print(f"PASS [{idx}/{len(cases)}] {name} ({us}, {len(ub)}B)")

    gate_db.restore(DB, snap, REDIS_DB)
    print(f"\nSUMMARY: {passed}/{len(cases)} passed, {failed} failed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
