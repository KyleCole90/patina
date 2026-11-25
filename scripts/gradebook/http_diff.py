#!/usr/bin/env python3
"""HTTP parity gate for the `gradebook` route group (reads, HTML pages, and twin writes).
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON DB"""
import datetime, json, re, sys, urllib.request, urllib.error

rails_url, rust_url = sys.argv[1], sys.argv[2]
fx = json.load(open(sys.argv[3]))
BASE_DT = datetime.datetime(2026, 11, 24, 12, 0, 0, tzinfo=datetime.timezone.utc)
STEP = 0

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect())

def next_now():
    global STEP
    STEP += 1
    return (BASE_DT + datetime.timedelta(seconds=STEP * 10)).strftime("%Y-%m-%dT%H:%M:%SZ")

def send(base, method, path, pseudonym=None, accept="application/json", json_body=None, form_body=None, multipart_file=None, now=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now or BASE_DT.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "X-Canvas-Test-Time-Frozen": "1",
        "Accept": accept,
    }
    if pseudonym is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    data = None
    if json_body is not None:
        data = json.dumps(json_body).encode("utf-8")
        h["Content-Type"] = "application/json"
    elif form_body is not None:
        data = form_body.encode("utf-8")
        h["Content-Type"] = "application/x-www-form-urlencoded"
    elif multipart_file is not None:
        field_name, filename, ctype, content = multipart_file
        boundary = "----CanvasParityBoundary7e4c32"
        body = (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="{field_name}"; filename="{filename}"\r\n'
            f"Content-Type: {ctype}\r\n\r\n"
            f"{content}\r\n"
            f"--{boundary}--\r\n"
        ).encode("utf-8")
        data = body
        h["Content-Type"] = f"multipart/form-data; boundary={boundary}"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = OPENER.open(req)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()

