#!/usr/bin/env python3
"""HTTP parity + security negative gate for the `quizzes` route group.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON"""
import datetime, html as H, json, re, sys, urllib.error, urllib.request

rails, rust = sys.argv[1], sys.argv[2]
fx = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))

NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=5)).strftime("%Y-%m-%dT%H:%M:%SZ")
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def send(base, method, path, pseudonym=None, accept="application/json", json_body=None, xhr=False):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "Accept": accept,
    }
    if pseudonym is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    if xhr:
        h["X-Requested-With"] = "XMLHttpRequest"
    data = None
    if isinstance(json_body, str):
        data = json_body.encode("utf-8")
        h["Content-Type"] = "application/x-www-form-urlencoded"
    elif json_body is not None:
        data = json.dumps(json_body).encode("utf-8")
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = OPENER.open(req)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


def norm_json(val, strip_ids=False):
    if isinstance(val, list):
        return [norm_json(x, strip_ids) for x in val]
    if isinstance(val, dict):
        out = {}
        for k, v in val.items():
            if strip_ids and k in ("id", "quiz_id", "quiz_submission_id", "course_id", "assignment_id", "assignment_group_id", "assessment_question_id", "assessment_question_bank_id", "context_id", "context_code", "asset_string", "created_at", "updated_at", "published_at", "last_edited_at", "last_assignment_id", "lti_context_id", "url", "progress_url", "html_url", "mobile_url", "preview_url", "speed_grader_url", "message_students_url", "quiz_reports_url", "quiz_statistics_url", "quiz_submission_versions_html_url", "validation_token", "client_timestamp", "end_at", "started_at", "time_left", "hard_time_left"):
                out[k] = "<NORM>"
            elif strip_ids and k == "submission_id":
                out[k] = "<NORM>" if v is not None else None
            elif strip_ids and k == "quiz_submission_questions" and isinstance(v, list):
                # Rails queries `quiz_questions.where(id: answers.keys)` without ORDER BY.
                out[k] = sorted([norm_json(x, strip_ids) for x in v], key=lambda item: item.get("position") or 0)
            else:
                out[k] = norm_json(v, strip_ids)
        return out
    return val


def env_leaves(val, path="", out=None):
    out = {} if out is None else out
    if isinstance(val, dict):
        for k, v in val.items():
            env_leaves(v, f"{path}.{k}" if path else k, out)
    elif isinstance(val, list) and val:
        for i, v in enumerate(val):
            env_leaves(v, f"{path}[{i}]", out)
    else:
        out[path] = val
    return out


ENV_VOLATILE = ("csrf", "current_user_usage_metrics", "DEEP_LINKING_POST_MESSAGE_ORIGIN")


def env_diffs(body_a, body_b):
    """Every ENV leaf that differs between two pages (per-request keys dropped)."""
    envs = []
    for body in (body_a, body_b):
        m = re.search(r"ENV = (\{.*?\});\n", body.decode("utf-8", "replace"), re.S)
        if not m:
            return ["ENV missing"]
        env = json.loads(m.group(1))
        for k in ENV_VOLATILE:
            env.pop(k, None)
        envs.append(env_leaves(env))
    a, b = envs
    d = [f"ENV {k}: rails={a.get(k, '<absent>')!r} rust={b.get(k, '<absent>')!r}"
         for k in sorted(set(a) | set(b)) if a.get(k, "<absent>") != b.get(k, "<absent>")]
    return d[:40] + ([f"... {len(d) - 40} more ENV diffs"] if len(d) > 40 else [])


