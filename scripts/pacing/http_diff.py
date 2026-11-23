#!/usr/bin/env python3
"""Gate 1 HTTP parity checker for route group `pacing`.
Compares Rails vs Rust on the same DB state across all 8 actions:
- Reads (pace_contexts, course_pacing/new): status, headers, ETag/304, body bytes
- HTML page (courses/:id/course_pacing): status, headers, parsed ENV key-by-key,
  <title>, prefetches script, content div, tabs
- Pure calculation (compress_dates): status, headers, body bytes
- Writes (blackout_dates bulk_update, course_pacing create/update/destroy):
  runs each write against Rails and Rust on freshly seeded identical DB states
  and compares response JSON (normalizing IDs/timestamps) + final DB rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON SEED_CMD DB_NAME
"""
import json, re, subprocess, sys, urllib.error, urllib.request

rails, rust, setup_path, seed_cmd, db_name = sys.argv[1:6]
setup = json.load(open(setup_path))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]
FROZEN_NOW = "2026-05-04T12:00:00.000000Z"


def req(base, method, path, auth=None, body=None, extra=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": FROZEN_NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(setup["root_id"]),
        "X-Canvas-Test-Forgery": "0",
    }
    if auth == "teacher":
        h["Authorization"] = "Bearer " + setup["teacher_token"]
    elif auth == "student":
        h["Authorization"] = "Bearer " + setup["student_token"]
    elif auth == "teacher_session":
        h["X-Canvas-Test-Pseudonym"] = str(setup["teacher_pseudonym_id"])
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    h.update(extra or {})
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()


def reseed():
    out = subprocess.check_output(seed_cmd, shell=True, text=True)
    # Last line is JSON
    data = json.loads(out.strip().splitlines()[-1])
    setup.clear()
    setup.update(data)


def psql_json(sql):
    cmd = [
        "docker", "compose", "exec", "-T", "postgres",
        "psql", "-U", "postgres", "-d", db_name, "-tA", "-c",
        f"SELECT COALESCE(json_agg(t), '[]'::json) FROM ({sql}) t",
    ]
    out = subprocess.check_output(cmd, text=True).strip()
    return json.loads(out)


def normalize_write_obj(obj):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("id", "created_at", "updated_at", "course_pace_id"):
                out[k] = "<NORM>" if v is not None else None
            else:
                out[k] = normalize_write_obj(v)
        return out
    if isinstance(obj, list):
        return [normalize_write_obj(x) for x in obj]
    return obj


# --- 1. JSON READS & COMPRESS_DATES ---
s = setup
read_cases = [
    # pace_contexts_api#index
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=course", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=section&page=1&per_page=10&sort=name&order=asc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=section&page=2&per_page=10&sort=name&order=asc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=section&page=1&per_page=10&sort=name&order=desc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=section&page=1&per_page=10&search_term=Section+01&sort=name&order=asc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=section&contexts=%5B{s['c1_sec_a']},{s['c1_sec_b']}%5D", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=student_enrollment&page=1&per_page=10&sort=name&order=asc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=student_enrollment&page=2&per_page=2&sort=name&order=asc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=student_enrollment&page=1&per_page=10&sort=name&order=desc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=student_enrollment&page=1&per_page=10&search_term=Jessi&sort=name&order=asc", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c2']}/pace_contexts?type=course", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=bogus", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c3_disabled']}/pace_contexts?type=course", "teacher", None),
    ("GET", f"/api/v1/courses/999999/pace_contexts?type=course", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=course", "student", None),
    ("GET", f"/api/v1/courses/{s['c1']}/pace_contexts?type=course", None, None),
    # course_paces#new
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new?course_section_id={s['c1_sec_a']}", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new?course_section_id={s['c1_sec_b']}", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new?enrollment_id={s['c1_enr1']}", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new?enrollment_id={s['c1_enr2']}", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new?enrollment_id={s['c1_enr3']}", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c2']}/course_pacing/new", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c2']}/course_pacing/new?course_section_id={s['c2_sec']}", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c2']}/course_pacing/new?enrollment_id={s['c2_enr']}", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c3_disabled']}/course_pacing/new", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new?course_section_id=999999", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new?enrollment_id=999999", "teacher", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new", "student", None),
    ("GET", f"/api/v1/courses/{s['c1']}/course_pacing/new", None, None),
    # course_paces#compress_dates
    (
        "POST",
        f"/api/v1/courses/{s['c2']}/course_pacing/compress_dates",
        "teacher",
        {
            "course_pace": {
                "start_date": "2026-05-04",
                "end_date": "2026-05-14",
                "exclude_weekends": True,
                "selected_days_to_skip": ["sat", "sun"],
                "context_type": "Course",
                "context_id": s["c2"],
                "course_pace_module_items_attributes": [
                    {"duration": 15, "module_item_id": s["c2_t1"]},
                    {"duration": 5, "module_item_id": s["c2_t2"]},
                ],
            },
            "blackout_dates": [
                {"event_title": "Mid Break", "start_date": "2026-05-06", "end_date": "2026-05-07"}
            ],
        },
    ),
    (
        "POST",
        f"/api/v1/courses/{s['c1']}/course_pacing/compress_dates",
        "teacher",
        {
            "course_pace": {
                "start_date": "2026-05-04",
                "end_date": "2026-05-20",
                "exclude_weekends": False,
                "selected_days_to_skip": [],
                "context_type": "Course",
                "context_id": s["c1"],
                "course_pace_module_items_attributes": [
                    {"duration": 10, "module_item_id": s["c1_tag1"]},
                    {"duration": 8, "module_item_id": s["c1_tag2"]},
                    {"duration": 12, "module_item_id": s["c1_tag3"]},
                ],
            }
        },
    ),
    (
        "POST",
        f"/api/v1/courses/{s['c2']}/course_pacing/compress_dates",
        "teacher",
        {
            "course_pace": {
                "start_date": "2026-05-14",
                "end_date": "2026-05-04",
                "exclude_weekends": True,
                "context_type": "Course",
                "context_id": s["c2"],
                "course_pace_module_items_attributes": [
                    {"duration": 5, "module_item_id": s["c2_t1"]},
                ],
            }
        },
    ),
]

