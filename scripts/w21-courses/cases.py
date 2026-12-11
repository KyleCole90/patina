"""Gate 1 cases for w21-courses."""
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


HTML = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
JSON = "application/json"
ER = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"


def h(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=HTML, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def j(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=JSON, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def show_format(s):
    c = s["course"]
    return [
        h("blah.png logged out", "/courses/blah.png", None, rows=ER),
        h("blah.png teacher", "/courses/blah.png", "teacher", rows=ER),
        h("999999.png teacher", "/courses/999999.png", "teacher", rows=ER),
        h("blah.json html accept", "/courses/blah.json", "teacher", rows=ER),
        Case("blah.json json accept", "/courses/blah.json", "teacher", rows=ER),
        h("blah.txt teacher", "/courses/blah.txt", "teacher", rows=ER),
        h("course.png teacher", f"/courses/{c}.png", "teacher", write=True, rows=ER),
    ]


def roster_user(s):
    c = s["course"]
    out = []
    for who in ["admin", "site_adm", "teacher", "student", "limited", "outsider", None]:
        out.append(h(f"roster_user {who} -> student", f"/courses/{c}/users/{s['student']}", who, write=True))
    out += [
        h("roster_user admin -> teacher", f"/courses/{c}/users/{s['teacher']}", "admin", write=True),
        h("roster_user site_adm -> teacher", f"/courses/{c}/users/{s['teacher']}", "site_adm", write=True),
        h("roster_user teacher -> self", f"/courses/{c}/users/{s['teacher']}", "teacher", write=True),
        h("roster_user limited -> student2 (same sec)", f"/courses/{c}/users/{s['student2']}", "limited", write=True),
        h("roster_user admin -> missing user", f"/courses/{c}/users/999999", "admin", write=True),
        h("roster_user admin -> non-numeric id", f"/courses/{c}/users/abc", "admin", write=False),
    ]
    return out


def limit_user(s):
    c, st = s["course"], s["student"]
    rows = f"SELECT id, user_id, limit_privileges_to_course_section FROM enrollments WHERE course_id = {c} ORDER BY id"
    p = f"/courses/{c}/limit_user_grading/{st}"
    return [
        h("limit_user html student (401+DR)", p, "student", "POST", {"limit": "1"}, rows=lambda s: rows + "; " + ER),
        h("limit_user html logged out", p, None, "POST", {"limit": "1"}, rows=rows),
        j("limit_user json student (403+DR)", p, "student", "POST", {"limit": "1"}, write=True, rows=lambda s: rows + "; " + ER),
        j("limit_user json teacher on", p, "teacher", "POST", {"limit": "1"}, write=True, rows=rows),
        j("limit_user json teacher off", p, "teacher", "POST", {"limit": "0"}, write=True, rows=rows),
    ]


def locks(s):
    pub, a, q, t = s["pub"], s["pub_asg"], s["pub_quiz"], s["pub_topic"]
    c = s["course"]
    assets = f"assignment_{a},quiz_{q},discussion_topic_{t}"
    return [
        j("locks pub logged out all", f"/courses/{pub}/locks?assets={assets}", None),
        j("locks pub teacher all", f"/courses/{pub}/locks?assets={assets}", "teacher"),
        j("locks pub student all", f"/courses/{pub}/locks?assets={assets}", "student"),
        j("locks private logged out json", f"/courses/{c}/locks?assets=assignment_{a}", None),
        h("locks private logged out html", f"/courses/{c}/locks?assets=assignment_{a}", None),
        j("locks private outsider json", f"/courses/{c}/locks?assets=assignment_{a}", "outsider"),
        h("locks private outsider html", f"/courses/{c}/locks?assets=assignment_{a}", "outsider"),
        j("locks pub empty assets", f"/courses/{pub}/locks?assets=", None),
    ]


def translation(s):
    c = s["course"]
    out = []
    for path_name, path in [
        ("translate", f"/courses/{c}/translate"),
        ("translate missing", "/courses/999999/translate"),
        ("feedback", f"/courses/{c}/translate/feedback"),
        ("feedback missing", "/courses/999999/translate/feedback"),
        ("paragraph", f"/courses/{c}/translate/paragraph"),
    ]:
        for who in ["admin", "student", None]:
            out.append(j(f"{path_name} json {who}", path, who, "POST", {}, write=False))
            out.append(h(f"{path_name} html {who}", path, who, "POST", {}, write=False))
    return out


def horizon(s):
    rows = "SELECT id, horizon_course FROM courses ORDER BY id"
    out = []
    for who in ["admin", "student", None]:
        out.append(j(f"convert compat json {who}", f"/courses/{s['h_compat']}/canvas_career_conversion", who, "POST", {}, write=True, rows=rows))
        out.append(j(f"revert compat json {who}", f"/courses/{s['h_compat']}/canvas_career_reversion", who, "POST", {}, write=True, rows=rows))
    out += [
        j("convert quiz admin", f"/courses/{s['h_quiz']}/canvas_career_conversion", "admin", "POST", {}, write=True, rows=rows),
        j("convert incompat admin", f"/courses/{s['h_incompat']}/canvas_career_conversion", "admin", "POST", {}, write=True, rows=rows),
        j("convert missing admin", "/courses/999999/canvas_career_conversion", "admin", "POST", {}, write=False),
        j("revert missing admin", "/courses/999999/canvas_career_reversion", "admin", "POST", {}, write=False),
        h("convert student html", f"/courses/{s['h_compat']}/canvas_career_conversion", "student", "POST", {}, write=False),
        h("convert logged out html", f"/courses/{s['h_compat']}/canvas_career_conversion", None, "POST", {}, write=False),
    ]
    return out


def sections_users(s):
    sec, sec2 = s["section"], s["section2"]
    return [
        Case("sec users teacher", f"/api/v1/sections/{sec}/users", "teacher"),
        Case("sec users student", f"/api/v1/sections/{sec}/users", "student"),
        Case("sec users outsider", f"/api/v1/sections/{sec}/users", "outsider"),
        Case("sec users logged out", f"/api/v1/sections/{sec}/users", None),
        Case("sec users missing", "/api/v1/sections/999999/users", "teacher"),
        Case("sec users limited own", f"/api/v1/sections/{sec2}/users", "limited"),
        Case("sec users limited other (403)", f"/api/v1/sections/{sec}/users", "limited"),
        Case("sec users exclude_inactive=true", f"/api/v1/sections/{sec}/users?exclude_inactive=true", "teacher"),
        Case("sec users exclude_inactive=false", f"/api/v1/sections/{sec}/users?exclude_inactive=false", "teacher"),
        Case("sec users enrollment_type=student", f"/api/v1/sections/{sec}/users?enrollment_type=student", "teacher"),
        Case("sec users enrollment_type=teacher", f"/api/v1/sections/{sec}/users?enrollment_type=teacher", "teacher"),
        Case("sec users enrollment_type invalid", f"/api/v1/sections/{sec}/users?enrollment_type=bogus", "teacher"),
        Case("sec users search_term=Student", f"/api/v1/sections/{sec}/users?search_term=Student", "teacher"),
        Case("sec users search_term=a (422)", f"/api/v1/sections/{sec}/users?search_term=a", "teacher"),
        Case("sec users search_term=sis_student", f"/api/v1/sections/{sec}/users?search_term=sis_student", "teacher"),
        Case("sec users include avatar_url", f"/api/v1/sections/{sec}/users?include[]=avatar_url&include[]=email", "teacher"),
        Case("sec users .json suffix", f"/api/v1/sections/{sec}/users.json", "teacher"),
    ]


def offline_export(s):
    ec, nec = s["exp_course"], s["no_exp_course"]
    rows = "SELECT id, course_id, user_id, workflow_state, type FROM epub_exports ORDER BY id; SELECT id, context_id, context_type, tag, workflow_state, completion FROM progresses ORDER BY id"
    return [
        h("POST export disabled teacher", f"/courses/{nec}/start_offline_web_export", "teacher", "POST", {}, write=True, rows=rows),
        h("GET export disabled teacher", f"/courses/{nec}/start_offline_web_export", "teacher", "GET", write=False),
        h("POST export enabled student", f"/courses/{ec}/start_offline_web_export", "student", "POST", {}, write=True, rows=rows),
        h("POST export enabled teacher", f"/courses/{ec}/start_offline_web_export", "teacher", "POST", {}, write=True, rows=rows),
        h("GET export enabled student", f"/courses/{ec}/start_offline_web_export", "student", "GET", write=True, rows=rows),
        h("POST export enabled outsider", f"/courses/{ec}/start_offline_web_export", "outsider", "POST", {}, write=True, rows=rows),
        h("POST export enabled logged out", f"/courses/{ec}/start_offline_web_export", None, "POST", {}, write=False),
        h("POST export missing course", "/courses/999999/start_offline_web_export", "student", "POST", {}, write=False),
    ]


def course_events(s):
    rows = "SELECT id, workflow_state FROM courses ORDER BY id"
    return [
        Case("api undelete available (halted)", f"/api/v1/courses/{s['course']}", "admin", method="PUT", form={"course[event]": "undelete"}, write=True, rows=rows),
        Case("api offer deleted (halted)", f"/api/v1/courses/{s['c_deleted']}", "admin", method="PUT", form={"course[event]": "offer"}, write=True, rows=rows),
        Case("api claim deleted (halted)", f"/api/v1/courses/{s['c_deleted']}", "admin", method="PUT", form={"course[event]": "claim"}, write=True, rows=rows),
        Case("api claim created", f"/api/v1/courses/{s['c_created']}", "admin", method="PUT", form={"course[event]": "claim"}, write=True, rows=rows),
        Case("api offer completed", f"/api/v1/courses/{s['c_completed']}", "admin", method="PUT", form={"course[event]": "offer"}, write=True, rows=rows),
        Case("api claim completed", f"/api/v1/courses/{s['c_completed']}", "admin", method="PUT", form={"course[event]": "claim"}, write=True, rows=rows),
        Case("api conclude deleted (halted)", f"/api/v1/courses/{s['c_deleted']}", "admin", method="DELETE", form={"event": "conclude"}, write=True, rows=rows),
        h("web offer claimed", f"/courses/{s['c_claimed']}", "admin", method="PUT", form={"course[event]": "offer"}, write=True, rows=rows),
        h("web claim available", f"/courses/{s['course']}", "admin", method="PUT", form={"course[event]": "claim"}, write=True, rows=rows),
        h("web undelete deleted", f"/courses/{s['c_deleted']}", "admin", method="PUT", form={"course[event]": "undelete"}, write=True, rows=rows),
        h("web offer already available", f"/courses/{s['course']}", "admin", method="PUT", form={"course[event]": "offer"}, write=True, rows=rows),
        j("web json offer claimed", f"/courses/{s['c_claimed']}", "admin", "PUT", {"course[event]": "offer"}, write=True, rows=rows),
        j("web json undelete available", f"/courses/{s['course']}", "admin", "PUT", {"course[event]": "undelete"}, write=True, rows=rows),
    ]


def courses_misc(s):
    c, pub, cc, se = s["course"], s["pub"], s["c_completed"], s["student_e"]
    return [
        Case("permissions empty teacher", f"/api/v1/courses/{c}/permissions", "teacher"),
        Case("permissions empty student", f"/api/v1/courses/{c}/permissions", "student"),
        Case("permissions unknown right", f"/api/v1/courses/{c}/permissions?permissions[]=read&permissions[]=no_such_right", "teacher"),
        Case("users unknown enrollment_role", f"/api/v1/courses/{c}/users?enrollment_role=NoSuchRole", "teacher"),
        Case("users invalid enrollment_type", f"/api/v1/courses/{c}/users?enrollment_type=bogus", "teacher"),
        Case("single_user self logged out", f"/api/v1/courses/{pub}/users/self", None),
        j("notebook json teacher", f"/courses/{c}/notebook", "teacher", write=True, rows=ER),
        h("youtube_migration disabled 404", f"/courses/{c}/youtube_migration", "teacher"),
        j("youtube_scan disabled 404", f"/api/v1/courses/{c}/youtube_migration/scan", "teacher"),
        j("update_nav missing tabs_json", f"/courses/{c}/update_nav", "teacher", "POST", {}, write=True, rows=ER),
        j("update_nav invalid json", f"/courses/{c}/update_nav", "teacher", "POST", {"tabs_json": "{bad"}, write=True, rows=ER),
        h("unconclude non-completed", f"/courses/{c}/unconclude", "admin", "POST", {}, write=True),
        h("unconclude completed with enrollments", f"/courses/{cc}/unconclude", "admin", "POST", {}, write=True),
        j("move_enrollment non-integer section", f"/courses/{c}/move_enrollment/{se}", "teacher", "POST", {"course_section_id": "abc"}, write=True, rows=ER),
        Case("new_quizzes_selection disabled 204", f"/api/v1/courses/{c}/quizzes", "teacher", method="PUT", form={"newquizzes_engine_selected": "classic"}, write=False),
        h("self_enroll unknown code 404", "/enroll/NO_SUCH_CODE", "student"),
    ]


def enrollments_sweep(s):
    root, sub, c, sec, st = s["root"], s["sub"], s["course"], s["section"], s["student"]
    return [
        Case("terms api create subaccount", f"/api/v1/accounts/{sub}/terms", "admin", method="POST", form={"enrollment_term[name]": "T"}, write=False),
        h("terms web create subaccount", f"/accounts/{sub}/terms", "admin", "POST", {"enrollment_term[name]": "T"}, write=False),
        h("terms html index subaccount", f"/accounts/{sub}/terms", "admin"),
        Case("terms api non-hash param", f"/api/v1/accounts/{root}/terms", "admin", method="POST", form={"enrollment_term": "foo"}, write=True, rows=ER),
        Case("terms api non-scalar dt", f"/api/v1/accounts/{root}/terms", "admin", method="POST", form={"enrollment_term[name]": "T", "enrollment_term[start_at][]": "2026-01-01"}, write=True),
        h("terms web missing param", f"/accounts/{root}/terms", "admin", "POST", {}, write=True, rows=ER),
        Case("section passback_status", f"/api/v1/sections/{sec}?include[]=passback_status", "teacher"),
        Case("enrollments unknown role", f"/api/v1/courses/{c}/enrollments?role[]=NoSuchRole", "teacher", write=True, rows=ER),
        Case("last_attended non-numeric user", f"/api/v1/courses/{c}/users/abc/last_attended", "teacher", method="PUT", form={"date": "2026-01-01T00:00:00Z"}, write=True),
        Case("last_attended non-string date", f"/api/v1/courses/{c}/users/{st}/last_attended", "teacher", method="PUT", form={"date[]": "2026-01-01"}, write=True, rows=ER),
        Case("enrollments include uuid", f"/api/v1/courses/{c}/enrollments?include[]=uuid", "teacher", write=True),
    ]


def batch5(s):
    root, c, sec, st = s["root"], s["course"], s["section"], s["student"]
    return [
        Case("enrollments section unknown role", f"/api/v1/sections/{sec}/enrollments?role[]=NoSuchRole", "teacher", write=True, rows=ER),
        Case("enrollments user unknown role", f"/api/v1/users/{st}/enrollments?role[]=NoSuchRole", "admin", write=True, rows=ER),
        Case("enrollments course state hash", f"/api/v1/courses/{c}/enrollments?state[a]=b", "teacher", write=True, rows=ER),
        Case("enrollments course state list hash", f"/api/v1/courses/{c}/enrollments?state[][a]=b", "teacher", write=True, rows=ER),
        Case("enrollments user state hash", f"/api/v1/users/{st}/enrollments?state[a]=b", "admin", write=True, rows=ER),
        Case("terms non-hash overrides", f"/api/v1/accounts/{root}/terms", "admin", method="POST", form={"enrollment_term[name]": "X", "enrollment_term[overrides]": "bogus"}, write=True, rows=ER),
        Case("terms non-hash override entry", f"/api/v1/accounts/{root}/terms", "admin", method="POST", form={"enrollment_term[name]": "X", "enrollment_term[overrides][StudentEnrollment]": "bogus"}, write=True, rows=ER),
        h("terms html non-numeric account", "/accounts/bogus/terms", "admin"),
        Case("course update non-map", f"/api/v1/courses/{c}", "teacher", method="PUT", form={"course": "bogus"}, write=True, rows=ER),
        Case("course update non-string start_at", f"/api/v1/courses/{c}", "teacher", method="PUT", form={"course[start_at][a]": "b"}, write=True),
        Case("course show teacher_limit=0", f"/api/v1/courses/{c}?include[]=teachers&teacher_limit=0", "teacher"),
        Case("course show teacher_limit=5", f"/api/v1/courses/{c}?include[]=teachers&teacher_limit=5", "teacher"),
        Case("courses index teacher_limit=0", "/api/v1/courses?include[]=teachers&teacher_limit=0", "teacher"),
        Case("courses index teacher_limit=5", "/api/v1/courses?include[]=teachers&teacher_limit=5", "teacher"),
    ]


def wave_c(s):
    c, root = s["course"], s["root"]
    return [
        # update_settings: default_discussion_settings, non-integer/out-of-range announcement limit,
        # non-integer homeroom_course_id, non-scalar boolean
        Case("settings default_discussion_settings", f"/api/v1/courses/{c}/settings", "teacher", method="PUT",
             form={"default_discussion_settings[allow_rating]": "true", "default_discussion_settings[sort_order]": "asc"}, write=True),
        Case("settings announcement_limit non-int", f"/api/v1/courses/{c}/settings", "teacher", method="PUT",
             form={"home_page_announcement_limit": "abc"}, write=True),
        Case("settings announcement_limit 20", f"/api/v1/courses/{c}/settings", "teacher", method="PUT",
             form={"home_page_announcement_limit": "20"}, write=True),
        Case("settings homeroom_course_id non-int", f"/api/v1/courses/{c}/settings", "teacher", method="PUT",
             form={"homeroom_course_id": "abc"}, write=True),
        Case("settings non-scalar bool ignored", f"/api/v1/courses/{c}/settings", "teacher", method="PUT",
             form={"allow_student_discussion_topics[a]": "b"}, write=True),
        # courses#update: non-scalar default_wiki_editing_roles, web JSON
        Case("update non-scalar wiki_roles", f"/api/v1/courses/{c}", "teacher", method="PUT",
             form={"course[default_wiki_editing_roles][a]": "b"}, write=True),
        j("update web json", f"/courses/{c}", "teacher", method="PUT",
          form={"course[name]": "Renamed Web"}, write=True),
        # update_nav: full tab hash + missing id skipped, non-object tab
        j("update_nav full hash + missing id", f"/courses/{c}/update_nav", "teacher", method="POST",
          form={"tabs_json": '[{"id":"home","label":"Home","hidden":false},{"label":"NoId"}]'}, write=True),
        Case("update_nav non-object tab", f"/courses/{c}/update_nav", "teacher", method="POST",
             form={"tabs_json": "[123]"}, write=True, rows=ER),
        # effective_due_dates assignment_id overflow
        Case("effective_due_dates id overflow", f"/api/v1/courses/{c}/effective_due_dates?assignment_ids[]=99999999999999999999", "teacher", rows=ER),
        # last_attended non-string date (Hash param)
        Case("last_attended hash date", f"/api/v1/courses/{c}/users/{s['student']}/last_attended", "teacher", method="PUT",
             form={"date[a]": "b"}, write=True, rows=ER),
        # locks non-string assets
        Case("locks non-string assets", f"/courses/{c}/locks?assets[a]=b", "teacher", rows=ER),
        # hide_sections_on_course_users_page (2 sections already on `course`, student enrolled)
        Case("settings enable hide_sections", f"/api/v1/courses/{c}/settings", "teacher", method="PUT",
             form={"hide_sections_on_course_users_page": "true"}, write=False),
        Case("users hide_sections teacher", f"/api/v1/courses/{c}/users?include[]=enrollments", "teacher"),
        Case("users hide_sections student", f"/api/v1/courses/{c}/users?include[]=enrollments", "student", write=True),
    ]


SETS = {
    "show_format": show_format,
    "roster_user": roster_user,
    "limit_user": limit_user,
    "locks": locks,
    "translation": translation,
    "horizon": horizon,
    "sections_users": sections_users,
    "offline_export": offline_export,
    "course_events": course_events,
    "courses_misc": courses_misc,
    "enrollments_sweep": enrollments_sweep,
    "batch5": batch5,
    "wave_c": wave_c,
}
SETS["all"] = lambda s: [c for k, f in list(SETS.items()) if k != "all" for c in f(s)]