def compare_resp(label, a, b, strip_ids=False, html=False, html_markers=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    if html:
        ct_a = (a[1].get("content-type") or "").split(";")[0]
        ct_b = (b[1].get("content-type") or "").split(";")[0]
        if ct_a != ct_b:
            problems.append(f"content-type rails={ct_a!r} rust={ct_b!r}")
        if a[0] == 200:
            markers = html_markers if html_markers is not None else [b"ENV = ", b"QUIZZES", b"quizzes_index", b"with_item_groups"]
            for marker in markers:
                if (marker in a[2]) != (marker in b[2]):
                    problems.append(f"html marker {marker!r} mismatch")
        elif a[0] in (301, 302, 303):
            la = re.sub(r"/\d+", "/<ID>", a[1].get("location", ""))
            lb = re.sub(r"/\d+", "/<ID>", b[1].get("location", ""))
            if la != lb:
                problems.append(f"location rails={la!r} rust={lb!r}")
        return problems

    for h in HEADERS:
        va, vb = a[1].get(h), b[1].get(h)
        if strip_ids and h in ("location", "link") and va and vb:
            va = re.sub(r"\d+", "<N>", va)
            vb = re.sub(r"\d+", "<N>", vb)
        if va != vb:
            problems.append(f"{h}: rails={va!r} rust={vb!r}")
    if a[0] == 200 and ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag presence rails={'etag' in a[1]} rust={'etag' in b[1]}")
    try:
        ja = json.loads(a[2]) if a[2] else None
        jb = json.loads(b[2]) if b[2] else None
        na, nb = norm_json(ja, strip_ids), norm_json(jb, strip_ids)
        if na != nb:
            if isinstance(na, dict) and isinstance(nb, dict):
                diffs = [f"{k}: rails={na.get(k)!r} rust={nb.get(k)!r}" for k in sorted(set(na) | set(nb)) if na.get(k) != nb.get(k)]
                problems.append("json key diffs:\n  " + "\n  ".join(diffs[:10]))
            else:
                problems.append(
                    f"json differs:\n  rails={json.dumps(na, sort_keys=True)[:600]}\n  rust ={json.dumps(nb, sort_keys=True)[:600]}"
                )
    except Exception:
        if a[2] != b[2]:
            problems.append(f"raw body differs:\n  rails={a[2][:400]!r}\n  rust ={b[2][:400]!r}")
    return problems


c = fx["course_id"]
qp = fx["quiz_pub_id"]
qd = fx["quiz_draft_id"]
qs = fx["quiz_survey_id"]
g1 = fx["group1_id"]
qmc = fx["q_mc_id"]
qnum = fx["q_num_id"]
qs1 = fx["qs1_id"]
qs2 = fx["qs2_id"]
tp = fx["teacher_p"]
s1p = fx["student1_p"]
s2p = fx["student2_p"]
op = fx["outsider_p"]

cases = []

# 1. Read parity across teacher, student1, student2, outsider, anon
read_specs = [
    ("overrides_classic_teacher", tp, f"/api/v1/courses/{c}/quizzes/assignment_overrides?quiz_assignment_overrides[][quiz_ids][]={qp}"),
    ("overrides_classic_student1", s1p, f"/api/v1/courses/{c}/quizzes/assignment_overrides?quiz_assignment_overrides[][quiz_ids][]={qp}"),
    ("overrides_classic_anon", None, f"/api/v1/courses/{c}/quizzes/assignment_overrides?quiz_assignment_overrides[][quiz_ids][]={qp}"),
    ("overrides_nq_teacher", tp, f"/api/v1/courses/{c}/new_quizzes/assignment_overrides?quiz_assignment_overrides[][quiz_ids][]={qp}"),
    ("all_quizzes_teacher", tp, f"/api/v1/courses/{c}/all_quizzes"),
    ("all_quizzes_student1", s1p, f"/api/v1/courses/{c}/all_quizzes"),
    ("quizzes_index_json_teacher", tp, f"/api/v1/courses/{c}/quizzes.json"),
    ("quizzes_index_json_student1", s1p, f"/api/v1/courses/{c}/quizzes.json"),
    ("quizzes_index_json_outsider", op, f"/api/v1/courses/{c}/quizzes.json"),
    ("quizzes_index_bare_teacher", tp, f"/api/v1/courses/{c}/quizzes"),
    ("quizzes_index_bare_student1", s1p, f"/api/v1/courses/{c}/quizzes"),
    ("quizzes_show_pub_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}"),
    ("quizzes_show_pub_student1", s1p, f"/api/v1/courses/{c}/quizzes/{qp}"),
    ("quizzes_show_draft_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qd}"),
    ("quizzes_show_draft_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qd}"),
    ("ip_filters_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/ip_filters"),
    ("ip_filters_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/ip_filters"),
    ("web_question_show_teacher", tp, f"/courses/{c}/quizzes/{qp}/questions/{qmc}"),
    ("web_question_show_student1_refused", s1p, f"/courses/{c}/quizzes/{qp}/questions/{qmc}"),
    ("groups_index_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/groups"),
    ("groups_show_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/groups/{g1}"),
    ("groups_show_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/groups/{g1}"),
    ("questions_index_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/questions"),
    ("questions_index_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/questions"),
    ("questions_show_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/questions/{qmc}"),
    ("questions_show_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/questions/{qmc}"),
    ("submissions_index_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/submissions"),
    ("submissions_index_teacher_inc_user_sub", tp, f"/api/v1/courses/{c}/quizzes/{qp}/submissions?include[]=user&include[]=submission"),
    ("submissions_index_student1", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/submissions"),
    ("submission_self_student1", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/submission"),
    ("submission_show_own_student1", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs1}"),
    ("submission_show_other_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs2}"),
    ("submission_show_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs2}"),
    ("submission_time_student2", s2p, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs2}/time"),
    ("submission_time_other_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs2}/time"),
    ("events_index_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs1}/events"),
    ("events_index_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs1}/events"),
    ("sub_questions_index_student2_censored", s2p, f"/api/v1/quiz_submissions/{qs2}/questions"),
    ("sub_questions_index_other_student1_refused", s1p, f"/api/v1/quiz_submissions/{qs2}/questions"),
    ("sub_questions_formatted_answer", s2p, f"/api/v1/quiz_submissions/{qs2}/questions/{qnum}/formatted_answer?answer=3.14159"),
    ("reports_index_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qs}/reports"),
    ("reports_index_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qs}/reports"),
    ("statistics_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/statistics"),
    ("outstanding_index_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/outstanding_quiz_submissions"),
    ("outstanding_index_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/outstanding_quiz_submissions"),
    ("submission_users_teacher", tp, f"/api/v1/courses/{c}/quizzes/{qp}/submission_users"),
    ("submission_users_teacher_inc_qs", tp, f"/api/v1/courses/{c}/quizzes/{qp}/submission_users?include[]=quiz_submissions"),
    ("submission_users_student1_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qp}/submission_users"),
]

passed = 0
failed = []

for label, who, path in read_specs:
    ra = send(rails, "GET", path, pseudonym=who)
    rb = send(rust, "GET", path, pseudonym=who)
    probs = compare_resp(label, ra, rb)
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Section-limited TA (section A) against student2 (section B): Rust must
# answer exactly as Rails does, which scopes by section.
tap = fx["ta_limited_p"]
for label, method, path, body in [
    ("SEC section TA student2 submission", "GET", f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs2}", None),
    ("SEC section TA submissions index", "GET", f"/api/v1/courses/{c}/quizzes/{qp}/submissions", None),
    ("SEC section TA student2 extension", "POST", f"/api/v1/courses/{c}/quizzes/{qp}/extensions",
     {"quiz_extensions": [{"user_id": fx["student2_id"], "extra_attempts": 1}]}),
]:
    ra = send(rails, method, path, pseudonym=tap, json_body=body)
    rb = send(rust, method, path, pseudonym=tap, json_body=body)
    probs = compare_resp(label, ra, rb)
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# 2. Explicit security assertions on Rust responses
sec_checks = [
    ("SEC student1 refused quiz_questions index", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qp}/questions", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused quiz_questions show", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qp}/questions/{qmc}", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused student2 submission", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs2}", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused student2 submission questions", send(rust, "GET", f"/api/v1/quiz_submissions/{qs2}/questions", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused audit events", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qp}/submissions/{qs1}/events", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused ip_filters", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qp}/ip_filters", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused draft quiz", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qd}", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused quiz reports", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qp}/reports", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused quiz statistics", send(rust, "GET", f"/api/v1/courses/{c}/quizzes/{qp}/statistics", pseudonym=s1p), (401, 403)),
    ("SEC student1 refused extensions POST", send(rust, "POST", f"/api/v1/courses/{c}/quizzes/{qp}/extensions", pseudonym=s1p, json_body={"quiz_extensions": [{"user_id": fx["student1_id"], "extra_time": 10}]}), (401, 403)),
    ("SEC student1 refused course_quiz_extensions POST", send(rust, "POST", f"/api/v1/courses/{c}/quiz_extensions", pseudonym=s1p, json_body={"quiz_extensions": [{"user_id": fx["student1_id"], "extra_time": 10}]}), (401, 403)),
    ("SEC student1 refused quizzes_api create", send(rust, "POST", f"/api/v1/courses/{c}/quizzes.json", pseudonym=s1p, json_body={"quiz": {"title": "Hack"}}), (401, 403)),
    ("SEC student1 refused student2 answer POST", send(rust, "POST", f"/api/v1/quiz_submissions/{qs2}/questions", pseudonym=s1p, json_body={"attempt": 1, "validation_token": "bogus", "quiz_questions": [{"id": qmc, "answer": 1}]}), (401, 403)),
    ("SEC student1 refused quiz edit page", send(rust, "GET", f"/courses/{c}/quizzes/{qp}/edit", pseudonym=s1p, accept="text/html"), (302, 401, 403)),
    ("SEC outsider refused quiz take page", send(rust, "GET", f"/courses/{c}/quizzes/{qp}/take", pseudonym=op, accept="text/html"), (302, 401, 403)),
]
for label, resp, allowed_codes in sec_checks:
    if resp[0] not in allowed_codes:
        failed.append((label, [f"expected {allowed_codes}, got {resp[0]} body={resp[2][:200]!r}"]))
    else:
        passed += 1

# Verify student2's submission questions NEVER leak answer weights or secret comments
sq2 = send(rust, "GET", f"/api/v1/quiz_submissions/{qs2}/questions", pseudonym=s2p)
body_str = sq2[2].decode("utf-8", errors="replace")
leaks = [tok for tok in ("Correct secret!", "Wrong secret!", "Yes Paris", '"weight"') if tok in body_str]
if sq2[0] != 200 or leaks:
    failed.append(("SEC student2 submission questions censoring", [f"status={sq2[0]} leaks={leaks}"]))
else:
    passed += 1

# Verify evil return_to values are NEVER reflected in quizzes#edit HTML!
for bad_rt in ("/%5Cevil.host", "javascript:alert(1)", "https://evil.example/x"):
    r_edit = send(rust, "GET", f"/courses/{c}/quizzes/{qd}/edit?return_to={bad_rt}", pseudonym=tp, accept="text/html")
    body_edit = r_edit[2].decode("utf-8", errors="replace")
    if r_edit[0] != 200 or "evil.host" in body_edit or "javascript:alert" in body_edit or "evil.example" in body_edit:
        failed.append((f"SEC quizzes#edit reject return_to={bad_rt}", [f"status={r_edit[0]} reflected bad return_to"]))
    else:
        passed += 1

# 3. HTML page parity: quizzes#index, quizzes#show, quizzes#submission_versions
html_specs = [
    ("html_quizzes_index_teacher", tp, f"/courses/{c}/quizzes", [b"ENV = ", b"QUIZZES", b"quizzes_index", b"with_item_groups"]),
    ("html_quizzes_index_student1", s1p, f"/courses/{c}/quizzes", [b"ENV = ", b"QUIZZES", b"quizzes_index", b"with_item_groups"]),
    ("html_quizzes_show_pub_teacher", tp, f"/courses/{c}/quizzes/{qp}", [b"ENV = ", b"quiz_show", b"Published Graded Quiz", b"quiz_title", b"edit_quiz_link"]),
    ("html_quizzes_show_pub_student2", s2p, f"/courses/{c}/quizzes/{qp}", [b"ENV = ", b"quiz_show", b"Published Graded Quiz", b"take_quiz_button"]),
    ("html_quizzes_show_draft_teacher", tp, f"/courses/{c}/quizzes/{qd}", [b"ENV = ", b"quiz_show", b"Draft Unpublished Quiz"]),
    ("html_quizzes_show_draft_student1_refused", s1p, f"/courses/{c}/quizzes/{qd}", []),
    ("html_quizzes_show_pub_outsider_refused", op, f"/courses/{c}/quizzes/{qp}", []),
    ("html_submission_versions_student1", s1p, f"/courses/{c}/quizzes/{qp}/submission_versions", [b"Attempt History", b"ic-Table"]),
    ("html_submission_versions_student2", s2p, f"/courses/{c}/quizzes/{qp}/submission_versions", [b"Attempt History"]),
    ("html_submission_versions_teacher", tp, f"/courses/{c}/quizzes/{qp}/submission_versions", [b"Attempt History"]),
    ("html_quizzes_edit_draft_teacher", tp, f"/courses/{c}/quizzes/{qd}/edit", [b"ENV = ", b"quiz_form", b"Draft Unpublished Quiz", b"ASSIGNMENT_OVERRIDES"]),
    ("html_quizzes_edit_return_to_valid", tp, f"/courses/{c}/quizzes/{qd}/edit?return_to=/courses/{c}/quizzes", [b"ENV = ", b"quiz_form"]),
    ("html_quizzes_edit_return_to_evil_backslash", tp, f"/courses/{c}/quizzes/{qd}/edit?return_to=/%5Cevil.host", [b"ENV = ", b"quiz_form"]),
    ("html_quizzes_edit_return_to_evil_js", tp, f"/courses/{c}/quizzes/{qd}/edit?return_to=javascript:alert(1)", [b"ENV = ", b"quiz_form"]),
    ("html_quizzes_edit_pub_student1_refused", s1p, f"/courses/{c}/quizzes/{qp}/edit", []),
    ("html_quizzes_take_student2", s2p, f"/courses/{c}/quizzes/{qp}/take", [b"ENV = ", b"Published Graded Quiz"]),
]
for label, who, path, markers in html_specs:
    ra = send(rails, "GET", path, pseudonym=who, accept="text/html")
    rb = send(rust, "GET", path, pseudonym=who, accept="text/html")
    probs = compare_resp(label, ra, rb, html=True, html_markers=markers)
    if label.startswith(("html_quizzes_index", "html_quizzes_show")) and ra[0] == 200 and rb[0] == 200:
        probs += env_diffs(ra[2], rb[2])
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Twin take_quiz HTML parity (no access code, active untaken submission)
tr, tu = fx["twin_rails"], fx["twin_rust"]
ra_take = send(rails, "GET", f"/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/take", pseudonym=s1p, accept="text/html")
rb_take = send(rust, "GET", f"/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/take", pseudonym=s1p, accept="text/html")
probs_take = compare_resp("html_quizzes_take_twin_student1", ra_take, rb_take, html=True, html_markers=[b"ENV = ", b"take_quiz", b"submit_quiz_form", b"question_list"])
if probs_take:
    failed.append(("html_quizzes_take_twin_student1", probs_take))
else:
    passed += 1

# 4. Write parity on twin fixtures (Rails hits twin_rails, Rust hits twin_rust)
write_specs = [
    ("validate_access_code_ok", "POST", tp,
     f"/api/v1/courses/{c}/quizzes/{qp}/validate_access_code",
     f"/api/v1/courses/{c}/quizzes/{qp}/validate_access_code",
     {"access_code": "secret123"}, False, False),
    ("validate_access_code_wrong", "POST", tp,
     f"/api/v1/courses/{c}/quizzes/{qp}/validate_access_code",
     f"/api/v1/courses/{c}/quizzes/{qp}/validate_access_code",
     {"access_code": "nope"}, False, False),
    ("groups_create", "POST", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/groups",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/groups",
     {"quiz_groups": [{"name": "New Grp", "pick_count": 1, "question_points": 3}]}, True, False),
    ("groups_update", "PUT", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/groups/{tr['group_id']}",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/groups/{tu['group_id']}",
     {"quiz_groups": [{"name": "Renamed Grp", "pick_count": 2, "question_points": 5}]}, True, False),
    ("web_groups_post_put", "POST", tp,
     f"/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/groups/{tr['group_id']}",
     f"/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/groups/{tu['group_id']}",
     "_method=PUT&quiz_groups%5B%5D%5Bname%5D=Web+Grp&quiz_groups%5B%5D%5Bpick_count%5D=1&quiz_groups%5B%5D%5Bquestion_points%5D=4", True, True),
    ("web_groups_post_put_json_body_404", "POST", tp,
     f"/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/groups/{tr['group_id']}",
     f"/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/groups/{tu['group_id']}",
     {"_method": "PUT", "quiz_groups": [{"name": "Json Grp"}]}, True, True),
    ("web_groups_post_put_student_refused", "POST", s1p,
     f"/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/groups/{tr['group_id']}",
     f"/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/groups/{tu['group_id']}",
     "_method=PUT&quiz_groups%5B%5D%5Bname%5D=Hacked", True, True),
    ("web_groups_post_delete", "POST", tp,
     f"/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/groups/{tr['group_id']}",
     f"/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/groups/{tu['group_id']}",
     "_method=DELETE", True, True),
    ("quiz_reorder", "POST", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/reorder",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/reorder",
     {"order": [{"id": tr["q2_id"], "type": "question"}, {"id": tr["q1_id"], "type": "question"}]}, True, False),
    ("events_create", "POST", s1p,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/submissions/{tr['qs_id']}/events",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/submissions/{tu['qs_id']}/events",
     {"quiz_submission_events": [{"event_type": "page_blurred", "event_data": {"x": 1}}]}, True, False),
    ("sub_question_flag", "PUT", s1p,
     f"/api/v1/quiz_submissions/{tr['qs_id']}/questions/{tr['q1_id']}/flag",
     f"/api/v1/quiz_submissions/{tu['qs_id']}/questions/{tu['q1_id']}/flag",
     {"attempt": 1, "validation_token": tr["qs_token"]}, True, False),
    ("sub_question_unflag", "PUT", s1p,
     f"/api/v1/quiz_submissions/{tr['qs_id']}/questions/{tr['q1_id']}/unflag",
     f"/api/v1/quiz_submissions/{tu['qs_id']}/questions/{tu['q1_id']}/unflag",
     {"attempt": 1, "validation_token": tr["qs_token"]}, True, False),
    ("sub_question_answer_num", "POST", s1p,
     f"/api/v1/quiz_submissions/{tr['qs_id']}/questions",
     f"/api/v1/quiz_submissions/{tu['qs_id']}/questions",
     {"attempt": 1, "validation_token": tr["qs_token"], "quiz_questions": [{"id": tr["q1_id"], "answer": "Hello World"}, {"id": tr["q2_id"], "answer": "My essay text"}]}, True, False),
    ("sub_backup_post", "POST", s1p,
     f"/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/submissions/backup",
     f"/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/submissions/backup",
     {"attempt": 1, "validation_token": tr["qs_token"], f"question_{tr['q2_id']}": "42.5"}, True, True),
    ("extensions_create", "POST", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/extensions",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/extensions",
     {"quiz_extensions": [{"user_id": fx["student1_id"], "extra_attempts": 1, "extra_time": 15}]}, True, False),
    ("reports_create_bad_type", "POST", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}/reports",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}/reports",
     {"quiz_report": {"report_type": "bogus"}}, False, False),
    ("quiz_update_simple", "PUT", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['quiz_id']}",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['quiz_id']}",
     {"quiz": {"title": "Updated Twin Title", "shuffle_answers": True, "access_code": "newcode"}}, True, False),
    ("quiz_destroy", "DELETE", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes/{tr['q_del_id']}",
     f"/api/v1/courses/{tu['course_id']}/quizzes/{tu['q_del_id']}",
     None, True, False),
    ("quizzes_new_xhr", "POST", tp,
     f"/courses/{tr['course_id']}/quizzes/new",
     f"/courses/{tu['course_id']}/quizzes/new",
     {"title": "Created Via XHR"}, True, True),
    ("quizzes_api_create_simple", "POST", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes.json",
     f"/api/v1/courses/{tu['course_id']}/quizzes.json",
     {"quiz": {"title": "API Created Quiz", "allowed_attempts": 3, "scoring_policy": "keep_latest", "hide_results": "until_after_last_attempt"}}, True, False),
    ("quizzes_api_create_bare_graded", "POST", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes",
     f"/api/v1/courses/{tu['course_id']}/quizzes",
     {"quiz": {"title": "API Bare Graded Quiz", "quiz_type": "assignment", "published": True, "ip_filter": "127.0.0.1"}}, True, False),
    ("quizzes_api_create_bad_ip", "POST", tp,
     f"/api/v1/courses/{tr['course_id']}/quizzes",
     f"/api/v1/courses/{tu['course_id']}/quizzes",
     {"quiz": {"title": "Bad IP Quiz", "ip_filter": "999.999.999.999"}}, False, False),
]

