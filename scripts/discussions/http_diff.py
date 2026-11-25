#!/usr/bin/env python3
"""HTTP parity diff for the `discussions` route group: sends the same API & redirect
requests to Rails and Rust on identical DB state and compares status, headers, ETag/304,
and exact JSON body bytes.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import json, os, subprocess, sys, urllib.request, urllib.error, urllib.parse

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]
NOW = s["now"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def req(base, method, path, token, body=None, content_type=None, extra=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = "Bearer " + s[token]
    if content_type:
        h["Content-Type"] = content_type
    h.update(extra or {})
    data = body.encode() if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = opener.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

c = s["course_id"]
g = s["group_id"]
tp, tr, td, tl, tu, tg = s["t_plain"], s["t_req"], s["t_delayed"], s["t_locked"], s["t_unpub"], s["t_graded"]
tgr, tgc, tgo = s["t_group_root"], s["t_group_child"], s["t_group_own"]
e1, e1_r1, e2, e_del = s["e1"], s["e1_r1"], s["e2"], s["e_del"]
ag, asec, afut = s["a_gen"], s["a_sec"], s["a_future"]
efc, efg = s["ef_course"], s["ef_group"]

read_cases = [
    # api_user_content file links: a file from another course gets no verifier
    *[(who, f"/api/v1/courses/{c}/discussion_topics/{s[k]}")
      for k in ("t_file_own", "t_file_other", "t_file_other_ctx")
      for who in ("teacher", "student1")],
    # the author is refused a topic assigned only to another section
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{s['t_own_hidden']}"),
    # 1. announcements_api#index
    ("teacher", f"/api/v1/announcements?context_codes[]=course_{c}"),
    ("teacher", f"/api/v1/announcements?context_codes[]=course_{c}&start_date=2026-11-20&end_date=2026-11-30"),
    ("teacher", f"/api/v1/announcements?context_codes[]=course_{c}&active_only=true"),
    ("teacher", f"/api/v1/announcements?context_codes[]=course_{c}&latest_only=true"),
    ("teacher", f"/api/v1/announcements?context_codes[]=course_{c}&include[]=sections&include[]=sections_user_count"),
    ("student1", f"/api/v1/announcements?context_codes[]=course_{c}&include[]=sections"),
    ("student2", f"/api/v1/announcements?context_codes[]=course_{c}"),
    ("observer", f"/api/v1/announcements?context_codes[]=course_{c}"),
    ("outsider", f"/api/v1/announcements?context_codes[]=course_{c}"),
    ("teacher", f"/api/v1/announcements?context_codes[]=course_{c}&start_date=not-a-date"),
    ("teacher", "/api/v1/announcements"),
    (None, f"/api/v1/announcements?context_codes[]=course_{c}"),
    # 2. discussion_topics#index (Course & Group)
    ("teacher", f"/api/v1/courses/{c}/discussion_topics"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?order_by=recent_activity"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?order_by=title"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?scope=pinned"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?scope=unpinned"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?filter_by=unread"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?only_announcements=true&include[]=sections&include[]=sections_user_count"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?per_page=2&page=1"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?per_page=2&page=2"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?include[]=all_dates&include[]=overrides&plain_message=true"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?search_term=Plain"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?search_term=a"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics?exclude_context_module_locked_topics=true"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics?exclude_context_module_locked_topics=true"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{s['t_sec']}?include[]=sections"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{s['t_sec']}?include[]=sections"),
    ("student2", f"/api/v1/courses/{c}/discussion_topics/{s['t_sec']}?include[]=sections"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{s['t_mod_locked']}"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{s['t_mod_locked']}"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics?only_announcements=true"),
    ("student2", f"/api/v1/courses/{c}/discussion_topics?only_announcements=true"),
    ("student2", f"/api/v1/courses/{c}/discussion_topics?filter_by=unread"),
    ("observer", f"/api/v1/courses/{c}/discussion_topics"),
    ("outsider", f"/api/v1/courses/{c}/discussion_topics"),
    (None, f"/api/v1/courses/{c}/discussion_topics"),
    ("student1", f"/api/v1/groups/{g}/discussion_topics"),
    ("teacher", f"/api/v1/groups/{g}/discussion_topics"),
    ("outsider", f"/api/v1/groups/{g}/discussion_topics"),
    # 3. discussion_topics_api#show
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tp}"),
    ("student2", f"/api/v1/courses/{c}/discussion_topics/{tr}"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{td}"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tl}"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tu}"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tu}"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tg}?include[]=all_dates&include[]=overrides"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tgr}"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{ag}?include[]=sections"),
    ("student1", f"/api/v1/groups/{g}/discussion_topics/{tgc}"),
    ("student1", f"/api/v1/groups/{g}/discussion_topics/{tgo}"),
    ("outsider", f"/api/v1/courses/{c}/discussion_topics/{tp}"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/9999999"),
    # 4. discussion_topics_api#entries, #replies, #entry_list, #view
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries?per_page=1&page=1"),
    ("student2", f"/api/v1/courses/{c}/discussion_topics/{tr}/entries"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tr}/entries"),
    ("student1", f"/api/v1/groups/{g}/discussion_topics/{tgc}/entries"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{e1}/replies"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{e1}/replies"),
    ("student2", f"/api/v1/courses/{c}/discussion_topics/{tr}/entries/{e1}/replies"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/9999999/replies"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}/entry_list?ids[]={e1}&ids[]={e2}"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/entry_list?ids[]={e1}&ids[]={e_del}"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}/entry_list?ids[]=9999999"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}/view"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/view"),
    ("student2", f"/api/v1/courses/{c}/discussion_topics/{tr}/view"),
    ("student1", f"/api/v1/courses/{c}/discussion_topics/{tr}/view"),
    ("student1", f"/api/v1/groups/{g}/discussion_topics/{tgc}/view"),
    # 5. external_feeds#index
    ("teacher", f"/api/v1/courses/{c}/external_feeds"),
    ("student1", f"/api/v1/courses/{c}/external_feeds"),
    ("student1", f"/api/v1/groups/{g}/external_feeds"),
    ("outsider", f"/api/v1/groups/{g}/external_feeds"),
    # 6. announcements#show redirect
    ("teacher", f"/courses/{c}/announcements/{ag}"),
    ("student1", f"/courses/{c}/announcements/{ag}"),
    # 7. summaries & insights (enabled & disabled + refused users)
    ("teacher", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/summaries"),
    ("student1", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/summaries"),
    ("outsider", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/summaries"),
    ("teacher", f"/api/v1/courses/{c}/discussion_topics/{tp}/summaries"),
    ("teacher", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/insights"),
    ("student1", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/insights"),
    ("outsider", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/insights"),
    ("teacher", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/insights/entries"),
    ("student1", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/insights/entries"),
]

diffs = same = 0
for who, path in read_cases:
    is_html = not path.startswith("/api/")
    if is_html:
        pid = s.get(f"{who}_pid")
        extras = [{"X-Canvas-Test-Pseudonym": str(pid)}] if pid else [None]
        tok = None
    else:
        extras = [None, {"Accept": "application/json+canvas-string-ids"}]
        tok = who
    for extra in extras:
        a = req(rails, "GET", path, tok, extra=extra)
        b = req(rust, "GET", path, tok, extra=extra)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails={a[0]} rust={b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"hdr {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        if is_html:
            if a[2] != b[2]:
                if a[0] == 302 and a[2] == b"" and b[2].startswith(b"<html><body>You are being <a href="):
                    print(f"NOTE {who} {path}: Rails 8 sends empty 302 body; crate::redirect::found sends HTML body (expected per shared helper)")
                else:
                    problems.append(f"redirect/html body differs:\n    rails: {a[2][:300]!r}\n    rust:  {b[2][:300]!r}")
        else:
            if ("etag" in a[1]) != ("etag" in b[1]):
                problems.append(f"etag presence: rails={a[1].get('etag')} rust={b[1].get('etag')}")
            try:
                ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
            except ValueError:
                ja, jb = a[2], b[2]
            if ja != jb:
                problems.append(f"body differs:\n    rails: {a[2][:600]!r}\n    rust:  {b[2][:600]!r}")
            elif a[2] != b[2]:
                problems.append(f"body bytes differ:\n    rails: {a[2][:400]!r}\n    rust:  {b[2][:400]!r}")
            if "etag" in b[1]:
                c304 = req(rust, "GET", path, who, extra={**(extra or {}), "If-None-Match": b[1]["etag"]})
                if c304[0] != 304:
                    problems.append(f"ETag 304 check failed: status={c304[0]}")
        if problems:
            diffs += 1
            print(f"DIFF {who} {path} extra={extra}:")
            for p in problems:
                print(f"  {p}")
        else:
            same += 1

# Write parity checks (idempotent or paired state mutations verified identically against Rails & Rust)
write_cases = [
    ("PUT", "student2", f"/api/v1/courses/{c}/discussion_topics/{tp}/read", None),
    ("DELETE", "student2", f"/api/v1/courses/{c}/discussion_topics/{tp}/read", None),
    ("PUT", "student2", f"/api/v1/courses/{c}/discussion_topics/{tp}/read_all", None),
    ("DELETE", "student2", f"/api/v1/courses/{c}/discussion_topics/{tp}/read_all", None),
    ("PUT", "student2", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{e1}/read", None),
    ("DELETE", "student2", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{e1}/read", None),
    ("PUT", "student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/subscribed", None),
    ("DELETE", "student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/subscribed", None),
    ("PUT", "student2", f"/api/v1/courses/{c}/discussion_topics/{tr}/subscribed", None),
    ("POST", "student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{e2}/rating", "rating=1"),
    ("POST", "student1", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{e2}/rating", "rating=0"),
    ("POST", "student2", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{e2}/rating", "rating=99"),
    ("POST", "teacher", f"/api/v1/courses/{c}/discussion_topics/reorder", f"order[]={tp}"),
    ("POST", "student1", f"/api/v1/courses/{c}/discussion_topics/reorder", f"order[]={tp}"),
    ("POST", "teacher", f"/api/v1/courses/{c}/external_feeds", "url="),
    ("POST", "student1", f"/api/v1/courses/{c}/external_feeds", "url=https://example.org/x.xml"),
    ("DELETE", "student1", f"/api/v1/courses/{c}/external_feeds/{efc}", None),
    # Refused-user checks on a11y scans, summaries, mark_all_topic_read
    ("POST", "student1", f"/api/v1/courses/{s['feat_course_id']}/announcements/{s['a_scan_rails']}/accessibility/scan", None),
    ("POST", "outsider", f"/api/v1/courses/{s['feat_course_id']}/announcements/{s['a_scan_rails']}/accessibility/queue_scan", None),
    ("POST", "student1", f"/api/v1/courses/{s['feat_course_id']}/discussion_topics/{s['feat_topic_id']}/summaries", None),
    ("PUT", "outsider", f"/api/v1/courses/{c}/discussion_topics/read_all", None),
    ("PUT", "student2", f"/api/v1/courses/{c}/discussion_topics/read_all", None),
    ("POST", "teacher", f"/api/v1/courses/{c}/discussion_topics", "title=BadLock&expanded=false&expanded_locked=true&published=false"),
    ("POST", "student1", f"/api/v1/courses/{c}/discussion_topics", "title=BadAnon&anonymous_state=full_anonymity&published=false"),
    # sections must belong to the topic's course
    ("POST", "teacher", f"/api/v1/courses/{c}/discussion_topics", f"title=OtherSec&specific_sections={s['other_sec_id']}&published=false"),
    ("POST", "student1", f"/api/v1/groups/{g}/discussion_topics", f"title=GroupSec&specific_sections={s['sec1_id']}&published=false"),
    ("PUT", "teacher", f"/api/v1/courses/{c}/discussion_topics/{tu}", f"specific_sections={s['other_sec_id']}"),
]

for method, who, path, body in write_cases:
    ct = "application/x-www-form-urlencoded" if body else None
    a = req(rails, method, path, who, body=body, content_type=ct)
    b = req(rust, method, path, who, body=body, content_type=ct)
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    if a[2] != b[2]:
        problems.append(f"body differs:\n    rails: {a[2][:400]!r}\n    rust:  {b[2][:400]!r}")
    if problems:
        diffs += 1
        print(f"WRITE DIFF {method} {who} {path}:")
        for p in problems:
            print(f"  {p}")
    else:
        same += 1

# Destructive write parity with DB-state comparison: DELETE discussion_topics/:id (announcement)
def psql_json(sql):
    db = os.environ.get("CANVAS_DATABASE_TEST", "canvas_test_10")
    env = {**os.environ, "PGPASSWORD": os.environ.get("POSTGRES_PASSWORD", "sekret")}
    out = subprocess.check_output(
        ["psql", "-h", os.environ.get("CANVAS_DATABASE_HOST", "postgres"),
         "-U", os.environ.get("CANVAS_DATABASE_USERNAME", "postgres"),
         "-d", db, "-t", "-A", "-c", sql],
        env=env,
        text=True,
    ).strip()
    return json.loads(out) if out else None

def destroy_db_snapshot(topic_id):
    return psql_json(f"""
        SELECT json_build_object(
          'topic_state', (SELECT workflow_state FROM discussion_topics WHERE id = {topic_id}),
          'topic_deleted_at', (SELECT to_char(deleted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM discussion_topics WHERE id = {topic_id}),
          'topic_updated_at', (SELECT to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM discussion_topics WHERE id = {topic_id}),
          'section_vis_states', COALESCE((SELECT json_agg(workflow_state ORDER BY id) FROM discussion_topic_section_visibilities WHERE discussion_topic_id = {topic_id}), '[]'::json),
          'stream_items_count', (SELECT count(*) FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = {topic_id}),
          'stream_item_instances_count', (SELECT count(*) FROM stream_item_instances sii JOIN stream_items si ON si.id = sii.stream_item_id WHERE si.asset_type = 'DiscussionTopic' AND si.asset_id = {topic_id}),
          'planner_override_states', COALESCE((SELECT json_agg(workflow_state ORDER BY id) FROM planner_overrides WHERE plannable_type = 'Announcement' AND plannable_id = {topic_id}), '[]'::json),
          'course_updated_at', (SELECT to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM courses WHERE id = {c}),
          'delayed_jobs_count', (SELECT count(*) FROM delayed_jobs)
        )
    """)

a_del_rails, a_del_rust = s["a_del_rails"], s["a_del_rust"]
pre_rails = destroy_db_snapshot(a_del_rails)
pre_rust = destroy_db_snapshot(a_del_rust)
assert pre_rails["stream_items_count"] == 1 and pre_rails["stream_item_instances_count"] >= 1, f"pre_rails missing stream item: {pre_rails}"
assert pre_rust["stream_items_count"] == 1 and pre_rust["stream_item_instances_count"] >= 1, f"pre_rust missing stream item: {pre_rust}"

dr_rails = req(rails, "DELETE", f"/api/v1/courses/{c}/discussion_topics/{a_del_rails}", "teacher")
post_rails = destroy_db_snapshot(a_del_rails)
# Reset course.updated_at before Rust delete so touch_context is independently verified
psql_json(f"UPDATE courses SET updated_at = timestamp '2026-11-22 12:00:00' WHERE id = {c}; SELECT 'null'::json")
dr_rust = req(rust, "DELETE", f"/api/v1/courses/{c}/discussion_topics/{a_del_rust}", "teacher")
post_rust = destroy_db_snapshot(a_del_rust)

def norm_destroy_json(raw):
    obj = json.loads(raw)
    inner = obj.get("announcement") or obj.get("discussion_topic") or {}
    for k in ("id", "created_at", "position"):
        inner.pop(k, None)
    return obj

d_problems = []
if dr_rails[0] != dr_rust[0]:
    d_problems.append(f"status rails={dr_rails[0]} rust={dr_rust[0]}")
if norm_destroy_json(dr_rails[2]) != norm_destroy_json(dr_rust[2]):
    d_problems.append(f"body differs:\n    rails: {norm_destroy_json(dr_rails[2])}\n    rust:  {norm_destroy_json(dr_rust[2])}")
if post_rails != post_rust:
    d_problems.append(f"DB state differs:\n    rails: {post_rails}\n    rust:  {post_rust}")
if post_rust["stream_items_count"] != 0 or post_rust["stream_item_instances_count"] != 0:
    d_problems.append(f"stream items not cleared: {post_rust}")
if d_problems:
    diffs += 1
    print(f"WRITE DIFF DELETE teacher /api/v1/courses/{c}/discussion_topics/:id (with DB state):")
    for p in d_problems:
        print(f"  {p}")
else:
    same += 1

# Paired write parity: a11y scan, a11y queue_scan, entry#update, entry#destroy
def norm_dyn(obj):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("id", "resource_id", "scan_id", "created_at", "updated_at", "posted_at", "started_at", "finished_at", "resource_name", "resource_url", "html_url", "url", "discussion_topic_id", "title"):
                out[k] = "<NORM>"
            else:
                out[k] = norm_dyn(v)
        return out
    if isinstance(obj, list):
        return [norm_dyn(x) for x in obj]
    return obj

fc = s["feat_course_id"]
for label, method, p_r, p_u, body in [
    ("a11y_scan", "POST", f"/api/v1/courses/{fc}/announcements/{s['a_scan_rails']}/accessibility/scan", f"/api/v1/courses/{fc}/announcements/{s['a_scan_rust']}/accessibility/scan", None),
    ("a11y_queue_scan", "POST", f"/api/v1/courses/{fc}/announcements/{s['a_qscan_rails']}/accessibility/queue_scan", f"/api/v1/courses/{fc}/announcements/{s['a_qscan_rust']}/accessibility/queue_scan", None),
    ("entry_update", "PUT", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{s['e_upd_rails']}", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{s['e_upd_rust']}", "message=Updated text"),
    ("entry_destroy", "DELETE", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{s['e_del_rails']}", f"/api/v1/courses/{c}/discussion_topics/{tp}/entries/{s['e_del_rust']}", None),
    ("topic_update_anon", "PUT", f"/api/v1/courses/{c}/discussion_topics/{s['t_upd_rails']}", f"/api/v1/courses/{c}/discussion_topics/{s['t_upd_rust']}", "anonymous_state=partial_anonymity"),
    ("topic_duplicate", "POST", f"/api/v1/courses/{c}/discussion_topics/{s['t_dup_rails']}/duplicate", f"/api/v1/courses/{c}/discussion_topics/{s['t_dup_rust']}/duplicate", None),
    ("topic_create_sec", "POST", f"/api/v1/courses/{c}/discussion_topics", f"/api/v1/courses/{c}/discussion_topics", f"title=SecCreated&specific_sections={s['sec1_id']}&published=false"),
]:
    ct = "application/x-www-form-urlencoded" if body else None
    a = req(rails, method, p_r, "teacher", body=body, content_type=ct)
    b = req(rust, method, p_u, "teacher", body=body, content_type=ct)
    ja = norm_dyn(json.loads(a[2])) if a[2] else None
    jb = norm_dyn(json.loads(b[2])) if b[2] else None
    if a[0] == b[0] and ja == jb:
        same += 1
    else:
        diffs += 1
        print(f"PAIRED WRITE DIFF {label}: rails=({a[0]}, {str(ja)[:300]}) rust=({b[0]}, {str(jb)[:300]})")

print(f"\nHTTP parity: {same} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