read_same = read_diff = 0
status_counts = {}
for method, path, auth, body in read_cases:
    extras = [{"Accept": "application/json"}, {"Accept": "application/json+canvas-string-ids"}]
    for extra in extras:
        a = req(rails, method, path, auth, body, extra)
        b = req(rust, method, path, auth, body, extra)
        status_counts[b[0]] = status_counts.get(b[0], 0) + 1
        problems = []
        if auth is not None and a[0] == 401 and b[0] == 401:
            problems.append("both returned 401 despite auth! check seed token")
        if a[0] != b[0]:
            problems.append(f"status rails {a[0]} rust {b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
        if a[2] != b[2]:
            problems.append(f"body differs:\n    rails {a[2][:400]!r}\n    rust  {b[2][:400]!r}")
        if method == "GET" and "etag" in b[1]:
            c = req(rust, "GET", path, auth, None, {**extra, "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                problems.append(f"rust If-None-Match gave {c[0]}")
        if problems:
            read_diff += 1
            print(f"READ DIFF {method} {path} ({auth}) {extra}\n  " + "\n  ".join(problems))
        else:
            read_same += 1

print(f"READS/CALC: {read_same} same, {read_diff} differ (statuses: {sorted(status_counts.items())})")

# --- 2. HTML PAGE PARITY (course_paces#index) ---
def extract_env(html_bytes):
    text = html_bytes.decode("utf-8", errors="replace")
    m = re.search(r"ENV = (\{.*?\});\n", text, re.S)
    return json.loads(m.group(1)) if m else None


def extract_title(html_bytes):
    m = re.search(r"<title>(.*?)</title>", html_bytes.decode("utf-8", errors="replace"))
    return m.group(1) if m else None


def extract_prefetch(html_bytes):
    m = re.search(r"\(window\.prefetched_xhrs = .*?\n", html_bytes.decode("utf-8", errors="replace"))
    return m.group(0).strip() if m else None


html_same = html_diff = 0
for cid in [s["c1"], s["c2"]]:
    path = f"/courses/{cid}/course_pacing"
    extra = {"Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"}
    a = req(rails, "GET", path, "teacher_session", None, extra)
    b = req(rust, "GET", path, "teacher_session", None, extra)
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in ["content-type", "cache-control", "pragma", "x-canvas-user-id"]:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    ta, tb = extract_title(a[2]), extract_title(b[2])
    if ta != tb:
        problems.append(f"title: rails {ta!r} rust {tb!r}")
    pa, pb = extract_prefetch(a[2]), extract_prefetch(b[2])
    if pa != pb:
        problems.append(f"prefetch:\n    rails {pa!r}\n    rust  {pb!r}")
    ea, eb = extract_env(a[2]), extract_env(b[2])
    if ea != eb:
        if ea is None or eb is None:
            problems.append(f"ENV missing: rails={ea is not None} rust={eb is not None}")
        else:
            all_keys = sorted(set(ea.keys()) | set(eb.keys()))
            for k in all_keys:
                if ea.get(k) != eb.get(k):
                    problems.append(
                        f"ENV.{k}:\n    rails {json.dumps(ea.get(k))[:260]}\n    rust  {json.dumps(eb.get(k))[:260]}"
                    )
    if b'<div id="course_paces"></div>' not in b[2]:
        problems.append("missing #course_paces div")
    if problems:
        html_diff += 1
        print(f"HTML DIFF GET {path}\n  " + "\n  ".join(problems))
    else:
        html_same += 1

print(f"HTML: {html_same} same, {html_diff} differ")

# --- 3. WRITES PARITY (fresh DB per run) ---
def run_write_case(name, build_call, db_sql):
    reseed()
    method, path, auth, body = build_call(setup)
    ra = req(rails, method, path, auth, body, {"Accept": "application/json"})
    dba = psql_json(db_sql(setup))

    reseed()
    method, path, auth, body = build_call(setup)
    rb = req(rust, method, path, auth, body, {"Accept": "application/json"})
    dbb = psql_json(db_sql(setup))

    problems = []
    if auth is not None and ra[0] == 401 and rb[0] == 401:
        problems.append("both returned 401 despite auth! check seed token")
    if ra[0] != rb[0]:
        problems.append(f"status rails {ra[0]} rust {rb[0]}")
    ja = normalize_write_obj(json.loads(ra[2] or b"null"))
    jb = normalize_write_obj(json.loads(rb[2] or b"null"))
    if ja != jb:
        problems.append(f"response differs:\n    rails {json.dumps(ja)[:350]}\n    rust  {json.dumps(jb)[:350]}")
    ndba = normalize_write_obj(dba)
    ndbb = normalize_write_obj(dbb)
    if ndba != ndbb:
        problems.append(f"db differs:\n    rails {json.dumps(ndba)[:350]}\n    rust  {json.dumps(ndbb)[:350]}")
    if problems:
        print(f"WRITE DIFF {name}\n  " + "\n  ".join(problems))
        return False
    return True


write_cases = [
    (
        "blackout_dates bulk_update (update + create)",
        lambda s: (
            "PUT",
            f"/api/v1/courses/{s['c1']}/blackout_dates",
            "teacher",
            {
                "blackout_dates": [
                    {"id": s["c1_bd1"], "event_title": "Spring Break Renamed", "start_date": "2026-05-06", "end_date": "2026-05-08"},
                    {"event_title": "Fall Break", "start_date": "2026-05-18", "end_date": "2026-05-19"},
                ]
            },
        ),
        lambda s: f"SELECT context_type, context_id, start_date, end_date, event_title, root_account_id FROM blackout_dates WHERE context_id = {s['c1']} ORDER BY start_date, event_title",
    ),
    (
        "blackout_dates bulk_update (clear all)",
        lambda s: ("PUT", f"/api/v1/courses/{s['c1']}/blackout_dates", "teacher", {"blackout_dates": []}),
        lambda s: f"SELECT context_type, context_id, start_date, end_date, event_title FROM blackout_dates WHERE context_id = {s['c1']}",
    ),
    (
        "course_pacing create draft",
        lambda s: (
            "POST",
            f"/api/v1/courses/{s['c2']}/course_pacing",
            "teacher",
            {
                "course_pace": {
                    "workflow_state": "unpublished",
                    "exclude_weekends": True,
                    "selected_days_to_skip": ["sat", "sun"],
                    "context_type": "Course",
                    "context_id": s["c2"],
                    "course_pace_module_items_attributes": [
                        {"duration": 2, "module_item_id": s["c2_t1"]},
                        {"duration": 3, "module_item_id": s["c2_t2"]},
                    ],
                }
            },
        ),
        lambda s: f"SELECT course_id, course_section_id, user_id, workflow_state, exclude_weekends, hard_end_dates, selected_days_to_skip FROM course_paces WHERE course_id = {s['c2']} ORDER BY id",
    ),
    (
        "course_pacing update draft",
        lambda s: (
            "PUT",
            f"/api/v1/courses/{s['c4_draft']}/course_pacing/{s['c4_draft_pace']}",
            "teacher",
            {
                "course_pace": {
                    "workflow_state": "unpublished",
                    "exclude_weekends": False,
                    "selected_days_to_skip": [],
                    "hard_end_dates": True,
                    "end_date": "2026-05-20",
                    "course_pace_module_items_attributes": [
                        {"id": s["c4_pi1"], "duration": 4, "module_item_id": s["c4_t1"]},
                        {"id": s["c4_pi2"], "duration": 6, "module_item_id": s["c4_t2"]},
                    ],
                }
            },
        ),
        lambda s: f"SELECT course_id, workflow_state, exclude_weekends, hard_end_dates, end_date, selected_days_to_skip, (SELECT json_agg(json_build_object('mi', module_item_id, 'd', duration) ORDER BY module_item_id) FROM course_pace_module_items WHERE course_pace_id = {s['c4_draft_pace']}) AS items FROM course_paces WHERE id = {s['c4_draft_pace']}",
    ),
    (
        "course_pacing destroy primary published (422)",
        lambda s: ("DELETE", f"/api/v1/courses/{s['c1']}/course_pacing/{s['c1_primary_pace']}", "teacher", None),
        lambda s: f"SELECT id, workflow_state FROM course_paces WHERE id = {s['c1_primary_pace']}",
    ),
    (
        "course_pacing destroy published empty section pace",
        lambda s: ("DELETE", f"/api/v1/courses/{s['c1']}/course_pacing/{s['c1_empty_sec_pace']}", "teacher", None),
        lambda s: f"SELECT workflow_state, (SELECT COUNT(*) FROM course_pace_module_items WHERE course_pace_id = {s['c1_empty_sec_pace']}) AS item_count FROM course_paces WHERE id = {s['c1_empty_sec_pace']}",
    ),
]

write_same = write_diff = 0
for name, build_call, db_sql in write_cases:
    if run_write_case(name, build_call, db_sql):
        write_same += 1
    else:
        write_diff += 1

print(f"WRITES: {write_same} same, {write_diff} differ")
sys.exit(1 if (read_diff or html_diff or write_diff) else 0)