for label, method, who, p_rails, p_rust, body, strip, xhr in write_specs:
    # Fix token/ids for Rust twin where needed
    b_rails = body
    b_rust = json.loads(json.dumps(body)) if body is not None and not isinstance(body, str) else body
    if label == "quiz_reorder":
        b_rust = {"order": [{"id": tu["q2_id"], "type": "question"}, {"id": tu["q1_id"], "type": "question"}]}
    elif label in ("sub_question_flag", "sub_question_unflag"):
        b_rust["validation_token"] = tu["qs_token"]
    elif label == "sub_question_answer_num":
        b_rust["validation_token"] = tu["qs_token"]
        b_rust["quiz_questions"][0]["id"] = tu["q1_id"]
        b_rust["quiz_questions"][1]["id"] = tu["q2_id"]
    elif label == "sub_backup_post":
        b_rust = {"attempt": 1, "validation_token": tu["qs_token"], f"question_{tu['q2_id']}": "42.5"}
    ra = send(rails, method, p_rails, pseudonym=who, json_body=b_rails, xhr=xhr)
    rb = send(rust, method, p_rust, pseudonym=who, json_body=b_rust, xhr=xhr)
    probs = compare_resp(label, ra, rb, strip_ids=strip)
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Delete right under closed grading periods (permissions.delete).
gpc = fx["gp"]["course_id"]
gp_reqs = [("gp_index", f"/api/v1/courses/{gpc}/quizzes")]
gp_reqs += [(f"gp_show_{i}", f"/api/v1/courses/{gpc}/quizzes/{qid}") for i, qid in enumerate(fx["gp"]["quiz_ids"])]
for label, path in gp_reqs:
    ra = send(rails, "GET", path, pseudonym=fx["teacher_p"])
    rb = send(rust, "GET", path, pseudonym=fx["teacher_p"])
    probs = compare_resp(label, ra, rb)
    if probs:
        failed.append((label, probs))
    else:
        passed += 1
# Teacher refused deleting a quiz due in a closed period
qclosed = fx["gp"]["quiz_ids"][0]
ra = send(rails, "DELETE", f"/api/v1/courses/{gpc}/quizzes/{qclosed}", pseudonym=fx["teacher_p"])
rb = send(rust, "DELETE", f"/api/v1/courses/{gpc}/quizzes/{qclosed}", pseudonym=fx["teacher_p"])
probs = compare_resp("gp_delete_closed_refused", ra, rb)
if probs or ra[0] not in (401, 403):
    failed.append(("gp_delete_closed_refused", probs or [f"rails status {ra[0]}"]))
else:
    passed += 1

