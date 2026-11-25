#!/usr/bin/env python3
"""Comprehensive HTTP parity gate for the `assignments` route group (reads + writes).
Usage: http_diff.py RAILS_URL RUST_URL WORLD_JSON FIXTURES_JSON DB"""
import datetime, json, random, re, subprocess, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
world = json.load(open(sys.argv[3]))
fx = json.load(open(sys.argv[4]))
db = sys.argv[5]

HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]
R = random.Random(4242)
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect())

def sql(q):
    out = subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", db, "-Atc", q],
        check=True, capture_output=True, text=True
    ).stdout
    return [line.split("|") for line in out.splitlines() if line]

default = sql("SELECT value FROM settings WHERE name = 'default_account_id'")[0][0]
logins = dict(sql(f"""SELECT DISTINCT ON (user_id) user_id, id FROM pseudonyms
                      WHERE account_id = {default} AND workflow_state = 'active' ORDER BY user_id, id"""))
admins = [u for (u,) in sql("SELECT DISTINCT user_id FROM account_users WHERE workflow_state = 'active'")]
enrolled = {}
for c, u in sql("SELECT course_id, user_id FROM enrollments WHERE workflow_state = 'active' ORDER BY id"):
    enrolled.setdefault(c, []).append(u)
asgs_by_course = {}
for c, a in sql("SELECT context_id, id FROM assignments WHERE type = 'Assignment' AND workflow_state <> 'deleted' ORDER BY id"):
    asgs_by_course.setdefault(c, []).append(a)
groups_by_course = {}
for c, g in sql("SELECT context_id, id FROM assignment_groups WHERE workflow_state <> 'deleted' ORDER BY position, id"):
    groups_by_course.setdefault(c, []).append(g)
ovs_by_asg = {}
for a, o, st, sid in sql("SELECT assignment_id, id, set_type, set_id FROM assignment_overrides WHERE assignment_id IS NOT NULL AND workflow_state = 'active' ORDER BY id"):
    ovs_by_asg.setdefault(a, []).append((o, st, sid))

def send(base, method, path, pseudonym=None, token=None, string_ids=False, json_body=None, form_body=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "Accept": "application/json+canvas-string-ids" if string_ids else "application/json",
    }
    if pseudonym is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    elif token is not None:
        h["Authorization"] = "Bearer " + token
    data = None
    if json_body is not None:
        data = json.dumps(json_body).encode("utf-8")
        h["Content-Type"] = "application/json"
    elif form_body is not None:
        data = form_body.encode("utf-8")
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = OPENER.open(req)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()

def normalize_read_body(status, body):
    """Allowed normalizations:
    1. Rails 500 error_report_id (when proxied to Rails).
    2. assignment_visibility list order (Rails SQL UNION without ORDER BY)."""
    if status == 500:
        try:
            obj = json.loads(body)
            if isinstance(obj, dict) and "error_report_id" in obj:
                obj["error_report_id"] = 0
                return json.dumps(obj, sort_keys=False).encode()
        except Exception:
            pass
    if b'"assignment_visibility":[' in body or b'"checkpoints":[' in body:
        try:
            def norm(v):
                if isinstance(v, list):
                    return [norm(x) for x in v]
                if isinstance(v, dict):
                    out = {}
                    for k, val in v.items():
                        if k == "assignment_visibility" and isinstance(val, list):
                            out[k] = sorted(val)
                        elif k == "checkpoints" and isinstance(val, list):
                            out[k] = sorted([norm(x) for x in val], key=lambda item: str(item.get("tag", "")) if isinstance(item, dict) else str(item))
                        else:
                            out[k] = norm(val)
                    return out
                return v
            return json.dumps(norm(json.loads(body)), separators=(",", ":")).encode()
        except Exception:
            pass
    return body

def compare_read(a, b):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if a[0] == 200 and ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
    if normalize_read_body(a[0], a[2]) != normalize_read_body(b[0], b[2]):
        problems.append(f"body differs:\n      rails {a[2][:700]!r}\n      rust  {b[2][:700]!r}")
    return problems

