#!/usr/bin/env python3
"""Gate 1 HTTP parity for sis-jobs: compares Rails vs Rust on status, headers,
body bytes, ETag/304, and post-write DB state.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON RESTORE_CMD STATE_CMD"""
import json, subprocess, sys, urllib.request, urllib.error, urllib.parse

rails, rust, setup_path, restore_cmd, state_cmd = sys.argv[1:6]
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
    """Allow expected non-deterministic differences (random tmp_strand name,
    requeued/created job or batch id, error_report_id on Rails 400 fallback,
    preflight random token/policy, and microsecond-level float drift on queued/running info)."""
    if isinstance(obj, list):
        return [normalize_json(x, path, method) for x in obj]
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k == "new_strand" and isinstance(v, str) and v.startswith("tmp_strand_"):
                out[k] = "tmp_strand_<RAND>"
            elif k == "error_report_id":
                out[k] = "<ERR_ID>"
            elif k == "id" and method in ("POST", "PUT") and ("/requeue" in path or "/sis_imports" in path or "/unstuck" in path):
                out[k] = "<NEW_ID>"
            elif k == "url" and method == "PUT" and isinstance(v, str) and "/api/v1/progress/" in v:
                out[k] = v.rsplit("/", 1)[0] + "/<NEW_ID>"
            elif k == "upload_url" and method == "POST" and isinstance(v, str) and "quota_exemption=" in v:
                out[k] = v.split("quota_exemption=")[0] + "quota_exemption=<RAND>"
            elif k in ("key", "Policy", "Signature") and method == "POST" and path.endswith("/sis_imports.json"):
                out[k] = "<RAND>"
            elif k == "info" and isinstance(v, (int, float)):
                # Queued/running info is (now - ts) in seconds; allow 1s tolerance
                out[k] = round(float(v))
            else:
                out[k] = normalize_json(v, path, method)
        return out
    return obj

