"""Gate 1 cases for params-pages. One set per batch; each request runs on
both servers. Write cases (full DB diff before/after each side) are any
case that reaches a write path in either server."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "application/json"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"

# (name, method, path, param, admin user, a user who must be refused)
REQUIRE = [
    ("asg_create", "POST", "/api/v1/courses/{course}/assignments", "assignment", "teacher", "s1"),
    ("asg_update", "PUT", "/api/v1/courses/{course}/assignments/{asg_open}", "assignment", "teacher", "s1"),
    ("fgo", "PUT", "/api/v1/courses/{course}/update_final_grade_overrides", "override_scores", "teacher", "s1"),
    ("col_create", "POST", "/api/v1/courses/{course}/custom_gradebook_columns", "column", "teacher", "s1"),
    ("col_update", "PUT", "/api/v1/courses/{course}/custom_gradebook_columns/{col}", "column", "teacher", "s1"),
    ("col_data", "PUT", "/api/v1/courses/{course}/custom_gradebook_columns/{col}/data/{s1_id}", "column_data", "teacher", "s1"),
    ("lp_create", "POST", "/api/v1/courses/{course2}/late_policy", "late_policy", "teacher", "s1"),
    ("lp_update", "PATCH", "/api/v1/courses/{course}/late_policy", "late_policy", "teacher", "s1"),
    ("gb_settings", "PUT", "/api/v1/courses/{course}/gradebook_settings", "gradebook_settings", "teacher", "s1"),
    ("gb_filter_create", "POST", "/api/v1/courses/{course}/gradebook_filters", "gradebook_filter", "teacher", None),
    ("gb_filter_update", "PUT", "/api/v1/courses/{course}/gradebook_filters/{gfilter}", "gradebook_filter", "teacher", "s1"),
    ("gps_create", "POST", "/api/v1/accounts/{root}/grading_period_sets", "grading_period_set", "admin", "teacher"),
    ("gps_update", "PATCH", "/api/v1/accounts/{root}/grading_period_sets/{gps}", "grading_period_set", "admin", "teacher"),
    ("gp_update", "PUT", "/api/v1/courses/{course}/grading_periods/{gp}", "grading_periods", "teacher", "s1"),
    ("gp_batch", "PATCH", "/api/v1/grading_period_sets/{gps}/grading_periods/batch_update", "grading_periods", "admin", "teacher"),
    ("lmgb", "PUT", "/api/v1/courses/{course}/learning_mastery_gradebook_settings", "learning_mastery_gradebook_settings", "teacher", "s1"),
    ("term_create", "POST", "/api/v1/accounts/{root}/terms", "enrollment_term", "admin", "teacher"),
    ("term_update", "PUT", "/api/v1/accounts/{root}/terms/{term}", "enrollment_term", "admin", "teacher"),
    ("csp_lock", "PUT", "/api/v1/accounts/{csp_sub}/csp_settings/lock", "settings_locked", "admin", "teacher"),
    ("csp_add", "POST", "/api/v1/accounts/{root}/csp_settings/domains", "domain", "admin", "teacher"),
    ("csp_batch", "POST", "/api/v1/accounts/{root}/csp_settings/domains/batch_create", "domains", "admin", "teacher"),
    ("csp_remove", "DELETE", "/api/v1/accounts/{root}/csp_settings/domains", "domain", "admin", "teacher"),
    ("note_create", "POST", "/api/v1/accounts/{root}/account_notifications", "account_notification", "admin", "teacher"),
    ("note_update", "PUT", "/api/v1/accounts/{root}/account_notifications/{note}", "account_notification", "admin", "teacher"),
    ("sbc_create", "POST", "/api/v1/accounts/{root}/shared_brand_configs", "shared_brand_config", "admin", "teacher"),
    ("sub_create", "POST", "/api/v1/accounts/{root}/sub_accounts", "account", "admin", "teacher"),
    ("token_create", "POST", "/api/v1/users/self/tokens", "token", "s1", None),
    ("token_update", "PUT", "/api/v1/users/{s1_id}/tokens/{mob_token}", "token", "s1", "s2"),
    ("pace_create", "POST", "/api/v1/courses/{course}/course_pacing", "course_pace", "teacher", "s1"),
    ("pace_compress", "POST", "/api/v1/courses/{course}/course_pacing/compress_dates", "course_pace", "teacher", "s1"),
    ("blackout_create", "POST", "/api/v1/courses/{course}/blackout_dates", "blackout_date", "teacher", "s1"),
    ("yt_scan", "PUT", "/api/v1/courses/{course}/youtube_migration/scan/1", "new_quizzes_scan_status", "teacher", "s1"),
]


def require_cases(s):
    out = []
    for name, method, path, param, ok, refused in REQUIRE:
        p = path.format(**s)
        bodies = [("none", None, None), ("json_empty", {}, None), ("json_blank_hash", {param: {}}, None),
                  ("json_null", {param: None}, None), ("form_blank", None, {param: ""}),
                  ("form_space", None, {param: "  "}), ("json_list_empty", {param: []}, None)]
        for bname, jb, fb in bodies:
            out.append(Case(f"{name} {bname} {ok}", p, ok, method, json_body=jb, form=fb, write=True))
        out.append(Case(f"{name} none logged-out", p, None, method, json_body={}, write=True))
        if refused:
            out.append(Case(f"{name} none {refused}", p, refused, method, json_body={}, write=True))
    # gps_update with term ids: the terms are saved before the 400
    out.append(Case("gps_update terms none admin", f"/api/v1/accounts/{s['root']}/grading_period_sets/{s['gps']}", "admin",
                    "PATCH", json_body={"enrollment_term_ids": [s["term"]]}, write=True))
    out.append(Case("gps_update terms valid admin", f"/api/v1/accounts/{s['root']}/grading_period_sets/{s['gps']}", "admin",
                    "PATCH", json_body={"enrollment_term_ids": [s["term"]], "grading_period_set": {"title": "New"}}, write=True))
    # asg_update with a present hash (the reordered path)
    out.append(Case("asg_update valid teacher", f"/api/v1/courses/{s['course']}/assignments/{s['asg_open']}", "teacher",
                    "PUT", json_body={"assignment": {"name": "Renamed"}}, write=True))
    out.append(Case("sbc_create false admin", f"/api/v1/accounts/{s['root']}/shared_brand_configs", "admin", "POST",
                    json_body={"shared_brand_config": False}, write=True))
    out.append(Case("csp_add num admin", f"/api/v1/accounts/{s['root']}/csp_settings/domains", "admin", "POST",
                    json_body={"domain": 5}, write=True))
    out.append(Case("csp_lock false admin", f"/api/v1/accounts/{s['csp_sub']}/csp_settings/lock", "admin", "PUT",
                    json_body={"settings_locked": False}, write=True))
    return out


def feed_cases(s):
    bad = "abc123"
    codes = {
        "enr_bad": f"enrollment_{bad}", "enr_unpub": f"enrollment_{s['e_c3_uuid']}", "enr_ok": f"enrollment_{s['e_s1_uuid']}",
        "gm_bad": f"group_membership_{bad}", "gm_dead": f"group_membership_{s['dead_gm_uuid']}",
        "gm_ok": f"group_membership_{s['s1_gm_uuid']}", "grp_bad": f"group_{bad}", "grp_ok": f"group_{s['group_uuid']}",
        "user_bad": f"user_{bad}", "user_ok": f"user_{s['s1_uuid']}",
    }
    feeds = {
        "announcements": ["enr_bad", "enr_unpub", "enr_ok"],
        "groups": ["gm_bad", "gm_dead", "gm_ok", "grp_bad", "grp_ok"],
        "conversations": ["user_bad", "user_ok"],
        "forums": ["enr_bad", "enr_unpub", "gm_bad", "gm_dead", "enr_ok"],
        f"topics/{s['topic']}": ["enr_bad", "enr_unpub", "gm_bad"],
        "courses": ["enr_bad", "enr_unpub", "gm_bad", "gm_dead", "gm_ok", "enr_ok"],
        "users": ["user_bad", "user_ok"],
        "calendars": ["user_bad"],
    }
    out = []
    for feed, keys in feeds.items():
        for k in keys:
            for who in [None, "s1"]:
                out.append(Case(f"feed {feed} {k} {who}", f"/feeds/{feed}/{codes[k]}.atom", who, accept=HTML))
    return out


def bearer_cases(s):
    """Web (non-API) routes never log in from an access token."""
    auth = {"Authorization": f"Bearer {s['s1_tok']}"}
    routes = [
        ("GET", "/profile/qr_mobile_login", HTML), ("POST", "/profile/toggle_disable_inbox", "application/json"),
        ("GET", "/search/bookmarks", "application/json"),
        ("POST", "/users/toggle_hide_dashcard_color_overlays", "application/json"),
        ("DELETE", f"/dashboard/account_notifications/{s['note']}", "application/json"),
        ("POST", "/profile/user_services", "application/json"), ("PUT", "/profile/communication_update", "application/json"),
        ("POST", f"/users/{s['s1_id']}/masquerade", HTML), ("GET", f"/courses/{s['course']}/accessibility", HTML),
        ("GET", f"/courses/{s['course']}/files/quota", "application/json"),
        ("GET", f"/files/{s['c_file']}/public_url", "application/json"),
    ]
    out = []
    for m, path, acc in routes:
        out.append(Case(f"bearer {m} {path}", path, None, m, accept=acc, headers=auth, write=m != "GET"))
        out.append(Case(f"bearer+xhr {m} {path}", path, None, m, accept=acc,
                        headers={**auth, "X-Requested-With": "XMLHttpRequest"}, write=m != "GET"))
    return out


def page_cases(s):
    """BookmarkedCollection: numeric page > 1 is a 400, junk is the first page."""
    paths = ["/api/v1/planner/items", "/api/v1/users/self/todo", f"/api/v1/courses/{s['course']}/enrollments",
             f"/api/v1/users/{s['s1_id']}/enrollments", "/api/v1/users/self/planner/items"]
    out = []
    for path in paths:
        for page in ["2", "1", "0", "abc", "bookmark:WyJ4Il0", "bookmark:bnVsbA", "bookmark:e30", "bookmark:!!", "x%0A3"]:
            out.append(Case(f"page {path} {page}", f"{path}?page={page}", "s1"))
    return out


SETS = {
    "bearer": bearer_cases,
    "pages": page_cases,
    "feeds": feed_cases,
    "require": require_cases,
}