# ---------------------------------------------------------------------------
# Part 1: Read parity across all newly ported endpoints
# ---------------------------------------------------------------------------
reads = []
for c in world["courses"]:
    c = str(c)
    pool = sorted(set(enrolled.get(c, [])))
    viewers = R.sample(pool, min(4, len(pool))) + R.sample(admins, min(1, len(admins))) + [str(R.choice(world["users"]))]
    viewers = [v for v in dict.fromkeys(viewers) if v in logins] + [None]
    aids = asgs_by_course.get(c, [])
    gids = groups_by_course.get(c, [])
    for who in viewers:
        # assignment_groups#index with .json
        reads.append((who, f"/api/v1/courses/{c}/assignment_groups.json?per_page=50"))
        # assignment_groups_api#show
        if gids:
            g0 = gids[0]
            reads.append((who, f"/api/v1/courses/{c}/assignment_groups/{g0}"))
            reads.append((who, f"/api/v1/courses/{c}/assignment_groups/{g0}.json?include[]=assignments&include[]=submission"))
            reads.append((who, f"/api/v1/courses/{c}/assignment_groups/{g0}?include[]=assignments&include[]=assignment_visibility"))
        # assignments_api#index with .json, trailing slash, search_term, order_by=name
        reads.append((who, f"/api/v1/courses/{c}/assignments.json?per_page=50"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/?per_page=50"))
        reads.append((who, f"/api/v1/courses/{c}/assignments?search_term=a&order_by=name&per_page=50"))
        # assignments_api#show
        if aids:
            a0 = aids[0]
            reads.append((who, f"/api/v1/courses/{c}/assignments/{a0}"))
            reads.append((who, f"/api/v1/courses/{c}/assignments/{a0}.json?all_dates=true&override_assignment_dates=false"))
            reads.append((who, f"/api/v1/courses/{c}/assignments/{a0}?include[]=submission&include[]=can_submit&include[]=overrides&include[]=can_edit&include[]=assignment_visibility&include[]=score_statistics&include[]=peer_review&include[]=checkpoints&needs_grading_count_by_section=true"))
            # assignment_overrides#index, show, batch_retrieve
            reads.append((who, f"/api/v1/courses/{c}/assignments/{a0}/overrides.json"))
            # date_details for assignment
            reads.append((who, f"/api/v1/courses/{c}/assignments/{a0}/date_details"))
            reads.append((who, f"/api/v1/courses/{c}/assignments/{a0}/date_details.json?include[]=peer_review&include[]=child_peer_review_override_dates"))
        # Specific overrides
        for a in aids[:3]:
            for (oid, st, sid) in ovs_by_asg.get(a, [])[:2]:
                reads.append((who, f"/api/v1/courses/{c}/assignments/{a}/overrides/{oid}.json"))
                if st == "CourseSection" and sid:
                    reads.append((who, f"/api/v1/sections/{sid}/assignments/{a}/override.json"))
                elif st == "Group" and sid:
                    reads.append((who, f"/api/v1/groups/{sid}/assignments/{a}/override.json"))
                reads.append((who, f"/api/v1/courses/{c}/assignments/overrides.json?assignment_overrides[][id]={oid}&assignment_overrides[][assignment_id]={a}&assignment_overrides[][id]=999999&assignment_overrides[][assignment_id]={a}"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/overrides.json"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/overrides.json?assignment_overrides=bad"))

# Extra reads: date_details for pages, discussions, quizzes + 404s
for er in fx["extra_reads"]:
    c = str(er["course_id"])
    pool = sorted(set(enrolled.get(c, [])))
    viewers = [v for v in (pool[:2] + admins[:1]) if v in logins] + [None]
    for who in viewers:
        reads.append((who, f"/api/v1/courses/{c}/pages/{er['page_url']}/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/pages/{er['page_id']}/date_details.json"))
        reads.append((who, f"/api/v1/courses/{c}/discussion_topics/{er['disc_id']}/date_details"))
        if er["graded_disc_id"]:
            reads.append((who, f"/api/v1/courses/{c}/discussion_topics/{er['graded_disc_id']}/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/quizzes/{er['quiz_id']}/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/999999/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/assignment_groups/999999"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/999999"))

# Module-override (selective release) date_details parity across all 4 learning objects
if fx.get("mod_ov_read"):
    mo = fx["mod_ov_read"]
    c = str(mo["course_id"])
    logins[str(mo["teacher_id"])] = str(mo["teacher_pseudonym"])
    logins[str(mo["student_id"])] = str(mo["student_pseudonym"])
    for who in (str(mo["teacher_id"]), str(mo["student_id"]), None):
        reads.append((who, f"/api/v1/courses/{c}/discussion_topics/{mo['disc_id']}/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/{mo['disc_asg_id']}/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/{mo['asg_id']}/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/pages/{mo['page_id']}/date_details"))
        reads.append((who, f"/api/v1/courses/{c}/quizzes/{mo['quiz_id']}/date_details"))

# Wave 5: course-level peer_review include + checkpoints JSON parity
if fx.get("pr_cp_read"):
    pc = fx["pr_cp_read"]
    c = str(pc["course_id"])
    logins[str(pc["teacher_id"])] = str(pc["teacher_pseudonym"])
    logins[str(pc["student_id"])] = str(pc["student_pseudonym"])
    for who in (str(pc["teacher_id"]), str(pc["student_id"]), None):
        reads.append((who, f"/api/v1/courses/{c}/assignment_groups?include[]=assignments&include[]=peer_review&include[]=checkpoints&include[]=all_dates&exclude_response_fields[]=needs_grading_count&override_assignment_dates=false&per_page=50"))
        reads.append((who, f"/api/v1/courses/{c}/assignment_groups?include[]=assignments&include[]=peer_review&include[]=checkpoints&exclude_response_fields[]=needs_grading_count&per_page=50"))
        reads.append((who, f"/api/v1/courses/{c}/assignment_groups/{pc['ag_id']}?include[]=assignments&include[]=peer_review&include[]=checkpoints&exclude_response_fields[]=needs_grading_count"))
        reads.append((who, f"/api/v1/courses/{c}/assignments?include[]=peer_review&include[]=checkpoints&exclude_response_fields[]=needs_grading_count&per_page=50"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/{pc['pr_asg_id']}?include[]=peer_review&include[]=all_dates&override_assignment_dates=false"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/{pc['pr_plain_id']}?include[]=peer_review"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/{pc['cp_asg_id']}?include[]=checkpoints"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/{pc['cp_asg_id']}?include[]=checkpoints&needs_grading_count_by_section=true"))
        reads.append((who, f"/api/v1/courses/{c}/assignments/{pc['cp_asg_id']}/date_details"))

read_same = read_diffs = 0
for who, path in reads:
    string_ids = R.random() < 0.30
    ps = logins[who] if who else None
    a = send(rails, "GET", path, pseudonym=ps, string_ids=string_ids)
    b = send(rust, "GET", path, pseudonym=ps, string_ids=string_ids)
    problems = compare_read(a, b)
    if problems:
        read_diffs += 1
        if read_diffs <= 20:
            print(f"READ DIFF GET {who} {path} string_ids={string_ids}\n  " + "\n  ".join(problems))
    else:
        read_same += 1

print(f"reads: {read_same} same, {read_diffs} differ, {read_same + read_diffs} total")

# ---------------------------------------------------------------------------
# Part 2: Write parity on twin isolated courses
# ---------------------------------------------------------------------------
def normalize_write_val(v, twin):
    """Replace twin-specific IDs, generated IDs, timestamps, and UUIDs so Rails and Rust
    responses on twin fixtures can be compared structurally."""
    id_map = {
        twin["course_id"]: "<COURSE>",
        twin["course_s_id"]: "<COURSE_S>",
        twin["teacher_id"]: "<TEACHER>",
        twin["student1_id"]: "<STU1>",
        twin["student2_id"]: "<STU2>",
        twin["g1_id"]: "<G1>",
        twin["g2_id"]: "<G2>",
        twin["g_empty_id"]: "<G_EMPTY>",
        twin["g_move_src_id"]: "<G_MOVE_SRC>",
        twin["a_move_id"]: "<A_MOVE>",
        twin["a_upd_id"]: "<A_UPD>",
        twin["a_del_id"]: "<A_DEL>",
        twin["sec1_id"]: "<SEC1>",
        twin["sec2_id"]: "<SEC2>",
        twin.get("gc_id", -1): "<GC>",
        twin["grp1_id"]: "<GRP1>",
        twin["a_ov_id"]: "<A_OV>",
        twin["ov_sec_id"]: "<OV_SEC>",
        twin["ov_del_id"]: "<OV_DEL>",
        twin["a_ext_id"]: "<A_EXT>",
        twin["a_adhoc_id"]: "<A_ADHOC>",
    }
    ISO_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$")
    URL_ID_RE = re.compile(r"/(courses|assignments|assignment_groups|overrides)/\d+")
    SG_QS_RE = re.compile(r"assignment_id=\d+")

    def walk(x, key=None):
        if isinstance(x, dict):
            out = {}
            for k, val in x.items():
                if k in ("created_at", "updated_at") and isinstance(val, str) and ISO_RE.match(val):
                    out[k] = "<TS>"
                elif k in ("id", "assignment_id", "assignment_group_id", "course_id", "course_section_id", "group_id", "group_category_id", "user_id"):
                    if isinstance(val, int):
                        out[k] = id_map.get(val, "<NEW_ID>")
                    elif isinstance(val, str) and val.isdigit():
                        out[k] = str(id_map.get(int(val), "<NEW_ID>"))
                    else:
                        out[k] = walk(val, k)
                elif k == "order" and isinstance(val, list):
                    out[k] = [id_map.get(i, "<NEW_ID>") for i in val]
                elif k == "student_ids" and isinstance(val, list):
                    out[k] = [id_map.get(i, "<NEW_ID>") for i in val]
                elif k in ("html_url", "submissions_download_url", "speed_grader_url") and isinstance(val, str):
                    out[k] = SG_QS_RE.sub("assignment_id=<ID>", URL_ID_RE.sub(r"/\1/<ID>", val))
                elif k == "lti_context_id" and isinstance(val, str):
                    out[k] = "<UUID>"
                elif k == "secure_params" and isinstance(val, str) and val.count(".") == 2:
                    out[k] = "<JWT>"
                elif k == "assignment_extensions" and isinstance(val, list):
                    out[k] = sorted([walk(i, k) for i in val], key=lambda item: str(item.get("user_id", "")) if isinstance(item, dict) else str(item))
                else:
                    out[k] = walk(val, k)
            return out
        if isinstance(x, list):
            return [walk(i, key) for i in x]
        return x
    return walk(v)

def run_write_case(name, method, path_fn, actor, json_body_fn=None, form_body_fn=None):
    results = {}
    for side, base in (("rails", rails), ("rust", rust)):
        t = fx[side]
        ps = t["teacher_pseudonym"] if actor == "teacher" else t["student1_pseudonym"]
        path = path_fn(t)
        jb = json_body_fn(t) if json_body_fn else None
        fb = form_body_fn(t) if form_body_fn else None
        st, hdrs, body = send(base, method, path, pseudonym=ps, json_body=jb, form_body=fb)
        parsed = None
        if body:
            try:
                parsed = normalize_write_val(json.loads(body), t)
            except Exception:
                parsed = body.decode("utf-8", errors="replace")
        results[side] = (st, hdrs.get("content-type"), parsed, body)
    ra, ru = results["rails"], results["rust"]
    probs = []
    if ra[0] != ru[0]:
        probs.append(f"status rails {ra[0]} rust {ru[0]}")
    if ra[1] != ru[1]:
        probs.append(f"content-type rails {ra[1]!r} rust {ru[1]!r}")
    if ra[2] != ru[2]:
        probs.append(f"body differs:\n      rails {ra[2]!r}\n      rust  {ru[2]!r}")
    return probs

write_cases = [
    ("ag_create_default", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups", "teacher", lambda t: {}),
    ("ag_create_full", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups.json", "teacher",
     lambda t: {"name": "Labs", "group_weight": 25.5, "position": 9, "sis_source_id": "sis-lab", "integration_data": {"ext": "42"}}),
    ("ag_create_bad_idata", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups", "teacher",
     lambda t: {"name": "Bad", "integration_data": "not-a-hash"}),
    ("ag_create_student_403", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignment_groups", "student",
     lambda t: {"name": "Nope"}),
    ("ag_update_basic", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups/{t['g1_id']}.json", "teacher",
     lambda t: {"name": "Group One Renamed", "group_weight": 55, "integration_data": {"a": "1"}}),
    ("ag_update_merge_idata", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups/{t['g1_id']}", "teacher",
     lambda t: {"integration_data": {"b": "2"}}),
    ("ag_update_bad_idata", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups/{t['g1_id']}", "teacher",
     lambda t: {"integration_data": "nope"}),
    ("ag_reorder", "POST", lambda t: f"/courses/{t['course_id']}/assignment_groups/reorder", "teacher",
     lambda t: {"order": f"{t['g2_id']},{t['g1_id']}"}),
    ("ag_reorder_assignments", "POST", lambda t: f"/courses/{t['course_id']}/assignment_groups/{t['g1_id']}/reorder.json", "teacher",
     lambda t: {"order": f"{t['a_ov_id']},{t['a_upd_id']},{t['a_del_id']}"}),
    ("ag_destroy_empty", "DELETE", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups/{t['g_empty_id']}.json", "teacher", None),
    ("ag_destroy_move", "DELETE", lambda t: f"/api/v1/courses/{t['course_id']}/assignment_groups/{t['g_move_src_id']}?move_assignments_to={t['g2_id']}", "teacher", None),
    ("asg_create_simple", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignments.json", "teacher",
     lambda t: {"assignment": {"name": "New HW", "points_possible": 20, "published": True, "submission_types": ["online_upload"], "due_at": "2027-04-01T00:00:00Z"}}),
    ("asg_create_bad_sub_type", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignments", "teacher",
     lambda t: {"assignment": {"name": "Bad HW", "submission_types": ["bogus_type"]}}),
    ("asg_create_student_403", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments", "student",
     lambda t: {"assignment": {"name": "Nope"}}),
    ("asg_update_basic", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_upd_id']}.json", "teacher",
     lambda t: {"assignment": {"name": "Updated Title", "description": "plain text", "points_possible": 15, "due_at": "2027-05-01T18:00:00Z"}}),
    ("asg_destroy_standalone", "DELETE", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_del_id']}.json", "teacher", None),
    ("ext_create_valid", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_ext_id']}/extensions", "teacher",
     lambda t: {"assignment_extensions": [{"user_id": t["student1_id"], "extra_attempts": 3}, {"user_id": t["student2_id"], "extra_attempts": 5}]}),
    ("ext_create_negative_400", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_ext_id']}/extensions", "teacher",
     lambda t: {"assignment_extensions": [{"user_id": t["student1_id"], "extra_attempts": -2}]}),
    ("ext_create_missing_key_400", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_ext_id']}/extensions", "teacher",
     lambda t: {}),
    ("ext_create_student_403", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_ext_id']}/extensions", "student",
     lambda t: {"assignment_extensions": [{"user_id": t["student1_id"], "extra_attempts": 1}]}),
    ("ov_create_section", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_ov_id']}/overrides.json", "teacher",
     lambda t: {"assignment_override": {"course_section_id": t["sec2_id"], "due_at": "2027-06-01T00:00:00Z"}}),
    ("ov_create_bad_sec_400", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_ov_id']}/overrides.json", "teacher",
     lambda t: {"assignment_override": {"course_section_id": 999999}}),
    ("ov_create_adhoc", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/overrides.json", "teacher",
     lambda t: {"assignment_override": {"student_ids": [t["student1_id"]], "title": "Special", "due_at": "2027-06-02T12:00:00Z"}}),
    ("ov_update_section", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_ov_id']}/overrides/{t['ov_sec_id']}.json", "teacher",
     lambda t: {"assignment_override": {"due_at": "2027-06-05T15:00:00Z", "unlock_at": "2027-05-01T00:00:00Z"}}),
    ("ov_destroy_group", "DELETE", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_ov_id']}/overrides/{t['ov_del_id']}.json", "teacher", None),
    ("ov_batch_create_empty_400", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/overrides.json", "teacher", lambda t: {}),
    ("ov_batch_update_missing_id_400", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/overrides.json", "teacher",
     lambda t: {"assignment_overrides": [{"assignment_id": t["a_ov_id"]}]}),
    ("date_details_update_page", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/pages/{t['page_url']}/date_details", "teacher",
     lambda t: {"unlock_at": "2027-02-01T00:00:00Z", "lock_at": "2027-02-28T23:59:00Z", "only_visible_to_overrides": False}),
    ("date_details_update_page_ov", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/pages/{t['page_url']}/date_details", "teacher",
     lambda t: {"unlock_at": "2027-02-02T00:00:00Z", "lock_at": "2027-02-28T23:59:00Z", "only_visible_to_overrides": False,
                "assignment_overrides": [{"course_section_id": t["sec1_id"], "unlock_at": "2027-02-03T00:00:00Z"}]}),
    ("date_details_update_disc", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/discussion_topics/{t['disc_id']}/date_details", "teacher",
     lambda t: {"unlock_at": "2027-02-01T00:00:00Z", "lock_at": "2027-02-28T23:59:00Z"}),
    ("date_details_update_disc_ov", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/discussion_topics/{t['disc_id']}/date_details", "teacher",
     lambda t: {"unlock_at": "2027-02-02T00:00:00Z", "lock_at": "2027-02-28T23:59:00Z",
                "assignment_overrides": [{"course_section_id": t["sec1_id"], "unlock_at": "2027-02-04T00:00:00Z"}]}),
    ("date_details_update_asg", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_upd_id']}/date_details", "teacher",
     lambda t: {"due_at": "2027-07-01T12:00:00Z", "unlock_at": "2027-06-01T00:00:00Z"}),
    ("date_details_update_asg_student_403", "PUT", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/date_details", "student",
     lambda t: {"due_at": "2027-07-01T12:00:00Z"}),
    ("date_details_update_quiz", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/quizzes/{t['quiz_id']}/date_details", "teacher",
     lambda t: {"due_at": "2027-07-02T12:00:00Z"}),
    ("date_details_update_quiz_ov", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/quizzes/{t['quiz_id']}/date_details", "teacher",
     lambda t: {"due_at": "2027-07-03T12:00:00Z",
                "assignment_overrides": [{"course_section_id": t["sec1_id"], "due_at": "2027-07-05T12:00:00Z"}]}),
    ("asg_update_method_override", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_upd_id']}", "teacher",
     None, lambda t: "_method=PUT&assignment[name]=Updated+Via+Method+Override&assignment[points_possible]=18"),
    ("ov_update_method_override", "POST", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_ov_id']}/overrides/{t['ov_sec_id']}", "teacher",
     None, lambda t: "_method=PUT&assignment_override[due_at]=2027-06-06T15%3A00%3A00Z"),
    ("convert_tag_overrides_asg", "PUT", lambda t: f"/api/v1/courses/{t['course_id']}/assignments/{t['a_upd_id']}/date_details/convert_tag_overrides", "teacher",
     lambda t: {}),
    ("convert_tag_overrides_student_403", "PUT", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/date_details/convert_tag_overrides", "student",
     lambda t: {}),
    ("asg_create_with_students", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments.json", "teacher",
     lambda t: {"assignment": {"name": "SLM Job HW", "points_possible": 10, "published": True, "submission_types": ["online_text_entry"]}}),
    ("asg_create_editview_complex", "POST", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments.json", "teacher",
     lambda t: {"assignment": {
         "name": "EditView HW", "points_possible": 15, "published": True,
         "submission_types": ["online_text_entry"], "grading_type": "points",
         "notify_of_update": False, "moderated_grading": False, "grader_count": 0,
         "final_grader_id": None, "grader_comments_visible_to_graders": True,
         "graders_anonymous_to_graders": False, "grader_names_visible_to_final_grader": True,
         "anonymous_grading": False, "require_lockdown_browser": False,
         "asset_processors": [], "ab_guid": [], "grading_standard_id": None,
         "group_category_id": None, "integration_data": {},
         "external_tool_tag_attributes": {
             "url": "", "title": "", "new_tab": False, "custom_params": "", "line_item": "",
             "external_data": "", "link_settings": {"selection_width": "", "selection_height": ""},
         },
         "assignment_overrides": [{"student_ids": [t["student1_id"]], "title": "Stu1", "due_at": "2027-06-10T12:00:00Z"}],
     }}),
    ("asg_update_with_students", "PUT", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}.json", "teacher",
     lambda t: {"assignment": {
         "name": "Adhoc Updated", "points_possible": 12, "notify_of_update": False,
         "asset_processors": [], "require_lockdown_browser": False,
         "external_tool_tag_attributes": {"url": "", "new_tab": False},
         "assignment_overrides": [{"student_ids": [t["student2_id"]], "title": "Stu2", "due_at": "2027-06-12T12:00:00Z"}],
     }}),
    ("date_details_update_asg_overrides", "PUT", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/date_details", "teacher",
     lambda t: {
         "due_at": "2027-08-10T12:00:00Z", "reply_to_topic_due_at": None,
         "required_replies_due_at": None, "only_visible_to_overrides": False,
         "assignment_overrides": [{"student_ids": [t["student1_id"]], "title": "DD Stu1", "due_at": "2027-08-12T12:00:00Z"}],
     }),
    ("date_details_clear_asg_overrides", "PUT", lambda t: f"/api/v1/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/date_details", "teacher",
     lambda t: {
         "due_at": "2027-08-15T12:00:00Z", "reply_to_topic_due_at": None,
         "required_replies_due_at": None, "only_visible_to_overrides": False,
         "assignment_overrides": [],
     }),
    ("selection_test_empty_400", "POST", lambda t: "/selection_test", "teacher",
     lambda t: {}),
]

write_same = write_diffs = 0
for case in write_cases:
    name, method, pfn, actor, jbfn = case[:5]
    fbfn = case[5] if len(case) > 5 else None
    probs = run_write_case(name, method, pfn, actor, json_body_fn=jbfn, form_body_fn=fbfn)
    if probs:
        write_diffs += 1
        print(f"WRITE DIFF {name}:\n  " + "\n  ".join(probs))
    else:
        write_same += 1

print(f"writes: {write_same} same, {write_diffs} differ, {write_same + write_diffs} total")

# ---------------------------------------------------------------------------
# Part 3: HTML parity for `GET /courses/:course_id/assignments`
# ---------------------------------------------------------------------------
def fetch_html(base, path, pseudonym=None):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Time-Frozen": "1"}
    if pseudonym is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(base + path, headers=h, method="GET")
    try:
        r = OPENER.open(req)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", errors="replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", errors="replace")

def extract_html_facts(html):
    title = re.search(r"<title>(.*?)</title>", html, re.S)
    body = re.search(r'<body class="([^"]*)"', html)
    prefetch = re.search(r"window\.prefetched_xhrs.*?\n", html)
    env_m = re.search(r"\bENV = (\{.*?\});\n", html)
    env = json.loads(env_m.group(1)) if env_m else {}
    # Strip volatile per-request keys (CSRF/session/asset hashes handled by shared layout)
    env.pop("AUTHENTICITY_TOKEN", None)
    if isinstance(env.get("ASSIGNMENT"), dict) and isinstance(env["ASSIGNMENT"].get("secure_params"), str):
        if env["ASSIGNMENT"]["secure_params"].count(".") == 2:
            env["ASSIGNMENT"]["secure_params"] = "<JWT>"
    return {
        "title": title.group(1).strip() if title else None,
        "body_class": body.group(1) if body else None,
        "prefetch": prefetch.group(0).strip() if prefetch else None,
        "has_hidden_div": '<div id="hidden"></div>' in html,
        "has_keyboard_nav": '<div id="keyboard_navigation">' in html,
        "has_student_view": "student_view/1" in html.replace("&#x2f;", "/"),
        "env": env,
    }

html_cases = []
for c in world["courses"][:6]:
    c_str = str(c)
    pool = sorted(set(enrolled.get(c_str, [])))
    viewers = R.sample(pool, min(3, len(pool))) + R.sample(admins, min(1, len(admins)))
    viewers = [v for v in dict.fromkeys(viewers) if v in logins]
    for who in viewers:
        html_cases.append((who, f"/courses/{c_str}/assignments"))
    aids = asgs_by_course.get(c_str, [])
    if aids and viewers:
        html_cases.append((viewers[0], f"/courses/{c_str}/assignments/{aids[0]}"))
        if len(viewers) > 1:
            html_cases.append((viewers[1], f"/courses/{c_str}/assignments/{aids[0]}"))
        html_cases.append((viewers[0], f"/courses/{c_str}/assignments/new"))
        html_cases.append((viewers[0], f"/courses/{c_str}/assignments/{aids[0]}/edit"))
        html_cases.append((viewers[0], f"/courses/{c_str}/assignments/{aids[0]}/peer_reviews"))
        html_cases.append((viewers[0], f"/courses/{c_str}/assignments/{aids[0]}/moderate"))
if fx.get("rails"):
    t = fx["rails"]
    logins[str(t["teacher_id"])] = str(t["teacher_pseudonym"])
    logins[str(t["student1_id"])] = str(t["student1_pseudonym"])
    html_cases.append((str(t["teacher_id"]), f"/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}"))
    html_cases.append((str(t["teacher_id"]), f"/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/"))
    html_cases.append((str(t["student1_id"]), f"/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}"))
    html_cases.append((str(t["teacher_id"]), f"/courses/{t['course_s_id']}/assignments/new"))
    html_cases.append((str(t["teacher_id"]), f"/courses/{t['course_s_id']}/assignments/new?submission_types=discussion_topic&name=My+Disc&points_possible=10"))
    html_cases.append((str(t["teacher_id"]), f"/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/edit"))
    html_cases.append((str(t["student1_id"]), f"/courses/{t['course_s_id']}/assignments/{t['a_adhoc_id']}/edit"))

html_same = html_diffs = 0
for who, path in html_cases:
    ps = logins[who]
    a = fetch_html(rails, path, pseudonym=ps)
    b = fetch_html(rust, path, pseudonym=ps)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails {a[0]} rust {b[0]}")
    elif a[0] in (301, 302, 303, 307, 308):
        if a[1].get("location") != b[1].get("location"):
            probs.append(f"location: rails {a[1].get('location')!r} rust {b[1].get('location')!r}")
    elif a[0] == 404:
        ha = re.search(r"<h1[^>]*>(.*?)</h1>", a[2], re.S)
        hb = re.search(r"<h1[^>]*>(.*?)</h1>", b[2], re.S)
        if (ha.group(1).strip() if ha else None) != (hb.group(1).strip() if hb else None):
            probs.append(f"404 h1: rails {ha.group(1).strip() if ha else None!r} rust {hb.group(1).strip() if hb else None!r}")
    elif a[0] == 200:
        fa, fb = extract_html_facts(a[2]), extract_html_facts(b[2])
        for k in ("title", "body_class", "prefetch", "has_hidden_div", "has_keyboard_nav", "has_student_view"):
            if fa[k] != fb[k]:
                probs.append(f"{k}: rails {fa[k]!r} rust {fb[k]!r}")
        ea, eb = fa["env"], fb["env"]
        for k in sorted(set(ea) | set(eb)):
            if ea.get(k) != eb.get(k):
                probs.append(f"ENV[{k!r}]: rails {ea.get(k)!r} rust {eb.get(k)!r}")
    if probs:
        html_diffs += 1
        if html_diffs <= 10:
            print(f"HTML DIFF GET {who} {path}:\n  " + "\n  ".join(probs[:10]))
    else:
        html_same += 1

print(f"html: {html_same} same, {html_diffs} differ, {html_same + html_diffs} total")
sys.exit(1 if (read_diffs or write_diffs or html_diffs) else 0)