read_cases = [
    # 1. Progress
    ("root_admin_tok", f"/api/v1/progress/{s['p_acct_id']}", None),
    ("root_admin_tok", f"/api/v1/progress/{s['p_done_id']}", None),
    ("root_admin_tok", f"/api/v1/progress/{s['p_queued_res_id']}", None),
    ("root_admin_tok", f"/api/v1/progress/{s['p_cm_id']}", None),
    ("root_admin_tok", f"/api/v1/progress/{s['p_cr_id']}", None),
    ("root_admin_tok", f"/api/v1/progress/{s['p_sb_id']}", None),
    ("outsider_tok", f"/api/v1/progress/{s['p_acct_id']}", None),
    ("outsider_tok", f"/api/v1/progress/{s['p_sb_id']}", None),
    (None, f"/api/v1/progress/{s['p_acct_id']}", None),
    ("root_admin_tok", "/api/v1/progress/9999999", None),

    # 2. Jobs V1
    ("site_admin_tok", "/api/v1/jobs?only=running", None),
    ("site_admin_tok", "/api/v1/jobs?only=tags&flavor=current", None),
    ("site_admin_tok", "/api/v1/jobs?only=tags&flavor=all", None),
    ("site_admin_tok", "/api/v1/jobs?only=jobs&flavor=current", None),
    ("site_admin_tok", "/api/v1/jobs?only=jobs&flavor=future", None),
    ("site_admin_tok", "/api/v1/jobs?only=jobs&flavor=failed", None),
    ("site_admin_tok", f"/api/v1/jobs?only=jobs&flavor=id&q={s['j_q1_id']}", None),
    ("site_admin_tok", "/api/v1/jobs?only=jobs&flavor=strand&q=ok_strand", None),
    ("site_admin_tok", "/api/v1/jobs?only=jobs&flavor=tag&q=Kernel.pp&limit=1&offset=1", None),
    ("site_admin_tok", "/jobs_v1?only=jobs&flavor=current", {"Accept": "application/json"}),
    ("site_admin_tok", f"/api/v1/jobs/{s['j_q1_id']}", None),
    ("site_admin_tok", f"/jobs_v1/{s['j_q1_id']}", {"Accept": "application/json"}),
    ("site_admin_tok", f"/api/v1/jobs/{s['fj1_id']}?flavor=failed", None),
    ("site_admin_tok", "/api/v1/jobs/9999999", None),
    ("root_admin_tok", "/api/v1/jobs?only=jobs", None),
    ("root_admin_tok", f"/api/v1/jobs/{s['j_q1_id']}", None),
    (None, "/api/v1/jobs?only=jobs", None),

    # 3. Jobs V2 reads
    (None, "/api/v1/jobs2/queued/by_tag", None),
    ("root_admin_tok", "/api/v1/jobs2/queued/by_tag", None),
    (None, "/api/v1/jobs2/running", None),
    (None, "/api/v1/jobs2/123", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_tag", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_tag?order=tag", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_tag?order=count", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_tag?per_page=1&page=1", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_tag?per_page=1&page=2", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_strand?order=group", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_strand", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_singleton", None),
    ("site_admin_tok", "/api/v1/jobs2/running/by_tag", None),
    ("site_admin_tok", "/api/v1/jobs2/running/by_strand?order=strand", None),
    ("site_admin_tok", "/api/v1/jobs2/future/by_tag", None),
    ("site_admin_tok", "/api/v1/jobs2/future/by_tag?start_date=2026-11-24T00:00:00Z", None),
    ("site_admin_tok", "/api/v1/jobs2/future/by_strand?order=strand", None),
    ("site_admin_tok", "/api/v1/jobs2/failed/by_tag", None),
    ("site_admin_tok", "/api/v1/jobs2/queued?order=tag", None),
    ("site_admin_tok", "/api/v1/jobs2/queued?tag=Kernel.pp", None),
    ("site_admin_tok", "/api/v1/jobs2/running", None),
    ("site_admin_tok", "/api/v1/jobs2/running?order=strand_singleton", None),
    ("site_admin_tok", "/api/v1/jobs2/future", None),
    ("site_admin_tok", "/api/v1/jobs2/failed", None),
    ("site_admin_tok", "/api/v1/jobs2/failed?end_date=2026-11-23T12:00:00Z", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_tag/search?term=p", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_strand/search?term=strand", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_singleton/search?term=sing", None),
    ("site_admin_tok", "/api/v1/jobs2/running/by_tag/search?term=put", None),
    ("site_admin_tok", "/api/v1/jobs2/future/by_tag/search?term=future", None),
    ("site_admin_tok", "/api/v1/jobs2/failed/by_tag/search?term=ais", None),
    ("site_admin_tok", "/api/v1/jobs2/queued/by_tag/search", None),
    ("site_admin_tok", f"/api/v1/jobs2/{s['j_q1_id']}", None),
    ("site_admin_tok", f"/api/v1/jobs2/{s['j_held_id']}", None),
    ("site_admin_tok", f"/api/v1/jobs2/{s['j_run1_id']}", None),
    ("site_admin_tok", f"/api/v1/jobs2/{s['j_fut1_id']}", None),
    ("site_admin_tok", f"/api/v1/jobs2/{s['fj2_id']}", None),
    ("site_admin_tok", f"/api/v1/jobs2/{s['fj2_orig_id']}", None),
    ("site_admin_tok", "/api/v1/jobs2/9999999", None),
    ("site_admin_tok", "/api/v1/jobs2/throttle/check?term=Throttle.", None),
    ("site_admin_tok", "/api/v1/jobs2/throttle/check?term=Throttle.&shard_id=101", None),
    ("site_admin_tok", "/api/v1/jobs2/throttle/check", None),

    # 4. SIS Imports & SIS Import Errors reads
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports.json", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports?workflow_state[]=imported", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports.json?created_since=2026-11-24T00:00:00Z", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports.json?created_before=2026-11-24T00:00:00Z", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports/importing", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_imported_id']}.json", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_with_atts_id']}.json", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports/9999999.json", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['sub_acc_id']}/sis_imports.json", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['disabled_root_id']}/sis_imports.json", None),
    ("outsider_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports.json", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_imported_id']}/errors", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_imported_id']}/errors?failure=true", None),
    ("root_admin_tok", f"/api/v1/accounts/{s['root_id']}/sis_import_errors", None),

    # 5. SIS API reads
    ("root_admin_tok", f"/api/sis/accounts/{s['sub_acc_id']}/assignments?per_page=2", None),
    ("root_admin_tok", f"/api/sis/accounts/{s['sub_acc_id']}/assignments?per_page=2&page=2", None),
    ("root_admin_tok", f"/api/sis/accounts/{s['sub_acc_id']}/assignments?starts_before=2026-11-23T00:00:00Z", None),
    ("root_admin_tok", f"/api/sis/accounts/{s['sub_acc_id']}/assignments?ends_after=2026-11-23T00:00:00Z", None),
    ("root_admin_tok", "/api/sis/accounts/sis_account_id:sub_sis_1/assignments", None),
    ("root_admin_tok", f"/api/sis/accounts/{s['root_id']}/assignments", None),
    ("outsider_tok", f"/api/sis/accounts/{s['sub_acc_id']}/assignments", None),
    ("root_admin_tok", f"/api/sis/courses/{s['course_pub_id']}/assignments?per_page=2", None),
    ("root_admin_tok", f"/api/sis/courses/{s['course_pub_id']}/assignments?per_page=2&page=2", None),
    ("root_admin_tok", "/api/sis/courses/sis_course_id:c_sis_1/assignments", None),
    ("root_admin_tok", f"/api/sis/courses/{s['course_unpub_id']}/assignments", None),
    ("outsider_tok", f"/api/sis/courses/{s['course_pub_id']}/assignments", None),
]

