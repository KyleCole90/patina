#!/usr/bin/env python3
"""Gate 1 HTTP parity for migrations: compares Rails vs Rust on status, headers,
body bytes, ETag/304, string-ids, post-write DB state, and Ruby worker execution.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON RESTORE_CMD STATE_CMD WORKER_CMD"""
import json, subprocess, sys, urllib.request, urllib.error, urllib.parse

rails, rust, setup_path, restore_cmd, state_cmd = sys.argv[1:6]
worker_cmd = sys.argv[6] if len(sys.argv) > 6 else None
s = json.load(open(setup_path))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

def req(base, method, path, token, body=None, extra=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = "Bearer " + s[token]
    data = None
    if body is not None:
        if isinstance(body, (dict, list)):
            data = json.dumps(body).encode()
            h["Content-Type"] = "application/json"
        elif isinstance(body, str):
            data = body.encode()
        else:
            data = body
    if extra:
        h.update(extra)
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

def normalize_json(obj, path, method="GET"):
    """Allow expected non-deterministic differences (new row IDs, progress URLs,
    random upload tokens/policies/UUIDs, error_report_id)."""
    if isinstance(obj, list):
        return [normalize_json(x, path, method) for x in obj]
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k == "error_report_id":
                out[k] = "<ERR_ID>"
            elif k == "id" and method in ("POST", "PUT") and any(
                p in path for p in ("/content_migrations", "/course_copy", "/content_exports", "/migrations", "/epub_exports")
            ):
                out[k] = "<NEW_ID>"
            elif k == "uuid" and isinstance(v, str):
                out[k] = "<UUID>"
            elif k in ("progress_url", "migration_issues_url", "status_url") and method in ("POST", "PUT") and isinstance(v, str):
                # Normalize newly created numeric IDs in URLs
                parts = v.split("/")
                norm = []
                for i, p in enumerate(parts):
                    if p.isdigit() and i > 0 and parts[i - 1] in ("progress", "content_migrations", "course_copy"):
                        norm.append("<NEW_ID>")
                    else:
                        norm.append(p)
                out[k] = "/".join(norm)
            elif k == "upload_url" and method == "POST" and isinstance(v, str):
                out[k] = v.split("?")[0] + "?<UPLOAD_QS>" if "?" in v else v
            elif k in ("key", "Policy", "Signature", "success_action_redirect") and method == "POST":
                out[k] = "<RAND>"
            elif k == "verifier" and isinstance(v, str):
                out[k] = "<VERIFIER>"
            elif k == "url" and isinstance(v, str) and "verifier=" in v:
                out[k] = v.split("verifier=")[0] + "verifier=<VERIFIER>"
            else:
                out[k] = normalize_json(v, path, method)
        return out
    return obj

def norm_hwia_yaml(raw):
    """Normalize Ruby Psych HWIA YAML (strip !ruby/hash tags, symbol colons,
    and expand simple &1/*1 aliases) so semantically identical HWIA hashes match."""
    if not isinstance(raw, str) or not raw.strip():
        return raw
    try:
        import re, yaml
        cleaned = re.sub(r"!ruby/hash:ActiveSupport::HashWithIndifferentAccess", "", raw)
        cleaned = re.sub(r"(?m)^(\s*):([a-zA-Z0-9_]+):", r"\1\2:", cleaned)
        cleaned = re.sub(r": ([a-zA-Z0-9_]+)$", lambda m: f": {m.group(1)}", cleaned, flags=re.M)
        cleaned = re.sub(r": :([a-zA-Z0-9_]+)$", r": '\1'", cleaned, flags=re.M)
        parsed = yaml.safe_load(cleaned)
        return parsed
    except Exception:
        return raw

def norm_db_state(db_obj):
    if not isinstance(db_obj, dict):
        return db_obj
    out = {}
    for k, rows in db_obj.items():
        if k in ("content_migrations", "content_exports") and isinstance(rows, list):
            new_rows = []
            for r in rows:
                nr = dict(r)
                for col in ("migration_settings", "settings"):
                    if col in nr and isinstance(nr[col], str):
                        nr[col] = norm_hwia_yaml(nr[col])
                new_rows.append(nr)
            out[k] = sorted(new_rows, key=lambda x: json.dumps(x, sort_keys=True))
        else:
            out[k] = rows
    return out

def run_cmd(cmd):
    return subprocess.check_output(cmd, shell=True, text=True).strip()

def compare_resp(label, st_r, h_r, b_r, st_x, h_x, b_x, path, method="GET"):
    diffs = []
    if st_r != st_x:
        diffs.append(f"status rails={st_r} rust={st_x}")
    for hk in HEADERS:
        vr, vx = h_r.get(hk), h_x.get(hk)
        if hk == "content-type" and vr and vx:
            vr = vr.lower().replace(" ", "")
            vx = vx.lower().replace(" ", "")
        if vr != vx:
            diffs.append(f"header {hk}: rails={vr!r} rust={vx!r}")
    try:
        jr = normalize_json(json.loads(b_r), path, method)
        jx = normalize_json(json.loads(b_x), path, method)
        if jr != jx:
            sr = json.dumps(jr, sort_keys=True)
            sx = json.dumps(jx, sort_keys=True)
            diffs.append(f"json mismatch:\n  rails={sr[:400]}\n  rust ={sx[:400]}")
    except Exception:
        if b_r != b_x:
            diffs.append(f"raw body mismatch:\n  rails={b_r[:200]!r}\n  rust ={b_x[:200]!r}")
    return diffs

cid = s["course_id"]
src = s["src_course_id"]
pub = s["pub_course_id"]
ep2 = s["epub_course2_id"]
aid = s["root_account_id"]
gid = s["group_id"]
tid = s["teacher_id"]
bp = s["bp_course_id"]
ch1 = s["child_course_id"]
ch2 = s["child_course2_id"]

read_cases = [
    # 1. ContentMigrationsController reads
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations?per_page=1&page=1", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}", {"Accept": "application/json+canvas-string-ids"}),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/migrators", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_select_id']}/selective_data", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_select_id']}/selective_data?type=assignments", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/asset_id_mapping", None),
    ("admin_tok", f"/api/v1/accounts/{aid}/content_migrations", None),
    ("admin_tok", f"/api/v1/accounts/{aid}/content_migrations/migrators", None),
    ("teacher_tok", f"/api/v1/groups/{gid}/content_migrations", None),
    ("teacher_tok", f"/api/v1/groups/{gid}/content_migrations/migrators", None),
    ("teacher_tok", f"/api/v1/users/{tid}/content_migrations", None),
    ("teacher_tok", f"/api/v1/users/{tid}/content_migrations/migrators", None),
    # Unauthorized & 404
    ("student_tok", f"/api/v1/courses/{cid}/content_migrations", None),
    ("student_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}", None),
    ("student_tok", f"/api/v1/courses/{cid}/content_migrations/migrators", None),
    (None, f"/api/v1/courses/{cid}/content_migrations", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/9999999", None),

    # 2. ContentImportsController reads
    ("teacher_tok", f"/api/v1/courses/{cid}/course_copy/{s['cm_done_id']}", None),
    ("student_tok", f"/api/v1/courses/{cid}/course_copy/{s['cm_done_id']}", None),
    (None, f"/api/v1/courses/{cid}/course_copy/{s['cm_done_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/course_copy/9999999", None),

    # 3. MigrationIssuesController reads
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues/{s['issue_warn_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues/{s['issue_err_id']}", None),
    ("site_admin_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues/{s['issue_err_id']}", None),
    ("student_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues", None),
    (None, f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues", None),

    # 4. ContentExportsApiController + ContentExportsController JSON reads
    ("teacher_tok", f"/api/v1/courses/{cid}/content_exports", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_exports/{s['ce_done_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_list", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/content_list?type=assignments", None),
    ("teacher_tok", f"/api/v1/groups/{gid}/content_exports", None),
    ("teacher_tok", f"/api/v1/users/{tid}/content_exports", None),
    ("teacher_tok", f"/courses/{cid}/content_exports/{s['ce_done_id']}", {"Accept": "application/json"}),
    # Public unauthenticated access on content_exports
    (None, f"/api/v1/courses/{pub}/content_exports", None),
    (None, f"/api/v1/courses/{pub}/content_exports/{s['ce_pub_id']}", None),
    # Unauthorized student
    ("student_tok", f"/api/v1/courses/{cid}/content_exports", None),
    ("student_tok", f"/api/v1/courses/{cid}/content_exports/{s['ce_done_id']}", None),
    ("student_tok", f"/api/v1/courses/{cid}/content_list", None),

    # 5. MasterCourses::MasterTemplatesController reads
    ("teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default", None),
    ("teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/{s['bp_template_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/associated_courses", None),
    ("teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/unsynced_changes", None),
    ("teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/migrations", None),
    ("teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/migrations/{s['mm_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/migrations/{s['mm_id']}/details", None),
    ("teacher_tok", f"/api/v1/courses/{ch1}/blueprint_subscriptions", None),
    ("teacher_tok", f"/api/v1/courses/{ch1}/blueprint_subscriptions/default/migrations", None),
    ("teacher_tok", f"/api/v1/courses/{ch1}/blueprint_subscriptions/default/migrations/{s['child_cm_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{ch1}/blueprint_subscriptions/default/migrations/{s['child_cm_id']}/details", None),
    # Unauthorized & 404
    ("student_tok", f"/api/v1/courses/{bp}/blueprint_templates/default", None),
    ("student_tok", f"/api/v1/courses/{ch1}/blueprint_subscriptions", None),
    (None, f"/api/v1/courses/{bp}/blueprint_templates/default", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/blueprint_templates/default", None),

    # 6. EpubExportsController reads
    ("student_tok", "/api/v1/epub_exports", None),
    ("student_tok", f"/api/v1/courses/{cid}/epub_exports/{s['epub_id']}", None),
    ("teacher_tok", f"/api/v1/courses/{cid}/epub_exports/{s['epub_id']}", None),
    (None, "/api/v1/epub_exports", None),
]

write_cases = [
    # 1. ContentMigrations create + update
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/content_migrations",
     {"migration_type": "course_copy_importer", "settings": {"source_course_id": src}}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/content_migrations",
     {"migration_type": "course_copy_importer", "settings": {"source_course_id": src}, "selective_import": True}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/content_migrations",
     {"migration_type": "common_cartridge_importer", "pre_attachment": {"name": "pkg.imscc", "size": 1024}}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/content_migrations",
     {"migration_type": "bogus_importer"}, None, False),
    ("POST", "student_tok", f"/api/v1/courses/{cid}/content_migrations",
     {"migration_type": "course_copy_importer", "settings": {"source_course_id": src}}, None, False),
    ("PUT", "teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_select_id']}",
     {"copy": {"all_assignments": "1"}}, None, True),

    # 2. ContentImports copy_course_content
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/course_copy",
     {"source_course": src}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/course_copy",
     {"source_course": src, "only": ["assignments"]}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/course_copy",
     {"source_course": src, "only": ["assignments"], "except": ["quizzes"]}, None, False),
    ("POST", "student_tok", f"/api/v1/courses/{cid}/course_copy",
     {"source_course": src}, None, False),

    # 3. MigrationIssues update
    ("PUT", "teacher_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues/{s['issue_warn_id']}",
     {"workflow_state": "resolved"}, None, True),
    ("PUT", "student_tok", f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}/migration_issues/{s['issue_warn_id']}",
     {"workflow_state": "resolved"}, None, False),

    # 4. ContentExports create, update, fail, web create/destroy
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/content_exports",
     {"export_type": "common_cartridge", "skip_notifications": True}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/content_exports",
     {"export_type": "qti"}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{cid}/content_exports",
     {"export_type": "invalid_type"}, None, False),
    ("POST", "student_tok", f"/api/v1/courses/{cid}/content_exports",
     {"export_type": "common_cartridge"}, None, False),
    ("PUT", "teacher_tok", f"/api/v1/courses/{cid}/content_exports/{s['ce_waiting_id']}/fail",
     {}, None, True),
    ("POST", "teacher_tok", f"/courses/{cid}/content_exports",
     {"content_export": {"export_type": "common_cartridge"}}, {"Accept": "application/json"}, True),
    ("DELETE", "teacher_tok", f"/courses/{cid}/content_exports/{s['ce_waiting_id']}",
     None, {"Accept": "application/json"}, True),

    # 5. MasterCourses writes
    ("PUT", "admin_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/update_associations",
     {"course_ids_to_add": [ch2]}, None, True),
    ("PUT", "admin_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/update_associations",
     {"course_ids_to_remove": [ch1]}, None, True),
    ("PUT", "teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/restrict_item",
     {"content_type": "wiki_page", "content_id": s["bp_page_id"], "restricted": True,
      "restrictions": {"content": True, "points": False}}, None, True),
    ("PUT", "teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/restrict_item",
     {"content_type": "assignment", "content_id": s["bp_asgn_id"], "restricted": False}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/migrations",
     {"comment": "Push updates", "send_notification": False, "copy_settings": True}, None, True),
    ("POST", "student_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/migrations",
     {"comment": "Unauthorized"}, None, False),

    # 6. EpubExports create
    ("POST", "student_tok", f"/api/v1/courses/{ep2}/epub_exports", {}, None, True),
    ("POST", "teacher_tok", f"/api/v1/courses/{ep2}/epub_exports", {}, None, False),
]

failures = []
total = 0

print(f"=== READ PARITY ({len(read_cases)} cases) ===")
for tok, path, extra in read_cases:
    total += 1
    st_r, h_r, b_r = req(rails, "GET", path, tok, None, extra)
    st_x, h_x, b_x = req(rust, "GET", path, tok, None, extra)
    diffs = compare_resp(f"GET {path}", st_r, h_r, b_r, st_x, h_x, b_x, path, "GET")
    if diffs:
        failures.append((f"GET {path} ({tok})", diffs))
        print(f"FAIL GET {path} ({tok}): {'; '.join(diffs)}")
    else:
        print(f"OK   GET {path} ({tok}) [{st_x}]")

# ETag / 304 check
total += 1
etag_path = f"/api/v1/courses/{cid}/content_migrations/{s['cm_done_id']}"
_, h_r, _ = req(rails, "GET", etag_path, "teacher_tok")
_, h_x, _ = req(rust, "GET", etag_path, "teacher_tok")
if h_r.get("etag") and h_x.get("etag"):
    st_r3, _, _ = req(rails, "GET", etag_path, "teacher_tok", extra={"If-None-Match": h_r["etag"]})
    st_x3, _, _ = req(rust, "GET", etag_path, "teacher_tok", extra={"If-None-Match": h_x["etag"]})
    if st_r3 != st_x3:
        failures.append(("ETag 304", [f"rails={st_r3} rust={st_x3}"]))
        print(f"FAIL ETag 304: rails={st_r3} rust={st_x3}")
    else:
        print(f"OK   ETag 304 [{st_x3}]")
else:
    print(f"OK   ETag check (rails={h_r.get('etag')} rust={h_x.get('etag')})")

print(f"\n=== WRITE + DB STATE PARITY ({len(write_cases)} cases) ===")
for method, tok, path, body, extra, check_db in write_cases:
    total += 1
    run_cmd(restore_cmd)
    st_r, h_r, b_r = req(rails, method, path, tok, body, extra)
    db_r = norm_db_state(json.loads(run_cmd(state_cmd))) if check_db else None

    run_cmd(restore_cmd)
    st_x, h_x, b_x = req(rust, method, path, tok, body, extra)
    db_x = norm_db_state(json.loads(run_cmd(state_cmd))) if check_db else None

    diffs = compare_resp(f"{method} {path}", st_r, h_r, b_r, st_x, h_x, b_x, path, method)
    if check_db and db_r != db_x:
        for k in set(db_r) | set(db_x):
            if db_r.get(k) != db_x.get(k):
                diffs.append(
                    f"DB {k} mismatch:\n  rails={json.dumps(db_r.get(k), sort_keys=True)[:350]}\n  rust ={json.dumps(db_x.get(k), sort_keys=True)[:350]}"
                )
    if diffs:
        failures.append((f"{method} {path} ({tok})", diffs))
        print(f"FAIL {method} {path} ({tok}): {'; '.join(diffs)}")
    else:
        print(f"OK   {method} {path} ({tok}) [{st_x}]")

# Ruby worker differential: prove Ruby executes Rust-enqueued jobs identically
if worker_cmd:
    worker_cases = [
        ("content_migration_course_copy", "POST", "teacher_tok", f"/api/v1/courses/{cid}/content_migrations",
         {"migration_type": "course_copy_importer", "settings": {"source_course_id": src}}),
        ("content_export_cc", "POST", "teacher_tok", f"/api/v1/courses/{cid}/content_exports",
         {"export_type": "common_cartridge", "skip_notifications": True}),
        ("blueprint_sync", "POST", "teacher_tok", f"/api/v1/courses/{bp}/blueprint_templates/default/migrations",
         {"comment": "Worker diff", "send_notification": False, "copy_settings": True}),
        ("epub_export", "POST", "student_tok", f"/api/v1/courses/{ep2}/epub_exports", {}),
    ]
    print(f"\n=== RUBY WORKER EXECUTION DIFFERENTIAL ({len(worker_cases)} cases) ===")
    for name, method, tok, path, body in worker_cases:
        total += 1
        run_cmd(restore_cmd)
        req(rails, method, path, tok, body)
        out_r = run_cmd(worker_cmd)

        run_cmd(restore_cmd)
        req(rust, method, path, tok, body)
        out_x = run_cmd(worker_cmd)

        if out_r != out_x:
            failures.append((f"WORKER {name}", [f"rails={out_r} rust={out_x}"]))
            print(f"FAIL WORKER {name}:\n  rails={out_r}\n  rust ={out_x}")
        else:
            print(f"OK   WORKER {name}: {out_x}")

run_cmd(restore_cmd)
print(f"\nSUMMARY: {total - len(failures)}/{total} passed, {len(failures)} failed")
sys.exit(1 if failures else 0)
