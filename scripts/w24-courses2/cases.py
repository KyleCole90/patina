"""Gate 1 cases for w24-courses."""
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


def h(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=HTML, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def j(name, path, who, method="GET", form=None, write=None, rows=None):
    return Case(name, path, who, method=method, accept=JSON, form=form,
                write=(method != "GET") if write is None else write, rows=rows)


def reads(s):
    c, lk, st, md = s["course"], s["lk"], s["st"], s["md"]
    out = []
    for who in ["teacher", "student", "outsider", None]:
        out.append(h(f"notebook.json {who}", f"/courses/{c}/notebook.json", who))
        out.append(j(f"notebook.xml {who}", f"/courses/{c}/notebook.xml", who))
        out.append(h(f"statistics {who}", f"/courses/{st}/statistics", who))
        out.append(h(f"modules home {who}", f"/courses/{md}", who))
        out.append(j(f"settings image {who}", f"/api/v1/courses/{st}/settings", who))
        out.append(j(f"settings banner {who}", f"/api/v1/courses/{s['bn']}/settings", who))
    assets = ",".join([f"discussion_topic_{t}" for t in s["lk_topics"]] + [f"assignment_{a}" for a in s["lk_asgs"]])
    for who in ["teacher", "student", "outsider", None]:
        for i in range(3):
            out.append(j(f"locks ties {who} #{i}", f"/courses/{lk}/locks?assets={assets}", who))
    return out


def writes(s):
    lk, st, stuck, pc = s["lk"], s["st"], s["stuck_course"], s["pc"]
    out = []
    a = f"assignment_{s['lk_soon']},assignment_{s['lk_far']},assignment_{s['lk_over']}"
    for who in ["teacher", "student"]:
        out.append(j(f"locks touch {who}", f"/courses/{lk}/locks?assets={a}", who, write=True))
    for i, tc in enumerate(s["tcs"]):
        for tab, form in [("files", {"hidden": "true"}), ("home", {"position": "2"}), ("context_external_tool_5", {"hidden": "false"})]:
            out.append(j(f"tab update cfg{i} {tab}", f"/api/v1/courses/{tc}/tabs/{tab}", "teacher", "PUT", form))
    out.append(j("tab update student", f"/api/v1/courses/{s['tcs'][3]}/tabs/files", "student", "PUT", {"hidden": "true"}))
    out.append(j("tab update logged out", f"/api/v1/courses/{s['tcs'][3]}/tabs/files", None, "PUT", {"hidden": "true"}))
    up = f"/api/v1/courses/{st}"
    for name, form in [
        ("image id", {"course[image_id]": str(s["st_img"])}),
        ("image gone", {"course[image_id]": str(s["st_gone"])}),
        ("image bogus", {"course[image_id]": "abc"}),
        ("image url", {"course[image_url]": "https://example.org/x.png"}),
        ("image both", {"course[image_url]": "https://example.org/x.png", "course[image_id]": str(s["st_img"])}),
        ("remove image", {"course[remove_image]": "1"}),
        ("remove banner", {"course[remove_banner_image]": "1"}),
        ("banner url", {"course[banner_image_url]": "https://example.org/y.png"}),
        ("vis institution", {"course[course_visibility]": "institution"}),
        ("vis public", {"course[course_visibility]": "public"}),
        ("vis bogus", {"course[course_visibility]": "bogus"}),
        ("vis custom", {"course[course_visibility]": "course", "course[custom_course_visibility]": "true",
                        "course[syllabus_visibility_option]": "public", "course[files_visibility_option]": "institution"}),
        ("vis custom off", {"course[custom_course_visibility]": "false"}),
        ("vis custom bad", {"course[custom_course_visibility]": "true", "course[syllabus_visibility_option]": "nope"}),
        ("for_reload", {"course[name]": "R", "for_reload": "1"}),
        ("paces on", {"course[enable_course_paces]": "true"}),
        ("homeroom", {"course[homeroom_course]": "true"}),
    ]:
        out.append(j("update " + name, up, "teacher", "PUT", form))
        out.append(h("web update " + name, f"/courses/{st}", "teacher", "PUT", form))
    for name, form in [("image gone", {"course[image_id]": str(s["st_gone"])}),
                       ("image both", {"course[image_url]": "u", "course[image_id]": str(s["st_img"])}),
                       ("image url", {"course[image_url]": "https://example.org/x.png"})]:
        out.append(j("admin update " + name, up, "admin", "PUT", form))
    for name, form in [
        ("dates", {"course[start_at]": "2026-03-01T00:00:00Z", "course[restrict_enrollments_to_course_dates]": "true"}),
        ("dates bad", {"course[start_at]": "2026-03-01T00:00:00Z", "course[restrict_enrollments_to_course_dates]": "true",
                       "course[course_color]": "zz"}),
    ]:
        out.append(j("update paces " + name, f"/api/v1/courses/{pc}", "teacher", "PUT", form))
    for cid in ["wk", "wk2", "st"]:
        for roles in ["teachers,students", "teachers"]:
            out.append(j(f"update default pages {cid} {roles}", f"/api/v1/courses/{s[cid]}", "teacher", "PUT",
                         {"course[default_wiki_editing_roles]": roles, "update_default_pages": "0"}))
    out.append(j("update homeroom sync", up, "teacher", "PUT",
                 {"course[sync_enrollments_from_homeroom]": "true", "course[homeroom_course_id]": str(s["hr"])}))
    out.append(j("update paces off", f"/api/v1/courses/{pc}", "teacher", "PUT", {"course[enable_course_paces]": "false"}))
    out.append(j("update image student", up, "student", "PUT", {"course[image_id]": str(s["st_img"])}))
    out.append(j("update image logged out", up, None, "PUT", {"course[image_id]": str(s["st_img"])}))
    for name, form in [
        ("stuck name", {"course[name]": "New", "course[start_at]": "2026-01-01T00:00:00Z"}),
        ("stuck override false", {"course[name]": "New", "override_sis_stickiness": "false"}),
        ("stuck override true", {"course[name]": "New", "override_sis_stickiness": "true"}),
    ]:
        out.append(j("update " + name, f"/api/v1/courses/{stuck}", "admin", "PUT", form))
    for name, ct in [("external", "http://evil.example/x"), ("relative", "/foo"), ("blank", ""),
                     ("ctrl", "/foo\x01bar"), ("same host", "http://www.example.com/a")]:
        out.append(h("web update continue_to " + name, f"/courses/{st}", "teacher", "PUT",
                     {"course[name]": "C", "continue_to": ct}))
    sp = f"/api/v1/courses/{st}/settings"
    for name, form in [
        ("paces on", {"enable_course_paces": "true"}),
        ("horizon true", {"horizon_course": "true"}),
        ("horizon false", {"horizon_course": "false"}),
        ("horizon blank", {"horizon_course": ""}),
        ("horizon 0", {"horizon_course": "0"}),
    ]:
        out.append(j("settings " + name, sp, "teacher", "PUT", form))
    out.append(j("settings paces off", f"/api/v1/courses/{pc}/settings", "teacher", "PUT", {"enable_course_paces": "false"}))
    out.append(j("settings horizon student", sp, "student", "PUT", {"horizon_course": "true"}))
    out.append(j("settings horizon logged out", sp, None, "PUT", {"horizon_course": "true"}))
    return out


SETS = {"reads": reads, "writes": writes}
SETS["all"] = lambda s: reads(s) + writes(s)


def b1(s):
    """w24-courses2 batch 1: course update/create/reset/update_nav."""
    import json as _j
    out = []
    st = s["st"]
    up = f"/api/v1/courses/{st}"
    # content-only editor (TA): only syllabus_body and params[:course] reads apply
    for name, form in [
        ("syllabus", {"course[syllabus_body]": "<p>TA syllabus</p>"}),
        ("name", {"course[name]": "TA renamed", "course[syllabus_body]": "<p>x</p>"}),
        ("color", {"course[course_color]": "#112233", "course[name]": "no"}),
        ("gws", {"course[group_weighting_scheme]": "percent"}),
        ("lock ann", {"course[lock_all_announcements]": "true"}),
        ("homeroom", {"course[homeroom_course]": "true"}),
        ("horizon", {"course[horizon_course]": "true"}),
        ("paces", {"course[enable_course_paces]": "true"}),
    ]:
        out.append(j("ta update " + name, up, "ta", "PUT", form))
        out.append(j("content editor update " + name, up, "ced", "PUT", form))
    for v in ["true", "", "12", "abc", "99999999999999999999"]:
        out.append(j(f"update homeroom_course_id {v!r}", up, "teacher", "PUT", {"course[homeroom_course_id]": v}))
    for who, cid, v in [("admin", "csp", "1"), ("admin", "csp", "0"), ("admin", "csp_off", "0"), ("admin", "csp_off", "1"),
                        ("teacher", "csp", "1"), ("admin", "csp_l", "1"), ("admin", "csp_off", "false")]:
        out.append(j(f"disable_csp {who} {cid} {v}", f"/api/v1/courses/{s[cid]}", who, "PUT", {"course[disable_csp]": v}))
    out.append(j("disable_csp with name", f"/api/v1/courses/{s['csp']}", "admin", "PUT",
                 {"course[disable_csp]": "1", "course[name]": "Csp2", "course[sis_source_id]": "csp-sis"}))
    out.append(j("disable_csp with bad color", f"/api/v1/courses/{s['csp']}", "admin", "PUT",
                 {"course[disable_csp]": "1", "course[course_color]": "zz", "course[name]": "x"}))
    out.append(j("disable_csp with long name", f"/api/v1/courses/{s['csp']}", "admin", "PUT",
                 {"course[disable_csp]": "1", "course[name]": "n" * 300}))
    out.append(j("disable_csp with grading standard", f"/api/v1/courses/{s['csp']}", "admin", "PUT",
                 {"course[disable_csp]": "1", "course[grading_standard_id]": "0", "course[apply_assignment_group_weights]": "true"}))
    for roles in ["teachers,students", "members,public"]:
        for cid in ["wk", "wk3"]:
            out.append(j(f"default pages {cid} {roles}", f"/api/v1/courses/{s[cid]}", "teacher", "PUT",
                         {"course[default_wiki_editing_roles]": roles, "update_default_pages": "1"}))
    for name, form in [
        ("future start", {"course[start_at]": "2027-03-01T00:00:00Z", "course[restrict_enrollments_to_course_dates]": "true"}),
        ("past end", {"course[conclude_at]": "2026-01-01T00:00:00Z", "course[restrict_enrollments_to_course_dates]": "true"}),
        ("future view off", {"course[restrict_student_future_view]": "false", "course[start_at]": "2027-03-01T00:00:00Z",
                             "course[restrict_enrollments_to_course_dates]": "true"}),
    ]:
        out.append(j("restrict " + name, f"/api/v1/courses/{s['rs']}", "teacher", "PUT", form))
    # unverified user under require_confirmed_email
    uh = {"X-Canvas-Test-Domain-Root-Account": str(s["uroot"])}
    for name, form in [("event", {"course[event]": "offer"}), ("mixed", {"course[event]": "offer", "course[name]": "U2"})]:
        for mk in (j, h):
            c = mk(f"unverified {name} {mk.__name__}", f"/courses/{s['uc']}", "uv", "PUT", form)
            c.headers = dict(uh, Referer="http://www.example.com/courses/1/settings")
            out.append(c)
            c = mk(f"unverified api {name} {mk.__name__}", f"/api/v1/courses/{s['uc']}", "uv", "PUT", form)
            c.headers = dict(uh)
            out.append(c)
    # event-only and mixed events
    for cid in ["c_created", "c_claimed", "st", "c_completed", "c_deleted"]:
        for ev in ["complete", "delete", "unconclude", "frob"]:
            out.append(j(f"event {ev} {cid}", f"/api/v1/courses/{s[cid]}", "admin", "PUT", {"course[event]": ev}))
    out.append(h("web event complete st", f"/courses/{st}", "admin", "PUT", {"course[event]": "complete"}))
    out.append(h("web event frob st", f"/courses/{st}", "admin", "PUT", {"course[event]": "frob"}))
    out.append(j("event conclude completed", f"/api/v1/courses/{s['c_completed']}", "admin", "PUT", {"course[event]": "unconclude"}))
    out.append(j("mixed frob", up, "admin", "PUT", {"course[event]": "frob", "course[name]": "Mixed"}))
    out.append(j("mixed claim available", up, "admin", "PUT", {"course[event]": "claim", "course[name]": "Mixed"}))
    # web JSON render: k6 tabs and a broken tab_configuration
    out.append(j("web json k6", f"/courses/{s['k6']}", "teacher", "PUT", {"course[name]": "K6b"}))
    out.append(j("web json k6 homeroom", f"/courses/{st}", "teacher", "PUT", {"course[name]": "S"}))
    for i, tc in enumerate(s["tcs"]):
        out.append(j(f"web json tabs cfg{i}", f"/courses/{tc}", "teacher", "PUT", {"course[name]": "T"}))
    # create
    cp = f"/api/v1/accounts/{s['root']}/courses"
    for name, form in [
        ("string course", {"course": "x"}),
        ("abstract_course", {"course[name]": "A", "course[abstract_course]": "1"}),
        ("grading_standard", {"course[name]": "G", "course[grading_standard]": "1"}),
        ("blank assoc", {"course[name]": "B", "course[abstract_course]": "", "course[grading_standard]": ""}),
        ("turnitin", {"course[name]": "T", "course[turnitin_comments]": "tc notes"}),
    ]:
        out.append(j("create " + name, cp, "admin", "POST", form))
    out.append(j("create in templated", f"/api/v1/accounts/{s['tsub']}/courses", "admin", "POST", {"course[name]": "Tpl kid"}))
    out.append(j("update turnitin", up, "teacher", "PUT", {"course[turnitin_comments]": "tc"}))
    out.append(j("update abstract_course", up, "teacher", "PUT", {"course[abstract_course]": "1"}))
    # reset_content
    for name, cid, who in [("templated", "tc_course", "admin"), ("site admin", "sa_course", "site_adm"), ("plain", "st", "teacher")]:
        out.append(j("reset " + name, f"/api/v1/courses/{s[cid]}/reset_content", who, "POST"))
    # update_nav
    nl = s["nl"]
    for name, tabs in [
        ("new link", [{"id": None, "href": "nav_menu_link_url", "args": ["http://www.example.com//courses/1"], "label": "Mine", "hidden": True},
                      {"id": f"nav_menu_link_{s['nl_keep']}"}, {"id": 0}]),
        ("external", [{"href": "nav_menu_link_url", "args": ["https://example.net/x?a=1"], "label": "Ext"}]),
        ("bad url", [{"href": "nav_menu_link_url", "args": ["not a url"], "label": "Bad"}]),
        ("blank label", [{"href": "nav_menu_link_url", "args": ["https://example.net/x"], "label": ""}]),
        ("keep acct bogus", [{"id": f"nav_menu_link_{s['nl_acct']}"}, {"id": "nav_menu_link_999999"}, {"id": None}]),
        ("relative", [{"href": "nav_menu_link_url", "args": ["/courses/1/files"], "label": "Rel"}]),
    ]:
        for mk in (j, h):
            out.append(mk(f"update_nav {name} {mk.__name__}", f"/courses/{nl}/update_nav", "teacher", "POST",
                          {"tabs_json": _j.dumps(tabs)}))
    for name, tabs in [
        ("admin new link", [{"id": None, "href": "nav_menu_link_url", "args": ["http://www.example.com//courses/1"], "label": "Mine", "hidden": True},
                            {"id": f"nav_menu_link_{s['nl_keep']}", "extra": {"a": [{"b": 1}]}}, {"id": 0}]),
        ("admin external", [{"href": "nav_menu_link_url", "args": ["https://example.net/x?a=1"], "label": "Ext"}]),
        ("admin bad url", [{"href": "nav_menu_link_url", "args": ["not a url"], "label": "Bad"}]),
        ("admin blank label", [{"href": "nav_menu_link_url", "args": ["https://example.net/x"], "label": ""}]),
        ("admin relative", [{"href": "nav_menu_link_url", "args": ["/courses/1/files"], "label": "Rel"}]),
        ("admin delete all", []),
    ]:
        out.append(j(f"update_nav {name}", f"/courses/{nl}/update_nav", "admin", "POST", {"tabs_json": _j.dumps(tabs)}))
    out.append(h("update_nav logged out html", f"/courses/{nl}/update_nav", None, "POST", {"tabs_json": "[]"}))
    out.append(j("teacher syllabus", up, "teacher", "PUT", {"course[syllabus_body]": "<p>T</p>"}))
    out.append(j("teacher syllabus color", up, "teacher", "PUT", {"course[syllabus_body]": "<p>T</p>", "course[course_color]": "#123456"}))
    out.append(j("admin sis_source_id api", up, "admin", "PUT", {"course[sis_source_id]": "api-sis"}))
    out.append(j("admin sis_course_id api", up, "admin", "PUT", {"course[sis_course_id]": "api-sis2"}))
    out.append(h("admin sis_source_id web", f"/courses/{st}", "admin", "PUT", {"course[sis_source_id]": "web-sis"}))
    out.append(j("update_nav student", f"/courses/{nl}/update_nav", "student", "POST", {"tabs_json": "[]"}))
    out.append(j("update_nav logged out", f"/courses/{nl}/update_nav", None, "POST", {"tabs_json": "[]"}))
    out.append(j("update student logged-out", up, None, "PUT", {"course[syllabus_body]": "x"}))
    out.append(j("update student", up, "student", "PUT", {"course[syllabus_body]": "x"}))
    for name, sb in [("media iframe", '<iframe class="media_attachments_iframe" src="/media_attachments_iframe/1"></iframe>'),
                     ("nul", "a\x00b")]:
        out.append(j("syllabus " + name, up, "teacher", "PUT", {"course[syllabus_body]": sb}))
    return out


def b2(s):
    """w24-courses2 batch 2: unenroll/conclude/unconclude, copy_course."""
    out = []
    ec = s["ec"]
    for who in ["teacher", "student", None]:
        out.append(j(f"unenroll s1 {who}", f"/courses/{ec}/unenroll/{s['ec_s1']}", who, "DELETE"))
        out.append(j(f"conclude s1 {who}", f"/courses/{ec}/conclude_user/{s['ec_s1']}", who, "DELETE"))
        out.append(j(f"unconclude s2 {who}", f"/courses/{ec}/unconclude_user/{s['ec_s2']}", who, "POST"))
    out.append(j("unconclude dated", f"/courses/{ec}/unconclude_user/{s['ec_lim']}", "teacher", "POST"))
    out.append(j("unconclude active", f"/courses/{ec}/unconclude_user/{s['ec_s1']}", "teacher", "POST"))
    out.append(j("conclude completed", f"/courses/{ec}/conclude_user/{s['ec_s2']}", "teacher", "DELETE"))
    cp = f"/courses/{ec}/copy"
    for name, form in [
        ("plain", {"course[name]": "Copy"}),
        ("selective", {"course[name]": "Copy", "selective_import": "1"}),
        ("shift", {"course[name]": "Copy", "date_shift_options[shift_dates]": "1",
                   "date_shift_options[day_substitutions][1]": "2", "date_shift_options[old_start_date]": "2026-01-01"}),
        ("nested", {"course[name]": "Copy", "date_shift_options[shift_dates]": "1",
                    "date_shift_options[old_start_date][a]": "x", "date_shift_options[day_substitutions][1][b]": "2"}),
        ("nested array", {"course[name]": "Copy", "date_shift_options[remove_dates]": "1",
                          "date_shift_options[time_zone][]": "UTC"}),
        ("adjust no options", {"course[name]": "Copy", "adjust_dates[enabled]": "1", "adjust_dates[operation]": "shift_dates"}),
        ("adjust with options", {"course[name]": "Copy", "adjust_dates[enabled]": "1", "adjust_dates[operation]": "remove_dates",
                                 "date_shift_options[old_start_date]": "2026-01-01"}),
    ]:
        out.append(h("copy " + name, cp, "admin", "POST", form))
    return out


SETS["b1"] = b1
SETS["b2"] = b2
SETS["b12"] = lambda s: b1(s) + b2(s)