def extract_env(html_bytes):
    text = html_bytes.decode("utf-8", errors="replace")
    m = re.search(r"ENV\s*=\s*(\{.*?\});\s*\n\s*BRANDABLE_CSS_HANDLEBARS_INDEX", text, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    env.pop("AUTHENTICITY_TOKEN", None)
    # Normalize dynamic folder IDs/CSRF/times if needed
    if isinstance(env.get("GRADEBOOK_OPTIONS"), dict):
        env["GRADEBOOK_OPTIONS"].pop("message_attachment_upload_folder_id", None)
    return env

def norm_json(obj, ignore_ids=False, sort_gp_assignments=False):
    if isinstance(obj, list):
        return [norm_json(x, ignore_ids, sort_gp_assignments) for x in obj]
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("error_report_id", "last_activity_at"):
                continue
            if ignore_ids and k in ("id", "course_id", "user_id", "context_id", "created_at", "updated_at", "url"):
                out[k] = "<NORM>"
            elif sort_gp_assignments and k == "grading_period_assignments" and isinstance(v, dict):
                out[k] = {gk: sorted(gv) if isinstance(gv, list) else gv for gk, gv in v.items()}
            else:
                out[k] = norm_json(v, ignore_ids, sort_gp_assignments)
        return out
    return obj

passed = 0
failed = 0

def check_read(label, method, path, pseudonym=None, accept="application/json", sort_gp=False, html_env=False):
    global passed, failed
    now = next_now()
    rs, rh, rb = send(rails_url, method, path, pseudonym=pseudonym, accept=accept, now=now)
    us, uh, ub = send(rust_url, method, path, pseudonym=pseudonym, accept=accept, now=now)
    ok = (rs == us)
    diff = ""
    if ok and rs == 302:
        if rh.get("location") != uh.get("location"):
            ok = False
            diff = f"location rails={rh.get('location')} rust={uh.get('location')}"
    elif ok and html_env:
        re_env = extract_env(rb)
        ue_env = extract_env(ub)
        # Rails builds ENV.students (observed students) with no ORDER BY
        for env in (re_env, ue_env):
            if isinstance(env, dict) and isinstance(env.get("students"), list):
                env["students"].sort(key=lambda s: str(s.get("id")))
        if re_env != ue_env:
            ok = False
            rk = set((re_env or {}).keys())
            uk = set((ue_env or {}).keys())
            diffs = []
            if rk != uk:
                diffs.append(f"keys only_rails={rk-uk} only_rust={uk-rk}")
            for k in sorted(rk & uk):
                if re_env[k] != ue_env[k]:
                    if isinstance(re_env[k], dict) and isinstance(ue_env[k], dict):
                        for sk in sorted(set(re_env[k].keys()) | set(ue_env[k].keys())):
                            if re_env[k].get(sk) != ue_env[k].get(sk):
                                diffs.append(f"  ENV.{k}.{sk}: rails={re_env[k].get(sk)!r} rust={ue_env[k].get(sk)!r}")
                    else:
                        diffs.append(f"  ENV.{k}: rails={re_env[k]!r} rust={ue_env[k]!r}")
            diff = "\n".join(diffs[:25])
    elif ok and accept.startswith("application/json"):
        try:
            rj = norm_json(json.loads(rb), sort_gp_assignments=sort_gp)
            uj = norm_json(json.loads(ub), sort_gp_assignments=sort_gp)
            if rj != uj:
                ok = False
                diff = f"json rails={json.dumps(rj)[:400]}\n     rust ={json.dumps(uj)[:400]}"
        except Exception:
            if rb != ub:
                ok = False
                diff = f"raw rails={rb[:200]} rust={ub[:200]}"
        if ok and rh.get("link") != uh.get("link"):
            ok = False
            diff = f"link rails={rh.get('link')} rust={uh.get('link')}"
    elif not ok:
        diff = f"status rails={rs} rust={us}\n  rails={rb[:200]}\n  rust ={ub[:200]}"

    if ok:
        passed += 1
        print(f"PASS {label} ({rs})")
    else:
        failed += 1
        print(f"FAIL {label}: {diff}")

def check_write(label, method, path_a, path_b, p_a, p_b, json_body=None, form_body=None, ignore_ids=True, accept="application/json"):
    global passed, failed
    now = next_now()
    rs, rh, rb = send(rails_url, method, path_a, pseudonym=p_a, accept=accept, json_body=json_body, form_body=form_body, now=now)
    us, uh, ub = send(rust_url, method, path_b, pseudonym=p_b, accept=accept, json_body=json_body, form_body=form_body, now=now)
    ok = (rs == us)
    diff = ""
    if ok and rs == 302:
        rl = (rh.get("location") or "").replace(str(fx["write_rails"]["course_id"]), "<CID>")
        ul = (uh.get("location") or "").replace(str(fx["write_rust"]["course_id"]), "<CID>")
        if rl != ul:
            ok = False
            diff = f"location rails={rl} rust={ul}"
    elif ok and rs != 204 and rb:
        try:
            rj = norm_json(json.loads(rb), ignore_ids=ignore_ids)
            uj = norm_json(json.loads(ub), ignore_ids=ignore_ids)
            # For gradebook_settings, normalize course_id key
            if isinstance(rj, dict) and "gradebook_settings" in rj and isinstance(uj, dict) and "gradebook_settings" in uj:
                def norm_gbs(d, cid):
                    m = dict(d["gradebook_settings"])
                    if str(cid) in m:
                        m["<CID>"] = m.pop(str(cid))
                    return m
                rj = norm_gbs(rj, fx["write_rails"]["course_id"])
                uj = norm_gbs(uj, fx["write_rust"]["course_id"])
            if rj != uj:
                ok = False
                diff = f"json rails={json.dumps(rj)[:400]}\n     rust ={json.dumps(uj)[:400]}"
        except Exception:
            if rb != ub:
                ok = False
                diff = f"raw rails={rb[:200]} rust={ub[:200]}"
    elif not ok:
        diff = f"status rails={rs} rust={us}\n  rails={rb[:200]}\n  rust ={ub[:200]}"

    if ok:
        passed += 1
        print(f"PASS {label} ({rs})")
    else:
        failed += 1
        print(f"FAIL {label}: {diff}")

rb = fx["read_basic"]
rg = fx["read_gp_lp"]
rgs = fx["read_gs"]
ragp = fx["read_acc_gp"]
wa = fx["write_rails"]
wb = fx["write_rust"]
wla = fx["write_lp_rails"]
wlb = fx["write_lp_rust"]

# --- READS ---
check_read("custom_cols index teacher", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns", rb["teacher_p"])
check_read("custom_cols index include_hidden", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns?include_hidden=1", rb["teacher_p"])
check_read("custom_cols index paginate", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns?per_page=1", rb["teacher_p"])
check_read("custom_cols index student 403", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns", rb["st1_p"])
check_read("custom_cols index unauth 401", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns", None)

check_read("custom_col_data index teacher", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns/{rb['col1_id']}/data", rb["teacher_p"])
check_read("custom_col_data index section TA", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns/{rb['col1_id']}/data", rb["ta_p"])
check_read("custom_col_data index student 403", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns/{rb['col1_id']}/data", rb["st1_p"])
check_read("custom_col_data index hidden 404", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns/{rb['col2_id']}/data", rb["teacher_p"])
check_read("custom_col_data index hidden included", "GET", f"/api/v1/courses/{rb['course_id']}/custom_gradebook_columns/{rb['col2_id']}/data?include_hidden=true", rb["teacher_p"])

check_read("gradebook_filters index teacher", "GET", f"/api/v1/courses/{rb['course_id']}/gradebook_filters", rb["teacher_p"])
check_read("gradebook_filters show own (201)", "GET", f"/api/v1/courses/{rb['course_id']}/gradebook_filters/{rb['flt_id']}", rb["teacher_p"])
check_read("gradebook_filters show other 404", "GET", f"/api/v1/courses/{rb['course_id']}/gradebook_filters/{rb['other_flt_id']}", rb["teacher_p"])

check_read("late_policy show 404", "GET", f"/api/v1/courses/{rb['course_id']}/late_policy", rb["teacher_p"])
check_read("late_policy show 200", "GET", f"/api/v1/courses/{rg['course_id']}/late_policy", rg["teacher_p"])
check_read("late_policy show student 403", "GET", f"/api/v1/courses/{rg['course_id']}/late_policy", rg["st1_p"])

check_read("user_ids teacher", "GET", f"/courses/{rb['course_id']}/gradebook/user_ids", rb["teacher_p"])
check_read("user_ids section TA", "GET", f"/courses/{rb['course_id']}/gradebook/user_ids", rb["ta_p"])
check_read("user_ids student 403", "GET", f"/courses/{rb['course_id']}/gradebook/user_ids", rb["st1_p"])

check_read("grading_period_assignments no GP", "GET", f"/courses/{rb['course_id']}/gradebook/grading_period_assignments", rb["teacher_p"])
check_read("grading_period_assignments with GP", "GET", f"/courses/{rg['course_id']}/gradebook/grading_period_assignments", rg["teacher_p"], sort_gp=True)
check_read("grading_period_assignments student 403", "GET", f"/courses/{rg['course_id']}/gradebook/grading_period_assignments", rg["st1_p"])

check_read("final_grade_overrides teacher", "GET", f"/courses/{rb['course_id']}/gradebook/final_grade_overrides", rb["teacher_p"])
check_read("final_grade_overrides section TA", "GET", f"/courses/{rb['course_id']}/gradebook/final_grade_overrides", rb["ta_p"])
check_read("final_grade_overrides student 403", "GET", f"/courses/{rb['course_id']}/gradebook/final_grade_overrides", rb["st1_p"])

check_read("history_api days student 403", "GET", f"/api/v1/courses/{rb['course_id']}/gradebook_history/days.json", rb["st1_p"])
check_read("history_api feed empty", "GET", f"/api/v1/courses/{rb['course_id']}/gradebook_history/feed.json", rb["teacher_p"])

# --- HTML PAGES ---
check_read("gradebooks#show default HTML ENV", "GET", f"/courses/{rb['course_id']}/gradebook", rb["teacher_p"], accept="text/html", html_env=True)
check_read("gradebooks#show trailing slash HTML ENV", "GET", f"/courses/{rb['course_id']}/gradebook/", rb["teacher_p"], accept="text/html", html_env=True)
check_read("gradebooks#show with GP+LP HTML ENV", "GET", f"/courses/{rg['course_id']}/gradebook", rg["teacher_p"], accept="text/html", html_env=True)
check_read("gradebooks#show account GP HTML ENV", "GET", f"/courses/{ragp['course_id']}/gradebook", ragp["teacher_p"], accept="text/html", html_env=True)
check_read("gradebooks#show learning_mastery 302", "GET", f"/courses/{rb['course_id']}/gradebook?view=learning_mastery", rb["teacher_p"], accept="text/html")
check_read("gradebooks#show learning_mastery HTML ENV", "GET", f"/courses/{rb['course_id']}/gradebook", rb["teacher_lm_p"], accept="text/html", html_env=True)
check_read("gradebooks#show enhanced srgb 302", "GET", f"/courses/{rb['course_id']}/gradebook?view=srgb", rb["teacher_p"], accept="text/html")
check_read("gradebooks#show enhanced srgb HTML ENV", "GET", f"/courses/{rb['course_id']}/gradebook", rb["teacher_srgb_p"], accept="text/html", html_env=True)
check_read("gradebooks#history HTML ENV", "GET", f"/courses/{rb['course_id']}/gradebook/history", rb["teacher_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary teacher 302", "GET", f"/courses/{rb['course_id']}/grades", rb["teacher_p"], accept="text/html")
check_read("gradebooks#grade_summary trailing slash 302", "GET", f"/courses/{rb['course_id']}/grades/", rb["teacher_p"], accept="text/html")
check_read("gradebooks#grade_summary student HTML ENV", "GET", f"/courses/{rb['course_id']}/grades", rb["st1_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary teacher->student HTML ENV", "GET", f"/courses/{rb['course_id']}/grades/{rb['st1_id']}", rb["teacher_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary multi-observer default HTML ENV", "GET", f"/courses/{rb['course_id']}/grades", rb["obs_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary multi-observer st2 HTML ENV", "GET", f"/courses/{rb['course_id']}/grades/{rb['st2_id']}", rb["obs_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary course GP default HTML ENV", "GET", f"/courses/{rg['course_id']}/grades", rg["st1_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary course GP all HTML ENV", "GET", f"/courses/{rg['course_id']}/grades?grading_period_id=0", rg["st1_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary course GP specific HTML ENV", "GET", f"/courses/{rg['course_id']}/grades?grading_period_id={rg['gp_id']}", rg["st1_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary weighted acc GP default HTML ENV", "GET", f"/courses/{ragp['course_id']}/grades", ragp["st1_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary weighted acc GP all HTML ENV", "GET", f"/courses/{ragp['course_id']}/grades?grading_period_id=0", ragp["st1_p"], accept="text/html", html_env=True)
check_read("gradebooks#grade_summary other student unauth", "GET", f"/courses/{rb['course_id']}/grades/{rb['st1_id']}", rb["st2_p"], accept="text/html")
check_read("gradebook_uploads#new HTML ENV", "GET", f"/courses/{rb['course_id']}/gradebook_uploads/new", rb["teacher_p"], accept="text/html", html_env=True)

# --- GRADING STANDARD SERIALIZER (Target 1) ---
check_read("enrollments with grading_standard", "GET", f"/api/v1/courses/{rgs['course_id']}/enrollments", rgs["teacher_p"])
check_read("course with grading_standard + total_scores", "GET", f"/api/v1/courses/{rgs['course_id']}?include[]=total_scores", rgs["st1_p"])

# --- WRITES (twin fixtures) ---
check_write("custom_cols create", "POST",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"column": {"title": "New Col", "position": 3, "read_only": True}})
check_write("custom_cols create reserved 400", "POST",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"column": {"title": "Student"}})
check_write("custom_cols update", "PUT",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns/{wa['col1_id']}",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns/{wb['col1_id']}",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"column": {"title": "Updated Notes", "hidden": "yes"}})
check_write("custom_cols destroy", "DELETE",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns/{wa['col2_id']}",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns/{wb['col2_id']}",
            wa["teacher_p"], wb["teacher_p"])
check_write("custom_col_data update", "PUT",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns/{wa['col1_id']}/data/{wa['st1_id']}",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns/{wb['col1_id']}/data/{wb['st1_id']}",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"column_data": {"content": "Updated val"}})
check_write("custom_col_data update invisible TA 404", "PUT",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns/{wa['col1_id']}/data/{wa['st1_id']}",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns/{wb['col1_id']}/data/{wb['st1_id']}",
            wa["ta_p"], wb["ta_p"],
            json_body={"column_data": {"content": "Denied"}})
check_write("custom_col_data clear", "PUT",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns/{wa['col1_id']}/data/{wa['st2_id']}",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns/{wb['col1_id']}/data/{wb['st2_id']}",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"column_data": {"content": ""}})
check_write("custom_col_data bulk empty 400", "PUT",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_column_data",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_column_data",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"column_data": []})
check_write("gradebook_settings update", "PUT",
            f"/api/v1/courses/{wa['course_id']}/gradebook_settings",
            f"/api/v1/courses/{wb['course_id']}/gradebook_settings",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"gradebook_settings": {
                "show_inactive_enrollments": "true",
                "sort_rows_by_column_id": "student",
                "sort_rows_by_direction": "descending",
                "filter_rows_by": {"section_id": "null"},
                "colors": {"late": "#123456", "missing": "notacolor"}
            }})
check_write("gradebook_settings student 403", "PUT",
            f"/api/v1/courses/{wa['course_id']}/gradebook_settings",
            f"/api/v1/courses/{wb['course_id']}/gradebook_settings",
            wa["st1_p"], wb["st1_p"],
            json_body={"gradebook_settings": {"hide_total": "true"}})
check_write("gradebook_settings POST _method=put", "POST",
            f"/api/v1/courses/{wa['course_id']}/gradebook_settings",
            f"/api/v1/courses/{wb['course_id']}/gradebook_settings",
            wa["teacher_p"], wb["teacher_p"],
            form_body="_method=put&gradebook_settings[hide_total]=true")
check_write("gradebook_settings POST _method=put student 403", "POST",
            f"/api/v1/courses/{wa['course_id']}/gradebook_settings",
            f"/api/v1/courses/{wb['course_id']}/gradebook_settings",
            wa["st1_p"], wb["st1_p"],
            form_body="_method=put&gradebook_settings[hide_total]=true")
check_write("custom_col_data POST _method=put", "POST",
            f"/api/v1/courses/{wa['course_id']}/custom_gradebook_columns/{wa['col1_id']}/data/{wa['st1_id']}",
            f"/api/v1/courses/{wb['course_id']}/custom_gradebook_columns/{wb['col1_id']}/data/{wb['st1_id']}",
            wa["teacher_p"], wb["teacher_p"],
            form_body="_method=put&column_data[content]=ViaPost")
check_write("gradebook_filters create", "POST",
            f"/api/v1/courses/{wa['course_id']}/gradebook_filters",
            f"/api/v1/courses/{wb['course_id']}/gradebook_filters",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"gradebook_filter": {"name": "New Filter", "payload": {"foo": "bar"}}})
check_write("gradebook_filters create blank payload 400", "POST",
            f"/api/v1/courses/{wa['course_id']}/gradebook_filters",
            f"/api/v1/courses/{wb['course_id']}/gradebook_filters",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"gradebook_filter": {"name": "Empty", "payload": {}}})
check_write("gradebook_filters update", "PUT",
            f"/api/v1/courses/{wa['course_id']}/gradebook_filters/{wa['flt_id']}",
            f"/api/v1/courses/{wb['course_id']}/gradebook_filters/{wb['flt_id']}",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"gradebook_filter": {"name": "Renamed Filter"}})
check_write("gradebook_filters destroy", "DELETE",
            f"/api/v1/courses/{wa['course_id']}/gradebook_filters/{wa['flt_id']}",
            f"/api/v1/courses/{wb['course_id']}/gradebook_filters/{wb['flt_id']}",
            wa["teacher_p"], wb["teacher_p"])
check_write("late_policy create", "POST",
            f"/api/v1/courses/{wa['course_id']}/late_policy",
            f"/api/v1/courses/{wb['course_id']}/late_policy",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"late_policy": {"late_submission_deduction_enabled": True, "late_submission_deduction": 15, "late_submission_interval": "day"}})
check_write("late_policy create duplicate 400", "POST",
            f"/api/v1/courses/{wla['course_id']}/late_policy",
            f"/api/v1/courses/{wlb['course_id']}/late_policy",
            wla["teacher_p"], wlb["teacher_p"],
            json_body={"late_policy": {"late_submission_deduction": 10}})
check_write("late_policy patch 204", "PATCH",
            f"/api/v1/courses/{wla['course_id']}/late_policy",
            f"/api/v1/courses/{wlb['course_id']}/late_policy",
            wla["teacher_p"], wlb["teacher_p"],
            json_body={"late_policy": {"missing_submission_deduction": 80}})
check_write("change_gradebook_version 302", "GET",
            f"/courses/{wa['course_id']}/gradebook/change_gradebook_version?version=2",
            f"/courses/{wb['course_id']}/gradebook/change_gradebook_version?version=2",
            wa["teacher_p"], wb["teacher_p"], accept="text/html")
check_write("save_gradebook_column_order", "POST",
            f"/courses/{wa['course_id']}/gradebook/save_gradebook_column_order",
            f"/courses/{wb['course_id']}/gradebook/save_gradebook_column_order",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"column_order": {"assignment_1": 0}})
check_write("save_assignment_order 302", "POST",
            f"/courses/{wa['course_id']}/save_assignment_order",
            f"/courses/{wb['course_id']}/save_assignment_order",
            wa["teacher_p"], wb["teacher_p"],
            json_body={"assignment_order": "title"})
check_write("gradebook_upload data", "GET",
            f"/courses/{wa['course_id']}/gradebook_upload/data",
            f"/courses/{wb['course_id']}/gradebook_upload/data",
            wa["teacher_p"], wb["teacher_p"], ignore_ids=False)
# Target 5b: gradebook_uploads#create (no file, CSV multipart, unauthorized student)
def check_upload_create(label, p_a, p_b, form_body=None, multipart_file=None, check_env=False):
    global passed, failed
    now = next_now()
    rs, rh, rb = send(rails_url, "POST", f"/courses/{wa['course_id']}/gradebook_uploads",
                      pseudonym=p_a, accept="text/html", form_body=form_body, multipart_file=multipart_file, now=now)
    us, uh, ub = send(rust_url, "POST", f"/courses/{wb['course_id']}/gradebook_uploads",
                      pseudonym=p_b, accept="text/html", form_body=form_body, multipart_file=multipart_file, now=now)
    ok = (rs == us)
    diff = ""
    if ok and check_env:
        re_env = extract_env(rb)
        ue_env = extract_env(ub)
        def norm_uenv(env, cid):
            if not env:
                return None
            out = {}
            for k in ("uploaded_gradebook_data_path", "gradebook_path", "bulk_update_path",
                      "bulk_update_custom_columns_path", "bulk_update_override_scores_path",
                      "create_assignment_path", "new_gradebook_upload_path", "custom_grade_statuses"):
                v = env.get(k)
                if isinstance(v, str):
                    v = v.replace(str(cid), "<CID>")
                out[k] = v
            prog = env.get("progress")
            if isinstance(prog, dict):
                out["progress_tag"] = prog.get("tag")
                out["progress_state"] = prog.get("workflow_state")
            return out
        rn = norm_uenv(re_env, wa["course_id"])
        un = norm_uenv(ue_env, wb["course_id"])
        if rn != un:
            ok = False
            diff = f"env rails={rn!r}\n    rust ={un!r}"
    elif not ok:
        diff = f"status rails={rs} rust={us}"
    if ok:
        passed += 1
        print(f"PASS {label} ({rs})")
    else:
        failed += 1
        print(f"FAIL {label}: {diff}")

check_upload_create("gradebook_uploads#create no file", wa["teacher_p"], wb["teacher_p"], form_body="")
check_upload_create("gradebook_uploads#create student unauth", wa["st1_p"], wb["st1_p"], form_body="")
check_upload_create(
    "gradebook_uploads#create CSV multipart",
    wa["teacher_p"], wb["teacher_p"],
    multipart_file=("gradebook_upload[uploaded_data]", "grades.csv", "text/csv",
                    f"Student Name,ID,Section,HW 1\nAlpha Student,{wa['st1_id']},,95\n"),
    check_env=True,
)
# Re-test user_ids after gradebook_settings changed sort order to descending + show_inactive!
def check_user_ids_twin(label):
    global passed, failed
    now = next_now()
    rs, rh, rb = send(rails_url, "GET", f"/courses/{wa['course_id']}/gradebook/user_ids", pseudonym=wa["teacher_p"], now=now)
    us, uh, ub = send(rust_url, "GET", f"/courses/{wb['course_id']}/gradebook/user_ids", pseudonym=wb["teacher_p"], now=now)
    def norm_uids(body, fx_c):
        ids = json.loads(body)
        m = {fx_c["st1_id"]: "ST1", fx_c["st2_id"]: "ST2", fx_c["st_inactive_id"]: "ST_INACTIVE"}
        return [m.get(i, i) for i in ids]
    ok = (rs == us)
    diff = ""
    if ok:
        rj, uj = norm_uids(rb, wa), norm_uids(ub, wb)
        if rj != uj:
            ok = False
            diff = f"rails={rj} rust={uj}"
    else:
        diff = f"status rails={rs} rust={us}"
    if ok:
        passed += 1
        print(f"PASS {label} ({rs})")
    else:
        failed += 1
        print(f"FAIL {label}: {diff}")

check_user_ids_twin("user_ids after settings change")

print(f"\nHTTP parity summary: {passed} of {passed + failed} identical ({failed} diffs)")
sys.exit(0 if failed == 0 else 1)