read_same = read_diffs = 0
for who, path, extra in read_cases:
    for str_ids in [False, True]:
        hdrs = dict(extra or {})
        if str_ids:
            hdrs["Accept"] = "application/json+canvas-string-ids"
        a = req(rails, "GET", path, who, extra=hdrs)
        b = req(rust, "GET", path, who, extra=hdrs)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails={a[0]} rust={b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag rails={a[1].get('etag')} rust={b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
            na, nb = normalize_json(ja, path), normalize_json(jb, path)
            if na != nb:
                problems.append(f"json differs:\n    rails={a[2][:400]!r}\n    rust ={b[2][:400]!r}")
            elif ja == jb and a[2] != b[2]:
                problems.append(f"bytes differ (key order/formatting):\n    rails={a[2][:400]!r}\n    rust ={b[2][:400]!r}")
        except ValueError:
            if a[2] != b[2]:
                problems.append(f"raw body differs: rails={a[2][:200]!r} rust={b[2][:200]!r}")
        if "etag" in b[1]:
            c = req(rust, "GET", path, who, extra={**hdrs, "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                problems.append(f"If-None-Match gave {c[0]}")
        if problems:
            read_diffs += 1
            print(f"READ DIFF {who} {path} str_ids={str_ids}\n  " + "\n  ".join(problems))
        else:
            read_same += 1

write_cases = [
    ("POST", "/api/v1/jobs/batch_update", "site_admin_tok", {"update_action": "hold", "job_ids": [s["j_q1_id"], s["j_q2_id"]]}, None),
    ("POST", "/api/v1/jobs/batch_update", "site_admin_tok", {"update_action": "unhold", "job_ids": [s["j_held_id"]]}, None),
    ("POST", "/api/v1/jobs/batch_update", "site_admin_tok", {"update_action": "destroy", "flavor": "future"}, None),
    ("POST", "/api/v1/jobs/batch_update", "site_admin_tok", {"update_action": "destroy", "flavor": "failed", "job_ids": [s["fj1_id"]]}, None),
    ("POST", "/api/v1/jobs/batch_update", "root_admin_tok", {"update_action": "hold", "job_ids": [s["j_q1_id"]]}, None),
    ("PUT", "/api/v1/jobs2/manage", "site_admin_tok", {"strand": "stuck_strand", "max_concurrent": 5, "priority": 23}, None),
    ("PUT", "/api/v1/jobs2/manage", "view_only_tok", {"strand": "stuck_strand", "max_concurrent": 5}, None),
    ("PUT", "/api/v1/jobs2/manage", "site_admin_tok", {"max_concurrent": 5}, None),
    ("PUT", "/api/v1/jobs2/unstuck?strand=stuck_strand", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck?strand=blocked_strand", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck?strand=ok_strand", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck?strand=nope", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck?singleton=stuck_sing", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck?singleton=blocked_sing", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck?singleton=ok_sing", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck?singleton=nope", "site_admin_tok", None, None),
    ("POST", f"/api/v1/jobs2/{s['fj1_id']}/requeue", "site_admin_tok", None, None),
    ("POST", "/api/v1/jobs2/9999999/requeue", "site_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/throttle?term=Throttle.&shard_id=101&max_concurrent=2", "site_admin_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_created_id']}/abort", "root_admin_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_imported_id']}/abort", "root_admin_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/abort_all_pending", "root_admin_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_imported_id']}/restore_states", "root_admin_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_expired_id']}/restore_states", "root_admin_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_restorable_id']}/restore_states?undelete_only=true&unconclude_only=true", "root_admin_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_restorable_id']}/restore_states", "outsider_tok", None, None),
    ("PUT", f"/api/v1/accounts/{s['root_id']}/sis_imports/{s['sb_restorable_id']}/restore_states", "root_admin_tok", None, None),
    ("PUT", "/api/v1/jobs2/unstuck", "site_admin_tok", None, None),
    ("POST", f"/api/v1/accounts/{s['root_id']}/sis_imports.json?import_type=instructure_csv", "root_admin_tok", b"a,b\n1,2\n", {"Content-Type": "text/csv; charset=ISO-8859-1"}),
    ("POST", f"/api/v1/accounts/{s['root_id']}/sis_imports.json?import_type=instructure_csv", "root_admin_tok", b"user_id,login_id,status\nu1,u1@x.com,active\n", {"Content-Type": "text/csv"}),
    ("POST", f"/api/v1/accounts/{s['root_id']}/sis_imports.json?import_type=instructure_csv", "outsider_tok", b"a,b\n1,2\n", {"Content-Type": "text/csv"}),
    ("POST", f"/api/v1/accounts/{s['root_id']}/sis_imports.json", "root_admin_tok", {"import_type": "instructure_csv", "pre_attachment": {"name": "test_user_1.csv", "size": 159}}, None),
    ("POST", f"/api/v1/accounts/{s['root_id']}/sis_imports.json", "root_admin_tok", {"import_type": "instructure_csv", "attachment": "x", "pre_attachment": {"name": "test.csv"}}, None),
    ("POST", f"/api/v1/accounts/{s['root_id']}/sis_imports.json", "root_admin_tok", {"import_type": "instructure_csv", "batch_mode": "1"}, None),
    ("POST", f"/api/v1/accounts/{s['root_id']}/sis_imports.json", "root_admin_tok",
     b"--sisbound\r\nContent-Disposition: form-data; name=\"import_type\"\r\n\r\ninstructure_csv\r\n"
     b"--sisbound\r\nContent-Disposition: form-data; name=\"override_sis_stickiness\"\r\n\r\n1\r\n"
     b"--sisbound\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"users.csv\"\r\nContent-Type: text/csv\r\n\r\nuser_id,login_id,status\nu2,u2@x.com,active\n\r\n"
     b"--sisbound--\r\n",
     {"Content-Type": "multipart/form-data; boundary=sisbound"}),
]

def run_sh(cmd):
    return subprocess.check_output(cmd, shell=True, text=True).strip()

write_same = write_diffs = 0
for method, path, who, body, extra in write_cases:
    run_sh(restore_cmd)
    a = req(rails, method, path, who, body=body, extra=extra)
    sa = json.loads(run_sh(state_cmd))
    run_sh(restore_cmd)
    b = req(rust, method, path, who, body=body, extra=extra)
    sb = json.loads(run_sh(state_cmd))
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
    if normalize_json(ja, path, method) != normalize_json(jb, path, method):
        problems.append(f"json differs:\n    rails={a[2][:400]!r}\n    rust ={b[2][:400]!r}")
    if sa != sb:
        problems.append(f"db state differs:\n    rails={json.dumps(sa)[:400]}\n    rust ={json.dumps(sb)[:400]}")
    if problems:
        write_diffs += 1
        print(f"WRITE DIFF {method} {path} ({who})\n  " + "\n  ".join(problems))
    else:
        write_same += 1

print(f"READS: {read_same} same, {read_diffs} differ")
print(f"WRITES: {write_same} same, {write_diffs} differ")
sys.exit(1 if (read_diffs or write_diffs) else 0)