# Classic web quiz_submissions#show: redirect to history, refuse other users.
web_qs = [
    ("web_qs_show_teacher", tp, qs1, 302),
    ("web_qs_show_owner", s1p, qs1, 302),
    ("web_qs_show_other_student", s1p, qs2, 401),
    ("web_qs_show_outsider", fx["outsider_p"], qs1, 401),
    ("web_qs_show_missing", tp, 999999999, 404),
    ("web_qs_show_anonymous", None, qs1, 302),
]
for label, who, qsid, want in web_qs:
    path = f"/courses/{c}/quizzes/{qp}/submissions/{qsid}"
    ra = send(rails, "GET", path, pseudonym=who, accept="text/html")
    rb = send(rust, "GET", path, pseudonym=who, accept="text/html")
    probs = compare_resp(label, ra, rb, html=True, html_markers=[])
    for h in ("location", "cache-control", "pragma"):
        if ra[0] == 302 and ra[1].get(h) != rb[1].get(h):
            probs.append(f"{h} rails={ra[1].get(h)!r} rust={rb[1].get(h)!r}")
    if ra[0] != want:
        probs.append(f"rails status {ra[0]}, expected {want}")
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Quiz submission event log page (quiz_submission_events#index).
def page_bits(body):
    html = H.unescape(body.decode("utf-8", "replace"))
    env = re.search(r"ENV = (\{.*?\});\n", html, re.S)
    title = re.search(r"<title>(.*?)</title>", html, re.S)
    crumbs = re.search(r'<nav id="breadcrumbs".*?</nav>', html, re.S)
    bundles = sorted(set(re.findall(r"bundles/(\w+)-[0-9a-f]+\.css", html)) | set(re.findall(r"js_bundle[^']*'(\w+)'", html)))
    envj = json.loads(env.group(1)) if env else None
    if isinstance(envj, dict):
        for k in ("csrf", "current_user_usage_metrics", "DEEP_LINKING_POST_MESSAGE_ORIGIN"):
            envj.pop(k, None)
    return {"env": envj, "title": title and title.group(1).strip(), "crumbs": crumbs and crumbs.group(0), "bundles": bundles}

log_reqs = [
    ("log_teacher_qs1", tp, c, qp, qs1, 200),
    ("log_teacher_qs2", tp, c, qp, qs2, 200),
    ("log_section_ta_qs2", fx["ta_limited_p"], c, qp, qs2, 200),
    ("log_student_own_refused", s1p, c, qp, qs1, 401),
    ("log_outsider_refused", fx["outsider_p"], c, qp, qs1, 401),
    ("log_auditing_disabled_redirect", tp, fx["gp"]["course_id"], fx["gp"]["qs_quiz_id"], fx["gp"]["qs_id"], 302),
]
for label, who, lc, lq, lqs, want in log_reqs:
    path = f"/courses/{lc}/quizzes/{lq}/submissions/{lqs}/log"
    ra = send(rails, "GET", path, pseudonym=who, accept="text/html")
    rb = send(rust, "GET", path, pseudonym=who, accept="text/html")
    probs = compare_resp(label, ra, rb, html=True, html_markers=[])
    if ra[0] != want:
        probs.append(f"rails status {ra[0]}, expected {want}")
    if ra[0] == 200 and rb[0] == 200:
        pa, pb = page_bits(ra[2]), page_bits(rb[2])
        for k in pa:
            if pa[k] != pb[k]:
                if k == "env" and isinstance(pa[k], dict) and isinstance(pb[k], dict):
                    d = [f"{x}: rails={pa[k].get(x)!r} rust={pb[k].get(x)!r}" for x in sorted(set(pa[k]) | set(pb[k])) if pa[k].get(x) != pb[k].get(x)]
                    probs.append("ENV diffs:\n  " + "\n  ".join(d[:12]))
                else:
                    probs.append(f"{k}: rails={str(pa[k])[:300]!r} rust={str(pb[k])[:300]!r}")
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Starting a quiz (POST /take and POST /api/v1/.../submissions) when
# quiz_question.id == assessment_question.id must set question_references_fixed
# so Rails' QuestionReferenceDataFixer never rewrites quiz_data.
tkr, tku = fx["take_rails"], fx["take_rust"]
for label, who, pr, pu, accept, want in [
    ("take_post_outsider_refused", op,
     f"/courses/{tkr['course_id']}/quizzes/{tkr['quiz_id']}/take",
     f"/courses/{tku['course_id']}/quizzes/{tku['quiz_id']}/take",
     "text/html", (302, 401, 403)),
    ("take_post_student2_start", s2p,
     f"/courses/{tkr['course_id']}/quizzes/{tkr['quiz_id']}/take",
     f"/courses/{tku['course_id']}/quizzes/{tku['quiz_id']}/take",
     "text/html", (302,)),
]:
    ra = send(rails, "POST", pr, pseudonym=who, accept=accept)
    rb = send(rust, "POST", pu, pseudonym=who, accept=accept)
    probs = compare_resp(label, ra, rb, html=True, html_markers=[])
    if ra[0] not in want:
        probs.append(f"rails status {ra[0]}, expected in {want}")
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Verify created submission JSON parity and that Rails can read its questions
# across two requests without QuestionReferenceDataFixer corrupting quiz_data.
ra_sub = send(rails, "GET", f"/api/v1/courses/{tkr['course_id']}/quizzes/{tkr['quiz_id']}/submission", pseudonym=s2p)
rb_sub = send(rust, "GET", f"/api/v1/courses/{tku['course_id']}/quizzes/{tku['quiz_id']}/submission", pseudonym=s2p)
probs = compare_resp("take_post_created_submission_json", ra_sub, rb_sub, strip_ids=True)
if probs or ra_sub[0] != 200:
    failed.append(("take_post_created_submission_json", probs or [f"status={ra_sub[0]}"]))
else:
    passed += 1
if ra_sub[0] == 200 and rb_sub[0] == 200:
    qsr = json.loads(ra_sub[2])["quiz_submissions"][0]["id"]
    qsu = json.loads(rb_sub[2])["quiz_submissions"][0]["id"]
    for pass_n in (1, 2):
        # Hit Rails directly on both twins so QuestionReferenceDataFixer runs if unfixed.
        qa = send(rails, "GET", f"/api/v1/courses/{tkr['course_id']}/quizzes/{tkr['quiz_id']}/questions?quiz_submission_id={qsr}&quiz_submission_attempt=1", pseudonym=tp)
        qb = send(rails, "GET", f"/api/v1/courses/{tku['course_id']}/quizzes/{tku['quiz_id']}/questions?quiz_submission_id={qsu}&quiz_submission_attempt=1", pseudonym=tp)
        probs = compare_resp(f"take_post_rails_read_questions_pass{pass_n}", qa, qb, strip_ids=True)
        if probs or qa[0] != 200:
            failed.append((f"take_post_rails_read_questions_pass{pass_n}", probs or [f"status={qa[0]}"]))
        else:
            passed += 1

# API POST /api/v1/.../submissions create (student1) + outsider refused
ra_api_ref = send(rails, "POST", f"/api/v1/courses/{tkr['course_id']}/quizzes/{tkr['quiz_id']}/submissions", pseudonym=op)
rb_api_ref = send(rust, "POST", f"/api/v1/courses/{tku['course_id']}/quizzes/{tku['quiz_id']}/submissions", pseudonym=op)
probs = compare_resp("api_submissions_create_outsider_refused", ra_api_ref, rb_api_ref, strip_ids=True)
if probs or ra_api_ref[0] not in (400, 401, 403):
    failed.append(("api_submissions_create_outsider_refused", probs or [f"status={ra_api_ref[0]}"]))
else:
    passed += 1

ra_api = send(rails, "POST", f"/api/v1/courses/{tkr['course_id']}/quizzes/{tkr['quiz_id']}/submissions", pseudonym=s1p)
rb_api = send(rust, "POST", f"/api/v1/courses/{tku['course_id']}/quizzes/{tku['quiz_id']}/submissions", pseudonym=s1p)
probs = compare_resp("api_submissions_create_student1", ra_api, rb_api, strip_ids=True)
if probs or ra_api[0] != 200:
    failed.append(("api_submissions_create_student1", probs or [f"status={ra_api[0]}"]))
else:
    passed += 1
if ra_api[0] == 200 and rb_api[0] == 200:
    qsr = json.loads(ra_api[2])["quiz_submissions"][0]["id"]
    qsu = json.loads(rb_api[2])["quiz_submissions"][0]["id"]
    for pass_n in (1, 2):
        qa = send(rails, "GET", f"/api/v1/courses/{tkr['course_id']}/quizzes/{tkr['quiz_id']}/questions?quiz_submission_id={qsr}&quiz_submission_attempt=1", pseudonym=tp)
        qb = send(rails, "GET", f"/api/v1/courses/{tku['course_id']}/quizzes/{tku['quiz_id']}/questions?quiz_submission_id={qsu}&quiz_submission_attempt=1", pseudonym=tp)
        probs = compare_resp(f"api_submissions_create_rails_read_questions_pass{pass_n}", qa, qb, strip_ids=True)
        if probs or qa[0] != 200:
            failed.append((f"api_submissions_create_rails_read_questions_pass{pass_n}", probs or [f"status={qa[0]}"]))
        else:
            passed += 1

# 5. Completed submission results (`quizzes#show`) & History page (`quizzes#history`)
qres = fx["quiz_res_id"]
qrh = fx["quiz_res_hidden_id"]
qrp = fx["quiz_res_pending_id"]
s1_id = fx["student1_id"]

show_res_cases = [
    ("html_quizzes_show_completed_student1", s1p, f"/courses/{c}/quizzes/{qres}",
     [b"quiz-submission", b"Results MC", b"Results SA", b"Results Num", b"Last Attempt Details:", b"Score for this attempt:"]),
    ("html_quizzes_show_hidden_student1", s1p, f"/courses/{c}/quizzes/{qrh}",
     [b"quiz-submission", b"Quiz results are protected for this quiz and are not visible to students.", b"Correct answers are hidden."]),
    ("html_quizzes_show_pending_student1", s1p, f"/courses/{c}/quizzes/{qrp}",
     [b"quiz-submission", b"Essay Prompt", b"My thoughtful answer", b"Not yet graded", b"Some questions not yet graded"]),
]
for label, who, path, markers in show_res_cases:
    ra = send(rails, "GET", path, pseudonym=who, accept="text/html")
    rb = send(rust, "GET", path, pseudonym=who, accept="text/html")
    probs = compare_resp(label, ra, rb, html=True, html_markers=markers)
    if ra[0] == 200 and rb[0] == 200:
        probs += env_diffs(ra[2], rb[2])
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Verify hidden results NEVER leak question text or answer text to student1
r_hid = send(rust, "GET", f"/courses/{c}/quizzes/{qrh}", pseudonym=s1p, accept="text/html")
hid_str = r_hid[2].decode("utf-8", errors="replace")
hid_leaks = [tok for tok in ("Secret question body", "SecretAnswerA", "Secret Hidden Q") if tok in hid_str]
if r_hid[0] != 200 or hid_leaks:
    failed.append(("SEC hidden quiz results censoring", [f"status={r_hid[0]} leaks={hid_leaks}"]))
else:
    passed += 1

history_cases = [
    ("history_teacher_graded", tp, f"/courses/{c}/quizzes/{qres}/history?user_id={s1_id}", 200,
     [b"update_history_form", b"Fudge Points:", b"Allow this student an extra attempt", b"View Log", b"Results MC"]),
    ("history_teacher_headless", tp, f"/courses/{c}/quizzes/{qres}/history?user_id={s1_id}&headless=1&version=1", 200,
     [b"quizzes-speedgrader", b"headless", b"update_history_form", b"Results MC"]),
    ("history_teacher_pending", tp, f"/courses/{c}/quizzes/{qrp}/history?user_id={s1_id}", 200,
     [b"questions_needing_review", b"Essay Prompt", b"My thoughtful answer", b"update_history_form"]),
    ("history_student1_hidden_practice", s1p, f"/courses/{c}/quizzes/{qrh}/history", 200,
     [b"Quiz results are protected for this quiz and are not visible to students."]),
    ("history_student1_graded_own", s1p, f"/courses/{c}/quizzes/{qres}/history", 200,
     [b"Results MC", b"quiz-submission"]),
    ("history_student2_other_refused", s2p, f"/courses/{c}/quizzes/{qres}/history?user_id={s1_id}", 401, []),
    ("history_outsider_refused", op, f"/courses/{c}/quizzes/{qres}/history?user_id={s1_id}", 401, []),
    ("history_anon_redirect", None, f"/courses/{c}/quizzes/{qres}/history?user_id={s1_id}", 302, []),
]
for label, who, path, want, markers in history_cases:
    ra = send(rails, "GET", path, pseudonym=who, accept="text/html")
    rb = send(rust, "GET", path, pseudonym=who, accept="text/html")
    probs = compare_resp(label, ra, rb, html=True, html_markers=markers)
    if ra[0] != want:
        probs.append(f"rails status {ra[0]}, expected {want}")
    if ra[0] == 200 and rb[0] == 200:
        pa, pb = page_bits(ra[2]), page_bits(rb[2])
        for k in ("title", "crumbs", "bundles", "env"):
            if pa[k] != pb[k]:
                if k == "env" and isinstance(pa[k], dict) and isinstance(pb[k], dict):
                    d = [f"{x}: rails={pa[k].get(x)!r} rust={pb[k].get(x)!r}" for x in sorted(set(pa[k]) | set(pb[k])) if pa[k].get(x) != pb[k].get(x)]
                    probs.append("ENV diffs:\n  " + "\n  ".join(d[:12]))
                else:
                    probs.append(f"{k}: rails={str(pa[k])[:300]!r} rust={str(pb[k])[:300]!r}")
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# 6. Extra pages: submission file upload preflight & statistics page
for label, who, path, body, want in [
    ("submission_files_student2_preflight", s2p, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/self/files",
     {"name": "answer.txt", "size": 12, "content_type": "text/plain"}, 200),
    ("submission_files_outsider_refused", op, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/self/files",
     {"name": "answer.txt", "size": 12}, 404),
    ("submission_files_student1_draft_refused", s1p, f"/api/v1/courses/{c}/quizzes/{qd}/submissions/self/files",
     {"name": "answer.txt", "size": 12}, 404),
    ("submission_files_anon_refused", None, f"/api/v1/courses/{c}/quizzes/{qp}/submissions/self/files",
     {"name": "answer.txt", "size": 12}, 401),
]:
    ra = send(rails, "POST", path, pseudonym=who, json_body=body)
    rb = send(rust, "POST", path, pseudonym=who, json_body=body)
    probs = []
    if ra[0] != rb[0]:
        probs.append(f"status rails={ra[0]} rust={rb[0]}")
    if ra[0] != want:
        probs.append(f"rails status {ra[0]}, expected {want}")
    if ra[0] == 200 and rb[0] == 200:
        ja, jb = json.loads(ra[2]), json.loads(rb[2])
        if list(ja.keys()) != list(jb.keys()) or len(ja.get("attachments", [])) != 1 or len(jb.get("attachments", [])) != 1:
            probs.append(f"top keys mismatch: rails={ja} rust={jb}")
        else:
            aa, ab = ja["attachments"][0], jb["attachments"][0]
            if sorted(aa.keys()) != sorted(ab.keys()):
                probs.append(f"attachment keys: rails={sorted(aa.keys())} rust={sorted(ab.keys())}")
            ua = re.sub(r"quota_exemption=[0-9a-f]+", "quota_exemption=<HEX>", aa.get("upload_url", ""))
            ub = re.sub(r"quota_exemption=[0-9a-f]+", "quota_exemption=<HEX>", ab.get("upload_url", ""))
            if ua != ub:
                probs.append(f"upload_url: rails={aa.get('upload_url')!r} rust={ab.get('upload_url')!r}")
            if aa.get("file_param") != ab.get("file_param"):
                probs.append(f"file_param: rails={aa.get('file_param')!r} rust={ab.get('file_param')!r}")
            upa = sorted((aa.get("upload_params") or {}).keys())
            upb = sorted((ab.get("upload_params") or {}).keys())
            if upa != upb:
                probs.append(f"upload_params keys: rails={upa} rust={upb}")
    elif ra[0] != 200:
        probs += compare_resp(label, ra, rb)
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

for label, who, path, want in [
    ("html_quizzes_statistics_teacher", tp, f"/courses/{c}/quizzes/{qp}/statistics", 200),
    ("html_quizzes_statistics_student1_refused", s1p, f"/courses/{c}/quizzes/{qp}/statistics", 401),
    ("html_quizzes_statistics_outsider_refused", op, f"/courses/{c}/quizzes/{qp}/statistics", 401),
    ("html_quizzes_statistics_anon_redirect", None, f"/courses/{c}/quizzes/{qp}/statistics", 302),
]:
    ra = send(rails, "GET", path, pseudonym=who, accept="text/html")
    rb = send(rust, "GET", path, pseudonym=who, accept="text/html")
    probs = compare_resp(label, ra, rb, html=True, html_markers=[])
    if ra[0] != want:
        probs.append(f"rails status {ra[0]}, expected {want}")
    if ra[0] == 200 and rb[0] == 200:
        pa, pb = page_bits(ra[2]), page_bits(rb[2])
        for k in ("title", "crumbs", "bundles", "env"):
            if pa[k] != pb[k]:
                if k == "env" and isinstance(pa[k], dict) and isinstance(pb[k], dict):
                    d = [f"{x}: rails={pa[k].get(x)!r} rust={pb[k].get(x)!r}" for x in sorted(set(pa[k]) | set(pb[k])) if pa[k].get(x) != pb[k].get(x)]
                    probs.append("ENV diffs:\n  " + "\n  ".join(d[:12]))
                else:
                    probs.append(f"{k}: rails={str(pa[k])[:300]!r} rust={str(pb[k])[:300]!r}")
    if probs:
        failed.append((label, probs))
    else:
        passed += 1


# 7. Quiz Questions CRUD (web & API create/update + refused users)
qcr_r, qcr_u = fx["twin_rails"], fx["twin_rust"]
q_create_payload = {
    "question": {
        "question_name": "Crud MC Q",
        "question_text": "<p>What is 2+2?</p>",
        "question_type": "multiple_choice_question",
        "points_possible": 5,
        "answers": {
            "0": {"answer_text": "4", "answer_weight": 100},
            "1": {"answer_text": "5", "answer_weight": 0},
        },
    }
}
for label, who, path_r, path_u, want in [
    ("questions_create_student1_refused", s1p,
     f"/courses/{qcr_r['course_id']}/quizzes/{qcr_r['quiz_id']}/questions",
     f"/courses/{qcr_u['course_id']}/quizzes/{qcr_u['quiz_id']}/questions", 403),
    ("questions_create_outsider_refused", op,
     f"/api/v1/courses/{qcr_r['course_id']}/quizzes/{qcr_r['quiz_id']}/questions",
     f"/api/v1/courses/{qcr_u['course_id']}/quizzes/{qcr_u['quiz_id']}/questions", 403),
]:
    ra = send(rails, "POST", path_r, pseudonym=who, json_body=q_create_payload)
    rb = send(rust, "POST", path_u, pseudonym=who, json_body=q_create_payload)
    probs = compare_resp(label, ra, rb, strip_ids=True)
    if ra[0] != want:
        probs.append(f"rails status {ra[0]}, expected {want}")
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

ra_qc = send(rails, "POST", f"/courses/{qcr_r['course_id']}/quizzes/{qcr_r['quiz_id']}/questions", pseudonym=tp, json_body=q_create_payload)
rb_qc = send(rust, "POST", f"/courses/{qcr_u['course_id']}/quizzes/{qcr_u['quiz_id']}/questions", pseudonym=tp, json_body=q_create_payload)
probs = compare_resp("questions_web_create_mc_teacher", ra_qc, rb_qc, strip_ids=True)
if probs or ra_qc[0] != 200:
    failed.append(("questions_web_create_mc_teacher", probs or [f"status={ra_qc[0]}"]))
else:
    passed += 1

if ra_qc[0] == 200 and rb_qc[0] == 200:
    qid_r = json.loads(ra_qc[2])["id"]
    qid_u = json.loads(rb_qc[2])["id"]
    q_upd_payload = {
        "question": {
            "question_name": "Crud MC Q Updated",
            "question_text": "<p>What is 3+3?</p>",
            "question_type": "multiple_choice_question",
            "points_possible": 7,
            "answers": {
                "0": {"answer_text": "6", "answer_weight": 100},
                "1": {"answer_text": "7", "answer_weight": 0},
            },
        }
    }
    ra_qu = send(rails, "PUT", f"/courses/{qcr_r['course_id']}/quizzes/{qcr_r['quiz_id']}/questions/{qid_r}", pseudonym=tp, json_body=q_upd_payload)
    rb_qu = send(rust, "PUT", f"/courses/{qcr_u['course_id']}/quizzes/{qcr_u['quiz_id']}/questions/{qid_u}", pseudonym=tp, json_body=q_upd_payload)
    probs = compare_resp("questions_web_update_mc_teacher", ra_qu, rb_qu, strip_ids=True)
    if probs or ra_qu[0] != 200:
        failed.append(("questions_web_update_mc_teacher", probs or [f"status={ra_qu[0]}"]))
    else:
        passed += 1

    # Verify Rails can read the Rust-created+updated question cleanly
    ra_rd = send(rails, "GET", f"/api/v1/courses/{qcr_r['course_id']}/quizzes/{qcr_r['quiz_id']}/questions/{qid_r}", pseudonym=tp)
    rb_rd = send(rails, "GET", f"/api/v1/courses/{qcr_u['course_id']}/quizzes/{qcr_u['quiz_id']}/questions/{qid_u}", pseudonym=tp)
    probs = compare_resp("questions_rails_read_after_crud", ra_rd, rb_rd, strip_ids=True)
    if probs or ra_rd[0] != 200:
        failed.append(("questions_rails_read_after_crud", probs or [f"status={ra_rd[0]}"]))
    else:
        passed += 1

    # Refused student update
    ra_ur = send(rails, "PUT", f"/api/v1/courses/{qcr_r['course_id']}/quizzes/{qcr_r['quiz_id']}/questions/{qid_r}", pseudonym=s1p, json_body=q_upd_payload)
    rb_ur = send(rust, "PUT", f"/api/v1/courses/{qcr_u['course_id']}/quizzes/{qcr_u['quiz_id']}/questions/{qid_u}", pseudonym=s1p, json_body=q_upd_payload)
    probs = compare_resp("questions_api_update_student1_refused", ra_ur, rb_ur, strip_ids=True)
    if probs or ra_ur[0] != 403:
        failed.append(("questions_api_update_student1_refused", probs or [f"status={ra_ur[0]}"]))
    else:
        passed += 1

q_api_payload = {
    "question": {
        "question_name": "API SA Q",
        "question_text": "<p>Capital of Spain?</p>",
        "question_type": "short_answer_question",
        "points_possible": 3,
        "answers": [{"answer_text": "Madrid", "answer_weight": 100}],
    }
}
ra_qa = send(rails, "POST", f"/api/v1/courses/{qcr_r['course_id']}/quizzes/{qcr_r['quiz_id']}/questions", pseudonym=tp, json_body=q_api_payload)
rb_qa = send(rust, "POST", f"/api/v1/courses/{qcr_u['course_id']}/quizzes/{qcr_u['quiz_id']}/questions", pseudonym=tp, json_body=q_api_payload)
probs = compare_resp("questions_api_create_sa_teacher", ra_qa, rb_qa, strip_ids=True)
if probs or ra_qa[0] != 200:
    failed.append(("questions_api_create_sa_teacher", probs or [f"status={ra_qa[0]}"]))
else:
    passed += 1


# 8. Question Banks & Assessment Questions CRUD + Cross-Course Bookmark IDOR test
qb_r, qb_u = fx["twin_rails"], fx["twin_rust"]
for label, who, path_r, path_u, accept, want in [
    ("qb_course_index_json_teacher", tp,
     f"/courses/{qb_r['course_id']}/question_banks", f"/courses/{qb_u['course_id']}/question_banks",
     "application/json", (200,)),
    ("qb_course_index_json_student1_refused", s1p,
     f"/courses/{qb_r['course_id']}/question_banks", f"/courses/{qb_u['course_id']}/question_banks",
     "application/json", (401, 403)),
    ("qb_course_index_json_outsider_refused", op,
     f"/courses/{qb_r['course_id']}/question_banks", f"/courses/{qb_u['course_id']}/question_banks",
     "application/json", (401, 403)),
    ("qb_course_index_html_teacher", tp,
     f"/courses/{qb_r['course_id']}/question_banks", f"/courses/{qb_u['course_id']}/question_banks",
     "text/html", (200,)),
]:
    ra = send(rails, "GET", path_r, pseudonym=who, accept=accept)
    rb = send(rust, "GET", path_u, pseudonym=who, accept=accept)
    probs = compare_resp(label, ra, rb, html=(accept == "text/html"), strip_ids=True, html_markers=([b"Course Question Banks", b"edit_bank_form"] if accept == "text/html" else None))
    if ra[0] not in want:
        probs.append(f"rails status {ra[0]}, expected in {want}")
    if probs:
        failed.append((label, probs))
    else:
        passed += 1

# Create bank JSON (teacher) + refused student1
bank_payload = {"assessment_question_bank": {"title": "Parity Bank A"}}
ra_bc_ref = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks", pseudonym=s1p, json_body=bank_payload)
rb_bc_ref = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks", pseudonym=s1p, json_body=bank_payload)
probs = compare_resp("qb_create_student1_refused", ra_bc_ref, rb_bc_ref, strip_ids=True)
if probs or ra_bc_ref[0] not in (401, 403):
    failed.append(("qb_create_student1_refused", probs or [f"status={ra_bc_ref[0]}"]))
else:
    passed += 1

ra_bc = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks", pseudonym=tp, json_body=bank_payload)
rb_bc = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks", pseudonym=tp, json_body=bank_payload)
probs = compare_resp("qb_create_teacher", ra_bc, rb_bc, strip_ids=True)
if probs or ra_bc[0] != 200:
    failed.append(("qb_create_teacher", probs or [f"status={ra_bc[0]}"]))
else:
    passed += 1

if ra_bc[0] == 200 and rb_bc[0] == 200:
    bid_r = json.loads(ra_bc[2])["assessment_question_bank"]["id"]
    bid_u = json.loads(rb_bc[2])["assessment_question_bank"]["id"]

    # Update bank title
    ra_bu = send(rails, "PUT", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}", pseudonym=tp, json_body={"assessment_question_bank": {"title": "Parity Bank A Renamed"}})
    rb_bu = send(rust, "PUT", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}", pseudonym=tp, json_body={"assessment_question_bank": {"title": "Parity Bank A Renamed"}})
    probs = compare_resp("qb_update_teacher", ra_bu, rb_bu, strip_ids=True)
    if probs or ra_bu[0] != 200:
        failed.append(("qb_update_teacher", probs or [f"status={ra_bu[0]}"]))
    else:
        passed += 1

    # SEC: Outsider MUST be refused bookmarking teacher's bank (even via outsider's or another URL context!)
    ra_bm_ref = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/bookmark", pseudonym=op, json_body={})
    rb_bm_ref = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/bookmark", pseudonym=op, json_body={})
    probs = compare_resp("SEC qb_bookmark_outsider_refused", ra_bm_ref, rb_bm_ref, strip_ids=True)
    if probs or ra_bm_ref[0] not in (401, 403):
        failed.append(("SEC qb_bookmark_outsider_refused", probs or [f"status={ra_bm_ref[0]}"]))
    else:
        passed += 1

    # Unbookmark + re-bookmark by teacher
    ra_ubm = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/bookmark?unbookmark=1", pseudonym=tp, json_body={})
    rb_ubm = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/bookmark?unbookmark=1", pseudonym=tp, json_body={})
    probs = compare_resp("qb_unbookmark_teacher", ra_ubm, rb_ubm)
    if probs or ra_ubm[0] != 200:
        failed.append(("qb_unbookmark_teacher", probs or [f"status={ra_ubm[0]}"]))
    else:
        passed += 1

    ra_bm = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/bookmark", pseudonym=tp, json_body={})
    rb_bm = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/bookmark", pseudonym=tp, json_body={})
    probs = compare_resp("qb_bookmark_teacher", ra_bm, rb_bm, strip_ids=True)
    if probs or ra_bm[0] != 200:
        failed.append(("qb_bookmark_teacher", probs or [f"status={ra_bm[0]}"]))
    else:
        passed += 1

    # Create assessment question in bank
    aq_payload = {
        "question": {
            "question_name": "Bank AQ 1",
            "question_text": "<p>Bank question body</p>",
            "question_type": "short_answer_question",
            "points_possible": 2,
            "answers": [{"answer_text": "Yes", "answer_weight": 100}],
        }
    }
    ra_aqc = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/assessment_questions", pseudonym=tp, json_body=aq_payload)
    rb_aqc = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/assessment_questions", pseudonym=tp, json_body=aq_payload)
    probs = compare_resp("qb_aq_create_teacher", ra_aqc, rb_aqc, strip_ids=True)
    if probs or ra_aqc[0] != 200:
        failed.append(("qb_aq_create_teacher", probs or [f"status={ra_aqc[0]}"]))
    else:
        passed += 1

    # List bank questions
    ra_ql = send(rails, "GET", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/questions", pseudonym=tp)
    rb_ql = send(rust, "GET", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/questions", pseudonym=tp)
    probs = compare_resp("qb_questions_list_teacher", ra_ql, rb_ql, strip_ids=True)
    if probs or ra_ql[0] != 200:
        failed.append(("qb_questions_list_teacher", probs or [f"status={ra_ql[0]}"]))
    else:
        passed += 1

    if ra_aqc[0] == 200 and rb_aqc[0] == 200:
        aqid_r = json.loads(ra_aqc[2])["id"]
        aqid_u = json.loads(rb_aqc[2])["id"]
        aq_upd = {
            "question": {
                "question_name": "Bank AQ 1 Edited",
                "question_text": "<p>Updated bank body</p>",
                "question_type": "short_answer_question",
                "points_possible": 4,
                "answers": [{"answer_text": "Yep", "answer_weight": 100}],
            }
        }
        ra_aqu = send(rails, "PUT", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/assessment_questions/{aqid_r}", pseudonym=tp, json_body=aq_upd)
        rb_aqu = send(rust, "PUT", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/assessment_questions/{aqid_u}", pseudonym=tp, json_body=aq_upd)
        probs = compare_resp("qb_aq_update_teacher", ra_aqu, rb_aqu, strip_ids=True)
        if probs or ra_aqu[0] != 200:
            failed.append(("qb_aq_update_teacher", probs or [f"status={ra_aqu[0]}"]))
        else:
            passed += 1

        # Copy + move question to a second bank
        ra_b2 = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks", pseudonym=tp, json_body={"assessment_question_bank": {"title": "Parity Bank B"}})
        rb_b2 = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks", pseudonym=tp, json_body={"assessment_question_bank": {"title": "Parity Bank B"}})
        if ra_b2[0] == 200 and rb_b2[0] == 200:
            bid2_r = json.loads(ra_b2[2])["assessment_question_bank"]["id"]
            bid2_u = json.loads(rb_b2[2])["assessment_question_bank"]["id"]
            ra_mv = send(rails, "POST", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/move_questions", pseudonym=tp, json_body={"assessment_question_bank_id": bid2_r, "questions": {str(aqid_r): "1"}})
            rb_mv = send(rust, "POST", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/move_questions", pseudonym=tp, json_body={"assessment_question_bank_id": bid2_u, "questions": {str(aqid_u): "1"}})
            probs = compare_resp("qb_copy_question_teacher", ra_mv, rb_mv)
            if probs or ra_mv[0] != 200:
                failed.append(("qb_copy_question_teacher", probs or [f"status={ra_mv[0]}"]))
            else:
                passed += 1

            # Verify destination bank now has 1 question
            ra_ql2 = send(rails, "GET", f"/courses/{qb_r['course_id']}/question_banks/{bid2_r}/questions", pseudonym=tp)
            rb_ql2 = send(rust, "GET", f"/courses/{qb_u['course_id']}/question_banks/{bid2_u}/questions", pseudonym=tp)
            probs = compare_resp("qb_questions_dest_after_copy", ra_ql2, rb_ql2, strip_ids=True)
            if probs or ra_ql2[0] != 200:
                failed.append(("qb_questions_dest_after_copy", probs or [f"status={ra_ql2[0]}"]))
            else:
                passed += 1

            # User bookmarked banks JSON parity (teacher) + refused other user
            tid = fx["teacher_id"]
            ra_ub = send(rails, "GET", f"/users/{tid}/question_banks", pseudonym=tp)
            rb_ub = send(rust, "GET", f"/users/{tid}/question_banks", pseudonym=tp)
            probs = compare_resp("qb_user_index_json_teacher", ra_ub, rb_ub, strip_ids=True)
            if probs or ra_ub[0] != 200:
                failed.append(("qb_user_index_json_teacher", probs or [f"status={ra_ub[0]}"]))
            else:
                passed += 1

            ra_ub_ref = send(rails, "GET", f"/users/{tid}/question_banks", pseudonym=s1p)
            rb_ub_ref = send(rust, "GET", f"/users/{tid}/question_banks", pseudonym=s1p)
            probs = compare_resp("qb_user_index_json_other_user_refused", ra_ub_ref, rb_ub_ref, strip_ids=True)
            if probs or ra_ub_ref[0] not in (401, 403):
                failed.append(("qb_user_index_json_other_user_refused", probs or [f"status={ra_ub_ref[0]}"]))
            else:
                passed += 1

        # Bank show HTML parity (teacher + ENV + student refused)
        ra_bsh = send(rails, "GET", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}", pseudonym=tp, accept="text/html")
        rb_bsh = send(rust, "GET", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}", pseudonym=tp, accept="text/html")
        probs = compare_resp("qb_course_show_html_teacher", ra_bsh, rb_bsh, html=True, html_markers=[b"ENV = ", b"ROOT_OUTCOME_GROUP", b"question_bank", b"move_question_dialog", b"aligned_outcomes_list"])
        if probs or ra_bsh[0] != 200:
            failed.append(("qb_course_show_html_teacher", probs or [f"status={ra_bsh[0]}"]))
        else:
            passed += 1

        ra_bsh_ref = send(rails, "GET", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}", pseudonym=s1p, accept="text/html")
        rb_bsh_ref = send(rust, "GET", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}", pseudonym=s1p, accept="text/html")
        probs = compare_resp("qb_course_show_html_student_refused", ra_bsh_ref, rb_bsh_ref, html=True, html_markers=[])
        if probs or ra_bsh_ref[0] not in (401, 403):
            failed.append(("qb_course_show_html_student_refused", probs or [f"status={ra_bsh_ref[0]}"]))
        else:
            passed += 1

        # Add existing_questions from bank to quiz
        ra_eq = send(rails, "POST", f"/courses/{qb_r['course_id']}/quizzes/{qb_r['quiz_id']}/questions", pseudonym=tp, json_body=f"existing_questions=1&assessment_question_bank_id={bid_r}&assessment_questions_ids={aqid_r}", xhr=True)
        rb_eq = send(rust, "POST", f"/courses/{qb_u['course_id']}/quizzes/{qb_u['quiz_id']}/questions", pseudonym=tp, json_body=f"existing_questions=1&assessment_question_bank_id={bid_u}&assessment_questions_ids={aqid_u}", xhr=True)
        probs = compare_resp("qq_create_existing_questions", ra_eq, rb_eq, strip_ids=True)
        if probs or ra_eq[0] != 200:
            failed.append(("qq_create_existing_questions", probs or [f"status={ra_eq[0]}"]))
        else:
            passed += 1

        # Destroy assessment question
        ra_aqd = send(rails, "DELETE", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}/assessment_questions/{aqid_r}", pseudonym=tp)
        rb_aqd = send(rust, "DELETE", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}/assessment_questions/{aqid_u}", pseudonym=tp)
        probs = compare_resp("qb_aq_delete_teacher", ra_aqd, rb_aqd, strip_ids=True)
        if probs or ra_aqd[0] != 200:
            failed.append(("qb_aq_delete_teacher", probs or [f"status={ra_aqd[0]}"]))
        else:
            passed += 1

    # Destroy bank
    ra_bd = send(rails, "DELETE", f"/courses/{qb_r['course_id']}/question_banks/{bid_r}", pseudonym=tp)
    rb_bd = send(rust, "DELETE", f"/courses/{qb_u['course_id']}/question_banks/{bid_u}", pseudonym=tp)
    probs = compare_resp("qb_delete_teacher", ra_bd, rb_bd, strip_ids=True)
    if probs or ra_bd[0] != 200:
        failed.append(("qb_delete_teacher", probs or [f"status={ra_bd[0]}"]))
    else:
        passed += 1

# --- Classic Quiz Web Writes parity (create, update, publish/unpublish, extensions, _method=delete) ---
cw_r = fx["twin_rails"]
cw_u = fx["twin_rust"]
s1_id = fx["student1_id"]

# Refused student create
ra_cc_ref = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes", pseudonym=s1p, json_body={"quiz": {"title": "No"}})
rb_cc_ref = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes", pseudonym=s1p, json_body={"quiz": {"title": "No"}})
probs = compare_resp("classic_quiz_create_student1_refused", ra_cc_ref, rb_cc_ref, strip_ids=True)
if probs or ra_cc_ref[0] not in (401, 403):
    failed.append(("classic_quiz_create_student1_refused", probs or [f"status={ra_cc_ref[0]}"]))
else:
    passed += 1

# Teacher create classic quiz (JSON)
ra_cc = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes", pseudonym=tp, json_body={"quiz": {"title": "Classic Parity Quiz", "quiz_type": "assignment"}})
rb_cc = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes", pseudonym=tp, json_body={"quiz": {"title": "Classic Parity Quiz", "quiz_type": "assignment"}})
probs = compare_resp("classic_quiz_create_teacher", ra_cc, rb_cc, strip_ids=True)
if probs or ra_cc[0] != 200:
    failed.append(("classic_quiz_create_teacher", probs or [f"status={ra_cc[0]}"]))
else:
    passed += 1

if ra_cc[0] == 200 and rb_cc[0] == 200:
    cq_r = json.loads(ra_cc[2])["quiz"]["id"]
    cq_u = json.loads(rb_cc[2])["quiz"]["id"]

    # Refused student update
    ra_cu_ref = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}", pseudonym=s1p, json_body="_method=put&quiz[title]=Hack", xhr=True)
    rb_cu_ref = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}", pseudonym=s1p, json_body="_method=put&quiz[title]=Hack", xhr=True)
    probs = compare_resp("classic_quiz_update_student1_refused", ra_cu_ref, rb_cu_ref, strip_ids=True)
    if probs or ra_cu_ref[0] not in (401, 403):
        failed.append(("classic_quiz_update_student1_refused", probs or [f"status={ra_cu_ref[0]}"]))
    else:
        passed += 1

    # Teacher update via POST _method=put (JSON XHR)
    upd_body = "_method=put&quiz[title]=Classic+Updated&quiz[time_limit]=15&quiz[allowed_attempts]=3&quiz[shuffle_answers]=1"
    ra_cu = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}", pseudonym=tp, json_body=upd_body, xhr=True)
    rb_cu = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}", pseudonym=tp, json_body=upd_body, xhr=True)
    probs = compare_resp("classic_quiz_update_teacher_json", ra_cu, rb_cu, strip_ids=True)
    if probs or ra_cu[0] != 200:
        failed.append(("classic_quiz_update_teacher_json", probs or [f"status={ra_cu[0]}"]))
    else:
        passed += 1

    # Teacher Save & Publish via POST _method=put&publish=1 (JSON XHR)
    pub_body = "_method=put&publish=1&quiz[title]=Classic+Published"
    ra_cp = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}", pseudonym=tp, json_body=pub_body, xhr=True)
    rb_cp = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}", pseudonym=tp, json_body=pub_body, xhr=True)
    probs = compare_resp("classic_quiz_update_publish_json", ra_cp, rb_cp, strip_ids=True)
    if probs or ra_cp[0] != 200:
        failed.append(("classic_quiz_update_publish_json", probs or [f"status={ra_cp[0]}"]))
    else:
        passed += 1

    # Teacher update HTML redirect
    ra_cuh = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}", pseudonym=tp, accept="text/html", json_body="_method=put&quiz[title]=Classic+HTML+Saved")
    rb_cuh = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}", pseudonym=tp, accept="text/html", json_body="_method=put&quiz[title]=Classic+HTML+Saved")
    probs = compare_resp("classic_quiz_update_teacher_html", ra_cuh, rb_cuh, html=True)
    if probs or ra_cuh[0] != 302:
        failed.append(("classic_quiz_update_teacher_html", probs or [f"status={ra_cuh[0]}"]))
    else:
        passed += 1

    # Bulk unpublish + publish JSON
    ra_unp = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/unpublish", pseudonym=tp, json_body={"quizzes": [cq_r]}, xhr=True)
    rb_unp = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/unpublish", pseudonym=tp, json_body={"quizzes": [cq_u]}, xhr=True)
    probs = compare_resp("classic_quiz_unpublish_json", ra_unp, rb_unp)
    if probs or ra_unp[0] != 200:
        failed.append(("classic_quiz_unpublish_json", probs or [f"status={ra_unp[0]}"]))
    else:
        passed += 1

    ra_pub = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/publish", pseudonym=tp, json_body={"quizzes": [cq_r]}, xhr=True)
    rb_pub = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/publish", pseudonym=tp, json_body={"quizzes": [cq_u]}, xhr=True)
    probs = compare_resp("classic_quiz_publish_json", ra_pub, rb_pub)
    if probs or ra_pub[0] != 200:
        failed.append(("classic_quiz_publish_json", probs or [f"status={ra_pub[0]}"]))
    else:
        passed += 1

    # Extensions: student refused, teacher JSON, teacher HTML redirect
    ra_ex_ref = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/extensions/{s1_id}", pseudonym=s1p, json_body="extra_attempts=2")
    rb_ex_ref = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/extensions/{s1_id}", pseudonym=s1p, json_body="extra_attempts=2")
    probs = compare_resp("classic_quiz_ext_student1_refused", ra_ex_ref, rb_ex_ref, strip_ids=True)
    if probs or ra_ex_ref[0] not in (401, 403):
        failed.append(("classic_quiz_ext_student1_refused", probs or [f"status={ra_ex_ref[0]}"]))
    else:
        passed += 1

    ra_ex = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/extensions/{s1_id}", pseudonym=tp, json_body="extra_attempts=2&extra_time=10", xhr=True)
    rb_ex = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/extensions/{s1_id}", pseudonym=tp, json_body="extra_attempts=2&extra_time=10", xhr=True)
    probs = compare_resp("classic_quiz_ext_teacher_json", ra_ex, rb_ex, strip_ids=True)
    if probs or ra_ex[0] != 200:
        failed.append(("classic_quiz_ext_teacher_json", probs or [f"status={ra_ex[0]}"]))
    else:
        passed += 1

    ra_exh = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/extensions/{s1_id}", pseudonym=tp, accept="text/html", json_body="extra_attempts=3")
    rb_exh = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/extensions/{s1_id}", pseudonym=tp, accept="text/html", json_body="extra_attempts=3")
    probs = compare_resp("classic_quiz_ext_teacher_html", ra_exh, rb_exh, html=True)
    if probs or ra_exh[0] != 302:
        failed.append(("classic_quiz_ext_teacher_html", probs or [f"status={ra_exh[0]}"]))
    else:
        passed += 1

    # Moderate page (HTML + JSON + student refused) + Edit with return_to + Take without submission
    ra_mod_ref = send(rails, "GET", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/moderate", pseudonym=s1p)
    rb_mod_ref = send(rust, "GET", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/moderate", pseudonym=s1p)
    probs = compare_resp("classic_quiz_moderate_student_refused", ra_mod_ref, rb_mod_ref, strip_ids=True)
    if probs or ra_mod_ref[0] not in (401, 403):
        failed.append(("classic_quiz_moderate_student_refused", probs or [f"status={ra_mod_ref[0]}"]))
    else:
        passed += 1

    ra_mod_j = send(rails, "GET", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/moderate", pseudonym=tp, xhr=True)
    rb_mod_j = send(rust, "GET", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/moderate", pseudonym=tp, xhr=True)
    probs = compare_resp("classic_quiz_moderate_teacher_json", ra_mod_j, rb_mod_j, strip_ids=True)
    if probs or ra_mod_j[0] != 200:
        failed.append(("classic_quiz_moderate_teacher_json", probs or [f"status={ra_mod_j[0]}"]))
    else:
        passed += 1

    ra_mod_h = send(rails, "GET", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/moderate", pseudonym=tp, accept="text/html")
    rb_mod_h = send(rust, "GET", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/moderate", pseudonym=tp, accept="text/html")
    probs = compare_resp("classic_quiz_moderate_teacher_html", ra_mod_h, rb_mod_h, html=True, html_markers=[b"moderate_quiz", b"moderate_student_dialog", b"outstanding_quiz_submissions_found"])
    if probs or ra_mod_h[0] != 200:
        failed.append(("classic_quiz_moderate_teacher_html", probs or [f"status={ra_mod_h[0]}"]))
    else:
        passed += 1

    ra_ert = send(rails, "GET", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/edit?return_to=/courses/{cw_r['course_id']}/modules", pseudonym=tp, accept="text/html")
    rb_ert = send(rust, "GET", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/edit?return_to=/courses/{cw_u['course_id']}/modules", pseudonym=tp, accept="text/html")
    probs = compare_resp("classic_quiz_edit_return_to_html", ra_ert, rb_ert, html=True, html_markers=[b"ENV = ", b"/modules"])
    if probs or ra_ert[0] != 200:
        failed.append(("classic_quiz_edit_return_to_html", probs or [f"status={ra_ert[0]}"]))
    else:
        passed += 1

    ra_tns = send(rails, "GET", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}/take", pseudonym=s1p, accept="text/html")
    rb_tns = send(rust, "GET", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}/take", pseudonym=s1p, accept="text/html")
    probs = compare_resp("classic_quiz_take_no_submission_html", ra_tns, rb_tns, html=True, html_markers=[b"ENV = ", b"quiz_show", b"take_quiz_link"])
    if probs or ra_tns[0] != 200:
        failed.append(("classic_quiz_take_no_submission_html", probs or [f"status={ra_tns[0]}"]))
    else:
        passed += 1

    # Delete via POST _method=delete
    ra_cd = send(rails, "POST", f"/courses/{cw_r['course_id']}/quizzes/{cq_r}", pseudonym=tp, json_body="_method=delete", xhr=True)
    rb_cd = send(rust, "POST", f"/courses/{cw_u['course_id']}/quizzes/{cq_u}", pseudonym=tp, json_body="_method=delete", xhr=True)
    probs = compare_resp("classic_quiz_delete_post_method", ra_cd, rb_cd, strip_ids=True)
    if probs or ra_cd[0] != 200:
        failed.append(("classic_quiz_delete_post_method", probs or [f"status={ra_cd[0]}"]))
    else:
        passed += 1

total = passed + len(failed)
print(f"quizzes http_diff: {passed}/{total} identical")
if failed:
    for label, probs in failed:
        print(f"FAIL {label}:")
        for p in probs:
            print(f"  - {p}")
    sys.exit(1)
